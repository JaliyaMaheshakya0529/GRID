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
    pub(super) fn prepare(&self) -> Arc<Client> {
        let client = self.client();
        #[cfg(test)]
        if client.test_executable.is_none() {
            return client;
        }
        if !client.preparing.swap(true, std::sync::atomic::Ordering::AcqRel) {
            let worker = client.clone();
            std::thread::spawn(move || {
                if let Ok(mut server) = worker.server.lock() {
                    let _ = worker.ensure_started(&mut server);
                }
                worker.preparing.store(false, std::sync::atomic::Ordering::Release);
            });
        }
        client
    }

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
    preparing: std::sync::atomic::AtomicBool,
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

struct ModelFiles {
    folder: PathBuf,
    runner: PathBuf,
    model: PathBuf,
    projector: PathBuf,
}

impl ModelFiles {
    fn in_folder(folder: PathBuf) -> Option<Self> {
        let runner = folder.join("runtime/llama-server.exe");
        let model = folder.join("models/SmolVLM2-500M-Video-Instruct-Q8_0.gguf");
        let projector = folder.join("models/mmproj-SmolVLM2-500M-Video-Instruct-Q8_0.gguf");
        let complete = [&runner, &model, &projector]
            .into_iter()
            .all(|path| path.is_file());
        complete.then_some(Self {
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
        for file in [
            "runtime/llama-server.exe",
            "models/SmolVLM2-500M-Video-Instruct-Q8_0.gguf",
            "models/mmproj-SmolVLM2-500M-Video-Instruct-Q8_0.gguf",
        ] {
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
        max_tokens: u32,
        temperature: f32,
        progress: &mut dyn FnMut(f32) -> io::Result<()>,
    ) -> io::Result<Option<String>> {
        let mut server = self
            .server
            .lock()
            .map_err(|_| io::Error::other("The GRID AI worker was interrupted."))?;
        progress(0.20)?;
        self.ensure_started(&mut server)?;
        let server = server.as_ref().unwrap();
        progress(0.35)?;
        let body = serde_json::to_vec(&json!({
            "model": "grid-local",
            "temperature": temperature, "top_k": 10,
            "cache_prompt": false,
            "stream": true,
            "max_tokens": max_tokens,
            "messages": [
                {"role": "system", "content": prompt},
                {"role": "user", "content": data}
            ],
            "response_format": {"type":"json_schema","json_schema":{"name":"name","schema":{
                "type":"object","properties":{"subject":{"type":"string","maxLength":48}},
                "required":["subject"],"additionalProperties":false
            }}}
        }))?;
        let mut stream = NameStream::default();
        server.request("/v1/chat/completions", Some(&body), 120_000, &mut |bytes| {
            stream.feed(bytes)?;
            // Measure generated characters against the bounded response size.
            progress(0.40 + 0.54 * (stream.content.chars().count() as f32 / 64.0).min(1.0))
        })?;
        progress(0.96)?;
        Ok(stream.subject())
    }

    fn ensure_started(&self, server: &mut Option<Server>) -> io::Result<()> {
        if let Some(current) = server.as_mut() && current.child.try_wait()?.is_some() {
            *server = None;
        }
        if server.is_none() {
            *server = Some(self.start()?);
        }
        Ok(())
    }

    fn start(&self) -> io::Result<Server> {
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
        let threads = std::thread::available_parallelism()
            .map_or(2, |count| count.get().saturating_sub(1).clamp(1, 7))
            .to_string();
        let child = command
            .current_dir(&model_files.folder)
            .arg("-m")
            .arg(model_files.model)
            .arg("--mmproj")
            .arg(model_files.projector)
            .args([
                "--alias",
                "grid-local",
                "--host",
                "127.0.0.1",
                "--port",
                &port.to_string(),
                "--api-key",
                &key,
                "-ngl",
                "0",
                "--no-mmproj-offload",
                "-t",
                &threads,
                "-tb",
                &threads,
                "-np",
                "1",
                "-c",
                "4096",
                "--offline",
                "--no-ui",
                "--no-cache-prompt",
                "--no-warmup",
                "--no-context-shift",
            ])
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
        while start.elapsed() < Duration::from_secs(300) {
            if let Some(status) = server.child.try_wait()? {
                return Err(io::Error::other(format!(
                    "GRID AI stopped during startup ({status})."
                )));
            }
            if server
                .request("/health", None, 700, &mut |_| Ok(()))
                .is_ok()
            {
                return Ok(server);
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        Err(io::Error::other("GRID AI took too long to start."))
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
                return Err(io::Error::other(format!("GRID AI returned HTTP {status}.")));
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

    fn subject(&self) -> Option<String> {
        if !self.finished {
            return None;
        }
        let value: Value = serde_json::from_str(&self.content).ok()?;
        value["subject"].as_str().map(str::to_owned)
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
        assert_eq!(stream.subject().is_some(), finish.is_some());
    }
    assert_eq!(stream.subject().unwrap(), "café menu");
    stream.content.pop();
    assert!(stream.subject().is_none());
}
