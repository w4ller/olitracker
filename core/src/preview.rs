//! Polyphonic keyboard-audition ("preview") voices for the 6-bit DAC.
//!
//! A preview voice steps through exactly the same resolved bytes the exporter
//! writes — a 256-cell [`quantize_wavetable`] table, or the [`resolved_sample_data`]
//! bytes — at the real DAC tick clock, so an auditioned note sounds like the
//! hardware. Voices live in a fixed-size array ([`MAX_PREVIEW_VOICES`]) with no
//! heap traffic while rendering: the resolved data is an [`Arc`] cloned once on
//! trigger (an atomic refcount bump, not an allocation) and the per-tick mixer
//! only indexes it. That keeps the audio callback allocation-free.
//!
//! Semantics mirror the players:
//!
//! - wavetable voices use the 16-bit phase accumulator (`phase += freq`, index
//!   `phase >> 8`) and therefore **loop** over the 256 cells until released;
//! - sample voices use the 16.16 position (`pos += inc`, index `pos >> 16`) and
//!   are **one-shot** (they release themselves past the last byte);
//! - the amplitude is attenuated with the same [`VOLUME_TABLE`] as the engine, so
//!   the summed preview output stays inside the same `0..=63` DAC budget.
//!
//! [`quantize_wavetable`]: crate::song::quantize_wavetable
//! [`resolved_sample_data`]: crate::song::resolved_sample_data

use std::sync::Arc;

use crate::freq;
use crate::song::WAVE_MAX;
use crate::volume::VOLUME_TABLE;

/// Maximum simultaneous preview voices.
///
/// Equals `TargetProfile::channels` for every current variant (3 today): the
/// audition never claims more DAC budget than the target has channels, so the
/// preview mix fits the same 6-bit range as a full song row.
pub const MAX_PREVIEW_VOICES: usize = 3;

/// DAC full scale (3 channels x 21), the same budget the engine mixes to.
const DAC_MAX: u16 = 63;

/// How a preview voice steps through its resolved data.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VoiceKind {
    /// 256-cell quantized wavetable: 16-bit phase, index `phase >> 8`, looped.
    Wavetable,
    /// Pre-resolved PCM bytes: 16.16 position, index `pos >> 16`, one-shot.
    Sample,
}

/// One preview voice. Small; holds only an `Arc<[u8]>` for its data.
#[derive(Clone)]
struct Voice {
    /// Resolved DAC bytes (quantized wavetable or resolved sample data).
    data: Arc<[u8]>,
    kind: VoiceKind,
    /// Note the voice was started with (used to match a key-up to its voice).
    note: u8,
    /// Volume level `0..=15`.
    volume: u8,
    /// Wavetable phase increment (freq counter for `note`).
    freq: u16,
    /// Sample 16.16 increment for `note`.
    inc: u32,
    /// 16-bit phase accumulator (wavetable voices).
    phase: u16,
    /// 16.16 position (sample voices).
    pos: u32,
    /// Monotonic start age, for oldest-voice stealing.
    age: u64,
    /// DAC ticks left before the voice releases itself; 0 = held until released.
    gate: u32,
}

/// Fixed-size bank of preview voices plus its own DAC tick accumulator.
///
/// The bank is written by the UI thread (trigger / release) and rendered by the
/// audio callback; see the UI's shared mixer for the `Mutex`.
pub struct PreviewBank {
    voices: [Option<Voice>; MAX_PREVIEW_VOICES],
    /// Frequency counter table of the current target (owned, so triggering a
    /// note does no target lookup).
    freq_table: [u16; 97],
    /// Monotonic trigger counter used to steal the oldest voice.
    age: u64,
    /// Host-rate -> DAC-tick accumulator for the preview voices.
    cycle_acc: f64,
    /// Last mixed preview amplitude (zero-order hold between DAC ticks).
    dac: u8,
}

impl PreviewBank {
    /// An empty bank using `freq_table` (see [`crate::engine::freq_table`]).
    pub fn with_freq_table(freq_table: [u16; 97]) -> Self {
        PreviewBank {
            voices: [None, None, None],
            freq_table,
            age: 0,
            cycle_acc: 0.0,
            dac: 0,
        }
    }

    /// An empty bank with a silent table; call [`PreviewBank::set_freq_table`]
    /// before triggering.
    pub fn new() -> Self {
        Self::with_freq_table([0u16; 97])
    }

    /// Replace the frequency table (when the export target changes).
    pub fn set_freq_table(&mut self, freq_table: [u16; 97]) {
        self.freq_table = freq_table;
    }

