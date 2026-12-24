//! TH3 importer tests.
//!
//! Ground truth is the exporter: every committed fixture must import back to a
//! song whose re-export is **byte-identical** to the file (the importer's own
//! self-check asserts the same thing, so a mismatch here is a real loss). The
//! only deliberate exceptions are the `TempoMode::Exact` snapshots, whose frozen
//! `samples_per_row` values have no Legacy BPM (they must import and re-export to
//! the matching Legacy file, differing from the input only inside the tempo table),
//! and a legacy volume curve, which the exporter always normalizes to the canonical
//! rows (differences confined to the volume table are reported as `Normalized`).
//!
//! Synthetic songs cover what the tiny demo does not: several orders, a shorter
//! order (break), a `0xF0` tempo change, a looped PCM sample and per-channel
//! wavetables on 0x05. Volumes are **sticky**: the file repeats the running level
//! on every record and the imported song keeps only the changes (initial state 15
//! is never written, a shared pattern keeps its first play's cells). Truncated and
//! corrupted inputs must fail cleanly (or import with warnings) and never panic.

use std::path::PathBuf;

use olitracker_core::import_th3::{self, RoundTrip};
use olitracker_core::song::*;
use olitracker_core::th3;
use olitracker_core::volume::{VOLUME_TABLE, WAVE_VALUES};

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
        th3_v06: None,
        v06_raw: None,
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
        // No volume: level 15 is the sticky default the channel starts on, so
        // the importer never writes it back into the cells.
        put_note(&mut ch0_a, r, 36 + r as u8, 0, None);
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
    // The report identifies the file, not just the song: the label keeps the
    // extension and the digest matches the bytes (checked against sha256sum).
    assert_eq!(imported.report.file_name, "my tune.bin");
    assert_eq!(
        imported.report.file_sha256,
        "00a4598cc7a5afeaf2ab5e79ebc8703d2e13a42631d50eebcc1e4917e64e0557",
        "demo_v03.bin's SHA-256"
    );
    // The same bytes imported from memory carry the same digest, so a preview and
    // a hardware run can be proven to use one file.
    let memory = import_th3::import(&bin).expect("import");
    assert_eq!(memory.report.file_sha256, imported.report.file_sha256);
    assert_eq!(memory.report.file_name, "(in-memory)");
    assert!(
        imported.song.v06_raw.is_none() && memory.song.v06_raw.is_none(),
        "only 0x06 imports retain raw container bytes"
    );
    assert_eq!(
        memory.report.summary.samples_per_row,
        imported.report.summary.samples_per_row
    );
    assert!(imported.report.summary.samples_per_row.is_some());
    let _ = std::fs::remove_dir_all(&dir);

    let missing = import_th3::import_file(&path);
    assert!(missing.is_err(), "a missing file must be an error");
}

#[test]
fn import_report_text_is_informative() {
    let bin = fixture("demo_v03.bin");
    let imported = import_th3::import(&bin).expect("import");
    let text = imported.report.text();
    assert!(text.starts_with("File: (in-memory)\nSHA-256: "), "{text}");
    assert!(text.contains("00a4598cc7a5afeaf"), "{text}");
    assert!(text.contains("samples/row: "), "{text}");
    assert!(text.contains("TH3 0x03"), "{text}");
    assert!(text.contains("Self-check:"), "{text}");
    assert!(text.contains("byte-identical"), "{text}");
    assert!(!imported.report.has_warnings() || text.contains("warning(s)"), "{text}");
}

// ---------------------------------------------------------------------------
// Legacy volume tables: the original olitracker3v wrote a slightly different
// curve, so a stored block does not match any canonical row exactly.
// ---------------------------------------------------------------------------

/// 0x03 song that plays `levels[i]` at row `i * 8` on channel 0.
fn volume_song(levels: &[u8]) -> Song {
    let mut ch0 = Pattern::new(16);
    for (i, &level) in levels.iter().enumerate() {
        put_note(&mut ch0, i * 8, 36 + (i as u8) * 2, 0, Some(level));
    }
    let mut song = base_song(
        Target::Th3V03,
        vec![vec![ch0], vec![Pattern::new(16)], vec![Pattern::new(16)]],
        vec![[0, 0, 0]],
        16,
    );
    song.wavetables = vec![square(true)];
    song.instruments = vec![wave_instrument("square", 0)];
    song
}

