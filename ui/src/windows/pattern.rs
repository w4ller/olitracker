//! Pattern window (UI_SPEC "Pattern window"): the editable song grid.
//!
//! The grid shows one order (all channels) of the song. Each cell has a note,
//! instrument, volume and effect fields; columns the current [`TargetProfile`]
//! does not support are greyed but never hidden or cleared. The keyboard is
//! primary: arrows move (Left/Right across fields, Shift+Left/Right across
//! channels), piano-style keys enter notes **on the note column only**, hex digits
//! enter instrument/volume/effect fields (shared keys `C`, `D`, `E`, `B`, `2`, `3`,
//! `5`, `6`, `7` are digits there and never play — see [`key_target`]; instrument and
//! effect fields are bytes that shift per keystroke, the volume field is one nibble
//! that a keystroke sets), Delete clears, Tab writes OFF. Edits go through the
//! `Song` and push an undo snapshot.
//!
//! [`TargetProfile`]: olitracker_core::song::TargetProfile

use eframe::egui;
use olitracker_core::song::NOTE_PAUSE;

use super::{hex_digit, note_semitone, take_hex_if, take_key, take_key_mod, take_note, take_text};
use crate::app::{AuditionSource, EditFocus, FieldKind, OliTrackerApp};

/// Where one keystroke goes while the pattern grid owns the keyboard.
///
/// Resolved from the **cursor column first**, so a hex column never sends a shared
/// key (`C`, `D`, `E`, `B`, `2`, `3`, `5`, `6`, `7`) through the note-key table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyTarget {
    /// Piano note: auditions in both edit modes, and with EDIT ON is written into
    /// the note column ([`OliTrackerApp::try_enter_note`] gates the write).
    Note,
    /// Hex nibble for the cursor field; written only with EDIT ON.
    Hex,
    /// Not a pattern key here: no write, and no audition.
    None,
}

