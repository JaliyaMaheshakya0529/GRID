use super::{Grid, Project, design, egui, storage};

#[derive(Clone, Copy)]
enum OptionAction {
    NewProject,
    OpenFolder,
    Import,
    ImportHistory,
    LocateFolder,
    Undo,
    Redo,
    ZoomSelection,
    Refresh,
    Rearrange,
    TidyCanvas,
    Rename,
    Details,
    Group,
    RemoveGroup,
    MoveGroup(usize),
    FindFiles,
    Sidebar,
    Canvas,
    Files,
    ResetView,
    Restore,
    Preferences,
}

const OPTIONS: [(OptionAction, &str); 22] = [
    (OptionAction::NewProject, "New project"),
    (OptionAction::OpenFolder, "Open existing folder"),
    (OptionAction::Import, "Import files"),
    (OptionAction::ImportHistory, "Import history"),
    (OptionAction::LocateFolder, "Locate project folder"),
    (OptionAction::Undo, "Undo"),
    (OptionAction::Redo, "Redo"),
    (OptionAction::ZoomSelection, "Zoom to selection"),
    (OptionAction::Refresh, "Refresh files"),
    (OptionAction::Rearrange, "Rearrange files on disk"),
    (OptionAction::TidyCanvas, "Clean up items"),
    (OptionAction::Rename, "Rename · F2"),
    (OptionAction::Details, "Details · Alt+Enter"),
    (OptionAction::Group, "Group · Ctrl+G"),
    (OptionAction::RemoveGroup, "Remove from group"),
    (OptionAction::FindFiles, "Find files"),
    (OptionAction::Sidebar, "Toggle sidebar"),
    (OptionAction::Canvas, "Show canvas"),
    (OptionAction::Files, "Show project files"),
    (OptionAction::ResetView, "Reset canvas view"),
    (OptionAction::Restore, "Hidden items · Restore hidden files and folders"),
    (
        OptionAction::Preferences,
        "Preferences · Theme, keyboard shortcuts, and imports",
    ),
];

#[derive(Clone)]
enum SearchResult {
    Option(OptionAction),
    Project(Project),
    Group(usize),
}

