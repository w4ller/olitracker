//! Instruments / Wavetables / Samples lists (UI_SPEC "Instruments / Wavetables /
//! Samples lists"). Placeholder: navigation only. Clicking an entry updates the
//! current selection so the editors can display it; add/duplicate/delete/rename/
//! reorder come later. IDs are shown in hex (they are editor indices).

use eframe::egui;

use crate::app::OliTrackerApp;

/// Render the three flat lists into the given UI (inside the left side panel).
pub fn show(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    ui.heading("Lists");
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.collapsing("Instruments", |ui| {
            if app.song.instruments.is_empty() {
                ui.weak("(none)");
            }
            for (i, ins) in app.song.instruments.iter().enumerate() {
                let selected = app.selection.instrument == i;
                if ui
                    .selectable_label(selected, format!("{i:02X}  {}", ins.name))
                    .clicked()
                {
                    app.selection.instrument = i;
                }
            }
        });

        ui.collapsing("Wavetables", |ui| {
            if app.song.wavetables.is_empty() {
                ui.weak("(none)");
            }
            for (i, wt) in app.song.wavetables.iter().enumerate() {
                let selected = app.selection.wavetable == i;
                if ui
                    .selectable_label(selected, format!("{i:02X}  {}", wt.name))
                    .clicked()
                {
                    app.selection.wavetable = i;
                }
            }
        });

        ui.collapsing("Samples", |ui| {
            if app.song.samples.is_empty() {
                ui.weak("(none)");
            }
            for (i, sample) in app.song.samples.iter().enumerate() {
                let selected = app.selection.sample == i;
                if ui
                    .selectable_label(selected, format!("{i:02X}  {}", sample.name))
                    .clicked()
                {
                    app.selection.sample = i;
                }
            }
        });
    });
}
