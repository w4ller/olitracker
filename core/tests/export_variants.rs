//! TH3 0x04 / 0x05 exporter tests: byte-level structure, committed-file
//! snapshots, and the Legacy/Exact tempo-table-only diff for each variant.
//!
//! The note content mirrors `demo_v03.bin` so the three variants carry the same
//! arpeggio/bass. 0x04 keeps channel 2 silent (`usedSamples = 0`), so the PCM
//! path is covered separately by `export_v04_pcm.rs`.

use std::path::PathBuf;

use olitracker_core::song::*;
use olitracker_core::th3;

/// Same 16-row note content as `demo_v03.bin`, exported for `target`.
fn demo_song(target: Target, tempo_mode: TempoMode) -> Song {
    let mut wave = [0u8; WAVE_LEN];
    for w in wave.iter_mut().skip(WAVE_LEN / 2) {
        *w = WAVE_MAX;
    }
    let wavetable = Wavetable::standard("square", &wave);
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
        wavetables: vec![wavetable],
        samples: Vec::new(),
        patterns: vec![vec![p0], vec![p1], vec![p2]],
        orders: vec![[0, 0, 0]],
        th3_v06: None,
        v06_raw: None,
    }
}

fn root() -> PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("core/ has a parent")
        .to_path_buf()
}

/// Expected total size for a 0x04 file, recomputed from the header counts and the
/// pattern directory, so a layout drift is caught even if a snapshot is regenerated.
fn expected_size_v04(bin: &[u8]) -> usize {
    assert_eq!(bin[3], 0x04, "not a 0x04 file");
    let order_count = u16::from_be_bytes([bin[4], bin[5]]) as usize;
    let pat_total = bin[6] as usize + bin[7] as usize + bin[8] as usize;
    let notes = bin[9] as usize;
    let vols = bin[10] as usize;
    let ins = bin[11] as usize;
    let samples = bin[12] as usize;
    let tempo = u16::from_be_bytes([bin[13], bin[14]]) as usize;

    let mut size = 15 + tempo * 4 + order_count * 4 + pat_total * 3;
    let mut dir = 15 + tempo * 4 + order_count * 4;
    for _ in 0..pat_total {
        size += bin[dir + 2] as usize * 4; // 4-byte records
        dir += 3;
    }
    size += ins * 256; // wavetable block
    size += notes * 2; // frequency table
    size += notes * 4; // PCM increment table
    size += vols * 22; // volume table
    size += samples * 6; // sample directory

    // Sample data block length: read each directory entry's `length` field.
    let dir_start = size;
    let mut data_len = 0usize;
    for s in 0..samples {
        let len_off = dir_start + s * 6 + 2;
        data_len += u16::from_be_bytes([bin[len_off], bin[len_off + 1]]) as usize;
    }
    size + data_len
}

/// Expected total size for a 0x05 file (12-byte header, 2-byte records, 3 fixed
/// wavetables, no volume table).
fn expected_size_v05(bin: &[u8]) -> usize {
    assert_eq!(bin[3], 0x05, "not a 0x05 file");
    let order_count = u16::from_be_bytes([bin[4], bin[5]]) as usize;
    let pat_total = bin[6] as usize + bin[7] as usize + bin[8] as usize;
    let notes = bin[9] as usize;
    let tempo = u16::from_be_bytes([bin[10], bin[11]]) as usize;

    let mut size = 12 + tempo * 4 + order_count * 4 + pat_total * 3;
    let mut dir = 12 + tempo * 4 + order_count * 4;
    for _ in 0..pat_total {
        size += bin[dir + 2] as usize * 2; // 2-byte records
        dir += 3;
    }
    size += 3 * 256; // wavetables (one per channel)
    size += notes * 2; // frequency table
    size
}

#[test]
fn export_v04_has_valid_structure() {
    let bin = th3::export(&demo_song(Target::Th3V04, TempoMode::Legacy)).expect("export 0x04");
    assert_eq!(&bin[0..4], b"TH3\x04", "bad magic/variant");
    assert_eq!(bin[12] as usize, 0, "silent channel 2 must use no PCM samples");
    assert_eq!(bin.len(), expected_size_v04(&bin), "0x04 structure size mismatch");
}

