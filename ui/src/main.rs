//! olitracker-ui: egui/eframe frontend entry point.
//!
//! Step 8a restructures the UI into modules with a top menu, but adds no editing
//! features yet. The application state and the fixed Furnace-like panel layout
//! live in [`app`]; each panel/menu is a submodule of [`windows`]:
//!
//! - `menu`: File / Edit / Settings / Window / Help
//! - `speed`: transport bar (target, BPM, tempo mode, Play/Stop) - unchanged
//! - `orders`, `pattern`, `lists`: main windows (stubs for now)
//! - `instrument_editor`, `wavetable_editor`, `sample_editor`: placeholders
//! - `export_popup`: TH3 export popup (placeholder)

mod app;
mod windows;

use eframe::egui;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1024.0, 720.0]),
        ..Default::default()
    };
    eframe::run_native(
        "olitracker",
        options,
        Box::new(|_cc| Box::new(app::OliTrackerApp::default())),
    )
}
