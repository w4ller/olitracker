//! 0x06 engine playback and the "unusable placeholders" contract.
//!
//! The engine must play an imported 0x06 song from the file's own tables and
//! must never consult `Timing::for_target(Th3V06)` or `freq_table(Th3V06)`
//! (both panic by design). A hand-authored 0x06 song, which has no tables, is
//! refused explicitly instead of played with an invented frequency table.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use olitracker_core::engine::{dac_to_sample, freq_table, try_freq_table, Engine, Timing};
use olitracker_core::import_th3;
use olitracker_core::fx::Record;
use olitracker_core::song::*;
use olitracker_core::th3;

fn synthetic_freq() -> [u16; 97] {
    let mut t = [0u16; 97];
    for (n, slot) in t.iter_mut().enumerate().take(96) {
        *slot = 0x0100u16.wrapping_add((n as u16).wrapping_mul(0x0101));
    }
    t
}

fn square_wave() -> Wavetable {
    let mut wave = [0u8; WAVE_LEN];
    for w in wave.iter_mut().skip(WAVE_LEN / 2) {
        *w = WAVE_MAX;
    }
    Wavetable::standard("square", &wave)
}

/// A playable 0x06 song: one 32-row order, arp on ch0, slide on ch1, a
/// wavetable on ch2, one 22-byte volume row and one tempo event.
fn v06_song() -> Song {
    let mut song = Song::new(Target::Th3V06);
    song.name = "synthetic 0x06".into();
    song.pattern_length = 32;
    song.orders = vec![[0, 0, 0]];
    song.wavetables = vec![square_wave()];
    song.samples = vec![Sample {
        name: "s".into(),
        data: (0..8).map(|i| (i * 3).min(WAVE_MAX)).collect(),
        source: None,
        loop_start: None,
    }];
    song.instruments = vec![
        Instrument {
            name: "ins 0".into(),
            source: InstrumentSource::Wavetable(0),
            volume: 15,
        },
        Instrument {
            name: "sample 0".into(),
            source: InstrumentSource::Sample(0),
            volume: 15,
        },
    ];
    let mut row = [0u8; 22];
    for (i, v) in row.iter_mut().enumerate() {
        *v = i as u8;
    }
    let patterns = [
        vec![vec![Record {
            note: 48,
            ins: 0,
            vol: 0,
            fx_type: 0x00,
            fx_param: 0x25,
            repeat: 31,
        }]],
        vec![vec![Record {
            note: 36,
            ins: 0,
            vol: 0,
            fx_type: 0x01,
            fx_param: 4,
            repeat: 31,
        }]],
        vec![vec![Record {
            note: 43,
            ins: 0x80, // wavetable 0
            vol: 0,
            fx_type: 0x00,
            fx_param: 0x00,
            repeat: 31,
        }]],
    ];
    song.th3_v06 = Some(Th3V06Assets {
        freq: synthetic_freq(),
        pcm_increments: {
            let mut inc = [0u32; 97];
            for (n, slot) in inc.iter_mut().enumerate().take(96) {
                *slot = 0x0001_0000 + (n as u32) * 0x0100;
            }
            inc
        },
        volume_rows: vec![row],
        patterns,
        play_lengths: vec![32],
        tempo: vec![(0, 60)],
    });
    song
}

#[test]
fn v06_plays_from_the_imported_tables_and_advances() {
    let mut engine = Engine::new(Arc::new(v06_song()), 48_000, true);
    assert!(engine.unavailable().is_none(), "imported 0x06 song is playable");
    let out = engine.render(48_000);
    assert!(out.iter().any(|&s| s > dac_to_sample(0)), "the song is audible");
    let (order, row) = engine.position();
    assert!(order > 0 || row > 0, "playback advanced: {order}:{row}");
    assert!(!engine.is_finished(), "looping playback keeps going");
}

#[test]
fn hand_authored_v06_is_refused_not_played_silently() {
    // No `th3_v06` assets: there is no frequency table to use, so the engine
    // reports the explicit reason and stays silent (it never invents a table).
    let mut engine = Engine::new(Arc::new(Song::new(Target::Th3V06)), 48_000, true);
    assert!(engine.unavailable().is_some());
    assert!(engine.is_finished());
    let out = engine.render(256);
    assert!(out.iter().all(|&s| s == dac_to_sample(0)), "refused song is silent");
}

#[test]
#[should_panic]
fn timing_for_v06_is_unusable() {
    let _ = Timing::for_target(Target::Th3V06);
}

#[test]
#[should_panic]
fn freq_table_for_v06_is_unusable() {
    let _ = freq_table(Target::Th3V06);
}

#[test]
fn try_helpers_report_v06_as_absent() {
    assert!(Timing::try_for_target(Target::Th3V06).is_none());
    assert!(try_freq_table(Target::Th3V06).is_none());
    // The three DAC-paced targets keep their tables.
    for t in [Target::Th3V03, Target::Th3V04, Target::Th3V05] {
        assert!(Timing::try_for_target(t).is_some());
        assert!(try_freq_table(t).is_some());
    }
}

#[test]
fn export_refuses_v06() {
    let song = v06_song();
    assert!(th3::export(&song).is_err());
    assert!(th3::export_with_report(&song).is_err());
}

/// The real experimental song, played through the engine. Skipped when the
/// sibling `songs/` checkout is absent (CI without the asm repository).
#[test]
fn real_test_v06_fx_bin_is_playable() {
    let dir = std::env::var_os("OLITRACKER_SONGS_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            let songs = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .and_then(Path::parent)
                .map(|both| both.join("olitracker3v_asm").join("songs"))?;
            songs.is_dir().then_some(songs)
        });
    let Some(dir) = dir else {
        eprintln!("real 0x06 song: no sibling songs/ checkout, skipped");
        return;
    };
    let path = dir.join("test_v06_fx.bin");
    let imported = import_th3::import_file(&path)
        .unwrap_or_else(|e| panic!("import {}: {e}", path.display()));
    assert_eq!(imported.song.target, Target::Th3V06);
    let mut engine = Engine::new(Arc::new(imported.song), 48_000, true);
    assert!(engine.unavailable().is_none());
    let out = engine.render(48_000);
    assert!(
        out.iter().any(|&s| s > dac_to_sample(0)),
        "the imported 0x06 song is audible"
    );
    let (order, row) = engine.position();
    assert!(order > 0 || row > 0, "playback advanced: {order}:{row}");
}
