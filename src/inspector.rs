use super::{
    Active, Card, Grid, Path, Theme, design, egui, open_file, pos2, vec2,
};
use crate::motion::Motion;
use std::collections::HashSet;

pub const GUTTER: f32 = 6.;
const PADDING: f32 = 14.;

pub fn width(content: egui::Rect) -> f32 {
    (content.width() * 0.42).clamp(216., 300.)
        .min((content.width() - 2. * GUTTER).max(36.))
}

pub(super) fn input_bounds(
    ctx: &egui::Context,
    content: egui::Rect,
    selected: bool,
) -> Option<egui::Rect> {
    let id = egui::Id::new("file-inspector").with("motion");
    let position = ctx
        .data(|data| data.get_temp::<Motion>(id))
        .map_or(0.0, |motion| motion.position);
    (selected || position > 0.).then(|| panel_rect(content, position))
}

impl Grid {
    pub(super) fn details(&mut self, ctx: &egui::Context, content: egui::Rect) {
        if let Some(active) = &mut self.active
            && active.inspector.last_selection != active.selection
        {
            active.inspector.last_selection.clone_from(&active.selection);
            active.inspector.open();
        }
        let selected = self.active.as_ref().is_some_and(|a| a.selected().is_some() || a.inspected_group_index().is_some());
        let theme = self.theme;
        let id = egui::Id::new("file-inspector");
        let now = ctx.input(|i| i.time);
        let expanded = selected && self.active.as_ref().is_some_and(|a| !a.inspector.hidden);
        let animate = ctx.style().animation_time > 0.;
        let target = if expanded { 1. } else { 0. };
        let t = ctx.data_mut(|d| {
            let motion = d.get_temp_mut_or_default::<Motion>(id.with("motion"));
            motion.step(now, target, animate)
        });
        if t != target {
            ctx.request_repaint();
        }
        if !expanded && t == 0. {
            return;
        }
        let panel = panel_rect(content, t);
        let full = panel_rect(content, 1.);
        egui::Area::new(id)
            .order(egui::Order::Foreground)
            .fixed_pos(panel.min)
            .constrain(false)
            .fade_in(false)
            .show(ctx, |ui| {
                let (shell, hit) = ui.allocate_exact_size(
                    panel.size(),
                    if expanded {
                        egui::Sense::hover()
                    } else {
                        egui::Sense::click()
                    },
                );
                let hot = design::ease(ctx, id.with("hot"), !expanded && hit.hovered());
                let radius = egui::lerp(18.0..=theme.window_radius, t);
                let frame = design::floating_frame(theme);
                ui.painter().add(frame.shadow.as_shape(shell, radius));
                ui.painter().rect(
                    shell,
                    radius,
                    theme.panel.lerp_to_gamma(theme.card_hover, hot),
                    frame.stroke,
                    egui::StrokeKind::Inside,
                );
                if !expanded && selected && hit.on_hover_text("Show file details").clicked() {
                    self.active.as_mut().unwrap().inspector.open();
                    ctx.request_repaint();
                }
                if t < 0.32 {
                    design::chrome_icon(
                        ui.painter(),
                        panel_rect(content, 0.),
                        design::Icon::File,
                        theme.text.gamma_multiply(1. - smooth(t / 0.32)),
                    );
                }
                if selected && t > 0.48 {
                    // Lay out at final width while the shell grows, avoiding text reflow.
                    let inner = full.shrink(PADDING);
                    let mut body = ui.new_child(
                        egui::UiBuilder::new()
                            .id_salt("body")
                            .max_rect(inner)
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    body.set_clip_rect(inner.intersect(shell.shrink(5.)));
                    body.multiply_opacity(smooth((t - 0.48) / 0.42));
                    if !expanded {
                        body.style_mut().visuals.disabled_alpha = 1.;
                        body.disable();
                    }
                    egui::ScrollArea::vertical()
                        .id_salt(("details", self.active.as_ref().unwrap().selected))
                        .max_height(full.shrink(PADDING).height().max(1.))
                        .auto_shrink([false, true])
                        .show(&mut body, |ui| {
                            ui.spacing_mut().item_spacing = vec2(8., 8.);
                            ui.spacing_mut().interact_size.y = 34.;
                            if let Some(index) = self.active.as_ref().and_then(Active::inspected_group_index) {
                                let active = self.active.as_mut().unwrap();
                                ui.horizontal(|ui| {
                                    ui.label(design::heading(theme, "Virtual group", 16.));
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if design::chrome_button(ui, theme, design::Icon::Close, "Close group details", false, true).clicked() {
                                            active.inspector.minimize();
                                        }
                                    });
                                });
                                group_name_row(ui, theme, active, index);
                                ui.label(format!("{} files", active.layout.folders[index].members.len()));
                            } else {
                                self.file_details(ui, theme);
                            }
                        });

                }
            });
    }
    fn file_details(&mut self, ui: &mut egui::Ui, theme: Theme) {
        let Some(active) = &mut self.active else {
            return;
        };
        if active.selection.len() > 1 {
            ui.horizontal(|ui| {
                ui.label(design::heading(theme, &format!("{} files selected", active.selection.len()), 16.));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if design::chrome_button(ui, theme, design::Icon::Close, "Close details", false, true).clicked() {
                        active.inspector.minimize();
                    }
                });
            });
            if ui.add(design::secondary("Rename selected files…")).clicked() {
                self.begin_batch_rename(ui.ctx());
            }
            self.selection_actions(ui, theme);
            return;
        }
        let Some(card) = active.selected() else {
            return;
        };
        let id = card.id;
        let relative = card.path.clone();
        let path = active.project.root.join(&relative);
        let present = card.present;
        let close = ui
            .horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let close = design::chrome_button(
                        ui,
                        theme,
                        design::Icon::Close,
                        "Collapse file details",
                        false,
                        true,
                    );
                    ui.add_sized(
                        [ui.available_width(), 34.],
                        egui::Label::new(design::heading(theme, &card.name(), 16.))
                            .truncate()
                            .halign(egui::Align::Min),
                    );
                    close
                })
                .inner
            })
            .inner;
        let key = egui::Id::new("focus-details");
        if ui.is_enabled() && ui.ctx().data(|d| d.get_temp::<u64>(key)) == Some(id) {
            ui.ctx().data_mut(|d| d.remove::<u64>(key));
            close.request_focus();
            self.focused_file = None;
            close.scroll_to_me(None);
        }
        if close.clicked() {
            active.inspector.minimize();
            ui.ctx().request_repaint();
        }
        if relative
            .parent()
            .is_some_and(|parent| !parent.as_os_str().is_empty())
        {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(relative.parent().unwrap().display().to_string())
                        .size(11.0)
                        .color(theme.muted),
                )
                .truncate().show_tooltip_when_elided(false),
            )
            .on_hover_text(relative.display().to_string());
        }
        ui.add_space(2.);
        self.rename_editor(ui, id);
        let editing = self.editing_name(id);
        let mut rename = false;
        if present && !editing
            && let Some(texture) = self.thumbnails.visible(path.clone(), super::ThumbnailSize::Compact)
        {
            let height = (ui.available_width() * 0.46).clamp(70., 118.);
            let (rect, preview) = ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::click());
            ui.painter().rect_filled(rect, 8, theme.card);
            super::preview::paint(ui.painter(), rect.shrink(6.), &texture, 1., 0.);
            if preview.on_hover_text("Preview file (Space)").clicked() {
                self.quick_preview = Some(id);
            }
        }
        let active = self.active.as_mut().unwrap();
        ui.horizontal_wrapped(|ui| {
            if present {
                if ui.add(design::primary(theme, "Open file")).clicked() {
                    if let Err(error) = open_file(&path) {
                        self.status = error;
                    }
                }
                if !editing && ui.add(design::secondary("Rename")).on_hover_text("Rename (F2)").clicked() {
                    rename = true;
                }
                if design::chrome_button(
                    ui,
                    theme,
                    design::Icon::Folder,
                    "Show in Explorer",
                    false,
                    true,
                )
                .clicked()
                {
                    if let Err(error) = reveal_file(&path) {
                        self.status = error.to_string();
                    }
                }
            } else if ui.button("Locate file").clicked() {
                if let Some(new) = rfd::FileDialog::new()
                    .set_directory(&active.project.root)
                    .pick_file()
                {
                    if let Err(error) = active.relink(id, &new, ui.ctx()) {
                        self.status = error.into();
                    }
                }
            }
            if self.list && ui.button("Show on canvas").clicked() {
                self.center_on = Some(id);
                self.list = false;
            }
        });
        if rename {
            self.begin_batch_rename(ui.ctx());
        }
        self.selection_actions(ui, theme);
        ui.add_space(2.);
        ui.separator();
        let active = self.active.as_mut().unwrap();
        ui.label(design::heading(theme, "Connections", 15.0));
        let (changed, focus) = connection_rows(
            ui,
            theme,
            active,
            id,
            &mut self.thumbnails,
            &mut self.hovered_file,
        );
        if changed {
            active.mark_edited(ui.ctx());
        }
        if let Some(other) = focus {
            active.select(other, false);
            self.center_on = Some(other);
            self.list = false;
        }
    }

    fn selection_actions(&mut self, ui: &mut egui::Ui, theme: Theme) {
        use super::workspace::Action;
        let Some(active) = &mut self.active else { return };
        let Some(card_id) = active.selected().map(|c| c.id) else { return };
        let membership = active.layout.folders.iter().position(|g| active.selection.is_subset(&g.members));
        let mut action = None;
        ui.separator();
        ui.label(design::heading(theme, "Groups", 15.));
        if let Some(index) = membership { group_name_row(ui, theme, active, index); }
        let ids = &active.selection;
        let groups = &active.layout.folders;
        let count = groups
            .iter()
            .filter(|g| (g.anchor.is_some() || !g.members.is_empty()) && !ids.is_subset(&g.members))
            .count();
        if count > 0 {
            let icon = ui.id().with("group-picker-chevron");
            let button = design::secondary("Move to group…")
                .truncate()
                .min_size(vec2(ui.available_width(), 34.))
                .right_text(egui::Atom::custom(icon, vec2(14., 14.)))
                .atom_ui(ui);
            let trigger = &button.response;
            let frame = egui::Frame::popup(ui.style());
            let margins = frame.total_margin().sum();
            let content_width = (trigger.rect.width() - margins.x).max(0.);
            let viewport = ui.ctx().viewport_rect();
            let rows_height = count as f32 * 30. + count.saturating_sub(1) as f32 * 4.;
            let height = rows_height.min((viewport.height() - 52. - margins.y).max(30.));
            let y = trigger.rect.bottom().min(viewport.bottom() - height - margins.y - 8.);
            let anchor = egui::Rect::from_min_size(
                pos2(trigger.rect.left(), y),
                vec2(trigger.rect.width(), 0.),
            );
            let popup = egui::Popup::menu(trigger)
                .id(ui.id().with("group-picker"))
                .anchor(anchor)
                .frame(frame)
                .width(trigger.rect.width())
                .show(|ui| {
                    ui.set_width(content_width);
                    ui.spacing_mut().item_spacing.y = 4.;
                    egui::ScrollArea::vertical()
                        .max_height(height)
                        .min_scrolled_height(height)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            action = super::workspace::group_destinations(ui, active, ids);
                        });
                });
            if let Some(rect) = button.rect(icon) {
                let center = rect.center();
                let direction = if popup.is_some() { -1. } else { 1. };
                ui.painter().add(egui::Shape::line(
                    vec![
                        center + vec2(-4., -2. * direction),
                        center + vec2(0., 2. * direction),
                        center + vec2(4., -2. * direction),
                    ],
                    egui::Stroke::new(1.5_f32, ui.style().interact(trigger).fg_stroke.color),
                ));
            }
        }
        let removable = groups.iter().any(|group| !ids.is_disjoint(&group.members));
        let width = ui.available_width();
        let font = egui::TextStyle::Button.resolve(ui.style());
        let measure = |label: &str| {
            ui.painter().layout_no_wrap(label.to_owned(), font.clone(), theme.text).size().x
                + 2. * ui.spacing().button_padding.x
        };
        let create = measure("Create group");
        let remove = measure("Remove from group");
        let spare = width - create - remove - ui.spacing().item_spacing.x;
        let stacked = removable && spare < 2.;
        let (create_width, remove_width) = if removable && !stacked {
            (create + spare / 2., remove + spare / 2.)
        } else {
            (width, width)
        };
        let mut buttons = |ui: &mut egui::Ui| {
            if ui.add_sized([create_width, 34.], design::secondary("Create group")).clicked() {
                action = Some(Action::Group(card_id));
            }
            if removable
                && ui.add_sized([remove_width, 34.], design::secondary("Remove from group")).clicked()
            {
                action = Some(Action::Transfer(ids.clone(), None));
            }
        };
        if stacked { ui.vertical(&mut buttons); } else { ui.horizontal(&mut buttons); }
        if let Some(action) = action {
            self.workspace_action(action, ui.ctx());
        }
    }

    pub(super) fn notifications(&mut self, ctx: &egui::Context, content: egui::Rect) {
        let timer = egui::Id::new("notification-display-time");
        if self.status.is_empty() || (!self.imports.is_empty() && self.status.starts_with("Importing")) {
            ctx.data_mut(|data| data.remove::<(String, f64)>(timer));
            return;
        }
        let theme = self.theme;
        let retry = self.rename_notice.as_ref().and_then(|(project, id, message)| {
            (message == &self.status && self.active.as_ref().is_some_and(|a|
                &a.project.id == project && a.by_id.contains_key(id))).then_some(*id)
        });
        let width = (content.width() - GUTTER * 2.).clamp(100., 360.);
        let brief = self.status.starts_with("Renamed to ")
            || (self.status.starts_with("Added ") && !self.status.contains("  •  "));
        let now = ctx.input(|i| i.time);
        let bottom = ctx.memory(|m| m.area_rect(egui::Id::new("recycle-progress"))).filter(|_| self.deletion.is_some()).map_or(content.bottom()-68., |r| r.top()-8.);
        let history = timer.with("recent");
        let recent = ctx.data_mut(|d| {
            let entries = d.get_temp_mut_or_default::<Vec<(String,f64)>>(history);
            entries.retain(|(msg,t)| now-*t < 5. && msg != &self.status);
            entries.push((self.status.clone(),now));
            if entries.len()>4 { entries.remove(0); }
            entries.clone()
        });
        let card = egui::Area::new(egui::Id::new("workspace-notification"))
            .order(egui::Order::Debug)
            .pivot(egui::Align2::RIGHT_BOTTOM)
            .fixed_pos(pos2(content.right() - GUTTER, bottom))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 8.;
                if recent.len()>1 {
                    ctx.request_repaint_after(std::time::Duration::from_millis(250));
                    egui::ScrollArea::vertical().id_salt("recent").stick_to_bottom(true)
                        .max_height((content.height()*0.5-90.).max(40.)).show(ui, |ui| {
                            for (message,_) in &recent[..recent.len()-1] {
                                design::floating_frame(theme).show(ui, |ui| {
                                    ui.set_width(width-26.);
                                    ui.add(egui::Label::new(message).wrap());
                                });
                            }
                        });
                }
                design::floating_frame(theme).show(ui, |ui| {
                    ui.set_width(width - 26.);
                    ui.horizontal_top(|ui| {
                        let dismiss = design::chrome_button(ui, theme, design::Icon::Close, "Dismiss message", false, true);
                        egui::ScrollArea::vertical().max_height((content.height() * 0.35).max(48.)).show(ui, |ui| {
                            ui.add(egui::Label::new(&self.status).wrap());
                        });
                        if dismiss.clicked() {
                            ctx.data_mut(|d| d.remove::<Vec<(String,f64)>>(history));
                            self.status.clear();
                        }
                    });
                    if let Some(id) = retry {
                        ui.horizontal(|ui| {
                            if ui.button("Try again").clicked() {
                                self.status.clear();
                                self.retry_rename(id, ctx);
                            }
                            if ui.button("Edit name").clicked() {
                                self.status.clear();
                                self.ai_rename(id, ctx);
                            }
                        });
                    }
                });
            });
        if brief {
            let now = ctx.input(|i| i.time);
            let hovered = card.response.contains_pointer() ||
                ctx.memory(|m| m.focused()).and_then(|id| ctx.read_response(id))
                    .is_some_and(|r| card.response.rect.contains_rect(r.rect));
            let elapsed = ctx.data_mut(|data| {
                let stamp = data.get_temp_mut_or_default::<(String, f64)>(timer);
                if stamp.0 != self.status || hovered {
                    stamp.0.clone_from(&self.status);
                    stamp.1 = now;
                }
                now - stamp.1
            });
            if elapsed >= 6. {
                self.status.clear();
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(6. - elapsed));
            }
        } else {
            ctx.data_mut(|data| data.remove::<(String, f64)>(timer));
        }
    }
}

