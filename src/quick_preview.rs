use super::{Grid, ThumbnailSize, design, edit, egui, preview};

use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
    time::{Duration, Instant},
};

const LOADING_NOTICE_DELAY: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
enum DiscardAction {
    ReturnToPreview,
    ClosePreview,
}

pub(super) struct Editor {
    original: String,
    draft: String,
    crlf: bool,
    bom: bool,
    error: String,
    pending_discard: Option<DiscardAction>,
    restore_focus: bool,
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
            pending_discard: None,
            restore_focus: false,
        })
    }

    fn has_changes(&self) -> bool {
        let original = self
            .original
            .strip_prefix('\u{feff}')
            .unwrap_or(&self.original);
        if self.crlf {
            self.draft != original.replace("\r\n", "\n")
        } else {
            self.draft != original
        }
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        if Self::read(path)? != self.original {
            return Err(io::Error::other(
                "The file changed on disk. Copy your edits before reopening it.",
            ));
        }
        let mut file = tempfile::Builder::new()
            .prefix(super::storage::METADATA_TEMP_PREFIX)
            .tempfile_in(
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
            self.preview_loading = None;
            return;
        }
        let toggle = self.preferences.is_none()
            && !self.search
            && self.preview_editor.is_none()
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

        let Some(active) = &self.active else {
            self.preview_loading = None;
            return;
        };
        let present = |id| {
            active
                .by_id
                .get(&id)
                .is_some_and(|&index| active.layout.cards[index].present)
        };
        if toggle {
            if self.quick_preview.is_none() {
                let origin = ctx.memory(|m| m.focused());
                ctx.data_mut(|d| {
                    d.insert_temp(egui::Id::new("preview-origin"), (origin, self.focused_file))
                });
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
            if let Some((Some(origin), file)) =
                ctx.data_mut(|d| d.remove_temp::<(Option<egui::Id>, Option<u64>)>(key))
            {
                ctx.memory_mut(|m| m.request_focus(origin));
                self.focused_file = file.filter(|&id| present(id));
                ctx.request_repaint();
            }
            self.quick_preview = None;
            self.preview_editor = None;
            self.preview_loading = None;
            return;
        };
        let card = &active.layout.cards[active.by_id[&id]];
        let path = active.project.root.join(&card.path);
        let tint = self.app_accents.get(&path);
        let texture = self
            .preview_editor
            .is_none()
            .then(|| {
                self.thumbnails
                    .visible(path.clone(), ThumbnailSize::Preview)
            })
            .flatten();
        let finished = self.thumbnails.is_finished(&path, ThumbnailSize::Preview);
        let waiting = self.preview_editor.is_none() && texture.is_none() && !finished;
        let delayed = if waiting {
            if self
                .preview_loading
                .as_ref()
                .is_none_or(|(loading, _)| loading != &path)
            {
                self.preview_loading = Some((path.clone(), Instant::now()));
            }
            self.preview_loading
                .as_ref()
                .is_some_and(|(_, start)| start.elapsed() >= LOADING_NOTICE_DELAY)
        } else {
            self.preview_loading = None;
            false
        };
        let editable = preview::source_text(&path, &super::storage::extension(&path));
        let mut save = false;
        let mut discard = None;
        let confirmation = self
            .preview_editor
            .as_ref()
            .and_then(|editor| editor.pending_discard);
        let tab = confirmation.and_then(|_| {
            use crate::keyboard::repeating;
            let step = ctx.input_mut(|input| {
                if repeating(input, egui::Modifiers::SHIFT, egui::Key::Tab) {
                    Some(-1)
                } else if repeating(input, egui::Modifiers::NONE, egui::Key::Tab) {
                    Some(1)
                } else {
                    None
                }
            });
            if step.is_some() {
                ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
            }
            step
        });
        let theme = self.theme;
        let viewport = ctx.content_rect().size();
        let bounds = egui::vec2(
            (viewport.x * 0.80).clamp(220., 920.) - 20.,
            ((viewport.y - 116.) * 0.76).clamp(100., 620.),
        );
        let dialog = egui::Modal::new(egui::Id::new("file-quick-preview"))
            .frame(design::dialog_frame(theme))
            .show(ctx, |ui| {
                ui.set_width(bounds.x);
                let close = design::dialog_header(
                    ui,
                    theme,
                    &card.name(),
                    "Close preview",
                    confirmation.is_none(),
                );
                ui.scope(|ui| {
                    if confirmation.is_some() {
                        ui.visuals_mut().disabled_alpha = 1.0;
                        ui.disable();
                    }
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
                                if ui.is_enabled() && std::mem::take(&mut editor.restore_focus) {
                                    response.request_focus();
                                }
                                edit::remember_field(&response);
                            });
                        if !editor.error.is_empty() {
                            ui.colored_label(theme.danger, &editor.error);
                        }
                        ui.horizontal(|ui| {
                            save = ui.add(design::primary(theme, "Save")).clicked()
                                || confirmation.is_none()
                                    && ctx.input_mut(|i| {
                                        crate::keyboard::shortcut(
                                            i,
                                            egui::Modifiers::CTRL,
                                            egui::Key::S,
                                        )
                                    });
                            if ui.button("Discard edits").clicked() {
                                discard = Some(DiscardAction::ReturnToPreview);
                            }
                        });
                        return;
                    }
                    let (rect, _) = ui.allocate_exact_size(bounds, egui::Sense::hover());
                    ui.painter()
                        .rect_filled(rect, 10, theme.background.lerp_to_gamma(tint, 0.07));
                    if let Some(texture) = &texture {
                        preview::paint(ui.painter(), rect.shrink(3.), texture, 1., 1.);
                    } else if finished {
                        design::center_message(
                            theme,
                            ui.painter(),
                            rect,
                            "Preview unavailable",
                            "Open the file in its default app to view it.",
                        );
                    } else if delayed {
                        design::center_message(
                            theme,
                            ui.painter(),
                            rect,
                            "Still loading preview",
                            "Open in app to view the file.",
                        );
                    } else {
                        egui::Spinner::new().paint_at(
                            ui,
                            egui::Rect::from_center_size(
                                rect.center() - egui::vec2(0., 12.),
                                egui::Vec2::splat(26.),
                            ),
                        );
                        ui.painter().text(
                            rect.center() + egui::vec2(0., 16.),
                            egui::Align2::CENTER_CENTER,
                            "Loading preview…",
                            egui::FontId::proportional(theme.body_size),
                            theme.muted,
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
                close.clicked()
            });
        if let Some(action) = confirmation {
            let prompt = egui::Modal::new(egui::Id::new("discard-preview-edits"))
                .frame(design::dialog_frame(theme))
                .backdrop_color(egui::Color32::from_black_alpha(64))
                .show(ctx, |ui| {
                    ui.set_width((viewport.x - 56.).clamp(210., 340.));
                    let close = design::dialog_header(
                        ui,
                        theme,
                        "Discard unsaved edits?",
                        "Close confirmation",
                        true,
                    );
                    ui.colored_label(theme.muted, "Your changes to this file will be lost.");
                    ui.add_space(12.);
                    let (discard, keep) = ui
                        .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let discard = ui.add(design::danger(theme, "Discard changes"));
                            let keep = ui.add(
                                egui::Button::new("Keep editing")
                                    .min_size(egui::vec2(0., discard.rect.height())),
                            );
                            (discard, keep)
                        })
                        .inner;
                    if ui.is_visible() {
                        // The footer is laid out right-to-left. Tab follows its visual order.
                        let controls = [&close, &keep, &discard];
                        let focused = controls.iter().position(|control| control.has_focus());
                        match (focused, tab) {
                            (Some(index), Some(step)) => {
                                let next =
                                    (index as isize + step).rem_euclid(controls.len() as isize);
                                controls[next as usize].request_focus();
                            }
                            (None, _) => keep.request_focus(),
                            _ => {}
                        }
                    }
                    (discard.clicked(), keep.clicked() || close.clicked())
                });
            if prompt.inner.0 {
                self.discard_preview_edits(action);
            } else if prompt.inner.1 || prompt.should_close() {
                if let Some(editor) = &mut self.preview_editor {
                    editor.pending_discard = None;
                    editor.restore_focus = true;
                }
            }
            return;
        }
        if dialog.inner || dialog.should_close() {
            discard = Some(DiscardAction::ClosePreview);
        }
        if let Some(action) = discard {
            if let Some(editor) = &mut self.preview_editor
                && editor.has_changes()
            {
                editor.pending_discard = Some(action);
                ctx.request_repaint();
            } else {
                self.discard_preview_edits(action);
            }
        } else if save {
            if let Some(editor) = &mut self.preview_editor {
                match editor.save(&path) {
                    Ok(()) => {
                        self.thumbnails.invalidate(&path);
                        ctx.request_repaint();
                        self.preview_editor = None;
                    }
                    Err(error) => editor.error = error.to_string(),
                }
            }
        }
    }

    fn discard_preview_edits(&mut self, action: DiscardAction) {
        self.preview_editor = None;
        if matches!(action, DiscardAction::ClosePreview) {
            self.quick_preview = None;
            self.preview_loading = None;
        }
    }
}

