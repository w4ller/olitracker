//! TH3 export popup (UI_SPEC "Export popup"). Placeholder: an overlay window
//! opened by File → Export (or the Window menu). Actual `.bin` export, the
//! used-objects summary and the exporter warnings come in a later step. Export
//! behaviour on disk is unchanged from before this milestone (nothing here).

use eframe::egui;

use crate::app::OliTrackerApp;

/// Render the export popup if it is open (an overlay window, not a panel).
pub fn show(app: &mut OliTrackerApp, ctx: &egui::Context) {
    if !app.windows.export_popup {
        return;
    }
    let mut open = app.windows.export_popup;
    egui::Window::new("Export")
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(360.0)
        .show(ctx, |ui| {
            ui.heading("Export TH3 .bin");
            ui.label(format!("target: {}", app.song.target.name()));
            ui.separator();
            ui.label(
                egui::RichText::new("Not implemented yet (export is a later step).").weak(),
            );
        });
    app.windows.export_popup = open;
}
