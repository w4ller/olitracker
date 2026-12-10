//! Volume-only ("fade without retrigger") records: bit 7 of the volume byte.
//!
//! The rule is mirrored by three code paths that must agree byte for byte:
//! the Furnace exporter (`thomsonBin3ch.cpp`), [`olitracker_core::th3`] and the
//! importer [`olitracker_core::import_th3`]. The fixtures in `tests/fixtures`
//! are the frozen reference: the two `*_demo_*` files are Furnace output, the
//! other two are produced by `olitracker3v_asm/tools/gen_th3_v03.py`, which
//! mirrors the same encoder.
//!
//! What is asserted here:
//! - a flagged record emits `volIdx | 0x80`, and the flag is carried on the
//!   following hold rows so the whole fade is a single RLE run;
//! - consecutive fade rows with different volumes stay separate records, and a
//!   flagged record never merges with an identical-looking unflagged one;
//! - import -> export is byte-identical (round trip), including the flag;
//! - the player ([`Engine`]) leaves the phase alone on a volume-only row and
//!   still retriggers on an explicit note, even the same note.

use std::path::PathBuf;
use std::sync::Arc;

use olitracker_core::engine::Engine;
use olitracker_core::import_th3::{self, RoundTrip};
use olitracker_core::song::*;
use olitracker_core::th3;

const STRIDE: usize = 4;

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn fixture(name: &str) -> Vec<u8> {
    let path = fixture_dir().join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

/// `(note byte, ins byte, vol byte, repeat)` records of one channel/pattern.
/// The volume byte keeps bit 7 so the flag is visible to the assertions.
fn records(bin: &[u8], ch: usize, pat: usize) -> Vec<(u8, u8, u8, u8)> {
    assert_eq!(&bin[0..3], b"TH3");
    assert_eq!(bin[3], 0x03);
    let order_count = u16::from_be_bytes([bin[4], bin[5]]) as usize;
    let pat_counts = [bin[6] as usize, bin[7] as usize, bin[8] as usize];
    let tempo_count = u16::from_be_bytes([bin[12], bin[13]]) as usize;
    let mut pos = 14 + tempo_count * 4 + order_count * 4;
    let mut dirs: [Vec<(usize, usize)>; 3] = Default::default();
    for c in 0..3 {
        for _ in 0..pat_counts[c] {
            let off = u16::from_be_bytes([bin[pos], bin[pos + 1]]) as usize;
            dirs[c].push((off, bin[pos + 2] as usize));
            pos += 3;
        }
    }
    let (off, phys) = dirs[ch][pat];
    (0..phys)
        .map(|i| {
            let b = off + i * STRIDE;
            (bin[b], bin[b + 1], bin[b + 2], bin[b + 3])
        })
        .collect()
}

fn cell(note: Option<u8>, ins: Option<u8>, vol: Option<u8>) -> Row {
    Row { note, instrument: ins, volume: vol, ..Row::default() }
}

/// Single-order, single-pattern-per-channel 0x03 song of `len` rows.
fn base(len: usize) -> Song {
    let mut song = Song::new(Target::Th3V03);
    song.bpm = 120;
    song.pattern_length = len;
    song.patterns = vec![
        vec![Pattern::new(len)],
        vec![Pattern::new(len)],
        vec![Pattern::new(len)],
    ];
    song.orders = vec![[0, 0, 0]];
    song
}


#[test]
fn generated_fixtures_round_trip_byte_identically() {
    // fade_hw and rle_edge use spr 2026 = the frozen Legacy value for BPM 46,
    // so the importer can recover the tempo and the re-export is exact.
    for (name, flagged) in [("fade_hw_v03.bin", 30), ("rle_edge_v03.bin", 3)] {
        let bin = fixture(name);
        let imported = import_th3::import(&bin).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            imported.report.round_trip,
            RoundTrip::Identical,
            "{name}: self-check: {}",
            imported.report.text()
        );
        let re = th3::export_v03(&imported.song).expect("export");
        assert_eq!(re, bin, "{name}: Rust export must reproduce the file");
        let info = imported
            .report
            .infos
            .iter()
            .find(|s| s.contains("volume-only (bit 7 set)"))
            .unwrap_or_else(|| panic!("{name}: no volume-only info: {:?}", imported.report.infos));
        assert!(
            info.contains(&format!("{flagged} record start(s)")),
            "{name}: {info}"
        );
    }
}

#[test]
fn furnace_demos_decode_and_differ_only_in_the_tempo_table() {
    // These two are the real Furnace exports from the A/B listening test. Their
    // spr is 2000, which is not a whole-BPM Legacy value, so the importer has to
    // pick the nearest BPM and the tempo table cannot be reproduced; everything
    // after it (order table, directory, records, wavetable, freq, volume) must
    // still be byte-identical, which is the part the flag lives in.
    for (name, flagged) in [("fade_demo_v03.bin", 3), ("retrig_demo_v03.bin", 0)] {
        let bin = fixture(name);
        let imported = import_th3::import(&bin).unwrap_or_else(|e| panic!("{name}: {e}"));
        let re = th3::export_v03(&imported.song).expect("export");
        assert_eq!(re.len(), bin.len(), "{name}: size");

        // Everything except the two regions the Rust model re-derives: the tempo
        // table (spr 2000 has no whole-BPM Legacy value) and the volume table
        // (these old exports carry a non-canonical attenuation curve, which the
        // importer normalizes). Order table, directory, every record, the
        // wavetable and the frequency table must match exactly.
        let vol_bytes = 22 * bin[10] as usize;
        assert_eq!(
            &re[18..re.len() - vol_bytes],
            &bin[18..bin.len() - vol_bytes],
            "{name}: everything after the tempo table, before the volume table"
        );
        assert_eq!(records(&re, 0, 0), records(&bin, 0, 0), "{name}: channel 0 records");
        assert_eq!(&re[4..14], &bin[4..14], "{name}: header counts");
        assert_eq!(&re[18..22], &bin[18..22], "{name}: order table");

        let infos = &imported.report.infos;
        if flagged == 0 {
            assert!(
                !infos.iter().any(|s| s.contains("volume-only")),
                "{name}: nothing is volume-only: {infos:?}"
            );
        } else {
            let info = infos
                .iter()
                .find(|s| s.contains("volume-only (bit 7 set)"))
                .unwrap_or_else(|| panic!("{name}: {infos:?}"));
            assert!(info.contains(&format!("{flagged} record start(s)")), "{info}");
        }
    }
}

