//! Cycle-accurate validation of the DAC engine against the 6809 players.
//!
//! The tick clock of each player is measured directly from the asm6809
//! listings with `tools/cycle6809.py --loop <label>` (see docs/PLAYER_TIMING.md).
//! These cycle counts are hard-coded here as the *independent* reference; the
//! tests then
//!   1. pin the engine's `Timing` constants to those measurements,
//!   2. render a single square-wave note and recover its pitch from the DAC
//!      output, comparing it to the pitch derived from the asm cycle count,
//!   3. confirm the FROZEN `samples_per_row` formula (the TH3 exporter input)
//!      is unchanged, guaranteeing byte-identical exports.

use std::sync::Arc;

use olitracker_core::engine::{Engine, Timing};
use olitracker_core::freq;
use olitracker_core::song::*;

// Measured CPU cycles between two DAC writes (one MainLoop iteration).
const TICK_V03: f64 = 160.0; // main.asm          oliv3_MainLoop
const TICK_V04_PCM: f64 = 200.0; // main_pcm_loop.asm oliv3_MainLoop     (PCM ch2)
const TICK_V04_WAVE: f64 = 200.0; // main_pcm_loop.asm oliv3_MainLoopWave (wave ch2, NOP-padded)
const TICK_V05: f64 = 130.0; // main_simple.asm   oliv3_MainLoop

const HOST_RATE: u32 = 44_100;

/// Single-note song so the DAC output is a clean square wave (0 / 21) on one
/// channel, whose rising edges we can count to recover the pitch. Instrument 0
/// is the default full-scale square wavetable created by [`Song::new`].
fn single_note_song(target: Target, ch: usize, note: u8) -> Song {
    let mut song = Song::new(target);
    song.bpm = 120;
    song.pattern_length = 16;
    song.patterns = vec![
        vec![Pattern::new(16)],
        vec![Pattern::new(16)],
        vec![Pattern::new(16)],
    ];
    song.orders = vec![[0, 0, 0]];
    let r = &mut song.patterns[ch][0].rows[0];
    r.note = Some(note);
    r.instrument = Some(0);
    r.volume = Some(15);
    song
}

/// Rendering `seconds` of audio, returns the fundamental frequency (Hz) of the
/// square wave by counting low->high DAC transitions. The threshold is the
/// midpoint of the observed min/max, so it is independent of the volume table.
fn measure_hz(target: Target, ch: usize, note: u8, seconds: f64) -> f64 {
    let song = single_note_song(target, ch, note);
    let mut eng = Engine::new(Arc::new(song), HOST_RATE, true);
    let frames = (HOST_RATE as f64 * seconds) as usize;
    let out = eng.render(frames);

    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for &s in &out {
        lo = lo.min(s);
        hi = hi.max(s);
    }
    let thr = (lo + hi) / 2.0;

    let mut edges = 0u32;
    let mut prev_high = false;
    for &s in &out {
        let high = s > thr;
        if high && !prev_high {
            edges += 1;
        }
        prev_high = high;
    }
    edges as f64 / seconds
}

/// Frequency derived *independently* from the asm cycle count:
///   tick_rate         = 1e6 / tick_cycles
///   wave_period_ticks = 65536 / freq[note]
///   freq_hz           = tick_rate / wave_period_ticks
fn expected_hz(tick_cycles: f64, ref_value: u16, note: u8) -> f64 {
    let table = freq::generate_freq_table(freq::REF_NOTE, ref_value);
    let f = table[note as usize] as f64;
    (1_000_000.0 / tick_cycles) * f / 65_536.0
}

