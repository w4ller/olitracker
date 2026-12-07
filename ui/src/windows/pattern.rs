//! Pattern window (UI_SPEC "Pattern window"). Placeholder for now: the
//! milestone-2 read-only stub grid, moved out of the old central panel. The
//! keyboard-driven editor is milestone 3.

use eframe::egui;

use crate::app::OliTrackerApp;

/// Render the pattern area into the given UI (inside the central panel).
pub fn show(app: &OliTrackerApp, ui: &mut egui::Ui) {
    ui.label("Pattern editor stub - milestone 3");
    ui.label("Preview plays the built-in demo arpeggio; the grid is read-only for now.");
    ui.separator();
    egui::Grid::new("pattern_grid").striped(true).show(ui, |ui| {
        ui.label("row");
        for ch in 0..app.song.target.channel_count() {
            ui.label(format!("CH{}  note ins vol fx", ch + 1));
        }
        ui.end_row();
        for row in 0..16 {
            ui.monospace(format!("{row:02X}"));
            for _ch in 0..app.song.target.channel_count() {
                ui.monospace("...  ..  ..  ...");
            }
            ui.end_row();
        }
    });
}
