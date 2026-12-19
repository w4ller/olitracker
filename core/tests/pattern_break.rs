//! Pattern break (`0x0D`) in preview playback.
//!
//! The exporters already turn a `0x0D` in the **first effect column** of any
//! channel into a shorter `playLength` for that order (`th3::build_patterns`,
//! `docs/TH3_FORMAT.md` "Pattern break and tempo events"). These tests pin that
//! the preview [`Engine`] plays the same thing: the row carrying the break
//! sounds, then the playhead jumps to `(order + 1, 0)`, so what is heard matches
//! the exported `playLength`.
//!
//! The effect parameter is ignored (`0D05` == `0D00`) and only column 0 counts,
//! exactly like the exporter. A break is an **early order end**, so
//! `loop_playback`, `loop_order` and `finished` keep their meaning. 0x06 needs
//! no logic of its own: its `playLength`s come from the imported file, and the
//! last test only pins that the playhead follows them.

use std::sync::Arc;

use olitracker_core::engine::Engine;
use olitracker_core::fx::Record;
use olitracker_core::song::*;

const HOST_RATE: u32 = 48_000;
/// Enough host frames to cover many 8-row orders of 0x03 at the default 120 BPM
/// (one row is ~5.95k frames at 48 kHz).
const FRAMES: usize = 120_000;

/// `orders.len()` orders of `rows`-row patterns, one pattern per channel for
/// every pattern index the orders reference.
fn song(rows: usize, orders: &[[u8; 3]]) -> Song {
    let mut song = Song::new(Target::Th3V03);
    song.pattern_length = rows;
    let patterns = orders
        .iter()
        .flat_map(|o| o.iter().copied())
        .max()
        .map(|m| m as usize + 1)
        .unwrap_or(1);
    song.patterns = (0..3)
        .map(|_| (0..patterns).map(|_| Pattern::new(rows)).collect())
        .collect();
    song.orders = orders.to_vec();
    song
}

/// Put a `0x0D` break in effect column `col` of `(ch, pat, row)`.
fn put_break(song: &mut Song, ch: usize, pat: usize, row: usize, col: usize, param: u8) {
    song.patterns[ch][pat].rows[row]
        .set_effect(col, Some(Effect { kind: EFFECT_BREAK, param }));
}

/// Run the engine for `frames` host samples and return the playhead positions in
/// the order they showed (`position()` changes), plus the frame index on which
/// `is_finished()` first became true, if any.
fn run(song: &Song, loop_playback: bool, frames: usize) -> (Vec<(usize, usize)>, Option<usize>) {
    let mut engine = Engine::new(Arc::new(song.clone()), HOST_RATE, loop_playback);
    let mut seq: Vec<(usize, usize)> = Vec::new();
    let mut finished_at = None;
    for frame in 0..frames {
        let _ = engine.next_dac();
        let pos = engine.position();
        if seq.last() != Some(&pos) {
            seq.push(pos);
        }
        if engine.is_finished() && finished_at.is_none() {
            finished_at = Some(frame);
        }
    }
    (seq, finished_at)
}

/// Assert `to` is the very next playhead position after `from`.
fn assert_transition(seq: &[(usize, usize)], from: (usize, usize), to: (usize, usize)) {
    let pos = seq
        .iter()
        .position(|&p| p == from)
        .unwrap_or_else(|| panic!("playhead never reached {from:?}: {seq:?}"));
    assert_eq!(
        seq.get(pos + 1),
        Some(&to),
        "after {from:?} the playhead must go to {to:?}: {seq:?}"
    );
}

#[test]
fn break_at_row_r_of_order_o_jumps_to_next_order_row_0() {
    // Two 8-row orders; a break on row 2 of order 0 ends that order after row 2.
    let mut song = song(8, &[[0, 0, 0], [1, 1, 1]]);
    put_break(&mut song, 0, 0, 2, 0, 0);

    let (seq, _) = run(&song, true, FRAMES);
    assert_transition(&seq, (0, 2), (1, 0));
    assert!(
        !seq.contains(&(0, 3)),
        "rows after the break must not sound: {seq:?}"
    );
    // The next order keeps its full 8 rows and then loops to order 0.
    assert_transition(&seq, (1, 7), (0, 0));
}

#[test]
fn break_parameter_is_ignored() {
    // 0D05 is the same break as 0D00: the parameter byte is ignored.
    let mut break00 = song(8, &[[0, 0, 0], [1, 1, 1]]);
    put_break(&mut break00, 0, 0, 2, 0, 0x00);
    let mut break05 = song(8, &[[0, 0, 0], [1, 1, 1]]);
    put_break(&mut break05, 0, 0, 2, 0, 0x05);

    let (seq00, _) = run(&break00, true, FRAMES);
    let (seq05, _) = run(&break05, true, FRAMES);
    assert_eq!(seq05, seq00, "the break parameter must not matter");
    assert_transition(&seq05, (0, 2), (1, 0));
}