impl Grid {
    pub(super) fn show_option_search(&mut self) {
        self.search = false;
        self.option_search = Some(String::new());
        self.focus_option_search = true;
        self.option_index = 0;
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
                ui.set_width(440.0_f32.min(ctx.content_rect().width() - 48.));
                let close = design::dialog_header(
                    ui,
                    theme,
                    "Command palette",
                    "Close command palette",
                    true,
                );
                let delta = ui.input_mut(|i| {
                    if super::keyboard::repeating(i, egui::Modifiers::NONE, egui::Key::ArrowDown) {
                        1
                    } else if super::keyboard::repeating(
                        i,
                        egui::Modifiers::NONE,
                        egui::Key::ArrowUp,
                    ) {
                        -1
                    } else {
                        0
                    }
                });
                let pressed_enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                let field =
                    design::text_field(ui, theme, &mut query, "Search options and projects");
                if std::mem::take(&mut self.focus_option_search) {
                    field.request_focus();
                }
                let enter = (field.has_focus() || field.lost_focus()) && pressed_enter;
                if field.changed() {
                    self.option_index = 0;
                }
                let query = query.to_lowercase();
                let mut groups: Vec<_> = self.active.iter().flat_map(|active| {
                    active.layout.folders.iter().enumerate().map(|(index, group)| {
                        let first = group.members.iter().filter_map(|id| active.by_id.get(id))
                            .map(|&i| active.layout.cards[i].name()).min().unwrap_or_default();
                        (SearchResult::Group(index), format!("Jump to group · {} · {} files · {first}", group.name, group.members.len()))
                    })
                }).filter(|(_, label)| storage::matches_search(&label.to_lowercase(), &query)).collect();
                if let Some(active) = &self.active {
                    for (index, group) in active.layout.folders.iter().enumerate() {
                        let label = format!("Move to group · {}", group.name);
                        if !group.members.is_empty() && !active.selection.is_subset(&group.members)
                            && storage::matches_search(&label.to_lowercase(), &query) {
                            groups.push((SearchResult::Option(OptionAction::MoveGroup(index)), label));
                        }
                    }
                }
                let count = OPTIONS
                    .iter()
                    .filter(|(a, label)| {
                        self.option_enabled(*a)
                            && storage::matches_search(&label.to_lowercase(), &query)
                    })
                    .count()
                    + self
                        .settings
                        .projects
                        .iter()
                        .filter(|p| {
                            storage::matches_search(
                                &format!("project {}", p.name()).to_lowercase(),
                                &query,
                            )
                        })
                        .count() + groups.len();
                self.option_index = self
                    .option_index
                    .saturating_add_signed(delta)
                    .min(count.saturating_sub(1));
                let mut index = 0;
                egui::ScrollArea::vertical()
                    .min_scrolled_height((ctx.viewport_rect().height()-150.).clamp(40.,310.))
                    .max_height((ctx.viewport_rect().height()-150.).clamp(40.,310.))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                            let mut has_results = false;
                            for (action, label) in OPTIONS {
                                if !storage::matches_search(&label.to_lowercase(), &query)
                                    || !self.option_enabled(action)
                                {
                                    continue;
                                }
                                let response =
                                    ui.selectable_label(index == self.option_index, label);
                                if response.gained_focus()
                                    || (delta != 0 && index == self.option_index)
                                {
                                    response.scroll_to_me(None);
                                }
                                if response.clicked() || (enter && index == self.option_index) {
                                    chosen = Some(SearchResult::Option(action));
                                }
                                index += 1;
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
                                    .selectable_label(
                                        index == self.option_index,
                                        format!("Project · {name}"),
                                    )
                                    .on_hover_text(project.root.display().to_string());
                                if response.gained_focus()
                                    || (delta != 0 && index == self.option_index)
                                {
                                    response.scroll_to_me(None);
                                }
                                if response.clicked() || (enter && index == self.option_index) {
                                    chosen = Some(SearchResult::Project(project.clone()));
                                }
                                index += 1;
                                has_results = true;
                            }
                            for (group, label) in &groups {
                                let response = ui.selectable_label(index == self.option_index, label);
                                if response.gained_focus() || (delta != 0 && index == self.option_index) {
                                    response.scroll_to_me(None);
                                }
                                if response.clicked() || (enter && index == self.option_index) {
                                    chosen = Some(group.clone());
                                }
                                index += 1;
                                has_results = true;
                            }
                            if !has_results {
                                ui.colored_label(theme.muted, "No matching options or projects.");
                            }
                        });
                    });
                close.clicked()
            });
        if modal.inner || modal.should_close() {
            return;
        }
        match chosen {
            Some(SearchResult::Project(project)) => self.select_project(project, ctx),
            Some(SearchResult::Option(action)) => self.run_option(action, ctx),
            Some(SearchResult::Group(index)) => {
                self.list = false;
                self.center_on = None;
                self.fit_target = Some(super::CanvasFit::Group(index));
            }
            None => self.option_search = Some(query),
        }
    }

    fn option_enabled(&self, action: OptionAction) -> bool {
        match action {
            OptionAction::Rename => self.active.as_ref().is_some_and(|a| a.selection.len()==1 && a.selected().is_some_and(|c| c.present)),
            OptionAction::Details => self.active.as_ref().is_some_and(|a| a.selection.len()==1),
            OptionAction::Group => self.active.as_ref().is_some_and(|a| !a.selection.is_empty()),
            OptionAction::RemoveGroup => self.active.as_ref().is_some_and(|a| a.layout.folders.iter().any(|g| !g.members.is_disjoint(&a.selection))),
            OptionAction::TidyCanvas => self.active.as_ref().is_some_and(|a| !a.layout.cards.is_empty()),
            OptionAction::Import
            | OptionAction::Rearrange
            | OptionAction::Refresh
            | OptionAction::FindFiles
            | OptionAction::Files
            | OptionAction::ResetView => self.active.is_some(),
            OptionAction::Restore => self
                .active
                .as_ref()
                .is_some_and(|active| active.layout.visibility.has_hidden_items()),
            OptionAction::LocateFolder => self.active.as_ref().is_some_and(|active| !active.project.root.is_dir()),
            OptionAction::Undo => self.history_available(false),
            OptionAction::Redo => self.history_available(true),
            OptionAction::ZoomSelection => self.active.as_ref().is_some_and(|active| !active.selection.is_empty()),
            _ => true,
        }
    }

    fn run_option(&mut self, action: OptionAction, ctx: &egui::Context) {
        match action {
            OptionAction::Rename => self.ai_rename(self.active.as_ref().unwrap().selected.unwrap(), ctx),
            OptionAction::Details => self.show_details(self.active.as_ref().unwrap().selected.unwrap(), ctx),
            OptionAction::Group => self.active.as_mut().unwrap().group_selection(ctx, None),
            OptionAction::RemoveGroup | OptionAction::MoveGroup(_) => {
                let target = if let OptionAction::MoveGroup(index) = action { Some(index) } else { None };
                let active = self.active.as_mut().unwrap();
                active.transfer_cards(&active.selection.clone(), target, ctx);
            }
            OptionAction::NewProject => self.begin_new_project(),
            OptionAction::OpenFolder => {
                self.open_project_folder(ctx);
            }
            OptionAction::Import => self.pick_files_to_import(),
            OptionAction::ImportHistory => self.show_import_history(),
            OptionAction::LocateFolder => self.locate_project_folder(),
            OptionAction::Undo => self.apply_history(false, ctx),
            OptionAction::Redo => self.apply_history(true, ctx),
            OptionAction::ZoomSelection => {
                self.list = false;
                self.center_on = None;
                self.fit_target = Some(super::CanvasFit::Selection);
            }
            OptionAction::TidyCanvas => self.tidy_canvas(ctx),
            OptionAction::Rearrange => self.review_organization(false),
            OptionAction::Refresh => self.refresh_project(ctx),
            OptionAction::FindFiles => {
                self.search = true;
                self.focus_search = true;
            }
            OptionAction::Sidebar => self.sidebar = !self.sidebar,
            OptionAction::Canvas => self.list = false,
            OptionAction::Files => self.list = true,
            OptionAction::ResetView => self.reset_canvas(ctx),
            OptionAction::Restore => self.hidden_items_open = true,
            OptionAction::Preferences => self.open_preferences(ctx),
        }
    }
}

