use super::{Active, Grid, Layout, Path, ThumbnailSize, design, egui, preview, storage, vec2};
use std::{collections::HashSet, io};

impl Layout {
    pub(super) fn restore_hidden_item(&mut self, path: &Path, root: &Path) -> Option<u64> {
        self.visibility.restore_file(path);
        let saved = self.visibility.hidden_cards.remove(path)?;
        if let Some(card) = self.cards.iter().find(|card| card.path == path) {
            return Some(card.id);
        }
        let mut card = saved.card;
        let id = card.id;
        card.present = root.join(path).is_file();
        card.stamp = None;
        card.search_text = super::Card::search_key(path);
        if let Some(group) = self
            .folders
            .iter_mut()
            .find(|group| saved.group.is_some() && group.hidden_key == saved.group)
        {
            group.members.insert(id);
            group.expanded = true;
        }
        self.next_id = self.next_id.max(id.saturating_add(1));
        self.cards.push(card);
        let visible: HashSet<_> = self.cards.iter().map(|card| card.id).collect();
        self.visibility.hidden_wires.retain(|wire| {
            if visible.contains(&wire.from) && visible.contains(&wire.to) {
                if !self
                    .wires
                    .iter()
                    .any(|existing| existing.other(wire.from) == Some(wire.to))
                {
                    self.wires.push(wire.clone());
                }
                false
            } else {
                true
            }
        });
        Some(id)
    }
}

#[test]
fn hidden_cards_survive_reopen_and_restore_group_and_connections() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let project_root = temp.path().join("project");
    let data = temp.path().join("data");
    std::fs::create_dir(&project_root)?;
    let ctx = egui::Context::default();
    let open = || Grid::open(data.clone(), &ctx, std::time::Instant::now());
    let mut grid = open()?;
    grid.add_project(project_root.clone(), false, &ctx);
    let active = grid.active.as_mut().unwrap();
    let paths = ["first.txt", "second.txt"].map(std::path::PathBuf::from);
    for (index, path) in paths.iter().enumerate() {
        std::fs::write(project_root.join(path), "fixture")?;
        active.add_file(path.clone(), Some([250. * index as f32, 100.]));
    }
    let ids = paths
        .each_ref()
        .map(|path| active.layout.cards[active.by_path[path]].id);
    active.select(ids[0], false);
    active.select(ids[1], true);
    active.group_selection(&ctx, None);
    active.connect(ids[0], ids[1], &ctx);
    let selected = HashSet::from(ids);
    grid.set_items_hidden(&selected, &ctx);
    assert!(grid.active.as_ref().unwrap().layout.cards.is_empty());
    grid.apply_history(false, &ctx);
    assert_eq!(grid.active.as_ref().unwrap().layout.cards.len(), 2);
    grid.apply_history(true, &ctx);
    assert!(grid.active.as_ref().unwrap().layout.cards.is_empty());
    grid.unhide_item(&paths[0], &ctx)?;
    let active = grid.active.as_mut().unwrap();
    active.layout.folders[0].name = "Renamed".into();
    active.mark_edited(&ctx);
    grid.flush()?;
    drop(grid);

    let mut grid = open()?;
    grid.unhide_item(&paths[1], &ctx)?;
    let layout = &grid.active.as_ref().unwrap().layout;
    assert_eq!(layout.folders[0].name, "Renamed");
    assert_eq!(layout.folders[0].members, selected);
    assert_eq!(layout.wires.len(), 1);
    assert!(paths.iter().all(|path| project_root.join(path).is_file()));
    grid.apply_history(false, &ctx);
    assert!(grid.active.as_ref().unwrap().layout.is_hidden(&paths[1]));
    grid.apply_history(true, &ctx);
    assert_eq!(grid.active.as_ref().unwrap().layout.wires.len(), 1);

    grid.set_items_hidden(&HashSet::from([ids[1]]), &ctx);
    let active = grid.active.as_mut().unwrap();
    active.layout.folders.clear();
    let saved = active.layout.visibility.hidden_cards[&paths[1]].card.point;
    active.layout.cards[0].point = saved;
    grid.unhide_item(&paths[1], &ctx)?;
    let active = grid.active.as_mut().unwrap();
    assert!(active.layout.folders.is_empty());
    let rect = |path| {
        egui::Rect::from_min_size(
            active.layout.cards[active.by_path[path]].point.into(),
            super::CARD_SIZE,
        )
    };
    assert!(!rect(&paths[0]).intersects(rect(&paths[1])));

    let legacy = Path::new("legacy.txt");
    std::fs::write(project_root.join(legacy), "legacy fixture")?;
    active.layout.visibility.hide(legacy.to_owned());
    grid.unhide_item(legacy, &ctx)?;
    assert!(grid.active.as_ref().unwrap().by_path.contains_key(legacy));
    grid.apply_history(false, &ctx);
    assert!(grid.active.as_ref().unwrap().layout.is_hidden(legacy));
    Ok(())
}

