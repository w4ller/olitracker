//! `.olt` project save/load — a versioned, diff-friendly text format (decision 16).
//!
//! The format is implemented **std-only** in `core` (no `serde`, no new
//! dependency), so `core` stays dependency-free. It stores the *whole* project
//! (unused instruments, wavetables and samples included); the TH3 `EXPORT` is
//! unchanged and still contains only what the song uses.
//!
//! # Grammar
//!
//! - The first non-blank, non-comment line is `olitracker <version>`. A version
//!   newer than [`VERSION`] is rejected with a clear error.
//! - Blank lines are ignored. A line whose first non-space character is `#` is a
//!   comment and is ignored.
//! - Sections start with a `[...]` header; within a section every item is one
//!   `key value` line. Sections are written in a fixed order (song, wavetables,
//!   samples, instruments, orders, patterns) but the reader accepts any order and
//!   ignores unknown sections and unknown keys.
//! - Lists (wavetable `points`, sample `data`/`source`, ...) are wrapped to a
//!   fixed number of values per line; the reader accepts any wrapping.
//!
//! # Notes and the empty cell
//!
//! Notes are stored as musical names, never frequency counters: note number `n`
//! in `0..=95` shows as `<pitch-class><octave>` with `octave = n / 12`, so the
//! player's reference note **`36` is `C-3`** ([`crate::freq::REF_NOTE`]); note
//! `96` ([`crate::song::NOTE_PAUSE`]) is `OFF`. The model therefore covers
//! `C-0`..`B-7` plus `OFF`. A **completely empty cell** is written as the single
//! token `...`; otherwise each field has its own token and an empty sub-field uses
//! `---` (note), `..` (instrument / volume) or `....` (effect).
//!
//! # Numeric fields
//!
//! Numeric fields are upper-case hex unless noted otherwise: cell instrument and
//! volume, `[instrument]` `volume` (4-bit, `$0..$F`) and `source` index, effect
//! kind and param, `[orders]` pattern indices, and `[pattern <ch> <idx>]`
//! indices. Written in decimal are wavetable `width`/`height`/`points`, sample
//! `data`/`source` lists (and their `rate_hz`), `loop_start`, and the `[song]`
//! scalars (`bpm`, `rows_per_beat`, `pattern_length`, `effect_columns`,
//! `channels`).

use std::fmt;
use std::path::Path;

use crate::song::{
    Effect, Instrument, InstrumentSource, Pattern, Row, Sample, Song, SourcePcm, Target,
    TempoMode, Th3V06Assets, Wavetable, NOTE_PAUSE,
};

/// Current file-format version written by [`save_to_string`].
pub const VERSION: u32 = 1;
/// Header magic token.
const MAGIC: &str = "olitracker";

/// Wavetable points wrapped per line.
const POINTS_PER_LINE: usize = 16;
/// Sample `data` bytes wrapped per line.
const DATA_PER_LINE: usize = 16;
/// Sample `source` i16 values wrapped per line (longer tokens).
const SOURCE_PER_LINE: usize = 8;

/// Marker for a completely empty cell (single token on the row).
const CELL_EMPTY: &str = "...";
/// Empty note field marker inside a partial cell.
const NOTE_EMPTY: &str = "---";
/// Empty instrument / volume field marker.
const BYTE_EMPTY: &str = "..";
/// Empty effect-column marker.
const FX_EMPTY: &str = "....";
/// Note name for [`NOTE_PAUSE`].
const NOTE_OFF: &str = "OFF";

/// Pitch classes indexed by `n % 12`; the second char is `-` (natural) or `#`.
const NOTE_CLASSES: [&str; 12] = [
    "C-", "C#", "D-", "D#", "E-", "F-", "F#", "G-", "G#", "A-", "A#", "B-",
];

/// A save/load error carrying a 1-based source line number (0 = whole file / IO)
/// and a readable message. Never panics on user input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveError {
    /// 1-based line in the source text; `0` when the error is whole-file / IO.
    pub line: usize,
    pub message: String,
}

impl SaveError {
    fn new(line: usize, message: impl Into<String>) -> Self {
        SaveError {
            line,
            message: message.into(),
        }
    }
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line == 0 {
            write!(f, "{}", self.message)
        } else {
            write!(f, "line {}: {}", self.line, self.message)
        }
    }
}

impl std::error::Error for SaveError {}

/// Format note number `n` as a musical name (`C-3`, `C#4`, `OFF`).
fn note_name(n: u8) -> String {
    if n >= NOTE_PAUSE {
        return NOTE_OFF.to_string();
    }
    format!("{}{}", NOTE_CLASSES[(n % 12) as usize], n / 12)
}

/// Parse a musical note name (`C-3`, `C#4`, `C4`, `OFF`) to a note number.
/// Returns `None` on an unknown name or an out-of-range note.
fn parse_note(s: &str) -> Option<u8> {
    let s = s.trim();
    if s.eq_ignore_ascii_case(NOTE_OFF) {
        return Some(NOTE_PAUSE);
    }
    let bytes = s.as_bytes();
    if bytes.len() < 2 {
        return None;
    }
    let base: u32 = match bytes[0].to_ascii_uppercase() {
        b'C' => 0,
        b'D' => 2,
        b'E' => 4,
        b'F' => 5,
        b'G' => 7,
        b'A' => 9,
        b'B' => 11,
        _ => return None,
    };
    let mut idx = 1;
    let mut semitone = base;
    if bytes[idx] == b'#' {
        semitone += 1;
        idx += 1;
    } else if bytes[idx] == b'-' {
        idx += 1;
    }
    let octave: u32 = s.get(idx..)?.parse().ok()?;
    let note = octave * 12 + semitone;
    if note > 95 {
        return None;
    }
    Some(note as u8)
}

