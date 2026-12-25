//! Pattern window (UI_SPEC "Pattern window"): the editable song grid.
//!
//! The grid shows one order (all channels) of the song. Each cell has a note,
//! instrument, volume and effect fields; columns the current [`TargetProfile`]
//! does not support are greyed but never hidden or cleared. The keyboard is
//! primary: arrows move (Left/Right across sub-column fields; Shift+arrows
//! extend a cell-level rectangular selection), piano-style keys enter notes
//! **on the note column only** (the note + the selected instrument; the cell
//! volume is left empty/inherited and the cursor advances by the session
//! `edit_step` rows (default 1), see [`OliTrackerApp::try_enter_note`]), hex digits
//! enter instrument/volume/effect fields (shared keys `C`, `D`, `E`, `B`, `2`, `3`,
//! `5`, `6`, `7` are digits there and never play — see [`key_target`]; instrument and
//! effect fields are bytes that shift per keystroke, the volume field is one nibble
//! that a keystroke sets, and hex entry never moves the cursor), Delete clears,
//! Tab writes OFF. Edits go through the `Song` and push an undo snapshot.
//!
//! [`TargetProfile`]: olitracker_core::song::TargetProfile

use eframe::egui;
use olitracker_core::song::NOTE_PAUSE;

use super::pattern_geometry::{GridGeometry, GridLayout, CELL_PAD_L, HEADER_ROWS};
use super::{hex_digit, note_semitone, take_hex_if, take_key, take_key_mod, take_note, take_text};
use crate::app::{AuditionSource, EditFocus, FieldKind, OliTrackerApp};

