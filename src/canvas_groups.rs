use super::{Active, Card, Theme, design, egui};
use egui::{Rect, Sense, Stroke, StrokeKind, Vec2, vec2};
use std::collections::{HashMap, HashSet};

pub(super) struct GroupBounds {
    pub frame: Rect,
    pub header: Rect,
}

const EMPTY_SIZE: Vec2 = vec2(232., 148.);
const GROUP_PADDING: f32 = 20.;
const MAX_HEADER_HEIGHT: f32 = 80.;
const CANVAS_GAP: f32 = 16.;

struct Placement {
    cards: Vec<(usize, egui::Pos2)>,
    bounds: Rect,
    moved: bool,
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.min.x < b.max.x + CANVAS_GAP
        && b.min.x < a.max.x + CANVAS_GAP
        && a.min.y < b.max.y + CANVAS_GAP
        && b.min.y < a.max.y + CANVAS_GAP
}

fn clearance(moving: &[Rect], occupied: &[Rect]) -> Vec2 {
    if !moving
        .iter()
        .any(|&a| occupied.iter().any(|&b| overlaps(a, b)))
    {
        return Vec2::ZERO;
    }
    // Each obstacle blocks an interval on an axis. Merge those intervals and
    // take the closest edge of the blocked region containing the drop point.
    let offset = |horizontal| {
        let axes = |r: Rect| {
            if horizontal {
                (r.left(), r.right(), r.top(), r.bottom())
            } else {
                (r.top(), r.bottom(), r.left(), r.right())
            }
        };
        let mut blocked = Vec::new();
        for &rect in moving {
            let (start, end, cross_start, cross_end) = axes(rect);
            for &other in occupied {
                let (other_start, other_end, other_cross_start, other_cross_end) = axes(other);
                if cross_start < other_cross_end + CANVAS_GAP
                    && other_cross_start < cross_end + CANVAS_GAP
                {
                    // Leave a fraction of a point to absorb rounding after translation.
                    let padding = CANVAS_GAP + 0.25;
                    blocked.push((other_start - end - padding, other_end - start + padding));
                }
            }
        }
        blocked.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut region = (f32::NEG_INFINITY, f32::NEG_INFINITY);
        for (start, end) in blocked {
            if start >= region.1 {
                if region.0 < 0. && region.1 > 0. {
                    break;
                }
                region = (start, end);
            } else {
                region.1 = region.1.max(end);
            }
        }
        if -region.0 < region.1 {
            region.0
        } else {
            region.1
        }
    };
    let dx = offset(true);
    let dy = offset(false);
    if dx.abs() <= dy.abs() {
        vec2(dx, 0.)
    } else {
        vec2(0., dy)
    }
}

impl super::Grid {
    pub(super) fn tidy_canvas(&mut self, ctx: &egui::Context) {
        let Some(active) = &mut self.active else {
            return;
        };
        if active.layout.cards.is_empty() && active.layout.folders.is_empty() {
            return;
        }
        active.cancel_move(ctx);
        let before = active.layout.folders.clone();
        // A user-renamed import group is a manual collection. Older layouts kept
        // the original category on it, so preserve its membership during cleanup.
        for group in &mut active.layout.folders {
            if let Some(category) = &group.import_category {
                if group.name != *category
                    && !group.name.starts_with(&format!("{category} (by type"))
                {
                    group.import_category = None;
                } else {
                    group.members.clear();
                }
            }
        }
        let ids: Vec<_> = active.layout.cards.iter().map(|card| card.id).collect();
        active.assign_types(&ids);
        active.layout.folders.retain(|group| {
            group.import_category.is_none()
                || !group.members.is_empty()
                || active.layout.visibility.keeps_group(group.hidden_key)
        });
        let moves = active.tidy_card_positions();
        active
            .history
            .group_moves(&before, &active.layout.folders, moves);
        active.camera = None;
        active.mark_edited(ctx);
        self.list = false;
        self.center_on = None;
        self.fit_target = Some(super::CanvasFit::Project);
        ctx.request_repaint();
    }
}

