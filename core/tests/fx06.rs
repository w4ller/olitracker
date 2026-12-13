//! Unit tests for the pure 0x06 fx simulator (`core::fx`).
//!
//! The reference is the player's own `oliv3_NextRow` / `oliv3_ProcessTick`
//! (mirrored by `refTick`/`refFineTable` in `tools/emulate_fx06.js`). These
//! tests use a synthetic, monotone 97-entry frequency table so every expected
//! value is computed independently from the documented formulas.

use olitracker_core::fx::*;

/// Deterministic synthetic frequency table: `t[n] = 0x0100 + n*0x0101`
/// (monotone, distinct, non-zero), pause slot 0.
fn table() -> [u16; 97] {
    let mut t = [0u16; 97];
    for (n, slot) in t.iter_mut().enumerate().take(96) {
        *slot = 0x0100u16.wrapping_add((n as u16).wrapping_mul(0x0101));
    }
    t
}

fn rec(note: u8, ins: u8, vol: u8, fx_type: u8, fx_param: u8) -> Record {
    Record {
        note,
        ins,
        vol,
        fx_type,
        fx_param,
        repeat: 0,
    }
}

/// Fine entry for a raw note and 1/32 fraction, computed from the formula.
fn fine(t: &[u16; 97], note: usize, frac: u32) -> u16 {
    let base = t[note] as u32;
    let diff = if note != 95 && t[note + 1] >= t[note] {
        (t[note + 1] - t[note]) as u32
    } else {
        0
    };
    (base + diff * frac / 32) as u16
}

#[test]
fn record_parses_and_normalizes_the_zero_pair() {
    let r = Record::parse(&[48, 2, 14, 0x00, 0x00, 7]);
    assert_eq!(r.note, 48);
    assert_eq!(r.ins, 2);
    assert_eq!(r.vol, 14);
    assert_eq!(r.fx_type, 0x00);
    assert_eq!(r.fx_param, 0x00);
    assert_eq!(r.repeat, 7);
    assert_eq!(r.normalized_fx(), (FX_NONE, 0));
    // A slide with a zero delta keeps its type (the player keeps it too).
    let slide = Record::parse(&[48, 0, 14, 0x01, 0x00, 0]);
    assert_eq!(slide.normalized_fx(), (0x01, 0x00));
}

#[test]
fn fine_table_matches_the_reference_formula() {
    let t = table();
    let fs = FxState::new(&t);
    let fine_tab = fs.fine();
    for note in [0usize, 1, 36, 60, 94, 95] {
        for frac in [0u32, 1, 7, 16, 31] {
            assert_eq!(
                fine_tab[note * 32 + frac as usize],
                fine(&t, note, frac),
                "note {note} fraction {frac}"
            );
        }
    }
    // Note 95 is a flat block: freq[96] is the PAUSE slot, never an anchor.
    for frac in 0..32 {
        assert_eq!(fine_tab[95 * 32 + frac], t[95]);
    }
    // Saturation: note 96 (PAUSE) maps to note 95 fraction 0.
    assert_eq!(note_base(96), FINE_PMAX);
    assert_eq!(fs.fine_at(FINE_PMAX), t[95]);
}

#[test]
fn fine_table_treats_a_non_monotone_dip_as_flat() {
    let mut t = table();
    t[20] = t[19].saturating_sub(5); // dip: block 19 must stay flat
    let fs = FxState::new(&t);
    for frac in 0..32 {
        assert_eq!(fs.fine()[19 * 32 + frac], t[19], "block 19 fraction {frac}");
    }
}

#[test]
fn arpeggio_cycles_three_phases_with_clamped_offsets() {
    let t = table();
    let mut fs = FxState::new(&t);
    // note 48, param 0x25 -> offsets [0, 2, 5].
    let load = fs.load_wavetable(0, &rec(48, 0, 14, 0x00, 0x25), false);
    assert_eq!(load.note, NoteAction::New(48));
    assert_eq!(fs.channels[0].arp_off, [0, 2, 5]);

    let base = note_base(48);
    let expected = [
        fine(&t, 48, 0),
        fine(&t, 50, 0),
        fine(&t, 53, 0),
        fine(&t, 48, 0),
        fine(&t, 50, 0),
        fine(&t, 53, 0),
    ];
    let expected_phase = [1u8, 2, 0, 1, 2, 0];
    for (i, (freq, phase)) in expected.iter().zip(expected_phase).enumerate() {
        let tick = fs.tick(0);
        assert_eq!(tick.freq, *freq, "tick {i}");
        assert_eq!(tick.arp_phase, phase, "tick {i}");
        assert_eq!(tick.slide_ptr, base, "the arpeggio never moves slidePtr");
        assert_eq!(tick.note, 48);
    }
}

