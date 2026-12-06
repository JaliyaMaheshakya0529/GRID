use super::{Active, Grid, Layout, Path, ThumbnailSize, design, egui, preview, storage, vec2};
use std::{collections::HashSet, io};

pub(super) fn identity(path: &Path) -> Option<(u32, u64)> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let file = std::fs::OpenOptions::new()
        .access_mode(0x80)
        .share_mode(7)
        .open(path)
        .ok()?;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(file.as_raw_handle().cast(), &mut info) } == 0 {
        return None;
    }
    let index = ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64;
    (index != 0).then_some((info.dwVolumeSerialNumber, index))
}

impl Active {
    pub(super) fn reconcile_hidden(&mut self, path: &Path) -> bool {
        if self.layout.visibility.hidden_cards.is_empty() { return false; }
        self.reconcile_hidden_id(path,identity(&self.project.root.join(path)))
    }
    pub(super) fn reconcile_hidden_id(&mut self, path: &Path, current: Option<(u32,u64)>) -> bool {
        let vis = &mut self.layout.visibility;
        if vis.hidden_cards.is_empty() {
            return false;
        }
        if let Some(saved) = vis.hidden_cards.get_mut(path) {
            if saved.identity.is_none() {
                saved.identity = current;
                return saved.identity.is_some();
            }
            return false;
        }
        if self.by_path.contains_key(path) {
            return false;
        }
        let Some(id) = current else {
            return false;
        };
        let old = vis
            .hidden_cards
            .iter()
            .find(|(old, saved)| {
                saved.identity == Some(id)
                    && (old.as_os_str().eq_ignore_ascii_case(path.as_os_str())
                        || identity(&self.project.root.join(old)) != Some(id))
            })
            .map(|(path, _)| path.clone());
        let Some(old) = old else { return false };
        let mut saved = vis.hidden_cards.remove(&old).unwrap();
        saved.card.path = path.to_owned();
        vis.hidden_cards.insert(path.to_owned(), saved);
        vis.hidden_paths.remove(&old);
        vis.hide(path.to_owned());
        if vis.forgotten.remove(&old) {
            vis.forgotten.insert(path.to_owned());
        }
        true
    }
}

impl Layout {
    pub(super) fn restore_hidden_item(&mut self, path: &Path, root: &Path) -> Option<u64> {
        self.visibility.forgotten.remove(path);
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
                    identity: identity(&active.project.root.join(&card.path)),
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
        if let Some(saved) = active.layout.visibility.hidden_cards.get(path)
            && let Some(expected) = saved.identity
            && identity(&active.project.root.join(path)) != Some(expected)
        {
            active.restart_scan(ctx);
            return Err(io::Error::other(
                "The file moved or is unavailable. Refreshing hidden items.",
            ));
        }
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
        let mut paths: Vec<_> = active
            .layout
            .visibility
            .hidden_paths
            .difference(&active.layout.visibility.forgotten)
            .collect();
        paths.sort();
        let theme = self.theme;
        let modal = egui::Modal::new(egui::Id::new("hidden-items"))
            .frame(design::dialog_frame(theme))
            .show(ctx, |ui| {
                ui.set_width((ctx.viewport_rect().width() - 56.).clamp(220., 900.));
                let close =
                    design::dialog_header(ui, theme, "Hidden items", "Close hidden items", true);
                let mut restore = None;
                if paths.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(32.);
                        let (icon, _) = ui.allocate_exact_size(vec2(36.,36.), egui::Sense::hover());
                        design::chrome_icon(ui.painter(), icon, design::Icon::File, theme.muted);
                        ui.strong("No hidden items");
                        ui.colored_label(theme.muted, "Files you hide from the canvas appear here.");
                        ui.add_space(32.);
                    });
                    return (close.clicked(), None, None);
                }
                let mut forget = None;
                let width = ui.available_width() - 14.;
                let columns = (width / 185.).floor().max(1.) as usize;
                let cell = (width - (columns - 1) as f32 * ui.spacing().item_spacing.x) / columns as f32;
                egui::ScrollArea::vertical().auto_shrink([false, false])
                    .max_height(ctx.viewport_rect().height() * 0.66)
                    .show_rows(ui, 238., paths.len().div_ceil(columns), |ui, rows| {
                        for row in rows {
                            ui.horizontal_top(|ui| {
                                for path in paths.iter().skip(row * columns).take(columns).copied() {
                                    egui::Frame::new().fill(theme.card).corner_radius(8)
                                        .inner_margin(8).show(ui, |ui| ui.vertical(|ui| {
                                            ui.set_width(cell - 16.);
                                            let full = active.project.root.join(path);
                                            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 90.), egui::Sense::hover());
                                            if let Some(texture) = self.thumbnails.visible(full, ThumbnailSize::Compact) {
                                                preview::paint(ui.painter(), rect, &texture, 1., 0.);
                                            } else {
                                                design::chrome_icon(ui.painter(), rect, design::Icon::File, theme.muted);
                                            }
                                            ui.add(egui::Label::new(path.file_name().unwrap_or(path.as_os_str()).to_string_lossy()).truncate());
                                            ui.add(egui::Label::new(egui::RichText::new(path.display().to_string()).small().color(theme.muted)).truncate());
                                            if ui.add_sized([ui.available_width(), 30.], design::primary(theme, "Unhide")).clicked() {
                                                restore = Some(path.to_owned());
                                            }
                                            if ui.add_sized([ui.available_width(),30.], design::secondary("Remove from list")).on_hover_text("Keep the file on disk and permanently omit it from this list").clicked() {
                                                forget = Some(path.to_owned());
                                            }
                                        }));
                                }
                            });
                        }
                    });
                (close.clicked(), restore, forget)
            });
        self.hidden_items_open = !(modal.inner.0 || modal.should_close());
        if let Some(path) = modal.inner.2
            && let Some(active) = &mut self.active
        {
            active.layout.visibility.forgotten.insert(path);
            active.mark_edited(ctx);
        }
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

