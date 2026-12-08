use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::{self, ErrorKind},
    path::{Component, Path, PathBuf},
    time::SystemTime,
};
use walkdir::WalkDir;

pub const FOLDERS: [&str; 8] = [
    "Images",
    "Video",
    "Audio",
    "Documents",
    "3D",
    "Design",
    "Archives",
    "Unsorted",
];
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct VirtualFolder {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden_key: Option<u64>,
    pub name: String,
    pub expanded: bool,
    pub members: HashSet<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import_category: Option<String>,
    /// World-space origin reserved for an explicitly created empty group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<[f32; 2]>,
}

pub const METADATA_TEMP_PREFIX: &str = ".grid-metadata-";

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub appearance: crate::theme::Mode,
    pub accent: [u8; 3],
    pub canvas_titles_only: bool,
    pub auto_rename_imports: bool,
    pub review_ai_names: bool,
    pub disable_import_groups: bool,
    pub version: u32,
    pub projects: Vec<Project>,
    pub active_project: Option<String>,
    pub detached_projects: Vec<Project>,
    #[serde(skip_serializing, rename = "workspaces")]
    legacy_workspaces: Vec<LegacyWorkspace>,
    #[serde(skip_serializing, rename = "active_workspace")]
    legacy_active_workspace: usize,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct LegacyWorkspace {
    projects: Vec<Project>,
    active_project: Option<String>,
}

