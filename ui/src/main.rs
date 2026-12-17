//! olitracker-ui: egui/eframe frontend entry point.
//!
//! The application state and the fixed Furnace-like panel layout live in [`app`];
//! each panel/menu is a submodule of [`windows`]. Step 8a split the original
//! single-file UI into these modules and added the top menu; step 8b made the
//! Pattern and Orders windows editable.
//!
//! - `menu`: File / Edit / Settings / Window / Help
//! - `audio`: the single persistent cpal stream (song + keyboard audition)
//! - `default_wavetables`: startup discovery/validation of user `.bin` wavetables
//! - `fs_browse`: pure, std-only helpers of the internal file browser (step 8h)
//! - `speed`: transport bar (target, BPM, tempo mode, Play/Stop, pattern length)
//! - `orders`, `pattern`: editable order grid and pattern grid
//! - `lists`: instruments/wavetables/samples navigation (placeholder editing)
//! - `instrument_editor`, `wavetable_editor`, `sample_editor`: placeholders
//! - `export_popup`: TH3 export popup (placeholder)

mod app;
mod audio;
mod default_wavetables;
mod fs_browse;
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
        Box::new(|_cc| {
            let loaded = default_wavetables::load_from_disk();
            Box::new(app::OliTrackerApp::with_default_wavetables(loaded))
        }),
    )
}
