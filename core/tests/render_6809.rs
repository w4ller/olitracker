use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use olitracker_core::engine::{dac_to_sample, Engine};
use olitracker_core::fx;
use olitracker_core::import_th3;
use olitracker_core::mc6809::BANK_PAGE_STRIDE;
use olitracker_core::mc6809_player::{
    resample_dac, Capture, Player, PlayerError, FINE_PAGE, FINE_TABLE_BYTES, MAX_SONG_BYTES,
    SONG_IMAGE_OFFSET,
};
use olitracker_core::song::{Song, Target, Th3V06Assets};
use olitracker_core::wav;

const FX_IMAGE: &str = "spike_6809_main_pcm_loop_fx06.bin";
const SYNTH_IMAGE: &str = "spike_6809_main_pcm_loop_fx06_synth.bin";
const CAPTURE_CYCLES: u64 = 10_000_000;

/// Estimator: none (fixed row count); it is the window used by the row-period
/// and 204-cycle pins below. Window: rows 0..=63 (the first order of both
/// fixtures). Provenance: MAME 0.289 trace via `tools/mame/test.lua`,
/// rows 0..63 cycle-for-cycle (docs/DECISIONS.md decision 22).
const PIN_ROWS: usize = 64;
/// Estimator: arithmetic mean of the 64 full DAC-write row periods (write
/// index `row * spr` to `(row + 1) * spr`, `spr = 591`) in the emulator capture.
/// Window: rows 0..=63.
/// Provenance: MAME 0.289 trace of the fx fixture via `tools/mame/test.lua`,
/// rows 0..63 cycle-for-cycle (docs/DECISIONS.md decision 22).
const FX_ROW_PERIOD_MEAN: f64 = 125_064.86;
/// Tolerance for [`FX_ROW_PERIOD_MEAN`] over the same rows 0..=63 window and
/// estimator; the MAME 0.289 trace via `tools/mame/test.lua` matches the
/// emulator cycle-for-cycle, so ±2 cycles leaves only the fractional rounding.
const FX_ROW_PERIOD_TOLERANCE: f64 = 2.0;
/// Estimator: arithmetic mean of the 64 full DAC-write row periods (write
/// index `row * spr` to `(row + 1) * spr`, `spr = 591`) in the emulator capture.
/// Window: rows 0..=63.
/// Provenance: MAME 0.289 trace of the synthetic fixture via
/// `tools/mame/test.lua`, rows 0..63 cycle-for-cycle (docs/DECISIONS.md
/// decision 22).
const SYNTH_ROW_PERIOD_MEAN: f64 = 124_103.10;
/// Tolerance for [`SYNTH_ROW_PERIOD_MEAN`] over the same rows 0..=63 window
/// and estimator; the MAME 0.289 trace via `tools/mame/test.lua` matches the
/// emulator cycle-for-cycle, so ±10 cycles leaves the rounding margin.
const SYNTH_ROW_PERIOD_TOLERANCE: f64 = 10.0;
/// Estimator: exact steady-state `oliv3_MainLoop` iteration gap (not averaged)
/// on the channel-2 out-of-range silence path: 200 cycles in range + the
/// 4-cycle extended `JMP oliv3_ch2Silence`. Window: all 590 internal gaps of
/// every row in rows 0..=63. Provenance: MAME 0.289 trace via
/// `tools/mame/test.lua`, rows 0..63 cycle-for-cycle (docs/DECISIONS.md
/// decision 22).
const CH2_OUT_OF_RANGE_GAP: u64 = 204;
/// Estimator: number of rows in rows 0..=63 whose modal internal DAC-write gap
/// (590 gaps between the 591 writes of the row) equals
/// [`CH2_OUT_OF_RANGE_GAP`]. Window: rows 0..=63.
/// Provenance: MAME 0.289 trace of the fx fixture via `tools/mame/test.lua`,
/// rows 0..63 cycle-for-cycle (docs/DECISIONS.md decision 22).
const FX_204_CYCLE_ROWS: usize = 60;
/// Estimator: number of rows in rows 0..=63 whose modal internal DAC-write gap
/// (590 gaps between the 591 writes of the row) equals
/// [`CH2_OUT_OF_RANGE_GAP`]. Window: rows 0..=63.
/// Provenance: MAME 0.289 trace of the synthetic fixture via
/// `tools/mame/test.lua`, rows 0..63 cycle-for-cycle (docs/DECISIONS.md
/// decision 22).
const SYNTH_204_CYCLE_ROWS: usize = 32;

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn fixture(name: &str) -> Vec<u8> {
    fs::read(fixtures_dir().join(name)).expect("read fixture image")
}

