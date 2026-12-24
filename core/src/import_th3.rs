//! TH3 (`.bin`) importer: read a released olitracker3v binary back into a
//! [`Song`].
//!
//! Supports the frozen variants 0x03, 0x04, 0x05 and the read-only experimental
//! 0x06 variant (see docs/TH3_FORMAT.md). The importer is **read-only**: it
//! never changes the exporter, the players or the byte layouts, and it is
//! std-only/headless so the core keeps building without extra crates. A 0x06
//! import also retains the exact file bytes in [`Song::v06_raw`] for the offline
//! 6809 renderer; that field is in-memory only and is not written to `.olt`.
//!
//! # What survives the round trip
//!
//! For a binary written by [`crate::th3`] the import is byte-exact: exporting the
//! imported song reproduces the input file. [`ImportReport::round_trip`] verifies
//! this. A legacy volume table is the one tolerated exception: differences that
//! are confined to the volume-table region are reported as
//! [`RoundTrip::Normalized`] (an info line) because the exporter always writes the
//! canonical rows; any difference outside that region is a [`RoundTrip::Diff`]
//! with the first differing byte and the section that holds it.
//!
//! The TH3 format does not store everything the model holds, and it stores some
//! things in a state-based (RLE) form. The mapping is therefore:
//!
//! - **notes**: the frequency counter is inverted through the variant's frozen
//!   frequency table, so a stored counter maps back to exactly one note;
//! - **volumes**: the stored 22-byte block is matched against the 16 rows of
//!   [`crate::volume::VOLUME_TABLE`]. Exporter-written files match a row exactly;
//!   legacy files from the original olitracker3v use a slightly different curve,
//!   so each block is mapped to its **nearest** row (exact matches are honoured
//!   first), distinct blocks are kept on distinct levels (nearest free level) so
//!   no two cells collapse into one, and the re-export **normalizes** the table
//!   to the canonical rows;
//! - **wavetables / samples**: imported at the DAC resolution actually stored
//!   (256 x 21 points, 6-bit levels), one instrument per stored block/sample;
//! - **tempo**: the stored `samples_per_row` integers are inverted through the
//!   frozen [`crate::engine::Timing::samples_per_row_mode`] formula, event 0
//!   becoming the song BPM and later events `0xF0` effects on channel 0;
//! - **row layout**: `pattern_length` becomes the longest `playLength` and every
//!   order that is shorter gets a synthesized break (`0x0D`) on a channel where
//!   the truncation is byte-invisible;
//! - **cells**: every RLE record start gets an explicit note (the players reset
//!   the channel phase on each new record, so a record start *is* a retrigger)
//!   and the instrument the record carries; rows inside a record are left empty
//!   so they keep compressing;
//! - **volume-only rows** (0x03, and 0x04 channels 0/1): a record with bit 7 of
//!   the volume byte set is an explicit "move the volume, keep the note": the
//!   player re-points the volume table base and leaves wavetable/frequency/phase
//!   alone, so it imports with the volume and **no** note/instrument, and
//!   [`ImportReport::infos`] counts it. Legacy files carry no flag, so there
//!   "only the volume changed" and "the running note is retriggered" are the
//!   **same bytes**; those records become a note cell (the old players do
//!   retrigger) and are reported separately. 0x04 channel 2 stores `0xFF` for
//!   "keep the note", so a volume-only record there imports without a note;
//! - **volumes**: the level is sticky per channel across patterns and orders,
//!   starting at 15 (the maximum) and never written on every row: a cell carries
//!   a volume only where the level *changes*. The exporter rebuilds the unchanged
//!   rows from that state, so the round trip stays byte-exact, and a pattern
//!   played twice keeps the volumes its first occurrence in play order needed
//!   (no compensation for a different entry level). The used-volume **table** is
//!   rebuilt from the cells plus the level 15 the exporter always stores, so a
//!   file whose leading rows repeat the default 15 keeps that block and those rows
//!   keep reading 15 - never whatever level happens to sort first.
//!
//! Anything the format cannot express is defaulted and listed in
//! [`ImportReport::warnings`]: names, author, rows-per-beat, effect columns,
//! instrument default volume, `TempoMode` (always [`TempoMode::Legacy`]) and the
//! physical sample layout (offsets/gaps). [`ImportReport::infos`] carries the
//! notes about what the file cannot be more specific about (the volume-only
//! record starts above): they are neither losses nor warnings.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use crate::engine::{freq_table, Timing};
use crate::sha256;
use crate::song::{
    Effect, Instrument, InstrumentSource, Pattern, Sample, Song, Target, TempoMode, Th3V06Assets,
    Wavetable, EFFECT_BPM, EFFECT_BREAK, MAX_SAMPLE_LEN, NOTE_PAUSE, WAVE_LEN, WAVE_MAX,
};
use crate::variant::{for_variant, VariantProfile};
use crate::volume::{VOLUME_TABLE, WAVE_VALUES};

/// The [`VariantProfile`] for a variant byte that [`parse`] has already
/// accepted. `parse` rejects unknown bytes before any later stage runs, so the
/// lookup cannot fail here.
fn profile(variant: u8) -> &'static VariantProfile {
    for_variant(variant).expect("parse() rejects unknown TH3 variants")
}
/// Hard cap on the imported pattern length. `playLength` is a u8 (<= 255) and
/// `repeat` bytes can cover far more rows than that in a corrupt file, so the
/// reconstruction stops here instead of allocating an unbounded pattern.
const MAX_IMPORT_ROWS: usize = 256;
/// Highest BPM the tempo-table inversion scans (`Song::bpm` is a u16).
const MAX_BPM: u16 = 65535;


/// Result of [`import`]: the imported song plus everything the UI should tell the
/// user about what could and could not be represented.
#[derive(Clone, Debug)]
pub struct Imported {
    pub song: Song,
    pub report: ImportReport,
}

/// Counts read straight from the binary header/sections. Useful as a cross-check
/// against the inspector and as a compact "what did I just load" summary.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// Variant byte (0x03, 0x04, 0x05 or 0x06).
    pub variant: u8,
    /// Number of orders (playback positions).
    pub order_count: usize,
    /// Patterns per channel.
    pub pattern_count: [usize; 3],
    /// Entries in the used-notes list (including note 96 = pause).
    pub used_notes: usize,
    /// Entries in the used-volumes list (0 for 0x05, which has no volume table).
    pub used_volumes: usize,
    /// Stored wavetable blocks (used instruments for 0x03/0x04, always 3 for 0x05).
    pub wavetable_blocks: usize,
    /// Stored PCM samples (0x04 only).
    pub used_samples: usize,
    /// Tempo-table events.
    pub tempo_events: usize,
    /// `samples/row` of the first tempo event (the one that governs row 0), i.e.
    /// the length of a row in DAC samples. `None` when the file has no tempo
    /// table. This is the number to compare when proving that two programs play
    /// the same file at the same tempo (a 0x06 row is `spr` DAC writes long).
    pub samples_per_row: Option<u16>,
    /// Rows per pattern after the import (the longest `playLength`).
    pub pattern_length: usize,
    /// `playLength` of every order, in order.
    pub play_lengths: Vec<usize>,
    /// File size in bytes.
    pub file_size: usize,
}

/// Outcome of the export-after-import self-check: does re-exporting the imported
/// song reproduce the input file byte for byte?
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoundTrip {
    /// Re-exporting the imported song reproduces the input exactly.
    Identical,
    /// The only differences are inside the volume table: the file used a legacy
    /// (non-canonical) curve, so the import mapped each block to a canonical level
    /// and the re-export writes the canonical rows. This is an intentional,
    /// documented normalization, not a loss elsewhere in the song.
    Normalized {
        /// Number of differing bytes inside the volume-table region.
        bytes: usize,
        /// Number of volume blocks touched by those differences.
        blocks: usize,
    },
    /// The first byte that differs, with the section it belongs to and both
    /// values, so a lossy input is easy to explain (e.g. an `Exact`-mode tempo
    /// table).
    Diff {
        offset: usize,
        field: String,
        in_file: u8,
        reexport: u8,
    },
    /// The self-check could not run (the exporter refused the imported song).
    Unreproducible(String),
}

impl RoundTrip {
    pub fn is_identical(&self) -> bool {
        matches!(self, RoundTrip::Identical)
    }

    /// True when the only differences are the intentional volume-table
    /// normalization (a legacy curve mapped onto the canonical rows).
    pub fn is_normalized(&self) -> bool {
        matches!(self, RoundTrip::Normalized { .. })
    }

    /// One-line, user-facing description of the self-check result.
    pub fn describe(&self) -> String {
        match self {
            RoundTrip::Identical => "re-export is byte-identical to the file".into(),
            RoundTrip::Normalized { bytes, blocks } => format!(
                "volume table normalized to the canonical rows (info: {bytes} byte(s) in {blocks} block(s) intentionally differ)"
            ),
            RoundTrip::Diff {
                offset,
                field,
                in_file,
                reexport,
            } => format!(
                "re-export differs at offset {offset} ({field}): file 0x{in_file:02X}, re-export 0x{reexport:02X}"
            ),
            RoundTrip::Unreproducible(why) => format!("re-export not verified: {why}"),
        }
    }
}

impl Default for RoundTrip {
    fn default() -> Self {
        RoundTrip::Unreproducible("self-check did not run".into())
    }
}

/// Everything the import learned, including the bytes that could not be
/// represented faithfully.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    /// File the report describes: the `.bin` name when imported from disk,
    /// otherwise the song stem, otherwise `"(in-memory)"`. Shown so a Rust
    /// preview and a DCmoto run are labelled with the same file.
    pub file_name: String,
    /// Lower-case hex SHA-256 of the imported bytes, the same digest
    /// `songs/manifest.txt` (`sha256 <hex>`) and `sha256sum` print.
    pub file_sha256: String,
    pub summary: Summary,
    /// Human-readable, ordered list of lossy mappings and dropped data. Empty
    /// for a binary produced by this program from a project that only used what
    /// the format can express.
    pub warnings: Vec<String>,
    /// Ordered notes about what the imported song now *says* where the file
    /// cannot be more specific. Nothing is lost, so these are not warnings: they
    /// are printed with the report and never change the round-trip verdict.
    ///
    /// Currently the record starts that only change the volume on a wavetable
    /// channel (0x03 channels 0..2, 0x04 channels 0/1). Such a record is
    /// byte-identical to a same-note retrigger, and the players reset the phase
    /// on every record start, so the importer writes the note: the count keeps
    /// that written note from being mistaken for an authored one.
    pub infos: Vec<String>,
    pub round_trip: RoundTrip,
}

