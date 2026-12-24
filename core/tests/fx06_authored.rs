//! Hand-authored 0x06: canonical tables, synthesis and preview playback.
//!
//! A song authored in olitracker has no imported tables, so the engine derives
//! the canonical 0x06 tables (frequency, PCM increment, volume), synthesizes the
//! channel-2 PCM kit from `Song::samples`, and builds raw 6-byte records, play
//! lengths and a tempo map from the song itself. These tests pin the canonical
//! values, the authored -> `Th3V06Assets` / `V06Kit` path, playback through
//! `Engine`, `.olt` round-trip and the experimental export target.

use std::sync::Arc;

use olitracker_core::engine::{
    authored_v06_assets, authored_v06_kit, dac_to_sample, freq_table, try_freq_table, Engine,
    Timing, V06KitEntry,
};
use olitracker_core::freq::{generate_freq_table, pcm_increment, REF_NOTE, REF_V04};
use olitracker_core::fx::{Record, NOTE_KEEP, WAVETABLE_MARKER};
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

/// A full-scale wavetable: every cell is 21, so channel 2 is immediately
/// audible whenever it drives a wavetable (unlike the half-silent square).
fn flat_wave() -> Wavetable {
    Wavetable::standard("flat", &[WAVE_MAX; WAVE_LEN])
}

/// Render raw DAC values at 5000 Hz (one DAC tick per host frame) with only
/// channel 2 audible and no modelled row overhead.
fn render_ch2_dac(song: &Song, frames: usize) -> Vec<u8> {
    let mut engine = Engine::new(Arc::new(song.clone()), 5_000, true);
    engine.set_v06_hardware_timing(false);
    engine.set_muted(0, true);
    engine.set_muted(1, true);
    (0..frames).map(|_| engine.next_dac()).collect()
}

