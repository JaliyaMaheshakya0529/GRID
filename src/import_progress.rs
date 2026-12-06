use super::{Grid, ImportResult, egui};
use std::{
    path::Path,
    sync::{Arc, Mutex, mpsc::Receiver},
};

#[derive(Clone, Copy)]
pub(super) enum Phase {
    Queued,
    Preparing,
    Naming(f32),
    Transferring(Option<f32>),
    Conflict,
    Finishing,
}

struct ImportCard {
    point: [f32; 2],
    name: String,
    texture: Option<egui::TextureHandle>,
    destination: Option<std::path::PathBuf>,
}

struct State {
    cards: Vec<Option<ImportCard>>,
    stop_naming: bool,
    total: usize,
    completed: usize,
    filename: String,
    phase: Phase,
}

pub(super) struct Job {
    pub project: String,
    pub result: Receiver<ImportResult>,
    state: Arc<Mutex<State>>,
}

pub(super) struct Reporter {
    state: Arc<Mutex<State>>,
    repaint: egui::Context,
}

impl Job {
    pub(super) fn new(
        project: String,
        total: usize,
        result: Receiver<ImportResult>,
        repaint: egui::Context,
    ) -> (Self, Reporter) {
        let state = Arc::new(Mutex::new(State {
            cards: Vec::new(),
            stop_naming: false,
            total,
            completed: 0,
            filename: String::new(),
            phase: Phase::Queued,
        }));
        let reporter = Reporter {
            state: state.clone(),
            repaint,
        };
        (
            Self {
                project,
                result,
                state,
            },
            reporter,
        )
    }

    pub fn stage(&self, paths: &[std::path::PathBuf], point: [f32; 2]) {
        self.state.lock().unwrap().cards = paths
            .iter()
            .enumerate()
            .map(|(i, path)| {
                path.is_file().then(|| ImportCard {
                    point: [
                        point[0] + (i % 4) as f32 * super::CELL.x,
                        point[1] + (i / 4) as f32 * super::CELL.y,
                    ],
                    name: path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    texture: None,
                    destination: None,
                })
            })
            .collect();
    }

    pub fn paint(
        &self,
        painter: &egui::Painter,
        origin: egui::Pos2,
        zoom: f32,
        active: &super::Active,
    ) {
        let state = self.state.lock().unwrap();
        for card in state.cards.iter().flatten() {
            if card
                .destination
                .as_ref()
                .is_some_and(|path| active.by_path.contains_key(path))
            {
                continue;
            }
            let rect = egui::Rect::from_min_size(
                origin + egui::Vec2::from(card.point) * zoom,
                super::CARD_SIZE * zoom,
            );
            if !painter.clip_rect().intersects(rect) {
                continue;
            }
            painter.rect_filled(rect, 8., egui::Color32::from_gray(54));
            if let Some(texture) = &card.texture {
                let mut preview = rect.shrink(4. * zoom);
                preview.max.y -= 23. * zoom;
                super::preview::paint(painter, preview, texture, 1., 0.);
            }
            let label = super::design::fit_line(
                painter,
                &card.name,
                egui::FontId::proportional(14. * zoom),
                egui::Color32::WHITE,
                rect.width() - 12. * zoom,
            );
            painter.galley(
                rect.left_bottom() + egui::vec2(6., -22.) * zoom,
                label,
                egui::Color32::WHITE,
            );
        }
    }

    pub fn can_stop(&self) -> bool {
        let state = self.state.lock().unwrap();
        !state.stop_naming
            && state
                .cards
                .iter()
                .flatten()
                .any(|card| card.destination.is_none())
    }

    pub fn stop(&self) {
        self.state.lock().unwrap().stop_naming = true;
    }
}

impl Reporter {
    pub fn stopped(&self) -> bool {
        self.state.lock().unwrap().stop_naming
    }

    pub fn thumbnail(&self, i: usize, image: &image::RgbaImage) {
        let pixels = egui::ColorImage::from_rgba_unmultiplied(
            [image.width() as usize, image.height() as usize],
            image.as_raw(),
        );
        let texture =
            self.repaint
                .load_texture("import-preview", pixels, egui::TextureOptions::LINEAR);
        if let Some(Some(card)) = self.state.lock().unwrap().cards.get_mut(i) {
            card.texture = Some(texture);
        }
        self.repaint.request_repaint();
    }

