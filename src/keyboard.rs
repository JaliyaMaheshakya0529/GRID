use super::{Grid, Theme, egui, vec2};
use egui::{Context, Key, Modifiers, Response, Vec2};

// Match the modifiers on the event, even if a modifier was released in the same frame.
pub(super) fn shortcut(input: &mut egui::InputState, modifiers: Modifiers, key: Key) -> bool {
    take_key(input, modifiers, key, false)
}

pub(super) fn repeating(input: &mut egui::InputState, modifiers: Modifiers, key: Key) -> bool {
    take_key(input, modifiers, key, true)
}

fn take_key(
    input: &mut egui::InputState,
    modifiers: Modifiers,
    key: Key,
    repeatable: bool,
) -> bool {
    let mut triggered = false;
    input.events.retain(|event| {
        if let egui::Event::Key {
            key: pressed,
            modifiers: held,
            pressed: true,
            repeat,
            ..
        } = event
            && *pressed == key
            && held.matches_exact(modifiers)
        {
            triggered |= repeatable || !repeat;
            return false;
        }
        true
    });
    triggered
}

pub(super) fn toggle_selection(ctx: &Context) -> bool {
    ctx.input(|i| {
        i.events
            .iter()
            .find_map(|event| match event {
                egui::Event::Key {
                    key: Key::Enter,
                    pressed: true,
                    modifiers,
                    ..
                } => Some(modifiers.ctrl),
                _ => None,
            })
            .unwrap_or(i.modifiers.ctrl)
    })
}

pub(super) fn enter(r: &Response) -> bool {
    r.has_focus() && r.ctx.input(|i| i.key_pressed(Key::Enter))
}

pub(super) fn space(r: &Response) -> bool {
    r.has_focus() && r.ctx.input(|i| i.key_pressed(Key::Space))
}

pub(super) fn activated(r: &Response) -> bool {
    enter(r) || space(r)
}

pub(super) fn paint_focus(ctx: &Context, theme: Theme) {
    if let Some(id) = ctx.memory(|m| m.focused())
        && let Some(hit) = ctx.read_response(id)
        && hit.has_focus()
        && hit.interact_rect.is_positive()
    {
        let painter = ctx.layer_painter(hit.layer_id);
        for (width, color) in [(4.0_f32, theme.panel), (2.5, theme.focus)] {
            painter.rect_stroke(
                hit.interact_rect,
                6,
                egui::Stroke::new(width, color),
                egui::StrokeKind::Inside,
            );
        }
    }
}

#[test]
fn keyboard_reaches_offscreen_files_and_actions() {
    use eframe::App;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    std::fs::create_dir(&root).unwrap();
    let ctx = Context::default();
    let mut grid = Grid::open(dir.path().join("data"), &ctx, std::time::Instant::now()).unwrap();
    grid.add_project(root.clone(), false, &ctx);
    for (name, x) in [("a.txt", 0.), ("b.txt", 5000.)] {
        std::fs::write(root.join(name), name).unwrap();
        grid.active
            .as_mut()
            .unwrap()
            .add_file(name.into(), Some([x, 0.]));
    }
    ctx.style_mut(|s| s.animation_time = 0.);
    let mut frame = eframe::Frame::_new_kittest();
    let mut press = |grid: &mut Grid, key, modifiers| {
        for pressed in [true, false] {
            let output = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        vec2(900., 650.),
                    )),
                    modifiers,
                    events: vec![egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers,
                    }],
                    ..Default::default()
                },
                |ctx| grid.update(ctx, &mut frame),
            );
            if key == Key::F6 && !pressed {
                assert!(output.shapes.iter().any(|s|
                    matches!(&s.shape, egui::Shape::Rect(r) if r.stroke.color == grid.theme.focus)
                ));
            }
        }
    };
    press(&mut grid, Key::F6, Modifiers::NONE);
    press(&mut grid, Key::Home, Modifiers::NONE);
    let first = grid.focused_file.unwrap();
    press(&mut grid, Key::ArrowRight, Modifiers::CTRL);
    let second = grid.focused_file.unwrap();
    assert_ne!(first, second);
    press(&mut grid, Key::L, Modifiers::CTRL);
    assert_eq!(grid.active.as_ref().unwrap().layout.wires.len(), 1);
    press(&mut grid, Key::ArrowDown, Modifiers::SHIFT);
    assert_eq!(grid.active.as_ref().unwrap().layout.cards[1].point[1], 10.);
    press(&mut grid, Key::F10, Modifiers::SHIFT);
    assert!(egui::Popup::is_any_open(&ctx));
    press(&mut grid, Key::Tab, Modifiers::NONE);
    let menu_focus = ctx
        .memory(|m| m.focused())
        .and_then(|id| ctx.read_response(id))
        .unwrap();
    assert_eq!(menu_focus.layer_id.order, egui::Order::Foreground);
    press(&mut grid, Key::Escape, Modifiers::NONE);
    assert_eq!(grid.focused_file, Some(second));
    press(&mut grid, Key::Space, Modifiers::NONE);
    assert_eq!(grid.quick_preview, Some(second));
    press(&mut grid, Key::Escape, Modifiers::NONE);
    assert!(grid.quick_preview.is_none());
    press(&mut grid, Key::Enter, Modifiers::CTRL);
    assert_eq!(grid.active.as_ref().unwrap().selection.len(), 2);
    press(&mut grid, Key::Enter, Modifiers::ALT);
    assert!(ctx.memory(|m| m.focused()).is_some());
    assert!(grid.focused_file.is_none());
    press(&mut grid, Key::F2, Modifiers::NONE);
    assert!(grid.rename_batch.is_some());
    press(&mut grid, Key::Escape, Modifiers::NONE);
    assert!(grid.rename_batch.is_none());
    press(&mut grid, Key::F10, Modifiers::NONE);
    press(&mut grid, Key::Enter, Modifiers::NONE);
    assert!(egui::Popup::is_any_open(&ctx));
    press(&mut grid, Key::Escape, Modifiers::NONE);
    press(&mut grid, Key::K, Modifiers::CTRL | Modifiers::SHIFT);
    assert!(!grid.search);
    press(&mut grid, Key::Comma, Modifiers::CTRL);
    assert!(grid.preferences.is_some());
    press(&mut grid, Key::K, Modifiers::CTRL);
    press(&mut grid, Key::Delete, Modifiers::NONE);
    assert!(!grid.search && grid.deletion.is_none());
    assert_eq!(grid.theme.mode, crate::theme::Mode::Dark);
    press(&mut grid, Key::Tab, Modifiers::NONE);
    press(&mut grid, Key::Enter, Modifiers::NONE);
    assert_eq!(grid.theme.mode, crate::theme::Mode::Light);
    press(&mut grid, Key::Escape, Modifiers::NONE);
    assert!(grid.preferences.is_none());
    press(&mut grid, Key::F6, Modifiers::NONE);
    let reopened = Grid::open(
        dir.path().join("data"),
        &Context::default(),
        std::time::Instant::now(),
    )
    .unwrap();
    assert_eq!(reopened.theme.mode, crate::theme::Mode::Light);
}

