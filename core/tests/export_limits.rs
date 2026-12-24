//! Serializer payload-limit tests (Part 1 close-export-loop).
//!
//! Every exportable variant is gated by the generated catalog spec's `song_max`:
//! v03 `0x4000`, v04 `0x6F00`, fx06 `0x4F00`. 0x05 has no catalog spec and keeps
//! its pre-catalog unlimited behavior. `th3::export_payload_len` is the
//! measurement-only helper the UI uses for its capacity indicator; it must never
//! replace the actual export gate.

use olitracker_core::mc6809_player::spec_for_variant;
use olitracker_core::player_catalog::PLAYER_FX06;
use olitracker_core::song::*;
use olitracker_core::th3;
use olitracker_core::th3_v06::SONG_MAX;

/// An incompressible song whose serialized payload exceeds any current catalog
/// ceiling (10 unique 255-row patterns per channel for v03/v04; 16 for v05).
fn oversized_song(target: Target, patterns: usize) -> Song {
    const ROWS: usize = 255;
    let mut song = Song::new(target);
    song.pattern_length = ROWS;
    let mut channels = Vec::new();
    for _ch in 0..3 {
        let mut channel = Vec::new();
        for _p in 0..patterns {
            let mut pattern = Pattern::new(ROWS);
            for (i, row) in pattern.rows.iter_mut().enumerate() {
                row.note = Some(if i % 2 == 0 { 36 } else { 48 });
                row.instrument = Some(0);
                row.volume = Some(15);
            }
            channel.push(pattern);
        }
        channels.push(channel);
    }
    song.patterns = channels;
    song.orders = (0..patterns as u8).map(|i| [i, i, i]).collect();
    song
}

#[test]
fn serializer_enforces_catalog_song_max_for_every_gated_variant() {
    for target in [Target::Th3V03, Target::Th3V04, Target::Th3V06] {
        let spec = spec_for_variant(target.variant_id()).expect("catalog spec");
        let song = oversized_song(target, 10);
        let got = th3::export_payload_len(&song).expect("measure oversized payload");
        assert!(
            got > spec.song_max,
            "{target:?}: fixture payload {got} must exceed catalog max {}",
            spec.song_max
        );

        let err = th3::export(&song).expect_err("oversized export must be refused");
        assert!(
            err.contains(&format!("TH3 0x{:02X} song payload", spec.variant)),
            "{target:?}: error must name the variant: {err}"
        );
        assert!(
            err.contains(&format!("maximum is {}", spec.song_max)),
            "{target:?}: error must report the spec's decimal limit: {err}"
        );
        assert!(
            err.contains(&format!("0x{:04X}", spec.song_max)),
            "{target:?}: error must report the variant's own hex limit: {err}"
        );
        assert!(
            err.contains(&format!("limit ${:04X}", spec.song_limit)),
            "{target:?}: error must report the payload window limit: {err}"
        );

        // The direct variant serializer is the same last-line guard as the
        // dispatcher; both must return the identical limit error.
        let direct = match target {
            Target::Th3V03 => th3::export_v03(&song),
            Target::Th3V04 => th3::export_v04(&song),
            Target::Th3V06 => olitracker_core::th3_v06::serialize_v06(&song),
            other => panic!("unexpected target {other:?}"),
        }
        .expect_err("direct serializer must refuse oversized payload");
        assert_eq!(direct, err);
    }
}

#[test]
fn fx06_serializer_ceiling_is_the_catalog_spec_value() {
    let spec = spec_for_variant(0x06).expect("fx06 catalog spec");
    assert_eq!(spec.song_max, 0x4F00);
    assert_eq!(SONG_MAX, spec.song_max);
    assert_eq!(SONG_MAX, PLAYER_FX06.song_max);
}

#[test]
fn v05_has_no_catalog_engine_limit_and_keeps_exporting() {
    assert!(
        spec_for_variant(0x05).is_none(),
        "0x05 has no catalog player spec"
    );
    let song = oversized_song(Target::Th3V05, 16);
    let len = th3::export_payload_len(&song).expect("measure v05 payload");
    assert!(
        len > 0x4000,
        "fixture must exceed the v03 ceiling to prove the absence of a gate: {len}"
    );
    assert!(
        th3::export(&song).is_ok(),
        "0x05 keeps its pre-catalog export behavior (no catalog spec, no limit)"
    );
}
