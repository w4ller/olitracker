//! TH3 binary exporter, byte-compatible with the olitracker3v Furnace exporters.
//!
//! Reference implementations (authoritative):
//! - variant 0x03: thomsonBin3ch.cpp       -> thomson3ch.bin
//! - variant 0x04: thomsonBin2ch1pcm.cpp   -> thomson2ch1pcm.bin
//! - variant 0x05: thomsonBin3chSimple.cpp -> thomson3chsimple.bin
//! - variant 0x06: thomsonBin2ch1pcmFx.cpp -> thomson2ch1pcmFx.bin (experimental;
//!   authored songs only — `crate::th3_v06::serialize_v06`)
//!
//! See docs/TH3_FORMAT.md for the byte-level layouts.
//!
//! Records are 4 bytes (`noteIdx, insIdx, volIdx, repeat`). Bit 7 of `volIdx`
//! is the **volume-only** flag: the player re-points the volume table base and
//! keeps the running note's wavetable/frequency/phase, so a fade row does not
//! retrigger. `volIdx` is 0..15, so the bit was free; a song without fade rows
//! emits identical bytes (no variant bump).

use std::collections::BTreeMap;

use crate::engine::Timing;
use crate::freq;
use crate::mc6809_player::spec_for_variant;
use crate::song::{
    quantize_wavetable, resolved_sample_data, Song, Target, EFFECT_BREAK, EFFECT_BPM,
    MAX_SAMPLE_LEN, NOTE_PAUSE, WAVE_MAX,
};
use crate::variant::VariantProfile;
use crate::volume::VOLUME_TABLE;

/// Bit 7 of the 0x04 channel-2 sample byte: set means the byte is a wavetable
/// instrument index (`WAVETABLE_MARKER | instrumentIndex`), clear means a PCM
/// sample index. This lives in the *sample* byte and is a different concept from
/// [`VariantProfile::volume_only_flag`] (the `0x80` bit of the *volume* byte),
/// even though both are `0x80`; do not conflate them.
const WAVETABLE_MARKER: u8 = 0x80;

pub fn export(song: &Song) -> Result<Vec<u8>, String> {
    export_bytes(song)
}

/// Variant dispatch used by both [`export`] and [`export_with_report`].
fn export_bytes(song: &Song) -> Result<Vec<u8>, String> {
    match song.target {
        Target::Th3V03 => export_v03(song),
        Target::Th3V04 => export_v04(song),
        Target::Th3V05 => export_v05(song),
        Target::Th3V06 => {
            // Imported 0x06 songs carry their tables verbatim (`Song::v06_raw`)
            // and `serialize_v06_unchecked` rejects them; authored songs use the
            // canonical asset path and are gated by the same catalog window as
            // the frozen variants.
            let bin = crate::th3_v06::serialize_v06_unchecked(song)?;
            enforce_payload_window(Target::Th3V06, bin.len())?;
            Ok(bin)
        }
    }
}

/// Measure the serialized payload size for `song` without applying the catalog
/// player's payload-window gate.
///
/// The export popup's capacity indicator needs the oversized byte count so it can
/// show how far past the selected engine's `song_max` a song is. Actual exports
/// go through [`export`] / [`export_with_report`], which enforce the catalog
/// limit (as does the [`crate::th3_v06::serialize_v06`] wrapper for 0x06); this
/// helper never returns bytes and cannot be used as an export path.
pub fn export_payload_len(song: &Song) -> Result<usize, String> {
    match song.target {
        Target::Th3V03 => serialize_v03(song).map(|bin| bin.len()),
        Target::Th3V04 => serialize_v04(song).map(|bin| bin.len()),
        Target::Th3V05 => export_v05(song).map(|bin| bin.len()),
        Target::Th3V06 => crate::th3_v06::serialize_v06_unchecked(song).map(|bin| bin.len()),
    }
}

/// Reject a serialized payload that exceeds its catalog player's `song_max`.
///
/// 0x05 has no catalog spec (and keeps its pre-catalog behaviour), so it is not
/// gated here. The message mirrors `PlayerError::SongTooLarge` and reports the
/// variant's own limit and payload window.
pub(crate) fn enforce_payload_window(target: Target, got: usize) -> Result<(), String> {
    let Some(spec) = spec_for_variant(target.variant_id()) else {
        return Ok(());
    };
    if got > spec.song_max {
        let base = spec.image_base + spec.song_image_offset as u16;
        let end = spec.song_limit - 1;
        let limit = spec.song_limit;
        return Err(format!(
            "TH3 0x{:02X} song payload is {got} bytes; maximum is {} (0x{:04X}) (${base:04X}..${end:04X}, limit ${limit:04X})",
            target.variant_id(),
            spec.song_max,
            spec.song_max
        ));
    }
    Ok(())
}

/// A non-fatal summary of what [`export_with_report`] dropped. Purely advisory (a
/// warning value, never an error): the model keeps all data; the exporter simply
/// reads only column 0 and the target's allowed effects (decision 3).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExportReport {
    /// Non-empty effects in columns `>= 1` that the exporter ignored, because
    /// those columns are storage/editor only today (decision 3).
    pub ignored_extra_columns: usize,
    /// Column-0 effects whose `kind` is not in the target's
    /// [`crate::song::TargetProfile::allowed_effects`], so the exporter ignored
    /// them. Break/BPM are allowed for every current target, so this is normally 0.
    pub ignored_unsupported: usize,
}

