//! Tests for the ideal row clock (`core::metronome`).
//!
//! Requirement: the clock models the *musical* tempo on the 1 MHz CPU-cycle
//! timebase, independent of the frozen `samples_per_row` and of the host sample
//! rate. Rendering 60 s at BPM 60/100/120/150/240 on hosts 44100/48000/96000,
//! every row boundary must sit within 0.1 ms of its exact ideal time.

use olitracker_core::engine::Timing;
use olitracker_core::metronome::{self, Metronome};
use olitracker_core::song::Target;

const BPMS: [u32; 5] = [60, 100, 120, 150, 240];
const HOSTS: [u32; 3] = [44_100, 48_000, 96_000];
const SECONDS: f64 = 60.0;
/// 0.1 ms tolerance, as required.
const TOL_S: f64 = 1e-4;

/// Steps a fresh metronome for `seconds` of host-rate samples, collecting the
/// row boundaries it emits.
fn render_boundaries(bpm: u32, host: u32, seconds: f64) -> Vec<metronome::RowBoundary> {
    let mut m = Metronome::new(bpm as f64, host);
    let frames = (host as f64 * seconds) as usize;
    let mut out = Vec::new();
    for _ in 0..frames {
        if let Some(b) = m.step() {
            out.push(b);
        }
    }
    out
}

#[test]
fn boundaries_land_on_ideal_row_cycles_on_every_host_and_bpm() {
    for &bpm in &BPMS {
        let ideal_cycles = metronome::ideal_row_cycles(bpm as f64);
        let ideal_seconds = metronome::ideal_row_seconds(bpm as f64);
        for &host in &HOSTS {
            let bounds = render_boundaries(bpm, host, SECONDS);
            // One boundary per row: ~4*bpm rows per minute, plus the t=0 one.
            let expected_rows = (SECONDS / ideal_seconds) as u64;
            assert!(
                bounds.len() as u64 >= expected_rows,
                "bpm {bpm} host {host}: got {} boundaries, expected >= {}",
                bounds.len(),
                expected_rows
            );
            for b in &bounds {
                // Exact cycle position is k * ideal, by construction.
                let exact_cycle = b.row as f64 * ideal_cycles;
                assert!(
                    (b.cycle - exact_cycle).abs() <= 1e-6,
                    "bpm {bpm} host {host} row {}: cycle {} != {}",
                    b.row,
                    b.cycle,
                    exact_cycle
                );
                // The sample where the boundary is observed must match the exact
                // ideal time to within 0.1 ms (well below one sample period).
                let observed_s = b.sample_index as f64 / host as f64;
                let err = (observed_s - b.seconds).abs();
                assert!(
                    err < TOL_S,
                    "bpm {bpm} host {host} row {}: observed {:.6}s vs ideal {:.6}s (err {:.3} ms)",
                    b.row,
                    observed_s,
                    b.seconds,
                    err * 1e3
                );
            }
        }
    }
}

#[test]
fn boundaries_are_monotonic_and_contiguous() {
    for &bpm in &BPMS {
        for &host in &HOSTS {
            let bounds = render_boundaries(bpm, host, 10.0);
            for (i, b) in bounds.iter().enumerate() {
                assert_eq!(b.row, i as u64, "row index gap at bpm {bpm} host {host}");
            }
            for w in bounds.windows(2) {
                assert!(w[1].sample_index >= w[0].sample_index);
            }
        }
    }
}

#[test]
fn host_rate_independence_of_exact_cycle_positions() {
    // The exact cycle position of row k is k * ideal_row_cycles regardless of
    // host rate; only the observing sample index differs.
    let bpm = 120u32;
    let ideal = metronome::ideal_row_cycles(bpm as f64);
    for &host in &HOSTS {
        let bounds = render_boundaries(bpm, host, 5.0);
        for b in &bounds {
            assert!(
                (b.cycle - b.row as f64 * ideal).abs() <= 1e-6,
                "bpm {bpm} host {host} row {}: cycle {} != k*ideal {}",
                b.row,
                b.cycle,
                b.row as f64 * ideal
            );
        }
    }
}

#[test]
fn metronome_is_independent_of_frozen_samples_per_row() {
    // The ideal clock must NOT coincide with the frozen player tempo: they differ
    // measurably at 120 BPM for every variant, which is exactly why this clock
    // exists (the DAC engine keeps using `samples_per_row`).
    let ideal = metronome::ideal_row_cycles(120.0);
    for target in [Target::Th3V03, Target::Th3V04, Target::Th3V05] {
        let t = Timing::for_target(target);
        let frozen_row_cycles = t.samples_per_row(120) as f64 * t.tick_cycles;
        assert!(
            (frozen_row_cycles - ideal).abs() > 1.0,
            "{:?}: frozen row {:.0} cyc unexpectedly equals ideal {:.0}",
            target,
            frozen_row_cycles,
            ideal
        );
    }
}