impl Settings {
    pub fn migrate_projects(&mut self) {
        let mut workspaces = std::mem::take(&mut self.legacy_workspaces);
        if let Some(workspace) = workspaces.get(self.legacy_active_workspace) {
            self.active_project = workspace.active_project.clone();
            workspaces[..=self.legacy_active_workspace].rotate_right(1);
        }
        let mut roots: HashSet<_> = self
            .projects
            .iter()
            .map(|project| project.root.clone())
            .collect();
        for project in workspaces
            .into_iter()
            .flat_map(|workspace| workspace.projects)
        {
            if roots.insert(project.root.clone()) {
                self.projects.push(project);
            }
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub root: PathBuf,
    pub managed: bool,
}

impl Project {
    pub fn name(&self) -> String {
        self.root
            .file_name()
            .unwrap_or(self.root.as_os_str())
            .to_string_lossy()
            .into_owned()
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub cards: Vec<Card>,
    pub folders: Vec<VirtualFolder>,
    pub wires: Vec<Wire>,
    pub next_id: u64,
    pub pan: [f32; 2],
    pub zoom: Option<f32>,
    #[serde(skip_serializing_if = "HashSet::is_empty")]
    pub pending_import_groups: HashSet<PathBuf>,
    #[serde(flatten)]
    pub visibility: FileVisibility,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FileVisibility {
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(super) hidden_cards: std::collections::BTreeMap<PathBuf, HiddenCard>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) hidden_wires: Vec<Wire>,
    pub(super) hidden_paths: HashSet<PathBuf>,
    #[serde(skip_serializing_if = "HashSet::is_empty")]
    pub(super) forgotten: HashSet<PathBuf>,
    #[serde(skip_serializing_if = "HashSet::is_empty")]
    pub(super) restored_files: HashSet<PathBuf>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct HiddenCard {
    #[serde(default)]
    pub identity: Option<(u32, u64)>,
    pub card: Card,
    pub group: Option<u64>,
}

impl FileVisibility {
    pub fn is_hidden(&self, path: &Path) -> bool {
        !self.restored_files.contains(path)
            && path
                .ancestors()
                .any(|path| self.hidden_paths.contains(path))
    }

    pub fn hide(&mut self, path: PathBuf) {
        self.restored_files.retain(|file| !file.starts_with(&path));
        self.hidden_paths.insert(path);
    }

    pub fn restore_file(&mut self, path: &Path) -> bool {
        if !self.is_hidden(path) {
            return false;
        }
        self.hidden_paths.remove(path);
        if self.is_hidden(path) {
            self.restored_files.insert(path.to_owned());
        }
        true
    }

    pub fn has_restored_files_in(&self, path: &Path) -> bool {
        self.restored_files
            .iter()
            .any(|file| file.starts_with(path))
    }

    pub(super) fn keeps_group(&self, key: Option<u64>) -> bool {
        key.is_some_and(|key| self.hidden_cards.values().any(|card| card.group == Some(key)))
    }

    pub fn has_hidden_items(&self) -> bool {
        !self.hidden_paths.is_empty()
    }
}

impl Layout {
    pub fn is_hidden(&self, path: &Path) -> bool {
        self.visibility.is_hidden(path)
    }

    pub fn remove_items(&mut self, path: &Path) {
        self.remove_matching(|candidate| candidate.starts_with(path));
    }

    pub fn remove_matching(&mut self, matches: impl Fn(&Path) -> bool) {
        let mut removed = HashSet::new();
        self.cards.retain(|card| {
            if matches(&card.path) {
                removed.insert(card.id);
                false
            } else {
                true
            }
        });
        for folder in &mut self.folders {
            folder.members.retain(|id| !removed.contains(id));
        }
        self.wires
            .retain(|wire| !removed.contains(&wire.from) && !removed.contains(&wire.to));
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Card {
    #[serde(default)]
    pub identity: Option<(u32,u64)>,
    pub id: u64,
    pub path: PathBuf,
    pub point: [f32; 2],
    #[serde(skip)]
    pub present: bool,
    #[serde(skip)]
    pub stamp: Option<FileStamp>,
    #[serde(skip)]
    pub search_text: String,
}

impl Card {
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }

    pub fn search_key(path: &Path) -> String {
        path.to_string_lossy().to_lowercase()
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Wire {
    pub from: u64,
    pub to: u64,
    #[serde(default)]
    pub label: String,
}

impl Wire {
    pub fn other(&self, card: u64) -> Option<u64> {
        if self.from == card {
            Some(self.to)
        } else if self.to == card {
            Some(self.from)
        } else {
            None
        }
    }
}

pub fn matches_search(key: &str, query: &str) -> bool {
    query.split_whitespace().all(|word| key.contains(word))
}

pub fn load<T: serde::de::DeserializeOwned + Default>(path: &Path) -> io::Result<T> {
    match fs::File::open(path) {
        Ok(file) => serde_json::from_reader(io::BufReader::new(file)).map_err(io::Error::other),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(error),
    }
}

pub fn save<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Missing metadata directory"))?;
    fs::create_dir_all(parent)?;
    let mut temporary = tempfile::Builder::new()
        .prefix(METADATA_TEMP_PREFIX)
        .tempfile_in(parent)?;
    serde_json::to_writer(&mut temporary, value).map_err(io::Error::other)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|failure| failure.error)?;
    Ok(())
}

pub fn new_project(root: &Path, name: &str) -> io::Result<PathBuf> {
    let name = name.trim();
    let mut parts = Path::new(name).components();
    if !matches!(parts.next(), Some(Component::Normal(_)))
        || parts.next().is_some()
        || name.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*'])
        || name.ends_with('.')
        || name.chars().any(char::is_control)
    {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "Enter a valid Windows folder name",
        ));
    }
    let path = root.join(name);
    fs::create_dir(&path)?;
    Ok(path)
}

pub fn extension(path: &Path) -> String {
    path.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}

pub fn group_type(path: &Path) -> &'static str {
    match category(path) {
        "Video" => "Videos",
        "Unsorted" | "3D" | "Design" | "Archives" => "Other",
        category => category,
    }
}

pub fn category(path: &Path) -> &'static str {
    let extension = extension(path);
    if super::document_preview::office_format(&extension) {
        return "Documents";
    }
    match extension.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "tiff" | "tif" | "bmp" | "ico"
        | "avif" | "heic" | "heif" | "jxl" | "dng" | "tga" | "exr" | "hdr" | "qoi" | "svgz" => "Images",
        "mov" | "mp4" | "mkv" | "avi" | "webm" | "mxf" | "m4v" | "wmv" | "flv" | "mpeg" | "mpg" | "mts" | "m2ts" | "3gp" => "Video",
        "wav" | "mp3" | "aac" | "flac" | "ogg" | "m4a" | "aiff" | "aif" | "aifc" | "opus" | "wma" | "weba" | "mka" | "mid" | "midi" => "Audio",
        "pdf" | "doc" | "xls" | "ppt" | "odt" | "ods" | "odp" | "rtf" | "txt" | "md"
        | "markdown" | "csv" | "tsv" | "rst" => "Documents",
        "blend" | "fbx" | "obj" | "glb" | "gltf" | "stl" => "3D",
        "psd" | "psb" | "ai" | "aseprite" | "xcf" | "kra" => "Design",
        "zip" | "7z" | "rar" | "gz" | "tar" => "Archives",
        _ => "Unsorted",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileStamp {
    length: u64,
    modified: SystemTime,
    #[cfg(windows)]
    created: u64,
}

impl FileStamp {
    pub fn from_metadata(metadata: &fs::Metadata) -> Option<Self> {
        #[cfg(windows)]
        use std::os::windows::fs::MetadataExt;
        Some(Self {
            length: metadata.len(),
            modified: metadata.modified().ok()?,
            #[cfg(windows)]
            created: metadata.creation_time(),
        })
    }
}

pub struct Scan {
    pub files: Vec<PathBuf>,
    pub errors: usize,
}

pub fn scan(root: &Path) -> Scan {
    let snapshot = scan_scope(root, Path::new(""), &[]);
    Scan {
        files: snapshot.files.into_iter().map(|(path, _)| path).collect(),
        errors: snapshot.unreadable.len(),
    }
}

pub struct Snapshot {
    pub identities: std::collections::HashMap<PathBuf,(u32,u64)>,
    pub scope: PathBuf,
    pub files: Vec<(PathBuf, Option<FileStamp>)>,
    pub folders: Vec<PathBuf>,
    pub unreadable: Vec<PathBuf>,
    pub missing: bool,
}

pub fn ignored(path: &Path, excluded: &[PathBuf]) -> bool {
    excluded.iter().any(|prefix| path.starts_with(prefix))
        || path.components().any(|part| {
            let name = part.as_os_str().to_string_lossy();
            name.eq_ignore_ascii_case(".git")
                || name.eq_ignore_ascii_case("node_modules")
                || name.starts_with(".grid-import-")
                || name.starts_with(METADATA_TEMP_PREFIX)
        })
}

pub fn project_exclusions(root: &Path, data: &Path) -> Vec<PathBuf> {
    let Ok(data) = std::path::absolute(data) else {
        return Vec::new();
    };
    let Ok(root) = std::path::absolute(root) else {
        return Vec::new();
    };
    match data.strip_prefix(root) {
        Ok(relative) if relative.as_os_str().is_empty() => [
            "settings.json",
            "layouts",
            super::import_history::DIRECTORY,
            super::thumbnails::DIRECTORY,
            "theme.css",
        ]
        .into_iter()
        .map(PathBuf::from)
        .collect(),
        Ok(relative) => vec![relative.to_owned()],
        Err(_) => Vec::new(),
    }
}

pub fn scan_scope(root: &Path, scope: &Path, excluded: &[PathBuf]) -> Snapshot {
    let full_path = root.join(scope);
    let mut snapshot = Snapshot {
        identities: Default::default(),
        scope: scope.to_owned(),
        files: Vec::new(),
        folders: Vec::new(),
        unreadable: Vec::new(),
        missing: false,
    };
    if ignored(scope, excluded) {
        return snapshot;
    }
    match fs::symlink_metadata(&full_path) {
        Ok(metadata) if metadata.is_file() => {
            // Windows also resolves the old spelling after a case-only rename.
            // Never register that alias as a second file from a delayed event.
            if let Ok(actual) = full_path.canonicalize()
                && actual.file_name() != scope.file_name()
                && actual.file_name().zip(scope.file_name()).is_some_and(|(a,b)| a.eq_ignore_ascii_case(b))
            {
                snapshot.missing = true;
                return snapshot;
            }
            if let Some(id) = super::hidden_items::identity(&full_path) { snapshot.identities.insert(scope.to_owned(), id); }
            snapshot
                .files
                .push((scope.to_owned(), FileStamp::from_metadata(&metadata)));
            return snapshot;
        }
        Ok(metadata) if !metadata.is_dir() => return snapshot,
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {
            snapshot.missing = true;
            if scope.as_os_str().is_empty() {
                snapshot.unreadable.push(scope.to_owned());
            }
            return snapshot;
        }
        Err(_) => {
            snapshot.unreadable.push(scope.to_owned());
            return snapshot;
        }
    }
    if !scope.as_os_str().is_empty() {
        snapshot.folders.push(scope.to_owned());
    }
    for entry in WalkDir::new(&full_path)
        .min_depth(1)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            entry
                .path()
                .strip_prefix(root)
                .is_ok_and(|p| !ignored(p, excluded))
        })
    {
        match entry {
            Ok(entry) if entry.file_type().is_file() => {
                if let Ok(path) = entry.path().strip_prefix(root) {
                    let stamp = entry
                        .metadata()
                        .ok()
                        .as_ref()
                        .and_then(FileStamp::from_metadata);
                    if let Some(id) = super::hidden_items::identity(entry.path()) { snapshot.identities.insert(path.to_owned(), id); }
                    snapshot.files.push((path.to_owned(), stamp));
                }
            }
            Ok(entry) if entry.file_type().is_dir() => {
                if let Ok(path) = entry.path().strip_prefix(root) {
                    snapshot.folders.push(path.to_owned());
                }
            }
            Ok(_) => {}
            Err(error) => {
                let path = error
                    .path()
                    .and_then(|path| path.strip_prefix(root).ok())
                    .unwrap_or(scope);
                snapshot.unreadable.push(path.to_owned());
            }
        }
    }
    snapshot
        .files
        .sort_unstable_by(|left, right| left.0.cmp(&right.0));
    snapshot.folders.sort_unstable();
    snapshot
}