fn payload(image: &[u8]) -> &[u8] {
    &image[SONG_IMAGE_OFFSET..]
}

fn load_player(image: &[u8]) -> Player {
    Player::from_image(image).expect("load player image")
}

/// Full DAC-write row period mean over rows `0..rows`, using writes
/// `row * spr` and `(row + 1) * spr`. For the pins this is the rows 0..=63
/// window with `spr = 591` (estimator/provenance on the constants above).
fn row_period_mean(capture: &Capture, spr: usize, rows: usize) -> f64 {
    let need = rows * spr + 1;
    assert!(
        capture.dac.len() >= need,
        "capture too short: {} DAC writes, need {need}",
        capture.dac.len()
    );
    let mut total = 0u64;
    for row in 0..rows {
        let start = capture.dac[row * spr].cycle;
        let next = capture.dac[(row + 1) * spr].cycle;
        assert!(next > start, "row {row} period did not advance");
        total += next - start;
    }
    total as f64 / rows as f64
}

/// Count rows in `0..rows` whose modal internal DAC-write gap is the 204-cycle
/// channel-2 out-of-range class. Estimator/window/provenance are on
/// [`FX_204_CYCLE_ROWS`] / [`SYNTH_204_CYCLE_ROWS`] and
/// [`CH2_OUT_OF_RANGE_GAP`].
fn rows_in_204_cycle_class(capture: &Capture, spr: usize, rows: usize) -> usize {
    let need = rows * spr;
    assert!(
        capture.dac.len() >= need,
        "capture too short: {} DAC writes, need {need}",
        capture.dac.len()
    );
    let mut count = 0;
    for row in 0..rows {
        let start = row * spr;
        let end = (row + 1) * spr;
        let mut gaps: BTreeMap<u64, usize> = BTreeMap::new();
        for i in start..end - 1 {
            let gap = capture.dac[i + 1].cycle - capture.dac[i].cycle;
            *gaps.entry(gap).or_insert(0) += 1;
        }
        let mode = gaps.into_iter().max_by_key(|&(_, n)| n).map(|(gap, _)| gap);
        if mode == Some(CH2_OUT_OF_RANGE_GAP) {
            count += 1;
        }
    }
    count
}

fn assert_fine_table_and_guard(capture: &Capture, assets: &Th3V06Assets) {
    let bank = capture.cpu.bank().expect("banked RAM enabled");
    let page = bank.physical_page(FINE_PAGE);
    assert_eq!(page.len(), BANK_PAGE_STRIDE);
    let expected = fx::build_fine_table(&assets.freq);
    assert_eq!(expected.len() * 2, FINE_TABLE_BYTES);
    for (i, &want) in expected.iter().enumerate() {
        let off = i * 2;
        let got = u16::from_be_bytes([page[off], page[off + 1]]);
        assert_eq!(got, want, "fine table entry {i} drifted");
    }
    assert!(
        page[FINE_TABLE_BYTES..].iter().all(|&b| b == 0),
        "bank page {FINE_PAGE} guard band after the fine table must stay zero"
    );
}

fn engine_dac(song: Song, ticks: usize) -> Vec<u8> {
    let mut engine = Engine::new(Arc::new(song), 5_000, true);
    engine.set_v06_hardware_timing(false);
    (0..ticks).map(|_| engine.next_dac()).collect()
}

