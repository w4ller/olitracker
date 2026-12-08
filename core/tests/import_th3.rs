//! TH3 importer tests.
//!
//! Ground truth is the exporter: every committed fixture must import back to a
//! song whose re-export is **byte-identical** to the file (the importer's own
//! self-check asserts the same thing, so a mismatch here is a real loss). The
//! only deliberate exception is the `TempoMode::Exact` snapshots, whose frozen
//! `samples_per_row` values have no Legacy BPM: they must import and re-export to
//! the matching Legacy file, differing from the input only inside the tempo table.
//!
//! Synthetic songs cover what the tiny demo does not: several orders, a shorter
//! order (break), a `0xF0` tempo change, a looped PCM sample and per-channel
//! wavetables on 0x05. Truncated and corrupted inputs must fail cleanly (or
//! import with warnings) and never panic.

use std::path::PathBuf;

use olitracker_core::import_th3::{self, RoundTrip};
use olitracker_core::song::*;
use olitracker_core::th3;

fn root() -> PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("core/ has a parent")
        .to_path_buf()
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(root().join(name)).unwrap_or_else(|e| panic!("read {name}: {e}"))
}

fn header_len(variant: u8) -> usize {
    match variant {
        0x04 => 15,
        0x05 => 12,
        _ => 14,
    }
}

fn tempo_events(bin: &[u8]) -> usize {
    match bin[3] {
        0x04 => u16::from_be_bytes([bin[13], bin[14]]) as usize,
        0x05 => u16::from_be_bytes([bin[10], bin[11]]) as usize,
        _ => u16::from_be_bytes([bin[12], bin[13]]) as usize,
    }
}

/// Exporter-written fixture plus the header facts the importer must report, so a
/// layout drift in the exporter fails here as well as in the round-trip bytes.
struct Case {
    name: &'static str,
    variant: u8,
    size: usize,
    volumes: usize,
    waves: usize,
    samples: usize,
}

const LEGACY_CASES: [Case; 4] = [
    Case {
        name: "demo_v03.bin",
        variant: 0x03,
        size: 345,
        volumes: 1,
        waves: 1,
        samples: 0,
    },
    Case {
        name: "demo_v04_legacy.bin",
        variant: 0x04,
        size: 370,
        volumes: 1,
        waves: 1,
        samples: 0,
    },
    Case {
        name: "demo_v04_pcm_legacy.bin",
        variant: 0x04,
        size: 444,
        volumes: 1,
        waves: 1,
        samples: 1,
    },
    Case {
        name: "demo_v05_legacy.bin",
        variant: 0x05,
        size: 821,
        volumes: 0,
        waves: 3,
        samples: 0,
    },
];


#[test]
fn legacy_fixtures_round_trip_byte_identically() {
    for case in &LEGACY_CASES {
        let bin = fixture(case.name);
        assert_eq!(bin.len(), case.size, "{}: fixture size", case.name);

        let imported = import_th3::import(&bin)
            .unwrap_or_else(|e| panic!("{}: import failed: {e}", case.name));
        let report = &imported.report;
        let s = &report.summary;

        assert_eq!(s.variant, case.variant, "{}: variant", case.name);
        assert_eq!(s.file_size, case.size, "{}: file size", case.name);
        assert_eq!(s.order_count, 1, "{}: orders", case.name);
        assert_eq!(s.pattern_count, [1, 1, 1], "{}: patterns", case.name);
        assert_eq!(s.used_notes, 6, "{}: used notes", case.name);
        assert_eq!(s.used_volumes, case.volumes, "{}: used volumes", case.name);
        assert_eq!(s.wavetable_blocks, case.waves, "{}: wavetables", case.name);
        assert_eq!(s.used_samples, case.samples, "{}: samples", case.name);
        assert_eq!(s.tempo_events, 1, "{}: tempo events", case.name);
        assert_eq!(s.pattern_length, 16, "{}: pattern length", case.name);
        assert_eq!(s.play_lengths, vec![16], "{}: play lengths", case.name);

        // The demo is a 120 BPM, 16-row, single-order song in every variant.
        let song = &imported.song;
        assert_eq!(song.bpm, 120, "{}: BPM", case.name);
        assert_eq!(song.tempo_mode, TempoMode::Legacy, "{}: tempo mode", case.name);
        assert_eq!(song.pattern_length, 16, "{}: song pattern length", case.name);
        assert_eq!(song.orders, vec![[0, 0, 0]], "{}: orders", case.name);
        assert_eq!(
            song.name,
            format!("imported 0x{:02X}", case.variant),
            "{}: song name",
            case.name
        );

        assert_eq!(
            report.round_trip,
            RoundTrip::Identical,
            "{}: self-check: {}",
            case.name,
            report.round_trip.describe()
        );
        let reexport = th3::export(song).expect("re-export");
        assert_eq!(
            reexport, bin,
            "{}: importing and re-exporting changed the bytes",
            case.name
        );

        // Only documented, format-inherent warnings are allowed here.
        for w in &report.warnings {
            assert!(
                !w.contains("differs") && !w.contains("dropped") && !w.contains("clamped"),
                "{}: unexpected loss on a lossless fixture: {w}",
                case.name
            );
        }
    }
}


