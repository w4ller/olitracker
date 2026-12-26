//! Core song data model.

use std::sync::Arc;

/// Maximum PCM sample length accepted by the Thomson players.
pub const MAX_SAMPLE_LEN: usize = 0xFFFF;
/// Wavetable length in bytes.
pub const WAVE_LEN: usize = 256;
/// Note index used for pause / note-off (freq table entry = 0).
pub const NOTE_PAUSE: u8 = 96;
/// DAC amplitude steps per channel: 3 channels * 21 = 63 = 6-bit DAC full scale.
pub const WAVE_MAX: u8 = 21;
/// Pattern index ceiling: an order cell is a `u8`, so at most 256 patterns
/// (`0x00..=0xFF`) can ever be referenced per channel. Matches the `.olt`
/// reader, which rejects `pattern_count` above 256.
pub const MAX_PATTERNS: usize = 256;

/// Effect ID: pattern break (stops the order scan / ends the row run).
pub const EFFECT_BREAK: u8 = 0x0D;
/// Effect ID: BPM change (only honored on channel 0 by the exporters).
pub const EFFECT_BPM: u8 = 0xF0;

/// Export target / format variant. One tracker project has exactly one target.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    /// TH3 0x03: 3 wavetable channels + volume column + instruments.
    Th3V03,
    /// TH3 0x04: 2 wavetable channels + 1 PCM channel (loop capable).
    Th3V04,
    /// TH3 0x05: 3 wavetable channels, no volume, one fixed instrument per channel.
    Th3V05,
    /// TH3 0x06: experimental 2 wavetable + 1 PCM/wavetable channel with
    /// per-tick FX. Authored songs preview and export (experimental target) with
    /// canonical tables; imported files keep their own tables verbatim and are
    /// never re-exported.
    Th3V06,
}

impl Target {
    pub fn channel_count(self) -> usize {
        3
    }
    pub fn has_volume(self) -> bool {
        !matches!(self, Target::Th3V05)
    }
    pub fn has_pcm_channel(self) -> bool {
        matches!(self, Target::Th3V04 | Target::Th3V06)
    }
    pub fn variant_id(self) -> u8 {
        match self {
            Target::Th3V03 => 0x03,
            Target::Th3V04 => 0x04,
            Target::Th3V05 => 0x05,
            Target::Th3V06 => 0x06,
        }
    }

    /// Stable name used in `.olt` project files (see [`crate::save`]).
    pub fn name(self) -> &'static str {
        match self {
            Target::Th3V03 => "Th3V03",
            Target::Th3V04 => "Th3V04",
            Target::Th3V05 => "Th3V05",
            Target::Th3V06 => "Th3V06",
        }
    }

    /// Parse a stored target name. Accepts the canonical `Th3V03` spelling plus
    /// the shorthand `0x03` / `v03` / `03` forms (case-insensitive).
    pub fn from_name(s: &str) -> Option<Target> {
        match s.trim().to_ascii_lowercase().as_str() {
            "th3v03" | "0x03" | "v03" | "03" => Some(Target::Th3V03),
            "th3v04" | "0x04" | "v04" | "04" => Some(Target::Th3V04),
            "th3v05" | "0x05" | "v05" | "05" => Some(Target::Th3V05),
            "th3v06" | "0x06" | "v06" | "06" => Some(Target::Th3V06),
            _ => None,
        }
    }

    /// Capability profile derived from the target (see [`TargetProfile`]).
    ///
    /// This is a *view* over the fixed variants; it does not affect the byte
    /// layout or the exporters. The editor uses it to grey out unsupported
    /// columns and the exporter uses it to report what it drops. `channels`
    /// mirrors [`Target::channel_count`] today; a future 2-/4-channel variant
    /// would carry its own profile without changing the model shape.
    pub fn profile(self) -> TargetProfile {
        let vp = crate::variant::for_variant(self.variant_id())
            .expect("every Target has a registered VariantProfile");
        TargetProfile {
            channels: vp.channels,
            dac_bits: vp.dac_bits,
            per_channel_max: vp.per_channel_max,
            supports_volume: vp.supports_volume,
            supports_instrument: vp.supports_instrument,
            supports_effects: vp.supports_effects,
            allowed_effects: vp.allowed_effects,
            ticks_per_row: vp.ticks_per_row,
        }
    }

    /// Ticks per pattern row: 1 for the DAC-paced variants, 6 for 0x06.
    pub fn ticks_per_row(self) -> u8 {
        self.profile().ticks_per_row
    }
}

/// Capability description of an export target, derived by [`Target::profile`].
///
/// Describes what a target can express, so the editor can grey out unsupported
/// columns (without ever deleting their data) and the exporter can report what
/// it drops. Channels are a profile property rather than a constant so future
/// 2- and 4-channel variants fit without reshaping the model. This struct never
/// affects the frozen TH3 byte layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TargetProfile {
    /// Total DAC channels (wavetable + PCM).
    pub channels: usize,
    /// DAC resolution in bits (6 for the Thomson DAC).
    pub dac_bits: u8,
    /// Maximum amplitude step per channel ([`WAVE_MAX`] = 21; `3 * 21 = 63`).
    pub per_channel_max: u8,
    /// Whether a per-cell volume column can be set.
    pub supports_volume: bool,
    /// Whether an instrument can be selected per cell (0x05 fixes one per
    /// channel instead).
    pub supports_instrument: bool,
    /// Whether effect columns are honored at all (break / BPM).
    pub supports_effects: bool,
    /// Effect IDs the exporter understands for this target.
    pub allowed_effects: &'static [u8],
    /// Ticks per pattern row (1 for 0x03/0x04/0x05, 6 for 0x06).
    pub ticks_per_row: u8,
}

/// How the exporter turns a song BPM into the per-row tick count
/// (`samples_per_row`) stored in the TH3 tempo table.
///
/// This governs *only* `samples_per_row`; the measured tick clock, the DAC engine
/// and the TH3 byte layout are unaffected.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum TempoMode {
    /// The FROZEN olitracker3v exporter formula (the default). Reproduces released
    /// `.bin` bytes exactly and must never drift (guarded by a snapshot test
    /// against the committed `demo_v03.bin`). Its inputs - `c_loop` / `overhead` /
    /// `tempo_comp` / `use_floor` - are unchanged, so the formula stays traceable.
    #[default]
    Legacy,
    /// Opt-in: derive `samples_per_row` from the measured tick clock so the
    /// player's real row time (`spr * tick + NextRow overhead`) matches the ideal
    /// row duration. Different integer values, so it changes the tempo table.
    Exact,
}

impl TempoMode {
    /// Stable user-facing name, as shown in the UI and stored in project files.
    pub fn name(self) -> &'static str {
        match self {
            TempoMode::Legacy => "Legacy",
            TempoMode::Exact => "Exact",
        }
    }

    /// Parse a stored mode name. The pre-rename spelling `"FurnaceCompat"` (and its
    /// snake/kebab forms) is accepted and loaded as [`TempoMode::Legacy`], so old
    /// project files keep working.
    pub fn from_name(s: &str) -> Option<TempoMode> {
        match s.trim().to_ascii_lowercase().as_str() {
            "legacy" | "furnacecompat" | "furnace_compat" | "furnace-compat" => {
                Some(TempoMode::Legacy)
            }
            "exact" => Some(TempoMode::Exact),
            _ => None,
        }
    }
}

/// One effect cell: an effect ID (`kind`) plus a parameter byte.
///
/// Effects live in [`Row::effects`], one optional slot per effect column. An
/// empty column is `None`; a set column holds both bytes together (they are set
/// and cleared as a unit, like Furnace's effect/parameter pair). Only column 0 is
/// exported and played today (see [`Song::effect_columns`]); columns `>= 1` are
/// storage/editor only (decision 3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Effect {
    /// Effect ID, e.g. [`EFFECT_BREAK`] (0x0D) or [`EFFECT_BPM`] (0xF0).
    pub kind: u8,
    /// Effect parameter byte.
    pub param: u8,
}

/// One pattern cell. `None` fields inherit the running state, like in Furnace.
///
/// Note/instrument/volume stay `Option<u8>` (strategy A, decision 3). Effects are
/// an explicit `Vec<Option<Effect>>` with one slot per effect column, so an empty
/// column is distinguishable from a missing one. `Row` is therefore **not `Copy`**
/// (it owns a `Vec`); read a cell by value with `Clone` where needed.
#[derive(Clone, Default, Debug)]
pub struct Row {
    /// 0..=95 semitone, 96 = note off/pause, None = empty (inherit previous).
    pub note: Option<u8>,
    pub instrument: Option<u8>,
    /// 0..=15.
    pub volume: Option<u8>,
    /// One slot per effect column; index 0 is the one exported/played today.
    /// `None` = empty column. Length tracks [`Song::effect_columns`] once
    /// [`Song::set_effect_columns`] is applied; absent slots read as empty.
    pub effects: Vec<Option<Effect>>,
}

impl Row {
    /// Effect in `column` (0-based), or `None` when the slot is empty or absent.
    pub fn effect_at(&self, column: usize) -> Option<Effect> {
        self.effects.get(column).copied().flatten()
    }

    /// Set (or clear, with `None`) the effect in `column`, growing the vector so
    /// `effects.len() >= column + 1`.
    pub fn set_effect(&mut self, column: usize, effect: Option<Effect>) {
        if self.effects.len() <= column {
            self.effects.resize(column + 1, None);
        }
        self.effects[column] = effect;
    }

    /// The column-0 effect: the single effect the exporters and the engine read
    /// today. Every pre-`effect_columns` single-effect row maps to this column.
    pub fn primary_effect(&self) -> Option<Effect> {
        self.effect_at(0)
    }

    /// Convenience builder for a row carrying one column-0 effect.
    pub fn with_effect(kind: u8, param: u8) -> Row {
        let mut row = Row::default();
        row.set_effect(0, Some(Effect { kind, param }));
        row
    }

    /// True when the cell carries no data at all: no note, instrument or volume
    /// and every effect slot is empty. Used by the editor to count rows that a
    /// pattern-length shrink would drop (see [`Song::set_pattern_length`]).
    pub fn is_empty(&self) -> bool {
        self.note.is_none()
            && self.instrument.is_none()
            && self.volume.is_none()
            && self.effects.iter().all(|e| e.is_none())
    }
}

#[derive(Clone, Debug)]
pub struct Pattern {
    pub rows: Vec<Row>,
}

impl Pattern {
    pub fn new(len: usize) -> Self {
        Pattern {
            rows: vec![Row::default(); len],
        }
    }

    /// True when every row is empty (no note, instrument, volume or effect).
    /// Used to tell a reusable rectangular padding slot from an unreferenced
    /// pattern that still holds data.
    pub fn is_empty(&self) -> bool {
        self.rows.iter().all(Row::is_empty)
    }
}

