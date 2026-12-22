//! Export the demo song as TH3 0x04 and 0x05 binaries in both `TempoMode`s
//! (`demo_v04_legacy.bin`, `demo_v04_exact.bin`, `demo_v05_legacy.bin`,
//! `demo_v05_exact.bin`), ready for the olitracker3v HTML inspector and for
//! playback on DCmoto with `main_pcm_loop.asm` (0x04) / `main_simple.asm` (0x05).
//!
//! The note content is the same as `demo_v03.bin`: 0x04 keeps channel 2 silent
//! (`usedSamples = 0`, so the PCM path is not exercised here - see the separate
//! `export_demo_v04_pcm` example), and 0x05 drops the volume column and uses the
//! first wavetable instrument per channel.
//!
//! Run with: `cargo run -p olitracker-core --example export_demo_variants`

use std::path::Path;

use olitracker_core::song::*;
use olitracker_core::th3;

/// 16-row demo song: C major arpeggio on ch0, bass drone on ch1, silence on ch2.
///
/// Mirror of `demo_song()` in `export_demo.rs` / `core/tests/render_and_export.rs`
/// and of `demo_song(target, mode)` in `core/tests/export_variants.rs`; keep them
/// in sync when the song model changes.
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

fn write(root: &Path, name: &str, bin: &[u8]) {
    let out_path = root.join(name);
    if let Err(err) = std::fs::write(&out_path, bin) {
        eprintln!("cannot write {}: {err}", out_path.display());
        std::process::exit(1);
    }
    println!("wrote {} ({} bytes)", out_path.display(), bin.len());
}

fn main() {
    // Resolve the workspace root from the crate manifest dir, so the output does
    // not depend on the shell's current directory.
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("core/ must have a parent directory");

    let cases = [
        (Target::Th3V04, TempoMode::Legacy, "demo_v04_legacy.bin"),
        (Target::Th3V04, TempoMode::Exact, "demo_v04_exact.bin"),
        (Target::Th3V05, TempoMode::Legacy, "demo_v05_legacy.bin"),
        (Target::Th3V05, TempoMode::Exact, "demo_v05_exact.bin"),
    ];

    for (target, mode, name) in cases {
        let song = demo_song(target, mode);
        let bin = match th3::export(&song) {
            Ok(bin) => bin,
            Err(err) => {
                eprintln!("export {name} failed: {err}");
                std::process::exit(1);
            }
        };
        write(root, name, &bin);

        let order_count = u16::from_be_bytes([bin[4], bin[5]]);
        println!(
            "  variant {:#04x} {} orders {order_count} spr(row 0) {:?}",
            bin[3],
            mode.name(),
            th3::tempo_samples_per_row(&bin, 0),
        );
    }
}
