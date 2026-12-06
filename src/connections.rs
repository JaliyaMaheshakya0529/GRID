use eframe::egui::{self, Event, PointerButton, Pos2, Rect, Vec2, vec2};

#[derive(Default)]
pub struct WireGesture {
    drag: Option<Drag>,
}

#[derive(Default)]
pub struct Cutter {
    last: Option<Pos2>,
    start: Pos2,
    moved: bool,
    strokes: Vec<[Pos2; 2]>,
}

pub(super) struct Cut {
    pub active: bool,
    pub commit: bool,
    pub strokes: Vec<[Pos2; 2]>,
}

impl Cutter {
    pub fn in_progress(&self) -> bool {
        self.last.is_some()
    }

    pub fn update(&mut self, events: &[Event], allowed: impl Fn(Pos2) -> bool) -> Cut {
        let mut used = self.last.is_some();
        let mut commit = false;
        for event in events {
            match *event {
                Event::PointerButton {
                    pos,
                    button: PointerButton::Secondary,
                    pressed: true,
                    modifiers,
                } if modifiers.matches_exact(egui::Modifiers::CTRL) && allowed(pos) => {
                    self.last = Some(pos);
                    self.start = pos;
                    self.moved = false;
                    self.strokes.clear();
                    used = true;
                }
                Event::PointerMoved(pos)
                | Event::PointerButton {
                    pos,
                    button: PointerButton::Secondary,
                    pressed: false,
                    ..
                } => {
                    if let Some(last) = self.last {
                        if last != pos && allowed(last) && allowed(pos) {
                            self.strokes.push([last, pos]);
                            self.moved |= pos.distance(self.start) >= 4.0;
                        }
                        if matches!(event, Event::PointerMoved(_)) {
                            self.last = Some(pos);
                        } else {
                            self.last = None;
                            commit = self.moved && allowed(pos);
                            if !commit {
                                self.strokes.clear();
                            }
                        }
                    }
                }
                Event::PointerGone
                | Event::WindowFocused(false)
                | Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    ..
                } => {
                    self.last = None;
                    self.strokes.clear();
                    commit = false;
                }
                _ => {}
            }
        }
        let strokes = if commit {
            std::mem::take(&mut self.strokes)
        } else if self.moved {
            self.strokes.clone()
        } else {
            Vec::new()
        };
        Cut {
            active: used,
            commit,
            strokes,
        }
    }
}

pub fn crosses(points: [Pos2; 4], strokes: &[[Pos2; 2]]) -> bool {
    if strokes.is_empty() {
        return false;
    }
    let curve = egui::epaint::CubicBezierShape::from_points_stroke(
        points,
        false,
        egui::Color32::TRANSPARENT,
        egui::Stroke::NONE,
    );
    let segments = curve.flatten(Some(0.75));
    strokes.iter().any(|&[a, b]| {
        segments.windows(2).any(|pair| {
            let c = pair[0];
            let d = pair[1];
            let cross = |u: Vec2, v: Vec2| u.x * v.y - u.y * v.x;
            let denominator = cross(b - a, d - c);
            if denominator.abs() < f32::EPSILON {
                return false;
            }
            let t = cross(c - a, d - c) / denominator;
            let u = cross(c - a, b - a) / denominator;
            (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u)
        })
    })
}

struct Drag {
    start: Pos2,
    cursor: Pos2,
    source: Option<u64>,
    target: Option<u64>,
    moved: bool,
}

impl WireGesture {
    pub fn in_progress(&self) -> bool {
        self.drag.is_some()
    }

    pub fn cancel(&mut self) {
        self.drag = None;
    }

    pub fn preview(&self) -> Option<(u64, Option<u64>, Pos2)> {
        let drag = self.drag.as_ref()?;
        Some((drag.source?, drag.target, drag.cursor))
    }