#[derive(Debug, PartialEq, Eq)]
pub enum Imported {
    Added(PathBuf),
    Existing(PathBuf),
    Replaced(PathBuf),
    Ignored,
}

#[cfg(test)]
pub fn import(project: &Project, source: &Path) -> io::Result<Imported> {
    import_file(project, source, None, None, |_| {})
}

#[cfg(test)]
pub fn copy_into_project(
    project: &Project,
    source: &Path,
    visibility: &FileVisibility,
) -> io::Result<Imported> {
    import_file(project, source, Some(visibility), None, |_| {})
}

pub(super) fn import_file(
    project: &Project,
    source: &Path,
    copy: Option<&FileVisibility>,
    name: Option<&std::ffi::OsStr>,
    progress: impl FnMut(f32),
) -> io::Result<Imported> {
    if !source.is_file() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "Drop individual files to import them",
        ));
    }
    let source = source.canonicalize()?;
    let root = project.root.canonicalize()?;
    let folder = match source.strip_prefix(&root) {
        Ok(existing) if copy.is_none_or(|visibility| visibility.is_hidden(existing)) => {
            return Ok(Imported::Existing(existing.to_owned()));
        }
        Ok(_) => source
            .parent()
            .ok_or_else(|| io::Error::other("Missing file directory"))?
            .to_owned(),
        Err(_) => root.clone(),
    };
    ensure_folder(&root, &folder)?;
    copy_to_folder(&root, &folder, &source, copy, name, progress)
}

