use std::fs;
use std::path::{Path, PathBuf};

use olitracker_core::mc6809::DAC_DATA;
use olitracker_core::mc6809_player::{
    Player, PlayerError, IMAGE_BASE, MAX_SONG_BYTES, SONG_BASE, SONG_IMAGE_OFFSET,
};
use olitracker_core::player_catalog::{
    self, Mc6809PlayerSpec, PLAYER_FX06, PLAYER_SPECS, PLAYER_V03, PLAYER_V04,
};
use olitracker_core::sha256;
use olitracker_core::variant::for_variant;
use olitracker_core::wav;

const FX_FIXTURE: &str = "spike_6809_main_pcm_loop_fx06.bin";
const SYNTH_FIXTURE: &str = "spike_6809_main_pcm_loop_fx06_synth.bin";
const V03_FIXTURE: &str = "spike_6809_main.bin";
const V04_FIXTURE: &str = "spike_6809_main_pcm_loop.bin";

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
    assert_eq!(spec.song_limit, 0x8000);
    assert_eq!(spec.song_limit, player_catalog::PLAYER_FX06_SONG_LIMIT);
    assert_eq!(
        spec.boot_cycle_limit,
        player_catalog::PLAYER_FX06_BOOT_CYCLE_LIMIT
    );
    assert_eq!(
        spec.first_write_cycle_limit,
        player_catalog::PLAYER_FX06_FIRST_WRITE_CYCLE_LIMIT
    );
    assert_eq!(spec.boot_cycle_limit, 2_000_000);
    assert_eq!(spec.first_write_cycle_limit, 1_000_000);
    assert_eq!(spec.banking_mode, "banked");
}

#[test]
fn catalog_contains_v03_and_v04_specs_with_documented_windows() {
    assert_eq!(PLAYER_SPECS.len(), 3);
    assert_eq!(
        PLAYER_SPECS
            .iter()
            .map(|spec| spec.variant)
            .collect::<Vec<_>>(),
        vec![0x03, 0x04, 0x06]
    );

    assert_eq!(PLAYER_V03.name, "v03");
    assert_eq!(PLAYER_V03.variant, 0x03);
    assert_eq!(PLAYER_V03.image_base, 0x3000);
    assert_eq!(PLAYER_V03.entry, 0x3000);
    assert_eq!(PLAYER_V03.song_image_offset, 0x3000);
    assert_eq!(PLAYER_V03.song_max, 0x4000);
    assert_eq!(PLAYER_V03.song_limit, 0xA000);
    assert_eq!(PLAYER_V03.song_limit, player_catalog::PLAYER_V03_SONG_LIMIT);
    assert_eq!(PLAYER_V03.stack_init, 0x20B3);
    assert_eq!(PLAYER_V03.dac_addr, DAC_DATA);
    assert_eq!(PLAYER_V03.banking_mode, "unbanked");
    assert_eq!(
        PLAYER_V03.banking_mode,
        player_catalog::PLAYER_V03_BANKING_MODE
    );
    assert_eq!(
        PLAYER_V03.boot_cycle_limit,
        player_catalog::PLAYER_V03_BOOT_CYCLE_LIMIT
    );
    assert_eq!(
        PLAYER_V03.first_write_cycle_limit,
        player_catalog::PLAYER_V03_FIRST_WRITE_CYCLE_LIMIT
    );
    assert_eq!(
        player_catalog::PLAYER_V03_SONG_BASE as usize + PLAYER_V03.song_max,
        PLAYER_V03.song_limit as usize
    );

    assert_eq!(PLAYER_V04.name, "v04");
    assert_eq!(PLAYER_V04.variant, 0x04);
    assert_eq!(PLAYER_V04.image_base, 0x2100);
    assert_eq!(PLAYER_V04.entry, 0x2100);
    assert_eq!(PLAYER_V04.song_image_offset, 0x1000);
    assert_eq!(PLAYER_V04.song_max, 0x6F00);
    assert_eq!(PLAYER_V04.song_limit, 0xA000);
    assert_eq!(PLAYER_V04.song_limit, player_catalog::PLAYER_V04_SONG_LIMIT);
    assert_eq!(PLAYER_V04.stack_init, 0x20B3);
    assert_eq!(PLAYER_V04.dac_addr, DAC_DATA);
    assert_eq!(PLAYER_V04.banking_mode, "unbanked");
    assert_eq!(
        PLAYER_V04.banking_mode,
        player_catalog::PLAYER_V04_BANKING_MODE
    );
    assert_eq!(
        PLAYER_V04.boot_cycle_limit,
        player_catalog::PLAYER_V04_BOOT_CYCLE_LIMIT
    );
    assert_eq!(
        PLAYER_V04.first_write_cycle_limit,
        player_catalog::PLAYER_V04_FIRST_WRITE_CYCLE_LIMIT
    );
    assert_eq!(
        player_catalog::PLAYER_V04_SONG_BASE as usize + PLAYER_V04.song_max,
        PLAYER_V04.song_limit as usize
    );

    for spec in [&PLAYER_V03, &PLAYER_V04, &PLAYER_FX06] {
        assert_eq!(
            spec.image_base as usize + spec.song_image_offset + spec.song_max,
            spec.song_limit as usize,
            "{}: payload window must end at song_limit",
            spec.name
        );
    }
}