fn group_name_row(ui: &mut egui::Ui, theme: Theme, active: &mut Active, index: usize) {
    let current = active.layout.folders[index].name.clone();
    let id = ui
        .id()
        .with(("group-name", &active.project.id, index, &current));
    let draft = ui.data(|d| d.get_temp::<String>(id));
    if let Some(mut name) = draft {
        ui.label("Group name");
        let cancel = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let field = design::text_field(ui, theme, &mut name, "Group name");
        if ui
            .data_mut(|d| d.remove_temp::<bool>(id.with("focus")))
            .is_some()
        {
            field.request_focus();
            let mut state = egui::TextEdit::load_state(ui.ctx(), field.id).unwrap_or_default();
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(name.chars().count()),
                )));
            state.store(ui.ctx(), field.id);
        }
        let error = active.group_name_error(index, &name);
        if let Some(message) = error {
            ui.colored_label(theme.danger, message);
        }
        let (save, cancel) = ui
            .horizontal(|ui| {
                (
                    ui.add_enabled(error.is_none(), design::primary(theme, "Save"))
                        .clicked()
                        || error.is_none()
                            && field.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter)),
                    cancel || ui.add(design::secondary("Cancel")).clicked(),
                )
            })
            .inner;
        if save || cancel {
            ui.data_mut(|d| d.remove::<String>(id));
            if save && !cancel {
                active.set_group_name(index, &name, ui.ctx());
            }
        } else {
            ui.data_mut(|d| d.insert_temp(id, name));
        }
    } else {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let rename = ui
                    .add(design::secondary("Rename"))
                    .on_hover_text("Rename group");
                let title = ui.add_sized(
                    [ui.available_width(), 32.],
                    egui::Label::new(&current)
                        .truncate()
                        .halign(egui::Align::Min)
                        .sense(egui::Sense::click()),
                );
                if rename.clicked() || title.double_clicked() {
                    ui.data_mut(|d| {
                        d.insert_temp(id, current);
                        d.insert_temp(id.with("focus"), true);
                    });
                }
            });
        });
    }
}

