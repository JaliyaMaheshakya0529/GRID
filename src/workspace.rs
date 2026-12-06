use super::*;

#[test]
fn card_drag_transfers_membership_and_undo_restores_the_source() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = egui::Context::default();
    let mut grid = Grid::open(dir.path().join("data"), &ctx, Instant::now())?;
    grid.add_project(dir.path().to_owned(), false, &ctx);
    let active = grid.active.as_mut().unwrap();
    active.add_file("first.txt".into(), Some([100., 170.]));
    let id = active.selected.unwrap();
    active.group_selection(&ctx, None);
    active.add_file("second.txt".into(), Some([490., 170.]));
    active.group_selection(&ctx, None);
    active.layout.folders[1].expanded = false;
    active.select(id, false);
    assert!(active.inspector.hidden);
    let mut frame = eframe::Frame::_new_kittest();
    let mut draw = |grid: &mut Grid, events| {
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 650.))),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| grid.canvas(ui, ctx, &mut frame));
            },
        );
    };
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers: egui::Modifiers::NONE,
    };
    let start = pos2(150., 215.);
    let target = pos2(540., 135.);
    draw(&mut grid, vec![egui::Event::PointerMoved(start)]);
    draw(&mut grid, vec![button(start, true)]);
    draw(&mut grid, vec![egui::Event::PointerMoved(target)]);
    draw(&mut grid, vec![button(target, false)]);
    let groups = &grid.active.as_ref().unwrap().layout.folders;
    assert_eq!(groups.len(), 1);
    assert!(groups[0].expanded && groups[0].members.contains(&id));
    grid.apply_history(false, &ctx);
    let active = grid.active.as_ref().unwrap();
    assert_eq!(active.layout.folders.len(), 2);
    assert!(!active.layout.folders[1].expanded);
    assert_eq!(active.layout.cards[0].point, [100., 170.]);
    grid.apply_history(true, &ctx);
    let active = grid.active.as_mut().unwrap();
    let ids = active.layout.folders[0].members.clone();
    active.transfer_cards(&ids, None, &ctx);
    assert!(active.layout.folders.is_empty());
    grid.apply_history(false, &ctx);
    assert_eq!(grid.active.as_ref().unwrap().layout.folders[0].members, ids);
    Ok(())
}

pub(super) enum Action {
    Open(PathBuf),
    Rename(u64),
    Details(u64),
    Group(u64),
    Transfer(HashSet<u64>, Option<usize>),
    Delete(Deletion),
    DeleteSelection,
}

pub(super) fn menu(
    ui: &mut egui::Ui,
    theme: Theme,
    active: &Active,
    id: u64,
) -> Option<Action> {
    let card = &active.layout.cards[active.by_id[&id]];
    let singleton = HashSet::from([id]);
    let ids = if active.selection.contains(&id) {
        &active.selection
    } else {
        &singleton
    };
    let single = ids.len() == 1;
    let mut action = None;
    if single && card.present {
        if ui.add(menu_row("Open file")).clicked() {
            action = Some(Action::Open(active.project.root.join(&card.path)));
        }
        if ui
            .add(menu_row("Rename").shortcut_text("F2"))
            .clicked()
        {
            action = Some(Action::Rename(id));
        }
    }
    if single
        && ui
            .add(menu_row("Details").shortcut_text("Alt+Enter"))
            .clicked()
    {
        action = Some(Action::Details(id));
    }
    ui.separator();
    if ui
        .add(menu_row("Create group").shortcut_text("Ctrl+G"))
        .clicked()
    {
        action = Some(Action::Group(id));
    }
    if active
        .layout
        .folders
        .iter()
        .any(|g| !ids.is_subset(&g.members))
    {
        egui::containers::menu::SubMenuButton::from_button(menu_row("Move to group…").right_text("⏵"))
            .ui(ui, |ui| {
                if let Some(destination) = group_destinations(ui, active, ids) {
                    action = Some(destination);
                }
            });
    }
    if active
        .layout
        .folders
        .iter()
        .any(|g| !ids.is_disjoint(&g.members))
        && ui.add(menu_row("Remove from group")).clicked()
    {
        action = Some(Action::Transfer(ids.clone(), None));
    }
    if single && card.present {
        ui.separator();
        if ui.add(menu_row(egui::RichText::new("Delete file").color(theme.danger))).clicked() {
            action = Some(Action::Delete(Deletion::new(DeleteTarget::Item {
                project: active.project.clone(),
                path: card.path.clone(),
                folder: false,
            }, true)));
        }
    } else if !single && ids.iter().any(|id| active.by_id.get(id)
        .is_some_and(|&index| active.layout.cards[index].present))
    {
        ui.separator();
        if ui.add(menu_row(egui::RichText::new("Delete selected files").color(theme.danger))).clicked() {
            action = Some(Action::DeleteSelection);
        }
    }
    if action.is_some() {
        ui.close();
    }
    action
}

fn menu_row<'a>(label: impl egui::IntoAtoms<'a>) -> egui::Button<'a> {
    egui::Button::new(label).truncate().min_size(vec2(0., 30.))
}

pub(super) fn group_destinations(
    ui: &mut egui::Ui,
    active: &Active,
    ids: &HashSet<u64>,
) -> Option<Action> {
    ui.set_min_width(180.);
    egui::ScrollArea::vertical()
        .max_height(240.)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (index, group) in active.layout.folders.iter().enumerate() {
                if ids.is_subset(&group.members) {
                    continue;
                }
                if ui.add_sized([ui.available_width(), 30.], menu_row(group.name.as_str())).on_hover_text(&group.name).clicked() {
                    ui.close();
                    return Some(Action::Transfer(ids.clone(), Some(index)));
                }
            }
            None
        })
        .inner
}

impl Grid {
    pub(super) fn show_details(&mut self, id: u64, ctx: &egui::Context) {
        if let Some(active) = &mut self.active {
            active.select(id, false);
            active.inspector.open();
            ctx.data_mut(|d| d.insert_temp(egui::Id::new("focus-details"), id));
            ctx.request_repaint();
        }
    }

    pub(super) fn workspace_action(&mut self, action: Action, ctx: &egui::Context) {
        match action {
            Action::Open(path) => {
                if let Err(error) = open_file(&path) {
                    self.status = error;
                }
            }
            Action::Rename(id) => self.ai_rename(id, ctx),
            Action::Details(id) => self.show_details(id, ctx),
            Action::Group(id) => self.active.as_mut().unwrap().group_selection(ctx, Some(id)),
            Action::Transfer(ids, target) => self
                .active
                .as_mut()
                .unwrap()
                .transfer_cards(&ids, target, ctx),
            Action::Delete(delete) => self.deletion = Some(delete),
            Action::DeleteSelection => {
                self.confirm_selected_files();
            }
        }
    }

}