fn assert_boots_within_documented_guards(spec: &'static Mc6809PlayerSpec, fixture_name: &str) {
    let image = fixture(fixture_name);
    let raw = &image[spec.song_image_offset..];
    let player = Player::from_spec(spec).expect("load player from catalog spec");

    let capture = player
        .capture(raw, 200_000)
        .unwrap_or_else(|err| panic!("{}: boot failed: {err}", spec.name));

    assert!(
        capture.boot_cycles > 0 && capture.boot_cycles <= spec.boot_cycle_limit,
        "{}: boot reset path took {} cycles, guard is {}",
        spec.name,
        capture.boot_cycles,
        spec.boot_cycle_limit
    );
    assert!(
        capture.first_write_cycles > 0
            && capture.first_write_cycles <= spec.first_write_cycle_limit,
        "{}: first playback write took {} cycles after boot, guard is {}",
        spec.name,
        capture.first_write_cycles,
        spec.first_write_cycle_limit
    );
    assert_eq!(
        capture.dac.first().map(|w| w.cycle),
        Some(0),
        "{}: timestamps must be relative to the first playback write",
        spec.name
    );
    assert!(
        capture.dac.len() > 1,
        "{}: capture must contain playback DAC writes",
        spec.name
    );
    let expected_first = match spec.variant {
        0x03 => 2,
        0x04 => 11,
        other => panic!("{}: unexpected variant {other:#04X}", spec.name),
    };
    assert_eq!(
        capture.dac[0].value, expected_first,
        "{}: the first captured write must be row 0, not the consumed $3F boot write",
        spec.name
    );
    assert!(
        capture.dac.iter().all(|w| w.value <= 0x3F),
        "{}: DAC writes must stay in the 6-bit range",
        spec.name
    );
    assert!(
        capture.dac.windows(2).all(|w| w[1].cycle >= w[0].cycle),
        "{}: DAC timestamps must be monotonic",
        spec.name
    );

    match spec.banking_mode {
        "unbanked" => assert!(
            capture.cpu.bank().is_none(),
            "{}: unbanked player must not install the banked window",
            spec.name
        ),
        "banked" => assert!(
            capture.cpu.bank().is_some(),
            "{}: banked player must install the banked window",
            spec.name
        ),
        other => panic!("{}: unexpected banking mode {other}", spec.name),
    }
}

#[test]
fn v03_and_v04_players_boot_within_documented_guards() {
    assert_boots_within_documented_guards(&PLAYER_V03, V03_FIXTURE);
    assert_boots_within_documented_guards(&PLAYER_V04, V04_FIXTURE);
}

#[test]
fn from_image_detects_v03_and_v04_catalog_templates() {
    for (spec, fixture_name) in [(&PLAYER_V03, V03_FIXTURE), (&PLAYER_V04, V04_FIXTURE)] {
        let image = fixture(fixture_name);
        let raw = &image[spec.song_image_offset..];

        // The detected template must enforce the same variant and payload
        // ceiling as the explicit catalog spec.
        let player = Player::from_image(&image).expect("detect template from fixture");
        assert_eq!(
            player.render_raw(raw, 48_000, 0).expect("valid payload"),
            Vec::<f32>::new()
        );
        let mut foreign = raw.to_vec();
        foreign[3] = if spec.variant == 0x03 { 0x04 } else { 0x03 };
        assert_eq!(
            player.render_raw(&foreign, 48_000, 0),
            Err(PlayerError::UnsupportedVariant(foreign[3])),
            "{}: detected template must enforce its own variant",
            spec.name
        );
        let mut too_large = raw.to_vec();
        too_large.resize(spec.song_max + 1, 0);
        assert_eq!(
            player.render_raw(&too_large, 48_000, 0),
            Err(PlayerError::SongTooLarge {
                got: spec.song_max + 1,
                max: spec.song_max,
            }),
            "{}: detected template must enforce its own payload ceiling",
            spec.name
        );
    }
}

#[test]
fn catalog_payload_windows_accept_the_documented_maximum_for_v03_and_v04() {
    for (spec, fixture_name) in [(&PLAYER_V03, V03_FIXTURE), (&PLAYER_V04, V04_FIXTURE)] {
        let image = fixture(fixture_name);
        let player = Player::from_spec(spec).expect("load player from catalog spec");
        let original = image[spec.song_image_offset..].to_vec();
        let mut raw = original.clone();
        raw.resize(spec.song_max, 0);
        assert_eq!(
            player.render_raw(&raw, 48_000, 0),
            Ok(Vec::new()),
            "{}: payload of exactly song_max must be accepted",
            spec.name
        );

        // Boot the maximum-size payload and verify the last byte landed at
        // song_limit - 1 ($9FFF). Trailing bytes are unreachable from the
        // original song, so playback must be unchanged.
        raw[spec.song_max - 1] = 0xA5;
        let capture = player
            .capture(&raw, 50_000)
            .unwrap_or_else(|err| panic!("{}: max payload boot failed: {err}", spec.name));
        assert_eq!(
            capture.cpu.read8(spec.song_limit - 1),
            0xA5,
            "{}: last payload byte must be loaded at ${:04X}",
            spec.name,
            spec.song_limit - 1
        );
        let baseline = player
            .capture(&original, 50_000)
            .unwrap_or_else(|err| panic!("{}: baseline boot failed: {err}", spec.name));
        assert_eq!(
            capture.dac, baseline.dac,
            "{}: unreachable trailing bytes must not change playback",
            spec.name
        );

        raw.push(0);
        assert_eq!(
            player.render_raw(&raw, 48_000, 0),
            Err(PlayerError::SongTooLarge {
                got: spec.song_max + 1,
                max: spec.song_max,
            }),
            "{}: song_max + 1 must be rejected",
            spec.name
        );
    }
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
    assert_render_matches_from_image(&PLAYER_V03, V03_FIXTURE);
    assert_render_matches_from_image(&PLAYER_V04, V04_FIXTURE);
}
