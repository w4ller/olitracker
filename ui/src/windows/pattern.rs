//! Pattern window (UI_SPEC "Pattern window"): the editable song grid.
//!
//! The grid shows one order (all channels) of the song. Each cell has a note,
//! instrument, volume and effect fields; columns the current [`TargetProfile`]
//! does not support are greyed but never hidden or cleared. The keyboard is
//! primary: arrows move (Left/Right across fields, Shift+Left/Right across
//! channels), piano-style keys enter notes, hex digits enter
//! instrument/volume/effect bytes, Delete clears, Tab writes OFF. Edits go
//! through the `Song` and push an undo snapshot.
//!
//! [`TargetProfile`]: olitracker_core::song::TargetProfile

use eframe::egui;
use olitracker_core::song::NOTE_PAUSE;

use super::{take_hex, take_key, take_key_mod, take_note, take_text};
use crate::app::{AuditionSource, EditFocus, FieldKind, OliTrackerApp};

/// Background of the cursor's field.
const CURSOR_BG: egui::Color32 = egui::Color32::from_rgb(52, 82, 132);
/// Background of a cell block selection.
const SEL_BG: egui::Color32 = egui::Color32::from_rgb(56, 58, 92);
/// Background of the single cursor cell's other fields.
const SEL_CELL_BG: egui::Color32 = egui::Color32::from_rgb(40, 44, 60);
/// Background of the playing row (when it is not selected).
const PLAY_BG: egui::Color32 = egui::Color32::from_rgb(28, 66, 38);
/// Subtle banding applied to every beat row (`rows_per_beat`).
const BEAT_BG: egui::Color32 = egui::Color32::from_rgb(34, 36, 44);
/// Grey text for a column the target does not support.
const DIM: egui::Color32 = egui::Color32::from_gray(115);
/// Dim text for an empty field.
const EMPTY: egui::Color32 = egui::Color32::from_gray(90);
/// Colour for an OFF (note-off) cell.
const OFF_COLOR: egui::Color32 = egui::Color32::from_rgb(220, 160, 80);

/// Pitch classes indexed by `n % 12` (matches the `.olt` note spelling).
const NOTE_CLASSES: [&str; 12] = [
    "C-", "C#", "D-", "D#", "E-", "F-", "F#", "G-", "G#", "A-", "A#", "B-",
];

/// Format a note number as a musical name (`C-3`, `C#4`, `OFF`).
fn note_name(n: u8) -> String {
    if n >= NOTE_PAUSE {
        return "OFF".to_owned();
    }
    format!("{}{}", NOTE_CLASSES[(n % 12) as usize], n / 12)
}

/// Render the pattern area into the given UI (inside the central panel).
pub fn show(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    // Follow the playing order while playing (toolbar toggle, on by default). This
    // only switches which order is shown; the edit cursor is untouched, so
    // turning follow off lets you keep editing a different order during playback.
    if app.follow_playback {
        if let Some((order, _row)) = app.playing_position() {
            if order < app.song.orders.len() && order != app.current_order {
                app.current_order = order;
            }
        }
    }
    handle_input(app, ui.ctx());
    pattern_toolbar(app, ui);
    ui.separator();
    pattern_grid(app, ui);
}

