// Critically damped motion preserves velocity when the user reverses direction.
#[derive(Clone, Default)]
pub(super) struct Motion {
    pub(super) position: f32,
    velocity: f32,
    last: f64,
    target: f32,
}
impl Motion {
    pub fn step(&mut self, now: f64, target: f32, animate: bool) -> f32 {
        let dt =
            (now - self.last).clamp(0., if target != self.target { 0.016 } else { 0.05 }) as f32;
        self.last = now;
        self.target = target;
        if self.position == target && self.velocity == 0. {
            return target;
        }
        let offset = self.position - target;
        let speed = 24.;
        let c = self.velocity + speed * offset;
        let decay = (-speed * dt).exp();
        self.position = (target + (offset + c * dt) * decay).clamp(0., 1.);
        self.velocity = (self.velocity - speed * c * dt) * decay;
        if !animate || ((self.position - target).abs() < 0.0005 && self.velocity.abs() < 0.02) {
            self.position = target;
            self.velocity = 0.;
        }
        self.position
    }
}

use eframe::egui::{self, Context, Id, LayerId, Order, Rect, epaint::ClippedShape};

pub fn ease(ctx: &Context, id: Id, on: bool) -> f32 {
    let now = ctx.input(|i| i.time);
    let animate = ctx.style().animation_time > 0.;
    let target = if on { 1. } else { 0. };
    let t = ctx.data_mut(|d| {
        let m = d.get_temp_mut_or_insert_with(id, || Motion {
            position: target,
            target,
            last: now,
            ..Default::default()
        });
        m.step(now, target, animate)
    });
    if t != target {
        ctx.request_repaint();
    }
    t
}

// Same spring response from rest, normalized to finish at the end of a timed move.
pub fn travel(t: f32) -> f32 {
    let step = |x: f32| 1. - (1. + x) * (-x).exp();
    step(8. * t.clamp(0., 1.)) / step(8.)
}

#[derive(Default)]
pub struct Surfaces(std::collections::HashMap<LayerId, Surface>);
struct Surface {
    rect: Rect,
    motion: Motion,
    shapes: Vec<ClippedShape>,
}

impl Surfaces {
    // Animate only paint. A dismissed menu immediately releases focus and
    // cannot execute another action while its last frame fades away.
    pub fn finish(&mut self, ctx: &Context) {
        if ctx.style().animation_time == 0. {
            self.0.clear();
            return;
        }
        let now = ctx.input(|i| i.time);
        let screen = ctx.content_rect();
        let layers = ctx.memory(|m| {
            m.layer_ids()
                .filter(|l| {
                    matches!(l.order, Order::Middle | Order::Foreground | Order::Tooltip)
                        && l.id != Id::new("file-inspector")
                        && l.id != Id::new("zoom_controls")
                })
                .filter_map(|l| Some((l, m.area_rect(l.id)?)))
                .collect::<Vec<_>>()
        });
        let mut repaint = false;
        ctx.graphics_mut(|g| {
            for (layer, rect) in layers {
                if g.get(layer).is_some_and(|list| !list.is_empty()) {
                    self.0
                        .entry(layer)
                        .or_insert_with(|| Surface {
                            rect,
                            motion: Motion::default(),
                            shapes: vec![],
                        })
                        .rect = rect;
                }
            }
            self.0.retain(|layer, s| {
                let list = g.entry(*layer);
                let live = !list.is_empty();
                let target = if live { 1. } else { 0. };
                let t = s.motion.step(now, target, true);
                if !live && t == 0. {
                    return false;
                }
                repaint |= t != target;
                if live {
                    s.shapes.clear();
                    s.shapes.extend(list.all_entries().cloned());
                    if t == 1. {
                        return true;
                    }
                }
                *list = Default::default();
                let scale = 1. - 0.045 * (1. - t);
                let transform =
                    egui::emath::TSTransform::new(s.rect.center().to_vec2() * (1. - scale), scale);
                for entry in &s.shapes {
                    let mut shape = entry.shape.clone();
                    let mut clip = entry.clip_rect;
                    // Modal dimming covers the entire window at every scale.
                    if !matches!(&shape,egui::Shape::Rect(r) if r.rect.contains_rect(screen)) {
                        shape.transform(transform);
                        if !clip.contains_rect(screen) {
                            clip = transform * clip;
                        }
                    }
                    egui::epaint::shape_transform::adjust_colors(&mut shape, move |c| {
                        if *c != egui::Color32::PLACEHOLDER {
                            *c = c.gamma_multiply(t);
                        }
                    });
                    list.add(clip, shape);
                }
                true
            });
        });
        if repaint {
            ctx.request_repaint();
        }
    }
}

#[test]
fn popup_exit_keeps_paint_only_then_releases_it() {
    let ctx = Context::default();
    let mut surfaces = Surfaces::default();
    for frame in 0..90 {
        let _ = ctx.run(
            egui::RawInput {
                time: Some(frame as f64 / 60.),
                ..Default::default()
            },
            |ctx| {
                if frame < 30 {
                    egui::Modal::new(Id::new("sample")).show(ctx, |ui| ui.label("Sample"));
                }
                surfaces.finish(ctx);
            },
        );
        if frame == 34 {
            assert!(
                surfaces
                    .0
                    .values()
                    .any(|s| s.motion.position > 0. && s.motion.position < 1.)
            );
        }
    }
    assert!(surfaces.0.is_empty());
}