/// Export plus an [`ExportReport`] describing effects that did not make it into
/// the bytes (extra columns / unsupported kinds). The bytes are identical to
/// [`export`]; the report is advisory and never turns a valid export into an error.
pub fn export_with_report(song: &Song) -> Result<(Vec<u8>, ExportReport), String> {
    let report = compute_effect_report(song);
    let bin = export_bytes(song)?;
    Ok((bin, report))
}

/// Count, over every stored cell (each pattern once, side-effect free), the
/// effects the exporter ignores: non-empty columns `>= 1`, and column-0 effects
/// whose kind is not in the target's allowed set. Deterministic.
fn compute_effect_report(song: &Song) -> ExportReport {
    let profile = song.target.profile();
    let mut report = ExportReport::default();
    for channel in &song.patterns {
        for pattern in channel {
            for row in &pattern.rows {
                if let Some(e0) = row.primary_effect() {
                    if !profile.allowed_effects.contains(&e0.kind) {
                        report.ignored_unsupported += 1;
                    }
                }
                report.ignored_extra_columns +=
                    row.effects.iter().skip(1).filter(|e| e.is_some()).count();
            }
        }
    }
    report
}

fn write16be(out: &mut Vec<u8>, v: u16) {
    out.push((v >> 8) as u8);
    out.push((v & 0xFF) as u8);
}

fn patch16be(out: &mut [u8], pos: usize, v: u16) {
    out[pos] = (v >> 8) as u8;
    out[pos + 1] = (v & 0xFF) as u8;
}

/// Reads the `samples_per_row` of the tempo-table event covering `row` from an
/// exported TH3 binary (the nearest event at or before `row`). This is the exact
/// integer the player will use, so it feeds the effective-BPM diagnostic
/// ([`crate::engine::Timing::effective_bpm`]). Returns `None` on a malformed or
/// empty file / before the first event.
///
/// Variant-aware: the tempo-event count offset and the table start come from the
/// variant's [`VariantProfile`] (`tempo_count_off` / `tempo_table_off`), so a new
/// variant only needs a registry entry. The variant byte is at offset 3; an
/// unknown ID falls back to the 0x03 layout, exactly like before.
pub fn tempo_samples_per_row(bin: &[u8], row: u16) -> Option<u16> {
    if bin.len() < 4 {
        return None;
    }
    let vp = crate::variant::for_variant(bin[3])
        .or_else(|| crate::variant::for_variant(0x03))
        .expect("the 0x03 profile is always registered");
    let (count_off, table_off) = (vp.tempo_count_off, vp.tempo_table_off);
    if bin.len() < table_off {
        return None;
    }
    let events = u16::from_be_bytes([bin[count_off], bin[count_off + 1]]) as usize;
    let mut found = None;
    for i in 0..events {
        let base = table_off + i * 4;
        if base + 4 > bin.len() {
            break;
        }
        let ev_row = u16::from_be_bytes([bin[base], bin[base + 1]]);
        let spr = u16::from_be_bytes([bin[base + 2], bin[base + 3]]);
        if ev_row <= row {
            found = Some(spr);
        } else {
            break;
        }
    }
    found
}

struct TempoEvent {
    row: u16,
    samples_per_row: u16,
}

/// Collects used notes (always including 96 = pause), volumes (always including
/// 15) and wavetable instruments, sorted ascending, mirroring the exporter scan
/// phase.
fn scan(song: &Song) -> (Vec<u8>, Vec<u8>, Vec<usize>) {
    let mut notes: Vec<u8> = Vec::new();
    let mut vols: Vec<u8> = Vec::new();
    let mut instruments: Vec<usize> = Vec::new();

    for order in &song.orders {
        for row in 0..song.pattern_length {
            for ch in 0..3 {
                let pat = &song.patterns[ch][order[ch] as usize];
                let Some(cell) = pat.rows.get(row) else { continue };
                if let Some(n) = cell.note {
                    if n <= NOTE_PAUSE && !notes.contains(&n) {
                        notes.push(n);
                    }
                }
                if let Some(v) = cell.volume {
                    let v = v.min(15);
                    if !vols.contains(&v) {
                        vols.push(v);
                    }
                }
                if let Some(i) = cell.instrument {
                    let i = i as usize;
                    if song.is_wavetable_instrument(i) && !instruments.contains(&i) {
                        instruments.push(i);
                    }
                }
            }
        }
    }

    if !notes.contains(&NOTE_PAUSE) {
        notes.push(NOTE_PAUSE);
    }
    // Level 15 is stored even when no cell writes it. A record repeats the running
    // level, so the rows before the first volume cell carry the default 15 and
    // must index its block; pushing it only when the list was empty made those
    // rows read whatever level happened to sort first (docs/TH3_FORMAT.md).
    if !vols.contains(&15) {
        vols.push(15);
    }
    notes.sort_unstable();
    vols.sort_unstable();
    instruments.sort_unstable();
    (notes, vols, instruments)
}

