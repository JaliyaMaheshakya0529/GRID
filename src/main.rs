#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod deletion;
mod design;
use deletion::{DeleteTarget, Deletion};
mod storage;

use design::{ACCENT, BG, BORDER, CARD, MUTED, PANEL, TEXT};

use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, Vec2, pos2, vec2};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};
use storage::{Card, Layout, Project, Settings, Wire, Workspace};

const CARD_SIZE: Vec2 = vec2(195.0, 112.0);
const CELL: Vec2 = vec2(219.0, 136.0);
const PROJECT_FILE_VERSION: u32 = 1;

type ImportResult = (String, Vec<(PathBuf, std::io::Result<PathBuf>)>, [f32; 2]);

fn main() -> eframe::Result {
    if let Some(argument) = std::env::args_os().nth(1) {
        if argument == "--benchmark" {
            if let Some(folder) = std::env::args_os().nth(2) {
                benchmark(Path::new(&folder));
            } else {
                eprintln!("Usage: grid-desktop --benchmark PROJECT_FOLDER");
            }
            return Ok(());
        }
    }

    let startup = Instant::now();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(design::app_icon())
            .with_inner_size([1210.0, 690.0])
            .with_min_inner_size([750.0, 460.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Grid.",
        options,
        Box::new(move |cc| Ok(Box::new(Grid::new(&cc.egui_ctx, startup)?))),
    )
}

fn benchmark(folder: &Path) {
    let start = Instant::now();
    let storage::Scan { files, errors, .. } = storage::scan(folder);
    let scan_time = start.elapsed();
    let keys: Vec<_> = files.iter().map(|path| Card::search_key(path)).collect();
    let index_time = start.elapsed() - scan_time;
    let queries = ["png", "final", "design psd", "asset 049", "missing"];
    let start = Instant::now();
    let hits: usize = (0..20)
        .map(|_| {
            queries
                .iter()
                .map(|query| {
                    keys.iter()
                        .filter(|key| storage::matches_search(key, query))
                        .count()
                })
                .sum::<usize>()
        })
        .sum();
    let result = format!(
        "files={} scan_errors={errors} scan_ms={:.2} index_ms={:.2} mean_query_ms={:.2} matches={hits}",
        files.len(),
        scan_time.as_secs_f64() * 1000.0,
        index_time.as_secs_f64() * 1000.0,
        start.elapsed().as_secs_f64() * 1000.0 / 100.0
    );
    if let Some(path) = std::env::var_os("GRID_BENCHMARK_REPORT") {
        let _ = fs::write(path, &result);
    }
    println!("{result}");
}

struct CameraTransition {
    started: Instant,
    from_pan: Vec2,
    from_zoom: f32,
    to_pan: Vec2,
    to_zoom: f32,
}

struct Active {
    project: Project,
    layout: Layout,
    by_path: HashMap<PathBuf, usize>,
    by_id: HashMap<u64, usize>,
    selected: Option<u64>,
    watcher: Option<RecommendedWatcher>,
    events: Option<Receiver<notify::Result<Event>>>,
    pending_scan: Option<Receiver<storage::Scan>>,
    folders: Vec<PathBuf>,
    scan_again: bool,
    rescan_at: Option<Instant>,
    pending_rename: Option<PathBuf>,
    dirty_at: Option<Instant>,
    arrivals: HashMap<u64, Instant>,
    camera: Option<CameraTransition>,
}

impl Active {
    fn new(project: Project, mut layout: Layout, ctx: &egui::Context) -> Self {
        for card in &mut layout.cards {
            card.search_text = Card::search_key(&card.path);
        }
        layout.next_id = layout
            .next_id
            .max(layout.cards.iter().map(|c| c.id + 1).max().unwrap_or(1));
        let mut active = Self {
            project,
            layout,
            by_path: HashMap::new(),
            by_id: HashMap::new(),
            selected: None,
            watcher: None,
            events: None,
            pending_scan: None,
            folders: Vec::new(),
            scan_again: false,
            rescan_at: None,
            pending_rename: None,
            dirty_at: None,
            arrivals: HashMap::new(),
            camera: None,
        };
        active.reindex();
        let (sender, receiver) = mpsc::channel();
        let repaint = ctx.clone();
        let watcher = notify::recommended_watcher(move |event| {
            if sender.send(event).is_ok() {
                repaint.request_repaint();
            }
        });
        if let Ok(mut watcher) = watcher {
            if watcher
                .watch(&active.project.root, RecursiveMode::Recursive)
                .is_ok()
            {
                active.watcher = Some(watcher);
                active.events = Some(receiver);
            }
        }
        active.start_scan(ctx);
        active
    }

    fn reindex(&mut self) {
        self.by_path.clear();
        self.by_id.clear();
        for (index, card) in self.layout.cards.iter().enumerate() {
            self.by_path.insert(card.path.clone(), index);
            self.by_id.insert(card.id, index);
        }
    }

    fn start_scan(&mut self, ctx: &egui::Context) {
        if self.pending_scan.is_some() {
            self.scan_again = true;
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let root = self.project.root.clone();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let _ = sender.send(storage::scan(&root));
            repaint.request_repaint();
        });
        self.pending_scan = Some(receiver);
    }

    fn mark_dirty(&mut self, ctx: &egui::Context) {
        self.dirty_at = Some(Instant::now() + Duration::from_millis(350));
        ctx.request_repaint_after(Duration::from_millis(350));
    }

    fn add_file(&mut self, path: PathBuf, point: Option<[f32; 2]>) {
        if let Some(index) = self.by_path.get(&path) {
            let card = &mut self.layout.cards[*index];
            card.present = true;
            if let Some(point) = point {
                card.point = point;
                self.selected = Some(card.id);
            }
            return;
        }
        let index = self.layout.cards.len();
        let id = self.layout.next_id;
        self.layout.next_id += 1;
        let default_point = [
            20.0 + (index % 6) as f32 * CELL.x,
            20.0 + (index / 6) as f32 * CELL.y,
        ];
        self.layout.cards.push(Card {
            id,
            search_text: Card::search_key(&path),
            path: path.clone(),
            point: point.unwrap_or(default_point),
            present: true,
        });
        self.by_path.insert(path, index);
        self.by_id.insert(id, index);
        if point.is_some() {
            self.selected = Some(id);
        }
    }

    fn apply_rename(&mut self, old: &Path, new: &Path) -> bool {
        let (Ok(old), Ok(new)) = (
            old.strip_prefix(&self.project.root),
            new.strip_prefix(&self.project.root),
        ) else {
            return false;
        };
        if old == new || old.as_os_str().is_empty() || new.as_os_str().is_empty() {
            return false;
        }
        let changes: Vec<_> = if let Some(&index) = self.by_path.get(old) {
            vec![(index, new.to_owned())]
        } else {
            self.layout
                .cards
                .iter()
                .enumerate()
                .filter_map(|(index, card)| {
                    let suffix = card.path.strip_prefix(old).ok()?;
                    Some((index, new.join(suffix)))
                })
                .collect()
        };
        let mut changed = false;
        for (index, path) in changes {
            if self.by_path.contains_key(&path) {
                continue;
            }
            let card = &mut self.layout.cards[index];
            self.by_path.remove(&card.path);
            self.by_path.insert(path.clone(), index);
            card.search_text = Card::search_key(&path);
            card.path = path;
            changed = true;
        }
        changed
    }

    fn update_files(&mut self, ctx: &egui::Context) -> Option<String> {
        use notify::{
            EventKind,
            event::{ModifyKind, RenameMode},
        };
        let events: Vec<_> = self
            .events
            .as_ref()
            .map(|events| events.try_iter().collect())
            .unwrap_or_default();
        let mut changed = false;
        for event in events {
            match event {
                Ok(event) => match (event.kind, event.paths.as_slice()) {
                    (EventKind::Access(_), _) => continue,
                    (EventKind::Modify(ModifyKind::Name(RenameMode::Both)), [old, new]) => {
                        self.pending_rename = None;
                        changed |= self.apply_rename(old, new);
                    }
                    (EventKind::Modify(ModifyKind::Name(RenameMode::From)), [old]) => {
                        self.pending_rename = Some(old.clone());
                    }
                    (EventKind::Modify(ModifyKind::Name(RenameMode::To)), [new]) => {
                        if let Some(old) = self.pending_rename.take() {
                            changed |= self.apply_rename(&old, new);
                        }
                    }
                    _ => self.pending_rename = None,
                },
                Err(_) => self.pending_rename = None,
            }
            self.rescan_at = Some(Instant::now() + Duration::from_millis(160));
            ctx.request_repaint_after(Duration::from_millis(160));
        }

        if changed {
            self.mark_dirty(ctx);
        }
        if self.rescan_at.is_some_and(|when| Instant::now() >= when) {
            self.rescan_at = None;
            self.pending_rename = None;
            self.start_scan(ctx);
        }
        if let Some(storage::Scan {
            files,
            folders,
            errors,
        }) = self
            .pending_scan
            .as_ref()
            .and_then(|scan| scan.try_recv().ok())
        {
            self.pending_scan = None;
            for card in &mut self.layout.cards {
                card.present = false;
            }
            let old_len = self.layout.cards.len();
            self.folders = folders;
            for path in files {
                self.add_file(path, None);
            }
            if old_len != self.layout.cards.len() {
                self.mark_dirty(ctx);
            }
            if std::mem::take(&mut self.scan_again) {
                self.start_scan(ctx);
            }
            if errors > 0 {
                return Some(format!(
                    "{errors} locations could not be read. Try Refresh after checking access."
                ));
            }
        }
        None
    }

    fn remove_items(&mut self, relative: &Path, ctx: &egui::Context) {
        let removed: HashSet<_> = self
            .layout
            .cards
            .iter()
            .filter(|card| card.path.starts_with(relative))
            .map(|card| card.id)
            .collect();
        self.layout.cards.retain(|card| !removed.contains(&card.id));
        self.layout
            .wires
            .retain(|wire| !removed.contains(&wire.from) && !removed.contains(&wire.to));
        self.folders.retain(|folder| !folder.starts_with(relative));
        if self.selected.is_some_and(|id| removed.contains(&id)) {
            self.selected = None;
        }
        self.reindex();
        // Ignore any scan that started before the Shell operation completed.
        self.pending_scan = None;
        self.start_scan(ctx);
        self.mark_dirty(ctx);
    }

    fn selected(&self) -> Option<&Card> {
        self.selected
            .and_then(|id| self.by_id.get(&id))
            .map(|&i| &self.layout.cards[i])
    }

    fn wire(&mut self, from: u64, to: u64, label: String, ctx: &egui::Context) {
        if from != to && self.by_id.contains_key(&from) && self.by_id.contains_key(&to) {
            if let Some(wire) = self
                .layout
                .wires
                .iter_mut()
                .find(|wire| wire.from == from && wire.to == to)
            {
                wire.label = label;
            } else {
                self.layout.wires.push(Wire { from, to, label });
            }
            self.mark_dirty(ctx);
        }
    }
}

