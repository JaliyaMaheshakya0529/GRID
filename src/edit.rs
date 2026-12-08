use super::{Grid, egui};
use egui::text::{CCursor, CCursorRange};

#[derive(Clone, Copy)]
pub enum Command {
    Copy,
    Cut,
    Paste,
    SelectAll,
    DeselectAll,
}

const COMMANDS: [(Command, &str, &str); 5] = [
    (Command::Copy, "Copy", "Ctrl+C"),
    (Command::Cut, "Cut", "Ctrl+X"),
    (Command::Paste, "Paste", "Ctrl+V"),
    (Command::SelectAll, "Select All", "Ctrl+A"),
    (Command::DeselectAll, "Deselect All", "Esc"),
];

#[derive(Clone)]
enum TextCommand {
    Input(egui::Event),
    SelectAll,
    DeselectAll,
}

fn recent_editor_id() -> egui::Id {
    egui::Id::new("grid-focused-editor")
}

pub fn focused_editor(ctx: &egui::Context) -> Option<egui::Id> {
    let focus = ctx.memory(|memory| memory.focused());
    let (id, frame) = ctx.data(|data| data.get_temp::<(egui::Id, u64)>(recent_editor_id()))?;
    (focus == Some(id) || (focus.is_none() && ctx.cumulative_frame_nr() <= frame + 2)).then_some(id)
}

pub fn prepare_field(ui: &egui::Ui, len: usize) -> egui::Id {
    let id = ui.next_auto_id();
    let ctx = ui.ctx();
    if let Some(command) = ctx.data_mut(|data| {
        let key = id.with("edit-command");
        let pending = data.get_temp::<TextCommand>(key);
        data.remove::<TextCommand>(key);
        pending
    }) {
        ctx.memory_mut(|memory| memory.request_focus(id));
        match command {
            TextCommand::Input(event) => ctx.input_mut(|input| input.events.push(event)),
            TextCommand::SelectAll | TextCommand::DeselectAll => {
                let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
                let caret = state
                    .cursor
                    .char_range()
                    .map_or(len, |range| range.primary.index.min(len));
                let cursor = match command {
                    TextCommand::SelectAll => CCursorRange::two(CCursor::new(0), CCursor::new(len)),
                    _ => CCursorRange::one(CCursor::new(caret)),
                };
                state.cursor.set_char_range(Some(cursor));
                egui::TextEdit::store_state(ctx, id, state);
            }
        }
    }
    id
}

pub fn remember_field(response: &egui::Response) {
    if response.has_focus() {
        let frame = response.ctx.cumulative_frame_nr();
        response
            .ctx
            .data_mut(|data| data.insert_temp(recent_editor_id(), (response.id, frame)));
    }
}

fn set_file_clipboard(paths: &[std::path::PathBuf], moving: bool) -> Result<(), String> {
    use clipboard_win::{Clipboard, raw};
    use std::os::windows::ffi::OsStrExt;
    let _clipboard = Clipboard::new_attempts(10).map_err(|e| e.to_string())?;
    // CF_HDROP contains a DROPFILES header followed by a double-NUL wide path list.
    let mut bytes = vec![0u8; 20];
    bytes[..4].copy_from_slice(&20u32.to_le_bytes());
    bytes[16] = 1;
    for path in paths {
        for unit in path.as_os_str().encode_wide().chain(Some(0)) {
            bytes.extend(unit.to_le_bytes());
        }
    }
    bytes.extend(0u16.to_le_bytes());
    let effect = raw::register_format("Preferred DropEffect")
        .ok_or("Could not register clipboard format")?;
    raw::set(15, &bytes).map_err(|e| e.to_string())?;
    raw::set_without_clear(
        effect.get(),
        &(if moving { 2u32 } else { 1u32 }).to_le_bytes(),
    )
    .map_err(|e| e.to_string())
}

fn read_file_clipboard() -> Result<(Vec<std::path::PathBuf>, bool), String> {
    use clipboard_win::{Clipboard, raw};
    let _clipboard = Clipboard::new_attempts(10).map_err(|e| e.to_string())?;
    let mut paths = Vec::new();
    if !clipboard_win::is_format_avail(15) {
        return Ok((paths, false));
    }
    raw::get_file_list_path(&mut paths).map_err(|e| e.to_string())?;
    let mut bytes = [0; 4];
    let moving = raw::register_format("Preferred DropEffect").is_some_and(|format| {
        raw::get(format.get(), &mut bytes) == Ok(4) && u32::from_le_bytes(bytes) == 2
    });
    Ok((paths, moving))
}

