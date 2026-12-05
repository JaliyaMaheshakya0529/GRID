use super::{Active, Card, Theme, design, egui};
use egui::{Rect, Sense, Stroke, StrokeKind, Vec2, vec2};
use std::collections::{HashMap, HashSet};

pub(super) struct GroupBounds {
    pub frame: Rect,
    pub header: Rect,
}

impl Active {
    // Reserve the largest header footprint across zoom levels, even when collapsed.
    // Place unchanged groups first so a drop doesn't displace its neighbours.
    pub(super) fn separate_groups(
        &mut self,
        pack: &[u64],
        repair: bool,
    ) -> Vec<(u64, [f32; 2], [f32; 2])> {
        let mut pack: HashSet<_> = pack.iter().copied().collect();
        if repair {
            let frames = self.group_bounds(1., |c| {
                Rect::from_min_size(c.point.into(), super::CARD_SIZE)
            });
            for (i, g) in self.layout.folders.iter().enumerate() {
                if g.import_category.is_some()
                    && frames
                        .iter()
                        .enumerate()
                        .any(|(j, f)| i != j && f.frame.intersects(frames[i].frame))
                {
                    pack.extend(g.members.iter().copied());
                }
            }
        }
        let mut occupied: Vec<Rect> = Vec::new();
        let mut moves = Vec::new();
        let mut groups: Vec<_> = self.layout.folders.iter().collect();
        groups.sort_by_key(|g| {
            g.members.iter().any(|id| {
                pack.contains(id)
                    || self
                        .move_start
                        .as_ref()
                        .and_then(|m| m.get(id))
                        .is_some_and(|old| {
                            self.by_id
                                .get(id)
                                .is_some_and(|i| self.layout.cards[*i].point != *old)
                        })
            })
        });
        for group in groups {
            let mut indices: Vec<_> = group
                .members
                .iter()
                .filter_map(|id| self.by_id.get(id).copied())
                .collect();
            indices.sort_unstable();
            if indices.is_empty() {
                continue;
            }
            let mut points: Vec<_> = indices
                .iter()
                .map(|i| egui::Pos2::from(self.layout.cards[*i].point))
                .collect();
            let bounds = |pts: &[egui::Pos2]| {
                let mut rect = pts
                    .iter()
                    .fold(Rect::NOTHING, |r, p| {
                        r.union(Rect::from_min_size(*p, super::CARD_SIZE))
                    })
                    .expand(20.);
                rect.min.y -= 80.;
                rect
            };
            let free = |r: Rect| !occupied.iter().any(|o| o.expand(24.).intersects(r));
            let mut frame = bounds(&points);
            if group.import_category.is_some()
                && (group.members.iter().any(|id| pack.contains(id)) || (repair && !free(frame)))
            {
                let anchor = points[0];
                let cols = (points.len() as f32).sqrt().ceil().clamp(1., 4.) as usize;
                for (n, p) in points.iter_mut().enumerate() {
                    *p = anchor
                        + vec2(
                            (n % cols) as f32 * (super::CARD_SIZE.x + 24.),
                            (n / cols) as f32 * (super::CARD_SIZE.y + 24.),
                        );
                }
                frame = bounds(&points);
            }
            let mut delta = Vec2::ZERO;
            if !free(frame) {
                delta = occupied
                    .iter()
                    .flat_map(|o| {
                        [
                            vec2(o.right() + 32. - frame.left(), 0.),
                            vec2(o.left() - 32. - frame.right(), 0.),
                            vec2(0., o.bottom() + 32. - frame.top()),
                            vec2(0., o.top() - 32. - frame.bottom()),
                        ]
                    })
                    .filter(|d| free(frame.translate(*d)))
                    .min_by(|a, b| a.length_sq().total_cmp(&b.length_sq()))
                    .unwrap_or_default();
            }
            occupied.push(frame.translate(delta));
            for (i, p) in indices.into_iter().zip(points) {
                let card = &mut self.layout.cards[i];
                let next = (p + delta).into();
                if card.point != next {
                    moves.push((card.id, card.point, next));
                    card.point = next;
                }
            }
        }
        moves
    }

