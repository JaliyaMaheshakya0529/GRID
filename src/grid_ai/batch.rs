use super::*;
use std::collections::HashSet;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[test]
fn batch_preview_reserves_names_and_undo_retries_occupied_originals() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("project");
    fs::create_dir(&root)?;
    let ctx = egui::Context::default();
    let mut grid = Grid::open(dir.path().join("data"), &ctx, std::time::Instant::now())?;
    grid.add_project(root.clone(), false, &ctx);
    let active = grid.active.as_mut().unwrap();
    let mut rows = Vec::new();
    for (index, name) in ["first.WAV", "second.WAV"].into_iter().enumerate() {
        fs::write(root.join(name), [index as u8])?;
        active.add_file(name.into(), None);
        rows.push(Row {
            user_edited: false,
            item: Item::snapshot(active, active.layout.cards[index].id).unwrap(),
            stem: "field_recording".into(),
            error: None,
            destination: None,
            include: true,
        });
    }
    let mut batch = Batch {
        applied: false,
        rows,
        pending: None,
        finished: 2,
        cancel: Default::default(),
    };
    batch.plan(active);
    assert_eq!(
        batch.rows[1].destination.as_deref(),
        Some(std::ffi::OsStr::new("field_recording (2).WAV"))
    );
    assert!(root.join("first.WAV").is_file());
    grid.apply_batch(batch, &ctx);
    assert_eq!(fs::read(root.join("field_recording (2).WAV"))?, [1]);
    fs::write(root.join("first.WAV"), b"occupied")?;
    grid.undo_renames(&ctx);
    assert_eq!(fs::read(root.join("second.WAV"))?, [1]);
    assert_eq!(fs::read(root.join("first.WAV"))?, b"occupied");
    assert!(grid.can_undo_renames());
    fs::remove_file(root.join("first.WAV"))?;
    grid.undo_renames(&ctx);
    assert_eq!(fs::read(root.join("first.WAV"))?, [0]);
    assert!(!grid.can_undo_renames());
    Ok(())
}

#[test]
fn pending_rename_rows_stay_compact_and_keep_manual_edits() -> io::Result<()> {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path().join("project");
    fs::create_dir(&root)?;
    let ctx = egui::Context::default();
    let mut grid = Grid::open(fixture.path().join("profile"), &ctx, std::time::Instant::now())?;
    grid.add_project(root.clone(), false, &ctx);
    let active = grid.active.as_mut().unwrap();
    let mut rows = Vec::new();
    for name in ["first.png", "second.png", "third.png"] {
        fs::write(root.join(name), b"fixture")?;
        active.add_file(name.into(), None);
        let card = &active.layout.cards[active.by_path[Path::new(name)]];
        rows.push(Row { item: Item::snapshot(active,card.id).unwrap(), stem:"manual".into(),
            include:true, user_edited:true, destination:None, error:None });
    }
    let (tx,rx)=mpsc::channel();
    tx.send((0,Ok(Some("late".into())))).unwrap();
    grid.rename_batch=Some(Batch {rows, pending:Some(rx),finished:0,applied:false,cancel:Default::default()});
    for size in [egui::vec2(750.,460.),egui::vec2(1536.,815.)] {
        for _ in 0..4 {
            let _ = ctx.run(egui::RawInput {screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,size)),..Default::default()},|ctx|grid.batch_rename_dialog(ctx));
        }
        let output=ctx.run(egui::RawInput {screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,size)),..Default::default()},|ctx|grid.batch_rename_dialog(ctx));
        let mut originals = Vec::new();
        let mut inputs = Vec::new();
        for shape in output.shapes {
            if let egui::Shape::Text(t) = shape.shape {
                let label=t.galley.text();
                if label.ends_with(".png") && label!=".png" { originals.push(t.pos.y); }
                if label=="manual" { inputs.push(t.pos.y); }
            }
        }
        assert_eq!(originals.len(),3);
        assert_eq!(inputs.len(),3);
        for (left,right) in originals.iter().zip(inputs) { assert!((left-right).abs()<12.); }
        assert!(originals[2]-originals[0]<140.);
        assert_eq!(grid.rename_batch.as_ref().unwrap().rows[0].stem,"manual");
    }
    Ok(())
}