/// Mirrors thomson::buildTempoTable: first event at row 0, BPM changes via
/// effect 0xF0 on channel 0 (value 1..=255), order scan stops at breaks (0x0D).
fn build_tempo_table(song: &Song) -> Vec<TempoEvent> {
    let timing = Timing::for_target(song.target);
    let mut table = vec![TempoEvent {
        row: 0,
        samples_per_row: timing.samples_per_row_mode(song.bpm as u32, song.tempo_mode) as u16,
    }];
    let mut absolute: u32 = 0;

    for order in &song.orders {
        for row in 0..song.pattern_length {
            let mut break_found = false;
            for ch in 0..3 {
                let pat = &song.patterns[ch][order[ch] as usize];
                let Some(cell) = pat.rows.get(row) else { continue };
                let effect = cell.primary_effect();
                if effect.map(|e| e.kind) == Some(EFFECT_BREAK) {
                    break_found = true;
                }
                if ch == 0 {
                    if let Some(e) = effect {
                        if e.kind == EFFECT_BPM && (1..=255).contains(&e.param) {
                            let v = e.param;
                            let spr =
                                timing.samples_per_row_mode(v as u32, song.tempo_mode) as u16;
                            if absolute == 0 {
                                table[0].samples_per_row = spr;
                            } else {
                                table.push(TempoEvent { row: absolute as u16, samples_per_row: spr });
                            }
                        }
                    }
                }
            }
            absolute += 1;
            if break_found {
                break;
            }
        }
    }
    table
}

struct PatternData {
    /// RLE records, `stride` bytes each (`note/sample/vol/repeat` or `note/repeat`).
    rows: Vec<u8>,
    break_flags: Vec<bool>,
    explicit_rows: Vec<bool>,
    /// Logical rows until compression, physical record count after.
    physical_length: usize,
    new_id: usize,
    /// Record width in bytes: 4 (0x03/0x04) or 2 (0x05).
    stride: usize,
}

/// Mirrors the encodePattern lambda of thomsonBin3ch.cpp.
///
/// `vp` supplies this variant's byte-layout facts (`record_stride`, the
/// volume-only flag and the channels allowed to carry it). For 0x03 these equal
/// the historical 4-wide / `0x80` / all-channels values, so the emitted
/// bytes are unchanged.
fn encode_pattern(
    song: &Song,
    ch: usize,
    pidx: usize,
    used_notes: &[u8],
    used_volumes: &[u8],
    used_instruments: &[usize],
    vp: &VariantProfile,
) -> PatternData {
    let pat = &song.patterns[ch][pidx];
    let len = song.pattern_length;
    let stride = vp.record_stride;
    let mut pd = PatternData {
        rows: vec![0; len * stride],
        break_flags: vec![false; len],
        explicit_rows: vec![false; len],
        physical_length: 0,
        new_id: 0,
        stride,
    };
    let mut cur_note: u8 = NOTE_PAUSE;
    let mut cur_ins: usize = 0;
    let mut cur_vol: u8 = 15;
    // True while the current RLE run started with a volume-only row. Carried on
    // every following hold row so the whole fade merges into one flagged record;
    // an explicit note or instrument resets it.
    let mut prev_volume_only = false;
    // Whether this channel may carry the volume-only flag (0x03: all channels).
    let volume_only_ch = vp.volume_only_channels & (1 << ch) != 0;
    let note_pos = |n: u8| used_notes.iter().position(|&x| x == n).unwrap_or(0);
    let vol_pos = |v: u8| used_volumes.iter().position(|&x| x == v).unwrap_or(0);

    for row in 0..len {
        let cell = pat.rows.get(row).cloned().unwrap_or_default();
        let explicit_note = cell.note.is_some();
        let explicit_ins = cell.instrument.is_some();
        let has_volume = cell.volume.is_some();
        pd.explicit_rows[row] = explicit_note;
        if let Some(n) = cell.note {
            if n <= NOTE_PAUSE {
                cur_note = n;
            }
        }
        if let Some(i) = cell.instrument {
            if let Some(pos) = used_instruments.iter().position(|&x| x == i as usize) {
                cur_ins = pos;
            }
        }
        if let Some(v) = cell.volume {
            cur_vol = v.min(15);
        }
        // A row that changes the volume without a note or instrument must not
        // retrigger the running note: bit 7 of the volume byte tells the player
        // to re-point the volume table base only. The flag is carried on the
        // following hold rows so the RLE run is not split into a retriggering
        // full record. Only a sounding note (not the pause) can fade.
        let note_active = cur_note != NOTE_PAUSE;
        let volume_only = volume_only_ch
            && note_active
            && !explicit_note
            && !explicit_ins
            && (has_volume || prev_volume_only);
        prev_volume_only = volume_only;
        if cell.primary_effect().map(|e| e.kind) == Some(EFFECT_BREAK) {
            pd.break_flags[row] = true;
        }
        let base = row * stride;
        pd.rows[base] = note_pos(cur_note) as u8;
        pd.rows[base + 1] = cur_ins as u8;
        pd.rows[base + 2] = vol_pos(cur_vol) as u8
            | if volume_only { vp.volume_only_flag } else { 0 };
        pd.rows[base + 3] = 0;
    }
    pd
}

/// Mirrors thomson::compressPattern: a record covers `repeat + 1` logical rows;
/// rows with an explicit note/OFF or a break always open a new record.
fn compress_pattern(pd: &mut PatternData) {
    if pd.rows.is_empty() || pd.physical_length <= 1 {
        return;
    }
    let logical = pd.physical_length;
    let stride = pd.stride;
    let src = std::mem::take(&mut pd.rows);
    let src_break = std::mem::take(&mut pd.break_flags);
    let src_explicit = std::mem::take(&mut pd.explicit_rows);

    let mut out_rows: Vec<u8> = Vec::new();
    let mut out_break: Vec<bool> = Vec::new();
    let mut run_start = 0usize;

    for row in 1..=logical {
        if row != logical {
            let same = (0..stride - 1).all(|b| src[row * stride + b] == src[run_start * stride + b]);
            let can_repeat = !src_explicit[row] && !src_break[row] && same;
            if can_repeat {
                continue;
            }
        }
        let run_len = row - run_start;
        for b in 0..stride - 1 {
            out_rows.push(src[run_start * stride + b]);
        }
        out_rows.push((run_len - 1) as u8);
        out_break.push(src_break[run_start..row].iter().any(|&x| x));
        run_start = row;
    }

    pd.rows = out_rows;
    pd.break_flags = out_break;
    pd.explicit_rows.clear();
    pd.physical_length = pd.rows.len() / stride;
}