#[test]
fn fx_capture_has_the_frozen_row_period_and_player_invariants() {
    let image = fixture(FX_IMAGE);
    let player = load_player(&image);
    let raw = payload(&image);
    let imported = import_th3::import(raw).expect("import fx fixture");
    assert_eq!(
        imported.song.v06_raw.as_deref(),
        Some(raw),
        "the importer must retain the raw payload on Song::v06_raw"
    );
    let assets = imported.song.th3_v06.as_ref().expect("imported v06 assets");
    let spr = assets.tempo.first().expect("tempo event").1 as usize;
    assert!(spr > 0, "tempo event must define samples per row");

    let capture = player.capture(raw, CAPTURE_CYCLES).expect("capture fx");
    assert_eq!(
        capture.dac.first().map(|w| w.cycle),
        Some(0),
        "timestamps are relative to the first playback write"
    );
    assert_eq!(
        capture.dac[0].value, 35,
        "first playback write must be row 0 (boot $3F is consumed by boot)"
    );
    assert!(
        capture.dac.iter().all(|w| w.value <= 0x3F),
        "all DAC writes must stay in the 6-bit range"
    );
    assert!(
        capture.dac.windows(2).all(|w| w[1].cycle >= w[0].cycle),
        "DAC timestamps must be monotonic"
    );

    let mean = row_period_mean(&capture, spr, PIN_ROWS);
    assert!(
        (mean - FX_ROW_PERIOD_MEAN).abs() <= FX_ROW_PERIOD_TOLERANCE,
        "fx rows 0..=63 full DAC-write period mean {mean} drifted from {FX_ROW_PERIOD_MEAN} ±{FX_ROW_PERIOD_TOLERANCE}"
    );
    assert_fine_table_and_guard(&capture, assets);

    // Known Engine gap, documented rather than changed here: the Engine starts
    // channel 2 as a live PCM channel, so a row-0 "keep note" reads sample 0's
    // byte 11 instead of staying silent; the real player outputs silence. The
    // difference is a constant +11 over the first four rows.
    let ticks = 4 * spr;
    let eng = engine_dac(imported.song.clone(), ticks);
    for i in 0..ticks {
        let diff = eng[i] as i32 - capture.dac[i].value as i32;
        assert_eq!(
            diff, 11,
            "fx Engine cross-check offset changed at tick {i} (row {})",
            i / spr
        );
    }
}
#[test]
fn synth_capture_matches_the_frozen_row_period_and_engine_exactly() {
    let image = fixture(SYNTH_IMAGE);
    let player = load_player(&image);
    let raw = payload(&image);
    let imported = import_th3::import(raw).expect("import synth fixture");
    assert_eq!(
        imported.song.v06_raw.as_deref(),
        Some(raw),
        "the importer must retain the raw payload on Song::v06_raw"
    );
    let assets = imported.song.th3_v06.as_ref().expect("imported v06 assets");
    let spr = assets.tempo.first().expect("tempo event").1 as usize;
    assert!(spr > 0, "tempo event must define samples per row");

    let capture = player.capture(raw, CAPTURE_CYCLES).expect("capture synth");
    assert_eq!(
        capture.dac.first().map(|w| w.cycle),
        Some(0),
        "timestamps are relative to the first playback write"
    );
    assert_eq!(
        capture.dac[0].value, 7,
        "first playback write must be row 0 (boot $3F is consumed by boot)"
    );
    assert!(capture.dac.iter().all(|w| w.value <= 0x3F));

    let mean = row_period_mean(&capture, spr, PIN_ROWS);
    assert!(
        (mean - SYNTH_ROW_PERIOD_MEAN).abs() <= SYNTH_ROW_PERIOD_TOLERANCE,
        "synth rows 0..=63 full DAC-write period mean {mean} drifted from {SYNTH_ROW_PERIOD_MEAN} ±{SYNTH_ROW_PERIOD_TOLERANCE}"
    );
    assert_fine_table_and_guard(&capture, assets);

    let ticks = 4 * spr;
    let eng = engine_dac(imported.song.clone(), ticks);
    for i in 0..ticks {
        assert_eq!(
            eng[i], capture.dac[i].value,
            "synth Engine cross-check mismatch at tick {i} (row {})",
            i / spr
        );
    }
}

#[test]
fn committed_fixtures_contain_the_204_cycle_mainloop_gap_class() {
    for (name, expected_rows) in [
        (FX_IMAGE, FX_204_CYCLE_ROWS),
        (SYNTH_IMAGE, SYNTH_204_CYCLE_ROWS),
    ] {
        let image = fixture(name);
        let player = load_player(&image);
        let raw = payload(&image);
        let imported = import_th3::import(raw).expect("import fixture");
        let spr = imported
            .song
            .th3_v06
            .as_ref()
            .expect("imported v06 assets")
            .tempo
            .first()
            .expect("tempo event")
            .1 as usize;
        let capture = player.capture(raw, CAPTURE_CYCLES).expect("capture fixture");
        let rows = rows_in_204_cycle_class(&capture, spr, PIN_ROWS);
        assert_eq!(
            rows, expected_rows,
            "{name}: expected {expected_rows}/{PIN_ROWS} rows in the {CH2_OUT_OF_RANGE_GAP}-cycle class, got {rows}/{PIN_ROWS}"
        );
    }
}

