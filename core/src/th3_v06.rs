//! TH3 0x06 serializer for authored songs (Decisions 21 and 27).
//!
//! Packs the canonical [`Th3V06Assets`] and channel-2 [`crate::engine::V06Kit`]
//! built by the same `engine::authored_v06_bundle` the preview engine uses into
//! the exact 0x06 byte layout documented in `docs/TH3_FORMAT.md`. The wavetable
//! blocks mirror `Song::wavetables` 1:1 because authored records index raw
//! wavetable indices. It performs no disk I/O; `th3::export(Target::Th3V06)`
//! dispatches here behind the catalog payload-window gate, so authored 0x06
//! songs are an **experimental** export target (Decision 27). Imported 0x06
//! songs already carry their raw bytes in `Song::v06_raw` (and their verbatim
//! tables in `Song::th3_v06`) and are rejected here: they are never re-exported.

use crate::engine::authored_v06_bundle;
use crate::fx::{FREQ_ENTRIES, VOLUME_ROW, WAVETABLE_MARKER};
use crate::player_catalog::PLAYER_FX06;
use crate::song::{quantize_wavetable, Song, Target, Th3V06Assets, WAVE_LEN};

/// Maximum serialized payload accepted by the pinned 0x06 player (`$3100..$7FFF`).
///
/// Derived from the generated catalog spec (`PLAYER_FX06.song_max`) rather than
/// a numeric constant, so a manifest change moves this limit automatically.
pub const SONG_MAX: usize = PLAYER_FX06.song_max;

fn write16be(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_be_bytes());
}