/// Start of the 22-byte volume table in a 0x03 export (exporter output ends there).
fn volume_table_offset(bin: &[u8]) -> usize {
    let used = bin[10] as usize; // used-volume count for 0x03
    assert!(used > 0, "0x03 always stores at least one volume block");
    bin.len() - used * WAVE_VALUES
}

/// The legacy curve the original olitracker3v wrote for its ~level-10 block: its
/// nearest canonical row is `VOLUME_TABLE[10]`, but it does not match it exactly.
const LEGACY_NEAR_10: [u8; WAVE_VALUES] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 5, 5, 6, 6, 7, 7, 8,
];

#[test]
fn legacy_volume_curve_is_normalized_to_the_nearest_level() {
    let song = volume_song(&[10]);
    let mut bin = th3::export(&song).expect("export");
    assert_eq!(
        bin[10], 2,
        "level 10 plus the always-stored level 15"
    );

    // Replace the canonical row with the legacy curve that is closest to level 10.
    let vt = volume_table_offset(&bin);
    bin[vt..vt + WAVE_VALUES].copy_from_slice(&LEGACY_NEAR_10);

    let imported = import_th3::import(&bin).expect("import");
    // The non-canonical block maps to the nearest level, so the cell keeps 10.
    assert_eq!(imported.song.patterns[0][0].rows[0].volume, Some(10));

    // Only the volume table differs, and it is reported as normalization.
    match imported.report.round_trip {
        RoundTrip::Normalized { bytes, blocks } => {
            assert_eq!(blocks, 1, "exactly one volume block changed");
            assert_eq!(bytes, 5, "the legacy curve differs from row 10 at 5 bytes");
        }
        other => panic!("expected a normalization, got {}", other.describe()),
    }
    // The warning explains the mapping and the normalization.
    assert!(
        imported
            .report
            .warnings
            .iter()
            .any(|w| w.contains("nearest level 10") && w.contains("normalized")),
        "{:?}",
        imported.report.warnings
    );
    // The report text carries the normalization as an info line.
    let text = imported.report.text();
    assert!(
        text.contains("normalized") && text.contains("intentionally differ"),
        "{text}"
    );

    // The re-export writes the canonical row, whatever the input held.
    let reexport = th3::export(&imported.song).expect("re-export");
    assert_eq!(&reexport[vt..vt + WAVE_VALUES], &VOLUME_TABLE[10][..]);
    assert_ne!(&reexport[vt..vt + WAVE_VALUES], &LEGACY_NEAR_10[..]);
}

#[test]
fn colliding_volume_blocks_are_kept_distinct() {
    // Two different blocks that both match canonical level 10 must not merge in
    // the song: the second one takes the nearest free level.
    let song = volume_song(&[10, 14]);
    let mut bin = th3::export(&song).expect("export");
    assert_eq!(bin[10], 3, "two played levels plus the always-stored 15");

    // Overwrite the level-14 block with the level-10 row so the two collide.
    let vt = volume_table_offset(&bin);
    let canonical10 = VOLUME_TABLE[10];
    bin[vt + WAVE_VALUES..vt + 2 * WAVE_VALUES].copy_from_slice(&canonical10);

    let imported = import_th3::import(&bin).expect("import");
    let rows = &imported.song.patterns[0][0].rows;
    assert_eq!(rows[0].volume, Some(10), "the exact block keeps level 10");
    assert_eq!(
        rows[8].volume,
        Some(11),
        "the colliding block takes the nearest free level (11), not 10"
    );
    assert_ne!(rows[0].volume, rows[8].volume, "the two cells stay distinct");

    // The collision is explained in a warning.
    assert!(
        imported
            .report
            .warnings
            .iter()
            .any(|w| w.contains("share level 10") && w.contains("level 11")),
        "{:?}",
        imported.report.warnings
    );
    // Still only the volume table differs from the file.
    match imported.report.round_trip {
        RoundTrip::Normalized { blocks, .. } => assert_eq!(blocks, 1, "one block rewritten"),
        other => panic!("expected a normalization, got {}", other.describe()),
    }
}

// ---------------------------------------------------------------------------
// Sticky volumes: every TH3 record carries the running level, so a legacy file
// repeats it on almost every row. The model keeps only the changes.
// ---------------------------------------------------------------------------

