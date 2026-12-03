use eframe::egui;
use std::path::PathBuf;

#[derive(Default)]
struct Proof {
    file: Option<PathBuf>,
    status: String,
}

fn main() -> eframe::Result {
    eframe::run_native(
        "Grid. drag proof",
        eframe::NativeOptions::default(),
        Box::new(|_| Ok(Box::<Proof>::default())),
    )
}

impl eframe::App for Proof {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Grid. drag proof");
            ui.label("Drop a PNG here to copy it into Images.");
            for path in ctx
                .input(|input| input.raw.dropped_files.clone())
                .into_iter()
                .filter_map(|file| file.path)
            {
                let target = std::env::var_os("GRID_PROOF_DIR")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| std::env::temp_dir().join("Grid-drag-proof"))
                    .join("Images");
                let Some(name) = path.file_name() else {
                    continue;
                };
                let copy = target.join(name);
                match std::fs::create_dir_all(&target).and_then(|_| std::fs::copy(&path, &copy)) {
                    Ok(_) => self.file = Some(copy),
                    Err(error) => self.status = error.to_string(),
                }
            }
            if let Some(path) = &self.file {
                ui.label(path.display().to_string());
                if ui
                    .add(egui::Button::new("Drag file out").sense(egui::Sense::drag()))
                    .drag_started()
                {
                    let result = drag::start_drag(
                        frame,
                        drag::DragItem::Files(vec![path.clone()]),
                        drag::Image::File(path.clone()),
                        |_, _| {},
                        drag::Options::default(),
                    );
                    self.status = format!("{result:?}");
                }
            }
            ui.label(&self.status);
        });
    }
}