struct BuiltPatterns {
    maps: [BTreeMap<usize, PatternData>; 3],
    order_table: Vec<u8>,
    pattern_count: [usize; 3],
    order_count: usize,
}

/// Mirrors thomson::buildPatterns: per-channel pattern maps, per-order
/// playLength from break flags, RLE compression, compact new IDs, order table.
fn build_patterns<F>(song: &Song, encode: F) -> BuiltPatterns
where
    F: Fn(usize, usize) -> PatternData,
{
    let mut maps: [BTreeMap<usize, PatternData>; 3] = Default::default();
    let mut order_entries: Vec<(usize, usize, usize, usize)> = Vec::new();

    for order in &song.orders {
        for ch in 0..3 {
            let pidx = order[ch] as usize;
            maps[ch].entry(pidx).or_insert_with(|| encode(ch, pidx));
        }

        let mut play_length = song.pattern_length;
        for r in 0..song.pattern_length {
            let mut break_found = false;
            for ch in 0..3 {
                let pidx = order[ch] as usize;
                if let Some(pd) = maps[ch].get(&pidx) {
                    if pd.break_flags.get(r).copied().unwrap_or(false) {
                        break_found = true;
                        break;
                    }
                }
            }
            if break_found {
                play_length = r + 1;
                break;
            }
        }
        let play_length = play_length.max(1);

        for ch in 0..3 {
            let pidx = order[ch] as usize;
            if let Some(pd) = maps[ch].get_mut(&pidx) {
                if play_length > pd.physical_length {
                    pd.physical_length = play_length;
                }
            }
        }
        order_entries.push((order[0] as usize, order[1] as usize, order[2] as usize, play_length));
    }

    for ch in 0..3 {
        for pd in maps[ch].values_mut() {
            compress_pattern(pd);
        }
    }

    let mut pattern_count = [0usize; 3];
    for ch in 0..3 {
        for (id, pd) in maps[ch].values_mut().enumerate() {
            pd.new_id = id;
        }
        pattern_count[ch] = maps[ch].len();
    }

    let mut order_table = Vec::with_capacity(order_entries.len() * 4);
    for (p0, p1, p2, play_length) in &order_entries {
        order_table.push(maps[0][p0].new_id as u8);
        order_table.push(maps[1][p1].new_id as u8);
        order_table.push(maps[2][p2].new_id as u8);
        order_table.push(*play_length as u8);
    }

    BuiltPatterns {
        maps,
        order_table,
        pattern_count,
        order_count: order_entries.len(),
    }
}

/// Serialize variant 0x03 without enforcing the catalog payload ceiling.
fn serialize_v03(song: &Song) -> Result<Vec<u8>, String> {
    if song.target != Target::Th3V03 {
        return Err("song target is not Th3V03".into());
    }
    let profile = song.target.profile();
    let vp = crate::variant::for_variant(song.target.variant_id())
        .expect("Th3V03 has a registered VariantProfile");
    let (notes, volumes, instruments) = scan(song);
    let tempo = build_tempo_table(song);
    let bp = build_patterns(song, |ch, pidx| {
        encode_pattern(song, ch, pidx, &notes, &volumes, &instruments, vp)
    });

    let mut out: Vec<u8> = Vec::new();

    // Header (14 bytes).
    out.extend_from_slice(b"TH3\x03");
    write16be(&mut out, bp.order_count as u16);
    out.push(bp.pattern_count[0] as u8);
    out.push(bp.pattern_count[1] as u8);
    out.push(bp.pattern_count[2] as u8);
    out.push(notes.len() as u8);
    out.push(volumes.len() as u8);
    out.push(instruments.len() as u8);
    write16be(&mut out, tempo.len() as u16);
    debug_assert_eq!(out.len(), vp.header_len, "0x03 header length mismatch");

    // Tempo table.
    for e in &tempo {
        write16be(&mut out, e.row);
        write16be(&mut out, e.samples_per_row);
    }

    // Order table.
    out.extend_from_slice(&bp.order_table);

    // Pattern directory (offsets patched after the data pass).
    let mut dir_positions = Vec::new();
    for ch in 0..3 {
        for pd in bp.maps[ch].values() {
            dir_positions.push(out.len());
            write16be(&mut out, 0);
            out.push(pd.physical_length as u8);
        }
    }

    // Pattern data.
    let mut data_offsets = Vec::new();
    for ch in 0..3 {
        for pd in bp.maps[ch].values() {
            data_offsets.push(out.len());
            out.extend_from_slice(&pd.rows);
        }
    }
    for (pos, off) in dir_positions.iter().zip(data_offsets.iter()) {
        patch16be(&mut out, *pos, *off as u16);
    }

    // Wavetable block (256 bytes per used instrument), quantized to the target
    // profile (resample width->256, rescale height->per-channel max). For the
    // standard 256 x 21 tables this is the identity, so demo bytes are unchanged.
    for &i in &instruments {
        match song.wavetable_of(i) {
            Some(w) => out.extend_from_slice(&quantize_wavetable(w, &profile)),
            // Fallback of the reference exporter: full-scale square wave.
            None => out.extend((0..256).map(|j| if j < 128 { 0xFF } else { 0x00 })),
        }
    }

    // Frequency table (BE16 per used note, 0 for pause).
    let table = freq::generate_freq_table(freq::REF_NOTE, freq::REF_V03);
    for &n in &notes {
        write16be(&mut out, if n <= 96 { table[n as usize] } else { 0 });
    }

    // Volume table (22 bytes per used volume level).
    for &v in &volumes {
        out.extend_from_slice(&VOLUME_TABLE[(v as usize).min(15)]);
    }

    Ok(out)
}