    pub fn update(
        &mut self,
        events: &[Event],
        cards: &[(u64, Rect)],
        on_canvas: impl Fn(Pos2) -> bool,
    ) -> (bool, Option<(u64, u64)>) {
        let mut handled = self.drag.is_some();
        let mut connection = None;
        for event in events {
            match *event {
                Event::PointerButton {
                    pos,
                    button: PointerButton::Secondary,
                    pressed: true,
                    modifiers,
                } if modifiers.matches_exact(egui::Modifiers::SHIFT) && on_canvas(pos) => {
                    handled = true;
                    self.drag = Some(Drag {
                        start: pos,
                        cursor: pos,
                        source: cards
                            .iter()
                            .rev()
                            .find(|(_, rect)| rect.contains(pos))
                            .map(|(id, _)| *id),
                        target: None,
                        moved: false,
                    });
                }
                Event::PointerMoved(pos) => {
                    if let Some(drag) = &mut self.drag {
                        if on_canvas(pos) && on_canvas(drag.cursor) {
                            drag.cross_cards(pos, cards);
                        }
                        drag.cursor = pos;
                    }
                }
                Event::PointerButton {
                    pos,
                    button: PointerButton::Secondary,
                    pressed: false,
                    ..
                } => {
                    if let Some(mut drag) = self.drag.take() {
                        if on_canvas(pos) {
                            if on_canvas(drag.cursor) {
                                drag.cross_cards(pos, cards);
                            }
                            connection = drag.source.zip(drag.target);
                        }
                    }
                }
                Event::PointerGone
                | Event::WindowFocused(false)
                | Event::Key {
                    key: egui::Key::Escape,
                    pressed: true,
                    ..
                } => {
                    self.cancel();
                    connection = None;
                }
                _ => {}
            }
        }
        (handled, connection)
    }
}

impl Drag {
    fn cross_cards(&mut self, pos: Pos2, cards: &[(u64, Rect)]) {
        let from = if self.moved { self.cursor } else { self.start };
        self.moved |= pos.distance(self.start) >= 4.0;
        if !self.moved {
            return;
        }
        let mut crossed: Vec<_> = cards
            .iter()
            .filter_map(|(id, rect)| Some((segment_entry(*rect, from, pos)?, *id)))
            .collect();
        crossed.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, id) in crossed {
            match self.source {
                None => self.source = Some(id),
                Some(source) if source != id => self.target = Some(id),
                Some(_) => {}
            }
        }
    }
}

fn segment_entry(rect: Rect, from: Pos2, to: Pos2) -> Option<f32> {
    let delta = to - from;
    let mut enter = 0.0_f32;
    let mut leave = 1.0_f32;
    for (origin, direction, min, max) in [
        (from.x, delta.x, rect.left(), rect.right()),
        (from.y, delta.y, rect.top(), rect.bottom()),
    ] {
        if direction == 0.0 {
            if origin < min || origin > max {
                return None;
            }
            continue;
        }
        let first = (min - origin) / direction;
        let second = (max - origin) / direction;
        enter = enter.max(first.min(second));
        leave = leave.min(first.max(second));
    }
    (enter <= leave).then_some(enter)
}

