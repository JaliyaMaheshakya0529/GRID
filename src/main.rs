#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod chrome;
mod connections;
mod deletion;
mod design;
mod edit;
mod inspector;
mod option_search;
use deletion::{DeleteTarget, Deletion};
mod storage;

mod theme;
use theme::Theme;

use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, Vec2, pos2, vec2};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};
use storage::{Card, Layout, Project, Settings, Wire};

const CARD_SIZE: Vec2 = vec2(195.0, 112.0);
const CELL: Vec2 = vec2(219.0, 136.0);
const PROJECT_FILE_VERSION: u32 = 2;
const THUMBNAIL_CACHE_SIZE: usize = 96;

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
            .with_decorations(false)
            .with_icon(design::app_icon(Theme::default()))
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
    all_selected: bool,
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
    scroll_pans: bool,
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
            all_selected: false,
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
            scroll_pans: false,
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
        if self.layout.is_hidden(&path) {
            return;
        }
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
            if self.layout.is_hidden(&path) || self.by_path.contains_key(&path) {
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
            self.folders = folders
                .into_iter()
                .filter(|folder| !self.layout.is_hidden(folder))
                .collect();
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
        self.layout.remove_items(relative);
        self.refresh_after_removal(relative, ctx);
        self.mark_dirty(ctx);
    }

    fn refresh_after_removal(&mut self, relative: &Path, ctx: &egui::Context) {
        self.folders.retain(|folder| !folder.starts_with(relative));
        self.reindex();
        self.arrivals.retain(|id, _| self.by_id.contains_key(id));
        if self
            .selected
            .is_some_and(|id| !self.by_id.contains_key(&id))
        {
            self.selected = None;
        }
        // Ignore snapshots taken before the item was removed.
        self.restart_scan(ctx);
    }

    fn restart_scan(&mut self, ctx: &egui::Context) {
        self.pending_scan = None;
        self.scan_again = false;
        self.start_scan(ctx);
    }

    fn selected(&self) -> Option<&Card> {
        self.selected
            .and_then(|id| self.by_id.get(&id))
            .map(|&i| &self.layout.cards[i])
    }

    fn connect(&mut self, from: u64, to: u64, ctx: &egui::Context) {
        if from == to || !self.by_id.contains_key(&from) || !self.by_id.contains_key(&to) {
            return;
        }
        if !self
            .layout
            .wires
            .iter()
            .any(|wire| wire.other(from) == Some(to))
        {
            self.layout.wires.push(Wire {
                from,
                to,
                label: String::new(),
            });
            self.mark_dirty(ctx);
        }
        self.selected = Some(from);
        self.all_selected = false;
    }
}

#[derive(Default)]
struct NewProject {
    name: String,
    location: Option<PathBuf>,
    error: Option<String>,
}

#[derive(Clone, Copy)]
struct ExportDrag {
    card: u64,
    press: Pos2,
    grab_offset: Vec2,
    moved: bool,
}

fn export_footer(bounds: Rect, canvas: Rect, zoom: f32) -> Rect {
    let hit = bounds
        .expand((10.0 * zoom).clamp(2.0, 8.0))
        .intersect(canvas);
    Rect::from_min_max(
        pos2(hit.left(), (bounds.bottom() - 42.0 * zoom).max(hit.top())),
        hit.max,
    )
}

#[derive(Debug, PartialEq)]
enum ExportStep {
    Preview(Pos2),
    DropOnCanvas(Pos2),
    HandOff,
    Cancel,
}

fn export_step(
    window: Rect,
    in_canvas: bool,
    cursor: Pos2,
    held: bool,
    native_held: bool,
) -> ExportStep {
    if window.contains(cursor) {
        if held {
            ExportStep::Preview(cursor)
        } else if in_canvas {
            ExportStep::DropOnCanvas(cursor)
        } else {
            ExportStep::Cancel
        }
    } else if native_held {
        ExportStep::HandOff
    } else {
        ExportStep::Cancel
    }
}

