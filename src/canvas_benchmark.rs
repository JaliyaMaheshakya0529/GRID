use super::{Active, Card, Grid, Layout, Project, Wire, egui, fs};
use egui::{Modifiers, Pos2, Rect, pos2, vec2};
use std::{io, path::PathBuf, time::Instant};

#[test]
#[ignore = "Run in release mode to measure canvas CPU frame times"]
fn canvas_pan_and_zoom_baseline() -> io::Result<()> {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path().join("project");
    fs::create_dir(&root)?;
    for id in 1..=620 {
        fs::write(
            root.join(format!("file-{id}.txt")),
            "A preview fixture for GRID.",
        )?;
    }
    for count in [1_000, 10_000] {
        for titles_only in [false, true] {
            let ctx = egui::Context::default();
            let mut grid = Grid::open(fixture.path().join("app"), &ctx, Instant::now())?;
            grid.settings.canvas_titles_only = titles_only;
            let cards = (1..=count)
                .map(|id| Card {
                    identity: None,
                    id,
                    path: PathBuf::from(format!("file-{id}.txt")),
                    point: [
                        ((id - 1) % 50) as f32 * 225.0,
                        ((id - 1) / 50) as f32 * 145.0,
                    ],
                    present: id <= 620,
                    stamp: None,
                    search_text: String::new(),
                })
                .collect();
            let horizontal = (1..count).filter(|id| id % 50 != 0).map(|id| (id, id + 1));
            let vertical = (1..=count - 50).map(|id| (id, id + 50));
            let wires = horizontal
                .chain(vertical)
                .map(|(from, to)| Wire {
                    from,
                    to,
                    label: String::new(),
                })
                .collect::<Vec<_>>();
            let wire_count = wires.len();
            grid.active = Some(Active::new(
                Project {
                    id: "benchmark".into(),
                    root: root.clone(),
                    managed: false,
                },
                Layout {
                    cards,
                    wires,
                    ..Default::default()
                },
                Vec::new(),
                &ctx,
            ));
            let mut frame = eframe::Frame::_new_kittest();
            for mode in ["pan", "zoom"] {
                let mut times = Vec::with_capacity(200);
                for step in 0..230 {
                    let direction = if step % 40 < 20 { 1.0 } else { -1.0 };
                    let event = if mode == "pan" {
                        egui::Event::MouseWheel {
                            unit: egui::MouseWheelUnit::Point,
                            delta: vec2(3.5, 5.0) * direction,
                            modifiers: Modifiers::NONE,
                        }
                    } else {
                        egui::Event::Zoom(1.015_f32.powf(direction))
                    };
                    let started = Instant::now();
                    let _ = ctx.run(
                        egui::RawInput {
                            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 800.0))),
                            events: vec![egui::Event::PointerMoved(pos2(600.0, 350.0)), event],
                            ..Default::default()
                        },
                        |ctx| {
                            grid.thumbnails.begin_frame(ctx);
                            egui::CentralPanel::default()
                                .show(ctx, |ui| grid.canvas(ui, ctx, &mut frame));
                            grid.thumbnails.submit();
                        },
                    );
                    if step >= 30 {
                        times.push(started.elapsed().as_secs_f64() * 1_000.0);
                    }
                }
                times.sort_by(f64::total_cmp);
                println!(
                    "{count} cards, {wire_count} wires, thumbnails {}, {mode}: median {:.2} ms, p95 {:.2} ms",
                    if titles_only { "off" } else { "on" },
                    times[99],
                    times[189]
                );
            }
        }
    }
    Ok(())
}