impl ImportReport {
    pub fn has_warnings(&self) -> bool {
        !self.warnings.is_empty()
    }

    /// Multi-line summary for the import dialog / logs.
    ///
    /// The first three lines identify the file (name, SHA-256, and the row 0
    /// `samples/row`) so the report can be matched against the `sha256` line in
    /// the asm repository's manifest and against a DCmoto hardware run.
    pub fn text(&self) -> String {
        let s = &self.summary;
        let extra = if s.variant == 0x04 || s.variant == 0x06 {
            format!(", {} sample(s)", s.used_samples)
        } else {
            String::new()
        };
        let mut out = format!(
            "File: {}\nSHA-256: {}\n",
            self.file_name, self.file_sha256
        );
        if let Some(spr) = s.samples_per_row {
            out.push_str(&format!("samples/row: {spr}\n"));
        }
        out.push_str(&format!(
            "TH3 0x{:02X}: {} order(s), {} pattern(s) ({}/{}/{}), {} note(s), {} volume(s), {} wavetable(s){}, {} tempo event(s), {} row(s)\n",
            s.variant,
            s.order_count,
            s.pattern_count.iter().sum::<usize>(),
            s.pattern_count[0],
            s.pattern_count[1],
            s.pattern_count[2],
            s.used_notes,
            s.used_volumes,
            s.wavetable_blocks,
            extra,
            s.tempo_events,
            s.pattern_length,
        ));
        out.push_str(&format!("Self-check: {}\n", self.round_trip.describe()));
        if !self.infos.is_empty() {
            out.push_str(&format!("{} info(s):\n", self.infos.len()));
            for i in &self.infos {
                out.push_str("  - ");
                out.push_str(i);
                out.push('\n');
            }
        }
        if self.warnings.is_empty() {
            out.push_str("No lossy conversions.\n");
        } else {
            out.push_str(&format!("{} warning(s):\n", self.warnings.len()));
            for w in &self.warnings {
                out.push_str("  - ");
                out.push_str(w);
                out.push('\n');
            }
        }
        out
    }
}

/// Import a TH3 `.bin` held in memory. The song is named `imported 0xNN`; use
/// [`import_file`] to derive the name and the report's file label from a path.
pub fn import(bin: &[u8]) -> Result<Imported, String> {
    import_named(bin, None, None)
}

/// Import a TH3 `.bin` from disk, naming the song after the file stem and
/// labelling the report with the file's own name and SHA-256.
pub fn import_file(path: &Path) -> Result<Imported, String> {
    let bin =
        std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty());
    import_named(&bin, stem, Some(path))
}

/// File label for the report: the file's own name when there is one, else the
/// song stem, else a marker for bytes that never touched the disk.
fn file_label(source: Option<&Path>, name: Option<&str>) -> String {
    source
        .and_then(Path::file_name)
        .and_then(|n| n.to_str())
        .map(str::to_string)
        .or_else(|| name.map(str::to_string))
        .unwrap_or_else(|| "(in-memory)".to_string())
}

/// Shared entry point: parse, decode, build, self-check.
fn import_named(
    bin: &[u8],
    name: Option<&str>,
    source: Option<&Path>,
) -> Result<Imported, String> {
    // 0x06 has a different record/table layout and is read-only: its raw tables
    // are preserved in `Song::th3_v06`, not re-derived.
    if bin.len() >= 4 && bin[3] == 0x06 {
        return import_v06(bin, name, source);
    }
    let raw = parse(bin)?;
    let layout = raw.layout.clone();
    let mut warnings: Vec<String> = Vec::new();
    let mut infos: Vec<String> = Vec::new();
    let (song, summary) = build(raw, bin.len(), name, &mut warnings, &mut infos)?;
    let round_trip = self_check(&song, bin, &layout);
    Ok(Imported {
        song,
        report: ImportReport {
            file_name: file_label(source, name),
            file_sha256: sha256::hex(bin),
            summary,
            warnings,
            infos,
            round_trip,
        },
    })
}

/// One byte range of the input with a human-readable label, used to turn a
/// differing offset into "wavetable block 0" and similar.
#[derive(Clone, Debug)]
struct Layout {
    regions: Vec<(usize, usize, String)>,
}

impl Layout {
    fn new() -> Self {
        Layout {
            regions: Vec::new(),
        }
    }

    /// Record that `[start, end)` holds `label`.
    fn add(&mut self, start: usize, end: usize, label: impl Into<String>) {
        self.regions.push((start, end, label.into()));
    }

    /// Label of the region containing `offset`, or a generic description.
    fn label(&self, offset: usize) -> String {
        for (start, end, label) in &self.regions {
            if offset >= *start && offset < *end {
                return format!("{label} +{}", offset - start);
            }
        }
        "beyond the last section".to_string()
    }

    /// Byte range `[start, end)` of the first region whose label is `label`.
    fn region(&self, label: &str) -> Option<(usize, usize)> {
        self.regions
            .iter()
            .find(|(_, _, l)| l == label)
            .map(|(start, end, _)| (*start, *end))
    }
}

/// Bounds-checked sequential reader over the whole file. Every failure names the
/// variant, the section and the offsets, so a truncated file is self-explaining.
struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
    variant: u8,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8], pos: usize, variant: u8) -> Self {
        Cursor { buf, pos, variant }
    }

    fn err(&self, what: &str, need: usize) -> String {
        format!(
            "TH3 0x{:02X}: {what} is truncated (need {need} byte(s) at offset {}, file is {} byte(s))",
            self.variant,
            self.pos,
            self.buf.len()
        )
    }

    fn bytes(&mut self, n: usize, what: &str) -> Result<&'a [u8], String> {
        let end = self.pos.checked_add(n).ok_or_else(|| self.err(what, n))?;
        if end > self.buf.len() {
            return Err(self.err(what, n));
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self, what: &str) -> Result<u8, String> {
        Ok(self.bytes(1, what)?[0])
    }

    fn u16be(&mut self, what: &str) -> Result<u16, String> {
        let b = self.bytes(2, what)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    /// Everything from the cursor to the end of the file (the 0x04 sample data
    /// block has no declared length: it runs to EOF).
    fn rest(&mut self) -> &'a [u8] {
        let start = self.pos.min(self.buf.len());
        self.pos = self.buf.len();
        &self.buf[start..]
    }
}

/// One RLE record as stored in the file: `(note, ins/sample, volume, repeat)`.
/// For 0x05 the `ins`/`vol` bytes do not exist and are left at 0.
#[derive(Clone, Copy, Debug)]
struct Record {
    note: u8,
    ins: u8,
    vol: u8,
    /// Bit 7 of the stored volume byte: this record re-points the volume table
    /// base only, keeping the running note's wavetable/frequency/phase (a
    /// "fade" row). The player never retriggers on it.
    vol_only: bool,
    /// Extra logical rows covered by this record (`0` = one row).
    repeat: usize,
}

/// One pattern as stored: its decoded records (one per directory entry).
#[derive(Clone, Debug)]
struct RawPattern {
    records: Vec<Record>,
}

/// One raw PCM sample (0x04): DAC bytes plus loop start.
#[derive(Clone, Debug)]
struct RawSample {
    data: Vec<u8>,
    loop_start: Option<u16>,
}

/// The whole file decoded into flat, variant-neutral tables. `build` turns this
/// into a [`Song`].
#[derive(Clone, Debug)]
struct Raw {
    variant: u8,
    layout: Layout,
    tempo: Vec<(u16, u16)>,
    /// `(pat0, pat1, pat2, playLength)` per order.
    orders: Vec<[u8; 4]>,
    pat_counts: [usize; 3],
    patterns: [Vec<RawPattern>; 3],
    /// Frequency counters, in used-notes order.
    note_counters: Vec<u16>,
    /// 22-byte volume blocks, in used-volumes order.
    volume_blocks: Vec<[u8; WAVE_VALUES]>,
    /// 256-byte wavetable blocks (one per channel for 0x05).
    wave_blocks: Vec<[u8; WAVE_LEN]>,
    samples: Vec<RawSample>,
    /// 0x04 PCM increment table (regenerated on export, only used to warn).
    pcm_incs: Vec<u32>,
    /// Bytes after the last known section (normally 0).
    trailing: usize,
}

