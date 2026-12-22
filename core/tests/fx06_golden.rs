//! Golden guard for the 0x06 Engine default path and its measured residual.
//!
//! One deterministic, std-only golden on the committed 0x06 fixtures:
//!
//! - fixture identity: file length plus pinned SHA-256 of the first/last 64
//!   bytes (the full fixture digest is already pinned by `player_catalog.rs`);
//! - per-row Engine model periods for rows 0..=63 of both fixtures;
//! - the exact 204-cycle `oliv3_MainLoop` gap-class row counts;
//! - the measured residual bound (Option C in `docs/PLAYER_TIMING.md` §11):
//!   after subtracting the known `spr * (204 - 200)` MainLoop term on a
//!   204-class row, every row's real-vs-model residual stays in
//!   `[-400, +1200]` cycles and the per-fixture mean is pinned;
//! - one deterministic output checksum: the imported fx fixture rendered
//!   through the Engine default path (`Engine::new`, hardware timing) for a
//!   fixed 10 s at 48 kHz, hashed as 16-bit mono WAV bytes.
//!
//! **Clean preview is excluded by design:** `set_v06_hardware_timing(false)`
//! deliberately bypasses the measured row overhead (raw `spr * 200` loop) and
//! is pinned separately by `fx06_duration.rs`; this golden locks the default
//! hardware-exact path only.
//!
//! ```text
//! cargo test -p olitracker-core --test fx06_golden -- --nocapture
//! ```

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use olitracker_core::engine::Engine;
use olitracker_core::import_th3;
use olitracker_core::mc6809_player::{Capture, Player};
use olitracker_core::player_catalog::PLAYER_FX06;
use olitracker_core::sha256;
use olitracker_core::song::{Song, Target};
use olitracker_core::wav;

const FX_IMAGE: &str = "spike_6809_main_pcm_loop_fx06.bin";
const SYNTH_IMAGE: &str = "spike_6809_main_pcm_loop_fx06_synth.bin";
const FX_BYTES: usize = 7_925;
const SYNTH_BYTES: usize = 6_068;
/// SHA-256 of the first 64 bytes of both fixtures (the shared player code
/// template) and of each fixture's last 64 payload bytes.
const FX_PREFIX_SHA256: &str =
    "ff9ca65d023b362d4cbef46bd62b969408d13b776e4d01988347254616c6bd9b";
const FX_SUFFIX_SHA256: &str =
    "8fb8bcfcbeec7fa2a3b650bc72ceb10139681bcd41596faa65b27e20427edc66";
const SYNTH_PREFIX_SHA256: &str =
    "ff9ca65d023b362d4cbef46bd62b969408d13b776e4d01988347254616c6bd9b";
const SYNTH_SUFFIX_SHA256: &str =
    "37324f8ec04e93d3d1b06e77cd325bbdd9283f0e43f175551a53d10d506e48b2";

const ROWS: usize = 64;
const DAC_HZ: u32 = 5_000;
const CAPTURE_CYCLES: u64 = 10_000_000;
const HOST_HZ: u32 = 48_000;
const GOLDEN_SECONDS: usize = 10;
const GOLDEN_FRAMES: usize = HOST_HZ as usize * GOLDEN_SECONDS;

/// `spr * (204 - 200)` for `spr = 591`: the already-characterised 204-cycle
/// channel-2 out-of-range MainLoop class charged to a 204-mode row.
const GAP_204_ROW_CYCLES: i64 = 591 * 4;
const POST_204_MIN: i64 = -400;
const POST_204_MAX: i64 = 1_200;

/// SHA-256 of 16-bit mono WAV rendered by the default Engine for 10 s at 48 kHz.
const GOLDEN_WAV_SHA256: &str =
    "ce51b3d712be41b2ad59286b85b2e3243254c900f32d1416593dd438153db806";

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn fixture(name: &str) -> Vec<u8> {
    fs::read(fixtures_dir().join(name)).expect("read fixture image")
}

fn assert_fixture_identity(
    name: &str,
    image: &[u8],
    bytes: usize,
    prefix_sha256: &str,
    suffix_sha256: &str,
) {
    assert_eq!(image.len(), bytes, "{name}: fixture length moved");
    assert_eq!(
        sha256::hex(&image[..64]),
        prefix_sha256,
        "{name}: fixture prefix checksum moved"
    );
    assert_eq!(
        sha256::hex(&image[image.len() - 64..]),
        suffix_sha256,
        "{name}: fixture suffix checksum moved"
    );
}

