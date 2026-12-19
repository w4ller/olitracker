//! Tempo changes (`0xF0`, set BPM) in preview playback.
//!
//! The three release players carry the same tempo machinery: `main.asm` (0x03),
//! `main_pcm_loop.asm` (0x04) and `main_simple.asm` (0x05) all call
//! `oliv3_CheckTempo` from the top of `oliv3_NextRow`; it compares the absolute
//! played-row counter `oliv3_currentRow` with `oliv3_nextTempoRow` and loads the
//! event's `samplesPerRow` for the row about to be loaded. `oliv3_ResetTempo`
//! resets the counter and re-arms event 0 on song wrap. These tests pin that the
//! preview [`Engine`] plays the same thing: a `0xF0` in column 0 of channel 0
//! (parameter 1..=255) changes the row length from its own row on, persists
//! across orders and resets on wrap to order 0.
//!
//! The engine precomputes the whole tempo map once in `Engine::with_start` with
//! one walk in play order over the break-truncated order lengths (decision 19),
//! as `absoluteRow -> samples_per_row` events plus the reset-on-wrap sentinel
//! (decision 20). Only column 0 of channel 0 counts; `0x00`, extra columns,
//! channels 1/2 and a `0xF0` on or after a `0x0D` break row are inert. 0x06 keeps
//! its own imported tempo table: the last test only pins that path (no new
//! logic).

use std::sync::Arc;

use olitracker_core::engine::{Engine, Timing};
use olitracker_core::fx::Record;
use olitracker_core::song::*;
use olitracker_core::th3;

/// 10 CPU cycles per host frame: on 0x03 (160-cycle tick) a DAC tick is exactly
/// 16 host frames, so row durations can be pinned to the exact frame.
const HOST_RATE: u32 = 100_000;
const SONG_BPM: u32 = 120;
const FAST_BPM: u32 = 150;

/// `orders.len()` orders of `rows`-row patterns, one pattern per channel for
/// every pattern index the orders reference. Row 0 of every channel/pattern
/// carries a note so the output is audible.
fn song(rows: usize, orders: &[[u8; 3]]) -> Song {
    let mut song = Song::new(Target::Th3V03);
    song.bpm = SONG_BPM as u16;
    song.pattern_length = rows;
    let patterns = orders
        .iter()
        .flat_map(|o| o.iter().copied())
        .max()
        .map(|m| m as usize + 1)
        .unwrap_or(1);
    song.patterns = (0..3)
        .map(|_| (0..patterns).map(|_| Pattern::new(rows)).collect())
        .collect();
    song.orders = orders.to_vec();
    for ch in 0..3 {
        for pat in 0..patterns {
            let cell = &mut song.patterns[ch][pat].rows[0];
            cell.note = Some(36 + ch as u8);
            cell.instrument = Some(0);
            cell.volume = Some(15);
        }
    }
    song
}

/// Put a `0xF0` BPM effect in effect column `col` of `(ch, pat, row)`.
fn put_bpm(song: &mut Song, ch: usize, pat: usize, row: usize, col: usize, param: u8) {
    song.patterns[ch][pat].rows[row]
        .set_effect(col, Some(Effect { kind: EFFECT_BPM, param }));
}

/// Put a `0x0D` break in column 0 of `(ch, pat, row)`.
fn put_break(song: &mut Song, ch: usize, pat: usize, row: usize) {
    song.patterns[ch][pat].rows[row]
        .set_effect(0, Some(Effect { kind: EFFECT_BREAK, param: 0 }));
}

/// `samples_per_row` the frozen formula gives `bpm` on 0x03 in `Legacy` mode.
fn spr(bpm: u32) -> usize {
    Timing::for_target(Target::Th3V03).samples_per_row_mode(bpm, TempoMode::Legacy) as usize
}

