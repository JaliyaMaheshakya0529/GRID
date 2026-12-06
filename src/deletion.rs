use super::{Grid, Path, PathBuf, Project, Receiver, Theme, design, egui, fs, mpsc, storage};
use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
use windows::{
    Win32::{
        Foundation::HWND,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize, IBindCtx,
        },
        UI::Shell::{
            FOF_NOERRORUI, FOF_NOCONFIRMATION, FOFX_ADDUNDORECORD, FOFX_EARLYFAILURE,
            FOFX_RECYCLEONDELETE, FileOperation, IFileOperation, IFileOperationProgressSink,
            IShellItem, SHCreateItemFromParsingName,
        },
    },
    core::PCWSTR,
};

#[derive(Clone)]
pub enum DeleteTarget {
    Project(Project),
    Item {
        project: Project,
        path: PathBuf,
        folder: bool,
    },
}

impl DeleteTarget {
    fn kind(&self) -> &'static str {
        match self {
            Self::Project(_) => "project",
            Self::Item { folder: true, .. } => "folder",
            Self::Item { .. } => "file",
        }
    }

    fn path(&self) -> PathBuf {
        match self {
            Self::Project(project) => project.root.clone(),
            Self::Item { project, path, .. } => project.root.join(path),
        }
    }
}

pub struct Deletion {
    targets: Vec<DeleteTarget>,
    recycle: bool,
    completed: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    job: Option<Receiver<(usize, Option<String>)>>,
    error: Option<String>,
}

impl Deletion {
    pub fn menu(
        ui: &mut egui::Ui,
        theme: Theme,
        kind: &str,
        can_recycle: bool,
        target: impl FnOnce() -> DeleteTarget,
    ) -> Option<Self> {
        let recycle = if kind == "project"
            && design::menu_action(ui, theme, design::Icon::Hide, "Detach project") {
            false
        } else if can_recycle
            && design::menu_action(ui, theme, design::Icon::Trash, &format!("Delete {kind}"))
        {
            true
        } else {
            return None;
        };
        ui.close();
        Some(Self::new(target(), recycle))
    }

    pub(super) fn new(target: DeleteTarget, recycle: bool) -> Self {
        Self {
            targets: vec![target],
            recycle,
            completed: Default::default(),
            job: None,
            error: None,
        }
    }
}

impl Grid {
    pub(super) fn request_deletion(&mut self, request: Deletion) {
        if self.deletion.is_none() {
            self.deletion = Some(request);
        } else {
            self.status = "A deletion is already in progress.".into();
        }
    }

    pub(super) fn confirm_selected_files(&mut self) {
        self.confirm_selection_removal(true);
    }

    pub(super) fn confirm_selection_removal(&mut self, recycle: bool) {
        if self.deletion.is_some() { return; }
        let Some(active) = &self.active else { return };
        let targets: Vec<_> = active
            .layout
            .cards
            .iter()
            .filter(|card| (!recycle || card.present) && active.selection.contains(&card.id))
            .map(|card| DeleteTarget::Item {
                project: active.project.clone(),
                path: card.path.clone(),
                folder: false,
            })
            .collect();
        if !targets.is_empty() {
            self.deletion = Some(Deletion {
                targets,
                recycle,
                completed: Default::default(),
            job: None,
                error: None,
            });
        }
    }

