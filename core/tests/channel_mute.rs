//! Per-channel **audio mute** (`Engine::set_muted`): engine-level behaviour.
//!
//! Mute is a mix switch on the playing engine, not song data. These tests drive
//! the public `Engine` API the way the UI does (the grid header toggles reach the
//! live engine through the shared mixer state) and pin the three promises of the
//! feature:
//!
//! 1. a muted channel is **removed from the mix** and nothing else about the
//!    output changes,
//! 2. the row clock, the order flow and therefore tempo events/breaks/loops are
//!    **identical** muted or audible (only the output is dropped), and
//! 3. the mute has **no effect on the exporter**: `th3::export` takes a `Song`
//!    and never sees an engine, so the bytes (and the self-check derived from
//!    them) are unchanged.

use std::sync::Arc;

use olitracker_core::engine::Engine;
use olitracker_core::song::*;
use olitracker_core::th3;

const HOST_RATE: u32 = 48_000;

/// The same note on all three channels, so every channel contributes the same
/// amount and a mute is exactly one third of the mix.
fn three_channel_song() -> Song {
    let mut song = Song::new(Target::Th3V03);
    song.pattern_length = 16;
    song.patterns = vec![
        vec![Pattern::new(16)],
        vec![Pattern::new(16)],
        vec![Pattern::new(16)],
    ];
    for ch in 0..song.target.channel_count() {
        let row = &mut song.patterns[ch][0].rows[0];
        row.note = Some(36);
        row.instrument = Some(0);
        row.volume = Some(15);
    }
    song
}

fn engine(song: &Song, mutes: [bool; 3], loop_playback: bool) -> Engine {
    let mut engine = Engine::new(Arc::new(song.clone()), HOST_RATE, loop_playback);
    for (ch, muted) in mutes.iter().enumerate() {
        engine.set_muted(ch, *muted);
    }
    engine
}

/// Render `frames` host samples with `mutes` applied.
fn render(song: &Song, frames: usize, mutes: [bool; 3]) -> Vec<u8> {
    let mut engine = engine(song, mutes, true);
    (0..frames).map(|_| engine.next_dac()).collect()
}

/// True when `a` and `b` differ in at least one frame.
fn differs(a: &[u8], b: &[u8]) -> bool {
    a.iter().zip(b).any(|(x, y)| x != y)
}

#[test]
fn a_muted_channel_is_removed_from_the_mix_and_the_rest_is_unchanged() {
    let song = three_channel_song();
    let frames = 20_000;
    let audible = render(&song, frames, [false; 3]);
    // One channel alone, then two: muting is exactly "leave these out".
    let one = render(&song, frames, [true, true, false]);
    let two = render(&song, frames, [true, false, false]);
    let none = render(&song, frames, [true; 3]);

    assert!(audible.iter().any(|&d| d > 0), "the song sounds unmuted");
    assert!(one.iter().any(|&d| d > 0), "one audible channel still sounds");
    for i in 0..frames {
        assert_eq!(
            two[i] as u16 + one[i] as u16,
            audible[i] as u16,
            "frame {i}: the mute removed exactly one channel's output"
        );
        assert_eq!(none[i], 0, "frame {i}: every channel muted is silence (DAC 0)");
        assert!(
            two[i] <= audible[i] && one[i] <= audible[i],
            "frame {i}: muting only ever lowers the mix"
        );
    }
    // Muting one channel actually changed the mix somewhere (not a no-op test).
    assert!(differs(&audible, &two), "the mute was audible");
}

#[test]
fn muting_while_playing_is_a_mix_switch_not_a_restart() {
    // The same engine ticks on while one channel is muted, then unmutes: the
    // frames after the unmute must match an unmuted run *exactly*, because the
    // muted channel's phase kept advancing (no restart, no re-sync, no gap).
    let song = three_channel_song();
    let frames = 25_000;
    let unmuted = render(&song, frames, [false; 3]);

    let mut engine = engine(&song, [false; 3], true);
    let half = frames / 2;
    let mut out: Vec<u8> = Vec::with_capacity(frames);
    for i in 0..frames {
        if i == 0 {
            engine.set_muted(0, true);
        }
        if i == half {
            engine.set_muted(0, false);
        }
        out.push(engine.next_dac());
    }

    assert_eq!(
        &out[half..],
        &unmuted[half..],
        "an unmute resumes exactly where an unmuted run would be"
    );
    assert!(
        out[..half].iter().zip(&unmuted).all(|(a, b)| a <= b),
        "the muted half never exceeds the unmuted mix"
    );
    assert!(
        differs(&unmuted[..half], &out[..half]),
        "the mute was in effect during the first half"
    );
}

