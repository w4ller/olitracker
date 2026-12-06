//! Naming of `TempoMode`: user-facing as "Legacy" (default) / "Exact", and the
//! pre-rename spelling "FurnaceCompat" must still load as `Legacy` so old project
//! files keep working.

use olitracker_core::song::TempoMode;

#[test]
fn names_round_trip() {
    for mode in [TempoMode::Legacy, TempoMode::Exact] {
        assert_eq!(TempoMode::from_name(mode.name()), Some(mode), "{mode:?}");
    }
    assert_eq!(TempoMode::Legacy.name(), "Legacy");
    assert_eq!(TempoMode::Exact.name(), "Exact");
}

#[test]
fn default_is_legacy() {
    assert_eq!(TempoMode::default(), TempoMode::Legacy);
}

#[test]
fn legacy_accepts_old_furnacecompat_spellings() {
    for old in [
        "FurnaceCompat",
        "furnacecompat",
        "furnace_compat",
        "furnace-compat",
        "  FurnaceCompat ",
    ] {
        assert_eq!(
            TempoMode::from_name(old),
            Some(TempoMode::Legacy),
            "old spelling {old:?} should load as Legacy"
        );
    }
    assert_eq!(TempoMode::from_name("Exact"), Some(TempoMode::Exact));
    assert_eq!(TempoMode::from_name("nonsense"), None);
}
