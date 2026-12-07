//! Wavetable editor (UI_SPEC "Wavetable editor"). Placeholder: shows the selected
//! wavetable's name/width/height read-only. Drawing, Dec/Hex views, presets, WAV
//! import and preview come later.

use eframe::egui;

use crate::app::OliTrackerApp;

/// Render the wavetable editor into the given UI (inside the right side panel).
pub fn show(app: &OliTrackerApp, ui: &mut egui::Ui) {
    ui.heading("Wavetable");
    match app.song.wavetables.get(app.selection.wavetable) {
        Some(wt) => {
            ui.label(format!("name: {}", wt.name));
            ui.label(format!("width: {}", wt.width));
            ui.label(format!("height: {}", wt.height));
            ui.label(format!("points: {}", wt.points.len()));
        }
        None => {
            ui.weak("no wavetable selected");
        }
    }
    ui.label(egui::RichText::new("editor not implemented yet (step 8b)").weak());
}
