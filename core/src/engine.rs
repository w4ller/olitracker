//! 6-bit DAC synthesis engine, bit-faithful to the olitracker3v 6809 players.
//!
//! The players run a MainLoop that writes the DAC once every measured
//! `tick_cycles` CPU cycles (6809E @ 1 MHz). This engine reproduces the real DAC
//! tick clock (so pitch and tempo match the hardware) and applies zero-order
//! hold between ticks, exactly like the hardware. The separate, FROZEN `c_loop`
//! value only feeds the exporter's `samples_per_row` formula, which is kept
//! byte-identical to the original `th3.rs` output.

use std::sync::Arc;

use crate::freq;
use crate::fx::{
    CH2_NOTE_OFF, LEGACY_KEEP, NOTE_KEEP, VOLUME_ONLY_FLAG, WAVETABLE_MARKER,
};
use crate::song::{
    quantize_wavetable, resolved_sample_data, Song, Target, TempoMode, Th3V06Assets, EFFECT_BPM,
    EFFECT_BREAK, MAX_SAMPLE_LEN, NOTE_PAUSE, WAVE_LEN,
};
use crate::variant::VariantCycles;
use crate::volume::VOLUME_TABLE;

/// Per-variant timing profile. Two independent cycle numbers live here and must
/// never be conflated:
///
/// - `tick_cycles` / `tick_cycles_wave`: the *real* DAC tick clock measured on
///   the 6809 (cycles between two DAC writes). [`Engine::next_sample`] advances
///   its accumulator by these, so pitch and tempo match the hardware. Measured
///   from the asm6809 listings by `tools/cycle6809.py --loop <label>`
///   (see docs/PLAYER_TIMING.md).
/// - `c_loop` / `overhead` / `tempo_comp` / `use_floor`: the FROZEN exporter
///   formula inputs for [`Timing::samples_per_row`]. They were empirically tuned
///   so that `samples_per_row * tick_cycles ≈ row_cycles`, but they are NOT the
///   tick clock. Keeping them byte-identical keeps `th3.rs` output identical.
///
/// The values are intentional per variant; do NOT unify them.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// FROZEN tempo-formula divisor (do NOT change: keeps `samples_per_row` and
    /// thus the exported TH3 bytes identical).
    pub c_loop: f64,
    /// FROZEN fixed per-row overhead in cycles (tempo-formula input).
    pub overhead: f64,
    /// FROZEN empirical tempo compensation factor (tempo-formula input).
    pub tempo_comp: f64,
    /// FROZEN: true = floor(), false = round() the samples-per-row result.
    pub use_floor: bool,

    /// Measured DAC tick clock in CPU cycles. For 0x04 this is the PCM MainLoop.
    pub tick_cycles: f64,
    /// Measured DAC tick clock of the wavetable MainLoop (0x04 `MainLoopWave`).
    /// Equal to `tick_cycles` for 0x03/0x05, which have a single loop.
    pub tick_cycles_wave: f64,
    /// Measured `NextRow` cost, typical row (mean over the enumerated paths).
    /// During `NextRow` the DAC holds its value; this is metadata/audit only and
    /// never feeds `samples_per_row` (that would change the frozen export).
    pub row_overhead_cycles: f64,
    /// Measured `NextRow` worst-case path in cycles.
    pub row_overhead_worst_cycles: f64,

    /// Calibration multiplier on `tick_cycles`, used only by the effective-BPM
    /// model ([`Timing::effective_bpm`]) and [`TempoMode::Exact`]. Default 1.0.
    /// It never affects the FROZEN `samples_per_row`/export bytes. Override it
    /// only from a real-hardware measurement (see `tools/calibrate.py`).
    pub tick_tuning: f64,
    /// Calibration multiplier on `row_overhead_cycles` (same scope/limits).
    /// Default 1.0.
    pub overhead_tuning: f64,
}

impl Timing {
    pub fn for_target(target: Target) -> Self {
        Self::try_for_target(target).expect("every Target has a Timing")
    }

    /// [`Timing::for_target`] without the panic. Every target now has a row
    /// (authored 0x06 uses the canonical 0x04-compatible tempo formula); the
    /// `Option` is retained for call-site compatibility.
    pub fn try_for_target(target: Target) -> Option<Self> {
        // Measured constants (tick clock + NextRow cost) come from the generated
        // `variant::measured` module. Regenerate with `tools/gen_profiles.py`;
        // `--check` fails CI when the asm listings drift.
        let m = VariantCycles::for_target(target);

        // FROZEN exporter inputs, hand-written on purpose so the TH3 export
        // bytes stay identical. Never derive these from the measured values.
        // 0x06's authored tempo uses the 0x04 formula so an authored song and an
        // imported .bin at the same BPM sound identical.
        let (c_loop, overhead, tempo_comp, use_floor) = match target {
            Target::Th3V03 => (127.0, 382.0, 0.79, false),
            Target::Th3V04 => (200.0, 427.0, 1.0, true),
            Target::Th3V05 => (105.0, 300.0, 0.79, false),
            Target::Th3V06 => (200.0, 427.0, 1.0, true),
        };
        // Measured 0x06 NextRow cost is held by the dedicated row model in this
        // module (docs/PLAYER_TIMING.md §11), not by `measured::V06`; the
        // exporter-facing timing mirrors 0x04's row overhead.
        let (row_overhead_cycles, row_overhead_worst_cycles) = match target {
            Target::Th3V06 => (390.5, 653.0),
            _ => (m.row_overhead_cycles, m.row_overhead_worst_cycles),
        };

        Some(Timing {
            c_loop, overhead, tempo_comp, use_floor,
            tick_cycles: m.tick_cycles,
            tick_cycles_wave: m.tick_cycles_wave,
            row_overhead_cycles,
            row_overhead_worst_cycles,
            tick_tuning: 1.0, overhead_tuning: 1.0,
        })
    }

    /// Real DAC update rate in Hz (1 MHz / measured tick cycles). For 0x04 this
    /// reports the PCM loop; use [`Timing::tick_cycles_for`] for the exact clock.
    pub fn tick_rate(&self) -> f64 {
        1_000_000.0 / self.tick_cycles
    }

    /// Integer DAC tick rate in Hz of the PCM MainLoop (`1 MHz / tick_cycles`,
    /// rounded). This is the rate a stored PCM byte is stepped at on the root
    /// note, so it is the `target_rate` used to derive a sample's DAC bytes from
    /// its [`crate::song::SourcePcm`] in **both** export and preview
    /// ([`crate::song::quantize_sample`]), keeping heard == exported. 0x04
    /// measures 200-cycle ticks, so this is 5000 Hz.
    pub fn pcm_tick_rate(&self) -> u32 {
        (1_000_000.0 / self.tick_cycles).round() as u32
    }

    /// DAC tick clock (cycles) for a channel-2 mode. 0x03/0x05 have a single
    /// MainLoop (both fields equal); 0x04 uses the PCM clock (`MainLoop`) when
    /// channel 2 plays a sample, else the wavetable clock (`MainLoopWave`).
    pub fn tick_cycles_for(&self, ch2_pcm: bool) -> f64 {
        if ch2_pcm { self.tick_cycles } else { self.tick_cycles_wave }
    }

    /// Ticks (DAC updates) per pattern row at the given BPM, using the FROZEN
    /// [`TempoMode::Legacy`] formula (byte-identical to the released
    /// olitracker3v exporters). Kept as the ergonomic default entry point.
    pub fn samples_per_row(&self, bpm: u32) -> u32 {
        self.samples_per_row_mode(bpm, TempoMode::Legacy)
    }

    /// Ticks per pattern row at the given BPM in the requested [`TempoMode`].
    ///
    /// - [`TempoMode::Legacy`]: the FROZEN formula, byte-identical output.
    /// - [`TempoMode::Exact`]: `round((ideal_row_cycles - row_overhead) / tick)`,
    ///   so the player's real row time (`spr * tick + overhead`) matches the ideal
    ///   row duration. Opt-in; changes the exported tempo table.
    pub fn samples_per_row_mode(&self, bpm: u32, mode: TempoMode) -> u32 {
        let row_cycles = 60.0 * 1_000_000.0 / (bpm as f64 * 4.0);
        let raw = match mode {
            TempoMode::Legacy => ((row_cycles - self.overhead) / self.c_loop) * self.tempo_comp,
            TempoMode::Exact => {
                let tick = self.tick_cycles * self.tick_tuning;
                let over = self.row_overhead_cycles * self.overhead_tuning;
                (row_cycles - over) / tick
            }
        };
        let v = if mode == TempoMode::Exact {
            raw.round()
        } else if self.use_floor {
            raw.floor()
        } else {
            raw.round()
        };
        v.clamp(1.0, 65535.0) as u32
    }

    /// Player's **effective BPM**: the tempo the 6809 player actually produces
    /// for `samples_per_row` DAC ticks given the measured tick clock and the
    /// `NextRow` overhead. One row lasts
    ///
    /// ```text
    /// row_cycles = samples_per_row * tick_cycles + row_overhead_cycles
    /// ```
    ///
    /// and a beat is 4 rows, so `bpm = 60 / (4 * row_seconds) =
    /// 15_000_000 / row_cycles`. This is a *diagnostic* of the real player tempo
    /// and never feeds the exporter. `samples_per_row` must be the exact integer
    /// stored in the TH3 bin (see `th3::tempo_samples_per_row`).
    pub fn effective_bpm(&self, samples_per_row: u32) -> f64 {
        let tick = self.tick_cycles * self.tick_tuning;
        let over = self.row_overhead_cycles * self.overhead_tuning;
        let row_cycles = samples_per_row as f64 * tick + over;
        15_000_000.0 / row_cycles
    }

    /// [`Timing::effective_bpm`] for a song tempo, using the frozen
    /// `samples_per_row` value the exporter stores in the bin.
    pub fn effective_bpm_at(&self, bpm: u32) -> f64 {
        self.effective_bpm(self.samples_per_row(bpm))
    }
}

/// Frequency counter table for a target: the exact table both the [`Engine`] and
/// the preview voices ([`crate::preview`]) use, so an auditioned note has the
/// same pitch as a played one. For 0x06 this is the canonical table used by a
/// hand-authored song; an imported song keeps its own table in `Song::th3_v06`.
pub fn freq_table(target: Target) -> [u16; 97] {
    try_freq_table(target).expect("every Target has a canonical frequency table")
}