#[test]
fn break_at_row_0_sounds_exactly_one_row() {
    // A break on row 0 (here on channel 2) makes the order one row long.
    let mut song = song(8, &[[0, 0, 0], [1, 1, 1]]);
    put_break(&mut song, 2, 0, 0, 0, 0);

    let (seq, _) = run(&song, true, FRAMES);
    assert_eq!(
        &seq[..2],
        &[(0, 0), (1, 0)],
        "row 0 sounds, then order 0 ends: {seq:?}"
    );
    assert!(
        !seq.iter().any(|&(o, r)| o == 0 && r != 0),
        "no other row of order 0 sounds: {seq:?}"
    );
}

#[test]
fn a_single_channel_break_ends_the_order() {
    // 0x0D in column 0 of any one of the three channels ends the order.
    for ch in 0..3 {
        let mut song = song(8, &[[0, 0, 0], [1, 1, 1]]);
        put_break(&mut song, ch, 0, 3, 0, 0);

        let (seq, _) = run(&song, true, FRAMES);
        assert_transition(&seq, (0, 3), (1, 0));
        assert!(
            !seq.contains(&(0, 4)),
            "channel {ch}: no row past the break sounds: {seq:?}"
        );
    }
}

#[test]
fn a_break_in_the_last_order_finishes_or_wraps() {
    // One 8-row order with a break at row 2: it plays (0,0),(0,1),(0,2).
    let mut song = song(8, &[[0, 0, 0]]);
    put_break(&mut song, 0, 0, 2, 0, 0);

    // loop_playback = false: the song finishes right after the break row.
    let (seq, finished_at) = run(&song, false, FRAMES);
    assert_eq!(seq, vec![(0, 0), (0, 1), (0, 2)], "the break ends the song");
    assert!(finished_at.is_some(), "the song finishes after the break row");

    // loop_playback = true: the shortened last order wraps back to (0, 0).
    let (seq, finished_at) = run(&song, true, FRAMES);
    assert!(
        seq.starts_with(&[(0, 0), (0, 1), (0, 2), (0, 0)]),
        "the break row wraps the last order to (0, 0): {seq:?}"
    );
    assert!(finished_at.is_none(), "looping playback never finishes");
}

#[test]
fn a_break_outside_column_0_is_not_honored() {
    // Column 0 is honored (baseline).
    let mut col0 = song(8, &[[0, 0, 0], [1, 1, 1]]);
    put_break(&mut col0, 0, 0, 2, 0, 0);
    let (seq0, _) = run(&col0, true, FRAMES);
    assert_transition(&seq0, (0, 2), (1, 0));

    // Extra columns are storage/editor only: a break there does nothing.
    for col in 1..3 {
        let mut song = song(8, &[[0, 0, 0], [1, 1, 1]]);
        song.set_effect_columns(col + 1);
        put_break(&mut song, 0, 0, 2, col, 0);

        let (seq, _) = run(&song, true, FRAMES);
        let full: Vec<(usize, usize)> = (0..8).map(|r| (0, r)).collect();
        assert!(
            seq.starts_with(&full),
            "column {col}: the order keeps all 8 rows: {seq:?}"
        );
        assert_transition(&seq, (0, 7), (1, 0));
    }
}

#[test]
fn muting_channels_does_not_change_the_break_flow() {
    // Audible vs all-muted: the break-truncated playhead sequence and the finish
    // frame are identical; mute is a mix switch only.
    let mut song = song(8, &[[0, 0, 0], [1, 1, 1]]);
    for ch in 0..3 {
        for pat in 0..2 {
            let row = &mut song.patterns[ch][pat].rows[0];
            row.note = Some(36 + ch as u8);
            row.instrument = Some(0);
            row.volume = Some(15);
        }
    }
    put_break(&mut song, 1, 0, 2, 0, 0);

    let run_with_mutes = |mutes: [bool; 3]| {
        let mut engine = Engine::new(Arc::new(song.clone()), HOST_RATE, false);
        for (ch, muted) in mutes.iter().enumerate() {
            engine.set_muted(ch, *muted);
        }
        let mut seq: Vec<(usize, usize)> = Vec::new();
        let mut finished_at = None;
        for frame in 0..FRAMES {
            let _ = engine.next_dac();
            let pos = engine.position();
            if seq.last() != Some(&pos) {
                seq.push(pos);
            }
            if engine.is_finished() && finished_at.is_none() {
                finished_at = Some(frame);
            }
        }
        (seq, finished_at)
    };

    let (audible, audible_end) = run_with_mutes([false; 3]);
    let (muted, muted_end) = run_with_mutes([true; 3]);

    assert_eq!(muted, audible, "the playhead sequence is identical muted");
    assert_eq!(muted_end, audible_end, "the finish frame is identical muted");
    assert!(audible_end.is_some(), "the run reaches the end of the song");
    assert_transition(&audible, (0, 2), (1, 0));
    assert!(
        !audible.contains(&(0, 3)),
        "the break truncates the order in both runs: {audible:?}"
    );
    assert_eq!(audible.last(), Some(&(1, 7)), "order 1 plays its full 8 rows");
}