#[test]
fn exact_fixtures_differ_only_in_the_tempo_table() {
    let pairs = [
        ("demo_v03_exact.bin", "demo_v03.bin"),
        ("demo_v04_exact.bin", "demo_v04_legacy.bin"),
        ("demo_v04_pcm_exact.bin", "demo_v04_pcm_legacy.bin"),
        ("demo_v05_exact.bin", "demo_v05_legacy.bin"),
    ];
    for (exact_name, legacy_name) in pairs {
        let exact = fixture(exact_name);
        let legacy = fixture(legacy_name);
        assert_eq!(exact.len(), legacy.len(), "{exact_name}: size differs");

        let imported = import_th3::import(&exact)
            .unwrap_or_else(|e| panic!("{exact_name}: import failed: {e}"));
        assert_eq!(
            imported.song.tempo_mode,
            TempoMode::Legacy,
            "{exact_name}: imports are always Legacy"
        );

        let table_start = header_len(exact[3]);
        let table_end = table_start + 4 * tempo_events(&exact);
        match &imported.report.round_trip {
            RoundTrip::Diff { offset, field, .. } => {
                assert!(
                    *offset >= table_start && *offset < table_end,
                    "{exact_name}: diff at byte {offset} ({field}) is outside the tempo table {table_start}..{table_end}"
                );
                assert!(
                    field.contains("tempo"),
                    "{exact_name}: byte {offset} should be labelled as the tempo table, got {field}"
                );
            }
            other => panic!(
                "{exact_name}: an Exact tempo table cannot be Legacy, self-check said {}",
                other.describe()
            ),
        }

        // The imported song is the Legacy song: re-exporting reproduces the
        // committed Legacy snapshot exactly.
        let reexport = th3::export(&imported.song).expect("re-export");
        assert_eq!(
            reexport, legacy,
            "{exact_name}: re-export should equal {legacy_name}"
        );
    }
}

#[test]
fn truncated_files_are_rejected() {
    for case in &LEGACY_CASES {
        let bin = fixture(case.name);
        for cut in 0..bin.len() {
            if let Ok(imported) = import_th3::import(&bin[..cut]) {
                panic!(
                    "{}: a {cut}-byte prefix was accepted ({})",
                    case.name,
                    imported.report.round_trip.describe()
                );
            }
        }
    }
}

#[test]
fn corrupt_bytes_never_panic() {
    // Single-byte corruption across the whole file, twice per byte. Import and
    // (when it succeeds) re-export must both stay panic-free; whether the result
    // is accepted is the importer's business.
    for case in &LEGACY_CASES {
        let bin = fixture(case.name);
        for i in 0..bin.len() {
            for patch in [0x00u8, 0xFF] {
                let mut bad = bin.clone();
                bad[i] = patch;
                if let Ok(imported) = import_th3::import(&bad) {
                    // Re-exporting a corrupt import must not panic either.
                    let _ = th3::export(&imported.song);
                    assert_eq!(
                        imported.report.summary.file_size,
                        bad.len(),
                        "{}: summary must describe the file it read",
                        case.name
                    );
                }
            }
        }
    }
}


// ---------------------------------------------------------------------------
// Synthetic songs: what the 16-row demo does not exercise.
// ---------------------------------------------------------------------------

/// Half-scale square wave, high first (`high`) or low first.
fn square(high: bool) -> Wavetable {
    let mut wave = [0u8; WAVE_LEN];
    if high {
        for w in wave.iter_mut().take(WAVE_LEN / 2) {
            *w = WAVE_MAX;
        }
    } else {
        for w in wave.iter_mut().skip(WAVE_LEN / 2) {
            *w = WAVE_MAX;
        }
    }
    Wavetable::standard("square", &wave)
}

fn wave_instrument(name: &str, index: usize) -> Instrument {
    Instrument {
        name: name.into(),
        source: InstrumentSource::Wavetable(index),
        volume: 15,
    }
}

fn base_song(
    target: Target,
    patterns: Vec<Vec<Pattern>>,
    orders: Vec<[u8; 3]>,
    length: usize,
) -> Song {
    Song {
        name: "synthetic".into(),
        author: String::new(),
        target,
        bpm: 120,
        rows_per_beat: 4,
        tempo_mode: TempoMode::Legacy,
        pattern_length: length,
        effect_columns: 1,
        instruments: Vec::new(),
        wavetables: Vec::new(),
        samples: Vec::new(),
        patterns,
        orders,
    }
}