    /// Start a held voice (a key down) and return its slot index.
    ///
    /// Returns `None` when `data` is empty (nothing to play). When every slot is
    /// busy the **oldest** voice is stolen.
    pub fn trigger(
        &mut self,
        data: Arc<[u8]>,
        kind: VoiceKind,
        note: u8,
        volume: u8,
    ) -> Option<usize> {
        self.trigger_gated(data, kind, note, volume, 0)
    }

    /// Start a voice that releases itself after `ticks` DAC ticks (used by the
    /// instrument editor's "Play note" button, which has no key-up event).
    pub fn trigger_gated(
        &mut self,
        data: Arc<[u8]>,
        kind: VoiceKind,
        note: u8,
        volume: u8,
        ticks: u32,
    ) -> Option<usize> {
        if data.is_empty() {
            return None;
        }
        // A free slot, else steal the oldest voice (smallest age).
        let slot = match self.voices.iter().position(Option::is_none) {
            Some(free) => free,
            None => self
                .voices
                .iter()
                .enumerate()
                .filter_map(|(i, v)| v.as_ref().map(|v| (i, v.age)))
                .min_by_key(|&(_, age)| age)
                .map(|(i, _)| i)?,
        };
        self.age = self.age.wrapping_add(1);
        self.voices[slot] = Some(Voice {
            data,
            kind,
            note,
            volume: volume.min(15),
            freq: self.freq_table.get(note as usize).copied().unwrap_or(0),
            inc: freq::pcm_increment(note),
            phase: 0,
            pos: 0,
            age: self.age,
            gate: ticks,
        });
        Some(slot)
    }

    /// Release the voice in `slot`, if any.
    pub fn release_slot(&mut self, slot: usize) {
        if let Some(v) = self.voices.get_mut(slot) {
            *v = None;
        }
    }

    /// Release `slot` only while it still plays `note` — a key-up must never cut
    /// a different note that stole its slot in the meantime.
    pub fn release_slot_if(&mut self, slot: usize, note: u8) {
        if self.voices.get(slot).and_then(|v| v.as_ref()).map(|v| v.note) == Some(note) {
            self.release_slot(slot);
        }
    }

    /// Release every active voice whose note matches.
    pub fn release_note(&mut self, note: u8) {
        for v in self.voices.iter_mut() {
            if v.as_ref().map(|v| v.note) == Some(note) {
                *v = None;
            }
        }
    }

    /// Silence every voice (stop, or song playback taking over).
    pub fn release_all(&mut self) {
        self.voices = [None, None, None];
        self.dac = 0;
        self.cycle_acc = 0.0;
    }

    /// Whether any voice is sounding.
    pub fn is_active(&self) -> bool {
        self.voices.iter().any(Option::is_some)
    }

    /// Number of sounding voices.
    pub fn active_count(&self) -> usize {
        self.voices.iter().filter(|v| v.is_some()).count()
    }

    /// Note currently played by `slot`, if the slot is busy.
    pub fn slot_note(&self, slot: usize) -> Option<u8> {
        self.voices.get(slot).and_then(|v| v.as_ref()).map(|v| v.note)
    }

    /// Advance every voice by one DAC tick and return the summed, volume-scaled
    /// amplitude (`0..=63`).
    ///
    /// Called from [`PreviewBank::next_amp`]; public so the mixer maths is
    /// testable without a host clock.
    pub fn mix_tick(&mut self) -> u8 {
        let mut sum: u16 = 0;
        for slot in 0..MAX_PREVIEW_VOICES {
            // `take` lets a voice be dropped (one-shot end / gate expiry) or put
            // back without holding a second borrow of `self`.
            let Some(mut v) = self.voices[slot].take() else {
                continue;
            };
            let mut live = true;
            let amp = match v.kind {
                VoiceKind::Wavetable => {
                    v.phase = v.phase.wrapping_add(v.freq);
                    let idx = (v.phase >> 8) as usize;
                    v.data.get(idx).copied().unwrap_or(0)
                }
                VoiceKind::Sample => {
                    v.pos = v.pos.wrapping_add(v.inc);
                    let idx = (v.pos >> 16) as usize;
                    match v.data.get(idx) {
                        Some(&byte) => byte,
                        // Past the last byte: the one-shot is over.
                        None => {
                            live = false;
                            0
                        }
                    }
                }
            };
            if v.gate > 0 {
                v.gate -= 1;
                if v.gate == 0 {
                    live = false;
                }
            }
            if live {
                let vol = v.volume.min(15) as usize;
                let step = (amp as usize).min(WAVE_MAX as usize);
                sum += VOLUME_TABLE[vol][step] as u16;
                self.voices[slot] = Some(v);
            }
        }
        sum.min(DAC_MAX) as u8
    }