/// Parse the file into flat tables. Structural problems (bad magic, unknown
/// variant, truncation, out-of-range offsets) are errors; everything that is
/// merely unusual is left for `build` to warn about.
fn parse(bin: &[u8]) -> Result<Raw, String> {
    if bin.len() < 4 {
        return Err(format!(
            "TH3: file is {} byte(s), shorter than the 4-byte magic",
            bin.len()
        ));
    }
    if &bin[0..3] != b"TH3" {
        return Err(format!(
            "not a TH3 file (magic {:02X} {:02X} {:02X}, expected 54 48 33)",
            bin[0], bin[1], bin[2]
        ));
    }
    let variant = bin[3];
    let vp = match for_variant(variant) {
        Some(vp) => vp,
        None => {
            return Err(format!(
                "TH3 0x{variant:02X} is not supported by the importer (only 0x03/0x04/0x05)"
            ))
        }
    };
    let (header, stride) = (vp.header_len, vp.record_stride);
    if bin.len() < header {
        return Err(format!(
            "TH3 0x{variant:02X}: header is truncated (need {header} byte(s), file is {} byte(s))",
            bin.len()
        ));
    }

    // ---- Header ----
    let order_count = u16::from_be_bytes([bin[4], bin[5]]) as usize;
    let pat_counts = [bin[6] as usize, bin[7] as usize, bin[8] as usize];
    let tempo_count =
        u16::from_be_bytes([bin[vp.tempo_count_off], bin[vp.tempo_count_off + 1]]) as usize;
    let (note_count, vol_count, ins_count, sample_count) = match variant {
        0x04 => (
            bin[9] as usize,
            bin[10] as usize,
            bin[11] as usize,
            bin[12] as usize,
        ),
        0x05 => (bin[9] as usize, 0, 0, 0),
        _ => (bin[9] as usize, bin[10] as usize, bin[11] as usize, 0),
    };

    let mut layout = Layout::new();
    layout.add(0, header, "header");
    let mut cur = Cursor::new(bin, header, variant);

    // ---- 1. Tempo table ----
    let region = cur.pos;
    let mut tempo = Vec::with_capacity(tempo_count);
    for _ in 0..tempo_count {
        let row = cur.u16be("tempo table")?;
        let spr = cur.u16be("tempo table")?;
        tempo.push((row, spr));
    }
    layout.add(region, cur.pos, "tempo table");

    // ---- 2. Order table ----
    let region = cur.pos;
    let mut orders = Vec::with_capacity(order_count);
    for _ in 0..order_count {
        let p0 = cur.u8("order table")?;
        let p1 = cur.u8("order table")?;
        let p2 = cur.u8("order table")?;
        let play_length = cur.u8("order table")?;
        orders.push([p0, p1, p2, play_length]);
    }
    layout.add(region, cur.pos, "order table");

    // ---- 3. Pattern directory ----
    let region = cur.pos;
    let mut dir: [Vec<(usize, usize)>; 3] = Default::default();
    for (ch, entries) in dir.iter_mut().enumerate() {
        for _ in 0..pat_counts[ch] {
            let off = cur.u16be("pattern directory")? as usize;
            let phys = cur.u8("pattern directory")? as usize;
            entries.push((off, phys));
        }
    }
    layout.add(region, cur.pos, "pattern directory");
    let dir_end = cur.pos;

    // ---- 4. Pattern data (absolute offsets from the pattern directory) ----
    let mut patterns: [Vec<RawPattern>; 3] = Default::default();
    let mut data_end = dir_end;
    for (ch, entries) in dir.iter().enumerate() {
        for (pi, &(offset, phys)) in entries.iter().enumerate() {
            let want = phys * stride;
            let end = offset.checked_add(want).ok_or_else(|| {
                format!("TH3 0x{variant:02X}: channel {ch} pattern {pi} offset {offset} overflows")
            })?;
            if end > bin.len() {
                return Err(format!(
                    "TH3 0x{variant:02X}: channel {ch} pattern {pi} is truncated (needs {want} byte(s) at offset {offset}, file is {} byte(s))",
                    bin.len()
                ));
            }
            let mut records = Vec::with_capacity(phys);
            for i in 0..phys {
                let base = offset + i * stride;
                let raw_vol = if vp.supports_volume { bin[base + 2] } else { 0 };
                records.push(Record {
                    note: bin[base],
                    ins: if vp.supports_instrument {
                        bin[base + 1]
                    } else {
                        0
                    },
                    // volIdx is 0..15, so bit 7 is free for the volume-only flag.
                    vol: raw_vol & 0x7F,
                    vol_only: raw_vol & 0x80 != 0,
                    repeat: bin[base + stride - 1] as usize,
                });
            }
            layout.add(offset, end, format!("channel {ch} pattern {pi}"));
            patterns[ch].push(RawPattern { records });
            data_end = data_end.max(end);
        }
    }
    let mut cur = Cursor::new(bin, data_end, variant);

    // ---- 5. Wavetables (one per used instrument; one per channel when the
    // variant fixes the instrument per channel, as 0x05 does) ----
    let wave_count = if vp.supports_instrument {
        ins_count
    } else {
        vp.channels
    };
    let region = cur.pos;
    let mut wave_blocks = Vec::with_capacity(wave_count);
    for _ in 0..wave_count {
        let bytes = cur.bytes(WAVE_LEN, "wavetable blocks")?;
        let mut block = [0u8; WAVE_LEN];
        block.copy_from_slice(bytes);
        wave_blocks.push(block);
    }
    layout.add(region, cur.pos, "wavetable blocks");

    // ---- 6. Frequency table ----
    let region = cur.pos;
    let mut note_counters = Vec::with_capacity(note_count);
    for _ in 0..note_count {
        note_counters.push(cur.u16be("frequency table")?);
    }
    layout.add(region, cur.pos, "frequency table");

    // ---- 7. 0x04 PCM increment table (regenerated on export) ----
    let mut pcm_incs: Vec<u32> = Vec::new();
    if vp.ch2_pcm_flags {
        let region = cur.pos;
        for _ in 0..note_count {
            let lo = cur.u16be("PCM increment table")? as u32;
            let hi = cur.u16be("PCM increment table")? as u32;
            pcm_incs.push((hi << 16) | lo);
        }
        layout.add(region, cur.pos, "PCM increment table");
    }

    // ---- 8. Volume table ----
    let region = cur.pos;
    let mut volume_blocks = Vec::with_capacity(vol_count);
    for _ in 0..vol_count {
        let bytes = cur.bytes(WAVE_VALUES, "volume table")?;
        let mut block = [0u8; WAVE_VALUES];
        block.copy_from_slice(bytes);
        volume_blocks.push(block);
    }
    layout.add(region, cur.pos, "volume table");

    // ---- 9. 0x04 sample directory + data block ----
    let mut samples = Vec::new();
    let trailing;
    if vp.ch2_pcm_flags && sample_count > 0 {
        let region = cur.pos;
        let mut entries = Vec::with_capacity(sample_count);
        for _ in 0..sample_count {
            let offset = cur.u16be("sample directory")? as usize;
            let length = cur.u16be("sample directory")? as usize;
            let loop_start = cur.u16be("sample directory")?;
            entries.push((offset, length, loop_start));
        }
        layout.add(region, cur.pos, "sample directory");
        let data_start = cur.pos;
        let block = cur.rest();
        let mut used_end = 0usize;
        for (i, &(offset, length, loop_start)) in entries.iter().enumerate() {
            let end = offset.checked_add(length).unwrap_or(usize::MAX);
            if end > block.len() {
                return Err(format!(
                    "TH3 0x04: sample {i} is truncated (offset {offset} + {length} byte(s) > {} byte(s) of sample data)",
                    block.len()
                ));
            }
            used_end = used_end.max(end);
            samples.push(RawSample {
                data: block[offset..end].to_vec(),
                loop_start: if loop_start == vp.one_shot_sentinel {
                    None
                } else {
                    Some(loop_start)
                },
            });
        }
        layout.add(data_start, data_start + used_end, "sample data");
        trailing = block.len() - used_end;
    } else {
        trailing = bin.len().saturating_sub(cur.pos);
        layout.add(cur.pos, bin.len(), "trailing bytes");
    }

    Ok(Raw {
        variant,
        layout,
        tempo,
        orders,
        pat_counts,
        patterns,
        note_counters,
        volume_blocks,
        wave_blocks,
        samples,
        pcm_incs,
        trailing,
    })
}

/// Per-section decoders: map a stored byte back to a model value, warning once
/// per out-of-range index.
struct Decode {
    vp: &'static VariantProfile,
    /// Note value per used-notes index.
    notes: Vec<u8>,
    /// Volume level per used-volumes index.
    volumes: Vec<u8>,
    /// Number of wavetable instruments (their index range is `0..wave_count`).
    wave_count: usize,
    /// Number of PCM samples; their instruments are `wave_count..+sample_count`.
    sample_count: usize,
    warned_notes: BTreeSet<u8>,
    warned_volumes: BTreeSet<u8>,
    warned_instruments: BTreeSet<u8>,
}

impl Decode {
    fn note(&mut self, idx: u8, w: &mut Vec<String>) -> Option<u8> {
        match self.notes.get(idx as usize) {
            Some(&n) => Some(n),
            None => {
                if self.warned_notes.insert(idx) {
                    w.push(format!(
                        "note index {idx} is out of range (the file lists {} note(s)); the cell is left empty",
                        self.notes.len()
                    ));
                }
                None
            }
        }
    }

    fn volume(&mut self, idx: u8, w: &mut Vec<String>) -> Option<u8> {
        // The exporter writes the running volume index even when the song has no
        // volume at all (the table is then empty and `unwrap_or(0)` yields 0), so
        // an index into an empty table is normal, not an error.
        if self.volumes.is_empty() {
            return None;
        }
        match self.volumes.get(idx as usize) {
            Some(&v) => Some(v),
            None => {
                if self.warned_volumes.insert(idx) {
                    w.push(format!(
                        "volume index {idx} is out of range (the file lists {} volume(s)); the cell is left empty",
                        self.volumes.len()
                    ));
                }
                None
            }
        }
    }

    /// Global instrument index for a stored `ins` (0x03, channels 0/1 of 0x04) or
    /// `sample` byte (0x04 channel 2, where bit 7 marks a wavetable entry).
    fn instrument(&mut self, ch: usize, byte: u8, w: &mut Vec<String>) -> Option<u8> {
        // Same as `volume`: with no instrument in the file the exporter still
        // writes the running index (0), which addresses nothing.
        if self.wave_count + self.sample_count == 0 {
            return None;
        }
        let ch2 = self.vp.ch2_pcm_flags && ch == 2;
        let from_sample = ch2 && byte & 0x80 == 0;
        let pos = if ch2 && !from_sample {
            (byte & 0x7F) as usize
        } else {
            byte as usize
        };
        if from_sample {
            if pos < self.sample_count {
                return Some((self.wave_count + pos) as u8);
            }
        } else if pos < self.wave_count {
            return Some(pos as u8);
        }
        if self.warned_instruments.insert(byte) {
            w.push(format!(
                "TH3 0x{:02X} channel {ch}: instrument byte 0x{byte:02X} is out of range ({} wavetable(s), {} sample(s)); the cell is left empty",
                self.vp.variant_id, self.wave_count, self.sample_count
            ));
        }
        None
    }
}