fn put_note(pattern: &mut Pattern, row: usize, note: u8, ins: u8, vol: Option<u8>) {
    let cell = &mut pattern.rows[row];
    cell.note = Some(note);
    cell.instrument = Some(ins);
    cell.volume = vol;
}

fn put_break(pattern: &mut Pattern, row: usize) {
    pattern.rows[row].set_effect(0, Some(Effect { kind: EFFECT_BREAK, param: 0 }));
}

fn round_trip_or_panic(name: &str, song: &Song) -> Vec<u8> {
    let bin = th3::export(song).unwrap_or_else(|e| panic!("{name}: export failed: {e}"));
    let imported =
        import_th3::import(&bin).unwrap_or_else(|e| panic!("{name}: import failed: {e}"));
    assert_eq!(
        imported.report.round_trip,
        RoundTrip::Identical,
        "{name}: self-check: {}",
        imported.report.round_trip.describe()
    );
    let reexport = th3::export(&imported.song).expect("re-export");
    assert_eq!(reexport, bin, "{name}: re-export is not byte-identical");
    bin
}

#[test]
fn multi_order_song_with_a_shorter_order_round_trips() {
    let mut ch0_a = Pattern::new(16);
    for r in [0usize, 4, 8, 12] {
        put_note(&mut ch0_a, r, 36 + r as u8, 0, Some(15));
    }
    // Second order: own pattern on channel 0, break after 8 rows.
    let mut ch0_b = Pattern::new(16);
    put_note(&mut ch0_b, 0, 48, 1, Some(10));
    put_note(&mut ch0_b, 7, 50, 1, Some(10));
    put_break(&mut ch0_b, 7);

    let mut ch1 = Pattern::new(16);
    put_note(&mut ch1, 0, 24, 0, None);
    let ch2 = Pattern::new(16);

    let mut song = base_song(
        Target::Th3V03,
        vec![vec![ch0_a, ch0_b], vec![ch1], vec![ch2]],
        vec![[0, 0, 0], [1, 0, 0]],
        16,
    );
    song.wavetables = vec![square(true), square(false)];
    song.instruments = vec![wave_instrument("hi", 0), wave_instrument("lo", 1)];

    let bin = round_trip_or_panic("multi-order", &song);
    let imported = import_th3::import(&bin).expect("import");
    assert_eq!(imported.report.summary.order_count, 2);
    assert_eq!(imported.report.summary.pattern_count, [2, 1, 1]);
    assert_eq!(imported.report.summary.play_lengths, vec![16, 8]);
    // The break survives as a break, not by shortening the whole song.
    assert_eq!(imported.song.pattern_length, 16);
}

#[test]
fn tempo_change_round_trips_as_an_f0_effect() {
    let mut ch0 = Pattern::new(16);
    put_note(&mut ch0, 0, 36, 0, Some(15));
    put_note(&mut ch0, 4, 38, 0, Some(15));
    ch0.rows[4].set_effect(0, Some(Effect { kind: EFFECT_BPM, param: 60 }));

    let mut song = base_song(
        Target::Th3V03,
        vec![vec![ch0], vec![Pattern::new(16)], vec![Pattern::new(16)]],
        vec![[0, 0, 0]],
        16,
    );
    song.wavetables = vec![square(true)];
    song.instruments = vec![wave_instrument("square", 0)];

    let bin = th3::export(&song).expect("export");
    assert_eq!(
        tempo_events(&bin),
        2,
        "a 0xF0 on channel 0 must add a tempo event"
    );

    let imported = import_th3::import(&bin).expect("import");
    assert_eq!(imported.report.summary.tempo_events, 2);
    assert_eq!(imported.song.bpm, 120, "event 0 is the song BPM");
    assert_eq!(
        imported.report.round_trip,
        RoundTrip::Identical,
        "self-check: {}",
        imported.report.round_trip.describe()
    );
    assert_eq!(th3::export(&imported.song).expect("re-export"), bin);
    // The change is back on channel 0 of the first order, at the same row.
    let effect = imported.song.patterns[0][0].rows[4].primary_effect();
    assert_eq!(effect, Some(Effect { kind: EFFECT_BPM, param: 60 }));
}


