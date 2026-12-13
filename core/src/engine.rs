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
use crate::song::{
    quantize_wavetable, resolved_sample_data, Song, Target, TempoMode, NOTE_PAUSE, WAVE_LEN,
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
        Self::try_for_target(target).unwrap_or_else(|| {
            panic!(
                "Th3V06 has no calibrated Timing: its row length comes from the \
                 imported tempo table and its frequency table from the file"
            )
        })
    }

    /// [`Timing::for_target`] without the panic: `None` for Th3V06, whose
    /// exporter-formula fields are deliberately undefined (the player carries
    /// the row length in the file itself and there is no exporter).
    pub fn try_for_target(target: Target) -> Option<Self> {
        // Measured constants (tick clock + NextRow cost) come from the generated
        // `variant::measured` module. Regenerate with `tools/gen_profiles.py`;
        // `--check` fails CI when the asm listings drift.
        let m = VariantCycles::for_target(target);

        // FROZEN exporter inputs, hand-written on purpose so the TH3 export
        // bytes stay identical. Never derive these from the measured values.
        let (c_loop, overhead, tempo_comp, use_floor) = match target {
            Target::Th3V03 => (127.0, 382.0, 0.79, false),
            Target::Th3V04 => (200.0, 427.0, 1.0, true),
            Target::Th3V05 => (105.0, 300.0, 0.79, false),
            Target::Th3V06 => return None,
        };

        Some(Timing {
            c_loop, overhead, tempo_comp, use_floor,
            tick_cycles: m.tick_cycles,
            tick_cycles_wave: m.tick_cycles_wave,
            row_overhead_cycles: m.row_overhead_cycles,
            row_overhead_worst_cycles: m.row_overhead_worst_cycles,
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
/// same pitch as a played one.
pub fn freq_table(target: Target) -> [u16; 97] {
    try_freq_table(target).unwrap_or_else(|| {
        panic!(
            "Th3V06 has no fixed engine frequency table: use the imported \
             file's 97-entry table"
        )
    })
}

/// [`freq_table`] without the panic: `None` for Th3V06, whose frequency table
/// is stored verbatim in the imported file (the player treats it as opaque).
pub fn try_freq_table(target: Target) -> Option<[u16; 97]> {
    match target {
        Target::Th3V03 => Some(freq::generate_freq_table(freq::REF_NOTE, freq::REF_V03)),
        Target::Th3V04 => Some(freq::generate_freq_table(freq::REF_NOTE, freq::REF_V04)),
        Target::Th3V05 => Some(freq::generate_freq_table(freq::REF_NOTE, freq::REF_V05)),
        Target::Th3V06 => None,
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

/// Playback engine. It owns a shared snapshot of the [`Song`] (`Arc`), so the
/// whole engine can be moved into an audio callback thread. Call
/// [`Engine::next_sample`] once per output frame.
pub struct Engine {
    song: Arc<Song>,
    timing: Timing,
    host_rate: u32,
    freq_table: [u16; 97],
    /// Per-wavetable quantized 256-cell preview data, computed once via
    /// [`quantize_wavetable`] so preview equals export and the DAC tick loop stays
    /// allocation- and math-free. Indexed by wavetable index.
    wave_tables: Vec<[u8; WAVE_LEN]>,
    /// Per-sample effective DAC bytes, resolved once via [`resolved_sample_data`]
    /// (source quantized at the PCM tick rate, or `data` verbatim) so preview
    /// equals export and the tick loop has no per-tick math/allocation. Indexed by
    /// sample index.
    samples: Vec<Vec<u8>>,
    channels: [Channel; 3],
    order: usize,
    row: usize,
    row_ticks_left: u32,
    cycle_acc: f64,
    dac: u8,
    finished: bool,
    /// When true, playback wraps to order 0 instead of finishing.
    loop_playback: bool,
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
    ///
    /// The start position is clamped into range (an out-of-range order/row falls
    /// back to the first order/row) so an edited song can never index out of
    /// bounds. Playback starts at exactly that cell: previous rows are **not**
    /// scanned/replayed, matching a tracker's "from here" audition. This only sets
    /// the engine's initial cursor; it does not touch the song, the exporters or
    /// the TH3 byte layout, so committed `.bin`/snapshots are unchanged.
    pub fn with_start(
        song: Arc<Song>,
        host_rate: u32,
        loop_playback: bool,
        start_order: usize,
        start_row: usize,
    ) -> Self {
        let timing = Timing::for_target(song.target);
        let freq_table = freq_table(song.target);
        // Quantize every wavetable once (the same `quantize_wavetable` the
        // exporters use) so the audio preview matches the exported bytes; the DAC
        // tick loop then just indexes this cache.
        let profile = song.target.profile();
        let wave_tables: Vec<[u8; WAVE_LEN]> = song
            .wavetables
            .iter()
            .map(|w| quantize_wavetable(w, &profile))
            .collect();
        // Resolve every sample's effective DAC bytes once (the same
        // `resolved_sample_data` the 0x04 exporter uses, at the same PCM tick
        // rate) so preview equals export without per-tick quantization.
        let pcm_rate = timing.pcm_tick_rate();
        let samples: Vec<Vec<u8>> = song
            .samples
            .iter()
            .map(|s| resolved_sample_data(s, &profile, pcm_rate).into_owned())
            .collect();
        // Clamp the requested start into the song's actual bounds.
        let order = if song.orders.is_empty() {
            0
        } else {
            start_order.min(song.orders.len() - 1)
        };
        let row = start_row.min(song.pattern_length.saturating_sub(1));
        Engine {
            song,
            timing,
            host_rate,
            freq_table,
            wave_tables,
            samples,
            channels: [Channel::default(); 3],
            order,
            row,
            row_ticks_left: 0,
            cycle_acc: 0.0,
            dac: 0,
            finished: false,
            loop_playback,
            cur_order: order,
            cur_row: row,
            muted: [false; 3],
        }
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// Order and row of the pattern cell currently sounding, for the UI
    /// playhead highlight. Before the first tick this is `(0, 0)`.
    pub fn position(&self) -> (usize, usize) {
        (self.cur_order, self.cur_row)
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
    pub fn next_dac(&mut self) -> u8 {
        // The real MainLoop period depends on whether channel 2 plays a PCM
        // sample (0x04) or a wavetable; use the matching measured tick clock.
        let tick_cycles = self.current_tick_cycles();
        self.cycle_acc += 1_000_000.0 / self.host_rate as f64;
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
        self.timing.tick_cycles_for(self.ch2_is_pcm())
    }

    /// One MainLoop iteration: advance phases and write the DAC.
    fn tick(&mut self) {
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
        // TODO(fx): honor pattern break (0x0D) and BPM changes (0xF0) via the
        // tempo table. As in the exporters, only column 0
        // (`cell.primary_effect()`) would be read; extra columns are storage only.
        self.row_ticks_left = self
            .timing
            .samples_per_row_mode(self.song.bpm as u32, self.song.tempo_mode);
        self.row += 1;
        if self.row >= self.song.pattern_length {
            self.row = 0;
            self.order += 1;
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
}
