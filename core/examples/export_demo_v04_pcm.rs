//! Export a TH3 0x04 **PCM fixture**: the demo song with channel 2 playing a
//! short deterministic decaying-tone PCM sample, in both `TempoMode`s
//! (`demo_v04_pcm_legacy.bin`, `demo_v04_pcm_exact.bin`).
//!
//! The wavetable channels carry the same arpeggio/bass as `demo_v03.bin`; the
//! additions are instrument 1 (a 64-byte decaying tone, stored as 0..=21 DAC
//! bytes) and a channel-2 note that triggers it. This exercises the 0x04 PCM
//! path (sample directory + sample data + PCM increment table) that the silent
//! `export_demo_variants` demo leaves unused.
//!
//! Run with: `cargo run -p olitracker-core --example export_demo_v04_pcm`

use std::path::Path;

use olitracker_core::song::*;
use olitracker_core::th3;

/// A short deterministic decaying tone, quantized to the DAC range 0..=21.
///
/// Centered at 10.5 with a linear decay envelope and 4 sine cycles across the
/// sample. Used as a PCM sample (`InstrumentSource::Sample`) on channel 2.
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

/// Mirror of `demo_song()` from `export_demo_variants.rs`, but with a second
/// (PCM) instrument on channel 2. Keep the wavetable channels in sync.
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

    // Channel 2 plays the PCM sample from row 0 (one-shot, no loop).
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

fn write(root: &Path, name: &str, bin: &[u8]) {
    let out_path = root.join(name);
    if let Err(err) = std::fs::write(&out_path, bin) {
        eprintln!("cannot write {}: {err}", out_path.display());
        std::process::exit(1);
    }
    println!("wrote {} ({} bytes)", out_path.display(), bin.len());
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("core/ must have a parent directory");

    for (mode, name) in [
        (TempoMode::Legacy, "demo_v04_pcm_legacy.bin"),
        (TempoMode::Exact, "demo_v04_pcm_exact.bin"),
    ] {
        let song = demo_pcm_song(mode);
        let bin = match th3::export(&song) {
            Ok(bin) => bin,
            Err(err) => {
                eprintln!("export {name} failed: {err}");
                std::process::exit(1);
            }
        };
        write(root, name, &bin);
        println!(
            "  variant {:#04x} {} orders {} usedSamples {} spr(row 0) {:?}",
            bin[3],
            mode.name(),
            u16::from_be_bytes([bin[4], bin[5]]),
            bin[12],
            th3::tempo_samples_per_row(&bin, 0),
        );
    }
}