    /// One host-rate sample of the preview mix (zero-order hold between DAC
    /// ticks at `tick_cycles`, exactly like the engine).
    ///
    /// Returns 0 immediately while no voice is active, so an idle preview costs
    /// one branch per sample in the callback.
    pub fn next_amp(&mut self, host_rate: u32, tick_cycles: f64) -> u8 {
        if !self.is_active() {
            self.dac = 0;
            self.cycle_acc = 0.0;
            return 0;
        }
        self.cycle_acc += 1_000_000.0 / host_rate as f64;
        while self.cycle_acc >= tick_cycles {
            self.cycle_acc -= tick_cycles;
            self.dac = self.mix_tick();
        }
        self.dac
    }
}

impl Default for PreviewBank {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song::Target;

    /// Flat table so every note uses the same increment.
    fn flat_table(v: u16) -> [u16; 97] {
        [v; 97]
    }

    /// 256 cells at the maximum amplitude: every tick yields `WAVE_MAX`.
    fn max_wave() -> Arc<[u8]> {
        Arc::from(vec![WAVE_MAX; 256].into_boxed_slice())
    }

    /// 256-cell square wave: the amplitude flips once per half cycle.
    fn square_wave() -> Arc<[u8]> {
        Arc::from(
            (0..256)
                .map(|i| if i < 128 { WAVE_MAX } else { 0 })
                .collect::<Vec<u8>>()
                .into_boxed_slice(),
        )
    }

    fn bank() -> PreviewBank {
        PreviewBank::with_freq_table(flat_table(256))
    }

    #[test]
    fn trigger_and_release_note() {
        let mut b = bank();
        let slot = b.trigger(max_wave(), VoiceKind::Wavetable, 48, 15).unwrap();
        assert!(b.is_active());
        assert_eq!(b.active_count(), 1);
        assert_eq!(b.slot_note(slot), Some(48));
        b.release_note(48);
        assert!(!b.is_active(), "released voice must stop");
    }

    #[test]
    fn wavetable_loops_until_released() {
        let mut b = bank();
        b.trigger(max_wave(), VoiceKind::Wavetable, 48, 15).unwrap();
        // One phase cycle is 65536 / 256 = 256 ticks; go well past it.
        for _ in 0..2000 {
            b.mix_tick();
        }
        assert!(b.is_active(), "wavetable voices loop until release");
        assert_eq!(b.mix_tick(), WAVE_MAX, "full-volume max wave = 21");
    }

    #[test]
    fn sample_one_shot_stops_at_end() {
        // Note 51 is the PCM root: `pcm_increment(51) == 0x1_0000`, one byte per
        // tick. The wavetable freq counter is unused for sample voices.
        let mut b = PreviewBank::with_freq_table(flat_table(0));
        let data: Arc<[u8]> = Arc::from(vec![10u8; 4].into_boxed_slice());
        b.trigger(data, VoiceKind::Sample, 51, 15).unwrap();
        // 4 bytes = audio on the first 3 ticks, then the position reaches byte 4
        // (past the end) and the one-shot ends.
        for _ in 0..3 {
            b.mix_tick();
        }
        assert!(b.is_active());
        b.mix_tick();
        assert!(!b.is_active(), "one-shot sample must stop at the last byte");
    }

    #[test]
    fn volume_scales_the_amplitude() {
        let mut full = bank();
        full.trigger(max_wave(), VoiceKind::Wavetable, 48, 15).unwrap();
        assert_eq!(full.mix_tick(), 21);

        let mut zero = bank();
        zero.trigger(max_wave(), VoiceKind::Wavetable, 48, 0).unwrap();
        assert_eq!(zero.mix_tick(), 0, "volume 0 is silent");
    }

    #[test]
    fn steals_the_oldest_voice_at_capacity() {
        let mut b = bank();
        let first = b.trigger(max_wave(), VoiceKind::Wavetable, 40, 15).unwrap();
        b.trigger(max_wave(), VoiceKind::Wavetable, 44, 15).unwrap();
        b.trigger(max_wave(), VoiceKind::Wavetable, 47, 15).unwrap();
        assert_eq!(b.active_count(), MAX_PREVIEW_VOICES);
        // A fourth trigger steals the oldest (note 40) slot.
        let fourth = b.trigger(max_wave(), VoiceKind::Wavetable, 52, 15).unwrap();
        assert_eq!(fourth, first, "the oldest slot is reused");
        assert_eq!(b.slot_note(fourth), Some(52));
        let notes: Vec<u8> = (0..MAX_PREVIEW_VOICES)
            .filter_map(|slot| b.slot_note(slot))
            .collect();
        assert!(!notes.contains(&40), "oldest voice was stolen: {notes:?}");
        assert_eq!(b.active_count(), MAX_PREVIEW_VOICES);
    }

