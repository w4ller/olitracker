//! Deterministic generator for `tests/fixtures/test_v06_synth.bin`.
//!
//! This generator predates the 0x06 export target and stays independent of it:
//! it *builds a `Song` programmatically* and then packs its `Th3V06Assets` into
//! the exact 0x06 byte layout the importer reads (`docs/TH3_FORMAT.md`,
//! "Variant 0x06"), so regenerating the fixture never depends on the serializer
//! under test. It is the
//! Olitracker-side counterpart of the Furnace `test_v06_fx.bin`: the same
//! `spr = 591` tempo and the same 3-channel record/RLE shape, but synthesised
//! here so the zero-order-hold row-timing test is isolated from any Furnace
//! post-processing.
//!
//! The 0x06 player decodes only `fxType` 0x00 (arpeggio), 0x01 (slide up),
//! 0x02 (slide down) and 0x03 (none); any other byte is inert. The fixture
//! therefore exercises that real vocabulary (arp / slide up / slide down / none)
//! plus the other decode paths: keep (`0xFE`), pause (96), the volume-only flag
//! (bit 7 of `volIdx`), channel-2 wavetable (`insIdx` bit 7), channel-2 PCM and
//! the channel-2 OFF sentinel (`0x60`).
//!
//! Deterministic: pure functions, no RNG, no clock, no hash-map iteration, so
//! the committed `.bin` is byte-reproducible.
//!
//! ```text
//! cargo run -p olitracker-core --example gen_v06_fixture
//! ```
//!
//! Writes `core/tests/fixtures/test_v06_synth.bin`, or the path in `argv[1]`.

use std::path::{Path, PathBuf};

use olitracker_core::fx::{Record, NOTE_KEEP, VOLUME_ONLY_FLAG};
use olitracker_core::import_th3;
use olitracker_core::song::{
    Instrument, InstrumentSource, Sample, Song, Target, Th3V06Assets, Wavetable, WAVE_LEN,
};

/// Samples per row: the Furnace `test_v06_fx.bin` tempo (591 * 200 cycles).
const SPR: u16 = 591;
/// Pattern rows: one order, 64 rows per channel (all three channels RLE to 64).
const ROWS: usize = 64;
/// 22-byte volume rows (the 0x06 player's `volIdx * 22` addressing).
const VOLUME_ROW: usize = 22;
/// Fixed 0x06 frequency-table length (`N`); slot 96 is the pause slot (0).
const FREQ_ENTRIES: usize = 97;

/// A rising sawtooth at the standard `0..=21` DAC amplitude, 256 cells.
fn saw() -> [u8; WAVE_LEN] {
    let mut wave = [0u8; WAVE_LEN];
    for (i, slot) in wave.iter_mut().enumerate() {
        *slot = ((i as u32 * 21) / WAVE_LEN as u32) as u8;
    }
    wave
}

/// A 4-cycle square/pulse at `0..=21`; the 0x06 stand-in for a sync-square
/// voice (the format has no oscillator model, only raw wavetable blocks).
fn syncsquare() -> [u8; WAVE_LEN] {
    let mut wave = [0u8; WAVE_LEN];
    for (i, slot) in wave.iter_mut().enumerate() {
        *slot = if (i / 32) % 2 == 0 { 21 } else { 0 };
    }
    wave
}

/// A fixed 32-sample sine at `0..=21` (hardcoded so the bytes never depend on
/// the platform libm, which would make the committed fixture non-reproducible).
const SINE32: [u8; 32] = [
    11, 13, 15, 16, 18, 19, 20, 21, 21, 21, 20, 19, 18, 16, 15, 13, 11, 8, 6, 5, 3, 2, 1, 0, 0, 0,
    1, 2, 3, 5, 6, 8,
];

/// 97 monotonic frequency counters (the player treats them as opaque). Pause
/// slot 96 is 0, as the format requires.
fn freq_table() -> [u16; FREQ_ENTRIES] {
    let mut freq = [0u16; FREQ_ENTRIES];
    for (n, slot) in freq.iter_mut().enumerate().take(FREQ_ENTRIES - 1) {
        *slot = 0x0100u16.wrapping_add((n as u16).wrapping_mul(0x0101));
    }
    freq[FREQ_ENTRIES - 1] = 0;
    freq
}

