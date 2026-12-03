use super::{
    Active, Card, DeleteTarget, Deletion, Grid, Path, Theme, design, egui, open_file, pos2, vec2,
};
use std::collections::HashSet;

pub const GUTTER: f32 = 14.0;

pub fn width(content: egui::Rect) -> f32 {
    (content.width() * 0.52).clamp(190.0, 272.0)
}

impl Grid {
    pub(super) fn details(&mut self, ctx: &egui::Context, content: egui::Rect) {
        let selected = self.active.as_ref().and_then(Active::selected).is_some();
        if !selected && self.status.is_empty() {
            return;
        }
        let theme = self.theme;
        let width = width(content);
        egui::Area::new(egui::Id::new("file-inspector"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos2(
                content.right() - GUTTER - width,
                content.top() + GUTTER,
            ))
            .show(ctx, |ui| {
                design::floating_frame(theme).show(ui, |ui| {
                    ui.set_width(width - 24.0);
                    if selected {
                        self.file_details(ui, theme, (content.height() - 96.0).max(110.0));
                    } else {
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
                            ui.label(egui::RichText::new(&self.status).color(theme.muted));
                        });
                    }
                });
            });
    }

    fn file_details(&mut self, ui: &mut egui::Ui, theme: Theme, max_height: f32) {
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
                design::chrome_icon(ui.painter(), icon, design::Icon::File, theme.accent);
                ui.add_sized(
                    [(ui.available_width() - 42.0).max(30.0), 30.0],
                    egui::Label::new(design::heading(theme, card.name(), 16.0))
                        .halign(egui::Align::Min)
                        .truncate(),
                )
                .on_hover_text(path.display().to_string());
                design::chrome_button(
                    ui,
                    theme,
                    design::Icon::Close,
                    "Close file details",
                    false,
                    true,
                )
                .clicked()
            })
            .inner;
        if close {
            active.selected = None;
            self.status.clear();
            return;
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
                    if let Err(error) = std::process::Command::new("explorer.exe")
                        .arg(format!("/select,{}", path.display()))
                        .spawn()
                    {
                        self.status = error.to_string();
                    }
                }
            } else if ui.button("Locate file…").clicked() {
                if let Some(new) = rfd::FileDialog::new()
                    .set_directory(&active.project.root)
                    .pick_file()
                {
                    if let Err(error) = active.relink(id, &new, ui.ctx()) {
                        self.status = error.into();
                    }
                }
            }
            ui.menu_button("File actions", |ui| {
                if let Some(action) =
                    Deletion::menu(ui, theme, "file", present, || DeleteTarget::Item {
                        project: active.project.clone(),
                        path: relative,
                        folder: false,
                    })
                {
                    self.deletion = Some(action);
                }
            });
            if self.list && ui.button("Show on canvas").clicked() {
                self.center_on = Some(id);
                self.list = false;
            }
        });
        ui.add_space(4.0);
        ui.separator();
        ui.label(design::heading(theme, "Connections", 15.0));
        let list_height = (max_height - ui.min_rect().height()).max(72.0);
        let (changed, focus) = egui::ScrollArea::vertical()
            .id_salt(("inspector-connections", id))
            .max_height(list_height)
            .auto_shrink([false, true])
            .show(ui, |ui| connection_rows(ui, theme, active, id))
            .inner;
        if changed {
            active.mark_dirty(ui.ctx());
        }
        if let Some(other) = focus {
            active.selected = Some(other);
            self.center_on = Some(other);
            self.list = false;
        }
        if !self.status.is_empty() {
            ui.separator();
            ui.label(egui::RichText::new(&self.status).small().color(theme.muted));
        }
    }
}

fn connection_rows(
    ui: &mut egui::Ui,
    theme: Theme,
    active: &mut Active,
    id: u64,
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
                    changed |= design::text_field(
                        ui,
                        theme,
                        &mut wire.label,
                        "Connection name (optional)",
                    )
                    .changed();
                });
        });
    }
    if let Some(index) = remove {
        active.layout.wires.remove(index);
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
        self.mark_dirty(ctx);
        Ok(())
    }
}