/// Toolbar: order/octave controls, block actions and the playhead readout.
fn pattern_toolbar(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.heading("Pattern");
        ui.separator();
        // Edit-mode indicator (Space toggles it): a visible colour change so the
        // user knows whether keys will write to the grid. Clickable too.
        let (edit_label, edit_color) = if app.edit_mode {
            ("EDIT ON", egui::Color32::LIGHT_GREEN)
        } else {
            ("EDIT OFF", egui::Color32::from_rgb(214, 120, 60))
        };
        if ui
            .add(egui::Button::new(
                egui::RichText::new(edit_label).color(edit_color).strong(),
            ))
            .clicked()
        {
            app.edit_mode = !app.edit_mode;
        }
        ui.separator();
        ui.label(format!("order {:02X}", app.current_order));
        ui.checkbox(&mut app.follow_playback, "follow")
            .on_hover_text("While playing, keep the pattern window on the playing order.");
        ui.separator();
        ui.label(format!("oct {}", app.octave));
        if ui.small_button("oct-").clicked() {
            app.octave_down();
        }
        if ui.small_button("oct+").clicked() {
            app.octave_up();
        }
        ui.separator();
        if ui.button("Copy").clicked() {
            app.focus = EditFocus::Pattern;
            app.copy_selection();
        }
        if ui.button("Cut").clicked() {
            app.focus = EditFocus::Pattern;
            app.cut_selection();
        }
        if ui.button("Paste").clicked() {
            app.focus = EditFocus::Pattern;
            app.paste_clipboard();
        }
        if ui.button("Clear").clicked() {
            app.focus = EditFocus::Pattern;
            app.delete();
        }
        if ui.button("Sel all").clicked() {
            app.select_all();
        }
        ui.separator();
        if ui
            .button("+row")
            .on_hover_text("Insert an empty row at the cursor (shift down, keep length).")
            .clicked()
        {
            app.focus = EditFocus::Pattern;
            app.insert_row();
        }
        if ui
            .button("-row")
            .on_hover_text("Delete the row at the cursor (shift up, keep length).")
            .clicked()
        {
            app.focus = EditFocus::Pattern;
            app.delete_row();
        }
        ui.separator();
        // Effect-column count. Reducing below a column that holds data asks for
        // confirmation (Song::effects_lost_if_reduced_to); growing is immediate.
        let mut cols = app.song.effect_columns as u32;
        let fx_resp = ui.add(
            egui::DragValue::new(&mut cols)
                .clamp_range(1..=8u32)
                .prefix("fx cols "),
        );
        if fx_resp.changed() {
            app.focus = EditFocus::Pattern;
            app.request_effect_columns(cols as usize);
        }
        ui.separator();
        match app.playing_position() {
            Some((order, row)) => {
                ui.colored_label(
                    egui::Color32::LIGHT_GREEN,
                    format!("play {order:02X}:{row:02X}"),
                );
            }
            None => {
                ui.weak("stopped");
            }
        }
    });
    ui.label(
        egui::RichText::new(
            "arrows move · tab = OFF · letters = notes · hex = ins/vol/fx · \
             del clears · enter play/stop · space edit on/off · ctrl+c/x/v/a · \
             ctrl+z/y undo/redo",
        )
        .small()
        .weak(),
    );
}