    pub fn finish_card(&self, i: usize, result: &std::io::Result<super::storage::Imported>) {
        let mut state = self.state.lock().unwrap();
        if let Some(slot) = state.cards.get_mut(i) {
            match result {
                Ok(super::storage::Imported::Added(path)) => {
                    if let Some(card) = slot {
                        card.name = path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned();
                        card.destination = Some(path.clone());
                    }
                }
                _ => *slot = None,
            }
        }
        self.repaint.request_repaint();
    }

    pub(super) fn start(&self, completed: usize, path: &Path) {
        let mut state = self.state.lock().unwrap();
        state.completed = completed;
        state.filename = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        state.phase = Phase::Preparing;
        drop(state);
        self.repaint.request_repaint();
    }

    pub(super) fn phase(&self, phase: Phase) {
        self.state.lock().unwrap().phase = phase;
        self.repaint.request_repaint();
    }
}

#[test]
fn reports_the_current_import_phase_until_the_worker_finishes() -> std::io::Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = egui::Context::default();
    let mut grid = Grid::open(dir.path().join("data"), &ctx, std::time::Instant::now())?;
    let (sender, receiver) = std::sync::mpsc::channel();
    let project = "test-project";
    let (job, reporter) = Job::new(project.into(), 2, receiver, ctx.clone());
    grid.imports.push(job);
    assert_eq!(grid.background_import(project).unwrap().1, Some(0.));
    let file = dir.path().join("incoming.txt");
    std::fs::write(&file, "import preview")?;
    let job = &grid.imports[0];
    job.stage(&[file], [10., 20.]);
    assert!(job.can_stop());
    job.stop();
    assert!(reporter.stopped());
    assert!(!job.can_stop());
    reporter.finish_card(0, &Ok(super::storage::Imported::Added("kept.txt".into())));
    assert_eq!(
        job.state.lock().unwrap().cards[0].as_ref().unwrap().name,
        "kept.txt"
    );
    assert!(grid.background_import("another-project").is_none());

    reporter.start(1, Path::new("document.docx"));
    reporter.phase(Phase::Naming(0.35));
    let (name, value) = grid.background_import(project).unwrap();
    assert_eq!(name, "Naming · 1/2 done · document.docx");
    assert_eq!(value, Some(0.35));
    reporter.phase(Phase::Transferring(None));
    assert_eq!(grid.background_import(project).unwrap().1, None);
    reporter.phase(Phase::Transferring(Some(0.75)));
    assert_eq!(grid.background_import(project).unwrap().1, Some(0.75));
    drop(sender);
    grid.finish_imports(&ctx);
    assert!(grid.background_import(project).is_none());
    Ok(())
}

impl Grid {
    pub(super) fn displayed_import(&self, project: &str) -> Option<&Job> {
        self.imports.iter().filter(|job| job.project == project)
            .min_by_key(|job| matches!(job.state.lock().unwrap().phase, Phase::Queued))
    }

    #[cfg(test)]
    pub(super) fn background_import(&self, project: &str) -> Option<(String, Option<f32>)> {
        self.displayed_import(project).map(Job::progress)
    }
}

impl Job {
    pub(super) fn progress(&self) -> (String, Option<f32>) {
        let job = self;
        let state = job.state.lock().unwrap();
        let (action, fraction) = match state.phase {
            Phase::Queued => ("Import queued", Some(0.)),
            Phase::Preparing => ("Preparing", None),
            Phase::Naming(value) => ("Naming", Some(value)),
            Phase::Transferring(value) => ("Importing", value),
            Phase::Conflict => (
                "Waiting for file choice",
                Some(state.completed as f32 / state.total.max(1) as f32),
            ),
            Phase::Finishing => ("Finishing import", Some(1.)),
        };
        let label = match state.phase {
            Phase::Queued => format!("{action} · {} items", state.total),
            Phase::Finishing => format!("{action} · {0}/{0} done", state.total),
            _ => format!(
                "{action} · {}/{} done · {}",
                state.completed, state.total, state.filename
            ),
        };
        (label, fraction)
    }
}