struct Grid {
    data: PathBuf,
    settings: Settings,
    active: Option<Active>,
    sidebar: bool,
    project_query: String,
    file_query: String,
    list: bool,
    folder_view: bool,
    deletion: Option<Deletion>,
    search: bool,
    focus_search: bool,
    center_on: Option<u64>,
    picker_import: Vec<PathBuf>,
    new_name: Option<String>,
    wire_from: Option<u64>,
    edit_wire: Option<(u64, u64, String)>,
    status: String,
    imports: Vec<Receiver<ImportResult>>,
    thumbs: HashMap<PathBuf, Option<egui::TextureHandle>>,
    thumbnail_worker: Option<(PathBuf, Receiver<Option<egui::ColorImage>>)>,
    startup: Option<Instant>,
}

impl Grid {
    fn new(ctx: &egui::Context, startup: Instant) -> std::io::Result<Self> {
        let data = std::env::var_os("GRID_DATA_DIR")
            .or_else(|| {
                std::env::var_os("LOCALAPPDATA")
                    .map(|dir| PathBuf::from(dir).join("GridDesktop").into_os_string())
            })
            .map(PathBuf::from)
            .ok_or_else(|| std::io::Error::other("Missing LOCALAPPDATA"))?;
        let mut settings: Settings = storage::load(&data.join("settings.json"))?;
        if settings.version > PROJECT_FILE_VERSION {
            return Err(std::io::Error::other(
                "This Grid. data was created by a newer version",
            ));
        }
        settings.version = PROJECT_FILE_VERSION;
        design::apply(ctx);

        let mut grid = Self {
            data,
            settings,
            active: None,
            sidebar: true,
            project_query: String::new(),
            file_query: String::new(),
            list: false,
            folder_view: false,
            deletion: None,
            search: false,
            focus_search: false,
            center_on: None,
            picker_import: Vec::new(),
            new_name: None,
            wire_from: None,
            edit_wire: None,
            status: String::new(),
            imports: Vec::new(),
            thumbs: HashMap::new(),
            thumbnail_worker: None,
            startup: Some(startup),
        };
        grid.restore(ctx);
        Ok(grid)
    }

    fn workspace(&self) -> Option<&Workspace> {
        self.settings.workspaces.get(self.settings.active_workspace)
    }

    fn save_settings(&mut self) {
        if let Err(error) = storage::save(&self.data.join("settings.json"), &self.settings) {
            self.status = format!("Could not save settings: {error}");
        }
    }

    fn flush(&mut self) {
        let Some(active) = &mut self.active else {
            return;
        };
        if active.dirty_at.take().is_some() {
            let path = self
                .data
                .join("layouts")
                .join(format!("{}.json", active.project.id));
            if let Err(error) = storage::save(&path, &active.layout) {
                self.status = format!("Could not save canvas: {error}");
                active.dirty_at = Some(Instant::now() + Duration::from_secs(15));
            }
        }
    }

    fn restore(&mut self, ctx: &egui::Context) {
        let project = self
            .workspace()
            .and_then(|ws| {
                ws.projects
                    .iter()
                    .find(|p| Some(&p.id) == ws.active_project.as_ref())
            })
            .cloned();
        self.switch_project(project, ctx);
    }

    fn switch_project(&mut self, project: Option<Project>, ctx: &egui::Context) {
        if self.active.as_ref().map(|a| &a.project.id) == project.as_ref().map(|p| &p.id) {
            return;
        }
        self.flush();
        self.active = None;
        self.center_on = None;
        self.wire_from = None;
        self.edit_wire = None;
        self.file_query.clear();
        self.picker_import.clear();
        self.search = false;
        self.thumbs.clear();
        self.thumbnail_worker = None;
        if let Some(ws) = self
            .settings
            .workspaces
            .get_mut(self.settings.active_workspace)
        {
            ws.active_project = project.as_ref().map(|p| p.id.clone());
        }
        if let Some(project) = project {
            let layout_path = self
                .data
                .join("layouts")
                .join(format!("{}.json", project.id));
            match storage::load(&layout_path) {
                Ok(layout) => {
                    if project.root.is_dir() {
                        self.status.clear();
                    } else {
                        self.status =
                            "Project folder is unavailable. Reconnect it, then choose Refresh."
                                .into();
                    }
                    self.active = Some(Active::new(project, layout, ctx));
                }
                Err(error) => {
                    self.status = format!("Could not read this project's saved canvas: {error}")
                }
            }
        }
        self.save_settings();
    }

