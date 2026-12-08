use super::*;

#[test]
fn empty_canvas_menu_creates_a_group_editable_in_details() -> std::io::Result<()> {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path().join("project");
    std::fs::create_dir(&root)?;
    let ctx = egui::Context::default();
    let mut grid = Grid::open(fixture.path().join("data"), &ctx, Instant::now())?;
    grid.add_project(root.clone(), false, &ctx);
    ctx.style_mut(|style| style.animation_time = 0.);
    let mut frame = eframe::Frame::_new_kittest();
    let mut draw = |grid: &mut Grid, events| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 650.))),
                events,
                ..Default::default()
            },
            |ctx| {
                let content = egui::CentralPanel::default()
                    .show(ctx, |ui| {
                        let rect = ui.max_rect();
                        grid.canvas(ui, ctx, &mut frame);
                        rect
                    })
                    .inner;
                grid.details(ctx, content);
            },
        )
    };
    let location = |output: egui::FullOutput, label: &str| {
        output.shapes.into_iter().find_map(|s| {
            if let egui::Shape::Text(text) = s.shape
                && text.galley.text() == label
            {
                Some(text.pos + text.galley.size() * 0.5)
            } else {
                None
            }
        })
    };
    let button = |pos, button, pressed| egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let anchor = pos2(130., 125.);
    let primary = egui::PointerButton::Primary;
    let secondary = egui::PointerButton::Secondary;
    draw(&mut grid, vec![egui::Event::PointerMoved(anchor)]);
    draw(&mut grid, vec![button(anchor, secondary, true)]);
    draw(&mut grid, vec![button(anchor, secondary, false)]);
    let add = location(draw(&mut grid, vec![]), "Add empty virtual group").unwrap();
    draw(
        &mut grid,
        vec![egui::Event::PointerMoved(add), button(add, primary, true)],
    );
    draw(&mut grid, vec![button(add, primary, false)]);
    assert_eq!(
        grid.active.as_ref().unwrap().inspected_group_index(),
        Some(0)
    );
    for (key, expected) in [
        (egui::Key::Escape, "Group 1"),
        (egui::Key::Enter, "Storyboards"),
    ] {
        let rename = location(draw(&mut grid, vec![]), "Rename").unwrap();
        draw(
            &mut grid,
            vec![
                egui::Event::PointerMoved(rename),
                button(rename, primary, true),
            ],
        );
        draw(&mut grid, vec![button(rename, primary, false)]);
        draw(&mut grid, vec![]);
        draw(&mut grid, vec![egui::Event::Text("Storyboards".into())]);
        draw(
            &mut grid,
            vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert_eq!(
            grid.active.as_ref().unwrap().layout.folders[0].name,
            expected
        );
    }
    assert_eq!(std::fs::read_dir(root)?.count(), 0);
    Ok(())
}