#[test]
fn palette_arrows_and_enter_run_the_highlighted_command() {
    use eframe::App;
    use egui::{Key, Modifiers};
    let tmp = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut grid = Grid::open(tmp.path().join("data"), &ctx, std::time::Instant::now()).unwrap();
    grid.add_project(tmp.path().to_owned(), false, &ctx);
    let mut frame = eframe::Frame::_new_kittest();
    let mut send = |grid: &mut Grid, events: Vec<egui::Event>| {
        let _ = ctx.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| grid.update(ctx, &mut frame),
        );
    };
    let key = |key, modifiers| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    send(
        &mut grid,
        vec![key(Key::P, Modifiers::CTRL | Modifiers::SHIFT)],
    );
    send(&mut grid, vec![]);
    send(&mut grid, vec![egui::Event::Text("show".into())]);
    assert_eq!(grid.option_search.as_deref(), Some("show"));
    // The second match is Show project files.
    send(&mut grid, vec![key(Key::ArrowDown, Modifiers::NONE)]);
    send(&mut grid, vec![key(Key::Enter, Modifiers::NONE)]);
    assert!(grid.option_search.is_none());
    assert!(grid.list);
}
#[test]
fn palette_size_survives_search_and_resize() {
    let tmp = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let mut grid = Grid::open(tmp.path().join("data"), &ctx, std::time::Instant::now()).unwrap();
    for (w, h) in [(1200., 800.), (750., 460.), (420., 330.)] {
        let mut baseline = None;
        for query in ["", "new project", "no-such-command", ""] {
            grid.option_search = Some(query.into());
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, h));
            for _ in 0..3 {
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ctx| grid.option_search_dialog(ctx),
                );
            }
            let size = ctx.memory(|m| m.area_rect(egui::Id::new("option-search")).unwrap().size());
            assert!(size.x <= w && size.y <= h, "{size:?}");
            assert_eq!(*baseline.get_or_insert(size), size);
        }
    }
}
