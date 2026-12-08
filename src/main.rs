#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app_accent;
#[cfg(test)]
mod canvas_benchmark;
mod canvas_groups;
mod canvas_history;
mod chrome;
mod connections;
mod deletion;
mod design;
mod document_preview;
mod edit;
mod grid_ai;
mod grid_ai_runtime;
mod import_history;
mod import_progress;
mod hidden_items;
mod inspector;
mod keyboard;
mod motion;
mod office_thumbnail;
mod option_search;
mod organization;
mod photoshop_preview;
mod preferences;
mod preview;
mod preview_page;
mod project_recovery;
mod quick_preview;
use deletion::{DeleteTarget, Deletion};
mod storage;
mod watching;
mod workspace;

mod text_thumbnail;
mod theme;
mod thumbnails;
use theme::Theme;
use thumbnails::{Size as ThumbnailSize, Thumbnails};

use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, Vec2, pos2, vec2};
use notify::{Event, RecommendedWatcher};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};
use import_progress::Phase as ImportPhase;
use storage::{Card, Layout, Project, Settings, Wire};

const CARD_SIZE: Vec2 = vec2(195.0, 112.0);
const CELL: Vec2 = vec2(219.0, 136.0);
const PROJECT_FILE_VERSION: u32 = 2;

struct ImportResult {
    moving: bool,
    project: String,
    items: Vec<(PathBuf, std::io::Result<storage::Imported>)>,
    point: [f32; 2],
    first_new_id: u64,
    group_imports: bool,
    ai_error: Option<String>,
}

fn main() -> eframe::Result {
    if let Some(argument) = std::env::args_os().nth(1) {
        if argument == "--grid-pdf-helper" {
            preview::pdf_helper(std::io::stdout().lock());
            return Ok(());
        }
        if argument == "--grid-recycle-helper" {
            match std::env::args_os()
                .nth(2)
                .ok_or_else(|| "Missing file path.".to_owned())
                .and_then(|path| deletion::recycle_helper(Path::new(&path)))
            {
                Ok(()) => return Ok(()),
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(1);
                }
            }
        }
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

enum CanvasFit {
    Project,
    Selection,
    Group(usize),
}

struct Active {
    project: Project,
    layout: Layout,
    by_path: BTreeMap<PathBuf, usize>,
    by_id: HashMap<u64, usize>,
    inspector: inspector::Visibility,
    selected: Option<u64>,
    selection: HashSet<u64>,
    watcher: Option<RecommendedWatcher>,
    events: Option<Receiver<notify::Result<Event>>>,
    pending_scan: Option<Receiver<Vec<storage::Snapshot>>>,
    folders: BTreeSet<PathBuf>,
    excluded: Vec<PathBuf>,
    watch_overflow: Arc<AtomicBool>,
    pending_paths: BTreeSet<PathBuf>,
    watch_check_at: Instant,
    scanned: bool,
    scan_again: bool,
    rescan_at: Option<Instant>,
    pending_rename: Option<(PathBuf, Option<usize>, Instant)>,
    dirty_at: Option<Instant>,
    activity: bool,
    changed_previews: HashSet<PathBuf>,
    reset_previews: bool,
    fading_wires: Vec<(u64, u64, Instant)>,
    arrivals: HashMap<u64, Instant>,
    camera: Option<CameraTransition>,
    rename_group: Option<(usize, String, bool)>,
    inspected_group: Option<(usize, String)>,
    middle_pan: bool,
    marquee: Option<(Pos2, bool)>,
    history: canvas_history::History,
    card_drag: Option<HashSet<u64>>,
    drag_widget: Option<egui::Id>,
    drag_paused: bool,
    click_to_drop: bool,
    drag_cursor: Option<Pos2>,
    empty_drag_start: Option<(usize, [f32; 2])>,
    move_start: Option<HashMap<u64, [f32; 2]>>,
}

impl Active {
    fn new(
        project: Project,
        mut layout: Layout,
        excluded: Vec<PathBuf>,
        ctx: &egui::Context,
    ) -> Self {
        let mut grouped = HashSet::new();
        for group in &mut layout.folders {
            group.members.retain(|id| grouped.insert(*id));
        }
        layout.folders.retain(|group| group.anchor.is_some() || !group.members.is_empty() || layout.visibility.keeps_group(group.hidden_key));
        for card in &mut layout.cards {
            card.search_text = Card::search_key(&card.path);
        }
        layout.next_id = layout
            .next_id
            .max(layout.cards.iter().map(|c| c.id + 1).max().unwrap_or(1));
        let mut active = Self {
            project,
            layout,
            by_path: BTreeMap::new(),
            by_id: HashMap::new(),
            inspector: Default::default(),
            selected: None,
            selection: HashSet::new(),
            watcher: None,
            events: None,
            pending_scan: None,
            folders: BTreeSet::new(),
            excluded,
            watch_overflow: Arc::new(AtomicBool::new(false)),
            pending_paths: BTreeSet::new(),
            watch_check_at: Instant::now() + watching::WATCH_CHECK,
            scanned: false,
            scan_again: false,
            rescan_at: None,
            pending_rename: None,
            dirty_at: None,
            activity: false,
            changed_previews: HashSet::new(),
            reset_previews: false,
            fading_wires: Vec::new(),
            arrivals: HashMap::new(),
            camera: None,
            rename_group: None,
            inspected_group: None,
            middle_pan: false,
            marquee: None,
            history: Default::default(),
            card_drag: None,
            drag_widget: None,
            drag_paused: false,
            click_to_drop: false,
            drag_cursor: None,
            empty_drag_start: None,
            move_start: None,
        };
        active.reindex();
        active.start_watcher(ctx);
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

    fn mark_dirty(&mut self, ctx: &egui::Context) {
        self.dirty_at = Some(Instant::now() + Duration::from_millis(350));
        ctx.request_repaint_after(Duration::from_millis(350));
    }

    fn mark_edited(&mut self, ctx: &egui::Context) {
        self.activity = true;
        self.mark_dirty(ctx);
    }

    fn translate_cards(&mut self, id: u64, delta: Vec2) {
        let group = self.selection.contains(&id);
        for card in &mut self.layout.cards {
            if card.id == id || group && self.selection.contains(&card.id) {
                card.point = (Vec2::from(card.point) + delta).into();
            }
        }
    }

    fn inspected_group_index(&self) -> Option<usize> {
        let (index, name) = self.inspected_group.as_ref()?;
        self.layout
            .folders
            .get(*index)
            .filter(|g| &g.name == name)
            .map(|_| *index)
    }

    fn inspect_group(&mut self, index: usize) {
        self.clear_selection();
        self.inspected_group = Some((index, self.layout.folders[index].name.clone()));
        self.inspector.open();
    }

    fn clear_selection(&mut self) {
        self.inspected_group = None;
        self.selected = None;
        self.selection.clear();
    }

    fn select(&mut self, id: u64, toggle: bool) {
        self.inspected_group = None;
        if !toggle {
            self.clear_selection();
        }
        if self.selection.insert(id) {
            self.selected = Some(id);
        } else {
            self.selection.remove(&id);
            if self.selected == Some(id) {
                self.selected = self.selection.iter().copied().min();
            }
        }
    }

    fn select_all(&mut self, query: &str) {
        self.clear_selection();
        self.selection
            .extend(self.layout.cards.iter().filter_map(|card| {
                (card.present && storage::matches_search(&card.search_text, query))
                    .then_some(card.id)
            }));
        self.selected = self.selection.iter().copied().min();
    }

    fn prune_selection(&mut self) {
        self.selection.retain(|id| self.by_id.contains_key(id));
        if self
            .selected
            .is_some_and(|id| !self.selection.contains(&id))
        {
            self.selected = self.selection.iter().copied().min();
        }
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
                let id = card.id;
                self.select(id, false);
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
            identity: None,
            id,
            search_text: Card::search_key(&path),
            path: path.clone(),
            point: point.unwrap_or(default_point),
            present: true,
            stamp: None,
        });
        self.by_path.insert(path, index);
        self.by_id.insert(id, index);
        if point.is_some() {
            self.select(id, false);
        }
    }

    fn apply_rename(&mut self, old: &Path, new: &Path) -> bool {
        let (Ok(old), Ok(new)) = (
            old.strip_prefix(&self.project.root),
            new.strip_prefix(&self.project.root),
        ) else {
            return false;
        };
        if self.reconcile_hidden(new) { return true; }
        if old == new
            || old.as_os_str().is_empty()
            || new.as_os_str().is_empty()
            || self.ignores(old)
            || self.ignores(new)
        {
            return false;
        }
        let changes: Vec<_> = if let Some(&index) = self.by_path.get(old) {
            vec![(index, new.to_owned())]
        } else {
            self.by_path
                .range(old.to_owned()..)
                .map_while(|(path, &index)| {
                    path.strip_prefix(old)
                        .ok()
                        .map(|suffix| (index, new.join(suffix)))
                })
                .collect()
        };
        let mut changed = false;
        for (index, path) in changes {
            if self.layout.is_hidden(&path) || self.by_path.contains_key(&path) {
                continue;
            }
            let card = &mut self.layout.cards[index];
            if card.identity.is_some() && hidden_items::identity(&self.project.root.join(&path)) != card.identity { continue; }
            self.by_path.remove(&card.path);
            self.by_path.insert(path.clone(), index);
            card.search_text = Card::search_key(&path);
            card.path = path;
            changed = true;
        }
        changed
    }

    fn remove_items(&mut self, relative: &Path, ctx: &egui::Context) {
        self.layout.remove_items(relative);
        self.refresh_after_removal(relative, ctx);
        self.mark_edited(ctx);
    }

    fn refresh_after_removal(&mut self, relative: &Path, ctx: &egui::Context) {
        self.folders.retain(|folder| !folder.starts_with(relative));
        self.refresh_indexes_after_removal(ctx);
    }

    fn refresh_indexes_after_removal(&mut self, ctx: &egui::Context) {
        self.reindex();
        self.arrivals.retain(|id, _| self.by_id.contains_key(id));
        self.prune_selection();
        // Ignore snapshots taken before the item was removed.
        self.restart_scan(ctx);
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
            let wire = Wire {
                from,
                to,
                label: String::new(),
            };
            self.history.wires(Vec::new(), vec![wire.clone()]);
            self.layout.wires.push(wire);
            self.mark_edited(ctx);
        }
        self.select(from, false);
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
    paused: bool,
    click_to_drop: bool,
}