#[test]
fn mute_does_not_change_the_row_clock_the_flow_or_the_finish_frame() {
    // A 3-order song with a 0xF0 (BPM) effect on channel 0 and a 0x0D (break)
    // effect on channel 1: the playhead sequence and the frame the song ends on
    // must be identical muted or audible. Mute is applied after the row is
    // decoded, so muting channel 0 can never drop its tempo/flow effects.
    let mut song = three_channel_song();
    song.pattern_length = 4;
    song.patterns = vec![
        vec![Pattern::new(4)],
        vec![Pattern::new(4)],
        vec![Pattern::new(4)],
    ];
    for ch in 0..3 {
        song.patterns[ch][0].rows[0].note = Some(36 + ch as u8);
        song.patterns[ch][0].rows[0].instrument = Some(0);
        song.patterns[ch][0].rows[0].volume = Some(15);
    }
    song.patterns[0][0].rows[2].set_effect(0, Some(Effect { kind: EFFECT_BPM, param: 150 }));
    song.patterns[1][0].rows[3].set_effect(0, Some(Effect { kind: EFFECT_BREAK, param: 0 }));
    song.orders = vec![[0, 0, 0], [0, 0, 0], [0, 0, 0]];

    // `loop_playback = false` so the run also has an end frame to compare.
    let frames = 200_000;
    let run = |mutes: [bool; 3]| {
        let mut engine = engine(&song, mutes, false);
        let mut dac = Vec::with_capacity(frames);
        let mut playhead = Vec::with_capacity(frames);
        let mut finished_at = None;
        for i in 0..frames {
            dac.push(engine.next_dac());
            if engine.is_finished() && finished_at.is_none() {
                finished_at = Some(i);
            }
            playhead.push(engine.position());
        }
        (dac, playhead, finished_at)
    };

    let (audible_dac, audible_pos, audible_end) = run([false; 3]);
    let (muted_dac, muted_pos, muted_end) = run([true; 3]);

    assert_eq!(audible_pos, muted_pos, "the playhead sequence is identical");
    assert_eq!(
        audible_end, muted_end,
        "the song ends on the same frame muted or audible"
    );
    assert!(
        audible_end.is_some(),
        "the run is long enough to reach the end of the song"
    );
    assert_eq!(muted_dac.len(), audible_dac.len());
    assert!(
        muted_dac.iter().all(|&d| d == 0),
        "every channel muted leaves only the DAC bottom rail"
    );
    assert!(
        differs(&audible_dac, &muted_dac),
        "the audible run did produce output"
    );
    // The playhead really moved through all three orders (not a one-row song).
    let max_order = muted_pos.iter().map(|(o, _)| *o).max().unwrap_or(0);
    assert_eq!(max_order, 2, "playback reached the last order");
}

#[test]
fn muting_never_changes_the_exported_bytes() {
    // The exporter takes a `Song`; the mute lives in the engine, so the bytes and
    // the round-trip self-check derived from them cannot depend on it.
    let song = three_channel_song();
    let reference = th3::export(&song).expect("the song exports");
    let (reference_bin, _) = th3::export_with_report(&song).expect("the report exports");

    let mut playing = engine(&song, [true; 3], true);
    playing.render(5_000);
    assert_eq!(
        th3::export(&song).expect("the song re-exports"),
        reference,
        "exporting while channels are muted produces the same bytes"
    );
    assert_eq!(reference_bin, reference, "export and export_with_report agree");
}

#[test]
fn mute_state_is_per_channel_and_ignores_out_of_range_channels() {
    let song = three_channel_song();
    let mut engine = Engine::new(Arc::new(song), HOST_RATE, true);
    assert_eq!(engine.mutes(), [false; 3], "every channel is audible by default");

    engine.set_muted(1, true);
    assert!(engine.is_muted(1));
    assert!(!engine.is_muted(0), "mute is per channel");
    assert_eq!(engine.mutes(), [false, true, false]);

    engine.set_muted(9, true);
    assert!(!engine.is_muted(9), "an out-of-range channel is not state");
    assert_eq!(engine.mutes(), [false, true, false], "nothing changed");

    engine.set_muted(1, false);
    assert_eq!(engine.mutes(), [false; 3], "a channel can be unmuted again");
}
