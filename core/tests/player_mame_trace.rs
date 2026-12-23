//! Cross-validation of the spec-driven 6809 renderer against MAME 0.289.
//!
//! The committed golden traces `core/tests/fixtures/v03_mame_dac.txt` and
//! `core/tests/fixtures/v04_mame_dac.txt` were extracted from fresh MAME 0.289
//! `pro128` runs (`tools/mame/probe_players.lua`, 2026-12-23 UTC) of the two
//! committed player fixtures. Each trace starts at the first playback DAC
//! write (the preceding `$3F` boot write is excluded), records the cycle
//! relative to that write, and has one line per DAC event.
//!
//! The tests boot the same songs through `Player::from_spec(&PLAYER_V03)` and
//! `Player::from_spec(&PLAYER_V04)` and require every golden value and cycle to
//! match exactly. That is stronger than the fx06 pin's `±2`-cycle period
//! tolerance: the delta histograms below reproduce MAME event-for-event with
//! zero offset or drift.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use olitracker_core::mc6809_player::{DacWrite, Player};
use olitracker_core::player_catalog::{Mc6809PlayerSpec, PLAYER_V03, PLAYER_V04};

const V03_FIXTURE: &str = "spike_6809_main.bin";
const V04_FIXTURE: &str = "spike_6809_main_pcm_loop.bin";
const V03_GOLDEN: &str = "v03_mame_dac.txt";
const V04_GOLDEN: &str = "v04_mame_dac.txt";

const CAPTURE_CYCLES: u64 = 1_000_000;
const BOOT_CYCLES: u64 = 38;
const V03_FIRST_WRITE_CYCLES: u64 = 1_819;
const V04_FIRST_WRITE_CYCLES: u64 = 2_152;

/// Expected playback event counts: MAME trace lines after the consumed `$3F`
/// boot write (`5099 - 1` for v03, `3998 - 1` for v04).
const V03_EVENTS: usize = 5_098;
const V04_EVENTS: usize = 3_997;
const V03_DISTINCT_VALUES: usize = 62;
const V04_DISTINCT_VALUES: usize = 47;

/// Full MAME delta histograms for the playback window.
const V03_CADENCE: &[(u64, usize)] = &[(160, 5_091), (276, 4), (415, 1), (418, 1)];
const V04_CADENCE: &[(u64, usize)] =
    &[(200, 75), (204, 3_915), (338, 4), (480, 1), (560, 1)];

/// Indices of the gaps that occur after every 775th / 622nd output write
/// (row boundaries); all other gaps are the base tick (160 / 200 or 204).
const V03_BOUNDARY_GAPS: &[(usize, u64)] = &[
    (774, 415),
    (1_549, 276),
    (2_324, 276),
    (3_099, 418),
    (3_874, 276),
    (4_649, 276),
];
const V04_BOUNDARY_GAPS: &[(usize, u64)] = &[
    (621, 560),
    (1_243, 338),
    (1_865, 338),
    (2_487, 480),
    (3_109, 338),
    (3_731, 338),
];

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn fixture(name: &str) -> Vec<u8> {
    fs::read(fixtures_dir().join(name)).expect("read fixture image")
}

fn golden_trace(name: &str) -> Vec<(u64, u8)> {
    let path = fixtures_dir().join(name);
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
    let mut events = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line_no = index + 1;
        let mut parts = line.split_whitespace();
        let cycle: u64 = parts
            .next()
            .unwrap_or_else(|| panic!("{name}:{line_no}: missing cycle"))
            .parse()
            .unwrap_or_else(|_| panic!("{name}:{line_no}: bad cycle"));
        let value: u8 = u8::from_str_radix(
            parts
                .next()
                .unwrap_or_else(|| panic!("{name}:{line_no}: missing value")),
            16,
        )
        .unwrap_or_else(|_| panic!("{name}:{line_no}: bad value"));
        assert!(
            parts.next().is_none(),
            "{name}:{line_no}: unexpected extra columns"
        );
        events.push((cycle, value));
    }
    assert!(!events.is_empty(), "{name}: empty golden trace");
    assert_eq!(events[0].0, 0, "{name}: trace must start at cycle 0");
    events
}

fn deltas(events: &[(u64, u8)]) -> Vec<u64> {
    events
        .windows(2)
        .map(|pair| pair[1].0 - pair[0].0)
        .collect()
}