/// Process keyboard editing for the pattern window (only when it has focus and
/// no text field is capturing input).
fn handle_input(app: &mut OliTrackerApp, ctx: &egui::Context) {
    if app.focus != EditFocus::Pattern || ctx.wants_keyboard_input() {
        return;
    }
    // Don't edit the grid behind the modal path dialog.
    if app.dialog.is_some() {
        return;
    }
    let shift = ctx.input(|i| i.modifiers.shift);

    // Tab writes OFF into the current channel's note column (it replaced the old
    // backtick binding). egui's Tab focus move is cancelled up front in
    // `OliTrackerApp::update` (`absorb_tab_focus`) while editing; here we just
    // consume the key so it is handled once. Shift+Tab is unassigned but still
    // consumed; column navigation is Left/Right only (below).
    if take_key_mod(ctx, egui::Modifiers::SHIFT, egui::Key::Tab) {
        // Shift+Tab: intentionally unassigned.
    } else if take_key(ctx, egui::Key::Tab) {
        app.try_enter_off();
    }
    if take_key(ctx, egui::Key::ArrowUp) {
        app.move_row(-1, shift);
    }
    if take_key(ctx, egui::Key::ArrowDown) {
        app.move_row(1, shift);
    }
    if shift {
        if take_key(ctx, egui::Key::ArrowLeft) {
            app.move_channel(-1, true);
        }
        if take_key(ctx, egui::Key::ArrowRight) {
            app.move_channel(1, true);
        }
    } else {
        if take_key(ctx, egui::Key::ArrowLeft) {
            app.move_field(-1, false);
        }
        if take_key(ctx, egui::Key::ArrowRight) {
            app.move_field(1, false);
        }
    }

    if take_key(ctx, egui::Key::Delete) {
        app.try_delete();
    }
    // Octave: numpad "/" (down) and "*" (up) are primary (Italian keyboard);
    // `[` / `]` stay as secondary. egui 0.27 has no numpad key variants, so `/`
    // and `*` arrive as text events; `Key::Slash` also covers the main-keyboard
    // `/`. Using `|` (not `||`) so every source is consumed even if one matched.
    let octave_down = take_key(ctx, egui::Key::Slash)
        | take_text(ctx, "/")
        | take_key(ctx, egui::Key::OpenBracket);
    if octave_down {
        app.octave_down();
    }
    let octave_up = take_text(ctx, "*") | take_key(ctx, egui::Key::CloseBracket);
    if octave_up {
        app.octave_up();
    }

    // Ctrl+A selects all. Copy/Cut/Paste arrive as `Event::Copy`/`Cut`/`Paste`
    // (not key events) in egui 0.27 and are handled globally in `update`, so they
    // are not read here.
    let command = ctx.input(|i| i.modifiers.command);
    if command {
        if take_key_mod(ctx, egui::Modifiers::COMMAND, egui::Key::A) {
            app.select_all();
        }
        return;
    }
    if ctx.input(|i| i.modifiers.alt) {
        return;
    }

    // Data entry: notes on the note field, hex on the byte/effect fields. The
    // `try_*` helpers honor edit mode (OFF => key is consumed but nothing written).
    match app.field_kind(app.cursor_local()) {
        FieldKind::Note => {
            if let Some(semitone) = take_note(ctx) {
                app.try_enter_note(semitone);
            }
        }
        _ => {
            if let Some(digit) = take_hex(ctx) {
                app.try_enter_hex(digit);
            }
        }
    }
}

/// Render one field as `(text, is_empty, is_off)`. Text is padded so adjacent
/// fields form contiguous monospace columns (note=4 chars, byte fields=3, effect
/// kind=2 with the param directly after it).
fn field_display(app: &OliTrackerApp, row: usize, ch: usize, local: usize) -> (String, bool, bool) {
    let cell = app
        .pattern_of(ch)
        .and_then(|pat| app.song.row(ch, pat, row));
    match app.field_kind(local) {
        FieldKind::Note => match cell.and_then(|c| c.note) {
            Some(n) if n >= NOTE_PAUSE => ("OFF ".to_owned(), false, true),
            Some(n) => (format!("{} ", note_name(n)), false, false),
            None => ("... ".to_owned(), true, false),
        },
        FieldKind::Instrument => match cell.and_then(|c| c.instrument) {
            Some(v) => (format!("{v:02X} "), false, false),
            None => (".. ".to_owned(), true, false),
        },
        FieldKind::Volume => match cell.and_then(|c| c.volume) {
            Some(v) => (format!("{v:02X} "), false, false),
            None => (".. ".to_owned(), true, false),
        },
        FieldKind::EffectKind(col) => match cell.and_then(|c| c.effect_at(col)) {
            Some(e) => (format!("{:02X}", e.kind), false, false),
            None => ("..".to_owned(), true, false),
        },
        FieldKind::EffectParam(col) => match cell.and_then(|c| c.effect_at(col)) {
            Some(e) => (format!("{:02X} ", e.param), false, false),
            None => (".. ".to_owned(), true, false),
        },
    }
}

/// Whether the current target profile does not support this field's column.
fn unsupported(app: &OliTrackerApp, local: usize) -> bool {
    let profile = app.song.target.profile();
    match app.field_kind(local) {
        FieldKind::Note => false,
        FieldKind::Instrument => !profile.supports_instrument,
        FieldKind::Volume => !profile.supports_volume,
        FieldKind::EffectKind(_) | FieldKind::EffectParam(_) => !profile.supports_effects,
    }
}

/// Short header label for a local field index.
fn short_field_name(app: &OliTrackerApp, local: usize) -> &'static str {
    match app.field_kind(local) {
        FieldKind::Note => "note",
        FieldKind::Instrument => "in",
        FieldKind::Volume => "vl",
        FieldKind::EffectKind(_) => "fx",
        FieldKind::EffectParam(_) => "  ",
    }
}