#[test]
fn timing_constants_match_measurements() {
    let v03 = Timing::for_target(Target::Th3V03);
    assert_eq!(v03.tick_cycles, TICK_V03);
    assert_eq!(v03.tick_cycles_wave, TICK_V03); // single loop
    assert_eq!(v03.row_overhead_cycles, 303.5); // NextRow mean, 54 paths (fade BMI splits)
    assert_eq!(v03.row_overhead_worst_cycles, 518.0);

    let v04 = Timing::for_target(Target::Th3V04);
    assert_eq!(v04.tick_cycles, TICK_V04_PCM);
    assert_eq!(v04.tick_cycles_wave, TICK_V04_WAVE);
    // Both MainLoops measure 200 cycles after the cycle-table fix: the wave loop
    // is NOP-padded +40 so its channel-2 block matches the PCM one (the asm's
    // "align to C_LOOP = 200"). Channel-2 mode still selects via `tick_cycles_for`.
    assert_eq!(v04.tick_cycles_for(true), TICK_V04_PCM);
    assert_eq!(v04.tick_cycles_for(false), TICK_V04_WAVE);
    assert_eq!(v04.row_overhead_cycles, 390.5); // NextRow mean, 108 paths (fade BMI splits)
    assert_eq!(v04.row_overhead_worst_cycles, 653.0);

    let v05 = Timing::for_target(Target::Th3V05);
    assert_eq!(v05.tick_cycles, TICK_V05);
    assert_eq!(v05.tick_cycles_wave, TICK_V05);
    assert_eq!(v05.row_overhead_cycles, 177.0); // NextRow mean, 16 paths
    assert_eq!(v05.row_overhead_worst_cycles, 275.0);
}

#[test]
fn note36_pitch_matches_asm_cycle_count() {
    // (target, note channel, tick cycles, freq-table REF)
    let cases = [
        (Target::Th3V03, 0usize, TICK_V03, freq::REF_V03),
        (Target::Th3V05, 0usize, TICK_V05, freq::REF_V05),
        // 0x04 with a *wavetable* on channel 2: both 0x04 MainLoops measure
        // 200 cycles (MainLoopWave is NOP-padded to match MainLoop).
        (Target::Th3V04, 2usize, TICK_V04_WAVE, freq::REF_V04),
    ];
    for (target, ch, tick, refv) in cases {
        let measured = measure_hz(target, ch, 36, 2.0);
        let model = expected_hz(tick, refv, 36);
        assert!(
            (measured - model).abs() < 1.0,
            "{:?}: measured {:.2} Hz vs asm-derived {:.2} Hz (tick {} cyc)",
            target,
            measured,
            model,
            tick
        );
        // After the cycle-table fix both 0x04 MainLoops measure 200 cycles (the
        // wave loop is NOP-padded), so there is no longer a PCM (was 201) vs wave
        // (was 205) clock divergence to guard against: channel-2 render matches
        // TICK_V04_WAVE = TICK_V04_PCM = 200.
    }
}

#[test]
fn frozen_tempo_formula_unchanged() {
    // These samples-per-row values feed the TH3 exporter (th3.rs). They must not
    // change, otherwise exported bytes would drift. Values from the frozen
    // formula at 120 BPM.
    assert_eq!(Timing::for_target(Target::Th3V03).c_loop, 127.0);
    assert_eq!(Timing::for_target(Target::Th3V04).c_loop, 200.0);
    assert_eq!(Timing::for_target(Target::Th3V05).c_loop, 105.0);

    assert_eq!(Timing::for_target(Target::Th3V03).samples_per_row(120), 775);
    assert_eq!(Timing::for_target(Target::Th3V04).samples_per_row(120), 622);
    assert_eq!(Timing::for_target(Target::Th3V05).samples_per_row(120), 938);
}

#[test]
fn effective_player_bpm_from_bin_spr() {
    // Player's effective BPM = 15e6 / (spr * tick + NextRow overhead), using the
    // exact samples-per-row stored in the bin. At a requested 120 BPM the FROZEN
    // formula yields:
    //   0x03: spr 775, tick 160, over 303.5 -> 120.67 BPM
    //   0x04: spr 622, tick 200, over 390.5 -> 120.20 BPM
    //   0x05: spr 938, tick 130, over 177 -> 122.83 BPM
    let cases = [
        (Target::Th3V03, 120.6724),
        (Target::Th3V04, 120.2015),
        (Target::Th3V05, 122.8332),
    ];
    for (target, expected) in cases {
        let t = Timing::for_target(target);
        let got = t.effective_bpm_at(120);
        assert!(
            (got - expected).abs() < 1e-3,
            "{:?}: effective BPM {:.4} != {:.4}",
            target,
            got,
            expected
        );
    }
}

#[test]
fn bin_spr_matches_effective_bpm_formula() {
    // The diagnostic must read the *exact* integer stored in the bin. Export the
    // 0x03 song and read samples-per-row back from the tempo table.
    use olitracker_core::th3;
    let song = single_note_song(Target::Th3V03, 0, 36);
    let bin = th3::export(&song).expect("export 0x03");
    let spr = th3::tempo_samples_per_row(&bin, 0).expect("row-0 tempo event");
    let t = Timing::for_target(Target::Th3V03);
    assert_eq!(spr as u32, t.samples_per_row(120), "bin spr != frozen formula");
    assert!(
        (t.effective_bpm(spr as u32) - t.effective_bpm_at(120)).abs() < 1e-9,
        "effective BPM from bin spr disagrees with effective_bpm_at"
    );
}