fn import_fixture(image: &[u8]) -> (Song, usize) {
    let imported = import_th3::import(&image[PLAYER_FX06.song_image_offset..])
        .expect("import committed 0x06 fixture");
    assert_eq!(imported.song.target, Target::Th3V06);
    let spr = imported
        .song
        .th3_v06
        .as_ref()
        .expect("imported 0x06 assets")
        .tempo
        .first()
        .expect("tempo event")
        .1 as usize;
    assert_eq!(spr, 591, "golden window assumes spr = 591");
    (imported.song, spr)
}

/// Modelled row cycles in row order, driven at the DAC rate on the default
/// (hardware-timing) Engine path.
fn model_rows(song: &Song) -> Vec<u32> {
    let mut engine = Engine::new(Arc::new(song.clone()), DAC_HZ, true);
    assert!(
        engine.v06_hardware_timing(),
        "Engine default must be hardware exact"
    );
    let mut rows = Vec::with_capacity(ROWS);
    let mut last: Option<(usize, usize)> = None;
    let mut guard = 0u64;
    loop {
        engine.next_dac();
        guard += 1;
        assert!(guard < 50_000_000, "Engine row model did not advance");
        let pos = engine.position();
        if Some(pos) != last {
            last = Some(pos);
            bounds_guard(pos, rows.len());
            rows.push(engine.v06_row_cycles().expect("0x06 row model"));
            if rows.len() == ROWS {
                break;
            }
        }
    }
    rows
}

fn bounds_guard(pos: (usize, usize), row: usize) {
    assert_eq!(pos.0, 0, "row {row}: left the first order");
    assert_eq!(pos.1, row, "row {row}: playhead row drifted");
}

fn real_row_periods(capture: &Capture, spr: usize) -> Vec<u64> {
    (0..ROWS)
        .map(|row| {
            let start = capture.dac[row * spr].cycle;
            let end = capture.dac[(row + 1) * spr].cycle;
            assert!(end > start, "row {row}: real period did not advance");
            end - start
        })
        .collect()
}

/// True when the row's modal internal DAC-write gap is the characterised
/// 204-cycle channel-2 out-of-range MainLoop path.
fn is_204_gap_row(capture: &Capture, spr: usize, row: usize) -> bool {
    let start = row * spr;
    let end = (row + 1) * spr;
    let mut hist = std::collections::BTreeMap::new();
    for i in start..end - 1 {
        let gap = capture.dac[i + 1].cycle - capture.dac[i].cycle;
        *hist.entry(gap).or_insert(0usize) += 1;
    }
    hist.into_iter()
        .max_by_key(|&(_, n)| n)
        .map(|(gap, _)| gap)
        == Some(204)
}

fn assert_measured_residual_bound(
    name: &str,
    model: &[u32],
    capture: &Capture,
    spr: usize,
    expected_204_rows: usize,
    expected_residual_mean: f64,
    expected_post_204_mean: f64,
) {
    let real = real_row_periods(capture, spr);
    let gap204_rows = (0..ROWS)
        .filter(|&row| is_204_gap_row(capture, spr, row))
        .count();
    assert_eq!(
        gap204_rows, expected_204_rows,
        "{name}: 204-cycle gap-class row count moved"
    );

    let mut residual_sum = 0i64;
    let mut post_204_sum = 0i64;
    for row in 0..ROWS {
        let residual = real[row] as i64 - model[row] as i64;
        let post_204 = residual - if is_204_gap_row(capture, spr, row) {
            GAP_204_ROW_CYCLES
        } else {
            0
        };
        assert!(
            (POST_204_MIN..=POST_204_MAX).contains(&post_204),
            "{name} row {row}: bounded residual moved to {post_204:+} \
             (real {} vs model {}, allowed {POST_204_MIN:+}..={POST_204_MAX:+} \
             after the known 204-cycle MainLoop term)",
            real[row],
            model[row]
        );
        residual_sum += residual;
        post_204_sum += post_204;
    }
    let residual_mean = residual_sum as f64 / ROWS as f64;
    let post_204_mean = post_204_sum as f64 / ROWS as f64;
    assert!(
        (residual_mean - expected_residual_mean).abs() <= 2.0,
        "{name}: mean real-vs-model residual moved: {residual_mean:+.2} \
         (expected {expected_residual_mean:+.2} ±2)"
    );
    assert!(
        (post_204_mean - expected_post_204_mean).abs() <= 2.0,
        "{name}: mean post-204 residual moved: {post_204_mean:+.2} \
         (expected {expected_post_204_mean:+.2} ±2)"
    );
    eprintln!(
        "{name}: 204-class {gap204_rows}/{ROWS}, residual mean {residual_mean:+.2}, \
         post-204 mean {post_204_mean:+.2}"
    );
}

