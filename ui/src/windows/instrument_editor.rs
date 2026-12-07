//! Instrument editor (UI_SPEC "Instrument editor"). Placeholder: shows the
//! selected instrument read-only. Rename/source/volume editing comes later.

use eframe::egui;
use olitracker_core::song::InstrumentSource;

use crate::app::OliTrackerApp;

/// Render the instrument editor into the given UI (inside the right side panel).
pub fn show(app: &OliTrackerApp, ui: &mut egui::Ui) {
    ui.heading("Instrument");
    match app.song.instruments.get(app.selection.instrument) {
        Some(ins) => {
            ui.label(format!("name: {}", ins.name));
            let source = match ins.source {
                InstrumentSource::Wavetable(i) => format!("wavetable {i:02X}"),
                InstrumentSource::Sample(i) => format!("sample {i:02X}"),
            };
            ui.label(format!("source: {source}"));
            ui.label(format!("volume: {}", ins.volume));
        }
        None => {
            ui.weak("no instrument selected");
        }
    }
    ui.label(egui::RichText::new("editor not implemented yet (step 8b)").weak());
}