fn cadence(deltas: &[u64]) -> Vec<(u64, usize)> {
    let mut counts: BTreeMap<u64, usize> = BTreeMap::new();
    for &delta in deltas {
        *counts.entry(delta).or_insert(0) += 1;
    }
    counts.into_iter().collect()
}

fn boundary_gaps(deltas: &[u64], base_gaps: &[u64]) -> Vec<(usize, u64)> {
    deltas
        .iter()
        .enumerate()
        .filter(|(_, delta)| !base_gaps.contains(delta))
        .map(|(index, &delta)| (index, delta))
        .collect()
}

fn assert_matches_mame(
    spec: &'static Mc6809PlayerSpec,
    fixture_name: &str,
    golden_name: &str,
    expected_events: usize,
    expected_distinct: usize,
    expected_cycles: u64,
    expected_cadence: &[(u64, usize)],
    base_gaps: &[u64],
    expected_boundary_gaps: &[(usize, u64)],
) {
    let image = fixture(fixture_name);
    let raw = &image[spec.song_image_offset..];
    let player = Player::from_spec(spec).expect("load player from catalog spec");
    let capture = player
        .capture(raw, CAPTURE_CYCLES)
        .unwrap_or_else(|err| panic!("{}: capture failed: {err}", spec.name));
    let golden = golden_trace(golden_name);

    assert_eq!(
        golden.len(),
        expected_events,
        "{}: MAME golden event count",
        spec.name
    );
    assert_eq!(
        capture.boot_cycles, BOOT_CYCLES,
        "{}: reset-to-boot-write cycles",
        spec.name
    );
    assert!(
        capture.boot_cycles <= spec.boot_cycle_limit,
        "{}: boot {} cycles exceeds guard {}",
        spec.name,
        capture.boot_cycles,
        spec.boot_cycle_limit
    );
    assert_eq!(
        capture.first_write_cycles, expected_cycles,
        "{}: first playback write after boot must match MAME's boot-to-first-write gap",
        spec.name
    );
    assert!(
        capture.first_write_cycles <= spec.first_write_cycle_limit,
        "{}: first playback write {} cycles exceeds guard {}",
        spec.name,
        capture.first_write_cycles,
        spec.first_write_cycle_limit
    );
    assert!(
        capture.dac.len() >= golden.len(),
        "{}: renderer capture has {} events, golden needs {}",
        spec.name,
        capture.dac.len(),
        golden.len()
    );

    let mut distinct: BTreeSet<u8> = BTreeSet::new();
    for (index, (&(want_cycle, want_value), got)) in
        golden.iter().zip(capture.dac.iter()).enumerate()
    {
        distinct.insert(got.value);
        assert_eq!(
            (got.cycle, got.value),
            (want_cycle, want_value),
            "{}: first differing event at index {index} (MAME cycle/value vs renderer cycle/value)",
            spec.name
        );
    }
    assert_eq!(
        distinct.len(),
        expected_distinct,
        "{}: distinct DAC values over the MAME playback window",
        spec.name
    );

    let got_events: Vec<(u64, u8)> = capture.dac[..golden.len()]
        .iter()
        .map(|w: &DacWrite| (w.cycle, w.value))
        .collect();
    let golden_deltas = deltas(&golden);
    let renderer_deltas = deltas(&got_events);
    assert_eq!(
        renderer_deltas, golden_deltas,
        "{}: renderer cycle deltas must match MAME event-for-event",
        spec.name
    );
    assert_eq!(
        cadence(&renderer_deltas),
        expected_cadence,
        "{}: cadence histogram",
        spec.name
    );
    assert_eq!(
        boundary_gaps(&renderer_deltas, base_gaps),
        expected_boundary_gaps,
        "{}: row-boundary gaps",
        spec.name
    );
}

#[test]
fn v03_renderer_matches_mame_golden_dac_trace() {
    assert_matches_mame(
        &PLAYER_V03,
        V03_FIXTURE,
        V03_GOLDEN,
        V03_EVENTS,
        V03_DISTINCT_VALUES,
        V03_FIRST_WRITE_CYCLES,
        V03_CADENCE,
        &[160],
        V03_BOUNDARY_GAPS,
    );
}

#[test]
fn v04_renderer_matches_mame_golden_dac_trace() {
    assert_matches_mame(
        &PLAYER_V04,
        V04_FIXTURE,
        V04_GOLDEN,
        V04_EVENTS,
        V04_DISTINCT_VALUES,
        V04_FIRST_WRITE_CYCLES,
        V04_CADENCE,
        &[200, 204],
        V04_BOUNDARY_GAPS,
    );
}