    pub(super) fn move_dragged_group(&mut self, ui: &egui::Ui, zoom: f32) {
        if ui.ctx().current_pass_index() != 0 || !ui.input(|i| i.pointer.primary_down()) {
            return;
        }
        let Some(dragged) = ui.ctx().dragged_id() else {
            return;
        };
        let Some((index, _)) = self
            .layout
            .folders
            .iter()
            .enumerate()
            .find(|(index, _)| ui.id().with(("canvas-group", index)) == dragged)
        else {
            return;
        };
        let delta = ui.input(|i| i.pointer.delta()) / zoom;
        if delta == Vec2::ZERO {
            return;
        }
        self.start_move();
        for id in &self.layout.folders[index].members {
            if let Some(&index) = self.by_id.get(id) {
                let card = &mut self.layout.cards[index];
                card.point = (Vec2::from(card.point) + delta).into();
            }
        }
        self.camera = None;
        self.mark_edited(ui.ctx());
    }
    pub(super) fn group_selection(&mut self, ctx: &egui::Context, clicked: Option<u64>) {
        let members = match clicked {
            Some(id) if !self.selection.contains(&id) => [id].into(),
            _ => self.selection.clone(),
        };
        if members.is_empty() {
            return;
        }
        let before = self.layout.folders.clone();
        for group in &mut self.layout.folders {
            group.members.retain(|id| !members.contains(id));
        }
        self.layout
            .folders
            .retain(|group| !group.members.is_empty());
        let name = (1..)
            .map(|n| format!("Group {n}"))
            .find(|name| self.layout.folders.iter().all(|group| group.name != *name))
            .unwrap();
        self.layout.folders.push(super::storage::VirtualFolder {
            import_category: None,
            name,
            expanded: true,
            members,
        });
        let moves = self.separate_groups(&[], false);
        self.history
            .group_moves(&before, &self.layout.folders, moves);
        self.mark_edited(ctx);
    }

    pub(super) fn group_imports(&mut self, ctx: &egui::Context, ids: &[u64]) {
        if ids.is_empty() {
            return;
        }
        let before = self.layout.folders.clone();
        let mut grouped: HashSet<_> = before
            .iter()
            .flat_map(|group| group.members.iter().copied())
            .collect();
        let mut changed = false;
        for id in ids.iter().copied() {
            let Some(card) = self
                .by_id
                .get(&id)
                .map(|index| &self.layout.cards[*index])
                .filter(|card| card.present)
            else {
                continue;
            };
            if !grouped.insert(id) {
                continue;
            }
            let category = super::storage::category(&card.path);
            if let Some(group) = self
                .layout
                .folders
                .iter_mut()
                .find(|group| group.import_category.as_deref() == Some(category))
            {
                group.members.insert(id);
            } else {
                self.layout.folders.push(super::storage::VirtualFolder {
                    name: category.into(),
                    expanded: true,
                    members: [id].into(),
                    import_category: Some(category.into()),
                });
            }
            changed = true;
        }
        if changed {
            let moves = self.separate_groups(ids, false);
            self.history
                .group_moves(&before, &self.layout.folders, moves);
            self.mark_edited(ctx);
        }
    }

    pub(super) fn group_pending_imports(&mut self, ctx: &egui::Context) {
        if !self.scanned || self.layout.pending_import_groups.is_empty() {
            return;
        }
        let paths = std::mem::take(&mut self.layout.pending_import_groups);
        let mut ids: Vec<_> = paths
            .iter()
            .filter_map(|path| {
                self.by_path
                    .get(path)
                    .map(|index| self.layout.cards[*index].id)
            })
            .collect();
        ids.sort_unstable();
        self.group_imports(ctx, &ids);
        self.mark_dirty(ctx);
    }

