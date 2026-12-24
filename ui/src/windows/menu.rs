//! Top menu: File / Edit / Settings / Window / Help (UI_SPEC "Top menu").
//!
//! Step 8a wires the menu structure and the global actions that need no editing
//! logic: New/Open/Save/Save As/Export/Quit, window show/hide, About. Undo/Redo
//! and Settings are visible but disabled until later steps.

use eframe::egui;

use crate::app::{BlockedDiscard, EditFocus, OliTrackerApp};
use olitracker_core::import_th3::RoundTrip;

/// Render the menu bar. Called from the top panel in [`crate::app`].
pub fn menu_bar(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    egui::menu::bar(ui, |ui| {
        ui.menu_button("File", |ui| {
            if ui.button("New").clicked() {
                app.request_discard(BlockedDiscard::New);
                ui.close_menu();
            }
            if ui.button("Open .olt…").clicked() {
                app.request_discard(BlockedDiscard::Open);
                ui.close_menu();
            }
            if ui
                .button("Import .bin…")
                .on_hover_text(
                    "Read a released TH3 binary (0x03/0x04/0x05) back into a project; \
                     the file is re-exported and checked byte for byte",
                )
                .clicked()
            {
                app.request_discard(BlockedDiscard::Import);
                ui.close_menu();
            }
            if ui.button("Save").clicked() {
                app.save();
                ui.close_menu();
            }
            if ui.button("Save As…").clicked() {
                app.save_as_dialog();
                ui.close_menu();
            }
            ui.separator();
            if ui
                .button("Import WAV…")
                .on_hover_text("Import a PCM WAV file as a new sample (source resolution)")
                .clicked()
            {
                app.import_wav_dialog();
                ui.close_menu();
            }
            ui.separator();
            if ui.button("Export…").clicked() {
                app.windows.export_popup = true;
                ui.close_menu();
            }
            ui.separator();
            if ui.button("Quit").clicked() {
                app.request_discard(BlockedDiscard::Quit);
                ui.close_menu();
            }
        });

        ui.menu_button("Edit", |ui| {
            let undo = format!("Undo ({})", app.undo.depth());
            if ui
                .add_enabled(app.undo.can_undo(), egui::Button::new(undo))
                .clicked()
            {
                app.undo_edit();
                ui.close_menu();
            }
            if ui
                .add_enabled(app.undo.can_redo(), egui::Button::new("Redo"))
                .clicked()
            {
                app.redo_edit();
                ui.close_menu();
            }
            ui.separator();
            if ui.button("Cut").clicked() {
                app.focus = EditFocus::Pattern;
                app.cut_selection();
                ui.close_menu();
            }
            if ui.button("Copy").clicked() {
                app.focus = EditFocus::Pattern;
                app.copy_selection();
                ui.close_menu();
            }
            if ui.button("Paste").clicked() {
                app.focus = EditFocus::Pattern;
                app.paste_clipboard();
                ui.close_menu();
            }
            if ui.button("Select All").clicked() {
                app.select_all();
                ui.close_menu();
            }
        });

        ui.menu_button("Settings", |ui| {
            ui.add_enabled(false, egui::Button::new("Preferences"));
        });

        ui.menu_button("View", |ui| {
            ui.checkbox(&mut app.windows.left, "Left column (orders + lists)");
            ui.checkbox(&mut app.windows.editors, "Editors (instrument/wavetable/sample)");
            ui.checkbox(&mut app.windows.pattern, "Pattern");
            ui.separator();
            ui.checkbox(&mut app.windows.speed, "Speed / transport");
            ui.checkbox(&mut app.windows.export_popup, "Export");
            ui.separator();
            if ui.button("Reset layout").clicked() {
                app.windows.reset();
                ui.close_menu();
            }
        });

        ui.menu_button("Help", |ui| {
            if ui.button("About").clicked() {
                app.show_about = true;
                ui.close_menu();
            }
        });
    });
}

/// Render the About window when Help → About has opened it.
pub fn about(app: &mut OliTrackerApp, ctx: &egui::Context) {
    if !app.show_about {
        return;
    }
    let mut open = app.show_about;
    egui::Window::new("About olitracker")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .show(ctx, |ui| {
            ui.heading("olitracker");
            ui.label("egui frontend for the olitracker music tracker.");
            ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
            ui.label("Step 8b: editable Pattern + Orders windows.");
        });
    app.show_about = open;
}

/// Render the TH3 import report after File → Import .bin… replaced the song: which
/// file was read (name and SHA-256) and how long one row is, what the file held,
/// whether re-exporting the imported project is byte-identical to it, and every
/// value the frozen format could not represent.
///
/// The title is neutral on purpose: 0x03/0x04/0x05 files are round-tripped.
/// 0x06 is an experimental export target (Decision 27), but an imported file's
/// tables are kept verbatim and never re-exported, so there is no round-trip
/// check for it.
pub fn import_report(app: &mut OliTrackerApp, ctx: &egui::Context) {
    let Some(report) = app.import_report.as_ref() else {
        return;
    };
    let mut open = true;
    let mut close = false;
    egui::Window::new("TH3 import report")
        .collapsible(false)
        .resizable(true)
        .default_width(560.0)
        .open(&mut open)
        .show(ctx, |ui| {
            if report.round_trip.is_identical() {
                ui.label(
                    egui::RichText::new("Re-export is byte-identical to the file.")
                        .strong()
                        .color(egui::Color32::from_rgb(120, 200, 120)),
                );
            } else if report.round_trip.is_normalized() {
                ui.label(
                    egui::RichText::new(
                        "Volume table normalized to the canonical rows (info); everything else re-exports identically.",
                    )
                    .strong()
                    .color(egui::Color32::from_rgb(150, 190, 230)),
                );
            } else if matches!(report.round_trip, RoundTrip::Unreproducible(_)) {
                // 0x06 is an experimental export target, but an imported file's
                // tables are kept verbatim, so there is nothing to compare against.
                ui.label(
                    egui::RichText::new(
                        "Not re-exported: imported 0x06 tables are kept verbatim, so there is no re-export check.",
                    )
                    .strong()
                    .color(egui::Color32::from_rgb(150, 190, 230)),
                );
            } else {
                ui.label(
                    egui::RichText::new("Re-export differs from the file:")
                        .strong()
                        .color(egui::Color32::from_rgb(230, 180, 90)),
                );
            }
            egui::ScrollArea::vertical()
                .max_height(320.0)
                .show(ui, |ui| {
                    // Monospace so the byte offsets in a warning line up.
                    ui.monospace(report.text());
                });
            if ui.button("Close").clicked() {
                close = true;
            }
        });
    if close || !open {
        app.import_report = None;
        crate::windows::surrender_focus(ctx);
    }
}