/// [`freq_table`] without the panic (kept as `Option` for call-site
/// compatibility). Every target has a canonical table; imported 0x06 songs use
/// their file table verbatim instead.
pub fn try_freq_table(target: Target) -> Option<[u16; 97]> {
    match target {
        Target::Th3V03 => Some(freq::generate_freq_table(freq::REF_NOTE, freq::REF_V03)),
        Target::Th3V04 => Some(freq::generate_freq_table(freq::REF_NOTE, freq::REF_V04)),
        Target::Th3V05 => Some(freq::generate_freq_table(freq::REF_NOTE, freq::REF_V05)),
        Target::Th3V06 => Some(freq::generate_freq_table(freq::REF_NOTE, freq::REF_V04)),
    }
}

/// Map a 6-bit DAC value (`0..=63`) to the centred `f32` the audio stream
/// carries: `0 -> -1.0`, `63 -> +1.0`. Used by both the song engine and the
/// preview mixer so everything shares one scale.
pub fn dac_to_sample(dac: u8) -> f32 {
    dac as f32 / 63.0 * 2.0 - 1.0
}

#[derive(Clone, Copy)]
struct Channel {
    /// 16-bit phase accumulator (wavetable channels).
    phase: u16,
    /// Frequency counter added each tick.
    freq: u16,
    instrument: usize,
    volume: u8,
    /// 16.16 fixed-point position (PCM channel).
    pcm_pos: u32,
    /// 16.16 increment (PCM channel).
    pcm_inc: u32,
}

impl Default for Channel {
    fn default() -> Self {
        Channel { phase: 0, freq: 0, instrument: 0, volume: 15, pcm_pos: 0, pcm_inc: 0 }
    }
}

/// One channel's playback state in the 0x06 engine.
#[derive(Clone, Copy, Debug)]
struct V06Channel {
    /// 16-bit wavetable phase (channels 0/1, and channel 2 in wavetable mode).
    phase: u16,
    /// 16.16 PCM phase (channel 2 in sample mode).
    pcm_pos: u32,
    /// 16.16 PCM increment (channel 2 in sample mode).
    pcm_inc: u32,
    /// Volume-row index (`volIdx`).
    vol_idx: u8,
    /// Wavetable/sample index selected by `insIdx`.
    ins: u8,
    /// True while channel 2 drives a wavetable (channels 0/1 always true).
    wavetable: bool,
    /// True while channel 2 is silent (OFF / one-shot exhausted).
    silent: bool,
}

impl Default for V06Channel {
    fn default() -> Self {
        V06Channel {
            phase: 0,
            pcm_pos: 0,
            pcm_inc: 0,
            vol_idx: 0,
            ins: 0,
            wavetable: false,
            silent: false,
        }
    }
}

// ---------------------------------------------------------------------------
// 0x06 measured row-timing model (docs/PLAYER_TIMING.md §9, §11).
//
// A 0x06 row is `spr` DAC writes (`spr * 200` cycles, the MainLoop) plus a CPU
// overhead that no DAC write covers: `oliv3_ComputeTicks`, the six
// `oliv3_ProcessTick` stages, the tick-boundary compares, the row-end tail and
// `oliv3_NextRow`. Those paths were measured from
// `target/asm/main_pcm_loop_fx06.lst` with `tools/cycle6809.py` and the
// cycle-accurate 6809 interpreter (`olitracker3v_asm/tools/emulate_fx06.js`).
//
// These constants live here, not in `variant::measured::V06`, because
// `cycle6809.py` cannot enumerate `oliv3_NextRow` for 0x06 (its path count
// exceeds the walker's step budget), so `gen_profiles.py` keeps that struct's
// `row_overhead_*` fields at 0.0. They are *measured*, never tuned to a capture
// (see the residual open item in docs/PLAYER_TIMING.md §11).
const V06_TICK_CYCLES: u32 = 200;

/// `oliv3_ComputeTicks` for the whole row (`spr / 6` = 99 iterations at 591).
const V06_ROW_COMPUTE_TICKS: u32 = 1906;
/// Six `oliv3_ProcessTick` stages, one per tick boundary.
const V06_ROW_PROCESS_TICKS: u32 = 6 * crate::fx::PROCESS_TICK_CYCLES;
/// Five ordinary tick boundaries, i.e. the compare/branch beyond `ProcessTick`.
const V06_ROW_TICK_BOUNDARY: u32 = 5 * 47;
/// Row-end tail (the sixth boundary run up to the `NextRow` call).
const V06_ROW_END_TAIL: u32 = 45;
/// Six tick dispatches (`JSR` to `ProcessTick` / branch, one per tick).
const V06_ROW_DISPATCH: u32 = 6 * 20;

/// Fixed per-row overhead, independent of the row's records.
const V06_ROW_FIXED_CYCLES: u32 = V06_ROW_COMPUTE_TICKS
    + V06_ROW_PROCESS_TICKS
    + V06_ROW_TICK_BOUNDARY
    + V06_ROW_END_TAIL
    + V06_ROW_DISPATCH;

/// `oliv3_NextRow` cost when every channel holds (no record decoded this row).
const V06_NEXTROW_HOLD_ALL: u32 = 98;
/// Extra `oliv3_NextRow` cost when channel 0 applies a wavetable record.
const V06_NEXTROW_DECODE_CH0: u32 = 148;
/// Extra `oliv3_NextRow` cost when channel 1 applies a wavetable note record.
const V06_NEXTROW_DECODE_CH1: u32 = 177;
/// Extra `oliv3_NextRow` cost when channel 2 applies a PCM sample record.
const V06_NEXTROW_DECODE_CH2_PCM: u32 = 279;

/// Playback state of the experimental 0x06 player.
///
/// It owns a copy of the imported [`Th3V06Assets`] and replays the raw 6-byte
/// RLE records (including `0xFE` keeps and volume-only rows). A row is divided
/// into six ticks (`ComputeTicks`: `spr / 6`, last tick gets the remainder), and
/// the [`crate::fx::FxState`] runs once per tick boundary, exactly like
/// `oliv3_TickBoundary` -> `oliv3_ProcessTick`.
struct V06Playback {
    assets: Th3V06Assets,
    fx: crate::fx::FxState,
    ch: [V06Channel; 3],
    /// Next raw record index per channel (its pattern is selected by the order).
    record_idx: [usize; 3],
    /// Hold rows left in the current record per channel.
    repeat_left: [u8; 3],
    order: usize,
    row: usize,
    /// Absolute played-row counter (`oliv3_currentRow`).
    abs_row: u32,
    tempo_idx: usize,
    spr: u16,
    tick_len: u16,
    last_tick_len: u16,
    tick_left: u16,
    tick: u8,
    /// The first row after a seek is seeded from the covering record.
    pending_seed: bool,
    started: bool,
    cur_order: usize,
    cur_row: usize,
    /// Modelled DAC cycles this row occupies on the 6809 (`spr * 200` plus the
    /// measured per-row overhead and this row's `NextRow` cost). Set on load.
    row_cycles: u32,
    /// Whether the audio clock charges `row_cycles`' overhead as a zero-order
    /// hold ("hardware exact", the default) or runs the raw `spr * 200` DAC loop
    /// ("clean preview"). Pitch and tick maths are identical; only the wall-clock
    /// pacing differs. Toggled through [`Engine::set_v06_hardware_timing`].
    hardware_timing: bool,
    /// Hold cycles still owed before the next DAC tick: the row's overhead being
    /// paid down as a **zero-order hold** (the DAC keeps its last value and no
    /// phase advances). Set by [`V06Playback::advance_tick`] at each of the six
    /// tick boundaries and drained by [`Engine::next_dac`].
    pending_hold: f64,
    /// Overhead this row charges at each of its six tick boundaries:
    /// `(row_cycles - spr * 200) / TICKS_PER_ROW`, or `0` in clean-preview mode.
    hold_per_boundary: f64,
    /// Order to repeat forever (`None` = normal order flow), set through
    /// [`Engine::set_loop_order`] ("play this order" audition). Playback state
    /// only: never song data and invisible to the exporters.
    loop_order: Option<usize>,
}

impl V06Playback {
    fn new(assets: Th3V06Assets, start_order: usize, start_row: usize) -> Self {
        let orders = assets.play_lengths.len().max(1);
        let order = start_order.min(orders.saturating_sub(1));
        let play = assets.play_lengths.get(order).copied().unwrap_or(1).max(1) as usize;
        let row = start_row.min(play.saturating_sub(1));
        let abs_row = assets
            .play_lengths
            .iter()
            .take(order)
            .map(|&p| p.max(1) as u32)
            .sum::<u32>()
            + row as u32;
        let fx = crate::fx::FxState::new(&assets.freq);
        let tempo_idx = {
            let mut idx = 0;
            for (i, &(r, _)) in assets.tempo.iter().enumerate() {
                if (r as u32) <= abs_row {
                    idx = i;
                } else {
                    break;
                }
            }
            idx
        };
        let spr = assets.tempo.get(tempo_idx).map(|e| e.1).unwrap_or(0);
        let mut p = V06Playback {
            assets,
            fx,
            ch: [V06Channel::default(); 3],
            record_idx: [0; 3],
            repeat_left: [0; 3],
            order,
            row,
            abs_row,
            tempo_idx,
            spr,
            tick_len: 1,
            last_tick_len: 1,
            tick_left: 0,
            tick: 0,
            pending_seed: true,
            started: false,
            cur_order: order,
            cur_row: row,
            row_cycles: 0,
            hardware_timing: true,
            pending_hold: 0.0,
            hold_per_boundary: 0.0,
            loop_order: None,
        };
        p.ch[0].wavetable = true;
        p.ch[1].wavetable = true;
        p
    }

    fn play_len(&self, order: usize) -> usize {
        self.assets.play_lengths.get(order).copied().unwrap_or(1).max(1) as usize
    }