    fn pick_workspace(&mut self, ctx: &egui::Context) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Choose a workspace folder")
            .pick_folder()
        else {
            return;
        };
        self.change_workspace(path, ctx);
    }

    fn change_workspace(&mut self, root: PathBuf, ctx: &egui::Context) {
        self.flush();
        let index = if let Some(i) = self
            .settings
            .workspaces
            .iter()
            .position(|ws| ws.root == root)
        {
            i
        } else {
            self.settings.workspaces.push(Workspace {
                root,
                ..Workspace::default()
            });
            self.settings.workspaces.len() - 1
        };
        self.settings.active_workspace = index;
        self.restore(ctx);
        self.save_settings();
    }

    fn add_project(&mut self, root: PathBuf, managed: bool, ctx: &egui::Context) {
        let Some(ws) = self
            .settings
            .workspaces
            .get_mut(self.settings.active_workspace)
        else {
            return;
        };
        let project = if let Some(project) = ws.projects.iter().find(|p| p.root == root) {
            project.clone()
        } else {
            let existing = self
                .settings
                .workspaces
                .iter()
                .flat_map(|ws| &ws.projects)
                .find(|p| p.root == root)
                .cloned();
            let project = existing.unwrap_or_else(|| {
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default();
                Project {
                    id: format!("{}-{}", stamp.as_nanos(), std::process::id()),
                    root,
                    managed,
                }
            });
            self.settings.workspaces[self.settings.active_workspace]
                .projects
                .push(project.clone());
            project
        };
        self.switch_project(Some(project), ctx);
    }

    fn import_drop(&mut self, paths: Vec<PathBuf>, point: [f32; 2], ctx: &egui::Context) {
        let Some(active) = &self.active else { return };
        let project = active.project.clone();
        let repaint = ctx.clone();
        let (sender, receiver) = mpsc::channel();
        let count = paths.len();
        std::thread::spawn(move || {
            let results = paths
                .into_iter()
                .map(|path| {
                    let result = storage::import(&project, &path);
                    (path, result)
                })
                .collect();
            let _ = sender.send((project.id, results, point));
            repaint.request_repaint();
        });
        self.imports.push(receiver);
        self.status = format!("Importing {count} file(s)…");
    }

    fn finish_imports(&mut self, ctx: &egui::Context) {
        let mut ready = Vec::new();
        self.imports.retain(|receiver| match receiver.try_recv() {
            Ok(result) => {
                ready.push(result);
                false
            }
            Err(mpsc::TryRecvError::Empty) => true,
            Err(mpsc::TryRecvError::Disconnected) => false,
        });
        for (project, results, point) in ready {
            let mut details = Vec::new();
            for (i, (source, result)) in results.into_iter().enumerate() {
                match result {
                    Ok(path) => {
                        if let Some(active) =
                            self.active.as_mut().filter(|a| a.project.id == project)
                        {
                            let position = [
                                point[0] + (i % 4) as f32 * CELL.x,
                                point[1] + (i / 4) as f32 * CELL.y,
                            ];
                            active.add_file(path.clone(), Some(position));
                            if ctx.style().animation_time > 0.0 {
                                let id = active.layout.cards[active.by_path[&path]].id;
                                active.arrivals.insert(id, Instant::now());
                            }
                            active.mark_dirty(ctx);
                        }
                        details.push(format!("Added {}", path.display()));
                    }
                    Err(error) => details.push(format!(
                        "{}: {error}",
                        source.file_name().unwrap_or_default().to_string_lossy()
                    )),
                }
            }
            self.status = details.join("  •  ");
        }
    }

    fn thumbnail(&mut self, path: PathBuf, ctx: &egui::Context) -> Option<egui::TextureHandle> {
        if let Some(texture) = self.thumbs.get(&path) {
            return texture.clone();
        }
        if self.thumbnail_worker.is_some()
            || !matches!(
                storage::extension(&path).as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "tif" | "tiff"
            )
        {
            return None;
        }
        let (sender, receiver) = mpsc::channel();
        let image_path = path.clone();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let decoded = (|| {
                let mut reader = image::ImageReader::open(image_path)
                    .ok()?
                    .with_guessed_format()
                    .ok()?;
                let mut limits = image::Limits::default();
                limits.max_image_width = Some(12_000);
                limits.max_image_height = Some(12_000);
                limits.max_alloc = Some(128 * 1024 * 1024);
                reader.limits(limits);
                let pixels = reader.decode().ok()?.thumbnail(280, 150).to_rgba8();
                Some(egui::ColorImage::from_rgba_unmultiplied(
                    [pixels.width() as usize, pixels.height() as usize],
                    pixels.as_raw(),
                ))
            })();
            let _ = sender.send(decoded);
            repaint.request_repaint();
        });
        self.thumbnail_worker = Some((path, receiver));
        None
    }

    fn finish_thumbnail(&mut self, ctx: &egui::Context) {
        if let Some((path, receiver)) = &self.thumbnail_worker {
            if let Ok(result) = receiver.try_recv() {
                if self.thumbs.len() >= 64 {
                    if let Some(old) = self.thumbs.keys().next().cloned() {
                        self.thumbs.remove(&old);
                    }
                }
                let texture = result.map(|image| {
                    ctx.load_texture(
                        path.display().to_string(),
                        image,
                        egui::TextureOptions::LINEAR,
                    )
                });
                self.thumbs.insert(path.clone(), texture);
                self.thumbnail_worker = None;
            }
        }
    }

    fn sidebar(&mut self, ctx: &egui::Context) {
        if !self.sidebar {
            return;
        }
        egui::SidePanel::left("projects")
            .resizable(false)
            .exact_width(244.0)
            .frame(
                egui::Frame::new()
                    .fill(PANEL)
                    .inner_margin(egui::Margin::symmetric(18, 19))
                    .stroke(Stroke::new(1.0_f32, BORDER)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
                    design::logo(ui.painter(), rect, ACCENT);
                    ui.add_space(3.0);
                    ui.label(design::heading("Grid.", 28.0));
                });
                ui.add_space(24.0);
                design::label(ui, "WORKSPACE");
                let current = self.workspace().map(|workspace| workspace.root.clone());
                let mut selected_root = None;
                let name = current.as_deref().map(|path| {
                    path.file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy()
                });
                egui::ComboBox::from_id_salt("workspace_select")
                    .width(ui.available_width() - 12.0)
                    .truncate()
                    .selected_text(name.as_deref().unwrap_or("Choose a folder"))
                    .show_ui(ui, |ui| {
                        for workspace in &self.settings.workspaces {
                            if ui
                                .selectable_label(
                                    current.as_ref() == Some(&workspace.root),
                                    workspace.root.display().to_string(),
                                )
                                .clicked()
                            {
                                selected_root = Some(workspace.root.clone());
                            }
                        }
                        ui.separator();
                        if ui.button("Choose a folder…").clicked() {
                            selected_root = rfd::FileDialog::new()
                                .set_title("Choose a workspace folder")
                                .pick_folder();
                        }
                    });
                if let Some(root) = selected_root {
                    self.change_workspace(root, ctx);
                }

                ui.add_space(19.0);
                ui.separator();
                ui.add_space(11.0);
                ui.horizontal(|ui| {
                    design::label(ui, "PROJECTS");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                self.workspace().is_some(),
                                egui::Button::new("+").min_size(vec2(28.0, 27.0)),
                            )
                            .on_hover_text("New project")
                            .clicked()
                        {
                            self.new_name = Some(String::new());
                        }
                    });
                });
                if self.workspace().is_some() {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.project_query)
                            .hint_text("Find a project…")
                            .margin(vec2(10.0, 7.0))
                            .desired_width(f32::INFINITY),
                    );
                }

                let mut selected = None;
                let mut deletion = None;
                let query = self.project_query.to_lowercase();
                let list_height = (ui.available_height() - 51.0).max(42.0);
                egui::ScrollArea::vertical()
                    .max_height(list_height)
                    .show(ui, |ui| {
                        if let Some(workspace) = self.workspace() {
                            for project in &workspace.projects {
                                let name = project.name();
                                if !storage::matches_search(&name.to_lowercase(), &query) {
                                    continue;
                                }
                                let current =
                                    workspace.active_project.as_ref() == Some(&project.id);
                                let (row, hit) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), 39.0),
                                    Sense::click(),
                                );
                                let painter = ui.painter();
                                let hover = design::ease(ctx, hit.id.with("hover"), hit.hovered());
                                let selection =
                                    design::ease(ctx, hit.id.with("selection"), current);
                                painter.rect_filled(
                                    row,
                                    7,
                                    CARD.gamma_multiply(hover)
                                        .lerp_to_gamma(Color32::from_rgb(45, 49, 37), selection),
                                );
                                if current {
                                    painter.rect_filled(
                                        Rect::from_center_size(
                                            row.left_center() + vec2(2.0, 0.0),
                                            vec2(3.0, 19.0),
                                        ),
                                        2,
                                        ACCENT,
                                    );
                                }
                                design::file_symbol(
                                    painter,
                                    row.left_center() + vec2(17.0, 0.0),
                                    14.0,
                                    if current { ACCENT } else { MUTED },
                                );
                                let galley = design::fit_line(
                                    painter,
                                    &name,
                                    design::display_font(13.5),
                                    if current { ACCENT } else { TEXT },
                                    row.width() - 42.0,
                                );
                                painter.galley(
                                    pos2(row.left() + 34.0, row.center().y - galley.size().y / 2.0),
                                    galley,
                                    TEXT,
                                );
                                hit.context_menu(|ui| {
                                    if ui.add(design::danger("Delete project…")).clicked() {
                                        deletion = Some(DeleteTarget::Project(project.clone()));
                                        ui.close();
                                    }
                                });
                                if hit
                                    .on_hover_text(project.root.display().to_string())
                                    .clicked()
                                {
                                    selected = Some(project.clone());
                                }
                            }
                        }
                    });
                if let Some(target) = deletion {
                    self.deletion = Some(Deletion::new(target));
                }
                if let Some(project) = selected {
                    self.switch_project(Some(project), ctx);
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    if ui
                        .add_enabled(
                            self.workspace().is_some(),
                            egui::Button::new("Open existing folder…")
                                .min_size(vec2(ui.available_width(), 34.0)),
                        )
                        .clicked()
                    {
                        self.open_project_folder(ctx);
                    }
                });
            });
    }

    fn open_project_folder(&mut self, ctx: &egui::Context) {
        if let Some(root) = rfd::FileDialog::new()
            .set_title("Open an existing project folder")
            .pick_folder()
        {
            self.add_project(root, false, ctx);
        }
    }

    fn toolbar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("toolbar")
            .frame(
                egui::Frame::new()
                    .fill(PANEL)
                    .inner_margin(egui::Margin::symmetric(18, 12))
                    .stroke(Stroke::new(1.0_f32, BORDER)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let toggle = if self.sidebar {
                        "Hide projects"
                    } else {
                        "Show projects"
                    };
                    if ui.button("☰").on_hover_text(toggle).clicked() {
                        self.sidebar = !self.sidebar;
                    }
                    let Some(active) = &mut self.active else {
                        ui.label(design::heading("Projects", 20.0));
                        return;
                    };

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(design::primary("+  Import"))
                            .on_hover_text("Copy files into this project and sort them by type")
                            .clicked()
                        {
                            if let Some(paths) = rfd::FileDialog::new()
                                .set_title("Import project files")
                                .pick_files()
                            {
                                self.list = false;
                                self.picker_import = paths;
                            }
                        }
                        let search = if ui.available_width() > 480.0 {
                            "Find files   Ctrl+K"
                        } else {
                            "Find"
                        };
                        if ui
                            .button(search)
                            .on_hover_text("Find files · Ctrl+K")
                            .clicked()
                        {
                            self.search = true;
                            self.focus_search = true;
                        }
                        ui.menu_button("More", |ui| {
                            if ui.button("Refresh files").clicked() {
                                self.thumbs.clear();
                                active.start_scan(ctx);
                                ui.close();
                            }
                            if ui.add(design::danger("Delete project…")).clicked() {
                                self.deletion = Some(Deletion::new(DeleteTarget::Project(
                                    active.project.clone(),
                                )));
                                ui.close();
                            }
                            if ui.button("Reset canvas view").clicked() {
                                active.layout.pan = [0.0, 0.0];
                                active.layout.zoom = None;
                                active.camera = None;
                                active.mark_dirty(ctx);
                                ui.close();
                            }
                        })
                        .response
                        .on_hover_text("Project actions");
                        ui.selectable_value(&mut self.list, true, "Files");
                        ui.selectable_value(&mut self.list, false, "Canvas");
                        let name = active.project.name();
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(egui::Label::new(design::heading(name, 20.0)).truncate())
                                .on_hover_text(active.project.root.display().to_string());
                        });
                    });
                });
            });
    }

    fn details(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("details")
            .frame(
                egui::Frame::new()
                    .fill(PANEL)
                    .inner_margin(egui::Margin::symmetric(16, 9))
                    .stroke(Stroke::new(1.0_f32, BORDER)),
            )
            .show(ctx, |ui| {
                if let Some(active) = &mut self.active {
                    if let Some(card) = active.selected() {
                        let path = active.project.root.join(&card.path);
                        let id = card.id;
                        let relative = card.path.clone();
                        let can_open = card.present;
                        let name = card.name();
                        ui.horizontal(|ui| {
                            ui.add_sized(
                                [ui.available_width().min(230.0).max(50.0), 30.0],
                                egui::Label::new(design::heading(name, 14.0)).truncate(),
                            )
                            .on_hover_text(path.display().to_string());
                            if ui
                                .add_enabled(can_open, egui::Button::new("Open"))
                                .clicked()
                            {
                                if let Err(error) = open_file(&path) {
                                    self.status = error
                                }
                            }
                            if ui
                                .add_enabled(can_open, egui::Button::new("Show in Explorer"))
                                .clicked()
                            {
                                if let Err(error) = std::process::Command::new("explorer.exe")
                                    .arg(format!("/select,{}", path.display()))
                                    .spawn()
                                {
                                    self.status = error.to_string();
                                }
                            }
                            if !can_open && ui.button("Locate file").clicked() {
                                if let Some(new) = rfd::FileDialog::new()
                                    .set_directory(&active.project.root)
                                    .pick_file()
                                {
                                    match new.strip_prefix(&active.project.root) {
                                        Ok(relative) if !active.by_path.contains_key(relative) => {
                                            let index = active.by_id[&id];
                                            active.layout.cards[index].path = relative.to_owned();
                                            active.layout.cards[index].search_text =
                                                Card::search_key(relative);
                                            active.layout.cards[index].present = true;
                                            active.reindex();
                                            active.mark_dirty(ctx);
                                        }
                                        Ok(relative)
                                            if active.by_path.get(relative)
                                                == active.by_id.get(&id) =>
                                        {
                                            active.start_scan(ctx);
                                        }
                                        Ok(relative) => {
                                            let replaced =
                                                active.layout.cards[active.by_path[relative]].id;
                                            active.layout.cards.retain(|card| card.id != replaced);
                                            active.reindex();
                                            let card = &mut active.layout.cards[active.by_id[&id]];
                                            card.path = relative.to_owned();
                                            card.search_text = Card::search_key(relative);
                                            card.present = true;
                                            for wire in &mut active.layout.wires {
                                                if wire.from == replaced {
                                                    wire.from = id;
                                                }
                                                if wire.to == replaced {
                                                    wire.to = id;
                                                }
                                            }
                                            let mut pairs = HashSet::new();
                                            active.layout.wires.retain(|wire| {
                                                wire.from != wire.to
                                                    && pairs.insert((wire.from, wire.to))
                                            });
                                            active.reindex();
                                            active.mark_dirty(ctx);
                                        }
                                        Err(_) => {
                                            self.status =
                                                "Choose a replacement inside this project folder."
                                                    .into()
                                        }
                                    }
                                }
                            }
                            if self.list && ui.button("Show on canvas").clicked() {
                                self.center_on = Some(id);
                                self.list = false;
                            }
                            if ui.button("Connect file").clicked() {
                                self.wire_from = Some(id);
                                self.status = "Select another card to connect it.".into();
                            }
                            if can_open && ui.add(design::danger("Delete file…")).clicked() {
                                self.deletion = Some(Deletion::new(DeleteTarget::Item {
                                    project: active.project.clone(),
                                    path: relative,
                                    folder: false,
                                }));
                            }
                            if self.wire_from.is_some() && ui.button("Cancel connection").clicked()
                            {
                                self.wire_from = None;
                                self.status.clear();
                            }
                        });
                        let selected = id;
                        ui.horizontal_wrapped(|ui| {
                            for wire in active
                                .layout
                                .wires
                                .iter()
                                .filter(|wire| wire.from == selected || wire.to == selected)
                                .take(12)
                            {
                                let other = if wire.from == selected {
                                    wire.to
                                } else {
                                    wire.from
                                };
                                if let Some(&index) = active.by_id.get(&other) {
                                    let other_name = active.layout.cards[index].name();
                                    if ui
                                        .small_button(format!("{} · {other_name}", wire.label))
                                        .on_hover_text("Edit connection")
                                        .clicked()
                                    {
                                        self.edit_wire =
                                            Some((wire.from, wire.to, wire.label.clone()));
                                    }
                                }
                            }
                        });
                    } else {
                        ui.label(
                            RichText::new(format!(
                                "{} files",
                                active.layout.cards.iter().filter(|c| c.present).count()
                            ))
                            .color(MUTED),
                        );
                    }
                }
                if !self.status.is_empty() {
                    ui.add(egui::Label::new(RichText::new(&self.status).color(MUTED)).truncate())
                        .on_hover_text(&self.status);
                }
            });
    }

    fn select_card(&mut self, id: u64, focus: bool) {
        if let Some(active) = &mut self.active {
            if let Some(from) = self.wire_from.filter(|&from| from != id) {
                self.edit_wire = Some((from, id, "Related to".into()));
                self.wire_from = None;
                self.status.clear();
            }
            active.selected = Some(id);
            if focus {
                self.list = false;
                self.center_on = Some(id);
            }
        }
    }

    fn folder_rows(&mut self, ui: &mut egui::Ui) {
        let Some(active) = &self.active else {
            return;
        };
        let query = self.file_query.to_lowercase();
        let paths: Vec<_> = active
            .folders
            .iter()
            .filter(|path| storage::matches_search(&path.to_string_lossy().to_lowercase(), &query))
            .collect();
        if paths.is_empty() {
            ui.label(
                egui::RichText::new(if query.is_empty() {
                    "No folders in this project."
                } else {
                    "No matching folders."
                })
                .color(MUTED),
            );
            return;
        }

        let mut deletion = None;
        egui::ScrollArea::vertical()
            .id_salt("folder_rows")
            .show_rows(ui, 40.0, paths.len(), |ui, rows| {
                for index in rows {
                    let path = paths[index];
                    let absolute = active.project.root.join(path);
                    let row = ui
                        .horizontal(|ui| {
                            let width = (ui.available_width() - 100.0).max(40.0);
                            let label = ui
                                .add_sized(
                                    [width, 40.0],
                                    egui::Label::new(path.display().to_string())
                                        .truncate()
                                        .sense(Sense::click()),
                                )
                                .on_hover_text(path.display().to_string());
                            if label.double_clicked() {
                                if let Err(error) = open_file(&absolute) {
                                    self.status = error;
                                }
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.button("Delete…").clicked() {
                                        deletion = Some(path.clone());
                                    }
                                },
                            );
                        })
                        .response;
                    row.context_menu(|ui| {
                        if ui.button("Open in Explorer").clicked() {
                            if let Err(error) = open_file(&absolute) {
                                self.status = error;
                            }
                            ui.close();
                        }
                        if ui.add(design::danger("Delete folder…")).clicked() {
                            deletion = Some(path.clone());
                            ui.close();
                        }
                    });
                }
            });
        if let Some(path) = deletion {
            self.deletion = Some(Deletion::new(DeleteTarget::Item {
                project: active.project.clone(),
                path,
                folder: true,
            }));
        }
    }

    fn results(&mut self, ui: &mut egui::Ui, focus: bool) {
        let Some(active) = &self.active else {
            return;
        };
        let query = self.file_query.to_lowercase();
        let items: Vec<_> = active
            .layout
            .cards
            .iter()
            .filter(|card| storage::matches_search(&card.search_text, &query))
            .collect();
        if items.is_empty() {
            ui.add_space(15.0);
            ui.label(
                egui::RichText::new(if query.is_empty() {
                    "No files in this project yet."
                } else {
                    "No matching files."
                })
                .color(MUTED),
            );
            return;
        }
        let mut selected = None;
        let mut open = None;
        let mut deletion = None;
        egui::ScrollArea::vertical()
            .id_salt(if focus { "search_rows" } else { "file_rows" })
            .max_height(if focus { 285.0 } else { f32::INFINITY })
            .auto_shrink([false, false])
            .show_rows(ui, 43.0, items.len(), |ui, rows| {
                for index in rows {
                    let card = items[index];
                    let (row, hit) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 43.0), Sense::click());
                    let painter = ui.painter();
                    let tint = if card.present {
                        design::asset_tint(&storage::extension(&card.path))
                    } else {
                        MUTED
                    };
                    let highlight = design::ease(
                        ui.ctx(),
                        hit.id.with("hover"),
                        hit.hovered() || active.selected == Some(card.id),
                    );
                    painter.rect_filled(row, 7, CARD.gamma_multiply(highlight));
                    if card.present && !focus {
                        hit.context_menu(|ui| {
                            if ui.add(design::danger("Delete file…")).clicked() {
                                deletion = Some(DeleteTarget::Item {
                                    project: active.project.clone(),
                                    path: card.path.clone(),
                                    folder: false,
                                });
                                ui.close();
                            }
                        });
                    }
                    let symbol = Rect::from_center_size(
                        row.left_center() + vec2(19.0, 0.0),
                        vec2(29.0, 29.0),
                    );
                    painter.rect_filled(symbol, 6, tint.gamma_multiply(0.20));
                    design::file_symbol(painter, symbol.center(), 16.0, tint);
                    let width = (row.width() - 52.0).max(5.0);
                    let name = design::fit_line(
                        painter,
                        &card.name(),
                        design::display_font(13.5),
                        TEXT,
                        width,
                    );
                    let path = card
                        .path
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                        .map(|p| p.to_string_lossy())
                        .unwrap_or_else(|| "Project folder".into());
                    let path = if !card.present {
                        format!("Missing · {path}")
                    } else {
                        path.into_owned()
                    };
                    let parent = design::fit_line(
                        painter,
                        &path,
                        egui::FontId::proportional(11.0),
                        MUTED,
                        width,
                    );
                    painter.galley(row.left_top() + vec2(42.0, 4.0), name, TEXT);
                    painter.galley(row.left_top() + vec2(42.0, 24.0), parent, MUTED);
                    if !focus && hit.double_clicked() && card.present {
                        open = Some(active.project.root.join(&card.path));
                    }
                    if hit.on_hover_text(card.path.display().to_string()).clicked() {
                        selected = Some(card.id);
                    }
                }
            });
        if let Some(target) = deletion {
            self.deletion = Some(Deletion::new(target));
        }
        if let Some(id) = selected {
            self.select_card(id, focus);
        }
        if let Some(path) = open {
            if let Err(error) = open_file(&path) {
                self.status = error;
            }
        }
    }

    fn canvas(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, frame: &eframe::Frame) {
        let rect = ui.max_rect();
        let background = ui
            .interact(rect, ui.id().with("canvas_drag"), Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::Grab);
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, BG);
        let Some(active) = &mut self.active else {
            return;
        };
        let mut zoom = active.layout.zoom.unwrap_or(1.0).clamp(0.08, 2.0);
        let mut pan = Vec2::from(active.layout.pan);
        let animation = ctx.style().animation_time > 0.0;
        let focus = self
            .center_on
            .take()
            .and_then(|id| active.by_id.get(&id).copied());
        if background.clicked() && self.wire_from.is_none() {
            active.selected = None;
        }
        let zoom_controls =
            Rect::from_min_size(rect.right_bottom() - vec2(204.0, 54.0), vec2(188.0, 38.0));
        let mut scale = 1.0;
        let mut fit = false;
        egui::Area::new(ui.id().with("zoom_controls"))
            .order(egui::Order::Foreground)
            .fixed_pos(zoom_controls.min)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(PANEL)
                    .corner_radius(8)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .inner_margin(egui::Margin::symmetric(5, 3))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            ui.spacing_mut().interact_size.y = 28.0;
                            if ui.button("−").on_hover_text("Zoom out").clicked() {
                                scale = 0.8;
                            }
                            ui.add_sized(
                                [41.0, 28.0],
                                egui::Label::new(format!("{:.0}%", zoom * 100.0)),
                            );
                            if ui.button("+").on_hover_text("Zoom in").clicked() {
                                scale = 1.25;
                            }
                            if ui
                                .button("Fit")
                                .on_hover_text("Fit the project into view")
                                .clicked()
                            {
                                fit = true;
                            }
                        });
                    });
            });
        let mut target_pan = pan;
        let mut target_zoom = zoom;
        if let Some(index) = focus {
            let point = Vec2::from(active.layout.cards[index].point);
            target_pan = rect.center() - rect.min - (point + CARD_SIZE / 2.0) * zoom;
        }
        if fit && !active.layout.cards.is_empty() {
            let bounds = active
                .layout
                .cards
                .iter()
                .fold(Rect::NOTHING, |bounds, card| {
                    bounds.union(Rect::from_min_size(
                        pos2(card.point[0], card.point[1]),
                        CARD_SIZE,
                    ))
                });
            let usable = (rect.size() - vec2(96.0, 110.0)).max(Vec2::splat(1.0));
            target_zoom = (usable.x / bounds.width())
                .min(usable.y / bounds.height())
                .clamp(0.08, 1.0);
            target_pan = rect.center() - rect.min - bounds.center().to_vec2() * target_zoom;
        } else if scale != 1.0 {
            let center = rect.center() - rect.min;
            let new_zoom = (zoom * scale).clamp(0.08, 2.0);
            target_pan = center - (center - pan) * (new_zoom / zoom);
            target_zoom = new_zoom;
        }
        if focus.is_some() || fit || scale != 1.0 {
            if animation && (target_pan != pan || target_zoom != zoom) {
                active.camera = Some(CameraTransition {
                    started: Instant::now(),
                    from_pan: pan,
                    from_zoom: zoom,
                    to_pan: target_pan,
                    to_zoom: target_zoom,
                });
            } else {
                active.camera = None;
                pan = target_pan;
                zoom = target_zoom;
            }
        }
        let scroll = ctx.input(|input| input.smooth_scroll_delta.y);
        let manual_pan = background.dragged();
        let manual_zoom = scroll.abs() > 0.01
            && ctx
                .pointer_hover_pos()
                .is_some_and(|point| rect.contains(point));
        if manual_pan || manual_zoom {
            active.camera = None;
        }
        if let Some(camera) = &active.camera {
            let progress = (camera.started.elapsed().as_secs_f32() / 0.24).min(1.0);
            let amount = 1.0 - (1.0 - progress).powi(3);
            pan = camera.from_pan + (camera.to_pan - camera.from_pan) * amount;
            zoom = egui::lerp(camera.from_zoom..=camera.to_zoom, amount);
            if progress < 1.0 {
                ctx.request_repaint();
            } else {
                active.camera = None;
            }
        }
        active
            .arrivals
            .retain(|_, started| started.elapsed() < Duration::from_millis(270));
        if !active.arrivals.is_empty() {
            ctx.request_repaint();
        }
        if background.dragged() {
            pan += background.drag_delta();
        }
        if let Some(pointer) = ctx.pointer_hover_pos().filter(|pos| rect.contains(*pos)) {
            let scroll = ctx.input(|input| input.smooth_scroll_delta.y);
            if scroll.abs() > 0.01 {
                let origin = pointer - rect.min;
                let new_zoom = (zoom * (scroll * 0.003).exp()).clamp(0.08, 2.0);
                pan = origin - (origin - pan) * (new_zoom / zoom);
                zoom = new_zoom;
            }
        }
        if active.layout.pan != [pan.x, pan.y] || active.layout.zoom.unwrap_or(1.0) != zoom {
            active.layout.pan = [pan.x, pan.y];
            active.layout.zoom = Some(zoom);
            active.mark_dirty(ctx);
        }
        let origin = rect.min + pan;
        let screen = |point: [f32; 2]| origin + Vec2::from(point) * zoom;
        let step = 30.0 * zoom.max(0.66);
        let mut x = rect.left() + pan.x.rem_euclid(step);
        while x < rect.right() {
            let mut y = rect.top() + pan.y.rem_euclid(step);
            while y < rect.bottom() {
                painter.circle_filled(pos2(x, y), 0.8, Color32::from_rgb(49, 50, 55));
                y += step;
            }
            x += step;
        }
        for wire in &active.layout.wires {
            let Some((&from, &to)) = active.by_id.get(&wire.from).zip(active.by_id.get(&wire.to))
            else {
                continue;
            };
            let from_point = screen(active.layout.cards[from].point);
            let to_point = screen(active.layout.cards[to].point);
            let direction = if from_point.x <= to_point.x {
                1.0
            } else {
                -1.0
            };
            let start = from_point
                + vec2(
                    if direction > 0.0 { CARD_SIZE.x } else { 0.0 },
                    CARD_SIZE.y / 2.0,
                ) * zoom;
            let end = to_point
                + vec2(
                    if direction > 0.0 { 0.0 } else { CARD_SIZE.x },
                    CARD_SIZE.y / 2.0,
                ) * zoom;
            if !rect.intersects(Rect::from_two_pos(start, end).expand(100.0)) {
                continue;
            }
            let highlighted = active
                .selected
                .is_some_and(|id| id == wire.from || id == wire.to);
            let color = if highlighted {
                ACCENT
            } else {
                Color32::from_rgb(103, 111, 92)
            };
            let bend = ((start.x - end.x).abs() * 0.43).clamp(23.0, 125.0) * direction;
            painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
                [start, start + vec2(bend, 0.0), end - vec2(bend, 0.0), end],
                false,
                Color32::TRANSPARENT,
                Stroke::new(if highlighted { 1.7_f32 } else { 1.1_f32 }, color),
            ));
            if zoom >= 0.44 {
                for anchor in [start, end] {
                    painter.circle_filled(anchor, 2.7, color);
                }
            }
            if highlighted && zoom > 0.52 {
                let galley = design::fit_line(
                    &painter,
                    &wire.label,
                    egui::FontId::proportional(12.0),
                    ACCENT,
                    154.0,
                );
                let label =
                    Rect::from_center_size(start.lerp(end, 0.5), galley.size() + vec2(16.0, 7.0));
                painter.rect(
                    label,
                    6,
                    PANEL,
                    Stroke::new(1.0_f32, BORDER),
                    egui::StrokeKind::Inside,
                );
                painter.galley(label.center() - galley.size() / 2.0, galley, ACCENT);
            }
        }

        let mut click = None;
        let mut delete_card = None;
        let mut outbound = None;
        let mut open = None;
        let mut moved = false;
        let visible: Vec<_> = active
            .layout
            .cards
            .iter()
            .enumerate()
            .filter_map(|(i, card)| {
                let boundary = Rect::from_min_size(screen(card.point), CARD_SIZE * zoom);
                rect.intersects(boundary).then_some((i, boundary))
            })
            .collect();
        let mut image_requests = Vec::new();
        for (i, card_rect) in visible {
            let card = &mut active.layout.cards[i];
            let mut card_painter = painter.clone();
            if let Some(started) = active.arrivals.get(&card.id) {
                let t = (started.elapsed().as_secs_f32() / 0.27).min(1.0);
                card_painter.multiply_opacity(1.0 - 0.64 * (1.0 - t).powi(3));
            }
            let painter = card_painter;
            let selected = active.selected == Some(card.id);
            let can_draw_detail = zoom >= 0.46;
            let footer = Rect::from_min_max(
                pos2(card_rect.left(), card_rect.bottom() - 35.0 * zoom),
                card_rect.max,
            );
            let handle = Rect::from_min_max(
                pos2(card_rect.right() - 35.0 * zoom, footer.top()),
                footer.max,
            );
            let response = ui
                .interact(
                    card_rect,
                    ui.id().with(("card", card.id)),
                    Sense::click_and_drag(),
                )
                .on_hover_text_at_pointer(card.path.display().to_string());
            if response.clicked() || response.drag_started() {
                click = Some(card.id);
            }
            let path = active.project.root.join(&card.path);
            if card.present {
                response.context_menu(|ui| {
                    if ui.button("Open").clicked() {
                        open = Some(path.clone());
                        ui.close();
                    }
                    if ui.add(design::danger("Delete file…")).clicked() {
                        delete_card = Some(DeleteTarget::Item {
                            project: active.project.clone(),
                            path: card.path.clone(),
                            folder: false,
                        });
                        ui.close();
                    }
                });
            }
            if response.double_clicked() && card.present {
                open = Some(path.clone());
            }
            if response.dragged() {
                active.camera = None;
                card.point[0] += response.drag_delta().x / zoom;
                card.point[1] += response.drag_delta().y / zoom;
                moved = true;
            }
            let handle_hovered = if card.present && can_draw_detail {
                let out = ui
                    .interact(handle, ui.id().with(("file", card.id)), Sense::drag())
                    .on_hover_cursor(egui::CursorIcon::Grab)
                    .on_hover_text_at_pointer("Drag into another app");
                if out.drag_started() {
                    outbound = Some(path.clone());
                }
                out.hovered()
            } else {
                false
            };

            let ext = storage::extension(&card.path);
            let tint = if card.present {
                design::asset_tint(&ext)
            } else {
                MUTED
            };
            let hover = design::ease(
                ctx,
                response.id.with("hover"),
                response.hovered() || handle_hovered,
            );
            let selection = design::ease(ctx, response.id.with("selection"), selected);
            let border = BORDER
                .lerp_to_gamma(MUTED.gamma_multiply(0.55), hover)
                .lerp_to_gamma(ACCENT, selection);
            let lift = hover * 1.5;
            painter.rect_filled(
                card_rect.translate(vec2(0.0, 3.0 + lift)),
                10,
                Color32::from_black_alpha(55),
            );
            let highlight = CARD.lerp_to_gamma(Color32::from_rgb(44, 46, 53), hover);
            painter.rect_filled(card_rect, 10, highlight);
            if !can_draw_detail {
                painter.rect_stroke(
                    card_rect,
                    6,
                    Stroke::new(1.0_f32, border),
                    egui::StrokeKind::Inside,
                );
                continue;
            }
            let preview = Rect::from_min_max(
                card_rect.min + vec2(5.0, 5.0) * zoom,
                pos2(card_rect.right() - 5.0 * zoom, footer.top()),
            );
            painter.rect_filled(preview, 6, tint.gamma_multiply(0.14));
            if let Some(Some(texture)) = self.thumbs.get(&path).filter(|_| card.present) {
                let size = texture.size_vec2();
                let frame = painter.with_clip_rect(rect.intersect(preview.shrink(2.0 * zoom)));
                let ratio = size.x / size.y;
                if ratio > 1.45 {
                    let scale = (preview.width() / size.x).max(preview.height() / size.y);
                    let width = preview.width() / (scale * size.x);
                    let height = preview.height() / (scale * size.y);
                    let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2(width, height));
                    frame.image(texture.id(), preview, uv, Color32::WHITE);
                } else {
                    let size = size * (preview.width() / size.x).min(preview.height() / size.y);
                    frame.image(
                        texture.id(),
                        Rect::from_center_size(preview.center(), size),
                        Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
            } else {
                design::file_symbol(&painter, preview.center(), 29.0 * zoom, tint);
                if card.present
                    && is_thumbnail(&path)
                    && !self.thumbs.contains_key(&path)
                    && image_requests.len() < 6
                {
                    image_requests.push(path);
                }
            }

            let badge = if !card.present {
                "Missing".to_owned()
            } else if ext.is_empty() {
                "File".to_owned()
            } else {
                ext.to_uppercase()
            };
            let chip = design::fit_line(
                &painter,
                &badge,
                design::display_font((10.0 * zoom).max(6.0)),
                tint,
                60.0 * zoom,
            );
            let chip_rect = Rect::from_min_size(
                preview.min + vec2(5.0, 5.0) * zoom,
                chip.size() + vec2(12.0, 5.0) * zoom,
            );
            painter.rect_filled(
                chip_rect,
                4,
                Color32::from_rgba_unmultiplied(18, 19, 23, 238),
            );
            painter.galley(chip_rect.center() - chip.size() / 2.0, chip, tint);
            painter.line_segment(
                [footer.left_top(), footer.right_top()],
                Stroke::new(1.0_f32, BORDER),
            );
            let title = design::fit_line(
                &painter,
                &card.name(),
                design::display_font((13.5 * zoom).max(8.0)),
                TEXT,
                footer.width() - 20.0 * zoom - if card.present { handle.width() } else { 0.0 },
            );
            painter.galley(
                pos2(
                    footer.left() + 10.0 * zoom,
                    footer.center().y - title.size().y / 2.0,
                ),
                title,
                TEXT,
            );
            if card.present {
                if handle_hovered {
                    painter.rect_filled(handle.shrink(4.0 * zoom), 5, BORDER);
                }
                design::external_arrow(
                    &painter,
                    handle.center(),
                    14.0 * zoom,
                    if handle_hovered { ACCENT } else { MUTED },
                );
            }
            painter.rect_stroke(
                card_rect,
                10,
                Stroke::new(if selected { 1.5_f32 } else { 1.0_f32 }, border),
                egui::StrokeKind::Inside,
            );
        }
        if moved {
            active.mark_dirty(ctx)
        }
        if active.layout.cards.is_empty() {
            let (title, detail) = if active.pending_scan.is_some() {
                (
                    "Reading project files",
                    "Files will appear here as the project loads.",
                )
            } else {
                (
                    "Add your first files",
                    "Drop files here or use Import to copy and sort them.",
                )
            };
            design::center_message(&painter, rect, title, detail);
        }
        if !self.picker_import.is_empty() {
            let position = if active.layout.cards.is_empty() {
                vec2(32.0, 32.0)
            } else {
                (rect.center() - origin) / zoom - CARD_SIZE / 2.0
            };
            let paths = std::mem::take(&mut self.picker_import);
            self.import_drop(paths, [position.x, position.y], ctx);
        }
        let dropped: Vec<_> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|file| file.path.clone())
                .collect()
        });
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if hovering {
            painter.rect_stroke(
                rect.shrink(5.0),
                10,
                Stroke::new(2.0_f32, ACCENT),
                egui::StrokeKind::Inside,
            );
        }
        if self.deletion.is_none() && !dropped.is_empty() {
            let pointer =
                native_cursor(frame, ctx.pixels_per_point()).or_else(|| ctx.pointer_hover_pos());
            match pointer {
                Some(pointer) if !rect.contains(pointer) => {
                    self.status = "Drop files onto the project canvas.".into()
                }
                _ => {
                    let point = (pointer.unwrap_or(rect.center()) - origin) / zoom;
                    self.import_drop(dropped, [point.x, point.y], ctx);
                }
            }
        }
        if let Some(id) = click {
            self.select_card(id, false)
        }
        if let Some(path) = open {
            if let Err(error) = open_file(&path) {
                self.status = error
            }
        }
        if let Some(target) = delete_card {
            self.deletion = Some(Deletion::new(target));
        }
        if let Some(path) = outbound {
            if let Err(error) = file_drag(frame, path) {
                self.status = error
            }
        }
        if self.thumbnail_worker.is_none() {
            for path in image_requests {
                let _ = self.thumbnail(path, ctx);
                if self.thumbnail_worker.is_some() {
                    break;
                }
            }
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        if self.search {
            let mut open = true;
            egui::Window::new("Find a file")
                .open(&mut open)
                .collapsible(false)
                .anchor(egui::Align2::CENTER_TOP, [0.0, 70.0])
                .default_width(470.0)
                .show(ctx, |ui| {
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut self.file_query)
                            .hint_text("Filename, extension, or path")
                            .desired_width(f32::INFINITY),
                    );
                    if std::mem::take(&mut self.focus_search) {
                        field.request_focus()
                    }
                    if field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
                        if let Some(id) = self.active.as_ref().and_then(|active| {
                            active
                                .layout
                                .cards
                                .iter()
                                .find(|card| {
                                    storage::matches_search(
                                        &card.search_text,
                                        &self.file_query.to_lowercase(),
                                    )
                                })
                                .map(|card| card.id)
                        }) {
                            self.select_card(id, true);
                        }
                    }
                    ui.add_space(8.0);
                    self.results(ui, true);
                });
            if self.center_on.is_some() || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                open = false;
            }
            self.search = open;
        }
        if let Some(name) = &mut self.new_name {
            let mut open = true;
            let mut create = false;
            egui::Window::new("New project")
                .open(&mut open)
                .collapsible(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    let input = ui.text_edit_singleline(name);
                    create = ui.add(design::primary("Create project")).clicked()
                        || input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                });
            if create {
                let name = name.clone();
                if let Some(root) = self.workspace().map(|ws| ws.root.clone()) {
                    match storage::new_project(&root, &name) {
                        Ok(root) => {
                            self.add_project(root, true, ctx);
                            open = false;
                        }
                        Err(error) => self.status = format!("Could not create project: {error}"),
                    }
                }
            }
            if !open {
                self.new_name = None
            }
        }
        if let Some((from, to, label)) = &mut self.edit_wire {
            let mut open = true;
            let mut save = false;
            let mut remove = false;
            egui::Window::new("File connection")
                .open(&mut open)
                .collapsible(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label("Relationship");
                    ui.text_edit_singleline(label);
                    ui.horizontal(|ui| {
                        save = ui
                            .add_enabled(
                                !label.trim().is_empty(),
                                design::primary("Save connection"),
                            )
                            .clicked();
                        remove = ui.button("Remove").clicked();
                    });
                });
            if let Some(active) = &mut self.active {
                if save {
                    active.wire(*from, *to, label.trim().to_owned(), ctx);
                    open = false;
                }
                if remove {
                    active
                        .layout
                        .wires
                        .retain(|wire| !(wire.from == *from && wire.to == *to));
                    active.mark_dirty(ctx);
                    open = false;
                }
            }
            if !open {
                self.edit_wire = None
            }
        }
    }
}