#[test]
fn drag_resumes_after_focus_loss_and_drops_into_an_empty_group() -> std::io::Result<()> {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path().join("project");
    std::fs::create_dir(&root)?;
    std::fs::write(root.join("notes.txt"), "notes")?;
    let ctx = egui::Context::default();
    let mut grid = Grid::open(fixture.path().join("data"), &ctx, Instant::now())?;
    grid.add_project(root.clone(), false, &ctx);
    let active = grid.active.as_mut().unwrap();
    active.add_file("notes.txt".into(), Some([80., 180.]));
    let id = active.selected.unwrap();
    active.add_empty_group([450., 120.], &ctx);
    let mut frame = eframe::Frame::_new_kittest();
    let mut draw = |grid: &mut Grid, focused, events| {
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 650.))),
                focused,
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
    let start = pos2(125., 218.);
    let middle = pos2(315., 210.);
    let target = pos2(520., 207.);
    draw(&mut grid, true, vec![egui::Event::PointerMoved(start)]);
    draw(&mut grid, true, vec![button(start, true)]);
    draw(&mut grid, true, vec![egui::Event::PointerMoved(middle)]);
    assert!(grid.active.as_ref().unwrap().card_drag.is_some());
    draw(
        &mut grid,
        false,
        vec![
            egui::Event::WindowFocused(false),
            button(middle, false),
            egui::Event::PointerGone,
        ],
    );
    assert!(grid.active.as_ref().unwrap().drag_paused);
    draw(
        &mut grid,
        true,
        vec![
            egui::Event::WindowFocused(true),
            egui::Event::PointerMoved(target),
        ],
    );
    assert!(grid.active.as_ref().unwrap().click_to_drop);
    draw(&mut grid, true, vec![button(target, true)]);
    draw(&mut grid, true, vec![button(target, false)]);
    assert!(
        grid.active.as_ref().unwrap().layout.folders[0]
            .members
            .contains(&id)
    );
    grid.apply_history(false, &ctx);
    let active = grid.active.as_ref().unwrap();
    assert_eq!(active.layout.cards[0].point, [80., 180.]);
    assert_eq!(active.layout.folders[0].anchor, Some([450., 120.]));
    assert!(active.layout.folders[0].members.is_empty());
    let saved = active.project.clone();
    grid.flush()?;
    grid.switch_project(None, &ctx);
    grid.switch_project(Some(saved), &ctx);
    assert_eq!(
        grid.active.as_ref().unwrap().layout.folders[0].anchor,
        Some([450., 120.])
    );
    assert_eq!(std::fs::read_dir(root)?.count(), 1);
    Ok(())
}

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
    let thumbnail = pos2(150., 215.);
    let outside = pos2(395., 170.);
    draw(&mut grid, vec![egui::Event::PointerMoved(thumbnail)]);
    draw(&mut grid, vec![button(thumbnail, true)]);
    draw(&mut grid, vec![egui::Event::PointerMoved(outside)]);
    draw(&mut grid, vec![egui::Event::PointerMoved(outside + vec2(10., 0.))]);
    let active = grid.active.as_ref().unwrap();
    let frame_during_drag = active.group_bounds(1., egui::Pos2::ZERO, |card| {
        Rect::from_min_size(card.point.into(), CARD_SIZE)
    })[0].frame;
    assert!(frame_during_drag.right() > 310.);
    draw(&mut grid, vec![button(outside + vec2(10., 0.), false)]);
    assert!(grid.active.as_ref().unwrap().layout.folders[0].members.contains(&id));
    grid.apply_history(false, &ctx);

    let start = pos2(150., 271.);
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
    BatchRename,
    Details(u64),
    Group(u64),
    Transfer(HashSet<u64>, Option<usize>),
    Delete(Deletion),
    DeleteSelection,
    Hide(HashSet<u64>),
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
    if !single && ui.add(menu_row("Rename selected files…").shortcut_text("F2")).clicked() {
        action = Some(Action::BatchRename);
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
        .any(|g| (g.anchor.is_some() || !g.members.is_empty()) && !ids.is_subset(&g.members))
    {
        egui::containers::menu::SubMenuButton::from_button(menu_row("Move to group…").right_text("⏵"))
            .ui(ui, |ui| {
                ui.set_width(180.);
                let menu = egui::ScrollArea::vertical().max_height(240.)
                    .auto_shrink([false, true])
                    .show(ui, |ui| group_destinations(ui, active, ids));
                if let Some(destination) = menu.inner {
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
    ui.separator();
    if ui.add(menu_row(if single { "Hide item" } else { "Hide selected items" })).clicked() {
        action = Some(Action::Hide(ids.clone()));
    }
    if single && card.present {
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
    for (index, group) in active.layout.folders.iter().enumerate() {
        if (group.anchor.is_none() && group.members.is_empty()) || ids.is_subset(&group.members) {
            continue;
        }
        if ui.add_sized([ui.available_width(), 30.], menu_row(group.name.as_str()).right_text(""))
            .on_hover_text(&group.name).clicked()
        {
            ui.close();
            return Some(Action::Transfer(ids.clone(), Some(index)));
        }
    }
    None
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
            Action::BatchRename => self.begin_batch_rename(ctx),
            Action::Rename(id) => { self.select_card(id, false, false); self.begin_batch_rename(ctx); }
            Action::Details(id) => self.show_details(id, ctx),
            Action::Group(id) => self.active.as_mut().unwrap().group_selection(ctx, Some(id)),
            Action::Transfer(ids, target) => self
                .active
                .as_mut()
                .unwrap()
                .transfer_cards(&ids, target, ctx),
            Action::Hide(ids) => self.set_items_hidden(&ids, ctx),
            Action::Delete(delete) => self.request_deletion(delete),
            Action::DeleteSelection => {
                self.confirm_selected_files();
            }
        }
    }

}
