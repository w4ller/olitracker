//! Orders window (UI_SPEC "Orders window"): arrange patterns per channel.
//!
//! One column per channel, one pattern index per cell (hex). Clicking a row shows
//! it in the pattern window; clicking a cell then typing hex edits its pattern
//! index (clamped to an existing pattern). Buttons add / duplicate / remove an
//! order and create a new pattern. All edits push an undo snapshot. The order (and
//! its cells) currently sounding during playback is highlighted green.

use eframe::egui;

use super::{take_hex, take_key};
use crate::app::{EditFocus, OliTrackerApp};

/// Background of the orders edit cursor cell.
const CURSOR_BG: egui::Color32 = egui::Color32::from_rgb(52, 82, 132);
/// Background of the order row that is currently playing.
const PLAY_BG: egui::Color32 = egui::Color32::from_rgb(28, 66, 38);

/// Render the orders grid into the given UI (inside the left side panel).
pub fn show(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    handle_input(app, ui.ctx());
    ui.heading("Orders");

    ui.horizontal(|ui| {
        if ui.button("+ order").clicked() {
            app.add_order();
        }
        if ui.button("dup").clicked() {
            app.duplicate_order();
        }
        if ui.button("remove").clicked() {
            app.remove_order();
        }
        if ui.button("+ pattern").clicked() {
            app.create_pattern();
        }
    });
    ui.label(
        egui::RichText::new(
            "click a row to show it · click a cell then type hex (Ins/Delete = add/remove)",
        )
        .small()
        .weak(),
    );
    ui.separator();

    let channels = app.channel_count();
    // Snapshot orders so we can mutate `app` while iterating the grid.
    let orders = app.song.orders.clone();
    let current = app.current_order;
    let cursor = app.order_cursor;
    let focus_orders = app.focus == EditFocus::Orders;
    // Order currently playing back, if any (shared with the audio callback).
    let playing_order = app.playing_position().map(|(order, _)| order);

    egui::ScrollArea::vertical()
        .max_height(220.0)
        .show(ui, |ui| {
            egui::Grid::new("orders_grid")
                .striped(true)
                .show(ui, |ui| {
                    ui.label("ord");
                    for ch in 0..channels {
                        ui.label(format!("CH{}", ch + 1));
                    }
                    ui.end_row();

                    for (o, order) in orders.iter().enumerate() {
                        let is_playing = playing_order == Some(o);
                        // Order index: bold when it is the shown order, green when
                        // it is the order currently playing back.
                        let mut ord_rt = egui::RichText::new(format!("{o:02X}")).monospace();
                        if o == current {
                            ord_rt = ord_rt.strong();
                        }
                        if is_playing {
                            ord_rt = ord_rt
                                .color(egui::Color32::LIGHT_GREEN)
                                .background_color(PLAY_BG);
                        }
                        let ord_resp = ui.add(
                            egui::Label::new(ord_rt)
                                .selectable(false)
                                .sense(egui::Sense::click()),
                        );
                        if ord_resp.clicked() {
                            super::surrender_focus(ui.ctx());
                            app.focus = EditFocus::Orders;
                            app.select_order(o);
                        }
                        for ch in 0..channels {
                            let idx = order.get(ch).copied().unwrap_or(0);
                            let mut rt = egui::RichText::new(format!("{idx:02X}")).monospace();
                            if focus_orders && cursor == (o, ch) {
                                rt = rt.background_color(CURSOR_BG);
                            } else if is_playing {
                                rt = rt
                                    .color(egui::Color32::LIGHT_GREEN)
                                    .background_color(PLAY_BG);
                            }
                            let resp = ui.add(
                                egui::Label::new(rt).selectable(false).sense(egui::Sense::click()),
                            );
                            if resp.clicked() {
                                super::surrender_focus(ui.ctx());
                                app.focus = EditFocus::Orders;
                                app.order_cursor = (o, ch);
                                app.select_order(o);
                            }
                        }
                        ui.end_row();
                    }
                });
        });
}

/// Process keyboard editing for the orders window (only when it has focus).
fn handle_input(app: &mut OliTrackerApp, ctx: &egui::Context) {
    if app.focus != EditFocus::Orders || ctx.wants_keyboard_input() {
        return;
    }
    if app.dialog.is_some() {
        return;
    }
    if take_key(ctx, egui::Key::ArrowUp) {
        app.order_move_row(-1);
    }
    if take_key(ctx, egui::Key::ArrowDown) {
        app.order_move_row(1);
    }
    if take_key(ctx, egui::Key::ArrowLeft) {
        app.order_move_channel(-1);
    }
    if take_key(ctx, egui::Key::ArrowRight) {
        app.order_move_channel(1);
    }
    if take_key(ctx, egui::Key::Insert) {
        app.add_order();
    }
    if take_key(ctx, egui::Key::Delete) {
        app.remove_order();
    }
    if ctx.input(|i| i.modifiers.command || i.modifiers.alt) {
        return;
    }
    if let Some(digit) = take_hex(ctx) {
        app.enter_order_hex(digit);
    }
}