    /// Apply one decoded record to a channel's playback state.
    fn apply_record(&mut self, ch: usize, rec: &crate::fx::Record) {
        if ch < 2 {
            let load = self.fx.load_wavetable(ch, rec, false);
            self.apply_wavetable(ch, load);
            return;
        }
        if rec.ins & crate::fx::WAVETABLE_MARKER != 0 {
            let load = self.fx.load_wavetable(2, rec, true);
            self.apply_wavetable(2, load);
            return;
        }
        let load = self.fx.load_sample(rec);
        self.ch[2].vol_idx = load.volume.unwrap_or(self.ch[2].vol_idx);
        self.ch[2].wavetable = false;
        match load.note {
            crate::fx::NoteAction::New(n) => {
                self.ch[2].silent = false;
                self.ch[2].ins = load.ins.unwrap_or(0);
                self.ch[2].pcm_inc =
                    self.assets.pcm_increments.get(n as usize).copied().unwrap_or(0);
                self.ch[2].pcm_pos = 0;
            }
            crate::fx::NoteAction::Keep => {}
            crate::fx::NoteAction::Off => {
                self.ch[2].silent = true;
                self.ch[2].pcm_inc = 0;
                self.ch[2].pcm_pos = 0;
            }
        }
    }

    fn apply_wavetable(&mut self, ch: usize, load: crate::fx::WavetableLoad) {
        self.ch[ch].vol_idx = load.volume.unwrap_or(self.ch[ch].vol_idx);
        match load.note {
            crate::fx::NoteAction::New(_) => {
                self.ch[ch].phase = 0;
                self.ch[ch].ins = load.ins.unwrap_or(self.ch[ch].ins);
                self.ch[ch].wavetable = true;
                self.ch[ch].silent = false;
            }
            crate::fx::NoteAction::Keep => {
                if let Some(ins) = load.ins {
                    self.ch[ch].ins = ins;
                }
                // A keep with no live wavetable note on channel 2 is ignored by
                // the player; keep its fx stage inert.
                if ch == 2 && !self.ch[2].wavetable {
                    self.fx.force_none(2);
                }
            }
            crate::fx::NoteAction::Off => {
                self.ch[ch].silent = true;
                self.ch[ch].wavetable = false;
            }
        }
    }


    /// Apply the next record on `ch`. Returns `true` when a record was decoded
    /// (and therefore charged its `NextRow` decode cost this row).
    fn decode_channel(&mut self, ch: usize, pidx: usize) -> bool {
        let rec = match self
            .assets
            .patterns
            .get(ch)
            .and_then(|p| p.get(pidx))
            .and_then(|r| r.get(self.record_idx[ch]))
        {
            Some(r) => *r,
            None => return false,
        };
        self.record_idx[ch] += 1;
        self.repeat_left[ch] = rec.repeat;
        self.apply_record(ch, &rec);
        true
    }

    /// Seed a channel from the record covering `target_row`, for a play-from-
    /// cursor start. Sets the record cursor and the remaining hold count.
    /// Returns `true` when a covering record was applied (a decode this row).
    fn seed_channel(&mut self, ch: usize, pidx: usize, target_row: usize) -> bool {
        let (covering, total) = {
            let Some(recs) = self.assets.patterns.get(ch).and_then(|p| p.get(pidx)) else {
                return false;
            };
            let mut covering: Option<(usize, u8, crate::fx::Record)> = None;
            let mut row = 0usize;
            for (idx, rec) in recs.iter().enumerate() {
                let span = rec.repeat as usize + 1;
                if target_row < row + span {
                    covering = Some((idx + 1, (row + span - 1 - target_row) as u8, *rec));
                    break;
                }
                row += span;
            }
            (covering, recs.len())
        };
        match covering {
            Some((idx, left, rec)) => {
                self.record_idx[ch] = idx;
                self.repeat_left[ch] = left;
                self.apply_record(ch, &rec);
                true
            }
            None => {
                self.record_idx[ch] = total;
                self.repeat_left[ch] = 0;
                false
            }
        }
    }

    /// Modelled CPU cycles this row occupies on the 6809: `spr` DAC writes (each
    /// a 200-cycle `MainLoop`) plus the measured per-row overhead no DAC write
    /// covers (docs/PLAYER_TIMING.md §9/§11). The fixed tick/ComputeTicks/row-end
    /// cost is constant; `oliv3_NextRow` is cheaper for a held channel and dearer
    /// for one that decodes a record, so it is charged per decoding channel.
    ///
    /// `decoded[ch]` says whether `ch` decoded a record this row. Channel 2 is a
    /// PCM sample unless its live record carried the wavetable marker; a
    /// channel-2 wavetable decode reuses channel 1's wavetable-decode increment
    /// (it was not measured separately - see the residual note in the docs).
    fn row_cycles_for(&self, decoded: [bool; 3]) -> u32 {
        let mut next_row = V06_NEXTROW_HOLD_ALL;
        if decoded[0] {
            next_row += V06_NEXTROW_DECODE_CH0;
        }
        if decoded[1] {
            next_row += V06_NEXTROW_DECODE_CH1;
        }
        if decoded[2] {
            next_row += if self.ch[2].wavetable {
                V06_NEXTROW_DECODE_CH1
            } else {
                V06_NEXTROW_DECODE_CH2_PCM
            };
        }
        self.spr as u32 * V06_TICK_CYCLES + V06_ROW_FIXED_CYCLES + next_row
    }

    /// Load the current row, run tick 0, and advance to the next row. Returns
    /// true when playback has run past the last order.
    fn next_row(&mut self, orders: &[[u8; 3]]) -> bool {
        if self.order >= orders.len() {
            return true;
        }
        if self.row >= self.play_len(self.order) {
            self.row = 0;
            // The "play this order" audition wraps back to the looped order
            // instead of advancing to the next one.
            if self.loop_order != Some(self.order) {
                self.order += 1;
                if self.order >= orders.len() {
                    return true;
                }
            }
        }
        self.cur_order = self.order;
        self.cur_row = self.row;
        while self.tempo_idx + 1 < self.assets.tempo.len()
            && self.assets.tempo[self.tempo_idx + 1].0 as u32 <= self.abs_row
        {
            self.tempo_idx += 1;
        }
        self.spr = self.assets.tempo.get(self.tempo_idx).map(|e| e.1).unwrap_or(0);
        let spr = self.spr as u32;
        let tick_len = (spr / 6).max(1);
        self.tick_len = tick_len.min(u16::MAX as u32) as u16;
        self.last_tick_len = ((spr % 6) + tick_len).min(u16::MAX as u32) as u16;

        let order = orders[self.order];
        let play_len = self.play_len(self.order);
        let mut decoded = [false; 3];
        for ch in 0..3 {
            let pidx = order[ch] as usize;
            if self.pending_seed {
                decoded[ch] = self.seed_channel(ch, pidx, self.row);
            } else if self.repeat_left[ch] > 0 {
                self.repeat_left[ch] -= 1;
            } else {
                decoded[ch] = self.decode_channel(ch, pidx);
            }
        }
        self.pending_seed = false;
        self.row_cycles = self.row_cycles_for(decoded);
        // Charge the modelled overhead at the six tick boundaries as a
        // zero-order hold (the CPU is not writing the DAC then). Clean preview
        // charges nothing, keeping the raw `spr * 200` DAC loop.
        let overhead = (self.row_cycles as i64 - (spr * V06_TICK_CYCLES) as i64).max(0);
        self.hold_per_boundary = if self.hardware_timing {
            overhead as f64 / crate::fx::TICKS_PER_ROW as f64
        } else {
            0.0
        };
        // Tick 0 of the new row.
        self.tick = 0;
        self.fx.tick(0);
        self.fx.tick(1);
        self.fx.tick(2);
        self.tick_left = self.tick_len;

        self.row += 1;
        self.abs_row += 1;
        if self.row >= play_len {
            self.row = 0;
            if self.loop_order != Some(self.order) {
                self.order += 1;
            }
            if self.order < orders.len() {
                self.record_idx = [0; 3];
                self.repeat_left = [0; 3];
            }
        }
        false
    }

    /// Advance the DAC tick clock after a sample was mixed. Loads the next row
    /// at the sixth tick boundary and returns true when playback has ended.
    fn advance_tick(&mut self, orders: &[[u8; 3]]) -> bool {
        if self.tick_left > 0 {
            self.tick_left -= 1;
        }
        if self.tick_left > 0 {
            return false;
        }
        self.tick += 1;
        // This row's overhead share becomes a zero-order hold before the next
        // DAC tick: the DAC keeps its value and the phase does not advance, so
        // the pitch stays at the 200-sample equivalent while the row grows to
        // `row_cycles` of wall-clock. The sixth boundary's hold delays the next
        // row's first sample, i.e. it is this row's tail.
        self.pending_hold += self.hold_per_boundary;
        if self.tick >= crate::fx::TICKS_PER_ROW {
            self.next_row(orders)
        } else {
            self.fx.tick(0);
            self.fx.tick(1);
            self.fx.tick(2);
            self.tick_left = if self.tick == crate::fx::TICKS_PER_ROW - 1 {
                self.last_tick_len
            } else {
                self.tick_len
            };
            false
        }
    }

    fn reset_to_start(&mut self) {
        self.order = 0;
        self.row = 0;
        self.abs_row = 0;
        self.tempo_idx = 0;
        self.spr = self.assets.tempo.first().map(|e| e.1).unwrap_or(0);
        self.record_idx = [0; 3];
        self.repeat_left = [0; 3];
        self.pending_seed = true;
        self.started = false;
        self.tick = 0;
        self.tick_left = 0;
        // A loop wrap discards any owed hold; the next row load recomputes the
        // per-boundary share from the (unchanged) tempo.
        self.pending_hold = 0.0;
        self.hold_per_boundary = 0.0;
    }
}

/// True when `row` of `order` carries a column-0 [`EFFECT_BREAK`] on any of the
/// 3 channels (the row [`effective_order_length`] truncates the order at).
/// The parameter is ignored (`0D05` == `0D00`) and extra effect columns are
/// storage/editor only, matching the exporter (decision 3). A missing pattern or
/// row never carries a break.
fn row_has_break(song: &Song, order: &[u8; 3], row: usize) -> bool {
    order.iter().enumerate().any(|(ch, &pidx)| {
        song.patterns
            .get(ch)
            .and_then(|patterns| patterns.get(pidx as usize))
            .and_then(|pat| pat.rows.get(row))
            .and_then(|cell| cell.primary_effect())
            .map(|e| e.kind)
            == Some(EFFECT_BREAK)
    })
}