/// A wavetable: `width` source-resolution points, each in `0..=height`.
///
/// Points are stored at **source resolution**, not pre-quantized to the 6-bit DAC
/// range. `height` is the amplitude resolution: a point value runs `0..=height`,
/// so the default/standard table (height 21) stores DAC-native `0..=21` values,
/// identical to the historical representation. The editor may use any `width`
/// and `height`; [`quantize_wavetable`] resamples the width to the fixed 256
/// export/preview resolution and rescales the height to the target's per-channel
/// DAC maximum (decision 8), for **both** preview and export (decision 10).
///
/// Invariant: `points.len() == width` and every point is `<= height`, enforced by
/// [`Wavetable::new`]. Instruments reference wavetables by index.
#[derive(Clone, Debug)]
pub struct Wavetable {
    pub name: String,
    /// Number of source points (equal to `points.len()`).
    pub width: usize,
    /// Amplitude resolution: every point is in `0..=height` (standard = 21).
    pub height: u16,
    /// Source-resolution points, each `0..=height`; length == `width`.
    pub points: Vec<u16>,
}

impl Wavetable {
    /// Standard DAC-native height: `0..=21`, i.e. [`WAVE_MAX`] amplitude steps per
    /// channel (the default/standard wavetable resolution).
    pub const STANDARD_HEIGHT: u16 = WAVE_MAX as u16;

    /// Construct a wavetable, validating the invariant `points.len() == width`
    /// and that every point is within `0..=height`. Returns `Err` when either is
    /// violated (never panics on user input).
    pub fn new(
        name: impl Into<String>,
        width: usize,
        height: u16,
        points: Vec<u16>,
    ) -> Result<Self, String> {
        if points.len() != width {
            return Err(format!(
                "wavetable width {width} != points.len() {}",
                points.len()
            ));
        }
        if let Some(&p) = points.iter().find(|&&p| p > height) {
            return Err(format!("wavetable point {p} exceeds height {height}"));
        }
        Ok(Wavetable {
            name: name.into(),
            width,
            height,
            points,
        })
    }

    /// Build the standard `256 x 21` wavetable from 256 DAC-native values
    /// (`0..=21`). This is used by [`Song::new`] and every demo/fixture builder
    /// and maps 1:1 onto the historical `Box<[u8; 256]>` representation.
    ///
    /// Panics if `points.len() != WAVE_LEN`: these are code-defined fixtures, not
    /// user input (variable width goes through [`Wavetable::new`]).
    pub fn standard(name: impl Into<String>, points: &[u8]) -> Self {
        assert_eq!(
            points.len(),
            WAVE_LEN,
            "standard wavetable needs exactly {WAVE_LEN} points"
        );
        let points: Vec<u16> = points.iter().map(|&p| p as u16).collect();
        Wavetable::new(name, WAVE_LEN, Self::STANDARD_HEIGHT, points)
            .expect("standard wavetable points are within 0..=21")
    }
}

/// Resample a wavetable to the fixed 256-cell export/preview resolution and
/// rescale its amplitude to the target's per-channel DAC maximum. This is the
/// single quantizer used by **both** the exporters and the audio preview
/// (decision 10), so what is heard equals what is exported.
///
/// **Resampling (width -> 256):** nearest-neighbour, integer-only. Output cell
/// `o` (0..256) reads source point `s = o * width / 256` (integer floor). A
/// 256-wide table therefore maps one-to-one (`s == o`) and is reproduced
/// exactly; a shorter table repeats each point `256 / width` times (a 32-point
/// table repeats each point 8 times), and a wider table decimates.
///
/// **Rescaling (height -> per_channel_max):** round-to-nearest (`p * max /
/// height`, half up), done in integers as `(2*p*max + height) / (2*height)` and
/// clamped to `0..=max`. A table whose height already equals the target max is
/// left unchanged.
///
/// *Identity guarantee:* when `width == 256` and `height == profile.per_channel_max`
/// (the standard `256 x 21` table for a 21-max target) the 256 input points are
/// returned verbatim, so the demo exports stay byte-identical.
pub fn quantize_wavetable(wave: &Wavetable, profile: &TargetProfile) -> [u8; WAVE_LEN] {
    let max = profile.per_channel_max as u32;
    let mut out = [0u8; WAVE_LEN];
    if wave.height == 0 || wave.width == 0 || max == 0 {
        return out;
    }
    let height = wave.height as u32;
    for (o, slot) in out.iter_mut().enumerate() {
        let s = o * wave.width / WAVE_LEN;
        let p = wave.points.get(s).copied().unwrap_or(0) as u32;
        // round-half-up of p * max / height, clamped to 0..=max.
        let scaled = (2 * p * max + height) / (2 * height);
        *slot = scaled.min(max) as u8;
    }
    out
}

/// Full-resolution mono PCM source, exactly as left by WAV import.
///
/// Samples are kept at source resolution (signed 16-bit, mono) and are **not**
/// pre-quantized to the DAC range. When a [`Sample`] carries `Some(SourcePcm)`
/// the source is authoritative and the DAC bytes are derived on demand by
/// [`quantize_sample`]; `Sample::data` is then only a cache. This type is
/// std-only (no audio-decoder dependency).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourcePcm {
    /// Source sample rate in Hz (e.g. 44100).
    pub rate_hz: u32,
    /// Full-resolution mono samples, signed 16-bit.
    pub samples: Vec<i16>,
}

/// A PCM sample. `loop_start = None` is a one-shot sample. Instruments
/// reference samples by index.
///
/// The effective DAC bytes used by the exporter and the preview are chosen by
/// [`resolved_sample_data`]: when [`Sample::source`] is `Some` the source is
/// authoritative and the bytes are derived with [`quantize_sample`]; when it is
/// `None` (legacy/demo data) `data` is authoritative and exported unchanged.
#[derive(Clone, Debug)]
pub struct Sample {
    pub name: String,
    /// Quantized to 0..=21 (DAC native), max [`MAX_SAMPLE_LEN`] bytes.
    ///
    /// When [`Sample::source`] is `Some` this is a **derived cache** (refresh it
    /// with [`quantize_sample`]); when `None` it is authoritative.
    pub data: Vec<u8>,
    /// Full-resolution mono source (authoritative when `Some`).
    pub source: Option<SourcePcm>,
    /// Forward loop start, None = one-shot.
    pub loop_start: Option<u16>,
}

impl Sample {
    /// Give a legacy sample a full-resolution source so it can be edited in the
    /// source domain (sample editor, step 8f).
    ///
    /// `data` holds DAC levels `0..=level_max` (the target's
    /// [`TargetProfile::per_channel_max`]); [`dequantize_levels`] maps them to i16
    /// values that quantize back to the identical bytes at `rate_hz` (set it to
    /// the target's PCM tick rate, so the resolved length is unchanged). A sample
    /// that already has a source is left alone. Returns whether it converted.
    pub fn ensure_source(&mut self, rate_hz: u32, level_max: u8) -> bool {
        if self.source.is_some() {
            return false;
        }
        self.source = Some(SourcePcm {
            rate_hz,
            samples: dequantize_levels(&self.data, level_max),
        });
        true
    }

    /// Refresh the derived `data` cache from the source and keep `loop_start`
    /// inside the resolved length.
    ///
    /// No-op for legacy samples (`source` is `None`, `data` is authoritative). The
    /// cache is **not** truncated to [`MAX_SAMPLE_LEN`]: an oversized sample stays
    /// visible so [`sample_size_warning`] can report it (the exporter truncates
    /// at export time).
    pub fn refresh_cache(&mut self, profile: &TargetProfile, target_rate: u32) {
        if let Some(src) = &self.source {
            self.data = quantize_sample(src, profile, target_rate);
        }
        if let Some(start) = self.loop_start {
            if self.data.len() < 2 || start as usize >= self.data.len() {
                self.loop_start = None;
            }
        }
    }
}

/// Inverse of [`quantize_sample`]'s normalization, used to turn legacy DAC bytes
/// into an editable source (see [`Sample::ensure_source`]).
///
/// Level `n` in `0..=level_max` maps to `p = round(n * 65535 / level_max) -
/// 32768`, the middle of the i16 values that quantize back to `n`
/// (`quantize_sample` accepts `q = p + 32768` in `[65535*(2n-1)/(2max),
/// 65535*(2n+1)/(2max))` and `round(65535*n/max)` always falls inside). The round
/// trip is therefore exact: converting a legacy sample to a source does not
/// change a single exported byte. `n = 0` maps to `-32768` and `n = level_max`
/// to `32767`, so full scale is preserved. A zero `level_max` yields silence.
pub fn dequantize_levels(data: &[u8], level_max: u8) -> Vec<i16> {
    if level_max == 0 {
        return vec![0; data.len()];
    }
    const MID: i64 = 32768;
    const SPAN: i64 = 65535;
    let max = level_max as i64;
    data.iter()
        .map(|&n| {
            let n = (n as i64).min(max);
            let q = (SPAN * n + max / 2) / max; // round half up
            (q.min(SPAN) - MID).clamp(i16::MIN as i64, i16::MAX as i64) as i16
        })
        .collect()
}

/// Report an oversized sample for a target: the resolved byte count when it
/// exceeds the player's [`MAX_SAMPLE_LEN`], else `None`.
///
/// The sample editor and the export popup both show this, so the warning matches
/// what the exporter would actually truncate.
pub fn sample_size_warning(
    sample: &Sample,
    profile: &TargetProfile,
    target_rate: u32,
) -> Option<usize> {
    let len = resolved_sample_data(sample, profile, target_rate).len();
    (len > MAX_SAMPLE_LEN).then_some(len)
}

/// Resample a full-resolution mono source to `target_rate` and normalize it to
/// the target's per-channel DAC range (`0..=profile.per_channel_max`).
///
/// This is the PCM counterpart of [`quantize_wavetable`] and the single
/// quantizer used by **both** the 0x04 exporter and the audio preview
/// (decision 10), so what is heard equals what is exported. `target_rate` is the
/// DAC PCM tick rate the stored bytes will be stepped at (see
/// [`crate::engine::Timing::pcm_tick_rate`]: 5000 Hz for 0x04), shared by both
/// call sites so their bytes are identical.
///
/// **Resampling (source rate -> `target_rate`):** length-only, nearest-
/// neighbour, integer-only. The output has `out_len = samples.len() *
/// target_rate / rate_hz` (integer floor) samples; output index `o` reads source
/// index `i = o * samples.len() / out_len` (integer floor). When `target_rate ==
/// rate_hz` the length is unchanged and the mapping is the identity.
///
/// **Normalization (signed i16 -> `0..=max`):** the signed range
/// `-32768..=32767` maps linearly onto `0..=max` (round-half-up, integers:
/// `(2*q*max + span) / (2*span)` with `q = p + 32768`, `span = 65535`), clamped
/// to `0..=max`. By this convention a **silent** source (`p == 0`) maps to the
/// middle level `round(max/2)` (11 for max 21, 16 for max 31); `-32768 -> 0` and
/// `32767 -> max`. A mid-scale value for silence matches the DAC's centered
/// convention (cf. [`crate::engine::Engine::next_sample`], which maps DAC `0..63`
/// around 0.0).
///
/// *Guards:* an empty source, or a zero `rate_hz`/`target_rate`, yields an empty
/// vector; a zero `per_channel_max` yields `out_len` zeros.
pub fn quantize_sample(source: &SourcePcm, profile: &TargetProfile, target_rate: u32) -> Vec<u8> {
    let in_len = source.samples.len();
    if in_len == 0 || source.rate_hz == 0 || target_rate == 0 {
        return Vec::new();
    }
    let out_len = ((in_len as u64 * target_rate as u64) / source.rate_hz as u64) as usize;
    if out_len == 0 {
        return Vec::new();
    }
    let max = profile.per_channel_max as i64;
    if max <= 0 {
        return vec![0u8; out_len];
    }
    // -32768..=32767 -> q in 0..=65535; span = 65535 (max signed distance).
    const MID: i64 = 32768;
    const SPAN: i64 = 65535;
    let mut out = Vec::with_capacity(out_len);
    for o in 0..out_len {
        let s = o * in_len / out_len;
        let q = source.samples[s] as i64 + MID; // 0..=65535
        // round-half-up of q * max / SPAN, clamped to 0..=max.
        let scaled = (2 * q * max + SPAN) / (2 * SPAN);
        out.push(scaled.clamp(0, max) as u8);
    }
    out
}