#[test]
fn editor_close_confirms_unsaved_changes_and_keeps_the_original_file() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("project");
    fs::create_dir(&root)?;
    let path = root.join("notes.txt");
    let original = "\u{feff}original\r\n";
    fs::write(&path, original)?;
    let ctx = egui::Context::default();
    let mut grid = Grid::open(temp.path().join("data"), &ctx, Instant::now())?;
    grid.add_project(root, false, &ctx);
    let active = grid.active.as_mut().unwrap();
    active.add_file("notes.txt".into(), Some([0., 0.]));
    let id = active.selected;
    grid.quick_preview = id;
    grid.preview_editor = Some(Editor::open(&path)?);
    ctx.style_mut(|style| style.animation_time = 0.);
    let fill = grid.theme.panel;

    let draw = |grid: &mut Grid, events| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                events,
                ..Default::default()
            },
            |ctx| grid.show_quick_preview(ctx),
        )
        .shapes
        .into_iter()
        .flat_map(|shape| match shape.shape {
            egui::Shape::Vec(shapes) => shapes,
            shape => vec![shape],
        })
        .collect::<Vec<_>>()
    };
    let click = |grid: &mut Grid, pos| {
        draw(grid, vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            draw(
                grid,
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
    };
    let close = |grid: &mut Grid| {
        draw(grid, vec![]);
        draw(grid, vec![]);
        let top_right = draw(grid, vec![])
            .into_iter()
            .find_map(|shape| match shape {
                egui::Shape::Rect(rect) if rect.fill == fill && rect.rect.width() > 600. => {
                    Some(rect.rect.right_top())
                }
                _ => None,
            })
            .expect("editor panel");
        click(grid, top_right + egui::vec2(-36., 36.));
    };
    let press = |grid: &mut Grid, key, modifiers| {
        for pressed in [true, false] {
            draw(
                grid,
                vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers,
                }],
            );
        }
    };
    let focused_at = |point| {
        let focused = ctx
            .memory(|memory| memory.focused())
            .expect("keyboard focus");
        assert!(ctx.read_response(focused).unwrap().rect.contains(point));
    };
    let choose = |grid: &mut Grid, label| {
        draw(grid, vec![]);
        draw(grid, vec![]);
        let shapes = draw(grid, vec![]);
        let text_bounds = |label| {
            shapes
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.galley.rect.translate(text.pos.to_vec2()))
                    }
                    _ => None,
                })
                .expect("confirmation text")
        };
        let title = text_bounds("Discard unsaved edits?");
        let message = text_bounds("Your changes to this file will be lost.");
        let keep = text_bounds("Keep editing");
        let discard = text_bounds("Discard changes");
        assert!((title.left() - message.left()).abs() <= 1.0);
        assert!((keep.center().y - discard.center().y).abs() <= 1.0);
        if label == "Keep editing" {
            let confirmation_close = shapes
                .iter()
                .find_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == fill && (350. ..400.).contains(&rect.rect.width()) =>
                    {
                        Some(rect.rect.right_top() + egui::vec2(-36., 36.))
                    }
                    _ => None,
                })
                .expect("confirmation panel");
            focused_at(keep.center());
            for (modifiers, point) in [
                (egui::Modifiers::NONE, discard.center()),
                (egui::Modifiers::NONE, confirmation_close),
                (egui::Modifiers::NONE, keep.center()),
                (egui::Modifiers::SHIFT, confirmation_close),
                (egui::Modifiers::SHIFT, discard.center()),
                (egui::Modifiers::SHIFT, keep.center()),
            ] {
                press(grid, egui::Key::Tab, modifiers);
                focused_at(point);
            }
            press(grid, egui::Key::Enter, egui::Modifiers::NONE);
            draw(grid, vec![]);
            assert!(
                grid.preview_editor
                    .as_ref()
                    .unwrap()
                    .pending_discard
                    .is_none()
            );
            assert!(edit::focused_editor(&ctx).is_some());
            return;
        }
        click(grid, text_bounds(label).center());
    };

    close(&mut grid);
    assert!(grid.quick_preview.is_none());
    grid.quick_preview = id;
    let mut editor = Editor::open(&path)?;
    editor.draft.push_str("unsaved");
    grid.preview_editor = Some(editor);
    close(&mut grid);
    assert!(
        grid.preview_editor
            .as_ref()
            .unwrap()
            .pending_discard
            .is_some()
    );
    choose(&mut grid, "Keep editing");
    let editor = grid.preview_editor.as_ref().unwrap();
    assert!(editor.pending_discard.is_none());
    assert!(editor.draft.ends_with("unsaved"));

    close(&mut grid);
    choose(&mut grid, "Discard changes");
    assert!(grid.preview_editor.is_none());
    assert!(grid.quick_preview.is_none());
    assert_eq!(fs::read_to_string(path)?, original);
    Ok(())
}

