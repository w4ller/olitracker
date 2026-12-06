//! TH3 binary exporter, byte-compatible with the olitracker3v Furnace exporters.
//!
//! Reference implementations (authoritative):
//! - variant 0x03: thomsonBin3ch.cpp       -> thomson3ch.bin
//! - variant 0x04: thomsonBin2ch1pcm.cpp   -> thomson2ch1pcm.bin   (TODO)
//! - variant 0x05: thomsonBin3chSimple.cpp -> thomson3chsimple.bin (TODO)
//!
//! See docs/TH3_FORMAT.md for the byte-level layouts.

use std::collections::BTreeMap;

use crate::engine::Timing;
use crate::freq;
use crate::song::{InstrumentData, Song, Target, NOTE_PAUSE};
use crate::volume::VOLUME_TABLE;

const RECORD_STRIDE: usize = 4;

pub fn export(song: &Song) -> Result<Vec<u8>, String> {
    match song.target {
        Target::Th3V03 => export_v03(song),
        other => Err(format!("variant {:#04x} not implemented yet", other.variant_id())),
    }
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
pub fn tempo_samples_per_row(bin: &[u8], row: u16) -> Option<u16> {
    if bin.len() < 14 {
        return None;
    }
    let events = u16::from_be_bytes([bin[12], bin[13]]) as usize;
    let mut found = None;
    for i in 0..events {
        let base = 14 + i * 4;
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

/// Collects used notes (always including 96 = pause), volumes and wavetable
/// instruments, sorted ascending, mirroring the exporter scan phase.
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
                    let is_wave = matches!(
                        song.instruments.get(i).map(|x| &x.data),
                        Some(InstrumentData::Wavetable(_))
                    );
                    if is_wave && !instruments.contains(&i) {
                        instruments.push(i);
                    }
                }
            }
        }
    }

    if !notes.contains(&NOTE_PAUSE) {
        notes.push(NOTE_PAUSE);
    }
    if vols.is_empty() {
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
                if cell.effect == Some(0x0D) {
                    break_found = true;
                }
                if ch == 0 && cell.effect == Some(0xF0) {
                    if let Some(v) = cell.effect_value {
                        if (1..=255).contains(&v) {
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
    /// RLE records, `RECORD_STRIDE` bytes each (noteIdx, insIdx, volIdx, repeat).
    rows: Vec<u8>,
    break_flags: Vec<bool>,
    explicit_rows: Vec<bool>,
    /// Logical rows until compression, physical record count after.
    physical_length: usize,
    new_id: usize,
}

/// Mirrors the encodePattern lambda of thomsonBin3ch.cpp.
fn encode_pattern(
    song: &Song,
    ch: usize,
    pidx: usize,
    used_notes: &[u8],
    used_volumes: &[u8],
    used_instruments: &[usize],
) -> PatternData {
    let pat = &song.patterns[ch][pidx];
    let len = song.pattern_length;
    let mut pd = PatternData {
        rows: vec![0; len * RECORD_STRIDE],
        break_flags: vec![false; len],
        explicit_rows: vec![false; len],
        physical_length: 0,
        new_id: 0,
    };
    let mut cur_note: u8 = NOTE_PAUSE;
    let mut cur_ins: usize = 0;
    let mut cur_vol: u8 = 15;
    let note_pos = |n: u8| used_notes.iter().position(|&x| x == n).unwrap_or(0);
    let vol_pos = |v: u8| used_volumes.iter().position(|&x| x == v).unwrap_or(0);

    for row in 0..len {
        let cell = pat.rows.get(row).copied().unwrap_or_default();
        pd.explicit_rows[row] = cell.note.is_some();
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
        if cell.effect == Some(0x0D) {
            pd.break_flags[row] = true;
        }
        let base = row * RECORD_STRIDE;
        pd.rows[base] = note_pos(cur_note) as u8;
        pd.rows[base + 1] = cur_ins as u8;
        pd.rows[base + 2] = vol_pos(cur_vol) as u8;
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
    let stride = RECORD_STRIDE;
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
fn build_patterns(song: &Song, used_notes: &[u8], used_volumes: &[u8], used_instruments: &[usize]) -> BuiltPatterns {
    let mut maps: [BTreeMap<usize, PatternData>; 3] = Default::default();
    let mut order_entries: Vec<(usize, usize, usize, usize)> = Vec::new();

    for order in &song.orders {
        for ch in 0..3 {
            let pidx = order[ch] as usize;
            maps[ch]
                .entry(pidx)
                .or_insert_with(|| encode_pattern(song, ch, pidx, used_notes, used_volumes, used_instruments));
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

/// Variant 0x03 exporter (14-byte header). See docs/TH3_FORMAT.md.
pub fn export_v03(song: &Song) -> Result<Vec<u8>, String> {
    if song.target != Target::Th3V03 {
        return Err("song target is not Th3V03".into());
    }
    let (notes, volumes, instruments) = scan(song);
    let tempo = build_tempo_table(song);
    let bp = build_patterns(song, &notes, &volumes, &instruments);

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

    // Wavetable block (256 bytes per used instrument).
    for &i in &instruments {
        match song.instruments.get(i).map(|x| &x.data) {
            Some(InstrumentData::Wavetable(w)) => out.extend_from_slice(w.as_ref()),
            // Fallback of the reference exporter: full-scale square wave.
            _ => out.extend((0..256).map(|j| if j < 128 { 0xFF } else { 0x00 })),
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
