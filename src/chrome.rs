use super::{DeleteTarget, Deletion, Grid, Project, design, egui, storage, vec2};
use egui::{Align, Layout, Margin, Rect, RichText, Sense, Ui, WidgetInfo, WidgetType, pos2};

impl Grid {
    pub(super) fn toolbar(&mut self, ctx: &egui::Context) {
        let theme = self.theme;
        let editor = super::edit::focused_editor(ctx);
        egui::TopBottomPanel::top("toolbar")
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(theme.panel)
                    .inner_margin(Margin::symmetric(8, 4)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(4.0, 0.0);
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
                    ui.add_space(5.0);
                    if design::chrome_button(
                        ui,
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
                        ui,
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
                    ui.add_space(10.0);
                    egui::MenuBar::new()
                        .style(design::menu_style)
                        .config(egui::containers::menu::MenuConfig::new().style(design::menu_style))
                        .ui(ui, |ui| {
                            ui.set_min_height(34.0);
                            ui.menu_button("File", |ui| self.file_menu(ui));
                            let edit = ui.menu_button("Edit", |ui| {
                                if !self.edit_menu_open {
                                    self.edit_text_target = editor;
                                }
                                self.edit_menu(ui, self.edit_text_target);
                            });
                            self.edit_menu_open = edit.inner.is_some();
                            ui.menu_button("View", |ui| self.view_menu(ui));
                            ui.menu_button("Help", |ui| {
                                if ui.button("Search…").clicked() {
                                    ui.close();
                                    self.show_option_search();
                                }
                                ui.separator();
                                ui.label("Find files   Ctrl+K");
                                ui.label("Pan the canvas   Drag the background");
                                ui.label("Zoom the canvas   Scroll");
                                ui.label("Connect files   Shift + right-drag");
                                ui.label("Item actions   Right-click");
                            });
                            if let Some(active) = &self.active {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let name = active.project.name();
                                    ui.add(
                                        egui::Label::new(RichText::new(name).color(theme.muted))
                                            .truncate(),
                                    )
                                    .on_hover_text(active.project.root.display().to_string());
                                });
                            }
                        });
                });
            });
    }

    fn file_menu(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if ui.button("New project…").clicked() {
            ui.close();
            self.begin_new_project();
        }
        if ui.button("Open existing folder…").clicked() {
            ui.close();
            self.open_project_folder(&ctx);
        }
        let active = self.active.is_some();
        ui.separator();
        if ui
            .add_enabled(active, egui::Button::new("Import files…"))
            .clicked()
        {
            ui.close();
            self.pick_files_to_import();
        }
        if self.active.is_some() {
            if ui.button("Refresh files").clicked() {
                self.refresh_project(&ctx);
                ui.close();
            }
            ui.separator();
            let active = self.active.as_ref().unwrap();
            if let Some(action) = Deletion::menu(ui, self.theme, "project", true, || {
                DeleteTarget::Project(active.project.clone())
            }) {
                self.deletion = Some(action);
            }
        }
    }

    fn view_menu(&mut self, ui: &mut Ui) {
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
            if ui.button("Reset canvas view").clicked() {
                self.reset_canvas(ui.ctx());
                ui.close();
            }
        }
        ui.separator();
        self.theme_menu(ui);
    }

    pub(super) fn sidebar(&mut self, ctx: &egui::Context) {
        let theme = self.theme;
        egui::SidePanel::left("activity")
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
                        design::Icon::Folder,
                        "Projects",
                        self.sidebar && !self.list,
                        true,
                    )
                    .clicked()
                    {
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
        if !self.sidebar {
            return;
        }
        let max_width = (ctx.content_rect().width() - theme.rail_width - 340.0).clamp(210.0, 520.0);
        egui::SidePanel::left("projects")
            .resizable(true)
            .show_separator_line(true)
            .default_width(theme.sidebar_width)
            .width_range(175.0..=max_width)
            .frame(
                egui::Frame::new()
                    .fill(theme.panel)
                    .inner_margin(Margin::symmetric(14, 10)),
            )
            .show(ctx, |ui| {
                ui.label(design::heading(theme, "Projects", 27.0));
                ui.add_space(13.0);
                let (row, new_project) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 35.0), Sense::click());
                new_project
                    .widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "New project"));
                let hover = design::ease(
                    ctx,
                    new_project.id,
                    new_project.hovered() || new_project.has_focus(),
                );
                ui.painter().rect_filled(
                    row,
                    theme.button_radius.round() as u8,
                    theme.hover.gamma_multiply(hover),
                );
                let icon =
                    Rect::from_center_size(row.left_center() + vec2(21.0, 0.0), vec2(22.0, 30.0));
                design::chrome_icon(ui.painter(), icon, design::Icon::NewFolder, theme.text);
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
                    design::text_field(ui, theme, &mut self.project_query, "Filter projects…");
                }
                self.recent_projects(ui);
            });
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
            self.thumbs.clear();
            self.thumbnail_order.clear();
            self.thumbnail_worker = None;
            active.start_scan(ctx);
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
            self.deletion = Some(action);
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
enum Direction {
    Back,
    Forward,
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let mut grid = Grid::open(data, &ctx, std::time::Instant::now())?;

        grid.add_project(first.clone(), false, &ctx);
        grid.add_project(second.clone(), false, &ctx);
        assert_eq!(grid.settings.projects[0].root, second);

        grid.navigate_projects(&ctx, Direction::Back);
        assert_eq!(grid.active.as_ref().unwrap().project.root, first);
        assert_eq!(grid.settings.projects[0].root, first);
        grid.navigate_projects(&ctx, Direction::Forward);
        assert_eq!(grid.active.as_ref().unwrap().project.root, second);
        grid.navigate_projects(&ctx, Direction::Back);
        grid.navigate_projects(&ctx, Direction::Back);
        assert!(grid.active.is_none());
        grid.add_project(second, false, &ctx);
        assert!(grid.forward_projects.is_empty());
        Ok(())
    }
}
