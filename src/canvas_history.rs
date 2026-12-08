use super::{Active, Card, Grid, Layout, Wire, egui, storage::VirtualFolder};
use std::{collections::VecDeque, path::PathBuf};

const LIMIT: usize = 100;

#[derive(Default)]
pub(super) struct History {
    undo: VecDeque<Action>,
    redo: Vec<Action>,
}

struct Change<T> {
    before: Option<T>,
    after: Option<T>,
}

impl<T> Change<T> {
    fn sides(&self, redo: bool) -> (Option<&T>, Option<&T>) {
        if redo {
            (self.before.as_ref(), self.after.as_ref())
        } else {
            (self.after.as_ref(), self.before.as_ref())
        }
    }
}

#[derive(Default)]
struct Action {
    moves: Vec<(u64, [f32; 2], [f32; 2])>,
    removed_cards: Vec<(usize, Card)>,
    wires: Vec<Change<Wire>>,
    removed_groups: Vec<(usize, VirtualFolder)>,
    added_groups: Vec<(usize, VirtualFolder)>,
    visibility: Vec<(PathBuf, bool, bool)>,
    archive: Option<(super::storage::FileVisibility, super::storage::FileVisibility)>,
    reversed: bool,
}

fn same_group(a: &VirtualFolder, b: &VirtualFolder) -> bool {
    a.anchor == b.anchor && a.hidden_key == b.hidden_key && a.name == b.name && a.members == b.members && a.import_category == b.import_category
}

fn wire_key(wire: &Wire) -> (u64, u64) {
    (wire.from.min(wire.to), wire.from.max(wire.to))
}

impl Action {
    fn groups(&mut self, before: &[VirtualFolder], after: &[VirtualFolder]) {
        for (index, group) in before.iter().enumerate() {
            if !after.iter().any(|other| same_group(group, other)) {
                self.removed_groups.push((index, group.clone()));
            }
        }
        for (index, group) in after.iter().enumerate() {
            if !before.iter().any(|other| same_group(group, other)) {
                self.added_groups.push((index, group.clone()));
            }
        }
    }

    fn apply(&self, active: &mut Active, redo: bool) -> bool {
        let redo = redo != self.reversed;
        let layout = &mut active.layout;
        let (remove_groups, add_groups) = if redo {
            (&self.removed_groups, &self.added_groups)
        } else {
            (&self.added_groups, &self.removed_groups)
        };
        if self.moves.iter().any(|(id, before, after)| {
            active.by_id.get(id).is_none_or(|&index| {
                layout.cards[index].point != *if redo { before } else { after }
            })
        }) || self.removed_cards.iter().any(|(_, card)| {
            if redo {
                active
                    .by_id
                    .get(&card.id)
                    .is_none_or(|&index| layout.cards[index].path != card.path)
            } else {
                active.by_id.contains_key(&card.id) || active.by_path.contains_key(&card.path)
            }
        }) || self.wires.iter().any(|change| {
            let (expected, replacement) = change.sides(redo);
            let key = wire_key(expected.or(replacement).expect("wire change has a value"));
            layout.wires.iter().find(|wire| wire_key(wire) == key) != expected
                || replacement.is_some_and(|wire| {
                    [wire.from, wire.to].into_iter().any(|id| {
                        !active.by_id.contains_key(&id)
                            && (redo || !self.removed_cards.iter().any(|(_, card)| card.id == id))
                    })
                })
        }) || remove_groups
            .iter()
            .any(|(_, group)| !layout.folders.iter().any(|other| same_group(group, other)))
            || add_groups
                .iter()
                .any(|(_, group)| layout.folders.iter().any(|other| same_group(group, other)))
            || self.visibility.iter().any(|(path, restored, before)| {
                let paths = if *restored {
                    &layout.visibility.restored_files
                } else {
                    &layout.visibility.hidden_paths
                };
                paths.contains(path) != if redo { *before } else { !before }
            })
        {
            return false;
        }

        for (id, before, after) in &self.moves {
            layout.cards[active.by_id[id]].point = if redo { *after } else { *before };
        }
        if redo && !self.removed_cards.is_empty() {
            let removed: std::collections::HashSet<_> =
                self.removed_cards.iter().map(|(_, card)| card.id).collect();
            layout.cards.retain(|card| !removed.contains(&card.id));
        } else if !redo {
            for (index, card) in &self.removed_cards {
                let mut card = card.clone();
                card.present = active.project.root.join(&card.path).is_file();
                card.stamp = None;
                layout.cards.insert((*index).min(layout.cards.len()), card);
            }
        }
        for change in &self.wires {
            let (expected, replacement) = change.sides(redo);
            if let Some(expected) = expected {
                let index = layout
                    .wires
                    .iter()
                    .position(|wire| wire == expected)
                    .unwrap();
                if let Some(replacement) = replacement {
                    layout.wires[index] = replacement.clone();
                } else {
                    layout.wires.remove(index);
                }
            } else if let Some(replacement) = replacement {
                layout.wires.push(replacement.clone());
            }
        }
        let expansion: Vec<_> = layout
            .folders
            .iter()
            .filter(|current| {
                remove_groups
                    .iter()
                    .any(|(_, group)| same_group(current, group))
            })
            .map(|group| (group.members.clone(), group.expanded))
            .collect();
        layout.folders.retain(|current| {
            !remove_groups
                .iter()
                .any(|(_, group)| same_group(current, group))
        });
        for (index, group) in add_groups {
            let mut group = group.clone();
            if let Some((_, expanded)) = expansion
                .iter()
                .find(|(members, _)| *members == group.members)
            {
                group.expanded = *expanded;
            }
            layout
                .folders
                .insert((*index).min(layout.folders.len()), group);
        }
        for (path, restored, before) in &self.visibility {
            let paths = if *restored {
                &mut layout.visibility.restored_files
            } else {
                &mut layout.visibility.hidden_paths
            };
            if if redo { !before } else { *before } {
                paths.insert(path.clone());
            } else {
                paths.remove(path);
            }
        }
        if let Some((before, after)) = &self.archive {
            let archive = if redo { after } else { before };
            layout.visibility.hidden_cards.clone_from(&archive.hidden_cards);
            layout.visibility.hidden_wires.clone_from(&archive.hidden_wires);
        }
        if !self.visibility.is_empty() {
            let visibility = &layout.visibility;
            let hidden: std::collections::HashSet<_> = layout.cards.iter()
                .filter(|card| visibility.is_hidden(&card.path))
                .map(|card| card.path.clone()).collect();
            layout.remove_matching(|path| hidden.contains(path));
        }
        true
    }
}