/// Host frames per DAC tick of the 0x03 player's single MainLoop at [`HOST_RATE`].
fn frames_per_tick() -> usize {
    let cycles = Timing::for_target(Target::Th3V03).tick_cycles_for(false);
    let per_frame = 1_000_000.0 / HOST_RATE as f64;
    let frames = cycles / per_frame;
    assert_eq!(frames.fract(), 0.0, "the test host rate must hit every tick exactly");
    frames as usize
}

/// Host frame on which the row whose first DAC tick is tick number
/// `ticks_before + 1` starts playing. Ticks are 1-based and the song's first
/// tick lands on frame `fpt - 1`.
fn row_start_frame(fpt: usize, ticks_before: usize) -> usize {
    fpt * (ticks_before + 1) - 1
}

/// One playback run: every playhead transition with its host frame, the frame
/// on which `is_finished()` first became true, and the raw DAC frames.
struct Played {
    transitions: Vec<((usize, usize), usize)>,
    finished_at: Option<usize>,
    dac: Vec<u8>,
}

fn play(
    song: &Song,
    loop_playback: bool,
    loop_order: Option<usize>,
    mutes: [bool; 3],
    frames: usize,
) -> Played {
    let mut engine = Engine::new(Arc::new(song.clone()), HOST_RATE, loop_playback);
    if let Some(order) = loop_order {
        engine.set_loop_order(Some(order));
    }
    for (ch, muted) in mutes.iter().enumerate() {
        engine.set_muted(ch, *muted);
    }
    let mut transitions = Vec::new();
    let mut finished_at = None;
    let mut dac = Vec::with_capacity(frames);
    let mut prev = engine.position();
    for frame in 0..frames {
        dac.push(engine.next_dac());
        let pos = engine.position();
        if pos != prev {
            transitions.push((pos, frame));
            prev = pos;
        }
        if engine.is_finished() && finished_at.is_none() {
            finished_at = Some(frame);
        }
    }
    Played {
        transitions,
        finished_at,
        dac,
    }
}

/// Assert the first playhead transitions match `expected`, where each entry is
/// `((order, row), ticks_before)`: the row starts after `ticks_before` DAC ticks
/// of the song, so every row lasts exactly its own `samples_per_row` ticks on
/// the continuous tick grid.
fn assert_transitions(
    song: &Song,
    loop_playback: bool,
    loop_order: Option<usize>,
    expected: &[((usize, usize), usize)],
) {
    let fpt = frames_per_tick();
    let last_frame = expected.last().map(|&(_, t)| row_start_frame(fpt, t)).unwrap_or(0);
    let frames = last_frame + fpt * 8;
    let played = play(song, loop_playback, loop_order, [false; 3], frames);
    assert!(
        played.transitions.len() >= expected.len(),
        "expected at least {} transitions, got {:?}",
        expected.len(),
        played.transitions
    );
    for (i, (want, got)) in expected.iter().zip(played.transitions.iter()).enumerate() {
        let (pos, ticks_before) = *want;
        let (got_pos, got_frame) = *got;
        assert_eq!(got_pos, pos, "transition {i} playhead");
        assert_eq!(
            got_frame,
            row_start_frame(fpt, ticks_before),
            "transition {i} to {pos:?} (ticks before: {ticks_before})"
        );
    }
}

/// All rows of a single-order song last `s` ticks, including the wrap.
fn assert_uniform_tempo(song: &Song, s: usize) {
    assert_transitions(
        song,
        true,
        None,
        &[((0, 1), s), ((0, 2), 2 * s), ((0, 3), 3 * s), ((0, 0), 4 * s)],
    );
}