impl Grid {
    pub(super) fn keyboard_available(&self, ctx: &Context) -> bool {
        self.canvas_input_available(ctx)
            && !self.wire_gesture.in_progress()
            && !self.cutter.in_progress()
    }

    pub(super) fn canvas_input_available(&self, ctx: &Context) -> bool {
        self.active
            .as_ref()
            .is_none_or(|a| a.rename_group.is_none())
            && self.conflicts.lock().unwrap().is_empty()
            && self.rename_batch.is_none()
            && self.organization.is_none()
            && self.drop_choice.is_none()
            && !self.search
            && self.preferences.is_none()
            && self.quick_preview.is_none()
            && self.deletion.is_none()
            && self.new_project.is_none()
            && self.option_search.is_none()
            && self.export_drag.is_none()
            && self.export_handoff.is_none()
            && self.pending_transition.is_none()
            && self.relink.is_none()
            && !self.hidden_items_open
            && !self.import_history.open
            && !egui::Popup::is_any_open(ctx)
    }

    pub(super) fn keyboard_shortcuts(&mut self, ctx: &Context) {
        // Reserve Ctrl+K in every view. TextEdit otherwise deletes to the end
        // of the paragraph when Find is unavailable, including in the editor.
        let find = ctx.input_mut(|i| {
            let find = shortcut(i, Modifiers::CTRL, Key::K);
            shortcut(i, Modifiers::CTRL | Modifiers::SHIFT, Key::K);
            find
        });
        if super::edit::focused_editor(ctx).is_none() {
            ctx.input_mut(|i| {
                i.events.retain(|event| {
                    if let egui::Event::Key {
                        key: key @ (Key::Enter | Key::Space),
                        pressed: true,
                        repeat,
                        modifiers,
                        ..
                    } = event
                    {
                        return !repeat
                            && (modifiers.matches_exact(Modifiers::NONE)
                                || (*key == Key::Enter
                                    && (modifiers.matches_exact(Modifiers::ALT)
                                        || self.focused_file.is_some() && modifiers.matches_exact(Modifiers::CTRL))));
                    }
                    true
                })
            });
        }
        if !self.keyboard_available(ctx) {
            return;
        }
        if let Some(active) = &mut self.active {
            if active.move_start.is_some() && ctx.input_mut(|i| shortcut(i, Modifiers::NONE, Key::Escape)) {
                active.cancel_move(ctx);
                return;
            }
            let selected = active.selected;
            let details = !active.inspector.hidden;
            let multiple = active.selection.len() > 1;
            if let Some(id) = selected.filter(|id| details && self.editing_name(*id))
                && ctx.input_mut(|i| shortcut(i, Modifiers::NONE, Key::Escape))
            {
                self.cancel_rename(id);
                return;
            }
            if super::edit::focused_editor(ctx).is_none()
                && let Some(id) = self.focused_file.or(selected)
            {
                if ctx.input_mut(|i| shortcut(i, Modifiers::NONE, Key::F2)) {
                    if !multiple { self.select_card(id, false, false); }
                    self.begin_batch_rename(ctx);
                    return;
                }
                if ctx.input_mut(|i| shortcut(i, Modifiers::ALT, Key::Enter)) {
                    self.show_details(id, ctx);
                    return;
                }
            }
        }
        if ctx.input_mut(|i| shortcut(i, Modifiers::CTRL, Key::Comma)) {
            self.open_preferences(ctx);
        } else if self.active.is_some() && find {
            self.search = true;
            self.focus_search = true;
        } else if ctx.input_mut(|i| shortcut(i, Modifiers::CTRL | Modifiers::SHIFT, Key::P)) {
            self.show_option_search();
        } else if ctx.input_mut(|i| shortcut(i, Modifiers::NONE, Key::F6)) {
            if let Some(active) = &self.active {
                self.list = false;
                self.center_on = active
                    .selected
                    .or_else(|| active.layout.cards.first().map(|c| c.id));
            }
        } else if super::edit::focused_editor(ctx).is_none()
            && let Some(id) = self.focused_file
            && let Some(active) = &mut self.active
            && active.by_id.contains_key(&id)
        {
            if ctx.input_mut(|i| shortcut(i, Modifiers::CTRL, Key::L))
                && let Some(from) = active.selected.filter(|&from| from != id)
            {
                active.connect(from, id, ctx);
            }
        }
    }

