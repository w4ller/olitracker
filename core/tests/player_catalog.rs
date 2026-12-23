use std::fs;
use std::path::{Path, PathBuf};

use olitracker_core::mc6809::DAC_DATA;
use olitracker_core::mc6809_player::{
    Player, IMAGE_BASE, MAX_SONG_BYTES, SONG_BASE, SONG_IMAGE_OFFSET,
};
use olitracker_core::player_catalog::{self, Mc6809PlayerSpec, PLAYER_FX06};
use olitracker_core::sha256;
use olitracker_core::variant::for_variant;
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

#[test]
fn catalog_manifest_sha_and_song_geometry_match_the_blob() {
    let fx = fixture(FX_FIXTURE);

    assert_eq!(
        player_catalog::PLAYER_FX06_IMAGE_SHA256, FX_FIXTURE_SHA256,
        "manifest image SHA-256 must match the committed fixture pin"
    );
    assert_eq!(
        sha256::hex(&fx),
        player_catalog::PLAYER_FX06_IMAGE_SHA256,
        "manifest image SHA-256 must match the blob bytes on disk"
    );
    assert_eq!(player_catalog::PLAYER_FX06_IMAGE_BYTES, FX_FIXTURE_BYTES);
    assert_eq!(fx.len(), player_catalog::PLAYER_FX06_IMAGE_BYTES);

    assert_eq!(player_catalog::PLAYER_FX06_CODE_BYTES, 4_096);
    assert_eq!(
        player_catalog::PLAYER_FX06_CODE_BYTES,
        PLAYER_FX06.song_image_offset
    );
    assert_eq!(player_catalog::PLAYER_FX06_CODE_SHA256, FX06_TEMPLATE_SHA256);
    assert_eq!(
        sha256::hex(&fx[..player_catalog::PLAYER_FX06_CODE_BYTES]),
        player_catalog::PLAYER_FX06_CODE_SHA256,
        "manifest code-template SHA-256 must match image[..song_image_offset]"
    );

    assert_eq!(player_catalog::PLAYER_FX06_SONG_BASE, SONG_BASE);
    assert_eq!(
        player_catalog::PLAYER_FX06_SONG_LIMIT,
        olitracker_core::fx::FINE_BASE
    );
    assert_eq!(
        PLAYER_FX06.song_max,
        (player_catalog::PLAYER_FX06_SONG_LIMIT
            - player_catalog::PLAYER_FX06_SONG_BASE) as usize,
        "manifest song_max must equal the song_base-derived payload window"
    );
    assert_eq!(
        player_catalog::PLAYER_FX06_SONG_BASE as usize + PLAYER_FX06.song_max,
        player_catalog::PLAYER_FX06_SONG_LIMIT as usize
    );
    assert_eq!(
        player_catalog::PLAYER_FX06_SONG_BASE as usize + PLAYER_FX06.song_max,
        olitracker_core::fx::FINE_BASE as usize
    );
}