/// Column-0 effect of channel 0 at `(pattern, row)` as `(kind, param)`, if any.
/// `0xF0` is honored only in this exact spot, like the exporter's
/// `build_tempo_table` and the players.
fn channel0_effect(song: &Song, pattern: u8, row: usize) -> Option<(u8, u8)> {
    song.patterns
        .get(0)
        .and_then(|patterns| patterns.get(pattern as usize))
        .and_then(|pat| pat.rows.get(row))
        .and_then(|cell| cell.primary_effect())
        .map(|e| (e.kind, e.param))
}

/// Effective number of rows an order plays, computed exactly like the exporters'
/// `playLength` (`th3::build_patterns`): the first row carrying [`EFFECT_BREAK`]
/// (`0x0D`) in the **first effect column** of any of the 3 channels ends the
/// order, so it lasts `break_row + 1` rows; without a break it is
/// `song.pattern_length` (at least 1).
fn effective_order_length(song: &Song, order: &[u8; 3]) -> usize {
    for row in 0..song.pattern_length {
        if row_has_break(song, order, row) {
            return row + 1;
        }
    }
    song.pattern_length.max(1)
}

/// Precompute the tempo map in absolute played-row space as `(absolute_row,
/// samples_per_row)` events, mirroring the players' tempo table and
/// `oliv3_CheckTempo` (decision 20).
///
/// One walk in play order over `order_lengths` (decision 19): each order lasts
/// its break-truncated length and a `0xF0` in column 0 of channel 0 with
/// parameter `1..=255` sets the tempo **from its own row on** (the players'
/// `oliv3_CheckTempo` runs at the top of `oliv3_NextRow` for the row about to be
/// loaded). The value is [`Timing::samples_per_row_mode`] with the song's
/// [`TempoMode`], the same integer the exporter writes into the tempo table.
/// The first event (row 0) is seeded with the song BPM; a `0xF0` on row 0
/// overwrites it, exactly like the exporter overwrites `table[0]`. The last
/// event is the **reset-on-wrap sentinel** at `total_rows`, carrying event 0's
/// tempo again: `oliv3_ResetTempo` resets `oliv3_currentRow` to 0 and re-arms
/// event 0 on song wrap.
///
/// `0x00`, channels 1/2 and columns `>= 1` are inert. A `0xF0` after the break
/// row is never walked (`order_lengths` truncates the order) and a `0xF0` **on**
/// the break row is skipped too (decision 20); the exporter's table may carry
/// that event — the difference is intentional.
fn build_tempo_events(song: &Song, timing: &Timing, order_lengths: &[usize]) -> Vec<(u32, u32)> {
    let initial = timing.samples_per_row_mode(song.bpm as u32, song.tempo_mode);
    let mut events: Vec<(u32, u32)> = vec![(0, initial)];
    let mut abs: u32 = 0;
    for (o, &order) in song.orders.iter().enumerate() {
        let len = order_lengths
            .get(o)
            .copied()
            .unwrap_or(song.pattern_length)
            .max(1);
        for row in 0..len {
            if row_has_break(song, &order, row) {
                continue;
            }
            if let Some((kind, param)) = channel0_effect(song, order[0], row) {
                if kind == EFFECT_BPM && param != 0 {
                    let at = abs.saturating_add(row as u32);
                    let spr = timing.samples_per_row_mode(param as u32, song.tempo_mode);
                    if events.last().map(|&(r, _)| r) == Some(at) {
                        events.last_mut().expect("the map always has event 0").1 = spr;
                    } else {
                        events.push((at, spr));
                    }
                }
            }
        }
        abs = abs.saturating_add(len as u32);
    }
    let first = events.first().map(|&(_, spr)| spr).unwrap_or(initial);
    events.push((abs, first));
    events
}

/// Resolve an authored song's instrument to a wavetable index.
///
/// A wavetable instrument resolves through [`Song::wavetable_index_of`]. Anything
/// else (a sample instrument, or an out-of-range instrument number) falls back
/// to the instrument number itself, clamped to the song's wavetable list so
/// playback stays audible instead of panicking or going silent.
fn authored_wavetable_index(song: &Song, ins: u8) -> u8 {
    let requested = song
        .wavetable_index_of(ins as usize)
        .unwrap_or(ins as usize);
    let count = song.wavetables.len();
    if count == 0 {
        0
    } else {
        requested.min(count - 1).min(u8::MAX as usize) as u8
    }
}

/// One sample entry in the PCM kit synthesized for an authored 0x06 song.
///
/// The layout mirrors the 0x04/0x06 sample directory: `offset` is the byte
/// offset into the packed sample-data block, `length` is the sample length in
/// bytes (capped at [`MAX_SAMPLE_LEN`]) and `loop_start` is the forward loop
/// start (`None` means one-shot, `0xFFFF` on disk). Offsets are byte-addressed
/// and contiguous, exactly like the exporter/importer and the 0x06 player
/// (`sampleBase2 = sampleDataPtr + offset`); there is no alignment padding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct V06KitEntry {
    pub offset: usize,
    pub length: usize,
    pub loop_start: Option<u16>,
}

/// The channel-2 PCM kit synthesized for a hand-authored 0x06 song.
///
/// Entries are packed in order of first use on channel 2 (an `usedInstruments`
/// style list, keyed by instrument, max 128). Each entry is derived from the
/// referenced [`crate::song::Sample`] through [`resolved_sample_data`] at the
/// 0x06 PCM tick rate (5000 Hz) and the target's 0..=21 DAC range, so an
/// authored kit has the same byte representation an importer would read back
/// from a 0x04/0x06 file. `instrument_kit[i]` is instrument `i`'s kit index
/// (`None` for wavetables, unused instruments and instruments whose sample is
/// missing).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct V06Kit {
    /// Quantized DAC bytes, one entry per used channel-2 sample instrument.
    pub samples: Vec<Vec<u8>>,
    /// Directory entries, one per kit sample (same order as `samples`).
    pub directory: Vec<V06KitEntry>,
    /// Kit index per instrument, aligned with `Song::instruments`.
    pub instrument_kit: Vec<Option<u8>>,
}

/// Add one channel-2 sample instrument to the kit packing list, in first-use
/// order. Wavetable instruments, out-of-range instruments, instruments without
/// a resolvable sample and everything past the 128-entry bit-7 limit are ignored.
fn add_v06_kit_instrument(song: &Song, ins: u8, order: &mut Vec<usize>, seen: &mut [bool]) {
    let i = ins as usize;
    if i >= seen.len() || seen[i] || order.len() >= 128 {
        return;
    }
    if song.is_sample_instrument(i) && song.sample_of(i).is_some() {
        seen[i] = true;
        order.push(i);
    }
}

/// Scan one channel-2 pattern for first-use kit order.
fn scan_v06_kit_pattern(
    song: &Song,
    pidx: usize,
    rows: usize,
    order: &mut Vec<usize>,
    seen: &mut [bool],
) {
    if let Some(pat) = song.patterns.get(2).and_then(|ps| ps.get(pidx)) {
        for row in pat.rows.iter().take(rows) {
            if let Some(ins) = row.instrument {
                add_v06_kit_instrument(song, ins, order, seen);
            }
        }
    }
}

/// Instruments used by channel 2, in first-use order: play order first (like
/// the 0x04 `usedInstruments` scan), then any remaining patterns so every
/// synthesized channel-2 record can still resolve a kit index.
fn authored_v06_kit_order(song: &Song) -> Vec<usize> {
    let mut order: Vec<usize> = Vec::new();
    let mut seen = vec![false; song.instruments.len()];
    let rows = song.pattern_length.max(1);
    for song_order in &song.orders {
        scan_v06_kit_pattern(song, song_order[2] as usize, rows, &mut order, &mut seen);
    }
    if let Some(patterns) = song.patterns.get(2) {
        for pidx in 0..patterns.len() {
            scan_v06_kit_pattern(song, pidx, rows, &mut order, &mut seen);
        }
    }
    order
}


/// Build the channel-2 PCM kit for a hand-authored 0x06 song.
///
/// Uses the same effective sample bytes as the 0x04 exporter/preview
/// ([`resolved_sample_data`]): a `SourcePcm` is resampled to the 0x06 PCM tick
/// rate (5000 Hz) and quantized to the target's 0..=21 DAC range; a legacy
/// sample (`source: None`) keeps its `data` verbatim. Lengths are truncated to
/// [`MAX_SAMPLE_LEN`], and a loop start that does not fit the final length is
/// normalized to one-shot like the importer does.
///
/// `loop_start` is still carried in the directory, but `V06Playback` does not
/// implement PCM loop wrap yet: an authored sample plays one-shot exactly like
/// an imported kit (a separate known gap, not grown into this path).
pub fn authored_v06_kit(song: &Song) -> V06Kit {
    let profile = Target::Th3V06.profile();
    let pcm_rate = Timing::for_target(Target::Th3V06).pcm_tick_rate();
    let order = authored_v06_kit_order(song);
    let mut instrument_kit = vec![None; song.instruments.len()];
    let mut samples = Vec::with_capacity(order.len());
    let mut directory = Vec::with_capacity(order.len());
    let mut offset = 0usize;
    for ins_idx in order {
        let Some(sample) = song.sample_of(ins_idx) else {
            continue;
        };
        let resolved = resolved_sample_data(sample, &profile, pcm_rate);
        let length = resolved.len().min(MAX_SAMPLE_LEN);
        let loop_start = sample
            .loop_start
            .filter(|&l| length >= 2 && (l as usize) < length);
        let kit_idx = samples.len();
        directory.push(V06KitEntry {
            offset,
            length,
            loop_start,
        });
        offset += length;
        samples.push(resolved[..length].to_vec());
        instrument_kit[ins_idx] = Some(kit_idx as u8);
    }
    V06Kit {
        samples,
        directory,
        instrument_kit,
    }
}

