//! Pin the 0x06 per-row timing model against `test_v06_fx.bin`.
//!
//! The engine now carries the measured row-timing model from
//! `docs/PLAYER_TIMING.md` §11: each played row costs
//! `spr * 200 + fixed overhead + this row's oliv3_NextRow cost`. This test drives
//! the file's first order (64 rows) and asserts the **structural** per-row
//! deviations the model predicts - the three row classes that differ from the
//! common keep+slide row - and reports the modelled mean BPM.
//!
//! These are model integers, not a hardware capture: the DCmoto residual
//! (`+530 cyc/row` base, the three ~`+2100` spikes) is deliberately UNMODELLED
//! and documented as an open item, so it must never be added here.
//!
//! ```text
//! cargo test -p olitracker-core --test fx06_row_timing -- --nocapture
//! ```

use std::path::{Path, PathBuf};
use std::sync::Arc;

use olitracker_core::engine::Engine;
use olitracker_core::import_th3;
use olitracker_core::song::Target;

/// `1 MHz / 200 cycles` = one DAC sample every 200 CPU cycles.
const DAC_HZ: u32 = 5000;
/// Rows in order 0 of `test_v06_fx.bin`.
const ROWS: usize = 64;

/// The sibling `songs/` checkout entry for this pinning test.
fn bin() -> Option<PathBuf> {
    let songs = std::env::var_os("OLITRACKER_SONGS_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            let songs = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .and_then(Path::parent)
                .map(|both| both.join("olitracker3v_asm").join("songs"))?;
            songs.is_dir().then_some(songs)
        })?;
    let path = songs.join("test_v06_fx.bin");
    path.is_file().then_some(path)
}

/// Drive one row at a time and return the modelled cycles of rows `0..ROWS` of
/// the first order, in row order.
fn order0_row_cycles(song: olitracker_core::song::Song) -> Vec<u32> {
    let mut engine = Engine::new(Arc::new(song), DAC_HZ, true);
    assert!(engine.unavailable().is_none(), "the imported song plays");
    let mut rows = Vec::with_capacity(ROWS);
    let mut last: Option<(usize, usize)> = None;
    let mut guard = 0u64;
    loop {
        engine.next_dac();
        guard += 1;
        assert!(guard < 50_000_000, "playback is not advancing");
        let pos = engine.position();
        if Some(pos) != last {
            last = Some(pos);
            assert_eq!(pos.0, 0, "still in the first order");
            rows.push(engine.v06_row_cycles().expect("0x06 row model"));
            if rows.len() == ROWS {
                break;
            }
        }
    }
    rows
}

#[test]
fn structural_rows_match_the_measured_model() {
    let Some(path) = bin() else {
        eprintln!("fx06 row timing: no sibling songs/ checkout, skipped");
        return;
    };
    let imported = import_th3::import_file(&path)
        .unwrap_or_else(|e| panic!("import {}: {e}", path.display()));
    assert_eq!(imported.song.target, Target::Th3V06, "{} is 0x06", path.display());
    assert!(
        imported.report.file_sha256.starts_with("4da4d2f5"),
        "unexpected file {} sha256 {}",
        imported.report.file_name,
        imported.report.file_sha256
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
    assert_eq!(spr, 591, "this pinning test is for the 591-sample-row file");

    let rows = order0_row_cycles(imported.song);
    assert_eq!(rows.len(), ROWS, "collected one row per first-order row");

    // Row 1 is the common keep+slide row: ch0 decodes a `0xFE` keep, ch1/ch2
    // hold -> `98 + 148` NextRow cycles on top of `591 * 200 + 4172` fixed.
    let base = rows[1];
    assert_eq!(base, 122_618, "keep+slide row total");

    // The three structural rows the model predicts, relative to `base`.
    assert_eq!(
        rows[0] as i64 - base as i64,
        456,
        "row 0 decodes all three channels (+ch1 note, +ch2 PCM)"
    );
    assert_eq!(
        rows[58] as i64 - base as i64,
        -148,
        "row 58 is the only all-hold row"
    );
    for r in 60..64 {
        assert_eq!(
            rows[r] as i64 - base as i64,
            279,
            "row {r} decodes ch2 PCM on top of ch0"
        );
    }

    // Every other row is the plain keep+slide row: no extra structural cost.
    for (r, &cycles) in rows.iter().enumerate() {
        if r == 0 || r == 58 || (60..64).contains(&r) {
            continue;
        }
        assert_eq!(cycles, base, "row {r} is a keep+slide row");
    }

    // Modelled mean BPM: 58 common rows, one triple decode, one all-hold and
    // four PCM-decode rows, over four rows per beat at 1 MHz.
    let sum: u64 = rows.iter().map(|&c| c as u64).sum();
    let mean = sum as f64 / ROWS as f64;
    let bpm = 60.0 * 1_000_000.0 / (mean * 4.0);
    eprintln!(
        "0x06 modelled mean: {mean:.2} cycles/row = {bpm:.3} BPM \
         (spr {spr} * 200 = {} zero-overhead = {:.3} BPM)",
        spr as u32 * 200,
        60.0 * 1_000_000.0 / (spr as f64 * 200.0 * 4.0)
    );
    assert!(
        (mean - 122_640.25).abs() < 0.01,
        "modelled mean row cycles {mean:.2}"
    );
    assert!((bpm - 122.309).abs() < 0.01, "modelled mean BPM {bpm:.3}");
}

#[test]
fn non_v06_targets_have_no_row_model() {
    // The row model is 0x06-only; every other target is timed by `Timing`.
    let song = olitracker_core::song::Song::new(Target::Th3V04);
    let engine = Engine::new(Arc::new(song), DAC_HZ, true);
    assert!(engine.v06_row_cycles().is_none());
    assert!(engine.v06_effective_bpm().is_none());
}