impl Active {
    fn tidy_card_positions(&mut self) -> Vec<(u64, [f32; 2], [f32; 2])> {
        struct Block {
            cards: Vec<usize>,
            empty_group: Option<usize>,
            columns: usize,
            inset: Vec2,
            size: Vec2,
        }

        let mut assigned = HashSet::new();
        let mut blocks = Vec::new();
        let make_block = |mut cards: Vec<usize>, group: bool| {
            if cards.is_empty() {
                return None;
            }
            cards.sort_unstable_by(|&a, &b| {
                let a = &self.layout.cards[a];
                let b = &self.layout.cards[b];
                a.search_text.cmp(&b.search_text).then(a.id.cmp(&b.id))
            });
            let columns = (cards.len() as f32).sqrt().ceil() as usize;
            let rows = cards.len().div_ceil(columns);
            let padding = if group {
                Vec2::splat(GROUP_PADDING)
            } else {
                Vec2::ZERO
            };
            let header = if group {
                vec2(0., MAX_HEADER_HEIGHT)
            } else {
                Vec2::ZERO
            };
            let size = vec2(columns as f32, rows as f32) * super::CELL
                - (super::CELL - super::CARD_SIZE)
                + 2. * padding
                + header;
            Some(Block {
                cards,
                empty_group: None,
                columns,
                inset: padding + header,
                size,
            })
        };
        for (index, group) in self.layout.folders.iter().enumerate() {
            if group.members.is_empty() && group.anchor.is_some() {
                blocks.push(Block {
                    cards: Vec::new(),
                    empty_group: Some(index),
                    columns: 1,
                    inset: Vec2::ZERO,
                    size: EMPTY_SIZE,
                });
                continue;
            }
            let members = group
                .members
                .iter()
                .filter_map(|id| self.by_id.get(id).copied())
                .filter(|&index| assigned.insert(index))
                .collect();
            blocks.extend(make_block(members, true));
        }
        let loose = (0..self.layout.cards.len())
            .filter(|i| !assigned.contains(i))
            .collect();
        blocks.extend(make_block(loose, false));

        // Pack full groups even when collapsed, so expanding them keeps neighbors clear.
        let gap = 2. * CANVAS_GAP;
        let area: f32 = blocks
            .iter()
            .map(|block| (block.size.x + gap) * (block.size.y + gap))
            .sum();
        let widest = blocks.iter().map(|block| block.size.x).fold(0., f32::max);
        let row_width = (area * 1.5).sqrt().max(widest);
        let anchor = vec2(20., 20.);
        let mut offset = Vec2::ZERO;
        let mut row_height: f32 = 0.;
        let mut moves = Vec::new();
        for block in blocks {
            if offset.x > 0. && offset.x + block.size.x > row_width {
                offset = vec2(0., offset.y + row_height + gap);
                row_height = 0.;
            }
            if let Some(index) = block.empty_group {
                self.layout.folders[index].anchor = Some((anchor + offset).into());
            }
            for (index, card) in block.cards.into_iter().enumerate() {
                let cell = vec2(
                    (index % block.columns) as f32,
                    (index / block.columns) as f32,
                );
                let point = (anchor + offset + block.inset + cell * super::CELL).into();
                let card = &mut self.layout.cards[card];
                if point != card.point {
                    moves.push((card.id, card.point, point));
                    card.point = point;
                }
            }
            row_height = row_height.max(block.size.y);
            offset.x += block.size.x + gap;
        }
        moves
    }
    pub(super) fn separate_canvas_items(
        &mut self,
        affected: &[u64],
        pack_imports: bool,
        repair: bool,
    ) -> Vec<(u64, [f32; 2], [f32; 2])> {
        let affected: HashSet<_> = affected.iter().copied().collect();
        let dragging = affected.is_empty() && !repair && self.move_start.is_some();
        let moved = |card: &Card| {
            affected.contains(&card.id)
                || dragging
                    && self
                        .card_drag
                        .as_ref()
                        .is_some_and(|ids| ids.contains(&card.id))
                || dragging
                    && self
                        .move_start
                        .as_ref()
                        .and_then(|start| start.get(&card.id))
                        .is_some_and(|old| *old != card.point)
        };
        let card_bounds = |point| Rect::from_min_size(point, super::CARD_SIZE);
        let mut grouped = HashSet::new();
        let mut placements = Vec::new();
        for group in &self.layout.folders {
            let mut indices: Vec<_> = group
                .members
                .iter()
                .filter_map(|id| self.by_id.get(id).copied())
                .collect();
            indices.sort_unstable();
            if indices.is_empty() {
                continue;
            }
            grouped.extend(indices.iter().copied());
            let group_moved = indices
                .iter()
                .any(|&index| moved(&self.layout.cards[index]));
            let mut cards: Vec<_> = indices
                .iter()
                .map(|&index| (index, self.layout.cards[index].point.into()))
                .collect();
            if group.import_category.is_some()
                && ((pack_imports && group.members.iter().any(|id| affected.contains(id)))
                    || (repair
                        && cards.iter().enumerate().any(|(i, &(_, point))| {
                            cards[..i].iter().any(|&(_, earlier)| {
                                card_bounds(point).intersects(card_bounds(earlier))
                            })
                        })))
            {
                let anchor = cards[0].1;
                let cols = (cards.len() as f32).sqrt().ceil().clamp(1., 4.) as usize;
                for (n, (_, p)) in cards.iter_mut().enumerate() {
                    *p = anchor
                        + vec2(
                            (n % cols) as f32 * super::CELL.x,
                            (n / cols) as f32 * super::CELL.y,
                        );
                }
            } else if repair {
                let mut stationary = Vec::new();
                for (_, point) in &mut cards {
                    let bounds = card_bounds(*point);
                    let delta = clearance(&[bounds], &stationary);
                    *point += delta;
                    stationary.push(bounds.translate(delta));
                }
            } else if dragging && group_moved {
                let mut stationary = Vec::new();
                let mut moving = Vec::new();
                for (index, &(card_index, point)) in cards.iter().enumerate() {
                    if moved(&self.layout.cards[card_index]) {
                        moving.push((index, card_bounds(point)));
                    } else {
                        stationary.push(card_bounds(point));
                    }
                }
                if !stationary.is_empty() {
                    let bounds: Vec<_> = moving.iter().map(|&(_, bounds)| bounds).collect();
                    let delta = clearance(&bounds, &stationary);
                    for (index, _) in moving {
                        cards[index].1 += delta;
                    }
                }
            }
            // Reserve expanded bounds and the largest zoom-dependent header.
            let mut bounds = cards
                .iter()
                .fold(Rect::NOTHING, |rect, &(_, point)| {
                    rect.union(card_bounds(point))
                })
                .expand(GROUP_PADDING);
            bounds.min.y -= MAX_HEADER_HEIGHT;
            placements.push(Placement {
                cards,
                bounds,
                moved: group_moved,
            });
        }
        for (index, card) in self.layout.cards.iter().enumerate() {
            if !grouped.contains(&index) {
                placements.push(Placement {
                    cards: vec![(index, card.point.into())],
                    bounds: card_bounds(card.point.into()),
                    moved: moved(card),
                });
            }
        }

        let mut occupied: Vec<_> = self.layout.folders.iter()
            .filter(|group| group.members.is_empty())
            .filter_map(|group| group.anchor.map(|point| Rect::from_min_size(point.into(), EMPTY_SIZE)))
            .collect();
        let mut moves = Vec::new();
        let mut place = |placement: Placement, delta: Vec2| {
            for (index, point) in placement.cards {
                let card = &mut self.layout.cards[index];
                let next = (point + delta).into();
                if card.point != next {
                    moves.push((card.id, card.point, next));
                    card.point = next;
                }
            }
        };
        let mut pending = Vec::new();
        for placement in placements {
            if placement.moved && !repair {
                pending.push(placement);
            } else {
                let delta = if repair {
                    clearance(&[placement.bounds], &occupied)
                } else {
                    Vec2::ZERO
                };
                occupied.push(placement.bounds.translate(delta));
                place(placement, delta);
            }
        }
        let bounds: Vec<_> = pending.iter().map(|item| item.bounds).collect();
        // Keep a drag selection together if its members still fit together.
        if dragging
            && !bounds
                .iter()
                .enumerate()
                .any(|(i, &rect)| bounds[..i].iter().any(|&other| overlaps(rect, other)))
        {
            let delta = clearance(&bounds, &occupied);
            for placement in pending {
                place(placement, delta);
            }
        } else {
            for placement in pending {
                let delta = clearance(&[placement.bounds], &occupied);
                occupied.push(placement.bounds.translate(delta));
                place(placement, delta);
            }
        }
        moves
    }

