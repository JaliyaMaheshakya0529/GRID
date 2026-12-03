use super::{Grid, Path, PathBuf, Project, Receiver, design, egui, fs, mpsc};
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
    job: Option<Receiver<Result<(), String>>>,
    error: Option<String>,
}

impl Deletion {
    pub fn new(target: DeleteTarget) -> Self {
        Self {
            target,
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
        let modal = egui::Modal::new(egui::Id::new("delete-confirmation")).show(ctx, |ui| {
            ui.set_width(400.0);
            ui.label(design::heading(format!("Delete {kind}?"), 23.0));
            ui.label(egui::RichText::new(name.as_ref()).strong());
            ui.label(
                egui::RichText::new(path.display().to_string())
                    .small()
                    .color(design::MUTED),
            );
            ui.add_space(6.0);
            ui.label(if kind == "file" {
                "Windows will move this file to the Recycle Bin."
            } else {
                "Windows will move this folder and everything inside it to the Recycle Bin."
            });
            if let Some(error) = &state.error {
                ui.colored_label(design::DANGER, error);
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
                let confirm = ui
                    .add_enabled(!importing, design::danger("Move to Recycle Bin"))
                    .clicked();
                let cancel = ui.button("Cancel").clicked();
                (confirm, cancel)
            })
            .inner
        });

        if !busy && (modal.inner.1 || modal.should_close()) {
            return;
        }
        if modal.inner.0 {
            let target = state.target.clone();
            let protected: Vec<_> = self.settings.workspaces.iter()
                .flat_map(|workspace| std::iter::once(workspace.root.clone())
                    .chain(workspace.projects.iter()
                        .filter(|project| !matches!(&target, DeleteTarget::Project(current) if project.id == current.id))
                        .map(|project| project.root.clone())))
                .chain([self.data.clone()]).collect();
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

    fn finish_delete(&mut self, target: &DeleteTarget, ctx: &egui::Context) {
        let removed = target.path();
        if let DeleteTarget::Project(project) = target {
            for workspace in &mut self.settings.workspaces {
                workspace.projects.retain(|item| item.id != project.id);
                if workspace.active_project.as_ref() == Some(&project.id) {
                    workspace.active_project = None;
                }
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
                    self.wire_from = None;
                    self.edit_wire = None;
                    self.center_on = None;
                    self.thumbs.retain(|path, _| !path.starts_with(&removed));
                    if self
                        .thumbnail_worker
                        .as_ref()
                        .is_some_and(|(path, _)| path.starts_with(&removed))
                    {
                        self.thumbnail_worker = None;
                    }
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
        return Err(
            "This folder contains a registered workspace, another project, or Grid. data.".into(),
        );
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
