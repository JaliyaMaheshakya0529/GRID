use super::{Grid, Project, egui, storage};
use std::{
    fs, io,
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    sync::mpsc,
};

fn base(project: &Project) -> PathBuf {
    if project.managed {
        project.root.clone()
    } else {
        project.root.join("Imports")
    }
}

pub fn right_down() -> bool {
    use windows_sys::Win32::UI::{
        Input::KeyboardAndMouse::*,
        WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON},
    };
    unsafe {
        GetAsyncKeyState(i32::from(if GetSystemMetrics(SM_SWAPBUTTON) == 0 {
            VK_RBUTTON
        } else {
            VK_LBUTTON
        })) < 0
    }
}

pub fn move_item(
    project: &Project,
    source: &Path,
    rearrange: bool,
) -> io::Result<storage::Imported> {
    move_named_item(project, source, rearrange, None)
}

pub(super) fn move_named_item(
    project: &Project,
    source: &Path,
    rearrange: bool,
    name: Option<&std::ffi::OsStr>,
) -> io::Result<storage::Imported> {
    if fs::symlink_metadata(source)?.file_attributes() & 0x400 != 0 {
        return Err(io::Error::other("Move linked items in Explorer"));
    }
    let source = source.canonicalize()?;
    let root = project.root.canonicalize()?;
    if !rearrange && let Ok(relative) = source.strip_prefix(&root) {
        return Ok(storage::Imported::Existing(relative.to_owned()));
    }
    let folder = base(project).join(storage::category(&source));
    if root.starts_with(&source) {
        return Err(io::Error::other("Cannot move a folder inside itself"));
    }
    storage::ensure_folder(&project.root, &folder)?;
    publish_move(
        project,
        &source,
        &folder,
        name.or_else(|| source.file_name())
            .ok_or_else(|| io::Error::other("Missing file name"))?,
    )
}

pub fn copy_folder(project: &Project, source: &Path) -> io::Result<storage::Imported> {
    if fs::symlink_metadata(source)?.file_attributes() & 0x400 != 0 {
        return Err(io::Error::other("Cannot copy a linked folder"));
    }
    let source = source.canonicalize()?;
    let mut project = project.clone();
    project.root = project.root.canonicalize()?;
    if project.root.starts_with(&source) {
        return Err(io::Error::other("Cannot copy a folder into itself"));
    }
    let parent = if source.starts_with(&project.root) {
        source
            .parent()
            .ok_or_else(|| io::Error::other("Missing parent"))?
            .to_owned()
    } else {
        base(&project).join("Unsorted")
    };
    storage::ensure_folder(&project.root, &parent)?;
    let staging = tempfile::Builder::new()
        .prefix(".grid-import-")
        .tempdir_in(&parent)?;
    for entry in walkdir::WalkDir::new(&source).min_depth(1) {
        let entry = entry?;
        if entry.metadata()?.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("Folder contains linked items"));
        }
        let dest = staging.path().join(
            entry
                .path()
                .strip_prefix(&source)
                .map_err(io::Error::other)?,
        );
        if entry.file_type().is_dir() {
            fs::create_dir(dest)?;
        } else {
            fs::copy(entry.path(), dest)?;
        }
    }
    publish_move(
        &project,
        staging.path(),
        &parent,
        source
            .file_name()
            .ok_or_else(|| io::Error::other("Missing folder name"))?,
    )
}

fn publish_move(
    project: &Project,
    source: &Path,
    folder: &Path,
    name: &std::ffi::OsStr,
) -> io::Result<storage::Imported> {
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_COPY_ALLOWED, MoveFileExW};
    let named = Path::new(name);
    let wide = |p: &Path| {
        p.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    let src = wide(source);
    for n in 1.. {
        let mut dest = folder.join(name);
        if n > 1 {
            let mut unique = named.file_stem().unwrap_or(name).to_owned();
            unique.push(format!(" ({n})"));
            if let Some(ext) = named.extension() {
                unique.push(".");
                unique.push(ext);
            }
            dest.set_file_name(unique);
        }
        // Omitting REPLACE_EXISTING keeps concurrent imports from overwriting files.
        if unsafe { MoveFileExW(src.as_ptr(), wide(&dest).as_ptr(), MOVEFILE_COPY_ALLOWED) } != 0 {
            if source.exists() {
                return Err(io::Error::other(format!(
                    "Copied to {}, but source still exists",
                    dest.display()
                )));
            }
            return Ok(storage::Imported::Added(
                dest.strip_prefix(&project.root)
                    .map_err(io::Error::other)?
                    .to_owned(),
            ));
        }
        let error = io::Error::last_os_error();
        if !matches!(error.raw_os_error(), Some(80 | 183)) {
            return Err(error);
        }
    }
    unreachable!()
}