    pub(super) fn cancel_move(&mut self, ctx: &egui::Context) {
        if let Some(start) = self.move_start.take() {
            for card in &mut self.layout.cards {
                if let Some(point) = start.get(&card.id) {
                    card.point = *point;
                }
            }
            if let Some((index, point)) = self.empty_drag_start.take()
                && let Some(group) = self.layout.folders.get_mut(index) { group.anchor = Some(point); }
            self.clear_drag();
            ctx.stop_dragging();
            self.mark_dirty(ctx);
        }
    }

    pub(super) fn transfer_cards(
        &mut self,
        ids: &HashSet<u64>,
        destination: Option<usize>,
        ctx: &egui::Context,
    ) {
        let before = self.layout.folders.clone();
        let changed = ids
            .iter()
            .any(|id| before.iter().position(|group| group.members.contains(id)) != destination);
        if !changed {
            self.finish_move();
            return;
        }
        let from_menu = self.move_start.is_none();
        self.start_move();
        // Menu transfers have no drop point. Start below the destination's last row.
        if let Some(index) = destination && (from_menu || before[index].members.is_empty()) {
            let bounds = |members: &HashSet<u64>| {
                members
                    .iter()
                    .filter_map(|id| self.by_id.get(id))
                    .map(|&i| {
                        Rect::from_min_size(self.layout.cards[i].point.into(), super::CARD_SIZE)
                    })
                    .fold(Rect::NOTHING, Rect::union)
            };
            let target = bounds(&before[index].members);
            let point = if target.is_positive() {
                Some(target.left_bottom() + vec2(0., CANVAS_GAP))
            } else {
                before[index].anchor.map(|p| egui::Pos2::from(p) + vec2(GROUP_PADDING, MAX_HEADER_HEIGHT + GROUP_PADDING))
            };
            if let Some(point) = point {
                let delta = point - bounds(ids).min;
                for id in ids {
                    let card = &mut self.layout.cards[self.by_id[id]];
                    card.point = (Vec2::from(card.point) + delta).into();
                }
            }
        }
        for (index, group) in self.layout.folders.iter_mut().enumerate() {
            if Some(index) == destination {
                group.members.extend(ids);
                group.expanded = true;
            } else {
                group.members.retain(|id| !ids.contains(id));
            }
        }
        self.layout
            .folders
            .retain(|group| group.anchor.is_some() || !group.members.is_empty() || self.layout.visibility.keeps_group(group.hidden_key));
        self.card_drag = Some(ids.clone());
        self.separate_canvas_items(&[], false, false);
        self.clear_drag();
        let start = self.move_start.take().unwrap();
        let moves = self
            .layout
            .cards
            .iter()
            .filter_map(|card| {
                let old = *start.get(&card.id)?;
                (old != card.point).then_some((card.id, old, card.point))
            })
            .collect();
        self.history
            .group_moves(&before, &self.layout.folders, moves);
        self.mark_edited(ctx);
    }