/// Effective DAC bytes for a sample at export/preview time (decision 10).
///
/// When [`Sample::source`] is `Some`, the source is authoritative and the bytes
/// are derived with [`quantize_sample`] at `target_rate`; otherwise `data` is
/// authoritative (legacy/demo) and returned unchanged (no clone). Both the
/// exporters and the audio preview go through this so what is heard equals what
/// is exported.
pub fn resolved_sample_data<'a>(
    sample: &'a Sample,
    profile: &TargetProfile,
    target_rate: u32,
) -> std::borrow::Cow<'a, [u8]> {
    match &sample.source {
        Some(src) => std::borrow::Cow::Owned(quantize_sample(src, profile, target_rate)),
        None => std::borrow::Cow::Borrowed(&sample.data),
    }
}

/// Which flat list an instrument draws its waveform from, plus the index into
/// that list.
///
/// The exporters keep emitting one wavetable block per *used instrument*
/// (resolving this reference), so the TH3 byte layout is unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstrumentSource {
    /// Index into [`Song::wavetables`].
    Wavetable(usize),
    /// Index into [`Song::samples`].
    Sample(usize),
}

/// An instrument: a name, a reference to a wavetable or a sample, and a fixed
/// default volume.
///
/// `volume` is only a **default the editor applies when a note is entered**; it
/// never multiplies or gates the per-cell volume, so neither the preview nor the
/// exporter changes because of it.
#[derive(Clone, Debug)]
pub struct Instrument {
    pub name: String,
    pub source: InstrumentSource,
    /// Default volume applied on note entry (0..=15), editor-only.
    pub volume: u8,
}

/// Raw tables the 0x06 player consumes.
///
/// For an imported file the frequency table, PCM increments, volume rows,
/// pattern records and tempo events are copied verbatim, never re-derived from
/// this crate's canonical tables. A hand-authored 0x06 song has this field set
/// to `None`; the engine synthesizes canonical assets on the fly (built by
/// [`crate::engine::authored_v06_assets`]). The PCM bytes and wavetable blocks
/// live in [`Song::samples`] / [`Song::wavetables`]; this struct holds
/// everything that has no other home in the model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Th3V06Assets {
    /// 97 frequency counters, indexed by raw note (96 = pause/0).
    pub freq: [u16; crate::fx::FREQ_ENTRIES],
    /// 97 16.16 PCM increments, indexed by raw note.
    pub pcm_increments: [u32; crate::fx::FREQ_ENTRIES],
    /// 22-byte volume rows, indexed by the record's `volIdx`.
    pub volume_rows: Vec<[u8; crate::fx::VOLUME_ROW]>,
    /// Raw 6-byte records per channel and pattern (RLE **not** expanded).
    pub patterns: [Vec<Vec<crate::fx::Record>>; 3],
    /// Play length of each order, exactly as stored.
    pub play_lengths: Vec<u8>,
    /// Tempo events `(absolute_row, samples_per_row)`, exactly as stored.
    pub tempo: Vec<(u16, u16)>,
}

#[derive(Clone, Debug)]
pub struct Song {
    pub name: String,
    /// Free-text author/credit line. Stored in `.olt` (decision 16); never read
    /// by the exporters or the engine, so it has no effect on `.bin` output.
    pub author: String,
    pub target: Target,
    pub bpm: u16,
    /// Rows per beat for the tempo panel (decision 7). Stored in `.olt`; it does
    /// not change the frozen `samples_per_row` / export bytes yet.
    pub rows_per_beat: u16,
    /// How `samples_per_row` is derived (only affects the TH3 tempo table).
    pub tempo_mode: TempoMode,
    pub pattern_length: usize,
    /// Number of effect columns stored/shown per cell (`>= 1`, default 1). Only
    /// column 0 is exported and played; columns `>= 1` are storage/editor only
    /// (decision 3). Resize it with [`Song::set_effect_columns`].
    pub effect_columns: usize,
    pub instruments: Vec<Instrument>,
    /// Flat list of wavetables referenced by instruments.
    pub wavetables: Vec<Wavetable>,
    /// Flat list of PCM samples referenced by instruments.
    pub samples: Vec<Sample>,
    /// patterns[channel][pattern_index].
    pub patterns: Vec<Vec<Pattern>>,
    /// orders[order][channel] = pattern index (always 3 channels).
    pub orders: Vec<[u8; 3]>,
    /// Raw 0x06 tables for an imported file. `None` for every other target and
    /// for a hand-authored 0x06 song (the engine synthesizes canonical assets
    /// instead, keeping an imported file's tables verbatim when present).
    pub th3_v06: Option<Th3V06Assets>,
    /// Exact TH3 0x06 container bytes for an imported file, used by the offline
    /// 6809 renderer ([`crate::mc6809_player::Player::render_song`]).
    ///
    /// Populated by [`crate::import_th3::import`] and
    /// [`crate::import_th3::import_file`] for variant 0x06 only; `None` for
    /// every other target and for hand-authored 0x06 songs. This is **in-memory
    /// only** for `.olt` v1: the project saver drops it, so a reloaded project
    /// has `None` until the `.bin` is imported again.
    pub v06_raw: Option<Arc<[u8]>>,
}

impl Song {
    pub fn new(target: Target) -> Self {
        let mut wave = [0u8; WAVE_LEN];
        for w in wave.iter_mut().skip(WAVE_LEN / 2) {
            *w = WAVE_MAX;
        }
        Song {
            name: "untitled".into(),
            author: String::new(),
            target,
            bpm: 120,
            rows_per_beat: 4,
            tempo_mode: TempoMode::Legacy,
            pattern_length: 64,
            effect_columns: 1,
            instruments: vec![Instrument {
                name: "square".into(),
                source: InstrumentSource::Wavetable(0),
                volume: 15,
            }],
            wavetables: vec![Wavetable::standard("square", &wave)],
            samples: Vec::new(),
            patterns: vec![vec![Pattern::new(64)], vec![Pattern::new(64)], vec![Pattern::new(64)]],
            orders: vec![[0, 0, 0]],
            th3_v06: None,
            v06_raw: None,
        }
    }

    /// Resolve instrument `i`'s wavetable, if it references one.
    pub fn wavetable_of(&self, i: usize) -> Option<&Wavetable> {
        match self.instruments.get(i)?.source {
            InstrumentSource::Wavetable(idx) => self.wavetables.get(idx),
            InstrumentSource::Sample(_) => None,
        }
    }

    /// Resolve instrument `i`'s wavetable **index**, if it references one.
    ///
    /// The engine pre-quantizes every wavetable once (via [`quantize_wavetable`])
    /// and indexes that cache with this, instead of recomputing per DAC tick.
    pub fn wavetable_index_of(&self, i: usize) -> Option<usize> {
        match self.instruments.get(i)?.source {
            InstrumentSource::Wavetable(idx) => Some(idx),
            InstrumentSource::Sample(_) => None,
        }
    }

    /// Resolve instrument `i`'s PCM sample, if it references one.
    pub fn sample_of(&self, i: usize) -> Option<&Sample> {
        match self.instruments.get(i)?.source {
            InstrumentSource::Sample(idx) => self.samples.get(idx),
            InstrumentSource::Wavetable(_) => None,
        }
    }

    /// Resolve instrument `i`'s PCM sample **index**, if it references one.
    ///
    /// The engine pre-resolves every sample's effective DAC bytes once (via
    /// [`resolved_sample_data`]) and indexes that cache with this, instead of
    /// re-quantizing per PCM tick.
    pub fn sample_index_of(&self, i: usize) -> Option<usize> {
        match self.instruments.get(i)?.source {
            InstrumentSource::Sample(idx) => Some(idx),
            InstrumentSource::Wavetable(_) => None,
        }
    }

    /// True when instrument `i` is a wavetable instrument.
    pub fn is_wavetable_instrument(&self, i: usize) -> bool {
        matches!(
            self.instruments.get(i).map(|x| x.source),
            Some(InstrumentSource::Wavetable(_))
        )
    }

    /// True when instrument `i` is a PCM sample instrument.
    pub fn is_sample_instrument(&self, i: usize) -> bool {
        matches!(
            self.instruments.get(i).map(|x| x.source),
            Some(InstrumentSource::Sample(_))
        )
    }

    /// First **wavetable** instrument used on channel `ch`, walking the song in
    /// play order (orders, then rows): the instrumentation rule the 0x05
    /// exporter applies (`scan_v05`), because that player has one fixed
    /// instrument per channel and no instrument column.
    ///
    /// Sample instruments are skipped by construction: a target without a PCM
    /// channel cannot play them. `None` when the channel never references a
    /// wavetable instrument (or `ch` has no pattern bank).
    pub fn first_wavetable_instrument_on_channel(&self, ch: usize) -> Option<usize> {
        let patterns = self.patterns.get(ch)?;
        for order in &self.orders {
            let Some(&pidx) = order.get(ch) else { continue };
            let Some(pat) = patterns.get(pidx as usize) else { continue };
            for row in 0..self.pattern_length {
                let Some(cell) = pat.rows.get(row) else { continue };
                if let Some(i) = cell.instrument {
                    let i = i as usize;
                    if self.is_wavetable_instrument(i) {
                        return Some(i);
                    }
                }
            }
        }
        None
    }

    /// Count non-empty effects in columns `>= new_columns` across every stored
    /// cell — i.e. how many effects [`Song::set_effect_columns`] would drop if the
    /// effect-column count were reduced to `new_columns`. Pure: the song is not
    /// modified. `new_columns` is clamped to at least 1.
    pub fn effects_lost_if_reduced_to(&self, new_columns: usize) -> usize {
        let keep = new_columns.max(1);
        let mut lost = 0;
        for channel in &self.patterns {
            for pattern in channel {
                for row in &pattern.rows {
                    lost += row.effects.iter().skip(keep).filter(|e| e.is_some()).count();
                }
            }
        }
        lost
    }

