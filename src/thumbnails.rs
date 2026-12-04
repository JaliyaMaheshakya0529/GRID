use super::{egui, preview, storage::FileStamp};
use image::{ImageEncoder, RgbaImage, codecs::png::PngEncoder};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    fs,
    io::{BufReader, Read, Write},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

pub(super) const DIRECTORY: &str = "thumbnails-v1";
const QUEUE_LIMIT: usize = 64;
const INVALIDATION_LIMIT: usize = 1024;
const TEXTURE_BYTES: usize = 32 << 20;
const TEXTURE_COUNT: usize = 4096;
const DISK_BYTES: u64 = 512 << 20;
const DISK_ENTRIES: usize = 32_768;
const MAX_ENTRY_BYTES: u64 = 5 << 20;
const MAX_HEADER_BYTES: u64 = 1 << 20;
const DRAG_IMAGE_SIZE: (u32, u32) = (144, 108);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum Size {
    Compact,
    Detailed,
    Preview,
}

impl Size {
    fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Compact => (80, 46),
            Self::Detailed => (480, 320),
            Self::Preview => (1024, 768),
        }
    }

    fn filename(self) -> &'static str {
        match self {
            Self::Compact => "small-v7.thumb",
            Self::Detailed => "large-v7.thumb",
            Self::Preview => "preview-v7.thumb",
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Key {
    path: PathBuf,
    size: Size,
}

struct Texture {
    handle: Option<egui::TextureHandle>,
    drag_preview: Option<RgbaImage>,
    bytes: usize,
    used: u64,
}

#[derive(Clone)]
struct Job {
    key: Key,
    canceled: Arc<AtomicBool>,
}

impl Job {
    fn is_canceled(&self) -> bool {
        self.canceled.load(Ordering::Acquire)
    }
}

#[derive(Default)]
struct Work {
    jobs: VecDeque<Job>,
    invalidated: BTreeSet<PathBuf>,
    reset_disk: bool,
    stopped: bool,
}

#[derive(Default)]
struct Pool {
    work: Mutex<Work>,
    ready: Condvar,
}

pub(super) struct Thumbnails {
    pool: Arc<Pool>,
    disk: Arc<Mutex<DiskCache>>,
    results: Receiver<(Job, Option<RgbaImage>)>,
    pending: HashMap<Key, Arc<AtomicBool>>,
    desired: Vec<(Key, bool)>,
    textures: HashMap<Key, Texture>,
    bytes: usize,
    frame: u64,
    urgent: BTreeMap<PathBuf, Instant>,
}

impl Thumbnails {
    pub(super) fn new(data: &Path, ctx: &egui::Context) -> Self {
        let pool = Arc::new(Pool::default());
        let disk = Arc::new(Mutex::new(DiskCache::new(data.join(DIRECTORY), DISK_BYTES)));
        let (sender, results) = mpsc::sync_channel(2);
        for _ in 0..2 {
            let (pool, disk, sender, ctx) =
                (pool.clone(), disk.clone(), sender.clone(), ctx.clone());
            thread::spawn(move || worker(&pool, &disk, &sender, &ctx));
        }
        Self {
            pool,
            disk,
            results,
            pending: HashMap::new(),
            desired: Vec::with_capacity(QUEUE_LIMIT),
            textures: HashMap::new(),
            bytes: 0,
            frame: 0,
            urgent: BTreeMap::new(),
        }
    }

    pub(super) fn begin_frame(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        self.desired.clear();
        let now = Instant::now();
        self.urgent.retain(|_, until| *until > now);
        while let Ok((job, image)) = self.results.try_recv() {
            if job.is_canceled() {
                continue;
            }
            self.pending.remove(&job.key);
            let drag_preview = image.as_ref().map(|image| {
                let scale = (DRAG_IMAGE_SIZE.0 as f32 / image.width() as f32)
                    .min(DRAG_IMAGE_SIZE.1 as f32 / image.height() as f32);
                if scale >= 1.0 {
                    image.clone()
                } else {
                    image::imageops::thumbnail(
                        image,
                        (image.width() as f32 * scale).round().max(1.0) as u32,
                        (image.height() as f32 * scale).round().max(1.0) as u32,
                    )
                }
            });
            let bytes = image.as_ref().map_or(0, |image| image.as_raw().len())
                + drag_preview
                    .as_ref()
                    .map_or(0, |image| image.as_raw().len());
            self.make_room(bytes);
            let handle = image.map(|image| {
                let size = [image.width() as usize, image.height() as usize];
                ctx.load_texture(
                    job.key.path.display().to_string(),
                    egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw()),
                    egui::TextureOptions::LINEAR,
                )
            });
            self.bytes += bytes;
            self.textures.insert(
                job.key,
                Texture {
                    handle,
                    drag_preview,
                    bytes,
                    used: self.frame,
                },
            );
        }
    }

    fn make_room(&mut self, bytes: usize) {
        if self.textures.len() < TEXTURE_COUNT && self.bytes + bytes <= TEXTURE_BYTES {
            return;
        }
        let mut oldest: Vec<_> = self
            .textures
            .iter()
            .map(|(key, tex)| (tex.used, key.clone()))
            .collect();
        oldest.sort_unstable_by_key(|(used, _)| *used);
        for (_, key) in oldest {
            self.bytes -= self.textures.remove(&key).unwrap().bytes;
            if self.textures.len() < TEXTURE_COUNT * 9 / 10
                && self.bytes + bytes <= TEXTURE_BYTES * 9 / 10
            {
                break;
            }
        }
    }

    pub(super) fn is_finished(&self, path: &Path, size: Size) -> bool {
        self.textures.contains_key(&Key {
            path: path.to_owned(),
            size,
        })
    }

    pub(super) fn drag_image(&self, path: &Path) -> Option<Vec<u8>> {
        let thumbnail = [Size::Detailed, Size::Preview, Size::Compact]
            .into_iter()
            .find_map(|size| {
                self.textures
                    .get(&Key {
                        path: path.to_owned(),
                        size,
                    })?
                    .drag_preview
                    .as_ref()
            })?;
        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(
                thumbnail.as_raw(),
                thumbnail.width(),
                thumbnail.height(),
                image::ExtendedColorType::Rgba8,
            )
            .ok()?;
        Some(png)
    }

    pub(super) fn visible(&mut self, path: PathBuf, size: Size) -> Option<egui::TextureHandle> {
        let key = Key { path, size };
        if let Some(tex) = self.textures.get_mut(&key) {
            tex.used = self.frame;
            if tex.handle.is_some() {
                return tex.handle.clone();
            }
        }
        let fallbacks: &[Size] = match size {
            Size::Compact => &[Size::Detailed, Size::Preview],
            Size::Detailed => &[Size::Preview, Size::Compact],
            Size::Preview => &[Size::Detailed, Size::Compact],
        };
        let text_layout = matches!(super::storage::extension(&key.path).as_str(), "txt" | "md");
        let fallback = fallbacks.iter().find_map(|&size| {
            if text_layout && (size == Size::Preview || key.size == Size::Preview) {
                return None;
            }
            self.textures
                .get_mut(&Key {
                    path: key.path.clone(),
                    size,
                })
                .and_then(|tex| {
                    tex.used = self.frame;
                    tex.handle.clone()
                })
        });
        if !(self.textures.contains_key(&key) || size == Size::Compact && fallback.is_some()) {
            let urgent = self.is_urgent(&key.path);
            if size == Size::Preview {
                if self.desired.len() == QUEUE_LIMIT {
                    self.desired.pop();
                }
                self.desired.insert(0, (key, true));
            } else if self.desired.len() < QUEUE_LIMIT {
                self.desired.push((key, urgent));
            } else if urgent
                && let Some(index) = self.desired.iter().rposition(|(_, urgent)| !urgent)
            {
                self.desired[index] = (key, true);
            }
        }
        fallback
    }

    pub(super) fn is_urgent(&self, path: &Path) -> bool {
        path.ancestors().any(|path| self.urgent.contains_key(path))
    }

    pub(super) fn submit(&mut self) {
        let mut work = self.pool.work.lock().unwrap();
        for job in work.jobs.drain(..) {
            self.pending.remove(&job.key);
        }
        self.desired.sort_by_key(|(_, urgent)| !urgent);
        for (key, _) in self.desired.drain(..) {
            if !self.pending.contains_key(&key) {
                let canceled = Arc::new(AtomicBool::new(false));
                self.pending.insert(key.clone(), canceled.clone());
                work.jobs.push_back(Job { key, canceled });
            }
        }
        if !work.jobs.is_empty() {
            self.pool.ready.notify_all();
        }
    }

    pub(super) fn invalidate(&mut self, path: &Path) {
        self.invalidate_paths(std::iter::once(path.to_owned()));
    }

    pub(super) fn invalidate_paths(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        let paths: BTreeSet<_> = paths.into_iter().collect();
        if paths.is_empty() {
            return;
        }
        let paths: BTreeSet<_> = paths
            .iter()
            .filter(|path| {
                !path
                    .ancestors()
                    .skip(1)
                    .any(|parent| paths.contains(parent))
            })
            .cloned()
            .collect();
        let affected = |path: &Path| path.ancestors().any(|parent| paths.contains(parent));
        self.textures.retain(|key, tex| {
            if affected(&key.path) {
                self.bytes -= tex.bytes;
                false
            } else {
                true
            }
        });
        self.pending.retain(|key, canceled| {
            if affected(&key.path) {
                canceled.store(true, Ordering::Release);
                false
            } else {
                true
            }
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        if self.urgent.len() + paths.len() > INVALIDATION_LIMIT {
            self.urgent.clear();
        }
        if paths.len() <= INVALIDATION_LIMIT {
            self.urgent
                .extend(paths.iter().cloned().map(|path| (path, deadline)));
        }
        let mut work = self.pool.work.lock().unwrap();
        work.jobs.retain(|job| !job.is_canceled());
        if work.invalidated.len() + paths.len() > INVALIDATION_LIMIT {
            // A single cache reset bounds memory during bulk writes.
            work.invalidated.clear();
            work.reset_disk = true;
        } else if !work.reset_disk {
            work.invalidated.extend(paths);
        }
        self.pool.ready.notify_all();
    }

    pub(super) fn clear_view(&mut self) {
        let mut work = self.pool.work.lock().unwrap();
        for (_, token) in self.pending.drain() {
            token.store(true, Ordering::Release);
        }
        work.jobs.clear();
        self.desired.clear();
        self.textures.clear();
        self.urgent.clear();
        self.bytes = 0;
    }
}

impl Drop for Thumbnails {
    fn drop(&mut self) {
        self.clear_view();
        self.pool.work.lock().unwrap().stopped = true;
        self.pool.ready.notify_all();
        let mut disk = self.disk.lock().unwrap();
        disk.apply_invalidations(&self.pool);
    }
}

fn worker(
    pool: &Pool,
    disk: &Mutex<DiskCache>,
    results: &SyncSender<(Job, Option<RgbaImage>)>,
    ctx: &egui::Context,
) {
    loop {
        let job = {
            let work = pool.work.lock().unwrap();
            let mut work = pool
                .ready
                .wait_while(work, |work| {
                    !work.stopped
                        && work.jobs.is_empty()
                        && work.invalidated.is_empty()
                        && !work.reset_disk
                })
                .unwrap();
            if work.stopped {
                return;
            }
            work.jobs.pop_front()
        };
        let Some(job) = job else {
            disk.lock().unwrap().apply_invalidations(pool);
            continue;
        };
        if job.is_canceled() {
            continue;
        }
        let rendered = std::panic::catch_unwind(|| load_job(&job, disk, pool)).unwrap_or_default();
        if !job.is_canceled() {
            if results.send((job, rendered)).is_err() {
                return;
            }
            ctx.request_repaint();
        }
    }
}

fn stamp(path: &Path) -> Option<FileStamp> {
    let metadata = fs::metadata(path).ok()?;
    metadata
        .is_file()
        .then(|| FileStamp::from_metadata(&metadata))
        .flatten()
}

fn load_job(job: &Job, disk: &Mutex<DiskCache>, pool: &Pool) -> Option<RgbaImage> {
    let key = &job.key;
    let initial = stamp(&key.path);
    let cached = {
        let mut disk = disk.lock().unwrap();
        disk.apply_invalidations(pool);
        if job.is_canceled() {
            return None;
        }
        initial.and_then(|stamp| disk.read(key, stamp))
    };
    if cached.is_some() && initial == stamp(&key.path) {
        return cached;
    }
    let (width, height) = key.size.dimensions();
    for attempt in 0..3 {
        if attempt != 0 {
            thread::sleep(Duration::from_millis(55));
        }
        if job.is_canceled() {
            return None;
        }
        let before = stamp(&key.path);
        if let Some(image) = preview::render(&key.path, width, height)
            && before == stamp(&key.path)
        {
            let mut disk = disk.lock().unwrap();
            disk.apply_invalidations(pool);
            if job.is_canceled() {
                return None;
            }
            if let Some(before) = before {
                disk.write(key, before, &image);
            }
            return Some(image);
        }
    }
    None
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Header {
    path: Vec<u16>,
    stamp: FileStamp,
    #[serde(default)]
    document_preview: u8,
}

fn document_preview_version(path: &Path) -> u8 {
    let extension = super::storage::extension(path);
    match extension.as_str() {
        "txt" | "md" => 2,
        _ => u8::from(super::office_thumbnail::supported(&extension)),
    }
}

struct DiskCache {
    root: PathBuf,
    entries: BTreeMap<PathBuf, (u64, SystemTime)>,
    bytes: u64,
    limit: u64,
    indexed: bool,
    enabled: bool,
}

impl DiskCache {
    fn new(root: PathBuf, limit: u64) -> Self {
        Self {
            root,
            entries: BTreeMap::new(),
            bytes: 0,
            limit,
            indexed: false,
            enabled: true,
        }
    }

    fn directory(&self, path: &Path) -> PathBuf {
        let mut directory = self.root.clone();
        for part in path.components() {
            let hash = part
                .as_os_str()
                .encode_wide()
                .fold(0xcbf29ce484222325u64, |value, unit| {
                    (value ^ u64::from(unit)).wrapping_mul(0x100000001b3)
                });
            directory.push(format!("{hash:016x}"));
        }
        directory
    }

    fn read(&mut self, key: &Key, stamp: FileStamp) -> Option<RgbaImage> {
        if !self.enabled {
            return None;
        }
        let mut file = BufReader::new(
            fs::File::open(self.directory(&key.path).join(key.size.filename())).ok()?,
        );
        if file.get_ref().metadata().ok()?.len() > MAX_ENTRY_BYTES {
            return None;
        }
        let mut length = [0; 4];
        file.read_exact(&mut length).ok()?;
        let length = u32::from_le_bytes(length);
        if u64::from(length) > MAX_HEADER_BYTES {
            return None;
        }
        let mut header = vec![0; length as usize];
        file.read_exact(&mut header).ok()?;
        let header: Header = serde_json::from_slice(&header).ok()?;
        if header.stamp != stamp
            || header.document_preview != document_preview_version(&key.path)
            || !key.path.as_os_str().encode_wide().eq(header.path)
        {
            return None;
        }
        let (width, height) = key.size.dimensions();
        let mut reader = image::ImageReader::with_format(file, image::ImageFormat::Png);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(width);
        limits.max_image_height = Some(height);
        limits.max_alloc = Some((width * height * 8) as u64);
        reader.limits(limits);
        Some(reader.decode().ok()?.into_rgba8())
    }

    fn write(&mut self, key: &Key, stamp: FileStamp, image: &RgbaImage) {
        if !self.enabled {
            return;
        }
        self.index();
        let directory = self.directory(&key.path);
        let path = directory.join(key.size.filename());
        let result = (|| {
            let header = serde_json::to_vec(&Header {
                path: key.path.as_os_str().encode_wide().collect(),
                stamp,
                document_preview: document_preview_version(&key.path),
            })
            .map_err(std::io::Error::other)?;
            fs::create_dir_all(&directory)?;
            let mut file = tempfile::NamedTempFile::new_in(&directory)?;
            file.write_all(&(header.len() as u32).to_le_bytes())?;
            file.write_all(&header)?;
            PngEncoder::new(file.as_file_mut())
                .write_image(
                    image.as_raw(),
                    image.width(),
                    image.height(),
                    image::ExtendedColorType::Rgba8,
                )
                .map_err(std::io::Error::other)?;
            let size = file.as_file().metadata()?.len();
            file.persist(&path)?;
            Ok::<_, std::io::Error>(size)
        })();
        if let Ok(size) = result {
            self.record(path, size, SystemTime::now());
            self.prune();
        }
    }

    fn record(&mut self, path: PathBuf, size: u64, written: SystemTime) {
        if let Some((old, _)) = self.entries.insert(path, (size, written)) {
            self.bytes -= old;
        }
        self.bytes += size;
    }

    fn index(&mut self) {
        if self.indexed {
            return;
        }
        self.indexed = true;
        for file in walkdir::WalkDir::new(&self.root)
            .follow_links(false)
            .into_iter()
            .flatten()
        {
            if file.file_type().is_file()
                && let Ok(metadata) = file.metadata()
            {
                self.record(
                    file.into_path(),
                    metadata.len(),
                    metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                );
            }
        }
        self.prune();
    }

    fn prune(&mut self) {
        if self.bytes <= self.limit && self.entries.len() <= DISK_ENTRIES {
            return;
        }
        let mut oldest: Vec<_> = self
            .entries
            .iter()
            .map(|(path, (_, written))| (*written, path.clone()))
            .collect();
        oldest.sort_unstable();
        for (_, path) in oldest {
            if self.bytes <= self.limit * 9 / 10 && self.entries.len() <= DISK_ENTRIES * 9 / 10 {
                break;
            }
            if fs::remove_file(&path).is_ok() || !path.exists() {
                self.bytes -= self.entries.remove(&path).unwrap().0;
                self.remove_empty_parents(&path);
            }
        }
    }

    fn remove_empty_parents(&self, path: &Path) {
        for parent in path
            .ancestors()
            .skip(1)
            .take_while(|parent| *parent != self.root)
        {
            if fs::remove_dir(parent).is_err() {
                break;
            }
        }
    }

    fn apply_invalidations(&mut self, pool: &Pool) {
        let (reset, paths) = {
            let mut work = pool.work.lock().unwrap();
            (
                std::mem::take(&mut work.reset_disk),
                std::mem::take(&mut work.invalidated),
            )
        };
        if reset {
            self.enabled &= remove_cache_tree(&self.root);
            self.entries.clear();
            self.bytes = 0;
            self.indexed = false;
        }
        for path in paths {
            let directory = self.directory(&path);
            self.enabled &= remove_cache_tree(&directory);
            let affected: Vec<_> = self
                .entries
                .range(directory.clone()..)
                .take_while(|(file, _)| file.starts_with(&directory))
                .map(|(file, _)| file.clone())
                .collect();
            for file in affected {
                self.bytes -= self.entries.remove(&file).unwrap().0;
            }
            self.remove_empty_parents(&directory);
        }
    }
}

fn remove_cache_tree(path: &Path) -> bool {
    match fs::remove_dir_all(path) {
        Ok(()) => true,
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_drag_image_uses_the_cached_item_thumbnail() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("drag-source.png");
        let pixels = RgbaImage::from_pixel(288, 144, image::Rgba([27, 116, 204, 255]));
        pixels.save(&path).unwrap();
        let ctx = egui::Context::default();
        let mut thumbnails = Thumbnails::new(directory.path(), &ctx);
        thumbnails.visible(path.clone(), Size::Detailed);
        thumbnails.submit();
        let deadline = Instant::now() + Duration::from_secs(5);
        let png = loop {
            thumbnails.begin_frame(&ctx);
            if let Some(png) = thumbnails.drag_image(&path) {
                break png;
            }
            assert!(Instant::now() < deadline, "the drag image never loaded");
            thread::sleep(Duration::from_millis(10));
        };
        let drag = image::load_from_memory(&png).unwrap().into_rgba8();
        assert_eq!(drag.dimensions(), (144, 72));
        assert_eq!(drag.get_pixel(64, 32), pixels.get_pixel(64, 32));
        thumbnails.invalidate(&path);
        assert!(thumbnails.drag_image(&path).is_none());
    }

    #[test]
    fn thumbnail_cache_refreshes_older_document_entries() {
        let directory = tempfile::tempdir().unwrap();
        let key = Key {
            path: directory.path().join("example.txt"),
            size: Size::Compact,
        };
        fs::write(&key.path, "Current text").unwrap();
        let fingerprint = stamp(&key.path).unwrap();
        let mut disk = DiskCache::new(directory.path().join("cache"), DISK_BYTES);
        let cached = RgbaImage::from_pixel(16, 16, image::Rgba([0, 0, 255, 255]));
        disk.write(&key, fingerprint, &cached);
        let path = disk.directory(&key.path).join(key.size.filename());
        let bytes = fs::read(&path).unwrap();
        let length = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
        let older = serde_json::to_vec(&serde_json::json!({
            "stamp": fingerprint,
            "path": key.path.as_os_str().encode_wide().collect::<Vec<_>>(),
        }))
        .unwrap();
        let mut old_entry = fs::File::create(&path).unwrap();
        old_entry
            .write_all(&(older.len() as u32).to_le_bytes())
            .unwrap();
        old_entry.write_all(&older).unwrap();
        old_entry.write_all(&bytes[4 + length..]).unwrap();
        drop(old_entry);

        let disk = Mutex::new(disk);
        let job = Job {
            key,
            canceled: Arc::new(AtomicBool::new(false)),
        };
        let fresh = load_job(&job, &disk, &Pool::default()).unwrap();
        assert_ne!(fresh, cached);
        assert_eq!(
            disk.lock().unwrap().read(&job.key, fingerprint),
            Some(fresh)
        );
    }

    #[test]
    fn reuses_disk_pixels_and_reloads_after_invalidation_and_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("sources");
        fs::create_dir(&source).unwrap();
        let key = Key {
            path: source.join("sample.png"),
            size: Size::Compact,
        };
        let red = RgbaImage::from_pixel(30, 20, image::Rgba([255, 0, 0, 255]));
        let blue = RgbaImage::from_pixel(30, 20, image::Rgba([0, 0, 255, 255]));
        red.save(&key.path).unwrap();
        let root = dir.path().join("cache");
        let pool = Pool::default();
        let mut cold = DiskCache::new(root.clone(), DISK_BYTES);
        let fingerprint = stamp(&key.path).unwrap();
        cold.write(&key, fingerprint, &blue);
        let entry = cold.directory(&key.path).join(key.size.filename());
        drop(cold);

        let warm = Mutex::new(DiskCache::new(root, DISK_BYTES));
        let job = Job {
            key,
            canceled: Arc::new(AtomicBool::new(false)),
        };
        assert_eq!(load_job(&job, &warm, &pool).unwrap(), blue);
        pool.work.lock().unwrap().invalidated.insert(source);
        assert_eq!(load_job(&job, &warm, &pool).unwrap(), red);

        fs::write(&entry, b"invalid cache").unwrap();
        assert_eq!(load_job(&job, &warm, &pool).unwrap(), red);
        let mut disk = warm.lock().unwrap();
        assert!(disk.read(&job.key, fingerprint).is_some());
        disk.limit = 1;
        disk.prune();
        assert!(!entry.exists());
        assert_eq!(disk.bytes, 0);
    }

    #[test]
    fn keeps_requests_bounded_and_moves_changed_visible_files_to_the_front() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut thumbnails = Thumbnails::new(dir.path(), &ctx);
        let changed = dir.path().join("changed.png");
        thumbnails.invalidate(&changed);
        for i in 0..100 {
            thumbnails.visible(dir.path().join(format!("{i}.png")), Size::Compact);
        }
        thumbnails.visible(changed.clone(), Size::Detailed);
        assert_eq!(thumbnails.desired.len(), QUEUE_LIMIT);
        thumbnails.submit();
        assert_eq!(thumbnails.pending.len(), QUEUE_LIMIT);
        let key = Key {
            path: changed.clone(),
            size: Size::Detailed,
        };
        let ticket = thumbnails.pending.get(&key).unwrap().clone();
        thumbnails.invalidate(&changed);
        assert!(ticket.load(Ordering::Acquire));
        assert!(!thumbnails.pending.contains_key(&key));
    }

    #[test]
    fn reopens_thumbnails_for_a_project_fixture() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("project");
        fs::create_dir(&source).unwrap();
        let fixture = RgbaImage::from_fn(1024, 768, |x, y| {
            image::Rgba([
                ((x * 3 + y) % 256) as u8,
                (y % 256) as u8,
                (x % 256) as u8,
                255,
            ])
        });
        let jobs: Vec<_> = (0..16)
            .map(|index| {
                let path = source.join(format!("image-{index}.png"));
                fixture.save(&path).unwrap();
                Job {
                    key: Key {
                        path,
                        size: Size::Detailed,
                    },
                    canceled: Arc::new(AtomicBool::new(false)),
                }
            })
            .collect();
        let pool = Pool::default();
        let root = dir.path().join("cache");
        let cold = Mutex::new(DiskCache::new(root.clone(), DISK_BYTES));
        let start = Instant::now();
        for job in &jobs {
            assert!(load_job(job, &cold, &pool).is_some());
        }
        let cold_elapsed = start.elapsed();
        assert_eq!(cold.lock().unwrap().entries.len(), jobs.len());
        drop(cold);

        let warm = Mutex::new(DiskCache::new(root, DISK_BYTES));
        let start = Instant::now();
        for job in &jobs {
            assert!(load_job(job, &warm, &pool).is_some());
        }
        let warm_elapsed = start.elapsed();
        assert!(
            !warm.lock().unwrap().indexed,
            "A warm load should skip regeneration"
        );
        eprintln!("16 detailed thumbnails: cold {cold_elapsed:?}, warm {warm_elapsed:?}");
    }
}
