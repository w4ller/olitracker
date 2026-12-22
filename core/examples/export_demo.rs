//! Export the demo song as a TH3 0x03 binary (`demo_v03.bin` in the workspace
//! root), ready for the olitracker3v HTML inspector and for playback on DCmoto
//! with `main.asm`.
//!
//! Run with: `cargo run -p olitracker-core --example export_demo`

use std::path::Path;

use olitracker_core::song::*;
use olitracker_core::th3;

/// 16-row demo song: C major arpeggio on ch0, bass drone on ch1, silence on ch2.
///
/// Mirror of `demo_song()` in `core/tests/render_and_export.rs`; keep the two in
/// sync when the song model changes.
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

fn main() {
    let song = demo_song();
    let bin = match th3::export(&song) {
        Ok(bin) => bin,
        Err(err) => {
            eprintln!("export failed: {err}");
            std::process::exit(1);
        }
    };

    // Resolve the workspace root from the crate manifest dir, so the output does
    // not depend on the shell's current directory.
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("core/ must have a parent directory");
    let out_path = root.join("demo_v03.bin");
    if let Err(err) = std::fs::write(&out_path, &bin) {
        eprintln!("cannot write {}: {err}", out_path.display());
        std::process::exit(1);
    }

    // Header fields, per docs/TH3_FORMAT.md (all big-endian).
    let order_count = u16::from_be_bytes([bin[4], bin[5]]);
    let tempo_events = u16::from_be_bytes([bin[12], bin[13]]);

    println!("wrote {} ({} bytes)", out_path.display(), bin.len());
    println!(
        "magic {:?} variant {:#04x} orders {order_count} tempo events {tempo_events}",
        String::from_utf8_lossy(&bin[0..3]),
        bin[3],
    );
}
