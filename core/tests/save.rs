//! Step 7: `.olt` project save/load — round-trip, stability, error handling and
//! export equality. `save`/`load` are std-only in `core`; no new dependency.

use std::sync::Arc;

use olitracker_core::save::{load_from_str, save_to_string};
use olitracker_core::song::*;
use olitracker_core::th3;

/// Standard 256x21 square wavetable (matches the demo/fixture builders).
fn square_wave() -> Wavetable {
    let mut wave = [0u8; WAVE_LEN];
    for w in wave.iter_mut().skip(WAVE_LEN / 2) {
        *w = WAVE_MAX;
    }
    Wavetable::standard("square", &wave)
}

/// A song exercising every `.olt` feature: an unused instrument, an unused
/// variable-size wavetable, a sample with source and a legacy data sample, extra
/// effect columns, OFF and sharp notes, and non-default song fields.
fn rich_song() -> Song {
    let wave = square_wave();
    // Variable-size (8 x 31), unused.
    let var_points: Vec<u16> = (0..8).map(|i| i as u16 * 4).collect();
    let var_wave = Wavetable::new("tri8", 8, 31, var_points).expect("var wavetable");

    // Sample 0: full-resolution source (unused); sample 1: legacy u8 data (unused).
    let src = SourcePcm {
        rate_hz: 8000,
        samples: vec![0, 1000, -1000, 32767, -32768],
    };
    let sample_src = Sample {
        name: "pcm".into(),
        data: Vec::new(),
        source: Some(src),
        loop_start: Some(3),
    };
    let sample_data = Sample {
        name: "legacy".into(),
        data: vec![0, 5, 10, 21],
        source: None,
        loop_start: None,
    };

    let ins_used = Instrument {
        name: "square".into(),
        source: InstrumentSource::Wavetable(0),
        volume: 15,
    };
    let ins_unused = Instrument {
        name: "unused".into(),
        source: InstrumentSource::Wavetable(1),
        volume: 9,
    };
    let ins_sample = Instrument {
        name: "pcm".into(),
        source: InstrumentSource::Sample(0),
        volume: 12,
    };

    let mut p0 = Pattern::new(4);
    p0.rows[0].note = Some(36); // C-3
    p0.rows[0].instrument = Some(0);
    p0.rows[0].volume = Some(15);
    p0.rows[0].set_effect(0, Some(Effect { kind: EFFECT_BPM, param: 150 }));
    p0.rows[0].set_effect(1, Some(Effect { kind: EFFECT_BREAK, param: 0 }));
    p0.rows[1].note = Some(NOTE_PAUSE); // OFF
    p0.rows[2].note = Some(37); // C#3 (sharp)
    p0.rows[3].set_effect(1, Some(Effect { kind: 0x0A, param: 0x05 })); // extra column only

    let p1 = Pattern::new(4);
    let p2 = Pattern::new(4);

    Song {
        name: "Rich Song".into(),
        author: "A. Author".into(),
        target: Target::Th3V03,
        bpm: 140,
        rows_per_beat: 6,
        tempo_mode: TempoMode::Exact,
        pattern_length: 4,
        effect_columns: 2,
        instruments: vec![ins_used, ins_unused, ins_sample],
        wavetables: vec![wave, var_wave],
        samples: vec![sample_src, sample_data],
        patterns: vec![vec![p0], vec![p1], vec![p2]],
        orders: vec![[0, 0, 0]],
        th3_v06: None,
        v06_raw: None,
    }
}