#[test]
fn slide_up_moves_by_two_param_and_clamps_at_pmax() {
    let t = table();
    let mut fs = FxState::new(&t);
    // Note 94: base 0x8000 + 94*64 = 0x9780; +510 would pass FINE_PMAX.
    fs.load_wavetable(0, &rec(94, 0, 14, 0x01, 0xFF), false);
    let base = note_base(94);
    let tick = fs.tick(0);
    assert_eq!(tick.slide_ptr, FINE_PMAX, "slide up clamps at note 95");
    assert_eq!(tick.freq, t[95]);
    // A smaller delta advances by exactly 2*param bytes.
    let mut fs = FxState::new(&t);
    fs.load_wavetable(0, &rec(40, 0, 14, 0x01, 7), false);
    let tick = fs.tick(0);
    assert_eq!(tick.slide_ptr, note_base(40) + 14);
    assert_eq!(tick.freq, fs.fine_at(note_base(40) + 14));
    assert_ne!(base, tick.slide_ptr);
}

#[test]
fn slide_down_moves_by_two_param_and_clamps_at_base() {
    let t = table();
    let mut fs = FxState::new(&t);
    fs.load_wavetable(0, &rec(0, 0, 14, 0x02, 0xFF), false);
    let tick = fs.tick(0);
    assert_eq!(tick.slide_ptr, FINE_BASE, "slide down clamps at note 0");
    assert_eq!(tick.freq, t[0]);
    // A smaller delta walks down exactly 2*param bytes.
    let mut fs = FxState::new(&t);
    fs.load_wavetable(0, &rec(48, 0, 14, 0x02, 10), false);
    let tick = fs.tick(0);
    assert_eq!(tick.slide_ptr, note_base(48) - 20);
    assert_eq!(tick.freq, fs.fine_at(note_base(48) - 20));
}

#[test]
fn no_effect_pair_keeps_frequency_and_slide_position() {
    let t = table();
    let mut fs = FxState::new(&t);
    // A new note with a (0x00, 0x00) pair is normalized to FX_NONE and plays the
    // plain note frequency.
    fs.load_wavetable(0, &rec(48, 0, 14, 0x00, 0x00), false);
    assert_eq!(fs.channels[0].fx_type, FX_NONE);
    assert_eq!(fs.tick(0).freq, t[48]);

    // A slide leaves a position that a *keep* row with a (0x00, 0x00) pair
    // (also FX_NONE) must not move.
    fs.load_wavetable(0, &rec(48, 0, 14, 0x02, 4), false);
    let slid = fs.tick(0);
    let load = fs.load_wavetable(0, &rec(0xFE, 0, 14, 0x00, 0x00), false);
    assert_eq!(load.note, NoteAction::Keep);
    assert_eq!(fs.channels[0].fx_type, FX_NONE);
    let tick = fs.tick(0);
    assert_eq!(tick.slide_ptr, slid.slide_ptr);
    assert_eq!(tick.freq, slid.freq);
}

#[test]
fn keep_preserves_note_slide_frequency_and_arp_phase() {
    let t = table();
    let mut fs = FxState::new(&t);
    fs.load_wavetable(0, &rec(48, 0, 14, 0x02, 4), false);
    let slid = fs.tick(0);
    // A keep record carries no new note; its fx pair is applied (0x03/none).
    let load = fs.load_wavetable(0, &rec(0xFE, 0, 12, 0x03, 0), false);
    assert_eq!(load.note, NoteAction::Keep);
    assert_eq!(load.ins, Some(0));
    assert_eq!(load.volume, Some(12));
    let tick = fs.tick(0);
    assert_eq!(tick.note, 48);
    assert_eq!(tick.slide_ptr, slid.slide_ptr);
    assert_eq!(tick.freq, slid.freq);
    assert_eq!(tick.arp_phase, slid.arp_phase);
}