#[test]
fn bpm_change_mid_order_starts_at_its_own_row() {
    // 8-row order; 0xF0 150 on row 3. Rows 0..=2 keep the song tempo, and row 3
    // itself already lasts the new time (the player's CheckTempo runs for the
    // row about to be loaded).
    let mut song = song(8, &[[0, 0, 0]]);
    put_bpm(&mut song, 0, 0, 3, 0, FAST_BPM as u8);
    let s120 = spr(SONG_BPM);
    let s150 = spr(FAST_BPM);
    assert_ne!(s120, s150, "the test must distinguish the two tempos");

    // The engine uses the same integer spr the exporter writes in the tempo table.
    let bin = th3::export(&song).expect("export 0x03");
    assert_eq!(th3::tempo_samples_per_row(&bin, 0), Some(s120 as u16));
    assert_eq!(th3::tempo_samples_per_row(&bin, 3), Some(s150 as u16));

    assert_transitions(
        &song,
        true,
        None,
        &[
            ((0, 1), s120),
            ((0, 2), 2 * s120),
            ((0, 3), 3 * s120),
            ((0, 4), 3 * s120 + s150),
            ((0, 5), 3 * s120 + 2 * s150),
            ((0, 6), 3 * s120 + 3 * s150),
            ((0, 7), 3 * s120 + 4 * s150),
            ((0, 0), 3 * s120 + 5 * s150),
        ],
    );
}

#[test]
fn bpm_on_row_0_applies_from_row_0_and_on_wrap() {
    // A 0xF0 on row 0 is the exporter's event 0 (it overwrites the song-BPM
    // event); `oliv3_ResetTempo` re-arms event 0 on wrap, so row 0 of every
    // pass keeps the new time.
    let mut song = song(4, &[[0, 0, 0]]);
    put_bpm(&mut song, 0, 0, 0, 0, FAST_BPM as u8);
    let s150 = spr(FAST_BPM);
    assert_transitions(
        &song,
        true,
        None,
        &[
            ((0, 1), s150),
            ((0, 2), 2 * s150),
            ((0, 3), 3 * s150),
            ((0, 0), 4 * s150),
            ((0, 1), 5 * s150),
        ],
    );
}

#[test]
fn bpm_on_channels_1_and_2_is_ignored() {
    for ch in 1..3 {
        let mut song = song(4, &[[0, 0, 0]]);
        put_bpm(&mut song, ch, 0, 1, 0, FAST_BPM as u8);
        let s120 = spr(SONG_BPM);
        assert_uniform_tempo(&song, s120);
    }
}

#[test]
fn bpm_with_param_zero_is_inert() {
    // 0xF0 0x00 is outside the exporter's 1..=255 range and must not change
    // the row time.
    let mut song = song(4, &[[0, 0, 0]]);
    put_bpm(&mut song, 0, 0, 1, 0, 0x00);
    assert_uniform_tempo(&song, spr(SONG_BPM));
}

#[test]
fn bpm_outside_column_0_is_ignored() {
    // Column 0 is the only played/exported effect column (decision 3).
    let mut song = song(4, &[[0, 0, 0]]);
    song.set_effect_columns(2);
    put_bpm(&mut song, 0, 0, 1, 1, FAST_BPM as u8);
    assert_uniform_tempo(&song, spr(SONG_BPM));
}

#[test]
fn bpm_persists_across_orders_and_resets_on_wrap() {
    // Two 8-row orders; 0xF0 150 on row 3 of order 0. Order 1 keeps the new
    // time for all 8 rows; wrapping to order 0 restores the song's initial
    // tempo (oliv3_ResetTempo) until row 3 comes around again.
    let mut song = song(8, &[[0, 0, 0], [1, 1, 1]]);
    put_bpm(&mut song, 0, 0, 3, 0, FAST_BPM as u8);
    let s120 = spr(SONG_BPM);
    let s150 = spr(FAST_BPM);
    let pass = 3 * s120 + 13 * s150;

    let mut expected = vec![
        ((0, 1), s120),
        ((0, 2), 2 * s120),
        ((0, 3), 3 * s120),
        ((0, 4), 3 * s120 + s150),
        ((0, 5), 3 * s120 + 2 * s150),
        ((0, 6), 3 * s120 + 3 * s150),
        ((0, 7), 3 * s120 + 4 * s150),
    ];
    for row in 0..8 {
        expected.push(((1, row), 3 * s120 + (5 + row) * s150));
    }
    // Wrap to order 0: row 0 is back at the initial tempo.
    expected.push(((0, 0), pass));
    expected.push(((0, 1), pass + s120));
    expected.push(((0, 2), pass + 2 * s120));
    expected.push(((0, 3), pass + 3 * s120));
    expected.push(((0, 4), pass + 3 * s120 + s150));
    assert_transitions(&song, true, None, &expected);
}