pub fn curve(from: Rect, to: Rect) -> [Pos2; 4] {
    let delta = to.center() - from.center();
    let scale = from.size().max(to.size()).max(Vec2::splat(1.0));
    let direction = if delta.x.abs() / scale.x >= delta.y.abs() / scale.y {
        vec2(delta.x.signum(), 0.0)
    } else {
        vec2(0.0, delta.y.signum())
    };
    let start = from.center() + direction * from.size() / 2.0;
    let end = to.center() - direction * to.size() / 2.0;
    let bend = (start.distance(end) * 0.43).clamp(20.0, 125.0);
    [start, start + direction * bend, end - direction * bend, end]
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Modifiers, pos2};

    fn button(pos: Pos2, pressed: bool, shift: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Modifiers {
                shift,
                ..Modifiers::NONE
            },
        }
    }

    #[test]
    fn fast_swipe_connects_cards_crossed_between_pointer_events() {
        let cards = [
            (1, Rect::from_min_size(pos2(10.0, 5.0), vec2(20.0, 20.0))),
            (2, Rect::from_min_size(pos2(50.0, 5.0), vec2(20.0, 20.0))),
        ];
        let start = pos2(1.0, 15.0);
        let end = pos2(75.0, 15.0);
        let mut gesture = WireGesture::default();
        let (handled, connected) = gesture.update(
            &[
                button(start, true, true),
                Event::PointerMoved(end),
                button(end, false, false),
            ],
            &cards,
            |_| true,
        );
        assert!(handled);
        assert_eq!(connected, Some((1, 2)));
        assert!(gesture.preview().is_none());
        assert_eq!(
            gesture.update(
                &[button(start, true, false), button(end, false, false)],
                &cards,
                |_| true
            ),
            (false, None)
        );
    }

    #[test]
    fn cutter_tracks_fast_sweeps_and_stops_on_release() {
        let mut cutter = Cutter::default();
        let start = pos2(50., 0.);
        let end = pos2(50., 100.);
        let events = [
            Event::PointerButton {
                pos: start,
                button: PointerButton::Secondary,
                pressed: true,
                modifiers: Modifiers::CTRL,
            },
            button(end, false, false),
            Event::PointerMoved(pos2(150., 100.)),
        ];
        let cut = cutter.update(&events, |_| true);
        assert!(cut.active && cut.commit);
        assert_eq!(cut.strokes, vec![[start, end]]);
        let line = [
            pos2(0., 50.),
            pos2(25., 50.),
            pos2(75., 50.),
            pos2(100., 50.),
        ];
        assert!(crosses(line, &cut.strokes));
        assert!(!crosses(line, &[[pos2(101., 0.), pos2(101., 100.)]]));
        assert!(!cutter.update(&[], |_| true).active);
    }

    #[test]
    fn cutter_previews_until_release_and_discards_when_released_outside() {
        let mut cutter = Cutter::default();
        let start = pos2(20., 30.);
        let end = pos2(30., 50.);
        let inside = |p: Pos2| p.x < 40.;
        let cut = cutter.update(
            &[
                Event::PointerButton {
                    pos: start,
                    button: PointerButton::Secondary,
                    pressed: true,
                    modifiers: Modifiers::CTRL | Modifiers::COMMAND,
                },
                Event::PointerMoved(end),
            ],
            inside,
        );
        assert!(cut.active && !cut.commit);
        assert_eq!(cut.strokes, vec![[start, end]]);
        let cut = cutter.update(&[button(pos2(45., 55.), false, false)], inside);
        assert!(!cut.commit && cut.strokes.is_empty());
    }

    #[test]
    fn wire_endpoints_use_each_of_the_four_card_edges() {
        let card = Rect::from_center_size(Pos2::ZERO, vec2(30.0, 20.0));
        for offset in [
            vec2(60.0, 0.0),
            vec2(-60.0, 0.0),
            vec2(0.0, 60.0),
            vec2(0.0, -60.0),
        ] {
            let other = card.translate(offset);
            let points = curve(card, other);
            let normal = offset.normalized();
            assert_eq!(points[0], card.center() + normal * card.size() / 2.0);
            assert_eq!(points[3], other.center() - normal * card.size() / 2.0);
        }
    }

    #[test]
    fn leaving_the_canvas_on_release_cancels_the_connection() {
        let cards = [
            (1, Rect::from_min_size(pos2(10.0, 5.0), vec2(20.0, 20.0))),
            (2, Rect::from_min_size(pos2(50.0, 5.0), vec2(20.0, 20.0))),
        ];
        let mut gesture = WireGesture::default();
        let (handled, connection) = gesture.update(
            &[
                button(pos2(15.0, 15.0), true, true),
                Event::PointerMoved(pos2(55.0, 15.0)),
                button(pos2(85.0, 15.0), false, true),
            ],
            &cards,
            |point| point.x < 80.0,
        );
        assert!(handled);
        assert_eq!(connection, None);
    }
}
