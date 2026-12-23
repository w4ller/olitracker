//! In-memory 0x06 serializer: canonical authored assets -> exact TH3 bytes.
//!
//! The serializer is the Decision-21 preview/serialization path for authored
//! songs. It is **not** an export target: `th3::export(Th3V06)` stays refused.
//! These tests pin the byte layout independently (header, sections, directory
//! offsets, size), check content parity against the canonical asset builders,
//! round-trip the bytes through the real importer and both playback paths, and
//! verify the player-payload size guard surfaces a clear error.

use std::sync::Arc;

use olitracker_core::engine::{authored_v06_assets, authored_v06_kit, Engine, V06Kit};
use olitracker_core::freq::pcm_increment;
use olitracker_core::fx::{
    Record, FREQ_ENTRIES, VOLUME_ONLY_FLAG, VOLUME_ROW, WAVETABLE_MARKER,
};
use olitracker_core::import_th3;
use olitracker_core::mc6809_player::{Player, MAX_SONG_BYTES};
use olitracker_core::player_catalog::PLAYER_FX06;
use olitracker_core::song::{
    quantize_wavetable, Effect, Instrument, InstrumentSource, Pattern, Sample, Song, Target,
    Th3V06Assets, Wavetable, EFFECT_BPM, EFFECT_BREAK, WAVE_LEN,
};
use olitracker_core::th3_v06::{serialize_v06, SONG_MAX};
use olitracker_core::volume::VOLUME_TABLE;

const CAPTURE_CYCLES: u64 = 500_000;

fn be16(bin: &[u8], off: usize) -> usize {
    u16::from_be_bytes([bin[off], bin[off + 1]]) as usize
}

fn flat_wave() -> Wavetable {
    Wavetable::standard("flat", &[21; WAVE_LEN])
}

/// Minimal authored 0x06 song: one 4-row order, note on channel 0.
fn authored_song() -> Song {
    let mut song = Song::new(Target::Th3V06);
    song.bpm = 120;
    song.pattern_length = 4;
    song.patterns = vec![
        vec![Pattern::new(4)],
        vec![Pattern::new(4)],
        vec![Pattern::new(4)],
    ];
    song.orders = vec![[0, 0, 0]];
    let row = &mut song.patterns[0][0].rows[0];
    row.note = Some(36);
    row.instrument = Some(0);
    row.volume = Some(15);
    song
}

/// Mixed song: two used sample instruments (first-use order A then B), a
/// wavetable channel-2 row, and a channel-0 volume-only fade row.
fn mixed_kit_song() -> Song {
    let mut song = authored_song();
    song.wavetables = vec![flat_wave()];
    song.samples = vec![
        Sample {
            name: "B".into(),
            data: vec![1, 2, 3, 4],
            source: None,
            loop_start: None,
        },
        Sample {
            name: "A".into(),
            data: vec![21, 0, 21, 0, 21],
            source: None,
            loop_start: Some(2),
        },
    ];
    song.instruments = vec![
        Instrument {
            name: "wave".into(),
            source: InstrumentSource::Wavetable(0),
            volume: 15,
        },
        Instrument {
            name: "A".into(),
            source: InstrumentSource::Sample(1),
            volume: 15,
        },
        Instrument {
            name: "B".into(),
            source: InstrumentSource::Sample(0),
            volume: 15,
        },
    ];
    song.patterns[0][0].rows[1].volume = Some(8);
    let rows = &mut song.patterns[2][0].rows;
    rows[0].note = Some(51);
    rows[0].instrument = Some(1);
    rows[0].volume = Some(15);
    rows[1].note = Some(52);
    rows[1].instrument = Some(2);
    rows[1].volume = Some(15);
    rows[2].note = Some(36);
    rows[2].instrument = Some(0);
    rows[2].volume = Some(15);
    song
}

/// Wavetable-only song with a 0x0D break: play length truncates to row 2+1.
fn wavetable_only_break_song() -> Song {
    let mut song = authored_song();
    song.pattern_length = 8;
    song.patterns = vec![
        vec![Pattern::new(8)],
        vec![Pattern::new(8)],
        vec![Pattern::new(8)],
    ];
    let row = &mut song.patterns[0][0].rows[0];
    row.note = Some(36);
    row.instrument = Some(0);
    row.volume = Some(15);
    song.patterns[1][0].rows[1].note = Some(43);
    song.patterns[1][0].rows[1].instrument = Some(0);
    song.patterns[1][0].rows[1].volume = Some(15);
    song.patterns[0][0].rows[2].set_effect(
        0,
        Some(Effect {
            kind: EFFECT_BREAK,
            param: 0,
        }),
    );
    song
}