fn marker(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    match storage::extension(path).as_str() {
        "aep" | "aepx" | "aet" => Some("After Effects"),
        "prproj" | "pproj" | "prel" | "prprodset" => Some("Premiere Pro"),
        "drp" | "dra" | "drt" => Some("DaVinci Resolve"),
        "blend" | "uproject" | "unity" | "gltf" | "indd" | "als" | "rpp" | "flp" => {
            Some("linked asset")
        }
        "sln" | "slnx" | "csproj" | "vcxproj" | "xcodeproj" | "code-workspace" | "py" | "rs"
        | "js" | "jsx" | "ts" | "tsx" | "html" | "css" | "java" | "cpp" | "c" | "h" | "go"
        | "cs" | "php" | "rb" | "swift" | "kt" | "vue" | "svelte" | "dart" | "ipynb" => {
            Some("software")
        }
        _ => match name.as_str() {
            "project.db" | "resolve projects" => Some("DaVinci Resolve"),
            ".git" | ".hg" | ".svn" | ".idea" | ".vscode" | "node_modules" | "cargo.toml"
            | "package.json" | "pyproject.toml" | "go.mod" | "cmakelists.txt" | "makefile"
            | "requirements.txt" | "pom.xml" | "build.gradle" | "composer.json" | "gemfile"
            | "dockerfile" => Some("software"),
            _ => None,
        },
    }
}

#[derive(Default, PartialEq)]
struct Plan {
    files: Vec<PathBuf>,
    protected: Option<(&'static str, PathBuf)>,
}

fn inspect(root: &Path, excluded: &[PathBuf], categories: &Path) -> io::Result<Plan> {
    // A nested media or source folder can itself be part of a larger project.
    for parent in root.ancestors().skip(1).filter(|p| p.parent().is_some()) {
        for entry in fs::read_dir(parent)? {
            let path = entry?.path();
            // Loose scripts and user-wide editor settings aren't evidence that
            // every sibling directory belongs to the same software project.
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase();
            let software_root = matches!(
                name.as_str(),
                ".git"
                    | ".hg"
                    | ".svn"
                    | "cargo.toml"
                    | "package.json"
                    | "pyproject.toml"
                    | "go.mod"
                    | "pom.xml"
                    | "cmakelists.txt"
                    | "build.gradle"
                    | "composer.json"
            ) || matches!(
                storage::extension(&path).as_str(),
                "sln" | "slnx" | "csproj" | "vcxproj" | "xcodeproj"
            );
            if let Some(kind) = marker(&path).filter(|kind| *kind != "software" || software_root) {
                return Ok(Plan {
                    protected: Some((kind, path)),
                    files: Vec::new(),
                });
            }
        }
    }
    inspect_tree(root, excluded, categories)
}

fn inspect_tree(root: &Path, excluded: &[PathBuf], categories: &Path) -> io::Result<Plan> {
    let mut plan = Plan::default();
    for entry in walkdir::WalkDir::new(root).min_depth(1).follow_links(false) {
        let entry = entry?;
        let parent = entry.path().parent().unwrap();
        let bucket = parent.parent() == Some(categories)
            && storage::FOLDERS.iter().any(|name| {
                parent
                    .file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case(std::ffi::OsStr::new(name)))
            });
        if let Some(kind) = marker(entry.path())
            && !(kind == "linked asset" && (bucket || (categories == root && parent == root)))
        {
            plan.protected = Some((kind, entry.path().to_owned()));
            plan.files.clear();
            break;
        }
        if (entry.depth() == 1 || bucket)
            && !(bucket
                && parent
                    .file_name()
                    .unwrap()
                    .eq_ignore_ascii_case(std::ffi::OsStr::new(storage::category(entry.path()))))
            && !storage::ignored(
                entry.path().strip_prefix(root).map_err(io::Error::other)?,
                excluded,
            )
            && entry.file_type().is_file()
            && entry.metadata()?.file_attributes() & (0x400 | 2 | 4) == 0
            && !entry.file_name().to_string_lossy().starts_with('.')
        {
            plan.files.push(entry.into_path());
        }
    }
    plan.files.sort();
    Ok(plan)
}

