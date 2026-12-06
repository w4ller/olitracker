//! Core song data model.

/// Maximum PCM sample length accepted by the Thomson players.
pub const MAX_SAMPLE_LEN: usize = 0xFFFF;
/// Wavetable length in bytes.
pub const WAVE_LEN: usize = 256;
/// Note index used for pause / note-off (freq table entry = 0).
pub const NOTE_PAUSE: u8 = 96;
/// DAC amplitude steps per channel: 3 channels * 21 = 63 = 6-bit DAC full scale.
pub const WAVE_MAX: u8 = 21;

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

#[derive(Clone, Debug)]
pub struct SampleData {
    /// Quantized to 0..=21 (DAC native), max [`MAX_SAMPLE_LEN`] bytes.
    pub data: Vec<u8>,
    /// Forward loop start, None = one-shot.
    pub loop_start: Option<u16>,
}

#[derive(Clone, Debug)]
pub enum InstrumentData {
    /// 256-byte wavetable, values 0..=21.
    Wavetable(Box<[u8; WAVE_LEN]>),
    Sample(SampleData),
}

#[derive(Clone, Debug)]
pub struct Instrument {
    pub name: String,
    pub data: InstrumentData,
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
                data: InstrumentData::Wavetable(Box::new(wave)),
            }],
            patterns: vec![vec![Pattern::new(64)], vec![Pattern::new(64)], vec![Pattern::new(64)]],
            orders: vec![[0, 0, 0]],
        }
    }
}