fn export_handle(bounds: Rect, canvas: Rect, zoom: f32, titles_only: bool) -> Rect {
    let hit = bounds
        .expand((10.0 * zoom).clamp(2.0, 8.0))
        .intersect(canvas);
    if titles_only {
        return Rect::from_min_max(
            pos2((bounds.right() - 35.0 * zoom).max(hit.left()), hit.top()),
            hit.max,
        );
    }
    Rect::from_min_max(
        pos2(hit.left(), (bounds.bottom() - 35.0 * zoom).max(hit.top())),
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
    logo: egui::TextureHandle,
    preferences: Option<preferences::Preferences>,
    ai_runtime: grid_ai_runtime::Runtime,
    rename_batch: Option<grid_ai::Batch>,
    rename_undo: HashMap<String, Vec<Vec<grid_ai::UndoRename>>>,
    ai_review: Option<grid_ai::Review>,
    rename_drafts: std::collections::BTreeMap<u64, grid_ai::Review>,
    settings: Settings,
    active: Option<Active>,
    project_histories: HashMap<String, canvas_history::History>,
    save_error: Option<String>,
    pending_transition: Option<project_recovery::Transition>,
    relink: Option<project_recovery::Relink>,
    sidebar: bool,
    cutter: connections::Cutter,
    preview_editor: Option<quick_preview::Editor>,
    preview_loading: Option<(PathBuf, Instant)>,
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
    hidden_items_open: bool,
    focus_option_search: bool,
    edit_menu_open: bool,
    edit_text_target: Option<egui::Id>,
    center_on: Option<u64>,
    fit_target: Option<CanvasFit>,
    picker_import: Vec<PathBuf>,
    paste_import: bool,
    move_import: bool,
    right_hover: bool,
    left_hover: bool,
    drop_choice: Option<(Vec<PathBuf>, [f32; 2])>,
    organization: Option<organization::Review>,
    option_index: usize,
    new_project: Option<NewProject>,
    focus_new_project: bool,
    wire_gesture: connections::WireGesture,
    export_drag: Option<ExportDrag>,
    export_handoff: Option<(PathBuf, u64)>,
    export_release: Option<Pos2>,
    canvas_drag_modifiers: Option<egui::Modifiers>,
    canvas_wire_button: bool,
    cut: std::collections::HashSet<PathBuf>,
    cut_sequence: u32,
    cut_cards: Vec<(String,u64,PathBuf)>,
    cut_ids: std::collections::HashMap<PathBuf,(u32,u64)>,
    images: Vec<Receiver<Result<PathBuf,String>>>,
    status: String,
    rename_notice: Option<(String, u64, String)>,
    conflicts: std::sync::Arc<
        std::sync::Mutex<
            std::collections::VecDeque<(PathBuf, PathBuf, mpsc::Sender<organization::Decision>)>,
        >,
    >,
    imports: Vec<import_progress::Job>,
    import_history: import_history::History,
    thumbnails: Thumbnails,
    app_accents: app_accent::AppAccents,
    hovered_file: Option<u64>,
    focused_file: Option<u64>,
    quick_preview: Option<u64>,
    surfaces: motion::Surfaces,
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
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let mut settings: Settings = storage::load(&data.join("settings.json"))?;
        if settings.version > PROJECT_FILE_VERSION {
            return Err(std::io::Error::other(
                "This Grid. data was created by a newer version",
            ));
        }
        settings.migrate_projects();
        settings.version = PROJECT_FILE_VERSION;
        let theme = Theme::new(settings.appearance).with_accent(settings.accent);
        design::apply(theme, ctx);
        let icon = design::app_icon(theme);
        let logo = ctx.load_texture(
            "Grid logo",
            egui::ColorImage::from(&icon),
            egui::TextureOptions::LINEAR,
        );
        ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(icon.into())));

        let thumbnails = Thumbnails::new(&data, ctx);
        let import_history = import_history::History::open(&data);
        let mut grid = Self {
            data,
            theme,
            logo,
            preferences: None,
            ai_runtime: Default::default(),
            ai_review: None,
            rename_batch: None,
            rename_undo: HashMap::new(),
            rename_drafts: Default::default(),
            settings,
            active: None,
            project_histories: HashMap::new(),
            save_error: None,
            pending_transition: None,
            relink: None,
            sidebar: true,
            cutter: Default::default(),
            preview_editor: None,
            preview_loading: None,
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
            hidden_items_open: false,
            focus_option_search: false,
            edit_menu_open: false,
            edit_text_target: None,
            center_on: None,
            fit_target: None,
            picker_import: Vec::new(),
            paste_import: false,
            move_import: false,
            right_hover: false,
            left_hover: false,
            drop_choice: None,
            organization: None,
            option_index: 0,
            new_project: None,
            focus_new_project: false,
            wire_gesture: Default::default(),
            export_drag: None,
            export_handoff: None,
            export_release: None,
            canvas_drag_modifiers: None,
            canvas_wire_button: false,
            cut: Default::default(), cut_sequence: 0, cut_cards: Vec::new(), cut_ids: Default::default(), images: Vec::new(), status: String::new(),
            conflicts: Default::default(),
            rename_notice: None,
            imports: Vec::new(),
            import_history,
            thumbnails,
            app_accents: Default::default(),
            hovered_file: None,
            focused_file: None,
            quick_preview: None,
            surfaces: Default::default(),
            startup: Some(startup),
        };
        grid.restore(ctx);
        grid.save_settings();
        Ok(grid)
    }

    fn set_appearance(&mut self, mode: theme::Mode, ctx: &egui::Context) {
        self.settings.appearance = mode;
        self.theme = Theme::new(mode).with_accent(self.settings.accent);
        design::apply(self.theme, ctx);
        let icon = design::app_icon(self.theme);
        self.logo
            .set(egui::ColorImage::from(&icon), egui::TextureOptions::LINEAR);
        ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(icon.into())));
        self.save_settings();
        ctx.request_repaint();
    }

    fn save_settings(&mut self) {
        if let Err(error) = storage::save(&self.data.join("settings.json"), &self.settings) {
            self.status = format!("Could not save settings: {error}");
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let Some(active) = &mut self.active else {
            return Ok(());
        };
        if active.dirty_at.take().is_some() {
            let path = self
                .data
                .join("layouts")
                .join(format!("{}.json", active.project.id));
            if let Err(error) = storage::save(&path, &active.layout) {
                active.dirty_at = Some(Instant::now() + Duration::from_secs(15));
                self.save_error = Some(format!("Could not save canvas: {error}"));
                return Err(error);
            }
        }
        self.save_error = None;
        Ok(())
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
        self.hidden_items_open = false;
        if self.active.as_ref().map(|a| &a.project.id) == project.as_ref().map(|p| &p.id) {
            return;
        }
        self.promote_active_project();
        self.rename_batch = None;
        if let Some(mut active) = self.active.take() {
            active.finish_move();
            self.project_histories.insert(active.project.id, active.history);
        }
        self.center_on = None;
        self.fit_target = None;
        self.wire_gesture.cancel();
        self.canvas_drag_modifiers = None;
        self.canvas_wire_button = false;
        self.export_drag = None;
        self.export_handoff = None;
        self.file_query.clear();
        self.picker_import.clear();
        self.organization = None;
        self.drop_choice = None;
        self.right_hover = false;
        self.left_hover = false;
        self.move_import = false;
        self.search = false;
        self.list = false;
        self.preview_editor = None;
        self.cutter = Default::default();
        self.thumbnails.clear_view();
        self.quick_preview = None;
        self.hovered_file = None;
        self.settings.active_project = project.as_ref().map(|project| project.id.clone());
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
                        self.status = "Project folder is unavailable.".into();
                    }
                    let excluded = storage::project_exclusions(&project.root, &self.data);
                    let mut active = Active::new(project, layout, excluded, ctx);
                    active.history = self.project_histories.remove(&active.project.id).unwrap_or_default();
                    self.active = Some(active);
                }
                Err(error) => {
                    self.status = format!("Could not read this project's saved canvas: {error}")
                }
            }
        }
        self.save_settings();
    }

    fn promote_active_project(&mut self) {
        let Some(active) = &mut self.active else {
            return;
        };
        if !std::mem::take(&mut active.activity) {
            return;
        }
        if let Some(index) = self
            .settings
            .projects
            .iter()
            .position(|p| p.id == active.project.id)
            && index > 0
        {
            self.settings.projects[..=index].rotate_right(1);
            self.save_settings();
        }
    }

    fn add_project(&mut self, root: PathBuf, managed: bool, ctx: &egui::Context) {
        self.request_transition(project_recovery::Transition::Open(root, managed), ctx);
    }

    fn register_project(&mut self, root: PathBuf, managed: bool) -> Project {
        self.promote_active_project();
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
            self.settings.projects.insert(0, project.clone());
            project
        };
        project
    }

    fn import_drop(
        &mut self,
        paths: Vec<PathBuf>,
        point: [f32; 2],
        copy: bool,
        ctx: &egui::Context,
    ) {
        let Some(active) = &self.active else { return };
        let moving = std::mem::take(&mut self.move_import);
        let expected = if moving && !self.cut.is_empty() { self.cut_ids.clone() } else { Default::default() };
        if paths.is_empty() {
            return;
        }
        let project = active.project.clone();
        let visibility = active.layout.visibility.clone();
        let paste_visibility = copy.then(|| visibility.clone());
        let repaint = ctx.clone();
        let ai = self.settings.auto_rename_imports.then(|| self.ai_runtime.client());
        let group_imports = !self.settings.disable_import_groups;
        let first_new_id = active.layout.next_id;
        let (sender, receiver) = mpsc::channel();
        let known_files: Vec<_> = active.by_path.keys()
            .chain(visibility.hidden_paths.iter())
            .cloned()
            .collect();
        let conflicts = std::sync::Arc::downgrade(&self.conflicts);
        let count = paths.len();
        let mut batch = match self.import_history.begin(&project, count) {
            Ok(batch) => batch,
            Err(error) => {
                self.status = format!("Could not start import: {error}");
                return;
            }
        };
        let (job, progress) =
            import_progress::Job::new(project.id.clone(), count, receiver, ctx.clone());
        if ai.is_some() { job.stage(&paths, point); }
        std::thread::spawn(move || {
            static TRANSFER: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let _guard = TRANSFER.lock().unwrap_or_else(|p| p.into_inner());
            let mut journal_failed = false;
            let mut ai_error = None;
            let results = paths
                .into_iter()
                .enumerate()
                .map(|(index, path)| {
                    progress.start(index, &path);
                    if journal_failed {
                        return (path, Err(std::io::Error::other("Import stopped because its history could not be saved.")));
                    }
                    if let Err(error) = batch.start_item(&path) {
                        journal_failed = true;
                        return (path, Err(error));
                    }
                    let preview = if ai.is_some() && ai_error.is_none() && path.is_file() && matches!(storage::category(&path), "Images" | "Design") {
                        preview::render(&path, 384, 384)
                    } else { None };
                    if let Some(image) = &preview {
                        let gray = image::DynamicImage::ImageRgba8(image.clone()).grayscale().into_rgba8();
                        progress.thumbnail(index, &gray);
                    }
                    let name_for_import = |status: &mut Option<String>| {
                        ai.as_ref().and_then(|client| {
                            if progress.stopped() { return None; }
                            progress.phase(ImportPhase::Naming);
                            grid_ai::import_name(client, &path, preview.as_ref(), status, |_| {
                                if progress.stopped() { return Err(std::io::ErrorKind::Interrupted.into()); }
                                Ok(())
                            }).filter(|_| !progress.stopped())
                        })
                    };
                    let copy_progress =
                        |fraction| progress.phase(ImportPhase::Transferring(Some(fraction)));
                    let result = (|| -> std::io::Result<storage::Imported> {
                        let verify_source = || -> std::io::Result<()> {
                            if expected.get(&path).is_some_and(|id| hidden_items::identity(&path) != Some(*id)) {
                                return Err(std::io::Error::other("Cut file moved or was replaced. Select it again."));
                            }
                            Ok(())
                        };
                        verify_source()?;
                        if path.is_file() {
                            let root = project.root.canonicalize()?;
                            let src = path.canonicalize()?;
                            let relative = src.strip_prefix(&root).ok();
                            if !moving && relative.is_none()
                                && let Some(restored) = storage::restore_legacy_import(&root, project.managed, &src, &visibility, copy_progress)? {
                                return Ok(restored);
                            }
                            let dest = if relative.is_some() {
                                src.clone()
                            } else {
                                root.join(
                                    src.file_name()
                                        .ok_or_else(|| std::io::Error::other("Missing name"))?,
                                )
                            };
                            let dest = if dest.exists() {
                                dest
                            } else {
                                known_files
                                    .iter()
                                    .filter(|rel| {
                                        rel.file_name()
                                            .zip(src.file_name())
                                            .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
                                    })
                                    .map(|rel| root.join(rel))
                                    .find(|candidate| {
                                        storage::identical_files(&src, candidate).unwrap_or(false)
                                    })
                                    .unwrap_or(dest)
                            };
                            if !moving
                                && let Ok(relative) = dest.strip_prefix(&root)
                                && visibility.is_hidden(relative)
                                && (dest == src || storage::identical_files(&src, &dest).unwrap_or(false))
                            {
                                let canonical = dest.canonicalize()?;
                                return Ok(storage::Imported::Existing(
                                    canonical.strip_prefix(&root).map_err(std::io::Error::other)?.to_owned(),
                                ));
                            }
                            if dest.exists()
                                && (moving
                                    || copy
                                    || !dest
                                        .strip_prefix(&root)
                                        .is_ok_and(|rel| visibility.is_hidden(rel)))
                            {
                                // Windows may resolve a differently cased name to the same file.
                                let dest = dest.canonicalize().ok()
                                    .filter(|canonical|canonical.as_os_str().eq_ignore_ascii_case(dest.as_os_str()))
                                    .unwrap_or(dest);
                                let read_stamp = |path: &Path| fs::metadata(path).ok()
                                    .and_then(|metadata| storage::FileStamp::from_metadata(&metadata));
                                let incoming_stamp = read_stamp(&src);
                                let existing_stamp = read_stamp(&dest);
                                let (tx, rx) = mpsc::channel();
                                let queue = conflicts.upgrade().ok_or_else(||std::io::Error::other("Workspace closed"))?;
                                progress.phase(ImportPhase::Conflict);
                                queue.lock().unwrap().push_back((src.clone(), dest.clone(), tx));
                                drop(queue);
                                repaint.request_repaint();
                                let rel = dest
                                    .strip_prefix(&root)
                                    .map_err(std::io::Error::other)?
                                    .to_owned();
                                match rx.recv().map_err(std::io::Error::other)? {
                                    organization::Decision::Ignore => {
                                        return Ok(storage::Imported::Ignored);
                                    }
                                    organization::Decision::Replace => {
                                        if dest == src { return Ok(storage::Imported::Ignored); }
                                        progress.phase(ImportPhase::Transferring(None));
                                        if incoming_stamp.is_none() || existing_stamp.is_none()
                                            || incoming_stamp != read_stamp(&src) || existing_stamp != read_stamp(&dest)
                                            || path.canonicalize()? != src {
                                            return Err(std::io::Error::other("A file changed during the comparison. Retry to review the current files."));
                                        }
                                        batch.backup(&dest, rel.clone())?;
                                        if incoming_stamp != read_stamp(&src) || existing_stamp != read_stamp(&dest) {
                                            return Err(std::io::Error::other("A file changed while preparing the replacement."));
                                        }
                                        verify_source()?;
                                        organization::replace_file(&root, &path, &dest, moving, copy_progress)?;
                                        return Ok(storage::Imported::Replaced(rel));
                                    }
                                    organization::Decision::Both
                                        if relative.is_some() || !moving =>
                                    {
                                        let name = name_for_import(&mut ai_error);
                                        progress.phase(ImportPhase::Transferring(None));
                                        return storage::import_file(
                                            &project, &path, Some(&Default::default()), name.as_deref(), copy_progress,
                                        );
                                    }
                                    organization::Decision::Both => {}
                                }
                            }
                        }
                        let name = name_for_import(&mut ai_error);
                        progress.phase(ImportPhase::Transferring(None));
                        if moving {
                            verify_source()?;
                            organization::move_named_item(&project, &path, false, name.as_deref())
                        } else if path.is_dir() {
                            organization::copy_folder(&project, &path)
                        } else {
                            storage::import_file(
                                &project, &path, paste_visibility.as_ref(), name.as_deref(), copy_progress,
                            )
                        }
                    })();
                    if let Some(image) = &preview { progress.thumbnail(index, image); }
                    progress.finish_card(index, &result);
                    if let Err(error) = batch.finish_item(&result) {
                        journal_failed = true;
                        let outcome = match &result {
                            Ok(imported) => format!("{imported:?}"),
                            Err(error) => error.to_string(),
                        };
                        return (path, Err(std::io::Error::other(format!(
                            "Import outcome: {outcome}. Could not update import history: {error}"
                        ))));
                    }
                    (path, result)
                })
                .collect();
            progress.phase(ImportPhase::Finishing);
            if !journal_failed && let Err(error) = batch.finish() {
                eprintln!("Could not finish import history: {error}");
            }
            drop(batch);
            let _ = sender.send(ImportResult {
                moving,
                project: project.id,
                items: results,
                point,
                first_new_id,
                group_imports,
                ai_error,
            });
            repaint.request_repaint();
        });
        self.imports.push(job);
        self.status = if self.settings.auto_rename_imports {
            format!("Importing {count} file(s) with local AI renaming")
        } else {
            format!("Importing {count} file(s)")
        };
    }

    fn finish_imports(&mut self, ctx: &egui::Context) {
        let mut ready = Vec::new();
        let active_project = self.active.as_ref().map(|active| active.project.id.as_str());
        let mut interrupted = false;
        self.imports.retain(|job| match job.result.try_recv() {
            Ok(result) => {
                ready.push(result);
                false
            }
            Err(mpsc::TryRecvError::Empty) => true,
            Err(mpsc::TryRecvError::Disconnected) => {
                interrupted |= Some(job.project.as_str()) == active_project;
                false
            }
        });
        for ImportResult {
            moving,
            project,
            items,
            point,
            first_new_id,
            group_imports,
            ai_error,
        } in ready {
            let mut sources = Vec::new();
            let mut transferred = std::collections::HashMap::new();
            let mut moved = std::collections::HashSet::new();
            if moving {
                moved = items.iter()
                    .filter(|(source, result)| matches!(result, Ok(storage::Imported::Added(_) | storage::Imported::Replaced(_)))
                        && source.try_exists().is_ok_and(|exists| !exists))
                    .map(|(source, _)| source.clone()).collect();
                sources = self.complete_moves(&project, &moved, ctx);
            }
            if !self
                .active
                .as_ref()
                .is_some_and(|active| active.project.id == project)
            {
                let layout_path = self.data.join("layouts").join(format!("{project}.json"));
                let root = self.settings.projects.iter().find(|item| item.id == project)
                    .map(|item| item.root.clone());
                let restored = (|| -> std::io::Result<()> {
                    let mut layout: Layout = storage::load(&layout_path)?;
                    let mut changed = false;
                    for (_, result) in &items {
                        if let Ok(
                            storage::Imported::Added(path)
                            | storage::Imported::Existing(path)
                            | storage::Imported::Replaced(path),
                        ) = result
                        {
                            let hidden = layout.is_hidden(path);
                            if let Some(root) = &root {
                                if layout.restore_hidden_item(path, root).is_some() {
                                    changed = true;
                                    continue;
                                }
                            } else {
                                layout.visibility.restore_file(path);
                            }
                            changed |= hidden;
                        }
                        if group_imports && let Ok(storage::Imported::Added(path)) = result {
                            changed |= layout.pending_import_groups.insert(path.clone());
                        }
                    }
                    for (source,result) in &items {
                        if !moved.contains(source) { continue; }
                        let Ok(storage::Imported::Added(path) | storage::Imported::Replaced(path)) = result else { continue };
                        let id = if let Some(card) = layout.cards.iter().find(|c| &c.path==path) { card.id }
                        else {
                            let id = layout.next_id;
                            layout.next_id += 1;
                            layout.cards.push(Card {id,path:path.clone(),point,present:true,stamp:None,identity:None,search_text:Card::search_key(path)});
                            id
                        };
                        transferred.insert(source.clone(),id);
                        changed = true;
                    }
                    for (root,source) in &sources { edit::transfer_links(&mut layout,root,source,&transferred); }
                    if changed {
                        storage::save(&layout_path, &layout)?;
                    }
                    Ok(())
                })();
                if let Err(error) = restored {
                    self.status =
                        format!("Could not restore files in the project's canvas: {error}");
                }
                continue;
            }
            let mut details = Vec::new();
            if moving && self.status.starts_with("Moved files but could not update") { details.push(self.status.clone()); }
            let mut highlight = Vec::new();
            let mut group_ids = Vec::new();
            let mut placed_ids = Vec::new();
            for (i, (source, result)) in items.into_iter().enumerate() {
                let (path, added, replaced) = match result {
                    Ok(storage::Imported::Existing(path)) => (path, false, false),
                    Ok(storage::Imported::Added(path)) => (path, true, false),
                    Ok(storage::Imported::Replaced(path)) => (path, false, true),
                    Ok(storage::Imported::Ignored) => {
                        details.push(format!(
                            "Skipped {}",
                            source.file_name().unwrap_or_default().to_string_lossy()
                        ));
                        continue;
                    }
                    Err(error) => {
                        details.push(format!(
                            "{}: {error}",
                            source.file_name().unwrap_or_default().to_string_lossy()
                        ));
                        continue;
                    }
                };
                let active = self.active.as_mut().expect("Import project is active");
                let full_path = active.project.root.join(&path);
                if full_path.is_dir() {
                    details.push(format!("Added folder {}", path.display()));
                    continue;
                }
                if !full_path.is_file() {
                    details.push(format!(
                        "{} is no longer available in the project.",
                        path.display()
                    ));
                    continue;
                }
                let unhidden = active.layout.is_hidden(&path);
                let before_restore = unhidden.then(|| active.layout.clone());
                let restored_card = active.restore_import_visibility(&path);
                let indexed = active.by_path.get(&path).copied();
                let was_missing = indexed.is_some_and(|index| !active.layout.cards[index].present);
                // The file watcher can discover a new import before its batch finishes.
                let newly_indexed =
                    indexed.is_none_or(|index| active.layout.cards[index].id >= first_new_id);
                let position = (restored_card.is_none() && ((added && newly_indexed) || (unhidden && indexed.is_none()))).then_some([
                    point[0] + (i % 4) as f32 * CELL.x,
                    point[1] + (i / 4) as f32 * CELL.y,
                ]);
                active.add_file(path.clone(), position);
                let id = active.layout.cards[active.by_path[&path]].id;
                if position.is_some() {
                    placed_ids.push(id);
                }
                if moved.contains(&source) { transferred.insert(source.clone(), id); }
                if group_imports && added && restored_card.is_none() {
                    group_ids.push(id);
                }
                if let Some(before) = before_restore {
                    active.separate_canvas_items(&[id], false, false);
                    active.history.record_restore(&before, &active.layout);
                }
                let restored = unhidden || was_missing;
                if added || restored || replaced {
                    active.mark_edited(ctx);
                    if ctx.style().animation_time > 0.0 {
                        active.arrivals.insert(id, Instant::now());
                    }
                    self.thumbnails.invalidate(&full_path);
                } else if indexed.is_none() {
                    active.mark_dirty(ctx);
                }
                if restored || !added {
                    highlight.push(id);
                }
                let message = if replaced {
                    "Replaced"
                } else if restored && !added {
                    "Restored to GRID:"
                } else if added {
                    "Added"
                } else {
                    "Already in this project:"
                };
                details.push(format!("{message} {}", path.display()));
            }
            if let Some(active) = &mut self.active {
                if !placed_ids.is_empty()
                    && !active.separate_canvas_items(&placed_ids, false, false).is_empty()
                {
                    active.mark_edited(ctx);
                }
                for (root, layout) in sources {
                    edit::transfer_links(&mut active.layout, &root, &layout, &transferred);
                    active.mark_edited(ctx);
                }
                active.group_imports(ctx, &group_ids);
            }
            if let Some(&first) = highlight.first() {
                self.select_card(first, true, false);
                if let Some(active) = &mut self.active {
                    active.selection.extend(highlight);
                }
            }
            if let Some(error) = ai_error {
                details.push(format!("AI renaming paused for this import. Original names used for remaining files. {error}"));
            }
            let added = details.iter().filter(|s| s.starts_with("Added ")).count();
            if added > 1 {
                details.retain(|s| !s.starts_with("Added "));
                details.push(format!("Added {added} items"));
            }
            self.status = details.join("  •  ");
        }
        if interrupted {
            self.status =
                "Import stopped before reporting its result. Check Import History for details."
                    .into();
        }
    }

    fn open_project_folder(&mut self, ctx: &egui::Context) -> bool {
        if let Some(root) = rfd::FileDialog::new()
            .set_title("Open an existing project folder")
            .pick_folder()
        {
            self.request_transition(project_recovery::Transition::Open(root, false), ctx);
            true
        } else {
            false
        }
    }

    fn select_card(&mut self, id: u64, focus: bool, toggle: bool) {
        if let Some(active) = &mut self.active {
            active.select(id, toggle);
            if focus {
                self.list = false;
                self.center_on = Some(id);
            }
        }
    }

    fn update_project_files(&mut self, ctx: &egui::Context) {
        if let Some(active) = &mut self.active {
            if let Some(message) = active.update_files(ctx) {
                self.status = message;
            }
            active.group_pending_imports(ctx);
            if std::mem::take(&mut active.reset_previews) {
                active.changed_previews.clear();
                self.thumbnails.invalidate(&active.project.root);
            } else {
                self.thumbnails
                    .invalidate_paths(active.changed_previews.drain());
            }
        }
        self.poll_clipboard(ctx);
        self.finish_imports(ctx);
        self.promote_active_project();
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
                    if hit.gained_focus() || dots.gained_focus() {
                        ui.scroll_to_rect(label_rect, Some(egui::Align::Center));
                    }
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
                    if hit.double_clicked() || keyboard::activated(&hit) {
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
        if let Some(request) = deletion {
            self.request_deletion(request);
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
        let mut file_action = None;
        let columns = !focus && ui.available_width() >= 400.;
        if columns {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.), Sense::hover());
            for (offset, label) in [(42., "Name"), (r.width()*0.55, "Type"), (r.width()*0.72, "Location")] {
                ui.painter().text(r.left_center() + vec2(offset, 0.), egui::Align2::LEFT_CENTER, label, design::display_font(12.), theme.muted);
            }
            ui.separator();
        }
        egui::ScrollArea::vertical()
            .id_salt(if focus { "search_rows" } else { "file_rows" })
            .max_height(if focus { 285.0 } else { f32::INFINITY })
            .auto_shrink([false, false])
            .show_rows(ui, 43.0, items.len(), |ui, rows| {
                for index in rows {
                    let card = items[index];
                    let (_, row) = ui.allocate_space(vec2(ui.available_width(), 43.0));
                    let hit = ui.interact(row, ui.id().with(card.id), Sense::click());
                    hit.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::SelectableLabel,
                            true,
                            active.selection.contains(&card.id),
                            card.name(),
                        )
                    });
                    if hit.gained_focus() {
                        hit.scroll_to_me(Some(egui::Align::Center));
                    }
                    if hit.has_focus() && !focus {
                        self.focused_file = Some(card.id);
                    }
                    let painter = ui.painter();
                    let path = active.project.root.join(&card.path);
                    let tint = if card.present {
                        if hit.hovered() {
                            self.hovered_file = Some(card.id);
                        }
                        theme.text
                    } else {
                        theme.muted
                    };
                    let highlight = design::ease(
                        ui.ctx(),
                        hit.id.with("hover"),
                        hit.hovered() || active.selection.contains(&card.id),
                    );
                    painter.rect_filled(row, 5, if active.selection.contains(&card.id) { theme.selection } else { theme.hover.gamma_multiply(highlight) });
                    if !focus {
                        design::context_menu(&hit, |ui| {
                            file_action = workspace::menu(ui, theme, active, card.id);
                        });
                    }
                    let symbol = Rect::from_center_size(
                        row.left_center() + vec2(19.0, 0.0),
                        vec2(29.0, 29.0),
                    );
                    painter.rect_filled(symbol, 6, tint.gamma_multiply(0.20));
                    let tex = card
                        .present
                        .then(|| self.thumbnails.visible(path, ThumbnailSize::Compact))
                        .flatten();
                    let fade = design::ease(ui.ctx(), hit.id.with("preview"), tex.is_some());
                    if let Some(t) = &tex {
                        preview::paint(painter, symbol, t, fade, highlight);
                    } else if let Some(icon) = self.app_accents.icon(ui.ctx(), &storage::extension(&card.path)) {
                        painter.image(icon.id(), symbol.shrink(4.), Rect::from_min_max(Pos2::ZERO, pos2(1.,1.)), Color32::WHITE);
                    } else {
                        design::file_symbol(painter, symbol.center(), 16., tint);
                    }
                    let width = (row.width() - 52.0).max(5.0);
                    let name = design::fit_line(
                        painter,
                        &card.name(),
                        design::display_font(13.5),
                        theme.text,
                        if columns { (row.width()*0.55-52.).max(8.) } else { width },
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
                        if columns {row.width()*0.28-8.} else {width},
                    );
                    if columns {
                        painter.galley(row.left_center() + vec2(42., -name.size().y/2.), name, theme.text);
                        let ext = storage::extension(&card.path);
                        let kind = design::fit_line(painter, if ext.is_empty() {"File"} else {&ext}, egui::FontId::proportional(13.), theme.muted, row.width()*0.17-8.);
                        painter.galley(row.left_center() + vec2(row.width()*0.55, -kind.size().y/2.), kind, theme.muted);
                        painter.galley(row.left_center() + vec2(row.width()*0.72, -parent.size().y/2.), parent, theme.muted);
                    } else {
                        painter.galley(row.left_top() + vec2(42.0, 4.0), name, theme.text);
                        painter.galley(row.left_top() + vec2(42.0, 24.0), parent, theme.muted);
                    }
                    if !focus
                        && (hit.double_clicked() || keyboard::enter(&hit))
                        && card.present
                        && !keyboard::toggle_selection(ui.ctx())
                    {
                        open = Some(active.project.root.join(&card.path));
                    }
                    if (focus || !keyboard::space(&hit))
                        && hit.on_hover_text(card.path.display().to_string()).clicked()
                    {
                        selected = Some(card.id);
                    }
                }
            });
        if let Some(action) = file_action {
            self.workspace_action(action, ui.ctx());
        }
        if let Some(id) = selected {
            self.select_card(id, focus, !focus && keyboard::toggle_selection(ui.ctx()));
        }
        if let Some(path) = open {
            if let Err(error) = open_file(&path) {
                self.status = error;
            }
        }
    }

    fn canvas(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, frame: &eframe::Frame) {
        if self.keyboard_available(ctx)
            && edit::focused_editor(ctx).is_none()
            && ctx.input_mut(|i| keyboard::shortcut(i, egui::Modifiers::CTRL, egui::Key::G))
            && let Some(active) = &mut self.active
        {
            active.group_selection(ctx, None);
        }
        self.canvas_keys(ui);
        let canvas_input = self.canvas_input_available(ctx);
        let canvas_shortcuts = canvas_input && edit::focused_editor(ctx).is_none();
        let theme = self.theme;
        let rect = ui.max_rect();
        let background = ui.interact(rect, ui.id().with("canvas_drag"), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        let Some(active) = &mut self.active else {
            return;
        };
        let mut zoom = active.layout.zoom.unwrap_or(1.0).clamp(0.00001, 2.0);
        let mut pan = Vec2::from(active.layout.pan);
        let animation = ctx.style().animation_time > 0.0;
        let focus = self
            .center_on
            .take()
            .and_then(|id| active.by_id.get(&id).copied());
        if let Some(index) = focus {
            active.expand_group_for(active.layout.cards[index].id, ctx);
        }
        let mut collapsed = active.collapsed_groups();
        let unobstructed = |point| {
            rect.contains(point)
                && ctx
                    .layer_id_at(point)
                    .is_none_or(|layer| layer == ui.layer_id())
        };
        let mut working_view = rect;
        if (active.selected().is_some() || active.inspected_group_index().is_some()) && !active.inspector.hidden {
            working_view.max.x -= inspector::width(rect) + 2.0 * inspector::GUTTER;
        }
        let inspector_bounds = inspector::input_bounds(ctx, rect, (active.selected().is_some() || active.inspected_group_index().is_some()) && !active.inspector.hidden);
        let interactive_canvas = |point| {
            !inspector_bounds.is_some_and(|bounds| bounds.contains(point)) && unobstructed(point)
        };
        let (primary_press, primary_release, primary_down, secondary_presses, secondary_down) = ctx.input(|input| {
            let mut press = None;
            let mut release = None;
            let mut secondary_presses = Vec::new();
            for event in &input.events {
                if let egui::Event::PointerButton {
                    pos, button, pressed, modifiers,
                } = *event
                {
                    match (button, pressed) {
                        (egui::PointerButton::Primary, true) => press = Some((pos, modifiers)),
                        (egui::PointerButton::Primary, false) => release = Some(pos),
                        (egui::PointerButton::Secondary, true) => secondary_presses.push((pos, modifiers)),
                        _ => {}
                    }
                }
            }
            (press, release, input.pointer.primary_down(), secondary_presses, input.pointer.secondary_down())
        });
        if let Some((_, modifiers)) = primary_press.filter(|(point, _)| interactive_canvas(*point)) {
            self.canvas_drag_modifiers = Some(modifiers);
        }
        let drag_modifiers = self.canvas_drag_modifiers.unwrap_or_default();
        let gestures_enabled = canvas_input && !primary_down
            && self.export_drag.is_none() && self.export_handoff.is_none();
        let wire_press = secondary_presses.iter().any(|&(pos, modifiers)| {
            modifiers.matches_exact(egui::Modifiers::SHIFT) && interactive_canvas(pos)
        });
        let cut_press = secondary_presses.iter().any(|&(pos, modifiers)| {
            modifiers.matches_exact(egui::Modifiers::CTRL) && interactive_canvas(pos)
        });
        let wire_button = self.canvas_wire_button || gestures_enabled && (wire_press || cut_press);
        self.canvas_wire_button = wire_button && secondary_down;
        let additive_box = drag_modifiers.matches_exact(egui::Modifiers::CTRL | egui::Modifiers::SHIFT);
        let reserved_drag = wire_button || additive_box;
        if background.clicked() && canvas_input && !reserved_drag && active.move_start.is_none() {
            active.clear_selection();
        }
        let mut titles_only = self.settings.canvas_titles_only;
        let mut scale = 1.0;
        let mut fit = false;
        let mut clean_up = false;
        if canvas_shortcuts {
            ctx.input_mut(|i| {
                if [egui::Modifiers::NONE, egui::Modifiers::SHIFT, egui::Modifiers::CTRL, egui::Modifiers::CTRL | egui::Modifiers::SHIFT]
                    .into_iter()
                    .any(|mods| {
                        keyboard::repeating(i, mods, egui::Key::Plus)
                            || keyboard::repeating(i, mods, egui::Key::Equals)
                    })
                {
                    scale = 1.25;
                } else if keyboard::repeating(i, egui::Modifiers::NONE, egui::Key::Minus) || keyboard::repeating(i, egui::Modifiers::CTRL, egui::Key::Minus) {
                    scale = 0.8;
                }
                fit = keyboard::shortcut(i, egui::Modifiers::NONE, egui::Key::Num0) || keyboard::shortcut(i, egui::Modifiers::CTRL, egui::Key::Num0);
            });
        }
        egui::Area::new(egui::Id::new("zoom_controls"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::RIGHT_BOTTOM)
            .fixed_pos(rect.right_bottom() - vec2(16.0, 16.0))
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
                            let can_clean = !active.layout.cards.is_empty() || !active.layout.folders.is_empty();
                            clean_up = ui.add_enabled(can_clean, egui::Button::new("Clean up"))
                                .on_hover_text("Group loose files by type and arrange the canvas")
                                .clicked();
                            ui.separator();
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
                            ui.separator();
                            let (_, bounds) = ui.allocate_space(vec2(30.0, 28.0));
                            let visibility = ui.interact(
                                bounds,
                                egui::Id::new("canvas-thumbnail-visibility"),
                                Sense::click(),
                            );
                            if visibility.clicked() {
                                titles_only = !titles_only;
                            }
                            let (icon, label) = if titles_only {
                                (design::Icon::EyeOff, "Show canvas thumbnails")
                            } else {
                                (design::Icon::Eye, "Hide canvas thumbnails")
                            };
                            visibility.widget_info(|| {
                                egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label)
                            });
                            design::paint_chrome_button(
                                ui,
                                theme,
                                icon,
                                &visibility,
                                titles_only,
                                true,
                            );
                            visibility.on_hover_text(label);
                        });
                    });
            });
        let card_size = if titles_only {
            vec2(CARD_SIZE.x, 38.0)
        } else {
            CARD_SIZE
        };
        let mut target_pan = pan;
        let mut target_zoom = zoom;
        if let Some(index) = focus {
            let point = Vec2::from(active.layout.cards[index].point);
            target_pan = working_view.center() - rect.min - (point + card_size / 2.0) * zoom;
        }
        let fit_target = self.fit_target.take().or_else(|| fit.then_some(CanvasFit::Project));
        let card_bounds =
            |card: &Card| Rect::from_min_size(pos2(card.point[0], card.point[1]), card_size);
        let bounds = match fit_target {
            Some(CanvasFit::Group(index)) => active.group_bounds(1., Pos2::ZERO, card_bounds).get(index)
                .map_or(Rect::NOTHING, |group| group.frame),
            Some(CanvasFit::Selection) => active.selection.iter()
                .filter_map(|id| active.by_id.get(id))
                .map(|&index| card_bounds(&active.layout.cards[index]))
                .fold(Rect::NOTHING, Rect::union),
            Some(CanvasFit::Project) => active.layout.cards.iter()
                .filter(|card| !collapsed.contains_key(&card.id))
                .map(card_bounds)
                .chain(active.group_bounds(1., Pos2::ZERO, card_bounds).into_iter().map(|group| group.frame))
                .fold(Rect::NOTHING, Rect::union),
            None => Rect::NOTHING,
        };
        let fit_bounds = bounds.is_positive();
        if fit_bounds {
            let view = working_view;
            let usable = (view.size() - vec2(72.0, 100.0)).max(Vec2::splat(1.0));
            target_zoom = (usable.x / bounds.width())
                .min(usable.y / bounds.height())
                .clamp(0.00001, 1.0);
            target_pan = view.center() - rect.min - bounds.center().to_vec2() * target_zoom;
        } else if scale != 1.0 {
            let center = rect.center() - rect.min;
            let (base_zoom, base_pan) = active
                .camera
                .as_ref()
                .map_or((zoom, pan), |c| (c.to_zoom, c.to_pan));
            let new_zoom = (base_zoom * scale).clamp(0.00001, 2.0);
            target_pan = center - (center - base_pan) * (new_zoom / base_zoom);
            target_zoom = new_zoom;
        }
        if focus.is_some() || fit_bounds || scale != 1.0 {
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
        let (scroll_pan, scroll_zoom) =
            ctx.input(|input| (input.smooth_scroll_delta, input.zoom_delta()));
        let (middle_press, middle_held, pointer_delta) = ctx.input(|input| {
            let press = input.events.iter().find_map(|event| match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Middle,
                    pressed: true,
                    ..
                } => Some(*pos),
                _ => None,
            });
            (press, input.pointer.middle_down(), input.pointer.delta())
        });
        active.middle_pan = canvas_input
            && middle_held
            && !primary_down
            && (active.middle_pan || middle_press.is_some_and(interactive_canvas));
        let manual_pan = active.middle_pan;
        if manual_pan {
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        let pointer = ctx
            .pointer_hover_pos()
            .filter(|pos| interactive_canvas(*pos))
            .filter(|_| canvas_input && !primary_down && !middle_held && self.export_drag.is_none());
        let scroll_motion = pointer.is_some()
            && (scroll_pan.length_sq() > 0.0001 || (scroll_zoom - 1.0).abs() > 0.0001);
        if manual_pan || scroll_motion || self.export_drag.is_some() {
            active.camera = None;
        }
        if let Some(camera) = &active.camera {
            let progress = (camera.started.elapsed().as_secs_f32() / 0.333).min(1.0);
            let amount = motion::travel(progress);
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
            if middle_press.is_none() {
                pan += pointer_delta;
            }
        }
        if let Some(pointer) = pointer.filter(|_| scroll_motion) {
            pan += scroll_pan;
            let anchor = pointer - rect.min;
            let new_zoom = (zoom * scroll_zoom).clamp(0.00001, 2.0);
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
        let press = primary_press.map(|(pos, _)| pos);
        let release = primary_release;
        let can_export = !reserved_drag && self.preferences.is_none()
            && self.quick_preview.is_none()
            && self.export_handoff.is_none()
            && self.deletion.is_none()
            && self.new_project.is_none()
            && self.option_search.is_none()
            && !self.search;
        if can_export && self.export_drag.is_none() && active.move_start.is_none() && zoom >= 0.46 {
            if let Some(press) = press.filter(|&point| unobstructed(point)) {
                let hit = active
                    .layout
                    .cards
                    .iter()
                    .rev()
                    .filter(|card| !collapsed.contains_key(&card.id))
                    .find_map(|card| {
                        let bounds = Rect::from_min_size(screen(card.point), card_size * zoom);
                        let hit = bounds.expand((10.0 * zoom).clamp(2.0, 8.0)).intersect(rect);
                        hit.contains(press).then_some((card, bounds))
                    });
                if let Some((card, bounds)) = hit {
                    if card.present
                        && export_handle(bounds, rect, zoom, titles_only).contains(press)
                    {
                        self.export_drag = Some(ExportDrag {
                            card: card.id,
                            press,
                            grab_offset: press - bounds.min,
                            moved: false,
                            paused: false,
                            click_to_drop: false,
                        });
                        if !titles_only {
                            self.thumbnails.visible(
                                active.project.root.join(&card.path),
                                ThumbnailSize::Detailed,
                            );
                        }
                    }
                }
            }
        }
        let export_in_progress = self.export_drag.is_some();
        let mut export_preview = None;
        let focused = ctx.input(|i| i.focused);
        if !focused && let Some(drag) = &mut self.export_drag {
            drag.paused = true;
            if drag.moved
                && primary_button_down()
                && let Some(&index) = active.by_id.get(&drag.card)
            {
                self.export_handoff = Some((
                    active.project.root.join(&active.layout.cards[index].path),
                    ctx.cumulative_frame_nr(),
                ));
                self.export_drag = None;
            }
            ctx.request_repaint_after(Duration::from_millis(40));
        } else if let Some(mut drag) = self.export_drag.take() {
            let cancelled = !can_export || ctx.input(|input| input.key_pressed(egui::Key::Escape));
            if !cancelled {
                if drag.paused {
                    drag.click_to_drop = !primary_button_down() && !primary_down;
                    drag.paused = false;
                }
                let release = if drag.click_to_drop { press } else { release };
                let cursor = release
                    .or_else(|| native_cursor(frame, ctx.pixels_per_point()))
                    .or_else(|| ctx.pointer_hover_pos());
                if let Some((&index, cursor)) = active.by_id.get(&drag.card).zip(cursor) {
                    let native_held = release.is_none() && primary_button_down();
                    let held = release.is_none()
                        && (drag.click_to_drop
                            || native_held
                            || ctx.input(|input| input.pointer.primary_down()));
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
                                    let delta = (cursor - drag.grab_offset - origin) / zoom
                                        - Vec2::from(card.point);
                                    active.start_move();
                                    active.translate_cards(drag.card, delta);
                                    let ids = if active.selection.contains(&drag.card) {
                                        active.selection.clone()
                                    } else {
                                        HashSet::from([drag.card])
                                    };
                                    let start = active.move_start.as_ref().unwrap();
                                    let frames = active.group_bounds(zoom, origin, |card| {
                                        Rect::from_min_size(
                                            screen(*start.get(&card.id).unwrap_or(&card.point)),
                                            card_size * zoom,
                                        )
                                    });
                                    let target = frames
                                        .iter()
                                        .position(|bounds| bounds.frame.contains(cursor));
                                    active.transfer_cards(&ids, target, ctx);
                                    collapsed = active.collapsed_groups();
                                    active.mark_edited(ctx);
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
        let first_pass = ctx.current_pass_index() == 0;
        let resumed = focused && active.drag_paused;
        if !focused && active.move_start.is_some() {
            active.drag_paused = true;
        }
        if resumed {
            active.drag_paused = false;
            active.click_to_drop = !primary_down && !primary_button_down();
        }
        let holding = primary_down
            || active.click_to_drop
            || active.drag_widget.is_some() && primary_release.is_none() && primary_button_down();
        let drop_release = if active.click_to_drop {
            press
        } else {
            primary_release
        };
        let current_cursor = ctx.pointer_latest_pos();
        let mut delta = ctx.input(|i| i.pointer.delta());
        if active.drag_widget.is_some() {
            delta = current_cursor
                .zip(active.drag_cursor)
                .map_or(Vec2::ZERO, |(p, last)| p - last);
        }
        if focused
            && first_pass
            && let Some(dragged) = active
                .drag_widget
                .or_else(|| ctx.dragged_id())
                .filter(|_| !reserved_drag && !export_in_progress)
        {
            if holding && delta != Vec2::ZERO {
                active.move_dragged_group(ui, dragged, delta / zoom);
                if let Some(card) = active
                    .layout
                    .cards
                    .iter_mut()
                    .find(|card| ui.id().with(("card", card.id)) == dragged)
                {
                    let id = card.id;
                    active.start_move();
                    if active.card_drag.is_none() {
                        active.card_drag = Some(if active.selection.contains(&id) {
                            active.selection.clone()
                        } else {
                            HashSet::from([id])
                        });
                    }
                    active.drag_widget = Some(dragged);
                    active.translate_cards(id, delta / zoom);
                    active.camera = None;
                    active.mark_edited(ctx);
                }
            }
        }
        if focused && first_pass && active.drag_widget.is_some() && current_cursor.is_some() {
            active.drag_cursor = current_cursor;
        }
        let mut drop_hint = None;
        if active.move_start.is_some() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            active.cancel_move(ctx);
        } else if !focused && active.move_start.is_some() {
            ctx.request_repaint_after(Duration::from_millis(60));
        } else if let Some(ids) = &active.card_drag {
            let start = active.move_start.as_ref().unwrap();
            let frames = active.group_bounds(zoom, origin, |card| {
                Rect::from_min_size(
                    screen(*start.get(&card.id).unwrap_or(&card.point)),
                    card_size * zoom,
                )
            });
            let pointer = drop_release
                .or_else(|| ctx.pointer_latest_pos())
                .filter(|&p| interactive_canvas(p));
            let target =
                pointer.and_then(|p| frames.iter().position(|bounds| bounds.frame.contains(p)));
            let keeps_membership = active
                .layout
                .folders
                .iter()
                .any(|group| !ids.is_disjoint(&group.members));
            if holding && drop_release.is_none() {
                if let Some(pointer) = pointer {
                    let groups = &active.layout.folders;
                    let message = if let Some(index) = target {
                        (!ids.is_subset(&groups[index].members))
                            .then(|| format!("Add to {}", groups[index].name))
                    } else {
                        let mut sources = groups
                            .iter()
                            .filter(|group| !ids.is_disjoint(&group.members));
                        sources.next().map(|first| {
                            if sources.next().is_some() {
                                "Remove from groups".to_owned()
                            } else {
                                format!("Remove from {}", first.name)
                            }
                        })
                    };
                    let message = message
                        .filter(|_| target.is_some() || !keeps_membership)
                        .or_else(|| {
                            active
                                .click_to_drop
                                .then(|| "Click to drop · Esc to cancel".to_owned())
                        });
                    drop_hint = message.map(|label| (pointer, target, label));
                }
            } else if drop_release.is_some() && pointer.is_some() {
                let ids = ids.clone();
                let delta = if holding { Vec2::ZERO } else { delta / zoom };
                for id in &ids {
                    if let Some(&index) = active.by_id.get(id) {
                        let card = &mut active.layout.cards[index];
                        card.point = (Vec2::from(card.point) + delta).into();
                    }
                }
                if keeps_membership && target.is_none() {
                    active.finish_move();
                } else {
                    active.transfer_cards(&ids, target, ctx);
                }
                collapsed = active.collapsed_groups();
                active.mark_dirty(ctx);
            } else {
                active.cancel_move(ctx);
            }
        } else if !holding || drop_release.is_some() {
            active.finish_move();
        }
        let group_offset = export_preview.and_then(|(id, pos)| {
            active
                .selection
                .contains(&id)
                .then(|| pos - screen(active.layout.cards[active.by_id[&id]].point))
        });
        let group_selection = group_offset.map(|_| active.selection.clone());
        let card_rect = |card: &Card| {
            let position = export_preview.filter(|(id, _)| *id == card.id).map_or_else(
                || {
                    screen(card.point)
                        + group_offset
                            .filter(|_| {
                                group_selection
                                    .as_ref()
                                    .is_some_and(|ids| ids.contains(&card.id))
                            })
                            .unwrap_or_default()
                },
                |(_, point)| point,
            );
            Rect::from_min_size(position, card_size * zoom)
        };
        let focused_widget = ctx.memory(|m| m.focused());
        let primary = egui::PointerButton::Primary;
        if !canvas_input || manual_pan || wire_button || active.drag_widget.is_some() {
            active.marquee = None;
        } else if background.drag_started_by(primary) {
            active.marquee = ctx.input(|input| {
                input
                    .pointer
                    .press_origin()
                    .map(|pos| (pos, additive_box))
            });
        }
        let marquee = active.marquee.and_then(|(start, additive)| {
            let end = background
                .interact_pointer_pos()
                .or_else(|| ctx.pointer_latest_pos())?;
            Some((Rect::from_two_pos(start, rect.clamp(end)), additive))
        });
        if background.drag_stopped_by(primary) {
            if let Some((bounds, additive)) = marquee {
                if !additive {
                    active.clear_selection();
                }
                active.selection.extend(
                    active
                        .layout
                        .cards
                        .iter()
                        .filter(|card| {
                            card.present
                                && !collapsed.contains_key(&card.id)
                                && bounds.intersects(card_rect(card))
                        })
                        .map(|card| card.id),
                );
                if active.selected.is_none() {
                    active.selected = active.selection.iter().copied().min();
                }
            }
            active.marquee = None;
        } else if !ctx.input(|input| input.pointer.primary_down()) {
            active.marquee = None;
        }
        let mut visible: Vec<_> = active
            .layout
            .cards
            .iter()
            .enumerate()
            .filter_map(|(index, card)| {
                if collapsed.contains_key(&card.id) {
                    return None;
                }
                let boundary = card_rect(card);
                (focus == Some(index)
                    || focused_widget == Some(ui.id().with(("card", card.id)))
                    || rect.intersects(boundary)
                    || export_preview.is_some_and(|(id, _)| id == card.id))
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
        let cut = if gestures_enabled && (cut_press || self.cutter.in_progress())
        {
            // Hit testing also reads the egui context. Release the input lock first.
            let events = ctx.input(|input| input.events.clone());
            self.cutter.update(&events, interactive_canvas)
        } else {
            self.cutter = Default::default();
            connections::Cut { active: false, commit: false, strokes: Vec::new() }
        };
        let cutting = cut.active;
        let gesture_active =
            if !cutting && gestures_enabled && (wire_press || self.wire_gesture.in_progress()) {
                let events = ctx.input(|input| input.events.clone());
                let targets: Vec<_> = visible
                    .iter()
                    .filter_map(|(index, bounds)| {
                        let card = &active.layout.cards[*index];
                        card.present.then_some((card.id, *bounds))
                    })
                    .collect();
                let (handled, connected) =
                    self.wire_gesture.update(&events, &targets, interactive_canvas);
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
        let group_bounds = active.group_bounds(zoom, origin, |card| Rect::from_min_size(screen(card.point), card_size * zoom));
        active.paint_group_frames(&painter, &group_bounds, theme);
        let endpoint = |card: &Card| {
            collapsed
                .get(&card.id)
                .map_or_else(|| card_rect(card), |&group| group_bounds[group].header)
        };
        let mut bundled = HashSet::new();
        let mut severed = Vec::new();
        for wire in &active.layout.wires {
            let Some((&from, &to)) = active.by_id.get(&wire.from).zip(active.by_id.get(&wire.to))
            else {
                continue;
            };
            if collapsed
                .get(&wire.from)
                .is_some_and(|group| Some(group) == collapsed.get(&wire.to))
            {
                continue;
            }
            let points = connections::curve(
                endpoint(&active.layout.cards[from]),
                endpoint(&active.layout.cards[to]),
            );
            let crossed = connections::crosses(points, &cut.strokes);
            if crossed && cut.commit {
                severed.push((wire.from, wire.to));
                continue;
            }
            if collapsed.contains_key(&wire.from) || collapsed.contains_key(&wire.to) {
                let key = |id| {
                    collapsed
                        .get(&id)
                        .map_or((false, id), |&g| (true, g as u64))
                };
                let mut ends = [key(wire.from), key(wire.to)];
                ends.sort();
                if !bundled.insert(ends) {
                    continue;
                }
            }
            let [start, _, _, end] = points;
            if !rect.intersects(Rect::from_two_pos(start, end).expand(100.0)) {
                continue;
            }
            let highlighted = crossed || active
                .selected
                .is_some_and(|id| id == wire.from || id == wire.to);
            let color = if highlighted {
                theme.focus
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
                    theme.focus,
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
                painter.galley(label.center() - galley.size() / 2.0, galley, theme.focus);
            }
        }

        if !severed.is_empty() {
            let now = Instant::now();
            active.history.wires(
                active.layout.wires.iter().filter(|wire| severed.contains(&(wire.from, wire.to))).cloned().collect(),
                Vec::new(),
            );
            active
                .fading_wires
                .extend(severed.iter().map(|&(a, b)| (a, b, now)));
            active
                .layout
                .wires
                .retain(|wire| !severed.contains(&(wire.from, wire.to)));
            active.mark_edited(ctx);
        }
        let mut click = None;
        active.fading_wires.retain(|&(from, to, start)| {
            let t = start.elapsed().as_secs_f32() / 0.22;
            if !animation || t >= 1. {
                return false;
            }
            let Some((&a, &b)) = active.by_id.get(&from).zip(active.by_id.get(&to)) else {
                return false;
            };
            let [a, b, c, d] = connections::curve(
                endpoint(&active.layout.cards[a]),
                endpoint(&active.layout.cards[b]),
            );
            let reach = 0.5 * (1. - t) * (1. - t);
            for [p, q, r, s] in [[a, b, c, d], [d, c, b, a]] {
                let x = p.lerp(q, reach);
                let y = q.lerp(r, reach);
                let z = r.lerp(s, reach);
                let mid = x.lerp(y, reach);
                let tip = mid.lerp(y.lerp(z, reach), reach);
                painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
                    [p, x, mid, tip],
                    false,
                    Color32::TRANSPARENT,
                    Stroke::new(1.6_f32, theme.focus.gamma_multiply(1. - t)),
                ));
            }
            ctx.request_repaint();
            true
        });
        let mut drag_selection = None;
        let mut file_action = None;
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
                        Stroke::new(2.0_f32, theme.focus),
                    ));
                }
            }
        }
        let detailed_thumbnails = visible.len() <= 44 && zoom >= 0.46;
        let mut overlays = Vec::new();
        for (visible_index, (i, card_rect)) in visible.into_iter().enumerate() {
            let card = &active.layout.cards[i];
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
                card_painter.multiply_opacity(0.36 + 0.64 * motion::travel(t));
            }
            let painter = card_painter;
            let selected = marquee.map_or_else(
                || active.selection.contains(&card.id),
                |(bounds, additive)| {
                    (card.present && bounds.intersects(card_rect))
                        || (additive && active.selection.contains(&card.id))
                },
            );
            let can_draw_detail = zoom >= 0.46;
            if !card.present || (!self.cut.is_empty() && self.cut.contains(&active.project.root.join(&card.path))) {
                overlays.push((card.id, card_rect, card.present));
            }
            if card_rect.width() < 28. {
                painter.rect_filled(card_rect, 1, if card.present { theme.border } else { theme.danger });
                continue;
            }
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
            let export_handle = export_handle(
                Rect::from_min_size(screen(card.point), card_rect.size()),
                rect,
                zoom,
                titles_only,
            );
            let response = ui.interact(
                card_hit,
                ui.id().with(("card", card.id)),
                Sense::click_and_drag(),
            );
            let path = active.project.root.join(&card.path);
            if focus.is_some_and(|index| active.by_id.get(&card.id) == Some(&index)) {
                response.request_focus();
            }
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::SelectableLabel,
                    true,
                    selected,
                    card.name(),
                )
            });
            if response.has_focus() {
                self.focused_file = Some(card.id);
            }
            let export =
                (card.present && can_draw_detail && export_handle.is_positive()).then(|| {
                    ui.interact(
                        export_handle,
                        ui.id().with(("file", card.id)),
                        Sense::CLICK | Sense::DRAG,
                    )
                    .on_hover_cursor(egui::CursorIcon::Grab)
                    .on_hover_text_at_pointer("Drag to move between groups or into another app")
                });
            let handle_hovered = export.as_ref().is_some_and(egui::Response::hovered);
            let interaction = if let Some(export) = export {
                response.union(export)
            } else {
                response.clone()
            };
            if !reserved_drag && response.drag_started_by(egui::PointerButton::Primary) {
                if !active.selection.contains(&card.id) {
                    drag_selection = Some(card.id);
                }
            }
            if interaction.clicked() && !keyboard::space(&response) && !reserved_drag {
                click = Some(card.id);
            }
            if !wire_button && self.export_drag.is_none() {
                design::context_menu(&interaction, |ui| {
                    file_action = workspace::menu(ui, theme, active, card.id);
                });
            }
            if (interaction.double_clicked() || keyboard::enter(&response))
                && card.present
                && !keyboard::toggle_selection(ctx)
            {
                open = Some(path.clone());
            }
            let moving_card = exporting || response.dragged_by(egui::PointerButton::Primary)
                || active.card_drag.as_ref().is_some_and(|ids| ids.contains(&card.id));
            let tint = if card.present {
                if interaction.hovered() {
                    self.hovered_file = Some(card.id);
                }
                theme.file_color(self.app_accents.get(&path))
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
                .lerp_to_gamma(theme.muted, 0.22 * hover)
                .lerp_to_gamma(theme.focus, selection);
            let lift = dragging * 3.0;
            painter.rect_filled(
                card_rect.translate(vec2(0.0, 3.0 + lift)),
                10,
                Color32::from_black_alpha(18),
            );
            let highlight = theme.card.lerp_to_gamma(theme.card_hover, hover);
            painter.rect_filled(card_rect, (10. * zoom).clamp(2., 10.), highlight);
            if titles_only {
                let padding = 10.0 * zoom;
                let show_handle = card.present && can_draw_detail && (selected || response.has_focus() || response.hovered() || handle_hovered);
                let title = design::fit_line(
                    &painter,
                    &card.name(),
                    design::display_font((14.0 * zoom).max(8.0)),
                    theme.text,
                    card_rect.width()
                        - 2.0 * padding
                        - if !card.present && can_draw_detail { 84.*zoom } else if show_handle { handle.width() } else { 0.0 },
                );
                if title.size().y <= card_rect.height() {
                    painter.galley(
                        card_rect.left_center() + vec2(padding, -title.size().y / 2.0),
                        title,
                        theme.text,
                    );
                }
                if show_handle && interaction.hovered() {
                    design::external_arrow(
                        &painter,
                        handle.center(),
                        14.0 * zoom,
                        if handle_hovered {
                            theme.focus
                        } else {
                            theme.muted
                        },
                    );
                }
                painter.rect_stroke(
                    card_rect,
                    (10.0 * zoom).clamp(2.0, 10.0),
                    Stroke::new(1.0 + 0.5 * selection, border),
                    egui::StrokeKind::Inside,
                );
                continue;
            }
            let detail = ((zoom - 0.32) / 0.14).clamp(0., 1.);
            let inset = (5. * zoom).max(1.);
            let preview = Rect::from_min_max(
                card_rect.min + vec2(inset, inset),
                pos2(
                    card_rect.right() - inset,
                    egui::lerp(card_rect.bottom() - inset..=footer.top(), detail),
                ),
            );
            painter.rect_filled(preview, (6. * zoom).max(2.), tint.gamma_multiply(0.14));
            let texture = if card.present
                && (visible_index < 1800
                    || interaction.hovered()
                    || self.thumbnails.is_urgent(&path))
            {
                let size = if detailed_thumbnails {
                    ThumbnailSize::Detailed
                } else {
                    ThumbnailSize::Compact
                };
                self.thumbnails.visible(path.clone(), size)
            } else {
                None
            };
            let fade = design::ease(ctx, response.id.with("preview"), texture.is_some());
            if let Some(tex) = &texture {
                preview::paint(&painter, preview, tex, fade, hover);
            } else {
                design::file_symbol(
                    &painter,
                    preview.center(),
                    (29. * zoom).max(10.).min(preview.height() * 0.75),
                    tint,
                );
            }
            if interaction.hovered()
                && (zoom * 100.0).round() <= 45.0
                && !moving_card
                && !cutting
                && !gesture_active
                && self.quick_preview.is_none()
                && card.present
            {
                if let Some(pointer) = ctx.pointer_hover_pos() {
                    let size = vec2(228., 154.).min(window.size());
                    let corner = (pointer + vec2(18., 18.))
                        .min(window.max - size)
                        .max(window.min);
                    let popup = Rect::from_min_size(corner, size);
                    let overlay = ctx.layer_painter(egui::LayerId::new(
                        egui::Order::Tooltip,
                        response.id.with("zoom-preview"),
                    ));
                    overlay.rect_filled(popup, 8., theme.panel);
                    let image =
                        Rect::from_min_max(popup.min + vec2(6., 6.), popup.max - vec2(6., 30.));
                    if let Some(tex) = self
                        .thumbnails
                        .visible(path.clone(), ThumbnailSize::Detailed)
                        .as_ref()
                        .or(texture.as_ref())
                    {
                        preview::paint(&overlay, image, tex, 1., 1.);
                    }
                    let title = design::fit_line(
                        &overlay,
                        &card.name(),
                        design::display_font(14.),
                        theme.text,
                        size.x - 16.,
                    );
                    overlay.galley(popup.left_bottom() + vec2(8., -23.), title, theme.text);
                }
            }
            if !can_draw_detail {
                painter.rect_stroke(
                    card_rect,
                    (10. * zoom).max(2.),
                    Stroke::new(1. + selection, border),
                    egui::StrokeKind::Inside,
                );
                continue;
            }
            if !card.present {
                painter.text(preview.left_top() + vec2(6., 4.) * zoom, egui::Align2::LEFT_TOP, "Missing", design::display_font((12. * zoom).max(8.)), theme.danger);
            }
            painter.line_segment(
                [footer.left_top(), footer.right_top()],
                Stroke::new(1.0_f32, theme.border),
            );
            let title = design::fit_line(
                &painter,
                &card.name(),
                design::display_font((13.5 * zoom).max(8.0)),
                theme.text,
                footer.width() - 20.0 * zoom - if selected || response.has_focus() || handle_hovered { handle.width() } else { 0.0 },
            );
            painter.galley(
                pos2(
                    footer.left() + 10.0 * zoom,
                    footer.center().y - title.size().y / 2.0,
                ),
                title,
                theme.text,
            );
            if card.present && (selected || response.has_focus() || response.hovered() || handle_hovered) {
                if handle_hovered {
                    painter.rect_filled(handle.shrink(4.0 * zoom), 5, theme.border);
                }
                design::external_arrow(
                    &painter,
                    handle.center(),
                    14.0 * zoom,
                    if handle_hovered {
                        theme.focus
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
        for (id, bounds, cut) in overlays {
            if cut {
                painter.rect_filled(bounds, (10. * zoom).min(10.), Color32::from_white_alpha(110));
            } else if zoom >= 0.46 {
                let center = if titles_only { bounds.right_center() - vec2(42.*zoom,0.) } else { bounds.center() };
                let button = Rect::from_center_size(center, vec2(78., 27.) * zoom);
                let hit = ui.interact(button, ui.id().with(("remove-missing", id)), egui::Sense::click())
                    .on_hover_text("Remove missing card and its connections");
                painter.rect_filled(button, 5, if hit.hovered() { theme.pressed } else { theme.panel });
                painter.text(center, egui::Align2::CENTER_CENTER, "Remove", egui::FontId::proportional(14.*zoom), theme.danger);
                if hit.clicked() {
                    let path = active.layout.cards[active.by_id[&id]].path.clone();
                    if active.project.root.join(&path).try_exists().is_ok_and(|exists| !exists) {
                        active.layout.remove_matching(|p| p == path);
                        active.refresh_indexes_after_removal(ctx);
                        active.mark_edited(ctx);
                    }
                    active.restart_scan(ctx);
                }
            }
        }
        for job in self.imports.iter().filter(|job| job.project == active.project.id) {
            job.paint(&painter, origin, zoom, active);
        }
        active.canvas_group_controls(ui, &painter, &group_bounds, zoom, theme, reserved_drag, wire_button);
        if let Some((pointer, target, label)) = drop_hint {
            if let Some(index) = target {
                painter.rect_stroke(group_bounds[index].frame, 9, Stroke::new(2.0_f32, theme.focus), egui::StrokeKind::Inside);
            }
            let galley = design::fit_line(&painter, &label, egui::FontId::proportional(13.), theme.accent_text, rect.width().min(260.) - 20.);
            let size = galley.size() + vec2(16., 10.);
            let pos = (pointer + vec2(14., 16.)).min(rect.max - size).max(rect.min);
            painter.rect_filled(Rect::from_min_size(pos, size), 6, theme.accent);
            painter.galley(pos + vec2(8., 5.), galley, theme.accent_text);
        }
        if let Some((bounds, _)) = marquee {
            painter.rect(
                bounds,
                3,
                theme.focus.gamma_multiply(0.12),
                Stroke::new(1.0_f32, theme.focus),
                egui::StrokeKind::Inside,
            );
            ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        if let Some(id) = drag_selection {
            active.select(id, false);
        }
        if (gesture_active || cutting) && ctx.pointer_hover_pos().is_some_and(interactive_canvas)
        {
            ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        if !primary_down {
            self.canvas_drag_modifiers = None;
        }
        let menu_anchor = background.id.with("group-position");
        let on_group = background
            .interact_pointer_pos()
            .is_some_and(|p| group_bounds.iter().any(|g| g.frame.contains(p)));
        if !reserved_drag && !(background.secondary_clicked() && on_group) {
            if background.secondary_clicked()
                && let Some(p) = background.interact_pointer_pos()
            {
                ctx.data_mut(|data| data.insert_temp(menu_anchor, (p - origin) / zoom));
            }
            design::context_menu(&background, |ui| {
                if ui
                    .add_enabled(
                        !active.layout.cards.is_empty() || !active.layout.folders.is_empty(),
                        egui::Button::new("Clean up"),
                    )
                    .clicked()
                {
                    clean_up = true;
                    ui.close();
                }
                ui.separator();
                if ui
                    .add_enabled(
                        !active.selection.is_empty(),
                        egui::Button::new("Add group from selection"),
                    )
                    .clicked()
                {
                    active.group_selection(ctx, None);
                    ui.close();
                }
                if ui.button("Add empty virtual group").clicked() {
                    let point = ctx
                        .data(|d| d.get_temp::<Vec2>(menu_anchor))
                        .unwrap_or((rect.center() - origin) / zoom);
                    active.add_empty_group(point.into(), ctx);
                    active.inspect_group(active.layout.folders.len() - 1);
                    ui.close();
                }
            });
        }
        if clean_up {
            self.tidy_canvas(ctx);
            return;
        }
        let import_clicked = active.layout.cards.is_empty() && !active.layout.folders.iter().any(|group| group.anchor.is_some())
            && design::empty_canvas(
                ui,
                theme,
                rect,
                active.pending_scan.is_some(),
                self.imports.is_empty() && self.deletion.is_none() && self.new_project.is_none(),
            );

        if let Some(action) = file_action {
            self.workspace_action(action, ctx);
            return;
        }
        if !self.picker_import.is_empty() {
            let position = if active.layout.cards.is_empty() {
                vec2(32.0, 32.0)
            } else {
                (rect.center() - origin) / zoom - card_size / 2.0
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
            self.right_hover |= organization::right_down();
            self.left_hover |= primary_button_down();
            ctx.request_repaint();
            painter.rect_stroke(
                rect.shrink(5.0),
                10,
                Stroke::new(2.0_f32, theme.focus),
                egui::StrokeKind::Inside,
            );
        }
        if self.deletion.is_none()
            && self.new_project.is_none()
            && self.organization.is_none()
            && self.drop_choice.is_none()
            && !dropped.is_empty()
        {
            let pointer =
                native_cursor(frame, ctx.pixels_per_point()).or_else(|| ctx.pointer_hover_pos());
            match pointer {
                Some(pointer) if !rect.contains(pointer) => {
                    self.status = "Drop files onto the project canvas.".into()
                }
                _ => {
                    let point = (pointer.unwrap_or(rect.center()) - origin) / zoom;
                    if self.right_hover || organization::right_down() || !self.left_hover {
                        self.drop_choice = Some((dropped, [point.x, point.y]));
                    } else {
                        self.move_import = true;
                        self.import_drop(dropped, [point.x, point.y], false, ctx);
                    }
                }
            }
        }
        if !hovering {
            self.right_hover = false;
            self.left_hover = false;
        }
        if let Some(id) = click {
            self.select_card(id, false, keyboard::toggle_selection(ctx))
        }
        if let Some(path) = open {
            if let Err(error) = open_file(&path) {
                self.status = error
            }
        }
        if import_clicked {
            self.pick_files_to_import();
        }
        if titles_only != self.settings.canvas_titles_only {
            self.settings.canvas_titles_only = titles_only;
            self.save_settings();
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let theme = self.theme;
        if self.search {
            let dialog = egui::Modal::new(egui::Id::new("find-file"))
                .frame(design::dialog_frame(theme))
                .show(ctx, |ui| {
                    ui.set_width((ctx.content_rect().width() - 56.0).clamp(180.0, 470.0));
                    let close =
                        design::dialog_header(ui, theme, "Find a file", "Close file search", true);
                    let field = design::text_field(
                        ui,
                        theme,
                        &mut self.file_query,
                        "Filename, extension, or path",
                    );
                    if ui.is_visible() && std::mem::take(&mut self.focus_search) {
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
                            self.select_card(id, true, false);
                        }
                    }
                    ui.add_space(8.0);
                    self.results(ui, true);
                    close.clicked()
                });
            self.search = !(dialog.inner || dialog.should_close() || self.center_on.is_some());
        }
        if let Some(mut project) = self.new_project.take() {
            let modal = egui::Modal::new(egui::Id::new("new-project"))
                .area(egui::Modal::default_area(egui::Id::new("new-project")).fade_in(false))
                .frame(design::dialog_frame(theme))
                .show(ctx, |ui| {
                    ui.set_width(390.0);
                    let close =
                        design::dialog_header(ui, theme, "New project", "Close new project", true);
                    let existing = ui.button("Open existing folder").clicked();
                    ui.separator();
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
                        ui.add(egui::Label::new(RichText::new(caption).color(theme.muted)).wrap())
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
                        let cancel = ui.add(crate::design::secondary("Cancel")).clicked();
                        (create, cancel || close.clicked(), existing)
                    })
                    .inner
                });
            if modal.inner.2 && self.open_project_folder(ctx) {
                return;
            }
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
        if ctx.input(|input| input.viewport().close_requested()) && self.flush().is_err() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.pending_transition = Some(project_recovery::Transition::Close);
        }
        self.update_project_files(ctx);
        self.thumbnails.begin_frame(ctx);
        if self
            .export_handoff
            .as_ref()
            .is_some_and(|(_, frame)| *frame != ctx.cumulative_frame_nr())
        {
            if let Some((path, _)) = self.export_handoff.take() {
                ctx.stop_dragging();
                if primary_button_down() {
                    let drag_image = self.thumbnails.drag_image(&path);
                    if let Err(error) =
                        file_drag(frame, path, drag_image, ctx.input(|i| i.modifiers.shift))
                    {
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
        self.hovered_file = None;
        self.keyboard_shortcuts(ctx);
        self.canvas_edit_shortcuts(ctx);
        self.focused_file = None;
        if self.pending_transition.is_none() && self
            .active
            .as_ref()
            .and_then(|active| active.dirty_at)
            .is_some_and(|when| Instant::now() >= when)
        {
            if self.flush().is_err() {
                ctx.request_repaint_after(Duration::from_secs(15));
            }
        }
        let caption = self.toolbar(ctx);
        self.sidebar(ctx);
        self.save_error_banner(ctx);
        if self.active.as_ref().is_some_and(|active| !active.project.root.is_dir()) {
            egui::TopBottomPanel::top("missing-project-folder").show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Project folder is unavailable.");
                    if ui.button("Locate folder").clicked() {
                        self.locate_project_folder();
                    }
                });
            });
        }
        if self.list {
            if let Some(active) = &mut self.active {
                active.marquee = None;
                active.middle_pan = false;
            }
            self.wire_gesture.cancel();
            if let Some(active) = &mut self.active && active.move_start.is_some() { active.drag_paused = true; }
            if let Some(drag) = &mut self.export_drag { drag.paused = true; }
        }
        let file_transition = design::ease(ctx, egui::Id::new("files-view-transition"), self.list);
        let view_opacity = if self.list {
            file_transition
        } else {
            1.0 - file_transition
        };
        let content = egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme.panel))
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
                    let actions = Rect::from_center_size(content.center(), vec2(300.0, 110.0));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(actions), |ui| {
                        ui.vertical_centered(|ui| {
                            ui.label(design::heading(theme, "Open a workspace", 26.));
                            ui.colored_label(theme.muted, "Choose a folder to see its files on the canvas.");
                            ui.add_space(8.);
                            if ui.add(design::primary(theme, "Open existing folder")).clicked() {
                                self.open_project_folder(ctx);
                            }
                            if ui.button("New project").clicked() {
                                self.begin_new_project();
                            }
                        });
                    });
                } else if self.list {
                    ui.painter()
                        .rect_filled(content, theme.canvas_radius, theme.background);
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(20, 15))
                        .show(ui, |ui| {
                            if self.active.as_ref().is_some_and(|a| !a.inspector.hidden && (a.selected().is_some() || a.inspected_group_index().is_some())) {
                                ui.set_max_width((ui.available_width() - inspector::width(content) - inspector::GUTTER).max(130.));
                            }
                            ui.horizontal_wrapped(|ui| {
                                ui.label(design::heading(theme, "Files", 22.0));
                                ui.selectable_value(&mut self.folder_view, false, "All files");
                                ui.selectable_value(&mut self.folder_view, true, "Folders");
                            });
                            design::text_field(
                                ui,
                                theme,
                                &mut self.file_query,
                                "Find files by name, type, or path",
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

        self.hidden_items_dialog(ctx);
        self.dialogs(ctx);
        self.conflict_dialog(ctx);
        self.rename_group_dialog(ctx);
        self.batch_rename_dialog(ctx);
        self.organization_dialog(ctx);
        self.option_search_dialog(ctx);
        self.delete_dialog(ctx);
        self.show_quick_preview(ctx);
        self.preferences_dialog(ctx);
        self.poll_renames(ctx);
        self.import_history_dialog(ctx);
        self.relink_dialog(ctx);
        self.save_recovery_ui(ctx);
        keyboard::paint_focus(ctx, self.theme);
        self.thumbnails.submit();
        self.surfaces.finish(ctx);
        self.notifications(ctx, ctx.viewport_rect());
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
        self.promote_active_project();
        let _ = self.flush();
    }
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

fn file_drag(
    frame: &eframe::Frame,
    path: PathBuf,
    thumbnail: Option<Vec<u8>>,
    moving: bool,
) -> Result<(), String> {
    if !path.is_file() {
        return Err("The file is no longer available.".into());
    }
    drag::start_drag(
        frame,
        drag::DragItem::Files(vec![path]),
        drag::Image::Raw(thumbnail.unwrap_or_else(|| include_bytes!("drag-icon.png").to_vec())),
        |_, _| {},
        drag::Options {
            mode: if moving {
                drag::DragMode::Move
            } else {
                drag::DragMode::Copy
            },
            ..Default::default()
        },
    )
    .map_err(|error| format!("Could not start native file drag: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_search_closes_from_header_escape_or_backdrop() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let ctx = egui::Context::default();
        let mut grid = Grid::open(temp.path().to_owned(), &ctx, Instant::now())?;
        ctx.style_mut(|style| style.animation_time = 0.0);
        let draw = |grid: &mut Grid, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 650.))),
                    events,
                    ..Default::default()
                },
                |ctx| grid.dialogs(ctx),
            )
        };
        for dismissal in 0..3 {
            grid.search = true;
            grid.focus_search = true;
            for _ in 0..3 {
                draw(&mut grid, vec![]);
            }
            let panel = draw(&mut grid, vec![])
                .shapes
                .into_iter()
                .flat_map(|shape| match shape.shape {
                    egui::Shape::Vec(shapes) => shapes,
                    shape => vec![shape],
                })
                .find_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == grid.theme.panel && rect.rect.width() > 450. =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .expect("file search dialog");
            if dismissal == 1 {
                draw(
                    &mut grid,
                    vec![egui::Event::Key {
                        key: egui::Key::Escape,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    }],
                );
            } else {
                let point = if dismissal == 0 {
                    panel.right_top() + vec2(-36., 36.)
                } else {
                    pos2(10., 10.)
                };
                draw(&mut grid, vec![egui::Event::PointerMoved(point)]);
                for pressed in [true, false] {
                    draw(
                        &mut grid,
                        vec![egui::Event::PointerButton {
                            pos: point,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        }],
                    );
                }
            }
            assert!(
                !grid.search,
                "file search stayed open for dismissal {dismissal}"
            );
        }
        Ok(())
    }

    #[test]
    fn titles_only_control_hides_canvas_previews_and_saves_the_setting() -> std::io::Result<()> {
        use eframe::App;

        let temp = tempfile::tempdir()?;
        let root = temp.path().join("project");
        fs::create_dir(&root)?;
        fs::write(root.join("canvas-fixture.txt"), "example")?;
        let ctx = egui::Context::default();
        let mut grid = Grid::open(temp.path().join("data"), &ctx, Instant::now())?;
        grid.add_project(root, false, &ctx);
        let active = grid.active.as_mut().unwrap();
        active.add_file("canvas-fixture.txt".into(), Some([50., 50.]));
        active.clear_selection();
        ctx.style_mut(|style| style.animation_time = 0.0);

        let mut frame = eframe::Frame::_new_kittest();
        let mut time = 0.0;
        let mut draw = |events, elapsed| {
            time += elapsed;
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 650.))),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ctx| grid.update(ctx, &mut frame),
            )
        };
        let text_bounds = |output: &egui::FullOutput, label: &str| {
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.galley.rect.translate(text.pos.to_vec2()))
                }
                _ => None,
            })
        };
        for _ in 0..3 {
            draw(vec![], 0.016);
        }
        let thumbnails = draw(vec![], 0.016);
        let button = ctx
            .read_response(egui::Id::new("canvas-thumbnail-visibility"))
            .unwrap()
            .rect
            .center();
        assert!(text_bounds(&thumbnails, "Titles only").is_none());
        assert!(text_bounds(&thumbnails, "Hide canvas thumbnails").is_none());
        let thumbnail_baseline = text_bounds(&thumbnails, "canvas-fixture.txt").unwrap().center().y;

        let hover = draw(vec![egui::Event::PointerMoved(button)], 0.016);
        assert!(text_bounds(&hover, "Hide canvas thumbnails").is_none());
        draw(vec![], 0.6);
        let tooltip = draw(vec![], 0.016);
        assert!(text_bounds(&tooltip, "Hide canvas thumbnails").is_some());

        let mut click_toggle = || {
            for pressed in [true, false] {
                draw(
                    vec![egui::Event::PointerButton {
                        pos: button,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    }],
                    0.016,
                );
            }
            draw(vec![], 0.016)
        };
        let titles = click_toggle();
        assert!(text_bounds(&titles, "canvas-fixture.txt").is_some());
        assert!(text_bounds(&titles, "canvas-fixture.txt").unwrap().center().y < thumbnail_baseline - 20.);
        let saved: Settings = storage::load(&temp.path().join("data/settings.json"))?;
        assert!(saved.canvas_titles_only);

        let restored = click_toggle();
        assert!((text_bounds(&restored, "canvas-fixture.txt").unwrap().center().y - thumbnail_baseline).abs() < 1.);
        let saved: Settings = storage::load(&temp.path().join("data/settings.json"))?;
        assert!(!saved.canvas_titles_only);
        Ok(())
    }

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
    fn dragging_selected_cards_preserves_their_relative_positions() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("project");
        std::fs::create_dir(&root)?;
        let ctx = egui::Context::default();
        let mut grid = Grid::open(temp.path().join("data"), &ctx, Instant::now())?;
        grid.add_project(root, false, &ctx);
        let active = grid.active.as_mut().unwrap();
        for (i, name) in ["a", "b", "c"].iter().enumerate() {
            active.add_file((*name).into(), Some([i as f32 * 100., 0.]));
        }
        let first = active.layout.cards[0].id;
        let second = active.layout.cards[1].id;
        active.select(first, false);
        active.select(second, true);
        active.translate_cards(first, vec2(9., -7.));
        let positions: Vec<_> = active.layout.cards.iter().map(|c| c.point).collect();
        assert_eq!(positions, [[9., -7.], [109., -7.], [200., 0.]]);
        Ok(())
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
        let mut active = Active::new(project, Layout::default(), Vec::new(), &ctx);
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
            Vec::new(),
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
        let export = project_dir.path().join("export.txt");
        let export_index = active.by_path[Path::new("export.txt")];
        let previous = active.layout.cards[export_index].stamp;
        active.changed_previews.clear();
        active.activity = false;
        let mut replacement = tempfile::NamedTempFile::new_in(project_dir.path())?;
        std::io::Write::write_all(&mut replacement, b"new thumbnail content")?;
        replacement.persist(&export)?;
        assert!(wait_until(&mut active, &ctx, |active| {
            let card = &active.layout.cards[export_index];
            card.present
                && card.stamp.is_some()
                && card.stamp != previous
                && active.changed_previews.contains(&export)
                && active.activity
        }));

        let nested = project_dir.path().join("nested");
        fs::create_dir(&nested)?;
        fs::write(nested.join("item.txt"), "child")?;
        assert!(wait_for_file(&mut active, &ctx, "nested/item.txt"));
        let child_id = active.layout.cards[active.by_path[Path::new("nested/item.txt")]].id;
        let moved = project_dir.path().join("moved");
        fs::rename(&nested, &moved)?;
        assert!(wait_for_file(&mut active, &ctx, "moved/item.txt"));
        assert_eq!(
            active.layout.cards[active.by_path[Path::new("moved/item.txt")]].id,
            child_id
        );
        fs::remove_file(moved.join("item.txt"))?;
        fs::remove_dir(&moved)?;
        assert!(wait_until(&mut active, &ctx, |active| {
            !active.folders.contains(Path::new("moved"))
                && !active.layout.cards[active.by_id[&child_id]].present
        }));

        active
            .watch_overflow
            .store(true, std::sync::atomic::Ordering::Release);
        active.update_files(&ctx);
        assert!(active.reset_previews);
        fs::remove_file(project_dir.path().join("final.txt"))?;
        assert!(wait_until(&mut active, &ctx, |active| {
            !active.layout.cards[active.by_id[&initial_id]].present
        }));
        Ok(())
    }

    #[test]
    fn refreshes_a_visible_thumbnail_after_an_external_overwrite() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("project");
        fs::create_dir(&root)?;
        let source = root.join("preview.png");
        let write_image = |width, height| {
            image::RgbaImage::from_pixel(width, height, image::Rgba([40, 160, 190, 255]))
                .save(&source)
                .map_err(std::io::Error::other)
        };
        write_image(16, 9)?;
        let ctx = egui::Context::default();
        let mut grid = Grid::open(root.join("grid-data"), &ctx, Instant::now())?;
        grid.add_project(root, false, &ctx);
        let mut wait_for_thumbnail = |size| {
            let end = Instant::now() + Duration::from_secs(5);
            while Instant::now() < end {
                let mut thumbnail = None;
                let _ = ctx.run(egui::RawInput::default(), |ctx| {
                    grid.update_project_files(ctx);
                    grid.thumbnails.begin_frame(ctx);
                    let active = grid.active.as_ref().unwrap();
                    if active
                        .by_path
                        .get(Path::new("preview.png"))
                        .is_some_and(|&index| active.layout.cards[index].present)
                    {
                        thumbnail = grid
                            .thumbnails
                            .visible(source.clone(), ThumbnailSize::Compact);
                    }
                    grid.thumbnails.submit();
                });
                if let Some(texture) = thumbnail
                    && texture.size() == size
                {
                    return texture.id();
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("Timed out waiting for visible preview {size:?}");
        };
        let before = wait_for_thumbnail([16, 9]);
        write_image(9, 16)?;
        assert_ne!(wait_for_thumbnail([9, 16]), before);
        assert_eq!(grid.active.as_ref().unwrap().layout.cards.len(), 1);
        Ok(())
    }

    #[test]
    fn saved_text_replaces_visible_preview_pixels() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("project");
        fs::create_dir(&root)?;
        let file = root.join("notes.txt");
        fs::write(&file, "first line")?;
        let ctx = egui::Context::default();
        let mut grid = Grid::open(temp.path().join("data"), &ctx, Instant::now())?;
        grid.add_project(root, false, &ctx);
        let mut wait_pixels = |expected: &image::RgbaImage| {
            let deadline = Instant::now() + Duration::from_secs(5);
            let expected = egui::ColorImage::from_rgba_unmultiplied(
                [expected.width() as usize, expected.height() as usize],
                expected.as_raw(),
            );
            while Instant::now() < deadline {
                let mut id = None;
                let output = ctx.run(Default::default(), |ctx| {
                    grid.update_project_files(ctx);
                    grid.thumbnails.begin_frame(ctx);
                    id = grid
                        .thumbnails
                        .visible(file.clone(), ThumbnailSize::Compact)
                        .map(|t| t.id());
                    grid.thumbnails.submit();
                });
                if output.textures_delta.set.iter().any(|(texture, delta)| {
                    let egui::ImageData::Color(image) = &delta.image;
                    Some(*texture) == id && image.pixels == expected.pixels
                }) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("Saved text did not reach the visible texture");
        };
        wait_pixels(&preview::render(&file, 80, 46).unwrap());
        fs::write(&file, "other line")?;
        wait_pixels(&preview::render(&file, 80, 46).unwrap());
        Ok(())
    }

    #[test]
    fn duplicate_import_focuses_existing_card_without_repositioning() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("project");
        fs::create_dir(&root)?;
        fs::write(root.join("notes.txt"), "original")?;
        let ctx = egui::Context::default();
        let mut grid = Grid::open(temp.path().join("data"), &ctx, Instant::now())?;
        grid.add_project(root.clone(), false, &ctx);
        let active = grid.active.as_mut().unwrap();
        active.add_file("notes.txt".into(), Some([100., 200.]));
        let id = active.layout.cards[0].id;
        let project = active.project.id.clone();
        let (sender, receiver) = mpsc::channel();
        sender
            .send(ImportResult {
                moving: false, project,
                items: vec![(
                    root.join("notes.txt"),
                    Ok(storage::Imported::Existing("notes.txt".into())),
                )],
                point: [0., 0.],
                first_new_id: active.layout.next_id,
                group_imports: true,
                ai_error: None,
            })
            .unwrap();
        let (job, _) = import_progress::Job::new(
            active.project.id.clone(), 1, receiver, ctx.clone(),
        );
        grid.imports.push(job);
        grid.finish_imports(&ctx);
        let active = grid.active.as_ref().unwrap();
        assert_eq!(active.layout.cards.len(), 1);
        assert_eq!(active.layout.cards[0].point, [100., 200.]);
        assert_eq!(active.selected, Some(id));
        assert_eq!(grid.center_on, Some(id));
        assert!(grid.status.contains("Already in this project"));
        Ok(())
    }

    #[test]
    fn reimport_restores_hidden_files_and_recreates_missing_project_copies() -> std::io::Result<()>
    {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("project");
        let imports = root.join("Imports/Documents");
        fs::create_dir_all(&imports)?;
        let source = temp.path().join("notes.txt");
        let existing = imports.join("notes.txt");
        let missing_source = temp.path().join("missing.txt");
        fs::write(&source, "original")?;
        fs::write(&existing, "original")?;
        fs::write(&missing_source, "replacement")?;
        let ctx = egui::Context::default();
        let data = temp.path().join("data");
        let mut grid = Grid::open(data.clone(), &ctx, Instant::now())?;
        grid.add_project(root.clone(), false, &ctx);
        let active = grid.active.as_mut().unwrap();
        let existing_path = Path::new("Imports/Documents/notes.txt");
        let missing_path = Path::new("Imports/Documents/missing.txt");
        active.layout.visibility.hide("Imports/Documents".into());
        active.layout.visibility.hide(missing_path.to_owned());
        let layout_path = data
            .join("layouts")
            .join(format!("{}.json", active.project.id));
        assert_eq!(
            storage::copy_into_project(&active.project, &existing, &active.layout.visibility)?,
            storage::Imported::Existing(existing_path.to_owned())
        );
        grid.import_drop(vec![source, missing_source], [20., 40.], false, &ctx);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !grid.imports.is_empty() && Instant::now() < deadline {
            grid.finish_imports(&ctx);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(grid.imports.is_empty());
        let active = grid.active.as_ref().unwrap();
        assert!(active.layout.cards[active.by_path[existing_path]].present);
        assert!(active.layout.cards[active.by_path[missing_path]].present);
        assert_eq!(fs::read_dir(&imports)?.count(), 2);
        assert_eq!(fs::read_to_string(root.join(missing_path))?, "replacement");
        grid.flush()?;
        let reopened: Layout = storage::load(&layout_path)?;
        assert!(!reopened.is_hidden(existing_path));
        assert!(!reopened.is_hidden(missing_path));
        assert!(reopened.is_hidden(Path::new("Imports/Documents/still-hidden.txt")));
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

#[test]
fn canvas_left_drag_selects_and_middle_drag_pans_over_cards() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = egui::Context::default();
    let mut grid = Grid::open(dir.path().join("data"), &ctx, Instant::now())?;
    grid.add_project(dir.path().to_owned(), false, &ctx);
    let active = grid.active.as_mut().unwrap();
    active.add_file("one.png".into(), Some([100., 100.]));
    active.add_file("two.png".into(), Some([540., 100.]));
    active.clear_selection();
    let first = active.layout.cards[0].id;
    let second = active.layout.cards[1].id;
    let mut frame = eframe::Frame::_new_kittest();
    let mut draw = |grid: &mut Grid, events, modifiers| {
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 650.))),
                events,
                modifiers,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| grid.canvas(ui, ctx, &mut frame));
            },
        );
    };
    let plain = egui::Modifiers::NONE;
    let additive = egui::Modifiers::CTRL | egui::Modifiers::SHIFT;
    let click = |pos, button, pressed, modifiers| egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers,
    };
    let primary = egui::PointerButton::Primary;
    let middle = egui::PointerButton::Middle;
    for (start, end, modifiers) in [
        (pos2(40., 40.), pos2(410., 290.), plain),
        (pos2(500., 40.), pos2(830., 290.), additive),
    ] {
        draw(&mut grid, vec![egui::Event::PointerMoved(start)], modifiers);
        draw(
            &mut grid,
            vec![click(start, primary, true, modifiers)],
            modifiers,
        );
        draw(&mut grid, vec![egui::Event::PointerMoved(end)], modifiers);
        draw(
            &mut grid,
            vec![click(end, primary, false, modifiers)],
            modifiers,
        );
    }
    let active = grid.active.as_ref().unwrap();
    assert_eq!(active.selection, [first, second].into());
    assert_eq!(active.layout.pan, [0., 0.]);
    let start = pos2(180., 170.);
    let end = pos2(245., 205.);
    draw(&mut grid, vec![egui::Event::PointerMoved(start)], plain);
    draw(&mut grid, vec![click(start, middle, true, plain)], plain);
    draw(&mut grid, vec![egui::Event::PointerMoved(end)], plain);
    draw(&mut grid, vec![click(end, middle, false, plain)], plain);
    let active = grid.active.as_ref().unwrap();
    assert_eq!(active.selection, [first, second].into());
    assert_eq!(active.layout.pan, [65., 35.]);
    assert_eq!(active.layout.cards[0].point, [100., 100.]);
    Ok(())
}

