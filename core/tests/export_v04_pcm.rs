//! TH3 0x04 **PCM fixture** tests: structure, the actual sample-directory and
//! sample-data bytes, committed-file snapshots, and the Legacy/Exact
//! tempo-table-only diff. Channel 2 plays a deterministic 64-byte decaying tone,
//! so this exercises the PCM path the silent demo leaves unused.

use std::path::PathBuf;

use olitracker_core::song::*;
use olitracker_core::th3;

/// Mirror of `decaying_tone()` / `demo_pcm_song()` in
/// `core/examples/export_demo_v04_pcm.rs`; keep them in sync.
fn decaying_tone(len: usize) -> Vec<u8> {
    let mut data = Vec::with_capacity(len);
    for i in 0..len {
        let t = i as f64;
        let env = 1.0 - t / len as f64;
        let phase = (t * 8.0 * std::f64::consts::PI / len as f64).sin();
        let v = 10.5 + 10.5 * phase * env;
        data.push(v.round().clamp(0.0, 21.0) as u8);
    }
    data
}

fn demo_pcm_song(tempo_mode: TempoMode) -> Song {
    let mut wave = [0u8; WAVE_LEN];
    for w in wave.iter_mut().skip(WAVE_LEN / 2) {
        *w = WAVE_MAX;
    }
    let wavetable = Wavetable::standard("square", &wave);
    let sample = Sample {
        name: "tone".into(),
        data: decaying_tone(64),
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
        wavetables: vec![wavetable],
        samples: vec![sample],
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

/// Total size recomputed from the header counts + pattern directory + sample dir.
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
        size += bin[dir + 2] as usize * 4;
        dir += 3;
    }
    size += ins * 256 + notes * 2 + notes * 4 + vols * 22;
    let sdir = size;
    size += samples * 6;
    for s in 0..samples {
        let len_off = sdir + s * 6 + 2;
        size += u16::from_be_bytes([bin[len_off], bin[len_off + 1]]) as usize;
    }
    size
}

#[test]
fn pcm_fixture_structure_and_sample_bytes() {
    let song = demo_pcm_song(TempoMode::Legacy);
    let expected_sample = decaying_tone(64);
    assert_eq!(expected_sample.len(), 64);
    assert!(expected_sample.iter().all(|&b| b <= 21), "sample must stay in 0..=21");

    let bin = th3::export(&song).expect("export 0x04 pcm");
    assert_eq!(&bin[0..4], b"TH3\x04", "bad magic/variant");
    assert_eq!(bin[12] as usize, 1, "exactly one PCM sample must be used");
    assert_eq!(bin.len(), expected_size_v04(&bin), "0x04 PCM structure size mismatch");

    // Locate the sample directory and its data block from the header counts.
    let order_count = u16::from_be_bytes([bin[4], bin[5]]) as usize;
    let pat_total = bin[6] as usize + bin[7] as usize + bin[8] as usize;
    let notes = bin[9] as usize;
    let vols = bin[10] as usize;
    let ins = bin[11] as usize;
    let samples = bin[12] as usize;
    let tempo = u16::from_be_bytes([bin[13], bin[14]]) as usize;

    let mut off = 15 + tempo * 4 + order_count * 4 + pat_total * 3;
    let mut dir = 15 + tempo * 4 + order_count * 4;
    for _ in 0..pat_total {
        off += bin[dir + 2] as usize * 4;
        dir += 3;
    }
    off += ins * 256 + notes * 2 + notes * 4 + vols * 22;
    let sdir = off;
    let data_off = sdir + samples * 6;

    assert_eq!(samples, 1);
    let s_offset = u16::from_be_bytes([bin[sdir], bin[sdir + 1]]) as usize;
    let s_len = u16::from_be_bytes([bin[sdir + 2], bin[sdir + 3]]) as usize;
    let s_loop = u16::from_be_bytes([bin[sdir + 4], bin[sdir + 5]]);
    assert_eq!(s_offset, 0, "first sample lives at offset 0");
    assert_eq!(s_len, 64, "sample length");
    assert_eq!(s_loop, 0xFFFF, "one-shot sample must use loopStart = 0xFFFF");
    assert_eq!(
        &bin[data_off..data_off + s_len],
        &expected_sample[..],
        "sample data bytes must be the exact 0..=21 decaying tone"
    );
}

#[test]
fn pcm_legacy_and_exact_snapshots() {
    for (mode, name) in [
        (TempoMode::Legacy, "demo_v04_pcm_legacy.bin"),
        (TempoMode::Exact, "demo_v04_pcm_exact.bin"),
    ] {
        let bin = th3::export(&demo_pcm_song(mode)).expect("export 0x04 pcm");
        let committed = std::fs::read(root().join(name)).expect("read committed pcm file");
        assert_eq!(bin, committed, "{name} drifted from a fresh export");
    }
}

#[test]
fn pcm_exact_and_legacy_differ_only_in_tempo_table() {
    let legacy = th3::export(&demo_pcm_song(TempoMode::Legacy)).expect("legacy export");
    let exact = th3::export(&demo_pcm_song(TempoMode::Exact)).expect("exact export");

    assert_eq!(legacy.len(), exact.len(), "tempo mode must not change the file length");
    assert_eq!(legacy[3], 0x04);

    let events = u16::from_be_bytes([legacy[13], legacy[14]]) as usize;
    assert_eq!(
        events,
        u16::from_be_bytes([exact[13], exact[14]]) as usize,
        "tempo event count must match"
    );
    let table_start = 15; // 0x04 tempo table follows the 15-byte header
    let table_end = table_start + 4 * events;

    let mut diffs = 0usize;
    for (i, (a, b)) in legacy.iter().zip(exact.iter()).enumerate() {
        if a != b {
            assert!(
                (table_start..table_end).contains(&i),
                "byte {i} differs outside the tempo table ({table_start}..{table_end})"
            );
            diffs += 1;
        }
    }
    assert!(diffs > 0, "Exact must change at least one tempo-table byte");

    for e in 0..events {
        let base = table_start + e * 4;
        assert_eq!(
            &legacy[base..base + 2],
            &exact[base..base + 2],
            "tempo event row index at byte {base} must be identical"
        );
    }
}

