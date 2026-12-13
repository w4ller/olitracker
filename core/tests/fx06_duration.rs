//! Step 0a: headless duration probe for the experimental 0x06 player.
//!
//! Renders `ROWS` rows of the **same** `.bin` the DCmoto player runs and reports,
//! at the raw DAC clock, the real output time, the DAC cycles per row and the BPM,
//! then compares them with the zero-overhead model in use before the
//! listing-driven row timing lands (`spr * 200` cycles/row).
//!
//! ```text
//! cargo test -p olitracker-core --test fx06_duration -- --nocapture
//! ```
//!
//! The engine is driven at exactly the DAC rate: `host_rate = 1_000_000 / 200 =
//! 5000`, so each `next_dac()` is one 200-cycle `MainLoop` iteration and the row
//! clock is counted in DAC samples with no host-rate resampling in the way. A
//! second engine at 48 kHz counts the row boundaries crossed in exactly one
//! second, to show whether the resampler changes the tempo.
//!
//! Set `OLITRACKER_FX06_BIN=/path/to/other.bin` to probe another file (e.g. a
//! freshly exported one) in the same run.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use olitracker_core::engine::Engine;
use olitracker_core::import_th3;
use olitracker_core::song::Target;

/// Measured per-sample `MainLoop` cost for 0x06 (cycle6809.py / emulator).
const TICK_CYCLES: f64 = 200.0;
/// `1 MHz / 200 cycles` = one DAC sample every 200 CPU cycles.
const DAC_HZ: u32 = 5000;
/// Rows rendered for the timing average (kept inside the first order).
const ROWS: usize = 16;

/// The sibling `songs/` checkout, or `None` in a tree without it.
fn songs_dir() -> Option<PathBuf> {
    std::env::var_os("OLITRACKER_SONGS_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            let songs = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .and_then(Path::parent)
                .map(|both| both.join("olitracker3v_asm").join("songs"))?;
            songs.is_dir().then_some(songs)
        })
}

/// `test_v06_fx.bin` from the sibling checkout plus `OLITRACKER_FX06_BIN`.
fn bins() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(dir) = songs_dir() {
        let p = dir.join("test_v06_fx.bin");
        if p.is_file() {
            out.push(p);
        }
    }
    if let Some(extra) = std::env::var_os("OLITRACKER_FX06_BIN") {
        out.push(PathBuf::from(extra));
    }
    out
}

struct Measurement {
    /// The file's first tempo event (`samples/row`).
    spr: u16,
    /// DAC samples from row 0 load to the first row boundary.
    first_row_ticks: u64,
    /// DAC samples for `rows` row boundaries.
    rows_ticks: u64,
    rows: usize,
    /// Row boundaries crossed by exactly one second at 48 kHz.
    host_rows_in_1s: usize,
}

fn measure(path: &Path) -> Measurement {
    let imported =
        import_th3::import_file(path).unwrap_or_else(|e| panic!("import {}: {e}", path.display()));
    assert_eq!(
        imported.song.target,
        Target::Th3V06,
        "{} is 0x06",
        path.display()
    );
    let spr = imported
        .song
        .th3_v06
        .as_ref()
        .expect("0x06 assets")
        .tempo
        .first()
        .expect("a tempo event")
        .1;

    // Count DAC samples until the playhead has moved `ROWS` row boundaries.
    let mut engine = Engine::new(Arc::new(imported.song.clone()), DAC_HZ, true);
    assert!(engine.unavailable().is_none(), "the imported song plays");
    let mut ticks = 0u64;
    let mut first_row_ticks = 0u64;
    let mut changes = 0usize;
    let mut prev = engine.position();
    while changes < ROWS {
        engine.next_dac();
        ticks += 1;
        let now = engine.position();
        if now != prev {
            changes += 1;
            if changes == 1 {
                first_row_ticks = ticks;
            }
            prev = now;
        }
        assert!(ticks < 5_000_000, "playback is not advancing");
    }

    // Cross-check the host path: one second of 48 kHz output.
    let mut host = Engine::new(Arc::new(imported.song), 48_000, true);
    let mut changes = 0usize;
    let mut prev = host.position();
    for _ in 0..48_000 {
        host.next_dac();
        let now = host.position();
        if now != prev {
            changes += 1;
            prev = now;
        }
    }

    Measurement {
        spr,
        first_row_ticks,
        rows_ticks: ticks,
        rows: ROWS,
        host_rows_in_1s: changes,
    }
}

#[test]
fn report_measured_duration_and_bpm() {
    let bins = bins();
    if bins.is_empty() {
        eprintln!(
            "fx06 duration: no sibling songs/ checkout and no OLITRACKER_FX06_BIN, skipped"
        );
        return;
    }
    for path in bins {
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let m = measure(&path);

        let row_seconds = m.first_row_ticks as f64 / DAC_HZ as f64;
        let cycles_per_row = m.first_row_ticks as f64 * TICK_CYCLES;
        // One beat = four rows (the tracker's default rows/beat).
        let bpm = 60.0 / (row_seconds * 4.0);
        let total_seconds = m.rows_ticks as f64 / DAC_HZ as f64;
        let model_cycles = m.spr as f64 * TICK_CYCLES;
        let model_bpm = 60.0 * DAC_HZ as f64 / (m.spr as f64 * 4.0);

        eprintln!("--- {} ({size} B, first spr={}) ---", path.display(), m.spr);
        eprintln!(
            "row 0:   {} DAC samples = {row_seconds:.6} s = {cycles_per_row:.0} cycles/row = {bpm:.2} BPM",
            m.first_row_ticks
        );
        eprintln!(
            "{} rows:  {} DAC samples = {total_seconds:.6} s (avg {:.3} samples/row = {:.2} BPM)",
            m.rows,
            m.rows_ticks,
            m.rows_ticks as f64 / m.rows as f64,
            60.0 * (m.rows as f64 / total_seconds) / 4.0
        );
        eprintln!(
            "model:   spr*200 = {model_cycles:.0} cycles/row = {model_bpm:.2} BPM (zero overhead)"
        );
        eprintln!(
            "48 kHz:  {} row boundaries in 1.000 s (expected {:.2})",
            m.host_rows_in_1s,
            DAC_HZ as f64 / m.spr as f64
        );

        assert_eq!(
            m.first_row_ticks, m.spr as u64,
            "row 0 must be exactly spr DAC samples (got {} vs spr {})",
            m.first_row_ticks, m.spr
        );
        assert!(
            (bpm - model_bpm).abs() < 0.05,
            "BPM {bpm:.2} must match the zero-overhead model {model_bpm:.2}"
        );
    }
}