#[test]
fn loading_preview_keeps_actions_below_the_preview_area() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("project");
    fs::create_dir(&root)?;
    let file = root.join("empty.txt");
    fs::write(&file, "")?;

    let ctx = egui::Context::default();
    let mut grid = Grid::open(temp.path().join("data"), &ctx, Instant::now())?;
    grid.add_project(root, false, &ctx);
    let active = grid.active.as_mut().unwrap();
    active.add_file("empty.txt".into(), Some([0., 0.]));
    grid.quick_preview = active.selected;

    let paint = |grid: &mut Grid| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 650.),
                )),
                ..Default::default()
            },
            |ctx| grid.show_quick_preview(ctx),
        )
    };
    let check_footer = |output: egui::FullOutput, label| {
        let shapes: Vec<_> = output.shapes.into_iter().map(|shape| shape.shape).collect();
        let preview_bottom = shapes
            .iter()
            .find_map(|shape| match shape {
                egui::Shape::Rect(rect)
                    if rect.rect.height() > 350. && rect.rect.width() == 700. =>
                {
                    Some(rect.rect.bottom())
                }
                _ => None,
            })
            .expect("preview area");
        let text_at = |label| {
            shapes.iter().find_map(|shape| match shape {
                egui::Shape::Text(text) if text.galley.text() == label => Some(text.pos.y),
                _ => None,
            })
        };
        assert!(text_at("Open in app").expect("preview action") > preview_bottom);
        assert_eq!(text_at(label).is_some(), !label.is_empty());
    };

    let _ = paint(&mut grid);
    check_footer(paint(&mut grid), "Loading preview…");
    grid.preview_loading = Some((file.clone(), Instant::now() - LOADING_NOTICE_DELAY));
    check_footer(paint(&mut grid), "Still loading preview");
    grid.thumbnails.submit();

    let deadline = Instant::now() + Duration::from_secs(10);
    while !grid.thumbnails.is_finished(&file, ThumbnailSize::Preview) {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
        grid.thumbnails.begin_frame(&ctx);
    }
    check_footer(paint(&mut grid), "");
    assert!(
        grid.thumbnails
            .visible(file, ThumbnailSize::Preview)
            .is_some()
    );
    Ok(())
}