fn reveal_file(path: &std::path::Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems},
        core::PCWSTR,
    };
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    unsafe {
        let item = ILCreateFromPathW(PCWSTR(wide.as_ptr()));
        if item.is_null() {
            return Err(format!("Could not locate {} in Explorer", path.display()));
        }
        let result = SHOpenFolderAndSelectItems(item, None, 0);
        ILFree(Some(item));
        result.map_err(|error| error.to_string())
    }
}

fn connection_rows(
    ui: &mut egui::Ui,
    theme: Theme,
    active: &mut Active,
    id: u64,
    thumbnails: &mut super::Thumbnails,
    hovered_file: &mut Option<u64>,
) -> (bool, Option<u64>) {
    let mut found = false;
    let mut changed = false;
    let mut remove = None;
    let mut focus = None;
    for (index, wire) in active.layout.wires.iter_mut().enumerate() {
        let Some(other) = wire.other(id) else {
            continue;
        };
        let Some(&other_index) = active.by_id.get(&other) else {
            continue;
        };
        let card = &active.layout.cards[other_index];
        found = true;
        ui.push_id((wire.from, wire.to, index), |ui| {
            egui::Frame::new()
                .fill(theme.card)
                .corner_radius(9)
                .inner_margin(egui::Margin::symmetric(8, 5))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (rect, hit) =
                            ui.allocate_exact_size(egui::vec2(46., 36.), egui::Sense::click());
                        if hit.gained_focus() {
                            hit.scroll_to_me(None);
                        }
                        if ui.is_rect_visible(rect) {
                            if card.present && hit.hovered() {
                                *hovered_file = Some(other);
                            }
                            let texture = card
                                .present
                                .then(|| {
                                    thumbnails.visible(
                                        active.project.root.join(&card.path),
                                        super::ThumbnailSize::Compact,
                                    )
                                })
                                .flatten();
                            if let Some(texture) = texture {
                                super::preview::paint(ui.painter(), rect, &texture, 1., 0.);
                                hit.clone().on_hover_text("Press Space to preview");
                            } else {
                                design::file_symbol(ui.painter(), rect.center(), 18., theme.muted);
                            }
                        }
                        if hit.clicked() {
                            focus = Some(other);
                        }
                        let name_width = (ui.available_width() - 44.0).max(30.0);
                        if ui
                            .add_sized(
                                [name_width, 30.0],
                                egui::Label::new(card.name())
                                    .halign(egui::Align::Min)
                                    .wrap()
                                    .sense(egui::Sense::click()),
                            )
                            .on_hover_text("Show connected file on canvas")
                            .clicked()
                        {
                            focus = Some(other);
                        }
                        if design::chrome_button(
                            ui,
                            theme,
                            design::Icon::Close,
                            "Remove connection",
                            false,
                            true,
                        )
                        .clicked()
                        {
                            remove = Some(index);
                        }
                    });
                    let previous = wire.label.clone();
                    let field = design::text_field(
                        ui,
                        theme,
                        &mut wire.label,
                        "Connection name (optional)",
                    );
                    if field.gained_focus() {
                        field.scroll_to_me(None);
                    }
                    changed |= field.changed();
                    if field.changed() {
                        let mut before = wire.clone();
                        before.label = previous;
                        let key = field.id.with("wire-rename-in-progress");
                        let merge = !field.gained_focus()
                            && ui
                                .ctx()
                                .data(|data| data.get_temp::<bool>(key).unwrap_or(false));
                        active.history.rename_wire(before, wire.clone(), merge);
                        ui.ctx()
                            .data_mut(|data| data.insert_temp(key, field.has_focus()));
                    } else if field.gained_focus() || field.lost_focus() {
                        ui.ctx().data_mut(|data| {
                            data.remove::<bool>(field.id.with("wire-rename-in-progress"))
                        });
                    }
                });
        });
    }
    if let Some(index) = remove {
        let wire = active.layout.wires.remove(index);
        active.history.wires(vec![wire.clone()], Vec::new());
        active
            .fading_wires
            .push((wire.from, wire.to, std::time::Instant::now()));
        ui.ctx().request_repaint();
        changed = true;
    }
    if !found {
        ui.label(
            egui::RichText::new("Shift+right-drag across two files.")
                .small()
                .color(theme.muted),
        );
    }
    (changed, focus)
}

