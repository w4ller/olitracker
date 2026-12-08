//! Top menu: File / Edit / Settings / Window / Help (UI_SPEC "Top menu").
//!
//! Step 8a wires the menu structure and the global actions that need no editing
//! logic: New/Open/Save/Save As/Export/Quit, window show/hide, About. Undo/Redo
//! and Settings are visible but disabled until later steps.

use eframe::egui;

use crate::app::{EditFocus, OliTrackerApp};

/// Render the menu bar. Called from the top panel in [`crate::app`].
pub fn menu_bar(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    egui::menu::bar(ui, |ui| {
        ui.menu_button("File", |ui| {
            if ui.button("New").clicked() {
                app.new_song();
                ui.close_menu();
            }
            if ui.button("Open .olt…").clicked() {
                app.open_dialog();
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
                app.quit_requested = true;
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

        ui.menu_button("Window", |ui| {
            ui.checkbox(&mut app.windows.orders, "Orders");
            ui.checkbox(&mut app.windows.pattern, "Pattern");
            ui.checkbox(
                &mut app.windows.lists,
                "Lists (instruments/wavetables/samples)",
            );
            ui.separator();
            ui.checkbox(&mut app.windows.instrument_editor, "Instrument editor");
            ui.checkbox(&mut app.windows.wavetable_editor, "Wavetable editor");
            ui.checkbox(&mut app.windows.sample_editor, "Sample editor");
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
