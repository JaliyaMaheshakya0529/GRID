use crate::{Grid, design, egui, theme::Mode};

pub(super) struct Preferences {
    accent_draft: [u8; 3],
    filter: String,
    original_focus: Option<egui::Id>,
    initial: bool,
    shortcuts: bool,
}

#[test]
fn preferences_uses_more_room_and_fits_when_the_viewport_shrinks() -> std::io::Result<()> {
    let temp = tempfile::tempdir()?;
    let ctx = egui::Context::default();
    let mut grid = Grid::open(temp.path().to_owned(), &ctx, std::time::Instant::now())?;
    ctx.style_mut(|style| style.animation_time = 0.0);
    grid.open_preferences(&ctx);
    let fill = grid.theme.panel;
    let mut panel = |size| {
        let mut draw = || {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                },
                |ctx| grid.preferences_dialog(ctx),
            )
        };
        for _ in 0..4 {
            draw();
        }
        let output = draw();
        output
            .shapes
            .into_iter()
            .flat_map(|shape| match shape.shape {
                egui::Shape::Vec(shapes) => shapes,
                shape => vec![shape],
            })
            .find_map(|shape| match shape {
                egui::Shape::Rect(rect) if rect.fill == fill && rect.rect.width() > 300. => {
                    Some(rect.rect)
                }
                _ => None,
            })
            .expect("Preferences panel")
    };

    let desktop = panel(egui::vec2(1536., 816.));
    assert!(desktop.width() >= 780. && desktop.height() >= 590.);

    let small = egui::vec2(560., 350.);
    let compact = panel(small);
    assert!(egui::Rect::from_min_size(egui::Pos2::ZERO, small).contains_rect(compact));
    assert!(compact.height() >= 300.);
    Ok(())
}

const SHORTCUTS: &[(&str, &[(&str, &str)])] = &[
    (
        "Navigation",
        &[
            ("Next / previous control", "Tab / Shift+Tab"),
            ("Activate a control", "Enter / Space"),
            ("Dismiss or cancel", "Esc"),
            ("Focus the menu bar", "F10"),
            ("Preferences", "Ctrl+,"),
            ("Search commands and projects", "Ctrl+Shift+P"),
            ("Find a file", "Ctrl+K"),
            ("Choose the first search result", "Enter"),
            ("Resize the sidebar", "Ctrl+Alt+Left / Right"),
            ("Scroll shortcuts", "Page Up / Page Down"),
            (
                "Enlarge / shrink the interface",
                "Ctrl++ or Ctrl+= / Ctrl+-",
            ),
            ("Reset interface size", "Ctrl+0"),
            ("Close Grid", "Alt+F4"),
        ],
    ),
    (
        "Files and folders",
        &[
            ("Open the focused file or folder", "Enter"),
            ("Preview a file", "Space"),
            ("Details", "Alt+Enter"),
            ("Rename", "F2"),
            ("Join or leave a canvas group", "Left-drag across its frame"),
            ("Item actions", "Shift+F10"),
            ("Toggle file selection", "Ctrl+Enter"),
            ("Select all matching files", "Ctrl+A"),
            ("Clear selection", "Esc"),
            ("Copy selected files", "Ctrl+C / Ctrl+Insert"),
            ("Cut selected files", "Ctrl+X"),
            ("Group selected cards", "Ctrl+G"),
            ("Import copied files", "Ctrl+V / Shift+Insert"),
            ("Review deletion", "Delete"),
        ],
    ),
    (
        "Canvas",
        &[
            ("Focus the canvas", "F6"),
            ("Select a nearby card", "Arrow keys"),
            ("Previous / next card", "Page Up / Page Down"),
            ("First / last card", "Home / End"),
            ("Navigate without changing selection", "Ctrl+navigation key"),
            ("Move card or selection by 10", "Shift+arrow"),
            ("Move by 1", "Ctrl+Shift+arrow"),
            (
                "Box select on empty canvas",
                "Left-drag / Ctrl+Shift+left-drag to add",
            ),
            (
                "Pan the canvas",
                "Two-finger scroll / Middle-drag / Alt+arrow",
            ),
            ("Zoom in / out", "Pinch / Ctrl+scroll / + or = / −"),
            ("Connect files", "Shift+right-drag"),
            ("Cut crossed connections", "Ctrl+right-drag"),
            ("Undo / redo canvas edits", "Ctrl+Z / Ctrl+Y / Ctrl+Shift+Z"),
            ("Fit all cards", "0"),
            (
                "Connect selected to focused card",
                "Ctrl+arrow, then Ctrl+L",
            ),
            ("Edit or remove connections", "Alt+Enter, then Tab"),
        ],
    ),
    (
        "Text editing",
        &[
            ("Save edits in Quick Preview", "Ctrl+S"),
            ("Select all text", "Ctrl+A"),
            ("Copy / cut / paste", "Ctrl+C / Ctrl+X / Ctrl+V"),
            (
                "Copy / cut / paste (alternate)",
                "Ctrl+Insert / Shift+Delete / Shift+Insert",
            ),
            ("Undo / redo", "Ctrl+Z / Ctrl+Y / Ctrl+Shift+Z"),
            ("Move by word", "Ctrl+Left / Right"),
            ("Start / end of line", "Home / End"),
            ("Start / end of text", "Ctrl+Home / End"),
            ("Extend selection", "Shift+navigation key"),
            ("Delete a word", "Ctrl+Backspace / Delete"),
            ("Delete previous character / word", "Ctrl+H / Ctrl+W"),
            ("Delete to start of paragraph", "Ctrl+U"),
        ],
    ),
];