/// Serialize a whole [`Song`] to the `.olt` text format.
pub fn save_to_string(song: &Song) -> String {
    let mut out = String::new();
    out.push_str(&format!("{MAGIC} {VERSION}\n"));
    out.push_str("# olitracker project file. '#' starts a comment; blank lines are ignored.\n");
    out.push_str("# Numeric fields are uppercase hex unless noted. Hex: cell instrument/volume,\n");
    out.push_str("# instrument volume (4-bit $0..$F) and source index, effect kind/param, orders,\n");
    out.push_str("# pattern indices. Decimal: bpm, rows_per_beat, pattern_length, effect_columns,\n");
    out.push_str("# channels, wavetable width/height/points, sample loop_start/rate_hz/data/source.\n");

    // Song.
    out.push_str("[song]\n");
    out.push_str(&format!("title {}\n", song.name));
    out.push_str(&format!("author {}\n", song.author));
    out.push_str(&format!("target {}\n", song.target.name()));
    out.push_str(&format!("bpm {}\n", song.bpm));
    out.push_str(&format!("rows_per_beat {}\n", song.rows_per_beat));
    out.push_str(&format!("tempo_mode {}\n", song.tempo_mode.name()));
    out.push_str(&format!("pattern_length {}\n", song.pattern_length));
    out.push_str(&format!("effect_columns {}\n", song.effect_columns));
    out.push_str(&format!("channels {}\n", song.target.channel_count()));
    out.push('\n');

    // Imported 0x06 tables. Only an imported song has them; a hand-authored
    // 0x06 song synthesizes canonical assets and omits this section. The raw
    // container bytes live on `Song::v06_raw` and are deliberately not saved.
    if let Some(a) = &song.th3_v06 {
        out.push_str("[th3_v06]\n");
        out.push_str("freq");
        for v in &a.freq {
            out.push(' ');
            out.push_str(&v.to_string());
        }
        out.push('\n');
        out.push_str("pcm_increment");
        for v in &a.pcm_increments {
            out.push(' ');
            out.push_str(&v.to_string());
        }
        out.push('\n');
        for row in &a.volume_rows {
            out.push_str("volume_row");
            for v in row {
                out.push(' ');
                out.push_str(&v.to_string());
            }
            out.push('\n');
        }
        for (ch, pats) in a.patterns.iter().enumerate() {
            // Keep empty pattern slots: an order may reference one, and the
            // record indices must not shift.
            out.push_str(&format!("pattern_count {ch} {}\n", pats.len()));
            for (pi, recs) in pats.iter().enumerate() {
                for r in recs {
                    out.push_str(&format!(
                        "record {ch} {pi} {} {} {} {} {} {}\n",
                        r.note, r.ins, r.vol, r.fx_type, r.fx_param, r.repeat
                    ));
                }
            }
        }
        out.push_str("play_length");
        for p in &a.play_lengths {
            out.push(' ');
            out.push_str(&p.to_string());
        }
        out.push('\n');
        for (row, spr) in &a.tempo {
            out.push_str(&format!("tempo {row} {spr}\n"));
        }
        out.push('\n');
    }

    // Wavetables (source resolution: width/height/points, wrapped).
    for wt in &song.wavetables {
        out.push_str("[wavetable]\n");
        out.push_str(&format!("name {}\n", wt.name));
        out.push_str(&format!("width {}\n", wt.width));
        out.push_str(&format!("height {}\n", wt.height));
        push_wrapped(&mut out, "points", wt.points.iter().map(|p| p.to_string()), POINTS_PER_LINE);
        out.push('\n');
    }

    // Samples: source (rate + i16 list) when present, else the u8 data list.
    for s in &song.samples {
        out.push_str("[sample]\n");
        out.push_str(&format!("name {}\n", s.name));
        match s.loop_start {
            Some(v) => out.push_str(&format!("loop_start {v}\n")),
            None => out.push_str("loop_start none\n"),
        }
        match &s.source {
            Some(src) => {
                out.push_str(&format!("source {}\n", src.rate_hz));
                if !src.samples.is_empty() {
                    push_wrapped(
                        &mut out,
                        "source",
                        src.samples.iter().map(|v| v.to_string()),
                        SOURCE_PER_LINE,
                    );
                }
            }
            None => {
                push_wrapped(&mut out, "data", s.data.iter().map(|b| b.to_string()), DATA_PER_LINE);
            }
        }
        out.push('\n');
    }

    // Instruments: reference a wavetable or a sample by index.
    for ins in &song.instruments {
        out.push_str("[instrument]\n");
        out.push_str(&format!("name {}\n", ins.name));
        match ins.source {
            InstrumentSource::Wavetable(i) => out.push_str(&format!("source wavetable {i:X}\n")),
            InstrumentSource::Sample(i) => out.push_str(&format!("source sample {i:X}\n")),
        }
        out.push_str(&format!("volume {:02X}\n", ins.volume));
        out.push('\n');
    }

    // Orders: one line per order, one pattern index per channel.
    out.push_str("[orders]\n");
    let channels = song.target.channel_count();
    for order in &song.orders {
        let n = channels.min(order.len());
        let parts: Vec<String> = order[..n].iter().map(|p| format!("{p:X}")).collect();
        out.push_str(&parts.join(" "));
        out.push('\n');
    }
    out.push('\n');

    // Patterns: one block per (channel, pattern index), one line per row.
    for (ch, channel_patterns) in song.patterns.iter().enumerate() {
        for (idx, pat) in channel_patterns.iter().enumerate() {
            out.push_str(&format!("[pattern {ch:X} {idx:X}]\n"));
            for row in &pat.rows {
                out.push_str(&cell_to_line(row, song.effect_columns));
                out.push('\n');
            }
            out.push('\n');
        }
    }

    out
}