impl Grid {
    fn selection_query(&self) -> Option<String> {
        if self.list {
            (!self.folder_view).then(|| self.file_query.to_lowercase())
        } else {
            Some(String::new())
        }
    }

    pub(super) fn edit_menu(&mut self, ui: &mut egui::Ui, target: Option<egui::Id>) {
        if target.is_none() {
            if self.can_undo_renames() && ui.button("Undo file renames").clicked() {
                self.undo_renames(ui.ctx());
                ui.close();
            }
            for (redo, label, shortcut) in [(false, "Undo", "Ctrl+Z"), (true, "Redo", "Ctrl+Y")] {
                if ui.add_enabled(self.history_available(redo), egui::Button::new(label).shortcut_text(shortcut)).clicked() {
                    ui.close();
                    self.apply_history(redo, ui.ctx());
                }
            }
            ui.separator();
        }
        for (command, label, shortcut) in COMMANDS {
            let enabled = target.is_some()
                || match command {
                    Command::SelectAll => self.selection_query().is_some_and(|query| {
                        self.active.as_ref().is_some_and(|active| {
                            active.layout.cards.iter().any(|card| {
                                card.present
                                    && super::storage::matches_search(&card.search_text, &query)
                            })
                        })
                    }),
                    Command::DeselectAll => self
                        .active
                        .as_ref()
                        .is_some_and(|active| !active.selection.is_empty()),
                    Command::Copy | Command::Cut => self.active.as_ref().is_some_and(|active| {
                        active
                            .selection
                            .iter()
                            .any(|id| active.layout.cards[active.by_id[id]].present)
                    }),
                    Command::Paste => self.active.is_some(),
                };
            if ui
                .add_enabled(enabled, egui::Button::new(label).shortcut_text(shortcut))
                .clicked()
            {
                ui.close();
                self.run_edit(ui.ctx(), command, target);
            }
        }
        ui.separator();
        if ui
            .add(egui::Button::new("Preferences").shortcut_text("Ctrl+,"))
            .clicked()
        {
            ui.close();
            self.open_preferences(ui.ctx());
        }
    }