/// Mixed kit song with a 0xF0 tempo change on channel 0 row 1.
fn mixed_tempo_song() -> Song {
    let mut song = mixed_kit_song();
    song.patterns[0][0].rows[1].set_effect(
        0,
        Some(Effect {
            kind: EFFECT_BPM,
            param: 240,
        }),
    );
    song
}

struct ParsedV06 {
    order_count: usize,
    pat_counts: [usize; 3],
    note_count: usize,
    volume_count: usize,
    ins_count: usize,
    sample_count: usize,
    tempo_count: usize,
    tempo: Vec<(u16, u16)>,
    orders: Vec<[u8; 4]>,
    records: [Vec<Vec<Record>>; 3],
    pattern_data_start: usize,
    pattern_data_end: usize,
    waves: Vec<[u8; WAVE_LEN]>,
    freq: [u16; FREQ_ENTRIES],
    pcm: [u32; FREQ_ENTRIES],
    volume: Vec<[u8; VOLUME_ROW]>,
    sample_dir: Vec<(u16, u16, u16)>,
    sample_data: Vec<u8>,
}

/// Parse the exact 0x06 layout without reusing serializer code, asserting the
/// structure inspector invariants: all sections in order, every directory
/// offset inside the contiguous pattern-data region, and no trailing bytes.
fn parse_v06(bin: &[u8]) -> ParsedV06 {
    assert!(bin.len() >= 15, "header is truncated");
    assert_eq!(&bin[..4], b"TH3\x06", "magic/variant");
    let order_count = be16(bin, 4);
    let pat_counts = [bin[6] as usize, bin[7] as usize, bin[8] as usize];
    let note_count = bin[9] as usize;
    let volume_count = bin[10] as usize;
    let ins_count = bin[11] as usize;
    let sample_count = bin[12] as usize;
    let tempo_count = be16(bin, 13);
    assert_eq!(note_count, FREQ_ENTRIES, "N is fixed at 97");

    let mut pos = 15;
    let mut tempo = Vec::with_capacity(tempo_count);
    for _ in 0..tempo_count {
        tempo.push((be16(bin, pos) as u16, be16(bin, pos + 2) as u16));
        pos += 4;
    }
    assert!(pos <= bin.len(), "tempo table truncated");

    let mut orders = Vec::with_capacity(order_count);
    for _ in 0..order_count {
        assert!(pos + 4 <= bin.len(), "order table truncated");
        orders.push([bin[pos], bin[pos + 1], bin[pos + 2], bin[pos + 3]]);
        pos += 4;
    }

    let mut dir: [Vec<(usize, usize)>; 3] = Default::default();
    for ch in 0..3 {
        for _ in 0..pat_counts[ch] {
            assert!(pos + 3 <= bin.len(), "pattern directory truncated");
            dir[ch].push((be16(bin, pos), bin[pos + 2] as usize));
            pos += 3;
        }
    }
    let pattern_data_start = pos;
    let mut cursor = pattern_data_start;
    let mut records: [Vec<Vec<Record>>; 3] = Default::default();
    for ch in 0..3 {
        for &(off, phys) in &dir[ch] {
            assert_eq!(off, cursor, "directory offset is not contiguous in c{ch}");
            let end = off
                .checked_add(phys * 6)
                .expect("pattern directory offset overflow");
            assert!(
                end <= bin.len(),
                "pattern data outside file: c{ch} off {off} len {phys}"
            );
            let mut recs = Vec::with_capacity(phys);
            for k in 0..phys {
                recs.push(Record::parse(&bin[off + k * 6..off + k * 6 + 6]));
            }
            records[ch].push(recs);
            cursor = end;
        }
    }
    let pattern_data_end = cursor;
    pos = pattern_data_end;

    let mut waves = Vec::with_capacity(ins_count);
    for _ in 0..ins_count {
        assert!(pos + WAVE_LEN <= bin.len(), "wavetable block truncated");
        let mut wave = [0u8; WAVE_LEN];
        wave.copy_from_slice(&bin[pos..pos + WAVE_LEN]);
        waves.push(wave);
        pos += WAVE_LEN;
    }

    let mut freq = [0u16; FREQ_ENTRIES];
    for slot in freq.iter_mut() {
        assert!(pos + 2 <= bin.len(), "frequency table truncated");
        *slot = be16(bin, pos) as u16;
        pos += 2;
    }
    let mut pcm = [0u32; FREQ_ENTRIES];
    for slot in pcm.iter_mut() {
        assert!(pos + 4 <= bin.len(), "PCM increment table truncated");
        let lo = be16(bin, pos) as u32;
        let hi = be16(bin, pos + 2) as u32;
        *slot = (hi << 16) | lo;
        pos += 4;
    }
    let mut volume = Vec::with_capacity(volume_count);
    for _ in 0..volume_count {
        assert!(pos + VOLUME_ROW <= bin.len(), "volume table truncated");
        let mut row = [0u8; VOLUME_ROW];
        row.copy_from_slice(&bin[pos..pos + VOLUME_ROW]);
        volume.push(row);
        pos += VOLUME_ROW;
    }

    let mut sample_dir = Vec::with_capacity(sample_count);
    for _ in 0..sample_count {
        assert!(pos + 6 <= bin.len(), "sample directory truncated");
        sample_dir.push((
            be16(bin, pos) as u16,
            be16(bin, pos + 2) as u16,
            be16(bin, pos + 4) as u16,
        ));
        pos += 6;
    }
    let mut expected_off = 0usize;
    for &(off, len, _) in &sample_dir {
        assert_eq!(off as usize, expected_off, "sample directory not contiguous");
        expected_off += len as usize;
    }
    assert_eq!(
        expected_off,
        bin.len() - pos,
        "sample data block size differs from directory"
    );
    let sample_data = bin[pos..].to_vec();

    let section_sum = 15
        + tempo_count * 4
        + order_count * 4
        + pat_counts.iter().sum::<usize>() * 3
        + (pattern_data_end - pattern_data_start)
        + waves.len() * WAVE_LEN
        + FREQ_ENTRIES * 2
        + FREQ_ENTRIES * 4
        + volume.len() * VOLUME_ROW
        + sample_dir.len() * 6
        + sample_data.len();
    assert_eq!(
        bin.len(),
        section_sum,
        "total size differs from the sum of all sections"
    );

    ParsedV06 {
        order_count,
        pat_counts,
        note_count,
        volume_count,
        ins_count,
        sample_count,
        tempo_count,
        tempo,
        orders,
        records,
        pattern_data_start,
        pattern_data_end,
        waves,
        freq,
        pcm,
        volume,
        sample_dir,
        sample_data,
    }
}