    pub fn delete_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.deletion.take() else {
            return;
        };
        if let Some(result) = state.job.as_ref().and_then(|job| match job.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some((
                0,
                Some("The Windows operation stopped unexpectedly.".into()),
            )),
        }) {
            state.job = None;
            let (completed, error) = result;
            if completed > 0 {
                let removed: Vec<_> = state.targets.drain(..completed).collect();
                self.finish_delete(&removed, ctx);
            }
            if state.targets.is_empty() {
                return;
            }
            state.error = error;
        }

        if state.job.is_some() {
            let done = state.completed.load(std::sync::atomic::Ordering::Relaxed);
            let total = state.targets.len();
            egui::Area::new("recycle-progress".into()).order(egui::Order::Debug)
                .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-super::inspector::GUTTER, -68.)).show(ctx, |ui| {
                    design::floating_frame(self.theme).show(ui, |ui| {
                        ui.set_width((ctx.viewport_rect().width()-2.*super::inspector::GUTTER).clamp(100.,360.)-26.);
                        ui.label(format!("Moving to Recycle Bin · {done}/{total}"));
                        ui.add(egui::ProgressBar::new(done as f32 / total as f32).animate(true));
                    });
                });
            self.deletion = Some(state);
            return;
        }
        let target = &state.targets[0];
        let count = state.targets.len();
        let kind = target.kind();
        let path = target.path();
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy();
        let importing = !self.imports.is_empty() || !self.picker_import.is_empty();
        let theme = self.theme;
        let modal = egui::Modal::new(egui::Id::new("delete-confirmation")).area(egui::Modal::default_area(egui::Id::new("delete-confirmation")).fade_in(false))
            .frame(design::dialog_frame(theme))
            .show(ctx, |ui| {
            ui.set_width(386.0);
            let title = if count > 1 && !state.recycle {
                format!("Remove {count} files from GRID?")
            } else if count > 1 {
                format!("Delete {count} files?")
            } else if state.recycle {
                format!("Delete {kind}?")
            } else if kind == "project" {
                "Detach project?".into()
            } else {
                format!("Remove {kind} from GRID?")
            };
            let close = design::dialog_header(ui, theme, &title, "Close confirmation", true);
            egui::Frame::new().fill(theme.card).corner_radius(8)
                .inner_margin(egui::Margin::same(9))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    if count > 1 {
                        egui::ScrollArea::vertical().max_height(132.0).show_rows(ui, 20., count, |ui, rows| {
                            for index in rows {
                                if let DeleteTarget::Item { path, .. } = &state.targets[index] {
                                    let path = path.to_string_lossy();
                                    ui.add_sized([ui.available_width(), 20.], egui::Label::new(path.as_ref()).wrap())
                                        .on_hover_text(path.as_ref());
                                }
                            }
                        });
                    } else {
                        ui.label(egui::RichText::new(name.as_ref()).strong());
                        ui.label(egui::RichText::new(path.display().to_string()).small().color(theme.muted));
                    }
                });
            ui.add_space(4.0);
            ui.label(match (state.recycle, kind, count) {
                (true, "file", 1) => "Windows will move this file to the Recycle Bin.",
                (true, "file", _) => "Windows will move these files to the Recycle Bin.",
                (true, _, _) => "Windows will move this folder and everything inside it to the Recycle Bin.",
                (false, "file", n) if n > 1 => "The files stay on disk. GRID hides their cards and removes their connections.",
                (false, "file", _) => "The file stays on disk. GRID hides its card and removes its connections.",
                (false, "folder", _) => "The folder and its contents stay on disk. GRID hides the folder and removes the cards and connections inside it.",
                (false, _, _) => "The project folder stays on disk. You can add it back with Open existing folder.",
            });
            if let Some(error) = &state.error {
                ui.colored_label(theme.danger, error);
            }
            if importing {
                ui.label("Wait for file imports to finish.");
            }
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let button = if state.recycle {
                    design::danger(theme, "Move to Recycle Bin")
                } else {
                    design::danger(theme, "Detach project")
                };
                let confirm = ui.add_enabled(!importing, button).clicked();
                let cancel = ui.add(crate::design::secondary("Cancel")).clicked();
                (confirm, cancel || close.clicked())
            })
            .inner
        });

        if modal.inner.1 || modal.should_close() {
            return;
        }
        if modal.inner.0 {
            if matches!(target, DeleteTarget::Project(project) if self.active.as_ref().is_some_and(|active| active.project.id == project.id))
                && self.flush().is_err()
            {
                self.pending_transition = Some(super::project_recovery::Transition::Delete(state));
                return;
            }
            if !state.recycle {
                let removed = if count > 1 {
                    self.remove_selected_from_grid(&state.targets, ctx)
                } else {
                    self.remove_from_grid(target, ctx)
                };
                match removed {
                    Ok(()) => {
                        self.status = if count == 1 { format!("Removed {name} from GRID.") } else { format!("Removed {count} files from GRID.") };
                        return;
                    }
                    Err(error) => {
                        state.error = Some(error.to_string());
                        self.deletion = Some(state);
                        return;
                    }
                }
            }
            let targets = state.targets.clone();
            let protected: Vec<_> = self.settings.projects.iter()
                .chain(&self.settings.detached_projects)
                .filter(|project| !matches!(target, DeleteTarget::Project(current) if project.id == current.id))
                .map(|project| project.root.clone())
                .chain([self.data.clone()])
                .collect();
            let (sender, receiver) = mpsc::channel();
            let repaint = ctx.clone();
            let completed = state.completed.clone();
            completed.store(0, std::sync::atomic::Ordering::Relaxed);
            std::thread::spawn(move || {
                let result = recycle_targets(&targets, &protected, |done| {
                    completed.store(done, std::sync::atomic::Ordering::Relaxed);
                    repaint.request_repaint();
                });
                let _ = sender.send(result);
                repaint.request_repaint();
            });
            state.error = None;
            state.job = Some(receiver);
        }
        self.deletion = Some(state);
    }

    fn remove_selected_from_grid(&mut self, targets: &[DeleteTarget], ctx: &egui::Context) -> std::io::Result<()> {
        let active = self.active.as_mut().ok_or_else(|| std::io::Error::other("Open the project before removing files."))?;
        let mut paths = std::collections::HashSet::new();
        for target in targets {
            match target {
                DeleteTarget::Item { project, path, folder: false } if project.id == active.project.id => {
                    paths.insert(path.clone());
                }
                _ => return Err(std::io::Error::other("The file selection has changed.")),
            }
        }
        let mut layout = active.layout.clone();
        for path in &paths {
            layout.visibility.hide(path.clone());
        }
        layout.remove_matching(|path| paths.contains(path));
        storage::save(&self.data.join("layouts").join(format!("{}.json", active.project.id)), &layout)?;
        active.history.record_removal(&active.layout, &layout);
        active.layout = layout;
        active.refresh_indexes_after_removal(ctx);
        active.dirty_at = None;
        self.wire_gesture.cancel();
        self.center_on = None;
        self.thumbnails.invalidate_paths(paths.iter().map(|path| active.project.root.join(path)));
        Ok(())
    }

    fn remove_from_grid(
        &mut self,
        target: &DeleteTarget,
        ctx: &egui::Context,
    ) -> std::io::Result<()> {
        match target {
            DeleteTarget::Project(project) => {
                if self.active.as_ref().is_some_and(|active| active.project.id == project.id) {
                    self.flush()?;
                }
                let mut settings = self.settings.clone();
                settings.projects.retain(|item| item.id != project.id);
                let was_active = settings.active_project.as_ref() == Some(&project.id);
                if was_active {
                    settings.active_project = None;
                }
                settings.detached_projects.push(project.clone());
                storage::save(&self.data.join("settings.json"), &settings)?;
                self.settings = settings;
                self.forget_project_navigation(&project.id);
                if was_active {
                    self.switch_project(None, ctx);
                }
            }
            DeleteTarget::Item { project, path, .. } => {
                let active = self
                    .active
                    .as_mut()
                    .filter(|active| active.project.id == project.id)
                    .ok_or_else(|| {
                        std::io::Error::other("Open the project before removing this item.")
                    })?;
                let mut layout = active.layout.clone();
                layout.visibility.hide(path.clone());
                layout.remove_items(path);
                let layout_path = self
                    .data
                    .join("layouts")
                    .join(format!("{}.json", project.id));
                storage::save(&layout_path, &layout)?;
                active.history.record_removal(&active.layout, &layout);
                active.layout = layout;
                active.dirty_at = None;
                active.activity = true;
                active.refresh_after_removal(path, ctx);
                self.clear_removed_item_state(&project.root.join(path));
            }
        }
        Ok(())
    }

    fn clear_removed_item_state(&mut self, removed: &Path) {
        self.wire_gesture.cancel();
        self.center_on = None;
        self.thumbnails.invalidate(removed);
    }

    fn finish_delete(&mut self, targets: &[DeleteTarget], ctx: &egui::Context) {
        if targets.len() > 1 {
            let paths: Vec<_> = targets.iter().map(DeleteTarget::path).collect();
            if let Some(active) = &mut self.active {
                let relative: std::collections::HashSet<_> = paths
                    .iter()
                    .filter_map(|path| path.strip_prefix(&active.project.root).ok())
                    .collect();
                active
                    .layout
                    .remove_matching(|path| relative.contains(path));
                active.refresh_indexes_after_removal(ctx);
                active.mark_edited(ctx);
            }
            self.wire_gesture.cancel();
            self.center_on = None;
            self.thumbnails.invalidate_paths(paths);
            self.status = format!("Moved {} files to the Recycle Bin.", targets.len());
            return;
        }
        let target = &targets[0];
        let removed = target.path();
        if let DeleteTarget::Project(project) = target {
            self.forget_project_navigation(&project.id);
            self.settings.projects.retain(|item| item.id != project.id);
            if self.settings.active_project.as_ref() == Some(&project.id) {
                self.settings.active_project = None;
            }
            if self
                .active
                .as_ref()
                .is_some_and(|active| active.project.id == project.id)
            {
                self.switch_project(None, ctx);
            } else {
                self.save_settings();
            }
            self.project_histories.remove(&project.id);
        }
        if let Some(active) = &mut self.active {
            if let Ok(relative) = removed.strip_prefix(&active.project.root) {
                if !relative.as_os_str().is_empty() {
                    active.remove_items(relative, ctx);
                    self.clear_removed_item_state(&removed);
                }
            }
        }
        let name = removed.file_name().unwrap_or_default().to_string_lossy();
        self.status = format!("Moved {name} to the Recycle Bin.");
    }
}