struct Row {
    user_edited: bool,
    item: Item,
    stem: String,
    include: bool,
    destination: Option<OsString>,
    error: Option<String>,
}

pub(crate) struct UndoRename {
    renamed: Item,
    original: OsString,
}

pub(crate) struct Batch {
    applied: bool,
    rows: Vec<Row>,
    pending: Option<mpsc::Receiver<(usize, io::Result<Option<String>>)>>,
    finished: usize,
    cancel: Arc<AtomicBool>,
}

impl Drop for Batch {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

fn generate(
    items: Vec<PathBuf>,
    client: Arc<Client>,
    cancelled: &AtomicBool,
    mut send: impl FnMut(usize, io::Result<Option<String>>),
) {
    let mut progress = |_| {
        if cancelled.load(Ordering::Acquire) {
            Err(io::ErrorKind::Interrupted.into())
        } else {
            Ok(())
        }
    };
    for (chunk_index, chunk) in items.chunks(4).enumerate() {
        let mut text = Vec::new();
        let mut indices = Vec::new();
        for (offset, path) in chunk.iter().enumerate() {
            if progress(0.).is_err() {
                return;
            }
            let index = chunk_index * 4 + offset;
            match evidence(path, None) {
                Some(Evidence::Text(excerpt)) => {
                    text.push(json!(excerpt));
                    indices.push(index);
                }
                Some(other) => send(index, infer(&client, path, other, &mut progress)),
                None => send(index, Ok(None)),
            }
        }
        if !text.is_empty() {
            match client.complete_many(NAME_PROMPT, &text, &mut progress) {
                Ok(names) => {
                    for (index, name) in indices.into_iter().zip(names) {
                        send(index, Ok(name.and_then(|s| model_stem(&s))));
                    }
                }
                Err(error)
                    if indices.len() > 1
                        && matches!(
                            error.kind(),
                            io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData
                        ) =>
                {
                    for (index, input) in indices.into_iter().zip(text) {
                        if progress(0.).is_err() {
                            return;
                        }
                        send(
                            index,
                            client
                                .complete(NAME_PROMPT, &input, &mut progress)
                                .map(|title| title.and_then(|value| model_stem(&value))),
                        );
                    }
                }
                Err(error) => {
                    for index in indices {
                        send(index, Err(io::Error::new(error.kind(), error.to_string())));
                    }
                }
            }
        }
    }
}

impl Batch {
    fn plan(&mut self, active: &Active) {
        let mut reserved = HashSet::new();
        for row in &mut self.rows {
            row.destination = None;
            if !row.include || row.stem.is_empty() {
                continue;
            }
            for n in 1..=10_000 {
                let Ok(name) = filename(&row.item.path, row.stem.trim(), n) else {
                    break;
                };
                let relative = row.item.relative.with_file_name(&name);
                if relative == row.item.relative {
                    break;
                }
                if !active.by_path.contains_key(&relative)
                    && !active.layout.is_hidden(&relative)
                    && !storage::ignored(&relative, &active.excluded)
                    && !row.item.path.with_file_name(&name).exists()
                    && reserved.insert(relative.to_string_lossy().to_lowercase())
                {
                    row.destination = Some(name);
                    break;
                }
            }
        }
    }

    fn poll(&mut self, active: &Active) {
        let Some(receiver) = &self.pending else {
            return;
        };
        let mut changed = false;
        loop {
            match receiver.try_recv() {
                Ok((index, result)) => {
                    let row = &mut self.rows[index];
                    self.finished += 1;
                    changed = true;
                    if row.user_edited { continue; }
                    match result {
                        Ok(Some(stem)) => {
                            row.stem = stem;
                            row.include = true;
                        }
                        Ok(None) => {
                            row.error =
                                Some("No clear title. Enter a name to include this file.".into())
                        }
                        Err(error) => row.error = Some(error.to_string()),
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.pending = None;
                    break;
                }
            }
        }
        if changed {
            self.plan(active);
        }
    }
}

impl Grid {
    pub(crate) fn begin_batch_rename(&mut self, ctx: &egui::Context) {
        let Some(active) = &self.active else { return };
        let mut rows: Vec<_> = active
            .selection
            .iter()
            .filter_map(|id| Item::snapshot(active, *id))
            .map(|item| Row {
                user_edited: false,
                item,
                stem: String::new(),
                include: false,
                destination: None,
                error: None,
            })
            .collect();
        rows.sort_by(|a, b| a.item.relative.cmp(&b.item.relative));
        if rows.is_empty() {
            self.status = "Select available files to rename.".into();
            return;
        }
        let items = rows.iter().map(|r| r.item.path.clone()).collect();
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = cancel.clone();
        let client = self.ai_runtime.client();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            generate(items, client, &cancelled, |index, result| {
                let _ = tx.send((index, result));
                repaint.request_repaint();
            });
            drop(tx);
            repaint.request_repaint();
        });
        self.rename_batch = Some(Batch {
            applied: false,
            rows,
            pending: Some(rx),
            finished: 0,
            cancel,
        });
    }