    /// Resize every cell's effect slots to `columns` (clamped to at least 1) and
    /// store the new [`Song::effect_columns`]. Growing pads cells with empty
    /// (`None`) slots; shrinking truncates, dropping any effects in columns
    /// `>= columns`. Returns the number of non-empty effects that were dropped (0
    /// when growing or when the tail was already empty). Because reducing can lose
    /// data, check the count first with [`Song::effects_lost_if_reduced_to`] and
    /// only call this once the user has confirmed.
    pub fn set_effect_columns(&mut self, columns: usize) -> usize {
        let columns = columns.max(1);
        let lost = self.effects_lost_if_reduced_to(columns);
        self.effect_columns = columns;
        for channel in &mut self.patterns {
            for pattern in channel.iter_mut() {
                for row in pattern.rows.iter_mut() {
                    row.effects.resize(columns, None);
                }
            }
        }
        lost
    }

    /// Resolve which pattern channel `ch` plays at `order`, if in range and the
    /// referenced pattern actually exists. Returns `None` for a bad order,
    /// channel or pattern index, so callers never panic on edited indices.
    pub fn order_pattern(&self, order: usize, ch: usize) -> Option<usize> {
        let idx = *self.orders.get(order)?.get(ch)? as usize;
        if idx < self.patterns.get(ch)?.len() {
            Some(idx)
        } else {
            None
        }
    }

    /// Read-only access to a cell by (channel, pattern index, row), or `None`
    /// when any index is out of range. Keeps the editor free of panics.
    pub fn row(&self, ch: usize, pattern: usize, row: usize) -> Option<&Row> {
        self.patterns.get(ch)?.get(pattern)?.rows.get(row)
    }

    /// Mutable access to a cell by (channel, pattern index, row), or `None`.
    pub fn row_mut(&mut self, ch: usize, pattern: usize, row: usize) -> Option<&mut Row> {
        self.patterns.get_mut(ch)?.get_mut(pattern)?.rows.get_mut(row)
    }

    /// Resize every pattern (all channels) to `new_len` rows, preserving the
    /// rows that still fit and padding with empty rows when growing. Also stores
    /// the new [`Song::pattern_length`]. Returns the number of **non-empty** rows
    /// that were dropped because they fell past the new end (0 when growing).
    ///
    /// This keeps the invariant the reader/exporter rely on: every pattern has
    /// exactly `pattern_length` rows. Only editor rows are touched, so the TH3
    /// export bytes do not change. `new_len` is clamped to at least 1.
    pub fn set_pattern_length(&mut self, new_len: usize) -> usize {
        let new_len = new_len.max(1);
        let mut lost = 0;
        for channel in &mut self.patterns {
            for pattern in channel.iter_mut() {
                if pattern.rows.len() > new_len {
                    lost += pattern.rows[new_len..]
                        .iter()
                        .filter(|row| !row.is_empty())
                        .count();
                    pattern.rows.truncate(new_len);
                } else if pattern.rows.len() < new_len {
                    pattern.rows.resize(new_len, Row::default());
                }
            }
        }
        self.pattern_length = new_len;
        lost
    }

    /// Append one fresh pattern (all-empty, `pattern_length` rows) to **every**
    /// channel and return its new pattern index. Channels are first padded so the
    /// stored pattern lists stay rectangular (the shape the `.olt` reader and the
    /// exporters assume); existing data is never removed.
    pub fn add_pattern(&mut self) -> usize {
        let idx = self.patterns.iter().map(Vec::len).max().unwrap_or(0);
        for channel in &mut self.patterns {
            while channel.len() < idx {
                channel.push(Pattern::new(self.pattern_length));
            }
            channel.push(Pattern::new(self.pattern_length));
        }
        idx
    }

    /// Swap two orders (rows of `orders`), for the move-order-up/down commands.
    /// Returns `true` when both indices are in range and different; otherwise
    /// nothing changes and it returns `false`. An order cell is just a pattern
    /// index, so no pattern data moves (an order may still repeat another
    /// order's pattern).
    pub fn swap_orders(&mut self, a: usize, b: usize) -> bool {
        if a == b || a >= self.orders.len() || b >= self.orders.len() {
            return false;
        }
        self.orders.swap(a, b);
        true
    }

    /// Deep-clone the pattern `src` of channel `ch` into that channel's next
    /// **free** slot: the lowest pattern index of `ch` that no order references
    /// for `ch` and whose pattern is empty (all rows [`Row::is_empty`], e.g. a
    /// rectangular padding slot), skipping `src` itself. Unreferenced patterns
    /// that still hold data are never overwritten. When `ch`'s pool has no free
    /// slot a fresh rectangular slot is appended instead (every channel is
    /// padded with empty patterns so the pools stay rectangular), as long as
    /// the pools are below [`MAX_PATTERNS`]. Returns the index the copy landed
    /// in, or `None` when `ch`/`src` is out of range or the 256-pattern ceiling
    /// leaves no slot (then nothing is modified and the caller keeps its
    /// index). The copy is independent: editing it never touches the source
    /// pattern.
    pub fn clone_pattern_into(&mut self, ch: usize, src: usize) -> Option<usize> {
        let src_ok = self
            .patterns
            .get(ch)
            .map(|pool| src < pool.len())
            .unwrap_or(false);
        if !src_ok {
            return None;
        }
        let copy = self.patterns[ch][src].clone();
        if let Some(idx) = self.next_free_pattern_slot(ch, src) {
            self.patterns[ch][idx] = copy;
            return Some(idx);
        }
        let idx = self.patterns.iter().map(Vec::len).max().unwrap_or(0);
        if idx >= MAX_PATTERNS {
            return None;
        }
        for (c, channel) in self.patterns.iter_mut().enumerate() {
            while channel.len() < idx {
                channel.push(Pattern::new(self.pattern_length));
            }
            if c == ch {
                channel.push(copy.clone());
            } else {
                channel.push(Pattern::new(self.pattern_length));
            }
        }
        Some(idx)
    }

    /// Lowest pattern index in `ch`'s pool (within [`MAX_PATTERNS`]) that no
    /// order references for `ch` and whose pattern is empty, skipping `skip`
    /// (the clone source). Used by [`Song::clone_pattern_into`] so a deep clone
    /// reuses empty rectangular padding instead of growing the pools.
    fn next_free_pattern_slot(&self, ch: usize, skip: usize) -> Option<usize> {
        let pool = self.patterns.get(ch)?;
        let limit = pool.len().min(MAX_PATTERNS);
        (0..limit).find(|&idx| {
            idx != skip
                && pool[idx].is_empty()
                && !self
                    .orders
                    .iter()
                    .any(|o| o.get(ch).map(|&p| p as usize) == Some(idx))
        })
    }

    /// Insert an empty row at `row` in **every channel's** pattern referenced at
    /// `order`, shifting later rows down. The global pattern length is preserved:
    /// the row pushed past the end is dropped (its non-empty count is returned, 0
    /// when the tail was empty). `order`/`row` are bounds-checked (out-of-range is
    /// a no-op). Editor-only: it never resizes the song, so `.bin` bytes are only
    /// affected through the moved cell data.
    pub fn insert_row(&mut self, order: usize, row: usize) -> usize {
        let channels = self.patterns.len();
        let pattern_length = self.pattern_length;
        let mut lost = 0;
        for ch in 0..channels {
            let Some(idx) = self.order_pattern(order, ch) else {
                continue;
            };
            let Some(pattern) = self.patterns.get_mut(ch).and_then(|p| p.get_mut(idx)) else {
                continue;
            };
            let at = row.min(pattern.rows.len());
            pattern.rows.insert(at, Row::default());
            if pattern.rows.len() > pattern_length {
                if let Some(dropped) = pattern.rows.pop() {
                    if !dropped.is_empty() {
                        lost += 1;
                    }
                }
            }
        }
        lost
    }

    /// Delete the row at `row` in **every channel's** pattern referenced at
    /// `order`, shifting later rows up and padding an empty row at the end so the
    /// global pattern length is preserved. Returns the number of **non-empty**
    /// rows removed. `order`/`row` are bounds-checked (out-of-range is a no-op).
    pub fn delete_row(&mut self, order: usize, row: usize) -> usize {
        let channels = self.patterns.len();
        let pattern_length = self.pattern_length;
        let mut lost = 0;
        for ch in 0..channels {
            let Some(idx) = self.order_pattern(order, ch) else {
                continue;
            };
            let Some(pattern) = self.patterns.get_mut(ch).and_then(|p| p.get_mut(idx)) else {
                continue;
            };
            if row >= pattern.rows.len() {
                continue;
            }
            let removed = pattern.rows.remove(row);
            if !removed.is_empty() {
                lost += 1;
            }
            while pattern.rows.len() < pattern_length {
                pattern.rows.push(Row::default());
            }
        }
        lost
    }

    /// Instrument indices whose source references wavetable `index` (the *users*
    /// of a wavetable, for the delete confirmation). Pure.
    pub fn users_of_wavetable(&self, index: usize) -> Vec<usize> {
        let target = InstrumentSource::Wavetable(index);
        self.instruments
            .iter()
            .enumerate()
            .filter(|(_, ins)| ins.source == target)
            .map(|(i, _)| i)
            .collect()
    }

    /// Instrument indices whose source references sample `index`. Pure.
    pub fn users_of_sample(&self, index: usize) -> Vec<usize> {
        let target = InstrumentSource::Sample(index);
        self.instruments
            .iter()
            .enumerate()
            .filter(|(_, ins)| ins.source == target)
            .map(|(i, _)| i)
            .collect()
    }

    /// Number of cells (across every stored pattern) whose instrument is
    /// `Some(index)` — the users of an instrument, for the delete confirmation.
    /// Pure; `0` when `index` does not fit the `u8` cell field.
    pub fn cell_count_using_instrument(&self, index: usize) -> usize {
        let Ok(target) = u8::try_from(index) else {
            return 0;
        };
        self.patterns
            .iter()
            .flatten()
            .flat_map(|p| &p.rows)
            .filter(|row| row.instrument == Some(target))
            .count()
    }

    /// Remove instrument `index`, keeping cell references consistent: cells using
    /// the removed instrument are cleared (`None`) and cells pointing at a later
    /// instrument (index `> index`) are decremented. Returns how many cells used
    /// the removed instrument (its *users*). No-op when `index` is out of range.
    /// Editor-only; `.bin` bytes only change through the removed instrument data.
    pub fn remove_instrument(&mut self, index: usize) -> usize {
        if index >= self.instruments.len() {
            return 0;
        }
        let Ok(removed) = u8::try_from(index) else {
            return 0;
        };
        self.instruments.remove(index);
        let mut users = 0;
        for channel in &mut self.patterns {
            for pattern in channel.iter_mut() {
                for row in pattern.rows.iter_mut() {
                    if let Some(ins) = row.instrument {
                        if ins == removed {
                            row.instrument = None;
                            users += 1;
                        } else if ins > removed {
                            row.instrument = Some(ins - 1);
                        }
                    }
                }
            }
        }
        users
    }