#[test]
fn catalog_manifest_metadata_matches_the_variant_and_player_modules() {
    let profile = for_variant(0x06).expect("0x06 variant profile");

    assert_eq!(player_catalog::PLAYER_FX06_CHANNELS, profile.channels);
    assert_eq!(
        player_catalog::PLAYER_FX06_WAVETABLE_CHANNELS,
        &[0usize, 1][..]
    );
    assert_eq!(player_catalog::PLAYER_FX06_PCM_CHANNELS, &[2usize][..]);
    assert_eq!(
        player_catalog::PLAYER_FX06_VOLUME_ONLY_CHANNELS,
        &[0usize, 1][..]
    );

    let effect_ids: Vec<u8> = player_catalog::PLAYER_FX06_EFFECTS
        .iter()
        .map(|(id, _, _)| *id)
        .collect();
    assert_eq!(
        effect_ids,
        vec![0x00u8, 0x01, 0x02, olitracker_core::fx::FX_NONE]
    );
    for allowed in profile.allowed_effects {
        assert!(
            effect_ids.contains(allowed),
            "manifest effects must include allowed effect 0x{allowed:02X}"
        );
    }

    assert_eq!(player_catalog::PLAYER_FX06_PCM_ENABLED, profile.ch2_pcm_flags);
    assert_eq!(
        player_catalog::PLAYER_FX06_PCM_NOTE_OFF,
        profile.ch2_pcm_note_off
    );
    assert_eq!(
        player_catalog::PLAYER_FX06_PCM_NOTE_INHERIT,
        profile.ch2_pcm_note_inherit
    );
    assert_eq!(
        player_catalog::PLAYER_FX06_PCM_LOOP_START_SENTINEL,
        profile.one_shot_sentinel
    );
    assert_eq!(player_catalog::PLAYER_FX06_PCM_RATE_HZ, 5_000);
    assert_eq!(
        player_catalog::PLAYER_FX06_PCM_NOTE_OFF,
        olitracker_core::fx::CH2_NOTE_OFF
    );
    assert_eq!(
        player_catalog::PLAYER_FX06_PCM_NOTE_INHERIT,
        olitracker_core::fx::LEGACY_KEEP
    );
    assert_eq!(
        player_catalog::PLAYER_FX06_PCM_WAVETABLE_MARKER,
        olitracker_core::fx::WAVETABLE_MARKER
    );
    assert_eq!(player_catalog::PLAYER_FX06_PCM_MODE, "pcm_or_wavetable");
    assert_eq!(player_catalog::PLAYER_FX06_PCM_LOOP, "one_shot");

    assert_eq!(
        player_catalog::PLAYER_FX06_BOOT_STOP_RULE,
        "first_write_to_dac_addr"
    );
    assert_eq!(player_catalog::PLAYER_FX06_BOOT_STOP_DAC_ADDR, DAC_DATA);
    assert!(player_catalog::PLAYER_FX06_BOOT_STOP_CONSUME);
    assert_eq!(player_catalog::PLAYER_FX06_BOOT_CYCLE_LIMIT, 2_000_000);
    assert_eq!(
        player_catalog::PLAYER_FX06_FIRST_WRITE_CYCLE_LIMIT,
        1_000_000
    );

    assert_eq!(player_catalog::PLAYER_FX06_BANK_ENTRY_PAGE, 0);
    assert_eq!(
        player_catalog::PLAYER_FX06_FINE_TABLE_PAGE,
        olitracker_core::mc6809_player::FINE_PAGE
    );
    assert_eq!(
        player_catalog::PLAYER_FX06_FINE_TABLE_BASE,
        olitracker_core::fx::FINE_BASE
    );
    assert_eq!(
        player_catalog::PLAYER_FX06_FINE_TABLE_END,
        olitracker_core::fx::FINE_BASE
            + (olitracker_core::fx::FINE_NOTES as u16 * olitracker_core::fx::FINE_STEP)
            - 1
    );
    assert_eq!(
        player_catalog::PLAYER_FX06_BANK_WINDOW_LO,
        olitracker_core::mc6809::BANK_WINDOW_LO
    );
    assert_eq!(
        player_catalog::PLAYER_FX06_BANK_WINDOW_HI,
        olitracker_core::mc6809::BANK_WINDOW_HI
    );
    assert_eq!(
        player_catalog::PLAYER_FX06_BANK_READ_FAKE,
        olitracker_core::mc6809::BANK_READ_FAKE
    );
    assert_eq!(player_catalog::PLAYER_FX06_BANKING_NOTES.len(), 4);
    assert!(player_catalog::PLAYER_FX06_BANKING_NOTES
        .iter()
        .all(|note| !note.is_empty()));

    assert_eq!(
        player_catalog::PLAYER_FX06_PROVENANCE.repository,
        "olitracker3v_asm"
    );
    assert_eq!(
        player_catalog::PLAYER_FX06_PROVENANCE.source,
        "main_pcm_loop_fx06.asm"
    );
    assert_eq!(player_catalog::PLAYER_FX06_PROVENANCE.branch, "th3-06-fx");
    assert_eq!(
        player_catalog::PLAYER_FX06_PROVENANCE.fixture_commit,
        "3ddb6773ff8c08c6fd523564fe6accdfd69ffe29"
    );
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