fn recycle_targets(targets: &[DeleteTarget], protected: &[PathBuf], mut progress: impl FnMut(usize)) -> (usize, Option<String>) {
    let paths = targets
        .iter()
        .map(|target| validate(target, protected))
        .collect::<Result<Vec<_>, _>>();
    let paths = match paths {
        Ok(paths) => paths,
        Err(error) => return (0, Some(error)),
    };
    for (index, path) in paths.iter().enumerate() {
        if let Err(error) = recycle_in_helper(path) {
            return (index, Some(format!("{} — {error}", path.display())));
        }
        progress(index + 1);
    }
    (paths.len(), None)
}

fn recycle_in_helper(path: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
    let output =
        std::process::Command::new(std::env::current_exe().map_err(|error| error.to_string())?)
            .arg("--grid-recycle-helper")
            .arg(path)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|error| format!("Could not start Windows deletion: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let message = String::from_utf8_lossy(&output.stderr);
    let message = message.trim();
    if message.is_empty() {
        Err(format!(
            "Windows deletion stopped unexpectedly ({}).",
            output.status
        ))
    } else {
        Err(message.to_owned())
    }
}

pub(super) fn recycle_helper(path: &Path) -> Result<(), String> {
    let metadata =
        fs::symlink_metadata(path).map_err(|error| format!("Cannot access this item: {error}"))?;
    if !path.is_absolute() || path.parent().is_none() || metadata.file_attributes() & 0x400 != 0 {
        return Err("Select an existing local file or an ordinary folder.".into());
    }
    recycle(path, 0)
}

fn validate(target: &DeleteTarget, protected: &[PathBuf]) -> Result<PathBuf, String> {
    let path = target.path();
    let canonical = path
        .canonicalize()
        .map_err(|error| format!("Cannot access this item: {error}"))?;
    let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
    let is_folder = target.kind() != "file";
    if !path.is_absolute()
        || canonical.parent().is_none()
        || metadata.is_dir() != is_folder
        || metadata.file_attributes() & 0x400 != 0
    {
        return Err("Select an existing local file or an ordinary folder.".into());
    }
    if let DeleteTarget::Item { project, path, .. } = target {
        let root = project
            .root
            .canonicalize()
            .map_err(|error| error.to_string())?;
        if !path
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
            || canonical == root
            || !canonical.starts_with(&root)
        {
            return Err("This item is outside the project folder.".into());
        }
    }
    if protected
        .iter()
        .filter_map(|path| path.canonicalize().ok())
        .any(|path| path.starts_with(&canonical))
    {
        return Err("This folder contains another project or GRID data.".into());
    }
    Ok(path)
}

fn recycle(path: &Path, owner: isize) -> Result<(), String> {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // This guard exists only after a successful COM initialization on this thread.
            unsafe { CoUninitialize() };
        }
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let result = (|| -> windows::core::Result<bool> {
        // The dedicated worker owns its COM apartment and these interfaces never cross threads.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED)?;
            let _apartment = Apartment;
            let operation: IFileOperation =
                CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
            operation.SetOwnerWindow(HWND(owner))?;
            operation.SetOperationFlags(
                FOFX_RECYCLEONDELETE
                    | FOFX_ADDUNDORECORD
                    | FOF_NOCONFIRMATION
                    | FOF_NOERRORUI
                    | FOFX_EARLYFAILURE,
            )?;
            let item: IShellItem =
                SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None::<&IBindCtx>)?;
            operation.DeleteItem(&item, None::<&IFileOperationProgressSink>)?;
            operation.PerformOperations()?;
            Ok(operation.GetAnyOperationsAborted()?.as_bool())
        }
    })();
    match result {
        Ok(false) if matches!(fs::symlink_metadata(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound) => {
            Ok(())
        }
        Ok(_) => Err("Windows did not move the item to the Recycle Bin.".into()),
        Err(error) => Err(format!("Windows couldn't recycle this item: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delete_key_confirms_only_present_selected_files() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let ctx = egui::Context::default();
        let root = dir.path().join("project");
        fs::create_dir(&root)?;
        let mut grid = Grid::open(dir.path().join("data"), &ctx, std::time::Instant::now())?;
        grid.add_project(root.clone(), false, &ctx);
        let active = grid.active.as_mut().unwrap();
        for name in ["first.txt", "second.txt", "missing.txt", "unselected.txt"] {
            active.add_file(name.into(), None);
        }
        active.layout.cards[2].present = false;
        for index in 0..3 {
            active.select(active.layout.cards[index].id, true);
        }
        fs::write(root.join("first.txt"), "first")?;
        fs::write(root.join("second.txt"), "second")?;
        let _ = ctx.run(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::Delete,
                    physical_key: Some(egui::Key::Delete),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ctx| grid.canvas_edit_shortcuts(ctx),
        );
        let state = grid.deletion.take().unwrap();
        assert!(state.recycle && state.job.is_none());
        assert_eq!(
            state
                .targets
                .iter()
                .map(DeleteTarget::path)
                .collect::<Vec<_>>(),
            [root.join("first.txt"), root.join("second.txt")]
        );
        assert!(state.targets.iter().all(|target| target.path().is_file()));

        grid.confirm_selection_removal(false);
        let removal = grid.deletion.take().unwrap();
        assert!(!removal.recycle);
        grid.remove_selected_from_grid(&removal.targets, &ctx)?;
        let active = grid.active.as_ref().unwrap();
        for target in &state.targets {
            let path = target.path();
            assert!(path.is_file());
            let relative = path.strip_prefix(&root).unwrap();
            assert!(active.layout.is_hidden(relative));
            assert!(!active.by_path.contains_key(relative));
        }
        Ok(())
    }

    #[test]
    fn removes_items_from_grid_across_scans_and_reopens_the_detached_project() -> std::io::Result<()>
    {
        let temp = tempfile::tempdir()?;
        let data = temp.path().join("data");
        let workspace = temp.path().join("workspace");
        let root = workspace.join("project");
        fs::create_dir_all(root.join("assets/nested"))?;
        fs::write(root.join("loose.txt"), "loose file")?;
        fs::write(root.join("assets/nested/sample.txt"), "nested file")?;
        fs::write(root.join("visible.txt"), "visible file")?;
        let ctx = egui::Context::default();
        let open_grid = || Grid::open(data.clone(), &ctx, std::time::Instant::now());
        let mut grid = open_grid()?;

        grid.add_project(root.clone(), false, &ctx);
        let project = grid.active.as_ref().unwrap().project.clone();
        let wait_for_scan = |grid: &mut Grid| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            let active = grid.active.as_mut().unwrap();
            while active.pending_scan.is_some() || active.rescan_at.is_some() {
                assert!(std::time::Instant::now() < deadline, "Waiting for scan");
                active.update_files(&ctx);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        wait_for_scan(&mut grid);
        let active = grid.active.as_ref().unwrap();
        assert_eq!(
            active
                .by_path
                .keys()
                .map(PathBuf::as_path)
                .collect::<Vec<_>>(),
            [
                Path::new("assets/nested/sample.txt"),
                Path::new("loose.txt"),
                Path::new("visible.txt")
            ],
        );
        for (path, folder) in [("loose.txt", false), ("assets", true)] {
            grid.remove_from_grid(
                &DeleteTarget::Item {
                    project: project.clone(),
                    path: path.into(),
                    folder,
                },
                &ctx,
            )?;
        }
        wait_for_scan(&mut grid);
        assert_eq!(grid.active.as_ref().unwrap().layout.cards.len(), 1);
        assert!(grid.active.as_ref().unwrap().folders.is_empty());
        assert_eq!(fs::read_to_string(root.join("loose.txt"))?, "loose file");
        assert_eq!(
            fs::read_to_string(root.join("assets/nested/sample.txt"))?,
            "nested file"
        );

        grid.remove_from_grid(&DeleteTarget::Project(project.clone()), &ctx)?;
        drop(grid);
        let mut grid = open_grid()?;
        assert!(grid.settings.projects.is_empty());
        assert!(grid.active.is_none());
        grid.add_project(root, false, &ctx);
        wait_for_scan(&mut grid);
        let active = grid.active.as_ref().unwrap();
        assert_eq!(active.project.id, project.id);
        assert!(active.layout.is_hidden(Path::new("loose.txt")));
        assert!(
            active
                .layout
                .is_hidden(Path::new("assets/nested/sample.txt"))
        );
        assert_eq!(active.layout.cards[0].path, Path::new("visible.txt"));
        assert_eq!(active.layout.cards.len(), 1);
        assert!(active.folders.is_empty());
        Ok(())
    }

    #[test]
    fn validates_project_scope_and_protects_nested_projects() {
        let root = tempfile::tempdir().unwrap();
        let project = Project {
            id: "review".into(),
            root: root.path().join("Project"),
            managed: true,
        };
        let folder = project.root.join("assets");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("sample.txt"), "sample").unwrap();
        fs::write(root.path().join("outside.txt"), "outside").unwrap();
        let item = |path: &str, is_folder| DeleteTarget::Item {
            project: project.clone(),
            path: path.into(),
            folder: is_folder,
        };
        assert!(validate(&item("assets/sample.txt", false), &[]).is_ok());
        assert!(validate(&item("../outside.txt", false), &[]).is_err());
        assert!(validate(&item("assets", false), &[]).is_err());
        assert!(validate(&item("", true), &[]).is_err());
        assert!(validate(&DeleteTarget::Project(project.clone()), &[folder.clone()]).is_err());
        assert!(validate(&item("assets", true), &[folder]).is_err());
        assert!(validate(&DeleteTarget::Project(project), &[root.path().to_owned()]).is_ok());
        assert!(root.path().join("outside.txt").is_file());
    }

    #[test]
    #[ignore = "Moves generated fixtures to the Windows Recycle Bin"]
    fn recycles_disposable_windows_fixtures() {
        let workspace = tempfile::tempdir().unwrap();
        let project = Project {
            id: "recycle-test".into(),
            root: workspace.path().join("Grid test project"),
            managed: true,
        };
        let folder = project.root.join("Grid folder");
        fs::create_dir_all(&folder).unwrap();
        let file = project.root.join("Grid file.txt");
        fs::write(&file, "disposable test file").unwrap();
        fs::write(folder.join("nested.txt"), "disposable nested file").unwrap();
        for target in [
            DeleteTarget::Item {
                project: project.clone(),
                path: "Grid file.txt".into(),
                folder: false,
            },
            DeleteTarget::Item {
                project: project.clone(),
                path: "Grid folder".into(),
                folder: true,
            },
            DeleteTarget::Project(project.clone()),
        ] {
            let path = validate(&target, &[workspace.path().to_owned()]).unwrap();
            recycle(&path, 0).unwrap();
            assert!(!path.exists());
        }
        assert!(workspace.path().is_dir());
    }
}
