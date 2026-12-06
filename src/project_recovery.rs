use super::{Active, Deletion, Grid, Project, chrome, design, egui, storage};
use std::{io, path::PathBuf};

pub(super) enum Transition {
    Close,
    Select(Project),
    Open(PathBuf, bool, bool),
    Navigate(chrome::Direction),
    Delete(Deletion),
}

pub(super) struct Relink {
    project: String,
    root: PathBuf,
    matched: usize,
    total: usize,
}

impl Grid {
    pub(super) fn request_transition(&mut self, transition: Transition, ctx: &egui::Context) {
        if self.flush().is_ok() {
            self.pending_transition = None;
            self.complete_transition(transition, ctx);
        } else {
            self.pending_transition = Some(transition);
        }
    }

    fn complete_transition(&mut self, transition: Transition, ctx: &egui::Context) {
        match transition {
            Transition::Close => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Transition::Select(project) => self.select_saved_project(project, ctx),
            Transition::Open(root, managed, review) => {
                let project = self.register_project(root, managed);
                self.select_saved_project(project, ctx);
                if review {
                    self.review_organization(true);
                }
            }
            Transition::Navigate(direction) => self.navigate_saved_projects(ctx, direction),
            Transition::Delete(deletion) => self.deletion = Some(deletion),
        }
    }