impl Grid {
    pub(super) fn open_preferences(&mut self, ctx: &egui::Context) {
        self.preferences = Some(Preferences {
            accent_draft: self.settings.accent,
            filter: String::new(),
            original_focus: ctx.memory(|m| m.focused()),
            initial: true,
            shortcuts: false,
        });
    }

    pub(super) fn preferences_dialog(&mut self, ctx: &egui::Context) {
        let Some(state) = &mut self.preferences else {
            return;
        };
        let theme = self.theme;
        let mut mode = theme.mode;
        let mut accent = self.settings.accent;
        let mut group_imports = !self.settings.disable_import_groups;
        let mut review_names = self.settings.review_ai_names;
        let mut rename_imports = self.settings.auto_rename_imports;
        let viewport = ctx.content_rect().size();
        let frame = design::dialog_frame(theme);
        let content_size = (viewport - egui::vec2(40., 40.) - frame.total_margin().sum())
            .min(egui::vec2(752., 558.));
        let id = egui::Id::new("preferences");
        let dialog = egui::Modal::new(id)
            .area(
                egui::Modal::default_area(id)
                    .default_size(content_size + frame.total_margin().sum()),
            )
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width(content_size.x.max(180.));
                let top = ui.next_widget_position().y;
                let close =
                    design::dialog_header(ui, theme, "Preferences", "Close preferences", true);
                let initial = state.initial;
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(&mut state.shortcuts, false, "General");
                    ui.selectable_value(&mut state.shortcuts, true, "Keyboard shortcuts");

                });
                ui.separator();
                if !state.shortcuts {
                    let height = (content_size.y - (ui.next_widget_position().y - top)).max(36.);
                    egui::ScrollArea::vertical()
                        .id_salt("import-options")
                        .max_height(height)
                        .min_scrolled_height(height)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.label(design::heading(theme, "Appearance", 16.));
                            let scale_id = ui.id().with("interface-size");
                            let mut percent = ctx.data(|d| d.get_temp::<f32>(scale_id))
                                .unwrap_or(ctx.zoom_factor() * 100.);
                            ui.label("Interface size");
                            ui.horizontal_wrapped(|ui| {
                                let slider = ui.add(egui::Slider::new(&mut percent, 75.0..=150.0)
                                    .suffix("%").step_by(5.).clamping(egui::SliderClamping::Edits));
                                if slider.dragged() {
                                    ctx.data_mut(|d| d.insert_temp(scale_id, percent));
                                } else if slider.drag_stopped() || slider.changed() {
                                    ctx.data_mut(|d| d.remove::<f32>(scale_id));
                                    ctx.set_zoom_factor(percent / 100.);
                                }
                                if ui.button("Reset").clicked() {
                                    ctx.data_mut(|d| d.remove::<f32>(scale_id));
                                    ctx.set_zoom_factor(1.);
                                }
                            });
                            ui.horizontal(|ui| {
                                let dark = ui.selectable_value(&mut mode, Mode::Dark, "Dark");
                                let light = ui.selectable_value(&mut mode, Mode::Light, "Light");
                                if state.initial && ui.is_visible() {
                                    state.initial = false;
                                    (if mode == Mode::Dark {dark} else {light}).request_focus();
                                }
                            });
                            ui.add_space(10.);
                            ui.separator();
                            ui.horizontal_wrapped(|ui| {
                                ui.label("Accent color");
                                ui.color_edit_button_srgb(&mut state.accent_draft).on_hover_text("Choose an accent color");
                                if ui.add_enabled(state.accent_draft != accent, design::secondary("Apply color")).clicked() {
                                    accent = state.accent_draft;
                                }
                                if ui.button("Reset to black").clicked() {
                                    accent = [0; 3];
                                    state.accent_draft = accent;
                                }
                            });
                            ui.add_space(8.);
                            ui.separator();
                            ui.label(design::heading(theme, "File naming", 16.));
                            let model = ctx.data_mut(|d| d.get_temp_mut_or_insert_with(egui::Id::new("local-model-description"), || self.ai_runtime.client().model_label()).clone());
                            ui.label(model);
                            ui.colored_label(theme.muted, "Runs on this device when you request a name.");
                            ui.checkbox(&mut review_names, "Review AI names before applying");
                            ui.colored_label(theme.muted, "When off, Rename with AI renames the file as soon as generation finishes.");
                            ui.add_space(10.);
                            ui.separator();
                            ui.label(design::heading(theme, "New imports", 16.));
                            ui.checkbox(&mut rename_imports, "Rename with local AI");
                            ui.colored_label(theme.muted, "Use file contents to name incoming files.");
                            ui.add_space(8.);
                            ui.checkbox(&mut group_imports, "Group cards by file type");
                            ui.colored_label(theme.muted, "Groups affect the canvas only. Use Rearrange files on disk to sort files into folders.");

                        });
                    return close.clicked();
                }
                let filter =
                    design::text_field(ui, theme, &mut state.filter, "Filter by action or key");
                ui.add_space(4.);
                let height = (content_size.y - (ui.next_widget_position().y - top)).max(36.);
                let page = ctx.input_mut(|i| {
                    if crate::keyboard::repeating(i, egui::Modifiers::NONE, egui::Key::PageDown) {
                        -height
                    } else if crate::keyboard::repeating(
                        i,
                        egui::Modifiers::NONE,
                        egui::Key::PageUp,
                    ) {
                        height
                    } else {
                        0.
                    }
                });
                let query = state.filter.trim().to_lowercase();
                let mut scroll = egui::ScrollArea::vertical()
                    .max_height(height)
                    .min_scrolled_height(height)
                    .auto_shrink([false, false]);
                if filter.changed() || initial {
                    scroll = scroll.vertical_scroll_offset(0.);
                }
                ui.spacing_mut().scroll.floating = false;
                scroll.show(ui, |ui| {
                    if page != 0. {
                        ui.scroll_with_delta(egui::vec2(0., page));
                    }
                    let mut found = false;
                    for &(group, rows) in SHORTCUTS {
                        let mut first = true;
                        for &(action, keys) in rows {
                            if !query.is_empty()
                                && !format!("{group} {action} {keys}")
                                    .to_lowercase()
                                    .contains(&query)
                            {
                                continue;
                            }
                            if first {
                                if found {
                                    ui.separator();
                                }
                                ui.strong(group);
                                first = false;
                                found = true;
                            }
                            ui.columns(2, |cols| {
                                cols[0].add(egui::Label::new(action).wrap());
                                cols[1].add(
                                    egui::Label::new(
                                        egui::RichText::new(keys).monospace().color(theme.focus),
                                    )
                                    .wrap(),
                                );
                            });
                        }
                    }
                    if !found {
                        ui.label("No matching shortcuts");
                    }
                });
                close.clicked()
            });
        if dialog.inner || dialog.should_close() {
            if let Some(origin) = state.original_focus {
                ctx.memory_mut(|m| m.request_focus(origin));
            }
            self.preferences = None;
        }
        if mode != theme.mode || accent != self.settings.accent {
            self.settings.accent = accent;
            self.set_appearance(mode, ctx);
        }
        if review_names != self.settings.review_ai_names
            || group_imports == self.settings.disable_import_groups
            || rename_imports != self.settings.auto_rename_imports
        {
            self.settings.review_ai_names = review_names;
            self.settings.disable_import_groups = !group_imports;
            self.settings.auto_rename_imports = rename_imports;
            self.save_settings();
        }
    }
}