fn assert_matches_assets(
    bin: &[u8],
    song: &Song,
    assets: &Th3V06Assets,
    kit: &V06Kit,
) -> ParsedV06 {
    let p = parse_v06(bin);
    assert_eq!(p.order_count, song.orders.len());
    assert_eq!(
        p.pat_counts,
        [
            assets.patterns[0].len(),
            assets.patterns[1].len(),
            assets.patterns[2].len()
        ],
        "pattern counts"
    );
    assert_eq!(p.tempo_count, assets.tempo.len());
    assert_eq!(p.tempo, assets.tempo, "tempo table");
    assert_eq!(p.note_count, FREQ_ENTRIES);
    assert_eq!(p.volume_count, assets.volume_rows.len());
    assert_eq!(p.ins_count, song.wavetables.len());
    assert_eq!(p.sample_count, kit.samples.len());

    for (i, order) in song.orders.iter().enumerate() {
        assert_eq!(
            p.orders[i],
            [
                order[0],
                order[1],
                order[2],
                assets.play_lengths.get(i).copied().unwrap_or(1)
            ],
            "order {i}"
        );
    }

    assert_eq!(p.records, assets.patterns, "record stream byte-for-byte");

    let profile = Target::Th3V06.profile();
    assert_eq!(p.waves.len(), song.wavetables.len());
    for (i, (got, wave)) in p.waves.iter().zip(&song.wavetables).enumerate() {
        assert_eq!(
            got,
            &quantize_wavetable(wave, &profile),
            "wavetable block {i}"
        );
    }

    assert_eq!(p.freq, assets.freq, "frequency table");
    assert_eq!(p.pcm, assets.pcm_increments, "PCM increments");
    for n in 0..96 {
        assert_eq!(p.pcm[n], pcm_increment(n as u8), "PCM increment note {n}");
    }
    assert_eq!(p.pcm[96], 0, "PCM increment pause slot");
    assert_eq!(p.volume, assets.volume_rows, "volume rows");
    assert_eq!(p.volume, VOLUME_TABLE.to_vec(), "canonical VOLUME_TABLE");

    assert_eq!(p.sample_dir.len(), kit.samples.len());
    let mut expected_data = Vec::new();
    for (i, (entry, kit_entry)) in p.sample_dir.iter().zip(&kit.directory).enumerate() {
        assert_eq!(
            *entry,
            (
                kit_entry.offset as u16,
                kit_entry.length as u16,
                kit_entry.loop_start.unwrap_or(0xFFFF)
            ),
            "sample directory entry {i}"
        );
        assert_eq!(kit.samples[i].len(), kit_entry.length);
        expected_data.extend_from_slice(&kit.samples[i]);
    }
    assert_eq!(p.sample_data, expected_data, "sample data block");

    assert!(
        p.pattern_data_start <= p.pattern_data_end,
        "pattern data region must be ordered"
    );
    p
}

