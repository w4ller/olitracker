//! TH3 0x06 (experimental fx player) record decode and per-tick FX simulation.
//!
//! Ground truth: `olitracker3v_asm/main_pcm_loop_fx06.asm` and
//! `olitracker3v_asm/tools/emulate_fx06.js`. The JS tool executes the real 6809
//! `oliv3_ProcessTick` code and checks it, path by path, against the reference
//! model reproduced here (`refTick` / `refFineTable`). This module is the Rust
//! twin of that model and has no audio/host dependencies.
//!
//! * A pattern record is **6 bytes**: `(note, ins, vol, fx_type, fx_param,
//!   repeat)`; `repeat` is read last.
//! * [`FxState::load_wavetable`] / [`FxState::load_sample`] mirror
//!   `oliv3_NextRow`: they apply the keep (`0xFE`, and on channel 2 the legacy
//!   `0xFF`), the channel-2 OFF sentinel (`0x60`), the volume-only flag (bit 7
//!   of `vol`) and the `(0x00, 0x00) -> 0x03` ("no effect") rewrite.
//! * [`FxState::tick`] mirrors `oliv3_ProcessTick`, which runs six times per row
//!   and rewrites the 16-bit phase increment from a 6144-byte fine-pitch table.
//!
//! The fine table is built from the file's **own** 97-entry frequency table
//! (the player treats it as opaque). It is never derived from
//! [`crate::engine::freq_table`], which is deliberately unusable for 0x06.

/// Ticks per pattern row (`TICKS_PER_ROW` in the player).
pub const TICKS_PER_ROW: u8 = 6;
/// `oliv3_ProcessTick` cost on every path (isochronous; checked by
/// `tools/check_cycles_fx06.js`).
pub const PROCESS_TICK_CYCLES: u32 = 311;
/// "No effect" pair marker: `oliv3_NextRow` rewrites `(0x00, 0x00)` to this.
pub const FX_NONE: u8 = 0x03;
/// Wavetable-record note byte meaning "keep note/freq/phase/arp".
pub const NOTE_KEEP: u8 = 0xFE;
/// Legacy channel-2 wavetable keep (pre-0x06 exports).
pub const LEGACY_KEEP: u8 = 0xFF;
/// Channel-2 OFF sentinel (checked before the pause note).
pub const CH2_NOTE_OFF: u8 = 0x60;
/// Bit 7 of `insIdx` on channel 2: the index is a wavetable, not a sample.
pub const WAVETABLE_MARKER: u8 = 0x80;
/// Bit 7 of `volIdx`: re-point the volume base only (channels 0/1).
pub const VOLUME_ONLY_FLAG: u8 = 0x80;

/// Fine-pitch table base (`FINE_BASE`), note 0 fraction 0.
pub const FINE_BASE: u16 = 0x8000;
/// Bytes per semitone in the fine table (`FINE_STEP`): 32 entries * 2 bytes.
pub const FINE_STEP: u16 = 64;
/// Number of fine-table notes (0..95; note 96 is the pause slot).
pub const FINE_NOTES: usize = 96;
/// Last addressable slide position (`FINE_PMAX`): note 95, fraction 0.
pub const FINE_PMAX: u16 = FINE_BASE + 95 * FINE_STEP;
/// Fine-table entries (96 notes * 32 fractions).
pub const FINE_ENTRIES: usize = FINE_NOTES * 32;
/// Fixed frequency-table length of the 0x06 format (`N`).
pub const FREQ_ENTRIES: usize = 97;
/// 22-byte volume rows (`volIdx * 22`).
pub const VOLUME_ROW: usize = 22;

/// One 6-byte pattern record, exactly as stored (`repeat` last).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Record {
    pub note: u8,
    pub ins: u8,
    pub vol: u8,
    pub fx_type: u8,
    pub fx_param: u8,
    /// Extra logical rows this record covers (`runLength - 1`).
    pub repeat: u8,
}

impl Record {
    /// Parse a 6-byte record. Bytes past the slice read as 0.
    pub fn parse(bytes: &[u8]) -> Self {
        let b = |i: usize| bytes.get(i).copied().unwrap_or(0);
        Record {
            note: b(0),
            ins: b(1),
            vol: b(2),
            fx_type: b(3),
            fx_param: b(4),
            repeat: b(5),
        }
    }

