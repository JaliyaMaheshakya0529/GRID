use super::{Grid, Project, design, egui, storage};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs, io,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
};

pub(super) const DIRECTORY: &str = "import-history";
const RECORD: &str = "batch.json";
const LOCK: &str = "active.lock";

#[derive(Serialize, Deserialize)]
struct BatchRecord {
    project: String,
    name: String,
    started: u64,
    total: usize,
    finished: bool,
    items: Vec<Item>,
}

#[derive(Serialize, Deserialize)]
struct Item {
    source: PathBuf,
    outcome: String,
    recovery: Option<Recovery>,
}

#[derive(Serialize, Deserialize)]
struct Recovery {
    destination: PathBuf,
    slot: usize,
    bytes: u64,
}

type Running = Arc<Mutex<HashSet<PathBuf>>>;

pub(super) struct Batch {
    directory: PathBuf,
    record: BatchRecord,
    running: Running,
    _lock: fs::File,
}

impl Batch {
    fn save(&self) -> io::Result<()> {
        storage::save(&self.directory.join(RECORD), &self.record)
    }

    pub(super) fn start_item(&mut self, source: &Path) -> io::Result<()> {
        self.record.items.push(Item {
            source: source.to_owned(),
            outcome: "Pending".into(),
            recovery: None,
        });
        self.save()
    }

    pub(super) fn backup(&mut self, existing: &Path, relative: PathBuf) -> io::Result<()> {
        let slot = self.record.items.len() - 1;
        let mut copy = tempfile::NamedTempFile::new_in(&self.directory)?;
        let bytes = io::copy(&mut fs::File::open(existing)?, copy.as_file_mut())?;
        copy.as_file().sync_all()?;
        let destination = backup_path(&self.directory, slot);
        copy.persist_noclobber(&destination)
            .map_err(|error| error.error)?;
        self.record.items[slot].recovery = Some(Recovery {
            destination: relative,
            slot,
            bytes,
        });
        if let Err(error) = self.save() {
            self.record.items[slot].recovery = None;
            let _ = fs::remove_file(destination);
            return Err(error);
        }
        Ok(())
    }

    pub(super) fn finish_item(&mut self, result: &io::Result<storage::Imported>) -> io::Result<()> {
        let Some(item) = self.record.items.last_mut() else {
            return Ok(());
        };
        use storage::Imported;
        item.outcome = match result {
            Ok(Imported::Added(path)) => format!("Added {}", path.display()),
            Ok(Imported::Existing(path)) => format!("Already present {}", path.display()),
            Ok(Imported::Replaced(path)) => format!("Replaced {}", path.display()),
            Ok(Imported::Ignored) => "Skipped".into(),
            Err(error) => format!("Failed: {error}"),
        };
        self.save()
    }

    pub(super) fn finish(&mut self) -> io::Result<()> {
        self.record.finished = true;
        self.save()
    }
}

impl Drop for Batch {
    fn drop(&mut self) {
        self.running.lock().unwrap().remove(&self.directory);
    }
}

pub(super) struct History {
    root: PathBuf,
    running: Running,
    pub(super) open: bool,
    confirm_clear: bool,
    message: String,
}

impl History {
    pub(super) fn open(data: &Path) -> Self {
        Self {
            root: data.join(DIRECTORY),
            running: Default::default(),
            open: false,
            confirm_clear: false,
            message: String::new(),
        }
    }

    pub(super) fn begin(&self, project: &Project, total: usize) -> io::Result<Batch> {
        fs::create_dir_all(&self.root)?;
        let directory = tempfile::Builder::new()
            .prefix("batch-")
            .tempdir_in(&self.root)?
            .keep();
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(directory.join(LOCK))?;
        lock.lock()?;
        let batch = Batch {
            directory,
            record: BatchRecord {
                project: project.id.clone(),
                name: project.name(),
                started: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs(),
                total,
                finished: false,
                items: Vec::new(),
            },
            running: self.running.clone(),
            _lock: lock,
        };
        batch.save()?;
        self.running.lock().unwrap().insert(batch.directory.clone());
        Ok(batch)
    }