    pub(super) fn run_edit(
        &mut self,
        ctx: &egui::Context,
        command: Command,
        target: Option<egui::Id>,
    ) {
        if let Some(id) = target {
            let command = match command {
                Command::Copy => TextCommand::Input(egui::Event::Copy),
                Command::Cut => TextCommand::Input(egui::Event::Cut),
                Command::Paste => {
                    match arboard::Clipboard::new().and_then(|mut clipboard| clipboard.get_text()) {
                        Ok(text) => TextCommand::Input(egui::Event::Paste(text)),
                        Err(arboard::Error::ContentNotAvailable) => return,
                        Err(error) => {
                            self.status = format!("Could not read the clipboard: {error}");
                            return;
                        }
                    }
                }
                Command::SelectAll => TextCommand::SelectAll,
                Command::DeselectAll => TextCommand::DeselectAll,
            };
            ctx.data_mut(|data| data.insert_temp(id.with("edit-command"), command));
            ctx.request_repaint();
        } else {
            match command {
                Command::SelectAll => {
                    if let Some(query) = self.selection_query()
                        && let Some(active) = &mut self.active
                    {
                        active.select_all(&query);
                        if !self.list {
                            let collapsed = active.collapsed_groups();
                            active.selection.retain(|id| !collapsed.contains_key(id));
                            active.prune_selection();
                        }
                    }
                }
                Command::DeselectAll => {
                    if let Some(active) = &mut self.active {
                        active.clear_selection();
                    }
                }
                Command::Copy | Command::Cut => {
                    let Some(active) = &self.active else { return };
                    let paths: Vec<_> = active
                        .layout
                        .cards
                        .iter()
                        .filter(|card| card.present && active.selection.contains(&card.id))
                        .map(|card| active.project.root.join(&card.path))
                        .collect();
                    if !paths.is_empty() {
                        match set_file_clipboard(&paths, matches!(command, Command::Cut)) {
                            Ok(()) => {
                                self.cut.clear();
                                if matches!(command, Command::Cut) {
                                    self.cut.extend(paths.iter().cloned());
                                    self.cut_cards = active.layout.cards.iter()
                                        .filter(|c| c.present && active.selection.contains(&c.id))
                                        .map(|c| (active.project.id.clone(),c.id,active.project.root.join(&c.path))).collect();
                                    self.cut_ids = active.layout.cards.iter()
                                        .filter(|c| active.selection.contains(&c.id))
                                        .filter_map(|c| {
                                            let full = active.project.root.join(&c.path);
                                            c.identity.or_else(|| super::hidden_items::identity(&full)).map(|id| (full,id))
                                        }).collect();
                                    self.cut_sequence = sequence();
                                }
                                self.status = format!(
                                    "{} {} file(s).",
                                    if matches!(command, Command::Cut) {
                                        "Cut"
                                    } else {
                                        "Copied"
                                    },
                                    paths.len()
                                )
                            }
                            Err(error) => self.status = format!("Could not copy files: {error}"),
                        }
                    }
                }
                Command::Paste => {
                    if self.active.is_some() {
                        match read_file_clipboard() {
                            Ok((paths, moving)) if !paths.is_empty() => {
                                let paths = if moving && self.cut_sequence != 0 && self.cut_sequence == sequence() {
                                    self.cut_cards.iter().filter(|(_,_,p)| self.cut.contains(p)).map(|(_,_,p)| p.clone()).collect()
                                } else { paths };
                                if paths.is_empty() { self.status = "No remaining cut items.".into(); return; }
                                self.move_import = moving;
                                self.picker_import = paths;
                                self.paste_import = !moving;
                                self.list = false;
                            }
                            Ok(_) => {
                                let root = self.active.as_ref().unwrap().project.root.clone();
                                let (tx, rx) = std::sync::mpsc::channel();
                                self.images.push(rx);
                                let repaint = ctx.clone();
                                let expected = sequence();
                                self.list = false;
                                std::thread::spawn(move || {
                                    let _ = tx.send(paste_image(&root, expected));
                                    repaint.request_repaint();
                                });
                            }
                            Err(error) => self.status = format!("Could not paste files: {error}"),
                        }
                    }
                }
            }
        }
    }

    pub(super) fn canvas_edit_shortcuts(&mut self, ctx: &egui::Context) {
        if !self.keyboard_available(ctx) || focused_editor(ctx).is_some() {
            return;
        }
        use crate::keyboard::shortcut;
        let history = ctx.input_mut(|input| {
            if shortcut(input, egui::Modifiers::CTRL, egui::Key::Z) {
                Some(false)
            } else if shortcut(input, egui::Modifiers::CTRL, egui::Key::Y)
                || shortcut(input, egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::Z)
            {
                Some(true)
            } else {
                None
            }
        });
        if let Some(redo) = history {
            self.apply_history(redo, ctx);
            return;
        }
        if ctx.input_mut(|input| shortcut(input, egui::Modifiers::NONE, egui::Key::Delete)) {
            self.select_focused_for_action();
            self.confirm_selected_files();
            return;
        }
        let command = ctx.input_mut(|input| {
            if shortcut(input, egui::Modifiers::CTRL, egui::Key::A) {
                Some(Command::SelectAll)
            } else if shortcut(input, egui::Modifiers::CTRL, egui::Key::X) || input.events.iter().any(|e|matches!(e,egui::Event::Cut)) { Some(Command::Cut)
            } else if shortcut(input, egui::Modifiers::CTRL, egui::Key::C)
                || input
                    .events
                    .iter()
                    .any(|event| matches!(event, egui::Event::Copy))
            {
                Some(Command::Copy)
            // The Windows egui backend consumes the press while reading text from
            // the clipboard. The release is still available for file-list pastes.
            } else if input.events.iter().any(|event| {
                matches!(event, egui::Event::Key { key, pressed: false, modifiers, .. }
                    if (*key == egui::Key::V && modifiers.matches_exact(egui::Modifiers::CTRL))
                    || (*key == egui::Key::Insert && modifiers.matches_exact(egui::Modifiers::SHIFT)))
            }) {
                Some(Command::Paste)
            } else if shortcut(input, egui::Modifiers::NONE, egui::Key::Escape) {
                Some(Command::DeselectAll)
            } else {
                None
            }
        });
        if let Some(command) = command {
            if matches!(command, Command::Copy | Command::Cut) {
                self.select_focused_for_action();
            }
            self.run_edit(ctx, command, None);
        }
    }