/// Channel-2 `ins` byte for an authored 0x06 record: the kit index for a sample
/// instrument (bit 7 clear), else the wavetable marker + index. A sample
/// instrument whose sample is missing/out of range keeps the old safe wavetable
/// fallback instead of going silent or panicking.
fn authored_v06_ch2_ins(song: &Song, kit: &V06Kit, ins: u8) -> u8 {
    if let Some(Some(kit_idx)) = kit.instrument_kit.get(ins as usize) {
        return *kit_idx;
    }
    WAVETABLE_MARKER | authored_wavetable_index(song, ins)
}


/// Build the raw 6-byte records for one channel's patterns.
///
/// Every row carries the running note/instrument/volume state; channel 2 uses
/// a PCM kit index (bit 7 clear) for sample instruments, the wavetable marker
/// (`0x80`) for wavetables and the `0x60`/`0xFF` note sentinels.
///
/// Effect memory follows the Furnace 0x06 exporter
/// (`thomsonBin2ch1pcmFx.cpp`, "Effect memory (Furnace-compatible 'continued
/// slides/arps')", decision 23): an explicit effect cell overwrites the
/// per-channel memory (an all-zero arpeggio clears it; the `0x0D` break is not
/// a pitch effect and leaves it untouched), and an empty effect cell keeps the
/// remembered pair, so an authored arpeggio or slide runs until it is cleared
/// or replaced. The remembered pair is written into every record and a held run
/// (`repeat`) re-applies the same pair on every held row, so a row with no
/// effect cell keeps playing it. While the channel has no real note (before the
/// first note of the pattern, or after a pause note) the memory stays pending
/// but the emitted pair is `(0, 0)`: an arpeggio on a paused channel would
/// rebuild a pitch from the stale frequency. Like note/ins/vol, the memory is
/// private to one pattern: patterns are shared by orders and the player decodes
/// records statelessly, so the bytes cannot depend on the preceding pattern.
/// Channel 2 uses the same rule although Furnace's exporter leaves ch2 per-row
/// ("this exporter has NOT been brought up to date"): the player applies fx
/// bytes on ch2 wavetable records, so authored ch2 arps/slides persist too.
///
/// Empty rows are folded into the preceding record's `repeat`: the held record
/// already carries the running fx pair, so folding cannot change its duration.
/// Explicit notes and break rows always open a new record, so retriggers still
/// trigger and the break row carries the running pair like any other row.
fn synthesize_v06_patterns(song: &Song, ch: usize, kit: &V06Kit) -> Vec<Vec<crate::fx::Record>> {
    let is_ch2 = ch == 2;
    let len = song.pattern_length.max(1);
    let patterns = song.patterns.get(ch);
    let count = patterns.map_or(0, Vec::len);
    let mut out = Vec::with_capacity(count);
    for pidx in 0..count {
        let pat = patterns.and_then(|ps| ps.get(pidx));
        let mut records: Vec<crate::fx::Record> = Vec::new();
        let mut cur_ins = if is_ch2 { WAVETABLE_MARKER } else { 0u8 };
        let mut cur_vol = 15u8;
        let mut note_active = false;
        // Running `(fxType, fxParam)`; `(0x00, 0x00)` means no effect.
        let mut fx_mem = (0x00u8, 0x00u8);
        for row in 0..len {
            let cell = pat
                .and_then(|p| p.rows.get(row))
                .cloned()
                .unwrap_or_default();
            let explicit_note = cell.note.is_some();
            let explicit_ins = cell.instrument.is_some();
            let has_volume = cell.volume.is_some();
            let effect = cell.primary_effect();
            if let Some(ins) = cell.instrument {
                cur_ins = if is_ch2 {
                    authored_v06_ch2_ins(song, kit, ins)
                } else {
                    authored_wavetable_index(song, ins)
                };
            }
            if let Some(v) = cell.volume {
                cur_vol = v.min(15);
            }
            let note_byte = if is_ch2 {
                match cell.note {
                    Some(n) if n < NOTE_PAUSE => n,
                    Some(_) => CH2_NOTE_OFF,
                    None => LEGACY_KEEP,
                }
            } else {
                match cell.note {
                    Some(n) => n.min(NOTE_PAUSE),
                    None => NOTE_KEEP,
                }
            };
            let ins_byte = cur_ins;
            // Effect memory (see the doc comment): an explicit cell overwrites
            // the memory unless it is the 0x0D break, which leaves the running
            // pair in place; an all-zero arpeggio clears it.
            if let Some(e) = effect {
                if e.kind != EFFECT_BREAK {
                    fx_mem = match e.kind {
                        0x00 if e.param != 0 => (0x00, e.param),
                        0x01 => (0x01, e.param),
                        0x02 => (0x02, e.param),
                        _ => (0x00, 0x00),
                    };
                }
            }
            // A real note is active on this row when the cell plays one or the
            // row still holds the last explicit note; a pause note or a
            // still-silent channel suppresses the emitted pair (memory pending).
            let row_active = match cell.note {
                Some(n) => n < NOTE_PAUSE,
                None => note_active,
            };
            let (fx_type, fx_param) = if row_active { fx_mem } else { (0x00, 0x00) };
            let volume_byte = if is_ch2 {
                cur_vol
            } else {
                let volume_only =
                    note_active && !explicit_note && !explicit_ins && has_volume;
                if volume_only {
                    VOLUME_ONLY_FLAG | (cur_vol & 0x0F)
                } else {
                    cur_vol
                }
            };
            let holdable = cell.note.is_none()
                && cell.instrument.is_none()
                && cell.volume.is_none()
                && effect.is_none();
            if holdable {
                if let Some(last) = records.last_mut() {
                    if last.repeat < u8::MAX {
                        last.repeat += 1;
                        continue;
                    }
                }
            }
            records.push(crate::fx::Record {
                note: note_byte,
                ins: ins_byte,
                vol: volume_byte,
                fx_type,
                fx_param,
                repeat: 0,
            });
            if let Some(n) = cell.note {
                note_active = n < NOTE_PAUSE;
            }
        }
        out.push(records);
    }
    out
}

/// Build canonical [`Th3V06Assets`] plus the channel-2 PCM kit for a
/// hand-authored 0x06 song.
///
/// Imported songs never use this path: [`Engine`] copies `Song::th3_v06`
/// verbatim when present. For an authored song every table is canonical:
/// the 0x06 frequency table (`REF_NOTE`, `REF_V04`), [`freq::pcm_increment`]
/// for notes `0..=95` with `0` at the pause slot, [`VOLUME_TABLE`] rows, raw
/// records built from the song patterns, order play lengths (with `0x0D`
/// truncation) and a tempo map from the canonical 0x04-compatible formula.
///
/// Channel 2 supports both wavetable and PCM sample instruments: a sample
/// instrument selects its kit index (bit 7 clear) from [`authored_v06_kit`],
/// a wavetable instrument sets [`WAVETABLE_MARKER`], and a sample instrument
/// whose sample is missing keeps the safe wavetable fallback.
///
/// `pub(crate)` so [`crate::th3_v06::serialize_v06`] packs the exact same
/// canonical assets and kit the preview engine uses (no second synthesis path).
pub(crate) fn authored_v06_bundle(song: &Song) -> (Th3V06Assets, V06Kit) {
    let kit = authored_v06_kit(song);
    let freq_table = freq::generate_freq_table(freq::REF_NOTE, freq::REF_V04);
    let mut pcm_increments = [0u32; crate::fx::FREQ_ENTRIES];
    for (n, slot) in pcm_increments.iter_mut().enumerate().take(96) {
        *slot = freq::pcm_increment(n as u8);
    }
    let order_lengths: Vec<usize> = song
        .orders
        .iter()
        .map(|order| effective_order_length(song, order))
        .collect();
    let play_lengths = order_lengths
        .iter()
        .map(|&len| len.clamp(1, u8::MAX as usize) as u8)
        .collect();
    let timing = Timing::for_target(Target::Th3V06);
    let tempo = build_tempo_events(song, &timing, &order_lengths)
        .into_iter()
        .map(|(row, spr)| {
            (
                row.min(u16::MAX as u32) as u16,
                spr.min(u16::MAX as u32) as u16,
            )
        })
        .collect();
    let assets = Th3V06Assets {
        freq: freq_table,
        pcm_increments,
        volume_rows: VOLUME_TABLE.to_vec(),
        patterns: [
            synthesize_v06_patterns(song, 0, &kit),
            synthesize_v06_patterns(song, 1, &kit),
            synthesize_v06_patterns(song, 2, &kit),
        ],
        play_lengths,
        tempo,
    };
    (assets, kit)
}

/// Build canonical [`Th3V06Assets`] for a hand-authored 0x06 song.
pub fn authored_v06_assets(song: &Song) -> Th3V06Assets {
    authored_v06_bundle(song).0
}