    pub(super) fn move_dragged_group(&mut self, ui: &egui::Ui, dragged: egui::Id, delta: Vec2) {
        let Some((index, _)) = self
            .layout
            .folders
            .iter()
            .enumerate()
            .find(|(index, _)| ui.id().with(("canvas-group", index)) == dragged)
        else {
            return;
        };
        self.start_move();
        self.drag_widget = Some(dragged);
        let group = &mut self.layout.folders[index];
        if group.members.is_empty() && let Some(point) = &mut group.anchor {
            self.empty_drag_start.get_or_insert((index, *point));
            *point = (Vec2::from(*point) + delta).into();
        }
        for id in &self.layout.folders[index].members {
            if let Some(&index) = self.by_id.get(id) {
                let card = &mut self.layout.cards[index];
                card.point = (Vec2::from(card.point) + delta).into();
            }
        }
        self.camera = None;
        self.mark_edited(ui.ctx());
    }
    pub(super) fn group_name_error(&self, index: usize, name: &str) -> Option<&'static str> {
        let name = name.trim();
        if name.is_empty() {
            return Some("Enter a group name.");
        }
        if name.chars().count() > 80 || name.chars().any(char::is_control) {
            return Some("Use up to 80 printable characters.");
        }
        if self
            .layout
            .folders
            .iter()
            .enumerate()
            .any(|(i, g)| i != index && g.name.eq_ignore_ascii_case(name))
        {
            return Some("A group already has this name.");
        }
        None
    }

    pub(super) fn set_group_name(&mut self, index: usize, name: &str, ctx: &egui::Context) {
        let name = name.trim();
        if self.group_name_error(index, name).is_some() || self.layout.folders[index].name == name {
            return;
        }
        let before = self.layout.folders.clone();
        if self.inspected_group_index() == Some(index) {
            self.inspected_group = Some((index, name.into()));
        }
        let group = &mut self.layout.folders[index];
        group.name = name.into();
        group.import_category = None;
        self.history.groups(&before, &self.layout.folders);
        self.mark_edited(ctx);
    }

    pub(super) fn add_empty_group(&mut self, point: [f32; 2], ctx: &egui::Context) {
        let before = self.layout.folders.clone();
        let world = |c: &Card| Rect::from_min_size(c.point.into(), super::CARD_SIZE);
        let mut occupied: Vec<_> = self
            .group_bounds(1., egui::Pos2::ZERO, world)
            .into_iter()
            .map(|b| b.frame)
            .filter(Rect::is_positive)
            .collect();
        occupied.extend(self.layout.cards.iter().map(world));
        let bounds = Rect::from_min_size(point.into(), EMPTY_SIZE);
        let anchor = (bounds.min + clearance(&[bounds], &occupied)).into();
        let name = self.next_group_name();
        self.layout.folders.push(super::storage::VirtualFolder {
            name,
            anchor: Some(anchor),
            expanded: true,
            ..Default::default()
        });
        self.history.groups(&before, &self.layout.folders);
        self.mark_edited(ctx);
    }

    fn next_group_name(&self) -> String {
        (1..)
            .map(|n| format!("Group {n}"))
            .find(|name| {
                self.layout
                    .folders
                    .iter()
                    .all(|group| !group.name.eq_ignore_ascii_case(name))
            })
            .unwrap()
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
            .retain(|group| group.anchor.is_some() || !group.members.is_empty() || self.layout.visibility.keeps_group(group.hidden_key));
        let name = self.next_group_name();
        let affected: Vec<_> = members.iter().copied().collect();
        self.layout.folders.push(super::storage::VirtualFolder {
            anchor: None,
            hidden_key: None,
            import_category: None,
            name,
            expanded: true,
            members,
        });
        let moves = self.separate_canvas_items(&affected, false, false);
        self.history
            .group_moves(&before, &self.layout.folders, moves);
        self.mark_edited(ctx);
    }

    pub(super) fn group_imports(&mut self, ctx: &egui::Context, ids: &[u64]) {
        if ids.is_empty() {
            return;
        }
        let before = self.layout.folders.clone();
        if self.assign_types(ids) {
            let moves = self.separate_canvas_items(ids, true, false);
            self.history.group_moves(&before, &self.layout.folders, moves);
            self.mark_edited(ctx);
        }
    }

    fn assign_types(&mut self, ids: &[u64]) -> bool {
        let mut grouped: HashSet<_> = self
            .layout
            .folders
            .iter()
            .flat_map(|group| group.members.iter().copied())
            .collect();
        let mut changed = false;
        for id in ids.iter().copied() {
            let Some(card) = self.by_id.get(&id).map(|index| &self.layout.cards[*index]) else {
                continue;
            };
            if !grouped.insert(id) {
                continue;
            }
            let category = super::storage::group_type(&card.path);
            if let Some(group) = self
                .layout
                .folders
                .iter_mut()
                .find(|group| group.import_category.as_deref() == Some(category))
            {
                group.members.insert(id);
            } else {
                let name = std::iter::once(category.to_owned())
                    .chain((1..).map(|n| {
                        if n == 1 {
                            format!("{category} (by type)")
                        } else {
                            format!("{category} (by type {n})")
                        }
                    }))
                    .find(|name| {
                        self.layout
                            .folders
                            .iter()
                            .all(|g| !g.name.eq_ignore_ascii_case(name))
                    })
                    .unwrap();
                self.layout.folders.push(super::storage::VirtualFolder {
                    anchor: None,
                    hidden_key: None,
                    name,
                    expanded: true,
                    members: [id].into(),
                    import_category: Some(category.into()),
                });
            }
            changed = true;
        }
        changed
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
        origin: egui::Pos2,
        bounds: impl Fn(&Card) -> Rect,
    ) -> Vec<GroupBounds> {
        let padding = GROUP_PADDING * zoom;
        let height = (40. * zoom).max(23.).min(MAX_HEADER_HEIGHT * zoom);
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
                    if let Some(point) = group.anchor {
                        let top = origin + Vec2::from(point) * zoom;
                        let header = Rect::from_min_size(top, vec2(EMPTY_SIZE.x * zoom, height));
                        let frame = if group.expanded { Rect::from_min_size(top, EMPTY_SIZE * zoom) } else { header };
                        return GroupBounds { frame, header };
                    }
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
        for (index, group) in bounds.iter().enumerate() {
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
                if self.layout.folders[index].members.is_empty() && group.frame.height() > group.header.height() + 28. && group.frame.width() >= 120. {
                    let body = Rect::from_min_max(group.header.left_bottom(), group.frame.max);
                    painter.text(body.center(), egui::Align2::CENTER_CENTER, "Drop files here",
                        egui::FontId::proportional(13.), theme.muted);
                }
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
        wire_button: bool,
    ) {
        let mut changed = false;
        let mut remove = None;
        let mut inspect = None;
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
            handle.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &group.name));
            if !reserved_drag && handle.clicked() {
                inspect = Some(index);
            }
            if !reserved_drag && handle.double_clicked() {
                self.rename_group = Some((index, group.name.clone(), true));
            }
            if !wire_button {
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
            }
            let tint = if handle.hovered() || handle.has_focus() || self.inspected_group.as_ref().is_some_and(|(i,n)| *i == index && *n == group.name) { 0.22 } else { 0.12 };
            painter.rect(
                header,
                9,
                theme.card.lerp_to_gamma(theme.focus, tint),
                Stroke::new(1.0_f32, theme.border.lerp_to_gamma(theme.focus, 0.5)),
                StrokeKind::Inside,
            );
            if handle.has_focus() || disclosure.has_focus() {
                let focused = if handle.has_focus() { title } else { toggle };
                painter.rect_stroke(focused.shrink(1.), 7, Stroke::new(2.0_f32, theme.focus), StrokeKind::Inside);
            }
            let painter = &painter.with_clip_rect(header.intersect(painter.clip_rect()));
            if header.height() < 14. { continue; }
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

        if let Some(index) = inspect { self.inspect_group(index); }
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
                let error = active.group_name_error(index, &name);
                if let Some(error) = error { ui.colored_label(self.theme.danger, error); }
                ui.add_space(10.);
                ui.separator();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let save = ui
                        .add_enabled(error.is_none(), design::primary(self.theme, "Save"))
                        .clicked()
                        || (error.is_none()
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
            if index < active.layout.folders.len() {
                active.set_group_name(index, &name, ctx);
            }
        } else if !modal.should_close() {
            active.rename_group = Some((index, name, false));
        }
    }
}