    pub(crate) fn batch_rename_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut batch) = self.rename_batch.take() else {
            return;
        };
        let Some(active) = &mut self.active else {
            return;
        };
        batch.poll(active);
        let modal = egui::Modal::new("batch-rename".into())
            .frame(design::dialog_frame(self.theme))
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 56.).clamp(180., 720.));
                if design::dialog_header(
                    ui,
                    self.theme,
                    "Review file names",
                    if batch.applied { "Close rename summary" } else { "Cancel batch rename" },
                    true,
                )
                .clicked()
                {
                    ui.close();
                }
                if batch.applied {
                    ui.label(format!("Renamed {} files.", batch.rows.len()));
                    for row in batch.rows.iter().take(8) {
                        if let Some(name) = &row.destination {
                            ui.label(name.to_string_lossy());
                        }
                    }
                    return ui.horizontal(|ui| {
                        let undo = ui.button("Undo file renames").clicked();
                        if ui.add(design::primary(self.theme, "Done")).clicked() { ui.close(); }
                        undo
                    }).inner;
                }
                let ready = batch.pending.is_none();
                if !ready {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        let label = if batch.finished == 0 { "Preparing suggestions…".to_owned() }
                            else { format!("Reviewed {} of {}", batch.finished, batch.rows.len()) };
                        ui.label(label);
                        if ui.button("Stop suggestions").clicked() {
                            batch.cancel.store(true, Ordering::Release);
                            batch.pending = None;
                        }
                    });
                }
                ui.columns(2, |cols| {
                    cols[0].label(egui::RichText::new("Original name").strong());
                    cols[1].label(egui::RichText::new("Proposed name").strong());
                });
                let mut edited = false;
                egui::ScrollArea::vertical()
                    .max_height((ctx.content_rect().height() * 0.55).max(70.))
                    .show(ui, |ui| {
                        for row in &mut batch.rows {
                            ui.push_id(row.item.id, |ui| {
                                ui.columns(2, |cols| {
                                    cols[0].horizontal(|ui| {
                                        let original = row.item.path.file_name().unwrap_or_default().to_string_lossy();
                                        let include = ui.checkbox(&mut row.include, "");
                                        include.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, row.include, format!("Include {original}")));
                                        if include.on_hover_text("Include this file").changed() {
                                            row.user_edited = true;
                                            edited = true;
                                        }
                                        ui.add(egui::Label::new(original.as_ref()).truncate())
                                            .on_hover_text(row.item.relative.display().to_string());
                                    });
                                    cols[1].horizontal(|ui| {
                                        let extension = row.item.path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
                                        let ext_width = if extension.is_empty() { 0. } else {
                                            ui.painter().layout_no_wrap(extension.clone(), egui::FontId::proportional(self.theme.body_size), self.theme.muted).size().x.min(ui.available_width()*0.33) + 8.
                                        };
                                        let width = (ui.available_width()-ext_width).max(28.);
                                        let field = ui.add_sized([width, 32.], egui::TextEdit::singleline(&mut row.stem).hint_text("Enter name"));
                                        if field.changed() {
                                            row.user_edited = true;
                                            row.include = !row.stem.trim().is_empty();
                                            row.error = None;
                                            edited = true;
                                        }
                                        if !extension.is_empty() { ui.add(egui::Label::new(extension).truncate()); }
                                    });
                                });
                                if let Some(error) = &row.error {
                                    ui.colored_label(self.theme.danger, error);
                                } else if let Some(name) = &row.destination {
                                    if filename(&row.item.path, row.stem.trim(), 1).ok().as_ref() != Some(name) {
                                        ui.weak(format!("Available name: {}", name.to_string_lossy()));
                                    }
                                } else if ready && row.include {
                                    ui.label("Choose a different valid name.");
                                }
                                ui.separator();
                            });
                        }
                    });
                if edited {
                    batch.plan(active);
                }
                let count = batch
                    .rows
                    .iter()
                    .filter(|r| r.destination.is_some())
                    .count();
                ui.horizontal(|ui| {
                    let apply = ui
                        .add_enabled(
                            count > 0,
                            design::primary(self.theme, if count == 1 { "Rename file" } else { "Rename files" }),
                        )
                        .clicked();
                    if ui.add(design::secondary("Cancel")).clicked() {
                        ui.close();
                    }
                    apply
                })
                .inner
            });
        if modal.inner && batch.applied {
            self.undo_renames(ctx);
        } else if modal.inner {
            self.apply_batch(batch, ctx);
        } else if !modal.should_close() {
            if batch.pending.is_some() {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
            self.rename_batch = Some(batch);
        }
    }

    fn apply_batch(&mut self, mut batch: Batch, ctx: &egui::Context) {
        let Some(active) = &mut self.active else {
            return;
        };
        let mut undo = Vec::new();
        let mut failures = 0;
        for row in &mut batch.rows {
            let Some(name) = row.destination.clone() else {
                continue;
            };
            match rename_file(active, &row.item, |_| Ok(name.clone()), true, ctx) {
                Ok(new) => {
                    self.thumbnails.invalidate(&row.item.path);
                    self.thumbnails.invalidate(&new);
                    let mut renamed = row.item.clone();
                    renamed.path = new;
                    renamed.relative.set_file_name(name);
                    undo.push(UndoRename {
                        renamed,
                        original: row.item.relative.file_name().unwrap().to_owned(),
                    });

                }
                Err(error) => {
                    row.error = Some(error.to_string());
                    failures += 1;
                }
            }
        }
        self.status = format!("Renamed {} files. {failures} failed.", undo.len());
        if !undo.is_empty() {
            self.rename_undo
                .entry(active.project.id.clone())
                .or_default()
                .push(undo);
            active.restart_scan(ctx);
            self.status.push_str(" Undo file renames in Edit.");
        }
        if failures == 0 {
            batch.rows.retain(|r| r.destination.is_some());
            if !batch.rows.is_empty() {
                batch.applied = true;
                self.rename_batch = Some(batch);
            }
        } else {
            batch.rows.retain(|row| row.include && row.error.is_some());
            batch.plan(active);
            self.rename_batch = Some(batch);
        }
    }

    pub(crate) fn can_undo_renames(&self) -> bool {
        self.active
            .as_ref()
            .and_then(|a| self.rename_undo.get(&a.project.id))
            .is_some_and(|u| !u.is_empty())
    }

    pub(crate) fn undo_renames(&mut self, ctx: &egui::Context) {
        let Some(active) = &mut self.active else {
            return;
        };
        let Some(history) = self.rename_undo.get_mut(&active.project.id) else {
            return;
        };
        let Some(mut entries) = history.pop() else {
            return;
        };
        let mut failed = Vec::new();
        let mut restored = 0;
        let mut last_error = None;
        while let Some(entry) = entries.pop() {
            match rename_file(
                active,
                &entry.renamed,
                |_| Ok(entry.original.clone()),
                true,
                ctx,
            ) {
                Ok(path) => {
                    self.thumbnails.invalidate(&entry.renamed.path);
                    self.thumbnails.invalidate(&path);
                    restored += 1;
                }
                Err(error) => {
                    last_error = Some(error);
                    failed.push(entry);
                }
            }
        }
        let remaining = failed.len();
        if remaining > 0 {
            failed.reverse();
            history.push(failed);
        }
        active.restart_scan(ctx);
        self.status = format!("Restored {restored} original filenames.");
        if let Some(error) = last_error {
            self.status
                .push_str(&format!(" {} pending. {error}", remaining));
        }
    }
}