/// Playback engine. It owns a shared snapshot of the [`Song`] (`Arc`), so the
/// whole engine can be moved into an audio callback thread. Call
/// [`Engine::next_sample`] once per output frame.
pub struct Engine {
    song: Arc<Song>,
    /// Exporter-formula timing, available for every target (authored 0x06
    /// mirrors 0x04). `Option` retained for call-site compatibility.
    timing: Option<Timing>,
    /// Measured DAC clocks, available for every target (including 0x06).
    cycles: VariantCycles,
    host_rate: u32,
    freq_table: [u16; 97],
    /// Per-wavetable quantized 256-cell preview data, computed once via
    /// [`quantize_wavetable`] so preview equals export and the DAC tick loop stays
    /// allocation- and math-free. Indexed by wavetable index.
    wave_tables: Vec<[u8; WAVE_LEN]>,
    /// Per-sample effective DAC bytes, resolved once via [`resolved_sample_data`]
    /// (source quantized at the PCM tick rate, or `data` verbatim) so preview
    /// equals export and the tick loop has no per-tick math/allocation. Indexed by
    /// sample index, except on an authored 0x06 song where it is indexed by the
    /// synthesized channel-2 kit index.
    samples: Vec<Vec<u8>>,
    channels: [Channel; 3],
    order: usize,
    row: usize,
    /// Effective length of every order in `song.orders`, computed once at
    /// construction like the exporters' `playLength` (see
    /// [`effective_order_length`]): a `0x0D` break ends its order after the break
    /// row, so the wrap in `next_row` jumps to the next order, row 0.
    order_lengths: Vec<usize>,
    /// Absolute played-row index of row 0 of every order: the prefix sums of
    /// [`Self::order_lengths`]. Maps an `(order, row)` position to the absolute
    /// row space of [`Self::tempo_events`].
    order_starts: Vec<u32>,
    /// Tempo map precomputed once at construction with one walk in play order
    /// over [`Self::order_lengths`] (see [`build_tempo_events`], decision 20):
    /// `(absolute_row, samples_per_row)` events, row 0 first and the
    /// reset-on-wrap sentinel last. `next_row` only looks the loaded row up, so
    /// a `0xF0` applies from its own row, persists across orders and resets on
    /// wrap like `oliv3_CheckTempo`/`oliv3_ResetTempo`.
    tempo_events: Vec<(u32, u32)>,
    row_ticks_left: u32,
    cycle_acc: f64,
    dac: u8,
    finished: bool,
    /// When true, playback wraps to order 0 instead of finishing.
    loop_playback: bool,
    /// When `Some(order)`, the last row of `order` wraps back to `(order, 0)`
    /// instead of advancing to the next order: the "play this order" audition
    /// set by [`Engine::set_loop_order`].
    ///
    /// This is **playback state, never song data**, exactly like
    /// [`Self::loop_playback`] and `muted`: it is not part of [`Song`], not saved
    /// in a `.olt`, not undoable and invisible to the exporters (they take a
    /// `Song` and never see an [`Engine`]), so exports stay byte-identical. It
    /// only chooses the next order to load — the row clock, the tick loop and
    /// `Timing` are untouched. `None` (the default) is the normal order flow.
    loop_order: Option<usize>,
    /// Order/row of the pattern row currently sounding, for the UI playhead.
    /// `order`/`row` above are the *next* row to load (advanced in `next_row`),
    /// so the editor-facing position is tracked separately.
    cur_order: usize,
    cur_row: usize,
    /// Per-channel output mute (`true` = the channel is left out of the mix).
    ///
    /// This is **playback state, never song data**: it is not part of [`Song`],
    /// not saved in a `.olt`, not undoable and invisible to the exporters (they
    /// take a `Song` and never see an [`Engine`]), so a muted export is
    /// byte-identical. It only removes the channel's contribution in
    /// [`Engine::tick`]: the channel's phase/PCM position, instrument, volume and
    /// the row/order clock keep running untouched, so muting never changes
    /// timing, tempo effects (0xF0 on channel 0), breaks or loops — and unmuting
    /// mid-playback resumes exactly where an unmuted run would be.
    muted: [bool; 3],
    /// The experimental 0x06 player: imported tables when present, otherwise
    /// the canonical assets synthesized for a hand-authored song.
    v06: Option<V06Playback>,
}

impl Engine {
    /// `song` is taken by `Arc` so the engine can be moved into an audio
    /// callback; `loop_playback` wraps to order 0 at the end of the last order
    /// instead of stopping.
    pub fn new(song: Arc<Song>, host_rate: u32, loop_playback: bool) -> Self {
        Self::with_start(song, host_rate, loop_playback, 0, 0)
    }

    /// Like [`Engine::new`] but begins playback at `(start_order, start_row)`
    /// instead of `(0, 0)`, for "play from cursor" / "play from order start".
    /// The initial `loop_order` is `None`; [`Engine::set_loop_order`] switches
    /// the order flow to repeat one order.
    ///
    /// The start position is clamped into range (an out-of-range order/row falls
    /// back to the first order/row) so an edited song can never index out of
    /// bounds. A `0x0D` pattern break shortens its order (see
    /// [`effective_order_length`]), so the row also clamps to the rows that order
    /// actually plays. Playback starts at exactly that cell: previous rows are
    /// **not** scanned/replayed, matching a tracker's "from here" audition. This
    /// only sets the engine's initial cursor; it does not touch the song, the
    /// exporters or the TH3 byte layout, so committed `.bin`/snapshots are
    /// unchanged.
    pub fn with_start(
        song: Arc<Song>,
        host_rate: u32,
        loop_playback: bool,
        start_order: usize,
        start_row: usize,
    ) -> Self {
        let timing = Timing::try_for_target(song.target);
        let cycles = VariantCycles::for_target(song.target);
        // Quantize every wavetable once (the same `quantize_wavetable` the
        // exporters use) so the audio preview matches the exported bytes; the DAC
        // tick loop then just indexes this cache.
        let profile = song.target.profile();
        let wave_tables: Vec<[u8; WAVE_LEN]> = song
            .wavetables
            .iter()
            .map(|w| quantize_wavetable(w, &profile))
            .collect();
        // Authored 0x06: synthesize canonical assets and the channel-2 PCM kit
        // together. The kit's samples are in first-use/kit-index order, which is
        // what V06Playback indexes with the record's `ins` byte; the imported
        // path below keeps resolving `song.samples` in file order unchanged.
        let mut authored_assets: Option<Th3V06Assets> = None;
        let samples: Vec<Vec<u8>> = if song.target == Target::Th3V06 && song.th3_v06.is_none() {
            let (assets, kit) = authored_v06_bundle(&song);
            authored_assets = Some(assets);
            kit.samples
        } else {
            // Resolve every sample's effective DAC bytes once (the same
            // `resolved_sample_data` the 0x04 exporter uses, at the same PCM tick
            // rate) so preview equals export without per-tick quantization. The
            // rate is the measured clock (5000 Hz for 0x04/0x06).
            let pcm_rate = if cycles.tick_cycles > 0.0 {
                (1_000_000.0 / cycles.tick_cycles).round() as u32
            } else {
                0
            };
            song.samples
                .iter()
                .map(|s| resolved_sample_data(s, &profile, pcm_rate).into_owned())
                .collect()
        };
        // 0x06: an imported song uses its own 97-entry table verbatim; a
        // hand-authored song uses the canonical 0x06 table.
        let freq_table = match song.target {
            Target::Th3V06 => song
                .th3_v06
                .as_ref()
                .map(|a| a.freq)
                .unwrap_or_else(|| freq_table(Target::Th3V06)),
            _ => freq_table(song.target),
        };
        // Effective order lengths (a `0x0D` break ends its order, like the
        // exporters' `playLength`). Computed once here so `next_row` only
        // compares integers and never rescans the patterns.
        let order_lengths: Vec<usize> = song
            .orders
            .iter()
            .map(|order| effective_order_length(&song, order))
            .collect();
        // Absolute played-row index of row 0 of every order (prefix sums of the
        // break-truncated lengths), used to look a position up in the tempo map.
        let mut order_starts: Vec<u32> = Vec::with_capacity(order_lengths.len());
        let mut abs = 0u32;
        for &len in &order_lengths {
            order_starts.push(abs);
            abs = abs.saturating_add(len as u32);
        }
        // Tempo map: one walk in play order over `order_lengths` (decision 20).
        let tempo_events = match timing.as_ref() {
            Some(t) => build_tempo_events(&song, t, &order_lengths),
            None => Vec::new(),
        };
        // Clamp the requested start into the song's actual bounds. A break makes
        // the order shorter, so the row is clamped to the rows the order plays.
        let order = if song.orders.is_empty() {
            0
        } else {
            start_order.min(song.orders.len() - 1)
        };
        let row_limit = order_lengths
            .get(order)
            .copied()
            .unwrap_or(song.pattern_length)
            .max(1);
        let row = start_row.min(row_limit - 1);
        let v06 = if song.target == Target::Th3V06 {
            let assets = match song.th3_v06.as_ref() {
                Some(imported) => imported.clone(),
                None => authored_assets
                    .take()
                    .expect("authored 0x06 assets are synthesized above"),
            };
            Some(V06Playback::new(assets, order, start_row))
        } else {
            None
        };
        let (cur_order, cur_row) = match &v06 {
            Some(v) => (v.cur_order, v.cur_row),
            None => (order, row),
        };
        Engine {
            song,
            timing,
            cycles,
            host_rate,
            freq_table,
            wave_tables,
            samples,
            channels: [Channel::default(); 3],
            order,
            row,
            order_lengths,
            order_starts,
            tempo_events,
            row_ticks_left: 0,
            cycle_acc: 0.0,
            dac: 0,
            finished: false,
            loop_playback,
            loop_order: None,
            cur_order,
            cur_row,
            muted: [false; 3],
            v06,
        }
    }

    /// Transitional compatibility shim: every song is playable now (an authored
    /// 0x06 song synthesizes canonical assets), so this always returns `None`.
    ///
    /// Kept only so existing call sites and the frozen import tests keep
    /// compiling; remove it when those tests are next reopened.
    pub fn unavailable(&self) -> Option<&'static str> {
        None
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// Order and row of the pattern cell currently sounding, for the UI
    /// playhead highlight. Before the first tick this is `(0, 0)`.
    pub fn position(&self) -> (usize, usize) {
        (self.cur_order, self.cur_row)
    }

    /// Modelled DAC cycles of the 0x06 row currently sounding: `spr * 200` plus
    /// the measured per-row overhead and this row's `oliv3_NextRow` cost
    /// (docs/PLAYER_TIMING.md §11). `None` for every other target, which is
    /// timed by the exporter's `Timing` model instead.
    pub fn v06_row_cycles(&self) -> Option<u32> {
        self.v06.as_ref().map(|v| v.row_cycles)
    }

    /// Modelled tempo (BPM) of the 0x06 row currently sounding: four rows per
    /// beat at 1 MHz, `60 * 1e6 / (cycles * 4)`. `None` for every other target.
    pub fn v06_effective_bpm(&self) -> Option<f64> {
        self.v06_row_cycles()
            .map(|cycles| 60.0 * 1_000_000.0 / (cycles as f64 * 4.0))
    }

    /// Switch the 0x06 audio clock between **hardware exact** (`true`, the
    /// default: each row lasts `v06_row_cycles()`, its CPU overhead charged as a
    /// zero-order hold - ≈122.3 BPM for `test_v06_fx.bin`) and **clean preview**
    /// (`false`: the raw `spr * 200` DAC loop - ≈126.9 BPM, what an emulator with
    /// no per-row overhead would produce).
    ///
    /// Pitch, tick maths and every non-0x06 target are unaffected: only the 0x06
    /// wall-clock pacing changes. A no-op on a non-0x06 song, and on a 0x06 song
    /// it takes effect from the next row load (the current row keeps its share
    /// already in flight; switching to preview drops any hold still owed so the
    /// change is immediate).
    pub fn set_v06_hardware_timing(&mut self, hardware: bool) {
        if let Some(v) = self.v06.as_mut() {
            v.hardware_timing = hardware;
            if !hardware {
                v.pending_hold = 0.0;
            }
        }
    }