impl Active {
    fn relink(&mut self, id: u64, new: &Path, ctx: &egui::Context) -> Result<(), &'static str> {
        let relative = new
            .strip_prefix(&self.project.root)
            .map_err(|_| "Choose a replacement inside this project folder.")?;
        if self.layout.is_hidden(relative) {
            return Err(
                "This file is hidden in GRID. Use Help → Search to restore hidden files and folders.",
            );
        }
        if let Some(&index) = self.by_path.get(relative) {
            let replaced = self.layout.cards[index].id;
            if replaced == id {
                self.start_scan(ctx);
                return Ok(());
            }
            self.layout.cards.remove(index);
            self.reindex();
            self.prune_selection();
            for wire in &mut self.layout.wires {
                if wire.from == replaced {
                    wire.from = id;
                }
                if wire.to == replaced {
                    wire.to = id;
                }
            }
            let mut pairs = HashSet::new();
            self.layout.wires.retain(|wire| {
                wire.from != wire.to
                    && pairs.insert((wire.from.min(wire.to), wire.from.max(wire.to)))
            });
        }
        let card = &mut self.layout.cards[self.by_id[&id]];
        card.path = relative.to_owned();
        card.search_text = Card::search_key(relative);
        card.present = true;
        self.reindex();
        self.mark_edited(ctx);
        Ok(())
    }
}

