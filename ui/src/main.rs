//! olitracker-ui: egui frontend. Milestone 1 skeleton:
//! transport panel (target, BPM, pattern length) + pattern grid stub.

use eframe::egui;
use olitracker_core::song::{Song, Target};

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1024.0, 720.0]),
        ..Default::default()
    };
    eframe::run_native(
        "olitracker",
        options,
        Box::new(|_cc| Box::new(OliTrackerApp::default())),
    )
}

struct OliTrackerApp {
    song: Song,
}

impl Default for OliTrackerApp {
    fn default() -> Self {
        OliTrackerApp {
            song: Song::new(Target::Th3V03),
        }
    }
}

impl eframe::App for OliTrackerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        egui::TopBottomPanel::top("transport").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("olitracker");
                ui.separator();

                egui::ComboBox::from_label("target")
                    .selected_text(format!("{:?}", self.song.target))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.song.target, Target::Th3V03, "TH3 0x03 (3ch)");
                        ui.selectable_value(&mut self.song.target, Target::Th3V04, "TH3 0x04 (2ch+PCM)");
                        ui.selectable_value(&mut self.song.target, Target::Th3V05, "TH3 0x05 (3ch simple)");
                    });

                ui.add(egui::DragValue::new(&mut self.song.bpm).clamp_range(32..=255).prefix("BPM "));

                let mut len = self.song.pattern_length as u32;
                if ui
                    .add(egui::DragValue::new(&mut len).clamp_range(1..=256).prefix("pattern length "))
                    .changed()
                {
                    // TODO(ui): resize existing patterns preserving data.
                    self.song.pattern_length = len as usize;
                }
            });
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.label("Pattern editor stub - milestone 2");
            ui.separator();
            egui::Grid::new("pattern_grid").striped(true).show(ui, |ui| {
                ui.label("row");
                for ch in 0..self.song.target.channel_count() {
                    ui.label(format!("CH{}  note ins vol fx", ch + 1));
                }
                ui.end_row();
                for row in 0..16 {
                    ui.monospace(format!("{row:02X}"));
                    for _ch in 0..self.song.target.channel_count() {
                        ui.monospace("...  ..  ..  ...");
                    }
                    ui.end_row();
                }
            });
        });
    }
}