    /// `(0x00, 0x00)` is stored as [`FX_NONE`] so the arpeggio stage never runs
    /// with a zero offset. Slide-with-zero-param (`0x01`/`0x02`, `0x00`) is
    /// kept as-is (the player keeps it too).
    pub fn normalized_fx(&self) -> (u8, u8) {
        if self.fx_type == 0x00 && self.fx_param == 0x00 {
            (FX_NONE, 0x00)
        } else {
            (self.fx_type, self.fx_param)
        }
    }

    /// Bit 7 of `volIdx`: volume-only row (channels 0/1).
    pub fn is_volume_only(&self) -> bool {
        self.vol & VOLUME_ONLY_FLAG != 0
    }

    /// Volume-row index the player uses: the raw byte, except that the
    /// volume-only path masks it with `0x0F`.
    pub fn volume_index(&self) -> u8 {
        if self.is_volume_only() {
            self.vol & 0x0F
        } else {
            self.vol
        }
    }
}

/// Build the player's 6144-byte fine table from the file's 97-entry frequency
/// table.
///
/// `entry[note*32 + fraction] = freq[note] + floor((freq[note+1]-freq[note]) *
/// fraction / 32)`, for notes `0..=95`. Note 95 is flat (`freq[96]` is the
/// PAUSE slot and is never an interpolation anchor); a non-increasing pair is
/// treated as flat (`diff = 0`), matching `refFineTable` in
/// `tools/emulate_fx06.js` and `oliv3_BuildFineTable` in the player.
pub fn build_fine_table(freq: &[u16; FREQ_ENTRIES]) -> Vec<u16> {
    let mut out = vec![0u16; FINE_ENTRIES];
    for n in 0..FINE_NOTES {
        let base = freq[n] as u32;
        let diff = if n != 95 && freq[n + 1] >= freq[n] {
            (freq[n + 1] - freq[n]) as u32
        } else {
            0
        };
        for f in 0..32u32 {
            out[n * 32 + f as usize] = (base + diff * f / 32) as u16;
        }
    }
    out
}

/// Fine-table address of a note's fraction-0 entry, saturated at [`FINE_PMAX`].
/// The PAUSE note (96) therefore behaves as note 95, exactly like the player.
pub fn note_base(note: u8) -> u16 {
    let raw = FINE_BASE as u32 + note as u32 * FINE_STEP as u32;
    raw.min(FINE_PMAX as u32) as u16
}

/// The 3-byte arpeggio offset table: `[0, min(param>>4, lim), min(param&0x0F,
/// lim)]` with `lim = max(0, 95 - note)`.
pub fn arp_offsets(note: u8, param: u8) -> [u8; 3] {
    let lim = 95u16.saturating_sub(note as u16) as u8;
    [0, (param >> 4).min(lim), (param & 0x0F).min(lim)]
}

/// What a decoded record tells the engine to do with the note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteAction {
    /// Trigger this note (0..=96; 96 is the pause slot on channels 0/1).
    New(u8),
    /// Keep the running note, frequency, phase and arpeggio phase.
    Keep,
    /// Silence the channel (channel 2's `0x60`, or an explicit OFF).
    Off,
}

/// Result of decoding one wavetable record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WavetableLoad {
    pub note: NoteAction,
    /// Wavetable index to load, when the record carries one (always present on
    /// a normal/keep record; `None` on a volume-only record, which ignores it).
    pub ins: Option<u8>,
    /// Volume-row index to load.
    pub volume: Option<u8>,
    /// The record re-pointed the volume only (bit 7 of `vol`).
    pub volume_only: bool,
}

/// Result of decoding one channel-2 PCM-sample record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SampleLoad {
    pub note: NoteAction,
    /// PCM sample index (channel 2 sample path).
    pub ins: Option<u8>,
    /// Volume-row index to load.
    pub volume: Option<u8>,
}