#[test]
fn right_button_wire_gestures_and_touchpad_input_leave_cards_in_place() -> std::io::Result<()> {
    let fixture = tempfile::tempdir()?;
    let ctx = egui::Context::default();
    let mut grid = Grid::open(fixture.path().join("data"), &ctx, Instant::now())?;
    grid.add_project(fixture.path().to_owned(), false, &ctx);
    let active = grid.active.as_mut().unwrap();
    active.add_file("first.txt".into(), Some([100., 100.]));
    active.add_file("second.txt".into(), Some([400., 100.]));
    let mut frame = eframe::Frame::_new_kittest();
    let mut canvas_origin = Pos2::ZERO;
    let mut draw = |grid: &mut Grid, events, modifiers| {
        let _ = ctx.run(egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 650.))),
            events,
            modifiers,
            ..Default::default()
        }, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                canvas_origin = ui.max_rect().min;
                grid.canvas(ui, ctx, &mut frame);
            });
        });
        canvas_origin
    };
    let button = |pos, pressed, modifiers| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers,
    };
    let plain = egui::Modifiers::NONE;
    let shift = egui::Modifiers::SHIFT;
    let ctrl = egui::Modifiers::CTRL | egui::Modifiers::COMMAND;
    let start = pos2(150., 150.);
    let end = pos2(450., 150.);
    draw(&mut grid, vec![egui::Event::PointerMoved(start)], plain);
    draw(&mut grid, vec![button(start, true, shift)], shift);
    draw(&mut grid, vec![button(start, false, plain)], plain);
    assert!(!egui::Popup::is_any_open(&ctx));
    assert!(grid.active.as_ref().unwrap().layout.wires.is_empty());
    draw(&mut grid, vec![button(start, true, shift)], shift);
    draw(&mut grid, vec![egui::Event::PointerMoved(end)], plain);
    draw(&mut grid, vec![button(end, false, plain)], plain);
    assert_eq!(grid.active.as_ref().unwrap().layout.wires.len(), 1);
    let cut_start = pos2(350., 80.);
    let cut_end = pos2(350., 260.);
    draw(&mut grid, vec![egui::Event::PointerMoved(cut_start), button(cut_start, true, ctrl)], ctrl);
    draw(&mut grid, vec![egui::Event::PointerMoved(cut_end)], ctrl);
    assert_eq!(grid.active.as_ref().unwrap().layout.wires.len(), 1);
    draw(&mut grid, vec![button(cut_end, false, ctrl)], ctrl);
    assert!(grid.active.as_ref().unwrap().layout.wires.is_empty());
    grid.apply_history(false, &ctx);
    assert_eq!(grid.active.as_ref().unwrap().layout.wires.len(), 1);
    let anchor = pos2(260., 300.);
    draw(&mut grid, vec![
        egui::Event::PointerMoved(anchor),
        egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(3., 4.), modifiers: plain },
    ], plain);
    assert_eq!(grid.active.as_ref().unwrap().layout.pan, [3., 4.]);
    let origin = draw(&mut grid, vec![egui::Event::Zoom(1.25)], plain);
    let layout = &grid.active.as_ref().unwrap().layout;
    let local = anchor - origin;
    let anchored = (local - Vec2::from(layout.pan)) / layout.zoom.unwrap();
    assert!((anchored - (local - vec2(3., 4.))).length() < 0.01);
    assert_eq!(layout.cards[0].point, [100., 100.]);
    assert_eq!(layout.cards[1].point, [400., 100.]);
    let card = origin + Vec2::from(layout.pan) + vec2(150., 150.) * layout.zoom.unwrap();
    draw(&mut grid, vec![egui::Event::PointerMoved(card)], plain);
    draw(&mut grid, vec![button(card, true, plain)], plain);
    draw(&mut grid, vec![button(card, false, plain)], plain);
    assert!(egui::Popup::is_any_open(&ctx));
    Ok(())
}