    fn records(&self) -> io::Result<Vec<(PathBuf, BatchRecord)>> {
        let directories = match fs::read_dir(&self.root) {
            Ok(directories) => directories,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut records = Vec::new();
        for entry in directories {
            let entry = entry?;
            if !entry.file_type()?.is_dir()
                || !entry.file_name().to_string_lossy().starts_with("batch-")
            {
                continue;
            }
            let directory = entry.path();
            match fs::File::open(directory.join(RECORD)) {
                Ok(file) => records.push((
                    directory,
                    serde_json::from_reader(io::BufReader::new(file))?,
                )),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        records.sort_by(|(a, left), (b, right): &(PathBuf, BatchRecord)| {
            (right.started, b).cmp(&(left.started, a))
        });
        Ok(records)
    }

    fn clear(&self, records: &[(PathBuf, BatchRecord)]) -> io::Result<()> {
        let running = self.running.lock().unwrap();
        for (directory, batch) in records {
            if running.contains(directory) {
                continue;
            }
            let lock_path = directory.join(LOCK);
            let lock = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&lock_path)?;
            if lock.try_lock().is_err() {
                continue;
            }
            for recovery in batch.items.iter().filter_map(|item| item.recovery.as_ref()) {
                match fs::remove_file(backup_path(directory, recovery.slot)) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
            fs::remove_file(directory.join(RECORD))?;
            drop(lock);
            fs::remove_file(lock_path)?;
            fs::remove_dir(directory)?;
        }
        Ok(())
    }
}

fn backup_path(directory: &Path, slot: usize) -> PathBuf {
    directory.join(format!("previous-{slot}.file"))
}

fn batch_lock(directory: &Path) -> io::Result<fs::File> {
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(directory.join(LOCK))?;
    lock.try_lock().map_err(io::Error::other)?;
    Ok(lock)
}

fn restore(directory: &Path, recovery: &Recovery, project: &Project) -> io::Result<PathBuf> {
    let _lock = batch_lock(directory)?;
    if !recovery
        .destination
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(io::Error::other(
            "The recorded destination is outside the project.",
        ));
    }
    let root = project.root.canonicalize()?;
    let destination = root.join(&recovery.destination);
    let parent = destination
        .parent()
        .filter(|parent| parent.is_dir())
        .ok_or_else(|| io::Error::other("The destination folder is unavailable."))?;
    storage::ensure_folder(&root, parent)?;
    let mut staged = tempfile::Builder::new()
        .prefix(".grid-import-")
        .tempfile_in(parent)?;
    io::copy(
        &mut fs::File::open(backup_path(directory, recovery.slot))?,
        staged.as_file_mut(),
    )?;
    staged.as_file().sync_all()?;
    let stem = destination
        .file_stem()
        .ok_or_else(|| io::Error::other("Missing file name."))?;
    for index in 1.. {
        let mut name = stem.to_os_string();
        name.push(if index == 1 {
            " (restored)".into()
        } else {
            format!(" (restored {index})")
        });
        if let Some(extension) = destination.extension() {
            name.push(".");
            name.push(extension);
        }
        let candidate = parent.join(name);
        match staged.persist_noclobber(&candidate) {
            Ok(_) => return Ok(candidate),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => staged = error.file,
            Err(error) => return Err(error.error),
        }
    }
    unreachable!()
}

impl Grid {
    pub(super) fn show_import_history(&mut self) {
        self.import_history.open = true;
    }

    pub(super) fn import_history_dialog(&mut self, ctx: &egui::Context) {
        let history = &mut self.import_history;
        if !history.open {
            return;
        }
        let records = history.records();
        let running = history.running.lock().unwrap().clone();
        if !running.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(350));
        }
        let modal = egui::Modal::new("import-history".into())
            .frame(design::dialog_frame(self.theme))
            .show(ctx, |ui| {
                ui.set_width(520.0);
                if design::dialog_header(
                    ui,
                    self.theme,
                    "Import history",
                    "Close import history",
                    true,
                )
                .clicked()
                {
                    ui.close();
                }
                let batches = match &records {
                    Ok(batches) => batches,
                    Err(error) => {
                        ui.label(format!("Could not read import history: {error}"));
                        return;
                    }
                };
                if !history.message.is_empty() {
                    ui.label(&history.message);
                }
                if batches.is_empty() {
                    ui.label("No imports recorded.");
                    return;
                }
                let bytes: u64 = batches
                    .iter()
                    .flat_map(|(_, batch)| &batch.items)
                    .filter_map(|item| item.recovery.as_ref())
                    .map(|backup| backup.bytes)
                    .sum();
                ui.label(format!(
                    "Replacement copies use {:.1} MiB",
                    bytes as f64 / 1_048_576.0
                ));
                if history.confirm_clear {
                    ui.label(
                        "Clear completed and interrupted batches and their replacement copies?",
                    );
                    ui.horizontal(|ui| {
                        if ui.add(design::danger(self.theme, "Clear completed history")).clicked() {
                            history.message = match history.clear(batches) {
                                Ok(()) => "Cleared completed import history.".into(),
                                Err(error) => format!("Could not clear history: {error}"),
                            };
                            history.confirm_clear = false;
                        }
                        if ui.add(crate::design::secondary("Cancel")).clicked() {
                            history.confirm_clear = false;
                        }
                    });
                } else if ui
                    .add_enabled(
                        batches
                            .iter()
                            .any(|(directory, _)| !running.contains(directory)),
                        egui::Button::new("Clear completed history…"),
                    )
                    .clicked()
                {
                    history.confirm_clear = true;
                }
                egui::ScrollArea::vertical()
                    .max_height((ctx.content_rect().height() - 210.0).max(80.0))
                    .show(ui, |ui| {
                        for (directory, batch) in batches {
                            let active = running.contains(directory)
                                || (!batch.finished && batch_lock(directory).is_err());
                            let state = if active {
                                "Importing"
                            } else if batch.finished {
                                "Completed"
                            } else {
                                "Interrupted"
                            };
                            let processed = batch
                                .items
                                .iter()
                                .filter(|item| item.outcome != "Pending")
                                .count();
                            ui.push_id(directory, |ui| {
                                ui.collapsing(
                                    format!(
                                        "{} · {state} · {processed}/{}",
                                        batch.name, batch.total
                                    ),
                                    |ui| {
                                        for item in &batch.items {
                                            let outcome = if !active && item.outcome == "Pending" {
                                                "Interrupted"
                                            } else {
                                                &item.outcome
                                            };
                                            ui.label(format!(
                                                "{} — {outcome}",
                                                item.source.display()
                                            ));
                                            if let Some(recovery) = &item.recovery {
                                                let project = self
                                                    .settings
                                                    .projects
                                                    .iter()
                                                    .chain(&self.settings.detached_projects)
                                                    .find(|project| project.id == batch.project);
                                                if ui
                                                    .add_enabled(
                                                        !active && project.is_some(),
                                                        egui::Button::new("Restore previous copy"),
                                                    )
                                                    .clicked()
                                                    && let Some(project) = project
                                                {
                                                    history.message =
                                                        match restore(directory, recovery, project)
                                                        {
                                                            Ok(path) => format!(
                                                                "Restored {}",
                                                                path.display()
                                                            ),
                                                            Err(error) => format!(
                                                                "Could not restore file: {error}"
                                                            ),
                                                        };
                                                }
                                            }
                                        }
                                    },
                                );
                            });
                        }
                    });
            });
        if modal.should_close() {
            history.open = false;
            history.confirm_clear = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_replacement_retains_a_copy_across_history_reopen() -> io::Result<()> {
        let fixture = tempfile::tempdir()?;
        let root = fixture.path().join("project");
        fs::create_dir(&root)?;
        let project = Project {
            id: "project".into(),
            root: root.clone(),
            managed: false,
        };
        let file = root.join("example.txt");
        fs::write(&file, "original")?;
        let history = History::open(fixture.path());
        let mut batch = history.begin(&project, 1)?;
        batch.start_item(Path::new("incoming.txt"))?;
        batch.backup(&file, "example.txt".into())?;
        drop(batch);
        fs::write(&file, "incoming")?;
        let reopened = History::open(fixture.path());
        let records = reopened.records()?;
        let (directory, record) = &records[0];
        assert!(!record.finished);
        let backup = record.items[0].recovery.as_ref().unwrap();
        fs::write(root.join("example (restored).txt"), "someone else's copy")?;
        let restored = restore(directory, backup, &project)?;
        assert_eq!(
            restored,
            root.join("example (restored 2).txt").canonicalize()?
        );
        assert_eq!(fs::read_to_string(restored)?, "original");
        assert_eq!(fs::read_to_string(file)?, "incoming");
        reopened.clear(&records)?;
        assert!(reopened.records()?.is_empty());
        Ok(())
    }
}