#[test]
fn rendering_is_byte_identical_and_song_payload_path_matches_raw() {
    let image = fixture(FX_IMAGE);
    let player = load_player(&image);
    let raw = payload(&image);

    let frames = 44_100;
    let first = player.render_raw(raw, 44_100, frames).expect("render 1");
    let second = player.render_raw(raw, 44_100, frames).expect("render 2");
    assert_eq!(first, second, "rendered f32 frames must be identical");
    let wav_a = wav::to_wav_mono16(&first, 44_100);
    let wav_b = wav::to_wav_mono16(&second, 44_100);
    assert_eq!(wav_a, wav_b, "rendered WAV bytes must be identical");
    assert_eq!(wav_a.len(), 44 + frames * 2);
    assert_eq!(
        first[0],
        dac_to_sample(35),
        "frame 0 must map the first playback write through dac_to_sample"
    );
    assert!(first.iter().any(|&s| s > -1.0));

    let imported = import_th3::import(raw).expect("import fx fixture");
    let via_song = player
        .render_song(&imported.song, 44_100, 4_096)
        .expect("render via Song");
    let via_raw = player
        .render_raw(raw, 44_100, 4_096)
        .expect("render via raw bytes");
    assert_eq!(via_song, via_raw, "Song::v06_raw path must match raw bytes");

    let capture = player.capture(raw, 500).expect("short capture");
    let held = resample_dac(&capture.dac, 44_100, 4_096).expect("resample");
    assert_eq!(resample_dac(&capture.dac, 0, 4), Err(PlayerError::InvalidSampleRate(0)));
    assert_eq!(held.len(), 4_096);
}

#[test]
fn invalid_inputs_are_rejected_with_clear_errors() {
    let image = fixture(FX_IMAGE);
    let short = &image[..SONG_IMAGE_OFFSET - 1];
    assert!(matches!(
        Player::from_image(short),
        Err(PlayerError::ImageTooShort { got }) if got == SONG_IMAGE_OFFSET - 1
    ));

    let player = load_player(&image);
    let raw = payload(&image);
    let rate = 48_000;

    assert_eq!(player.render_raw(&[], rate, 8), Err(PlayerError::SongEmpty));

    let mut wrong_magic = raw.to_vec();
    wrong_magic[0] = b'X';
    assert_eq!(
        player.render_raw(&wrong_magic, rate, 8),
        Err(PlayerError::NotTh3)
    );

    let mut wrong_variant = raw.to_vec();
    wrong_variant[3] = 0x04;
    assert_eq!(
        player.render_raw(&wrong_variant, rate, 8),
        Err(PlayerError::UnsupportedVariant(0x04))
    );

    let mut too_large = raw.to_vec();
    too_large.resize(MAX_SONG_BYTES + 1, 0);
    assert_eq!(
        player.render_raw(&too_large, rate, 8),
        Err(PlayerError::SongTooLarge {
            got: MAX_SONG_BYTES + 1,
            max: MAX_SONG_BYTES
        })
    );

    assert_eq!(
        player.render_raw(raw, 0, 8),
        Err(PlayerError::InvalidSampleRate(0))
    );
    assert_eq!(
        player.render_raw(raw, rate, 0).expect("zero frames"),
        Vec::<f32>::new()
    );

    let wrong_target = Song::new(Target::Th3V04);
    assert_eq!(
        player.render_song(&wrong_target, rate, 8),
        Err(PlayerError::UnsupportedTarget(Target::Th3V04))
    );

    let missing_assets = Song::new(Target::Th3V06);
    assert_eq!(
        player.render_song(&missing_assets, rate, 8),
        Err(PlayerError::MissingRawSong)
    );

    let mut imported = import_th3::import(raw).expect("import fx fixture");
    assert!(imported.song.v06_raw.is_some());
    imported.song.v06_raw = None;
    assert_eq!(
        player.render_song(&imported.song, rate, 8),
        Err(PlayerError::MissingRawSong)
    );
}