/// Per-channel FX state: the fields `oliv3_NextRow` seeds and
/// `oliv3_ProcessTick` updates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelFx {
    /// Base note index (0..=96); never the keep sentinel.
    pub note: u8,
    /// Fine-table address of the base note (`oliv3_noteBase*`).
    pub note_base: u16,
    /// Note-space slide position (`oliv3_slidePtr*`).
    pub slide_ptr: u16,
    /// `[0, param>>4, param&0x0F]`, clamped to `95 - note`.
    pub arp_off: [u8; 3],
    /// Arpeggio phase, `0 -> 1 -> 2 -> 0`.
    pub arp_phase: u8,
    /// Normalized effect id ([`FX_NONE`] for no effect).
    pub fx_type: u8,
    pub fx_param: u8,
    /// Current 16-bit phase increment.
    pub freq: u16,
}

impl Default for ChannelFx {
    fn default() -> Self {
        ChannelFx {
            note: 0,
            note_base: FINE_BASE,
            slide_ptr: FINE_BASE,
            arp_off: [0; 3],
            arp_phase: 0,
            fx_type: FX_NONE,
            fx_param: 0,
            freq: 0,
        }
    }
}

/// Snapshot of one channel after a tick, for equivalence tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tick {
    pub note: u8,
    pub slide_ptr: u16,
    pub arp_phase: u8,
    pub freq: u16,
}


/// The whole fx stage: the fine table plus the three channel states.
#[derive(Clone, Debug)]
pub struct FxState {
    fine: Vec<u16>,
    freq: [u16; FREQ_ENTRIES],
    pub channels: [ChannelFx; 3],
}

impl FxState {
    /// Build the fine table from the file's 97-entry frequency table.
    pub fn new(freq: &[u16; FREQ_ENTRIES]) -> Self {
        FxState {
            fine: build_fine_table(freq),
            freq: *freq,
            channels: [ChannelFx::default(); 3],
        }
    }

    /// The fine table (read-only), for tests and diagnostics.
    pub fn fine(&self) -> &[u16] {
        &self.fine
    }

    /// Fine-table value at a table address. Out-of-range/odd addresses read 0
    /// instead of panicking; the player's clamps make them unreachable.
    pub fn fine_at(&self, pos: u16) -> u16 {
        if pos < FINE_BASE || pos > FINE_PMAX || (pos - FINE_BASE) % 2 != 0 {
            return 0;
        }
        let idx = (pos - FINE_BASE) as usize / 2;
        self.fine.get(idx).copied().unwrap_or(0)
    }

    /// Initial phase increment of a raw note from the file's frequency table
    /// (note 96/pause is 0).
    pub fn initial_freq(&self, note: u8) -> u16 {
        self.freq.get(note as usize).copied().unwrap_or(0)
    }

    /// Decode a wavetable record into channel `ch`.
    ///
    /// `is_ch2` enables the channel-2-only rules: `0x60` is OFF (checked before
    /// the pause note) and `0xFF` is accepted as a legacy keep. On channels 0/1
    /// `0x60`/96 is the pause note and `0xFF` is not a keep sentinel.
    pub fn load_wavetable(&mut self, ch: usize, rec: &Record, is_ch2: bool) -> WavetableLoad {
        let ch = ch.min(2);
        let (fx_type, fx_param) = rec.normalized_fx();
        // The volume-only flag is a channels-0/1 concept: channel 2 uses the
        // whole byte as its volume-row index (the player has no flag branch
        // there).
        let volume_only = !is_ch2 && rec.is_volume_only();
        let volume = Some(if is_ch2 { rec.vol } else { rec.volume_index() });

        let action = if volume_only {
            // Re-point the volume only: no note/instrument/phase change. The
            // fx bytes and their arp-offset recomputation still apply.
            NoteAction::Keep
        } else if rec.note == NOTE_KEEP || (is_ch2 && rec.note == LEGACY_KEEP) {
            NoteAction::Keep
        } else if is_ch2 && rec.note == CH2_NOTE_OFF {
            NoteAction::Off
        } else {
            NoteAction::New(rec.note)
        };

        // The arpeggio offsets are clamped against the note that will be
        // sounding: the new one, or the one already playing for keep/vol-only.
        let base_note = match action {
            NoteAction::New(n) => n,
            _ => self.channels[ch].note,
        };
        let initial = self.initial_freq(base_note);

        let c = &mut self.channels[ch];
        c.fx_type = fx_type;
        c.fx_param = fx_param;
        match action {
            NoteAction::New(n) => {
                c.note = n;
                c.note_base = note_base(n);
                c.slide_ptr = c.note_base; // new note re-triggers the slide position
                c.freq = initial;
                c.arp_phase = 0;
            }
            NoteAction::Keep => {}
            NoteAction::Off => {
                c.fx_type = FX_NONE;
                c.freq = 0;
            }
        }
        // Only an arpeggio record (re)computes the 3-byte offset table.
        if c.fx_type == 0x00 {
            c.arp_off = arp_offsets(base_note, fx_param);
        }

        let ins = match action {
            NoteAction::New(_) | NoteAction::Keep if !volume_only => {
                Some(if is_ch2 { rec.ins & 0x7F } else { rec.ins })
            }
            _ => None,
        };
        WavetableLoad {
            note: action,
            ins,
            volume,
            volume_only,
        }
    }