#[test]
fn tidy_canvas_compacts_groups_and_is_one_undoable_edit() -> std::io::Result<()> {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path().join("project");
    std::fs::create_dir(&root)?;
    let ctx = egui::Context::default();
    let mut grid = super::Grid::open(fixture.path().join("data"), &ctx, std::time::Instant::now())?;
    grid.add_project(root.clone(), false, &ctx);

    let active = grid.active.as_mut().unwrap();
    for n in 0..21 {
        let path = std::path::PathBuf::from(format!("file-{n:02}.txt"));
        std::fs::write(root.join(&path), b"fixture")?;
        active.add_file(path, Some([n as f32 * 600., (n % 3) as f32 * 1100.]));
    }
    let ids: Vec<_> = active.layout.cards.iter().map(|card| card.id).collect();
    for (name, members, expanded) in [
        ("Documents", &ids[..2], true),
        ("Images", &ids[2..18], false),
        ("Design", &ids[18..20], true),
    ] {
        active.layout.folders.push(super::storage::VirtualFolder {
            name: name.into(),
            expanded,
            members: members.iter().copied().collect(),
            anchor: None,
            hidden_key: None,
            import_category: None,
        });
    }
    active.layout.wires.push(super::storage::Wire {
        from: ids[0],
        to: ids[18],
        label: "Reference".into(),
    });
    let points = |grid: &super::Grid| {
        grid.active
            .as_ref()
            .unwrap()
            .layout
            .cards
            .iter()
            .map(|card| card.point)
            .collect::<Vec<_>>()
    };
    let before = points(&grid);
    grid.list = true;
    grid.tidy_canvas(&ctx);
    assert!(!grid.list);
    assert!(matches!(grid.fit_target, Some(super::CanvasFit::Project)));
    let after = points(&grid);
    assert_ne!(before, after);
    let active = grid.active.as_mut().unwrap();
    assert!(!active.layout.folders[1].expanded);
    active.layout.folders[1].expanded = true;
    let card_bounds = |card: &Card| Rect::from_min_size(card.point.into(), super::CARD_SIZE);
    let frames = active.group_bounds(1., egui::Pos2::ZERO, card_bounds);
    let loose = card_bounds(active.layout.cards.last().unwrap());
    for (i, group) in active.layout.folders.iter().enumerate() {
        assert_eq!(group.members.len(), [2, 16, 2, 1][i]);
        if i == 3 { assert!(frames[i].frame.contains_rect(loose)); }
        else { assert!(!overlaps(frames[i].frame, loose)); }
        assert!(
            frames[..i]
                .iter()
                .all(|other| !overlaps(frames[i].frame, other.frame))
        );
    }
    assert!(frames[0].frame.width() < 500.);
    assert!(frames[1].frame.height() < 700.);
    assert_eq!(active.layout.wires[0].label, "Reference");

    grid.tidy_canvas(&ctx);
    assert_eq!(points(&grid), after);
    grid.apply_history(false, &ctx);
    assert_eq!(points(&grid), before);
    grid.apply_history(true, &ctx);
    assert_eq!(points(&grid), after);
    grid.flush()?;
    for n in 0..21 {
        assert_eq!(
            std::fs::read(root.join(format!("file-{n:02}.txt")))?,
            b"fixture"
        );
    }
    Ok(())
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
        active.group_bounds(1., egui::Pos2::ZERO, bounds)[0]
            .frame
            .contains_rect(bounds(&active.layout.cards[1]))
    );
    active.layout.folders[0].expanded = false;
    assert_eq!(active.collapsed_groups(), [(ids[0], 0), (ids[1], 0)].into());
    let group = &active.group_bounds(1., egui::Pos2::ZERO, bounds)[0];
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
            active.separate_canvas_items(&[], false, true);
        }
        for z in [0.08, 0.3, 0.55, 1., 2.] {
            let frames = active.group_bounds(z, egui::Pos2::ZERO, |c| {
                Rect::from_min_size(
                    egui::pos2(c.point[0] * z, c.point[1] * z),
                    super::CARD_SIZE * z,
                )
            });
            for (i, f) in frames.iter().enumerate() {
                assert!(frames[..i].iter().all(|o| !o.frame.intersects(f.frame)));
            }
        }
        assert!(active.separate_canvas_items(&[], false, true).is_empty());
    }
    Ok(())
}