impl eframe::App for Grid {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if let Some(message) = self
            .active
            .as_mut()
            .and_then(|active| active.update_files(ctx))
        {
            self.status = message;
        }
        self.finish_imports(ctx);
        self.finish_thumbnail(ctx);
        if self
            .active
            .as_ref()
            .and_then(|active| active.dirty_at)
            .is_some_and(|when| Instant::now() >= when)
        {
            self.flush();
        }
        if self.deletion.is_none()
            && self.active.is_some()
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::K))
        {
            self.search = true;
            self.focus_search = true;
        }
        self.sidebar(ctx);
        self.toolbar(ctx);
        self.details(ctx);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG))
            .show(ctx, |ui| {
                if self.active.is_none() {
                    ui.vertical_centered(|ui| {
                        ui.add_space((ui.available_height() / 2.0 - 119.0).max(20.0));
                        let (mark, _) = ui.allocate_exact_size(vec2(54.0, 54.0), Sense::hover());
                        design::logo(ui.painter(), mark, ACCENT);
                        ui.add_space(14.0);
                        let workspace_chosen = self.workspace().is_some();
                        ui.label(design::heading(
                            if workspace_chosen {
                                "Open a project"
                            } else {
                                "Choose your workspace"
                            },
                            29.0,
                        ));
                        ui.label(
                            egui::RichText::new(if workspace_chosen {
                                "Create a new project or open a folder already on your PC."
                            } else {
                                "Choose the folder where Grid. will create your projects."
                            })
                            .color(MUTED),
                        );
                        ui.add_space(14.0);
                        if workspace_chosen {
                            if ui.add(design::primary("+  New project")).clicked() {
                                self.new_name = Some(String::new());
                            }
                            if ui.button("Open existing folder…").clicked() {
                                self.open_project_folder(ctx);
                            }
                        } else if ui.add(design::primary("Choose folder…")).clicked() {
                            self.pick_workspace(ctx);
                        }
                    });
                } else if self.list {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(20, 15))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(design::heading("Project files", 24.0));
                                ui.selectable_value(&mut self.folder_view, false, "All files");
                                ui.selectable_value(&mut self.folder_view, true, "Folders");
                            });
                            ui.add(
                                egui::TextEdit::singleline(&mut self.file_query)
                                    .hint_text("Find files by name, type, or path…")
                                    .margin(vec2(10.0, 8.0))
                                    .desired_width(f32::INFINITY),
                            );
                            if self.folder_view {
                                self.folder_rows(ui);
                            } else {
                                self.results(ui, false);
                            }
                        });
                } else {
                    self.canvas(ui, ctx, frame);
                }
            });
        self.dialogs(ctx);
        self.delete_dialog(ctx, frame);
        if let Some(start) = self.startup.take() {
            if let Some(report) = std::env::var_os("GRID_STARTUP_REPORT") {
                let _ = fs::write(
                    report,
                    format!("{:.2}", start.elapsed().as_secs_f64() * 1000.0),
                );
            }
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.flush();
    }
}