    /// Decode a channel-2 PCM-sample record.
    ///
    /// `0xFF` continues (keep pitch/sample), `0x60` is OFF, `0..=95` triggers.
    /// The player forces the wavetable FX state to [`FX_NONE`] on this path, so
    /// the bytes are stored but have no audible effect.
    pub fn load_sample(&mut self, rec: &Record) -> SampleLoad {
        // Channel 2 has no volume-only flag: the byte is the volume-row index.
        let volume = Some(rec.vol);
        let action = match rec.note {
            LEGACY_KEEP => NoteAction::Keep,
            CH2_NOTE_OFF => NoteAction::Off,
            n => NoteAction::New(n),
        };
        let initial = match action {
            NoteAction::New(n) => self.initial_freq(n),
            _ => 0,
        };
        let c = &mut self.channels[2];
        c.fx_type = FX_NONE;
        c.fx_param = 0;
        match action {
            NoteAction::New(n) => {
                c.note = n.min(96);
                c.freq = initial;
            }
            NoteAction::Keep => {}
            NoteAction::Off => c.freq = 0,
        }
        SampleLoad {
            note: action,
            ins: Some(rec.ins & 0x7F),
            volume,
        }
    }

    /// Keep the running note but force the wavetable FX stage inert (channel 2
    /// when no wavetable note is live).
    pub fn force_none(&mut self, ch: usize) {
        let c = &mut self.channels[ch.min(2)];
        c.fx_type = FX_NONE;
        c.fx_param = 0;
    }

    /// Run one `oliv3_ProcessTick` for channel `ch` and return the snapshot.
    pub fn tick(&mut self, ch: usize) -> Tick {
        let c = &mut self.channels[ch.min(2)];
        let mut pos: Option<u16> = None;
        match c.fx_type {
            0x00 => {
                let off = c.arp_off[(c.arp_phase % 3) as usize] as u32;
                let raw = c.note_base as u32 + off * FINE_STEP as u32;
                pos = Some(raw.min(FINE_PMAX as u32) as u16);
                c.arp_phase = (c.arp_phase + 1) % 3;
            }
            0x01 => {
                let raw = c.slide_ptr as u32 + 2 * c.fx_param as u32;
                let p = raw.min(FINE_PMAX as u32) as u16;
                c.slide_ptr = p;
                pos = Some(p);
            }
            0x02 => {
                let raw = c.slide_ptr as i32 - 2 * c.fx_param as i32;
                let p = raw.max(FINE_BASE as i32) as u16;
                c.slide_ptr = p;
                pos = Some(p);
            }
            _ => {}
        }
        if let Some(p) = pos {
            // Read the table through the disjoint `fine` field: `c` already
            // holds a mutable borrow of `channels`.
            let idx = if p >= FINE_BASE && p <= FINE_PMAX && (p - FINE_BASE) % 2 == 0 {
                ((p - FINE_BASE) / 2) as usize
            } else {
                usize::MAX
            };
            c.freq = self.fine.get(idx).copied().unwrap_or(0);
        }
        Tick {
            note: c.note,
            slide_ptr: c.slide_ptr,
            arp_phase: c.arp_phase,
            freq: c.freq,
        }
    }

    /// Run one tick for every channel (0, 1 and the channel-2 wavetable block).
    pub fn tick_all(&mut self) -> [Tick; 3] {
        [self.tick(0), self.tick(1), self.tick(2)]
    }
}