/// 97 16.16 PCM increments, one per raw note (opaque to the player).
fn pcm_increments() -> [u32; FREQ_ENTRIES] {
    let mut inc = [0u32; FREQ_ENTRIES];
    for (n, slot) in inc.iter_mut().enumerate().take(FREQ_ENTRIES - 1) {
        *slot = 0x0001_0000 + (n as u32) * 0x0100;
    }
    inc[FREQ_ENTRIES - 1] = 0;
    inc
}

/// 16 volume rows, each mapping the 22 DAC amplitudes `0..=21` to an output
/// level. Row `r` scales amplitude `a` by `(r + 1) / 16`, so row 15 is the
/// identity (full level) and row 0 is silence — both are used below.
fn volume_rows() -> Vec<[u8; VOLUME_ROW]> {
    (0..16u32)
        .map(|r| {
            let mut row = [0u8; VOLUME_ROW];
            for (a, slot) in row.iter_mut().enumerate() {
                *slot = ((a as u32 * (r + 1)) / 16).min(21) as u8;
            }
            row
        })
        .collect()
}

/// Channel 0: 64 records, every `repeat = 0`, so it decodes on **every** row
/// (`oliv3_NextRow` charges the 148-cycle channel-0 step per row). The 16-row
/// motif walks through all four `fxType`s, note-on, keep, pause and a
/// volume-only record.
fn ch0_records() -> Vec<Record> {
    (0..ROWS)
        .map(|r| {
            let mut rec = Record {
                note: NOTE_KEEP,
                ins: 0,
                vol: 15,
                fx_type: 0x03, // none
                fx_param: 0,
                repeat: 0,
            };
            match r % 16 {
                0 => {
                    rec.note = 48 + ((r / 16) as u8) * 2; // new note, saw
                    rec.fx_type = 0x00; // arpeggio
                    rec.fx_param = 0x25;
                }
                1 => {
                    rec.fx_type = 0x01; // slide up
                    rec.fx_param = 8;
                }
                2 => {
                    rec.fx_type = 0x02; // slide down
                    rec.fx_param = 6;
                }
                3 => {
                    rec.ins = 1; // keep, switch to square
                    rec.fx_type = 0x00; // arpeggio
                    rec.fx_param = 0x48;
                }
                4 => rec.note = 50, // new note, saw
                5 => {
                    rec.fx_type = 0x01; // slide up
                    rec.fx_param = 4;
                }
                6 => rec.note = 96, // pause: silent row on channel 0
                7 => {}             // keep, no fx: still silent after the pause
                8 => {
                    rec.vol = VOLUME_ONLY_FLAG | 8; // volume-only, no re-attack
                }
                9 => {} // keep, no fx
                10 => {
                    rec.note = 52; // new note, square
                    rec.ins = 1;
                    rec.fx_type = 0x00; // arpeggio
                    rec.fx_param = 0x48;
                }
                11 => {
                    rec.ins = 1;
                    rec.fx_type = 0x02; // slide down
                    rec.fx_param = 4;
                }
                12 => {} // keep, no fx
                13 => {
                    rec.note = 55; // new note, saw
                    rec.fx_type = 0x01; // slide up
                    rec.fx_param = 6;
                }
                14 => {
                    rec.fx_type = 0x00; // arpeggio
                    rec.fx_param = 0x37;
                }
                _ => {
                    rec.ins = 1;
                    rec.fx_type = 0x01; // slide up
                    rec.fx_param = 8;
                }
            }
            rec
        })
        .collect()
}

/// Channel 1: 8 records, `repeat = 7`, so it decodes on rows 0, 8, …, 56 (8
/// decodes) and holds between them — the sparser `oliv3_NextRow` pattern the
/// Furnace song shows for a channel that rarely changes.
fn ch1_records() -> Vec<Record> {
    vec![
        Record { note: 36, ins: 1, vol: 15, fx_type: 0x00, fx_param: 0x37, repeat: 7 },
        Record { note: NOTE_KEEP, ins: 1, vol: 15, fx_type: 0x01, fx_param: 4, repeat: 7 },
        Record { note: 40, ins: 0, vol: 15, fx_type: 0x02, fx_param: 4, repeat: 7 },
        Record { note: 96, ins: 0, vol: 15, fx_type: 0x03, fx_param: 0, repeat: 7 },
        Record { note: 43, ins: 1, vol: 15, fx_type: 0x00, fx_param: 0x25, repeat: 7 },
        Record { note: NOTE_KEEP, ins: 0, vol: 15, fx_type: 0x01, fx_param: 8, repeat: 7 },
        Record { note: 45, ins: 0, vol: 15, fx_type: 0x02, fx_param: 6, repeat: 7 },
        Record { note: NOTE_KEEP, ins: 1, vol: 15, fx_type: 0x03, fx_param: 0, repeat: 7 },
    ]
}

