//! Step 2: prove the 0x06 audio clock runs at the measured row timing.
//!
//! The engine charges each row's measured CPU overhead as a **zero-order hold**
//! (`docs/PLAYER_TIMING.md` §11), so a row lasts
//! `spr * 200 + fixed + oliv3_NextRow` cycles instead of the raw `spr * 200`
//! loop. The **primary fixture** is `tests/fixtures/test_v06_synth.bin`, built
//! programmatically by `examples/gen_v06_fixture.rs` (not a Furnace export), so
//! this timing probe is isolated from any Furnace post-processing. It reports the
//! real output time, the cycles per row and the BPM, proving the audio clock
//! changed speed to the assembly reality (≈122.3 BPM, not the ≈126.9
//! zero-overhead value).
//!
//! ```text
//! cargo test -p olitracker-core --test fx06_duration -- --nocapture
//! ```
//!
//! The engine is driven at exactly the DAC rate: `host_rate = 1_000_000 / 200 =
//! 5000`, so each `next_dac()` is one 200-cycle `MainLoop` iteration and the row
//! clock is counted in DAC samples with no host-rate resampling in the way. The
//! whole first order (`ROWS` rows) is averaged, and a second engine renders ten
//! seconds at 48 kHz (the UI preview rate) and counts the row boundaries it
//! crosses: the count and the span BPM must match the DAC-clock timing, which
//! proves the resampler does not change the tempo. A third run in **clean
//! preview** mode (`Engine::set_v06_hardware_timing(false)`) must drop back to the
//! raw `spr * 200` loop (≈126.90 BPM), proving the two modes are distinct.
//!
//! **External validation** against the Furnace-authored `test_v06_fx.bin` is a
//! separate, `#[ignore]`d test: it needs the sibling `olitracker3v_asm/songs/`
//! checkout, so it never gates a clean tree.
//!
//! ```text
//! cargo test -p olitracker-core --test fx06_duration -- --ignored --nocapture
//! ```

use std::path::{Path, PathBuf};
use std::sync::Arc;

use olitracker_core::engine::Engine;
use olitracker_core::import_th3;
use olitracker_core::song::{Song, Target};

/// Measured per-sample `MainLoop` cost for 0x06 (cycle6809.py / emulator).
const TICK_CYCLES: f64 = 200.0;
/// Six tick boundaries per row (each charges a share of the row overhead).
const TICKS_PER_ROW: f64 = 6.0;
/// `1 MHz / 200 cycles` = one DAC sample every 200 CPU cycles.
const DAC_HZ: u32 = 5000;
/// Rows rendered for the timing average: the whole first order.
const ROWS: usize = 64;
/// The hardware-exact BPM the row model predicts over the first order of
/// `test_v06_fx.bin` (mean `122640.25` cycles/row, `docs/PLAYER_TIMING.md` §11).
const HARDWARE_BPM: f64 = 122.31;
/// Host rate of the UI preview path.
const HOST_HZ: u32 = 48_000;
/// Seconds of 48 kHz output the host cross-check renders.
const HOST_SECONDS: u32 = 10;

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

/// The committed, Olitracker-generated 0x06 fixture (not a Furnace export):
/// `core/examples/gen_v06_fixture.rs` builds a `Song` programmatically and packs
/// its `Th3V06Assets` into the 0x06 layout.
fn synthetic_fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/test_v06_synth.bin")
}

/// One DAC-clock run: the engine driven at `DAC_HZ` so each `next_dac()` is one
/// 200-cycle `MainLoop` iteration.
struct DacRun {
    /// `next_dac()` calls to cross `rows` row boundaries (one call = 200 cycles).
    calls: u64,
    /// `next_dac()` calls to the first row boundary.
    first_row_calls: u64,
    /// Modelled cycles of row 0 (`Engine::v06_row_cycles` right after load).
    row0_cycles: u32,
}

