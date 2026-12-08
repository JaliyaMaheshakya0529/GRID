use serde_json::{Value, json};
use std::{
    ffi::c_void,
    io,
    net::TcpListener,
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    ptr::null,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    Networking::WinHttp::*,
    Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom},
    System::{JobObjects::*, Threading::CREATE_NO_WINDOW},
};

#[derive(Default)]
pub(super) struct Runtime {
    client: Arc<Client>,
}

impl Runtime {
    pub(super) fn client(&self) -> Arc<Client> {
        Arc::clone(&self.client)
    }

    #[cfg(test)]
    pub(super) fn for_package(executable: &Path) -> Self {
        Self {
            client: Arc::new(Client {
                test_executable: Some(executable.to_owned()),
                ..Client::default()
            }),
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        let mut job = self
            .client
            .job
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        job.closed = true;
        job.handle.take();
    }
}

#[derive(Default)]
pub(super) struct Client {
    names: Mutex<std::collections::VecDeque<(String, Value, String)>>,
    failure: Mutex<Option<(Instant, String)>>,
    server: Mutex<Option<Server>>,
    job: Mutex<JobState>,
    #[cfg(test)]
    test_executable: Option<PathBuf>,
}

#[derive(Default)]
struct JobState {
    closed: bool,
    handle: Option<Job>,
}

struct Job(HANDLE);

// The Windows job handle can be used and closed from any thread.
unsafe impl Send for Job {}

impl Job {
    fn create() -> io::Result<Self> {
        let handle = unsafe { CreateJobObjectW(null(), null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = Self(handle);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        checked(unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
        })?;
        Ok(job)
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

struct Server {
    child: Child,
    port: u16,
    key: String,
}

#[derive(serde::Deserialize)]
struct ModelConfig {
    name: String,
    revision: String,
    prompt_version: String,
    language: String,
    projector: String,
    runtime_args: Vec<String>,
}

struct ModelFiles {
    config: ModelConfig,
    folder: PathBuf,
    runner: PathBuf,
    model: PathBuf,
    projector: PathBuf,
}

impl ModelFiles {
    fn in_folder(folder: PathBuf) -> Option<Self> {
        let runner = folder.join("runtime/llama-server.exe");
        let config: ModelConfig = serde_json::from_slice(&std::fs::read(folder.join("model.json")).ok()?).ok()?;
        let model = folder.join("models").join(&config.language);
        let projector = folder.join("models").join(&config.projector);
        let complete = [&runner, &model, &projector]
            .into_iter()
            .all(|path| path.is_file());
        complete.then_some(Self {
            config,
            folder,
            runner,
            model,
            projector,
        })
    }
}

fn find_model(executable: &Path, development_folder: Option<PathBuf>) -> io::Result<ModelFiles> {
    ModelFiles::in_folder(executable.with_file_name("GRID AI"))
        .or_else(|| development_folder.and_then(ModelFiles::in_folder))
        .ok_or_else(|| {
            io::Error::other(
                "GRID AI files are missing. Keep the GRID AI folder beside the executable.",
            )
        })
}

#[test]
fn development_model_fallback_keeps_packaged_assets_first() -> io::Result<()> {
    let fixture = tempfile::tempdir()?;
    let packaged = fixture.path().join("GRID AI");
    let development = fixture.path().join("development-assets");
    let executable = fixture.path().join("GRID.exe");
    let write_assets = |folder: &Path| -> io::Result<()> {
        std::fs::create_dir_all(folder.join("runtime"))?;
        std::fs::create_dir_all(folder.join("models"))?;
        let config = json!({"name":"Test","revision":"test","prompt_version":"1","runtime_args":[],"language":"language.gguf","projector":"vision.gguf"});
        std::fs::write(folder.join("model.json"), config.to_string())?;
        for file in ["runtime/llama-server.exe", "models/language.gguf", "models/vision.gguf"] {
            std::fs::write(folder.join(file), [])?;
        }
        Ok(())
    };
    assert!(find_model(&executable, None).is_err());
    write_assets(&development)?;
    assert_eq!(
        find_model(&executable, Some(development.clone()))?.folder,
        development
    );
    write_assets(&packaged)?;
    assert_eq!(find_model(&executable, Some(development))?.folder, packaged);
    Ok(())
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Client {
    #[cfg(test)]
    pub(super) fn peak_process_commit(&self) -> io::Result<usize> {
        let job = self.job.lock().unwrap();
        let handle = job.handle.as_ref().ok_or_else(|| io::Error::other("Model has not started"))?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        checked(unsafe {
            QueryInformationJobObject(handle.0, JobObjectExtendedLimitInformation,
                (&raw mut limits).cast(), size_of_val(&limits) as u32, std::ptr::null_mut())
        })?;
        Ok(limits.PeakProcessMemoryUsed)
    }

    #[cfg(test)]
    pub(super) fn running(&self) -> io::Result<bool> {
        self.server
            .lock()
            .unwrap()
            .as_mut()
            .map_or(Ok(false), |server| {
                server.child.try_wait().map(|status| status.is_none())
            })
    }

    pub(super) fn complete(
        &self,
        prompt: &str,
        data: &Value,
        progress: &mut dyn FnMut(f32) -> io::Result<()>,
    ) -> io::Result<Option<String>> {
        Ok(self
            .complete_many(prompt, std::slice::from_ref(data), progress)?
            .pop()
            .flatten())
    }

    // All callers share the same model and bounded evidence cache. Holding the
    // server lock through lookup also coalesces concurrent duplicate requests.
    pub(super) fn complete_many(
        &self,
        prompt: &str,
        inputs: &[Value],
        progress: &mut dyn FnMut(f32) -> io::Result<()>,
    ) -> io::Result<Vec<Option<String>>> {
        let mut server = self
            .server
            .lock()
            .map_err(|_| io::Error::other("AI worker interrupted."))?;
        progress(0.20)?;
        let mut names = self.names.lock().unwrap_or_else(|p| p.into_inner());
        let config = self.assets()?.config;
        let namespace = format!("{}:{}:{}", config.revision, config.prompt_version, prompt);
        let mut missing = Vec::<&Value>::new();
        let mut result = Vec::with_capacity(inputs.len());
        for input in inputs {
            let cached = names
                .iter()
                .find(|(version, key, _)| version == &namespace && key == input)
                .map(|(_, _, value)| value.clone());
            if cached.is_none() && !missing.contains(&input) {
                missing.push(input);
            }
            result.push(cached);
        }
        if missing.is_empty() {
            progress(1.)?;
            return Ok(result);
        }
        if let Some((at, message)) = &*self.failure.lock().unwrap_or_else(|p| p.into_inner())
            && at.elapsed() < Duration::from_secs(5)
        {
            return Err(io::Error::other(message.clone()));
        }
        let reply: io::Result<_> = (|| {
            self.ensure_started(&mut server, progress)?;
            progress(0.35)?;
            let single = missing.len() == 1;
            let keys: Vec<_> = (0..missing.len())
                .map(|i| {
                    if single {
                        "subject".into()
                    } else {
                        format!("file_{}", i + 1)
                    }
                })
                .collect();
            let properties: serde_json::Map<_, _> = keys
                .iter()
                .map(|k| (k.clone(), json!({"type":"string","maxLength":48})))
                .collect();
            let content = if single {
                missing[0].clone()
            } else {
                let evidence: serde_json::Map<_, _> = keys
                    .iter()
                    .zip(&missing)
                    .map(|(k, v)| (k.clone(), (*v).clone()))
                    .collect();
                json!(format!(
                    "Return one independent filename subject per key in this object.\n{}",
                    Value::Object(evidence)
                ))
            };
            let body = serde_json::to_vec(&json!({
                "model":"grid-local", "temperature":0.0, "cache_prompt":true, "stream":true,
                "max_tokens":48 * missing.len(),
                "messages":[{"role":"system","content":prompt},{"role":"user","content":content}],
                "response_format":{"type":"json_schema","json_schema":{"name":"filenames","schema":{
                    "type":"object","properties":properties,"required":keys,"additionalProperties":false
                }}}
            }))?;
            let mut stream = NameStream::default();
            let started = Instant::now();
            server.as_ref().unwrap().request(
                "/v1/chat/completions",
                Some(&body),
                90_000,
                &mut |bytes| {
                    if started.elapsed() > Duration::from_secs(120) {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "Filename generation timed out.",
                        ));
                    }
                    stream.feed(bytes)?;
                    progress(
                        0.4 + 0.54
                            * (stream.content.len() as f32 / (64 * missing.len()) as f32).min(1.),
                    )
                },
            )?;
            let value = stream.value().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Incomplete AI response. Try again.",
                )
            })?;
            for (input, key) in missing.iter().zip(keys) {
                let title = value[&key]
                    .as_str()
                    .filter(|s| !s.trim().is_empty() && s.chars().count() <= 48);
                for (i, candidate) in inputs.iter().enumerate() {
                    if input == &candidate {
                        result[i] = title.map(str::to_owned);
                    }
                }
                if let Some(title) =
                    title.filter(|title| super::grid_ai::model_stem(title).is_some())
                {
                    if names.len() == 128 {
                        names.pop_front();
                    }
                    names.push_back((namespace.clone(), (*input).clone(), title.to_owned()));
                }
            }
            progress(0.96)?;
            Ok(result)
        })();
        if let Err(error) = &reply
            && !matches!(
                error.kind(),
                io::ErrorKind::Interrupted
                    | io::ErrorKind::InvalidData
                    | io::ErrorKind::InvalidInput
            )
        {
            *server = None;
            *self.failure.lock().unwrap_or_else(|p| p.into_inner()) =
                Some((Instant::now(), error.to_string()));
        }
        reply
    }