impl History {
    fn push(&mut self, action: Action) {
        if action.moves.is_empty()
            && action.removed_cards.is_empty()
            && action.wires.is_empty()
            && action.removed_groups.is_empty()
            && action.added_groups.is_empty()
            && action.visibility.is_empty()
            && action.archive.is_none()
        {
            return;
        }
        if self.undo.len() == LIMIT {
            self.undo.pop_front();
        }
        self.undo.push_back(action);
        self.redo.clear();
    }


    pub(super) fn groups(&mut self, before: &[VirtualFolder], after: &[VirtualFolder]) {
        self.group_moves(before,after,Vec::new());
    }

    pub(super) fn group_moves(&mut self, before: &[VirtualFolder], after: &[VirtualFolder], moves: Vec<(u64,[f32;2],[f32;2])>) {
        let mut action = Action { moves, ..Default::default() };
        action.groups(before, after);
        self.push(action);
    }

    pub(super) fn wires(&mut self, before: Vec<Wire>, after: Vec<Wire>) {
        self.push(Action {
            wires: before
                .into_iter()
                .map(|wire| Change {
                    before: Some(wire),
                    after: None,
                })
                .chain(after.into_iter().map(|wire| Change {
                    before: None,
                    after: Some(wire),
                }))
                .collect(),
            ..Default::default()
        });
    }

    pub(super) fn rename_wire(&mut self, before: Wire, after: Wire, merge: bool) {
        if merge
            && self.redo.is_empty()
            && let Some(action) = self.undo.back_mut()
            && let [change] = action.wires.as_mut_slice()
            && action.removed_cards.is_empty()
            && change.before.is_some()
            && change.after.as_ref() == Some(&before)
        {
            change.after = Some(after);
            if change.before == change.after {
                self.undo.pop_back();
            }
            return;
        }
        if before != after {
            self.push(Action {
                wires: vec![Change {
                    before: Some(before),
                    after: Some(after),
                }],
                ..Default::default()
            });
        }
    }

    pub(super) fn record_removal(&mut self, before: &Layout, after: &Layout) {
        self.record_visibility(before, after, false);
    }

    pub(super) fn record_restore(&mut self, before: &Layout, after: &Layout) {
        self.record_visibility(after, before, true);
    }