/// Reject records that reference a wavetable block or PCM kit entry the file
/// does not actually carry, so the serializer fails loudly instead of emitting
/// a malformed container.
fn validate_record_references(
    assets: &Th3V06Assets,
    waves: usize,
    samples: usize,
) -> Result<(), String> {
    for (ch, patterns) in assets.patterns.iter().enumerate() {
        for (pi, records) in patterns.iter().enumerate() {
            for (ri, rec) in records.iter().enumerate() {
                if ch < 2 {
                    if rec.ins as usize >= waves {
                        return Err(format!(
                            "0x06 channel {ch} pattern {pi} record {ri} references wavetable {}, but the song carries {waves} wavetable block(s)",
                            rec.ins
                        ));
                    }
                } else if rec.ins & WAVETABLE_MARKER != 0 {
                    let wave = (rec.ins & 0x7F) as usize;
                    if wave >= waves {
                        return Err(format!(
                            "0x06 channel 2 pattern {pi} record {ri} references wavetable {wave}, but the song carries {waves} wavetable block(s)"
                        ));
                    }
                } else if rec.ins as usize >= samples {
                    return Err(format!(
                        "0x06 channel 2 pattern {pi} record {ri} references sample kit index {}, but the kit has {samples} entry/entries",
                        rec.ins
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Serialize an authored [`Target::Th3V06`] song to exact TH3 0x06 container
/// bytes in memory, enforcing the catalog player's payload window ([`SONG_MAX`],
/// `$3100..$7FFF`).
///
/// Returns a clear error instead of a panic or a truncated file when the song
/// overflows the player's payload window or when a header/count/record reference
/// cannot be represented in the format. The oversized-payload error is the same
/// catalog-shaped message `th3::export` produces for every variant.
pub fn serialize_v06(song: &Song) -> Result<Vec<u8>, String> {
    let bin = serialize_v06_unchecked(song)?;
    crate::th3::enforce_payload_window(Target::Th3V06, bin.len())?;
    Ok(bin)
}

/// [`serialize_v06`] without the payload-window gate.
///
/// Callers must apply the catalog limit themselves: `th3::export` and
/// `th3::export_payload_len` are the only intended users (`export` enforces
/// [`crate::th3::enforce_payload_window`], the measurement helper deliberately
/// reports the oversize byte count to the export popup).
pub(crate) fn serialize_v06_unchecked(song: &Song) -> Result<Vec<u8>, String> {
    if song.target != Target::Th3V06 {
        return Err(format!("song target is {:?}, not Th3V06", song.target));
    }
    if song.th3_v06.is_some() {
        return Err(
            "serialize_v06 is for authored 0x06 songs; imported songs already carry Song::v06_raw"
                .into(),
        );
    }
    if song.orders.is_empty() {
        return Err("0x06 song has no orders, so there is nothing to serialize".into());
    }

    let (assets, kit) = authored_v06_bundle(song);
    if assets.play_lengths.len() != song.orders.len() {
        return Err(format!(
            "0x06 canonical assets carry {} play length(s) for {} order(s)",
            assets.play_lengths.len(),
            song.orders.len()
        ));
    }
    if song.orders.len() > u16::MAX as usize {
        return Err(format!(
            "0x06 song has {} orders; the header stores at most {}",
            song.orders.len(),
            u16::MAX
        ));
    }
    if assets.tempo.len() > u16::MAX as usize {
        return Err(format!(
            "0x06 song has {} tempo events; the header stores at most {}",
            assets.tempo.len(),
            u16::MAX
        ));
    }
    if assets.volume_rows.len() > u8::MAX as usize {
        return Err(format!(
            "0x06 song has {} volume rows; the header stores at most {}",
            assets.volume_rows.len(),
            u8::MAX
        ));
    }

    let pat_counts = [
        assets.patterns[0].len(),
        assets.patterns[1].len(),
        assets.patterns[2].len(),
    ];
    for (ch, &count) in pat_counts.iter().enumerate() {
        if count > u8::MAX as usize {
            return Err(format!(
                "0x06 channel {ch} has {count} pattern(s); the header stores at most {}",
                u8::MAX
            ));
        }
    }
    for (ch, patterns) in assets.patterns.iter().enumerate() {
        for (pi, records) in patterns.iter().enumerate() {
            if records.len() > u8::MAX as usize {
                return Err(format!(
                    "0x06 channel {ch} pattern {pi} has {} record(s); the directory stores at most {}",
                    records.len(),
                    u8::MAX
                ));
            }
        }
    }
    for (oi, order) in song.orders.iter().enumerate() {
        for (ch, &pidx) in order.iter().enumerate() {
            if pidx as usize >= pat_counts[ch] {
                return Err(format!(
                    "0x06 order {oi} channel {ch} references pattern {pidx}, but the serialized channel has {} pattern(s)",
                    pat_counts[ch]
                ));
            }
        }
    }

    let profile = Target::Th3V06.profile();
    let waves: Vec<[u8; WAVE_LEN]> = song
        .wavetables
        .iter()
        .map(|wave| quantize_wavetable(wave, &profile))
        .collect();
    if waves.len() > 16 {
        return Err(format!(
            "0x06 song has {} wavetable(s); the player address table holds at most 16",
            waves.len()
        ));
    }
    if kit.samples.len() > 128 {
        return Err(format!(
            "0x06 song has {} sample kit entry/entries; bit 7 of the channel-2 sample byte leaves room for 128",
            kit.samples.len()
        ));
    }
    if kit.directory.len() != kit.samples.len() {
        return Err(format!(
            "0x06 kit directory has {} entry/entries for {} sample(s)",
            kit.directory.len(),
            kit.samples.len()
        ));
    }
    validate_record_references(&assets, waves.len(), kit.samples.len())?;

    let mut sample_cursor = 0usize;
    for (i, entry) in kit.directory.iter().enumerate() {
        if entry.length != kit.samples[i].len() {
            return Err(format!(
                "0x06 kit entry {i} length {} does not match its {} sample byte(s)",
                entry.length,
                kit.samples[i].len()
            ));
        }
        if entry.offset != sample_cursor {
            return Err(format!(
                "0x06 kit entry {i} offset {} is not contiguous (expected {sample_cursor})",
                entry.offset
            ));
        }
        if entry.offset > u16::MAX as usize || entry.length > u16::MAX as usize {
            return Err(format!(
                "0x06 kit entry {i} (offset {}, length {}) does not fit the 16-bit directory fields",
                entry.offset, entry.length
            ));
        }
        sample_cursor = sample_cursor
            .checked_add(entry.length)
            .ok_or_else(|| "0x06 sample data size overflow".to_string())?;
    }

    let dir_bytes = pat_counts.iter().sum::<usize>() * 3;
    let record_count: usize = assets
        .patterns
        .iter()
        .map(|patterns| patterns.iter().map(Vec::len).sum::<usize>())
        .sum();
    let record_bytes = record_count * 6;
    let sample_data_len = sample_cursor;
    let total = 15
        + assets.tempo.len() * 4
        + song.orders.len() * 4
        + dir_bytes
        + record_bytes
        + waves.len() * WAVE_LEN
        + FREQ_ENTRIES * 2
        + FREQ_ENTRIES * 4
        + assets.volume_rows.len() * VOLUME_ROW
        + kit.directory.len() * 6
        + sample_data_len;

    let pattern_data_start = 15 + assets.tempo.len() * 4 + song.orders.len() * 4 + dir_bytes;
    let mut entries: Vec<(usize, usize)> = Vec::with_capacity(pat_counts.iter().sum());
    let mut offset = pattern_data_start;
    for channel in &assets.patterns {
        for records in channel {
            entries.push((offset, records.len()));
            offset += records.len() * 6;
        }
    }
    debug_assert_eq!(offset, pattern_data_start + record_bytes);

    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"TH3");
    out.push(0x06);
    write16be(&mut out, song.orders.len() as u16);
    for &count in &pat_counts {
        out.push(count as u8);
    }
    out.push(FREQ_ENTRIES as u8);
    out.push(assets.volume_rows.len() as u8);
    out.push(waves.len() as u8);
    out.push(kit.samples.len() as u8);
    write16be(&mut out, assets.tempo.len() as u16);
    debug_assert_eq!(out.len(), 15);

    for &(row, spr) in &assets.tempo {
        write16be(&mut out, row);
        write16be(&mut out, spr);
    }
    for (i, order) in song.orders.iter().enumerate() {
        out.push(order[0]);
        out.push(order[1]);
        out.push(order[2]);
        out.push(assets.play_lengths[i]);
    }
    for &(off, phys) in &entries {
        write16be(&mut out, off as u16);
        out.push(phys as u8);
    }
    for channel in &assets.patterns {
        for records in channel {
            for rec in records {
                out.push(rec.note);
                out.push(rec.ins);
                out.push(rec.vol);
                out.push(rec.fx_type);
                out.push(rec.fx_param);
                out.push(rec.repeat);
            }
        }
    }
    for wave in &waves {
        out.extend_from_slice(wave);
    }
    for &freq in &assets.freq {
        write16be(&mut out, freq);
    }
    for &inc in &assets.pcm_increments {
        write16be(&mut out, (inc & 0xFFFF) as u16);
        write16be(&mut out, ((inc >> 16) & 0xFFFF) as u16);
    }
    for row in &assets.volume_rows {
        out.extend_from_slice(row);
    }
    for entry in &kit.directory {
        write16be(&mut out, entry.offset as u16);
        write16be(&mut out, entry.length as u16);
        write16be(&mut out, entry.loop_start.unwrap_or(0xFFFF));
    }
    for sample in &kit.samples {
        out.extend_from_slice(sample);
    }

    if out.len() != total {
        return Err(format!(
            "internal 0x06 serialization error: wrote {} byte(s), expected {total}",
            out.len()
        ));
    }
    Ok(out)
}