fn round_trip_song(song: &Song) -> Vec<u8> {
    let assets = authored_v06_assets(song);
    let kit = authored_v06_kit(song);
    let bin = serialize_v06(song).expect("authored 0x06 serializes");
    assert!(bin.len() <= SONG_MAX, "payload exceeds SONG_MAX");
    assert_eq!(SONG_MAX, MAX_SONG_BYTES);
    assert_eq!(SONG_MAX, PLAYER_FX06.song_max);
    let _ = assert_matches_assets(&bin, song, &assets, &kit);

    let imported = import_th3::import(&bin).expect("serialized 0x06 imports");
    assert_eq!(imported.song.target, Target::Th3V06);
    assert_eq!(
        imported.song.v06_raw.as_deref(),
        Some(bin.as_slice()),
        "Song::v06_raw must echo the serialized bytes exactly"
    );
    assert_eq!(
        imported.song.th3_v06.as_ref(),
        Some(&assets),
        "imported raw tables must equal the canonical serialized assets"
    );
    assert_eq!(imported.song.samples.len(), kit.samples.len());
    for (i, (sample, bytes)) in imported.song.samples.iter().zip(&kit.samples).enumerate() {
        assert_eq!(&sample.data, bytes, "imported sample {i}");
        assert_eq!(sample.loop_start, kit.directory[i].loop_start);
    }

    // The re-imported song plays through the fast Engine with exactly the same
    // DAC stream as the authored song it was serialized from.
    let mut authored = Engine::new(Arc::new(song.clone()), 5_000, true);
    let mut reimported = Engine::new(Arc::new(imported.song.clone()), 5_000, true);
    let authored_dac: Vec<u8> = (0..5_000).map(|_| authored.next_dac()).collect();
    let reimported_dac: Vec<u8> = (0..5_000).map(|_| reimported.next_dac()).collect();
    assert_eq!(
        authored_dac, reimported_dac,
        "re-imported bytes must reproduce the authored Engine preview"
    );

    // Feed the serialized song into `Player::from_image` as a full player
    // template + song image at SONG_IMAGE_OFFSET, and capture the real 6809
    // player's DAC writes. The catalog player on the same raw bytes must match.
    let mut image = PLAYER_FX06.image[..PLAYER_FX06.song_image_offset].to_vec();
    image.extend_from_slice(&bin);
    assert_eq!(&image[PLAYER_FX06.song_image_offset..], bin.as_slice());
    let from_image = Player::from_image(&image).expect("load template + serialized song");
    let from_spec = Player::from_spec(&PLAYER_FX06).expect("load catalog player");
    let capture = from_image
        .capture(&bin, CAPTURE_CYCLES)
        .expect("capture serialized song with real player");
    let catalog = from_spec
        .capture(&bin, CAPTURE_CYCLES)
        .expect("capture serialized song from catalog spec");
    assert_eq!(
        capture.dac, catalog.dac,
        "from_image vs catalog player capture"
    );
    assert_eq!(capture.cycles, catalog.cycles);
    assert_eq!(capture.steps, catalog.steps);
    assert_eq!(capture.dac.first().map(|w| w.cycle), Some(0));
    assert!(capture.dac.len() > 100, "real player produced DAC writes");
    assert!(capture.dac.iter().all(|w| w.value <= 0x3F));

    bin
}