    fn select_focused_for_action(&mut self) {
        if let Some(id) = self.focused_file
            && let Some(active) = &mut self.active
            && active.by_id.contains_key(&id)
            && !active.selection.contains(&id)
        {
            active.select(id, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_selection_uses_present_matching_cards_and_toggles_individual_items()
    -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let ctx = egui::Context::default();
        let root = dir.path().join("project");
        std::fs::create_dir(&root)?;
        let mut grid = Grid::open(dir.path().join("data"), &ctx, std::time::Instant::now())?;
        grid.add_project(root, false, &ctx);
        let active = grid.active.as_mut().unwrap();
        active.add_file("a.png".into(), None);
        active.add_file("b.png".into(), None);
        active.add_file("c.txt".into(), None);
        active.add_file("d.png".into(), None);
        active.layout.cards[3].present = false;
        let ids: Vec<_> = active.layout.cards.iter().map(|card| card.id).collect();
        grid.list = true;
        grid.file_query = "PNG".into();

        let ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        let _ = ctx.run(
            egui::RawInput {
                modifiers: ctrl,
                events: vec![egui::Event::Key {
                    key: egui::Key::A,
                    physical_key: Some(egui::Key::A),
                    pressed: true,
                    repeat: false,
                    modifiers: ctrl,
                }],
                ..Default::default()
            },
            |ctx| grid.canvas_edit_shortcuts(ctx),
        );
        assert_eq!(
            grid.active.as_ref().unwrap().selection,
            [ids[0], ids[1]].into()
        );

        let input = |events, modifiers| egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400., 220.),
            )),
            events,
            modifiers,
            ..Default::default()
        };
        let mut frame = |events, modifiers| {
            let _ = ctx.run(input(events, modifiers), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| grid.results(ui, false));
            });
        };
        let pos = egui::pos2(25., 26.);
        frame(vec![egui::Event::PointerMoved(pos)], ctrl);
        for pressed in [true, false] {
            frame(
                vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: ctrl,
                }],
                ctrl,
            );
        }
        assert_eq!(grid.active.as_ref().unwrap().selection, [ids[1]].into());
        grid.run_edit(&ctx, Command::DeselectAll, None);
        assert!(grid.active.as_ref().unwrap().selection.is_empty());
        grid.list = false;
        grid.run_edit(&ctx, Command::SelectAll, None);
        assert_eq!(
            grid.active.as_ref().unwrap().selection,
            [ids[0], ids[1], ids[2]].into()
        );
        Ok(())
    }

    #[test]
    fn menu_selection_and_paste_target_the_shared_text_field() {
        let ctx = egui::Context::default();
        let mut value = "old name".to_owned();
        let mut id = egui::Id::NULL;
        let mut frame = |value: &mut String, command: Option<TextCommand>| {
            if let Some(command) = command {
                ctx.data_mut(|data| data.insert_temp(id.with("edit-command"), command));
            }
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    id = crate::design::text_field(ui, crate::Theme::default(), value, "Name").id;
                });
            });
        };
        frame(&mut value, None);
        frame(&mut value, Some(TextCommand::SelectAll));
        frame(
            &mut value,
            Some(TextCommand::Input(egui::Event::Paste("new name".into()))),
        );
        assert_eq!(value, "new name");
    }
}
fn sequence() -> u32 {
    unsafe { windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}

fn paste_image(root: &std::path::Path, expected: u32) -> Result<std::path::PathBuf, String> {
    if sequence() != expected {
        return Err("Clipboard changed. Paste again.".into());
    }
    let data = arboard::Clipboard::new()
        .and_then(|mut c| c.get_image())
        .map_err(|e| format!("No readable files or image on the clipboard. {e}"))?;
    save_image(root, data).map_err(|e| format!("Could not save clipboard image. {e}"))
}

fn save_image(
    root: &std::path::Path,
    data: arboard::ImageData<'_>,
) -> std::io::Result<std::path::PathBuf> {
    let invalid = || std::io::Error::other("Invalid clipboard image");
    let w = u32::try_from(data.width).map_err(|_| invalid())?;
    let h = u32::try_from(data.height).map_err(|_| invalid())?;
    if w == 0
        || h == 0
        || data
            .width
            .checked_mul(data.height)
            .and_then(|n| n.checked_mul(4))
            != Some(data.bytes.len())
    {
        return Err(invalid());
    }
    let mut temp = tempfile::Builder::new()
        .prefix(".grid-import-")
        .tempfile_in(root)?;
    image::write_buffer_with_format(
        temp.as_file_mut(),
        &data.bytes,
        w,
        h,
        image::ColorType::Rgba8,
        image::ImageFormat::Png,
    )
    .map_err(std::io::Error::other)?;
    temp.as_file().sync_all()?;
    let suffix = temp.path().file_name().unwrap().to_string_lossy();
    let path = root.join(format!(
        "Clipboard {}.png",
        suffix.trim_start_matches(".grid-import-")
    ));
    temp.persist_noclobber(&path)?;
    Ok(path)
}

impl Grid {
    pub(super) fn poll_clipboard(&mut self, ctx: &egui::Context) {
        if !self.cut.is_empty() {
            if sequence() != self.cut_sequence {
                self.cut.clear();
            } else if self.keyboard_available(ctx)
                && focused_editor(ctx).is_none()
                && ctx.input(|i| i.key_pressed(egui::Key::Escape))
            {
                if let Ok(_guard) = clipboard_win::Clipboard::new_attempts(3)
                    && sequence() == self.cut_sequence
                {
                    let _ = clipboard_win::raw::empty();
                }
                self.cut.clear();
            } else {
                if let Some(a) = &self.active {
                    for (project, key, path) in &mut self.cut_cards {
                        if project != &a.project.id || !self.cut.contains(path) {
                            continue;
                        }
                        let Some(&index) = a.by_id.get(key) else {
                            continue;
                        };
                        let card = &a.layout.cards[index];
                        if !card.present
                            || path.strip_prefix(&a.project.root).ok() == Some(card.path.as_path())
                        {
                            continue;
                        }
                        if let Some(id) = card.identity
                            && self.cut_ids.get(path) == Some(&id)
                        {
                            self.cut.remove(path);
                            self.cut_ids.remove(path);
                            *path = a.project.root.join(&card.path);
                            self.cut.insert(path.clone());
                            self.cut_ids.insert(path.clone(), id);
                        }
                    }
                }
                ctx.request_repaint_after(std::time::Duration::from_millis(350));
            }
        }
        if self.cut.is_empty() {
            self.cut_ids.clear();
            self.cut_cards.clear();
        }
        self.images.retain(|rx| {
            match rx.try_recv() {
                Ok(Ok(path)) => {
                    self.status = format!("Added {}", path.file_name().unwrap().to_string_lossy());
                    if let Some(a) = &mut self.active
                        && path.parent() == Some(a.project.root.as_path())
                    {
                        a.restart_scan(ctx);
                        if let Ok(relative) = path.strip_prefix(&a.project.root) {
                            a.add_file(relative.to_owned(), None);
                            if let Some(&i) = a.by_path.get(relative) {
                                let id = a.layout.cards[i].id;
                                a.separate_canvas_items(&[id], false, false);
                                a.select(id, false);
                            }
                            a.mark_edited(ctx);
                        }
                    }
                }
                Ok(Err(e)) => self.status = e,
                Err(std::sync::mpsc::TryRecvError::Empty) => return true,
                Err(_) => self.status = "Clipboard import interrupted.".into(),
            }
            false
        });
    }

    pub(super) fn complete_moves(
        &mut self,
        destination: &str,
        moved: &std::collections::HashSet<std::path::PathBuf>,
        ctx: &egui::Context,
    ) -> Vec<(std::path::PathBuf, super::Layout)> {
        let mut sources = Vec::new();
        for source in moved {
            self.cut.remove(source);
        }
        for project in &self.settings.projects {
            if project.id == destination || !moved.iter().any(|p| p.starts_with(&project.root)) {
                continue;
            }
            let mut prune = |layout: &mut super::Layout| {
                sources.push((project.root.clone(), layout.clone()));
                layout.remove_matching(|p| {
                    project.root.join(p).ancestors().any(|p| moved.contains(p))
                });
            };
            if let Some(active) = &mut self.active
                && active.project.id == project.id
            {
                prune(&mut active.layout);
                active.refresh_indexes_after_removal(ctx);
                active.mark_edited(ctx);
            } else {
                let file = self
                    .data
                    .join("layouts")
                    .join(format!("{}.json", project.id));
                if let Err(e) = super::storage::load(&file).and_then(|mut layout| {
                    prune(&mut layout);
                    super::storage::save(&file, &layout)
                }) {
                    self.status =
                        format!("Moved files but could not update {}. {e}", project.name());
                }
            }
        }
        sources
    }
}
#[test]
fn clipboard_assets_and_cross_workspace_cleanup() -> std::io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let ctx = egui::Context::default();
    let mut grid = Grid::open(tmp.path().join("data"), &ctx, std::time::Instant::now())?;
    let root = tmp.path().join("source");
    let dest = tmp.path().join("dest");
    std::fs::create_dir(&root)?;
    std::fs::create_dir(&dest)?;
    grid.add_project(root.clone(), false, &ctx);
    let pixels = [4, 5, 6, 170];
    let image = || arboard::ImageData {
        width: 1,
        height: 1,
        bytes: pixels.as_slice().into(),
    };
    let first = save_image(&root, image())?;
    let second = save_image(&root, image())?;
    let third = save_image(&root, image())?;
    assert_ne!(first, second);
    assert_eq!(image::open(&first).unwrap().into_rgba8().into_raw(), pixels);
    let active = grid.active.as_mut().unwrap();
    for path in [&first, &second, &third] {
        active.add_file(path.file_name().unwrap().into(), None);
    }
    active.select(active.layout.cards[0].id, false);
    active.select(active.layout.cards[2].id, true);
    active.layout.wires.push(super::storage::Wire {
        from: active.layout.cards[0].id,
        to: active.layout.cards[2].id,
        label: "pair".into(),
    });
    active.group_selection(&ctx, None);
    active.layout.folders[0].name = "Custom".into();
    active.mark_edited(&ctx);
    grid.add_project(dest.clone(), false, &ctx);
    grid.move_import = true;
    grid.import_drop(vec![first.clone(), third], [0., 0.], false, &ctx);
    let start = std::time::Instant::now();
    while !grid.imports.is_empty() {
        grid.finish_imports(&ctx);
        assert!(start.elapsed().as_secs() < 15);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!first.exists() && second.exists(), "{}", grid.status);
    assert_eq!(grid.active.as_ref().unwrap().layout.cards.len(), 2);
    assert_eq!(grid.active.as_ref().unwrap().layout.wires[0].label, "pair");
    assert_eq!(
        grid.active.as_ref().unwrap().layout.folders[0].name,
        "Custom"
    );
    grid.add_project(root, false, &ctx);
    assert_eq!(grid.active.as_ref().unwrap().layout.cards.len(), 1);
    Ok(())
}
pub(super) fn transfer_links(
    dest: &mut super::Layout,
    root: &std::path::Path,
    src: &super::Layout,
    transferred: &std::collections::HashMap<std::path::PathBuf, u64>,
) {
    let ids: std::collections::HashMap<_, _> = src
        .cards
        .iter()
        .filter_map(|c| transferred.get(&root.join(&c.path)).map(|&id| (c.id, id)))
        .collect();
    for group in &src.folders {
        let members: std::collections::HashSet<_> = group
            .members
            .iter()
            .filter_map(|id| ids.get(id).copied())
            .filter(|id| !dest.folders.iter().any(|g| g.members.contains(id)))
            .collect();
        if members.is_empty() {
            continue;
        }
        if let Some(existing) = dest
            .folders
            .iter_mut()
            .find(|g| g.name == group.name && g.import_category == group.import_category)
        {
            existing.members.extend(members);
            existing.expanded = true;
        } else {
            dest.folders.push(super::storage::VirtualFolder {
                hidden_key: None,
                members,
                expanded: true,
                ..group.clone()
            });
        }
    }
    for wire in &src.wires {
        if let (Some(&from), Some(&to)) = (ids.get(&wire.from), ids.get(&wire.to))
            && from != to
            && !dest.wires.iter().any(|w| w.other(from) == Some(to))
        {
            dest.wires.push(super::storage::Wire {
                from,
                to,
                label: wire.label.clone(),
            });
        }
    }
}
