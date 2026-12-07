//! Orders window (UI_SPEC "Orders window"). Placeholder: shows the order list as
//! a read-only grid (one column per channel, pattern index shown in hex). The
//! add/remove/reorder/edit actions come in a later step.

use eframe::egui;

use crate::app::OliTrackerApp;

/// Render the orders grid into the given UI (inside the left side panel).
pub fn show(app: &OliTrackerApp, ui: &mut egui::Ui) {
    ui.heading("Orders");
    ui.label(egui::RichText::new("read-only (editing later)").weak());

    let channels = app.song.target.channel_count();
    egui::ScrollArea::vertical()
        .max_height(180.0)
        .show(ui, |ui| {
            egui::Grid::new("orders_grid").striped(true).show(ui, |ui| {
                ui.label("ord");
                for ch in 0..channels {
                    ui.label(format!("CH{}", ch + 1));
                }
                ui.end_row();
                for (o, order) in app.song.orders.iter().enumerate() {
                    ui.monospace(format!("{o:02X}"));
                    for ch in 0..channels {
                        let idx = order.get(ch).copied().unwrap_or(0);
                        ui.monospace(format!("{idx:02X}"));
                    }
                    ui.end_row();
                }
            });
        });
}