#[test]
fn loop_order_restores_the_orders_entry_tempo() {
    // Order 0 (4 rows): 0xF0 150 on row 1. Order 1 (4 rows): 0xF0 180 on row 2.
    // Loop order 1: it enters with the persisted 150, changes to 180 on row 2,
    // and every wrap back to row 0 restores the entry tempo 150 (not 180).
    let mut song = song(4, &[[0, 0, 0], [1, 1, 1]]);
    put_bpm(&mut song, 0, 0, 1, 0, FAST_BPM as u8);
    put_bpm(&mut song, 0, 1, 2, 0, 180);
    let s120 = spr(SONG_BPM);
    let s150 = spr(FAST_BPM);
    let s180 = spr(180);
    assert!(
        s120 != s150 && s150 != s180,
        "the test must distinguish the three tempos"
    );

    let order0 = s120 + 3 * s150;
    let entry_pass = 2 * s150 + 2 * s180;
    let expected = [
        ((0, 1), s120),
        ((0, 2), s120 + s150),
        ((0, 3), s120 + 2 * s150),
        ((1, 0), order0),
        ((1, 1), order0 + s150),
        ((1, 2), order0 + 2 * s150),
        ((1, 3), order0 + 2 * s150 + s180),
        ((1, 0), order0 + entry_pass),
        ((1, 1), order0 + entry_pass + s150),
        ((1, 2), order0 + entry_pass + 2 * s150),
        ((1, 3), order0 + entry_pass + 2 * s150 + s180),
        ((1, 0), order0 + 2 * entry_pass),
    ];
    assert_transitions(&song, true, Some(1), &expected);
}

#[test]
fn bpm_after_a_break_row_is_inert() {
    // Order 0 breaks at row 2 (channel 1); a 0xF0 on row 5 is unreachable.
    // Order 0 plays rows 0..=2 and order 1 starts at absolute row 3, all at the
    // song tempo.
    let mut song = song(8, &[[0, 0, 0], [1, 1, 1]]);
    put_break(&mut song, 1, 0, 2);
    put_bpm(&mut song, 0, 0, 5, 0, FAST_BPM as u8);
    let s120 = spr(SONG_BPM);

    // The exporter also stops scanning at the break, so its table has no event.
    let bin = th3::export(&song).expect("export 0x03");
    assert_eq!(th3::tempo_samples_per_row(&bin, 5), Some(s120 as u16));

    let mut expected = vec![((0, 1), s120), ((0, 2), 2 * s120), ((1, 0), 3 * s120)];
    for row in 1..8 {
        expected.push(((1, row), (3 + row) * s120));
    }
    assert_transitions(&song, false, None, &expected);
}

#[test]
fn bpm_on_a_break_row_is_inert() {
    // Two ways to put a 0xF0 on the break row: on an interior row or on the
    // pattern's last row (where playLength == pattern_length). The engine never
    // reads a tempo event there, while the exporter's table does carry it
    // (decision 20 — intended divergence from the table content).
    for last_row in [false, true] {
        let mut song = song(8, &[[0, 0, 0], [1, 1, 1]]);
        let break_row = if last_row { 7 } else { 2 };
        put_break(&mut song, 1, 0, break_row);
        put_bpm(&mut song, 0, 0, break_row, 0, FAST_BPM as u8);
        let s120 = spr(SONG_BPM);
        let s150 = spr(FAST_BPM);

        let bin = th3::export(&song).expect("export 0x03");
        assert_eq!(
            th3::tempo_samples_per_row(&bin, break_row as u16),
            Some(s150 as u16),
            "exporter table carries the break-row 0xF0 (last_row={last_row})"
        );

        // The engine never applies it: every row stays at the song tempo.
        let mut expected = Vec::new();
        for row in 1..=break_row {
            expected.push(((0, row), row * s120));
        }
        let base = (break_row + 1) * s120;
        for row in 0..8 {
            expected.push(((1, row), base + row * s120));
        }
        assert_transitions(&song, false, None, &expected);
    }
}