#[test]
fn finish_frame_matches_an_equivalent_hand_truncated_song() {
    // An 8-row order with a break at row 4 vs the same data cut to a 5-row
    // pattern with no break: identical DAC frames and finish frame.
    fn with_notes(song: &mut Song) {
        for ch in 0..3 {
            for row in 0..song.pattern_length {
                let cell = &mut song.patterns[ch][0].rows[row];
                cell.note = Some(36 + ((row + ch) % 12) as u8);
                cell.instrument = Some(0);
                cell.volume = Some(15);
            }
        }
    }

    let mut with_break = song(8, &[[0, 0, 0]]);
    with_notes(&mut with_break);
    put_break(&mut with_break, 2, 0, 4, 0, 0);

    let mut truncated = song(5, &[[0, 0, 0]]);
    with_notes(&mut truncated);

    let render = |song: &Song| {
        let mut engine = Engine::new(Arc::new(song.clone()), HOST_RATE, false);
        let mut dac = Vec::with_capacity(FRAMES);
        let mut finished_at = None;
        for frame in 0..FRAMES {
            dac.push(engine.next_dac());
            if engine.is_finished() && finished_at.is_none() {
                finished_at = Some(frame);
            }
        }
        (dac, finished_at)
    };

    let (break_dac, break_end) = render(&with_break);
    let (truncated_dac, truncated_end) = render(&truncated);

    assert!(break_end.is_some(), "the break song ends within the run");
    assert!(
        break_dac.iter().any(|&d| d > 0),
        "the comparison covers non-silent output"
    );
    assert_eq!(break_end, truncated_end, "same finish frame");
    assert_eq!(break_dac, truncated_dac, "frame-for-frame identical output");
}

#[test]
fn v06_playhead_respects_the_imported_play_lengths() {
    // 0x06 keeps no break logic of its own: its `playLength`s come from the
    // imported file (the exporter already truncated them at the break). Pin that
    // the playhead walks each order for exactly its imported length.
    let mut song = Song::new(Target::Th3V06);
    song.pattern_length = 32;
    song.orders = vec![[0, 0, 0], [0, 0, 0]];
    let record = Record {
        note: 48,
        ins: 0,
        vol: 0,
        fx_type: 0,
        fx_param: 0,
        repeat: 31,
    };
    let mut freq = [0u16; 97];
    for (n, slot) in freq.iter_mut().enumerate().take(96) {
        *slot = 0x0100u16.wrapping_add((n as u16).wrapping_mul(0x0101));
    }
    song.th3_v06 = Some(Th3V06Assets {
        freq,
        pcm_increments: [0u32; 97],
        volume_rows: vec![[0u8; 22]],
        patterns: [vec![vec![record]], vec![vec![record]], vec![vec![record]]],
        play_lengths: vec![2, 3],
        tempo: vec![(0, 60)],
    });

    let (seq, finished_at) = run(&song, true, 30_000);
    assert_eq!(
        &seq[..8],
        &[
            (0, 0),
            (0, 1),
            (1, 0),
            (1, 1),
            (1, 2),
            (0, 0),
            (0, 1),
            (1, 0)
        ],
        "the playhead follows the imported playLengths 2 and 3: {seq:?}"
    );
    assert!(finished_at.is_none(), "looping playback never finishes");
}


#[test]
fn loop_order_wraps_at_the_break_row_not_the_pattern_end() {
    // "Play this order" (loop_order) repeats at the order's effective end: the
    // break shortens the loop to rows 0..=2 and never advances to order 1.
    let mut song = song(8, &[[0, 0, 0], [1, 1, 1]]);
    put_break(&mut song, 0, 0, 2, 0, 0);

    let mut engine = Engine::new(Arc::new(song), HOST_RATE, true);
    engine.set_loop_order(Some(0));
    let mut seq: Vec<(usize, usize)> = Vec::new();
    for _ in 0..FRAMES {
        let _ = engine.next_dac();
        let pos = engine.position();
        if seq.last() != Some(&pos) {
            seq.push(pos);
        }
    }
    assert_eq!(
        &seq[..6],
        &[(0, 0), (0, 1), (0, 2), (0, 0), (0, 1), (0, 2)],
        "the looped order wraps at the break: {seq:?}"
    );
    assert!(
        seq.iter().all(|&(o, _)| o == 0),
        "the looped order never advances: {seq:?}"
    );
}

#[test]
fn with_start_clamps_a_row_past_the_break() {
    // "Play from cursor" past the break starts at the order's last played row.
    let mut song = song(8, &[[0, 0, 0], [1, 1, 1]]);
    put_break(&mut song, 0, 0, 2, 0, 0);

    let mut engine = Engine::with_start(Arc::new(song), HOST_RATE, true, 0, 5);
    assert_eq!(engine.position(), (0, 2), "the row clamps to the break row");

    let mut seq: Vec<(usize, usize)> = Vec::new();
    for _ in 0..FRAMES {
        let _ = engine.next_dac();
        let pos = engine.position();
        if seq.last() != Some(&pos) {
            seq.push(pos);
        }
    }
    assert_eq!(seq.first(), Some(&(0, 2)), "the break row sounds: {seq:?}");
    assert_transition(&seq, (0, 2), (1, 0));
}
