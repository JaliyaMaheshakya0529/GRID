use super::{Grid, ThumbnailSize, design, edit, egui, preview};

use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
};

pub(super) struct Editor {
    original: String,
    draft: String,
    crlf: bool,
    bom: bool,
    error: String,
}

impl Editor {
    fn read(path: &Path) -> io::Result<String> {
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(2_097_153)
            .read_to_end(&mut bytes)?;
        if bytes.len() > 2_097_152 || bytes.contains(&0) {
            return Err(io::Error::other(
                "The editor supports UTF-8 text up to 2 MiB.",
            ));
        }
        String::from_utf8(bytes)
            .map_err(|_| io::Error::other("Open this text encoding in the default app."))
    }

    fn open(path: &Path) -> io::Result<Self> {
        let original = Self::read(path)?;
        let crlf = original.contains("\r\n") && !original.replace("\r\n", "").contains('\n');
        let bom = original.starts_with('\u{feff}');
        let content = original.strip_prefix('\u{feff}').unwrap_or(&original);
        let draft = if crlf {
            content.replace("\r\n", "\n")
        } else {
            content.to_owned()
        };
        Ok(Self {
            original,
            draft,
            crlf,
            bom,
            error: String::new(),
        })
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        if Self::read(path)? != self.original {
            return Err(io::Error::other(
                "The file changed on disk. Copy your edits before reopening it.",
            ));
        }
        let mut file = tempfile::NamedTempFile::new_in(
            path.parent()
                .ok_or_else(|| io::Error::other("Missing folder"))?,
        )?;
        if self.bom {
            file.write_all(&[0xef, 0xbb, 0xbf])?;
        }
        if self.crlf {
            file.write_all(self.draft.replace('\n', "\r\n").as_bytes())?;
        } else {
            file.write_all(self.draft.as_bytes())?;
        }
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }
}

impl Grid {
    pub(super) fn show_quick_preview(&mut self, ctx: &egui::Context) {
        if self.deletion.is_some() || self.new_project.is_some() || self.option_search.is_some() {
            self.quick_preview = None;
            self.preview_editor = None;
            return;
        }
        let toggle = self.preview_editor.is_none()
            && (ctx.memory(|m| m.focused()).is_none() || self.focused_file.is_some())
            && (self.quick_preview.is_some()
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
            if self.quick_preview.is_none() {
                let origin = ctx.memory(|m| m.focused());
                ctx.data_mut(|d| d.insert_temp(egui::Id::new("preview-origin"), origin));
            }
            self.quick_preview = if self.quick_preview.is_some() {
                None
            } else {
                self.focused_file
                    .or(self.hovered_file)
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
            let key = egui::Id::new("preview-origin");
            if let Some(origin) = ctx
                .data_mut(|d| d.remove_temp::<Option<egui::Id>>(key))
                .flatten()
            {
                ctx.memory_mut(|m| m.request_focus(origin));
                ctx.request_repaint();
            }
            self.quick_preview = None;
            self.preview_editor = None;
            return;
        };
        let card = &active.layout.cards[active.by_id[&id]];
        let path = active.project.root.join(&card.path);
        let tint = self.app_accents.get(&path);
        let texture = self
            .thumbnails
            .visible(path.clone(), ThumbnailSize::Preview);
        let editable = preview::source_text(&path, &super::storage::extension(&path));
        let mut save = false;
        let theme = self.theme;
        let viewport = ctx.content_rect().size();
        let bounds = egui::vec2(
            (viewport.x * 0.80).clamp(220., 920.),
            ((viewport.y - 116.) * 0.76).clamp(100., 620.),
        );
        let frame = design::dialog_frame(theme)
            .inner_margin(egui::Margin {
                left: 0,
                right: 0,
                top: 0,
                bottom: 4,
            })
            .stroke(egui::Stroke::new(0.75_f32, theme.border));
        let close_radius = egui::CornerRadius {
            ne: frame
                .corner_radius
                .ne
                .saturating_sub(frame.stroke.width.round() as u8),
            ..egui::CornerRadius::ZERO
        };
        let dialog = egui::Modal::new(egui::Id::new("file-quick-preview"))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width(bounds.x);
                ui.spacing_mut().item_spacing.y = 3.;
                let (bar, _) =
                    ui.allocate_exact_size(egui::vec2(bounds.x, 28.), egui::Sense::hover());
                let close = egui::Rect::from_min_max(
                    bar.right_top() - egui::vec2(34., 0.),
                    bar.right_bottom(),
                );
                let enabled = self.preview_editor.is_none();
                let hit = ui
                    .add_enabled_ui(enabled, |ui| {
                        ui.interact(close, ui.id().with("close-preview"), egui::Sense::click())
                    })
                    .inner;
                hit.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, "Close preview")
                });
                design::paint_chrome_button_with_radius(
                    ui,
                    theme,
                    design::Icon::Close,
                    &hit,
                    false,
                    enabled,
                    close_radius,
                );
                if let Some(icon) = self
                    .app_accents
                    .icon(ctx, &super::storage::extension(&path))
                {
                    ui.painter().image(
                        icon.id(),
                        egui::Rect::from_center_size(
                            bar.left_center() + egui::vec2(16., 0.),
                            egui::vec2(18., 18.),
                        ),
                        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
                        egui::Color32::WHITE,
                    );
                }
                let title = design::fit_line(
                    ui.painter(),
                    &card.name(),
                    design::display_font(14.),
                    theme.text,
                    bounds.x - 80.,
                );
                ui.painter()
                    .galley(bar.center() - title.size() / 2., title, theme.text);
                let closed = hit.clicked();
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(10, 5))
                    .show(ui, |ui| {
                        let bounds = egui::vec2(bounds.x - 20., bounds.y);
                        ui.set_width(bounds.x);
                        ui.spacing_mut().item_spacing.y = 6.;
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(card.path.to_string_lossy()).color(theme.muted),
                            )
                            .truncate(),
                        );
                        ui.separator();
                        if let Some(editor) = &mut self.preview_editor {
                            egui::ScrollArea::vertical()
                                .auto_shrink([false, false])
                                .max_height(bounds.y)
                                .min_scrolled_height(bounds.y)
                                .show(ui, |ui| {
                                    let response = ui.add_sized(
                                        [ui.available_width(), bounds.y],
                                        egui::TextEdit::multiline(&mut editor.draft)
                                            .font(egui::TextStyle::Monospace)
                                            .text_color(theme.text)
                                            .hint_text("Start typing…")
                                            .margin(egui::Margin::same(8))
                                            .desired_width(bounds.x)
                                            .desired_rows(12),
                                    );
                                    edit::remember_field(&response);
                                });
                            if !editor.error.is_empty() {
                                ui.colored_label(theme.danger, &editor.error);
                            }
                            ui.horizontal(|ui| {
                                save = ui.add(design::primary(theme, "Save")).clicked()
                                    || ctx.input_mut(|i| {
                                        i.consume_key(egui::Modifiers::CTRL, egui::Key::S)
                                    });
                                if ui.button("Discard edits").clicked() {
                                    self.preview_editor = None;
                                }
                            });
                            return;
                        }
                        let (rect, _) = ui.allocate_exact_size(bounds, egui::Sense::hover());
                        ui.painter().rect_filled(
                            rect,
                            10,
                            theme.background.lerp_to_gamma(tint, 0.07),
                        );
                        if let Some(texture) = &texture {
                            preview::paint(ui.painter(), rect.shrink(3.), texture, 1., 1.);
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
                        ui.separator();
                        ui.horizontal(|ui| {
                            if editable && ui.button("Edit text").clicked() {
                                match Editor::open(&path) {
                                    Ok(editor) => self.preview_editor = Some(editor),
                                    Err(error) => self.status = error.to_string(),
                                }
                            }
                            if ui.button("Open in app").clicked() {
                                if let Err(error) = super::open_file(&path) {
                                    self.status = error;
                                }
                            }
                        });
                    });
                closed
            });
        if save {
            if let Some(editor) = &mut self.preview_editor {
                match editor.save(&path) {
                    Ok(()) => {
                        self.thumbnails.invalidate(&path);
                        self.preview_editor = None;
                    }
                    Err(error) => editor.error = error.to_string(),
                }
            }
        }
        if self.preview_editor.is_none() && (dialog.inner || dialog.should_close()) {
            self.quick_preview = None;
        }
    }
}

