//! Sample editor (UI_SPEC "Sample editor"). Placeholder: shows the selected
//! sample's name/length/loop/quantize-source state read-only. WAV import, trim,
//! loop start and preview come later.

use eframe::egui;

use crate::app::OliTrackerApp;

/// Render the sample editor into the given UI (inside the right side panel).
pub fn show(app: &OliTrackerApp, ui: &mut egui::Ui) {
    ui.heading("Sample");
    match app.song.samples.get(app.selection.sample) {
        Some(sample) => {
            ui.label(format!("name: {}", sample.name));
            ui.label(format!("length: {} bytes", sample.data.len()));
            let loop_start = sample
                .loop_start
                .map(|s| s.to_string())
                .unwrap_or_else(|| "none".to_owned());
            ui.label(format!("loop start: {loop_start}"));
            let source = match &sample.source {
                Some(src) => format!("{} samples @ {} Hz", src.samples.len(), src.rate_hz),
                None => "legacy data (no source)".to_owned(),
            };
            ui.label(format!("source: {source}"));
        }
        None => {
            ui.weak("no sample selected");
        }
    }
    ui.label(egui::RichText::new("editor not implemented yet (step 8b)").weak());
}