#[test]
fn full_round_trip() {
    let song = rich_song();
    let text = save_to_string(&song);
    let loaded = load_from_str(&text).expect("load failed");

    // Song header fields.
    assert_eq!(loaded.name, song.name);
    assert_eq!(loaded.author, song.author);
    assert_eq!(loaded.target, song.target);
    assert_eq!(loaded.bpm, song.bpm);
    assert_eq!(loaded.rows_per_beat, song.rows_per_beat);
    assert_eq!(loaded.tempo_mode, song.tempo_mode);
    assert_eq!(loaded.pattern_length, song.pattern_length);
    assert_eq!(loaded.effect_columns, song.effect_columns);

    // Unused items survive SAVE (full project).
    assert_eq!(loaded.instruments.len(), 3);
    assert_eq!(loaded.wavetables.len(), 2);
    assert_eq!(loaded.samples.len(), 2);

    // Variable-size wavetable round-trips.
    let w = &loaded.wavetables[1];
    assert_eq!((w.width, w.height), (8, 31));
    assert_eq!(w.points, song.wavetables[1].points);

    // Sample with source (rate + i16 list + loop).
    let s0 = &loaded.samples[0];
    assert_eq!(s0.name, "pcm");
    assert_eq!(s0.loop_start, Some(3));
    let src = s0.source.as_ref().expect("source lost");
    assert_eq!(src.rate_hz, 8000);
    assert_eq!(
        src.samples,
        song.samples[0].source.as_ref().unwrap().samples
    );
    // Legacy data sample.
    let s1 = &loaded.samples[1];
    assert!(s1.source.is_none());
    assert_eq!(s1.data, vec![0, 5, 10, 21]);

    // Cells: notes, instrument/volume, both effect columns, OFF and sharp.
    let rows = &loaded.patterns[0][0].rows;
    assert_eq!(rows[0].note, Some(36));
    assert_eq!(rows[0].instrument, Some(0));
    assert_eq!(rows[0].volume, Some(15));
    assert_eq!(rows[0].effect_at(0), Some(Effect { kind: EFFECT_BPM, param: 150 }));
    assert_eq!(rows[0].effect_at(1), Some(Effect { kind: EFFECT_BREAK, param: 0 }));
    assert_eq!(rows[1].note, Some(NOTE_PAUSE));
    assert_eq!(rows[2].note, Some(37));
    assert_eq!(rows[3].effect_at(0), None);
    assert_eq!(rows[3].effect_at(1), Some(Effect { kind: 0x0A, param: 0x05 }));

    assert_eq!(loaded.orders, song.orders);

    // Musical names, and the documented empty-cell markers.
    assert!(text.contains("C-3"), "note 36 must be spelled C-3");
    assert!(text.contains("C#3"), "sharp note spelling");
    assert!(text.contains("OFF"), "note off spelling");
    assert!(text.contains("---"), "empty note field marker");
    assert!(text.contains(".."), "empty instrument/volume marker");
    assert!(text.contains("..."), "empty-cell marker");
}

#[test]
fn round_trip_stability() {
    // diff-friendly: save(load(save(x))) == save(x)
    let song = rich_song();
    let once = save_to_string(&song);
    let twice = save_to_string(&load_from_str(&once).expect("load"));
    assert_eq!(once, twice, "save(load(save(x))) != save(x)");
}

#[test]
fn tempo_mode_spellings() {
    for mode in [TempoMode::Legacy, TempoMode::Exact] {
        let mut song = rich_song();
        song.tempo_mode = mode;
        let text = save_to_string(&song);
        assert!(text.contains(mode.name()));
        assert_eq!(load_from_str(&text).unwrap().tempo_mode, mode);
    }
    // Reader accepts the shorthands and the pre-rename spelling.
    assert_eq!(TempoMode::from_name("Legacy"), Some(TempoMode::Legacy));
    assert_eq!(TempoMode::from_name("furnacecompat"), Some(TempoMode::Legacy));
    assert_eq!(TempoMode::from_name("EXACT"), Some(TempoMode::Exact));

    let mut song = rich_song();
    song.tempo_mode = TempoMode::Legacy;
    let text = save_to_string(&song).replace("tempo_mode Legacy", "tempo_mode furnacecompat");
    assert_eq!(load_from_str(&text).unwrap().tempo_mode, TempoMode::Legacy);
}

/// Assert a load error carries a line number and a message containing `needle`.
fn assert_err(text: &str, needle: &str) {
    let err = load_from_str(text).expect_err("expected an error");
    assert!(err.line >= 1, "error must carry a line number: {err}");
    assert!(
        err.message.contains(needle),
        "message {:?} should contain {:?}",
        err.message,
        needle
    );
}

#[test]
fn bad_magic_reports_line() {
    let text = save_to_string(&rich_song()).replacen("olitracker", "notolitracker", 1);
    let err = load_from_str(&text).expect_err("expected error");
    assert_eq!(err.line, 1);
    assert!(err.message.contains("bad magic"), "{}", err.message);
}

#[test]
fn newer_version_is_rejected() {
    let text = save_to_string(&rich_song()).replacen("olitracker 1", "olitracker 2", 1);
    let err = load_from_str(&text).expect_err("expected error");
    assert_eq!(err.line, 1);
    assert!(err.message.contains("version"), "{}", err.message);
    assert!(err.message.contains('2'), "{}", err.message);
}

#[test]
fn unknown_note_name_reports_line() {
    // Row 0 note C-3 -> bogus X-3 (only C-3 uses that spelling).
    let text = save_to_string(&rich_song()).replacen("C-3 ", "X-3 ", 1);
    assert_err(&text, "unknown note name");
}