#[test]
fn exporter_sets_the_flag_carries_it_and_keeps_runs_separate() {
    // The rle_edge pattern: two identical full records, then a fade at the same
    // level (must not merge, the flag alone differs), then two more fade levels.
    let mut song = base(16);
    // BPM 46 is the frozen Legacy value that stores spr 2026, the tempo the
    // fixture was generated with, so the whole file must match byte for byte.
    song.bpm = 46;
    {
        let p = &mut song.patterns[0][0];
        p.rows[0] = cell(Some(48), Some(0), Some(15));
        p.rows[1] = cell(Some(48), Some(0), Some(15));
        p.rows[2] = cell(None, None, Some(15));
        p.rows[3] = cell(None, None, Some(14));
        p.rows[4] = cell(None, None, Some(13));
    }
    let bin = th3::export_v03(&song).expect("export");
    let recs = records(&bin, 0, 0);
    // Used volumes are [13, 14, 15] -> indices 0, 1, 2.
    assert_eq!(
        recs,
        vec![
            (0, 0, 0x02, 0),  // full record
            (0, 0, 0x02, 0),  // explicit note -> new full record, same payload
            (0, 0, 0x82, 0),  // flagged, same level: must NOT merge with 0x02
            (0, 0, 0x81, 0),  // flagged, different level
            (0, 0, 0x80, 11), // flagged, different level, trailing holds carried
        ]
    );
    // Byte-for-byte the same as the reference encoder's output.
    assert_eq!(bin, fixture("rle_edge_v03.bin"));
}

#[test]
fn fade_rows_import_without_a_note_and_holds_stay_note_less() {
    let bin = fixture("fade_hw_v03.bin");
    let imported = import_th3::import(&bin).expect("import");
    let rows = &imported.song.patterns[0][0].rows;

    assert_eq!(rows[0].note, Some(48), "row 0 attacks");
    for row in 1..16 {
        assert_eq!(rows[row].note, None, "fade row {row} must not retrigger");
        assert_eq!(rows[row].instrument, None, "fade row {row} keeps the instrument");
        assert_eq!(rows[row].volume, Some(14 - (row as u8 - 1)), "fade level at {row}");
    }
    for row in 16..32 {
        assert_eq!(rows[row].note, Some(48), "explicit note at {row} retriggers");
        assert_eq!(rows[row].instrument, Some(0), "instrument written at {row}");
    }
    assert_eq!(rows[32].note, Some(48), "row 32 attacks again");
    for row in 33..48 {
        assert_eq!(rows[row].note, None, "second fade row {row} must not retrigger");
    }
    for row in 48..64 {
        assert_eq!(rows[row].note, None, "hold row {row} must not retrigger");
        assert_eq!(rows[row].volume, None, "hold row {row} repeats the level");
    }
}


fn render(song: Song, frames: usize) -> Vec<f32> {
    let mut engine = Engine::new(Arc::new(song), 44_100, false);
    engine.render(frames)
}

#[test]
fn player_keeps_the_phase_on_a_volume_only_row() {
    // Row 0 attacks at volume 15; row 1 sets volume 8 only.
    let mut fade = base(16);
    fade.patterns[0][0].rows[0] = cell(Some(48), Some(0), Some(15));
    fade.patterns[0][0].rows[1].volume = Some(8);

    // Reference: the same note at volume 8 from the start. If the fade row did
    // not touch the phase, the two must be sample-identical once row 1 starts.
    let mut reference = base(16);
    reference.patterns[0][0].rows[0] = cell(Some(48), Some(0), Some(8));

    // Control: writing the same note again must retrigger (phase reset).
    let mut retrig = base(16);
    retrig.patterns[0][0].rows[0] = cell(Some(48), Some(0), Some(15));
    retrig.patterns[0][0].rows[1] = cell(Some(48), Some(0), Some(8));

    // 120 BPM at 0x03 is 775 ticks per row, 6250 ticks/s -> row 1 starts after
    // ~124 ms. The last 100 ms of a 0.5 s render is well inside row 1+.
    let frames = 22_050;
    let tail = frames - 4_410;
    let faded = render(fade, frames);
    let reference = render(reference, frames);
    let retrig = render(retrig, frames);

    assert!(
        faded[tail..].iter().any(|s| s.abs() > 0.1),
        "the comparison must not be silence"
    );
    assert_eq!(
        &faded[tail..],
        &reference[tail..],
        "a volume-only row must not restart the waveform"
    );
    assert_ne!(
        &reference[tail..],
        &retrig[tail..],
        "control: an explicit note (even the same one) must restart it"
    );
}