/// Decide where `key` goes from the cursor column and the edit mode.
///
/// * **Note column:** note keys are [`KeyTarget::Note`] in *both* edit modes (they
///   audition always; the write is gated downstream). Hex-only keys (`A`, `F`,
///   `0`, `1`, `4`, `8`, `9`) do nothing there.
/// * **Instrument / volume / effect kind / effect param:** the field is a hex
///   byte, so a hex key is a [`KeyTarget::Hex`] digit with EDIT ON and is ignored
///   (`None`: no write, **no audition**) with EDIT OFF. Note-only keys
///   (`Z`, `S`, `X`, `V`, `G`, `H`, `N`, `J`, `M`, `,`, `Q`, `W`, `R`, `T`, `Y`,
///   `U`, `I`) are `None`: they never play and never write a note.
///
/// Everything else (arrows, Tab, Delete, octave keys, clipboard) is handled before
/// this decision and keeps working in every column.
pub fn key_target(column: FieldKind, key: egui::Key, edit_mode: bool) -> KeyTarget {
    match column {
        FieldKind::Note => {
            if note_semitone(key).is_some() {
                KeyTarget::Note
            } else {
                KeyTarget::None
            }
        }
        // Any other column is a hex field: the note-key table is not consulted.
        FieldKind::Instrument
        | FieldKind::Volume
        | FieldKind::EffectKind(_)
        | FieldKind::EffectParam(_) => {
            if edit_mode && hex_digit(key).is_some() {
                KeyTarget::Hex
            } else {
                KeyTarget::None
            }
        }
    }
}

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
            "arrows move · tab = OFF · letters = notes (note col) · \
             hex = ins/vol/fx (never notes) · del clears · enter play/stop · \
             space edit on/off · ctrl+c/x/v/a · ctrl+z/y undo/redo",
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
    // Don't edit the grid behind the file browser dialog.
    if app.browser.is_some() {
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

    // Data entry: the **cursor column** picks the key map before anything else, so
    // a hex column never consults the note-key table and a note column never eats a
    // hex digit. `key_target` owns that decision (pure, unit-tested): it returns
    // `Note` only on the note column (audition always, write gated by edit mode) and
    // `Hex` only on instrument/volume/effect columns with EDIT ON, so with EDIT OFF
    // a hex column consumes nothing and auditions nothing. `try_*` still gate the
    // write itself.
    let column = app.field_kind(app.cursor_local());
    match column {
        FieldKind::Note => {
            if let Some(semitone) = take_note(ctx) {
                app.try_enter_note(semitone);
            }
        }
        _ => {
            if let Some(digit) =
                take_hex_if(ctx, |key| key_target(column, key, app.edit_mode) == KeyTarget::Hex)
            {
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

/// Size of the channel-header mute toggle, in points. Small enough to sit next to
/// the `CHn` label without moving the grid by more than the icon's width.
const SPEAKER_SIZE: egui::Vec2 = egui::vec2(15.0, 13.0);

/// Paint the channel-header **speaker toggle** and return whether it was clicked.
///
/// The icon is drawn with the [`egui::Painter`] on purpose: the default egui font
/// has no speaker glyph, so an emoji would render as a box. `ch` is 0-based and
/// only used for the tooltip; the audio state itself lives in
/// [`OliTrackerApp::mute`] (the caller toggles it with
/// [`OliTrackerApp::toggle_mute`]).
fn speaker_toggle(ui: &mut egui::Ui, ch: usize, muted: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(SPEAKER_SIZE, egui::Sense::click());
    if !ui.is_rect_visible(rect) {
        return false;
    }
    // Hover feedback, so the icon reads as a button.
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, 2.0, egui::Color32::from_gray(72));
    }
    paint_speaker(ui.painter(), rect, muted);
    response
        .on_hover_text(format!("Mute/unmute channel {}", ch + 1))
        .clicked()
}

/// Draw the speaker: a cone plus two sound waves when audible, a dimmed cone with
/// a cross where the waves would be when muted.
///
/// The shapes come from [`speaker_shapes`] so the icon is unit-testable without a
/// `Ui` (it is painted, never a font glyph).
fn paint_speaker(painter: &egui::Painter, rect: egui::Rect, muted: bool) {
    for shape in speaker_shapes(rect, muted) {
        painter.add(shape);
    }
}

/// The speaker glyph for `rect` as painter shapes: `[cone, wave 1, wave 2]` when
/// audible, `[cone, cross stroke, cross stroke]` when muted.
fn speaker_shapes(rect: egui::Rect, muted: bool) -> Vec<egui::Shape> {
    let color = if muted { DIM } else { egui::Color32::from_gray(210) };
    let stroke = egui::Stroke::new(1.0, color);
    let left = rect.left() + 1.0;
    let mid = rect.center().y;
    let half_h = rect.height() * 0.30;
    let w = rect.width() * 0.20;
    let tip = left + w * 2.0;

    // Body: a small back box widening into the cone (a convex hexagon).
    let mut shapes = vec![egui::Shape::convex_polygon(
        vec![
            egui::pos2(left, mid - half_h * 0.5),
            egui::pos2(left + w, mid - half_h * 0.5),
            egui::pos2(tip, mid - half_h),
            egui::pos2(tip, mid + half_h),
            egui::pos2(left + w, mid + half_h * 0.5),
            egui::pos2(left, mid + half_h * 0.5),
        ],
        color,
        egui::Stroke::NONE,
    )];

    if muted {
        // Cross where the waves would be: unmistakably "silent".
        let centre = egui::pos2(tip + rect.width() * 0.17, mid);
        let r = rect.height() * 0.20;
        shapes.push(egui::Shape::line_segment(
            [centre + egui::vec2(-r, -r), centre + egui::vec2(r, r)],
            stroke,
        ));
        shapes.push(egui::Shape::line_segment(
            [centre + egui::vec2(-r, r), centre + egui::vec2(r, -r)],
            stroke,
        ));
    } else {
        // Two waves, as short arcs around the cone tip.
        for radius in [rect.width() * 0.26, rect.width() * 0.47] {
            let points: Vec<egui::Pos2> = (0..=8)
                .map(|i| {
                    let angle = -0.7 + 1.4 * i as f32 / 8.0;
                    egui::pos2(tip - 0.5 + radius * angle.cos(), mid + radius * angle.sin())
                })
                .collect();
            shapes.push(egui::Shape::line(points, stroke));
        }
    }
    shapes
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
                // Channel header row: a mute toggle + CHn and the pattern index
                // shown/played here.
                ui.label("");
                for ch in 0..channels {
                    for local in 0..fpc {
                        if local == 0 {
                            let header = match app.pattern_of(ch) {
                                Some(idx) => format!("CH{} {:02X}", ch + 1, idx),
                                None => format!("CH{} --", ch + 1),
                            };
                            // Speaker toggle first, then the label: the grid keeps
                            // one column width for every row, so the icon only
                            // shifts the whole grid by its own width.
                            let muted = app.is_muted(ch);
                            if speaker_toggle(ui, ch, muted) {
                                app.toggle_mute(ch);
                            }
                            let mut text = egui::RichText::new(header).small().strong();
                            if muted {
                                text = text.color(DIM);
                            }
                            let hover = if muted {
                                format!("CH{} is muted — audio only", ch + 1)
                            } else {
                                format!("CH{} is audible", ch + 1)
                            };
                            ui.label(text).on_hover_text(hover);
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

#[cfg(test)]
mod tests {
    use super::*;
    use olitracker_core::song::{Song, Target};

    /// A blank song with the pattern grid owning the keyboard.
    fn grid_app(local: usize, edit_mode: bool) -> OliTrackerApp {
        let mut app = OliTrackerApp::default();
        app.song = Song::new(Target::Th3V03);
        app.pattern_len_edit = app.song.pattern_length as u32;
        app.current_order = 0;
        app.cursor = crate::app::PatternCursor { row: 0, field: local };
        app.edit_mode = edit_mode;
        app.focus = EditFocus::Pattern;
        app
    }

    /// Press `key` once, then run the pattern keyboard handler on that frame.
    fn press(app: &mut OliTrackerApp, key: egui::Key) {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::default(),
            }],
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| handle_input(app, ctx));
    }

    fn cell(app: &OliTrackerApp) -> olitracker_core::song::Row {
        let pat = app.pattern_of(0).unwrap();
        app.song.row(0, pat, 0).unwrap().clone()
    }

    #[test]
    fn note_column_note_key_writes_the_note() {
        let mut app = grid_app(0, true);
        press(&mut app, egui::Key::C);
        assert_eq!(cell(&app).note, Some(app.octave * 12 + 4));
    }

    #[test]
    fn hex_columns_write_ambiguous_letter_keys_as_digits() {
        // C is both a note key (semitone 4) and hex 0xC: on a hex column it must
        // write the digit, never the note.
        for local in [1usize, 2, 3, 4] {
            let mut app = grid_app(local, true);
            press(&mut app, egui::Key::C);
            let row = cell(&app);
            assert_eq!(row.note, None, "field {local}: no note written");
            match app.field_kind(local) {
                FieldKind::Instrument => assert_eq!(row.instrument, Some(0x0C)),
                FieldKind::Volume => assert_eq!(row.volume, Some(0x0C)),
                FieldKind::EffectKind(_) => assert_eq!(row.effect_at(0).map(|e| e.kind), Some(0x0C)),
                FieldKind::EffectParam(_) => assert_eq!(row.effect_at(0).map(|e| e.param), Some(0x0C)),
                FieldKind::Note => panic!("field {local} is not a hex column"),
            }
        }
    }

    #[test]
    fn hex_columns_write_ambiguous_digit_keys_as_digits() {
        // 2/3/5/6/7 are note keys of the upper row and hex digits.
        for (key, digit) in [
            (egui::Key::Num2, 2u8),
            (egui::Key::Num3, 3),
            (egui::Key::Num5, 5),
            (egui::Key::Num6, 6),
            (egui::Key::Num7, 7),
        ] {
            let mut app = grid_app(1, true);
            press(&mut app, key);
            let row = cell(&app);
            assert_eq!(row.note, None);
            assert_eq!(row.instrument, Some(digit), "{key:?} on the instrument column");
        }
    }

    #[test]
    fn hex_columns_ignore_note_only_keys() {
        for local in [1usize, 2, 3, 4] {
            let mut app = grid_app(local, true);
            for key in [egui::Key::Z, egui::Key::S, egui::Key::Q, egui::Key::U] {
                press(&mut app, key);
            }
            let row = cell(&app);
            assert_eq!(row.note, None, "field {local}: note-only keys never write notes");
            assert_eq!(row.instrument, None, "field {local}: they are not hex digits");
        }
    }

    #[test]
    fn note_column_ignores_hex_only_keys() {
        let mut app = grid_app(0, true);
        for key in [egui::Key::A, egui::Key::F, egui::Key::Num0, egui::Key::Num9] {
            press(&mut app, key);
        }
        assert_eq!(cell(&app).note, None);
    }

    #[test]
    fn edit_off_writes_nothing_but_still_consumes() {
        let mut app = grid_app(1, false);
        press(&mut app, egui::Key::C);
        assert_eq!(cell(&app).instrument, None, "EDIT OFF: no hex write");
    }

    /// Keys that are both hex digits and piano keys (`C`, `D`, `E`, `B`, `2`, `3`,
    /// `5`, `6`, `7`).
    const AMBIGUOUS: [egui::Key; 9] = [
        egui::Key::C,
        egui::Key::D,
        egui::Key::E,
        egui::Key::B,
        egui::Key::Num2,
        egui::Key::Num3,
        egui::Key::Num5,
        egui::Key::Num6,
        egui::Key::Num7,
    ];

    /// Keys that only the piano row owns.
    const NOTE_ONLY: [egui::Key; 17] = [
        egui::Key::Z,
        egui::Key::S,
        egui::Key::X,
        egui::Key::V,
        egui::Key::G,
        egui::Key::H,
        egui::Key::N,
        egui::Key::J,
        egui::Key::M,
        egui::Key::Comma,
        egui::Key::Q,
        egui::Key::W,
        egui::Key::R,
        egui::Key::T,
        egui::Key::Y,
        egui::Key::U,
        egui::Key::I,
    ];

    /// Keys that are only hex digits.
    const HEX_ONLY: [egui::Key; 7] = [
        egui::Key::A,
        egui::Key::F,
        egui::Key::Num0,
        egui::Key::Num1,
        egui::Key::Num4,
        egui::Key::Num8,
        egui::Key::Num9,
    ];

    /// The four hex columns of a channel (`fields_per_channel` = 5 with one effect).
    const HEX_COLUMNS: [FieldKind; 4] = [
        FieldKind::Instrument,
        FieldKind::Volume,
        FieldKind::EffectKind(0),
        FieldKind::EffectParam(0),
    ];

    /// Navigation/transport/clipboard keys: never data entry, in any column.
    const NON_DATA: [egui::Key; 12] = [
        egui::Key::ArrowUp,
        egui::Key::ArrowDown,
        egui::Key::ArrowLeft,
        egui::Key::ArrowRight,
        egui::Key::Tab,
        egui::Key::Delete,
        egui::Key::Backspace,
        egui::Key::Slash,
        egui::Key::Space,
        egui::Key::Enter,
        egui::Key::OpenBracket,
        egui::Key::Escape,
    ];

    #[test]
    fn key_target_note_column_is_note_for_piano_keys_in_both_edit_modes() {
        // The note column is the only place where a key plays (and writes) a note;
        // EDIT OFF keeps the audition and only drops the write.
        for edit_mode in [true, false] {
            for key in AMBIGUOUS.into_iter().chain(NOTE_ONLY) {
                assert_eq!(
                    key_target(FieldKind::Note, key, edit_mode),
                    KeyTarget::Note,
                    "note column, {key:?}, edit_mode {edit_mode}"
                );
            }
        }
    }

    #[test]
    fn key_target_note_column_ignores_hex_only_keys() {
        for edit_mode in [true, false] {
            for key in HEX_ONLY {
                assert_eq!(
                    key_target(FieldKind::Note, key, edit_mode),
                    KeyTarget::None,
                    "note column, {key:?}, edit_mode {edit_mode}"
                );
            }
        }
    }

    #[test]
    fn key_target_hex_columns_take_ambiguous_keys_as_hex_with_edit_on() {
        // C D E B 2 3 5 6 7 are digits here, never notes, and never audition.
        for column in HEX_COLUMNS {
            for key in AMBIGUOUS.into_iter().chain(HEX_ONLY) {
                assert_eq!(
                    key_target(column, key, true),
                    KeyTarget::Hex,
                    "{column:?}, {key:?}, EDIT ON"
                );
            }
        }
    }

    #[test]
    fn key_target_hex_columns_ignore_everything_with_edit_off() {
        // EDIT OFF: no write, and (per the audition gate) no note either.
        for column in HEX_COLUMNS {
            for key in AMBIGUOUS
                .into_iter()
                .chain(NOTE_ONLY)
                .chain(HEX_ONLY)
                .chain(NON_DATA)
            {
                assert_eq!(
                    key_target(column, key, false),
                    KeyTarget::None,
                    "{column:?}, {key:?}, EDIT OFF"
                );
            }
        }
    }

    #[test]
    fn key_target_hex_columns_never_see_the_note_key_table() {
        // Note-only keys stay silent on hex columns, with EDIT ON as well.
        for column in HEX_COLUMNS {
            for key in NOTE_ONLY {
                assert_eq!(
                    key_target(column, key, true),
                    KeyTarget::None,
                    "{column:?}, {key:?}, EDIT ON"
                );
            }
        }
    }

    #[test]
    fn key_target_ignores_navigation_and_transport_keys_in_every_column() {
        // Arrows, Tab, Delete/Backspace, octave `/`, Space, Enter and Esc are
        // handled before the column decision and must never be data entry.
        for column in [FieldKind::Note].into_iter().chain(HEX_COLUMNS) {
            for edit_mode in [true, false] {
                for key in NON_DATA {
                    assert_eq!(
                        key_target(column, key, edit_mode),
                        KeyTarget::None,
                        "{column:?}, {key:?}, edit_mode {edit_mode}"
                    );
                }
            }
        }
    }

    #[test]
    fn hex_and_note_maps_agree_with_the_tracker_rows() {
        // Guard rail for the two key maps `key_target` relies on.
        for key in AMBIGUOUS {
            assert!(hex_digit(key).is_some(), "{key:?} is a digit");
            assert!(note_semitone(key).is_some(), "{key:?} is a piano key");
        }
        for key in HEX_ONLY {
            assert!(hex_digit(key).is_some());
            assert!(note_semitone(key).is_none(), "{key:?} is not a piano key");
        }
        for key in NOTE_ONLY {
            assert!(hex_digit(key).is_none(), "{key:?} is not a digit");
            assert!(note_semitone(key).is_some());
        }
    }

    /// Points in a stroked shape (`0` for a filled non-path shape).
    fn path_points(shape: &egui::Shape) -> usize {
        match shape {
            egui::Shape::Path(path) => path.points.len(),
            egui::Shape::LineSegment { .. } => 2,
            _ => 0,
        }
    }

    #[test]
    fn the_speaker_icon_stays_inside_its_cell() {
        // The icon is painted (the default egui font has no speaker glyph), so its
        // geometry is checked here instead of in a screenshot: every shape must
        // stay inside the allocated cell, or it would overlap the CHn label.
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, SPEAKER_SIZE);
        for muted in [false, true] {
            let shapes = speaker_shapes(rect, muted);
            assert_eq!(shapes.len(), 3, "cone + two waves/cross strokes (muted: {muted})");
            for shape in &shapes {
                let bounds = shape.visual_bounding_rect();
                assert!(
                    rect.contains_rect(bounds),
                    "muted {muted}: {bounds:?} leaves {rect:?}"
                );
            }
        }
    }

    #[test]
    fn the_speaker_icon_shows_waves_when_audible_and_a_cross_when_muted() {
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, SPEAKER_SIZE);
        let audible = speaker_shapes(rect, false);
        let muted = speaker_shapes(rect, true);
        // Audible: two 9-point arcs (waves). Muted: two 2-point strokes (a cross).
        assert_eq!(
            audible[1..].iter().map(path_points).collect::<Vec<_>>(),
            vec![9, 9],
            "the audible icon draws two waves"
        );
        assert_eq!(
            muted[1..].iter().map(path_points).collect::<Vec<_>>(),
            vec![2, 2],
            "the muted icon draws a cross"
        );
        // Both share the same body, so only the "sound" mark changes.
        assert_eq!(
            path_points(&audible[0]),
            path_points(&muted[0]),
            "the cone is the same in both states"
        );
    }
}