/// Variant 0x03 exporter (14-byte header). See docs/TH3_FORMAT.md.
/// Refuses payloads larger than the catalog player's `song_max`.
pub fn export_v03(song: &Song) -> Result<Vec<u8>, String> {
    let out = serialize_v03(song)?;
    enforce_payload_window(song.target, out.len())?;
    Ok(out)
}

// ---------------------------------------------------------------------------
// Variant 0x04 - 2 wavetable channels + 1 PCM channel (thomsonBin2ch1pcm.cpp).
// ---------------------------------------------------------------------------

/// Scan phase of the 0x04 exporter. Differences from the 0x03 [`scan`]:
/// - Wavetable instruments are collected for all three channels (they can also
///   be referenced from channel 2 via the `sampleIdx | WAVETABLE_MARKER` bit).
/// - `Sample` instruments are collected only when used on channel 2 (the PCM
///   channel); every instrument carrying [`crate::song::InstrumentSource::Sample`] is a PCM
///   sample in this model.
/// - Volume 15 is always forced (the reference exporter always does this).
fn scan_v04(song: &Song) -> (Vec<u8>, Vec<u8>, Vec<usize>, Vec<usize>) {
    let mut notes: Vec<u8> = Vec::new();
    let mut vols: Vec<u8> = Vec::new();
    let mut wave_ins: Vec<usize> = Vec::new();
    let mut samples: Vec<usize> = Vec::new();

    for order in &song.orders {
        for row in 0..song.pattern_length {
            for ch in 0..3 {
                let pat = &song.patterns[ch][order[ch] as usize];
                let Some(cell) = pat.rows.get(row) else { continue };
                if let Some(n) = cell.note {
                    if n <= NOTE_PAUSE && !notes.contains(&n) {
                        notes.push(n);
                    }
                }
                if let Some(v) = cell.volume {
                    let v = v.min(15);
                    if !vols.contains(&v) {
                        vols.push(v);
                    }
                }
                if let Some(i) = cell.instrument {
                    let i = i as usize;
                    if song.is_wavetable_instrument(i) {
                        if !wave_ins.contains(&i) {
                            wave_ins.push(i);
                        }
                    } else if song.is_sample_instrument(i) && ch == 2 && !samples.contains(&i) {
                        samples.push(i);
                    }
                }
            }
        }
    }

    if !notes.contains(&NOTE_PAUSE) {
        notes.push(NOTE_PAUSE);
    }
    if !vols.contains(&15) {
        vols.push(15);
    }
    notes.sort_unstable();
    vols.sort_unstable();
    wave_ins.sort_unstable();
    samples.sort_unstable();
    (notes, vols, wave_ins, samples)
}