    pub(super) fn canvas_keys(&mut self, ui: &egui::Ui) {
        let ctx = ui.ctx();
        if !self.keyboard_available(ctx) {
            return;
        }
        let Some(active) = &mut self.active else {
            return;
        };
        let keys = [
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::ArrowUp,
            Key::ArrowDown,
            Key::Home,
            Key::End,
            Key::PageUp,
            Key::PageDown,
        ];
        let Some((key, modifiers)) = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if keys.contains(key) => Some((*key, *modifiers)),
                _ => None,
            })
        }) else {
            return;
        };
        let focused = ctx.memory(|m| m.focused());
        let collapsed = active.collapsed_groups();
        let cards: Vec<_> = active
            .layout
            .cards
            .iter()
            .filter(|card| !collapsed.contains_key(&card.id))
            .collect();
        let current = cards
            .iter()
            .position(|c| focused == Some(ui.id().with(("card", c.id))));
        if current.is_none() && focused.is_some() && focused != Some(ui.id().with("canvas_drag")) {
            return;
        }
        if (modifiers.alt && (modifiers.ctrl || modifiers.shift))
            || ((modifiers.alt || modifiers.shift) && !keys[..4].contains(&key))
        {
            return;
        }
        ctx.input_mut(|i| repeating(i, modifiers, key));
        ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        let direction = match key {
            Key::ArrowLeft => vec2(-1., 0.),
            Key::ArrowRight => vec2(1., 0.),
            Key::ArrowUp => vec2(0., -1.),
            Key::ArrowDown => vec2(0., 1.),
            _ => Vec2::ZERO,
        };
        if modifiers.alt && direction != Vec2::ZERO {
            let pan = Vec2::from(active.layout.pan);
            let zoom = active.layout.zoom.unwrap_or(1.);
            let target =
                active.camera.as_ref().map_or(pan, |camera| camera.to_pan) - direction * 64.;
            if ctx.style().animation_time > 0. {
                active.camera = Some(super::CameraTransition {
                    started: std::time::Instant::now(),
                    from_pan: pan,
                    to_pan: target,
                    from_zoom: zoom,
                    to_zoom: zoom,
                });
            } else {
                active.layout.pan = target.into();
                active.camera = None;
            }
            active.mark_dirty(ctx);
            return;
        }
        if cards.is_empty() {
            return;
        }
        let index = current.unwrap_or(0);
        let id = cards[index].id;
        if modifiers.shift && current.is_some() && direction != Vec2::ZERO {
            active.start_move();
            active.translate_cards(id, direction * if modifiers.ctrl { 1. } else { 10. });
            active.finish_move();
            active.mark_edited(ctx);
            self.center_on = Some(id);
            return;
        }
        let next = match key {
            Key::Home => 0,
            Key::End => cards.len() - 1,
            _ if current.is_none() => 0,
            Key::PageUp => index.saturating_sub(1),
            Key::PageDown => (index + 1).min(cards.len() - 1),
            _ => cards
                .iter()
                .enumerate()
                .filter_map(|(j, card)| {
                    let delta = Vec2::from(card.point) - Vec2::from(cards[index].point);
                    let forward = delta.dot(direction);
                    (forward > 0.).then(|| (j, delta.length_sq() / forward))
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map_or(index, |(j, _)| j),
        };
        let id = cards[next].id;
        if !modifiers.ctrl {
            active.select(id, false);
        }
        self.center_on = Some(id);
    }
}
