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

impl Grid {
    pub(super) fn edit_menu(&mut self, ui: &mut egui::Ui, target: Option<egui::Id>) {
        for (command, label, shortcut) in COMMANDS {
            let enabled = target.is_some()
                || match command {
                    Command::SelectAll => self
                        .active
                        .as_ref()
                        .is_some_and(|active| !active.layout.cards.is_empty()),
                    Command::DeselectAll => self
                        .active
                        .as_ref()
                        .is_some_and(|active| active.selected.is_some() || active.all_selected),
                    Command::Copy => self.active.as_ref().is_some_and(|active| {
                        active.all_selected || active.selected().is_some_and(|card| card.present)
                    }),
                    Command::Paste => self.active.is_some(),
                    _ => false,
                };
            if ui
                .add_enabled(enabled, egui::Button::new(label).shortcut_text(shortcut))
                .clicked()
            {
                ui.close();
                self.run_edit(ui.ctx(), command, target);
            }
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
                    if let Some(active) = &mut self.active {
                        active.selected = None;
                        active.all_selected = !active.layout.cards.is_empty();
                    }
                }
                Command::DeselectAll => {
                    if let Some(active) = &mut self.active {
                        active.selected = None;
                        active.all_selected = false;
                    }
                }
                Command::Copy => {
                    let Some(active) = &self.active else { return };
                    let paths: Vec<_> = active
                        .layout
                        .cards
                        .iter()
                        .filter(|card| {
                            card.present
                                && (active.all_selected || active.selected == Some(card.id))
                        })
                        .map(|card| active.project.root.join(&card.path))
                        .collect();
                    if !paths.is_empty() {
                        match arboard::Clipboard::new()
                            .and_then(|mut clipboard| clipboard.set().file_list(&paths))
                        {
                            Ok(()) => self.status = format!("Copied {} file(s).", paths.len()),
                            Err(error) => self.status = format!("Could not copy files: {error}"),
                        }
                    }
                }
                Command::Paste => {
                    if self.active.is_some() {
                        match arboard::Clipboard::new()
                            .and_then(|mut clipboard| clipboard.get().file_list())
                        {
                            Ok(paths) if !paths.is_empty() => {
                                self.picker_import = paths;
                                self.paste_import = true;
                                self.list = false;
                            }
                            Ok(_) | Err(arboard::Error::ContentNotAvailable) => {
                                self.status = "No files on the clipboard.".into();
                            }
                            Err(error) => self.status = format!("Could not paste files: {error}"),
                        }
                    }
                }
                Command::Cut => {}
            }
        }
    }

    pub(super) fn canvas_edit_shortcuts(&mut self, ctx: &egui::Context) {
        if self.search
            || self.new_project.is_some()
            || self.option_search.is_some()
            || self.deletion.is_some()
            || self.wire_gesture.in_progress()
            || self.export_drag.is_some()
            || self.export_handoff.is_some()
            || egui::Popup::is_any_open(ctx)
            || focused_editor(ctx).is_some()
        {
            return;
        }
        let command = ctx.input_mut(|input| {
            if input.consume_key(egui::Modifiers::CTRL, egui::Key::A) {
                Some(Command::SelectAll)
            } else if input.consume_key(egui::Modifiers::CTRL, egui::Key::C)
                || input
                    .events
                    .iter()
                    .any(|event| matches!(event, egui::Event::Copy))
            {
                Some(Command::Copy)
            // The Windows egui backend consumes the press while reading text from
            // the clipboard. The release is still available for file-list pastes.
            } else if input.events.iter().any(|event| {
                matches!(event, egui::Event::Key { key: egui::Key::V, pressed: false, modifiers, .. } if modifiers.ctrl && !modifiers.alt && !modifiers.shift)
            }) {
                Some(Command::Paste)
            } else if input.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
                Some(Command::DeselectAll)
            } else {
                None
            }
        });
        if let Some(command) = command {
            self.run_edit(ctx, command, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
