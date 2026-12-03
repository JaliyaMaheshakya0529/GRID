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
            FOF_WANTNUKEWARNING, FOFX_ADDUNDORECORD, FOFX_RECYCLEONDELETE, FileOperation,
            IFileOperation, IFileOperationProgressSink, IShellItem, SHCreateItemFromParsingName,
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
    target: DeleteTarget,
    recycle: bool,
    job: Option<Receiver<Result<(), String>>>,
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
        let recycle = if design::menu_action(ui, theme, design::Icon::Hide, "Remove from GRID…") {
            false
        } else if can_recycle
            && design::menu_action(ui, theme, design::Icon::Trash, &format!("Delete {kind}…"))
        {
            true
        } else {
            return None;
        };
        ui.close();
        Some(Self::new(target(), recycle))
    }

    fn new(target: DeleteTarget, recycle: bool) -> Self {
        Self {
            target,
            recycle,
            job: None,
            error: None,
        }
    }
}

impl Grid {
    pub fn delete_dialog(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(mut state) = self.deletion.take() else {
            return;
        };
        if let Some(result) = state.job.as_ref().and_then(|job| match job.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err("The Windows operation stopped unexpectedly.".into()))
            }
        }) {
            state.job = None;
            match result {
                Ok(()) => {
                    self.finish_delete(&state.target, ctx);
                    return;
                }
                Err(error) => state.error = Some(error),
            }
        }

        let busy = state.job.is_some();
        let kind = state.target.kind();
        let path = state.target.path();
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy();
        let importing = !self.imports.is_empty() || !self.picker_import.is_empty();
        let theme = self.theme;
        let modal = egui::Modal::new(egui::Id::new("delete-confirmation"))
            .frame(design::dialog_frame(theme))
            .show(ctx, |ui| {
            ui.set_width(386.0);
            let title = if state.recycle {
                format!("Delete {kind}?")
            } else {
                format!("Remove {kind} from GRID?")
            };
            let icon = if state.recycle { design::Icon::Trash } else { design::Icon::Hide };
            design::dialog_heading(ui, theme, &title, icon);
            egui::Frame::new().fill(theme.card).corner_radius(8)
                .inner_margin(egui::Margin::same(9))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(egui::RichText::new(name.as_ref()).strong());
                    ui.label(egui::RichText::new(path.display().to_string()).small().color(theme.muted));
                });
            ui.add_space(4.0);
            ui.label(match (state.recycle, kind) {
                (true, "file") => "Windows will move this file to the Recycle Bin.",
                (true, _) => "Windows will move this folder and everything inside it to the Recycle Bin.",
                (false, "file") => "The file stays on disk. GRID hides its card and removes its connections.",
                (false, "folder") => "The folder and its contents stay on disk. GRID hides the folder and removes the cards and connections inside it.",
                (false, _) => "The project folder stays on disk. You can add it back with Open existing folder.",
            });
            if let Some(error) = &state.error {
                ui.colored_label(theme.danger, error);
            }
            if busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Waiting for Windows…");
                });
                return (false, false);
            }
            if importing {
                ui.label("Wait for file imports to finish.");
            }
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let button = if state.recycle {
                    design::danger(theme, "Move to Recycle Bin")
                } else {
                    design::primary(theme, "Remove from GRID")
                };
                let confirm = ui.add_enabled(!importing, button).clicked();
                let cancel = ui.button("Cancel").clicked();
                (confirm, cancel)
            })
            .inner
        });

        if !busy && (modal.inner.1 || modal.should_close()) {
            return;
        }
        if modal.inner.0 {
            if !state.recycle {
                match self.remove_from_grid(&state.target, ctx) {
                    Ok(()) => {
                        self.status = format!("Removed {name} from GRID.");
                        return;
                    }
                    Err(error) => {
                        state.error = Some(error.to_string());
                        self.deletion = Some(state);
                        return;
                    }
                }
            }
            let target = state.target.clone();
            let protected: Vec<_> = self.settings.projects.iter()
                .chain(&self.settings.detached_projects)
                .filter(|project| !matches!(&target, DeleteTarget::Project(current) if project.id == current.id))
                .map(|project| project.root.clone())
                .chain([self.data.clone()])
                .collect();
            let hwnd = {
                use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                frame
                    .window_handle()
                    .ok()
                    .and_then(|handle| match handle.as_raw() {
                        RawWindowHandle::Win32(win) => Some(win.hwnd.get()),
                        _ => None,
                    })
                    .unwrap_or_default()
            };
            let (sender, receiver) = mpsc::channel();
            let repaint = ctx.clone();
            std::thread::spawn(move || {
                let result = validate(&target, &protected).and_then(|path| recycle(&path, hwnd));
                let _ = sender.send(result);
                repaint.request_repaint();
            });
            state.error = None;
            state.job = Some(receiver);
        }
        self.deletion = Some(state);
    }

    fn remove_from_grid(
        &mut self,
        target: &DeleteTarget,
        ctx: &egui::Context,
    ) -> std::io::Result<()> {
        match target {
            DeleteTarget::Project(project) => {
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
                layout.hidden_paths.insert(path.clone());
                layout.remove_items(path);
                let layout_path = self
                    .data
                    .join("layouts")
                    .join(format!("{}.json", project.id));
                storage::save(&layout_path, &layout)?;
                active.layout = layout;
                active.dirty_at = None;
                active.refresh_after_removal(path, ctx);
                self.clear_removed_item_state(&project.root.join(path));
            }
        }
        Ok(())
    }

    fn clear_removed_item_state(&mut self, removed: &Path) {
        self.wire_gesture.cancel();
        self.center_on = None;
        self.thumbs.retain(|path, _| !path.starts_with(removed));
        self.thumbnail_order
            .retain(|path| !path.starts_with(removed));
        if self
            .thumbnail_worker
            .as_ref()
            .is_some_and(|(path, _)| path.starts_with(removed))
        {
            self.thumbnail_worker = None;
        }
    }

    fn finish_delete(&mut self, target: &DeleteTarget, ctx: &egui::Context) {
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
                FOFX_RECYCLEONDELETE | FOFX_ADDUNDORECORD | FOF_WANTNUKEWARNING,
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
            while active.pending_scan.is_some() {
                assert!(std::time::Instant::now() < deadline, "Waiting for scan");
                active.update_files(&ctx);
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        wait_for_scan(&mut grid);
        assert_eq!(grid.active.as_ref().unwrap().layout.cards.len(), 3);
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
        assert_eq!(active.layout.hidden_paths.len(), 2);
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