    fn ensure_started(
        &self,
        server: &mut Option<Server>,
        progress: &mut dyn FnMut(f32) -> io::Result<()>,
    ) -> io::Result<()> {
        if let Some(current) = server.as_mut()
            && current.child.try_wait()?.is_some()
        {
            *server = None;
        }
        if server.is_none() {
            *server = Some(self.start(progress)?);
        }
        Ok(())
    }

    fn assets(&self) -> io::Result<ModelFiles> {
        let executable = std::env::current_exe()?;
        let development_folder = if cfg!(debug_assertions) {
            Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../VLM/GRID AI"))
        } else {
            None
        };
        #[cfg(test)]
        let model_files = match &self.test_executable {
            Some(executable) => find_model(executable, None),
            None => find_model(&executable, development_folder),
        }?;
        #[cfg(not(test))]
        let model_files = find_model(&executable, development_folder)?;
        Ok(model_files)
    }

    pub(super) fn model_label(&self) -> String {
        self.assets().map_or_else(|e| e.to_string(), |m| format!("{}  ·  {}", m.config.name, m.config.revision.chars().take(8).collect::<String>()))
    }

    fn start(&self, progress: &mut dyn FnMut(f32) -> io::Result<()>) -> io::Result<Server> {
        let model_files = self.assets()?;
        let mut secret = [0_u8; 24];
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                secret.as_mut_ptr(),
                secret.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if status < 0 {
            return Err(io::Error::other(
                "Could not initialize GRID AI authentication.",
            ));
        }
        let key = secret
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let mut state = self
            .job
            .lock()
            .map_err(|_| io::Error::other("The GRID AI process manager was interrupted."))?;
        if state.closed {
            return Err(io::Error::other("GRID is closing."));
        }
        if state.handle.is_none() {
            state.handle = Some(Job::create()?);
        }
        drop(listener);
        let mut command = Command::new(model_files.runner);
        for (key, _) in std::env::vars_os() {
            if key
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("LLAMA_ARG_")
            {
                command.env_remove(key);
            }
        }
        let child = command
            .current_dir(&model_files.folder)
            .arg("-m")
            .arg(model_files.model)
            .arg("--mmproj")
            .arg(model_files.projector)
            .args(&model_files.config.runtime_args)
            .args(["--port", &port.to_string(), "--api-key", &key, "--no-ui"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let mut server = Server { child, port, key };
        checked(unsafe {
            AssignProcessToJobObject(
                state.handle.as_ref().unwrap().0,
                server.child.as_raw_handle(),
            )
        })?;
        drop(state);
        let start = Instant::now();
        let mut last_health = None;
        while start.elapsed() < Duration::from_secs(300) {
            progress(0.22)?;
            if let Some(status) = server.child.try_wait()? {
                return Err(io::Error::other(format!(
                    "GRID AI stopped during startup ({status})."
                )));
            }
            match server.request("/health", None, 700, &mut |_| Ok(())) {
                Ok(()) => return Ok(server),
                Err(error) => last_health = Some(error),
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        Err(io::Error::new(io::ErrorKind::TimedOut, format!("Local AI startup timed out. {}",
            last_health.map(|error| error.to_string()).unwrap_or_default())))
    }
}

struct HttpHandle(*mut c_void);

impl HttpHandle {
    fn new(handle: *mut c_void) -> io::Result<Self> {
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(handle))
    }
}

impl Drop for HttpHandle {
    fn drop(&mut self) {
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn checked(status: i32) -> io::Result<()> {
    if status == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

impl Server {
    fn request(
        &self,
        path: &str,
        body: Option<&[u8]>,
        receive_ms: i32,
        consume: &mut dyn FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        let method = wide(if body.is_some() { "POST" } else { "GET" });
        let body = body.unwrap_or_default();
        let headers = wide(&format!(
            "Authorization: Bearer {}\r\nContent-Type: application/json\r\n",
            self.key
        ));
        // All handles are synchronous and live through the request and response.
        unsafe {
            let session = HttpHandle::new(WinHttpOpen(
                wide("GRID").as_ptr(),
                WINHTTP_ACCESS_TYPE_NO_PROXY,
                null(),
                null(),
                0,
            ))?;
            checked(WinHttpSetTimeouts(session.0, 1000, 1000, 5000, receive_ms))?;
            let connection = HttpHandle::new(WinHttpConnect(
                session.0,
                wide("127.0.0.1").as_ptr(),
                self.port,
                0,
            ))?;
            let request = HttpHandle::new(WinHttpOpenRequest(
                connection.0,
                method.as_ptr(),
                wide(path).as_ptr(),
                null(),
                null(),
                null(),
                0,
            ))?;
            let redirects = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
            checked(WinHttpSetOption(
                request.0,
                WINHTTP_OPTION_REDIRECT_POLICY,
                (&raw const redirects).cast(),
                size_of::<u32>() as u32,
            ))?;
            let size = body.len() as u32;
            checked(WinHttpSendRequest(
                request.0,
                headers.as_ptr(),
                u32::MAX,
                body.as_ptr().cast(),
                size,
                size,
                0,
            ))?;
            checked(WinHttpReceiveResponse(request.0, std::ptr::null_mut()))?;
            let mut status = 0_u32;
            let mut length = size_of::<u32>() as u32;
            checked(WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                null(),
                (&raw mut status).cast(),
                &mut length,
                std::ptr::null_mut(),
            ))?;
            if status != 200 {
                let kind = if matches!(status, 400 | 413 | 422) { io::ErrorKind::InvalidInput } else { io::ErrorKind::Other };
                return Err(io::Error::new(kind, format!("GRID AI returned HTTP {status}.")));
            }
            let mut received = 0;
            let mut chunk = [0_u8; 8192];
            loop {
                let mut read = 0;
                checked(WinHttpReadData(
                    request.0,
                    chunk.as_mut_ptr().cast(),
                    chunk.len() as u32,
                    &mut read,
                ))?;
                if read == 0 {
                    return Ok(());
                }
                received += read as usize;
                if received > 256 * 1024 {
                    return Err(io::Error::other("GRID AI response is too large."));
                }
                consume(&chunk[..read as usize])?;
            }
        }
    }
}

#[derive(Default)]
struct NameStream {
    pending: Vec<u8>,
    content: String,
    finished: bool,
}

impl NameStream {
    fn feed(&mut self, bytes: &[u8]) -> io::Result<()> {
        for part in bytes.split_inclusive(|&byte| byte == b'\n') {
            self.pending.extend_from_slice(part);
            if part.last() != Some(&b'\n') {
                continue;
            }
            if let Some(data) = self.pending.strip_prefix(b"data:") {
                let data = data.trim_ascii();
                if data != b"[DONE]" {
                    let event: Value = serde_json::from_slice(data).map_err(|_| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            "AI reply was interrupted. Try again.",
                        )
                    })?;
                    let choice = &event["choices"][0];
                    if let Some(text) = choice["delta"]["content"].as_str() {
                        self.content.push_str(text);
                    }
                    if choice["finish_reason"] == "stop" {
                        self.finished = true;
                    }
                }
            }
            self.pending.clear();
        }
        Ok(())
    }

    fn value(&self) -> Option<Value> {
        self.finished.then(|| serde_json::from_str(&self.content).ok()).flatten()
    }
}

#[test]
fn fragmented_reply_requires_a_complete_name() {
    let mut stream = NameStream::default();
    for (text, finish) in [("{\"subject\":\"café", None), (" menu\"}", Some("stop"))] {
        let event = json!({"choices":[{"delta":{"content":text},"finish_reason":finish}]});
        for byte in format!("data: {event}\r\n\r\n").bytes() {
            stream.feed(&[byte]).unwrap();
        }
        assert_eq!(stream.value().and_then(|v| v["subject"].as_str().map(str::to_owned)).is_some(), finish.is_some());
    }
    assert_eq!(stream.value().and_then(|v| v["subject"].as_str().map(str::to_owned)).unwrap(), "café menu");
    stream.content.pop();
    assert!(stream.value().and_then(|v| v["subject"].as_str().map(str::to_owned)).is_none());
}