fn panel_rect(content: egui::Rect, t: f32) -> egui::Rect {
    let max_height = (content.height() - 54. - 2. * GUTTER).max(36.);
    let full = vec2(
        width(content),
        max_height,
    );
    let small = vec2(36., 36.);
    let size = small + (full - small) * vec2(smooth(t / 0.62), t);
    egui::Rect::from_min_size(content.right_top() + vec2(-GUTTER - size.x, GUTTER), size)
}

#[test]
fn morph_stays_anchored_above_zoom_controls() {
    let r = egui::Rect::from_min_size(pos2(320., 44.), vec2(1100., 720.));
    let full = panel_rect(r, 1.);
    let mid = panel_rect(r, 0.5);
    assert_eq!(full.bottom(), r.bottom() - 54. - GUTTER);
    assert_eq!(mid.right_top(), full.right_top());
    assert!(full.contains_rect(mid) && mid.contains_rect(panel_rect(r, 0.)));
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    t * t * (3. - 2. * t)
}

pub(super) struct Visibility {
    pub hidden: bool,
    last_selection: HashSet<u64>,
}

impl Default for Visibility {
    fn default() -> Self { Self { hidden: true, last_selection: HashSet::new() } }
}

impl Visibility {
    pub fn open(&mut self) { self.hidden = false; }
    pub fn minimize(&mut self) { self.hidden = true; }
}