/// Draw the scrollable pattern grid and handle mouse clicks (setting the cursor).
fn pattern_grid(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    let channels = app.channel_count();
    let fpc = app.fields_per_channel();
    let len = app.song.pattern_length;
    let rpb = app.song.rows_per_beat.max(1) as usize;
    let ((sel_r0, sel_r1), (sel_c0, sel_c1)) = app.selection_bounds();
    let has_block = sel_r0 != sel_r1 || sel_c0 != sel_c1;
    let cursor_row = app.cursor.row;
    let cursor_field = app.cursor.field;
    let playing_row = app
        .playing_position()
        .filter(|(order, _)| *order == app.current_order)
        .map(|(_, row)| row);

    egui::ScrollArea::both()
        .id_source("pattern_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(0.0, 1.0);
            egui::Grid::new("pattern_grid").show(ui, |ui| {
                // Channel header row: CHn + the pattern index shown/played here.
                ui.label("");
                for ch in 0..channels {
                    for local in 0..fpc {
                        if local == 0 {
                            let header = match app.pattern_of(ch) {
                                Some(idx) => format!("CH{} {:02X}", ch + 1, idx),
                                None => format!("CH{} --", ch + 1),
                            };
                            ui.label(egui::RichText::new(header).small().strong());
                        } else {
                            ui.label("");
                        }
                    }
                }
                ui.end_row();
                // Field-name header row.
                ui.label("");
                for _ch in 0..channels {
                    for local in 0..fpc {
                        ui.label(
                            egui::RichText::new(short_field_name(app, local)).small().weak(),
                        );
                    }
                }
                ui.end_row();

                for row in 0..len {
                    // Row number: emphasise beat rows and the playing row.
                    let mut rowtext = egui::RichText::new(format!("{row:02X}")).monospace();
                    if row % rpb == 0 {
                        rowtext = rowtext.color(egui::Color32::LIGHT_BLUE);
                    } else {
                        rowtext = rowtext.weak();
                    }
                    if Some(row) == playing_row {
                        rowtext = rowtext.strong().color(egui::Color32::LIGHT_GREEN);
                    }
                    ui.label(rowtext);

                    for ch in 0..channels {
                        for local in 0..fpc {
                            let field_index = ch * fpc + local;
                            let (text, empty, off) = field_display(app, row, ch, local);
                            let mut rt = egui::RichText::new(text).monospace();
                            if unsupported(app, local) {
                                rt = rt.color(DIM);
                            } else if empty {
                                rt = rt.color(EMPTY);
                            } else if off {
                                rt = rt.color(OFF_COLOR);
                            }
                            let is_cursor = row == cursor_row && field_index == cursor_field;
                            let in_sel = row >= sel_r0
                                && row <= sel_r1
                                && ch >= sel_c0
                                && ch <= sel_c1;
                            let is_play = Some(row) == playing_row;
                            let is_beat = row % rpb == 0;
                            let background = if is_cursor {
                                Some(CURSOR_BG)
                            } else if in_sel {
                                Some(if has_block { SEL_BG } else { SEL_CELL_BG })
                            } else if is_play {
                                Some(PLAY_BG)
                            } else if is_beat {
                                Some(BEAT_BG)
                            } else {
                                None
                            };
                            if let Some(bg) = background {
                                rt = rt.background_color(bg);
                            }
                            let resp = ui.add(
                                egui::Label::new(rt).selectable(false).sense(egui::Sense::click()),
                            );
                            if resp.clicked() {
                                // Clicking into the grid clears any text/DragValue
                                // focus (BPM, pattern length, …) so the tracker
                                // shortcuts work immediately.
                                super::surrender_focus(ui.ctx());
                                let extend = ui.input(|i| i.modifiers.shift);
                                app.focus = EditFocus::Pattern;
                                app.audition_source = AuditionSource::Pattern;
                                app.set_cursor(row, field_index, extend);
                            }
                        }
                    }
                    ui.end_row();
                }
            });
        });
}