struct Measurement {
    /// The file's first tempo event (`samples/row`).
    spr: u16,
    /// The importer's file label and SHA-256 of the bytes that were played: the
    /// digest must equal the `sha256` line of the file's manifest block, which is
    /// what proves a Rust preview and a DCmoto run use one file.
    file_name: String,
    file_sha256: String,
    rows: usize,
    /// Hardware-exact clock (the default): row overhead charged as a ZOH.
    hardware: DacRun,
    /// Clean-preview clock (`set_v06_hardware_timing(false)`): raw `spr * 200`.
    preview: DacRun,
    /// Row boundaries crossed by `HOST_SECONDS` of 48 kHz output.
    host_boundaries: usize,
    /// Index (in host samples) of the first and last crossing in that render.
    host_first: u64,
    host_last: u64,
}

/// Drive one engine at the DAC rate until it has crossed `rows` row boundaries.
/// `hardware = true` is the default ZOH clock; `false` requests clean preview.
fn dac_run(song: &Song, rows: usize, hardware: bool) -> DacRun {
    let mut engine = Engine::new(Arc::new(song.clone()), DAC_HZ, true);
    assert!(engine.unavailable().is_none(), "the imported song plays");
    engine.set_v06_hardware_timing(hardware);
    let mut calls = 0u64;
    let mut first_row_calls = 0u64;
    let mut row0_cycles = 0u32;
    let mut changes = 0usize;
    let mut prev = engine.position();
    while changes < rows {
        engine.next_dac();
        calls += 1;
        if calls == 1 {
            // Row 0 is loaded by the first tick; capture its modelled cycles.
            row0_cycles = engine.v06_row_cycles().expect("0x06 row model");
        }
        let now = engine.position();
        if now != prev {
            changes += 1;
            if changes == 1 {
                first_row_calls = calls;
            }
            prev = now;
        }
        assert!(calls < 50_000_000, "playback is not advancing");
    }
    DacRun {
        calls,
        first_row_calls,
        row0_cycles,
    }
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

    let hardware = dac_run(&imported.song, ROWS, true);
    let preview = dac_run(&imported.song, ROWS, false);

    // Cross-check the host path: HOST_SECONDS of 48 kHz output, counting the row
    // boundaries and remembering the first/last sample index so the span gives a
    // precise BPM (a whole-boundary count is quantised to +-1 row).
    let mut host = Engine::new(Arc::new(imported.song.clone()), HOST_HZ, true);
    let mut changes = 0usize;
    let mut host_first = 0u64;
    let mut host_last = 0u64;
    let mut prev = host.position();
    for i in 1..=HOST_SECONDS as u64 * HOST_HZ as u64 {
        host.next_dac();
        let now = host.position();
        if now != prev {
            changes += 1;
            if changes == 1 {
                host_first = i;
            }
            host_last = i;
            prev = now;
        }
    }

    Measurement {
        spr,
        file_name: imported.report.file_name.clone(),
        file_sha256: imported.report.file_sha256.clone(),
        rows: ROWS,
        hardware,
        preview,
        host_boundaries: changes,
        host_first,
        host_last,
    }
}

/// The `sha256` value of `bin`'s own `[song <file>]` block in the sibling
/// `manifest.txt`, if the file sits next to one.
fn manifest_sha(bin: &Path) -> Option<String> {
    let dir = bin.parent()?;
    let name = bin.file_name()?.to_str()?;
    let text = std::fs::read_to_string(dir.join("manifest.txt")).ok()?;
    let mut in_block = false;
    for line in text.lines() {
        let line = line.trim();
        if let Some(song) = line.strip_prefix("[song ") {
            in_block = song.trim_end_matches(']') == name;
        } else if in_block {
            if let Some(hex) = line.strip_prefix("sha256 ") {
                return Some(hex.trim().to_owned());
            }
        }
    }
    None
}

