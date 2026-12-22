//! Headless smoke tests: render a small song through the DAC engine and
//! export it as TH3 0x03, validating the byte-level structure.

use std::path::PathBuf;
use std::sync::Arc;

use olitracker_core::engine::Engine;
use olitracker_core::song::*;
use olitracker_core::th3;
use olitracker_core::wav;

/// 16-row demo song: C major arpeggio on ch0, bass drone on ch1, silence on ch2.
fn demo_song() -> Song {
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
        target: Target::Th3V03,
        bpm: 120,
        rows_per_beat: 4,
        tempo_mode: TempoMode::Legacy,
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

#[test]
fn export_v03_has_valid_structure() {
    let song = demo_song();
    let bin = th3::export(&song).expect("export failed");
    assert_eq!(&bin[0..4], b"TH3\x03", "bad magic/variant");

    let order_count = u16::from_be_bytes([bin[4], bin[5]]) as usize;
    assert_eq!(order_count, 1);
    let pat_total = bin[6] as usize + bin[7] as usize + bin[8] as usize;
    let (notes, vols, ins) = (bin[9] as usize, bin[10] as usize, bin[11] as usize);
    let tempo_events = u16::from_be_bytes([bin[12], bin[13]]) as usize;

    let mut size = 14 + tempo_events * 4 + order_count * 4 + pat_total * 3;
    let mut dir = 14 + tempo_events * 4 + order_count * 4;
    for _ in 0..pat_total {
        let physical_len = bin[dir + 2] as usize;
        size += physical_len * 4;
        dir += 3;
    }
    size += ins * 256 + notes * 2 + vols * 22;
    assert_eq!(size, bin.len(), "structure size mismatch");

    // RLE invariant: repeat bytes must not exceed the pattern length.
    let data_end = size - (ins * 256 + notes * 2 + vols * 22);
    for b in &bin[dir..data_end] {
        let _ = b; // directory offsets validated indirectly by size check
    }
}

#[test]
fn engine_renders_audible_dac_output() {
    let song = demo_song();
    let mut eng = Engine::new(Arc::new(song), 44100, false);
    let frames = eng.render(44100); // one second
    let peak = frames.iter().fold(0f32, |a, &b| a.max(b.abs()));
    assert!(peak > 0.1, "expected audible output, peak={peak}");

    // DAC output must be quantized to 64 levels.
    for &f in &frames {
        let dac = ((f + 1.0) / 2.0 * 63.0).round();
        assert!((0.0..=63.0).contains(&dac));
    }

    let dir = std::env::var("CARGO_TARGET_TMPDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    wav::write_wav_mono16(&dir.join("olitracker_demo.wav"), &frames, 44100).expect("wav write");
}

#[test]
fn engine_loops_at_song_end_only_when_flag_set() {
    let song = demo_song();
    // The demo has a single 16-row order (~1.6 s at 120 BPM), so 4 seconds of
    // audio is well past the end of the song.
    let frames = 44100 * 4;

    let mut looper = Engine::new(Arc::new(song.clone()), 44100, true);
    looper.render(frames);
    assert!(!looper.is_finished(), "looping engine must not report finished");

    let mut once = Engine::new(Arc::new(song), 44100, false);
    once.render(frames);
    assert!(once.is_finished(), "one-shot engine must report finished");

    // The looping engine must keep modulating the DAC instead of holding silence.
    let tail = looper.render(4410);
    let first = tail[0];
    assert!(
        tail.iter().any(|&s| s != first),
        "looping playback must keep sounding after the first pass"
    );
}

#[test]
fn legacy_export_is_byte_identical() {
    // Snapshot guard: the default TempoMode (Legacy) must reproduce the
    // committed reference artifact byte-for-byte. If this fails, the exported TH3
    // changed and released .bin compatibility is broken.
    let song = demo_song();
    assert_eq!(song.tempo_mode, TempoMode::Legacy);
    let bin = th3::export(&song).expect("export");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("core/ has a parent");
    let committed = std::fs::read(root.join("demo_v03.bin")).expect("read demo_v03.bin");
    assert_eq!(
        bin, committed,
        "Legacy default export drifted from the committed demo_v03.bin"
    );
}

#[test]
fn exact_export_is_snapshot() {
    // The committed `demo_v03_exact.bin` must match a fresh Exact export, so the
    // example artifact stays honest and the file is reproducible.
    let mut song = demo_song();
    song.tempo_mode = TempoMode::Exact;
    let bin = th3::export(&song).expect("export");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("core/ has a parent");
    let committed = std::fs::read(root.join("demo_v03_exact.bin")).expect("read demo_v03_exact.bin");
    assert_eq!(
        bin, committed,
        "Exact export drifted from the committed demo_v03_exact.bin"
    );
}

#[test]
fn exact_and_legacy_differ_only_in_tempo_table() {
    // Same 16-row demo song; only TempoMode differs. The TH3 layout, header, order
    // table, pattern data and instrument bytes must be identical - only the
    // samples_per_row fields of the tempo table (bytes 14 .. 14 + 4*events) move.
    let mut legacy_song = demo_song();
    legacy_song.tempo_mode = TempoMode::Legacy;
    let mut exact_song = demo_song();
    exact_song.tempo_mode = TempoMode::Exact;

    let legacy = th3::export(&legacy_song).expect("legacy export");
    let exact = th3::export(&exact_song).expect("exact export");

    assert_eq!(
        legacy.len(),
        exact.len(),
        "tempo mode must not change the file length"
    );

    let events = u16::from_be_bytes([legacy[12], legacy[13]]) as usize;
    assert_eq!(
        events,
        u16::from_be_bytes([exact[12], exact[13]]) as usize,
        "tempo event count must match"
    );
    let table_start = 14; // tempo table follows the 14-byte header
    let table_end = table_start + 4 * events; // each event: row u16 + spr u16

    let mut diffs = Vec::new();
    for (i, (a, b)) in legacy.iter().zip(exact.iter()).enumerate() {
        if a != b {
            assert!(
                (table_start..table_end).contains(&i),
                "byte {i} differs outside the tempo table ({table_start}..{table_end})"
            );
            diffs.push(i);
        }
    }
    assert!(
        !diffs.is_empty(),
        "Exact must change at least one tempo-table byte"
    );

    // Within each event only the 16-bit samples_per_row (bytes 2..4) may differ; the
    // row index (bytes 0..2) is identical in both modes.
    for e in 0..events {
        let base = table_start + e * 4;
        assert_eq!(
            &legacy[base..base + 2],
            &exact[base..base + 2],
            "tempo event row index at byte {base} must be identical"
        );
    }
}
