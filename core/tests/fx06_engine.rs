//! 0x06 engine playback: imported tables stay verbatim, authored songs use the
//! canonical tables. `Timing::for_target(Th3V06)` and `freq_table(Th3V06)` are
//! available for the authored path, while an imported song still plays from
//! `Song::th3_v06` whenever it is present.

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
fn hand_authored_v06_plays_with_canonical_tables() {
    // No `th3_v06` assets: the engine synthesizes canonical tables and records.
    let mut song = Song::new(Target::Th3V06);
    song.patterns[0][0].rows[0].note = Some(36);
    song.patterns[0][0].rows[0].instrument = Some(0);
    song.patterns[0][0].rows[0].volume = Some(15);
    let mut engine = Engine::new(Arc::new(song), 48_000, true);
    assert!(engine.unavailable().is_none());
    assert!(!engine.is_finished());
    let out = engine.render(48_000);
    assert!(out.iter().any(|&s| s > dac_to_sample(0)), "authored song is audible");
}

#[test]
fn timing_and_freq_table_for_v06_are_canonical() {
    let timing = Timing::for_target(Target::Th3V06);
    assert_eq!(timing.c_loop, 200.0);
    assert_eq!(timing.row_overhead_cycles, 390.5);
    let table = freq_table(Target::Th3V06);
    assert_eq!(table[36], 0x06BD);
    assert_eq!(table[96], 0);
}

#[test]
fn try_helpers_report_v06_as_available() {
    for t in [Target::Th3V03, Target::Th3V04, Target::Th3V05, Target::Th3V06] {
        assert!(Timing::try_for_target(t).is_some(), "Timing for {t:?}");
        assert!(try_freq_table(t).is_some(), "freq table for {t:?}");
    }
}

#[test]
fn imported_v06_tables_are_not_reexported() {
    let song = v06_song();
    assert!(
        song.th3_v06.is_some(),
        "fixture carries verbatim imported tables"
    );
    let err = th3::export(&song).expect_err("imported 0x06 tables are never re-exported");
    assert!(
        err.contains("imported"),
        "error must explain why imported tables are refused: {err}"
    );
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