/// A 0x03 song with one square wavetable, the shape every test below needs.
fn volume_song_3ch(
    patterns: Vec<Vec<Pattern>>,
    orders: Vec<[u8; 3]>,
) -> Song {
    let mut song = base_song(Target::Th3V03, patterns, orders, 16);
    song.wavetables = vec![square(true)];
    song.instruments = vec![wave_instrument("square", 0)];
    song
}

#[test]
fn a_song_without_volume_changes_keeps_every_cell_empty() {
    let mut ch0 = Pattern::new(16);
    put_note(&mut ch0, 0, 36, 0, None);
    put_note(&mut ch0, 8, 40, 0, None);
    let mut ch1 = Pattern::new(16);
    put_note(&mut ch1, 4, 48, 0, None);

    let song = volume_song_3ch(
        vec![vec![ch0], vec![ch1], vec![Pattern::new(16)]],
        vec![[0, 0, 0]],
    );

    // The file repeats level 15 on every row; the model writes none of them.
    let bin = round_trip_or_panic("no-volumes", &song);
    let imported = import_th3::import(&bin).expect("import");
    for (ch, pats) in imported.song.patterns.iter().enumerate() {
        for (pi, pat) in pats.iter().enumerate() {
            for (row, cell) in pat.rows.iter().enumerate() {
                assert_eq!(cell.volume, None, "channel {ch} pattern {pi} row {row}");
            }
        }
    }
}

#[test]
fn a_repeated_volume_is_written_once() {
    let mut ch0 = Pattern::new(16);
    for r in [0usize, 4, 8, 12] {
        put_note(&mut ch0, r, 36 + r as u8, 0, Some(10));
    }
    let song = volume_song_3ch(
        vec![vec![ch0], vec![Pattern::new(16)], vec![Pattern::new(16)]],
        vec![[0, 0, 0]],
    );

    let bin = round_trip_or_panic("repeated-volume", &song);
    let imported = import_th3::import(&bin).expect("import");
    let rows = &imported.song.patterns[0][0].rows;
    assert_eq!(
        rows[0].volume,
        Some(10),
        "the level is written where the channel takes it"
    );
    for r in [4usize, 8, 12] {
        assert_eq!(rows[r].volume, None, "row {r} only repeats level 10");
    }
}

#[test]
fn a_volume_change_across_orders_is_written() {
    let mut first = Pattern::new(16);
    put_note(&mut first, 0, 36, 0, Some(10));
    put_note(&mut first, 8, 40, 0, Some(10));
    let mut second = Pattern::new(16);
    put_note(&mut second, 0, 43, 0, Some(8));

    let song = volume_song_3ch(
        vec![
            vec![first, second],
            vec![Pattern::new(16)],
            vec![Pattern::new(16)],
        ],
        vec![[0, 0, 0], [1, 0, 0]],
    );

    let bin = round_trip_or_panic("volume-across-orders", &song);
    let imported = import_th3::import(&bin).expect("import");
    let first = &imported.song.patterns[0][0].rows;
    assert_eq!(first[0].volume, Some(10), "the first order sets the level");
    assert_eq!(first[8].volume, None, "row 8 repeats level 10");
    let second = &imported.song.patterns[0][1].rows;
    assert_eq!(
        second[0].volume,
        Some(8),
        "the next order starts on a different level, so it is written"
    );
}

#[test]
fn a_shared_pattern_keeps_only_its_first_occurrence() {
    // Pattern 0 is played by orders 0 and 2, with pattern 1 dropping the channel
    // to 8 in between, so the second play of pattern 0 starts on a different
    // level than the first. The pattern is stored once: it keeps the cell its
    // first play needed and gets no compensating volume for the second one.
    let mut shared = Pattern::new(16);
    put_note(&mut shared, 0, 36, 0, Some(10));
    let mut quieter = Pattern::new(16);
    put_note(&mut quieter, 0, 40, 0, Some(8));

    let song = volume_song_3ch(
        vec![
            vec![shared, quieter],
            vec![Pattern::new(16)],
            vec![Pattern::new(16)],
        ],
        vec![[0, 0, 0], [1, 0, 0], [0, 0, 0]],
    );

    let bin = round_trip_or_panic("shared-pattern", &song);
    let imported = import_th3::import(&bin).expect("import");
    let rows = &imported.song.patterns[0][0].rows;
    let written: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, cell)| cell.volume.is_some())
        .map(|(row, _)| row)
        .collect();
    assert_eq!(written, vec![0], "a single cell, from the first play only");
    assert_eq!(
        rows[0].volume,
        Some(10),
        "the level the first play needed, not the second entry level"
    );
    assert_eq!(imported.song.patterns[0][1].rows[0].volume, Some(8));
}