#[test]
fn text_save_preserves_bom_and_line_endings_and_detects_external_edits() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("notes.txt");
    fs::write(&path, "\u{feff}hello\r\n")?;
    let mut editor = Editor::open(&path)?;
    editor.draft.push_str("another line\n");
    editor.save(&path)?;
    assert_eq!(
        fs::read_to_string(&path)?,
        "\u{feff}hello\r\nanother line\r\n"
    );
    fs::write(&path, "edited externally")?;
    assert!(editor.save(&path).is_err());
    assert_eq!(fs::read_to_string(&path)?, "edited externally");
    Ok(())
}

#[test]
fn quick_preview_close_button_fills_header_corner() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("project");
    fs::create_dir(&root)?;
    let ctx = egui::Context::default();
    let mut grid = Grid::open(temp.path().join("data"), &ctx, std::time::Instant::now())?;
    grid.add_project(root, false, &ctx);
    let active = grid.active.as_mut().unwrap();
    active.add_file("sample.txt".into(), Some([0., 0.]));
    grid.quick_preview = active.selected;
    ctx.style_mut(|style| style.animation_time = 0.0);
    let theme = grid.theme;

    let mut paint = |pointer: Option<egui::Pos2>| {
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                events: pointer.into_iter().map(egui::Event::PointerMoved).collect(),
                ..Default::default()
            },
            |ctx| grid.show_quick_preview(ctx),
        );
        output
            .shapes
            .into_iter()
            .flat_map(|shape| match shape.shape {
                egui::Shape::Vec(shapes) => shapes,
                shape => vec![shape],
            })
            .filter_map(|shape| match shape {
                egui::Shape::Rect(rect) => Some(rect),
                _ => None,
            })
    };
    let _ = paint(None);
    let panel = paint(None)
        .find(|rect| rect.fill == theme.panel && rect.rect.width() > 600.0)
        .expect("the preview paints its panel");
    let pointer = panel.rect.right_top() + egui::vec2(-20., 14.);
    let _ = paint(Some(pointer));
    let hover = paint(Some(pointer))
        .find(|rect| rect.rect.size() == egui::vec2(34., 28.) && rect.rect.contains(pointer))
        .expect("the hovered close button is painted");
    assert_eq!(
        panel.corner_radius,
        (theme.window_radius.round() as u8).into()
    );
    assert_eq!(
        hover.corner_radius,
        egui::CornerRadius {
            ne: panel.corner_radius.ne.saturating_sub(1),
            ..egui::CornerRadius::ZERO
        }
    );
    assert_eq!(hover.rect.top(), panel.rect.top() + panel.stroke.width);
    assert_eq!(hover.rect.right(), panel.rect.right() - panel.stroke.width);
    assert_eq!(hover.fill, theme.hover);
    Ok(())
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