#[test]
fn bad_instrument_index_reports_line() {
    // The unused instrument points at wavetable 5 (only 2 exist).
    let text = save_to_string(&rich_song()).replace("source wavetable 1", "source wavetable 5");
    assert_err(&text, "references wavetable 5");
}

#[test]
fn bad_order_index_reports_line() {
    let text = save_to_string(&rich_song()).replace("[orders]\n0 0 0", "[orders]\n0 9 0");
    assert_err(&text, "references pattern 9");
}

#[test]
fn truncated_file_reports_line() {
    let full = save_to_string(&rich_song());
    let cut = &full[..full.len() / 2];
    let err = load_from_str(cut).expect_err("truncated file must fail cleanly");
    assert!(err.line >= 1, "error must carry a line number: {err}");
    assert!(!err.message.is_empty());
}

#[test]
fn unknown_keys_and_sections_are_ignored() {
    let song = rich_song();
    let text = save_to_string(&song)
        .replacen("[song]\n", "[song]\nmystery_key 42\n", 1)
        .replace("[orders]\n", "[unknown_section]\nfoo bar\n[orders]\n");
    let loaded = load_from_str(&text).expect("unknown keys/sections must be ignored");
    assert_eq!(loaded.bpm, song.bpm);
    // Unknown data must not perturb the canonical re-save.
    assert_eq!(save_to_string(&loaded), save_to_string(&song));
}

#[test]
fn instrument_and_cell_bytes_are_hex_and_round_trip() {
    // Instrument volume 10 (0x0A), cell instrument 10 (0x0A), cell volume 15 (0x0F).
    let wave = square_wave();
    let ins = Instrument {
        name: "i".into(),
        source: InstrumentSource::Wavetable(0),
        volume: 10,
    };
    let mut p0 = Pattern::new(1);
    p0.rows[0].note = Some(36);
    p0.rows[0].instrument = Some(10);
    p0.rows[0].volume = Some(15);
    let song = Song {
        name: "hex".into(),
        author: String::new(),
        target: Target::Th3V03,
        bpm: 120,
        rows_per_beat: 4,
        tempo_mode: TempoMode::Legacy,
        pattern_length: 1,
        effect_columns: 1,
        instruments: vec![ins],
        wavetables: vec![wave],
        samples: Vec::new(),
        patterns: vec![vec![p0], vec![Pattern::new(1)], vec![Pattern::new(1)]],
        orders: vec![[0, 0, 0]],
        th3_v06: None,
        v06_raw: None,
    };
    let text = save_to_string(&song);
    assert!(text.contains("volume 0A"), "instrument volume must be hex:\n{text}");
    assert!(text.contains("C-3 0A 0F"), "cell ins/vol must be hex:\n{text}");
    let loaded = load_from_str(&text).expect("load");
    assert_eq!(loaded.instruments[0].volume, 10);
    assert_eq!(loaded.patterns[0][0].rows[0].instrument, Some(10));
    assert_eq!(loaded.patterns[0][0].rows[0].volume, Some(15));
}

#[test]
fn order_values_and_pattern_indices_are_hex_and_round_trip() {
    // 11 patterns on channel 0 so an order/pattern index of 10 (0x0A) is valid.
    let wave = square_wave();
    let ins = Instrument {
        name: "i".into(),
        source: InstrumentSource::Wavetable(0),
        volume: 15,
    };
    let mut ch0 = Vec::new();
    for _ in 0..11 {
        ch0.push(Pattern::new(1));
    }
    let song = Song {
        name: "hex2".into(),
        author: String::new(),
        target: Target::Th3V03,
        bpm: 120,
        rows_per_beat: 4,
        tempo_mode: TempoMode::Legacy,
        pattern_length: 1,
        effect_columns: 1,
        instruments: vec![ins],
        wavetables: vec![wave],
        samples: Vec::new(),
        patterns: vec![ch0, vec![Pattern::new(1)], vec![Pattern::new(1)]],
        orders: vec![[10, 0, 0]],
        th3_v06: None,
        v06_raw: None,
    };
    let text = save_to_string(&song);
    assert!(text.contains("[pattern 0 A]"), "pattern index must be hex:\n{text}");
    assert!(text.contains("\nA 0 0\n"), "order index must be hex:\n{text}");
    let loaded = load_from_str(&text).expect("load");
    assert_eq!(loaded.orders, vec![[10u8, 0, 0]]);
    assert_eq!(loaded.patterns[0].len(), 11);
}