/// Append `key v0 v1 ...` lines, wrapping `per_line` values each (always at
/// least one line, so an empty list still writes the bare key).
fn push_wrapped(
    out: &mut String,
    key: &str,
    values: impl Iterator<Item = String>,
    per_line: usize,
) {
    let values: Vec<String> = values.collect();
    let per_line = per_line.max(1);
    if values.is_empty() {
        out.push_str(key);
        out.push('\n');
        return;
    }
    for chunk in values.chunks(per_line) {
        out.push_str(key);
        for v in chunk {
            out.push(' ');
            out.push_str(v);
        }
        out.push('\n');
    }
}

/// One row as cell text: `...` for a fully empty cell, else `NOTE INS VOL FX...`.
fn cell_to_line(row: &Row, effect_columns: usize) -> String {
    let all_empty = row.note.is_none()
        && row.instrument.is_none()
        && row.volume.is_none()
        && (0..effect_columns).all(|c| row.effect_at(c).is_none());
    if all_empty {
        return CELL_EMPTY.to_string();
    }
    let mut out = String::new();
    match row.note {
        Some(n) => out.push_str(&note_name(n)),
        None => out.push_str(NOTE_EMPTY),
    }
    out.push(' ');
    match row.instrument {
        Some(i) => out.push_str(&format!("{i:02X}")),
        None => out.push_str(BYTE_EMPTY),
    }
    out.push(' ');
    match row.volume {
        Some(v) => out.push_str(&format!("{v:02X}")),
        None => out.push_str(BYTE_EMPTY),
    }
    for c in 0..effect_columns {
        out.push(' ');
        match row.effect_at(c) {
            Some(e) => out.push_str(&format!("{:02X}{:02X}", e.kind, e.param)),
            None => out.push_str(FX_EMPTY),
        }
    }
    out
}

/// Write a [`Song`] to `path` as `.olt` text (thin `std::fs` helper).
pub fn save_to_file(song: &Song, path: impl AsRef<Path>) -> std::io::Result<()> {
    std::fs::write(path, save_to_string(song))
}

/// Read a [`Song`] from a `.olt` file at `path` (thin `std::fs` helper). An IO
/// failure is reported as a [`SaveError`] with `line == 0`.
pub fn load_from_file(path: impl AsRef<Path>) -> Result<Song, SaveError> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| SaveError::new(0, format!("cannot read file: {e}")))?;
    load_from_str(&text)
}

/// Parse a [`Song`] from `.olt` text.
pub fn load_from_str(text: &str) -> Result<Song, SaveError> {
    let raw: Vec<&str> = text.lines().collect();

    // Header: first non-blank, non-comment line.
    let mut idx = 0;
    while idx < raw.len() && is_ignorable(raw[idx]) {
        idx += 1;
    }
    if idx >= raw.len() {
        return Err(SaveError::new(
            1,
            "missing header line (`olitracker <version>`)",
        ));
    }
    let mut parser = Parser::default();
    parser.parse_header(raw[idx], idx + 1)?;

    // Body: everything after the header.
    for (offset, line) in raw[idx + 1..].iter().enumerate() {
        let line_no = idx + 2 + offset;
        let line = line.trim_end_matches('\r');
        if is_ignorable(line) {
            continue;
        }
        parser.feed(line, line_no)?;
    }
    parser.finish()
}

/// True for blank lines and `#` comment lines.
fn is_ignorable(line: &str) -> bool {
    let t = line.trim();
    t.is_empty() || t.starts_with('#')
}

/// Split `key value...` into (lowercased key, trimmed remainder).
fn split_key(line: &str) -> (String, &str) {
    let line = line.trim_start();
    match line.split_once(|c: char| c == ' ' || c == '\t') {
        Some((k, v)) => (k.to_ascii_lowercase(), v.trim_start()),
        None => (line.to_ascii_lowercase(), ""),
    }
}

/// Parse an unsigned integer from `rest`, reporting `what` on failure.
fn parse_num<T: std::str::FromStr>(
    rest: &str,
    line: usize,
    what: &str,
) -> Result<T, SaveError> {
    let t = rest.trim();
    t.parse::<T>()
        .map_err(|_| SaveError::new(line, format!("invalid {what}: `{t}`")))
}