#[test]
fn finish_frame_matches_an_equivalent_two_order_song() {
    // One 8-row order with 0xF0 150 on row 4 vs. the same rows hand-split into
    // two 4-row orders where the 0xF0 sits on row 0 of the second order. Both
    // are 4 rows at the song tempo followed by 4 rows at 150: same finish frame
    // (and the same DAC frames, since the row sequence is identical).
    let mut whole = song(8, &[[0, 0, 0]]);
    for ch in 0..3 {
        for row in 0..8 {
            let cell = &mut whole.patterns[ch][0].rows[row];
            cell.note = Some(36 + ((row + ch) % 12) as u8);
            cell.instrument = Some(0);
            cell.volume = Some(15);
        }
    }
    put_bpm(&mut whole, 0, 0, 4, 0, FAST_BPM as u8);

    let mut split = song(4, &[[0, 0, 0], [1, 1, 1]]);
    for ch in 0..3 {
        for row in 0..4 {
            split.patterns[ch][0].rows[row] = whole.patterns[ch][0].rows[row].clone();
            split.patterns[ch][1].rows[row] = whole.patterns[ch][0].rows[4 + row].clone();
        }
    }

    let s120 = spr(SONG_BPM);
    let s150 = spr(FAST_BPM);
    let total = 4 * s120 + 4 * s150;
    let fpt = frames_per_tick();
    let frames = fpt * (total + 4);
    let finish_frame = row_start_frame(fpt, total);

    let a = play(&whole, false, None, [false; 3], frames);
    let b = play(&split, false, None, [false; 3], frames);

    assert!(a.dac.iter().any(|&d| d > 0), "the comparison covers non-silent output");
    assert_eq!(a.finished_at, Some(finish_frame), "whole-song finish frame");
    assert_eq!(b.finished_at, a.finished_at, "equivalent song finishes on the same frame");
    assert_eq!(a.dac, b.dac, "equivalent two-tempo song renders the same frames");
}

#[test]
fn tempo_mode_applies_to_bpm_events() {
    // The 0xF0 row time uses the song's TempoMode, exactly like the exporter's
    // tempo table (Exact is opt-in and changes the integer spr).
    let mut song = song(4, &[[0, 0, 0]]);
    song.tempo_mode = TempoMode::Exact;
    put_bpm(&mut song, 0, 0, 2, 0, FAST_BPM as u8);
    let timing = Timing::for_target(Target::Th3V03);
    let s120 = timing.samples_per_row_mode(SONG_BPM, TempoMode::Exact) as usize;
    let s150 = timing.samples_per_row_mode(FAST_BPM, TempoMode::Exact) as usize;
    assert_ne!(s120, s150);
    assert_ne!(s120, spr(SONG_BPM), "Exact must differ from Legacy here");

    assert_transitions(
        &song,
        true,
        None,
        &[
            ((0, 1), s120),
            ((0, 2), 2 * s120),
            ((0, 3), 2 * s120 + s150),
            ((0, 0), 2 * s120 + 2 * s150),
        ],
    );
}