/// Channel 2: 4 records, `repeat = 15`, so it decodes on rows 0, 16, 32, 48
/// (4 decodes) and alternates wavetable / PCM / wavetable / PCM(note-off).
/// `ins & 0x80` selects a wavetable block; `ins & 0x80 == 0` selects sample 0.
fn ch2_records() -> Vec<Record> {
    vec![
        // Wavetable segment: saw (block 0).
        Record { note: 43, ins: 0x80, vol: 15, fx_type: 0x00, fx_param: 0x25, repeat: 15 },
        // PCM segment: one-shot sine sample 0.
        Record { note: 60, ins: 0, vol: 15, fx_type: 0x00, fx_param: 0x00, repeat: 15 },
        // Wavetable segment: square (block 1).
        Record { note: 55, ins: 0x81, vol: 15, fx_type: 0x02, fx_param: 4, repeat: 15 },
        // PCM note-off (`0x60`): channel 2 is silent for the last span.
        Record { note: 0x60, ins: 0, vol: 15, fx_type: 0x03, fx_param: 0, repeat: 15 },
    ]
}

fn push_be16(out: &mut Vec<u8>, value: usize) {
    out.push(((value >> 8) & 0xFF) as u8);
    out.push((value & 0xFF) as u8);
}

/// Pack the programmatic `Song` into the exact 0x06 layout the importer reads
/// (`docs/TH3_FORMAT.md`, "Variant 0x06").
fn serialize(song: &Song, waves: &[[u8; WAVE_LEN]], sample: &[u8]) -> Vec<u8> {
    let assets = song.th3_v06.as_ref().expect("0x06 assets are required");
    let pat_counts = [
        assets.patterns[0].len(),
        assets.patterns[1].len(),
        assets.patterns[2].len(),
    ];
    let order_count = song.orders.len();
    let ins_count = waves.len();
    let sample_count = usize::from(!sample.is_empty());
    let volume_count = assets.volume_rows.len();
    let tempo_count = assets.tempo.len();

    let dir_bytes = pat_counts.iter().sum::<usize>() * 3;
    let pattern_base = 15 + tempo_count * 4 + order_count * 4 + dir_bytes;

    let mut out = Vec::new();
    // Header (15 bytes).
    out.extend_from_slice(b"TH3");
    out.push(0x06);
    push_be16(&mut out, order_count);
    out.push(pat_counts[0] as u8);
    out.push(pat_counts[1] as u8);
    out.push(pat_counts[2] as u8);
    out.push(FREQ_ENTRIES as u8); // N
    out.push(volume_count as u8); // V
    out.push(ins_count as u8); // I
    out.push(sample_count as u8); // S
    push_be16(&mut out, tempo_count);

    // Tempo table: `(row, samples_per_row)` big-endian pairs.
    for &(row, spr) in &assets.tempo {
        push_be16(&mut out, row as usize);
        push_be16(&mut out, spr as usize);
    }

    // Order table: 3 pattern indices plus the play length, per order.
    for (i, order) in song.orders.iter().enumerate() {
        out.push(order[0]);
        out.push(order[1]);
        out.push(order[2]);
        out.push(assets.play_lengths.get(i).copied().unwrap_or(1));
    }

    // Pattern directory: file-absolute record offset plus physical record count.
    let mut offset = pattern_base;
    let mut directory = Vec::new();
    for channel in &assets.patterns {
        for pattern in channel {
            directory.push((offset, pattern.len()));
            offset += pattern.len() * 6;
        }
    }
    for (off, phys) in &directory {
        push_be16(&mut out, *off);
        out.push(*phys as u8);
    }
    debug_assert_eq!(out.len(), pattern_base);

    // Pattern data: records are six bytes, channel-major.
    for channel in &assets.patterns {
        for pattern in channel {
            for rec in pattern {
                out.push(rec.note);
                out.push(rec.ins);
                out.push(rec.vol);
                out.push(rec.fx_type);
                out.push(rec.fx_param);
                out.push(rec.repeat);
            }
        }
    }

    // Raw wavetable blocks (I * 256 bytes).
    for wave in waves {
        out.extend_from_slice(wave);
    }
    // Frequency table (N * 2 bytes, big-endian).
    for &f in &assets.freq {
        push_be16(&mut out, f as usize);
    }
    // PCM increments (N * 4 bytes): low big-endian half, then high half.
    for &inc in &assets.pcm_increments {
        push_be16(&mut out, (inc & 0xFFFF) as usize);
        push_be16(&mut out, (inc >> 16) as usize);
    }
    // Volume rows (V * 22 bytes).
    for row in &assets.volume_rows {
        out.extend_from_slice(row);
    }
    // Sample directory (S * 6 bytes) plus the sample bytes. One-shot is 0xFFFF.
    if sample_count > 0 {
        push_be16(&mut out, 0); // offset within the sample-data block
        push_be16(&mut out, sample.len());
        push_be16(&mut out, 0xFFFF);
        out.extend_from_slice(sample);
    }
    out
}

