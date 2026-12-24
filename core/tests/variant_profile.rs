//! Variant profile registry consistency.
//!
//! Every [`Target`] must resolve to a registered [`VariantProfile`] via
//! `for_variant(target.variant_id())`, and the profile's own `variant_id` /
//! `name` must agree with the target. Unknown IDs must return `None`.

use olitracker_core::song::Target;
use olitracker_core::variant::{for_variant, VARIANTS_PROFILE};

/// All TH3 variants the crate can represent (0x06 is the experimental target).
const ALL_TARGETS: [Target; 4] = [
    Target::Th3V03,
    Target::Th3V04,
    Target::Th3V05,
    Target::Th3V06,
];

#[test]
fn every_target_resolves_to_matching_profile() {
    for target in ALL_TARGETS {
        let id = target.variant_id();
        let profile = for_variant(id)
            .unwrap_or_else(|| panic!("no VariantProfile registered for {id:#04x}"));
        assert_eq!(
            profile.variant_id, id,
            "profile.variant_id {:#04x} != target {id:#04x}",
            profile.variant_id
        );
        assert_eq!(
            profile.name,
            target.name(),
            "profile.name mismatch for {id:#04x}"
        );
    }
}

#[test]
fn unknown_variant_id_returns_none() {
    // No registry entry for ids that are not real TH3 variants. 0x06 is
    // registered now (experimental target); 0x07 is the next free ID.
    for id in [0x00u8, 0x01, 0x02, 0x07, 0x7F, 0xFF] {
        assert!(
            for_variant(id).is_none(),
            "expected no VariantProfile for {id:#04x}"
        );
    }
}

#[test]
fn v06_profile_declares_the_experimental_layout() {
    let p = for_variant(0x06).expect("0x06 must be registered");
    assert_eq!(p.name, "Th3V06");
    assert_eq!(p.record_stride, 6, "0x06 records carry an fx pair");
    assert_eq!(p.header_len, 15);
    assert_eq!(p.tempo_count_off, 13);
    assert_eq!(p.tempo_table_off, 15);
    assert_eq!(p.ticks_per_row, 6);
    assert_eq!(p.fixed_freq_entries, Some(97));
    assert_eq!(p.allowed_effects, &[0x00, 0x01, 0x02]);
    assert_eq!(p.volume_only_channels, 0b011, "channels 0/1 only");
    assert_eq!(p.ch2_pcm_note_off, 0x60);
    assert_eq!(p.ch2_pcm_note_inherit, 0xFF);
}

#[test]
fn registry_ids_are_unique() {
    for (i, a) in VARIANTS_PROFILE.iter().enumerate() {
        for b in &VARIANTS_PROFILE[i + 1..] {
            assert_ne!(a.variant_id, b.variant_id, "duplicate variant_id in registry");
        }
    }
}