pub struct Review {
    opening: bool,
    receiver: mpsc::Receiver<io::Result<Plan>>,
    plan: Option<io::Result<Plan>>,
    confirmed: Option<Plan>,
}

impl Grid {
    pub(super) fn review_organization(&mut self, opening: bool) {
        let Some(active) = &self.active else { return };
        let root = active.project.root.clone();
        let excluded = active.excluded.clone();
        let categories = base(&active.project);
        let (tx, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(inspect(&root, &excluded, &categories));
        });
        self.organization = Some(Review {
            opening,
            receiver,
            plan: None,
            confirmed: None,
        });
    }

    pub(super) fn organization_dialog(&mut self, ctx: &egui::Context) {
        if self.drop_choice.is_some() {
            let theme = self.theme;
            let count = self
                .drop_choice
                .as_ref()
                .map_or(0, |(paths, _)| paths.len());
            let modal = egui::Modal::new("drop-action".into())
                .frame(super::design::dialog_frame(theme))
                .show(ctx, |ui| {
                    ui.set_width(380.);
                    if super::design::dialog_header(
                        ui,
                        theme,
                        "Add to workspace",
                        "Cancel drop",
                        true,
                    )
                    .clicked()
                    {
                        ui.close();
                    }
                    ui.label(format!(
                        "Move or copy the {count} selected item(s) into this workspace."
                    ));
                    ui.add_space(8.);
                    ui.separator();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(super::design::primary(theme, "Move here")).clicked() {
                            return Some(true);
                        }
                        if ui.button("Copy here").clicked() {
                            return Some(false);
                        }
                        if ui.add(crate::design::secondary("Cancel")).clicked() {
                            ui.close();
                        }
                        None
                    })
                    .inner
                });
            if let Some(moving) = modal.inner {
                let (paths, point) = self.drop_choice.take().unwrap();
                self.move_import = moving;
                self.import_drop(paths, point, !moving, ctx);
            } else if modal.should_close() {
                self.drop_choice = None;
            }
        }
        let Some(mut review) = self.organization.take() else {
            return;
        };
        let Some(active) = &mut self.active else {
            return;
        };
        if review.plan.is_none() {
            match review.receiver.try_recv() {
                Ok(plan) => review.plan = Some(plan),
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(40))
                }
                Err(_) => {
                    review.plan = Some(Err(io::Error::other("Folder inspection interrupted")))
                }
            }
        }
        let validated = review.confirmed.is_some()
            && review.plan.as_ref().and_then(|r| r.as_ref().ok()) == review.confirmed.as_ref();
        let theme = self.theme;
        let modal = egui::Modal::new("organization".into())
            .frame(super::design::dialog_frame(theme))
            .show(ctx, |ui| {
                ui.set_width(500.);
                let title = if review.opening {
                    "Organize this folder"
                } else {
                    "Rearrange files on disk"
                };
                if super::design::dialog_header(ui, theme, title, "Close organization review", true)
                    .clicked()
                {
                    ui.close();
                }
                ui.add(
                    egui::Label::new(egui::RichText::new(active.project.name()).color(theme.muted))
                        .wrap(),
                )
                .on_hover_text(active.project.root.display().to_string());
                ui.add_space(8.);
                egui::Frame::new()
                    .fill(theme.panel.lerp_to_gamma(theme.danger, 0.10))
                    .stroke(egui::Stroke::new(
                        1.0_f32,
                        theme.border.lerp_to_gamma(theme.danger, 0.4),
                    ))
                    .corner_radius(8)
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.label(
                            egui::RichText::new("Moving files can break project links")
                                .strong()
                                .color(theme.danger),
                        );
                        ui.label("Check the proposed moves before changing file locations.");
                    });
                ui.add_space(8.);
                match &review.plan {
                    Some(Ok(plan)) => {
                        if let Some((kind, path)) = &plan.protected {
                            ui.label(
                                egui::RichText::new(format!("{kind} project files detected"))
                                    .strong(),
                            );
                            let marker = path
                                .strip_prefix(&active.project.root)
                                .unwrap_or(path)
                                .display()
                                .to_string();
                            ui.add(
                                egui::Label::new(egui::RichText::new(&marker).color(theme.muted))
                                    .wrap(),
                            )
                            .on_hover_text(&marker);
                            ui.label("Sorting is blocked to protect links in this project.");
                        } else if plan.files.is_empty() {
                            ui.label(egui::RichText::new("No files need sorting").strong());
                            ui.colored_label(
                                theme.muted,
                                "Files in custom subfolders keep their current locations.",
                            );
                        } else {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} files ready to move",
                                    plan.files.len()
                                ))
                                .strong(),
                            );
                            let base = base(&active.project);
                            egui::ScrollArea::vertical()
                                .max_height(210.)
                                .show(ui, |ui| {
                                    for file in &plan.files {
                                        let name = file
                                            .strip_prefix(&active.project.root)
                                            .unwrap_or(file)
                                            .to_string_lossy();
                                        let folder = base.join(storage::category(file));
                                        ui.horizontal(|ui| {
                                            ui.allocate_ui(egui::vec2(140., 19.), |ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        egui::RichText::new(
                                                            folder
                                                                .strip_prefix(&active.project.root)
                                                                .unwrap_or(&folder)
                                                                .display()
                                                                .to_string(),
                                                        )
                                                        .color(theme.muted),
                                                    )
                                                    .wrap(),
                                                )
                                                .on_hover_text(folder.display().to_string());
                                            });
                                            ui.add(egui::Label::new(name.as_ref()).wrap())
                                                .on_hover_text(file.display().to_string());
                                        });
                                    }
                                });
                        }
                    }
                    Some(Err(error)) => {
                        ui.label(format!("Could not inspect all project paths: {error}"));
                    }
                    None => {
                        ui.label("Checking for project files");
                    }
                }
                ui.add_space(8.);
                ui.separator();
                ui.add_space(4.);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(Ok(plan)) = &review.plan {
                        if plan.protected.is_none()
                            && !plan.files.is_empty()
                            && ui
                                .add(super::design::primary(theme, "Move listed files"))
                                .clicked()
                        {
                            return Some(true);
                        }
                    }
                    if review.opening && ui.button("Organize new imports only").clicked() {
                        return Some(false);
                    }
                    if ui.add(crate::design::danger(theme, "Close")).clicked() {
                        ui.close();
                    }
                    None
                })
                .inner
            });
        if modal.should_close() {
            return;
        }
        if modal.inner == Some(true) && !validated {
            self.review_organization(review.opening);
            self.organization.as_mut().unwrap().confirmed = review.plan.take().and_then(Result::ok);
            return;
        }
        if let Some(arrange) = modal.inner.or(validated.then_some(true)) {
            let result = (|| -> io::Result<usize> {
                for folder in storage::FOLDERS {
                    storage::ensure_folder(
                        &active.project.root,
                        &base(&active.project).join(folder),
                    )?;
                }
                let mut count = 0;
                if arrange {
                    for file in &review.plan.take().unwrap()?.files {
                        if !fs::symlink_metadata(file)?.is_file()
                            || file.canonicalize()?
                                != active.project.root.canonicalize()?.join(
                                    file.strip_prefix(&active.project.root)
                                        .map_err(io::Error::other)?,
                                )
                        {
                            return Err(io::Error::other("An item changed since the review"));
                        }
                        if let storage::Imported::Added(dest) =
                            move_item(&active.project, file, true)?
                        {
                            active.apply_rename(file, &active.project.root.join(dest));
                            active.mark_edited(ctx);
                            count += 1;
                        }
                    }
                }
                Ok(count)
            })();
            self.status = match result {
                Ok(n) => format!("Organized {n} existing files. Import folders are ready."),
                Err(e) => format!("Organization stopped: {e}"),
            };
            active.restart_scan(ctx);
        } else {
            self.organization = Some(review);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_protects_linked_projects_and_only_lists_loose_files() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        fs::create_dir(root.join("assets"))?;
        fs::write(root.join("loose.png"), "picture")?;
        fs::write(root.join("assets/clip.mov"), "clip")?;
        assert_eq!(
            inspect_tree(root, &[], &root.join("Imports"))?.files,
            vec![root.join("loose.png")]
        );
        for name in [
            "Cargo.toml",
            "package.json",
            "edit.prproj",
            "edit.aep",
            "project.db",
            "edit.drp",
        ] {
            let path = root.join("assets").join(name);
            fs::write(&path, "marker")?;
            let plan = inspect_tree(root, &[], &root.join("Imports"))?;
            assert!(plan.protected.is_some() && plan.files.is_empty());
            fs::remove_file(path)?;
        }
        Ok(())
    }

    #[test]
    fn rearrange_sorts_managed_buckets_on_disk_once() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let project = Project {
            id: "test".into(),
            root: root.to_owned(),
            managed: true,
        };
        for folder in ["Unsorted", "Images", "3D", "Custom"] {
            fs::create_dir(root.join(folder))?;
        }
        for file in [
            "Unsorted/report.xlsx",
            "Images/readme.txt",
            "3D/world.blend",
            "Custom/photo.png",
        ] {
            fs::write(root.join(file), file)?;
        }
        let plan = inspect_tree(root, &[], root)?;
        assert_eq!(plan.files.len(), 2);
        for file in plan.files {
            move_item(&project, &file, true)?;
        }
        assert_eq!(
            fs::read_to_string(root.join("Documents/report.xlsx"))?,
            "Unsorted/report.xlsx"
        );
        assert!(root.join("Documents/readme.txt").exists());
        assert!(root.join("Custom/photo.png").exists());
        assert!(inspect_tree(root, &[], root)?.files.is_empty());
        Ok(())
    }

    #[test]
    fn moves_and_folder_copies_preserve_collisions_and_relative_paths() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("workspace");
        fs::create_dir(&root)?;
        let project = Project {
            id: "test".into(),
            root: root.clone(),
            managed: false,
        };
        let file = dir.path().join("clip.mov");
        for contents in ["one", "two"] {
            fs::write(&file, contents)?;
            move_item(&project, &file, false)?;
            assert!(!file.exists());
        }
        assert_eq!(
            fs::read_to_string(root.join("Imports/Video/clip.mov"))?,
            "one"
        );
        assert_eq!(
            fs::read_to_string(root.join("Imports/Video/clip (2).mov"))?,
            "two"
        );
        let folder = dir.path().join("edit");
        fs::create_dir_all(folder.join("footage"))?;
        fs::write(folder.join("footage/clip.mov"), "clip")?;
        copy_folder(&project, &folder)?;
        copy_folder(&project, &folder)?;
        assert!(folder.join("footage/clip.mov").is_file());
        assert!(
            root.join("Imports/Unsorted/edit (2)/footage/clip.mov")
                .is_file()
        );
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub(super) enum Decision {
    Replace,
    Ignore,
    Both,
}

