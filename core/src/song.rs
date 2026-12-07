//! Core song data model.

/// Maximum PCM sample length accepted by the Thomson players.
pub const MAX_SAMPLE_LEN: usize = 0xFFFF;
/// Wavetable length in bytes.
pub const WAVE_LEN: usize = 256;
/// Note index used for pause / note-off (freq table entry = 0).
pub const NOTE_PAUSE: u8 = 96;
/// DAC amplitude steps per channel: 3 channels * 21 = 63 = 6-bit DAC full scale.
pub const WAVE_MAX: u8 = 21;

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
}

impl Target {
    pub fn channel_count(self) -> usize {
        3
    }
    pub fn has_volume(self) -> bool {
        !matches!(self, Target::Th3V05)
    }
    pub fn has_pcm_channel(self) -> bool {
        matches!(self, Target::Th3V04)
    }
    pub fn variant_id(self) -> u8 {
        match self {
            Target::Th3V03 => 0x03,
            Target::Th3V04 => 0x04,
            Target::Th3V05 => 0x05,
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
        let allowed_effects: &'static [u8] = &[EFFECT_BREAK, EFFECT_BPM];
        match self {
            // 0x03: 3 wavetable channels + volume + per-cell instruments.
            Target::Th3V03 => TargetProfile {
                channels: 3,
                dac_bits: 6,
                per_channel_max: WAVE_MAX,
                supports_volume: true,
                supports_instrument: true,
                supports_effects: true,
                allowed_effects,
            },
            // 0x04: 2 wavetable + 1 PCM channel; volume + per-cell instruments.
            Target::Th3V04 => TargetProfile {
                channels: 3,
                dac_bits: 6,
                per_channel_max: WAVE_MAX,
                supports_volume: true,
                supports_instrument: true,
                supports_effects: true,
                allowed_effects,
            },
            // 0x05: 3 wavetable channels, no volume column, one fixed instrument
            // per channel (not selectable per cell). Break/BPM are still honored
            // via the shared tempo table.
            Target::Th3V05 => TargetProfile {
                channels: 3,
                dac_bits: 6,
                per_channel_max: WAVE_MAX,
                supports_volume: false,
                supports_instrument: false,
                supports_effects: true,
                allowed_effects,
            },
        }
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

/// One pattern cell. `None` fields inherit the running state, like in Furnace.
#[derive(Clone, Copy, Default, Debug)]
pub struct Row {
    /// 0..=95 semitone, 96 = note off/pause, None = empty (inherit previous).
    pub note: Option<u8>,
    pub instrument: Option<u8>,
    /// 0..=15.
    pub volume: Option<u8>,
    pub effect: Option<u8>,
    pub effect_value: Option<u8>,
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

/// A PCM sample, already quantized to 0..=21 (DAC native). `loop_start = None`
/// is a one-shot sample. Instruments reference samples by index.
#[derive(Clone, Debug)]
pub struct Sample {
    pub name: String,
    /// Quantized to 0..=21 (DAC native), max [`MAX_SAMPLE_LEN`] bytes.
    pub data: Vec<u8>,
    /// Forward loop start, None = one-shot.
    pub loop_start: Option<u16>,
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

#[derive(Clone, Debug)]
pub struct Song {
    pub name: String,
    pub target: Target,
    pub bpm: u16,
    /// How `samples_per_row` is derived (only affects the TH3 tempo table).
    pub tempo_mode: TempoMode,
    pub pattern_length: usize,
    pub instruments: Vec<Instrument>,
    /// Flat list of wavetables referenced by instruments.
    pub wavetables: Vec<Wavetable>,
    /// Flat list of PCM samples referenced by instruments.
    pub samples: Vec<Sample>,
    /// patterns[channel][pattern_index].
    pub patterns: Vec<Vec<Pattern>>,
    /// orders[order][channel] = pattern index (always 3 channels).
    pub orders: Vec<[u8; 3]>,
}

impl Song {
    pub fn new(target: Target) -> Self {
        let mut wave = [0u8; WAVE_LEN];
        for w in wave.iter_mut().skip(WAVE_LEN / 2) {
            *w = WAVE_MAX;
        }
        Song {
            name: "untitled".into(),
            target,
            bpm: 120,
            tempo_mode: TempoMode::Legacy,
            pattern_length: 64,
            instruments: vec![Instrument {
                name: "square".into(),
                source: InstrumentSource::Wavetable(0),
                volume: 15,
            }],
            wavetables: vec![Wavetable::standard("square", &wave)],
            samples: Vec::new(),
            patterns: vec![vec![Pattern::new(64)], vec![Pattern::new(64)], vec![Pattern::new(64)]],
            orders: vec![[0, 0, 0]],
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
}