    pub(super) fn save_error_banner(&mut self, ctx: &egui::Context) {
        let Some(error) = self.save_error.clone() else {
            return;
        };
        if self.pending_transition.is_none() {
            egui::TopBottomPanel::bottom("canvas-save-error").show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(&error);
                    if ui.button("Retry").clicked() {
                        let _ = self.flush();
                    }
                });
            });
        }
    }

    pub(super) fn save_recovery_ui(&mut self, ctx: &egui::Context) {
        let Some(error) = self
            .save_error
            .clone()
            .filter(|_| self.pending_transition.is_some())
        else {
            return;
        };
        let modal = egui::Modal::new("canvas-save-recovery".into())
            .frame(design::dialog_frame(self.theme))
            .show(ctx, |ui| {
                ui.set_width(380.0);
                ui.heading("Canvas changes could not be saved");
                ui.label(&error);
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Retry").clicked() {
                        Some(true)
                    } else if ui.add(design::danger(self.theme, "Discard unsaved changes")).clicked() {
                        Some(false)
                    } else {
                        if ui.button("Keep working").clicked() {
                            ui.close();
                        }
                        None
                    }
                })
                .inner
            });
        match modal.inner {
            Some(true) if self.flush().is_ok() => {
                if let Some(transition) = self.pending_transition.take() {
                    self.complete_transition(transition, ctx);
                }
            }
            Some(false) => {
                let transition = self.pending_transition.take();
                if let Some(active) = self.active.take() {
                    let path = self
                        .data
                        .join("layouts")
                        .join(format!("{}.json", active.project.id));
                    let layout = storage::load(&path).unwrap_or_default();
                    self.active = Some(Active::new(active.project, layout, active.excluded, ctx));
                }
                self.save_error = None;
                if let Some(transition) = transition {
                    self.complete_transition(transition, ctx);
                }
            }
            _ if modal.should_close() => self.pending_transition = None,
            _ => {}
        }
    }

    pub(super) fn locate_project_folder(&mut self) {
        let Some(active) = &self.active else { return };
        if !self.imports.is_empty() || self.deletion.is_some() || self.organization.is_some() {
            self.status = "Finish the pending file operation before locating the folder.".into();
            return;
        }
        let Some(root) = rfd::FileDialog::new()
            .set_title("Locate project folder")
            .pick_folder()
        else {
            return;
        };
        match self.relink_candidate(&active.project.id, root) {
            Ok(relink) => self.relink = Some(relink),
            Err(error) => self.status = error.to_string(),
        }
    }

    fn relink_candidate(&self, id: &str, root: PathBuf) -> io::Result<Relink> {
        let canonical = root.canonicalize()?;
        if !canonical.is_dir() {
            return Err(io::Error::other("Choose a directory."));
        }
        if self
            .settings
            .projects
            .iter()
            .chain(&self.settings.detached_projects)
            .any(|project| {
                project.id != id
                    && project.root.canonicalize().is_ok_and(|other| {
                        other
                            .as_os_str()
                            .eq_ignore_ascii_case(canonical.as_os_str())
                    })
            })
        {
            return Err(io::Error::other(
                "This folder is registered to another project.",
            ));
        }
        let active = self
            .active
            .as_ref()
            .filter(|active| active.project.id == id)
            .ok_or_else(|| io::Error::other("Open the project before locating its folder."))?;
        let matched = active
            .layout
            .cards
            .iter()
            .filter(|card| root.join(&card.path).is_file())
            .count();
        Ok(Relink {
            project: id.to_owned(),
            root,
            matched,
            total: active.layout.cards.len(),
        })
    }

    pub(super) fn relink_dialog(&mut self, ctx: &egui::Context) {
        let Some(relink) = self.relink.take() else {
            return;
        };
        let modal = egui::Modal::new("locate-project-folder".into())
            .frame(design::dialog_frame(self.theme))
            .show(ctx, |ui| {
                ui.set_width(410.0);
                ui.heading("Locate project folder");
                ui.label(relink.root.display().to_string());
                ui.label(format!(
                    "{} of {} saved files match this folder.",
                    relink.matched, relink.total
                ));
                let no_matches = relink.total > 0 && relink.matched == 0;
                if no_matches {
                    ui.label("The saved cards will remain on the canvas as missing.");
                }
                ui.horizontal(|ui| {
                    if ui.add(crate::design::secondary("Cancel")).clicked() {
                        ui.close();
                    }
                    ui.button(if no_matches {
                        "Use folder anyway"
                    } else {
                        "Use this folder"
                    })
                    .clicked()
                })
                .inner
            });
        if modal.inner {
            if let Err(error) = self.apply_relink(&relink, ctx) {
                self.status = format!("Could not locate project folder: {error}");
                self.relink = Some(relink);
            }
        } else if !modal.should_close() {
            self.relink = Some(relink);
        }
    }

    fn apply_relink(&mut self, relink: &Relink, ctx: &egui::Context) -> io::Result<()> {
        if !self.imports.is_empty() || self.deletion.is_some() || self.organization.is_some() {
            return Err(io::Error::other("Finish the pending file operation first."));
        }
        let current = self.relink_candidate(&relink.project, relink.root.clone())?;
        if current.matched == 0 && relink.matched > 0 {
            return Err(io::Error::other(
                "The matching files changed. Choose the folder again.",
            ));
        }
        self.flush()?;
        let mut settings = self.settings.clone();
        let project = settings
            .projects
            .iter_mut()
            .find(|project| project.id == relink.project)
            .ok_or_else(|| io::Error::other("Project is no longer registered."))?;
        project.root = relink.root.clone();
        let project = project.clone();
        storage::save(&self.data.join("settings.json"), &settings)?;
        self.settings = settings;
        let active = self.active.take().expect("validated active project");
        let excluded = storage::project_exclusions(&project.root, &self.data);
        self.thumbnails.clear_view();
        self.preview_editor = None;
        self.preview_loading = None;
        self.quick_preview = None;
        self.center_on = None;
        let mut relinked = Active::new(project, active.layout, excluded, ctx);
        relinked.history = active.history;
        self.active = Some(relinked);
        self.status = "Project folder updated.".into();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::Instant};

    #[test]
    fn failed_canvas_save_leaves_project_and_navigation_in_place() -> io::Result<()> {
        let fixture = tempfile::tempdir()?;
        let ctx = egui::Context::default();
        let first = fixture.path().join("first");
        let second = fixture.path().join("second");
        fs::create_dir(&first)?;
        fs::create_dir(&second)?;
        let data = fixture.path().join("data");
        let mut grid = Grid::open(data.clone(), &ctx, Instant::now())?;
        grid.add_project(first.clone(), false, &ctx);
        let active = grid.active.as_mut().unwrap();
        let id = active.project.id.clone();
        active.layout.pan = [32., 13.];
        active.mark_edited(&ctx);
        let layout = data.join("layouts").join(format!("{id}.json"));
        fs::create_dir_all(&layout)?;
        let history = grid.back_projects.clone();
        grid.add_project(second.clone(), false, &ctx);
        assert_eq!(grid.active.as_ref().unwrap().project.root, first);
        assert_eq!(grid.back_projects, history);
        assert!(grid.pending_transition.is_some());
        fs::remove_dir(&layout)?;
        grid.flush()?;
        let transition = grid.pending_transition.take().unwrap();
        grid.complete_transition(transition, &ctx);
        assert_eq!(grid.active.as_ref().unwrap().project.root, second);
        assert_eq!(
            storage::load::<super::super::Layout>(&layout)?.pan,
            [32., 13.]
        );
        Ok(())
    }

    #[test]
    fn relinking_keeps_project_identity_and_saved_card_positions() -> io::Result<()> {
        let fixture = tempfile::tempdir()?;
        let ctx = egui::Context::default();
        let original = fixture.path().join("original");
        let moved = fixture.path().join("moved");
        fs::create_dir(&original)?;
        fs::create_dir(&moved)?;
        fs::write(moved.join("file.txt"), "text")?;
        let mut grid = Grid::open(fixture.path().join("data"), &ctx, Instant::now())?;
        grid.add_project(original, false, &ctx);
        let active = grid.active.as_mut().unwrap();
        active.add_file("file.txt".into(), Some([42., 17.]));
        active.mark_edited(&ctx);
        let id = active.project.id.clone();
        let candidate = grid.relink_candidate(&id, moved.clone())?;
        assert_eq!(candidate.matched, 1);
        grid.apply_relink(&candidate, &ctx)?;
        let active = grid.active.as_ref().unwrap();
        assert_eq!(active.project.id, id);
        assert_eq!(active.project.root, moved);
        assert_eq!(active.layout.cards[0].point, [42., 17.]);
        assert!(active.pending_scan.is_some());
        Ok(())
    }
}