fn is_thumbnail(path: &Path) -> bool {
    matches!(
        storage::extension(path).as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "tif" | "tiff"
    )
}

fn native_cursor(frame: &eframe::Frame, pixels_per_point: f32) -> Option<Pos2> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::{
        Foundation::POINT, Graphics::Gdi::ScreenToClient, UI::WindowsAndMessaging::GetCursorPos,
    };
    let RawWindowHandle::Win32(handle) = frame.window_handle().ok()?.as_raw() else {
        return None;
    };
    let mut point = POINT { x: 0, y: 0 };
    // eframe owns the live HWND for the duration of this update.
    let ok = unsafe {
        GetCursorPos(&mut point) != 0 && ScreenToClient(handle.hwnd.get() as _, &mut point) != 0
    };
    ok.then(|| {
        pos2(
            point.x as f32 / pixels_per_point,
            point.y as f32 / pixels_per_point,
        )
    })
}

fn open_file(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // The path buffer lives through the call and is null-terminated.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            std::ptr::null(),
            path.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
        )
    };
    if result as isize <= 32 {
        Err(format!(
            "Windows could not open the file ({})",
            result as isize
        ))
    } else {
        Ok(())
    }
}

fn file_drag(frame: &eframe::Frame, path: PathBuf) -> Result<(), String> {
    if !path.is_file() {
        return Err("The file is no longer available.".into());
    }
    drag::start_drag(
        frame,
        drag::DragItem::Files(vec![path]),
        drag::Image::Raw(include_bytes!("drag-icon.png").to_vec()),
        |_, _| {},
        drag::Options {
            mode: drag::DragMode::Copy,
            ..Default::default()
        },
    )
    .map_err(|error| format!("Could not start native file drag: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watches_external_changes_and_preserves_card_id_on_rename() -> std::io::Result<()> {
        let project_dir = tempfile::tempdir()?;
        let initial = project_dir.path().join("first.txt");
        fs::write(&initial, "one")?;
        let ctx = egui::Context::default();
        let mut active = Active::new(
            Project {
                id: "watch".into(),
                root: project_dir.path().to_owned(),
                managed: false,
            },
            Layout::default(),
            &ctx,
        );
        assert!(active.watcher.is_some());
        assert!(wait_for_file(&mut active, &ctx, "first.txt"));
        let initial_id = active.layout.cards[active.by_path[Path::new("first.txt")]].id;

        fs::rename(&initial, project_dir.path().join("final.txt"))?;
        assert!(wait_for_file(&mut active, &ctx, "final.txt"));
        assert_eq!(
            active.layout.cards[active.by_path[Path::new("final.txt")]].id,
            initial_id,
        );
        fs::write(project_dir.path().join("export.txt"), "two")?;
        assert!(wait_for_file(&mut active, &ctx, "export.txt"));
        fs::remove_file(project_dir.path().join("final.txt"))?;
        assert!(wait_until(&mut active, &ctx, |active| {
            !active.layout.cards[active.by_id[&initial_id]].present
        }));
        Ok(())
    }

    fn wait_for_file(active: &mut Active, ctx: &egui::Context, name: &str) -> bool {
        wait_until(active, ctx, |active| {
            active
                .by_path
                .get(Path::new(name))
                .is_some_and(|index| active.layout.cards[*index].present)
        })
    }

    fn wait_until(
        active: &mut Active,
        ctx: &egui::Context,
        ready: impl Fn(&Active) -> bool,
    ) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            active.update_files(ctx);
            if ready(active) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }
}