#[test]
fn explorer_shell_rename_preserves_hidden_card_live_and_after_reopen() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("project");
    std::fs::create_dir(&root)?;
    let data = temp.path().join("data");
    let ctx = egui::Context::default();
    let open = || Grid::open(data.clone(), &ctx, std::time::Instant::now());
    let original = Path::new("original.txt");
    std::fs::write(root.join(original), "fixture")?;
    let mut grid = open()?;
    grid.add_project(root.clone(), false, &ctx);
    let active = grid.active.as_mut().unwrap();
    active.add_file(original.into(), None);
    let id = active.layout.cards[active.by_path[original]].id;
    grid.set_items_hidden(&HashSet::from([id]), &ctx);
    let shell = std::process::Command::new("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command",
        "$ErrorActionPreference='Stop'; $folder=(New-Object -ComObject Shell.Application).NameSpace($env:GRID_RENAME_FIXTURE); $item=$folder.ParseName('original.txt'); $item.Name='renamed.txt'"])
        .env("GRID_RENAME_FIXTURE", &root).output()?;
    assert!(
        shell.status.success(),
        "{}",
        String::from_utf8_lossy(&shell.stderr)
    );
    let renamed = std::fs::read_dir(&root)?.next().unwrap()?.path();
    let relative = renamed.strip_prefix(&root).unwrap();
    assert_ne!(relative, original);
    let wait = |grid: &mut Grid, path: &Path| {
        let active = grid.active.as_mut().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !active.layout.visibility.hidden_cards.contains_key(path) {
            active.update_files(&ctx);
            assert!(!active.by_path.contains_key(path));
            assert!(std::time::Instant::now() < deadline, "waiting for {path:?}");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    };
    wait(&mut grid, relative);
    let uppercase = root.join(relative.to_string_lossy().to_uppercase());
    std::fs::rename(&renamed, &uppercase)?;
    wait(&mut grid, uppercase.strip_prefix(&root).unwrap());
    grid.flush()?;
    drop(grid);
    let final_path = Path::new("offline.txt");
    std::fs::rename(uppercase, root.join(final_path))?;
    let mut grid = open()?;
    wait(&mut grid, final_path);
    grid.unhide_item(final_path, &ctx)?;
    let active = grid.active.as_ref().unwrap();
    assert_eq!(active.layout.cards.len(), 1);
    assert_eq!(active.layout.cards[0].id, id);
    assert!(active.layout.cards[0].present);
    assert_eq!(active.layout.cards[0].path, final_path);
    Ok(())
}