#[test]
fn reversal_preserves_position_and_settles() {
    let mut m = Motion::default();
    for i in 0..10 {
        m.step(i as f64 / 60., 1., true);
    }
    let before = m.position;
    assert!(before > 0. && before < 1.);
    assert_eq!(m.step(9. / 60., 0., true), before);
    for i in 10..60 {
        m.step(i as f64 / 60., 0., true);
    }
    assert_eq!(m.position, 0.);
    assert_eq!(m.step(1., 1., false), 1.);
}

#[test]
fn long_names_keep_sidebar_actions_compact() -> std::io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("files");
    std::fs::create_dir(&root)?;
    let name = format!("{}.png", "long-file-name-".repeat(10));
    std::fs::write(root.join(&name), b"data")?;
    let ctx = egui::Context::default();
    let mut grid = Grid::open(tmp.path().join("data"), &ctx, std::time::Instant::now())?;
    grid.add_project(root, false, &ctx);
    let active = grid.active.as_mut().unwrap();
    active.add_file(name.into(), None);
    let id = active.layout.cards[0].id;
    active.select(id, false);
    active.group_selection(&ctx, None);
    active.add_file("destination.txt".into(), Some([500., 0.]));
    active.group_selection(&ctx, None);
    grid.ai_rename(id, &ctx);
    grid.status = "Added file ".repeat(100);
    for width in [182., 274.] {
        let output = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut body = ui.new_child(egui::UiBuilder::new().max_rect(
                    egui::Rect::from_min_size(ui.cursor().min, egui::vec2(width, 800.)),
                ));
                grid.file_details(&mut body, grid.theme);
                assert!(
                    body.min_rect().width() <= width + 1.,
                    "{:?}",
                    body.min_rect()
                );
                assert!(body.min_rect().height() < 500., "{:?}", body.min_rect());
            });
        });
        let row_y = |label: &str| {
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => Some(text.pos.y),
                _ => None,
            }).expect("the group action is visible")
        };
        let row_gap = row_y("Remove from group") - row_y("Create group");
        assert_eq!(row_gap > 20., width < 200.);
    }
    Ok(())
}
#[test]
fn group_popup_and_notification_stack_fit_viewport() {
    for count in [3, 40] {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let mut grid =
            Grid::open(tmp.path().join("data"), &ctx, std::time::Instant::now()).unwrap();
        grid.add_project(tmp.path().to_owned(), false, &ctx);
        let a = grid.active.as_mut().unwrap();
        for i in 0..count {
            a.add_file(format!("{i}.txt").into(), Some([i as f32 * 350., 0.]));
            a.group_selection(&ctx, None);
            a.layout.folders.last_mut().unwrap().name = format!("Destination {i}");
        }
        a.add_file("selected.txt".into(), Some([0., 500.]));
        let screen = egui::Rect::from_min_size(pos2(0., 0.), vec2(750., 460.));
        let popup_id = std::cell::Cell::new(egui::Id::NULL);
        let trigger_width = std::cell::Cell::new(0.);
        let draw = |grid: &mut Grid, events| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::SidePanel::right("test")
                        .exact_width(245.)
                        .show(ctx, |ui| {
                            ui.add_space(310.);
                            popup_id.set(ui.id().with("group-picker"));
                            trigger_width.set(ui.available_width());
                            grid.selection_actions(ui, grid.theme);
                        });
                    grid.notifications(ctx, screen);
                },
            )
        };
        let texts = |out: egui::FullOutput| {
            out.shapes
                .into_iter()
                .filter_map(|s| match s.shape {
                    egui::Shape::Text(t) if s.clip_rect.contains(t.pos + t.galley.size() * 0.5) => {
                        Some((t.galley.text().to_owned(), t.pos + t.galley.size() * 0.5))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        grid.status.clear();
        let pos = texts(draw(&mut grid, vec![]))
            .into_iter()
            .find(|(s, _)| s.starts_with("Move to group"))
            .unwrap()
            .1;
        for pressed in [true, false] {
            let _ = draw(
                &mut grid,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        pressed,
                        button: egui::PointerButton::Primary,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        for _ in 0..3 {
            let _ = draw(&mut grid, vec![]);
        }
        let items = texts(draw(&mut grid, vec![]));
        let visible = items
            .iter()
            .filter(|(s, _)| s.starts_with("Destination"))
            .count();
        assert!((count.min(10)..=count).contains(&visible), "{items:?}");
        let popup_rect = ctx.memory(|m| m.area_rect(popup_id.get())).unwrap();
        assert!((popup_rect.width() - trigger_width.get()).abs() <= 1., "{popup_rect:?}");
        assert!(screen.contains_rect(popup_rect), "{popup_rect:?}");
        grid.status = "First message".into();
        let _ = draw(&mut grid, vec![]);
        grid.status = "Second message".into();
        for _ in 0..3 {
            let _ = draw(&mut grid, vec![]);
        }
        let items = texts(draw(&mut grid, vec![]));
        let y = |label: &str| items.iter().find(|(s, _)| s == label).unwrap().1.y;
        assert!(y("First message") < y("Second message"));
    }
}