/// A hand-authored 0x06 song whose channel 2 plays one PCM sample instrument.
fn sample_ch2_song(sample_data: Vec<u8>, loop_start: Option<u16>) -> Song {
    let mut song = authored_song();
    song.wavetables = vec![flat_wave()];
    song.samples = vec![Sample {
        name: "s".into(),
        data: sample_data,
        source: None,
        loop_start,
    }];
    song.instruments = vec![
        Instrument {
            name: "wave".into(),
            source: InstrumentSource::Wavetable(0),
            volume: 15,
        },
        Instrument {
            name: "sample".into(),
            source: InstrumentSource::Sample(0),
            volume: 15,
        },
    ];
    let row = &mut song.patterns[2][0].rows[0];
    row.note = Some(51); // pcm_increment(51) = 0x10000: one sample byte per tick
    row.instrument = Some(1);
    row.volume = Some(15);
    song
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
fn authored_kit_quantizes_like_the_importer_and_packs_the_directory() {
    // A 4410-sample ramp at 44100 Hz resamples to 500 bytes at the 0x06 PCM
    // rate (5000 Hz), the same quantization/rate the 0x04 exporter and the
    // preview use.
    let n = 4410usize;
    let source_samples: Vec<i16> = (0..n)
        .map(|i| (((i as f64 / n as f64) * 2.0 - 1.0) * 32767.0) as i16)
        .collect();
    let sample_a = Sample {
        name: "ramp".into(),
        data: Vec::new(),
        source: Some(SourcePcm {
            rate_hz: 44_100,
            samples: source_samples,
        }),
        loop_start: Some(120),
    };
    let sample_b = Sample {
        name: "legacy".into(),
        data: vec![0, 5, 10, 15, 21],
        source: None,
        loop_start: None,
    };
    let sample_unused = Sample {
        name: "unused".into(),
        data: vec![7; 9],
        source: None,
        loop_start: None,
    };

    let mut song = authored_song();
    song.wavetables = vec![square_wave()];
    song.samples = vec![sample_b.clone(), sample_unused, sample_a.clone()];
    song.instruments = vec![
        Instrument {
            name: "wave".into(),
            source: InstrumentSource::Wavetable(0),
            volume: 15,
        },
        Instrument {
            name: "A".into(),
            source: InstrumentSource::Sample(2),
            volume: 15,
        },
        Instrument {
            name: "B".into(),
            source: InstrumentSource::Sample(0),
            volume: 15,
        },
    ];
    // Channel 2 first uses A, then B, then A again: A gets kit index 0 even
    // though it points at song sample 2 (the kit is packed by first use).
    let rows = &mut song.patterns[2][0].rows;
    rows[0].note = Some(36);
    rows[0].instrument = Some(1);
    rows[1].note = Some(37);
    rows[1].instrument = Some(2);
    rows[2].note = Some(38);
    rows[2].instrument = Some(1);

    let kit = authored_v06_kit(&song);
    let profile = Target::Th3V06.profile();
    let rate = Timing::for_target(Target::Th3V06).pcm_tick_rate();
    assert_eq!(rate, 5000, "0x06 PCM rate mirrors the 0x04/0x06 200-cycle tick");
    assert_eq!(kit.directory.len(), 2, "two used sample instruments -> 2 kit entries");
    assert_eq!(kit.samples.len(), 2);

    let expected_a = quantize_sample(sample_a.source.as_ref().unwrap(), &profile, rate);
    assert_eq!(kit.samples[0], expected_a);
    assert_eq!(kit.samples[0].len(), 500, "44100 -> 5000 Hz resample");
    assert!(kit.samples[0].iter().all(|&b| b <= WAVE_MAX));
    assert_eq!(kit.samples[1], sample_b.data, "source=None data is verbatim");

    // The 0x06/0x04 directory is byte-addressed and contiguous: offset 0 for
    // the first entry, then the previous entry's length. No alignment padding.
    assert_eq!(
        kit.directory[0],
        V06KitEntry {
            offset: 0,
            length: 500,
            loop_start: Some(120)
        }
    );
    assert_eq!(
        kit.directory[1],
        V06KitEntry {
            offset: 500,
            length: sample_b.data.len(),
            loop_start: None
        }
    );
    assert_eq!(kit.instrument_kit, vec![None, Some(0), Some(1)]);
}

#[test]
fn authored_channel2_records_select_pcm_kit_or_wavetable() {
    let mut song = authored_song();
    song.patterns[2].push(Pattern::new(4));
    song.orders = vec![[0, 0, 0], [0, 0, 1]];
    song.wavetables = vec![square_wave(), flat_wave()];
    song.samples = vec![
        Sample {
            name: "s0".into(),
            data: vec![1, 2, 3, 4],
            source: None,
            loop_start: None,
        },
        Sample {
            name: "s1".into(),
            data: vec![21, 0, 21, 0],
            source: None,
            loop_start: Some(2),
        },
    ];
    song.instruments = vec![
        Instrument {
            name: "wave".into(),
            source: InstrumentSource::Wavetable(0),
            volume: 15,
        },
        Instrument {
            name: "A".into(),
            source: InstrumentSource::Sample(1),
            volume: 15,
        },
        Instrument {
            name: "B".into(),
            source: InstrumentSource::Sample(0),
            volume: 15,
        },
    ];
    let p0 = &mut song.patterns[2][0].rows;
    for (row, note, ins) in [(0, 36, 1), (1, 37, 2), (2, 38, 0), (3, 39, 1)] {
        p0[row].note = Some(note);
        p0[row].instrument = Some(ins);
        p0[row].volume = Some(15);
    }
    let p1 = &mut song.patterns[2][1].rows;
    for (row, note, ins) in [(0, 40, 1), (1, 41, 2), (2, 42, 1), (3, 43, 2)] {
        p1[row].note = Some(note);
        p1[row].instrument = Some(ins);
        p1[row].volume = Some(15);
    }

    let kit = authored_v06_kit(&song);
    assert_eq!(kit.directory.len(), 2, "two patterns reuse the same sample instruments");
    assert_eq!(kit.directory[0].loop_start, Some(2), "A's loop start is carried");
    assert_eq!(kit.directory[1].loop_start, None, "B is one-shot");

    let assets = authored_v06_assets(&song);
    let got0: Vec<u8> = assets.patterns[2][0].iter().map(|r| r.ins).collect();
    assert_eq!(got0, vec![0, 1, WAVETABLE_MARKER, 0], "sample kit / wavetable ins bytes");
    let got1: Vec<u8> = assets.patterns[2][1].iter().map(|r| r.ins).collect();
    assert_eq!(got1, vec![0, 1, 0, 1], "two patterns share the same kit indices");
    assert_eq!(got0[0] & WAVETABLE_MARKER, 0, "sample record has bit 7 clear");
    assert_eq!(got0[2], WAVETABLE_MARKER, "wavetable 0 is 0x80");
}

#[test]
fn authored_channel2_missing_sample_keeps_the_wavetable_fallback() {
    let mut song = authored_song();
    song.wavetables = vec![flat_wave()];
    // The instrument references sample 0 but the song stores no samples: there
    // is no kit entry, so channel 2 keeps the clamped wavetable fallback.
    song.instruments = vec![
        Instrument {
            name: "wave".into(),
            source: InstrumentSource::Wavetable(0),
            volume: 15,
        },
        Instrument {
            name: "missing".into(),
            source: InstrumentSource::Sample(0),
            volume: 15,
        },
    ];
    let row = &mut song.patterns[2][0].rows[0];
    row.note = Some(36);
    row.instrument = Some(1);
    row.volume = Some(15);

    let kit = authored_v06_kit(&song);
    assert!(kit.samples.is_empty() && kit.directory.is_empty());
    let assets = authored_v06_assets(&song);
    assert_eq!(assets.patterns[2][0][0].ins, WAVETABLE_MARKER, "clamped wavetable 0");
    assert!(
        render_ch2_dac(&song, 800).iter().any(|&d| d == 21),
        "missing sample stays audible via the fallback wavetable"
    );
}

#[test]
fn authored_sample_instrument_renders_the_sample_like_imported_assets() {
    let song = sample_ch2_song(vec![0, 21, 0, 21, 0, 21, 0, 21], Some(2));
    let assets = authored_v06_assets(&song);
    let kit = authored_v06_kit(&song);
    let rec: Record = assets.patterns[2][0][0];
    assert_eq!(rec.ins & WAVETABLE_MARKER, 0, "sample ins byte has bit 7 clear");

    // Equivalent imported assets: the same records/tables, with the sample cache
    // in kit/file order (the imported path's contract, unchanged).
    let mut reference = song.clone();
    reference.th3_v06 = Some(assets);
    reference.samples = kit
        .samples
        .into_iter()
        .zip(kit.directory)
        .enumerate()
        .map(|(i, (data, entry))| Sample {
            name: format!("kit {i}"),
            data,
            source: None,
            loop_start: entry.loop_start,
        })
        .collect();
    let authored = render_ch2_dac(&song, 800);
    let imported = render_ch2_dac(&reference, 800);
    assert_eq!(authored, imported, "authored kit render == equivalent imported render");

    // The old wavetable-marker fallback (instrument 1 clamped to wavetable 0)
    // is a different signal: full-scale flat wave vs the alternating sample.
    let mut old = song.clone();
    old.patterns[2][0].rows[0].instrument = Some(0);
    let old_out = render_ch2_dac(&old, 800);
    assert_ne!(authored, old_out, "sample playback is not the old wavetable fallback");
    assert_eq!(authored[0], 21, "note 51 steps one byte/tick and starts at sample[1]");
    assert_eq!(authored[1], 0);
    assert!(
        authored.iter().skip(12).all(|&d| d == 0),
        "loop_start is carried in the directory but playback stays one-shot, like imported kits"
    );
}

#[test]
fn authored_channel2_mixes_sample_and_wavetable_instruments() {
    let mut song = authored_song();
    song.pattern_length = 2;
    song.patterns = vec![
        vec![Pattern::new(2)],
        vec![Pattern::new(2)],
        vec![Pattern::new(2)],
    ];
    song.wavetables = vec![flat_wave()];
    song.samples = vec![Sample {
        name: "s".into(),
        data: vec![0, 21, 0, 21, 0, 21, 0, 21],
        source: None,
        loop_start: None,
    }];
    song.instruments = vec![
        Instrument {
            name: "wave".into(),
            source: InstrumentSource::Wavetable(0),
            volume: 15,
        },
        Instrument {
            name: "sample".into(),
            source: InstrumentSource::Sample(0),
            volume: 15,
        },
    ];
    let rows = &mut song.patterns[2][0].rows;
    rows[0].note = Some(51);
    rows[0].instrument = Some(1);
    rows[0].volume = Some(15);
    rows[1].note = Some(36);
    rows[1].instrument = Some(0);
    rows[1].volume = Some(15);

    let assets = authored_v06_assets(&song);
    assert_eq!(assets.patterns[2][0][0].ins, 0, "row 0 selects PCM kit 0");
    assert_eq!(assets.patterns[2][0][1].ins, WAVETABLE_MARKER, "row 1 selects wavetable 0");

    let out = render_ch2_dac(&song, 1300);
    assert!(out[..16].iter().any(|&d| d == 21), "row 0 plays the sample");
    assert!(out[64..600].iter().all(|&d| d == 0), "one-shot sample is silent after its bytes");
    assert!(out[622..].iter().any(|&d| d == 21), "row 1 plays the wavetable");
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
fn authored_olt_round_trip_keeps_samples_and_playing() {
    let song = sample_ch2_song(vec![0, 21, 0, 21, 0, 21, 0, 21], Some(2));
    let text = save_to_string(&song);
    assert!(!text.contains("[th3_v06]"), "no raw tables for an authored song");
    let loaded = load_from_str(&text).expect("load authored 0x06");
    assert_eq!(loaded.target, Target::Th3V06);
    assert!(loaded.th3_v06.is_none());
    assert_eq!(loaded.samples.len(), 1);
    assert_eq!(loaded.samples[0].data, song.samples[0].data);
    assert_eq!(loaded.samples[0].loop_start, Some(2));
    assert_eq!(loaded.instruments[1].source, InstrumentSource::Sample(0));
    assert_eq!(
        render_ch2_dac(&loaded, 800),
        render_ch2_dac(&song, 800),
        "round-trip keeps the synthesized sample kit playback"
    );
}

#[test]
fn authored_export_uses_the_0x06_serializer() {
    let song = authored_song();
    let direct = olitracker_core::th3_v06::serialize_v06(&song)
        .expect("authored 0x06 serializes directly");
    assert_eq!(direct[3], 0x06, "variant byte");
    let exported = th3::export(&song).expect("authored 0x06 is an export target");
    assert_eq!(exported, direct, "dispatcher and serializer must agree");
    let (reported, report) = th3::export_with_report(&song).expect("export with report");
    assert_eq!(reported, direct);
    assert_eq!(report, th3::ExportReport::default(), "no ignored effects");

    let imported = olitracker_core::import_th3::import(&exported).expect("export re-imports");
    assert_eq!(
        imported.song.v06_raw.as_deref(),
        Some(exported.as_slice()),
        "raw bytes survive an import round-trip"
    );
    assert!(
        th3::export(&imported.song).is_err(),
        "imported 0x06 tables stay verbatim and are never re-exported"
    );
}

/// Render one channel at 5000 Hz (one DAC tick per frame, clean 0x06 timing)
/// and count low->high DAC transitions inside each `row_len`-frame window.
/// Row length is `spr = 622` frames at the default 120 BPM tempo.
fn row_edges(song: &Song, ch: usize, row_len: usize, rows: usize) -> Vec<u32> {
    let mut engine = Engine::new(Arc::new(song.clone()), 5_000, true);
    engine.set_v06_hardware_timing(false);
    for c in 0..3 {
        engine.set_muted(c, c != ch);
    }
    let out: Vec<u8> = (0..row_len * rows).map(|_| engine.next_dac()).collect();
    let mut lo = u8::MAX;
    let mut hi = 0u8;
    for &d in &out {
        lo = lo.min(d);
        hi = hi.max(d);
    }
    assert!(hi > lo, "channel {ch} must be sounding");
    let thr = lo + (hi - lo) / 2;
    let mut edges = vec![0u32; rows];
    let mut prev_high = out[0] > thr;
    for (i, &d) in out.iter().enumerate() {
        let high = d > thr;
        if high && !prev_high {
            edges[i / row_len] += 1;
        }
        prev_high = high;
    }
    edges
}

#[test]
fn authored_effect_memory_carries_arpeggio_and_slide_across_rows() {
    let mut song = authored_song();
    song.pattern_length = 8;
    song.patterns = vec![
        vec![Pattern::new(8)],
        vec![Pattern::new(8)],
        vec![Pattern::new(8)],
    ];
    {
        // Row 0 starts a slide down; row 4 retriggers the note with no effect
        // cell, so it inherits the still-running slide (Furnace convention).
        let rows = &mut song.patterns[0][0].rows;
        rows[0].note = Some(36);
        rows[0].instrument = Some(0);
        rows[0].volume = Some(15);
        rows[0].set_effect(0, Some(Effect { kind: 0x02, param: 8 }));
        rows[4].note = Some(48);
    }
    {
        // An arpeggio typed once on row 0 keeps running for the whole pattern.
        let rows = &mut song.patterns[1][0].rows;
        rows[0].note = Some(36);
        rows[0].instrument = Some(0);
        rows[0].volume = Some(15);
        rows[0].set_effect(0, Some(Effect { kind: 0x00, param: 0x25 }));
    }

    let assets = authored_v06_assets(&song);
    assert_eq!(
        assets.patterns[0][0],
        vec![
            Record { note: 36, ins: 0, vol: 15, fx_type: 0x02, fx_param: 8, repeat: 3 },
            Record { note: 48, ins: 0, vol: 15, fx_type: 0x02, fx_param: 8, repeat: 3 },
        ],
        "slide memory carried into the retrigger record; empty rows fold with the fx pair"
    );
    assert_eq!(
        assets.patterns[1][0],
        vec![Record {
            note: 36,
            ins: 0,
            vol: 15,
            fx_type: 0x00,
            fx_param: 0x25,
            repeat: 7,
        }],
        "arpeggio memory holds for every row of the pattern"
    );
}

#[test]
fn authored_effect_memory_clear_break_and_pending_rules() {
    // A pause note suppresses emission (memory stays pending); a later real
    // note resumes the remembered slide; an explicit all-zero arpeggio clears.
    let mut song = authored_song();
    song.pattern_length = 8;
    song.patterns = vec![
        vec![Pattern::new(8)],
        vec![Pattern::new(8)],
        vec![Pattern::new(8)],
    ];
    {
        let rows = &mut song.patterns[0][0].rows;
        rows[0].note = Some(36);
        rows[0].instrument = Some(0);
        rows[0].volume = Some(15);
        rows[0].set_effect(0, Some(Effect { kind: 0x01, param: 4 }));
        rows[3].note = Some(96); // pause
        rows[4].note = Some(40); // resumes with the pending slide up
        rows[5].set_effect(0, Some(Effect { kind: 0x00, param: 0 })); // explicit clear
    }
    let assets = authored_v06_assets(&song);
    assert_eq!(
        assets.patterns[0][0],
        vec![
            Record { note: 36, ins: 0, vol: 15, fx_type: 0x01, fx_param: 4, repeat: 2 },
            Record { note: 96, ins: 0, vol: 15, fx_type: 0x00, fx_param: 0, repeat: 0 },
            Record { note: 40, ins: 0, vol: 15, fx_type: 0x01, fx_param: 4, repeat: 0 },
            Record {
                note: NOTE_KEEP,
                ins: 0,
                vol: 15,
                fx_type: 0x00,
                fx_param: 0,
                repeat: 2,
            },
        ],
        "pause keeps the memory pending, the next note resumes it, 0000 clears it"
    );

    // A 0x0D break is not a pitch effect: the memory is untouched and the
    // break row itself still carries the running pair.
    let mut brk = authored_song();
    {
        let rows = &mut brk.patterns[0][0].rows;
        rows[0].note = Some(36);
        rows[0].instrument = Some(0);
        rows[0].volume = Some(15);
        rows[0].set_effect(0, Some(Effect { kind: 0x02, param: 8 }));
        rows[2].set_effect(0, Some(Effect { kind: EFFECT_BREAK, param: 0 }));
    }
    let break_assets = authored_v06_assets(&brk);
    assert_eq!(break_assets.play_lengths, vec![3], "0x0D ends the order at row 2");
    assert_eq!(
        break_assets.patterns[0][0],
        vec![
            Record { note: 36, ins: 0, vol: 15, fx_type: 0x02, fx_param: 8, repeat: 1 },
            Record {
                note: NOTE_KEEP,
                ins: 0,
                vol: 15,
                fx_type: 0x02,
                fx_param: 8,
                repeat: 1,
            },
        ],
        "break row keeps the running pair instead of clearing it"
    );

    // An effect written before the pattern's first real note is pending: the
    // silent rows emit (0, 0) and the pair starts on the first note.
    let mut pending = authored_song();
    pending.patterns[0][0] = Pattern::new(4);
    {
        let rows = &mut pending.patterns[0][0].rows;
        rows[0].set_effect(0, Some(Effect { kind: 0x00, param: 0x25 }));
        rows[1].note = Some(36);
        rows[1].instrument = Some(0);
        rows[1].volume = Some(15);
    }
    let pending_assets = authored_v06_assets(&pending);
    assert_eq!(
        pending_assets.patterns[0][0],
        vec![
            Record {
                note: NOTE_KEEP,
                ins: 0,
                vol: 15,
                fx_type: 0x00,
                fx_param: 0x00,
                repeat: 0,
            },
            Record { note: 36, ins: 0, vol: 15, fx_type: 0x00, fx_param: 0x25, repeat: 2 },
        ],
        "effect before the first note is pending and starts on that note"
    );
}


#[test]
fn authored_channel2_wavetable_effect_memory_persists() {
    let mut song = authored_song();
    song.patterns[2][0] = Pattern::new(4);
    {
        let rows = &mut song.patterns[2][0].rows;
        rows[0].note = Some(60);
        rows[0].instrument = Some(0);
        rows[0].volume = Some(15);
        rows[0].set_effect(0, Some(Effect { kind: 0x02, param: 8 }));
    }
    let assets = authored_v06_assets(&song);
    assert_eq!(
        assets.patterns[2][0],
        vec![Record {
            note: 60,
            ins: WAVETABLE_MARKER,
            vol: 15,
            fx_type: 0x02,
            fx_param: 8,
            repeat: 3,
        }],
        "ch2 wavetable records share the authored effect-memory rule"
    );
}

#[test]
fn authored_slide_persists_across_empty_rows_in_playback() {
    let mut song = authored_song();
    song.patterns[0][0] = Pattern::new(4);
    {
        let row = &mut song.patterns[0][0].rows[0];
        row.note = Some(60);
        row.instrument = Some(0);
        row.volume = Some(15);
        row.set_effect(0, Some(Effect { kind: 0x02, param: 8 }));
    }
    const ROW: usize = 622;
    let edges = row_edges(&song, 0, ROW, 4);
    assert!(
        edges[0] > 0 && edges[3] * 5 < edges[0] * 4,
        "slide down keeps lowering the pitch past row 0: {edges:?}"
    );

    // Control: the same song with no effect holds one pitch in every row.
    let mut flat = song.clone();
    flat.patterns[0][0].rows[0].set_effect(0, None);
    let flat_edges = row_edges(&flat, 0, ROW, 4);
    assert!(
        (flat_edges[3] as i64 - flat_edges[0] as i64).abs() <= 2,
        "without an effect the pitch does not change: {flat_edges:?}"
    );
}