#[test]
fn tempo_is_consistent_with_measured_tick() {
    // The frozen formula was tuned so that samples_per_row * real_tick ~= the
    // hardware row period (60e6 / (bpm*4) = 125000 cycles at 120 BPM). Verify
    // the tuning holds within 5% for every variant.
    let row_cycles = 60.0 * 1_000_000.0 / (120.0 * 4.0);
    for target in [Target::Th3V03, Target::Th3V04, Target::Th3V05] {
        let t = Timing::for_target(target);
        let tick = t.tick_cycles; // PCM clock for 0x04 (dominant path)
        let dur = t.samples_per_row(120) as f64 * tick;
        let err = (dur - row_cycles).abs() / row_cycles;
        assert!(
            err < 0.05,
            "{:?}: row duration {:.0} cyc vs {:.0} target ({:.1}% off)",
            target,
            dur,
            row_cycles,
            err * 100.0
        );
    }
}

#[test]
fn default_tuning_is_unity_and_never_touches_frozen_export() {
    for target in [Target::Th3V03, Target::Th3V04, Target::Th3V05] {
        let t = Timing::for_target(target);
        // Shipped profile tuning is 1.0 (no correction).
        assert_eq!(t.tick_tuning, 1.0);
        assert_eq!(t.overhead_tuning, 1.0);
        // With unity tuning the effective-BPM model equals the raw formula.
        let raw = 15_000_000.0
            / (t.samples_per_row(120) as f64 * t.tick_cycles + t.row_overhead_cycles);
        assert!((t.effective_bpm_at(120) - raw).abs() < 1e-9);
    }

    // Non-unity tuning moves the diagnostic model but must NOT change the FROZEN
    // samples_per_row (export bytes stay identical).
    let baseline = Timing::for_target(Target::Th3V03);
    let before = baseline.samples_per_row(120);
    let mut tuned = Timing::for_target(Target::Th3V03);
    tuned.tick_tuning = 1.1;
    tuned.overhead_tuning = 0.9;
    assert_eq!(tuned.samples_per_row(120), before, "tuning leaked into frozen export");
    assert!(
        (tuned.effective_bpm(before) - baseline.effective_bpm(before)).abs() > 0.0,
        "tuning must affect the effective-BPM diagnostic"
    );
}

#[test]
fn exact_tempo_mode_matches_ideal_better_than_frozen() {
    // Exact mode picks the integer spr whose real row time (incl. NextRow
    // overhead) is closest to the ideal; Legacy stays the frozen value.
    let ideal = 60_000_000.0 / (120.0 * 4.0);
    for target in [Target::Th3V03, Target::Th3V04, Target::Th3V05] {
        let t = Timing::for_target(target);
        let fc = t.samples_per_row_mode(120, TempoMode::Legacy);
        let ex = t.samples_per_row_mode(120, TempoMode::Exact);

        // Legacy == the frozen default entry point (unchanged).
        assert_eq!(fc, t.samples_per_row(120));

        let fc_rc = fc as f64 * t.tick_cycles + t.row_overhead_cycles;
        let ex_rc = ex as f64 * t.tick_cycles + t.row_overhead_cycles;
        let fc_err = (fc_rc - ideal).abs();
        let ex_err = (ex_rc - ideal).abs();

        // Exact is never worse and within half a tick (integer-spr rounding).
        assert!(
            ex_err <= fc_err,
            "{:?}: exact err {:.0} worse than frozen {:.0}",
            target,
            ex_err,
            fc_err
        );
        assert!(
            ex_err <= t.tick_cycles / 2.0 + 1e-9,
            "{:?}: exact err {:.1} exceeds half a tick ({:.1})",
            target,
            ex_err,
            t.tick_cycles / 2.0
        );
        // The effective BPM from Exact is at least as close to 120 as frozen.
        assert!(
            (t.effective_bpm(ex) - 120.0).abs() <= (t.effective_bpm(fc) - 120.0).abs(),
            "{:?}: exact effective BPM not closer to 120",
            target
        );
    }
}