fn assert_fx_model_rows(model: &[u32]) {
    for (row, &cycles) in model.iter().enumerate() {
        let want = match row {
            0 => 123_074,
            58 => 122_470,
            60..=63 => 122_897,
            _ => 122_618,
        };
        assert_eq!(cycles, want, "fx Engine row {row} model period moved");
    }
    let mean = model.iter().map(|&c| c as f64).sum::<f64>() / ROWS as f64;
    assert!(
        (mean - 122_640.25).abs() < 0.01,
        "fx Engine model mean moved: {mean:.2} (expected 122640.25)"
    );
}

fn assert_synth_model_rows(model: &[u32]) {
    for (row, &cycles) in model.iter().enumerate() {
        let want = match row {
            0 | 32 => 122_972,
            8 | 24 | 40 | 56 => 122_795,
            16 | 48 => 123_074,
            _ => 122_618,
        };
        assert_eq!(cycles, want, "synth Engine row {row} model period moved");
    }
    let mean = model.iter().map(|&c| c as f64).sum::<f64>() / ROWS as f64;
    assert!(
        (mean - 122_654.375).abs() < 0.01,
        "synth Engine model mean moved: {mean:.2} (expected 122654.375)"
    );
}

#[test]
fn v06_engine_default_path_golden_and_bounded_residual() {
    let fx_image = fixture(FX_IMAGE);
    assert_fixture_identity(
        FX_IMAGE,
        &fx_image,
        FX_BYTES,
        FX_PREFIX_SHA256,
        FX_SUFFIX_SHA256,
    );
    let synth_image = fixture(SYNTH_IMAGE);
    assert_fixture_identity(
        SYNTH_IMAGE,
        &synth_image,
        SYNTH_BYTES,
        SYNTH_PREFIX_SHA256,
        SYNTH_SUFFIX_SHA256,
    );

    let (fx_song, fx_spr) = import_fixture(&fx_image);
    let fx_model = model_rows(&fx_song);
    assert_fx_model_rows(&fx_model);

    let (synth_song, synth_spr) = import_fixture(&synth_image);
    let synth_model = model_rows(&synth_song);
    assert_synth_model_rows(&synth_model);

    // Single deterministic output golden: Engine default (hardware-exact)
    // path, fixed 48 kHz / 10 s, checksum over the rendered 16-bit mono WAV.
    let mut engine = Engine::new(Arc::new(fx_song.clone()), HOST_HZ, true);
    assert!(
        engine.v06_hardware_timing(),
        "golden must ride the default hardware-exact path"
    );
    let rendered = engine.render(GOLDEN_FRAMES);
    assert_eq!(rendered.len(), GOLDEN_FRAMES);
    let wav_bytes = wav::to_wav_mono16(&rendered, HOST_HZ);
    let wav_sha256 = sha256::hex(&wav_bytes);
    assert_eq!(
        wav_sha256, GOLDEN_WAV_SHA256,
        "fx default Engine 48 kHz / 10 s WAV checksum moved (actual {wav_sha256})"
    );

    let player = Player::from_spec(&PLAYER_FX06).expect("load pinned 0x06 player");
    let fx_raw = &fx_image[PLAYER_FX06.song_image_offset..];
    let fx_capture = player.capture(fx_raw, CAPTURE_CYCLES).expect("capture fx");
    assert_measured_residual_bound(
        FX_IMAGE,
        &fx_model,
        &fx_capture,
        fx_spr,
        60,
        2_424.61,
        208.36,
    );

    let synth_raw = &synth_image[PLAYER_FX06.song_image_offset..];
    let synth_capture = player
        .capture(synth_raw, CAPTURE_CYCLES)
        .expect("capture synth");
    assert_measured_residual_bound(
        SYNTH_IMAGE,
        &synth_model,
        &synth_capture,
        synth_spr,
        32,
        1_448.83,
        266.83,
    );
}