    fn record_visibility(&mut self, before: &Layout, after: &Layout, reversed: bool) {
        let remaining: std::collections::HashSet<_> =
            after.cards.iter().map(|card| card.id).collect();
        let before_points: std::collections::HashMap<_, _> = before.cards.iter()
            .map(|card| (card.id, card.point)).collect();
        let mut action = Action {
            reversed,
            archive: Some((before.visibility.clone(), after.visibility.clone())),
            moves: after.cards.iter().filter_map(|card| {
                let old = *before_points.get(&card.id)?;
                (old != card.point).then_some((card.id, old, card.point))
            }).collect(),
            removed_cards: before
                .cards
                .iter()
                .enumerate()
                .filter(|(_, card)| !remaining.contains(&card.id))
                .map(|(index, card)| (index, card.clone()))
                .collect(),
            wires: before
                .wires
                .iter()
                .filter(|wire| !after.wires.contains(wire))
                .map(|wire| Change {
                    before: Some(wire.clone()),
                    after: None,
                })
                .collect(),
            ..Default::default()
        };
        action.groups(&before.folders, &after.folders);
        for (old, new, restored) in [
            (
                &before.visibility.hidden_paths,
                &after.visibility.hidden_paths,
                false,
            ),
            (
                &before.visibility.restored_files,
                &after.visibility.restored_files,
                true,
            ),
        ] {
            action.visibility.extend(
                old.symmetric_difference(new)
                    .map(|path| (path.clone(), restored, old.contains(path))),
            );
        }
        self.push(action);
    }
}

impl Active {
    pub(super) fn start_move(&mut self) {
        if self.move_start.is_none() {
            self.move_start = Some(
                self.layout
                    .cards
                    .iter()
                    .map(|card| (card.id, card.point))
                    .collect(),
            );
        }
    }

    pub(super) fn clear_drag(&mut self) {
        self.card_drag = None;
        self.drag_widget = None;
        self.drag_cursor = None;
        self.drag_paused = false;
        self.click_to_drop = false;
    }

    pub(super) fn finish_move(&mut self) {
        if self.move_start.is_some() {
            self.separate_canvas_items(&[], false, false);
        }
        self.clear_drag();
        if let Some((index, anchor)) = self.empty_drag_start.take() {
            let mut before = self.layout.folders.clone();
            if let Some(group) = before.get_mut(index) {
                group.anchor = Some(anchor);
                self.history.groups(&before, &self.layout.folders);
            }
        }
        if let Some(start) = self.move_start.take() {
            self.history.push(Action {
                moves: self
                    .layout
                    .cards
                    .iter()
                    .filter_map(|card| {
                        let &before = start.get(&card.id)?;
                        (before != card.point).then_some((card.id, before, card.point))
                    })
                    .collect(),
                ..Default::default()
            });
        }
    }
}

impl Grid {
    pub(super) fn history_available(&self, redo: bool) -> bool {
        self.active.as_ref().is_some_and(|active| {
            active.move_start.is_none()
                && if redo {
                    !active.history.redo.is_empty()
                } else {
                    !active.history.undo.is_empty()
                }
        })
    }

    pub(super) fn apply_history(&mut self, redo: bool, ctx: &egui::Context) {
        if !self.history_available(redo) {
            return;
        }
        let active = self.active.as_mut().unwrap();
        let action = if redo {
            active.history.redo.pop()
        } else {
            active.history.undo.pop_back()
        }
        .unwrap();
        if !action.apply(active, redo) {
            self.status = "Skipped a canvas edit because the affected items changed.".into();
            return;
        }
        let rescan = !action.visibility.is_empty();
        if redo {
            active.history.undo.push_back(action);
        } else {
            active.history.redo.push(action);
        }
        active.reindex();
        active.prune_selection();
        active.fading_wires.clear();
        active.mark_edited(ctx);
        if rescan {
            active.restart_scan(ctx);
        }
        self.quick_preview = None;
        self.status.clear();
    }
}

#[test]
fn history_follows_projects_during_session_and_layout_saves_after_restart() -> std::io::Result<()> {
    use std::{fs, time::Instant};
    let fixture = tempfile::tempdir()?;
    let first = fixture.path().join("first");
    let second = fixture.path().join("second");
    fs::create_dir(&first)?;
    fs::create_dir(&second)?;
    let data = fixture.path().join("data");
    let ctx = egui::Context::default();
    let mut grid = Grid::open(data.clone(), &ctx, Instant::now())?;
    grid.add_project(first.clone(), false, &ctx);
    let active = grid.active.as_mut().unwrap();
    active.add_file("card.txt".into(), Some([10., 20.]));
    let id = active.layout.cards[0].id;
    active.start_move();
    active.translate_cards(id, egui::vec2(12., 0.));
    active.translate_cards(id, egui::vec2(20., 0.));
    active.finish_move();
    active.mark_edited(&ctx);
    grid.add_project(second, false, &ctx);
    assert!(!grid.history_available(false));
    grid.add_project(first, false, &ctx);
    grid.apply_history(false, &ctx);
    assert_eq!(
        grid.active.as_ref().unwrap().layout.cards[0].point,
        [10., 20.]
    );
    assert!(!grid.history_available(false));
    grid.apply_history(true, &ctx);
    grid.flush()?;
    drop(grid);
    let reopened = Grid::open(data, &ctx, Instant::now())?;
    assert_eq!(
        reopened.active.as_ref().unwrap().layout.cards[0].point,
        [42., 20.]
    );
    assert!(!reopened.history_available(false) && !reopened.history_available(true));
    Ok(())
}