#[test]
fn instrument_source_indices_are_hex_and_round_trip() {
    // 12 wavetables/samples so source index 11 (0x0B) needs a hex digit.
    let wavetables: Vec<Wavetable> = (0..12).map(|_| square_wave()).collect();
    let samples: Vec<Sample> = (0..12)
        .map(|k| Sample {
            name: format!("s{k}"),
            data: vec![0, 5],
            source: None,
            loop_start: None,
        })
        .collect();
    let ins_wave = Instrument {
        name: "w".into(),
        source: InstrumentSource::Wavetable(11),
        volume: 15,
    };
    let ins_sample = Instrument {
        name: "s".into(),
        source: InstrumentSource::Sample(11),
        volume: 15,
    };
    let song = Song {
        name: "hex3".into(),
        author: String::new(),
        target: Target::Th3V03,
        bpm: 120,
        rows_per_beat: 4,
        tempo_mode: TempoMode::Legacy,
        pattern_length: 1,
        effect_columns: 1,
        instruments: vec![ins_wave, ins_sample],
        wavetables,
        samples,
        patterns: vec![vec![Pattern::new(1)], vec![Pattern::new(1)], vec![Pattern::new(1)]],
        orders: vec![[0, 0, 0]],
        th3_v06: None,
        v06_raw: None,
    };
    let text = save_to_string(&song);
    assert!(text.contains("source wavetable B"), "wavetable index must be hex:\n{text}");
    assert!(text.contains("source sample B"), "sample index must be hex:\n{text}");
    let loaded = load_from_str(&text).expect("load");
    assert_eq!(loaded.instruments[0].source, InstrumentSource::Wavetable(11));
    assert_eq!(loaded.instruments[1].source, InstrumentSource::Sample(11));
}

/// Demo song mirroring `examples/export_demo_variants.rs` (square wavetable only).
fn demo_song(target: Target, tempo_mode: TempoMode) -> Song {
    let wave = square_wave();
    let ins = Instrument {
        name: "square".into(),
        source: InstrumentSource::Wavetable(0),
        volume: 15,
    };
    let mut p0 = Pattern::new(16);
    for (i, n) in [36u8, 40, 43, 48].iter().enumerate() {
        let r = &mut p0.rows[i * 4];
        r.note = Some(*n);
        r.instrument = Some(0);
        r.volume = Some(15);
    }
    let mut p1 = Pattern::new(16);
    p1.rows[0].note = Some(24);
    p1.rows[0].instrument = Some(0);
    let p2 = Pattern::new(16);
    Song {
        name: "demo".into(),
        author: String::new(),
        target,
        bpm: 120,
        rows_per_beat: 4,
        tempo_mode,
        pattern_length: 16,
        effect_columns: 1,
        instruments: vec![ins],
        wavetables: vec![wave],
        samples: Vec::new(),
        patterns: vec![vec![p0], vec![p1], vec![p2]],
        orders: vec![[0, 0, 0]],
        th3_v06: None,
        v06_raw: None,
    }
}

/// Demo song mirroring `examples/export_demo_v04_pcm.rs` (wavetable + PCM sample).
fn pcm_song(tempo_mode: TempoMode) -> Song {
    let wave = square_wave();
    let data: Vec<u8> = (0..48).map(|i| (i % 22) as u8).collect();
    let sample = Sample {
        name: "tone".into(),
        data,
        source: None,
        loop_start: None,
    };
    let wave_ins = Instrument {
        name: "square".into(),
        source: InstrumentSource::Wavetable(0),
        volume: 15,
    };
    let sample_ins = Instrument {
        name: "tone".into(),
        source: InstrumentSource::Sample(0),
        volume: 15,
    };
    let mut p0 = Pattern::new(16);
    for (i, n) in [36u8, 40, 43, 48].iter().enumerate() {
        let r = &mut p0.rows[i * 4];
        r.note = Some(*n);
        r.instrument = Some(0);
        r.volume = Some(15);
    }
    let mut p1 = Pattern::new(16);
    p1.rows[0].note = Some(24);
    p1.rows[0].instrument = Some(0);
    let mut p2 = Pattern::new(16);
    p2.rows[0].note = Some(36);
    p2.rows[0].instrument = Some(1);
    p2.rows[0].volume = Some(15);
    Song {
        name: "demo_pcm".into(),
        author: String::new(),
        target: Target::Th3V04,
        bpm: 120,
        rows_per_beat: 4,
        tempo_mode,
        pattern_length: 16,
        effect_columns: 1,
        instruments: vec![wave_ins, sample_ins],
        wavetables: vec![wave],
        samples: vec![sample],
        patterns: vec![vec![p0], vec![p1], vec![p2]],
        orders: vec![[0, 0, 0]],
        th3_v06: None,
        v06_raw: None,
    }
}