/// Mirrors the encodePattern lambda of thomsonBin2ch1pcm.cpp. Channels 0/1 use
/// the same `(noteIdx, insIdx, volIdx, repeat)` record as 0x03; channel 2 uses
/// `(noteByte, sampleIdx | WAVETABLE_MARKER, volIdx, repeat)`:
/// - `noteByte`: [`VariantProfile::ch2_pcm_note_off`] = OFF,
///   [`VariantProfile::ch2_pcm_note_inherit`] = inherit (RLE-able), else note index.
/// - bit 7 of the sample byte set: the entry is a wavetable (index into the
///   used-instruments list); clear: a PCM sample (index into the used-samples
///   list). The sample byte keeps the running value across rows.
fn encode_pattern_v04(
    song: &Song,
    ch: usize,
    pidx: usize,
    used_notes: &[u8],
    used_volumes: &[u8],
    used_instruments: &[usize],
    used_samples: &[usize],
    vp: &VariantProfile,
) -> PatternData {
    let pat = &song.patterns[ch][pidx];
    let len = song.pattern_length;
    let stride = vp.record_stride;
    let mut pd = PatternData {
        rows: vec![0; len * stride],
        break_flags: vec![false; len],
        explicit_rows: vec![false; len],
        physical_length: 0,
        new_id: 0,
        stride,
    };
    let mut cur_note: u8 = NOTE_PAUSE;
    let mut cur_ins: usize = 0;
    let mut cur_sample: usize = 0;
    let mut cur_vol: u8 = 15;
    let mut prev_volume_only: bool = false;   // carry the volume-only flag across hold rows
    // Whether this channel may carry the volume-only flag: 0x04 masks it to the
    // two wavetable channels (0b011), so the PCM channel 2 is never flagged.
    let volume_only_ch = vp.volume_only_channels & (1 << ch) != 0;
    let note_pos = |n: u8| used_notes.iter().position(|&x| x == n).unwrap_or(0);
    let vol_pos = |v: u8| used_volumes.iter().position(|&x| x == v).unwrap_or(0);

    for row in 0..len {
        let cell = pat.rows.get(row).cloned().unwrap_or_default();
        pd.explicit_rows[row] = cell.note.is_some();
        if cell.primary_effect().map(|e| e.kind) == Some(EFFECT_BREAK) {
            pd.break_flags[row] = true;
        }
        let base = row * stride;

        if ch < 2 {
            if let Some(n) = cell.note {
                if n <= NOTE_PAUSE {
                    cur_note = n;
                }
            }
            if let Some(i) = cell.instrument {
                if let Some(pos) = used_instruments.iter().position(|&x| x == i as usize) {
                    cur_ins = pos;
                }
            }
            if let Some(v) = cell.volume {
                cur_vol = v.min(15);
            }

            // A volume change without note/instrument on a sounding note is a
            // "fade" row: OR bit 7 into the volume index so the player
            // re-points the volume table base without retriggering. The flag
            // is carried on following hold rows so the whole fade merges into
            // one volume-only record. An explicit note (even the same one)
            // always clears it. Channel 2 (PCM) is never flagged.
            let explicit_note = cell.note.is_some();
            let explicit_ins = cell.instrument.is_some();
            let has_volume = cell.volume.is_some();
            let note_active = cur_note != NOTE_PAUSE;
            let volume_only = volume_only_ch
                && note_active
                && !explicit_note
                && !explicit_ins
                && (has_volume || prev_volume_only);
            prev_volume_only = volume_only;

            pd.rows[base] = note_pos(cur_note) as u8;
            pd.rows[base + 1] = cur_ins as u8;
            pd.rows[base + 2] =
                vol_pos(cur_vol) as u8 | if volume_only { vp.volume_only_flag } else { 0 };
            pd.rows[base + 3] = 0;
        } else {
            // Channel 2 (PCM). Note byte is per row; the variant must declare the
            // PCM sentinel encoding for this branch to be reached.
            debug_assert!(
                vp.ch2_pcm_flags,
                "channel 2 encoded as PCM requires ch2_pcm_flags"
            );
            let note_byte = match cell.note {
                Some(n) if n <= 95 => note_pos(n) as u8,
                Some(_) => vp.ch2_pcm_note_off,  // note 96 (OFF)
                None => vp.ch2_pcm_note_inherit, // inherit / RLE-able
            };
            if let Some(i) = cell.instrument {
                let i = i as usize;
                if song.is_wavetable_instrument(i) {
                    if let Some(pos) = used_instruments.iter().position(|&x| x == i) {
                        cur_sample = WAVETABLE_MARKER as usize | pos;
                    }
                } else if song.is_sample_instrument(i) {
                    if let Some(pos) = used_samples.iter().position(|&x| x == i) {
                        cur_sample = pos;
                    }
                }
            }
            if let Some(v) = cell.volume {
                cur_vol = v.min(15);
            }
            pd.rows[base] = note_byte;
            pd.rows[base + 1] = cur_sample as u8;
            pd.rows[base + 2] = vol_pos(cur_vol) as u8;
            pd.rows[base + 3] = 0;
        }
    }
    pd
}


