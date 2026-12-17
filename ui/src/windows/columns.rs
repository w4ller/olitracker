//! Left and right columns (step 8g).
//!
//! The left column is **one** resizable `SidePanel` split in two by a nested
//! `TopBottomPanel`, which brings the draggable separator for free:
//!
//! ```text
//!  ┌─ left column ────────────────┐
//!  │ Orders      (min 8 rows)     │  TopBottomPanel::top(resizable).show_inside
//!  │ ────── draggable separator ──│
//!  │ [Instruments|Wavetables|…]   │
//!  │  toolbar / name              │  the rest of the SidePanel
//!  │  list       (min 8 rows)     │
//!  └──────────────────────────────┘
//! ```
//!
//! The right column is a single tabbed editor panel (Instrument / Wavetable /
//! Sample, one at a time). Both columns' tab selections and the *link tabs* toggle
//! live in [`crate::windows::tabs::TabState`] — UI state only, never in `.olt`.
//!
//! **egui 0.27 notes.** There is no splitter widget: nesting a resizable panel
//! inside a panel (`show_inside`) is the supported way to get one, and the chosen
//! height is kept in egui's `PanelState` memory (not in the song). The minimum
//! heights are expressed in **rows** and converted with the real monospace row
//! height ([`super::text_row_height`]) plus a small chrome estimate, so they follow
//! the font size; the rows themselves scroll with `ScrollArea::vertical()
//! .auto_shrink([false; 2])` so a minimum height always holds.

use eframe::egui;

use crate::app::OliTrackerApp;
use crate::windows::tabs::{self, Column, EditorTab};
use crate::windows::{instrument_editor, lists, orders, sample_editor, wavetable_editor};

/// Order rows the Orders area always shows without scrolling (its minimum height).
pub const ORDERS_MIN_ROWS: usize = 8;
/// List rows the tabbed lists area always shows without scrolling.
pub const LISTS_MIN_ROWS: usize = 8;

/// Left column content: Orders on top, the tabbed lists below, split by a
/// draggable separator.
pub fn left(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    let row_h = super::text_row_height(ui);
    let orders_min = ORDERS_MIN_ROWS as f32 * row_h + orders_chrome(ui);
    let lists_min = LISTS_MIN_ROWS as f32 * row_h + lists_chrome(ui);
    let available = ui.available_height();
    // Both areas want their minimum. On a short window the Orders area is the one
    // that gives way (it scrolls), but never below its own minimum.
    let orders_max = (available - lists_min).max(orders_min);
    let orders_default = (12.0 * row_h + orders_chrome(ui)).clamp(orders_min, orders_max);

    egui::TopBottomPanel::top("orders_panel")
        .resizable(true)
        .default_height(orders_default)
        .min_height(orders_min)
        .max_height(orders_max)
        .show_inside(ui, |ui| orders::show(app, ui));

    lists::show(app, ui);
}

/// Right column content: one tabbed editor panel showing the selected item of the
/// matching list.
pub fn right(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    tabs::tab_bar(app, ui, Column::Editors);
    ui.separator();
    // The editors are taller than the panel, so they scroll; `auto_shrink` keeps
    // the full panel width so the plots use every pixel.
    egui::ScrollArea::vertical()
        .id_source("editor_scroll")
        .auto_shrink([false; 2])
        .show(ui, |ui| match app.tabs.editor {
            EditorTab::Instrument => instrument_editor::show(app, ui),
            EditorTab::Wavetable => wavetable_editor::show(app, ui),
            EditorTab::Sample => sample_editor::show(app, ui),
        });
}

/// Height of the Orders area that is **not** rows: the nested panel frame (8 px top
/// and bottom), the title and toolbar rows, the hint line and their spacing.
fn orders_chrome(ui: &egui::Ui) -> f32 {
    let spacing = ui.spacing();
    spacing.interact_size.y * 2.0
        + ui.text_style_height(&egui::TextStyle::Small)
        + spacing.item_spacing.y * 4.0
        + 16.0
}

/// Height of the lists area that is **not** rows: the tab bar, the toolbar and the
/// name row, plus their spacing.
fn lists_chrome(ui: &egui::Ui) -> f32 {
    let spacing = ui.spacing();
    spacing.interact_size.y * 3.0 + spacing.item_spacing.y * 4.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Headless smoke test: run one egui pass drawing both columns in every tab.
    /// It cannot check the pixels, but it exercises the nested panels, the height
    /// clamps and the scroll areas for panics without needing a display (step 8g
    /// has no layout tests beyond this on purpose).
    #[test]
    fn both_columns_render_headlessly_in_every_tab() {
        let mut app = OliTrackerApp::default();
        app.song = olitracker_core::song::Song::new(olitracker_core::song::Target::Th3V03);
        let ctx = egui::Context::default();
        for tab in EditorTab::ALL {
            app.tabs.list = tab;
            app.tabs.editor = tab;
            let output = ctx.run(Default::default(), |ctx| {
                egui::SidePanel::left("left_panel")
                    .resizable(true)
                    .show(ctx, |ui| left(&mut app, ui));
                egui::SidePanel::right("right_panel")
                    .resizable(true)
                    .show(ctx, |ui| right(&mut app, ui));
            });
            assert!(
                !output.shapes.is_empty(),
                "the {tab:?} tab must draw something"
            );
        }
    }

    /// The Wavetables list shows the loaded default wavetables (square first) in
    /// the left column without panicking.
    #[test]
    fn wavetables_list_renders_loaded_defaults_headlessly() {
        use olitracker_core::song::{Wavetable, WAVE_LEN};
        let loaded = crate::default_wavetables::LoadedDefaults {
            root: None,
            tables: vec![
                Wavetable::standard("saw", &[0u8; WAVE_LEN]),
                Wavetable::standard("sine", &[0u8; WAVE_LEN]),
                Wavetable::standard("triangle", &[0u8; WAVE_LEN]),
            ],
            warnings: Vec::new(),
        };
        let mut app = OliTrackerApp::with_default_wavetables(loaded);
        let names: Vec<&str> = app.song.wavetables.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, vec!["square", "saw", "sine", "triangle"]);
        app.tabs.list = EditorTab::Wavetable;
        app.tabs.editor = EditorTab::Wavetable;
        let ctx = egui::Context::default();
        let output = ctx.run(Default::default(), |ctx| {
            egui::SidePanel::left("left_panel")
                .resizable(true)
                .show(ctx, |ui| left(&mut app, ui));
            egui::SidePanel::right("right_panel")
                .resizable(true)
                .show(ctx, |ui| right(&mut app, ui));
        });
        assert!(
            !output.shapes.is_empty(),
            "the wavetables list with defaults must draw something"
        );
    }

    /// The chrome estimates are additive: a "min 8 rows" panel is always at least
    /// as tall as eight rows, whatever the font size.
    #[test]
    fn minimum_heights_cover_the_requested_rows() {
        let ctx = egui::Context::default();
        let output = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let row_h = super::super::text_row_height(ui);
                assert!(row_h > 0.0);
                assert!(ORDERS_MIN_ROWS as f32 * row_h + orders_chrome(ui) > 8.0 * row_h);
                assert!(LISTS_MIN_ROWS as f32 * row_h + lists_chrome(ui) > 8.0 * row_h);
            });
        });
        assert!(!output.shapes.is_empty());
    }
}