// ---------------------------------------------------------------------------
// Volume-only record starts: a wavetable record always stores the running note,
// so "only the volume changed on this row" and "the note already playing is
// retriggered" are the same bytes. Between them, "only the volume changed" means
// "restart the wavetable" - both players clear the phase on a record start - so
// the waves come out exactly as the file plays.
// ---------------------------------------------------------------------------

#[test]
fn volume_only_record_starts_are_reported() {
    let mut ch0 = Pattern::new(16);
    put_note(&mut ch0, 0, 36, 0, Some(12)); // starts on level 12
    put_note(&mut ch0, 4, 36, 0, Some(8)); // same note, only the level moves
    put_note(&mut ch0, 8, 40, 0, Some(8)); // a real note change, not counted
    let song = volume_song_3ch(
        vec![vec![ch0], vec![Pattern::new(16)], vec![Pattern::new(16)]],
        vec![[0, 0, 0]],
    );

    let bin = round_trip_or_panic("volume-only", &song);
    let imported = import_th3::import(&bin).expect("import");
    let rows = &imported.song.patterns[0][0].rows;
    // The note is written on the volume change: the player retriggers there.
    assert_eq!(rows[0].volume, Some(12));
    assert_eq!(rows[4].note, Some(36));
    assert_eq!(rows[4].volume, Some(8));

    let infos = &imported.report.infos;
    assert_eq!(infos.len(), 1, "{infos:?}");
    assert!(
        infos[0].contains("1 record start(s) change only the volume"),
        "{infos:?}"
    );
    assert!(infos[0].contains("retrigger the note there"), "{infos:?}");

    // An info, not a loss: the re-export is still byte-identical and the count is
    // not listed among the warnings.
    assert_eq!(imported.report.round_trip, RoundTrip::Identical);
    assert!(
        !imported
            .report
            .warnings
            .iter()
            .any(|w| w.contains("change only the volume")),
        "{:?}",
        imported.report.warnings
    );
    let text = imported.report.text();
    assert!(
        text.contains("1 info(s):") && text.contains("change only the volume"),
        "{text}"
    );
}

#[test]
fn volume_only_starts_are_not_reported_where_the_file_says_it() {
    // Every record of the demo changes the note, so nothing is ambiguous.
    let demo = import_th3::import(&fixture("demo_v03.bin")).expect("import demo");
    assert!(demo.report.infos.is_empty(), "{:?}", demo.report.infos);

    // 0x05 has no volume byte at all: a volume-only row cannot exist.
    let simple = import_th3::import(&fixture("demo_v05_legacy.bin")).expect("import 0x05");
    assert!(simple.report.infos.is_empty(), "{:?}", simple.report.infos);

    // 0x04 channel 2 stores 0xFF for "keep the note" and the player jumps before
    // the trigger path, so a volume-only record there does not retrigger: the row
    // imports with a volume and no note, and there is nothing to report.
    let mut ch0 = Pattern::new(16);
    put_note(&mut ch0, 0, 36, 0, None);
    let mut ch2 = Pattern::new(16);
    put_note(&mut ch2, 0, 51, 1, None); // shared wavetable 1, default level
    ch2.rows[8].volume = Some(8); // volume only: no note, no instrument
    let mut song = base_song(
        Target::Th3V04,
        vec![vec![ch0], vec![Pattern::new(16)], vec![ch2]],
        vec![[0, 0, 0]],
        16,
    );
    song.wavetables = vec![square(true), square(false)];
    song.instruments = vec![wave_instrument("a", 0), wave_instrument("b", 1)];

    let bin = round_trip_or_panic("volume-only-ch2", &song);
    let imported = import_th3::import(&bin).expect("import");
    let rows = &imported.song.patterns[2][0].rows;
    assert_eq!(rows[8].note, None, "0xFF keeps the note: no cell");
    assert_eq!(rows[8].volume, Some(8), "the level is imported anyway");
    assert!(
        imported.report.infos.is_empty(),
        "channel 2 does not retrigger on a volume-only record: {:?}",
        imported.report.infos
    );
}

// ---------------------------------------------------------------------------
// The default level is always stored: the rows before the first volume cell
// repeat level 15, so the used-volume table must index that block (and a file
// that does not store it is reported, never silently misread).
// ---------------------------------------------------------------------------