/// Turn the parsed sections into a [`Song`]. Only structurally impossible files
/// are rejected; everything else is imported plus a warning per lossy mapping.
fn build(
    raw: Raw,
    file_size: usize,
    name: Option<&str>,
    warnings: &mut Vec<String>,
    infos: &mut Vec<String>,
) -> Result<(Song, Summary), String> {
    let variant = raw.variant;
    let vp = profile(variant);
    let target = match variant {
        0x03 => Target::Th3V03,
        0x04 => Target::Th3V04,
        _ => Target::Th3V05,
    };
    let banner = format!("TH3 0x{variant:02X}");
    let timing = Timing::for_target(target);
    let table = freq_table(target);

    if raw.orders.is_empty() {
        return Err(format!(
            "{banner}: the file has no orders, so there is nothing to import"
        ));
    }
    for (oi, order) in raw.orders.iter().enumerate() {
        for ch in 0..3 {
            let pid = order[ch] as usize;
            if pid >= raw.pat_counts[ch] {
                return Err(format!(
                    "{banner}: order {oi} channel {ch} references pattern {pid}, but the channel stores only {} pattern(s)",
                    raw.pat_counts[ch]
                ));
            }
        }
    }
    let instrument_count = raw.wave_blocks.len() + raw.samples.len();
    if instrument_count > u8::MAX as usize {
        return Err(format!(
            "{banner}: {instrument_count} instruments cannot be addressed with a single byte"
        ));
    }

    // -- byte -> model value tables -----------------------------------------
    let mut dec = Decode {
        vp,
        notes: Vec::new(),
        volumes: Vec::new(),
        wave_count: raw.wave_blocks.len(),
        sample_count: raw.samples.len(),
        warned_notes: BTreeSet::new(),
        warned_volumes: BTreeSet::new(),
        warned_instruments: BTreeSet::new(),
    };
    for (i, &counter) in raw.note_counters.iter().enumerate() {
        let (note, exact) = nearest_note(counter, &table);
        if !exact {
            warnings.push(format!(
                "{banner}: frequency entry {i} (counter {counter}) matches no note exactly; imported as note {note} (counter {})",
                table[note as usize]
            ));
        }
        dec.notes.push(note);
    }
    // Volumes: map every stored block to a canonical level while keeping
    // distinct blocks on distinct levels (see `assign_volume_levels`).
    dec.volumes = assign_volume_levels(&raw.volume_blocks, warnings, &banner);

    // The 0x04 PCM increment table is derived from the note list, so a stored
    // entry that disagrees with it cannot survive the re-export.
    if !raw.pcm_incs.is_empty() {
        let mut bad: Vec<String> = Vec::new();
        for (i, &stored) in raw.pcm_incs.iter().enumerate() {
            let note = dec.notes.get(i).copied().unwrap_or(NOTE_PAUSE);
            let want = if note <= 95 {
                crate::freq::pcm_increment(note)
            } else {
                0
            };
            if stored != want {
                bad.push(format!("{i} (file 0x{stored:08X}, regenerated 0x{want:08X})"));
            }
        }
        if !bad.is_empty() {
            warnings.push(format!(
                "{banner}: {} PCM increment entr(y/ies) disagree with the note list and are regenerated on export: {}",
                bad.len(),
                bad.iter().take(4).cloned().collect::<Vec<_>>().join(", ")
            ));
        }
    }

    // -- pattern length ------------------------------------------------------
    let mut pattern_length = raw.orders.iter().map(|o| o[3] as usize).max().unwrap_or(1);
    for ch in 0..3 {
        for rp in &raw.patterns[ch] {
            let logical: usize = rp.records.iter().map(|r| r.repeat as usize + 1).sum();
            pattern_length = pattern_length.max(logical);
        }
    }
    if pattern_length > MAX_IMPORT_ROWS {
        warnings.push(format!(
            "{banner}: the pattern data covers {pattern_length} row(s); only the first {MAX_IMPORT_ROWS} rows are imported"
        ));
        pattern_length = MAX_IMPORT_ROWS;
    }
    let pattern_length = pattern_length.max(1);

    // -- patterns ------------------------------------------------------------
    let mut patterns: [Vec<Pattern>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let mut record_starts: [Vec<Vec<usize>>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    // Decoded volume level per row, from the records only (a TH3 record start is
    // the only place a pattern carries a volume byte). `None` where the record
    // start has no volume or the file has no volume table (0x05).
    let mut row_levels: [Vec<Vec<Option<u8>>>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    // Rows that *start* a flagged (volume-only) record. Their level must be kept
    // as an explicit cell even when it equals the running level, otherwise the
    // "keep only changes" volume rule would erase the record boundary and the
    // flag with it (see `rle_edge_v03.bin`).
    let mut row_forced: [Vec<Vec<bool>>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    // Channel 2 (0x04) row bytes, kept to rebuild record boundaries that only
    // the compressor could have produced (see the pass below).
    let mut ch2_bytes: Vec<Vec<(u8, u8, u8)>> = Vec::new();

    for ch in 0..3 {
        for (pi, rp) in raw.patterns[ch].iter().enumerate() {
            let mut pat = Pattern::new(pattern_length);
            let mut starts: Vec<usize> = Vec::new();
            let mut levels: Vec<Option<u8>> = vec![None; pattern_length];
            let mut forced: Vec<bool> = vec![false; pattern_length];
            let mut triples: Vec<(u8, u8, u8)> = Vec::new();
            let mut row = 0usize;
            for rec in &rp.records {
                let span = rec.repeat as usize + 1;
                if row < pattern_length {
                    starts.push(row);
                    // Bit 7: the record only moves the volume, so the note and
                    // the instrument are inherited from the running state and the
                    // player must not retrigger. Otherwise decode them as usual.
                    let (note, instrument) = if rec.vol_only {
                        (None, None)
                    } else {
                        let note = if vp.ch2_pcm_flags && ch == 2 {
                            match rec.note {
                                b if b == vp.ch2_pcm_note_inherit => None,
                                b if b == vp.ch2_pcm_note_off => Some(NOTE_PAUSE),
                                idx => dec.note(idx, warnings),
                            }
                        } else {
                            dec.note(rec.note, warnings)
                        };
                        let instrument = if vp.supports_instrument {
                            dec.instrument(ch, rec.ins, warnings)
                        } else {
                            None
                        };
                        (note, instrument)
                    };
                    let volume = if vp.supports_volume {
                        dec.volume(rec.vol, warnings)
                    } else {
                        None
                    };
                    if let Some(cell) = pat.rows.get_mut(row) {
                        cell.note = note;
                        cell.instrument = instrument;
                    }
                    levels[row] = volume;
                    forced[row] = rec.vol_only;
                }
                for _ in 0..span {
                    if triples.len() < pattern_length {
                        triples.push((rec.note, rec.ins, rec.vol));
                    }
                }
                row = row.saturating_add(span);
            }
            if ch == 2 && vp.ch2_pcm_flags {
                ch2_bytes.push(triples);
            }
            let played = raw
                .orders
                .iter()
                .filter(|o| o[ch] as usize == pi)
                .map(|o| o[3] as usize)
                .max();
            match played {
                Some(played) => {
                    if row != played {
                        warnings.push(format!(
                            "{banner}: channel {ch} pattern {pi} stores {row} row(s) but the orders play {played}; the re-export follows the orders"
                        ));
                    }
                }
                None => warnings.push(format!(
                    "{banner}: channel {ch} pattern {pi} is not played by any order and is dropped on export"
                )),
            }
            record_starts[ch].push(starts);
            row_levels[ch].push(levels);
            row_forced[ch].push(forced);
            patterns[ch].push(pat);
        }
    }

    // -- record starts that only change the volume ---------------------------
    // A wavetable record always stores the running note as an index into the
    // frequency table, so "this row only changed the volume" and "this row
    // retriggers the note the channel already plays" are the *same bytes*: the
    // exporter has to open a record for a volume change anyway, and the payload
    // is rebuilt from the running state. The players reset the phase on every
    // record start, so a volume-only row retriggers in hardware; the importer
    // writes the note for that reason. Counting the record starts whose only
    // visible change is the volume keeps the imported notes from being read as
    // authored ones, without pretending the file says more than it does.
    //
    // 0x05 has no volume byte at all, so nothing there can be volume-only. 0x04
    // channel 2 keeps the note in the record itself (`0xFF` = continue) and the
    // player jumps before the trigger path, so a volume-only record there is
    // explicit and does not retrigger: those rows import without a note.
    //
    // A pattern's first record has no predecessor in the file (its entry state is
    // whatever the channel held at the end of the previous order), so only the
    // record starts after it can be compared.
    // The level a record's volume byte decodes to (`None` for an index past the
    // stored table, which `Decode::volume` already warned about).
    let level_of = |rec: &Record| dec.volumes.get(rec.vol as usize).copied();
    // A record with bit 7 set says it outright: volume-only, no retrigger. It
    // imports with the volume and no note/instrument, so there is no ambiguity
    // to report beyond the count itself.
    let flagged = raw
        .patterns
        .iter()
        .flatten()
        .flat_map(|rp| rp.records.iter())
        .filter(|r| r.vol_only)
        .count();
    if flagged > 0 {
        infos.push(format!(
            "{banner}: {flagged} record start(s) are volume-only (bit 7 set): the player re-points the volume and does not retrigger"
        ));
    }
    // Legacy files carry no flag, so "only the volume changed" and "the running
    // note is retriggered" are the same bytes; those players *do* retrigger, so
    // the note is written back and the count is reported.
    let mut volume_only = 0usize;
    if vp.supports_volume {
        for ch in 0..3 {
            if vp.ch2_pcm_flags && ch == 2 {
                continue;
            }
            for rp in &raw.patterns[ch] {
                let mut previous: Option<&Record> = None;
                for rec in &rp.records {
                    if let Some(prev) = previous {
                        let same = level_of(rec);
                        if !rec.vol_only
                            && !prev.vol_only
                            && rec.note == prev.note
                            && rec.ins == prev.ins
                            && same.is_some()
                            && same != level_of(prev)
                        {
                            volume_only += 1;
                        }
                    }
                    previous = Some(rec);
                }
            }
        }
    }
    if volume_only > 0 {
        infos.push(format!(
            "{banner}: {volume_only} record start(s) change only the volume (no bit-7 flag); the wavetable players retrigger the note there"
        ));
    }

    // -- volumes: sticky per channel ----------------------------------------
    // A TH3 record stores the running volume level on every row, so a legacy
    // file repeats the level the channel already holds on almost every row. The
    // model stores only the transitions: walking the orders in play order, a cell
    // gets a volume only when the row's level differs from the level the channel
    // carries into it (initial state 15, the DAC maximum, which is never
    // written), and the state then follows the level. Rows that repeat the level
    // stay empty, so a pattern that holds one volume carries a single cell (its
    // first row) instead of one per record, and a song that never changes volume
    // carries none at all. The exporter rebuilds the repeated bytes from the
    // state, so this does not change the export.
    //
    // A pattern is stored once but may be played by several orders. Only its
    // first occurrence in play order decides which cells it needs; a later
    // occurrence never adds volumes to compensate for a different entry level,
    // exactly like a user writing the pattern once and reusing it. Its rows still
    // advance the carried state, so the orders after it are diffed against the
    // level the player actually holds.
    let mut state = [15u8; 3];
    let mut materialized: [Vec<bool>; 3] = [
        vec![false; patterns[0].len()],
        vec![false; patterns[1].len()],
        vec![false; patterns[2].len()],
    ];
    for order in &raw.orders {
        for ch in 0..3 {
            let pid = order[ch] as usize;
            let first = !materialized[ch][pid];
            let levels = &row_levels[ch][pid];
            let forced = &row_forced[ch][pid];
            let pattern = &mut patterns[ch][pid];
            for (row, level) in levels.iter().enumerate() {
                let Some(level) = *level else { continue };
                if (first && level != state[ch]) || forced[row] {
                    if let Some(cell) = pattern.rows.get_mut(row) {
                        cell.volume = Some(level);
                    }
                }
                state[ch] = level;
            }
            materialized[ch][pid] = true;
        }
    }

    // -- channel 2 (0x04) record boundaries ---------------------------------
    // The compressor opens a new record where the (note, ins, vol) triple changes
    // or where the cell carries an explicit note. On channel 2 byte 0xFF means
    // "inherit" (no cell), so a boundary the note rule cannot explain can only
    // exist because that cell carried an effect, i.e. a break. Rebuilding it keeps
    // the record layout byte-identical.
    if vp.ch2_pcm_flags {
        for (pi, triples) in ch2_bytes.iter().enumerate() {
            let starts = &record_starts[2][pi];
            let mut run = 0usize;
            for r in 1..triples.len() {
                let same = triples[r] == triples[run];
                let explained = !same || triples[r].0 != vp.ch2_pcm_note_inherit;
                if explained {
                    run = r;
                } else if starts.binary_search(&r).is_ok() {
                    if let Some(cell) = patterns[2][pi].rows.get_mut(r) {
                        if cell.primary_effect().is_none() {
                            cell.set_effect(0, Some(Effect { kind: EFFECT_BREAK, param: 0 }));
                        }
                    }
                    run = r;
                }
            }
        }
    }

    // -- tempo --------------------------------------------------------------
    // Event 0 is the song BPM; later events are 0xF0 effects on channel 0. Their
    // row is absolute (orders played back to back), so the mapping uses the stored
    // `playLength` values: that is what the file's own tempo table was built from.
    let mut bpm: u16 = 120;
    if raw.tempo.is_empty() {
        warnings.push(format!(
            "{banner}: the file has no tempo events; the song BPM is {bpm}"
        ));
    } else {
        let (row, spr) = raw.tempo[0];
        if row != 0 {
            warnings.push(format!(
                "{banner}: the first tempo event is at absolute row {row}, not 0; it is used as the song BPM"
            ));
        }
        bpm = match bpm_for_spr(&timing, TempoMode::Legacy, spr) {
            Some(b) => b,
            None => {
                match bpm_for_spr(&timing, TempoMode::Exact, spr) {
                    Some(b) => {
                        warnings.push(format!(
                            "{banner}: {spr} samples/row only matches TempoMode::Exact ({b} BPM); imported as Legacy {b} BPM, so the tempo table differs on export"
                        ));
                        b
                    }
                    None => {
                        let b = nearest_bpm(&timing, TempoMode::Legacy, spr);
                        warnings.push(format!(
                            "{banner}: {spr} samples/row matches no whole BPM; imported the nearest, {b} BPM ({} samples/row)",
                            timing.samples_per_row_mode(b as u32, TempoMode::Legacy)
                        ));
                        b
                    }
                }
            }
        };
    }
    if raw.tempo.len() > 1 {
        let mut starts: Vec<u32> = Vec::with_capacity(raw.orders.len() + 1);
        let mut acc = 0u32;
        for order in &raw.orders {
            starts.push(acc);
            acc = acc.saturating_add(order[3].max(1) as u32);
        }
        starts.push(acc);
        for (i, &(abs, spr)) in raw.tempo.iter().enumerate().skip(1) {
            if abs == 0 {
                warnings.push(format!(
                    "{banner}: tempo event {i} repeats absolute row 0, which holds the song BPM; it is dropped"
                ));
                continue;
            }
            let abs32 = abs as u32;
            let idx = starts.partition_point(|&s| s <= abs32);
            if idx == 0 || idx > raw.orders.len() {
                warnings.push(format!(
                    "{banner}: tempo event {i} at absolute row {abs} lies past the end of the song; it is dropped"
                ));
                continue;
            }
            let oi = idx - 1;
            let row = (abs32 - starts[oi]) as usize;
            if row >= raw.orders[oi][3].max(1) as usize {
                warnings.push(format!(
                    "{banner}: tempo event {i} at absolute row {abs} lies past the break of order {oi}; it is dropped"
                ));
                continue;
            }
            let value = match bpm_for_spr(&timing, TempoMode::Legacy, spr) {
                Some(b) => b,
                None => {
                    let b = nearest_bpm(&timing, TempoMode::Legacy, spr);
                    warnings.push(format!(
                        "{banner}: {spr} samples/row (tempo event {i}) matches no whole BPM; imported the nearest, {b} BPM"
                    ));
                    b
                }
            };
            if value > 255 {
                warnings.push(format!(
                    "{banner}: tempo event {i} needs {value} BPM, beyond the 0xF0 parameter range (1..=255); it is dropped"
                ));
                continue;
            }
            let pid = raw.orders[oi][0] as usize;
            let Some(cell) = patterns[0][pid].rows.get_mut(row) else {
                continue;
            };
            if cell.primary_effect().is_some() {
                warnings.push(format!(
                    "{banner}: tempo event {i} collides with another effect at order {oi} row {row}; it is dropped"
                ));
                continue;
            }
            cell.set_effect(0, Some(Effect { kind: EFFECT_BPM, param: value as u8 }));
        }
    }

    // -- break placement ----------------------------------------------------
    // An order's play length is `1 + (first row carrying a break on any
    // channel)`, so an order shorter than the pattern needs a break at row
    // `playLength - 1`. That is byte-neutral only on a row where a record already
    // starts (a break on an interior row would split the record) and on a channel
    // whose pattern is not shared with a longer order (the break would truncate
    // that one too).
    for oi in 0..raw.orders.len() {
        let order = raw.orders[oi];
        let play = order[3] as usize;
        if play == 0 {
            warnings.push(format!(
                "{banner}: order {oi} stores playLength 0, which the format cannot express; the order plays at least one row"
            ));
            continue;
        }
        if play >= pattern_length {
            continue;
        }
        let target = play - 1;
        if (0..3).any(|ch| break_at(&patterns[ch][order[ch] as usize], target)) {
            continue;
        }
        let mut placed = false;
        for pass in 0..2 {
            for ch in 0..3 {
                let pid = order[ch] as usize;
                if pass == 0
                    && raw
                        .orders
                        .iter()
                        .any(|o| o[ch] as usize == pid && o[3] as usize > play)
                {
                    continue;
                }
                if record_starts[ch][pid].binary_search(&target).is_err() {
                    continue;
                }
                let Some(cell) = patterns[ch][pid].rows.get_mut(target) else {
                    continue;
                };
                if cell.primary_effect().is_some() {
                    continue;
                }
                cell.set_effect(0, Some(Effect { kind: EFFECT_BREAK, param: 0 }));
                placed = true;
                break;
            }
            if placed {
                break;
            }
        }
        if !placed {
            warnings.push(format!(
                "{banner}: order {oi} plays {play} row(s), but no channel has a record boundary at row {target} to carry the break; the re-export plays a different length"
            ));
        }
    }

    // Play length each order will actually get from the reconstructed breaks;
    // also the absolute row layout used to place the 0xF0 tempo events.
    let mut play_lengths: Vec<usize> = Vec::with_capacity(raw.orders.len());
    for (oi, order) in raw.orders.iter().enumerate() {
        let mut derived = pattern_length;
        'rows: for r in 0..pattern_length {
            for ch in 0..3 {
                if break_at(&patterns[ch][order[ch] as usize], r) {
                    derived = r + 1;
                    break 'rows;
                }
            }
        }
        if derived != order[3] as usize {
            warnings.push(format!(
                "{banner}: order {oi} stores playLength {}, but the reconstructed breaks give {derived}",
                order[3]
            ));
        }
        play_lengths.push(derived);
    }

    // -- waveforms, instruments, samples ------------------------------------
    let mut wavetables: Vec<Wavetable> = Vec::with_capacity(raw.wave_blocks.len());
    let mut clamped = 0usize;
    for (i, block) in raw.wave_blocks.iter().enumerate() {
        let mut points = Vec::with_capacity(WAVE_LEN);
        for &b in block.iter() {
            if b > WAVE_MAX {
                clamped += 1;
            }
            points.push(b.min(WAVE_MAX) as u16);
        }
        let wave = Wavetable::new(
            format!("wave {i}"),
            WAVE_LEN,
            Wavetable::STANDARD_HEIGHT,
            points,
        )
        .map_err(|e| format!("{banner}: {e}"))?;
        wavetables.push(wave);
    }
    if clamped > 0 {
        warnings.push(format!(
            "{banner}: {clamped} waveform value(s) above the 6-bit DAC maximum {WAVE_MAX} were clamped"
        ));
    }
    let mut instruments: Vec<Instrument> = (0..wavetables.len())
        .map(|i| Instrument {
            name: format!("ins {i}"),
            source: InstrumentSource::Wavetable(i),
            volume: 15,
        })
        .collect();

    let mut samples: Vec<Sample> = Vec::with_capacity(raw.samples.len());
    for (i, s) in raw.samples.iter().enumerate() {
        let loop_start = match s.loop_start {
            Some(l) if s.data.len() >= 2 && (l as usize) < s.data.len() => Some(l),
            Some(l) => {
                warnings.push(format!(
                    "{banner}: sample {i} has loop start {l} outside its {} byte(s); imported as one-shot",
                    s.data.len()
                ));
                None
            }
            None => None,
        };
        if s.data.len() > MAX_SAMPLE_LEN {
            warnings.push(format!(
                "{banner}: sample {i} is {} byte(s), more than the {MAX_SAMPLE_LEN}-byte export limit; the tail is truncated on export",
                s.data.len()
            ));
        }
        samples.push(Sample {
            name: format!("sample {i}"),
            data: s.data.clone(),
            source: None,
            loop_start,
        });
        instruments.push(Instrument {
            name: format!("sample {i}"),
            source: InstrumentSource::Sample(i),
            volume: 15,
        });
    }
    if !samples.is_empty() {
        warnings.push(format!(
            "{banner}: the header stores no sample rate, so the {} PCM sample(s) are imported as DAC data (`source: None`); there is no source-resolution copy to re-quantize",
            samples.len()
        ));
    }

    // 0x05 has no per-cell instrument (supports_instrument is false): a channel
    // plays the instrument of its first wavetable cell, falling back to the
    // fixed 0/21 square when it has none. Point each channel at its own waveform
    // unless it already holds the fallback, and do it on the first cell scanned
    // for that channel (order 0, row 0) so the exporter resolves the same block.
    if !vp.supports_instrument {
        let fallback: Vec<u8> = (0..WAVE_LEN)
            .map(|j| if j < WAVE_LEN / 2 { WAVE_MAX } else { 0 })
            .collect();
        for ch in 0..3 {
            if raw
                .wave_blocks
                .get(ch)
                .map(|b| b.as_slice() == fallback.as_slice())
                .unwrap_or(true)
            {
                continue;
            }
            let pid = raw.orders[0][ch] as usize;
            if let Some(cell) = patterns[ch].get_mut(pid).and_then(|p| p.rows.get_mut(0)) {
                cell.instrument = Some(ch as u8);
            }
        }
    }

    check_references(&raw, &dec, warnings);

    // -- assembly -----------------------------------------------------------
    let mut song = Song::new(target);
    song.name = match name {
        Some(n) => n.to_string(),
        None => format!("imported 0x{variant:02X}"),
    };
    song.author.clear();
    song.bpm = bpm;
    song.rows_per_beat = 4;
    song.tempo_mode = TempoMode::Legacy;
    song.pattern_length = pattern_length;
    song.effect_columns = 1;
    song.instruments = instruments;
    song.wavetables = wavetables;
    song.samples = samples;
    song.patterns = patterns.into_iter().collect();
    song.orders = raw
        .orders
        .iter()
        .map(|o| [o[0], o[1], o[2]])
        .collect();
    if raw.trailing > 0 {
        warnings.push(format!(
            "{banner}: {} byte(s) after the last known section were ignored",
            raw.trailing
        ));
    }
    warnings.push(format!(
        "{banner}: the song name, author, rows per beat (4) and per-instrument default volume (15) are not stored in the file and were defaulted"
    ));

    let summary = Summary {
        variant,
        order_count: raw.orders.len(),
        pattern_count: raw.pat_counts,
        used_notes: raw.note_counters.len(),
        used_volumes: raw.volume_blocks.len(),
        wavetable_blocks: raw.wave_blocks.len(),
        used_samples: raw.samples.len(),
        tempo_events: raw.tempo.len(),
        samples_per_row: raw.tempo.first().map(|&(_, spr)| spr),
        pattern_length,
        play_lengths,
        file_size,
    };
    Ok((song, summary))
}

/// Is there a break effect in column 0 of `pat` at `row`?
fn break_at(pat: &Pattern, row: usize) -> bool {
    pat.rows
        .get(row)
        .and_then(|c| c.primary_effect())
        .map(|e| e.kind)
        == Some(EFFECT_BREAK)
}

/// Note whose frozen frequency counter is closest to `counter`; the flag is
/// `false` when the match is not exact (a hand-edited or foreign file).
fn nearest_note(counter: u16, table: &[u16; 97]) -> (u8, bool) {
    let mut best = (NOTE_PAUSE, u32::MAX);
    for (note, &c) in table.iter().enumerate() {
        let diff = (c as i32 - counter as i32).unsigned_abs();
        if diff == 0 {
            return (note as u8, true);
        }
        if diff < best.1 {
            best = (note as u8, diff);
        }
    }
    (best.0, false)
}

/// Volume level whose 22-byte block is closest to `block` (sum of absolute
/// differences); the flag is `false` when the match is not exact.
fn nearest_volume(block: &[u8; WAVE_VALUES]) -> (u8, bool) {
    let mut best = (15u8, u32::MAX);
    for (level, row) in VOLUME_TABLE.iter().enumerate() {
        let diff: u32 = row
            .iter()
            .zip(block.iter())
            .map(|(a, b)| (*a as i32 - *b as i32).unsigned_abs())
            .sum();
        if diff == 0 {
            return (level as u8, true);
        }
        if diff < best.1 {
            best = (level as u8, diff);
        }
    }
    (best.0, false)
}

/// Total absolute difference between `block` and canonical `level`.
fn volume_distance(block: &[u8; WAVE_VALUES], level: usize) -> u32 {
    VOLUME_TABLE[level]
        .iter()
        .zip(block.iter())
        .map(|(a, b)| (*a as i32 - *b as i32).unsigned_abs())
        .sum()
}

/// Canonical level closest to `block` that is not in `taken` (ties go to the
/// lower level, so the result is deterministic).
fn nearest_free_level(block: &[u8; WAVE_VALUES], taken: &BTreeSet<u8>) -> Option<u8> {
    let mut best: Option<(u8, u32)> = None;
    for level in 0..VOLUME_TABLE.len() {
        if taken.contains(&(level as u8)) {
            continue;
        }
        let diff = volume_distance(block, level);
        // Strict `<` keeps the first (lowest) level on a tie.
        if best.map_or(true, |(_, best_diff)| diff < best_diff) {
            best = Some((level as u8, diff));
        }
    }
    best.map(|(level, _)| level)
}

/// Map every stored 22-byte block to a canonical volume level.
///
/// The file keys its pattern volume bytes by *index into the used-volumes list*,
/// so two requirements must hold together:
///
/// - **nearest**: a block that is not exactly one of the 16 canonical rows (a
///   legacy curve) is mapped to the closest row;
/// - **distinct**: two different blocks must never collapse onto the same level,
///   otherwise the cells that referenced them would merge in the song.
///
/// Exact matches are assigned first, so a block that is already canonical keeps
/// its own level. Every remaining block then takes the nearest still-free level,
/// which resolves a collision with the closest level no other block is using.
/// With at most 16 blocks and 16 levels this always succeeds; a corrupt file that
/// stores more than 16 blocks cannot be kept distinct and the extra blocks share
/// the nearest level, with a warning.
fn assign_volume_levels(
    blocks: &[[u8; WAVE_VALUES]],
    warnings: &mut Vec<String>,
    banner: &str,
) -> Vec<u8> {
    let mut assigned: Vec<Option<u8>> = vec![None; blocks.len()];
    let mut taken: BTreeSet<u8> = BTreeSet::new();

    // Pass 1: honour exact matches (the lowest block index wins a shared level).
    for (i, block) in blocks.iter().enumerate() {
        let (level, exact) = nearest_volume(block);
        if exact && !taken.contains(&level) {
            assigned[i] = Some(level);
            taken.insert(level);
        }
    }

    // Pass 2: everything else takes the nearest free level.
    for (i, block) in blocks.iter().enumerate() {
        if assigned[i].is_some() {
            continue;
        }
        let (nearest, exact) = nearest_volume(block);
        let level = match nearest_free_level(block, &taken) {
            Some(level) => level,
            None => {
                warnings.push(format!(
                    "{banner}: volume block {i} cannot get a distinct level (all 16 are in use); it shares level {nearest}"
                ));
                nearest
            }
        };
        if !exact {
            warnings.push(format!(
                "{banner}: volume block {i} matches no reference level exactly; mapped to the nearest level {level} and the volume table is normalized to the canonical rows on export"
            ));
        }
        if level != nearest {
            warnings.push(format!(
                "{banner}: volume block {i} would otherwise share level {nearest} with an earlier block; imported as level {level} to keep the cells distinct"
            ));
        }
        assigned[i] = Some(level);
        taken.insert(level);
    }

    assigned
        .into_iter()
        .map(|level| level.unwrap_or(15))
        .collect()
}

/// Smallest BPM whose `samples_per_row` is `<= target`.
///
/// `samples_per_row` is non-increasing in BPM (row time falls as BPM rises, both
/// modes round monotonically and clamp monotonically), so the map can be
/// inverted by bisection instead of scanning all 65535 tempos.
fn search_bpm(timing: &Timing, mode: TempoMode, target: u32) -> u16 {
    let (mut lo, mut hi) = (1u32, MAX_BPM as u32);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if timing.samples_per_row_mode(mid, mode) <= target {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    lo as u16
}

/// BPM whose `samples_per_row` is exactly `spr` (the smallest one, so a clamped
/// plateau always imports to the same BPM).
fn bpm_for_spr(timing: &Timing, mode: TempoMode, spr: u16) -> Option<u16> {
    let target = spr as u32;
    let bpm = search_bpm(timing, mode, target);
    (timing.samples_per_row_mode(bpm as u32, mode) == target).then_some(bpm)
}

/// Closest whole BPM when the exact inversion fails.
fn nearest_bpm(timing: &Timing, mode: TempoMode, spr: u16) -> u16 {
    let bpm = search_bpm(timing, mode, spr as u32);
    if bpm > 1 {
        let here = (timing.samples_per_row_mode(bpm as u32, mode) as i64 - spr as i64).abs();
        let before =
            (timing.samples_per_row_mode(bpm as u32 - 1, mode) as i64 - spr as i64).abs();
        if before < here {
            return bpm - 1;
        }
    }
    bpm
}

/// Re-export the imported song and compare it byte for byte with the input.
///
/// Differences that lie entirely inside the volume table are an intentional
/// normalization (a legacy curve mapped to the canonical rows) and are reported
/// as [`RoundTrip::Normalized`]. Everything else is a [`RoundTrip::Diff`] at the
/// first byte that differs *outside* the volume table, with the section label.
fn self_check(song: &Song, bin: &[u8], layout: &Layout) -> RoundTrip {
    let reexport = match crate::th3::export(song) {
        Ok(bytes) => bytes,
        Err(e) => return RoundTrip::Unreproducible(e),
    };
    let volume = layout.region("volume table");
    let len = reexport.len().max(bin.len());
    let mut volume_bytes = 0usize;
    let mut volume_blocks: BTreeSet<usize> = BTreeSet::new();
    let mut first_outside: Option<usize> = None;
    for offset in 0..len {
        let file = bin.get(offset).copied();
        let out = reexport.get(offset).copied();
        if file == out {
            continue;
        }
        let inside_volume = match (volume, file, out) {
            (Some((start, end)), Some(_), Some(_)) => offset >= start && offset < end,
            _ => false,
        };
        if inside_volume {
            volume_bytes += 1;
            if let Some((start, _)) = volume {
                volume_blocks.insert((offset - start) / WAVE_VALUES);
            }
        } else if first_outside.is_none() {
            first_outside = Some(offset);
        }
    }
    if let Some(offset) = first_outside {
        let mut field = layout.label(offset);
        if reexport.len() != bin.len() {
            field.push_str(&format!(
                " (re-export {} B, file {} B)",
                reexport.len(),
                bin.len()
            ));
        }
        return RoundTrip::Diff {
            offset,
            field,
            in_file: bin.get(offset).copied().unwrap_or(0),
            reexport: reexport.get(offset).copied().unwrap_or(0),
        };
    }
    if volume_bytes == 0 {
        return RoundTrip::Identical;
    }
    RoundTrip::Normalized {
        bytes: volume_bytes,
        blocks: volume_blocks.len(),
    }
}

/// Comma-separated preview of a short list (at most 8 entries).
fn csv(vals: &[u8]) -> String {
    let shown: Vec<String> = vals.iter().take(8).map(|v| v.to_string()).collect();
    shown.join(", ")
}

/// Warn about table entries that no pattern record references.
///
/// The exporter rebuilds every table from the cells it scans (and forces note 96
/// and volume 15, which is why a table without them shows up here), so a stored
/// entry that no played row reaches - or a forced entry the file does not store -
/// changes the header counts on re-export. This is an over-approximation of the
/// scan (it reads every record, including rows past a break), so it never reports
/// a false loss.
fn check_references(raw: &Raw, dec: &Decode, warnings: &mut Vec<String>) {
    let variant = raw.variant;
    let vp = profile(variant);
    let banner = format!("TH3 0x{variant:02X}");
    let mut notes: BTreeSet<u8> = BTreeSet::new();
    let mut volumes: BTreeSet<u8> = BTreeSet::new();
    let mut waves: BTreeSet<u8> = BTreeSet::new();
    let mut samples: BTreeSet<u8> = BTreeSet::new();

    for (ch, pats) in raw.patterns.iter().enumerate() {
        for rp in pats {
            for rec in &rp.records {
                let note_idx = if vp.ch2_pcm_flags && ch == 2 {
                    match rec.note {
                        b if b == vp.ch2_pcm_note_inherit => continue,
                        b if b == vp.ch2_pcm_note_off => {
                            notes.insert(NOTE_PAUSE);
                            continue;
                        }
                        idx => idx,
                    }
                } else {
                    rec.note
                };
                if let Some(&n) = dec.notes.get(note_idx as usize) {
                    notes.insert(n);
                }
                if !vp.supports_instrument {
                    continue;
                }
                if let Some(&v) = dec.volumes.get(rec.vol as usize) {
                    volumes.insert(v);
                }
                if vp.ch2_pcm_flags && ch == 2 && rec.ins & 0x80 == 0 {
                    samples.insert(rec.ins);
                } else {
                    let pos = if vp.ch2_pcm_flags && ch == 2 {
                        rec.ins & 0x7F
                    } else {
                        rec.ins
                    };
                    waves.insert(pos);
                }
            }
        }
    }

    // Entries the exporter always emits.
    notes.insert(NOTE_PAUSE);
    if vp.supports_volume {
        // Every variant with a volume table stores level 15, referenced or not
        // (see `th3::scan`), so a table without it re-exports with one more block.
        volumes.insert(15);
    }

    let stored_notes: BTreeSet<u8> = dec.notes.iter().copied().collect();
    if stored_notes.len() != dec.notes.len() {
        warnings.push(format!(
            "{banner}: several stored frequency entries decode to the same note, so the re-export lists fewer notes"
        ));
    }
    let unused: Vec<u8> = stored_notes.difference(&notes).copied().collect();
    if !unused.is_empty() {
        warnings.push(format!(
            "{banner}: note value(s) {} are stored but never played; the re-export drops them",
            csv(&unused)
        ));
    }
    let added: Vec<u8> = notes.difference(&stored_notes).copied().collect();
    if !added.is_empty() && vp.supports_volume {
        warnings.push(format!(
            "{banner}: the note list does not store {} although the exporter always emits it",
            csv(&added)
        ));
    }

    if vp.supports_volume {
        let stored_vols: BTreeSet<u8> = dec.volumes.iter().copied().collect();
        let unused: Vec<u8> = stored_vols.difference(&volumes).copied().collect();
        if !unused.is_empty() {
            warnings.push(format!(
                "{banner}: volume level(s) {} are stored but never played; the re-export drops them",
                csv(&unused)
            ));
        }
        let added: Vec<u8> = volumes.difference(&stored_vols).copied().collect();
        if !added.is_empty() {
            warnings.push(format!(
                "{banner}: the volume table does not store level(s) {}, which the exporter adds",
                csv(&added)
            ));
        }

        let missing: Vec<u8> = (0..dec.wave_count as u8)
            .filter(|p| !waves.contains(p))
            .collect();
        if !missing.is_empty() {
            warnings.push(format!(
                "{banner}: wavetable block(s) {} are stored but never played; the re-export drops them",
                csv(&missing)
            ));
        }
        if let Some(&extra) = waves.iter().find(|&&p| p as usize >= dec.wave_count) {
            warnings.push(format!(
                "{banner}: pattern data references wavetable {extra}, but only {} block(s) are stored",
                dec.wave_count
            ));
        }

        let missing: Vec<u8> = (0..dec.sample_count as u8)
            .filter(|p| !samples.contains(p))
            .collect();
        if !missing.is_empty() {
            warnings.push(format!(
                "{banner}: PCM sample(s) {} are stored but never played on channel 2; the re-export drops them",
                csv(&missing)
            ));
        }
    }
}


// ---------------------------------------------------------------------------
// Variant 0x06 - read-only importer (experimental fx player)
// ---------------------------------------------------------------------------

/// Import a TH3 0x06 file. The file's frequency table, PCM increments, volume
/// rows, raw pattern records and tempo events are preserved verbatim in
/// [`Song::th3_v06`]; the editor-facing [`Song`] is a best-effort expansion of
/// the same data. Imported 0x06 songs are never re-exported (their tables are
/// kept verbatim and only authored songs go through the serializer), so the
/// round-trip verdict is [`RoundTrip::Unreproducible`].
fn import_v06(
    bin: &[u8],
    name: Option<&str>,
    source: Option<&Path>,
) -> Result<Imported, String> {
    const HEADER: usize = 15;
    const BANNER: &str = "TH3 0x06";
    if bin.len() < HEADER {
        return Err(format!(
            "{BANNER}: header is truncated (need {HEADER} byte(s), file is {} byte(s))",
            bin.len()
        ));
    }
    let order_count = u16::from_be_bytes([bin[4], bin[5]]) as usize;
    let pat_counts = [bin[6] as usize, bin[7] as usize, bin[8] as usize];
    let note_count = bin[9] as usize;
    let volume_count = bin[10] as usize;
    let ins_count = bin[11] as usize;
    let sample_count = bin[12] as usize;
    let tempo_count = u16::from_be_bytes([bin[13], bin[14]]) as usize;
    if note_count != crate::fx::FREQ_ENTRIES {
        return Err(format!(
            "{BANNER}: the format fixes N at {} frequency entries, found {note_count}",
            crate::fx::FREQ_ENTRIES
        ));
    }
    if ins_count + sample_count > u8::MAX as usize {
        return Err(format!(
            "{BANNER}: {} instruments cannot be addressed with a single byte",
            ins_count + sample_count
        ));
    }
    let mut warnings: Vec<String> = Vec::new();
    if ins_count > 16 {
        warnings.push(format!(
            "{BANNER}: {ins_count} wavetable block(s); the player's address table holds 16"
        ));
    }
    if sample_count > 128 {
        warnings.push(format!(
            "{BANNER}: {sample_count} PCM sample(s); bit 7 of the sample byte leaves room for 128"
        ));
    }
    if volume_count > 16 {
        warnings.push(format!(
            "{BANNER}: {volume_count} volume row(s); the volume-only path masks to 4 bits (16 rows)"
        ));
    }

    let mut cur = Cursor::new(bin, HEADER, 0x06);
    let mut tempo: Vec<(u16, u16)> = Vec::with_capacity(tempo_count);
    for _ in 0..tempo_count {
        let row = cur.u16be("tempo table")?;
        let spr = cur.u16be("tempo table")?;
        tempo.push((row, spr));
    }
    let mut orders4: Vec<[u8; 4]> = Vec::with_capacity(order_count);
    for _ in 0..order_count {
        let p0 = cur.u8("order table")?;
        let p1 = cur.u8("order table")?;
        let p2 = cur.u8("order table")?;
        let play = cur.u8("order table")?;
        orders4.push([p0, p1, p2, play]);
    }
    if orders4.is_empty() {
        return Err(format!(
            "{BANNER}: the file has no orders, so there is nothing to import"
        ));
    }
    for (oi, o) in orders4.iter().enumerate() {
        for ch in 0..3 {
            let pid = o[ch] as usize;
            if pid >= pat_counts[ch] {
                return Err(format!(
                    "{BANNER}: order {oi} channel {ch} references pattern {pid}, but the channel stores only {} pattern(s)",
                    pat_counts[ch]
                ));
            }
        }
    }
    let mut dir: [Vec<(usize, usize)>; 3] = Default::default();
    for ch in 0..3 {
        for _ in 0..pat_counts[ch] {
            let off = cur.u16be("pattern directory")? as usize;
            let phys = cur.u8("pattern directory")? as usize;
            dir[ch].push((off, phys));
        }
    }
    let mut raw_patterns: [Vec<Vec<crate::fx::Record>>; 3] =
        [Vec::new(), Vec::new(), Vec::new()];
    let mut data_end = cur.pos;
    for ch in 0..3 {
        for (pi, &(off, phys)) in dir[ch].iter().enumerate() {
            let want = phys * 6;
            let end = off.checked_add(want).ok_or_else(|| {
                format!("{BANNER}: channel {ch} pattern {pi} offset {off} overflows")
            })?;
            if end > bin.len() {
                return Err(format!(
                    "{BANNER}: channel {ch} pattern {pi} is truncated (needs {want} byte(s) at offset {off}, file is {} byte(s))",
                    bin.len()
                ));
            }
            let mut recs = Vec::with_capacity(phys);
            for k in 0..phys {
                recs.push(crate::fx::Record::parse(&bin[off + k * 6..off + k * 6 + 6]));
            }
            raw_patterns[ch].push(recs);
            data_end = data_end.max(end);
        }
    }


    let mut cur = Cursor::new(bin, data_end, 0x06);
    let mut wavetables = Vec::with_capacity(ins_count);
    let mut clamped = 0usize;
    for i in 0..ins_count {
        let bytes = cur.bytes(WAVE_LEN, "wavetable blocks")?;
        let mut points = Vec::with_capacity(WAVE_LEN);
        for &b in bytes {
            if b > WAVE_MAX {
                clamped += 1;
            }
            points.push(b.min(WAVE_MAX) as u16);
        }
        wavetables.push(
            Wavetable::new(format!("wave {i}"), WAVE_LEN, Wavetable::STANDARD_HEIGHT, points)
                .map_err(|e| format!("{BANNER}: {e}"))?,
        );
    }
    if clamped > 0 {
        warnings.push(format!(
            "{BANNER}: {clamped} waveform value(s) above the 6-bit DAC maximum {WAVE_MAX} were clamped"
        ));
    }
    let mut freq = [0u16; crate::fx::FREQ_ENTRIES];
    for slot in freq.iter_mut() {
        *slot = cur.u16be("frequency table")?;
    }
    let mut pcm_increments = [0u32; crate::fx::FREQ_ENTRIES];
    for slot in pcm_increments.iter_mut() {
        let lo = cur.u16be("PCM increment table")? as u32;
        let hi = cur.u16be("PCM increment table")? as u32;
        *slot = (hi << 16) | lo;
    }
    let mut volume_rows: Vec<[u8; crate::fx::VOLUME_ROW]> = Vec::with_capacity(volume_count);
    for _ in 0..volume_count {
        let bytes = cur.bytes(crate::fx::VOLUME_ROW, "volume table")?;
        let mut row = [0u8; crate::fx::VOLUME_ROW];
        row.copy_from_slice(bytes);
        volume_rows.push(row);
    }


    let mut samples: Vec<Sample> = Vec::with_capacity(sample_count);
    if sample_count > 0 {
        let mut entries = Vec::with_capacity(sample_count);
        for _ in 0..sample_count {
            let off = cur.u16be("sample directory")? as usize;
            let len = cur.u16be("sample directory")? as usize;
            let loop_start = cur.u16be("sample directory")?;
            entries.push((off, len, loop_start));
        }
        let data = cur.rest();
        let mut used_end = 0usize;
        for (si, &(off, len, ls)) in entries.iter().enumerate() {
            let end = off.checked_add(len).unwrap_or(usize::MAX);
            if end > data.len() {
                return Err(format!(
                    "{BANNER}: sample {si} is truncated (offset {off} + {len} byte(s) > {} byte(s) of sample data)",
                    data.len()
                ));
            }
            used_end = used_end.max(end);
            let loop_start = if ls == 0xFFFF {
                None
            } else if len >= 2 && (ls as usize) < len {
                Some(ls)
            } else {
                warnings.push(format!(
                    "{BANNER}: sample {si} has loop start {ls} outside its {len} byte(s); imported as one-shot"
                ));
                None
            };
            if len > MAX_SAMPLE_LEN {
                warnings.push(format!(
                    "{BANNER}: sample {si} is {len} byte(s), more than the {MAX_SAMPLE_LEN}-byte export limit; the tail is truncated on export"
                ));
            }
            samples.push(Sample {
                name: format!("sample {si}"),
                data: data[off..end].to_vec(),
                source: None,
                loop_start,
            });
        }
        if data.len() > used_end {
            warnings.push(format!(
                "{BANNER}: {} byte(s) after the last sample were ignored",
                data.len() - used_end
            ));
        }
    } else if cur.pos < bin.len() {
        warnings.push(format!(
            "{BANNER}: {} byte(s) after the last known section were ignored",
            bin.len() - cur.pos
        ));
    }

    let play_lengths: Vec<u8> = orders4.iter().map(|o| o[3]).collect();
    let mut pattern_length = play_lengths.iter().copied().max().unwrap_or(1) as usize;
    for ch in 0..3 {
        for recs in &raw_patterns[ch] {
            let logical: usize = recs.iter().map(|r| r.repeat as usize + 1).sum();
            pattern_length = pattern_length.max(logical);
        }
    }
    if pattern_length > MAX_IMPORT_ROWS {
        warnings.push(format!(
            "{BANNER}: the pattern data covers {pattern_length} row(s); only the first {MAX_IMPORT_ROWS} rows are imported"
        ));
        pattern_length = MAX_IMPORT_ROWS;
    }
    let pattern_length = pattern_length.max(1);

    let mut patterns: [Vec<Pattern>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for ch in 0..3 {
        for recs in &raw_patterns[ch] {
            let mut pat = Pattern::new(pattern_length);
            let mut row = 0usize;
            for rec in recs {
                if row >= pattern_length {
                    break;
                }
                let keep = rec.note == crate::fx::NOTE_KEEP
                    || (ch == 2 && rec.note == crate::fx::LEGACY_KEEP);
                let off = ch == 2 && rec.note == crate::fx::CH2_NOTE_OFF;
                let vol_only = ch < 2 && rec.is_volume_only();
                if let Some(cell) = pat.rows.get_mut(row) {
                    if !vol_only {
                        cell.note = if keep {
                            None
                        } else if off || rec.note >= NOTE_PAUSE {
                            Some(NOTE_PAUSE)
                        } else {
                            Some(rec.note)
                        };
                        if !keep && !off {
                            if ch == 2 && rec.ins & 0x80 == 0 {
                                let si = (rec.ins & 0x7F) as usize;
                                if si < samples.len() {
                                    cell.instrument = Some((ins_count + si) as u8);
                                }
                            } else {
                                let wi = if ch == 2 { rec.ins & 0x7F } else { rec.ins } as usize;
                                if wi < wavetables.len() {
                                    cell.instrument = Some(wi as u8);
                                }
                            }
                        }
                    }
                    let vol_byte = if ch == 2 { rec.vol } else { rec.volume_index() };
                    cell.volume = Some(vol_byte.min(15));
                    let (ft, fp) = rec.normalized_fx();
                    if !(ft == crate::fx::FX_NONE && fp == 0) {
                        cell.set_effect(0, Some(Effect { kind: ft, param: fp }));
                    }
                }
                row = row.saturating_add(rec.repeat as usize + 1);
            }
            patterns[ch].push(pat);
        }
    }
    let mut instruments: Vec<Instrument> = (0..wavetables.len())
        .map(|i| Instrument {
            name: format!("ins {i}"),
            source: InstrumentSource::Wavetable(i),
            volume: 15,
        })
        .collect();
    for (si, _) in samples.iter().enumerate() {
        instruments.push(Instrument {
            name: format!("sample {si}"),
            source: InstrumentSource::Sample(si),
            volume: 15,
        });
    }


    if !samples.is_empty() {
        warnings.push(format!(
            "{BANNER}: the header stores no sample rate, so the {} PCM sample(s) are imported as DAC data (`source: None`)",
            samples.len()
        ));
    }
    warnings.push(format!(
        "{BANNER}: the song name, author, rows per beat (4) and per-instrument default volume (15) are not stored in the file and were defaulted"
    ));
    warnings.push(format!(
        "{BANNER}: the exact tempo is kept in the imported tempo table; the editor BPM (120) is only a label"
    ));

    let mut song = Song::new(Target::Th3V06);
    song.name = match name {
        Some(n) => n.to_string(),
        None => "imported 0x06".into(),
    };
    song.author.clear();
    song.bpm = 120;
    song.rows_per_beat = 4;
    song.tempo_mode = TempoMode::Legacy;
    song.pattern_length = pattern_length;
    song.effect_columns = 1;
    song.instruments = instruments;
    song.wavetables = wavetables;
    song.samples = samples;
    song.patterns = patterns.into_iter().collect();
    song.orders = orders4.iter().map(|o| [o[0], o[1], o[2]]).collect();
    song.th3_v06 = Some(Th3V06Assets {
        freq,
        pcm_increments,
        volume_rows,
        patterns: raw_patterns,
        play_lengths: play_lengths.clone(),
        tempo: tempo.clone(),
    });
    song.v06_raw = Some(Arc::from(bin));

    let summary = Summary {
        variant: 0x06,
        order_count: orders4.len(),
        pattern_count: pat_counts,
        used_notes: note_count,
        used_volumes: volume_count,
        wavetable_blocks: ins_count,
        used_samples: sample_count,
        tempo_events: tempo.len(),
        samples_per_row: tempo.first().map(|&(_, spr)| spr),
        pattern_length,
        play_lengths: play_lengths.iter().map(|&p| p as usize).collect(),
        file_size: bin.len(),
    };
    Ok(Imported {
        song,
        report: ImportReport {
            file_name: file_label(source, name),
            file_sha256: sha256::hex(bin),
            summary,
            warnings,
            infos: Vec::new(),
            round_trip: RoundTrip::Unreproducible(
                "imported 0x06 tables are kept verbatim and cannot be re-exported".into(),
            ),
        },
    })
}