    #[test]
    fn gated_voice_releases_itself() {
        let mut b = bank();
        b.trigger_gated(max_wave(), VoiceKind::Wavetable, 48, 15, 3).unwrap();
        b.mix_tick();
        b.mix_tick();
        assert!(b.is_active());
        b.mix_tick();
        assert!(!b.is_active(), "gated voice stops after its tick budget");
    }

    #[test]
    fn release_slot_if_only_stops_the_matching_note() {
        let mut b = bank();
        let slot = b.trigger(max_wave(), VoiceKind::Wavetable, 48, 15).unwrap();
        // A key-up carrying a stale note must not cut the voice.
        b.release_slot_if(slot, 49);
        assert!(b.is_active());
        b.release_slot_if(slot, 48);
        assert!(!b.is_active());
    }

    #[test]
    fn mix_clamps_to_the_dac_budget() {
        let mut b = bank();
        b.trigger(max_wave(), VoiceKind::Wavetable, 40, 15).unwrap();
        b.trigger(max_wave(), VoiceKind::Wavetable, 44, 15).unwrap();
        b.trigger(max_wave(), VoiceKind::Wavetable, 47, 15).unwrap();
        // 3 x 21 = 63: full scale, never past it.
        assert_eq!(b.mix_tick(), 63);
        // A fourth voice cannot push the mix past the 6-bit range.
        b.trigger(max_wave(), VoiceKind::Wavetable, 52, 15).unwrap();
        assert_eq!(b.mix_tick(), 63);
    }

    #[test]
    fn empty_data_plays_nothing() {
        let mut b = bank();
        assert_eq!(b.trigger(Arc::from(&[][..]), VoiceKind::Sample, 48, 15), None);
        assert!(!b.is_active());
    }

    #[test]
    fn max_voices_matches_every_target_channel_count() {
        // The audition must never claim more DAC budget than the target has
        // channels, and the mixer never clips by construction.
        for target in [Target::Th3V03, Target::Th3V04, Target::Th3V05] {
            let profile = target.profile();
            assert_eq!(
                MAX_PREVIEW_VOICES, profile.channels,
                "{target:?} channel count"
            );
            assert_eq!(
                profile.channels * profile.per_channel_max as usize,
                DAC_MAX as usize,
                "{target:?} mix budget"
            );
        }
    }

    #[test]
    fn wavetable_period_matches_the_freq_table() {
        // The preview must be in tune with the song: the phase accumulator has to
        // span one wave every `65536 / increment` ticks, using the shared table.
        let table = crate::engine::freq_table(Target::Th3V03);
        let note = 48u8;
        let inc = table[note as usize] as f64;
        assert!(inc > 0.0, "note {note} has a frequency");
        let mut b = PreviewBank::with_freq_table(table);
        b.trigger(square_wave(), VoiceKind::Wavetable, note, 15)
            .unwrap();

        let ticks = 4000;
        let mut prev = b.mix_tick();
        let mut flips = 0;
        for _ in 1..ticks {
            let amp = b.mix_tick();
            if amp != prev {
                flips += 1;
            }
            prev = amp;
        }
        // Two flips per wave, one wave every 65536 / inc ticks.
        let measured = 2.0 * ticks as f64 / flips as f64;
        let expected = 65536.0 / inc;
        assert!(
            (measured - expected).abs() / expected < 0.02,
            "phase period {measured:.1} ticks vs table {expected:.1}"
        );
    }

    #[test]
    fn gated_voice_lasts_its_tick_budget_at_the_host_rate() {
        // 2200 ticks at 160 CPU cycles per tick = 6250 ticks/s -> 352 ms.
        let mut b = bank();
        b.trigger_gated(max_wave(), VoiceKind::Wavetable, 48, 15, 2_200)
            .unwrap();
        let mut frames = 0u32;
        while b.is_active() {
            b.next_amp(48_000, 160.0);
            frames += 1;
            assert!(frames < 48_000, "the gate never expired");
        }
        let ms = frames as f64 * 1000.0 / 48_000.0;
        assert!((ms - 352.0).abs() < 5.0, "gate lasted {ms:.1} ms");
    }

    #[test]
    fn next_amp_holds_between_ticks() {
        let mut b = bank();
        b.trigger(max_wave(), VoiceKind::Wavetable, 48, 15).unwrap();
        // 48 kHz host rate, 160-cycle tick clock: ~3.33 host samples per tick.
        let amps: Vec<u8> = (0..10).map(|_| b.next_amp(48_000, 160.0)).collect();
        assert!(amps.last().copied().unwrap() > 0, "voices start sounding");
        let changes = amps.windows(2).filter(|w| w[0] != w[1]).count();
        assert!(changes > 0, "the DAC must update on ticks");
    }
}
