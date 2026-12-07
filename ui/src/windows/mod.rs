//! Window and menu modules. Each file renders one panel/menu item; the fixed
//! Furnace-like layout that arranges them lives in [`crate::app`].

use eframe::egui;

pub mod export_popup;
pub mod instrument_editor;
pub mod lists;
pub mod menu;
pub mod orders;
pub mod pattern;
pub mod sample_editor;
pub mod speed;
pub mod wavetable_editor;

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

/// Consume the first of the hex keys `0-9`/`A-F` pressed this frame and return its
/// value (0..=15).
pub(crate) fn take_hex(ctx: &egui::Context) -> Option<u8> {
    use egui::Key::*;
    const MAP: &[(egui::Key, u8)] = &[
        (Num0, 0),
        (Num1, 1),
        (Num2, 2),
        (Num3, 3),
        (Num4, 4),
        (Num5, 5),
        (Num6, 6),
        (Num7, 7),
        (Num8, 8),
        (Num9, 9),
        (A, 10),
        (B, 11),
        (C, 12),
        (D, 13),
        (E, 14),
        (F, 15),
    ];
    for &(key, digit) in MAP {
        if take_key(ctx, key) {
            return Some(digit);
        }
    }
    None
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