#[test]
fn muting_channels_does_not_change_tempo_timing_or_finish_frame() {
    // 4-row order with 0xF0 150 on row 1; audible vs all-muted must have the
    // same playhead timeline and finish frame, and the timeline follows the
    // tempo change.
    let mut song = song(4, &[[0, 0, 0]]);
    put_bpm(&mut song, 0, 0, 1, 0, FAST_BPM as u8);
    let s120 = spr(SONG_BPM);
    let s150 = spr(FAST_BPM);
    let total = s120 + 3 * s150;
    let fpt = frames_per_tick();
    let frames = fpt * (total + 8);

    let audible = play(&song, false, None, [false; 3], frames);
    let muted = play(&song, false, None, [true; 3], frames);

    let want = [
        ((0, 1), s120),
        ((0, 2), s120 + s150),
        ((0, 3), s120 + 2 * s150),
    ];
    for (name, run) in [("audible", &audible), ("muted", &muted)] {
        assert!(run.transitions.len() >= want.len(), "{name}: the run must advance");
        for ((want_pos, ticks), (got_pos, got_frame)) in want.iter().zip(run.transitions.iter()) {
            assert_eq!(got_pos, want_pos, "{name}: playhead");
            assert_eq!(
                *got_frame,
                row_start_frame(fpt, *ticks),
                "{name}: tempo timing for {want_pos:?}"
            );
        }
    }
    assert_eq!(muted.transitions, audible.transitions, "playhead identical muted");
    assert_eq!(muted.finished_at, audible.finished_at, "finish frame identical muted");
    assert_eq!(muted.finished_at, Some(row_start_frame(fpt, total)));
    assert!(audible.dac.iter().any(|&d| d > 0), "the audible run sounds");
    assert!(
        muted.dac.iter().all(|&d| d == 0),
        "muting every channel leaves only the DAC bottom rail"
    );
}

#[test]
fn row_boundaries_stay_on_the_continuous_tick_grid() {
    // At 48 kHz a 160-cycle DAC tick is 7.68 host frames, so ticks land between
    // frames. The engine keeps ONE continuous `cycle_acc` (it never
    // re-synchronises the tick phase at a row boundary): each row lasts exactly
    // its integer `samples_per_row` ticks on that global grid. Compare every
    // playhead transition with an independent continuous-accumulator model.
    const HOST_48K: u32 = 48_000;
    let mut song = song(4, &[[0, 0, 0]]);
    put_bpm(&mut song, 0, 0, 2, 0, FAST_BPM as u8);
    let s120 = spr(SONG_BPM);
    let s150 = spr(FAST_BPM);
    let tick_cycles = Timing::for_target(Target::Th3V03).tick_cycles_for(false);
    let step = 1_000_000.0 / HOST_48K as f64;
    let sprs = [s120, s120, s150, s150];
    let total: usize = sprs.iter().sum();
    let frames = ((total as f64 * 2.0 + 1.0) * tick_cycles / step).ceil() as usize + 8;

    // (first tick number, new playhead position) for two passes.
    let mut want = Vec::new();
    for pass in 0..2 {
        let mut cum = 0usize;
        for (row, &s) in sprs.iter().enumerate() {
            cum += s;
            let pos = if row == 3 { (0, 0) } else { (0, row + 1) };
            want.push((pass * total + 1 + cum, pos));
        }
    }

    // Model: one accumulator, one tick every `tick_cycles`.
    let mut expected = Vec::new();
    let mut acc = 0.0f64;
    let mut ticks = 0usize;
    let mut wi = 0usize;
    for frame in 0..frames {
        acc += step;
        while acc >= tick_cycles {
            acc -= tick_cycles;
            ticks += 1;
            while wi < want.len() && want[wi].0 == ticks {
                expected.push((want[wi].1, frame));
                wi += 1;
            }
        }
    }
    assert_eq!(wi, want.len(), "the model must reach every boundary in `frames`");

    let mut engine = Engine::new(Arc::new(song), HOST_48K, true);
    let mut got = Vec::new();
    let mut prev = engine.position();
    for frame in 0..frames {
        let _ = engine.next_dac();
        let pos = engine.position();
        if pos != prev {
            got.push((pos, frame));
            prev = pos;
        }
    }
    assert!(
        got.len() >= expected.len(),
        "engine produced {} transitions, want {}",
        got.len(),
        expected.len()
    );
    assert_eq!(&got[..expected.len()], &expected[..], "continuous tick-grid phase");
}