/// Parse a whitespace-separated list of decimal values.
fn parse_list<T: std::str::FromStr>(
    rest: &str,
    line: usize,
    what: &str,
) -> Result<Vec<T>, SaveError> {
    rest.split_whitespace()
        .map(|t| {
            t.parse::<T>()
                .map_err(|_| SaveError::new(line, format!("invalid {what} value `{t}`")))
        })
        .collect()
}

/// Parse a hex byte (`0F`, `a`) from `rest`; decimal is not accepted.
fn parse_hex_u8(rest: &str, line: usize, what: &str) -> Result<u8, SaveError> {
    let t = rest.trim();
    u8::from_str_radix(t, 16)
        .map_err(|_| SaveError::new(line, format!("invalid {what}: `{t}` (hex)")))
}

/// Parse a 2-hex-digit cell byte, or `..` for empty.
fn parse_byte_tok(tok: &str, line: usize, what: &str) -> Result<Option<u8>, SaveError> {
    if tok == BYTE_EMPTY {
        return Ok(None);
    }
    let v = u8::from_str_radix(tok, 16)
        .map_err(|_| SaveError::new(line, format!("invalid {what} `{tok}` (2 hex digits)")))?;
    Ok(Some(v))
}

/// Parse one row from its whitespace-separated tokens.
fn parse_cell(tokens: &[&str], cols: usize, line: usize) -> Result<Row, SaveError> {
    if tokens.len() == 1 && tokens[0] == CELL_EMPTY {
        let mut row = Row::default();
        row.effects = vec![None; cols];
        return Ok(row);
    }
    let expected = 3 + cols;
    if tokens.len() != expected {
        return Err(SaveError::new(
            line,
            format!("cell has {} tokens, expected {expected}", tokens.len()),
        ));
    }
    let note = match tokens[0] {
        NOTE_EMPTY => None,
        t => Some(
            parse_note(t)
                .ok_or_else(|| SaveError::new(line, format!("unknown note name `{t}`")))?,
        ),
    };
    let instrument = parse_byte_tok(tokens[1], line, "instrument")?;
    let volume = parse_byte_tok(tokens[2], line, "volume")?;
    let mut effects = vec![None; cols];
    for c in 0..cols {
        let tok = tokens[3 + c];
        if tok == FX_EMPTY {
            continue;
        }
        if tok.len() != 4 {
            return Err(SaveError::new(
                line,
                format!("effect `{tok}` must be 4 hex digits or `{FX_EMPTY}`"),
            ));
        }
        let kind = u8::from_str_radix(&tok[0..2], 16)
            .map_err(|_| SaveError::new(line, format!("invalid effect kind in `{tok}`")))?;
        let param = u8::from_str_radix(&tok[2..4], 16)
            .map_err(|_| SaveError::new(line, format!("invalid effect param in `{tok}`")))?;
        effects[c] = Some(Effect { kind, param });
    }
    Ok(Row {
        note,
        instrument,
        volume,
        effects,
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Section {
    #[default]
    None,
    Song,
    Wavetable,
    Sample,
    Instrument,
    Orders,
    Pattern,
    Th3V06,
}

#[derive(Default)]
struct WtBuilder {
    name: String,
    width: Option<usize>,
    height: Option<u16>,
    points: Vec<u16>,
    line: usize,
}

impl WtBuilder {
    fn finish(self) -> Result<Wavetable, SaveError> {
        let width = self.width.unwrap_or(self.points.len());
        let height = self.height.unwrap_or(Wavetable::STANDARD_HEIGHT);
        Wavetable::new(self.name, width, height, self.points)
            .map_err(|e| SaveError::new(self.line, format!("wavetable: {e}")))
    }
}

#[derive(Default)]
struct SampleBuilder {
    name: String,
    loop_start: Option<u16>,
    source_rate: Option<u32>,
    source_samples: Option<Vec<i16>>,
    data: Option<Vec<u8>>,
}

impl SampleBuilder {
    fn finish(self) -> Sample {
        let source = self.source_rate.map(|rate_hz| SourcePcm {
            rate_hz,
            samples: self.source_samples.unwrap_or_default(),
        });
        Sample {
            name: self.name,
            data: self.data.unwrap_or_default(),
            source,
            loop_start: self.loop_start,
        }
    }
}

#[derive(Default)]
struct InsBuilder {
    name: String,
    source: Option<InstrumentSource>,
    volume: u8,
    source_line: usize,
    line: usize,
}

impl InsBuilder {
    fn finish(self) -> Result<(Instrument, usize), SaveError> {
        let source = self
            .source
            .ok_or_else(|| SaveError::new(self.line, "instrument is missing a `source` line"))?;
        Ok((
            Instrument {
                name: self.name,
                source,
                volume: self.volume,
            },
            self.source_line,
        ))
    }
}

struct PatternBlock {
    ch: usize,
    idx: usize,
    rows: Vec<Row>,
    cols: usize,
    line: usize,
}

/// Builder for the optional `[th3_v06]` section (raw imported tables).
#[derive(Default)]
struct V06Builder {
    freq: Option<[u16; crate::fx::FREQ_ENTRIES]>,
    pcm_increments: Option<[u32; crate::fx::FREQ_ENTRIES]>,
    volume_rows: Vec<[u8; crate::fx::VOLUME_ROW]>,
    patterns: [Vec<Vec<crate::fx::Record>>; 3],
    play_lengths: Vec<u8>,
    tempo: Vec<(u16, u16)>,
}

impl V06Builder {
    fn finish(self) -> Th3V06Assets {
        Th3V06Assets {
            freq: self.freq.unwrap_or([0; crate::fx::FREQ_ENTRIES]),
            pcm_increments: self
                .pcm_increments
                .unwrap_or([0; crate::fx::FREQ_ENTRIES]),
            volume_rows: self.volume_rows,
            patterns: self.patterns,
            play_lengths: self.play_lengths,
            tempo: self.tempo,
        }
    }
}

/// Stateful reader; [`load_from_str`] feeds it line by line then calls
/// [`Parser::finish`].
#[derive(Default)]
struct Parser {
    section: Section,
    name: Option<String>,
    author: Option<String>,
    target: Option<Target>,
    bpm: Option<u16>,
    rows_per_beat: Option<u16>,
    tempo_mode: Option<TempoMode>,
    pattern_length: Option<usize>,
    effect_columns: Option<usize>,
    channels: Option<usize>,
    wavetables: Vec<Wavetable>,
    instruments: Vec<(Instrument, usize)>,
    samples: Vec<Sample>,
    orders: Vec<([u8; 3], usize)>,
    cur_wt: Option<WtBuilder>,
    cur_sample: Option<SampleBuilder>,
    cur_ins: Option<InsBuilder>,
    cur_pattern: Option<PatternBlock>,
    patterns_raw: Vec<PatternBlock>,
    v06: Option<V06Builder>,
}

impl Parser {
    fn parse_header(&mut self, line: &str, line_no: usize) -> Result<(), SaveError> {
        let mut parts = line.trim().split_whitespace();
        let magic = parts.next().unwrap_or("");
        if magic != MAGIC {
            return Err(SaveError::new(
                line_no,
                format!("bad magic: expected `{MAGIC}`, found `{magic}`"),
            ));
        }
        let ver_tok = parts
            .next()
            .ok_or_else(|| SaveError::new(line_no, "missing version number"))?;
        let ver: u32 = ver_tok
            .parse()
            .map_err(|_| SaveError::new(line_no, format!("invalid version `{ver_tok}`")))?;
        if ver > VERSION {
            return Err(SaveError::new(
                line_no,
                format!("unsupported file version {ver} (this build supports up to {VERSION})"),
            ));
        }
        Ok(())
    }

    fn feed(&mut self, line: &str, line_no: usize) -> Result<(), SaveError> {
        if line.trim_start().starts_with('[') {
            return self.start_section(line, line_no);
        }
        match self.section {
            Section::Song => self.song_kv(line, line_no),
            Section::Wavetable => self.wavetable_kv(line, line_no),
            Section::Sample => self.sample_kv(line, line_no),
            Section::Instrument => self.instrument_kv(line, line_no),
            Section::Orders => self.order_line(line, line_no),
            Section::Pattern => self.pattern_row(line, line_no),
            Section::Th3V06 => self.v06_kv(line, line_no),
            Section::None => Ok(()),
        }
    }

    fn start_section(&mut self, line: &str, line_no: usize) -> Result<(), SaveError> {
        self.flush_current()?;
        let inner = line
            .trim()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .trim();
        let mut it = inner.split_whitespace();
        let name = it.next().unwrap_or("").to_ascii_lowercase();
        match name.as_str() {
            "song" => self.section = Section::Song,
            "wavetable" => {
                self.section = Section::Wavetable;
                self.cur_wt = Some(WtBuilder {
                    line: line_no,
                    ..Default::default()
                });
            }
            "sample" => {
                self.section = Section::Sample;
                self.cur_sample = Some(SampleBuilder::default());
            }
            "instrument" => {
                self.section = Section::Instrument;
                self.cur_ins = Some(InsBuilder {
                    line: line_no,
                    volume: 15,
                    ..Default::default()
                });
            }
            "orders" => self.section = Section::Orders,
            "th3_v06" => {
                self.section = Section::Th3V06;
                self.v06.get_or_insert_with(V06Builder::default);
            }
            "pattern" => {
                let ch = it.next().and_then(|s| usize::from_str_radix(s, 16).ok());
                let idx = it.next().and_then(|s| usize::from_str_radix(s, 16).ok());
                let (ch, idx) = match (ch, idx) {
                    (Some(c), Some(i)) => (c, i),
                    _ => {
                        return Err(SaveError::new(
                            line_no,
                            "pattern header needs `[pattern <channel> <index>]`",
                        ))
                    }
                };
                self.section = Section::Pattern;
                self.cur_pattern = Some(PatternBlock {
                    ch,
                    idx,
                    rows: Vec::new(),
                    cols: self.effect_columns.unwrap_or(1).max(1),
                    line: line_no,
                });
            }
            _ => self.section = Section::None, // unknown section ignored
        }
        Ok(())
    }

    fn flush_current(&mut self) -> Result<(), SaveError> {
        if let Some(b) = self.cur_wt.take() {
            self.wavetables.push(b.finish()?);
        }
        if let Some(b) = self.cur_sample.take() {
            self.samples.push(b.finish());
        }
        if let Some(b) = self.cur_ins.take() {
            self.instruments.push(b.finish()?);
        }
        if let Some(b) = self.cur_pattern.take() {
            self.patterns_raw.push(b);
        }
        Ok(())
    }

    fn song_kv(&mut self, line: &str, line_no: usize) -> Result<(), SaveError> {
        let (key, rest) = split_key(line);
        match key.as_str() {
            "title" | "name" => self.name = Some(rest.to_string()),
            "author" => self.author = Some(rest.to_string()),
            "target" => {
                self.target = Some(Target::from_name(rest).ok_or_else(|| {
                    SaveError::new(line_no, format!("unknown target `{}`", rest.trim()))
                })?)
            }
            "bpm" => self.bpm = Some(parse_num(rest, line_no, "bpm")?),
            "rows_per_beat" => self.rows_per_beat = Some(parse_num(rest, line_no, "rows_per_beat")?),
            "tempo_mode" => {
                self.tempo_mode = Some(TempoMode::from_name(rest).ok_or_else(|| {
                    SaveError::new(line_no, format!("unknown tempo mode `{}`", rest.trim()))
                })?)
            }
            "pattern_length" => self.pattern_length = Some(parse_num(rest, line_no, "pattern_length")?),
            "effect_columns" => self.effect_columns = Some(parse_num(rest, line_no, "effect_columns")?),
            "channels" => self.channels = Some(parse_num(rest, line_no, "channels")?),
            _ => {} // unknown key ignored
        }
        Ok(())
    }

    fn wavetable_kv(&mut self, line: &str, line_no: usize) -> Result<(), SaveError> {
        let Some(b) = self.cur_wt.as_mut() else {
            return Ok(());
        };
        let (key, rest) = split_key(line);
        match key.as_str() {
            "name" => b.name = rest.to_string(),
            "width" => b.width = Some(parse_num(rest, line_no, "width")?),
            "height" => b.height = Some(parse_num(rest, line_no, "height")?),
            "points" => {
                for tok in rest.split_whitespace() {
                    let p: u16 = tok.parse().map_err(|_| {
                        SaveError::new(line_no, format!("invalid wavetable point `{tok}`"))
                    })?;
                    b.points.push(p);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn sample_kv(&mut self, line: &str, line_no: usize) -> Result<(), SaveError> {
        let Some(b) = self.cur_sample.as_mut() else {
            return Ok(());
        };
        let (key, rest) = split_key(line);
        match key.as_str() {
            "name" => b.name = rest.to_string(),
            "loop_start" => {
                let t = rest.trim();
                b.loop_start = if t.eq_ignore_ascii_case("none") {
                    None
                } else {
                    Some(parse_num(t, line_no, "loop_start")?)
                };
            }
            "source" => {
                let mut toks = rest.split_whitespace();
                if b.source_rate.is_none() {
                    let rate_tok = toks
                        .next()
                        .ok_or_else(|| SaveError::new(line_no, "source needs a rate_hz"))?;
                    let rate: u32 = rate_tok.parse().map_err(|_| {
                        SaveError::new(line_no, format!("invalid source rate `{rate_tok}`"))
                    })?;
                    b.source_rate = Some(rate);
                }
                let out = b.source_samples.get_or_insert_with(Vec::new);
                for t in toks {
                    let v: i16 = t.parse().map_err(|_| {
                        SaveError::new(line_no, format!("invalid source sample `{t}`"))
                    })?;
                    out.push(v);
                }
            }
            "data" => {
                let out = b.data.get_or_insert_with(Vec::new);
                for t in rest.split_whitespace() {
                    let v: u8 = t.parse().map_err(|_| {
                        SaveError::new(line_no, format!("invalid sample byte `{t}`"))
                    })?;
                    out.push(v);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn instrument_kv(&mut self, line: &str, line_no: usize) -> Result<(), SaveError> {
        let Some(b) = self.cur_ins.as_mut() else {
            return Ok(());
        };
        let (key, rest) = split_key(line);
        match key.as_str() {
            "name" => b.name = rest.to_string(),
            "volume" => b.volume = parse_hex_u8(rest, line_no, "volume")?,
            "source" => {
                let mut toks = rest.split_whitespace();
                let kind = toks.next().unwrap_or("");
                let idx_tok = toks
                    .next()
                    .ok_or_else(|| SaveError::new(line_no, "instrument source needs an index"))?;
                let index: usize = usize::from_str_radix(idx_tok, 16).map_err(|_| {
                    SaveError::new(line_no, format!("invalid source index `{idx_tok}` (hex)"))
                })?;
                b.source = Some(match kind.to_ascii_lowercase().as_str() {
                    "wavetable" | "wave" => InstrumentSource::Wavetable(index),
                    "sample" | "pcm" => InstrumentSource::Sample(index),
                    _ => {
                        return Err(SaveError::new(
                            line_no,
                            format!("unknown instrument source kind `{kind}`"),
                        ))
                    }
                });
                b.source_line = line_no;
            }
            _ => {}
        }
        Ok(())
    }

    fn order_line(&mut self, line: &str, line_no: usize) -> Result<(), SaveError> {
        let expected = self.target.map(|t| t.channel_count()).unwrap_or(3);
        let mut vals = Vec::new();
        for t in line.split_whitespace() {
            let p: u8 = u8::from_str_radix(t, 16)
                .map_err(|_| SaveError::new(line_no, format!("invalid pattern index `{t}`")))?;
            vals.push(p);
        }
        if vals.len() != expected {
            return Err(SaveError::new(
                line_no,
                format!("order has {} channels, expected {expected}", vals.len()),
            ));
        }
        let mut arr = [0u8; 3];
        for (i, v) in vals.into_iter().enumerate().take(3) {
            arr[i] = v;
        }
        self.orders.push((arr, line_no));
        Ok(())
    }

    fn pattern_row(&mut self, line: &str, line_no: usize) -> Result<(), SaveError> {
        let Some(block) = self.cur_pattern.as_mut() else {
            return Ok(());
        };
        let cols = block.cols;
        let tokens: Vec<&str> = line.split_whitespace().collect();
        block.rows.push(parse_cell(&tokens, cols, line_no)?);
        Ok(())
    }

    fn v06_kv(&mut self, line: &str, line_no: usize) -> Result<(), SaveError> {
        let b = self.v06.get_or_insert_with(V06Builder::default);
        let (key, rest) = split_key(line);
        match key.as_str() {
            "freq" => {
                let vals: Vec<u16> = parse_list(rest, line_no, "freq")?;
                if vals.len() != crate::fx::FREQ_ENTRIES {
                    return Err(SaveError::new(
                        line_no,
                        format!(
                            "freq needs exactly {} values, got {}",
                            crate::fx::FREQ_ENTRIES,
                            vals.len()
                        ),
                    ));
                }
                let mut arr = [0u16; crate::fx::FREQ_ENTRIES];
                arr.copy_from_slice(&vals);
                b.freq = Some(arr);
            }
            "pcm_increment" => {
                let vals: Vec<u32> = parse_list(rest, line_no, "pcm_increment")?;
                if vals.len() != crate::fx::FREQ_ENTRIES {
                    return Err(SaveError::new(
                        line_no,
                        format!(
                            "pcm_increment needs exactly {} values, got {}",
                            crate::fx::FREQ_ENTRIES,
                            vals.len()
                        ),
                    ));
                }
                let mut arr = [0u32; crate::fx::FREQ_ENTRIES];
                arr.copy_from_slice(&vals);
                b.pcm_increments = Some(arr);
            }
            "volume_row" => {
                let vals: Vec<u8> = parse_list(rest, line_no, "volume_row")?;
                if vals.len() != crate::fx::VOLUME_ROW {
                    return Err(SaveError::new(
                        line_no,
                        format!(
                            "volume_row needs exactly {} values, got {}",
                            crate::fx::VOLUME_ROW,
                            vals.len()
                        ),
                    ));
                }
                let mut row = [0u8; crate::fx::VOLUME_ROW];
                row.copy_from_slice(&vals);
                b.volume_rows.push(row);
            }
            "pattern_count" => {
                let vals: Vec<u32> = parse_list(rest, line_no, "pattern_count")?;
                if vals.len() != 2 {
                    return Err(SaveError::new(
                        line_no,
                        format!("pattern_count needs 2 values (channel, count), got {}", vals.len()),
                    ));
                }
                let ch = vals[0] as usize;
                let n = vals[1] as usize;
                if ch >= 3 || n > 256 {
                    return Err(SaveError::new(
                        line_no,
                        format!("pattern_count {ch} {n} is out of range"),
                    ));
                }
                if b.patterns[ch].len() < n {
                    b.patterns[ch].resize_with(n, Vec::new);
                }
            }
            "record" => {
                let vals: Vec<u32> = parse_list(rest, line_no, "record")?;
                if vals.len() != 8 {
                    return Err(SaveError::new(
                        line_no,
                        format!("record needs 8 values (ch, pattern, note, ins, vol, fx, param, repeat), got {}", vals.len()),
                    ));
                }
                let ch = vals[0] as usize;
                let pat = vals[1] as usize;
                if ch >= 3 {
                    return Err(SaveError::new(line_no, format!("record channel {ch} is out of range")));
                }
                if pat > 255 {
                    return Err(SaveError::new(line_no, format!("record pattern {pat} is out of range")));
                }
                let byte = |i: usize, what: &str| -> Result<u8, SaveError> {
                    u8::try_from(vals[i]).map_err(|_| {
                        SaveError::new(
                            line_no,
                            format!("record {what} {} does not fit a byte", vals[i]),
                        )
                    })
                };
                let rec = crate::fx::Record {
                    note: byte(2, "note")?,
                    ins: byte(3, "instrument")?,
                    vol: byte(4, "volume")?,
                    fx_type: byte(5, "fx type")?,
                    fx_param: byte(6, "fx param")?,
                    repeat: byte(7, "repeat")?,
                };
                if b.patterns[ch].len() <= pat {
                    b.patterns[ch].resize_with(pat + 1, Vec::new);
                }
                b.patterns[ch][pat].push(rec);
            }
            "play_length" => {
                b.play_lengths = parse_list(rest, line_no, "play_length")?;
            }
            "tempo" => {
                let vals: Vec<u16> = parse_list(rest, line_no, "tempo")?;
                if vals.len() != 2 {
                    return Err(SaveError::new(
                        line_no,
                        format!("tempo needs 2 values (row, samples), got {}", vals.len()),
                    ));
                }
                b.tempo.push((vals[0], vals[1]));
            }
            _ => {} // unknown key ignored
        }
        Ok(())
    }

    fn finish(mut self) -> Result<Song, SaveError> {
        self.flush_current()?;

        let target = self
            .target
            .ok_or_else(|| SaveError::new(1, "song is missing a `target` line"))?;
        let channels = target.channel_count();
        if let Some(c) = self.channels {
            if c != channels {
                return Err(SaveError::new(
                    1,
                    format!("`channels {c}` does not match target ({channels})"),
                ));
            }
        }
        let effect_columns = self.effect_columns.unwrap_or(1).max(1);
        let pattern_length = self.pattern_length.unwrap_or(64);

        // Instrument source indices must be valid.
        for (ins, src_line) in &self.instruments {
            match ins.source {
                InstrumentSource::Wavetable(i) if i >= self.wavetables.len() => {
                    return Err(SaveError::new(
                        *src_line,
                        format!(
                            "instrument `{}` references wavetable {i} but only {} exist",
                            ins.name,
                            self.wavetables.len()
                        ),
                    ))
                }
                InstrumentSource::Sample(i) if i >= self.samples.len() => {
                    return Err(SaveError::new(
                        *src_line,
                        format!(
                            "instrument `{}` references sample {i} but only {} exist",
                            ins.name,
                            self.samples.len()
                        ),
                    ))
                }
                _ => {}
            }
        }

        // Assemble patterns per channel.
        let mut per_channel: Vec<Vec<Option<Pattern>>> = vec![Vec::new(); channels];
        for block in &self.patterns_raw {
            if block.ch >= channels {
                return Err(SaveError::new(
                    block.line,
                    format!(
                        "pattern channel {} out of range (max {})",
                        block.ch,
                        channels - 1
                    ),
                ));
            }
            if block.cols != effect_columns {
                return Err(SaveError::new(
                    block.line,
                    format!(
                        "pattern has {} effect columns, expected {effect_columns}",
                        block.cols
                    ),
                ));
            }
            if block.rows.len() != pattern_length {
                return Err(SaveError::new(
                    block.line,
                    format!(
                        "pattern has {} rows, expected pattern_length {pattern_length}",
                        block.rows.len()
                    ),
                ));
            }
            let slot = &mut per_channel[block.ch];
            if slot.len() <= block.idx {
                slot.resize(block.idx + 1, None);
            }
            if slot[block.idx].is_some() {
                return Err(SaveError::new(
                    block.line,
                    format!("duplicate pattern {} for channel {}", block.idx, block.ch),
                ));
            }
            slot[block.idx] = Some(Pattern {
                rows: block.rows.clone(),
            });
        }

        let mut patterns: Vec<Vec<Pattern>> = Vec::with_capacity(channels);
        for (ch, channel) in per_channel.into_iter().enumerate() {
            let mut dense = Vec::new();
            for (idx, slot) in channel.into_iter().enumerate() {
                match slot {
                    Some(p) => dense.push(p),
                    None => {
                        return Err(SaveError::new(
                            1,
                            format!("missing pattern {idx} for channel {ch}"),
                        ))
                    }
                }
            }
            if dense.is_empty() {
                return Err(SaveError::new(1, format!("channel {ch} has no patterns")));
            }
            patterns.push(dense);
        }

        // Orders must reference existing patterns.
        let mut orders: Vec<[u8; 3]> = Vec::new();
        for (order, line) in &self.orders {
            for ch in 0..channels {
                let pidx = order[ch] as usize;
                if pidx >= patterns[ch].len() {
                    return Err(SaveError::new(
                        *line,
                        format!(
                            "order references pattern {pidx} on channel {ch} but only {} exist",
                            patterns[ch].len()
                        ),
                    ));
                }
            }
            orders.push(*order);
        }
        if orders.is_empty() {
            orders.push([0, 0, 0]);
        }

        let th3_v06 = if target == Target::Th3V06 {
            self.v06.map(V06Builder::finish)
        } else {
            None
        };

        Ok(Song {
            name: self.name.unwrap_or_default(),
            author: self.author.unwrap_or_default(),
            target,
            bpm: self.bpm.unwrap_or(120),
            rows_per_beat: self.rows_per_beat.unwrap_or(4),
            tempo_mode: self.tempo_mode.unwrap_or_default(),
            pattern_length,
            effect_columns,
            instruments: self.instruments.into_iter().map(|(i, _)| i).collect(),
            wavetables: self.wavetables,
            samples: self.samples,
            patterns,
            orders,
            th3_v06,
            // In-memory only for .olt v1: the raw 0x06 container bytes are not
            // serialized, so a reloaded project has no renderer payload until
            // the original .bin is imported again.
            v06_raw: None,
        })
    }
}