/// `(dataOffset, recordCount)` of channel `ch` pattern 0 in a 0x03 export, for the
/// one-pattern-per-channel songs these tests build.
fn pattern0_entry(bin: &[u8], ch: usize) -> (usize, usize) {
    assert_eq!(bin[3], 0x03, "not a 0x03 file");
    let orders = u16::from_be_bytes([bin[4], bin[5]]) as usize;
    let tempo = u16::from_be_bytes([bin[12], bin[13]]) as usize;
    let dir = 14 + tempo * 4 + orders * 4;
    let base = dir + ch * 3;
    (
        u16::from_be_bytes([bin[base], bin[base + 1]]) as usize,
        bin[base + 2] as usize,
    )
}

#[test]
fn the_default_level_is_always_stored() {
    // Row 0 plays a note and writes no volume, so its record repeats level 15;
    // row 8 drops to level 8.
    let mut ch0 = Pattern::new(16);
    put_note(&mut ch0, 0, 36, 0, None);
    put_note(&mut ch0, 8, 40, 0, Some(8));
    let song = volume_song_3ch(
        vec![vec![ch0], vec![Pattern::new(16)], vec![Pattern::new(16)]],
        vec![[0, 0, 0]],
    );

    let bin = th3::export(&song).expect("export");
    // Two blocks, ascending: the played level 8 and the always-stored 15.
    assert_eq!(bin[10], 2, "level 8 plus the forced level 15");
    let vt = volume_table_offset(&bin);
    assert_eq!(&bin[vt..vt + WAVE_VALUES], &VOLUME_TABLE[8][..]);
    assert_eq!(
        &bin[vt + WAVE_VALUES..vt + 2 * WAVE_VALUES],
        &VOLUME_TABLE[15][..]
    );

    // Row 0's record indexes level 15, not whatever sorts first in the table.
    let (data, records) = pattern0_entry(&bin, 0);
    assert_eq!(records, 2, "row 0 and row 8 open a record each");
    assert_eq!(bin[data], 0, "used notes are 36, 40, 96: note 36 is index 0");
    assert_eq!(bin[data + 1], 0, "instrument 0");
    assert_eq!(
        bin[data + 2],
        1,
        "volume index 1 is level 15, not index 0 (level 8)"
    );
    assert_eq!(bin[data + 3], 7, "the row-0 record covers rows 0..8");

    // The import keeps row 0 on the default and the round trip stays exact.
    let imported = import_th3::import(&bin).expect("import");
    let rows = &imported.song.patterns[0][0].rows;
    assert_eq!(rows[0].volume, None, "level 15 is never written");
    assert_eq!(rows[8].volume, Some(8));
    assert_eq!(imported.report.round_trip, RoundTrip::Identical);
    assert_eq!(th3::export(&imported.song).expect("re-export"), bin);

    // A file that does not store level 15 at all (an older writer) cannot be
    // reproduced: the block is added on export, so the self-check says so
    // instead of reading a later level silently.
    let mut legacy = bin.clone();
    legacy[10] = 1;
    legacy.truncate(legacy.len() - WAVE_VALUES);
    let imported = import_th3::import(&legacy).expect("import legacy");
    assert!(
        imported
            .report
            .warnings
            .iter()
            .any(|w| w.contains("volume table does not store level(s) 15")),
        "{:?}",
        imported.report.warnings
    );
    assert!(
        !imported.report.round_trip.is_identical(),
        "adding the missing block changes the bytes: {}",
        imported.report.round_trip.describe()
    );
}


// ---------------------------------------------------------------------------
// Variant 0x06: read-only import, raw tables preserved verbatim.
// ---------------------------------------------------------------------------