#[test]
fn saving_in_preview_refreshes_all_text_layouts() -> io::Result<()> {
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("project");
    fs::create_dir(&root)?;
    let file = root.join("notes.txt");
    fs::write(&file, "old")?;
    let ctx = egui::Context::default();
    let mut grid = Grid::open(dir.path().join("data"), &ctx, Instant::now())?;
    grid.add_project(root, false, &ctx);
    let active = grid.active.as_mut().unwrap();
    active.add_file("notes.txt".into(), Some([0., 0.]));
    grid.quick_preview = active.selected;
    let wait = |grid: &mut Grid, size| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            grid.thumbnails.begin_frame(&ctx);
            let texture = grid.thumbnails.visible(file.clone(), size);
            if grid.thumbnails.is_finished(&file, size) {
                return texture.unwrap().size();
            }
            grid.thumbnails.submit();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    wait(&mut grid, ThumbnailSize::Compact);
    let mut editor = Editor::open(&file)?;
    editor.draft = "New text\n\n\tIndented & <escaped>\u{1b}".into();
    grid.preview_editor = Some(editor);
    let _ = ctx.run(
        egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::S,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            }],
            ..Default::default()
        },
        |ctx| grid.show_quick_preview(ctx),
    );
    assert!(grid.preview_editor.is_none());
    assert!(fs::read_to_string(&file)?.starts_with("New text"));
    assert!(!grid.thumbnails.is_finished(&file, ThumbnailSize::Compact));
    for (size, w, h) in [
        (ThumbnailSize::Preview, 1024, 768),
        (ThumbnailSize::Compact, 80, 46),
        (ThumbnailSize::Detailed, 480, 320),
    ] {
        let image = preview::render(&file, w, h).unwrap();
        assert!(image.get_pixel(image.width() - 2, image.height() - 2)[0] > 230);
        assert!(image.pixels().any(|pixel| pixel[0] < 220));
        assert_eq!(
            wait(&mut grid, size),
            [image.width() as usize, image.height() as usize]
        );
    }
    Ok(())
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
fn quick_preview_close_button_is_inset_in_the_dialog_header() -> io::Result<()> {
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
    let pointer = panel.rect.right_top() + egui::vec2(-36., 36.);
    let _ = paint(Some(pointer));
    let hover = paint(Some(pointer))
        .find(|rect| rect.rect.size() == egui::Vec2::splat(34.) && rect.rect.contains(pointer))
        .expect("the hovered close button is painted");
    assert_eq!(
        panel.corner_radius,
        (theme.window_radius.round() as u8).into()
    );
    assert_eq!(
        hover.corner_radius,
        (theme.button_radius.round() as u8).into()
    );
    assert_eq!(hover.rect.top(), panel.rect.top() + 19.0);
    assert_eq!(hover.rect.right(), panel.rect.right() - 19.0);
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
