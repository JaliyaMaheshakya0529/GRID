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

struct State {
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
}

impl Reporter {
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
    pub(super) fn background_import(&self, project: &str) -> Option<(String, Option<f32>)> {
        let job = self
            .imports
            .iter()
            .filter(|job| job.project == project)
            .min_by_key(|job| matches!(job.state.lock().unwrap().phase, Phase::Queued))?;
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
        Some((label, fraction))
    }
}