pub(super) fn replace_file(
    root: &Path,
    source: &Path,
    dest: &Path,
    moving: bool,
    mut progress: impl FnMut(f32),
) -> io::Result<()> {
    let folder = dest
        .parent()
        .ok_or_else(|| io::Error::other("Missing destination folder"))?;
    storage::ensure_folder(root, folder)?;
    if fs::symlink_metadata(dest)?.file_attributes() & 0x400 != 0 || !dest.is_file() {
        return Err(io::Error::other("Destination must be an ordinary file"));
    }
    if moving {
        if fs::symlink_metadata(source)?.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("Move linked items in Explorer"));
        }
        use windows_sys::Win32::Storage::FileSystem::{
            MOVEFILE_COPY_ALLOWED, MOVEFILE_REPLACE_EXISTING, MoveFileExW,
        };
        let wide = |p: &Path| {
            p.as_os_str()
                .encode_wide()
                .chain(Some(0))
                .collect::<Vec<_>>()
        };
        if unsafe {
            MoveFileExW(
                wide(source).as_ptr(),
                wide(dest).as_ptr(),
                MOVEFILE_COPY_ALLOWED | MOVEFILE_REPLACE_EXISTING,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if source.exists() {
            return Err(io::Error::other(
                "The destination was replaced, but the source could not be removed",
            ));
        }
    } else {
        let mut tmp = tempfile::Builder::new()
            .prefix(".grid-import-")
            .tempfile_in(folder)?;
        storage::copy_with_progress(&mut fs::File::open(source)?, tmp.as_file_mut(), &mut progress)?;
        tmp.as_file().sync_all()?;
        tmp.persist(dest)?;
        progress(1.);
    }
    Ok(())
}