    pub(super) fn expand_group_for(&mut self, id: u64, ctx: &egui::Context) {
        if let Some(group) = self
            .layout
            .folders
            .iter_mut()
            .find(|group| !group.expanded && group.members.contains(&id))
        {
            group.expanded = true;
            self.mark_dirty(ctx);
        }
    }

    pub(super) fn collapsed_groups(&self) -> HashMap<u64, usize> {
        self.layout
            .folders
            .iter()
            .enumerate()
            .filter(|(_, group)| !group.expanded)
            .flat_map(|(index, group)| group.members.iter().map(move |&id| (id, index)))
            .collect()
    }

    pub(super) fn group_bounds(
        &self,
        zoom: f32,
        bounds: impl Fn(&Card) -> Rect,
    ) -> Vec<GroupBounds> {
        let padding = 20. * zoom;
        let height = (40. * zoom).max(23.).min(80. * zoom);
        self.layout
            .folders
            .iter()
            .map(|group| {
                let members = group
                    .members
                    .iter()
                    .filter_map(|id| self.by_id.get(id))
                    .map(|&index| bounds(&self.layout.cards[index]))
                    .fold(Rect::NOTHING, Rect::union);
                if !members.is_positive() {
                    return GroupBounds {
                        frame: Rect::NOTHING,
                        header: Rect::NOTHING,
                    };
                }
                let top = members.min - vec2(padding, padding + height);
                let width = if group.expanded {
                    members.width() + padding * 2.
                } else {
                    232. * zoom
                };
                let header = Rect::from_min_size(top, vec2(width, height));
                let frame = if group.expanded {
                    header.union(members.expand(padding))
                } else {
                    header
                };
                GroupBounds { frame, header }
            })
            .collect()
    }

    pub(super) fn paint_group_frames(
        &self,
        painter: &egui::Painter,
        bounds: &[GroupBounds],
        theme: Theme,
    ) {
        for group in bounds {
            if group.frame.intersects(painter.clip_rect()) {
                painter.rect(
                    group.frame,
                    10,
                    theme
                        .background
                        .lerp_to_gamma(theme.focus, 0.055)
                        .gamma_multiply(0.9),
                    Stroke::new(1.0_f32, theme.border.lerp_to_gamma(theme.focus, 0.38)),
                    StrokeKind::Inside,
                );
            }
        }
    }