    /// Remove wavetable `index`, keeping instrument sources consistent: source
    /// indices after `index` are decremented and an instrument that referenced the
    /// removed table is repointed to the table that slid into its place (the last
    /// table if `index` was last; index 0 when none remain, which resolves to
    /// "no wavetable" via [`Song::wavetable_of`]). Returns the instrument indices
    /// that used the removed table. No-op when `index` is out of range.
    pub fn remove_wavetable(&mut self, index: usize) -> Vec<usize> {
        if index >= self.wavetables.len() {
            return Vec::new();
        }
        let users = self.users_of_wavetable(index);
        self.wavetables.remove(index);
        let fallback = index.min(self.wavetables.len().saturating_sub(1));
        for ins in &mut self.instruments {
            if let InstrumentSource::Wavetable(k) = ins.source {
                let mapped = if k > index {
                    k - 1
                } else if k == index {
                    fallback
                } else {
                    k
                };
                ins.source = InstrumentSource::Wavetable(mapped);
            }
        }
        users
    }

    /// Remove sample `index` with the same reindexing rules as
    /// [`Song::remove_wavetable`]. Returns the instrument indices that used it.
    pub fn remove_sample(&mut self, index: usize) -> Vec<usize> {
        if index >= self.samples.len() {
            return Vec::new();
        }
        let users = self.users_of_sample(index);
        self.samples.remove(index);
        let fallback = index.min(self.samples.len().saturating_sub(1));
        for ins in &mut self.instruments {
            if let InstrumentSource::Sample(k) = ins.source {
                let mapped = if k > index {
                    k - 1
                } else if k == index {
                    fallback
                } else {
                    k
                };
                ins.source = InstrumentSource::Sample(mapped);
            }
        }
        users
    }

    /// Swap wavetables `a` and `b`, remapping every instrument whose source
    /// referenced one of them so it keeps resolving the same waveform (the list
    /// order is only an editor index). Adjacent swaps implement move up/down.
    /// Returns `false` for a no-op (`a == b`) or an out-of-range index, and then
    /// the song is untouched.
    pub fn swap_wavetables(&mut self, a: usize, b: usize) -> bool {
        if a == b || a >= self.wavetables.len() || b >= self.wavetables.len() {
            return false;
        }
        self.wavetables.swap(a, b);
        for ins in &mut self.instruments {
            if let InstrumentSource::Wavetable(k) = ins.source {
                ins.source = InstrumentSource::Wavetable(swap_index(k, a, b));
            }
        }
        true
    }

    /// Swap samples `a` and `b` with the same source remapping as
    /// [`Song::swap_wavetables`]. Returns `false` for a no-op or out-of-range.
    pub fn swap_samples(&mut self, a: usize, b: usize) -> bool {
        if a == b || a >= self.samples.len() || b >= self.samples.len() {
            return false;
        }
        self.samples.swap(a, b);
        for ins in &mut self.instruments {
            if let InstrumentSource::Sample(k) = ins.source {
                ins.source = InstrumentSource::Sample(swap_index(k, a, b));
            }
        }
        true
    }

    /// Swap instruments `a` and `b`, remapping every pattern cell that used one
    /// of them so it keeps playing the same instrument data (cells reference
    /// instruments by index, so reordering the list swaps the references).
    /// Returns `false` for a no-op or out-of-range index.
    pub fn swap_instruments(&mut self, a: usize, b: usize) -> bool {
        if a == b || a >= self.instruments.len() || b >= self.instruments.len() {
            return false;
        }
        self.instruments.swap(a, b);
        // Cells store the instrument index as a `u8`; anything past 255 cannot be
        // referenced there, so nothing to remap in that (unrealistic) case.
        let (Ok(ra), Ok(rb)) = (u8::try_from(a), u8::try_from(b)) else {
            return true;
        };
        for channel in &mut self.patterns {
            for pattern in channel.iter_mut() {
                for row in pattern.rows.iter_mut() {
                    row.instrument = match row.instrument {
                        Some(x) if x == ra => Some(rb),
                        Some(x) if x == rb => Some(ra),
                        other => other,
                    };
                }
            }
        }
        true
    }
}

