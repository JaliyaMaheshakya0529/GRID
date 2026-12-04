use super::{Grid, Project, design, egui, storage};

#[derive(Clone, Copy)]
enum OptionAction {
    NewProject,
    OpenFolder,
    Import,
    Refresh,
    FindFiles,
    Sidebar,
    Canvas,
    Files,
    ResetView,
    Restore,
    EditTheme,
    ReloadTheme,
}

const OPTIONS: [(OptionAction, &str); 12] = [
    (OptionAction::NewProject, "New project"),
    (OptionAction::OpenFolder, "Open existing folder"),
    (OptionAction::Import, "Import files"),
    (OptionAction::Refresh, "Refresh files"),
    (OptionAction::FindFiles, "Find files"),
    (OptionAction::Sidebar, "Toggle sidebar"),
    (OptionAction::Canvas, "Show canvas"),
    (OptionAction::Files, "Show project files"),
    (OptionAction::ResetView, "Reset canvas view"),
    (OptionAction::Restore, "Restore hidden files and folders"),
    (OptionAction::EditTheme, "Open theme.css"),
    (OptionAction::ReloadTheme, "Reload theme"),
];

enum SearchResult {
    Option(OptionAction),
    Project(Project),
}

impl Grid {
    pub(super) fn show_option_search(&mut self) {
        self.search = false;
        self.option_search = Some(String::new());
        self.focus_option_search = true;
    }

    pub(super) fn option_search_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut query) = self.option_search.take() else {
            return;
        };
        let theme = self.theme;
        let mut chosen = None;
        let modal = egui::Modal::new(egui::Id::new("option-search"))
            .area(egui::Modal::default_area(egui::Id::new("option-search")).fade_in(false))
            .frame(design::dialog_frame(theme))
            .show(ctx, |ui| {
                ui.set_width(440.0);
                ui.label(design::heading(theme, "Search GRID", 22.0));
                let field =
                    design::text_field(ui, theme, &mut query, "Search options and projects…");
                if std::mem::take(&mut self.focus_option_search) {
                    field.request_focus();
                }
                let enter = (field.has_focus() || field.lost_focus())
                    && ui.input(|input| input.key_pressed(egui::Key::Enter));
                let query = query.to_lowercase();
                egui::ScrollArea::vertical()
                    .max_height(310.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                            let mut has_results = false;
                            for (action, label) in OPTIONS {
                                if !storage::matches_search(&label.to_lowercase(), &query)
                                    || !self.option_enabled(action)
                                {
                                    continue;
                                }
                                let response = ui.button(label);
                                if response.gained_focus() {
                                    response.scroll_to_me(None);
                                }
                                if response.clicked() || (enter && !has_results) {
                                    chosen = Some(SearchResult::Option(action));
                                }
                                has_results = true;
                            }
                            for project in &self.settings.projects {
                                let name = project.name();
                                if !storage::matches_search(
                                    &format!("project {name}").to_lowercase(),
                                    &query,
                                ) {
                                    continue;
                                }
                                let response = ui
                                    .button(format!("Project · {name}"))
                                    .on_hover_text(project.root.display().to_string());
                                if response.gained_focus() {
                                    response.scroll_to_me(None);
                                }
                                if response.clicked() || (enter && !has_results) {
                                    chosen = Some(SearchResult::Project(project.clone()));
                                }
                                has_results = true;
                            }
                            if !has_results {
                                ui.colored_label(theme.muted, "No matching options or projects.");
                            }
                        });
                    });
            });
        if modal.should_close() {
            return;
        }
        match chosen {
            Some(SearchResult::Project(project)) => self.select_project(project, ctx),
            Some(SearchResult::Option(action)) => self.run_option(action, ctx),
            None => self.option_search = Some(query),
        }
    }

    fn option_enabled(&self, action: OptionAction) -> bool {
        match action {
            OptionAction::Import
            | OptionAction::Refresh
            | OptionAction::FindFiles
            | OptionAction::Files
            | OptionAction::ResetView => self.active.is_some(),
            OptionAction::Restore => self
                .active
                .as_ref()
                .is_some_and(|active| active.layout.visibility.has_hidden_items()),
            _ => true,
        }
    }

    fn run_option(&mut self, action: OptionAction, ctx: &egui::Context) {
        match action {
            OptionAction::NewProject => self.begin_new_project(),
            OptionAction::OpenFolder => self.open_project_folder(ctx),
            OptionAction::Import => self.pick_files_to_import(),
            OptionAction::Refresh => self.refresh_project(ctx),
            OptionAction::FindFiles => {
                self.search = true;
                self.focus_search = true;
            }
            OptionAction::Sidebar => self.sidebar = !self.sidebar,
            OptionAction::Canvas => self.list = false,
            OptionAction::Files => self.list = true,
            OptionAction::ResetView => self.reset_canvas(ctx),
            OptionAction::Restore => {
                if let Some(active) = &mut self.active {
                    let mut layout = active.layout.clone();
                    layout.visibility = Default::default();
                    let path = self
                        .data
                        .join("layouts")
                        .join(format!("{}.json", active.project.id));
                    match storage::save(&path, &layout) {
                        Ok(()) => {
                            active.activity |= active.layout.visibility.has_hidden_items();
                            active.layout = layout;
                            active.dirty_at = None;
                            active.restart_scan(ctx);
                            self.status = "Restored hidden files and folders.".into();
                        }
                        Err(error) => {
                            self.status = format!("Could not restore hidden items: {error}")
                        }
                    }
                }
            }
            OptionAction::EditTheme => {
                if let Err(error) = self.open_theme() {
                    self.status = error;
                }
            }
            OptionAction::ReloadTheme => {
                if let Err(error) = self.reload_theme(ctx) {
                    self.status = error;
                }
            }
        }
    }
}