    pub(super) fn canvas_group_controls(
        &mut self,
        ui: &egui::Ui,
        painter: &egui::Painter,
        bounds: &[GroupBounds],
        zoom: f32,
        theme: Theme,
        reserved_drag: bool,
    ) {
        let mut changed = false;
        let mut remove = None;
        for (index, (group, bounds)) in self.layout.folders.iter_mut().zip(bounds).enumerate() {
            if !bounds.header.intersects(painter.clip_rect()) {
                continue;
            }
            let header = bounds.header;
            let id = ui.id().with(("canvas-group", index));
            let mut toggle = header;
            toggle.max.x = toggle.min.x + header.height();
            let mut title = header;
            title.min.x = toggle.max.x;
            let disclosure = ui.interact(toggle, id.with("toggle"), Sense::click());
            let handle = ui
                .interact(title, id, Sense::click_and_drag())
                .on_hover_cursor(egui::CursorIcon::Grab);
            let action = if group.expanded {
                "Collapse group"
            } else {
                "Expand group"
            };
            disclosure.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    true,
                    format!("{action}: {}", group.name),
                )
            });
            if !reserved_drag && disclosure.clicked() {
                group.expanded = !group.expanded;
                if !group.expanded {
                    self.selection.retain(|id| !group.members.contains(id));
                }
                changed = true;
            }
            if !reserved_drag && handle.double_clicked() {
                self.rename_group = Some((index, group.name.clone(), true));
            }
            design::context_menu(&handle, |ui| {
                if ui.button("Rename group").clicked() {
                    self.rename_group = Some((index, group.name.clone(), true));
                    ui.close();
                }
                if ui.button("Ungroup").clicked() {
                    remove = Some(index);
                    ui.close();
                }
            });
            let tint = if handle.hovered() { 0.22 } else { 0.12 };
            painter.rect(
                header,
                9,
                theme.card.lerp_to_gamma(theme.focus, tint),
                Stroke::new(1.0_f32, theme.border.lerp_to_gamma(theme.focus, 0.5)),
                StrokeKind::Inside,
            );
            let painter = &painter.with_clip_rect(header.intersect(painter.clip_rect()));
            let center = toggle.center();
            let size = (header.height() * 0.13).clamp(3., 6.);
            let chip = Rect::from_center_size(center, Vec2::splat(header.height() * 0.64));
            painter.rect_filled(
                chip,
                5,
                if disclosure.hovered() {
                    theme.pressed
                } else {
                    theme.panel
                },
            );
            let points = if group.expanded {
                [
                    center + vec2(-size, -size * 0.45),
                    center + vec2(0., size * 0.55),
                    center + vec2(size, -size * 0.45),
                ]
            } else {
                [
                    center + vec2(-size * 0.45, -size),
                    center + vec2(size * 0.55, 0.),
                    center + vec2(-size * 0.45, size),
                ]
            };
            painter.add(egui::Shape::line(
                points.to_vec(),
                Stroke::new(1.6_f32, theme.focus),
            ));
            if header.width() < 110. || header.height() < 19. {
                let text = design::fit_line(
                    painter,
                    &group.name,
                    egui::FontId::proportional((header.height() * 0.62).min(11.)),
                    theme.text,
                    title.width() - 3.,
                );
                painter.galley(
                    title.left_center() - vec2(0., text.size().y / 2.),
                    text,
                    theme.text,
                );
                disclosure.on_hover_text(action);
                continue;
            }
            let count = painter.layout_no_wrap(
                group.members.len().to_string(),
                egui::FontId::proportional((12. * zoom).clamp(10., 18.)),
                theme.text,
            );
            let badge = Rect::from_center_size(
                header.right_center() - vec2(9. + (count.size().x + 12.) / 2., 0.),
                count.size() + vec2(12., 3.),
            );
            painter.rect_filled(badge, 6, theme.panel);
            painter.galley(badge.center() - count.size() / 2., count, theme.text);
            let galley = design::fit_line(
                painter,
                &group.name,
                egui::FontId::proportional((16. * zoom).clamp(11., 23.)),
                theme.text,
                (badge.left() - title.left() - 10.).max(1.),
            );
            painter.galley(
                title.left_center() - vec2(0., galley.size().y / 2.),
                galley,
                theme.text,
            );
            disclosure.on_hover_text(action);
        }

        if let Some(index) = remove {
            let before = self.layout.folders.clone();
            self.layout.folders.remove(index);
            self.history.groups(&before, &self.layout.folders);
            changed = true;
        }
        if changed {
            self.prune_selection();
            self.mark_edited(ui.ctx());
        }
    }
}

impl super::Grid {
    pub(super) fn rename_group_dialog(&mut self, ctx: &egui::Context) {
        let Some(active) = &mut self.active else {
            return;
        };
        let Some((index, mut name, focus)) = active.rename_group.take() else {
            return;
        };
        let modal = egui::Modal::new("rename-group".into())
            .frame(design::dialog_frame(self.theme))
            .show(ctx, |ui| {
                ui.set_width(320.);
                if design::dialog_header(
                    ui,
                    self.theme,
                    "Rename group",
                    "Close rename dialog",
                    true,
                )
                .clicked()
                {
                    ui.close();
                }
                ui.add_space(6.);
                ui.label("Group name");
                let field = design::text_field(ui, self.theme, &mut name, "Group name");
                if focus {
                    field.request_focus();
                }
                ui.add_space(10.);
                ui.separator();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let save = ui
                        .add_enabled(!name.trim().is_empty(), design::primary(self.theme, "Save"))
                        .clicked()
                        || (!name.trim().is_empty()
                            && field.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                    if ui.add(crate::design::secondary("Cancel")).clicked() {
                        ui.close();
                    }
                    save
                })
                .inner
            });
        if modal.inner {
            let before = active.layout.folders.clone();
            if let Some(group) = active.layout.folders.get_mut(index) {
                group.name = name.trim().into();
                active.history.groups(&before, &active.layout.folders);
                active.mark_edited(ctx);
            }
        } else if !modal.should_close() {
            active.rename_group = Some((index, name, false));
        }
    }
}

