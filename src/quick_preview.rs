use super::{Grid, ThumbnailSize, design, edit, egui, preview};

impl Grid {
    pub(super) fn show_quick_preview(&mut self, ctx: &egui::Context) {
        if self.deletion.is_some() || self.new_project.is_some() || self.option_search.is_some() {
            self.quick_preview = None;
            return;
        }
        let toggle = (self.quick_preview.is_some()
            || (edit::focused_editor(ctx).is_none()
                && !egui::Popup::is_any_open(ctx)
                && !self.wire_gesture.in_progress()
                && self.export_drag.is_none()
                && self.export_handoff.is_none()))
            && ctx.input_mut(|input| {
                input.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Key {
                            key: egui::Key::Space,
                            pressed: true,
                            repeat: false,
                            ..
                        }
                    )
                }) && input.consume_key(egui::Modifiers::NONE, egui::Key::Space)
            });

        let Some(active) = &self.active else { return };
        let present = |id| {
            active
                .by_id
                .get(&id)
                .is_some_and(|&index| active.layout.cards[index].present)
        };
        if toggle {
            self.quick_preview = if self.quick_preview.is_some() {
                None
            } else {
                self.hovered_file
                    .filter(|&id| present(id))
                    .or_else(|| active.selected.filter(|&id| present(id)))
                    .or_else(|| {
                        active
                            .selection
                            .iter()
                            .copied()
                            .filter(|&id| present(id))
                            .min()
                    })
            };
            ctx.request_repaint();
        }
        let Some(id) = self.quick_preview.filter(|&id| present(id)) else {
            self.quick_preview = None;
            return;
        };
        let card = &active.layout.cards[active.by_id[&id]];
        let path = active.project.root.join(&card.path);
        let tint = self.app_accents.get(&path);
        let texture = self.thumbnails.visible(path, ThumbnailSize::Preview);
        let theme = self.theme;
        let viewport = ctx.content_rect().size();
        let bounds = egui::vec2(
            (viewport.x - 88.).clamp(220., 1040.),
            (viewport.y - 156.).clamp(160., 760.),
        );
        let dialog = egui::Modal::new(egui::Id::new("file-quick-preview"))
            .frame(design::dialog_frame(theme))
            .show(ctx, |ui| {
                ui.set_width(bounds.x);
                let closed = ui
                    .horizontal(|ui| {
                        let name = card.name();
                        ui.add_sized(
                            [(bounds.x - 54.).max(60.), 34.],
                            egui::Label::new(design::heading(theme, &name, 18.)).truncate(),
                        )
                        .on_hover_text(card.path.display().to_string());
                        design::chrome_button(
                            ui,
                            theme,
                            design::Icon::Close,
                            "Close preview (Space)",
                            false,
                            true,
                        )
                        .clicked()
                    })
                    .inner;
                let (rect, _) = ui.allocate_exact_size(bounds, egui::Sense::hover());
                ui.painter()
                    .rect_filled(rect, 10, theme.background.lerp_to_gamma(tint, 0.07));
                if let Some(texture) = &texture {
                    preview::paint(ui.painter(), rect.shrink(8.), texture, 1., 1.);
                } else if self.thumbnails.is_finished(
                    &active.project.root.join(&card.path),
                    ThumbnailSize::Preview,
                ) {
                    design::center_message(
                        theme,
                        ui.painter(),
                        rect,
                        "Preview unavailable",
                        "Open the file in its default app to view it.",
                    );
                } else {
                    ui.put(
                        egui::Rect::from_center_size(rect.center(), egui::vec2(30., 30.)),
                        egui::Spinner::new(),
                    );
                }
                closed
            });
        if dialog.inner || dialog.should_close() {
            self.quick_preview = None;
        }
    }
}

#[test]
fn space_toggles_hovered_or_selected_file_without_repeating() -> std::io::Result<()> {
    use std::{fs, time::Instant};
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("project");
    fs::create_dir(&root)?;
    let ctx = egui::Context::default();
    let mut grid = Grid::open(temp.path().join("data"), &ctx, Instant::now())?;
    grid.add_project(root, false, &ctx);
    let active = grid.active.as_mut().unwrap();
    active.add_file("selected.txt".into(), Some([0., 0.]));
    active.add_file("hovered.txt".into(), None);
    let selected = active.selected.unwrap();
    let hovered = active.layout.cards[1].id;
    grid.hovered_file = Some(hovered);
    let frame = |grid: &mut Grid, pressed, repeat| {
        let _ = ctx.run(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::Space,
                    physical_key: Some(egui::Key::Space),
                    pressed,
                    repeat,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ctx| grid.show_quick_preview(ctx),
        );
    };
    frame(&mut grid, true, false);
    assert_eq!(grid.quick_preview, Some(hovered));
    frame(&mut grid, true, true);
    assert_eq!(grid.quick_preview, Some(hovered));
    frame(&mut grid, false, false);
    frame(&mut grid, true, false);
    assert!(grid.quick_preview.is_none());
    grid.hovered_file = None;
    frame(&mut grid, false, false);
    frame(&mut grid, true, false);
    assert_eq!(grid.quick_preview, Some(selected));
    Ok(())
}