/// Serialize variant 0x04 without enforcing the catalog payload ceiling.
fn serialize_v04(song: &Song) -> Result<Vec<u8>, String> {
    if song.target != Target::Th3V04 {
        return Err("song target is not Th3V04".into());
    }
    let profile = song.target.profile();
    let vp = crate::variant::for_variant(song.target.variant_id())
        .expect("Th3V04 has a registered VariantProfile");
    let (notes, volumes, instruments, samples) = scan_v04(song);
    let tempo = build_tempo_table(song);
    let bp = build_patterns(song, |ch, pidx| {
        encode_pattern_v04(song, ch, pidx, &notes, &volumes, &instruments, &samples, vp)
    });

    let mut out: Vec<u8> = Vec::new();

    // Header (15 bytes): same as 0x03 plus usedSamples at offset 12 and the
    // tempoEventCount moved to 13..14.
    out.extend_from_slice(b"TH3\x04");
    write16be(&mut out, bp.order_count as u16);
    out.push(bp.pattern_count[0] as u8);
    out.push(bp.pattern_count[1] as u8);
    out.push(bp.pattern_count[2] as u8);
    out.push(notes.len() as u8);
    out.push(volumes.len() as u8);
    out.push(instruments.len() as u8);
    out.push(samples.len() as u8);
    write16be(&mut out, tempo.len() as u16);
    debug_assert_eq!(out.len(), vp.header_len, "0x04 header length mismatch");

    // Tempo table.
    for e in &tempo {
        write16be(&mut out, e.row);
        write16be(&mut out, e.samples_per_row);
    }

    // Order table.
    out.extend_from_slice(&bp.order_table);

    // Pattern directory (offsets patched after the data pass).
    let mut dir_positions = Vec::new();
    for ch in 0..3 {
        for pd in bp.maps[ch].values() {
            dir_positions.push(out.len());
            write16be(&mut out, 0);
            out.push(pd.physical_length as u8);
        }
    }

    // Pattern data (4-byte records).
    let mut data_offsets = Vec::new();
    for ch in 0..3 {
        for pd in bp.maps[ch].values() {
            data_offsets.push(out.len());
            out.extend_from_slice(&pd.rows);
        }
    }
    for (pos, off) in dir_positions.iter().zip(data_offsets.iter()) {
        patch16be(&mut out, *pos, *off as u16);
    }

    // Wavetable block (256 bytes per used instrument), quantized to the target
    // profile. Missing data falls back to the reference exporter's full-scale
    // square wave.
    for &i in &instruments {
        match song.wavetable_of(i) {
            Some(w) => out.extend_from_slice(&quantize_wavetable(w, &profile)),
            None => out.extend((0..256).map(|j| if j < 128 { 0xFF } else { 0x00 })),
        }
    }

    // Frequency table (0x06BD reference, note 96 = 0).
    let table = freq::generate_freq_table(freq::REF_NOTE, freq::REF_V04);
    for &n in &notes {
        write16be(&mut out, if n <= 96 { table[n as usize] } else { 0 });
    }

    // PCM increment table: usedNotes * 4 = (incLo BE16, incHi BE16), 16.16 fixed.
    for &n in &notes {
        let inc = if n <= 95 { freq::pcm_increment(n) } else { 0 };
        write16be(&mut out, (inc & 0xFFFF) as u16);
        write16be(&mut out, ((inc >> 16) & 0xFFFF) as u16);
    }

    // Volume table (22 bytes per used volume level).
    for &v in &volumes {
        out.extend_from_slice(&VOLUME_TABLE[(v as usize).min(15)]);
    }

    // Sample directory + data. Each entry is (dataOffset BE16 relative to the
    // sample data block, length BE16, loopStart BE16; 0xFFFF = one-shot).
    // The effective bytes come from `resolved_sample_data`: when the sample has a
    // `SourcePcm` it is quantized at the PCM tick rate (the same path and rate the
    // engine preview uses), otherwise `data` is authoritative and written as-is.
    let pcm_rate = Timing::for_target(Target::Th3V04).pcm_tick_rate();
    let mut sample_dir: Vec<(u16, u16, u16)> = Vec::new();
    let mut sample_data: Vec<u8> = Vec::new();
    for &i in &samples {
        if let Some(s) = song.sample_of(i) {
            let resolved = resolved_sample_data(s, &profile, pcm_rate);
            let len = resolved.len().min(MAX_SAMPLE_LEN);
            let offset = sample_data.len();
            let loop_start = s.loop_start.unwrap_or(vp.one_shot_sentinel);
            sample_dir.push((offset as u16, len as u16, loop_start));
            sample_data.extend_from_slice(&resolved[..len]);
        }
    }
    for (offset, length, loop_start) in &sample_dir {
        write16be(&mut out, *offset);
        write16be(&mut out, *length);
        write16be(&mut out, *loop_start);
    }
    out.extend_from_slice(&sample_data);

    Ok(out)
}

/// Variant 0x04 exporter (15-byte header). See docs/TH3_FORMAT.md.
/// Refuses payloads larger than the catalog player's `song_max`.
pub fn export_v04(song: &Song) -> Result<Vec<u8>, String> {
    let out = serialize_v04(song)?;
    enforce_payload_window(song.target, out.len())?;
    Ok(out)
}


// ---------------------------------------------------------------------------
// Variant 0x05 - 3 wavetable channels, no volume (thomsonBin3chSimple.cpp).
// ---------------------------------------------------------------------------

/// Scan phase of the 0x05 exporter: used notes plus the first wavetable
/// instrument used on each channel (the player has one fixed instrument per
/// channel and no volume column).
fn scan_v05(song: &Song) -> (Vec<u8>, [Option<usize>; 3]) {
    let mut notes: Vec<u8> = Vec::new();

    for order in &song.orders {
        for row in 0..song.pattern_length {
            for ch in 0..3 {
                let pat = &song.patterns[ch][order[ch] as usize];
                let Some(cell) = pat.rows.get(row) else { continue };
                if let Some(n) = cell.note {
                    if n <= NOTE_PAUSE && !notes.contains(&n) {
                        notes.push(n);
                    }
                }
            }
        }
    }

    if !notes.contains(&NOTE_PAUSE) {
        notes.push(NOTE_PAUSE);
    }
    notes.sort_unstable();
    // One fixed instrument per channel: the first wavetable instrument used
    // there (`Song::first_wavetable_instrument_on_channel`, the same rule the
    // pattern-grid audition follows).
    let channel_ins = [0, 1, 2].map(|ch| song.first_wavetable_instrument_on_channel(ch));
    (notes, channel_ins)
}

/// Mirrors the encodePattern lambda of thomsonBin3chSimple.cpp: 2-byte records
/// `(noteIdx, repeat)`, no instrument and no volume.
fn encode_pattern_v05(
    song: &Song,
    ch: usize,
    pidx: usize,
    used_notes: &[u8],
    vp: &VariantProfile,
) -> PatternData {
    let pat = &song.patterns[ch][pidx];
    let len = song.pattern_length;
    let stride = vp.record_stride;
    let mut pd = PatternData {
        rows: vec![0; len * stride],
        break_flags: vec![false; len],
        explicit_rows: vec![false; len],
        physical_length: 0,
        new_id: 0,
        stride,
    };
    let mut cur_note: u8 = NOTE_PAUSE;
    let note_pos = |n: u8| used_notes.iter().position(|&x| x == n).unwrap_or(0);

    for row in 0..len {
        let cell = pat.rows.get(row).cloned().unwrap_or_default();
        pd.explicit_rows[row] = cell.note.is_some();
        if cell.primary_effect().map(|e| e.kind) == Some(EFFECT_BREAK) {
            pd.break_flags[row] = true;
        }
        if let Some(n) = cell.note {
            if n <= NOTE_PAUSE {
                cur_note = n;
            }
        }
        let base = row * stride;
        pd.rows[base] = note_pos(cur_note) as u8;
        pd.rows[base + 1] = 0;
    }
    pd
}