/// Remap a single index for a swap of positions `a` and `b`: `a -> b`, `b -> a`,
/// everything else unchanged. Pure helper for the list reordering methods.
fn swap_index(k: usize, a: usize, b: usize) -> usize {
    if k == a {
        b
    } else if k == b {
        a
    } else {
        k
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_matches_legacy_helpers() {
        for t in [Target::Th3V03, Target::Th3V04, Target::Th3V05] {
            let p = t.profile();
            assert_eq!(p.channels, t.channel_count(), "channels must mirror channel_count()");
            assert_eq!(p.supports_volume, t.has_volume(), "volume flag must mirror has_volume()");
            assert_eq!(p.dac_bits, 6);
            assert_eq!(p.per_channel_max, WAVE_MAX);
            assert!(p.supports_effects);
            assert!(p.allowed_effects.contains(&EFFECT_BREAK));
            assert!(p.allowed_effects.contains(&EFFECT_BPM));
        }
    }

    #[test]
    fn profile_capability_flags_per_variant() {
        // 0x03 / 0x04: per-cell volume and instrument.
        for t in [Target::Th3V03, Target::Th3V04] {
            let p = t.profile();
            assert!(p.supports_volume);
            assert!(p.supports_instrument);
        }
        // 0x05: no volume column, instrument fixed per channel.
        let p = Target::Th3V05.profile();
        assert!(!p.supports_volume);
        assert!(!p.supports_instrument);
        // PCM distinction stays on the enum, not the profile.
        assert!(Target::Th3V04.has_pcm_channel());
        assert!(!Target::Th3V03.has_pcm_channel());
        assert!(!Target::Th3V05.has_pcm_channel());
    }

    #[test]
    fn new_song_wires_instrument_to_wavetable() {
        let song = Song::new(Target::Th3V03);
        assert_eq!(song.instruments.len(), 1);
        assert_eq!(song.wavetables.len(), 1);
        assert!(song.samples.is_empty());
        assert!(song.is_wavetable_instrument(0));
        assert!(!song.is_sample_instrument(0));
        assert!(song.wavetable_of(0).is_some());
        assert!(song.sample_of(0).is_none());
        // Unknown indices resolve to None rather than panicking.
        assert!(song.wavetable_of(9).is_none());
        assert!(song.sample_of(9).is_none());
    }

    #[test]
    fn first_wavetable_instrument_on_channel_follows_play_order() {
        let mut song = Song::new(Target::Th3V05);
        song.pattern_length = 4;
        song.patterns = vec![
            vec![Pattern::new(4), Pattern::new(4)],
            vec![Pattern::new(4)],
            vec![Pattern::new(4)],
        ];
        song.orders = vec![[1, 0, 0], [0, 0, 0]];
        song.samples.push(Sample {
            name: "s".into(),
            data: vec![1, 2, 3],
            source: None,
            loop_start: None,
        });
        // 1 = sample instrument, 2 = wavetable instrument.
        song.instruments.push(Instrument {
            name: "pcm".into(),
            source: InstrumentSource::Sample(0),
            volume: 15,
        });
        song.instruments.push(Instrument {
            name: "wave".into(),
            source: InstrumentSource::Wavetable(0),
            volume: 15,
        });
        // Order row 0 (played first) selects pattern 1 on ch0: only a sample
        // instrument and then the wave, so the sample is skipped and the wave wins.
        song.patterns[0][1].rows[0].instrument = Some(1);
        song.patterns[0][1].rows[1].instrument = Some(2);
        // Order row 1 (played later) selects pattern 0 on ch0: instrument 0, but
        // it comes after the wave, so play order decides.
        song.patterns[0][0].rows[0].instrument = Some(0);
        assert_eq!(song.first_wavetable_instrument_on_channel(0), Some(2));
        // Channel 1 never references an instrument; channel 2 likewise.
        assert_eq!(song.first_wavetable_instrument_on_channel(1), None);
        assert_eq!(song.first_wavetable_instrument_on_channel(2), None);
        // Out-of-range channels resolve to None instead of panicking.
        assert_eq!(song.first_wavetable_instrument_on_channel(9), None);

        // A channel whose only instrument is a sample has no fixed wave.
        let mut pcm_only = Song::new(Target::Th3V05);
        pcm_only.samples.push(Sample {
            name: "s".into(),
            data: vec![1, 2, 3],
            source: None,
            loop_start: None,
        });
        pcm_only.instruments.push(Instrument {
            name: "pcm".into(),
            source: InstrumentSource::Sample(0),
            volume: 15,
        });
        pcm_only.patterns[0][0].rows[0].instrument = Some(1);
        assert_eq!(pcm_only.first_wavetable_instrument_on_channel(0), None);
    }

    #[test]
    fn quantize_standard_wavetable_is_identity() {
        // A 256 x 21 table quantized for a 21-max target is returned verbatim.
        let points: Vec<u8> = (0..WAVE_LEN).map(|i| (i % 22) as u8).collect();
        let wave = Wavetable::standard("identity", &points);
        let out = quantize_wavetable(&wave, &Target::Th3V03.profile());
        assert_eq!(WAVE_LEN, 256);
        assert_eq!(wave.height as u8, WAVE_MAX);
        for (i, &p) in points.iter().enumerate() {
            assert_eq!(out[i], p, "identity broken at cell {i}");
        }
    }

    #[test]
    fn quantize_short_width_resamples_deterministically() {
        // 32 -> 256 nearest-neighbour repeats each point 256/32 = 8 times.
        let points: Vec<u16> = (0..32).map(|i| (i % 22) as u16).collect();
        let wave = Wavetable::new("short", 32, WAVE_MAX as u16, points.clone()).unwrap();
        let out = quantize_wavetable(&wave, &Target::Th3V03.profile());
        for o in 0..WAVE_LEN {
            assert_eq!(out[o], points[o / 8] as u8, "resample mismatch at cell {o}");
        }
    }

    #[test]
    fn quantize_rescales_height_within_range() {
        // Height 63 -> max 21: every value in 0..=21, endpoints preserved.
        let p63: Vec<u16> = (0..WAVE_LEN).map(|i| ((i * 63) / 255) as u16).collect();
        let w63 = Wavetable::new("h63", WAVE_LEN, 63, p63).unwrap();
        let out63 = quantize_wavetable(&w63, &Target::Th3V03.profile()); // max 21
        assert_eq!(out63[0], 0, "low endpoint must map to 0");
        assert_eq!(out63[WAVE_LEN - 1], WAVE_MAX, "high endpoint must reach max");
        assert!(out63.iter().all(|&v| v <= WAVE_MAX), "value above max 21");

        // Height 21 -> max 31: every value in 0..=31, endpoints preserved.
        let profile31 = TargetProfile {
            channels: 3,
            dac_bits: 6,
            per_channel_max: 31,
            supports_volume: true,
            supports_instrument: true,
            supports_effects: true,
            allowed_effects: &[],
            ticks_per_row: 1,
        };
        let p21: Vec<u16> = (0..WAVE_LEN).map(|i| ((i * 21) / 255) as u16).collect();
        let w21 = Wavetable::new("h21", WAVE_LEN, WAVE_MAX as u16, p21).unwrap();
        let out21 = quantize_wavetable(&w21, &profile31); // max 31
        assert_eq!(out21[0], 0, "low endpoint must map to 0");
        assert_eq!(out21[WAVE_LEN - 1], 31, "high endpoint must reach max 31");
        assert!(out21.iter().all(|&v| v <= 31), "value above max 31");
    }

    #[test]
    fn wavetable_constructor_validates_invariant() {
        // points.len() != width is rejected.
        assert!(Wavetable::new("bad", 4, 21, vec![0, 1, 2]).is_err());
        // A point above height is rejected.
        assert!(Wavetable::new("bad", 3, 21, vec![0, 22, 3]).is_err());
        // A valid table is accepted, with width == points.len().
        let ok = Wavetable::new("ok", 3, 21, vec![0, 21, 7]).unwrap();
        assert_eq!(ok.width, ok.points.len());
        assert_eq!(ok.width, 3);
    }

    // A `TargetProfile` with an arbitrary per-channel maximum, for exercising
    // `quantize_sample` at max levels other than the 21 used by the real targets.
    fn profile_max(max: u8) -> TargetProfile {
        TargetProfile {
            channels: 3,
            dac_bits: 6,
            per_channel_max: max,
            supports_volume: true,
            supports_instrument: true,
            supports_effects: true,
            allowed_effects: &[],
            ticks_per_row: 1,
        }
    }

    #[test]
    fn quantize_sample_silence_maps_to_middle() {
        // A silent source (all zero) maps to round(max/2): 11 for max 21, 16 for 31
        // (DAC-centered convention, matching the decaying-tone fixture center 10.5).
        let src = SourcePcm {
            rate_hz: 5000,
            samples: vec![0i16; 16],
        };
        let out21 = quantize_sample(&src, &Target::Th3V03.profile(), 5000);
        assert_eq!(out21.len(), 16);
        assert!(
            out21.iter().all(|&b| b == 11),
            "silence must map to 11 for max 21: {out21:?}"
        );
        let out31 = quantize_sample(&src, &profile_max(31), 5000);
        assert!(
            out31.iter().all(|&b| b == 16),
            "silence must map to 16 for max 31: {out31:?}"
        );
    }

    #[test]
    fn quantize_sample_endpoints_and_monotonic() {
        // Full signed extremes land on 0 and max; the ramp stays non-decreasing.
        let src = SourcePcm {
            rate_hz: 5000,
            samples: vec![i16::MIN, -1, 0, 1, i16::MAX],
        };
        let out = quantize_sample(&src, &Target::Th3V03.profile(), 5000);
        assert_eq!(out[0], 0, "i16::MIN must map to 0");
        assert_eq!(*out.last().unwrap(), WAVE_MAX, "i16::MAX must map to max");
        assert!(
            out.windows(2).all(|w| w[0] <= w[1]),
            "output must be monotonic non-decreasing: {out:?}"
        );
    }

    #[test]
    fn quantize_sample_within_range_and_deterministic() {
        // A full-scale ramp quantized at max 21 and max 31 stays in range and is
        // reproducible across calls.
        let samples: Vec<i16> = (0..64)
            .map(|i| ((i as f64 / 63.0) * 65535.0 - 32768.0).round() as i16)
            .collect();
        let src = SourcePcm { rate_hz: 5000, samples };
        for max in [21u8, 31u8] {
            let profile = profile_max(max);
            let a = quantize_sample(&src, &profile, 5000);
            let b = quantize_sample(&src, &profile, 5000);
            assert_eq!(a, b, "quantize_sample must be deterministic");
            assert!(a.iter().all(|&v| v <= max), "value above max {max}: {a:?}");
        }
    }

    #[test]
    fn quantize_sample_resamples_to_target_rate() {
        // 480 source samples @44100 -> @44100 identity (480), @22050 = 240,
        // @88200 = 960. Length is len * target_rate / rate_hz (integer floor).
        let samples: Vec<i16> = (0..480).map(|i| ((i as i32 - 240) * 120) as i16).collect();
        let src = SourcePcm { rate_hz: 44100, samples };
        let profile = Target::Th3V03.profile();
        assert_eq!(quantize_sample(&src, &profile, 44100).len(), 480);
        assert_eq!(quantize_sample(&src, &profile, 22050).len(), 240);
        assert_eq!(quantize_sample(&src, &profile, 88200).len(), 960);
    }

    #[test]
    fn quantize_sample_guards() {
        let profile = Target::Th3V03.profile();
        let empty = SourcePcm { rate_hz: 44100, samples: Vec::new() };
        assert!(quantize_sample(&empty, &profile, 5000).is_empty());
        let zero_rate = SourcePcm { rate_hz: 0, samples: vec![0, 1, 2] };
        assert!(quantize_sample(&zero_rate, &profile, 5000).is_empty());
        let src = SourcePcm { rate_hz: 44100, samples: vec![0, 1, 2] };
        assert!(quantize_sample(&src, &profile, 0).is_empty());
        // Down-resampling below one sample yields an empty vector.
        assert!(quantize_sample(&src, &profile, 5000).is_empty());
        // Zero per-channel max yields zeros of the resampled length.
        let native = SourcePcm { rate_hz: 5000, samples: vec![5, 6, 7] };
        assert_eq!(quantize_sample(&native, &profile_max(0), 5000), vec![0u8; 3]);
    }

    #[test]
    fn resolved_sample_data_prefers_source_then_data() {
        // None -> data is authoritative and returned unchanged.
        let data = vec![1u8, 2, 3, 21];
        let none = Sample {
            name: "d".into(),
            data: data.clone(),
            source: None,
            loop_start: None,
        };
        let resolved = resolved_sample_data(&none, &Target::Th3V03.profile(), 5000);
        assert_eq!(&resolved[..], &data[..]);

        // Some -> the source drives the output; stale `data` is ignored.
        let src = SourcePcm { rate_hz: 5000, samples: vec![i16::MAX; 3] };
        let some = Sample {
            name: "s".into(),
            data: vec![0, 0, 0],
            source: Some(src),
            loop_start: None,
        };
        let resolved = resolved_sample_data(&some, &Target::Th3V03.profile(), 5000);
        assert_eq!(
            &resolved[..],
            &[WAVE_MAX, WAVE_MAX, WAVE_MAX][..],
            "source must drive the output, not the stale data cache"
        );
    }

    #[test]
    fn row_effect_slots_and_primary_effect() {
        // A fresh row has no effect slots and reads empty in every column.
        let empty = Row::default();
        assert!(empty.effects.is_empty());
        assert_eq!(empty.primary_effect(), None);
        assert_eq!(empty.effect_at(3), None);

        // `with_effect` places a single effect in column 0.
        let row = Row::with_effect(EFFECT_BPM, 150);
        assert_eq!(row.effects.len(), 1);
        assert_eq!(row.primary_effect(), Some(Effect { kind: EFFECT_BPM, param: 150 }));
        assert_eq!(row.effect_at(1), None);

        // Setting a later column grows the vec and leaves earlier slots empty.
        let mut row = Row::default();
        row.set_effect(2, Some(Effect { kind: EFFECT_BREAK, param: 0 }));
        assert_eq!(row.effects.len(), 3);
        assert_eq!(row.effect_at(0), None);
        assert_eq!(row.effect_at(2), Some(Effect { kind: EFFECT_BREAK, param: 0 }));
        // Clearing a slot keeps it as an explicit empty column.
        row.set_effect(2, None);
        assert_eq!(row.effects.len(), 3);
        assert_eq!(row.effect_at(2), None);
    }

    #[test]
    fn effect_columns_grow_shrink_and_loss_count() {
        let mut song = Song::new(Target::Th3V03);
        assert_eq!(song.effect_columns, 1);
        song.pattern_length = 2;
        song.patterns = vec![
            vec![Pattern::new(2)],
            vec![Pattern::new(2)],
            vec![Pattern::new(2)],
        ];
        // A column-0 and a column-2 effect on channel 0 row 0.
        song.patterns[0][0].rows[0].set_effect(0, Some(Effect { kind: EFFECT_BPM, param: 130 }));
        song.patterns[0][0].rows[0].set_effect(2, Some(Effect { kind: EFFECT_BREAK, param: 0 }));

        // Growing to 3 pads every row; nothing is lost.
        assert_eq!(song.set_effect_columns(3), 0);
        assert_eq!(song.effect_columns, 3);
        assert!(song
            .patterns
            .iter()
            .flatten()
            .flat_map(|p| &p.rows)
            .all(|r| r.effects.len() == 3));

        // Reducing to 2 would drop the column-2 effect (reported, not yet applied).
        assert_eq!(song.effects_lost_if_reduced_to(2), 1);
        // The report is pure: the data is still there.
        assert_eq!(
            song.patterns[0][0].rows[0].effect_at(2),
            Some(Effect { kind: EFFECT_BREAK, param: 0 })
        );

        // Applying the shrink drops it and reports the same count.
        assert_eq!(song.set_effect_columns(2), 1);
        assert_eq!(song.effect_columns, 2);
        assert!(song
            .patterns
            .iter()
            .flatten()
            .flat_map(|p| &p.rows)
            .all(|r| r.effects.len() == 2));
        assert_eq!(song.patterns[0][0].rows[0].effect_at(2), None);
        // Column 0 survives.
        assert_eq!(
            song.patterns[0][0].rows[0].primary_effect(),
            Some(Effect { kind: EFFECT_BPM, param: 130 })
        );

        // Reducing to 1 now loses nothing (column 1 is empty).
        assert_eq!(song.effects_lost_if_reduced_to(1), 0);
        // The 1-column minimum is enforced: 0 clamps to 1.
        assert_eq!(song.set_effect_columns(0), 0);
        assert_eq!(song.effect_columns, 1);
    }

    #[test]
    fn row_is_empty_only_when_all_fields_empty() {
        let mut row = Row::default();
        assert!(row.is_empty());
        row.note = Some(36);
        assert!(!row.is_empty());
        row.note = None;
        row.effects.resize(2, None);
        assert!(row.is_empty());
        row.set_effect(1, Some(Effect { kind: EFFECT_BREAK, param: 0 }));
        assert!(!row.is_empty());
    }

    #[test]
    fn set_pattern_length_preserves_and_reports_loss() {
        let mut song = Song::new(Target::Th3V03); // 64 rows per pattern
        // Shrinking an empty song drops no data.
        assert_eq!(song.set_pattern_length(8), 0);
        assert_eq!(song.pattern_length, 8);
        assert!(song
            .patterns
            .iter()
            .flatten()
            .all(|p| p.rows.len() == 8));

        // Growing pads with empty rows and keeps existing data.
        song.patterns[0][0].rows[5].note = Some(40);
        assert_eq!(song.set_pattern_length(16), 0);
        assert_eq!(song.patterns[0][0].rows.len(), 16);
        assert_eq!(song.patterns[0][0].rows[5].note, Some(40));
        assert!(song.patterns[0][0].rows[15].is_empty());

        // A non-empty row past the new end is reported as lost on shrink.
        song.patterns[0][0].rows[9].instrument = Some(1);
        assert_eq!(song.set_pattern_length(8), 1);
        assert_eq!(song.pattern_length, 8);
        assert!(song.patterns.iter().flatten().all(|p| p.rows.len() == 8));
        // Row 5 survived the shrink.
        assert_eq!(song.patterns[0][0].rows[5].note, Some(40));

        // Below 1 is clamped to 1; the note at row 5 now falls past the end.
        assert_eq!(song.set_pattern_length(0), 1);
        assert_eq!(song.pattern_length, 1);
        assert!(song.patterns.iter().flatten().all(|p| p.rows.len() == 1));
    }

    #[test]
    fn set_pattern_length_grow_then_shrink_back_keeps_all_data() {
        // The reset to a single, final value must preserve every row that fits.
        // Growing appends empty rows; shrinking back to the original length only
        // drops the empty tail that growing added.
        let mut song = Song::new(Target::Th3V03); // 64 rows
        song.set_pattern_length(16);
        song.patterns[0][0].rows[4].note = Some(40);
        song.patterns[0][0].rows[8].note = Some(43);
        song.patterns[1][0].rows[15].note = Some(24);

        // Grow: rows are appended empty, existing data is untouched.
        assert_eq!(song.set_pattern_length(32), 0);
        assert_eq!(song.patterns[0][0].rows[4].note, Some(40));
        assert_eq!(song.patterns[0][0].rows[8].note, Some(43));
        assert_eq!(song.patterns[1][0].rows[15].note, Some(24));
        assert!(song.patterns[0][0].rows[31].is_empty());

        // Shrink back: only the appended (empty) tail is dropped, 0 rows lost.
        assert_eq!(song.set_pattern_length(16), 0);
        assert_eq!(song.patterns[0][0].rows[4].note, Some(40));
        assert_eq!(song.patterns[0][0].rows[8].note, Some(43));
        assert_eq!(song.patterns[1][0].rows[15].note, Some(24));
        assert!(song.patterns.iter().flatten().all(|p| p.rows.len() == 16));
    }

    #[test]
    fn set_pattern_length_intermediate_shrink_destroys_tail() {
        // Documents *why* the UI must commit only the final value: a shrink drops
        // the tail immediately, so a smaller intermediate value (e.g. typing "3"
        // on the way to "32") permanently loses the rows past it. The transport
        // `DragValue` therefore keeps a deferred buffer and resizes once on
        // release (see `OliTrackerApp::commit_pattern_length`).
        let mut song = Song::new(Target::Th3V03);
        song.set_pattern_length(16);
        song.patterns[0][0].rows[4].note = Some(40);
        song.patterns[0][0].rows[8].note = Some(43);

        // Intermediate shrink to 3 drops the non-empty rows at 4 and 8.
        assert_eq!(song.set_pattern_length(3), 2);
        // Growing back to 16 cannot recover them: they were truncated.
        assert_eq!(song.set_pattern_length(16), 0);
        assert_eq!(song.patterns[0][0].rows[4].note, None);
        assert_eq!(song.patterns[0][0].rows[8].note, None);
    }

    #[test]
    fn add_pattern_keeps_channels_rectangular() {
        let mut song = Song::new(Target::Th3V03);
        song.set_pattern_length(12);
        let before = song.patterns[0].len();
        let idx = song.add_pattern();
        assert_eq!(idx, before);
        for ch in 0..3 {
            assert_eq!(song.patterns[ch].len(), before + 1, "channel {ch}");
            assert_eq!(song.patterns[ch][idx].rows.len(), song.pattern_length);
            assert!(song.patterns[ch][idx].rows.iter().all(Row::is_empty));
        }
    }

    #[test]
    fn swap_orders_swaps_rows_and_refuses_out_of_range() {
        let mut song = Song::new(Target::Th3V03);
        song.orders = vec![[0, 1, 2], [3, 4, 5], [6, 7, 8]];
        assert!(song.swap_orders(0, 2));
        assert_eq!(song.orders, vec![[6, 7, 8], [3, 4, 5], [0, 1, 2]]);
        // A self-swap or an out-of-range index is a no-op that reports false.
        assert!(!song.swap_orders(1, 1));
        assert!(!song.swap_orders(0, 3));
        assert!(!song.swap_orders(3, 0));
        assert_eq!(song.orders, vec![[6, 7, 8], [3, 4, 5], [0, 1, 2]]);
    }

    #[test]
    fn clone_pattern_into_appends_when_no_free_slot_exists() {
        let mut song = Song::new(Target::Th3V03);
        song.set_pattern_length(4);
        song.patterns[1][0].rows[2].note = Some(42);
        let before = song.patterns[1].len();

        // Pattern 0 is referenced by order 0 on every channel and the pools hold
        // no other slot, so the clone has to append a new rectangular slot.
        let idx = song
            .clone_pattern_into(1, 0)
            .expect("pattern 0 exists on channel 1");
        assert_eq!(idx, before);
        // Every channel gets the new pool slot and stays rectangular.
        for ch in 0..3 {
            assert_eq!(song.patterns[ch].len(), before + 1, "channel {ch}");
            assert_eq!(song.patterns[ch][idx].rows.len(), song.pattern_length);
        }
        // The copy carries the source data; the other channels get empty patterns.
        assert_eq!(song.patterns[1][idx].rows[2].note, Some(42));
        assert!(song.patterns[0][idx].rows.iter().all(Row::is_empty));
        // Deep copy: editing the clone never touches the source.
        song.patterns[1][idx].rows[2].note = Some(60);
        assert_eq!(song.patterns[1][0].rows[2].note, Some(42));

        // Out-of-range channel or source is refused without touching the pools.
        assert_eq!(song.clone_pattern_into(9, 0), None);
        assert_eq!(song.clone_pattern_into(1, 99), None);
        assert_eq!(song.patterns[1].len(), before + 1);
    }

    #[test]
    fn clone_pattern_into_reuses_per_channel_free_slots() {
        let mut song = Song::new(Target::Th3V03);
        song.set_pattern_length(4);
        // Slot 0 is referenced, slot 1 is empty rectangular padding on every channel.
        song.add_pattern();
        song.patterns[1][0].rows[2].note = Some(42);

        // Channel 1's slot 1 is empty and unreferenced: the clone lands there and
        // the pools do not grow.
        let idx = song.clone_pattern_into(1, 0).expect("pattern 0 exists");
        assert_eq!(idx, 1);
        for ch in 0..3 {
            assert_eq!(song.patterns[ch].len(), 2, "channel {ch}: no new slot");
        }
        assert_eq!(song.patterns[1][1].rows[2].note, Some(42));
        assert!(song.patterns[0][1].rows.iter().all(Row::is_empty));
        // Deep copy: editing the clone never touches the source.
        song.patterns[1][1].rows[2].note = Some(60);
        assert_eq!(song.patterns[1][0].rows[2].note, Some(42));

        // A clone never lands on its own (empty, unreferenced) source: slot 1 is
        // still free and wins over the skipped source slot 2.
        song.add_pattern();
        assert_eq!(song.clone_pattern_into(0, 2), Some(1));
        assert_eq!(song.patterns[0].len(), 3);
    }

    #[test]
    fn clone_pattern_into_never_overwrites_unreferenced_non_empty_patterns() {
        let mut song = Song::new(Target::Th3V03);
        song.set_pattern_length(4);
        song.add_pattern(); // slot 1 is unreferenced on every channel...
        song.patterns[0][0].rows[1].note = Some(40);
        song.patterns[0][1].rows[0].note = Some(0x11); // ...but holds data on channel 0

        // Slot 1 is not free for channel 0, so the clone appends slot 2 instead of
        // overwriting the unreferenced pattern.
        assert_eq!(song.clone_pattern_into(0, 0), Some(2));
        assert_eq!(song.patterns[0].len(), 3);
        assert_eq!(song.patterns[0][1].rows[0].note, Some(0x11), "data kept");
        assert_eq!(song.patterns[0][2].rows[1].note, Some(40), "copy appended");
        // Channel 1's slot 1 is still empty padding, so it is reused.
        assert_eq!(song.clone_pattern_into(1, 0), Some(1));
        assert_eq!(song.patterns[1].len(), 3);
    }

    #[test]
    fn clone_pattern_into_respects_the_256_pattern_ceiling() {
        // Fill every slot up to the u8-addressable ceiling and reference each of
        // them, leaving no free slot.
        let mut song = Song::new(Target::Th3V03);
        song.set_pattern_length(1);
        for _ in 0..(MAX_PATTERNS - 1) {
            song.add_pattern();
        }
        assert_eq!(song.patterns[0].len(), MAX_PATTERNS);
        song.orders = (0..MAX_PATTERNS).map(|i| [i as u8; 3]).collect();
        song.patterns[0][0].rows[0].note = Some(41);

        // No free slot and nothing left to append: refused, nothing changes.
        assert_eq!(song.clone_pattern_into(0, 0), None);
        for ch in 0..3 {
            assert_eq!(song.patterns[ch].len(), MAX_PATTERNS, "channel {ch}");
        }
        assert_eq!(song.patterns[0][5].rows[0].note, None);

        // A slot that becomes unreferenced (and is still empty) can be reused
        // even at the ceiling: no append is needed.
        song.orders[5][0] = 0;
        assert_eq!(song.clone_pattern_into(0, 0), Some(5));
        assert_eq!(song.patterns[0][5].rows[0].note, Some(41));
        assert_eq!(song.patterns[0].len(), MAX_PATTERNS);

        // Slots past the ceiling are never used, even when the pools already hold
        // more patterns than a u8 order cell can address.
        let mut over = Song::new(Target::Th3V03);
        over.set_pattern_length(1);
        for _ in 0..(MAX_PATTERNS + 43) {
            over.add_pattern(); // 1 + 299 = 300 patterns, past the ceiling
        }
        assert_eq!(over.patterns[0].len(), MAX_PATTERNS + 44);
        over.orders = (0..MAX_PATTERNS).map(|i| [i as u8; 3]).collect();
        assert_eq!(over.clone_pattern_into(0, 0), None);
        assert_eq!(over.patterns[0].len(), MAX_PATTERNS + 44);
    }

    #[test]
    fn order_pattern_and_row_access_are_bounds_checked() {
        let mut song = Song::new(Target::Th3V03);
        assert_eq!(song.order_pattern(0, 0), Some(0));
        assert_eq!(song.order_pattern(9, 0), None);
        assert_eq!(song.order_pattern(0, 9), None);
        // Writing through row_mut is visible through row.
        song.row_mut(0, 0, 3).unwrap().note = Some(36);
        assert_eq!(song.row(0, 0, 3).unwrap().note, Some(36));
        assert!(song.row(0, 0, 999).is_none());
        assert!(song.row_mut(0, 99, 0).is_none());

        // An out-of-range pattern index referenced by an order resolves to None.
        song.orders[0][0] = 200;
        assert_eq!(song.order_pattern(0, 0), None);
    }

    #[test]
    fn insert_and_delete_row_shift_across_channels_keeping_length() {
        let mut song = Song::new(Target::Th3V03);
        song.set_pattern_length(4);
        for (r, n) in [(0usize, 10u8), (1, 20), (2, 30), (3, 40)] {
            song.patterns[0][0].rows[r].note = Some(n);
            song.patterns[1][0].rows[r].note = Some(n + 1); // channel 1 shifts too
        }

        // Insert at row 1: rows shift down; the last row of *each* channel falls
        // off the end (reported lost), and the length stays 4.
        let lost = song.insert_row(0, 1);
        assert_eq!(lost, 2, "both non-empty channel tails shifted off");
        assert_eq!(song.pattern_length, 4);
        assert_eq!(song.patterns[0][0].rows.len(), 4);
        assert_eq!(song.patterns[0][0].rows[0].note, Some(10));
        assert!(song.patterns[0][0].rows[1].is_empty());
        assert_eq!(song.patterns[0][0].rows[2].note, Some(20));
        assert_eq!(song.patterns[0][0].rows[3].note, Some(30));
        // Channel 1 shifted identically.
        assert!(song.patterns[1][0].rows[1].is_empty());
        assert_eq!(song.patterns[1][0].rows[2].note, Some(21));

        // Delete the inserted (empty) row: shift up, pad empty at the end, no loss.
        let lost = song.delete_row(0, 1);
        assert_eq!(lost, 0);
        assert_eq!(song.patterns[0][0].rows[0].note, Some(10));
        assert_eq!(song.patterns[0][0].rows[1].note, Some(20));
        assert_eq!(song.patterns[0][0].rows[2].note, Some(30));
        assert!(song.patterns[0][0].rows[3].is_empty());

        // Deleting a non-empty row across both channels reports both.
        let lost = song.delete_row(0, 0);
        assert_eq!(lost, 2);
        assert_eq!(song.patterns[0][0].rows[0].note, Some(20));
        assert_eq!(song.patterns[1][0].rows[0].note, Some(21));

        // Out-of-range order/row are no-ops (never panic).
        assert_eq!(song.insert_row(99, 0), 0);
        assert_eq!(song.delete_row(0, 999), 0);
    }

    fn square_points_vec() -> Vec<u8> {
        let mut w = [0u8; WAVE_LEN];
        for x in w.iter_mut().skip(WAVE_LEN / 2) {
            *x = WAVE_MAX;
        }
        w.to_vec()
    }

    #[test]
    fn users_and_remove_wavetable_reindex() {
        let mut song = Song::new(Target::Th3V03);
        // Two wavetables, two instruments: "i1" references wavetable 1.
        song.wavetables.push(Wavetable::standard("w1", &square_points_vec()));
        song.instruments.push(Instrument {
            name: "i1".into(),
            source: InstrumentSource::Wavetable(1),
            volume: 10,
        });
        assert_eq!(song.users_of_wavetable(0), vec![0]);
        assert_eq!(song.users_of_wavetable(1), vec![1]);
        assert!(song.users_of_sample(0).is_empty());

        // Remove wavetable 0: instrument 0 (used it) repoints to the surviving
        // table (fallback index 0), instrument 1 (used 1) is decremented to 0.
        let users = song.remove_wavetable(0);
        assert_eq!(users, vec![0]);
        assert_eq!(song.wavetables.len(), 1);
        assert_eq!(song.instruments[0].source, InstrumentSource::Wavetable(0));
        assert_eq!(song.instruments[1].source, InstrumentSource::Wavetable(0));

        // Out-of-range removal is a no-op.
        assert!(song.remove_wavetable(9).is_empty());
    }

    #[test]
    fn users_and_remove_instrument_reindexes_cells() {
        let mut song = Song::new(Target::Th3V03);
        song.set_pattern_length(2);
        let square = Wavetable::standard("w", &square_points_vec());
        for n in ["i1", "i2"] {
            song.instruments.push(Instrument {
                name: n.into(),
                source: InstrumentSource::Wavetable(0),
                volume: 10,
            });
        }
        // instruments: 0,1,2. Cell 0 uses ins 1 (to be removed), cell 1 uses ins 2.
        song.patterns[0][0].rows[0].instrument = Some(1);
        song.patterns[0][0].rows[1].instrument = Some(2);
        assert_eq!(song.cell_count_using_instrument(1), 1);
        assert_eq!(song.cell_count_using_instrument(2), 1);
        let _ = square; // keep the table alive for clarity

        let users = song.remove_instrument(1);
        assert_eq!(users, 1);
        assert_eq!(song.instruments.len(), 2);
        // Cell that used the removed instrument is cleared; the ins-2 cell shifts
        // down to 1 so it keeps pointing at the same instrument.
        assert_eq!(song.patterns[0][0].rows[0].instrument, None);
        assert_eq!(song.patterns[0][0].rows[1].instrument, Some(1));

        // Out-of-range removal is a no-op.
        assert_eq!(song.remove_instrument(99), 0);
    }

    #[test]
    fn swap_wavetables_remaps_instrument_sources() {
        let mut song = Song::new(Target::Th3V03);
        song.wavetables.push(Wavetable::standard("w1", &square_points_vec()));
        song.instruments.push(Instrument {
            name: "i1".into(),
            source: InstrumentSource::Wavetable(1),
            volume: 10,
        });
        // Swap 0 and 1: instrument 0 (used 0) -> 1, instrument 1 (used 1) -> 0.
        assert!(song.swap_wavetables(0, 1));
        assert_eq!(song.instruments[0].source, InstrumentSource::Wavetable(1));
        assert_eq!(song.instruments[1].source, InstrumentSource::Wavetable(0));
        // A source pointing elsewhere is untouched, and names follow the swap.
        assert_eq!(song.wavetables[0].name, "w1");
        // No-ops leave the song untouched and report false.
        assert!(!song.swap_wavetables(1, 1));
        assert!(!song.swap_wavetables(0, 9));
    }

    #[test]
    fn swap_samples_remaps_instrument_sources() {
        let mut song = Song::new(Target::Th3V03);
        for n in ["s0", "s1"] {
            song.samples.push(Sample {
                name: n.into(),
                data: vec![1, 2, 3],
                source: None,
                loop_start: None,
            });
        }
        song.instruments[0].source = InstrumentSource::Sample(0);
        assert!(song.swap_samples(0, 1));
        assert_eq!(song.instruments[0].source, InstrumentSource::Sample(1));
        assert_eq!(song.samples[0].name, "s1");
        assert!(!song.swap_samples(0, 0));
        assert!(!song.swap_samples(5, 6));
    }

    #[test]
    fn swap_instruments_remaps_pattern_cells() {
        let mut song = Song::new(Target::Th3V03);
        song.set_pattern_length(2);
        song.instruments.push(Instrument {
            name: "i1".into(),
            source: InstrumentSource::Wavetable(0),
            volume: 10,
        });
        // Cell 0 uses ins 0, cell 1 uses ins 1.
        song.patterns[0][0].rows[0].instrument = Some(0);
        song.patterns[0][0].rows[1].instrument = Some(1);
        assert!(song.swap_instruments(0, 1));
        // References are swapped so each cell keeps playing the same data.
        assert_eq!(song.patterns[0][0].rows[0].instrument, Some(1));
        assert_eq!(song.patterns[0][0].rows[1].instrument, Some(0));
        // Instrument data followed the swap.
        assert_eq!(song.instruments[0].name, "i1");
        assert!(!song.swap_instruments(0, 0));
        assert!(!song.swap_instruments(0, 9));
    }

    // --- Legacy -> source conversion / cache refresh (step 8f) --------------

    fn sample(data: &[u8], source: Option<SourcePcm>, loop_start: Option<u16>) -> Sample {
        Sample {
            name: "s".into(),
            data: data.to_vec(),
            source,
            loop_start,
        }
    }

    #[test]
    fn dequantize_round_trips_every_dac_level() {
        // Converting legacy bytes to a source must not change the exported bytes:
        // every level 0..=21 quantizes back to itself at the same rate.
        let profile = Target::Th3V04.profile();
        let max = profile.per_channel_max;
        let levels: Vec<u8> = (0..=max).collect();
        let source = SourcePcm {
            rate_hz: 5000,
            samples: dequantize_levels(&levels, max),
        };
        assert_eq!(quantize_sample(&source, &profile, 5000), levels);
        // Full scale maps to the signed extremes, so the source is not squashed.
        assert_eq!(source.samples[0], i16::MIN);
        assert_eq!(*source.samples.last().unwrap(), i16::MAX);
    }

    #[test]
    fn ensure_source_converts_legacy_data_without_changing_the_bytes() {
        let profile = Target::Th3V04.profile();
        let mut s = sample(&[0, 5, 11, 21, 3], None, None);
        assert!(s.ensure_source(5000, profile.per_channel_max), "converted");
        assert_eq!(s.source.as_ref().unwrap().rate_hz, 5000);
        assert_eq!(
            resolved_sample_data(&s, &profile, 5000).as_ref(),
            &[0, 5, 11, 21, 3],
            "the resolved bytes are unchanged by the conversion"
        );
        // A sample that already has a source is left alone.
        assert!(!s.ensure_source(1234, profile.per_channel_max));
        assert_eq!(s.source.as_ref().unwrap().rate_hz, 5000);
    }

    #[test]
    fn refresh_cache_derives_data_and_clamps_the_loop() {
        let profile = Target::Th3V04.profile();
        let mut s = sample(
            &[],
            Some(SourcePcm {
                rate_hz: 5000,
                samples: vec![i16::MIN, 0, i16::MAX, 0],
            }),
            Some(9),
        );
        s.refresh_cache(&profile, 5000);
        assert_eq!(s.data, vec![0, 11, 21, 11], "the cache follows the source");
        assert_eq!(s.loop_start, None, "a loop past the end is dropped");
        s.loop_start = Some(2);
        s.refresh_cache(&profile, 5000);
        assert_eq!(s.loop_start, Some(2), "a loop inside the sample is kept");
        s.source.as_mut().unwrap().samples.truncate(2);
        s.refresh_cache(&profile, 5000);
        assert_eq!(s.data.len(), 2);
        assert_eq!(s.loop_start, None, "a loop past the end is dropped");
        // A legacy sample keeps its authoritative data untouched.
        let mut legacy = sample(&[4, 5, 6], None, Some(1));
        legacy.refresh_cache(&profile, 5000);
        assert_eq!(legacy.data, vec![4, 5, 6]);
        assert_eq!(legacy.loop_start, Some(1));
    }

    #[test]
    fn sample_size_warning_reports_only_oversized_samples() {
        let profile = Target::Th3V04.profile();
        let small = sample(&[0; 8], None, None);
        assert_eq!(sample_size_warning(&small, &profile, 5000), None);
        let big = sample(&[0; MAX_SAMPLE_LEN + 1], None, None);
        assert_eq!(
            sample_size_warning(&big, &profile, 5000),
            Some(MAX_SAMPLE_LEN + 1),
            "one byte past the player budget is reported"
        );
        // Exactly at the budget is fine.
        let at_limit = sample(&[0; MAX_SAMPLE_LEN], None, None);
        assert_eq!(sample_size_warning(&at_limit, &profile, 5000), None);
    }
}
