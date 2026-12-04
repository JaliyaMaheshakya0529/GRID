use super::{
    Active, Card, DeleteTarget, Deletion, Grid, Path, Theme, design, egui, open_file, pos2, vec2,
};
use crate::motion::Motion;
use std::collections::HashSet;

pub const GUTTER: f32 = 14.0;

pub fn width(content: egui::Rect) -> f32 {
    (content.width() * 0.52).clamp(190.0, 272.0)
}

impl Grid {
    pub(super) fn details(&mut self, ctx: &egui::Context, content: egui::Rect) {
        let selected = self.active.as_ref().and_then(Active::selected).is_some();
        let theme = self.theme;
        let id = egui::Id::new("file-inspector");
        let now = ctx.input(|i| i.time);
        let busy = ctx
            .pointer_hover_pos()
            .is_some_and(|p| panel_rect(content, 1.).expand(6.).contains(p))
            || ctx.wants_keyboard_input()
            || egui::Popup::is_any_open(ctx)
            || self.deletion.is_some()
            || self.new_project.is_some()
            || self.option_search.is_some();
        let expanded = selected
            && self.active.as_mut().is_some_and(|a| {
                if let Some(delay) = a.inspector.update(now, busy) {
                    ctx.request_repaint_after(std::time::Duration::from_secs_f64(delay));
                }
                !a.inspector.hidden
            });
        let animate = ctx.style().animation_time > 0.;
        let target = if expanded { 1. } else { 0. };
        let t = ctx.data_mut(|d| {
            let motion = d.get_temp_mut_or_default::<Motion>(id.with("motion"));
            motion.step(now, target, animate)
        });
        if t != target {
            ctx.request_repaint();
        }
        if !selected && t == 0. {
            if !self.status.is_empty() {
                egui::Area::new(id.with("message"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(pos2(
                        content.right() - GUTTER - width(content),
                        content.top() + GUTTER,
                    ))
                    .show(ctx, |ui| {
                        design::floating_frame(theme).show(ui, |ui| {
                            ui.set_width(width(content) - 26.);
                            ui.horizontal(|ui| {
                                if design::chrome_button(
                                    ui,
                                    theme,
                                    design::Icon::Close,
                                    "Dismiss message",
                                    false,
                                    true,
                                )
                                .clicked()
                                {
                                    self.status.clear();
                                }
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(&self.status).color(theme.muted),
                                    )
                                    .wrap(),
                                );
                            });
                        });
                    });
            }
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
                    let inner = full.shrink(13.);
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
                        .max_height(inner.height())
                        .auto_shrink([false, false])
                        .show(&mut body, |ui| self.file_details(ui, theme));
                }
            });
    }
    fn file_details(&mut self, ui: &mut egui::Ui, theme: Theme) {
        let Some(active) = &mut self.active else {
            return;
        };
        let Some(card) = active.selected() else {
            return;
        };
        let id = card.id;
        let relative = card.path.clone();
        let path = active.project.root.join(&relative);
        let present = card.present;
        let close = ui
            .horizontal(|ui| {
                let (icon, _) = ui.allocate_exact_size(vec2(24.0, 30.0), egui::Sense::hover());
                if let Some(texture) = self
                    .app_accents
                    .icon(ui.ctx(), &super::storage::extension(&path))
                {
                    ui.painter().image(
                        texture.id(),
                        egui::Rect::from_center_size(icon.center(), vec2(22., 22.)),
                        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                        egui::Color32::WHITE,
                    );
                } else {
                    design::chrome_icon(ui.painter(), icon, design::Icon::File, theme.accent);
                }
                ui.add_sized(
                    [(ui.available_width() - 42.0).max(30.0), 30.0],
                    egui::Label::new(design::heading(theme, card.name(), 16.0))
                        .halign(egui::Align::Min)
                        .truncate(),
                )
                .on_hover_text(path.display().to_string());
                let collapse = design::chrome_button(
                    ui,
                    theme,
                    design::Icon::Close,
                    "Collapse file details",
                    false,
                    true,
                );
                let key = egui::Id::new("focus-details");
                if ui.is_enabled() && ui.ctx().data(|d| d.get_temp::<u64>(key)) == Some(id) {
                    ui.ctx().data_mut(|d| d.remove::<u64>(key));
                    collapse.request_focus();
                    collapse.scroll_to_me(None);
                }
                collapse.clicked()
            })
            .inner;
        if close {
            active.inspector.minimize();
            ui.ctx().request_repaint();
        }
        if relative
            .parent()
            .is_some_and(|parent| !parent.as_os_str().is_empty())
        {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(relative.display().to_string())
                        .size(11.0)
                        .color(theme.muted),
                )
                .truncate(),
            )
            .on_hover_text(relative.display().to_string());
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if present {
                if ui.add(design::primary(theme, "Open")).clicked() {
                    if let Err(error) = open_file(&path) {
                        self.status = error;
                    }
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
            ui.menu_button("•••", |ui| {
                if let Some(action) =
                    Deletion::menu(ui, theme, "file", present, || DeleteTarget::Item {
                        project: active.project.clone(),
                        path: relative,
                        folder: false,
                    })
                {
                    self.deletion = Some(action);
                }
            })
            .response
            .on_hover_text("File actions");
            if self.list && ui.button("Show on canvas").clicked() {
                self.center_on = Some(id);
                self.list = false;
            }
        });
        ui.add_space(4.0);
        ui.separator();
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
        if !self.status.is_empty() {
            ui.separator();
            ui.label(egui::RichText::new(&self.status).small().color(theme.muted));
        }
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
                                    .truncate()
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
                });
        });
    }
    if let Some(index) = remove {
        let wire = active.layout.wires.remove(index);
        active
            .fading_wires
            .push((wire.from, wire.to, std::time::Instant::now()));
        ui.ctx().request_repaint();
        changed = true;
    }
    if !found {
        ui.label(
            egui::RichText::new("Shift + right-drag across two files.")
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
    let full = vec2(
        width(content),
        (content.height() - 54. - 2. * GUTTER).max(36.),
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

#[derive(Default)]
pub(super) struct Visibility {
    pub hidden: bool,
    deadline: Option<f64>,
}
impl Visibility {
    pub fn open(&mut self) {
        self.hidden = false;
        self.deadline = None;
    }
    pub fn minimize(&mut self) {
        self.hidden = true;
        self.deadline = None;
    }
    pub fn navigate(&mut self, now: f64) {
        if !self.hidden {
            self.deadline = Some(now + 0.85);
        }
    }
    fn update(&mut self, now: f64, busy: bool) -> Option<f64> {
        if busy {
            self.deadline = None;
        }
        let remaining = self.deadline? - now;
        if remaining > 0. {
            return Some(remaining);
        }
        self.minimize();
        None
    }
}

#[test]
fn navigation_waits_and_panel_use_cancels() {
    let mut v = Visibility::default();
    v.navigate(0.);
    assert!(v.update(0.5, false).is_some());
    v.update(0.6, true);
    v.update(2., false);
    assert!(!v.hidden);
    v.navigate(3.);
    v.navigate(3.7);
    assert!(v.update(4., false).is_some());
    v.update(5., false);
    assert!(v.hidden);
    v.open();
    assert!(!v.hidden);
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