impl Grid {
    pub(super) fn set_items_hidden(&mut self, ids: &HashSet<u64>, ctx: &egui::Context) {
        let Some(active) = &mut self.active else {
            return;
        };
        let mut layout = active.layout.clone();
        let paths: HashSet<_> = layout
            .cards
            .iter()
            .filter(|card| ids.contains(&card.id))
            .map(|card| card.path.clone())
            .collect();
        if paths.is_empty() {
            return;
        }
        for card in layout.cards.iter().filter(|card| ids.contains(&card.id)) {
            let group = layout
                .folders
                .iter_mut()
                .find(|group| group.members.contains(&card.id))
                .map(|group| {
                    *group.hidden_key.get_or_insert_with(|| {
                        let key = layout.next_id;
                        layout.next_id += 1;
                        key
                    })
                });
            layout.visibility.hide(card.path.clone());
            layout.visibility.hidden_cards.insert(
                card.path.clone(),
                storage::HiddenCard {
                    card: card.clone(),
                    group,
                },
            );
        }
        layout.visibility.hidden_wires.extend(
            layout
                .wires
                .iter()
                .filter(|wire| ids.contains(&wire.from) || ids.contains(&wire.to))
                .cloned(),
        );
        layout.remove_matching(|path| paths.contains(path));
        let path = self
            .data
            .join("layouts")
            .join(format!("{}.json", active.project.id));
        if let Err(error) = storage::save(&path, &layout) {
            self.status = format!("Could not hide items: {error}");
            return;
        }
        active.history.record_removal(&active.layout, &layout);
        active.layout = layout;
        active.dirty_at = None;
        active.activity = true;
        active.refresh_indexes_after_removal(ctx);
        self.quick_preview = None;
        self.wire_gesture.cancel();
    }

    fn unhide_item(&mut self, path: &Path, ctx: &egui::Context) -> io::Result<()> {
        let Some(active) = &mut self.active else {
            return Ok(());
        };
        let before = active.layout.clone();
        let restored = active.restore_import_visibility(path);
        if restored.is_none() && active.project.root.join(path).is_file() {
            active.add_file(path.to_owned(), None);
        }
        if let Some(id) = restored {
            active.separate_canvas_items(&[id], false, false);
        }
        let target = self
            .data
            .join("layouts")
            .join(format!("{}.json", active.project.id));
        if let Err(error) = storage::save(&target, &active.layout) {
            active.layout = before;
            active.reindex();
            return Err(error);
        }
        active.history.record_restore(&before, &active.layout);
        active.dirty_at = None;
        active.activity = true;
        active.restart_scan(ctx);
        Ok(())
    }

    pub(super) fn hidden_items_dialog(&mut self, ctx: &egui::Context) {
        if !self.hidden_items_open {
            return;
        }
        let Some(active) = &self.active else {
            self.hidden_items_open = false;
            return;
        };
        let mut paths: Vec<_> = active.layout.visibility.hidden_paths.iter().collect();
        paths.sort();
        let theme = self.theme;
        let modal = egui::Modal::new(egui::Id::new("hidden-items"))
            .frame(design::dialog_frame(theme))
            .show(ctx, |ui| {
                ui.set_width((ctx.viewport_rect().width() - 56.).clamp(220., 520.));
                let close =
                    design::dialog_header(ui, theme, "Hidden items", "Close hidden items", true);
                let mut restore = None;
                if paths.is_empty() {
                    ui.label("There are no hidden items in this project.");
                }
                egui::ScrollArea::vertical()
                    .max_height(ctx.viewport_rect().height() * 0.58)
                    .show_rows(ui, 68., paths.len(), |ui, rows| {
                        for index in rows {
                            let path = paths[index];
                            let full = active.project.root.join(path);
                            egui::Frame::new()
                                .fill(theme.card)
                                .corner_radius(8)
                                .inner_margin(egui::Margin::same(6))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        let (rect, _) = ui.allocate_exact_size(
                                            vec2(66., 54.),
                                            egui::Sense::hover(),
                                        );
                                        if let Some(texture) =
                                            self.thumbnails.visible(full, ThumbnailSize::Compact)
                                        {
                                            preview::paint(ui.painter(), rect, &texture, 1., 0.);
                                        } else {
                                            design::chrome_icon(
                                                ui.painter(),
                                                rect,
                                                design::Icon::File,
                                                theme.muted,
                                            );
                                        }
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui.add(design::secondary("Unhide")).clicked() {
                                                    restore = Some(path.to_path_buf());
                                                }
                                                ui.with_layout(
                                                    egui::Layout::top_down(egui::Align::Min),
                                                    |ui| {
                                                        let name = path
                                                            .file_name()
                                                            .unwrap_or(path.as_os_str())
                                                            .to_string_lossy();
                                                        ui.add(
                                                            egui::Label::new(name.as_ref())
                                                                .truncate(),
                                                        );
                                                        ui.add(
                                                            egui::Label::new(
                                                                egui::RichText::new(
                                                                    path.display().to_string(),
                                                                )
                                                                .small()
                                                                .color(theme.muted),
                                                            )
                                                            .truncate(),
                                                        );
                                                    },
                                                );
                                            },
                                        );
                                    });
                                });
                        }
                    });
                (close.clicked(), restore)
            });
        self.hidden_items_open = !(modal.inner.0 || modal.should_close());
        if let Some(path) = modal.inner.1
            && let Err(error) = self.unhide_item(&path, ctx)
        {
            self.status = format!("Could not unhide item: {error}");
            self.hidden_items_open = false;
        }
    }
}

impl Active {
    pub(super) fn restore_import_visibility(&mut self, path: &Path) -> Option<u64> {
        let id = self.layout.restore_hidden_item(path, &self.project.root)?;
        self.reindex();
        Some(id)
    }
}
