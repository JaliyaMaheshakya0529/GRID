use super::{DeleteTarget, Deletion, Grid, Project, Theme, design, egui, storage, vec2};
use egui::{Align, Layout, Margin, Rect, RichText, Sense, Ui, WidgetInfo, WidgetType, pos2};

const FRAME_EDGE: f32 = 5.0;
const TITLE_BAR_HEIGHT: f32 = 44.0;
const TITLE_BAR_PADDING: f32 = 4.0;
const WINDOW_CONTROLS_WIDTH: f32 = 138.0;
const CAPTION_BOUNDS: *const u16 = windows_sys::w!("GridCaptionBounds");

fn is_maximized(ctx: &egui::Context) -> bool {
    ctx.input(|input| input.viewport().maximized.unwrap_or_default())
}

fn window_controls(ui: &mut Ui, theme: Theme, area: Rect, maximized: bool) -> bool {
    use design::Icon;
    use egui::ViewportCommand::{Close, Maximized, Minimized};
    let (size_icon, size_label) = if maximized {
        (Icon::Restore, "Restore window")
    } else {
        (Icon::Maximize, "Maximize window")
    };
    for (index, (icon, label, command)) in [
        (Icon::Minimize, "Minimize window", Minimized(true)),
        (size_icon, size_label, Maximized(!maximized)),
        (Icon::Close, "Close window", Close),
    ]
    .into_iter()
    .enumerate()
    {
        let width = area.width() / 3.0;
        let rect = Rect::from_min_size(
            area.min + vec2(index as f32 * width, 0.0),
            vec2(width, area.height()),
        );
        let response = ui.interact(
            rect,
            ui.id().with(("window-control", index)),
            Sense::click(),
        );
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
        let hover = design::ease(
            ui.ctx(),
            response.id,
            response.hovered() || response.has_focus(),
        );
        let closing = matches!(icon, Icon::Close);
        let fill = if closing {
            egui::Color32::from_rgb(175, 34, 48)
        } else {
            theme.hover
        };
        ui.painter()
            .rect_filled(rect, 0, fill.gamma_multiply(hover));
        design::chrome_icon(
            ui.painter(),
            rect,
            icon,
            if closing {
                theme.danger.lerp_to_gamma(egui::Color32::WHITE, hover)
            } else {
                theme.text
            },
        );
        if response.on_hover_text(label).clicked() {
            if closing {
                return true;
            }
            ui.ctx().send_viewport_cmd(command);
        }
    }
    false
}

fn resize_edge(
    rect: Rect,
    cursor: egui::Pos2,
) -> Option<(egui::viewport::ResizeDirection, egui::CursorIcon)> {
    use egui::{CursorIcon as Cursor, viewport::ResizeDirection as Edge};
    if !rect.contains(cursor) {
        return None;
    }
    let left = cursor.x < rect.left() + FRAME_EDGE;
    let right = cursor.x > rect.right() - FRAME_EDGE;
    let top = cursor.y < rect.top() + FRAME_EDGE;
    let bottom = cursor.y > rect.bottom() - FRAME_EDGE;
    match (left, right, top, bottom) {
        (true, _, true, _) => Some((Edge::NorthWest, Cursor::ResizeNwSe)),
        (_, true, true, _) => Some((Edge::NorthEast, Cursor::ResizeNeSw)),
        (true, _, _, true) => Some((Edge::SouthWest, Cursor::ResizeNeSw)),
        (_, true, _, true) => Some((Edge::SouthEast, Cursor::ResizeNwSe)),
        (true, _, _, _) => Some((Edge::West, Cursor::ResizeHorizontal)),
        (_, true, _, _) => Some((Edge::East, Cursor::ResizeHorizontal)),
        (_, _, true, _) => Some((Edge::North, Cursor::ResizeVertical)),
        (_, _, _, true) => Some((Edge::South, Cursor::ResizeVertical)),
        _ => None,
    }
}

fn over_window_controls(rect: Rect, point: egui::Pos2) -> bool {
    point.x >= rect.right() - WINDOW_CONTROLS_WIDTH && point.y < rect.top() + TITLE_BAR_HEIGHT
}

pub(super) fn window_frame(
    ctx: &egui::Context,
    theme: Theme,
    frame: &eframe::Frame,
    caption: Option<Rect>,
) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::{RemovePropW, SetPropW};

    let rect = ctx.viewport_rect();
    if let Ok(handle) = frame.window_handle() {
        if let RawWindowHandle::Win32(window) = handle.as_raw() {
            let bits = caption.map_or(0, |caption| {
                let pixel =
                    |x: f32| ((x - rect.left()) * ctx.pixels_per_point()).round() as u16 as usize;
                pixel(caption.left()) | (pixel(caption.right()) << 16)
            });
            // The property stores coordinates as bits. The subclass never dereferences it.
            unsafe {
                if bits == 0 {
                    RemovePropW(window.hwnd.get() as _, CAPTION_BOUNDS);
                } else {
                    SetPropW(window.hwnd.get() as _, CAPTION_BOUNDS, bits as _);
                }
            }
        }
    }
    if is_maximized(ctx) || ctx.input(|input| input.viewport().fullscreen.unwrap_or_default()) {
        return;
    }
    ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("window-outline"),
    ))
    .rect_stroke(
        rect,
        7,
        egui::Stroke::new(1.0_f32, theme.border),
        egui::StrokeKind::Inside,
    );
    if let Some((_, cursor)) = ctx
        .pointer_hover_pos()
        .filter(|&point| !over_window_controls(rect, point))
        .and_then(|point| resize_edge(rect, point))
    {
        ctx.set_cursor_icon(cursor);
    }
    let press = ctx.input(|input| {
        input.events.iter().find_map(|event| match event {
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                ..
            } => Some(*pos),
            _ => None,
        })
    });
    if let Some((edge, _)) = press
        .filter(|&point| !over_window_controls(rect, point))
        .and_then(|point| resize_edge(rect, point))
    {
        ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(edge));
    }
}