    /// Whether the 0x06 audio clock is in **hardware exact** mode (the default).
    /// `false` for every non-0x06 target, where the concept does not apply.
    pub fn v06_hardware_timing(&self) -> bool {
        self.v06.as_ref().map(|v| v.hardware_timing).unwrap_or(false)
    }

    /// Mute (`true`) or unmute (`false`) one channel's **output**. `ch` is
    /// 0-based; an out-of-range index is ignored (a target only has
    /// [`crate::song::Target::channel_count`] channels).
    ///
    /// This is a mix switch, not a playback action: it can be called at any time,
    /// including mid-render — the very next DAC tick honours it. The channel
    /// state (phase, PCM position, instrument, volume) and the row/order clock
    /// are untouched, so rows advance, tempo events (0xF0 on channel 0), breaks
    /// and loops behave exactly as in an unmuted run and unmuting resumes in
    /// phase with it. Nothing here reaches the exporters: they take a [`Song`],
    /// so a muted export is byte-identical (see `tests/channel_mute.rs`).
    pub fn set_muted(&mut self, ch: usize, muted: bool) {
        if let Some(slot) = self.muted.get_mut(ch) {
            *slot = muted;
        }
    }

    /// Whether channel `ch` is muted (`false` for an out-of-range index).
    pub fn is_muted(&self, ch: usize) -> bool {
        self.muted.get(ch).copied().unwrap_or(false)
    }

    /// The whole mute mask, e.g. to carry the session state into a newly built
    /// engine (the UI does this on every Play).
    pub fn mutes(&self) -> [bool; 3] {
        self.muted
    }

    /// Loop a single order instead of advancing: when `Some(order)`, reaching
    /// the last row of `order` wraps back to `(order, 0)` so that order repeats
    /// until stopped (the "play this order" audition); `None` restores the
    /// normal order flow. `order` is clamped into the song's orders.
    ///
    /// A mix/flow switch, not song data: it can be called at any time, including
    /// mid-render, and the very next row-wrap honours it. Like
    /// [`Self::set_muted`] and [`Self::loop_playback`] it never reaches the
    /// exporters (they take a [`Song`], never an [`Engine`]), never changes the
    /// row clock or `Timing`, and is not part of a `.olt`. In the experimental
    /// 0x06 player the looped order's record cursors are re-seeded on each wrap.
    pub fn set_loop_order(&mut self, order: Option<usize>) {
        let max = self.song.orders.len().saturating_sub(1);
        self.loop_order = order.map(|o| o.min(max));
        if let Some(v) = self.v06.as_mut() {
            let vmax = v.assets.play_lengths.len().saturating_sub(1);
            v.loop_order = self.loop_order.map(|o| o.min(vmax));
        }
    }

    /// Renders `frames` host-rate samples.
    pub fn render(&mut self, frames: usize) -> Vec<f32> {
        (0..frames).map(|_| self.next_sample()).collect()
    }

    /// One output sample at the host rate (zero-order hold between DAC ticks).
    pub fn next_sample(&mut self) -> f32 {
        dac_to_sample(self.next_dac())
    }

    /// One output sample's raw DAC value (`0..=63`) at the host rate, with
    /// zero-order hold between DAC ticks.
    ///
    /// This is the mixer-level entry point: the UI sums it with the preview
    /// voices ([`crate::preview`]) inside the same 6-bit budget and maps the
    /// result with [`dac_to_sample`]. `next_sample` is exactly
    /// `dac_to_sample(self.next_dac())`, so the song output is unchanged.
    ///
    /// For 0x06 the row's modelled CPU overhead is charged here as a
    /// **zero-order hold**: [`V06Playback`] sets `pending_hold` at each of the six
    /// tick boundaries and this loop waits that many extra cycles - keeping the
    /// last DAC value and advancing no phase - before the next DAC tick. A DAC
    /// tick still costs 200 cycles, so the pitch stays at the 200-sample
    /// equivalent and only the wall-clock row length grows to `v06_row_cycles()`
    /// ("hardware exact"). [`Engine::set_v06_hardware_timing(false)`] zeroes the
    /// hold ("clean preview": the raw `spr * 200` loop).
    pub fn next_dac(&mut self) -> u8 {
        self.cycle_acc += 1_000_000.0 / self.host_rate as f64;
        if self.v06.is_some() {
            // 0x06: a constant 200-cycle DAC tick plus the row overhead paid down
            // as a zero-order hold. `pending_hold` is set at the tick boundaries,
            // so the next tick waits `200 + pending_hold` cycles.
            let tick_cycles = self.cycles.tick_cycles;
            loop {
                let hold = self.v06.as_ref().map(|v| v.pending_hold).unwrap_or(0.0);
                if self.cycle_acc >= tick_cycles + hold {
                    self.cycle_acc -= tick_cycles + hold;
                    if let Some(v) = self.v06.as_mut() {
                        v.pending_hold = 0.0;
                    }
                    self.tick();
                } else {
                    break;
                }
            }
            return self.dac;
        }
        // The real MainLoop period depends on whether channel 2 plays a PCM
        // sample (0x04) or a wavetable; use the matching measured tick clock.
        let tick_cycles = self.current_tick_cycles();
        while self.cycle_acc >= tick_cycles {
            self.cycle_acc -= tick_cycles;
            self.tick();
        }
        self.dac
    }

    /// True when channel 2 drives the PCM path (0x04 with a sample instrument).
    fn ch2_is_pcm(&self) -> bool {
        if !self.song.target.has_pcm_channel() {
            return false;
        }
        self.song
            .is_sample_instrument(self.channels[2].instrument)
    }

    /// Measured CPU cycles between two DAC writes for the current channel-2 mode.
    fn current_tick_cycles(&self) -> f64 {
        // 0x06 has one measured clock for both loop modes (200 cycles).
        if self.v06.is_some() {
            return self.cycles.tick_cycles;
        }
        if self.ch2_is_pcm() {
            self.cycles.tick_cycles
        } else {
            self.cycles.tick_cycles_wave
        }
    }

    /// One MainLoop iteration: advance phases and write the DAC.
    fn tick(&mut self) {
        if self.v06.is_some() {
            self.tick_v06();
            return;
        }
        if self.row_ticks_left == 0 {
            self.next_row();
        }
        self.row_ticks_left = self.row_ticks_left.saturating_sub(1);
        if self.finished {
            self.dac = 0;
            return;
        }
        let mut mix: u16 = 0;
        let ch2_pcm = self.ch2_is_pcm();
        for ch in 0..3 {
            let is_pcm = ch == 2 && ch2_pcm;
            let amp = Self::channel_amplitude(
                &self.song,
                &self.wave_tables,
                &self.samples,
                &mut self.channels[ch],
                is_pcm,
            );
            // A muted channel is removed from the *mix only*: its amplitude was
            // still computed above, so the phase/PCM position keeps advancing and
            // the row clock, order flow and every effect are untouched.
            if self.muted[ch] {
                continue;
            }
            let vol = self.channels[ch].volume.min(15) as usize;
            mix += VOLUME_TABLE[vol][amp as usize] as u16;
        }
        // 3 * 21 = 63 by construction, keep the clamp as a safety net.
        self.dac = mix.min(63) as u8;
    }

    /// One 0x06 DAC sample: mix the current channel state, then advance the
    /// tick clock (which loads the next row at the sixth boundary).
    fn tick_v06(&mut self) {
        if self.finished {
            self.dac = 0;
            return;
        }
        let started = self.v06.as_ref().map(|v| v.started).unwrap_or(false);
        if !started {
            let ended = if let Some(v) = self.v06.as_mut() {
                v.next_row(&self.song.orders)
            } else {
                true
            };
            if let Some(v) = self.v06.as_mut() {
                v.started = true;
                self.cur_order = v.cur_order;
                self.cur_row = v.cur_row;
            }
            if ended {
                self.v06_ended();
                return;
            }
        }

        let mut mix: u16 = 0;
        {
            let v06 = self.v06.as_mut().expect("tick_v06 runs only with a 0x06 song");
            for ch in 0..3 {
                let c = &mut v06.ch[ch];
                let amp: u8 = if c.wavetable {
                    let f = v06.fx.channels[ch].freq;
                    c.phase = c.phase.wrapping_add(f);
                    let idx = (c.phase >> 8) as usize;
                    self.wave_tables
                        .get(c.ins as usize)
                        .and_then(|w| w.get(idx))
                        .copied()
                        .unwrap_or(0)
                } else if c.silent {
                    0
                } else {
                    c.pcm_pos = c.pcm_pos.wrapping_add(c.pcm_inc);
                    let idx = (c.pcm_pos >> 16) as usize;
                    self.samples
                        .get(c.ins as usize)
                        .and_then(|s| s.get(idx))
                        .copied()
                        .unwrap_or(0)
                };
                // A muted channel is removed from the mix only; its phase and
                // PCM position advanced above, so unmuting resumes in phase.
                if self.muted[ch] {
                    continue;
                }
                let out = v06
                    .assets
                    .volume_rows
                    .get(c.vol_idx as usize)
                    .and_then(|r| r.get(amp as usize))
                    .copied()
                    .unwrap_or(0);
                mix += out as u16;
            }
        }
        self.dac = mix.min(63) as u8;

        let ended = if let Some(v) = self.v06.as_mut() {
            let e = v.advance_tick(&self.song.orders);
            self.cur_order = v.cur_order;
            self.cur_row = v.cur_row;
            e
        } else {
            true
        };
        if ended {
            self.v06_ended();
        }
    }

    /// End-of-song handling for 0x06: wrap to order 0 when looping, else stop.
    fn v06_ended(&mut self) {
        if self.loop_playback {
            if let Some(v) = self.v06.as_mut() {
                v.reset_to_start();
            }
        } else {
            self.finished = true;
            self.dac = 0;
        }
    }