/// A playable 0x06 song with the given imported tempo table and one `play_len`-
/// row order (one record per channel, repeated across the order).
fn v06_song(tempo: Vec<(u16, u16)>, play_len: u8) -> Song {
    let mut song = Song::new(Target::Th3V06);
    song.pattern_length = play_len as usize;
    song.orders = vec![[0, 0, 0]];
    let record = Record {
        note: 48,
        ins: 0,
        vol: 0,
        fx_type: 0,
        fx_param: 0,
        repeat: play_len - 1,
    };
    let mut freq = [0u16; 97];
    for (n, slot) in freq.iter_mut().enumerate().take(96) {
        *slot = 0x0100u16.wrapping_add((n as u16).wrapping_mul(0x0101));
    }
    song.th3_v06 = Some(Th3V06Assets {
        freq,
        pcm_increments: [0u32; 97],
        volume_rows: vec![[0u8; 22]],
        patterns: [vec![vec![record]], vec![vec![record]], vec![vec![record]]],
        play_lengths: vec![play_len],
        tempo,
    });
    song
}

#[test]
fn v06_playback_honors_the_imported_tempo_table() {
    // 0x06 gets no new logic: V06Playback already reads the imported tempo
    // table `(absoluteRow, spr)`. Pin that path: with events (0, 60), (2, 120)
    // rows 0-1 last 60 DAC ticks and rows 2-3 last 120; the wrap re-arms event 0
    // (60 ticks again). Clean preview = one 200-cycle DAC tick per `next_dac()`
    // call at 5000 Hz, so call counts are tick counts.
    let song = v06_song(vec![(0, 60), (2, 120)], 4);
    let mut engine = Engine::new(Arc::new(song.clone()), 5_000, true);
    engine.set_v06_hardware_timing(false);
    assert!(engine.unavailable().is_none(), "imported 0x06 song is playable");

    let mut pos = engine.position();
    let mut boundaries: Vec<((usize, usize), usize)> = Vec::new();
    for call in 1..=1000 {
        let _ = engine.next_dac();
        let p = engine.position();
        if p != pos {
            boundaries.push((p, call));
            pos = p;
        }
    }
    // Rows 0-1 last 60 calls, rows 2-3 last 120 calls. The wrap becomes visible
    // on call 361 (the call-360 tick ends the order and `reset_to_start` leaves
    // `cur_order`/`cur_row` until the next row load — the existing 0x06 playhead
    // behaviour); after it row 0 lasts 60 calls again (420 - 361 = 59 reported
    // calls, not 119), proving the reset re-armed imported event 0.
    let want = [
        ((0, 1), 60),
        ((0, 2), 120),
        ((0, 3), 240),
        ((0, 0), 361),
        ((0, 1), 420),
        ((0, 2), 480),
        ((0, 3), 600),
        ((0, 0), 721),
    ];
    assert_eq!(
        &boundaries[..want.len()],
        &want[..],
        "imported 0x06 tempo table drives the row lengths: {boundaries:?}"
    );

    // Starting at row 2 uses the imported event covering absolute row 2 (120).
    let mut mid = Engine::with_start(Arc::new(song), 5_000, true, 0, 2);
    mid.set_v06_hardware_timing(false);
    let pos = mid.position();
    assert_eq!(pos, (0, 2));
    let mut first_boundary = None;
    for call in 1..=300 {
        let _ = mid.next_dac();
        let p = mid.position();
        if p != pos {
            first_boundary = Some((p, call));
            break;
        }
    }
    assert_eq!(
        first_boundary,
        Some(((0, 3), 120)),
        "with_start at row 2 uses the imported tempo covering that row"
    );
}