#[test]
fn serialized_authored_song_matches_canonical_assets_and_structure() {
    let song = authored_song();
    let assets = authored_v06_assets(&song);
    let kit = authored_v06_kit(&song);
    let bin = serialize_v06(&song).expect("serialize minimal authored 0x06");
    assert!(bin.len() <= SONG_MAX);
    let p = assert_matches_assets(&bin, &song, &assets, &kit);

    assert_eq!(&bin[..4], b"TH3\x06");
    assert_eq!(p.order_count, 1);
    assert_eq!(p.pat_counts, [1, 1, 1]);
    assert_eq!(p.note_count, 97);
    assert_eq!(p.volume_count, 16);
    assert_eq!(p.ins_count, 1);
    assert_eq!(p.sample_count, 0);
    assert_eq!(p.tempo_count, assets.tempo.len());
    assert_eq!(p.freq[36], 0x06BD);
    assert_eq!(p.freq[96], 0);
    assert_eq!(p.sample_dir.len(), 0);
    assert_eq!(p.sample_data.len(), 0);
}

#[test]
fn serialized_mixed_kit_has_contiguous_byte_addressed_samples() {
    let song = mixed_kit_song();
    let assets = authored_v06_assets(&song);
    let kit = authored_v06_kit(&song);
    let bin = serialize_v06(&song).expect("serialize mixed kit 0x06");
    let p = assert_matches_assets(&bin, &song, &assets, &kit);

    assert_eq!(p.ins_count, 1);
    assert_eq!(p.sample_count, 2);
    assert_eq!(p.sample_dir.len(), 2);
    // First-use kit order: A (song sample 1, length 5, loop 2), then B
    // (song sample 0, length 4, one-shot). Offsets are contiguous, no padding.
    assert_eq!(p.sample_dir[0], (0, 5, 2));
    assert_eq!(p.sample_dir[1], (5, 4, 0xFFFF));
    assert_eq!(p.sample_data, vec![21, 0, 21, 0, 21, 1, 2, 3, 4]);

    // Channel 2 records carry the sample kit indices and the wavetable marker;
    // channel 0 carries the volume-only fade flag on row 1.
    assert_eq!(p.records[2][0][0].ins, 0);
    assert_eq!(p.records[2][0][1].ins, 1);
    assert_eq!(p.records[2][0][2].ins, WAVETABLE_MARKER);
    assert_eq!(
        p.records[0][0][1].vol,
        VOLUME_ONLY_FLAG | 8,
        "volume-only row keeps bit 7"
    );
}

#[test]
fn wavetable_only_break_and_mixed_tempo_songs_serialize_and_round_trip() {
    let break_song = wavetable_only_break_song();
    let break_assets = authored_v06_assets(&break_song);
    assert_eq!(
        break_assets.play_lengths,
        vec![3],
        "0x0D ends the order at row 2"
    );
    round_trip_song(&break_song);

    let tempo_song = mixed_tempo_song();
    let tempo_assets = authored_v06_assets(&tempo_song);
    assert!(
        tempo_assets.tempo.iter().any(|&(row, _)| row == 1),
        "0xF0 on row 1 must create a tempo event: {:?}",
        tempo_assets.tempo
    );
    assert_eq!(
        tempo_assets.tempo.last().map(|&(row, _)| row),
        Some(4),
        "reset-on-wrap sentinel after the four-row order"
    );
    round_trip_song(&tempo_song);
}

/// Silent channel 0/1 + a channel-2 PCM sample (note 95) long enough to reach
/// the banked window. Only the sample's `$6000..$7FFF` tail is audible in the
/// test below, so a banked-window load that misses page 0 stays silent.
fn banked_payload_song(sample_len: usize) -> Song {
    let mut song = Song::new(Target::Th3V06);
    song.bpm = 120;
    song.pattern_length = 4;
    song.wavetables = vec![flat_wave()];
    song.patterns = vec![
        vec![Pattern::new(4)],
        vec![Pattern::new(4)],
        vec![Pattern::new(4)],
    ];
    song.orders = vec![[0, 0, 0]];
    // Wavetable channels hold the previous volume on an empty row; force both
    // to volume row 0 (all-zero amplitude) so only channel 2 can reach the DAC.
    for ch in 0..2 {
        song.patterns[ch][0].rows[0].volume = Some(0);
    }
    song.samples = vec![Sample {
        name: "banked".into(),
        data: vec![0; sample_len],
        source: None,
        loop_start: None,
    }];
    song.instruments.push(Instrument {
        name: "sample".into(),
        source: InstrumentSource::Sample(0),
        volume: 15,
    });
    let row = &mut song.patterns[2][0].rows[0];
    row.note = Some(95);
    row.instrument = Some(1);
    row.volume = Some(15);
    song
}

