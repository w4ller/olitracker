//! Variant profile registry consistency.
//!
//! Every [`Target`] must resolve to a registered [`VariantProfile`] via
//! `for_variant(target.variant_id())`, and the profile's own `variant_id` /
//! `name` must agree with the target. Unknown IDs must return `None`.

use olitracker_core::song::Target;
use olitracker_core::variant::{for_variant, VARIANTS_PROFILE};

/// All TH3 variants exercised by the exporters.
const ALL_TARGETS: [Target; 3] = [Target::Th3V03, Target::Th3V04, Target::Th3V05];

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
    // No registry entry for ids that are not real TH3 variants.
    for id in [0x00u8, 0x01, 0x02, 0x06, 0x7F, 0xFF] {
        assert!(
            for_variant(id).is_none(),
            "expected no VariantProfile for {id:#04x}"
        );
    }
}

#[test]
fn registry_ids_are_unique() {
    for (i, a) in VARIANTS_PROFILE.iter().enumerate() {
        for b in &VARIANTS_PROFILE[i + 1..] {
            assert_ne!(a.variant_id, b.variant_id, "duplicate variant_id in registry");
        }
    }
}