/// Variant 0x05 exporter (12-byte header). See docs/TH3_FORMAT.md.
pub fn export_v05(song: &Song) -> Result<Vec<u8>, String> {
    if song.target != Target::Th3V05 {
        return Err("song target is not Th3V05".into());
    }
    let profile = song.target.profile();
    let vp = crate::variant::for_variant(song.target.variant_id())
        .expect("Th3V05 has a registered VariantProfile");
    let (notes, channel_ins) = scan_v05(song);
    let tempo = build_tempo_table(song);
    let bp = build_patterns(song, |ch, pidx| {
        encode_pattern_v05(song, ch, pidx, &notes, vp)
    });

    let mut out: Vec<u8> = Vec::new();

    // Header (12 bytes): no volume/instrument counts, N = used notes.
    out.extend_from_slice(b"TH3\x05");
    write16be(&mut out, bp.order_count as u16);
    out.push(bp.pattern_count[0] as u8);
    out.push(bp.pattern_count[1] as u8);
    out.push(bp.pattern_count[2] as u8);
    out.push(notes.len() as u8);
    write16be(&mut out, tempo.len() as u16);
    debug_assert_eq!(out.len(), vp.header_len, "0x05 header length mismatch");

    // Tempo table.
    for e in &tempo {
        write16be(&mut out, e.row);
        write16be(&mut out, e.samples_per_row);
    }

    // Order table.
    out.extend_from_slice(&bp.order_table);

    // Pattern directory (offsets patched after the data pass).
    let mut dir_positions = Vec::new();
    for ch in 0..3 {
        for pd in bp.maps[ch].values() {
            dir_positions.push(out.len());
            write16be(&mut out, 0);
            out.push(pd.physical_length as u8);
        }
    }

    // Pattern data (2-byte records).
    let mut data_offsets = Vec::new();
    for ch in 0..3 {
        for pd in bp.maps[ch].values() {
            data_offsets.push(out.len());
            out.extend_from_slice(&pd.rows);
        }
    }
    for (pos, off) in dir_positions.iter().zip(data_offsets.iter()) {
        patch16be(&mut out, *pos, *off as u16);
    }

    // Wavetables: exactly 3 * 256 bytes, one per channel, quantized to the target
    // profile. Missing instrument -> the reference exporter's full-scale 0/21
    // square (0x15 / 0x00).
    for ch in 0..3 {
        match channel_ins[ch].and_then(|i| song.wavetable_of(i)) {
            Some(w) => out.extend_from_slice(&quantize_wavetable(w, &profile)),
            None => out.extend((0..256).map(|j| if j < 128 { WAVE_MAX } else { 0x00 })),
        }
    }

    // Frequency table (0x045C reference, note 96 = 0).
    let table = freq::generate_freq_table(freq::REF_NOTE, freq::REF_V05);
    for &n in &notes {
        write16be(&mut out, if n <= 96 { table[n as usize] } else { 0 });
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song::{Instrument, InstrumentSource, Pattern, Sample};

    /// The 0x05 scan's fixed per-channel instrument must be exactly the
    /// [`Song::first_wavetable_instrument_on_channel`] rule (the same helper the
    /// pattern-grid audition uses): first wavetable instrument in play order,
    /// sample instruments skipped.
    #[test]
    fn scan_v05_channel_instruments_match_the_song_helper() {
        let mut song = Song::new(Target::Th3V05);
        song.pattern_length = 4;
        song.patterns = vec![
            vec![Pattern::new(4)],
            vec![Pattern::new(4)],
            vec![Pattern::new(4)],
        ];
        song.orders = vec![[0, 0, 0]];
        // Instrument 1 is a PCM sample, instrument 2 a second wavetable: 0x05
        // can only play the wave, so the scan must skip the sample and pick 2.
        song.samples.push(Sample {
            name: "s".into(),
            data: vec![1, 2, 3, 4],
            source: None,
            loop_start: None,
        });
        song.instruments.push(Instrument {
            name: "pcm".into(),
            source: InstrumentSource::Sample(0),
            volume: 15,
        });
        song.instruments.push(Instrument {
            name: "saw".into(),
            source: InstrumentSource::Wavetable(0),
            volume: 15,
        });
        // Channel 0: sample first, then the wavetable instrument.
        song.patterns[0][0].rows[0].instrument = Some(1);
        song.patterns[0][0].rows[1].instrument = Some(2);
        // Channel 1: the built-in wavetable instrument 0.
        song.patterns[1][0].rows[0].instrument = Some(0);
        // Channel 2: never references an instrument.

        let (notes, channel_ins) = scan_v05(&song);
        assert_eq!(
            channel_ins,
            [
                song.first_wavetable_instrument_on_channel(0),
                song.first_wavetable_instrument_on_channel(1),
                song.first_wavetable_instrument_on_channel(2),
            ],
            "the 0x05 scan must use the shared helper"
        );
        assert_eq!(channel_ins, [Some(2), Some(0), None]);
        assert!(notes.contains(&NOTE_PAUSE), "the scan always keeps OFF");
    }
}

