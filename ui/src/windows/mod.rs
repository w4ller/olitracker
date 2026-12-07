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

/// Consume the first piano-style note key pressed this frame and return its
/// semitone offset from the base octave (0..=12). Two tracker rows (lower
/// `ZSXDCVGBHNJM` and upper `Q2W3ER5T6Y7UI`) map to one octave.
pub(crate) fn take_note(ctx: &egui::Context) -> Option<u8> {
    use egui::Key::*;
    const MAP: &[(egui::Key, u8)] = &[
        (Z, 0),
        (S, 1),
        (X, 2),
        (D, 3),
        (C, 4),
        (V, 5),
        (G, 6),
        (B, 7),
        (H, 8),
        (N, 9),
        (J, 10),
        (M, 11),
        (Comma, 12),
        (Q, 0),
        (Num2, 1),
        (W, 2),
        (Num3, 3),
        (E, 4),
        (R, 5),
        (Num5, 6),
        (T, 7),
        (Num6, 8),
        (Y, 9),
        (Num7, 10),
        (U, 11),
        (I, 12),
    ];
    for &(key, semitone) in MAP {
        if take_key(ctx, key) {
            return Some(semitone);
        }
    }
    None
}