#[test]
fn export_v05_has_valid_structure() {
    let bin = th3::export(&demo_song(Target::Th3V05, TempoMode::Legacy)).expect("export 0x05");
    assert_eq!(&bin[0..4], b"TH3\x05", "bad magic/variant");
    assert_eq!(bin.len(), expected_size_v05(&bin), "0x05 structure size mismatch");
}

#[test]
fn v04_legacy_and_exact_snapshots() {
    for (mode, name) in [
        (TempoMode::Legacy, "demo_v04_legacy.bin"),
        (TempoMode::Exact, "demo_v04_exact.bin"),
    ] {
        let bin = th3::export(&demo_song(Target::Th3V04, mode)).expect("export 0x04");
        let committed = std::fs::read(root().join(name)).expect("read committed 0x04 file");
        assert_eq!(bin, committed, "{name} drifted from a fresh export");
    }
}

#[test]
fn v05_legacy_and_exact_snapshots() {
    for (mode, name) in [
        (TempoMode::Legacy, "demo_v05_legacy.bin"),
        (TempoMode::Exact, "demo_v05_exact.bin"),
    ] {
        let bin = th3::export(&demo_song(Target::Th3V05, mode)).expect("export 0x05");
        let committed = std::fs::read(root().join(name)).expect("read committed 0x05 file");
        assert_eq!(bin, committed, "{name} drifted from a fresh export");
    }
}


/// Shared Legacy-vs-Exact check: same length, bytes differ only inside the tempo
/// table, and within each event only the `samples_per_row` field moves.
fn assert_differs_only_in_tempo_table(target: Target, label: &str) {
    let legacy = th3::export(&demo_song(target, TempoMode::Legacy)).expect("legacy export");
    let exact = th3::export(&demo_song(target, TempoMode::Exact)).expect("exact export");

    assert_eq!(legacy.len(), exact.len(), "{label}: tempo mode changed the file length");

    let (count_off, table_start) = match legacy[3] {
        0x04 => (13usize, 15usize),
        0x05 => (10usize, 12usize),
        other => panic!("{label}: unexpected variant {other:#04x}"),
    };
    let events = u16::from_be_bytes([legacy[count_off], legacy[count_off + 1]]) as usize;
    assert_eq!(
        events,
        u16::from_be_bytes([exact[count_off], exact[count_off + 1]]) as usize,
        "{label}: tempo event count must match"
    );
    let table_end = table_start + 4 * events;

    let mut diffs = 0usize;
    for (i, (a, b)) in legacy.iter().zip(exact.iter()).enumerate() {
        if a != b {
            assert!(
                (table_start..table_end).contains(&i),
                "{label}: byte {i} differs outside the tempo table ({table_start}..{table_end})"
            );
            diffs += 1;
        }
    }
    assert!(diffs > 0, "{label}: Exact must change at least one tempo-table byte");

    for e in 0..events {
        let base = table_start + e * 4;
        assert_eq!(
            &legacy[base..base + 2],
            &exact[base..base + 2],
            "{label}: tempo event row index at byte {base} must be identical"
        );
    }
}

#[test]
fn v04_exact_and_legacy_differ_only_in_tempo_table() {
    assert_differs_only_in_tempo_table(Target::Th3V04, "demo_v04");
}

#[test]
fn v05_exact_and_legacy_differ_only_in_tempo_table() {
    assert_differs_only_in_tempo_table(Target::Th3V05, "demo_v05");
}

/// Frozen spr anchors at 120 BPM (Legacy / Exact) read back through the
/// variant-aware `tempo_samples_per_row`.
#[test]
fn variant_tempo_anchors() {
    let read = |target, mode| {
        let bin = th3::export(&demo_song(target, mode)).expect("export");
        th3::tempo_samples_per_row(&bin, 0)
    };
    assert_eq!(read(Target::Th3V04, TempoMode::Legacy), Some(622));
    assert_eq!(read(Target::Th3V04, TempoMode::Exact), Some(623));
    assert_eq!(read(Target::Th3V05, TempoMode::Legacy), Some(938));
    assert_eq!(read(Target::Th3V05, TempoMode::Exact), Some(960));
}

