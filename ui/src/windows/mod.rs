//! Window and menu modules. Each file renders one panel/menu item; the fixed
//! Furnace-like layout that arranges them lives in [`crate::app`] and, for the
//! left/right columns added in step 8g, in [`columns`].

use eframe::egui;

pub mod columns;
pub mod export_popup;
pub mod file_browser;
pub mod instrument_editor;
pub mod lists;
pub mod menu;
pub mod orders;
pub mod pattern;
pub mod pattern_geometry;
pub mod sample_editor;
pub mod speed;
pub mod tabs;
pub mod wavetable_editor;

/// Height of one monospace text row plus the grid spacing: the row height the
/// Orders grid and the lists use, needed to convert "N rows" minimum heights and
/// the follow scroll offset into pixels (step 8g).
pub(crate) fn text_row_height(ui: &egui::Ui) -> f32 {
    ui.text_style_height(&egui::TextStyle::Monospace) + ui.spacing().item_spacing.y
}

/// Consume a key press with no modifiers. `consume_key` ignores extra Shift/Alt
/// (see egui docs), so this also matches Shift+key; callers read the Shift state
/// separately to distinguish block selection from plain movement.
pub(crate) fn take_key(ctx: &egui::Context, key: egui::Key) -> bool {
    ctx.input_mut(|i| i.consume_key(egui::Modifiers::default(), key))
}

/// Consume a key press that requires the given modifiers (e.g. `COMMAND` combos).
pub(crate) fn take_key_mod(ctx: &egui::Context, mods: egui::Modifiers, key: egui::Key) -> bool {
    ctx.input_mut(|i| i.consume_key(mods, key))
}

/// Value (`0..=15`) of a hex key, or `None` if `key` is not a hex digit. Pure
/// lookup: several of these keys are **also** piano note keys (`C`, `D`, `E`,
/// `B`, `2`, `3`, `5`, `6`, `7`), so callers must resolve the pattern column
/// before applying either map (see [`crate::windows::pattern::key_target`]).
pub(crate) fn hex_digit(key: egui::Key) -> Option<u8> {
    use egui::Key::*;
    Some(match key {
        Num0 => 0,
        Num1 => 1,
        Num2 => 2,
        Num3 => 3,
        Num4 => 4,
        Num5 => 5,
        Num6 => 6,
        Num7 => 7,
        Num8 => 8,
        Num9 => 9,
        A => 10,
        B => 11,
        C => 12,
        D => 13,
        E => 14,
        F => 15,
        _ => return None,
    })
}

/// Consume the first hex key `0-9`/`A-F` pressed this frame **accepted by `want`**
/// and return its value (0..=15). The predicate is where the pattern editor routes
/// by cursor column, so a hex column never goes through the note-key table.
pub(crate) fn take_hex_if(ctx: &egui::Context, want: impl Fn(egui::Key) -> bool) -> Option<u8> {
    use egui::Key::*;
    const KEYS: &[egui::Key] = &[
        Num0, Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9, A, B, C, D, E, F,
    ];
    for &key in KEYS {
        if want(key) && take_key(ctx, key) {
            return hex_digit(key);
        }
    }
    None
}

/// Consume the first of the hex keys `0-9`/`A-F` pressed this frame and return its
/// value (0..=15).
pub(crate) fn take_hex(ctx: &egui::Context) -> Option<u8> {
    take_hex_if(ctx, |_| true)
}

/// Semitone offset (`0..=24`) contributed by a piano key, or `None` if `key` is
/// not a note key. Two tracker rows map to the keyboard: the **lower** row
/// `Z S X D C V G B H N J M` is the base octave (`C..B`), with `,` adding the
/// octave's top `C`; the **upper** row `Q 2 W 3 E R 5 T 6 Y 7 U I` is **one
/// octave higher** (so `Q` = base+1, `I` = base+2). This is a pure lookup, so it
/// can be unit-tested without a window.
pub(crate) fn note_semitone(key: egui::Key) -> Option<u8> {
    use egui::Key::*;
    Some(match key {
        // Lower row: base octave.
        Z => 0,
        S => 1,
        X => 2,
        D => 3,
        C => 4,
        V => 5,
        G => 6,
        B => 7,
        H => 8,
        N => 9,
        J => 10,
        M => 11,
        // Extra top C of the lower row.
        Comma => 12,
        // Upper row: base octave + 1 (Q = C of the next octave up).
        Q => 12,
        Num2 => 13,
        W => 14,
        Num3 => 15,
        E => 16,
        R => 17,
        Num5 => 18,
        T => 19,
        Num6 => 20,
        Y => 21,
        Num7 => 22,
        U => 23,
        I => 24,
        _ => return None,
    })
}

/// Consume (remove) one `Event::Text` equal to `ch` from this frame's input,
/// returning whether it was present. Used for numpad punctuation (`/`, `*`)
/// which egui 0.27 delivers as text events (it has no distinct numpad key
/// variants), so a numpad key press is not lost.
pub(crate) fn take_text(ctx: &egui::Context, ch: &str) -> bool {
    ctx.input_mut(|i| {
        let mut found = false;
        i.events.retain(|e| match e {
            egui::Event::Text(t) if t == ch => {
                found = true;
                false
            }
            _ => true,
        });
        found
    })
}

/// Consume the first piano-style note key pressed this frame and return its
/// semitone offset from the base octave (`0..=24`; see [`note_semitone`]). The
/// lower row is the base octave, the upper row is one octave above it.
pub(crate) fn take_note(ctx: &egui::Context) -> Option<u8> {
    use egui::Key::*;
    const KEYS: &[egui::Key] = &[
        // Lower row first, then the upper row.
        Z, S, X, D, C, V, G, B, H, N, J, M, Comma, Q, Num2, W, Num3, E, R, Num5, T, Num6, Y,
        Num7, U, I,
    ];
    for &key in KEYS {
        if take_key(ctx, key) {
            return note_semitone(key);
        }
    }
    None
}

/// Surrender egui keyboard focus from whatever widget currently holds it. Used
/// when the user clicks into the Pattern/Orders grid (so after editing the BPM,
/// pattern length or any field, the tracker shortcuts work immediately) and when
/// a field is finished with Enter/Escape.
pub(crate) fn surrender_focus(ctx: &egui::Context) {
    ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
}

/// If `resp` holds keyboard focus and Enter or Escape was pressed this frame,
/// surrender the focus so keyboard shortcuts work again. Gated by the pure
/// [`crate::app::should_blur_on_key`] predicate.
pub(crate) fn blur_on_enter_esc(ctx: &egui::Context, resp: &egui::Response) -> bool {
    let (enter, escape) = ctx.input(|i| {
        (
            i.key_pressed(egui::Key::Enter),
            i.key_pressed(egui::Key::Escape),
        )
    });
    if crate::app::should_blur_on_key(resp.has_focus(), enter, escape) {
        surrender_focus(ctx);
        true
    } else {
        false
    }
}