#[test]
fn export_of_loaded_song_matches_original_for_demos() {
    let mut demos = Vec::new();
    for target in [Target::Th3V03, Target::Th3V04, Target::Th3V05] {
        for mode in [TempoMode::Legacy, TempoMode::Exact] {
            demos.push(demo_song(target, mode));
        }
    }
    demos.push(pcm_song(TempoMode::Legacy));
    demos.push(pcm_song(TempoMode::Exact));

    for song in &demos {
        let original = th3::export(song).expect("export original");
        let text = save_to_string(song);
        let loaded = load_from_str(&text).expect("load");
        let reloaded = th3::export(&loaded).expect("export loaded");
        assert!(
            original == reloaded,
            "export changed after .olt round-trip (target {:?}, mode {:?})",
            song.target,
            song.tempo_mode
        );
    }
}

#[test]
fn v06_assets_round_trip_through_olt() {
    let mut song = Song::new(Target::Th3V06);
    song.name = "v06".into();
    song.set_pattern_length(4);
    song.orders = vec![[0, 0, 0]];
    let mut freq = [0u16; 97];
    for (i, v) in freq.iter_mut().enumerate() {
        *v = 100 + i as u16;
    }
    freq[96] = 0;
    let mut inc = [0u32; 97];
    for (i, v) in inc.iter_mut().enumerate() {
        *v = 0x0001_0000 + i as u32;
    }
    let mut row = [0u8; 22];
    for (i, v) in row.iter_mut().enumerate() {
        *v = i as u8;
    }
    let rec = olitracker_core::fx::Record {
        note: 48,
        ins: 0,
        vol: 0,
        fx_type: 2,
        fx_param: 4,
        repeat: 3,
    };
    let patterns = [vec![vec![rec]], vec![Vec::new()], vec![Vec::new()]];
    song.th3_v06 = Some(Th3V06Assets {
        freq,
        pcm_increments: inc,
        volume_rows: vec![row],
        patterns,
        play_lengths: vec![4],
        tempo: vec![(0, 60)],
    });
    song.v06_raw = Some(Arc::from(vec![0x54, 0x48, 0x33, 0x06, 0xDE, 0xAD]));

    let text = save_to_string(&song);
    assert!(text.contains("[th3_v06]"), "the raw tables must be persisted");
    assert!(
        !text.contains("raw "),
        "the raw 0x06 container bytes are in-memory only and must not be saved"
    );
    let loaded = load_from_str(&text).expect("reload the 0x06 project");
    assert_eq!(loaded.target, Target::Th3V06);
    assert_eq!(
        loaded.th3_v06, song.th3_v06,
        "imported 0x06 tables must survive Save/Open unchanged"
    );
    assert!(
        loaded.v06_raw.is_none(),
        "save/load drops the in-memory raw 0x06 payload"
    );
    assert_eq!(save_to_string(&loaded), text, "the saved text is stable");
}

#[test]
fn a_duplicate_disambiguated_name_round_trips_and_exports() {
    let mut song = Song::new(Target::Th3V03);
    song.name = "names".into();
    song.set_pattern_length(4);
    let points: Vec<u16> = (0..WAVE_LEN).map(|i| (i % 32) as u16).collect();
    let named = Wavetable::new("sine@31", WAVE_LEN, 31, points).expect("named wavetable");
    song.wavetables.push(named);
    song.instruments.push(Instrument {
        name: "sine inst".into(),
        source: InstrumentSource::Wavetable(1),
        volume: 15,
    });
    let row = &mut song.patterns[0][0].rows[0];
    row.note = Some(36);
    row.instrument = Some(1);

    let text = save_to_string(&song);
    assert!(text.contains("name sine@31"), "the @ name must be saved:\n{text}");
    assert!(text.contains("height 31"), "the folder height must be saved:\n{text}");
    let loaded = load_from_str(&text).expect("reload the song");
    assert_eq!(loaded.wavetables[1].name, "sine@31");
    assert_eq!(loaded.wavetables[1].height, 31);
    assert_eq!(save_to_string(&loaded), text, "the saved text is stable");

    // TH3 has no wavetable-name table, so the exporters never serialize the
    // name: every supported target must still export and re-import cleanly with
    // the `@` in the name.
    for target in [Target::Th3V03, Target::Th3V04, Target::Th3V05] {
        song.target = target;
        let bin = th3::export(&song).unwrap_or_else(|e| panic!("export {target:?}: {e}"));
        assert!(!bin.is_empty(), "export {target:?} produced no bytes");
        let imported = olitracker_core::import_th3::import(&bin)
            .unwrap_or_else(|e| panic!("import {target:?}: {e}"));
        assert_eq!(imported.song.target, target);
    }
}

