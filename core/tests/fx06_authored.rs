//! Hand-authored 0x06: canonical tables, synthesis and preview playback.
//!
//! A song authored in olitracker has no imported tables, so the engine derives
//! the canonical 0x06 tables (frequency, PCM increment, volume) and builds raw
//! 6-byte records, play lengths and a tempo map from the song itself. These tests
//! pin the canonical values, the authored -> `Th3V06Assets` path, playback
//! through `Engine`, `.olt` round-trip and the export refusal.

use std::sync::Arc;

use olitracker_core::engine::{
    authored_v06_assets, dac_to_sample, freq_table, try_freq_table, Engine, Timing,
};
use olitracker_core::freq::{generate_freq_table, pcm_increment, REF_NOTE, REF_V04};
use olitracker_core::fx::{Record, WAVETABLE_MARKER};
use olitracker_core::save::{load_from_str, save_to_string};
use olitracker_core::song::*;
use olitracker_core::th3;
use olitracker_core::volume::VOLUME_TABLE;

fn square_wave() -> Wavetable {
    let mut wave = [0u8; WAVE_LEN];
    for w in wave.iter_mut().skip(WAVE_LEN / 2) {
        *w = WAVE_MAX;
    }
    Wavetable::standard("square", &wave)
}

/// A minimal hand-authored 0x06 song: a note on channel 0 at row 0.
fn authored_song() -> Song {
    let mut song = Song::new(Target::Th3V06);
    song.bpm = 120;
    song.pattern_length = 4;
    song.patterns = vec![
        vec![Pattern::new(4)],
        vec![Pattern::new(4)],
        vec![Pattern::new(4)],
    ];
    song.orders = vec![[0, 0, 0]];
    let row = &mut song.patterns[0][0].rows[0];
    row.note = Some(36);
    row.instrument = Some(0);
    row.volume = Some(15);
    song
}