#[test]
fn report_measured_duration_and_bpm() {
    // Primary fixture: the committed, Olitracker-generated 0x06 file. It is
    // always present, so this test never skips.
    let bins = vec![synthetic_fixture()];
    for path in bins {
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        // A pure generator always emits exactly this many bytes: a structure guard.
        assert_eq!(size, 1972, "{} drifted in size", path.display());
        let m = measure(&path);

        // Cycles per row and BPM from the DAC-clock runs. One `next_dac()` call
        // consumes 200 cycles and one beat is four rows, so `bpm = 15e6 / cycles`.
        let hard_cycles = m.hardware.calls as f64 * TICK_CYCLES / m.rows as f64;
        let hard_bpm = 15_000_000.0 / hard_cycles;
        let zero_cycles = m.spr as f64 * TICK_CYCLES;
        let zero_bpm = 15_000_000.0 / zero_cycles;
        let preview_cycles = m.preview.calls as f64 * TICK_CYCLES / m.rows as f64;
        let preview_bpm = 15_000_000.0 / preview_cycles;
        let row0_bpm = 15_000_000.0 / m.hardware.row0_cycles as f64;

        eprintln!("--- {} ({size} B, first spr={}) ---", path.display(), m.spr);
        eprintln!("file:    {} sha256 {}", m.file_name, m.file_sha256);
        if let Some(expected) = manifest_sha(&path) {
            assert_eq!(
                m.file_sha256, expected,
                "the bytes played must be the manifest's {}",
                path.display()
            );
            eprintln!("manifest sha256: matches (same file Rust and DCmoto run)");
        }

        // Row 0 charges five of its six overhead shares (the sixth is the tail
        // that delays the next row), so its interval is shorter than its full
        // modelled row length.
        let hold0 = (m.hardware.row0_cycles as f64 - zero_cycles) / TICKS_PER_ROW;
        let expected_first = (m.hardware.row0_cycles as f64 - hold0) / TICK_CYCLES;
        eprintln!(
            "row 0:   {} DAC samples = {:.6} s (model {} cyc = {row0_bpm:.2} BPM; \
             expected {expected_first:.1} samples)",
            m.hardware.first_row_calls,
            m.hardware.first_row_calls as f64 / DAC_HZ as f64,
            m.hardware.row0_cycles
        );
        eprintln!(
            "{} rows:  {} DAC samples = {:.6} s (avg {hard_cycles:.2} cycles/row = \
             {hard_bpm:.3} BPM) [hardware exact]",
            m.rows,
            m.hardware.calls,
            m.hardware.calls as f64 / DAC_HZ as f64
        );
        eprintln!(
            "clean preview: {} DAC samples = {preview_bpm:.3} BPM (raw spr*200 = \
             {zero_cycles:.0} cyc = {zero_bpm:.2} BPM)",
            m.preview.calls
        );

        // Ten seconds of 48 kHz output: the boundary count proves the row clock
        // is ~122 BPM long, the span BPM proves the resampler keeps it.
        let host_seconds = HOST_SECONDS as f64;
        let expected_host = host_seconds * 1_000_000.0 / hard_cycles;
        let span_samples = m.host_last.saturating_sub(m.host_first);
        let span_seconds = span_samples as f64 / HOST_HZ as f64;
        let host_bpm = if m.host_boundaries > 1 {
            60.0 * (m.host_boundaries as f64 - 1.0) / (span_seconds * 4.0)
        } else {
            0.0
        };
        eprintln!(
            "48 kHz:  {} row boundaries in {host_seconds:.3} s (expected {expected_host:.2}); \
             span {} row(s) = {span_seconds:.4} s = {host_bpm:.2} BPM",
            m.host_boundaries,
            m.host_boundaries.saturating_sub(1)
        );

        // Clean preview is exactly the raw loop: `spr` DAC samples per row and no
        // holds, so its BPM is the zero-overhead value by construction.
        assert_eq!(
            m.preview.first_row_calls, m.spr as u64,
            "clean preview row 0 is exactly spr DAC samples"
        );
        // The synthetic fixture is a single order, so its 64th observed change is
        // the loop wrap: `next_row` returns "ended" without touching `cur_*`,
        // `reset_to_start` clears `started`, and the row-0 reload lands on the
        // next DAC tick - one extra tick the multi-order Furnace file does not pay.
        let raw_preview_calls = m.rows as u64 * m.spr as u64;
        assert!(
            m.preview.calls.abs_diff(raw_preview_calls) <= 1,
            "clean preview is the raw spr * 200 loop (±1 wrap tick): {} vs {raw_preview_calls}",
            m.preview.calls
        );
        assert!(
            (preview_bpm - zero_bpm).abs() < 0.01,
            "clean preview {preview_bpm:.3} BPM must be the raw {zero_bpm:.3} BPM"
        );

        // The hardware-exact clock charges the overhead as a ZOH: ~122.31 BPM,
        // strictly slower than the raw loop and the row-0 interval matches the
        // model minus its sixth-boundary tail.
        assert!(
            m.hardware.calls > m.preview.calls,
            "hardware exact must add the row overhead ({} vs {} samples)",
            m.hardware.calls,
            m.preview.calls
        );
        assert!(
            hard_bpm <= zero_bpm + 1e-9,
            "hardware clock {hard_bpm:.3} BPM must not be faster than the raw {zero_bpm:.3}"
        );
        if m.spr == 591 {
            assert!(
                (hard_bpm - HARDWARE_BPM).abs() < 0.1,
                "the first order must run at ~{HARDWARE_BPM} BPM, got {hard_bpm:.3}"
            );
            assert!(
                hard_bpm < zero_bpm - 4.0,
                "hardware clock {hard_bpm:.2} BPM must be clearly slower than the raw {zero_bpm:.2}"
            );
            assert!(
                (m.hardware.first_row_calls as f64 - expected_first).abs() <= 2.0,
                "row 0 interval {} samples vs expected {expected_first:.1}",
                m.hardware.first_row_calls
            );
        }

        // The 48 kHz path must cross the boundaries the measured clock predicts
        // and keep the same tempo (the resampler never changes the BPM).
        assert!(
            (m.host_boundaries as f64 - expected_host).abs() <= 1.5,
            "48 kHz must cross {expected_host:.2} boundaries in {host_seconds:.0} s, got {}",
            m.host_boundaries
        );
        assert!(
            (host_bpm - hard_bpm).abs() < 0.5,
            "48 kHz span BPM {host_bpm:.2} must match the DAC-clock {hard_bpm:.2}"
        );
    }
}