#[test]
fn duplicate_transfer_waits_for_choice() -> std::io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let ctx = egui::Context::default();
    let root = tmp.path().join("project");
    let folder = root.clone();
    fs::create_dir_all(&folder)?;
    let source = tmp.path().join("duplicate.txt");
    let dest = folder.join("duplicate.txt");
    let mut grid = Grid::open(tmp.path().join("data"), &ctx, Instant::now())?;
    grid.add_project(root, false, &ctx);
    let project = grid.active.as_ref().unwrap().project.id.clone();
    for choice in [
        organization::Decision::Ignore,
        organization::Decision::Both,
        organization::Decision::Replace,
    ] {
        fs::write(&source, "incoming")?;
        fs::write(&dest, "original")?;
        grid.move_import = true;
        grid.import_drop(vec![source.clone()], [0., 0.], false, &ctx);
        let start = Instant::now();
        loop {
            if let Some((_, _, reply)) = grid.conflicts.lock().unwrap().pop_front() {
                assert_eq!(fs::read_to_string(&dest)?, "original");
                let (label, value) = grid.background_import(&project).unwrap();
                assert!(label.contains("Waiting for file choice") && label.contains("duplicate.txt"));
                assert_eq!(value, Some(0.));
                reply.send(choice).unwrap();
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(5));
        }
        while !grid.imports.is_empty() {
            grid.finish_imports(&ctx);
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(grid.background_import(&project).is_none());
        match choice {
            organization::Decision::Ignore => {
                assert!(source.is_file());
                assert!(grid.status.starts_with("Skipped"));
                assert!(grid.active.as_ref().unwrap().layout.cards.is_empty());
            }
            organization::Decision::Both => assert_eq!(
                fs::read_to_string(folder.join("duplicate (2).txt"))?,
                "incoming"
            ),
            organization::Decision::Replace => assert_eq!(fs::read_to_string(&dest)?, "incoming"),
        }
    }
    Ok(())
}