    fn channel_amplitude(
        song: &Song,
        waves: &[[u8; WAVE_LEN]],
        samples: &[Vec<u8>],
        c: &mut Channel,
        is_pcm: bool,
    ) -> u8 {
        if is_pcm {
            c.pcm_pos = c.pcm_pos.wrapping_add(c.pcm_inc);
            let idx = (c.pcm_pos >> 16) as usize;
            // Read the pre-resolved effective bytes (source quantized at the PCM
            // tick rate, or `data` verbatim) so preview == export.
            if let Some(sidx) = song.sample_index_of(c.instrument) {
                if let Some(data) = samples.get(sidx) {
                    if idx < data.len() {
                        return data[idx].min(crate::song::WAVE_MAX);
                    }
                }
                // TODO(loop): wrap to loop_start when set; verify against main_pcm_loop.asm.
            }
            0
        } else {
            c.phase = c.phase.wrapping_add(c.freq);
            let idx = (c.phase >> 8) as usize;
            // Index the pre-quantized preview cache (computed once with
            // `quantize_wavetable`, so preview == export). Values are already in
            // 0..=per_channel_max, no further clamp needed.
            if let Some(widx) = song.wavetable_index_of(c.instrument) {
                if let Some(wave) = waves.get(widx) {
                    return wave[idx];
                }
            }
            0
        }
    }

    /// `samples_per_row` for row `row` of order `order`, from the precomputed
    /// tempo map (decision 20). The position maps to its absolute played row
    /// through [`Self::order_starts`]; the lookup takes the last tempo event at
    /// or before that row. Because the map is keyed by position, a `0xF0`
    /// persists across orders, a wrap to order 0 lands on absolute row 0 (the
    /// reset-on-wrap sentinel / `oliv3_ResetTempo` re-arming event 0) and a
    /// `loop_order` wrap lands on that order's entry tempo.
    fn tempo_spr(&self, order: usize, row: usize) -> u32 {
        let abs = self
            .order_starts
            .get(order)
            .copied()
            .unwrap_or(0)
            .saturating_add(row as u32);
        let idx = self.tempo_events.partition_point(|&(r, _)| r <= abs);
        match self.tempo_events.get(idx.saturating_sub(1)) {
            Some(&(_, spr)) => spr,
            None => self
                .timing
                .as_ref()
                .map(|t| t.samples_per_row_mode(self.song.bpm as u32, self.song.tempo_mode))
                .unwrap_or(1),
        }
    }

    /// Rows order `order` actually plays: its effective length precomputed at
    /// construction (a `0x0D` break shortens it, like the exporters' `playLength`).
    fn order_length(&self, order: usize) -> usize {
        self.order_lengths
            .get(order)
            .copied()
            .unwrap_or(self.song.pattern_length)
            .max(1)
    }

    /// Loads the current row into the channel state (inherit semantics for
    /// empty cells, like the players do) and schedules the next row.
    fn next_row(&mut self) {
        if self.order >= self.song.orders.len() {
            // End of the song: wrap to the first order (looping preview) or stop.
            if self.loop_playback && !self.song.orders.is_empty() {
                self.order = 0;
            } else {
                self.finished = true;
                return;
            }
        }
        // Record the order/row we are about to load so the editor playhead
        // (`position`) reflects the row that is actually sounding.
        self.cur_order = self.order;
        self.cur_row = self.row;
        let order = self.song.orders[self.order];
        for ch in 0..3 {
            let pat_idx = order[ch] as usize;
            let Some(pat) = self.song.patterns.get(ch).and_then(|p| p.get(pat_idx)) else {
                continue;
            };
            let Some(cell) = pat.rows.get(self.row).cloned() else {
                continue;
            };
            if let Some(note) = cell.note {
                let c = &mut self.channels[ch];
                if note >= NOTE_PAUSE {
                    c.freq = 0;
                    c.pcm_inc = 0;
                } else {
                    c.freq = self.freq_table[note as usize];
                    c.pcm_inc = freq::pcm_increment(note);
                    c.pcm_pos = 0; // retrigger
                    c.phase = 0;
                }
            }
            if let Some(ins) = cell.instrument {
                self.channels[ch].instrument = ins as usize;
            }
            if let Some(vol) = cell.volume {
                self.channels[ch].volume = vol.min(15);
            }
        }
        // Effects are read from column 0 only (`cell.primary_effect()`), like the
        // exporters; extra columns are storage/editor only (decision 3). The
        // pattern break (0x0D) is not inspected per row: each order's effective
        // length is precomputed at construction (see [`effective_order_length`]),
        // so the break row sounds like any other and the wrap below jumps to the
        // next order, row 0 — the same audible result as the exported
        // `playLength`. The row's length is the precomputed tempo-map value for
        // this position (0xF0, decision 20) — its own row's `samples_per_row`,
        // the same integer the exporter stores; the DAC tick phase is the
        // continuous `cycle_acc` in `next_dac`, never re-synchronised mid-row.
        self.row_ticks_left = self.tempo_spr(self.order, self.row);
        self.row += 1;
        if self.row >= self.order_length(self.order) {
            self.row = 0;
            // The "play this order" audition wraps back to the looped order
            // instead of advancing to the next one.
            if self.loop_order != Some(self.order) {
                self.order += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song::{Song, Target};

    #[test]
    fn new_engine_starts_at_first_row() {
        let song = Arc::new(Song::new(Target::Th3V03));
        let engine = Engine::new(song, 44_100, true);
        assert_eq!(engine.position(), (0, 0));
    }

    #[test]
    fn position_advances_with_playback() {
        // Render enough host samples to cross several DAC ticks and confirm the
        // reported row moves forward without panicking.
        let song = Arc::new(Song::new(Target::Th3V03));
        let mut engine = Engine::new(song, 44_100, true);
        let _ = engine.render(200_000);
        // Playback has advanced past row 0 at least once.
        let (order, row) = engine.position();
        assert!(order > 0 || row > 0, "position did not advance: {order}:{row}");
    }

    #[test]
    fn next_sample_is_the_dac_mapped_to_f32() {
        // `next_dac` must not change the rendered song: `next_sample` is exactly
        // `dac_to_sample(next_dac())` frame for frame.
        let mut song = Song::new(Target::Th3V03);
        song.patterns[0][0].rows[0].note = Some(36);
        song.patterns[0][0].rows[0].instrument = Some(0);
        song.patterns[0][0].rows[0].volume = Some(15);
        let song = Arc::new(song);
        let mut dac_engine = Engine::new(Arc::clone(&song), 44_100, true);
        let mut f32_engine = Engine::new(song, 44_100, true);
        let mut loud = 0;
        for _ in 0..5000 {
            let dac = dac_engine.next_dac();
            assert_eq!(f32_engine.next_sample(), dac_to_sample(dac));
            if dac > 0 {
                loud += 1;
            }
        }
        assert!(loud > 0, "the comparison must cover non-silent output");
    }

    #[test]
    fn dac_to_sample_spans_the_full_range() {
        assert_eq!(dac_to_sample(0), -1.0);
        assert_eq!(dac_to_sample(63), 1.0);
    }

    #[test]
    fn freq_table_matches_the_engine_table() {
        // Preview voices share `freq_table` with the engine, so it must be the
        // table the engine itself plays notes with.
        let table = freq_table(Target::Th3V03);
        assert_eq!(table[36], freq::REF_V03, "reference note keeps the variant REF");
        assert_eq!(table[96], 0, "pause entry is silent");
        let engine = Engine::new(Arc::new(Song::new(Target::Th3V03)), 44_100, true);
        assert_eq!(engine.freq_table, table);
    }

    #[test]
    fn with_start_begins_at_requested_position_and_clamps() {
        let mut song = Song::new(Target::Th3V03);
        song.orders = vec![[0, 0, 0], [0, 0, 0], [0, 0, 0]];
        // In-range start is honored exactly (no scan-back).
        let engine = Engine::with_start(Arc::new(song.clone()), 44_100, true, 2, 5);
        assert_eq!(engine.position(), (2, 5));
        // Out-of-range order/row are clamped into bounds rather than panicking.
        let clamped = Engine::with_start(Arc::new(song), 44_100, true, 99, 999);
        assert_eq!(clamped.position(), (2, 63)); // last order, last row
        // `new` is equivalent to starting at (0, 0).
        let fresh = Engine::new(
            Arc::new(Song::new(Target::Th3V03)),
            44_100,
            true,
        );
        assert_eq!(fresh.position(), (0, 0));
    }

    /// Render host samples until the engine's reported order leaves `order`, or
    /// `budget` host samples are spent (whichever comes first).
    fn render_until_order_changes(engine: &mut Engine, order: usize, budget: usize) {
        let mut left = budget;
        while left > 0 && engine.position().0 == order {
            let _ = engine.render(256);
            left = left.saturating_sub(256);
        }
    }

    #[test]
    fn set_loop_order_repeats_that_order_only() {
        let mut song = Song::new(Target::Th3V03);
        song.orders = vec![[0, 0, 0]; 3];
        // Two rows per order: on 0x03 at 120 BPM one row is 775 ticks x 160
        // cycles = 0.124 s (~5.9k host samples at 48 kHz), so 200_000 host
        // samples are several orders' worth.
        song.pattern_length = 2;
        let frames = 200_000;

        // Normal flow (no loop order): order 0 advances to order 1.
        let mut flow = Engine::with_start(Arc::new(song.clone()), 48_000, true, 0, 0);
        render_until_order_changes(&mut flow, 0, frames);
        assert_eq!(flow.position().0, 1, "without a loop order the flow advances");

        // Loop order 1: it repeats forever and never reaches order 2, for many
        // orders' worth of samples (the row-restart wraps inside the order).
        let mut looped = Engine::with_start(Arc::new(song), 48_000, true, 1, 0);
        looped.set_loop_order(Some(1));
        let _ = looped.render(frames);
        assert_eq!(looped.position().0, 1, "the looped order never advances");

        // Clearing the loop order restores the normal order flow.
        looped.set_loop_order(None);
        render_until_order_changes(&mut looped, 1, 50_000);
        assert_eq!(looped.position().0, 2, "None restores the order flow");
    }
}