fn main() {
    let saw_wave = saw();
    let square_wave = syncsquare();

    // Build the Song programmatically — the same model the UI and exporters
    // consume, with `Th3V06Assets` attached for the 0x06 preview engine.
    let mut song = Song::new(Target::Th3V06);
    song.name = "synthetic 0x06 (olitracker)".into();
    song.pattern_length = ROWS;
    song.orders = vec![[0, 0, 0]];
    song.wavetables = vec![
        Wavetable::standard("saw", &saw_wave),
        Wavetable::standard("syncsquare", &square_wave),
    ];
    song.samples = vec![Sample {
        name: "sine32".into(),
        data: SINE32.to_vec(),
        source: None,
        loop_start: None, // one-shot
    }];
    song.instruments = vec![
        Instrument {
            name: "saw".into(),
            source: InstrumentSource::Wavetable(0),
            volume: 15,
        },
        Instrument {
            name: "syncsquare".into(),
            source: InstrumentSource::Wavetable(1),
            volume: 15,
        },
        Instrument {
            name: "sine32".into(),
            source: InstrumentSource::Sample(0),
            volume: 15,
        },
    ];
    song.th3_v06 = Some(Th3V06Assets {
        freq: freq_table(),
        pcm_increments: pcm_increments(),
        volume_rows: volume_rows(),
        patterns: [
            vec![ch0_records()],
            vec![ch1_records()],
            vec![ch2_records()],
        ],
        play_lengths: vec![ROWS as u8],
        tempo: vec![(0, SPR)],
    });

    let bytes = serialize(&song, &[saw_wave, square_wave], &SINE32);

    // Self-check: the fixture must import cleanly through the real importer
    // before it reaches disk.
    let imported = import_th3::import(&bytes).expect("generated fixture must import");
    assert_eq!(imported.song.target, Target::Th3V06);
    assert_eq!(imported.report.summary.samples_per_row, Some(SPR));
    assert_eq!(imported.report.summary.pattern_length, ROWS);

    let output = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/test_v06_synth.bin")
        });
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent).expect("create fixture directory");
    }
    std::fs::write(&output, &bytes).expect("write the fixture");

    // Predicted hardware clock from the measured 0x06 cost model
    // (docs/PLAYER_TIMING.md §11): 98 (hold-all) + 148 (ch0) + 177 (ch1) +
    // 279/177 (ch2 PCM/wavetable), plus `spr * 200 + 4172` fixed per row.
    let fixed = SPR as usize * 200 + 4172;
    let next_row = 64 * 98 + 64 * 148 + 8 * 177 + (2 * 177 + 2 * 279);
    let avg = fixed as f64 + next_row as f64 / ROWS as f64;
    eprintln!("wrote {} ({} bytes)", output.display(), bytes.len());
    eprintln!("sha256 {}", imported.report.file_sha256);
    eprintln!(
        "tempo {SPR} samples/row, pattern_length {}, import warnings {}",
        imported.report.summary.pattern_length,
        imported.report.warnings.len()
    );
    eprintln!(
        "predicted hardware {avg:.3} cycles/row = {:.3} BPM; clean preview {:.3} BPM",
        15_000_000.0 / avg,
        15_000_000.0 / (SPR as f64 * 200.0)
    );
}