pub(super) fn configure_window(frame: &eframe::Frame, pixels_per_point: f32) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
    };
    use windows_sys::Win32::UI::Shell::SetWindowSubclass;
    let Ok(handle) = frame.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(window) = handle.as_raw() else {
        return;
    };
    let preference = DWMWCP_ROUND;
    let hwnd = window.hwnd.get() as _;
    // The owner thread registers a stateless hook. Windows removes it at window destruction.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&preference as *const i32).cast(),
            std::mem::size_of_val(&preference) as u32,
        );
        SetWindowSubclass(
            hwnd,
            Some(frame_hit_test),
            1,
            pixels_per_point.to_bits() as usize,
        );
    }
}

unsafe extern "system" fn frame_hit_test(
    hwnd: windows_sys::Win32::Foundation::HWND,
    message: u32,
    wparam: usize,
    lparam: isize,
    id: usize,
    scale_bits: usize,
) -> isize {
    use egui::viewport::ResizeDirection as Edge;
    use windows_sys::Win32::{
        Foundation::{POINT, RECT},
        Graphics::Gdi::ScreenToClient,
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    };
    // Hit-test synchronously before Windows starts its native resize loop.
    unsafe {
        if message == WM_NCHITTEST {
            let scale = f32::from_bits(scale_bits as u32).max(1.0);
            let mut bounds = RECT::default();
            let packed = lparam as u32;
            let mut cursor = POINT {
                x: packed as u16 as i16 as i32,
                y: (packed >> 16) as u16 as i16 as i32,
            };
            if GetClientRect(hwnd, &mut bounds) != 0 && ScreenToClient(hwnd, &mut cursor) != 0 {
                let rect = Rect::from_min_max(
                    pos2(bounds.left as f32 / scale, bounds.top as f32 / scale),
                    pos2(bounds.right as f32 / scale, bounds.bottom as f32 / scale),
                );
                let point = pos2(cursor.x as f32 / scale, cursor.y as f32 / scale);
                if IsZoomed(hwnd) == 0 && !over_window_controls(rect, point) {
                    if let Some((edge, _)) = resize_edge(rect, point) {
                        return match edge {
                            Edge::North => HTTOP,
                            Edge::South => HTBOTTOM,
                            Edge::East => HTRIGHT,
                            Edge::West => HTLEFT,
                            Edge::NorthEast => HTTOPRIGHT,
                            Edge::NorthWest => HTTOPLEFT,
                            Edge::SouthEast => HTBOTTOMRIGHT,
                            Edge::SouthWest => HTBOTTOMLEFT,
                        } as isize;
                    }
                }
                let packed = GetPropW(hwnd, CAPTION_BOUNDS) as usize;
                let left = packed as u16 as i32;
                let right = (packed >> 16) as u16 as i32;
                if (left..right).contains(&cursor.x)
                    && (FRAME_EDGE..TITLE_BAR_HEIGHT - TITLE_BAR_PADDING).contains(&point.y)
                {
                    return HTCAPTION as isize;
                }
            }
        } else if message == WM_DPICHANGED {
            let scale = (wparam as u16) as f32 / 96.0;
            SetWindowSubclass(hwnd, Some(frame_hit_test), id, scale.to_bits() as usize);
        } else if message == WM_NCDESTROY {
            RemovePropW(hwnd, CAPTION_BOUNDS);
            RemoveWindowSubclass(hwnd, Some(frame_hit_test), id);
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}

impl Grid {
    pub(super) fn toolbar(&mut self, ctx: &egui::Context) -> Option<Rect> {
        let theme = self.theme;
        let editor = super::edit::focused_editor(ctx);
        let maximized = is_maximized(ctx);
        let mut caption_bounds = None;
        egui::TopBottomPanel::top("toolbar")
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(theme.panel))
            .show(ctx, |ui| {
                let (row, _) = ui.allocate_exact_size(
                    vec2(ui.available_width(), TITLE_BAR_HEIGHT),
                    Sense::hover(),
                );
                let controls = Rect::from_min_max(
                    pos2(row.right() - WINDOW_CONTROLS_WIDTH, row.top()),
                    row.max,
                );
                let nav = Rect::from_min_max(
                    row.min + vec2(8.0, TITLE_BAR_PADDING),
                    pos2(controls.left() - 8.0, row.bottom() - TITLE_BAR_PADDING),
                );
                let mut navigation = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(nav)
                        .layout(Layout::left_to_right(Align::Center)),
                );
                navigation.spacing_mut().item_spacing = vec2(4.0, 0.0);
                let logo_slot = Rect::from_min_size(row.min, vec2(theme.rail_width, row.height()));
                let logo = Rect::from_center_size(logo_slot.center(), vec2(22.0, 22.0));
                ui.painter().image(
                    self.logo.id(),
                    logo,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    egui::Color32::WHITE,
                );
                navigation.add_space(logo_slot.right() - nav.left());
                if design::chrome_button(
                    &mut navigation,
                    theme,
                    design::Icon::Back,
                    "Previous project",
                    false,
                    !self.back_projects.is_empty(),
                )
                .clicked()
                {
                    self.navigate_projects(ctx, Direction::Back);
                }
                if design::chrome_button(
                    &mut navigation,
                    theme,
                    design::Icon::Forward,
                    "Next project",
                    false,
                    !self.forward_projects.is_empty(),
                )
                .clicked()
                {
                    self.navigate_projects(ctx, Direction::Forward);
                }
                navigation.add_space(10.0);
                egui::MenuBar::new()
                    .style(design::menu_style)
                    .config(egui::containers::menu::MenuConfig::new().style(design::menu_style))
                    .ui(&mut navigation, |ui| {
                        ui.set_min_height(34.0);
                        let file = ui.menu_button("File", |ui| self.file_menu(ui));
                        if self.keyboard_available(ctx)
                            && ctx.input_mut(|i| {
                                crate::keyboard::shortcut(i, egui::Modifiers::NONE, egui::Key::F10)
                            })
                        {
                            file.response.request_focus();
                        }
                        let edit = ui.menu_button("Edit", |ui| {
                            if !self.edit_menu_open {
                                self.edit_text_target = editor;
                            }
                            self.edit_menu(ui, self.edit_text_target);
                        });
                        self.edit_menu_open = edit.inner.is_some();
                        ui.menu_button("View", |ui| self.view_menu(ui));
                        let help = ui.menu_button("Help", |ui| {
                            if ui.button("Command palette    Ctrl+Shift+P").clicked() {
                                ui.close();
                                self.show_option_search();
                            }
                            ui.separator();
                            if ui.button("Keyboard shortcuts").clicked() {
                                ui.close();
                                self.open_preferences(ctx);
                            }
                            ui.separator();
                            ui.label("Find files   Ctrl+K");
                            ui.label("Quick Preview   Space");
                            ui.label("Group selected cards   Ctrl+G");
                            ui.label("Box select   Left-drag on empty canvas");
                            ui.label("Add to box selection   Ctrl+Shift+left-drag");
                            ui.label("Pan   Two-finger scroll or middle-drag");
                            ui.label("Zoom   Pinch or Ctrl+scroll");
                            ui.label("Rename   F2");
                            ui.label("Details   Alt+Enter");
                            ui.label("Join or leave a group   Left-drag a card across its frame");
                            ui.label("Move a group   Left-drag its header");
                            ui.label("Connect files   Shift+right-drag");
                            ui.label("Cut connections   Ctrl+right-drag");
                            ui.label("Item actions   Right-click");
                        });
                        let caption = Rect::from_min_max(
                            pos2(help.response.rect.right() + 8.0, nav.top()),
                            nav.max,
                        );
                        if caption.is_positive() {
                            caption_bounds = Some(caption);
                            let drag = ui.interact(
                                caption,
                                ui.id().with("window-caption"),
                                Sense::CLICK | Sense::DRAG,
                            );
                            if drag.double_clicked() {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                            } else if drag.drag_started_by(egui::PointerButton::Primary) {
                                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                            }
                            let center = row.center();
                            let half_width =
                                (center.x - caption.left()).min(caption.right() - center.x) - 8.0;
                            if half_width > 0.0
                                && let Some(active) = &self.active
                            {
                                let import = self.displayed_import(&active.project.id);
                                let stop = import.filter(|job| job.can_stop());
                                let mut title = Rect::from_center_size(
                                    center,
                                    vec2((2.0 * half_width).min(340.0), caption.height()),
                                );
                                let mut label = active.project.name().to_string();
                                if let Some(job) = stop {
                                    let stop_width = 30.;
                                    title.max.x = title.right().max(title.left() + stop_width + 2.);
                                    title.max.x -= stop_width;
                                    let button = Rect::from_min_size(
                                        pos2(title.right(), title.center().y - 13.), vec2(stop_width, 26.),
                                    );
                                    // Native caption hit testing must leave the stop button to egui.
                                    caption_bounds = Some(Rect::from_min_max(
                                        caption.min, pos2(button.left(), caption.bottom()),
                                    ));
                                    let response = ui.interact(button, ui.id().with("stop-import-renaming"), Sense::click());
                                    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "Stop auto-renaming"));
                                    design::paint_chrome_button(ui, theme, design::Icon::Stop, &response, false, true);
                                    if response.on_hover_text("Stop auto-renaming").clicked() {
                                        job.stop();
                                    }
                                }
                                if let Some((name, progress)) = import.map(|job| job.progress())
                                    .or_else(|| self.background_rename().map(|(name, value)| (name, Some(value))))
                                {
                                    label = name;
                                    drag.on_hover_text(&label);
                                    let mut bar = title;
                                    bar.min.y = bar.max.y - 3.;
                                    ui.painter().rect_filled(bar, 2, theme.border);
                                    let width = bar.width();
                                    if let Some(fraction) = progress {
                                        bar.max.x = bar.min.x + width * fraction.clamp(0., 1.);
                                    } else {
                                        let phase = if ctx.style().animation_time > 0. {
                                            ctx.request_repaint_after(std::time::Duration::from_millis(33));
                                            let time = ctx.input(|input| input.time);
                                            1. - ((time % 2.) - 1.).abs() as f32
                                        } else {
                                            0.5
                                        };
                                        bar.min.x += width * 0.75 * phase;
                                        bar.max.x = bar.min.x + width * 0.25;
                                    }
                                    if bar.is_positive() {
                                        ui.painter().rect_filled(bar, 2, theme.accent);
                                    }
                                }
                                let galley = design::fit_line(
                                    ui.painter(),
                                    &label,
                                    egui::FontId::proportional(theme.body_size),
                                    theme.muted,
                                    title.width(),
                                );
                                ui.painter().with_clip_rect(title).galley(
                                    title.center() - galley.size() / 2.0,
                                    galley,
                                    theme.muted,
                                );
                            }
                        }
                    });
                if window_controls(ui, theme, controls, maximized) {
                    self.request_transition(super::project_recovery::Transition::Close, ctx);
                }
            });
        caption_bounds
    }

    fn file_menu(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if ui.button("New project").clicked() {
            ui.close();
            self.begin_new_project();
        }
        if let Some(active) = &mut self.active && ui.button("New file…").clicked() {
            ui.close();
            if let Some(path) = rfd::FileDialog::new().set_title("Create a text file")
                .set_directory(&active.project.root).set_file_name("Untitled.txt")
                .add_filter("Text document", &["txt"]).save_file() {
                let result = (|| -> std::io::Result<()> {
                    let root = active.project.root.canonicalize()?;
                    let parent = path.parent().ok_or_else(|| std::io::Error::other("Choose a project folder."))?.canonicalize()?;
                    let relative = parent.strip_prefix(root).map_err(|_| std::io::Error::other("Choose a folder inside this project."))?
                        .join(path.file_name().ok_or_else(|| std::io::Error::other("Enter a file name."))?);
                    if active.layout.is_hidden(&relative) { return Err(std::io::Error::other("Choose a visible project folder and name.")); }
                    std::fs::File::create_new(&path)?;
                    active.add_file(relative.clone(), None);
                    let id = active.layout.cards[active.by_path[&relative]].id;
                    active.select(id, false);
                    active.mark_edited(&ctx);
                    self.center_on = Some(id);
                    self.status = format!("Created {}", relative.display());
                    Ok(())
                })();
                if let Err(error) = result { self.status = format!("Could not create file: {error}"); }
            }
        }
        if ui.button("Open existing folder").clicked() {
            ui.close();
            self.open_project_folder(&ctx);
        }
        let active = self.active.is_some();
        ui.separator();
        if ui
            .add_enabled(active, egui::Button::new("Import files"))
            .clicked()
        {
            ui.close();
            self.pick_files_to_import();
        }
        if ui.button("Import history").clicked() {
            ui.close();
            self.show_import_history();
        }
        if self.active.is_some() {
            if ui.button("Rearrange files on disk").clicked() {
                ui.close();
                self.review_organization(false);
            }
            if ui.button("Refresh files").clicked() {
                self.refresh_project(&ctx);
                ui.close();
            }
            ui.separator();
            let active = self.active.as_ref().unwrap();
            if let Some(action) = Deletion::menu(ui, self.theme, "project", true, || {
                DeleteTarget::Project(active.project.clone())
            }) {
                self.request_deletion(action);
            }
        }
    }

    fn view_menu(&mut self, ui: &mut Ui) {
        if let Some(active) = &mut self.active {
            let mut details = !active.inspector.hidden;
            if ui.checkbox(&mut details, "Details").changed() {
                active.inspector.hidden = !details;
                ui.close();
            }
        }
        if ui.checkbox(&mut self.sidebar, "Sidebar").changed() {
            ui.close();
        }
        if ui
            .selectable_value(&mut self.list, false, "Canvas")
            .clicked()
        {
            ui.close();
        }
        if self.active.is_some() {
            if ui.selectable_value(&mut self.list, true, "Files").clicked() {
                ui.close();
            }
            if ui.button("Hidden items").clicked() {
                self.hidden_items_open = true;
                ui.close();
            }
            if ui.button("Reset canvas view").clicked() {
                self.reset_canvas(ui.ctx());
                ui.close();
            }
        }
    }

    pub(super) fn sidebar(&mut self, ctx: &egui::Context) {
        let theme = self.theme;
        let mut projects_button = Rect::NOTHING;
        let rail = egui::SidePanel::left("activity")
            .resizable(false)
            .show_separator_line(true)
            .exact_width(theme.rail_width)
            .frame(
                egui::Frame::new()
                    .fill(theme.panel)
                    .inner_margin(Margin::symmetric(6, 8)),
            )
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    if design::chrome_button(
                        ui,
                        theme,
                        design::Icon::Sidebar,
                        "Toggle sidebar",
                        self.sidebar,
                        true,
                    )
                    .clicked()
                    {
                        self.sidebar = !self.sidebar;
                    }
                    let projects = design::chrome_button(
                        ui,
                        theme,
                        design::Icon::Folder,
                        "Projects",
                        self.sidebar && !self.list,
                        true,
                    );
                    projects_button = projects.rect;
                    if projects.hovered() && !self.sidebar {
                        self.projects_hover = true;
                    }
                    if projects.clicked() {
                        self.list = false;
                        self.sidebar = true;
                    }
                    if design::chrome_button(
                        ui,
                        theme,
                        design::Icon::File,
                        "Project files",
                        self.list && self.active.is_some(),
                        self.active.is_some(),
                    )
                    .clicked()
                    {
                        self.list = true;
                    }
                });
            });
        if self.sidebar {
            self.projects_hover = false;
        }
        let origin = rail.response.rect.right_top();
        let max_width = (ctx.content_rect().width() - theme.rail_width - 340.0).clamp(210.0, 520.0);
        let width = self
            .sidebar_width
            .unwrap_or(theme.sidebar_width)
            .clamp(175.0, max_width);
        let size = vec2(width, rail.response.rect.height());
        let bounds = Rect::from_min_size(origin, size);
        let bridge = Rect::from_min_max(
            projects_button.min,
            pos2(origin.x, projects_button.bottom()),
        );
        self.projects_hover &= ctx
            .pointer_hover_pos()
            .is_some_and(|p| bounds.contains(p) || bridge.contains(p));
        let slide = design::ease(
            ctx,
            egui::Id::new("projects-hover-slide"),
            self.projects_hover,
        );
        if slide > 0. && !self.sidebar {
            let visible = Rect::from_min_size(origin, vec2(size.x * slide, size.y));
            egui::Area::new(egui::Id::new("projects-hover"))
                .fixed_pos(origin)
                .movable(false)
                .fade_in(false)
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    ui.set_min_size(visible.size());
                    ui.set_clip_rect(visible.intersect(ui.clip_rect()));
                    ui.painter().rect_filled(visible, 0, theme.panel);
                    let full = bounds
                        .translate(vec2(visible.width() - size.x, 0.))
                        .shrink2(vec2(14., 10.));
                    let mut contents = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(full)
                            .layout(Layout::top_down(Align::Min)),
                    );
                    self.project_sidebar_contents(&mut contents);
                });
        }
        let progress = design::ease(ctx, egui::Id::new("projects-sidebar-slide"), self.sidebar);
        if progress <= 0.0 {
            return;
        }
        if progress >= 1.0 {
            let resize = if self.keyboard_available(ctx) {
                ctx.input_mut(|i| {
                    let keys = egui::Modifiers::CTRL | egui::Modifiers::ALT;
                    if crate::keyboard::repeating(i, keys, egui::Key::ArrowLeft) {
                        -16.0
                    } else if crate::keyboard::repeating(i, keys, egui::Key::ArrowRight) {
                        16.0
                    } else {
                        0.0
                    }
                })
            } else {
                0.0
            };
            let range = if resize == 0.0 {
                175.0..=max_width
            } else {
                ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
                let target = (width + resize).clamp(175.0, max_width);
                target..=target
            };
            let panel_id = egui::Id::new("projects-panel");
            let mouse_resizing = ctx
                .read_response(panel_id.with("__resize"))
                .is_some_and(|response| response.dragged());
            // Restore the preferred width when a narrow window temporarily clamps it.
            if let Some(mut state) = egui::containers::panel::PanelState::load(ctx, panel_id) {
                state.rect.max.x = state.rect.min.x + width;
                ctx.data_mut(|data| data.insert_persisted(panel_id, state));
            }
            let panel = egui::SidePanel::left("projects-panel")
                .resizable(true)
                .show_separator_line(false)
                .default_width(width)
                .width_range(range)
                .frame(
                    egui::Frame::new()
                        .fill(theme.panel)
                        .inner_margin(Margin::symmetric(14, 10)),
                )
                .show(ctx, |ui| {
                    ui.set_min_width(ui.available_width());
                    self.project_sidebar_contents(ui);
                });
            if mouse_resizing || resize != 0.0 {
                self.sidebar_width = Some(panel.response.rect.width());
            }
        } else {
            let slide = progress;
            egui::SidePanel::left("projects-slide")
                .resizable(false)
                .show_separator_line(false)
                .exact_width(width * slide)
                .frame(egui::Frame::new().fill(theme.panel))
                .show(ctx, |ui| {
                    ui.set_min_width(ui.available_width());
                    let visible = ui.max_rect();
                    let full = Rect::from_min_max(
                        pos2(visible.right() - width + 14.0, visible.top() + 10.0),
                        visible.max - vec2(14.0, 10.0),
                    );
                    let mut moving = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(full)
                            .layout(Layout::top_down(Align::Min)),
                    );
                    moving.set_clip_rect(visible.intersect(ui.clip_rect()));
                    self.project_sidebar_contents(&mut moving);
                });
        }
    }

    fn project_sidebar_contents(&mut self, ui: &mut Ui) {
        let theme = self.theme;
        let ctx = ui.ctx().clone();
        ui.label(design::heading(theme, "Projects", 27.0));
        ui.add_space(13.0);
        let (row, new_project) =
            ui.allocate_exact_size(vec2(ui.available_width(), 35.0), Sense::click());
        new_project.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "New project"));
        let hover = design::ease(
            &ctx,
            new_project.id,
            new_project.hovered() || new_project.has_focus(),
        );
        ui.painter().rect_filled(
            row,
            theme.button_radius.round() as u8,
            theme.hover.gamma_multiply(hover),
        );
        let icon = Rect::from_center_size(row.left_center() + vec2(21.0, 0.0), vec2(22.0, 30.0));
        design::chrome_icon(ui.painter(), icon, design::Icon::PlusCircle, theme.text);
        ui.painter().text(
            row.left_center() + vec2(41.0, 0.0),
            egui::Align2::LEFT_CENTER,
            "New project",
            egui::FontId::proportional(theme.body_size + 1.0),
            theme.text,
        );
        if new_project.clicked() {
            self.begin_new_project();
        }
        ui.add_space(16.0);
        ui.label(RichText::new("Recents").strong().color(theme.muted));
        if self.settings.projects.len() >= 8 || !self.project_query.is_empty() {
            design::text_field(ui, theme, &mut self.project_query, "Filter projects");
        }
        self.recent_projects(ui);
    }

    pub(super) fn pick_files_to_import(&mut self) {
        if let Some(paths) = rfd::FileDialog::new()
            .set_title("Import project files")
            .pick_files()
        {
            self.list = false;
            self.paste_import = false;
            self.picker_import = paths;
        }
    }

    pub(super) fn refresh_project(&mut self, ctx: &egui::Context) {
        if let Some(active) = &mut self.active {
            self.thumbnails.invalidate(&active.project.root);
            active.restart_scan(ctx);
        }
    }

    pub(super) fn reset_canvas(&mut self, ctx: &egui::Context) {
        let Some(active) = &mut self.active else {
            return;
        };
        self.list = false;
        if ctx.style().animation_time > 0.0 {
            active.camera = Some(super::CameraTransition {
                started: std::time::Instant::now(),
                from_pan: active.layout.pan.into(),
                from_zoom: active.layout.zoom.unwrap_or(1.0),
                to_pan: egui::Vec2::ZERO,
                to_zoom: 1.0,
            });
        } else {
            active.layout.pan = [0.0, 0.0];
            active.layout.zoom = None;
            active.camera = None;
            active.mark_dirty(ctx);
        }
    }

    fn recent_projects(&mut self, ui: &mut Ui) {
        let theme = self.theme;
        let query = self.project_query.to_lowercase();
        let mut selected = None;
        let mut action = None;
        let height = ui.available_height();
        egui::ScrollArea::vertical()
            .max_height(height)
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                let projects = &self.settings.projects;
                if projects.is_empty() {
                    ui.label(RichText::new("No recent projects").color(theme.muted));
                }
                for project in projects {
                    let name = project.name();
                    if !storage::matches_search(&name.to_lowercase(), &query) {
                        continue;
                    }
                    let current = self
                        .active
                        .as_ref()
                        .is_some_and(|active| active.project.id == project.id);
                    let (_, row) = ui.allocate_space(vec2(ui.available_width(), 33.0));
                    let row_id = ui.id().with(&project.id);
                    let hit = ui.interact(row, row_id, Sense::click());
                    if hit.gained_focus() {
                        hit.scroll_to_me(None);
                    }
                    hit.widget_info(|| {
                        WidgetInfo::selected(WidgetType::SelectableLabel, true, current, &name)
                    });
                    let hover = design::ease(
                        ui.ctx(),
                        hit.id.with("hover"),
                        hit.hovered() || hit.has_focus(),
                    );
                    let selection = design::ease(ui.ctx(), hit.id.with("selected"), current);
                    let fill = theme
                        .hover
                        .gamma_multiply(hover)
                        .lerp_to_gamma(theme.project_selection, selection);
                    ui.painter()
                        .rect_filled(row, theme.button_radius.round() as u8, fill);
                    let galley = design::fit_line(
                        ui.painter(),
                        &name,
                        egui::FontId::proportional(theme.body_size + 1.0),
                        theme.text,
                        row.width() - 24.0,
                    );
                    ui.painter().galley(
                        pos2(row.left() + 12.0, row.center().y - galley.size().y / 2.0),
                        galley,
                        theme.text,
                    );
                    design::context_menu(&hit, |ui| {
                        if design::menu_action(ui, theme, design::Icon::Open, "Show in Explorer") {
                            if let Err(error) = super::open_file(&project.root) {
                                self.status = error;
                            }
                        }
                        ui.separator();
                        if let Some(deletion) = Deletion::menu(ui, theme, "project", true, || {
                            DeleteTarget::Project(project.clone())
                        }) {
                            action = Some(deletion);
                        }
                    });
                    if hit
                        .on_hover_text(project.root.display().to_string())
                        .clicked()
                    {
                        selected = Some(project.clone());
                    }
                }
            });
        if let Some(action) = action {
            self.request_deletion(action);
        }
        if let Some(project) = selected {
            self.select_project(project, ui.ctx());
        }
    }

    pub(super) fn begin_new_project(&mut self) {
        self.search = false;
        self.wire_gesture.cancel();
        self.new_project = Some(Default::default());
        self.focus_new_project = true;
    }

    pub(super) fn select_project(&mut self, project: Project, ctx: &egui::Context) {
        self.request_transition(super::project_recovery::Transition::Select(project), ctx);
    }

    pub(super) fn select_saved_project(&mut self, project: Project, ctx: &egui::Context) {
        let current = self.active.as_ref().map(|active| active.project.id.clone());
        if current.as_ref() != Some(&project.id) {
            self.back_projects.push(current);
            self.forward_projects.clear();
            self.switch_project(Some(project), ctx);
        }
        self.list = false;
    }

    pub(super) fn forget_project_navigation(&mut self, project_id: &str) {
        self.back_projects
            .retain(|id| id.as_deref() != Some(project_id));
        self.forward_projects
            .retain(|id| id.as_deref() != Some(project_id));
    }

    fn navigate_projects(&mut self, ctx: &egui::Context, direction: Direction) {
        self.request_transition(super::project_recovery::Transition::Navigate(direction), ctx);
    }

    pub(super) fn navigate_saved_projects(&mut self, ctx: &egui::Context, direction: Direction) {
        loop {
            let history = match direction {
                Direction::Back => &mut self.back_projects,
                Direction::Forward => &mut self.forward_projects,
            };
            let Some(next) = history.pop() else { return };
            let project = next.as_ref().and_then(|id| {
                self.settings
                    .projects
                    .iter()
                    .find(|project| &project.id == id)
                    .cloned()
            });
            if next.is_some() && project.is_none() {
                continue;
            }
            let current = self.active.as_ref().map(|active| active.project.id.clone());
            if next != current {
                match direction {
                    Direction::Back => self.forward_projects.push(current),
                    Direction::Forward => self.back_projects.push(current),
                }
                self.switch_project(project, ctx);
                return;
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Direction {
    Back,
    Forward,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_bar_centers_project_name_at_different_window_widths() -> std::io::Result<()> {
        let directory = tempfile::tempdir()?;
        let ctx = egui::Context::default();
        let project = directory.path().join("Example project");
        std::fs::create_dir(&project)?;
        let mut grid = Grid::open(
            directory.path().join("data"),
            &ctx,
            std::time::Instant::now(),
        )?;
        grid.add_project(project, false, &ctx);

        for width in [750.0, 1536.0] {
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 460.0))),
                    ..Default::default()
                },
                |ctx| {
                    grid.toolbar(ctx);
                },
            );
            let title = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == "Example project" => {
                        Some(text)
                    }
                    _ => None,
                })
                .expect("the title bar displays the active project name");
            let title_center = title.pos + title.galley.size() / 2.0;
            assert!(title_center.distance(pos2(width / 2.0, TITLE_BAR_HEIGHT / 2.0)) < 1.0);
        }
        Ok(())
    }

    #[test]
    fn stop_button_cancels_the_displayed_batch_at_supported_widths() -> std::io::Result<()> {
        let directory = tempfile::tempdir()?;
        let ctx = egui::Context::default();
        let root = directory.path().join("project");
        std::fs::create_dir(&root)?;
        let source = root.join("a-very-long-filename-for-the-title-bar.txt");
        std::fs::write(&source, "fixture")?;
        let mut grid = Grid::open(directory.path().join("data"), &ctx, std::time::Instant::now())?;
        grid.add_project(root, false, &ctx);
        let project = grid.active.as_ref().unwrap().project.id.clone();

        for width in [750., 1536.] {
            grid.imports.clear();
            let (_queued_tx, queued_rx) = std::sync::mpsc::channel();
            let (_running_tx, running_rx) = std::sync::mpsc::channel();
            let (queued, queued_progress) = super::super::import_progress::Job::new(
                project.clone(), 1, queued_rx, ctx.clone(),
            );
            let (running, progress) = super::super::import_progress::Job::new(
                project.clone(), 1, running_rx, ctx.clone(),
            );
            queued.stage(std::slice::from_ref(&source), [0., 0.]);
            running.stage(std::slice::from_ref(&source), [0., 0.]);
            progress.start(0, &source);
            progress.phase(super::super::import_progress::Phase::Naming(0.5));
            grid.imports.extend([queued, running]);

            let mut draw = |events| {
                let mut caption = None;
                let _ = ctx.run(egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(width, 460.))),
                    events,
                    ..Default::default()
                }, |ctx| caption = grid.toolbar(ctx));
                caption.unwrap()
            };
            let caption = draw(Vec::new());
            let cursor = pos2(caption.right() + 15., TITLE_BAR_HEIGHT / 2.);
            assert!(cursor.x < width - WINDOW_CONTROLS_WIDTH);
            draw(vec![egui::Event::PointerMoved(cursor)]);
            for pressed in [true, false] {
                draw(vec![egui::Event::PointerButton {
                    pos: cursor, button: egui::PointerButton::Primary, pressed,
                    modifiers: egui::Modifiers::NONE,
                }]);
            }
            assert!(progress.stopped());
            assert!(!queued_progress.stopped());
        }
        Ok(())
    }

    #[test]
    fn sidebar_reflows_gradually_in_both_directions() -> std::io::Result<()> {
        let directory = tempfile::tempdir()?;
        let ctx = egui::Context::default();
        let mut grid = Grid::open(directory.path().to_owned(), &ctx, std::time::Instant::now())?;
        ctx.style_mut(|style| style.animation_time = 0.15);
        let mut frame = |time, open| {
            grid.sidebar = open;
            let mut left = 0.0;
            let _ = ctx.run(
                egui::RawInput {
                    time: Some(time),
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1100.0, 730.0))),
                    ..Default::default()
                },
                |ctx| {
                    grid.sidebar(ctx);
                    left = ctx.available_rect().left();
                },
            );
            left
        };
        let expanded = frame(0.0, true);
        let closing = (1..=4)
            .map(|tick| frame(f64::from(tick) / 60.0, false))
            .last()
            .unwrap();
        let collapsed = (5..=36)
            .map(|tick| frame(f64::from(tick) / 60.0, false))
            .last()
            .unwrap();
        let opening = (37..=40)
            .map(|tick| frame(f64::from(tick) / 60.0, true))
            .last()
            .unwrap();
        let reopened = (41..=72)
            .map(|tick| frame(f64::from(tick) / 60.0, true))
            .last()
            .unwrap();
        assert!(
            collapsed < closing && closing < expanded,
            "{expanded} → {closing} → {collapsed}"
        );
        assert!(
            collapsed < opening && opening < reopened,
            "{collapsed} → {opening} → {reopened}"
        );
        assert!((expanded - collapsed - grid.theme.sidebar_width).abs() < 1.0);
        assert!((reopened - expanded).abs() < 1.0);
        Ok(())
    }

    #[test]
    fn custom_frame_resizes_at_edges_and_corners_only() {
        use egui::viewport::ResizeDirection;
        let window = Rect::from_min_size(pos2(10.0, 30.0), vec2(750.0, 460.0));
        let direction = |point| resize_edge(window, point).map(|(edge, _)| edge);
        assert_eq!(
            direction(pos2(12.0, 32.0)),
            Some(ResizeDirection::NorthWest)
        );
        assert_eq!(
            direction(pos2(758.0, 488.0)),
            Some(ResizeDirection::SouthEast)
        );
        assert_eq!(direction(pos2(758.0, 50.0)), Some(ResizeDirection::East));
        assert_eq!(direction(pos2(375.0, 488.0)), Some(ResizeDirection::South));
        assert_eq!(direction(pos2(375.0, 53.0)), None);
        assert_eq!(direction(pos2(9.0, 32.0)), None);
    }

    #[test]
    fn navigates_recent_projects_and_discards_forward_history_on_new_selection()
    -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let ctx = egui::Context::default();
        let data = dir.path().join("data");
        let workspace = dir.path().join("workspace");
        let first = workspace.join("First");
        let second = workspace.join("Second");
        std::fs::create_dir_all(&first)?;
        std::fs::create_dir_all(&second)?;
        let mut grid = Grid::open(data.clone(), &ctx, std::time::Instant::now())?;

        grid.add_project(first.clone(), false, &ctx);
        grid.add_project(second.clone(), false, &ctx);
        assert_eq!(grid.settings.projects[0].root, second);

        grid.navigate_projects(&ctx, Direction::Back);
        assert_eq!(grid.active.as_ref().unwrap().project.root, first);
        assert_eq!(grid.settings.projects[0].root, second);
        grid.refresh_project(&ctx);
        grid.reset_canvas(&ctx);
        grid.promote_active_project();
        assert_eq!(grid.settings.projects[0].root, second);
        grid.active.as_mut().unwrap().mark_edited(&ctx);
        grid.promote_active_project();
        assert_eq!(grid.settings.projects[0].root, first);
        grid.navigate_projects(&ctx, Direction::Forward);
        assert_eq!(grid.active.as_ref().unwrap().project.root, second);
        assert_eq!(grid.settings.projects[0].root, first);
        grid.navigate_projects(&ctx, Direction::Back);
        grid.navigate_projects(&ctx, Direction::Back);
        assert!(grid.active.is_none());
        grid.add_project(second, false, &ctx);
        assert!(grid.forward_projects.is_empty());
        drop(grid);
        let grid = Grid::open(data, &ctx, std::time::Instant::now())?;
        assert_eq!(grid.settings.projects[0].root, first);
        Ok(())
    }
}