#[test]
fn a_new_note_retriggers_the_slide_position_and_arp_phase() {
    let t = table();
    let mut fs = FxState::new(&t);
    fs.load_wavetable(0, &rec(48, 0, 14, 0x00, 0x25), false);
    fs.tick(0);
    fs.tick(0); // arp phase now 2
    let load = fs.load_wavetable(0, &rec(60, 0, 14, 0x00, 0x25), false);
    assert_eq!(load.note, NoteAction::New(60));
    assert_eq!(fs.channels[0].slide_ptr, note_base(60));
    assert_eq!(fs.channels[0].freq, t[60]);
    assert_eq!(fs.channels[0].arp_phase, 0);
}

#[test]
fn volume_only_keeps_the_note_and_masks_the_volume_index() {
    let t = table();
    let mut fs = FxState::new(&t);
    fs.load_wavetable(0, &rec(48, 0, 14, 0x03, 0), false);
    // Bit 7 set: the note/ins bytes are ignored, the volume is masked to 4 bits,
    // and the slide position/frequency are untouched. The fx pair still applies.
    let load = fs.load_wavetable(0, &rec(0x00, 0x00, 0x80 | 12, 0x03, 0), false);
    assert_eq!(load.note, NoteAction::Keep);
    assert_eq!(load.ins, None);
    assert_eq!(load.volume, Some(12));
    assert!(load.volume_only);
    let tick = fs.tick(0);
    assert_eq!(tick.note, 48);
    assert_eq!(tick.slide_ptr, note_base(48));
    assert_eq!(tick.freq, t[48]);
}

#[test]
fn channel2_wavetable_off_and_legacy_keep() {
    let t = table();
    let mut fs = FxState::new(&t);
    fs.load_wavetable(2, &rec(48, 0x81, 14, 0x03, 0), true);
    assert_eq!(fs.channels[2].note, 48);
    assert_eq!(fs.channels[2].freq, t[48]);
    // 0xFE and the legacy 0xFF are keeps on channel 2.
    assert_eq!(
        fs.load_wavetable(2, &rec(0xFE, 0x81, 14, 0x03, 0), true).note,
        NoteAction::Keep
    );
    assert_eq!(
        fs.load_wavetable(2, &rec(0xFF, 0x81, 14, 0x03, 0), true).note,
        NoteAction::Keep
    );
    // 0x60 is OFF on channel 2 (never a pause note).
    let off = fs.load_wavetable(2, &rec(0x60, 0x81, 14, 0x03, 0), true);
    assert_eq!(off.note, NoteAction::Off);
    assert_eq!(fs.channels[2].freq, 0);
    assert_eq!(fs.channels[2].fx_type, FX_NONE);
    // On channel 0 the same byte is the pause note.
    let pause = fs.load_wavetable(0, &rec(0x60, 0, 14, 0x03, 0), false);
    assert_eq!(pause.note, NoteAction::New(96));
    assert_eq!(fs.channels[0].freq, 0);
}

#[test]
fn sample_path_forces_no_effect_and_handles_continue_and_off() {
    let t = table();
    let mut fs = FxState::new(&t);
    let load = fs.load_sample(&rec(48, 1, 14, 0x01, 5));
    assert_eq!(load.note, NoteAction::New(48));
    assert_eq!(load.ins, Some(1));
    assert_eq!(fs.channels[2].fx_type, FX_NONE);
    let tick = fs.tick(2);
    assert_eq!(tick.freq, t[48], "sample path keeps the PCM increment");
    assert_eq!(tick.slide_ptr, FINE_BASE, "sample path must not slide");
    assert_eq!(fs.load_sample(&rec(0xFF, 1, 14, 0x00, 0)).note, NoteAction::Keep);
    assert_eq!(fs.load_sample(&rec(0x60, 1, 14, 0x00, 0)).note, NoteAction::Off);
    assert_eq!(fs.channels[2].freq, 0);
}

