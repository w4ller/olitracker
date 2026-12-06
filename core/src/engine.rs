//! 6-bit DAC synthesis engine, bit-faithful to the olitracker3v 6809 players.
//!
//! The players run a MainLoop that writes the DAC once every `C_LOOP` CPU cycles
//! (6809E @ 1 MHz). This engine reproduces the same tick clock and applies
//! zero-order hold between ticks, which is exactly what the hardware does.

use std::sync::Arc;

use crate::freq;
use crate::song::{InstrumentData, Song, Target, NOTE_PAUSE};
use crate::volume::VOLUME_TABLE;

/// Per-variant timing calibration. Values are intentional per variant
/// (they encode the measured cycle cost of each player); do NOT unify them.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// CPU cycles per MainLoop iteration (one DAC write).
    pub c_loop: f64,
    /// Fixed per-row overhead in cycles.
    pub overhead: f64,
    /// Empirical tempo compensation factor.
    pub tempo_comp: f64,
    /// true = floor(), false = round() the samples-per-row result.
    pub use_floor: bool,
}

impl Timing {
    pub fn for_target(target: Target) -> Self {
        match target {
            // main.asm (3ch full)
            Target::Th3V03 => Timing { c_loop: 127.0, overhead: 382.0, tempo_comp: 0.79, use_floor: false },
            // main_pcm_loop.asm (2ch + 1 PCM): C_ROW = 403 + 24
            Target::Th3V04 => Timing { c_loop: 200.0, overhead: 427.0, tempo_comp: 1.0, use_floor: true },
            // main_simple.asm (3ch simple)
            Target::Th3V05 => Timing { c_loop: 105.0, overhead: 300.0, tempo_comp: 0.79, use_floor: false },
        }
    }

    /// DAC update rate in Hz (1 MHz / cycles per iteration).
    pub fn tick_rate(&self) -> f64 {
        1_000_000.0 / self.c_loop
    }

    /// Ticks (DAC updates) per pattern row at the given BPM.
    pub fn samples_per_row(&self, bpm: u32) -> u32 {
        let row_cycles = 60.0 * 1_000_000.0 / (bpm as f64 * 4.0);
        let raw = ((row_cycles - self.overhead) / self.c_loop) * self.tempo_comp;
        let v = if self.use_floor { raw.floor() } else { raw.round() };
        v.clamp(1.0, 65535.0) as u32
    }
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
    channels: [Channel; 3],
    order: usize,
    row: usize,
    row_ticks_left: u32,
    cycle_acc: f64,
    dac: u8,
    finished: bool,
    /// When true, playback wraps to order 0 instead of finishing.
    loop_playback: bool,
}

impl Engine {
    /// `song` is taken by `Arc` so the engine can be moved into an audio
    /// callback; `loop_playback` wraps to order 0 at the end of the last order
    /// instead of stopping.
    pub fn new(song: Arc<Song>, host_rate: u32, loop_playback: bool) -> Self {
        let timing = Timing::for_target(song.target);
        let freq_table = match song.target {
            Target::Th3V03 => freq::generate_freq_table(freq::REF_NOTE, freq::REF_V03),
            Target::Th3V04 => freq::generate_freq_table(freq::REF_NOTE, freq::REF_V04),
            Target::Th3V05 => freq::generate_freq_table(freq::REF_NOTE, freq::REF_V05),
        };
        Engine {
            song,
            timing,
            host_rate,
            freq_table,
            channels: [Channel::default(); 3],
            order: 0,
            row: 0,
            row_ticks_left: 0,
            cycle_acc: 0.0,
            dac: 0,
            finished: false,
            loop_playback,
        }
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// Renders `frames` host-rate samples.
    pub fn render(&mut self, frames: usize) -> Vec<f32> {
        (0..frames).map(|_| self.next_sample()).collect()
    }

    /// One output sample at the host rate (zero-order hold between DAC ticks).
    pub fn next_sample(&mut self) -> f32 {
        self.cycle_acc += 1_000_000.0 / self.host_rate as f64;
        while self.cycle_acc >= self.timing.c_loop {
            self.cycle_acc -= self.timing.c_loop;
            self.tick();
        }
        self.dac as f32 / 63.0 * 2.0 - 1.0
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
        for ch in 0..3 {
            let is_pcm = self.song.target.has_pcm_channel() && ch == 2;
            let amp = Self::channel_amplitude(&self.song, &mut self.channels[ch], is_pcm);
            let vol = self.channels[ch].volume.min(15) as usize;
            mix += VOLUME_TABLE[vol][amp as usize] as u16;
        }
        // 3 * 21 = 63 by construction, keep the clamp as a safety net.
        self.dac = mix.min(63) as u8;
    }

    fn channel_amplitude(song: &Song, c: &mut Channel, is_pcm: bool) -> u8 {
        if is_pcm {
            c.pcm_pos = c.pcm_pos.wrapping_add(c.pcm_inc);
            let idx = (c.pcm_pos >> 16) as usize;
            if let Some(inst) = song.instruments.get(c.instrument) {
                if let InstrumentData::Sample(s) = &inst.data {
                    if idx < s.data.len() {
                        return s.data[idx].min(crate::song::WAVE_MAX);
                    }
                    // TODO(loop): wrap to loop_start when set; verify against main_pcm_loop.asm.
                }
            }
            0
        } else {
            c.phase = c.phase.wrapping_add(c.freq);
            let idx = (c.phase >> 8) as usize;
            if let Some(inst) = song.instruments.get(c.instrument) {
                if let InstrumentData::Wavetable(w) = &inst.data {
                    return w[idx].min(crate::song::WAVE_MAX);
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
        let order = self.song.orders[self.order];
        for ch in 0..3 {
            let pat_idx = order[ch] as usize;
            let Some(pat) = self.song.patterns.get(ch).and_then(|p| p.get(pat_idx)) else {
                continue;
            };
            let Some(cell) = pat.rows.get(self.row).copied() else {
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
        // TODO(fx): honor pattern break (0x0D) and BPM changes (0xF0) via the tempo table.
        self.row_ticks_left = self.timing.samples_per_row(self.song.bpm as u32);
        self.row += 1;
        if self.row >= self.song.pattern_length {
            self.row = 0;
            self.order += 1;
        }
    }
}