/// **External validation** (ignored by default): compare the primary synthetic
/// fixture with the Furnace-authored `test_v06_fx.bin` from the sibling
/// `olitracker3v_asm/songs/` checkout. Both must land on the same hardware-exact
/// clock (≈122.3 BPM); the small delta is the single-order wrap (see the primary
/// test) plus the different per-row record mix. Run with:
///
/// ```text
/// cargo test -p olitracker-core --test fx06_duration -- --ignored --nocapture
/// ```
#[test]
#[ignore = "external validation: needs olitracker3v_asm/songs/test_v06_fx.bin"]
fn external_validation_against_furnace() {
    let synthetic = measure(&synthetic_fixture());
    let syn_bpm =
        15_000_000.0 / (synthetic.hardware.calls as f64 * TICK_CYCLES / synthetic.rows as f64);
    eprintln!(
        "external validation: primary {} = {syn_bpm:.3} BPM [hardware exact]",
        synthetic.file_name
    );

    let bins = bins();
    if bins.is_empty() {
        eprintln!(
            "external validation: no sibling songs/ checkout and no OLITRACKER_FX06_BIN; skipped"
        );
        return;
    }
    for path in bins {
        let fm = measure(&path);
        let furnace_bpm =
            15_000_000.0 / (fm.hardware.calls as f64 * TICK_CYCLES / fm.rows as f64);
        let delta = syn_bpm - furnace_bpm;
        eprintln!(
            "external validation: {} = {furnace_bpm:.3} BPM; delta {delta:+.3} BPM",
            fm.file_name
        );
        assert!(
            delta.abs() < 0.2,
            "synthetic {syn_bpm:.3} BPM vs {} {furnace_bpm:.3} BPM differ by {delta:+.3}",
            fm.file_name
        );
    }
}