#[test]
fn pcm_sample_with_loop_round_trips() {
    // Channel 0 must actually play the wavetable instrument, otherwise the
    // exporter (correctly) leaves the unused wavetable out of the file.
    let mut ch0 = Pattern::new(16);
    put_note(&mut ch0, 0, 36, 0, Some(15));
    let mut ch2 = Pattern::new(16);
    put_note(&mut ch2, 0, 51, 1, Some(15)); // instrument 1 = the PCM sample
    put_note(&mut ch2, 8, NOTE_PAUSE, 1, None); // note off

    let mut song = base_song(
        Target::Th3V04,
        vec![vec![ch0], vec![Pattern::new(16)], vec![ch2]],
        vec![[0, 0, 0]],
        16,
    );
    song.wavetables = vec![square(true)];
    song.instruments = vec![
        wave_instrument("square", 0),
        Instrument {
            name: "pcm".into(),
            source: InstrumentSource::Sample(0),
            volume: 15,
        },
    ];
    song.samples = vec![Sample {
        name: "pcm".into(),
        data: (0..64).map(|i| (i % 21) as u8).collect(),
        source: None,
        loop_start: Some(8),
    }];

    let bin = round_trip_or_panic("pcm", &song);
    let imported = import_th3::import(&bin).expect("import");
    assert_eq!(imported.report.summary.used_samples, 1);
    assert_eq!(imported.report.summary.wavetable_blocks, 1);
    assert_eq!(imported.song.samples.len(), 1);
    assert_eq!(imported.song.samples[0].data.len(), 64);
    assert_eq!(imported.song.samples[0].loop_start, Some(8));
    // The importer cannot restore the full-resolution source, only the DAC data.
    assert!(imported.song.samples[0].source.is_none());
}

#[test]
fn v05_per_channel_wavetables_round_trip() {
    let mut ch0 = Pattern::new(16);
    put_note(&mut ch0, 0, 36, 0, None);
    put_note(&mut ch0, 8, 43, 0, None);
    let mut ch1 = Pattern::new(16);
    put_note(&mut ch1, 0, 48, 1, None);
    let mut ch2 = Pattern::new(16);
    // 0x05 only stores one wavetable per channel: the first instrument played on
    // it, wherever in the order it sits.
    put_note(&mut ch2, 4, 60, 2, None);

    let mut ramp = [0u8; WAVE_LEN];
    for (i, p) in ramp.iter_mut().enumerate() {
        *p = (i / 12) as u8 % (WAVE_MAX + 1);
    }

    let mut song = base_song(
        Target::Th3V05,
        vec![vec![ch0], vec![ch1], vec![ch2]],
        vec![[0, 0, 0]],
        16,
    );
    song.wavetables = vec![square(true), square(false), Wavetable::standard("ramp", &ramp)];
    song.instruments = vec![
        wave_instrument("a", 0),
        wave_instrument("b", 1),
        wave_instrument("c", 2),
    ];

    let bin = round_trip_or_panic("v05", &song);
    let imported = import_th3::import(&bin).expect("import");
    assert_eq!(imported.report.summary.wavetable_blocks, 3);
    assert_eq!(imported.song.wavetables.len(), 3);
}

#[test]
fn pattern_length_shrinks_to_the_longest_play_length() {
    // A single order that breaks after 8 rows stores only 8 rows per pattern: the
    // model rows past the break are not in the file and cannot come back.
    let mut ch0 = Pattern::new(16);
    put_note(&mut ch0, 0, 36, 0, Some(15));
    put_note(&mut ch0, 7, 40, 0, Some(15));
    put_break(&mut ch0, 7);

    let mut song = base_song(
        Target::Th3V03,
        vec![vec![ch0], vec![Pattern::new(16)], vec![Pattern::new(16)]],
        vec![[0, 0, 0]],
        16,
    );
    song.wavetables = vec![square(true)];
    song.instruments = vec![wave_instrument("square", 0)];

    let bin = round_trip_or_panic("short-order", &song);
    let imported = import_th3::import(&bin).expect("import");
    assert_eq!(imported.report.summary.play_lengths, vec![8]);
    assert_eq!(imported.song.pattern_length, 8);
    assert_eq!(th3::export(&imported.song).expect("re-export"), bin);
}

#[test]
fn import_file_names_the_song_after_the_file() {
    let bin = fixture("demo_v03.bin");
    let dir = std::env::temp_dir().join(format!("olitracker-import-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("my tune.bin");
    std::fs::write(&path, &bin).expect("write fixture copy");

    let imported = import_th3::import_file(&path).expect("import_file");
    assert_eq!(imported.song.name, "my tune");
    let _ = std::fs::remove_dir_all(&dir);

    let missing = import_th3::import_file(&path);
    assert!(missing.is_err(), "a missing file must be an error");
}

#[test]
fn import_report_text_is_informative() {
    let bin = fixture("demo_v03.bin");
    let imported = import_th3::import(&bin).expect("import");
    let text = imported.report.text();
    assert!(text.contains("TH3 0x03"), "{text}");
    assert!(text.contains("Self-check:"), "{text}");
    assert!(text.contains("byte-identical"), "{text}");
    assert!(!imported.report.has_warnings() || text.contains("warning(s)"), "{text}");
}