/// Where one keystroke goes while the pattern grid owns the keyboard.
///
/// Resolved from the **cursor column first**, so a hex column never sends a shared
/// key (`C`, `D`, `E`, `B`, `2`, `3`, `5`, `6`, `7`) through the note-key table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyTarget {
    /// Piano note: auditions in both edit modes, and with EDIT ON is written into
    /// the note column ([`OliTrackerApp::try_enter_note`] gates the write and
    /// advances the cursor by the session `edit_step` rows, default 1).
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
    // backtick binding) and then advances the cursor by `edit_step` rows
    // (default 1), like note entry (`try_enter_off`). egui's Tab focus move is
    // cancelled up front in
    // `OliTrackerApp::update` (`absorb_tab_focus`) while editing; here we just
    // consume the key so it is handled once. Shift+Tab is unassigned but still
    // consumed (no write, no move); column navigation is Left/Right only (below).
    // With EDIT OFF `take_note`/`try_*` drop the write and the cursor stays put.
    if take_key_mod(ctx, egui::Modifiers::SHIFT, egui::Key::Tab) {
        // Shift+Tab: intentionally unassigned.
    } else if take_key(ctx, egui::Key::Tab) {
        app.try_enter_off();
    }
    // Escape drops the cell selection without moving the cursor.
    if take_key(ctx, egui::Key::Escape) {
        app.clear_selection();
    }
    if take_key(ctx, egui::Key::ArrowUp) {
        app.move_row(-1, shift);
    }
    if take_key(ctx, egui::Key::ArrowDown) {
        app.move_row(1, shift);
    }
    if shift {
        if take_key(ctx, egui::Key::ArrowLeft) {
            app.extend_selection(0, -1);
        }
        if take_key(ctx, egui::Key::ArrowRight) {
            app.extend_selection(0, 1);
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
    // (not key events) in egui 0.27 and are handled globally in
    // `OliTrackerApp::frame` (shared with the Edit menu and the toolbar above),
    // so they are not read here.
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

/// Render one field as `(text, is_empty, is_off)`.
///
/// The text is **not** padded: the column width comes from
/// [`GridGeometry`](super::pattern_geometry::GridGeometry), so an empty cell (`...`,
/// `..`) occupies exactly the same box as a filled one. Every field paints at most
/// three monospace glyphs (a note name, `OFF` or a two-digit hex byte), which is what
/// the fixed widths are sized for.
fn field_display(app: &OliTrackerApp, row: usize, ch: usize, local: usize) -> (String, bool, bool) {
    let cell = app
        .pattern_of(ch)
        .and_then(|pat| app.song.row(ch, pat, row));
    match app.field_kind(local) {
        FieldKind::Note => match cell.and_then(|c| c.note) {
            Some(n) if n >= NOTE_PAUSE => ("OFF".to_owned(), false, true),
            Some(n) => (note_name(n), false, false),
            None => ("...".to_owned(), true, false),
        },
        FieldKind::Instrument => match cell.and_then(|c| c.instrument) {
            Some(v) => (format!("{v:02X}"), false, false),
            None => ("..".to_owned(), true, false),
        },
        FieldKind::Volume => match cell.and_then(|c| c.volume) {
            Some(v) => (format!("{v:02X}"), false, false),
            None => ("..".to_owned(), true, false),
        },
        FieldKind::EffectKind(col) => match cell.and_then(|c| c.effect_at(col)) {
            Some(e) => (format!("{:02X}", e.kind), false, false),
            None => ("..".to_owned(), true, false),
        },
        FieldKind::EffectParam(col) => match cell.and_then(|c| c.effect_at(col)) {
            Some(e) => (format!("{:02X}", e.param), false, false),
            None => ("..".to_owned(), true, false),
        },
    }
}

/// Paint the channel-header **speaker toggle** at `rect` and return whether it was
/// clicked.
///
/// The icon is drawn with the [`egui::Painter`] on purpose: the default egui font
/// has no speaker glyph, so an emoji would render as a box. `rect` always comes from
/// [`GridLayout::speaker_icon`](super::pattern_geometry::GridLayout::speaker_icon) — a
/// fixed slot inside the channel header block — so the icon can never widen a data
/// column. `ch` is 0-based and only used for the tooltip; the audio state itself
/// lives in [`OliTrackerApp::mute`] (the caller toggles it with
/// [`OliTrackerApp::toggle_mute`]).
fn speaker_toggle(ui: &mut egui::Ui, rect: egui::Rect, ch: usize, muted: bool) -> bool {
    let response = ui.interact(
        rect,
        ui.make_persistent_id(("pattern_mute", ch)),
        egui::Sense::click(),
    );
    if !ui.is_rect_visible(rect) {
        return false;
    }
    // Hover feedback, so the icon reads as a button.
    if response.hovered() {
        ui.painter()
            .rect_filled(rect.expand(1.0), 2.0, egui::Color32::from_gray(72));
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

/// Short header label for a local field index (`""` for the effect-parameter
/// column, which stays unlabeled under the `fx` kind label of the same effect).
///
/// The label never sizes a column (see [`GridGeometry`]), so it does not need
/// padding: a widened or blank label cannot move a column.
fn short_field_name(app: &OliTrackerApp, local: usize) -> &'static str {
    match app.field_kind(local) {
        FieldKind::Note => "note",
        FieldKind::Instrument => "in",
        FieldKind::Volume => "vl",
        FieldKind::EffectKind(_) => "fx",
        FieldKind::EffectParam(_) => "",
    }
}

/// Draw the two header rows from the grid geometry: for every channel the fixed
/// speaker-icon slot + `CHn NN` label, then the field-name row.
///
/// The field-name cells come from [`GridLayout::field_header`], the same function
/// that places the data cells ([`GridLayout::cell`]), so a header label always sits
/// exactly over its column whatever the label and the cell contain.
fn paint_headers(app: &OliTrackerApp, ui: &egui::Ui, layout: &GridLayout) {
    let small = egui::TextStyle::Small.resolve(ui.style());
    let strong = ui.style().visuals.strong_text_color();
    let weak = ui.style().visuals.weak_text_color();
    let painter = ui.painter();
    let geom = layout.geom;
    for ch in 0..geom.channels {
        let text = match app.pattern_of(ch) {
            Some(idx) => format!("CH{} {:02X}", ch + 1, idx),
            None => format!("CH{} --", ch + 1),
        };
        // The label starts right after the icon slot: the slot is a fixed part of
        // the block, so the icon can never shift or widen the columns.
        let label = layout.channel_label(ch);
        painter.text(
            egui::pos2(label.left(), label.center().y),
            egui::Align2::LEFT_CENTER,
            text,
            small.clone(),
            if app.is_muted(ch) { DIM } else { strong },
        );
        for local in 0..geom.fields_per_channel() {
            let name = short_field_name(app, local);
            if name.is_empty() {
                continue; // the effect-parameter column shares its `fx` label
            }
            let cell = layout.field_header(ch, local);
            painter.text(
                egui::pos2(cell.left() + CELL_PAD_L, cell.center().y),
                egui::Align2::LEFT_CENTER,
                name,
                small.clone(),
                weak,
            );
        }
    }
}

/// Paint every data row: the beat / playing-row bands, the block selection, the
/// cursor cell, then the row numbers and the cell text.
///
/// All rectangles come from [`GridLayout`], so a highlight sits exactly on the cells
/// it describes — the same cells [`GridLayout::cell_at`] hit-tests.
fn paint_rows(app: &OliTrackerApp, ui: &egui::Ui, layout: &GridLayout, rows: usize) {
    let geom = layout.geom;
    let painter = ui.painter();
    let mono = egui::TextStyle::Monospace.resolve(ui.style());
    let text_color = ui.style().visuals.text_color();
    let weak = ui.style().visuals.weak_text_color();
    let rpb = app.song.rows_per_beat.max(1) as usize;
    let selection = app.selection_bounds();
    let has_block = app.has_block_selection();
    let playing_row = app
        .playing_position()
        .filter(|(order, _)| *order == app.current_order)
        .map(|(_, row)| row);

    // 1. Row bands, full width so the channel gaps band too (no seams).
    for row in 0..rows {
        let background = if Some(row) == playing_row {
            Some(PLAY_BG)
        } else if row % rpb == 0 {
            Some(BEAT_BG)
        } else {
            None
        };
        if let Some(bg) = background {
            painter.rect_filled(layout.row_band(row), 0.0, bg);
        }
    }
    // 2. Selection: only the selected sub-column cells. Each channel contributes
    // at most one horizontal run per selected row (the rectangle is contiguous
    // in global field space), and the inter-channel gap stays unhighlighted.
    if has_block && geom.channels > 0 {
        let fpc = geom.fields_per_channel();
        let last_row = rows.saturating_sub(1);
        let last_field = geom.channels * fpc - 1;
        let row0 = selection.row0.min(last_row);
        let row1 = selection.row1.min(last_row);
        let field0 = selection.field0.min(last_field);
        let field1 = selection.field1.min(last_field);
        for row in row0..=row1 {
            for ch in 0..geom.channels {
                let base = ch * fpc;
                let start = field0.max(base);
                let end = field1.min(base + fpc - 1);
                if start <= end {
                    let first = layout.cell(row, ch, start - base);
                    let last = layout.cell(row, ch, end - base);
                    painter.rect_filled(first.union(last), 0.0, SEL_BG);
                }
            }
        }
    }
    // 3. Cursor cell last, so it wins over the selection and the row bands.
    let cursor_cell = layout.cell(app.cursor.row, app.cursor_channel(), app.cursor_local());
    painter.rect_filled(cursor_cell, 0.0, CURSOR_BG);

    // 4. Text on top of the fills: row numbers, then one cell after the other.
    for row in 0..rows {
        let gutter = layout.row_number(row);
        let color = if Some(row) == playing_row {
            egui::Color32::LIGHT_GREEN
        } else if row % rpb == 0 {
            egui::Color32::LIGHT_BLUE
        } else {
            weak
        };
        painter.text(
            egui::pos2(gutter.right() - CELL_PAD_L, gutter.center().y),
            egui::Align2::RIGHT_CENTER,
            format!("{row:02X}"),
            mono.clone(),
            color,
        );
        for ch in 0..geom.channels {
            for local in 0..geom.fields_per_channel() {
                let (text, empty, off) = field_display(app, row, ch, local);
                let color = if unsupported(app, local) {
                    DIM
                } else if empty {
                    EMPTY
                } else if off {
                    OFF_COLOR
                } else {
                    text_color
                };
                let cell = layout.cell(row, ch, local);
                painter.text(
                    egui::pos2(cell.left() + CELL_PAD_L, cell.center().y),
                    egui::Align2::LEFT_CENTER,
                    text,
                    mono.clone(),
                    color,
                );
            }
        }
    }
}

/// Mouse handling for the grid: the speaker toggles, the `CHn` hover text and the
/// click that moves the cursor.
///
/// Hit-testing goes through [`GridLayout::cell_at`] — the exact inverse of the
/// painting layout — so a click always lands on the cell drawn under the pointer
/// (and a click on a row number, the header or a channel gap does nothing).
fn handle_grid_pointer(app: &mut OliTrackerApp, ui: &mut egui::Ui, layout: &GridLayout, rows: usize) {
    let geom = layout.geom;
    let fpc = geom.fields_per_channel();
    for ch in 0..geom.channels {
        if speaker_toggle(ui, layout.speaker_icon(ch), ch, app.is_muted(ch)) {
            app.toggle_mute(ch);
        }
        let hover = if app.is_muted(ch) {
            format!("CH{} is muted — audio only", ch + 1)
        } else {
            format!("CH{} is audible", ch + 1)
        };
        ui.interact(
            layout.channel_label(ch),
            ui.make_persistent_id(("pattern_ch_label", ch)),
            egui::Sense::hover(),
        )
        .on_hover_text(hover);
    }

    let response = ui.interact(
        layout.data_area(rows),
        ui.make_persistent_id("pattern_cells"),
        egui::Sense::click(),
    );
    if !response.clicked() {
        return;
    }
    let cell = response
        .interact_pointer_pos()
        .and_then(|pos| layout.cell_at(pos, rows));
    let Some(cell) = cell else {
        return;
    };
    // Clicking into the grid clears any text/DragValue focus (BPM, pattern length,
    // …) so the tracker shortcuts work immediately.
    super::surrender_focus(ui.ctx());
    let extend = ui.input(|i| i.modifiers.shift);
    app.focus = EditFocus::Pattern;
    app.audition_source = AuditionSource::Pattern;
    app.set_cursor(cell.row, cell.field_index(fpc), extend);
}

/// Vertical scroll position (in **scroll rows**: the first [`HEADER_ROWS`] rows
/// are the grid headers, so data row `r` sits at `HEADER_ROWS + r`) that brings
/// the playing `target` row into view, or `None` when it is already visible.
///
/// Follow is **page-style**: as soon as the playing row leaves the window (above
/// the top or past the last visible row) the view jumps so the playing row is the
/// first visible row. The result is clamped to the last full window so the view
/// never scrolls past the last pattern row, and row `0` returns to the true top
/// (headers visible) so a looped pattern starts from the top again. Pure, so the
/// follow behaviour is testable without a window.
pub fn follow_offset(top: usize, visible: usize, target: usize, total: usize) -> Option<usize> {
    let visible = visible.max(1);
    let total = total.max(1);
    let target = target.min(total - 1);
    let slot = HEADER_ROWS + target;
    if slot >= top && slot < top + visible {
        return None;
    }
    // Scrolling up to row 0 returns to the very top (the headers come back);
    // any other leaving row becomes the first visible row of the new page.
    let want = if target == 0 && slot < top { 0 } else { slot };
    let max_top = (HEADER_ROWS + total).saturating_sub(visible);
    Some(want.min(max_top))
}

/// Draw the scrollable pattern grid and handle mouse clicks (setting the cursor).
///
/// The grid is **one fixed-size allocation** laid out by [`GridGeometry`]: every
/// column has a constant width and every channel block the same width and pitch, so
/// the two header rows and the data rows share their x positions and an empty cell
/// (`...`, `..`) occupies exactly the same box as a filled one.
///
/// While playing, the highlighted playing row is kept visible by
/// [`follow_offset`]: a user wheel-scroll is left alone until the playing row
/// leaves the viewport, then follow snaps it back. Stopped, the view stays where
/// the user left it.
fn pattern_grid(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    let rows = app.song.pattern_length.max(1);
    let geom = GridGeometry::new(
        app.song.effect_columns,
        app.channel_count(),
        ui.text_style_height(&egui::TextStyle::Monospace),
    );
    let total = GridLayout::new(geom, egui::Pos2::ZERO).bounds(rows).size();
    let row_h = geom.row_h;
    let visible = ((ui.available_height() / row_h).floor() as usize).max(1);
    // Only follow a playing row that is highlighted in this view (the shown
    // order is the playing one); with order follow off and another order shown
    // there is nothing to keep on screen.
    let playing_row = app
        .playing_position()
        .filter(|(order, _)| *order == app.current_order)
        .map(|(_, row)| row)
        .filter(|row| *row < rows);
    let followed_top =
        playing_row.and_then(|row| follow_offset(app.pattern_top_row, visible, row, rows));

    let mut area = egui::ScrollArea::both()
        .id_source("pattern_scroll")
        .auto_shrink([false, false]);
    if let Some(top) = followed_top {
        area = area.vertical_scroll_offset(top as f32 * row_h);
    }
    let out = area.show(ui, |ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        let (rect, _) = ui.allocate_exact_size(total, egui::Sense::hover());
        let layout = GridLayout::new(geom, rect.min);
        paint_headers(app, ui, &layout);
        paint_rows(app, ui, &layout, rows);
        handle_grid_pointer(app, ui, &layout, rows);
    });
    // Remember the actual scroll position (in scroll rows) for the next follow
    // decision, so a manual scroll is preserved while the playing row is visible.
    if row_h > 0.0 {
        app.pattern_top_row = (out.state.offset.y / row_h).round().max(0.0) as usize;
    }
}



#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{PatternCursor, SelectionBounds};
    use crate::windows::pattern_geometry::{ICON_SLOT_W, INST_W, NOTE_W, SPEAKER_SIZE};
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
        press_mod(app, key, egui::Modifiers::default());
    }

    /// Press `key` with `modifiers` once, then run the pattern keyboard handler
    /// on that frame.
    fn press_mod(app: &mut OliTrackerApp, key: egui::Key, modifiers: egui::Modifiers) {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            modifiers,
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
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
    fn note_column_note_key_advances_one_row_and_leaves_volume_inherited() {
        let mut app = grid_app(0, true);
        app.song.instruments[0].volume = 7;
        app.selection.instrument = 0;
        // A block selection is collapsed by the note entry.
        app.anchor = Some(crate::app::PatternCursor { row: 0, field: 0 });
        press(&mut app, egui::Key::C);
        let row = cell(&app);
        assert_eq!(row.note, Some(app.octave * 12 + 4));
        assert_eq!(row.instrument, Some(0), "the selected instrument is stamped");
        assert_eq!(row.volume, None, "the instrument default is not stamped");
        assert_eq!(
            app.cursor,
            crate::app::PatternCursor { row: 1, field: 0 },
            "the note entry steps down one row, same channel and column"
        );
        assert_eq!(app.anchor, None, "the block selection collapses");
    }

    #[test]
    fn note_column_note_key_writes_nothing_and_does_not_move_with_edit_off() {
        let mut app = grid_app(0, false);
        press(&mut app, egui::Key::C);
        assert_eq!(cell(&app).note, None, "EDIT OFF: no note written");
        assert_eq!(
            app.cursor,
            crate::app::PatternCursor { row: 0, field: 0 },
            "EDIT OFF: the cursor stays put"
        );
    }

    #[test]
    fn hex_column_keys_write_and_do_not_move_the_cursor() {
        let mut app = grid_app(2, true); // volume column
        press(&mut app, egui::Key::C);
        assert_eq!(cell(&app).volume, Some(0x0C));
        assert_eq!(
            app.cursor,
            crate::app::PatternCursor { row: 0, field: 2 },
            "hex entry stays on the row"
        );
    }

    #[test]
    fn tab_writes_off_and_advances_one_row() {
        let mut app = grid_app(0, true);
        app.selection.instrument = 0;
        // A block selection is collapsed by the OFF entry.
        app.anchor = Some(crate::app::PatternCursor { row: 0, field: 0 });
        press(&mut app, egui::Key::Tab);
        let row = cell(&app);
        assert_eq!(row.note, Some(NOTE_PAUSE), "Tab writes OFF");
        assert_eq!(row.instrument, None, "OFF stamps no instrument");
        assert_eq!(row.volume, None, "OFF stamps no volume");
        assert_eq!(
            app.cursor,
            crate::app::PatternCursor { row: 1, field: 0 },
            "the OFF entry steps down one row, same channel and column"
        );
        assert_eq!(app.anchor, None, "the block selection collapses");
    }

    #[test]
    fn tab_writes_off_and_advances_from_a_hex_sub_column() {
        // Tab works from any sub-column: the OFF lands in that row's note column
        // and the cursor keeps the sub-column while stepping down.
        for local in [1usize, 2, 3, 4] {
            let mut app = grid_app(local, true);
            press(&mut app, egui::Key::Tab);
            let row = cell(&app);
            assert_eq!(row.note, Some(NOTE_PAUSE), "field {local}: OFF written");
            assert_eq!(row.instrument, None, "field {local}: no instrument");
            assert_eq!(row.volume, None, "field {local}: no volume");
            assert_eq!(
                app.cursor,
                crate::app::PatternCursor { row: 1, field: local },
                "field {local}: the cursor steps down keeping the sub-column"
            );
        }
    }

    #[test]
    fn tab_writes_off_and_clamps_at_the_last_row() {
        let mut app = grid_app(0, true);
        let last = app.song.pattern_length - 1;
        app.cursor = crate::app::PatternCursor { row: last, field: 0 };
        press(&mut app, egui::Key::Tab);
        let pat = app.pattern_of(0).unwrap();
        assert_eq!(
            app.song.row(0, pat, last).unwrap().note,
            Some(NOTE_PAUSE),
            "the OFF is still written on the last row"
        );
        assert_eq!(
            app.cursor,
            crate::app::PatternCursor { row: last, field: 0 },
            "the cursor stays on the last row"
        );
    }

    #[test]
    fn tab_with_edit_off_writes_nothing_and_does_not_move() {
        // EDIT OFF: Tab belongs to egui focus navigation, so the grid neither
        // writes OFF nor advances the cursor.
        let mut app = grid_app(0, false);
        press(&mut app, egui::Key::Tab);
        assert_eq!(cell(&app).note, None, "EDIT OFF: no OFF written");
        assert_eq!(
            app.cursor,
            crate::app::PatternCursor { row: 0, field: 0 },
            "EDIT OFF: the cursor stays put"
        );
    }

    #[test]
    fn shift_tab_with_edit_on_writes_nothing_and_does_not_move() {
        // Shift+Tab is unassigned but swallowed while editing: it must not write
        // OFF over an existing note and must not move the cursor.
        let mut app = grid_app(0, true);
        let pat = app.pattern_of(0).unwrap();
        app.song.row_mut(0, pat, 0).unwrap().note = Some(36);
        press_mod(&mut app, egui::Key::Tab, egui::Modifiers::SHIFT);
        assert_eq!(cell(&app).note, Some(36), "Shift+Tab leaves the note alone");
        assert_eq!(
            app.cursor,
            crate::app::PatternCursor { row: 0, field: 0 },
            "Shift+Tab does not move the cursor"
        );
    }

    #[test]
    fn note_key_and_tab_advance_by_the_edit_step() {
        // The keyboard path uses the app's `edit_step` session state in both
        // entry routes (default 1 elsewhere).
        let mut app = grid_app(0, true);
        app.set_edit_step(4);
        press(&mut app, egui::Key::C);
        assert_eq!(cell(&app).note, Some(app.octave * 12 + 4));
        assert_eq!(
            app.cursor,
            crate::app::PatternCursor { row: 4, field: 0 },
            "the note key jumps edit_step rows"
        );
        press(&mut app, egui::Key::Tab);
        let pat = app.pattern_of(0).unwrap();
        assert_eq!(
            app.song.row(0, pat, 4).unwrap().note,
            Some(NOTE_PAUSE),
            "Tab writes OFF on the row the note entry landed on"
        );
        assert_eq!(
            app.cursor,
            crate::app::PatternCursor { row: 8, field: 0 },
            "Tab jumps edit_step rows too"
        );
    }

    #[test]
    fn an_empty_volume_cell_paints_the_dim_placeholder_not_a_value() {
        // With no auto-stamped volume an empty cell must read as inherited (`..`
        // in the dim empty colour), clearly distinct from an explicit value.
        let mut app = grid_app(0, true);
        let pat = app.pattern_of(0).unwrap();
        assert_eq!(
            field_display(&app, 0, 0, 2),
            ("..".to_owned(), true, false),
            "an empty volume is the dim placeholder"
        );
        app.song.row_mut(0, pat, 0).unwrap().volume = Some(0x0F);
        assert_eq!(
            field_display(&app, 0, 0, 2),
            ("0F".to_owned(), false, false),
            "an explicit volume paints as a value"
        );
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

    // --- Grid geometry: headers and cells come from one metric --------------

    /// Every text the pattern window paints this frame, as `(pos, text)`.
    fn painted_text(app: &mut OliTrackerApp) -> Vec<(egui::Pos2, String)> {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 1000.0),
            )),
            ..Default::default()
        };
        let output = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| show(app, ui));
        });
        let mut out = Vec::new();
        for clipped in &output.shapes {
            collect_text(&clipped.shape, &mut out);
        }
        out
    }

    fn collect_text(shape: &egui::Shape, out: &mut Vec<(egui::Pos2, String)>) {
        match shape {
            egui::Shape::Text(text) => out.push((text.pos, text.galley.text().to_owned())),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect_text(shape, out);
                }
            }
            _ => {}
        }
    }

    /// Distinct x positions of the painted strings equal to `want`, in order.
    fn xs_of(texts: &[(egui::Pos2, String)], want: &str) -> Vec<f32> {
        let mut xs: Vec<f32> = texts
            .iter()
            .filter(|(_, text)| text == want)
            .map(|(pos, _)| pos.x)
            .collect();
        assert!(!xs.is_empty(), "`{want}` is painted at least once");
        xs.sort_by(|a, b| a.partial_cmp(b).expect("finite coordinates"));
        xs.dedup_by(|a, b| (*a - *b).abs() < 0.01);
        xs
    }

    fn sorted(mut xs: Vec<f32>) -> Vec<f32> {
        xs.sort_by(|a, b| a.partial_cmp(b).expect("finite coordinates"));
        xs
    }

    #[test]
    fn the_headers_sit_exactly_over_the_data_cells() {
        for cols in 1..=3usize {
            let mut app = grid_app(0, false);
            let _ = app.song.set_effect_columns(cols);
            let texts = painted_text(&mut app);
            // Only x positions are compared, so the row height is irrelevant: every
            // width comes from the column constants.
            let geom = GridGeometry::new(cols, app.channel_count(), 14.0);
            let fpc = geom.fields_per_channel();

            // Locate the grid from channel 0's note header, then check every header
            // label and every data cell against that same origin. A drift in any
            // channel block (the old auto-sized-header bug) fails here.
            let origin_x = xs_of(&texts, "note")[0] - (geom.field_x(0, 0) + CELL_PAD_L);
            assert_eq!(
                xs_of(&texts, "...")[0],
                origin_x + geom.field_x(0, 0) + CELL_PAD_L,
                "the note header and the note cells start at the same x"
            );

            // Channel headers: the `CHn NN` label starts right after the fixed icon
            // slot of its own block, so it is centred over its own columns.
            for ch in 0..geom.channels {
                let xs = xs_of(&texts, &format!("CH{} 00", ch + 1));
                assert_eq!(xs.len(), 1, "one header per channel");
                assert_eq!(
                    xs[0],
                    origin_x + geom.channel_x(ch) + ICON_SLOT_W,
                    "CH{} label sits after the icon slot, inside its own block",
                    ch + 1
                );
            }

            // Field headers: one per column, at the data cell's x of that column.
            let labels: [(&str, Vec<usize>); 4] = [
                ("note", vec![0]),
                ("in", vec![1]),
                ("vl", vec![2]),
                ("fx", (0..cols).map(|c| 3 + 2 * c).collect()),
            ];
            for (label, locals) in labels {
                let mut expected = Vec::new();
                for ch in 0..geom.channels {
                    for local in &locals {
                        expected.push(origin_x + geom.field_x(ch, *local) + CELL_PAD_L);
                    }
                }
                assert_eq!(
                    xs_of(&texts, label),
                    sorted(expected),
                    "header `{label}` over its columns (fx cols {cols})"
                );
            }

            // Data cells: an empty note cell and an empty byte cell are painted at
            // exactly the header's x for their column, in every channel.
            let expected_notes: Vec<f32> = (0..geom.channels)
                .map(|ch| origin_x + geom.field_x(ch, 0) + CELL_PAD_L)
                .collect();
            assert_eq!(xs_of(&texts, "..."), expected_notes);
            let mut expected_dots = Vec::new();
            for ch in 0..geom.channels {
                for local in 1..fpc {
                    expected_dots.push(origin_x + geom.field_x(ch, local) + CELL_PAD_L);
                }
            }
            assert_eq!(
                xs_of(&texts, ".."),
                sorted(expected_dots),
                "every empty byte cell keeps its own fixed column"
            );

            // The mute state only repaints the icon: nothing in the grid may move.
            for ch in 0..geom.channels {
                app.toggle_mute(ch);
            }
            let muted = painted_text(&mut app);
            assert_eq!(xs_of(&muted, "note"), xs_of(&texts, "note"));
            assert_eq!(xs_of(&muted, "..."), xs_of(&texts, "..."));
            assert_eq!(xs_of(&muted, ".."), xs_of(&texts, ".."));
        }
    }

    // --- Playback follow: the playing row stays in the viewport ------------

    #[test]
    fn a_visible_playing_row_is_left_alone() {
        // Top of the pattern, 8 scroll rows tall: slots 0..8 show the two header
        // rows (slots 0 and 1) and data rows 0..5 (slots 2..7). Row 5 needs no
        // scroll; row 6 is the first one past the window.
        assert_eq!(follow_offset(0, 8, 0, 64), None);
        assert_eq!(follow_offset(0, 8, 5, 64), None);
        // Scrolled so row 8 starts the page (slot 10): slots 10..18 show rows
        // 8..15, so every row in that window is left alone.
        assert_eq!(follow_offset(10, 8, 8, 64), None);
        assert_eq!(follow_offset(10, 8, 15, 64), None);
    }

    #[test]
    fn a_row_past_the_window_snaps_to_the_top_of_a_new_page() {
        // Row 6 (slot 8) leaves the first window: page-style follow puts it on
        // the first visible row (slot 8), not on the bottom edge.
        assert_eq!(follow_offset(0, 8, 6, 64), Some(8));
        assert_eq!(follow_offset(0, 8, 7, 64), Some(9));
    }

    #[test]
    fn playing_walks_down_in_pages() {
        // Playing rows 0..24 with 8 scroll rows visible: the first page shows
        // rows 0..5 under the headers, then each page starts on the playing row.
        let mut top = 0;
        let mut scrolls = Vec::new();
        for target in 0..24 {
            if let Some(new_top) = follow_offset(top, 8, target, 64) {
                top = new_top;
                scrolls.push((target, top));
            }
        }
        assert_eq!(scrolls, vec![(6, 8), (14, 16), (22, 24)]);
    }

    #[test]
    fn a_row_above_the_window_snaps_to_the_top_and_the_loop_returns_to_zero() {
        // Playing on a late page, then the pattern loops to row 0: the view
        // returns to the true top (headers visible again), not to slot 2.
        assert_eq!(follow_offset(42, 8, 0, 64), Some(0));
        // Any other row above the window becomes the first visible row.
        assert_eq!(follow_offset(42, 8, 12, 64), Some(14));
    }

    #[test]
    fn a_manual_scroll_is_kept_while_the_playing_row_stays_visible() {
        // The user wheeled to slot 6 while row 4 (slot 6) plays: row 4 is the
        // top visible row and rows up to 11 are visible, so follow does not
        // snap the view back.
        assert_eq!(follow_offset(6, 8, 4, 64), None);
        assert_eq!(follow_offset(6, 8, 11, 64), None);
        // Once the playing row leaves that manual window, follow snaps to it.
        assert_eq!(follow_offset(6, 8, 12, 64), Some(14));
    }

    #[test]
    fn the_window_never_scrolls_past_the_last_full_page() {
        // 16 rows + 2 header slots = 18 content slots, 8 visible: the last
        // full window starts at slot 10, so the end clamps there.
        assert_eq!(follow_offset(0, 8, 9, 16), Some(10));
        assert_eq!(follow_offset(0, 8, 15, 16), Some(10));
        // The whole pattern fits in the viewport: nothing ever scrolls.
        assert_eq!(follow_offset(0, 8, 5, 6), None);
    }

    #[test]
    fn a_degenerate_visible_count_still_follows_the_playing_row() {
        // A viewport shorter than one row is treated as one visible row.
        assert_eq!(follow_offset(0, 0, 3, 10), Some(5));
        // Row 0 at the very top cannot be shown if the header fills the only
        // slot, so the view scrolls the header away rather than looping on 0.
        assert_eq!(follow_offset(0, 0, 0, 10), Some(2));
        assert_eq!(follow_offset(2, 1, 0, 10), None);
    }

    /// Run one real frame with the playhead at `(current_order, row)` in a short
    /// central panel, so the 64-row pattern must scroll to keep the row visible.
    fn play_frame(app: &mut OliTrackerApp, ctx: &egui::Context, row: usize) {
        app.playhead.store(
            crate::app::pack_position(app.current_order, row),
            std::sync::atomic::Ordering::Relaxed,
        );
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 320.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| show(app, ui));
        });
    }

    #[test]
    fn the_grid_scrolls_to_follow_the_playing_row_in_real_frames() {
        let mut app = grid_app(0, false);
        let ctx = egui::Context::default();

        // Row 0 sits under the headers at the top of the pattern: no scroll.
        play_frame(&mut app, &ctx, 0);
        assert_eq!(app.pattern_top_row, 0);

        // Row 40 leaves the first window and becomes the top visible scroll row
        // (HEADER_ROWS + 40 = slot 42).
        play_frame(&mut app, &ctx, 40);
        assert_eq!(app.pattern_top_row, HEADER_ROWS + 40);

        // Following further down moves the view; the loop back to row 0 returns
        // to the true top (headers visible again).
        play_frame(&mut app, &ctx, 63);
        assert!(app.pattern_top_row > HEADER_ROWS + 40);
        play_frame(&mut app, &ctx, 0);
        assert_eq!(app.pattern_top_row, 0);
    }

    // --- Cell-level selection: keys and painter -----------------------------

    #[test]
    fn shift_arrows_select_subcolumn_cells_and_escape_clears() {
        let mut app = grid_app(0, true);
        // Shift+Right then Shift+Down from the note cell of channel 0: a 2x2
        // rectangle over note+instrument on rows 0..=1.
        press_mod(&mut app, egui::Key::ArrowRight, egui::Modifiers::SHIFT);
        assert_eq!(
            app.selection_bounds(),
            SelectionBounds {
                row0: 0,
                row1: 0,
                field0: 0,
                field1: 1
            }
        );
        assert_eq!(app.cursor, PatternCursor { row: 0, field: 1 });
        press_mod(&mut app, egui::Key::ArrowDown, egui::Modifiers::SHIFT);
        assert_eq!(
            app.selection_bounds(),
            SelectionBounds {
                row0: 0,
                row1: 1,
                field0: 0,
                field1: 1
            }
        );
        assert_eq!(app.cursor, PatternCursor { row: 1, field: 1 });

        // Escape clears the selection without moving the cursor.
        press(&mut app, egui::Key::Escape);
        assert_eq!(app.anchor, None);
        assert_eq!(app.cursor, PatternCursor { row: 1, field: 1 });

        // Inverted drag: Shift+Left then Shift+Up from (2, instrument).
        app.cursor = PatternCursor { row: 2, field: 1 };
        press_mod(&mut app, egui::Key::ArrowLeft, egui::Modifiers::SHIFT);
        press_mod(&mut app, egui::Key::ArrowUp, egui::Modifiers::SHIFT);
        assert_eq!(
            app.selection_bounds(),
            SelectionBounds {
                row0: 1,
                row1: 2,
                field0: 0,
                field1: 1
            }
        );
        assert_eq!(app.cursor, PatternCursor { row: 1, field: 0 });

        // An unshifted arrow clears the selection and moves the cursor as before.
        press(&mut app, egui::Key::ArrowDown);
        assert_eq!(app.anchor, None);
        assert_eq!(app.cursor, PatternCursor { row: 2, field: 0 });
    }

    #[test]
    fn ctrl_a_extends_only_the_current_column_to_every_row() {
        let mut app = grid_app(0, true);
        let last_row = app.song.pattern_length - 1;
        app.cursor = PatternCursor { row: 3, field: 0 };
        press_mod(&mut app, egui::Key::A, egui::Modifiers::COMMAND);
        assert_eq!(
            app.selection_bounds(),
            SelectionBounds {
                row0: 0,
                row1: last_row,
                field0: 0,
                field1: 0
            },
            "Ctrl+A covers every row of the cursor sub-column only"
        );
        assert_eq!(app.cursor, PatternCursor { row: last_row, field: 0 });
        assert!(app.focus == EditFocus::Pattern);
    }

    #[test]
    fn ctrl_a_is_ignored_when_the_pattern_grid_does_not_have_focus() {
        let mut app = grid_app(0, true);
        app.focus = EditFocus::Orders;
        app.cursor = PatternCursor { row: 2, field: 1 };
        press_mod(&mut app, egui::Key::A, egui::Modifiers::COMMAND);
        assert_eq!(app.anchor, None, "Ctrl+A must not hijack Orders focus");
        assert_eq!(app.cursor, PatternCursor { row: 2, field: 1 });
    }

    /// Run one real `show` frame with a large viewport and an optional key event.
    fn show_frame(
        app: &mut OliTrackerApp,
        ctx: &egui::Context,
        modifiers: egui::Modifiers,
        key: Option<egui::Key>,
    ) -> egui::FullOutput {
        let events = key
            .map(|key| {
                vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                }]
            })
            .unwrap_or_default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 1000.0),
            )),
            modifiers,
            events,
            ..Default::default()
        };
        ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| show(app, ui));
        })
    }

    fn collect_rects(shape: &egui::Shape, fill: egui::Color32, out: &mut Vec<egui::Rect>) {
        match shape {
            egui::Shape::Rect(rect) if rect.fill == fill => out.push(rect.rect),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect_rects(shape, fill, out);
                }
            }
            _ => {}
        }
    }

    /// Painted filled rectangles of one colour, ordered top-to-bottom then left-to-right.
    fn painted_fills(output: &egui::FullOutput, fill: egui::Color32) -> Vec<egui::Rect> {
        let mut out = Vec::new();
        for clipped in &output.shapes {
            collect_rects(&clipped.shape, fill, &mut out);
        }
        out.sort_by(|a, b| {
            a.top()
                .partial_cmp(&b.top())
                .expect("finite coordinates")
                .then(a.left().partial_cmp(&b.left()).expect("finite coordinates"))
        });
        out
    }

    #[test]
    fn the_painter_highlights_only_the_selected_cell_rectangle_in_real_frames() {
        let mut app = grid_app(0, false);
        let ctx = egui::Context::default();

        // Shift+Right: one row, note+instrument (1x2 cells).
        let first = show_frame(
            &mut app,
            &ctx,
            egui::Modifiers::SHIFT,
            Some(egui::Key::ArrowRight),
        );
        assert_eq!(
            app.selection_bounds(),
            SelectionBounds {
                row0: 0,
                row1: 0,
                field0: 0,
                field1: 1
            }
        );
        let first_rects = painted_fills(&first, SEL_BG);
        assert_eq!(first_rects.len(), 1, "one horizontal run for the selected row");
        assert!(
            (first_rects[0].width() - (NOTE_W + INST_W)).abs() < 0.01,
            "only the note+instrument cells are highlighted, not a whole channel"
        );

        // Shift+Down: the same two columns over rows 0..=1 (2x2 cells).
        let second = show_frame(
            &mut app,
            &ctx,
            egui::Modifiers::SHIFT,
            Some(egui::Key::ArrowDown),
        );
        assert_eq!(
            app.selection_bounds(),
            SelectionBounds {
                row0: 0,
                row1: 1,
                field0: 0,
                field1: 1
            }
        );
        let rects = painted_fills(&second, SEL_BG);
        assert_eq!(
            rects.len(),
            2,
            "one horizontal run per selected row, not whole rows/channels"
        );
        for rect in &rects {
            assert!(
                (rect.width() - (NOTE_W + INST_W)).abs() < 0.01,
                "each selected row highlights exactly note+instrument"
            );
        }
        assert!((rects[0].left() - rects[1].left()).abs() < 0.01);
        assert!(
            (rects[1].top() - rects[0].bottom()).abs() < 0.01,
            "the two selected rows are adjacent"
        );

        // The cursor fill stays a single field cell (instrument on the lower row).
        let cursor = painted_fills(&second, CURSOR_BG);
        assert_eq!(cursor.len(), 1);
        assert!(
            (cursor[0].width() - INST_W).abs() < 0.01,
            "the cursor fill is one cell, not a row/column band"
        );
        assert!((cursor[0].height() - rects[0].height()).abs() < 0.01);
    }
}