struct Grid {
    data: PathBuf,
    theme: Theme,
    theme_path: PathBuf,
    theme_error: Option<String>,
    settings: Settings,
    active: Option<Active>,
    sidebar: bool,
    sidebar_width: Option<f32>,
    project_query: String,
    back_projects: Vec<Option<String>>,
    forward_projects: Vec<Option<String>>,
    file_query: String,
    list: bool,
    folder_view: bool,
    deletion: Option<Deletion>,
    search: bool,
    focus_search: bool,
    option_search: Option<String>,
    focus_option_search: bool,
    edit_menu_open: bool,
    edit_text_target: Option<egui::Id>,
    center_on: Option<u64>,
    picker_import: Vec<PathBuf>,
    paste_import: bool,
    new_project: Option<NewProject>,
    focus_new_project: bool,
    wire_gesture: connections::WireGesture,
    export_drag: Option<ExportDrag>,
    export_handoff: Option<(PathBuf, u64)>,
    export_release: Option<Pos2>,
    status: String,
    imports: Vec<Receiver<ImportResult>>,
    thumbs: HashMap<PathBuf, Option<egui::TextureHandle>>,
    thumbnail_order: VecDeque<PathBuf>,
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
        Self::open(data, ctx, startup)
    }

    fn open(data: PathBuf, ctx: &egui::Context, startup: Instant) -> std::io::Result<Self> {
        let mut settings: Settings = storage::load(&data.join("settings.json"))?;
        if settings.version > PROJECT_FILE_VERSION {
            return Err(std::io::Error::other(
                "This Grid. data was created by a newer version",
            ));
        }
        settings.migrate_projects();
        settings.version = PROJECT_FILE_VERSION;
        let theme_path = std::env::current_dir()
            .ok()
            .map(|dir| dir.join("theme.css"))
            .filter(|path| path.is_file())
            .unwrap_or_else(|| data.join("theme.css"));
        let (theme, theme_error) = match Theme::load(&theme_path) {
            Ok(theme) => (theme, None),
            Err(error) => (Theme::default(), Some(error)),
        };
        ctx.set_theme(egui::Theme::Dark);
        design::apply(theme, ctx);
        ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(
            design::app_icon(theme).into(),
        )));

        let mut grid = Self {
            data,
            theme,
            theme_path,
            theme_error,
            settings,
            active: None,
            sidebar: true,
            sidebar_width: None,
            project_query: String::new(),
            back_projects: Vec::new(),
            forward_projects: Vec::new(),
            file_query: String::new(),
            list: false,
            folder_view: false,
            deletion: None,
            search: false,
            focus_search: false,
            option_search: None,
            focus_option_search: false,
            edit_menu_open: false,
            edit_text_target: None,
            center_on: None,
            picker_import: Vec::new(),
            paste_import: false,
            new_project: None,
            focus_new_project: false,
            wire_gesture: Default::default(),
            export_drag: None,
            export_handoff: None,
            export_release: None,
            status: String::new(),
            imports: Vec::new(),
            thumbs: HashMap::new(),
            thumbnail_order: VecDeque::new(),
            thumbnail_worker: None,
            startup: Some(startup),
        };
        grid.restore(ctx);
        grid.save_settings();
        Ok(grid)
    }

    fn theme_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("Theme", |ui| {
            if ui.button("Open theme.css").clicked() {
                self.theme_error = self.open_theme().err();
                if self.theme_error.is_none() {
                    ui.close();
                }
            }
            if ui.button("Reload theme").clicked() {
                self.theme_error = self.reload_theme(ui.ctx()).err();
                if self.theme_error.is_none() {
                    ui.close();
                }
            }
            if let Some(error) = &self.theme_error {
                ui.colored_label(self.theme.danger, error);
            }
        });
    }

    fn reload_theme(&mut self, ctx: &egui::Context) -> Result<(), String> {
        let theme = Theme::load(&self.theme_path)?;
        self.theme = theme;
        design::apply(theme, ctx);
        ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(
            design::app_icon(theme).into(),
        )));
        Ok(())
    }

    fn open_theme(&self) -> Result<(), String> {
        let create = || -> std::io::Result<()> {
            use std::io::Write;
            fs::create_dir_all(self.theme_path.parent().expect("theme has a directory"))?;
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&self.theme_path)
            {
                Ok(mut file) => file.write_all(theme::STYLESHEET.as_bytes()),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
                Err(error) => Err(error),
            }
        };
        create().map_err(|error| format!("Could not create theme.css: {error}"))?;
        std::process::Command::new("notepad.exe")
            .arg(&self.theme_path)
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("Could not open theme.css: {error}"))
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
            .settings
            .projects
            .iter()
            .find(|p| Some(&p.id) == self.settings.active_project.as_ref())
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
        self.wire_gesture.cancel();
        self.export_drag = None;
        self.export_handoff = None;
        self.file_query.clear();
        self.picker_import.clear();
        self.search = false;
        self.list = false;
        self.thumbs.clear();
        self.thumbnail_order.clear();
        self.thumbnail_worker = None;
        self.settings.active_project = project.as_ref().map(|project| project.id.clone());
        if let Some(index) = project.as_ref().and_then(|project| {
            self.settings
                .projects
                .iter()
                .position(|item| item.id == project.id)
        }) {
            self.settings.projects[..=index].rotate_right(1);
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

    fn add_project(&mut self, root: PathBuf, managed: bool, ctx: &egui::Context) {
        let project = if let Some(project) = self.settings.projects.iter().find(|p| p.root == root)
        {
            project.clone()
        } else {
            let project = self
                .settings
                .detached_projects
                .iter()
                .position(|project| project.root == root)
                .map(|index| self.settings.detached_projects.remove(index))
                .unwrap_or_else(|| {
                    let stamp = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default();
                    Project {
                        id: format!("{}-{}", stamp.as_nanos(), std::process::id()),
                        root,
                        managed,
                    }
                });
            self.settings.projects.push(project.clone());
            project
        };
        self.select_project(project, ctx);
    }

    fn import_drop(
        &mut self,
        paths: Vec<PathBuf>,
        point: [f32; 2],
        copy: bool,
        ctx: &egui::Context,
    ) {
        let Some(active) = &self.active else { return };
        let project = active.project.clone();
        let repaint = ctx.clone();
        let (sender, receiver) = mpsc::channel();
        let count = paths.len();
        std::thread::spawn(move || {
            let results = paths
                .into_iter()
                .map(|path| {
                    let result = if copy {
                        storage::copy_into_project(&project, &path)
                    } else {
                        storage::import(&project, &path)
                    };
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
                            if active.layout.is_hidden(&path) {
                                details.push(format!("{} is hidden in GRID.", path.display()));
                                continue;
                            }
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
                if self.thumbs.len() == THUMBNAIL_CACHE_SIZE {
                    if let Some(old) = self.thumbnail_order.pop_front() {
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
                self.thumbnail_order.push_back(path.clone());
                self.thumbnail_worker = None;
            }
        }
    }

    fn open_project_folder(&mut self, ctx: &egui::Context) {
        if let Some(root) = rfd::FileDialog::new()
            .set_title("Open an existing project folder")
            .pick_folder()
        {
            self.add_project(root, false, ctx);
        }
    }

    fn select_card(&mut self, id: u64, focus: bool) {
        if let Some(active) = &mut self.active {
            active.selected = Some(id);
            active.all_selected = false;
            if focus {
                self.list = false;
                self.center_on = Some(id);
            }
        }
    }

    fn folder_rows(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme;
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
                .color(theme.muted),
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
                    let folder_target = || DeleteTarget::Item {
                        project: active.project.clone(),
                        path: path.clone(),
                        folder: true,
                    };
                    let (_, row) = ui.allocate_space(vec2(ui.available_width(), 40.0));
                    let row_id = ui.id().with(path);
                    let dots_rect = Rect::from_center_size(
                        row.right_center() - vec2(18.0, 0.0),
                        Vec2::splat(32.0),
                    );
                    let label_rect =
                        Rect::from_min_max(row.min, pos2(dots_rect.left(), row.bottom()));
                    let hit = ui.interact(label_rect, row_id, Sense::click());
                    let dots = ui.interact(dots_rect, row_id.with("actions"), Sense::click());
                    let name = path.display().to_string();
                    hit.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name)
                    });
                    dots.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Folder actions")
                    });
                    let hover = design::ease(
                        ui.ctx(),
                        row_id.with("hover"),
                        hit.hovered() || dots.hovered() || hit.has_focus(),
                    );
                    let painter = ui.painter();
                    painter.rect_filled(
                        row,
                        theme.button_radius.round() as u8,
                        theme.hover.gamma_multiply(hover * 0.6),
                    );
                    let icon = Rect::from_center_size(
                        row.left_center() + vec2(17.0, 0.0),
                        Vec2::splat(20.0),
                    );
                    design::chrome_icon(painter, icon, design::Icon::Folder, theme.muted);
                    let galley = design::fit_line(
                        painter,
                        &name,
                        egui::FontId::proportional(theme.body_size),
                        theme.text,
                        label_rect.width() - 45.0,
                    );
                    painter.galley(
                        row.left_center() + vec2(35.0, -galley.size().y / 2.0),
                        galley,
                        theme.text,
                    );
                    design::paint_chrome_button(ui, theme, design::Icon::More, &dots, false, true);
                    let dots = dots.on_hover_text("Folder actions");
                    let hit = hit.on_hover_text(&name);
                    if hit.double_clicked() {
                        if let Err(error) = open_file(&absolute) {
                            self.status = error;
                        }
                    }
                    let mut folder_menu = |ui: &mut egui::Ui| {
                        if design::menu_action(ui, theme, design::Icon::Open, "Open in Explorer") {
                            if let Err(error) = open_file(&absolute) {
                                self.status = error;
                            }
                        }
                        ui.separator();
                        if let Some(action) =
                            Deletion::menu(ui, theme, "folder", true, folder_target)
                        {
                            deletion = Some(action);
                        }
                    };
                    design::context_menu(&hit, &mut folder_menu);
                    design::button_menu(&dots, folder_menu);
                }
            });
        if deletion.is_some() {
            self.deletion = deletion;
        }
    }

    fn results(&mut self, ui: &mut egui::Ui, focus: bool) {
        let theme = self.theme;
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
                .color(theme.muted),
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
                        theme.muted
                    };
                    let highlight = design::ease(
                        ui.ctx(),
                        hit.id.with("hover"),
                        hit.hovered() || active.all_selected || active.selected == Some(card.id),
                    );
                    painter.rect_filled(row, 7, theme.card.gamma_multiply(highlight));
                    if !focus {
                        design::context_menu(&hit, |ui| {
                            if card.present {
                                if design::menu_action(ui, theme, design::Icon::Open, "Open file") {
                                    open = Some(active.project.root.join(&card.path));
                                }
                                ui.separator();
                            }
                            if let Some(action) =
                                Deletion::menu(ui, theme, "file", card.present, || {
                                    DeleteTarget::Item {
                                        project: active.project.clone(),
                                        path: card.path.clone(),
                                        folder: false,
                                    }
                                })
                            {
                                deletion = Some(action);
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
                        theme.text,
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
                        theme.muted,
                        width,
                    );
                    painter.galley(row.left_top() + vec2(42.0, 4.0), name, theme.text);
                    painter.galley(row.left_top() + vec2(42.0, 24.0), parent, theme.muted);
                    if !focus && hit.double_clicked() && card.present {
                        open = Some(active.project.root.join(&card.path));
                    }
                    if hit.on_hover_text(card.path.display().to_string()).clicked() {
                        selected = Some(card.id);
                    }
                }
            });
        if deletion.is_some() {
            self.deletion = deletion;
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
        let theme = self.theme;
        let rect = ui.max_rect();
        let background = ui
            .interact(rect, ui.id().with("canvas_drag"), Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::Grab);
        let painter = ui.painter_at(rect);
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
        if background.clicked() {
            active.selected = None;
            active.all_selected = false;
        }
        let unobstructed = |point| {
            rect.contains(point)
                && ctx
                    .layer_id_at(point)
                    .is_none_or(|layer| layer == ui.layer_id())
        };
        let mut working_view = rect;
        if active.selected().is_some() {
            working_view.max.x -= inspector::width(rect) + 2.0 * inspector::GUTTER;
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
                    .fill(theme.panel)
                    .corner_radius(8)
                    .stroke(Stroke::new(1.0_f32, theme.border))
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
            target_pan = working_view.center() - rect.min - (point + CARD_SIZE / 2.0) * zoom;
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
            let usable = (working_view.size() - vec2(72.0, 100.0)).max(Vec2::splat(1.0));
            target_zoom = (usable.x / bounds.width())
                .min(usable.y / bounds.height())
                .clamp(0.08, 1.0);
            target_pan = working_view.center() - rect.min - bounds.center().to_vec2() * target_zoom;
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
        let (scroll, pinch, wheel) = ctx.input(|input| {
            let wheel = input.events.iter().rev().find_map(|event| match event {
                egui::Event::MouseWheel {
                    unit, modifiers, ..
                } => Some(modifiers.shift || matches!(unit, egui::MouseWheelUnit::Point)),
                _ => None,
            });
            (input.smooth_scroll_delta, input.zoom_delta(), wheel)
        });
        if let Some(pan) = wheel {
            active.scroll_pans = pan || chrome::precision_scroll(frame);
        }
        let pan_scroll = active.scroll_pans;
        let scroll_pan = if pan_scroll {
            scroll
        } else {
            vec2(scroll.x, 0.0)
        };
        let wheel_zoom = if pan_scroll {
            1.0
        } else {
            (scroll.y * 0.003).exp()
        };
        let scroll_zoom = pinch * wheel_zoom;
        let manual_pan = background.dragged_by(egui::PointerButton::Primary)
            || background.dragged_by(egui::PointerButton::Middle);
        let pointer = ctx
            .pointer_hover_pos()
            .filter(|pos| unobstructed(*pos))
            .filter(|_| self.export_drag.is_none());
        let scroll_motion = pointer.is_some()
            && (scroll_pan.length_sq() > 0.0001 || (scroll_zoom - 1.0).abs() > 0.0001);
        if manual_pan || scroll_motion || self.export_drag.is_some() {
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
        if manual_pan {
            pan += background.drag_delta();
        }
        if let Some(pointer) = pointer.filter(|_| scroll_motion) {
            pan += scroll_pan;
            let anchor = pointer - rect.min;
            let new_zoom = (zoom * scroll_zoom).clamp(0.08, 2.0);
            pan = anchor - (anchor - pan) * (new_zoom / zoom);
            zoom = new_zoom;
        }
        if active.layout.pan != [pan.x, pan.y] || active.layout.zoom.unwrap_or(1.0) != zoom {
            active.layout.pan = [pan.x, pan.y];
            active.layout.zoom = Some(zoom);
            active.mark_dirty(ctx);
        }
        let origin = rect.min + pan;
        let window = ctx.viewport_rect();
        let screen = |point: [f32; 2]| origin + Vec2::from(point) * zoom;
        let (press, release) = ctx.input(|input| {
            input
                .events
                .iter()
                .fold((None, None), |(press, release), event| match event {
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        ..
                    } => {
                        if *pressed {
                            (Some(*pos), None)
                        } else {
                            (press, Some(*pos))
                        }
                    }
                    _ => (press, release),
                })
        });
        let can_export = self.export_handoff.is_none()
            && self.deletion.is_none()
            && self.new_project.is_none()
            && self.option_search.is_none()
            && !self.search;
        if can_export && self.export_drag.is_none() && zoom >= 0.46 {
            if let Some(press) = press.filter(|&point| unobstructed(point)) {
                let hit = active.layout.cards.iter().rev().find_map(|card| {
                    let bounds = Rect::from_min_size(screen(card.point), CARD_SIZE * zoom);
                    let hit = bounds.expand((10.0 * zoom).clamp(2.0, 8.0)).intersect(rect);
                    hit.contains(press).then_some((card, bounds))
                });
                if let Some((card, bounds)) = hit {
                    if card.present && export_footer(bounds, rect, zoom).contains(press) {
                        self.export_drag = Some(ExportDrag {
                            card: card.id,
                            press,
                            grab_offset: press - bounds.min,
                            moved: false,
                        });
                    }
                }
            }
        }
        let export_in_progress = self.export_drag.is_some();
        let mut export_preview = None;
        if let Some(mut drag) = self.export_drag.take() {
            let cancelled = !can_export || ctx.input(|input| input.key_pressed(egui::Key::Escape));
            if !cancelled {
                let cursor = release
                    .or_else(|| native_cursor(frame, ctx.pixels_per_point()))
                    .or_else(|| ctx.pointer_hover_pos());
                if let Some((&index, cursor)) = active.by_id.get(&drag.card).zip(cursor) {
                    let native_held = release.is_none() && primary_button_down();
                    let held = release.is_none()
                        && (native_held || ctx.input(|input| input.pointer.primary_down()));
                    let card = &mut active.layout.cards[index];
                    drag.moved |= cursor.distance(drag.press) > 4.0;
                    if card.present {
                        if !drag.moved {
                            if held {
                                self.export_drag = Some(drag);
                                ctx.request_repaint_after(Duration::from_millis(12));
                            }
                        } else {
                            match export_step(
                                window,
                                unobstructed(cursor),
                                cursor,
                                held,
                                native_held,
                            ) {
                                ExportStep::Preview(cursor) => {
                                    export_preview = Some((drag.card, cursor - drag.grab_offset));
                                    self.export_drag = Some(drag);
                                    ctx.request_repaint_after(Duration::from_millis(12));
                                }
                                ExportStep::DropOnCanvas(cursor) => {
                                    card.point =
                                        ((cursor - drag.grab_offset - origin) / zoom).into();
                                    active.mark_dirty(ctx);
                                }
                                ExportStep::HandOff => {
                                    self.export_handoff = Some((
                                        active.project.root.join(&card.path),
                                        ctx.cumulative_frame_nr(),
                                    ));
                                    ctx.request_repaint();
                                }
                                ExportStep::Cancel => {}
                            }
                        }
                    }
                }
            }
        }
        // Move the model before painting cards or wires so they share the same frame.
        if let Some(dragged) = ctx
            .dragged_id()
            .filter(|_| !export_in_progress && ctx.current_pass_index() == 0)
        {
            let delta = ctx.input(|input| input.pointer.delta());
            if delta != Vec2::ZERO && ctx.input(|input| input.pointer.primary_down()) {
                if let Some(card) = active
                    .layout
                    .cards
                    .iter_mut()
                    .find(|card| ui.id().with(("card", card.id)) == dragged)
                {
                    let point = Vec2::from(card.point) + delta / zoom;
                    card.point = point.into();
                    active.camera = None;
                    active.mark_dirty(ctx);
                }
            }
        }
        let card_rect = |card: &Card| {
            let position = export_preview
                .filter(|(id, _)| *id == card.id)
                .map_or_else(|| screen(card.point), |(_, point)| point);
            Rect::from_min_size(position, CARD_SIZE * zoom)
        };
        let mut visible: Vec<_> = active
            .layout
            .cards
            .iter()
            .enumerate()
            .filter_map(|(index, card)| {
                let boundary = card_rect(card);
                (rect.intersects(boundary) || export_preview.is_some_and(|(id, _)| id == card.id))
                    .then_some((index, boundary))
            })
            .collect();
        if let Some((id, _)) = export_preview {
            if let Some(index) = visible
                .iter()
                .position(|(index, _)| active.layout.cards[*index].id == id)
            {
                let dragged = visible.remove(index);
                visible.push(dragged);
            }
        }
        let shift = ctx.input(|input| input.modifiers.shift);
        let gestures_enabled = self.deletion.is_none()
            && self.new_project.is_none()
            && self.option_search.is_none()
            && !self.search
            && self.export_drag.is_none()
            && self.export_handoff.is_none();
        let gesture_active = if gestures_enabled && (shift || self.wire_gesture.in_progress()) {
            let events = ctx.input(|input| input.events.clone());
            let targets: Vec<_> = visible
                .iter()
                .filter_map(|(index, bounds)| {
                    let card = &active.layout.cards[*index];
                    card.present.then_some((card.id, *bounds))
                })
                .collect();
            let (handled, connected) = self.wire_gesture.update(&events, &targets, unobstructed);
            if let Some((from, to)) = connected {
                active.connect(from, to, ctx);
                self.status.clear();
            }
            handled
        } else {
            self.wire_gesture.cancel();
            false
        };
        design::canvas_background(theme, &painter, rect, pan, zoom);
        for wire in &active.layout.wires {
            let Some((&from, &to)) = active.by_id.get(&wire.from).zip(active.by_id.get(&wire.to))
            else {
                continue;
            };
            let points = connections::curve(
                card_rect(&active.layout.cards[from]),
                card_rect(&active.layout.cards[to]),
            );
            let [start, _, _, end] = points;
            if !rect.intersects(Rect::from_two_pos(start, end).expand(100.0)) {
                continue;
            }
            let highlighted = active
                .selected
                .is_some_and(|id| id == wire.from || id == wire.to);
            let color = if highlighted {
                theme.accent
            } else {
                theme.wire
            };
            painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
                points,
                false,
                Color32::TRANSPARENT,
                Stroke::new(if highlighted { 1.7_f32 } else { 1.1_f32 }, color),
            ));
            if zoom >= 0.44 {
                for anchor in [start, end] {
                    painter.circle_filled(anchor, 2.7, color);
                }
            }
            if highlighted && zoom > 0.52 && !wire.label.trim().is_empty() {
                let galley = design::fit_line(
                    &painter,
                    wire.label.trim(),
                    egui::FontId::proportional(12.0),
                    theme.accent,
                    154.0,
                );
                let label =
                    Rect::from_center_size(start.lerp(end, 0.5), galley.size() + vec2(16.0, 7.0));
                painter.rect(
                    label,
                    6,
                    theme.panel,
                    Stroke::new(1.0_f32, theme.border),
                    egui::StrokeKind::Inside,
                );
                painter.galley(label.center() - galley.size() / 2.0, galley, theme.accent);
            }
        }

        let mut click = None;
        let mut delete_card = None;
        let mut open = None;
        let preview = self.wire_gesture.preview();
        if let Some((from, target, cursor)) = preview {
            if let Some(&index) = active.by_id.get(&from) {
                let from = card_rect(&active.layout.cards[index]);
                let end = target
                    .and_then(|id| active.by_id.get(&id))
                    .map(|&index| card_rect(&active.layout.cards[index]))
                    .unwrap_or_else(|| Rect::from_center_size(cursor, Vec2::ZERO));
                if from != end && !from.contains(end.center()) {
                    painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
                        connections::curve(from, end),
                        false,
                        Color32::TRANSPARENT,
                        Stroke::new(2.0_f32, theme.accent),
                    ));
                }
            }
        }
        let mut image_requests = Vec::new();
        let mut thumbnail_budget = THUMBNAIL_CACHE_SIZE / 2;
        for (i, card_rect) in visible {
            let card = &mut active.layout.cards[i];
            let exporting = export_preview.is_some_and(|(id, _)| id == card.id);
            let mut card_painter = if exporting {
                ctx.layer_painter(egui::LayerId::new(
                    egui::Order::Foreground,
                    egui::Id::new("file-drag-preview"),
                ))
                .with_clip_rect(window)
            } else {
                painter.clone()
            };
            if let Some(started) = active.arrivals.get(&card.id) {
                let t = (started.elapsed().as_secs_f32() / 0.27).min(1.0);
                card_painter.multiply_opacity(1.0 - 0.64 * (1.0 - t).powi(3));
            }
            let painter = card_painter;
            let selected = active.all_selected || active.selected == Some(card.id);
            let can_draw_detail = zoom >= 0.46;
            let footer = Rect::from_min_max(
                pos2(card_rect.left(), card_rect.bottom() - 35.0 * zoom),
                card_rect.max,
            );
            let handle = Rect::from_min_max(
                pos2(card_rect.right() - 35.0 * zoom, footer.top()),
                footer.max,
            );
            let grab_padding = (10.0 * zoom).clamp(2.0, 8.0);
            let card_hit = Rect::from_min_size(screen(card.point), card_rect.size())
                .expand(grab_padding)
                .intersect(rect);
            let export_handle = export_footer(
                Rect::from_min_size(screen(card.point), card_rect.size()),
                rect,
                zoom,
            );
            let response = ui
                .interact(
                    card_hit,
                    ui.id().with(("card", card.id)),
                    Sense::click_and_drag(),
                )
                .on_hover_text_at_pointer(card.path.display().to_string());
            let path = active.project.root.join(&card.path);
            let export =
                (card.present && can_draw_detail && export_handle.is_positive()).then(|| {
                    ui.interact(
                        export_handle,
                        ui.id().with(("file", card.id)),
                        Sense::click_and_drag(),
                    )
                    .on_hover_cursor(egui::CursorIcon::Grab)
                    .on_hover_text_at_pointer("Drag this footer into another app")
                });
            let handle_hovered = export.as_ref().is_some_and(egui::Response::hovered);
            let interaction = if let Some(export) = export {
                response.union(export)
            } else {
                response.clone()
            };
            if interaction.clicked() || response.drag_started_by(egui::PointerButton::Primary) {
                click = Some(card.id);
            }
            if !gesture_active && !shift && self.export_drag.is_none() {
                design::context_menu(&interaction, |ui| {
                    if card.present
                        && design::menu_action(ui, theme, design::Icon::Open, "Open file")
                    {
                        open = Some(path.clone());
                    }
                    if card.present {
                        ui.separator();
                    }
                    if let Some(action) =
                        Deletion::menu(ui, theme, "file", card.present, || DeleteTarget::Item {
                            project: active.project.clone(),
                            path: card.path.clone(),
                            folder: false,
                        })
                    {
                        delete_card = Some(action);
                    }
                });
            }
            if interaction.double_clicked() && card.present {
                open = Some(path.clone());
            }
            let moving_card = exporting || response.dragged_by(egui::PointerButton::Primary);
            let ext = storage::extension(&card.path);
            let tint = if card.present {
                design::asset_tint(&ext)
            } else {
                theme.muted
            };
            let hover = design::ease(
                ctx,
                response.id.with("hover"),
                response.hovered() || handle_hovered,
            );
            let connecting = preview
                .is_some_and(|(source, target, _)| source == card.id || target == Some(card.id));
            let selection =
                design::ease(ctx, response.id.with("selection"), selected || connecting);
            let dragging = design::ease(ctx, response.id.with("dragging"), moving_card);
            let border = theme
                .border
                .lerp_to_gamma(theme.muted.gamma_multiply(0.55), hover)
                .lerp_to_gamma(theme.accent, selection);
            let lift = hover * 1.5 + dragging * 3.0;
            painter.rect_filled(
                card_rect.translate(vec2(0.0, 3.0 + lift)),
                10,
                Color32::from_black_alpha(55),
            );
            let highlight = theme.card.lerp_to_gamma(theme.card_hover, hover);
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
            let thumbnail_candidate = card.present && is_thumbnail(&path) && thumbnail_budget > 0;
            if thumbnail_candidate {
                thumbnail_budget -= 1;
            }
            if let Some(Some(texture)) = self.thumbs.get(&path).filter(|_| card.present) {
                let size = texture.size_vec2();
                let frame = painter
                    .with_clip_rect(painter.clip_rect().intersect(preview.shrink(2.0 * zoom)));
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
                if thumbnail_candidate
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
            painter.rect_filled(chip_rect, 4, theme.card_label);
            painter.galley(chip_rect.center() - chip.size() / 2.0, chip, tint);
            painter.line_segment(
                [footer.left_top(), footer.right_top()],
                Stroke::new(1.0_f32, theme.border),
            );
            let title = design::fit_line(
                &painter,
                &card.name(),
                design::display_font((13.5 * zoom).max(8.0)),
                theme.text,
                footer.width() - 20.0 * zoom - if card.present { handle.width() } else { 0.0 },
            );
            painter.galley(
                pos2(
                    footer.left() + 10.0 * zoom,
                    footer.center().y - title.size().y / 2.0,
                ),
                title,
                theme.text,
            );
            if card.present {
                if handle_hovered {
                    painter.rect_filled(handle.shrink(4.0 * zoom), 5, theme.border);
                }
                design::external_arrow(
                    &painter,
                    handle.center(),
                    14.0 * zoom,
                    if handle_hovered {
                        theme.accent
                    } else {
                        theme.muted
                    },
                );
            }
            painter.rect_stroke(
                card_rect,
                10,
                Stroke::new(if selected { 1.5_f32 } else { 1.0_f32 }, border),
                egui::StrokeKind::Inside,
            );
        }
        if (gesture_active || shift) && ctx.pointer_hover_pos().is_some_and(unobstructed) {
            ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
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
            design::center_message(theme, &painter, rect, title, detail);
        }
        if !self.picker_import.is_empty() {
            let position = if active.layout.cards.is_empty() {
                vec2(32.0, 32.0)
            } else {
                (rect.center() - origin) / zoom - CARD_SIZE / 2.0
            };
            let paths = std::mem::take(&mut self.picker_import);
            let copy = std::mem::take(&mut self.paste_import);
            self.import_drop(paths, [position.x, position.y], copy, ctx);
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
                Stroke::new(2.0_f32, theme.accent),
                egui::StrokeKind::Inside,
            );
        }
        if self.deletion.is_none() && self.new_project.is_none() && !dropped.is_empty() {
            let pointer =
                native_cursor(frame, ctx.pixels_per_point()).or_else(|| ctx.pointer_hover_pos());
            match pointer {
                Some(pointer) if !rect.contains(pointer) => {
                    self.status = "Drop files onto the project canvas.".into()
                }
                _ => {
                    let point = (pointer.unwrap_or(rect.center()) - origin) / zoom;
                    self.import_drop(dropped, [point.x, point.y], false, ctx);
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
        if delete_card.is_some() {
            self.deletion = delete_card;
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
        let theme = self.theme;
        if self.search {
            let mut open = true;
            egui::Window::new("Find a file")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_TOP, [0.0, 70.0])
                .default_width(470.0)
                .show(ctx, |ui| {
                    let field = design::text_field(
                        ui,
                        theme,
                        &mut self.file_query,
                        "Filename, extension, or path",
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
        if let Some(mut project) = self.new_project.take() {
            let modal = egui::Modal::new(egui::Id::new("new-project"))
                .frame(design::dialog_frame(theme))
                .show(ctx, |ui| {
                    ui.set_width(390.0);
                    design::dialog_heading(ui, theme, "New project", design::Icon::NewFolder);
                    ui.label("Project name");
                    let field =
                        design::text_field(ui, theme, &mut project.name, "Name your project");
                    if std::mem::take(&mut self.focus_new_project) {
                        field.request_focus();
                    }
                    ui.add_space(4.0);
                    ui.label("Location (required)");
                    ui.horizontal(|ui| {
                        if ui.button("Choose folder").clicked() {
                            let mut picker = rfd::FileDialog::new()
                                .set_title("Choose where to create the project");
                            if let Some(location) = &project.location {
                                picker = picker.set_directory(location);
                            }
                            if let Some(location) = picker.pick_folder() {
                                project.location = Some(location);
                                project.error = None;
                            }
                        }
                        let location = project
                            .location
                            .as_deref()
                            .map(|path| path.display().to_string());
                        let caption = location.as_deref().unwrap_or("No folder selected");
                        ui.add(
                            egui::Label::new(RichText::new(caption).color(theme.muted)).truncate(),
                        )
                        .on_hover_text(caption);
                    });
                    if let Some(error) = &project.error {
                        ui.colored_label(theme.danger, error);
                    }
                    ui.add_space(6.0);
                    let valid = project.location.is_some() && !project.name.trim().is_empty();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let create = ui
                            .add_enabled(valid, design::primary(theme, "Create project"))
                            .clicked()
                            || valid
                                && field.lost_focus()
                                && ui.input(|input| input.key_pressed(egui::Key::Enter));
                        (create, ui.button("Cancel").clicked())
                    })
                    .inner
                });
            if !modal.inner.1 && !modal.should_close() {
                if let Some(location) = project.location.as_ref().filter(|_| modal.inner.0) {
                    match storage::new_project(location, &project.name) {
                        Ok(root) => self.add_project(root, true, ctx),
                        Err(error) => {
                            project.error = Some(format!("Could not create project: {error}"));
                            self.new_project = Some(project);
                        }
                    }
                } else {
                    self.new_project = Some(project);
                }
            }
        }
    }
}

impl eframe::App for Grid {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some(pos) = self.export_release.take() {
            raw.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: raw.modifiers,
            });
        }
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if self
            .export_handoff
            .as_ref()
            .is_some_and(|(_, frame)| *frame != ctx.cumulative_frame_nr())
        {
            if let Some((path, _)) = self.export_handoff.take() {
                ctx.stop_dragging();
                if primary_button_down() {
                    if let Err(error) = file_drag(frame, path) {
                        self.status = error;
                    }
                }
                // Windows can consume the button-up inside its modal drag loop.
                self.export_release =
                    native_cursor(frame, ctx.pixels_per_point()).or(ctx.pointer_latest_pos());
                ctx.request_repaint();
            }
        }
        let theme = self.theme;
        if let Some(message) = self
            .active
            .as_mut()
            .and_then(|active| active.update_files(ctx))
        {
            self.status = message;
        }
        self.finish_imports(ctx);
        self.finish_thumbnail(ctx);
        self.canvas_edit_shortcuts(ctx);
        if self
            .active
            .as_ref()
            .and_then(|active| active.dirty_at)
            .is_some_and(|when| Instant::now() >= when)
        {
            self.flush();
        }
        if self.deletion.is_none()
            && self.new_project.is_none()
            && self.option_search.is_none()
            && self.active.is_some()
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::K))
        {
            self.search = true;
            self.focus_search = true;
        }
        let caption = self.toolbar(ctx);
        self.sidebar(ctx);
        if self.list {
            self.wire_gesture.cancel();
            self.export_drag = None;
        }
        let file_transition = design::ease(ctx, egui::Id::new("files-view-transition"), self.list);
        let view_opacity = if self.list {
            file_transition
        } else {
            1.0 - file_transition
        };
        let content = egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(if self.list {
                theme.background
            } else {
                theme.panel
            }))
            .show(ctx, |ui| {
                let content = ui.max_rect();
                ui.multiply_opacity(0.8 + 0.2 * view_opacity);
                if self.active.is_none() {
                    design::canvas_background(
                        theme,
                        &ui.painter_at(ui.max_rect()),
                        ui.max_rect(),
                        Vec2::ZERO,
                        1.0,
                    );
                } else if self.list {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(20, 15))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(design::heading(theme, "Project files", 24.0));
                                ui.selectable_value(&mut self.folder_view, false, "All files");
                                ui.selectable_value(&mut self.folder_view, true, "Folders");
                            });
                            design::text_field(
                                ui,
                                theme,
                                &mut self.file_query,
                                "Find files by name, type, or path…",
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
                content
            })
            .inner;
        self.details(ctx, content);
        self.dialogs(ctx);
        self.option_search_dialog(ctx);
        self.delete_dialog(ctx, frame);
        chrome::window_frame(ctx, self.theme, frame, caption);
        if let Some(start) = self.startup.take() {
            chrome::configure_window(frame, ctx.pixels_per_point());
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

fn primary_button_down() -> bool {
    use windows_sys::Win32::UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON},
        WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON},
    };
    // The native drag loop needs the button's current physical state.
    unsafe {
        let button = if GetSystemMetrics(SM_SWAPBUTTON) == 0 {
            VK_LBUTTON
        } else {
            VK_RBUTTON
        };
        GetAsyncKeyState(i32::from(button)) < 0
    }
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
    fn footer_drag_moves_inside_and_hands_off_only_when_held_outside() {
        let window = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let inside = pos2(380.0, 220.0);
        let outside = pos2(813.0, 220.0);
        assert_eq!(
            export_step(window, true, inside, true, true),
            ExportStep::Preview(inside)
        );
        assert_eq!(
            export_step(window, true, inside, false, false),
            ExportStep::DropOnCanvas(inside)
        );
        assert_eq!(
            export_step(window, false, inside, false, false),
            ExportStep::Cancel
        );
        assert_eq!(
            export_step(window, false, outside, true, true),
            ExportStep::HandOff
        );
        assert_eq!(
            export_step(window, false, outside, true, false),
            ExportStep::Cancel
        );
    }

    #[test]
    fn connecting_twice_keeps_one_link_and_preserves_its_name() -> std::io::Result<()> {
        let directory = tempfile::tempdir()?;
        let ctx = egui::Context::default();
        let project = Project {
            id: "links".into(),
            root: directory.path().to_owned(),
            managed: false,
        };
        let mut active = Active::new(project, Layout::default(), &ctx);
        active.add_file("first.txt".into(), None);
        active.add_file("second.txt".into(), None);
        let from = active.layout.cards[0].id;
        let to = active.layout.cards[1].id;
        active.connect(from, to, &ctx);
        assert_eq!(active.layout.wires.len(), 1);
        assert!(active.layout.wires[0].label.is_empty());
        active.layout.wires[0].label = "Reference".into();
        active.connect(to, from, &ctx);
        active.connect(from, from, &ctx);
        assert_eq!(active.layout.wires.len(), 1);
        let file = directory.path().join("layout.json");
        storage::save(&file, &active.layout)?;
        let restored: Layout = storage::load(&file)?;
        assert_eq!(restored.wires[0].label, "Reference");
        assert_eq!(restored.wires[0].other(from), Some(to));
        Ok(())
    }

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
