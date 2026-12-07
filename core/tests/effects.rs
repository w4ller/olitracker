//! Step 6: effect columns (`Row::effects` + `Song::effect_columns`).
//!
//! Verifies that only column 0 is exported (as before) and that everything the
//! exporter ignores is reported, not silently dropped: extra-column effects are
//! counted in `ExportReport::ignored_extra_columns`, and column-0 effects whose
//! kind is not in the target's `allowed_effects` in `ignored_unsupported`. Byte
//! output is unchanged by extra columns.

use olitracker_core::engine::Timing;
use olitracker_core::song::*;
use olitracker_core::th3;

/// Minimal valid 0x03 song: one single-row-per-channel pattern, one order, a
/// note on channel 0 so the export is non-trivial.
fn song_0x03(rows: usize) -> Song {
    let mut song = Song::new(Target::Th3V03);
    song.pattern_length = rows;
    song.patterns = vec![
        vec![Pattern::new(rows)],
        vec![Pattern::new(rows)],
        vec![Pattern::new(rows)],
    ];
    song.orders = vec![[0, 0, 0]];
    let r = &mut song.patterns[0][0].rows[0];
    r.note = Some(36);
    r.instrument = Some(0);
    r.volume = Some(15);
    song
}

/// Byte offset of the 0x03 order table: 14-byte header + (tempo events * 4).
fn order_table_offset_0x03(bin: &[u8]) -> usize {
    let events = u16::from_be_bytes([bin[12], bin[13]]) as usize;
    14 + events * 4
}

/// Play length of the first order (offset 3 within the 4-byte order entry).
fn first_order_play_length_0x03(bin: &[u8]) -> u8 {
    bin[order_table_offset_0x03(bin) + 3]
}

#[test]
fn extra_column_effect_is_ignored_by_export_and_counted() {
    // Base song has no effects at all.
    let base = song_0x03(8);

    // Same song, plus a would-be BPM effect in column 1 (storage/editor only).
    let mut extra = song_0x03(8);
    extra.patterns[0][0].rows[0].set_effect(
        1,
        Some(Effect {
            kind: EFFECT_BPM,
            param: 200,
        }),
    );

    let (bin_base, report_base) = th3::export_with_report(&base).expect("export base");
    let (bin_extra, report_extra) = th3::export_with_report(&extra).expect("export extra");

    // Extra columns never change the bytes: the export reads only column 0.
    assert_eq!(
        bin_extra, bin_base,
        "extra-column effects must not change the exported bytes"
    );
    // `export` is exactly `export_with_report(..).0`.
    assert_eq!(th3::export(&extra).expect("export"), bin_extra);

    assert_eq!(
        report_base,
        th3::ExportReport::default(),
        "no effects -> empty report"
    );
    assert_eq!(
        report_extra,
        th3::ExportReport {
            ignored_extra_columns: 1,
            ignored_unsupported: 0,
        },
        "the one column-1 effect must be reported as ignored"
    );
}

#[test]
fn unsupported_column0_effect_is_ignored_and_counted() {
    // A column-0 effect whose kind is not in the target's allowed set (0x01 is
    // not break/BPM) must be reported, never applied, and never change the bytes.
    let base = song_0x03(8);
    let mut song = song_0x03(8);
    song.patterns[0][0].rows[0].set_effect(
        0,
        Some(Effect {
            kind: 0x01,
            param: 7,
        }),
    );

    let (bin_base, _) = th3::export_with_report(&base).expect("export base");
    let (bin, report) = th3::export_with_report(&song).expect("export");

    assert_eq!(
        bin, bin_base,
        "an unsupported column-0 effect must not change the export"
    );
    assert_eq!(report.ignored_unsupported, 1);
    assert_eq!(report.ignored_extra_columns, 0);
    // 0x01 is indeed outside the target's allowed effects.
    assert!(!Target::Th3V03.profile().allowed_effects.contains(&0x01));
}

#[test]
fn column0_bpm_effect_is_honored_but_column1_is_not() {
    // BPM 150 via a column-0 effect (0xF0) should set the row-0 tempo event to the
    // legacy `samples_per_row` for BPM 150.
    let spr_150 = Timing::for_target(Target::Th3V03).samples_per_row(150) as u16;

    let mut col0 = song_0x03(8);
    col0.patterns[0][0].rows[0].set_effect(
        0,
        Some(Effect {
            kind: EFFECT_BPM,
            param: 150,
        }),
    );
    let bin0 = th3::export(&col0).expect("export col0");
    assert_eq!(
        th3::tempo_samples_per_row(&bin0, 0),
        Some(spr_150),
        "column-0 BPM effect must set the tempo table"
    );

    // Same effect in column 1 must be ignored (tempo stays at the song BPM 120).
    let spr_120 = Timing::for_target(Target::Th3V03).samples_per_row(120) as u16;
    let mut col1 = song_0x03(8);
    col1.patterns[0][0].rows[0].set_effect(
        1,
        Some(Effect {
            kind: EFFECT_BPM,
            param: 150,
        }),
    );
    let bin1 = th3::export(&col1).expect("export col1");
    assert_eq!(
        th3::tempo_samples_per_row(&bin1, 0),
        Some(spr_120),
        "column-1 BPM effect must be ignored"
    );
    assert_ne!(spr_150, spr_120, "test must distinguish the two tempos");
}

#[test]
fn column0_break_truncates_order_length_but_column1_does_not() {
    // 8-row patterns; a column-0 break on row 2 makes the first order 3 rows long.
    let mut break0 = song_0x03(8);
    break0.patterns[0][0].rows[2].set_effect(
        0,
        Some(Effect {
            kind: EFFECT_BREAK,
            param: 0,
        }),
    );
    let bin0 = th3::export(&break0).expect("export col0 break");
    assert_eq!(
        first_order_play_length_0x03(&bin0),
        3,
        "column-0 break at row 2 -> play length 3"
    );

    // Without a break the order is the full 8 rows.
    let plain = song_0x03(8);
    let bin_plain = th3::export(&plain).expect("export plain");
    assert_eq!(first_order_play_length_0x03(&bin_plain), 8);

    // A break in column 1 is ignored: the order stays 8 rows.
    let mut break1 = song_0x03(8);
    break1.patterns[0][0].rows[2].set_effect(
        1,
        Some(Effect {
            kind: EFFECT_BREAK,
            param: 0,
        }),
    );
    let bin1 = th3::export(&break1).expect("export col1 break");
    assert_eq!(
        first_order_play_length_0x03(&bin1),
        8,
        "column-1 break must be ignored"
    );
}