/// Minimal valid TH3 0x06 file: one order, one 4-row RLE record per channel,
/// one wavetable, one 4-byte one-shot sample.
fn minimal_v06() -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"TH3\x06");
    out.extend_from_slice(&1u16.to_be_bytes()); // order count
    out.extend_from_slice(&[1u8, 1, 1]); // pattern counts
    out.push(97); // N (fixed)
    out.push(1); // V
    out.push(1); // I
    out.push(1); // S
    out.extend_from_slice(&1u16.to_be_bytes()); // tempo events
    out.extend_from_slice(&0u16.to_be_bytes()); // event row
    out.extend_from_slice(&60u16.to_be_bytes()); // samples/row
    out.extend_from_slice(&[0, 0, 0, 4]); // order: patterns + playLength
    let dir_off = out.len();
    out.extend_from_slice(&[0u8; 9]); // directory placeholders
    let recs: [[u8; 6]; 3] = [
        [48, 0, 0, 0, 0, 3],    // ch0: note 48, hold 4 rows
        [96, 0, 0, 0, 0, 3],    // ch1: pause
        [48, 0x80, 0, 0, 0, 3], // ch2: wavetable 0 (bit 7 set)
    ];
    for (i, r) in recs.iter().enumerate() {
        let off = out.len();
        out[dir_off + i * 3] = (off >> 8) as u8;
        out[dir_off + i * 3 + 1] = off as u8;
        out[dir_off + i * 3 + 2] = 1; // one physical record
        out.extend_from_slice(r);
    }
    for j in 0..256u16 {
        out.push((j % 21) as u8); // one 256-byte wavetable
    }
    for k in 0..97u16 {
        let f = if k == 96 { 0 } else { 0x0100 + k * 0x0101 };
        out.extend_from_slice(&f.to_be_bytes());
    }
    for k in 0..97u32 {
        let inc = 0x0001_0000u32.wrapping_add(k);
        out.extend_from_slice(&((inc & 0xFFFF) as u16).to_be_bytes());
        out.extend_from_slice(&((inc >> 16) as u16).to_be_bytes());
    }
    for j in 0..22u8 {
        out.push(j.min(21)); // one 22-byte volume row
    }
    out.extend_from_slice(&0u16.to_be_bytes()); // sample offset
    out.extend_from_slice(&4u16.to_be_bytes()); // sample length
    out.extend_from_slice(&0xFFFFu16.to_be_bytes()); // one-shot
    out.extend_from_slice(&[10, 11, 12, 13]);
    out
}

#[test]
fn v06_imports_tables_verbatim_and_refuses_export() {
    let bin = minimal_v06();
    let imported = import_th3::import(&bin).expect("import 0x06");
    let song = &imported.song;
    assert_eq!(song.target, Target::Th3V06);
    assert!(
        matches!(imported.report.round_trip, RoundTrip::Unreproducible(_)),
        "imported 0x06 tables are verbatim: {}",
        imported.report.round_trip.describe()
    );
    assert!(
        th3::export(song).is_err(),
        "imported 0x06 tables are kept verbatim and must not be re-exported"
    );

    assert_eq!(
        song.v06_raw.as_deref(),
        Some(bin.as_slice()),
        "0x06 import must retain the exact container bytes in memory"
    );
    let assets = song.th3_v06.as_ref().expect("raw 0x06 tables");
    assert_eq!(assets.freq[48], 0x0100 + 48 * 0x0101);
    assert_eq!(assets.freq[96], 0, "pause slot");
    assert_eq!(assets.pcm_increments[48], 0x0001_0000 + 48);
    assert_eq!(assets.volume_rows.len(), 1);
    assert_eq!(assets.volume_rows[0][21], 21);
    assert_eq!(assets.tempo, vec![(0, 60)]);
    assert_eq!(assets.play_lengths, vec![4]);
    // The report carries the identity of the bytes and the row length the player
    // will use; imported 0x06 tables are verbatim and cannot be re-exported.
    assert_eq!(imported.report.file_name, "(in-memory)");
    assert_eq!(imported.report.file_sha256.len(), 64);
    assert_eq!(imported.report.summary.samples_per_row, Some(60));
    assert_eq!(assets.patterns[0].len(), 1);
    assert_eq!(assets.patterns[0][0][0].note, 48);
    assert_eq!(assets.patterns[2][0][0].ins, 0x80);

    assert_eq!(song.samples.len(), 1);
    assert_eq!(song.samples[0].data, vec![10, 11, 12, 13]);
    assert_eq!(song.samples[0].loop_start, None);
    assert_eq!(song.wavetables.len(), 1);
    assert_eq!(song.pattern_length, 4);
    assert_eq!(song.patterns[0][0].rows[0].note, Some(48));
    assert!(song.patterns[0][0].rows[1].is_empty(), "RLE hold row stays empty");
    assert_eq!(song.patterns[1][0].rows[0].note, Some(96), "pause");
    assert_eq!(song.patterns[2][0].rows[0].instrument, Some(0));
}