// Old projects may have hidden cards in category folders. Reimporting the
// original restores that card at its saved location, including a missing copy.
pub(super) fn restore_legacy_import(
    root: &Path,
    managed: bool,
    source: &Path,
    visibility: &FileVisibility,
    progress: impl FnMut(f32),
) -> io::Result<Option<Imported>> {
    let Some(name) = source.file_name() else {
        return Ok(None);
    };
    let parent = if managed {
        PathBuf::new()
    } else {
        PathBuf::from("Imports")
    }
    .join(category(source));
    let relative = parent.join(name);
    if !visibility.is_hidden(&relative) {
        return Ok(None);
    }
    let dest = root.join(&relative);
    if dest.is_file() && identical_files(source, &dest)? {
        let actual = dest.canonicalize()?;
        if actual.strip_prefix(root).ok() == Some(relative.as_path()) {
            return Ok(Some(Imported::Existing(relative)));
        }
    } else if !dest.exists()
        && (visibility.hidden_paths.contains(&relative)
            || visibility.hidden_cards.contains_key(&relative))
    {
        let folder = root.join(parent);
        ensure_folder(root, &folder)?;
        return copy_to_folder(root, &folder, source, None, None, progress).map(Some);
    }
    Ok(None)
}

pub fn ensure_folder(root: &Path, folder: &Path) -> io::Result<()> {
    // Check every destination component before creating it. An existing link must
    // not redirect an import beyond the project folder.
    let relative_folder = folder.strip_prefix(&root).map_err(io::Error::other)?;
    let mut current = root.to_owned();
    for part in relative_folder {
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                use std::os::windows::fs::MetadataExt;
                const REPARSE_POINT: u32 = 0x400;
                if !metadata.is_dir() || metadata.file_attributes() & REPARSE_POINT != 0 {
                    return Err(io::Error::other(
                        "Import folder must be an ordinary directory",
                    ));
                }
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                if let Err(error) = fs::create_dir(&current) {
                    if error.kind() != ErrorKind::AlreadyExists {
                        return Err(error);
                    }
                    if !current.canonicalize()?.starts_with(&root) {
                        return Err(io::Error::other("Import folder is outside the project"));
                    }
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn copy_to_folder(
    root: &Path,
    folder: &Path,
    source: &Path,
    copy: Option<&FileVisibility>,
    name: Option<&std::ffi::OsStr>,
    mut progress: impl FnMut(f32),
) -> io::Result<Imported> {
    let mut staged: Option<tempfile::NamedTempFile> = None;
    let original = name
        .or_else(|| source.file_name())
        .ok_or_else(|| io::Error::other("Missing file name"))?;
    let named = Path::new(original);
    let stem = named.file_stem().unwrap_or(original);
    let mut counter = 1;
    loop {
        let mut name = original.to_os_string();
        if counter > 1 {
            name = stem.to_os_string();
            name.push(format!(" ({counter})"));
            if let Some(ext) = named.extension() {
                name.push(".");
                name.push(ext);
            }
        }
        let candidate = folder.join(name);
        match fs::symlink_metadata(&candidate) {
            Ok(_) => {
                let existing = candidate.canonicalize().ok();
                let input = staged.as_ref().map_or(source, |temp| temp.path());
                if let Some(relative) = existing
                    .as_deref()
                    .and_then(|path| path.strip_prefix(&root).ok())
                    && copy.is_none_or(|visibility| visibility.is_hidden(relative))
                    && identical_files(input, &candidate).unwrap_or(false)
                {
                    return Ok(Imported::Existing(relative.to_owned()));
                }
                counter += 1;
                continue;
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let temp = if let Some(temp) = staged.take() {
            temp
        } else {
            let mut input = fs::File::open(source)?;
            let mut temp = tempfile::Builder::new()
                .prefix(".grid-import-")
                .tempfile_in(&folder)?;
            copy_with_progress(&mut input, temp.as_file_mut(), &mut progress)?;
            temp.as_file().sync_all()?;
            temp
        };
        match temp.persist_noclobber(&candidate) {
            Ok(_) => {
                progress(1.);
                return candidate
                    .strip_prefix(&root)
                    .map(Path::to_path_buf)
                    .map(Imported::Added)
                    .map_err(io::Error::other);
            }
            Err(failure) if failure.error.kind() == ErrorKind::AlreadyExists => {
                staged = Some(failure.file);
            }
            Err(failure) => return Err(failure.error),
        }
    }
}

pub(super) fn copy_with_progress(
    input: &mut fs::File,
    output: &mut fs::File,
    mut progress: impl FnMut(f32),
) -> io::Result<()> {
    use std::io::{Read, Write};
    let length = input.metadata()?.len();
    progress(0.);
    let mut copied = 0_u64;
    let mut reported = 0;
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = match input.read(&mut buffer) {
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            result => result?,
        };
        if read == 0 {
            return Ok(());
        }
        output.write_all(&buffer[..read])?;
        copied += read as u64;
        let percent = (100 * u128::from(copied.min(length)) / u128::from(length.max(1))) as u8;
        if percent > reported && percent < 100 {
            reported = percent;
            progress(f32::from(percent) / 100.);
        }
    }
}

#[test]
fn import_reports_bytes_and_reaches_complete_when_the_copy_is_published() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("project");
    fs::create_dir(&root)?;
    let source = dir.path().join("cover.png");
    let bytes = vec![0xAB; 256 * 1024];
    fs::write(&source, &bytes)?;
    let project = Project { id: "copy-progress".into(), root, managed: false };
    let mut progress = Vec::new();
    let result = import_file(&project, &source, None, None, |value| progress.push(value))?;
    assert_eq!(progress, [0., 0.25, 0.5, 0.75, 1.]);
    let Imported::Added(path) = result else { panic!("expected a new file") };
    assert_eq!(fs::read(project.root.join(path))?, bytes);
    Ok(())
}

pub(super) fn identical_files(first: &Path, second: &Path) -> io::Result<bool> {
    use std::io::Read;
    use std::os::windows::fs::MetadataExt;
    let metadata = fs::symlink_metadata(second)?;
    if !metadata.is_file()
        || metadata.file_attributes() & 0x400 != 0
        || fs::metadata(first)?.len() != metadata.len()
    {
        return Ok(false);
    }
    let mut first = fs::File::open(first)?;
    let mut second = fs::File::open(second)?;
    let mut left = [0; 8192];
    let mut right = [0; 8192];
    let mut remaining = metadata.len();
    while remaining > 0 {
        let amount = remaining.min(left.len() as u64) as usize;
        first.read_exact(&mut left[..amount])?;
        second.read_exact(&mut right[..amount])?;
        if left[..amount] != right[..amount] {
            return Ok(false);
        }
        remaining -= amount as u64;
    }
    Ok(first.read(&mut left[..1])? == 0 && second.read(&mut right[..1])? == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasting_into_the_same_project_copies_instead_of_repositioning() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let project = Project {
            id: "copy".into(),
            root: directory.path().to_owned(),
            managed: false,
        };
        let source = project.root.join("note.txt");
        fs::write(&source, b"original")?;
        assert_eq!(
            import(&project, &source)?,
            Imported::Existing("note.txt".into())
        );
        assert_eq!(
            copy_into_project(&project, &source, &FileVisibility::default())?,
            Imported::Added("note (2).txt".into())
        );
        assert_eq!(
            fs::read(source)?,
            fs::read(project.root.join("note (2).txt"))?
        );
        Ok(())
    }

    #[test]
    fn merges_legacy_workspaces_and_preserves_the_active_project_id() {
        let project =
            |id: &str, root: &str| serde_json::json!({"id": id, "root": root, "managed": false});
        let mut settings: Settings = serde_json::from_value(serde_json::json!({
            "version": 1,
            "active_workspace": 1,
            "workspaces": [
                {"projects": [project("earlier", "Shared"), project("extra", "Extra")]},
                {"projects": [project("selected", "Shared")], "active_project": "selected"}
            ],
            "detached_projects": [project("detached", "Detached")]
        }))
        .unwrap();
        settings.migrate_projects();
        assert_eq!(settings.active_project.as_deref(), Some("selected"));
        assert_eq!(
            settings
                .projects
                .iter()
                .map(|project| project.id.as_str())
                .collect::<Vec<_>>(),
            ["selected", "extra"]
        );
        assert_eq!(settings.detached_projects[0].id, "detached");
        assert!(
            serde_json::to_value(&settings)
                .unwrap()
                .get("workspaces")
                .is_none()
        );
    }

    #[test]
    fn routes_imports_and_keeps_duplicate_names_without_moving_sources() -> io::Result<()> {
        let workspace = tempfile::tempdir()?;
        let downloads = tempfile::tempdir()?;
        let root = new_project(workspace.path(), "Launch")?;
        let project = Project {
            id: "demo".into(),
            root,
            managed: true,
        };
        assert_eq!(fs::read_dir(&project.root)?.count(), 0);
        for (name, folder) in [
            ("photo.PNG", "Images"),
            ("model.blend", "3D"),
            ("art.psd", "Design"),
            ("vector.ai", "Design"),
            ("files.zip", "Archives"),
            ("readme.md", "Documents"),
        ] {
            let source = downloads.path().join(name);
            fs::write(&source, name)?;
            assert_eq!(category(&source), folder);
            let path = PathBuf::from(name);
            assert_eq!(import(&project, &source)?, Imported::Added(path.clone()));
            assert_eq!(fs::read_to_string(project.root.join(path))?, name);
            assert!(source.is_file());
        }
        assert_eq!(
            import(&project, &downloads.path().join("photo.PNG"))?,
            Imported::Existing(PathBuf::from("photo.PNG"))
        );
        fs::write(downloads.path().join("photo.PNG"), b"PHOTO.png")?;
        assert_eq!(
            import(&project, &downloads.path().join("photo.PNG"))?,
            Imported::Added(PathBuf::from("photo (2).PNG"))
        );
        assert_eq!(
            import(&project, &downloads.path().join("photo.PNG"))?,
            Imported::Existing(PathBuf::from("photo (2).PNG"))
        );
        assert!(import(&project, &downloads.path().join("missing.PNG")).is_err());
        let Scan { files, errors, .. } = scan(&project.root);
        assert_eq!(files.len(), 7);
        assert_eq!(errors, 0);
        Ok(())
    }

    #[test]
    fn existing_project_imports_flat_and_preserves_existing_structure() -> io::Result<()> {
        let project_dir = tempfile::tempdir()?;
        let source_dir = tempfile::tempdir()?;
        fs::create_dir(project_dir.path().join("src"))?;
        let main = project_dir.path().join("src/main.rs");
        fs::write(&main, "fn main() {}")?;
        let project = Project {
            id: "existing".into(),
            root: project_dir.path().to_owned(),
            managed: false,
        };
        let Scan { files, .. } = scan(&project.root);
        assert_eq!(files, [Path::new("src").join("main.rs")]);
        assert!(!project.root.join("Imports").exists());
        assert_eq!(
            import(&project, &main)?,
            Imported::Existing(files[0].clone())
        );
        let source = source_dir.path().join("sample.png");
        fs::write(&source, b"sample")?;
        assert_eq!(
            import(&project, &source)?,
            Imported::Added(PathBuf::from("sample.png"))
        );
        assert_eq!(fs::read_to_string(main)?, "fn main() {}");
        assert!(new_project(project_dir.path(), "..").is_err());
        Ok(())
    }

    #[test]
    fn saves_and_replaces_layout_with_relationships() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("metadata/project.json");
        let mut layout = Layout::default();
        save(&file, &layout)?;
        layout.cards.push(Card {
            identity: None,
            id: 1,
            path: "Images/photo.png".into(),
            point: [12.0, 90.0],
            present: true,
            stamp: None,
            search_text: String::new(),
        });
        layout.wires.push(Wire {
            from: 1,
            to: 2,
            label: "Reference".into(),
        });
        save(&file, &layout)?;
        let restored: Layout = load(&file)?;
        assert_eq!(restored.cards[0].point, [12.0, 90.0]);
        assert_eq!(restored.wires[0].label, "Reference");
        assert!(matches_search(
            &Card::search_key(&restored.cards[0].path),
            "png photo"
        ));
        Ok(())
    }
}