#[test]
fn banked_window_payload_serializes_at_the_ceiling_and_reaches_the_dac() {
    // Measure the fixed serialization overhead with a one-byte sample, then
    // grow the sample to fill `$3100..$7FFF` exactly (`SONG_MAX == 0x4F00`).
    let mut song = banked_payload_song(1);
    let minimal = serialize_v06(&song).expect("minimal banked song serializes");
    let overhead = minimal.len() - 1;
    let sample_len = SONG_MAX - overhead;
    assert!(sample_len <= u16::MAX as usize, "sample length fits the directory");
    song.samples[0].data = vec![0; sample_len];

    let zeros = serialize_v06(&song).expect("ceiling-sized song serializes");
    assert_eq!(zeros.len(), SONG_MAX);
    assert_eq!(zeros.len() - sample_len, overhead);

    // Payload index 0x2F00 is CPU `$6000`, the first byte of banked-window
    // page 0's lower half. Keep the sample silent below it and fill the tail
    // so only a correctly banked load can produce a non-zero DAC write.
    let boundary = 0x2F00usize
        .checked_sub(overhead)
        .expect("sample data starts below $6000");
    assert!(boundary < sample_len);
    song.samples[0].data[boundary..].fill(21);
    let bin = serialize_v06(&song).expect("banked tail song serializes");
    assert_eq!(bin.len(), SONG_MAX);
    assert!(
        bin[overhead..0x2F00].iter().all(|&b| b == 0),
        "sample bytes below $6000 must stay silent"
    );
    assert!(
        bin[0x2F00..].iter().all(|&b| b == 21),
        "sample bytes in $6000..$7FFF must carry the audible tail"
    );

    let mut image = PLAYER_FX06.image[..PLAYER_FX06.song_image_offset].to_vec();
    image.extend_from_slice(&bin);
    let from_spec = Player::from_spec(&PLAYER_FX06).expect("load catalog player");
    let from_image = Player::from_image(&image).expect("load template + payload image");
    let spec_capture = from_spec
        .capture(&bin, CAPTURE_CYCLES)
        .expect("catalog capture");
    let image_capture = from_image
        .capture(&bin, CAPTURE_CYCLES)
        .expect("image capture");
    assert_eq!(
        spec_capture.dac, image_capture.dac,
        "from_spec and from_image must agree on the banked payload"
    );

    let first_audible = spec_capture
        .dac
        .iter()
        .position(|w| w.value != 0)
        .expect("the banked-window sample tail must reach the DAC");
    assert!(first_audible > 0);
    assert!(
        spec_capture.dac[..first_audible]
            .iter()
            .all(|w| w.value == 0),
        "the silent sample prefix must not produce DAC output"
    );
    assert!(
        spec_capture.dac[first_audible].cycle > 100_000,
        "audible output must wait for the sample position to cross $6000"
    );
    let audible = spec_capture
        .dac
        .iter()
        .filter(|w| w.value != 0)
        .count();
    assert!(
        audible >= 100,
        "the banked tail must play for a sustained run (got {audible} writes)"
    );
}

#[test]
fn serializer_rejects_payload_over_the_player_window_with_clear_error() {
    let mut song = authored_song();
    song.samples = vec![Sample {
        name: "too-big".into(),
        data: vec![0; SONG_MAX],
        source: None,
        loop_start: None,
    }];
    song.instruments.push(Instrument {
        name: "sample".into(),
        source: InstrumentSource::Sample(0),
        volume: 15,
    });
    let row = &mut song.patterns[2][0].rows[0];
    row.note = Some(51);
    row.instrument = Some(1);
    row.volume = Some(15);

    let err =
        serialize_v06(&song).expect_err("overflow must be an error, not a truncated file");
    assert!(
        err.contains(&format!("0x{SONG_MAX:04X}")) || err.contains(&SONG_MAX.to_string()),
        "size error must name the payload limit: {err}"
    );
    assert!(
        err.contains("$3100..$7FFF"),
        "size error must name the relocated payload window: {err}"
    );
    assert!(
        err.to_ascii_lowercase().contains("maximum")
            || err.to_ascii_lowercase().contains("large"),
        "size error must be explicit: {err}"
    );
}
