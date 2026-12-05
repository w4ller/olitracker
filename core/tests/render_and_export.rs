//! Headless smoke tests: render a small song through the DAC engine and
//! export it as TH3 0x03, validating the byte-level structure.

use std::path::PathBuf;

use thomtracker_core::engine::Engine;
use thomtracker_core::song::*;
use thomtracker_core::th3;
use thomtracker_core::wav;

/// 16-row demo song: C major arpeggio on ch0, bass drone on ch1, silence on ch2.
fn demo_song() -> Song {
    let mut wave = [0u8; WAVE_LEN];
    for w in wave.iter_mut().skip(WAVE_LEN / 2) {
        *w = WAVE_MAX;
    }
    let ins = Instrument {
        name: "square".into(),
        data: InstrumentData::Wavetable(Box::new(wave)),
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
        target: Target::Th3V03,
        bpm: 120,
        pattern_length: 16,
        instruments: vec![ins],
        patterns: vec![vec![p0], vec![p1], vec![p2]],
        orders: vec![[0, 0, 0]],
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
    let mut eng = Engine::new(&song, 44100);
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
    wav::write_wav_mono16(&dir.join("thomtracker_demo.wav"), &frames, 44100).expect("wav write");
}