#[test]
fn saved_document_frame_repair_and_drag_preserve_nearby_placements() -> std::io::Result<()> {
    use std::{
        fs,
        time::{Duration, Instant},
    };

    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("files");
    fs::create_dir(&root)?;
    for name in ["sheet.xlsx", "letter.docx", "notes.txt"] {
        fs::write(root.join(name), b"")?;
    }
    let ctx = egui::Context::default();
    let data = tmp.path().join("data");
    let mut grid = super::Grid::open(data.clone(), &ctx, Instant::now())?;
    grid.add_project(root, false, &ctx);
    let active = grid.active.as_mut().unwrap();
    active.add_file("sheet.xlsx".into(), Some([280., 215.]));
    active.add_file("letter.docx".into(), Some([120., 195.]));
    active.add_file("notes.txt".into(), Some([120., -100.]));
    let sheet = active.layout.cards[0].id;
    let project = active.project.id.clone();
    active.layout.folders.push(super::storage::VirtualFolder {
        anchor: None,
            hidden_key: None,
        name: "Documents".into(),
        import_category: Some("Documents".into()),
        expanded: true,
        members: [sheet].into(),
    });
    active.mark_dirty(&ctx);
    grid.flush()?;
    drop(grid);

    let mut grid = super::Grid::open(data.clone(), &ctx, Instant::now())?;
    let active = grid.active.as_mut().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !active.scanned && Instant::now() < deadline {
        active.update_files(&ctx);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(active.scanned);
    let letter = active.by_path[std::path::Path::new("letter.docx")];
    let sheet = active.by_id[&sheet];
    let notes = active.by_path[std::path::Path::new("notes.txt")];
    let repaired = active.layout.cards[letter].point;
    assert!(repaired[0] < 120.);
    assert_eq!(active.layout.cards[sheet].point, [280., 215.]);
    assert_eq!(active.layout.cards[notes].point, [120., -100.]);
    let check_spacing = |active: &Active| {
        for zoom in [0.08, 0.3, 0.72, 2.] {
            for size in [super::CARD_SIZE, vec2(super::CARD_SIZE.x, 38.)] {
                let bounds = |card: &Card| {
                    Rect::from_min_size((Vec2::from(card.point) * zoom).to_pos2(), size * zoom)
                };
                let frame = active.group_bounds(zoom, egui::Pos2::ZERO, bounds)[0].frame;
                assert!(!frame.intersects(bounds(&active.layout.cards[letter])));
            }
        }
    };
    check_spacing(active);
    let id = active.layout.cards[letter].id;
    active.start_move();
    active.translate_cards(id, vec2(80., 45.));
    active.finish_move();
    let dropped = active.layout.cards[letter].point;
    assert_ne!(dropped, repaired);
    assert_eq!(active.layout.cards[sheet].point, [280., 215.]);
    check_spacing(active);

    grid.apply_history(false, &ctx);
    assert_eq!(
        grid.active.as_ref().unwrap().layout.cards[letter].point,
        repaired
    );
    grid.apply_history(true, &ctx);
    assert_eq!(
        grid.active.as_ref().unwrap().layout.cards[letter].point,
        dropped
    );
    grid.flush()?;
    let saved: super::Layout =
        super::storage::load(&data.join("layouts").join(format!("{project}.json")))?;
    assert_eq!(saved.cards[letter].point, dropped);
    Ok(())
}