/// Return the fundamental frequency of a single square-wave channel, counted by
/// low->high DAC transitions (same method as `player_timing.rs`).
fn measure_hz(song: &Song, ch: usize, seconds: f64) -> f64 {
    let host_rate = 44_100u32;
    let mut engine = Engine::new(Arc::new(song.clone()), host_rate, true);
    // Measure the canonical DAC tick (200 cycles -> 131.6 Hz for note 36) without
    // the modelled per-row CPU overhead, which belongs to the row clock model.
    engine.set_v06_hardware_timing(false);
    for c in 0..3 {
        engine.set_muted(c, c != ch);
    }
    let frames = (host_rate as f64 * seconds) as usize;
    let out = engine.render(frames);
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

#[test]
fn canonical_tables_and_timing_are_published() {
    let table = freq_table(Target::Th3V06);
    assert_eq!(table, generate_freq_table(REF_NOTE, REF_V04));
    assert_eq!(table[36], 0x06BD);
    assert_eq!(table[96], 0);
    assert_eq!(&table[..8], &[216, 228, 242, 256, 272, 288, 305, 323]);
    assert_eq!(&table[92..], &[43812, 46417, 49178, 52102, 0]);
    assert_eq!(try_freq_table(Target::Th3V06), Some(table));

    assert_eq!(pcm_increment(51), 0x10000);
    assert_eq!(pcm_increment(0), 0x0D74);
    assert_eq!(pcm_increment(95), 0xCB2FF);

    let assets = authored_v06_assets(&authored_song());
    assert_eq!(assets.freq, table);
    for n in 0..96 {
        assert_eq!(
            assets.pcm_increments[n],
            pcm_increment(n as u8),
            "PCM increment note {n}"
        );
    }
    assert_eq!(assets.pcm_increments[96], 0);
    assert_eq!(assets.volume_rows, VOLUME_TABLE.to_vec());
    assert!(assets.volume_rows.iter().all(|r| r.len() == 22));

    let timing = Timing::for_target(Target::Th3V06);
    assert_eq!(timing.c_loop, 200.0);
    assert_eq!(timing.overhead, 427.0);
    assert_eq!(timing.tempo_comp, 1.0);
    assert!(timing.use_floor);
    assert_eq!(timing.tick_cycles, 200.0);
    assert_eq!(timing.tick_cycles_wave, 200.0);
    assert_eq!(timing.row_overhead_cycles, 390.5);
    assert_eq!(timing.row_overhead_worst_cycles, 653.0);
    assert_eq!(timing.samples_per_row(120), 622);
}

#[test]
fn authored_song_is_playable_and_canonical_note36_is_about_131_6_hz() {
    let song = authored_song();
    let mut engine = Engine::new(Arc::new(song.clone()), 48_000, true);
    assert!(engine.unavailable().is_none());
    let out = engine.render(48_000);
    assert!(
        out.iter().any(|&s| s > dac_to_sample(0)),
        "authored 0x06 is audible"
    );
    let (order, row) = engine.position();
    assert!(order > 0 || row > 0, "playback advanced: {order}:{row}");

    // One long-held note so the order does not wrap (and retrigger) inside the
    // measurement window.
    let mut held = authored_song();
    held.pattern_length = 64;
    held.patterns = vec![
        vec![Pattern::new(64)],
        vec![Pattern::new(64)],
        vec![Pattern::new(64)],
    ];
    {
        let r = &mut held.patterns[0][0].rows[0];
        r.note = Some(36);
        r.instrument = Some(0);
        r.volume = Some(15);
    }
    let measured = measure_hz(&held, 0, 2.0);
    let expected = (1_000_000.0 / 200.0) * (0x06BD as f64) / 65_536.0;
    assert!(
        (measured - expected).abs() < 1.0,
        "note 36: measured {measured:.2} Hz, expected {expected:.2} Hz"
    );
    assert!(
        (measured - 131.6).abs() < 1.0,
        "note 36 ≈ 131.6 Hz, got {measured:.2}"
    );
}

#[test]
fn authored_tempo_break_and_finish() {
    let mut song = authored_song();
    song.pattern_length = 6;
    song.patterns = vec![
        vec![Pattern::new(6)],
        vec![Pattern::new(6)],
        vec![Pattern::new(6)],
    ];
    {
        let r = &mut song.patterns[0][0].rows[0];
        r.note = Some(36);
        r.instrument = Some(0);
        r.volume = Some(15);
    }
    song.patterns[0][0].rows[1].set_effect(
        0,
        Some(Effect {
            kind: EFFECT_BPM,
            param: 240,
        }),
    );
    song.patterns[0][0].rows[2].set_effect(
        0,
        Some(Effect {
            kind: EFFECT_BREAK,
            param: 0,
        }),
    );

    let assets = authored_v06_assets(&song);
    assert_eq!(assets.play_lengths, vec![3], "0x0D ends the order at row 2");
    let fast = Timing::for_target(Target::Th3V06).samples_per_row_mode(240, TempoMode::Legacy);
    assert_eq!(assets.tempo[0], (0, 622));
    assert!(
        assets.tempo.contains(&(1, fast as u16)),
        "0xF0 row 1 -> {fast} samples/row; got {:?}",
        assets.tempo
    );
    assert_eq!(assets.tempo.last(), Some(&(3, 622)), "reset-on-wrap sentinel");

    let mut engine = Engine::new(Arc::new(song), 48_000, false);
    let out = engine.render(48_000);
    assert!(out.iter().any(|&s| s > dac_to_sample(0)), "break order is audible");
    assert!(engine.is_finished(), "a non-looping song finishes after the break");
    let tail = engine.render(64);
    assert!(
        tail.iter().all(|&s| s == dac_to_sample(0)),
        "finished output is silent"
    );
}

#[test]
fn authored_mute_silences_output_without_stopping_playback() {
    let mut engine = Engine::new(Arc::new(authored_song()), 48_000, true);
    engine.set_muted(0, true);
    let out = engine.render(48_000);
    assert!(
        out.iter().all(|&s| (s - dac_to_sample(0)).abs() < f32::EPSILON),
        "muted channel 0 is silent"
    );
    let (order, row) = engine.position();
    assert!(order > 0 || row > 0, "playback still advanced: {order}:{row}");
}

#[test]
fn channel2_without_a_pcm_kit_falls_back_to_the_wavetable_index() {
    let mut song = authored_song();
    song.wavetables.push(square_wave());
    // Instrument 1 is a sample instrument, but the authored song has no PCM kit
    // (`samples` is empty). Channel 2 must still play as a wavetable, using the
    // instrument number as its wavetable index (1 here), never panic or go silent.
    song.instruments.push(Instrument {
        name: "kitless sample".into(),
        source: InstrumentSource::Sample(0),
        volume: 15,
    });
    let row = &mut song.patterns[2][0].rows[0];
    row.note = Some(36);
    row.instrument = Some(1);
    row.volume = Some(15);

    let assets = authored_v06_assets(&song);
    let rec: Record = assets.patterns[2][0][0];
    assert_eq!(rec.note, 36);
    assert_eq!(
        rec.ins & WAVETABLE_MARKER,
        WAVETABLE_MARKER,
        "channel 2 records always mark the source as wavetable"
    );
    assert_eq!(rec.ins & 0x7F, 1, "falls back to wavetable index 1");

    let mut engine = Engine::new(Arc::new(song), 48_000, true);
    engine.set_muted(0, true);
    engine.set_muted(1, true);
    let out = engine.render(48_000);
    assert!(
        out.iter().any(|&s| s > dac_to_sample(0)),
        "channel 2 is audible through the fallback wavetable"
    );
}

#[test]
fn imported_assets_take_precedence_over_canonical_synthesis() {
    let mut song = authored_song();
    let freq = generate_freq_table(REF_NOTE, 0x0300);
    song.th3_v06 = Some(Th3V06Assets {
        freq,
        pcm_increments: [0u32; 97],
        volume_rows: VOLUME_TABLE.to_vec(),
        patterns: [
            vec![vec![Record {
                note: 36,
                ins: 0,
                vol: 15,
                fx_type: 0,
                fx_param: 0,
                repeat: 254,
            }]],
            Vec::new(),
            Vec::new(),
        ],
        play_lengths: vec![255],
        tempo: vec![(0, 622)],
    });
    let measured = measure_hz(&song, 0, 2.0);
    let expected = (1_000_000.0 / 200.0) * (0x0300 as f64) / 65_536.0;
    assert!(
        (measured - expected).abs() < 1.0,
        "imported table must win: measured {measured:.2} Hz, imported expected {expected:.2} Hz"
    );
}

#[test]
fn authored_olt_round_trip_keeps_playing() {
    let song = authored_song();
    let text = save_to_string(&song);
    assert!(!text.contains("[th3_v06]"), "no raw tables for an authored song");
    let loaded = load_from_str(&text).expect("load authored 0x06");
    assert_eq!(loaded.target, Target::Th3V06);
    assert!(loaded.th3_v06.is_none());
    let mut engine = Engine::new(Arc::new(loaded), 48_000, true);
    assert!(engine.unavailable().is_none());
    let out = engine.render(48_000);
    assert!(out.iter().any(|&s| s > dac_to_sample(0)), "round-trip is audible");
}

#[test]
fn authored_export_is_still_refused() {
    let song = authored_song();
    assert!(th3::export(&song).is_err());
    assert!(th3::export_with_report(&song).is_err());
}
