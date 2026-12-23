use std::fs;
use std::path::{Path, PathBuf};

use olitracker_core::mc6809::DAC_DATA;
use olitracker_core::mc6809_player::{
    Player, IMAGE_BASE, MAX_SONG_BYTES, SONG_BASE, SONG_IMAGE_OFFSET,
};
use olitracker_core::player_catalog::{Mc6809PlayerSpec, PLAYER_FX06};
use olitracker_core::sha256;
use olitracker_core::wav;

const FX_FIXTURE: &str = "spike_6809_main_pcm_loop_fx06.bin";
const SYNTH_FIXTURE: &str = "spike_6809_main_pcm_loop_fx06_synth.bin";

const FX_FIXTURE_BYTES: usize = 7_925;
const SYNTH_FIXTURE_BYTES: usize = 6_068;
const FX_FIXTURE_SHA256: &str =
    "acb60526330f4ff2041fecdcc564081d7b502f11127d47d1aef4ad0c3a600357";
const SYNTH_FIXTURE_SHA256: &str =
    "dc2c9cd832e491fe04628929061bc69b31798f13b22e7c81489769869c438c93";
const FX06_TEMPLATE_SHA256: &str =
    "548d7c9ca4701e4f1d727421e2bd8fea8df6559cc0d914e8a481fc167d260999";

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn fixture(name: &str) -> Vec<u8> {
    fs::read(fixtures_dir().join(name)).expect("read fixture image")
}

#[test]
fn catalog_image_matches_the_committed_fixture_bytes_and_sha256() {
    let fx = fixture(FX_FIXTURE);
    assert_eq!(
        PLAYER_FX06.image,
        fx.as_slice(),
        "catalog must embed the committed fx06 fixture bytes verbatim"
    );
    assert_eq!(PLAYER_FX06.image.len(), FX_FIXTURE_BYTES);
    assert_eq!(sha256::hex(PLAYER_FX06.image), FX_FIXTURE_SHA256);
    assert_eq!(sha256::hex(&fx), FX_FIXTURE_SHA256);

    // The synth fixture is not a separate player binary: its code template
    // ($2100..$30FF, file bytes 0..4096) is byte-identical to the fx06 one.
    let synth = fixture(SYNTH_FIXTURE);
    assert_eq!(synth.len(), SYNTH_FIXTURE_BYTES);
    assert_eq!(sha256::hex(&synth), SYNTH_FIXTURE_SHA256);
    let template_len = PLAYER_FX06.song_image_offset;
    assert_eq!(template_len, 4096);
    assert_eq!(
        &fx[..template_len],
        &synth[..template_len],
        "both committed fixtures must carry the same 0x06 player template"
    );
    assert_eq!(
        sha256::hex(&synth[..template_len]),
        FX06_TEMPLATE_SHA256
    );
}

#[test]
fn catalog_spec_constants_match_the_player_module_constants() {
    let spec: &Mc6809PlayerSpec = &PLAYER_FX06;
    assert_eq!(spec.name, "fx06");
    assert_eq!(spec.variant, 0x06);
    assert_eq!(spec.image_base, 0x2100);
    assert_eq!(spec.image_base, IMAGE_BASE);
    assert_eq!(spec.entry, 0x2100);
    assert_eq!(spec.entry, IMAGE_BASE);
    assert_eq!(spec.song_image_offset, 0x1000);
    assert_eq!(spec.song_image_offset, SONG_IMAGE_OFFSET);
    assert_eq!(spec.song_max, 0x4F00);
    assert_eq!(spec.song_max, MAX_SONG_BYTES);
    assert_eq!(spec.song_max, 0x8000 - 0x3100);
    assert_eq!(SONG_BASE as usize + spec.song_max, 0x8000);
    assert_eq!(
        spec.image_base as usize + spec.song_image_offset,
        SONG_BASE as usize
    );
    assert_eq!(spec.stack_init, 0x5FFF);
    assert_eq!(spec.dac_addr, 0xA7CD);
    assert_eq!(spec.dac_addr, DAC_DATA);
}

fn assert_render_matches_from_image(spec: &'static Mc6809PlayerSpec, fixture_name: &str) {
    let image = fixture(fixture_name);
    let raw = &image[spec.song_image_offset..];
    let from_spec = Player::from_spec(spec).expect("load player from catalog spec");
    let from_image = Player::from_image(&image).expect("load player from image bytes");
    let frames = 4_096;
    let spec_samples = from_spec
        .render_raw(raw, 48_000, frames)
        .expect("render from spec");
    let image_samples = from_image
        .render_raw(raw, 48_000, frames)
        .expect("render from image");
    assert_eq!(
        spec_samples, image_samples,
        "{fixture_name}: from_spec and from_image renders must be byte-for-byte identical"
    );
    assert_eq!(
        wav::to_wav_mono16(&spec_samples, 48_000),
        wav::to_wav_mono16(&image_samples, 48_000),
        "{fixture_name}: rendered WAV bytes must be identical"
    );
}

#[test]
fn from_spec_render_matches_from_image_on_both_fixtures() {
    assert_render_matches_from_image(&PLAYER_FX06, FX_FIXTURE);
    assert_render_matches_from_image(&PLAYER_FX06, SYNTH_FIXTURE);
}