#[test]
fn grouping_preserves_cards_and_connections_across_save_and_collapse() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = egui::Context::default();
    let mut grid = super::Grid::open(dir.path().join("data"), &ctx, std::time::Instant::now())?;
    grid.add_project(dir.path().to_owned(), false, &ctx);
    let active = grid.active.as_mut().unwrap();
    for (file, x) in [("a.png", 0.), ("b.png", 250.), ("c.png", 600.)] {
        active.add_file(file.into(), Some([x, 0.]));
    }
    let ids: Vec<_> = active.layout.cards.iter().map(|card| card.id).collect();
    active.connect(ids[1], ids[2], &ctx);
    active.select(ids[0], false);
    active.select(ids[1], true);
    active.group_selection(&ctx, None);
    let bounds = |card: &Card| {
        Rect::from_min_size(egui::pos2(card.point[0], card.point[1]), super::CARD_SIZE)
    };
    assert!(
        active.group_bounds(1., bounds)[0]
            .frame
            .contains_rect(bounds(&active.layout.cards[1]))
    );
    active.layout.folders[0].expanded = false;
    assert_eq!(active.collapsed_groups(), [(ids[0], 0), (ids[1], 0)].into());
    let group = &active.group_bounds(1., bounds)[0];
    assert_eq!(group.frame, group.header);
    let path = dir.path().join("groups.json");
    super::storage::save(&path, &active.layout)?;
    let layout: super::Layout = super::storage::load(&path)?;
    assert!(!layout.folders[0].expanded);
    assert_eq!(layout.wires[0].to, ids[2]);
    assert_eq!(layout.cards[1].point, [250., 0.]);
    active.expand_group_for(ids[1], &ctx);
    assert!(active.collapsed_groups().is_empty());
    Ok(())
}

#[test]
fn interleaved_imports_and_old_overlaps_stay_apart_at_all_scales() -> std::io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("files");
    std::fs::create_dir(&root)?;
    let ctx = egui::Context::default();
    let mut grid = super::Grid::open(tmp.path().join("data"), &ctx, std::time::Instant::now())?;
    grid.add_project(root, false, &ctx);
    let active = grid.active.as_mut().unwrap();
    for name in ["a.png", "b.txt", "c.png", "d.txt", "e.psd"] {
        active.add_file(name.into(), None);
    }
    let ids: Vec<_> = active.layout.cards.iter().map(|c| c.id).collect();
    active.group_imports(&ctx, &ids);
    assert_eq!(active.layout.folders.len(), 3);
    for repair in [false, true] {
        if repair {
            for c in &mut active.layout.cards {
                c.point = [0., 0.];
            }
            active.separate_groups(&[], true);
        }
        for z in [0.08, 0.3, 0.55, 1., 2.] {
            let frames = active.group_bounds(z, |c| {
                Rect::from_min_size(
                    egui::pos2(c.point[0] * z, c.point[1] * z),
                    super::CARD_SIZE * z,
                )
            });
            for (i, f) in frames.iter().enumerate() {
                assert!(frames[..i].iter().all(|o| !o.frame.intersects(f.frame)));
            }
        }
        assert!(active.separate_groups(&[], true).is_empty());
    }
    Ok(())
}