impl Grid {
    pub(super) fn conflict_dialog(&mut self, ctx: &egui::Context) {
        let Some((source, dest)) = self
            .conflicts
            .lock()
            .unwrap()
            .front()
            .map(|(source, dest, _)| (source.clone(), dest.clone()))
        else {
            return;
        };
        let same_path = source == dest;
        let theme = self.theme;
        let modal = egui::Modal::new("file-conflict".into())
            .frame(super::design::dialog_frame(theme))
            .show(ctx, |ui| {
                ui.set_width(560.);
                if super::design::dialog_header(
                    ui,
                    theme,
                    "File already exists",
                    "Ignore incoming file",
                    true,
                )
                .clicked()
                {
                    ui.close();
                }
                ui.colored_label(
                    theme.muted,
                    if same_path {
                        "The incoming file is already in this workspace."
                    } else {
                        "Compare the files before choosing which to keep."
                    },
                );
                ui.add_space(10.);
                ui.columns(2, |columns| {
                    self.conflict_file_card(&mut columns[0], "Existing file", &dest);
                    self.conflict_file_card(&mut columns[1], "Incoming file", &source);
                });
                ui.add_space(10.);
                ui.separator();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(!same_path, super::design::danger(theme, "Replace existing"))
                        .on_hover_text("Use the incoming file in place of the existing file")
                        .clicked()
                    {
                        Some(Decision::Replace)
                    } else if ui
                        .button("Keep both")
                        .on_hover_text("Save the incoming file under a unique name")
                        .clicked()
                    {
                        Some(Decision::Both)
                    } else if ui
                        .add(super::design::primary(theme, "Ignore"))
                        .on_hover_text("Keep the existing file")
                        .clicked()
                    {
                        Some(Decision::Ignore)
                    } else {
                        None
                    }
                })
                .inner
            });
        if let Some(choice) = modal
            .inner
            .or_else(|| modal.should_close().then_some(Decision::Ignore))
            && let Some((_, _, sender)) = self.conflicts.lock().unwrap().pop_front()
        {
            let _ = sender.send(choice);
        }
    }

    fn conflict_file_card(&mut self, ui: &mut egui::Ui, label: &str, path: &Path) {
        let theme = self.theme;
        let texture = self
            .thumbnails
            .visible(path.to_path_buf(), super::ThumbnailSize::Preview);
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let full_path = path.display().to_string();
        let display_path = full_path.strip_prefix(r"\\?\").unwrap_or(&full_path);
        egui::Frame::new()
            .fill(theme.card)
            .stroke(egui::Stroke::new(1.0_f32, theme.border))
            .corner_radius(9)
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(egui::RichText::new(label).strong());
                let (bounds, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width(), 128.),
                    egui::Sense::hover(),
                );
                ui.painter().rect_filled(bounds, 6, theme.input);
                if let Some(texture) = texture {
                    super::preview::paint(ui.painter(), bounds.shrink(5.), &texture, 1., 0.);
                } else {
                    super::design::file_symbol(ui.painter(), bounds.center(), 38., theme.muted);
                }
                ui.add(egui::Label::new(egui::RichText::new(name).strong()).wrap())
                    .on_hover_text(display_path);
                if let Ok(metadata) = fs::metadata(path) {
                    ui.colored_label(theme.muted, format!("{} bytes", metadata.len()));
                }
                let folder = Path::new(display_path)
                    .parent()
                    .unwrap_or(Path::new(display_path));
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(folder.display().to_string())
                            .small()
                            .color(theme.muted),
                    )
                    .wrap(),
                )
                .on_hover_text(display_path);
            });
    }
}
