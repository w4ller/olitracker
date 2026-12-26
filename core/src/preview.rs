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
//! The module also builds the throwaway one-note [`Song`] ([`audition_song`])
//! that the real catalog 6809 player renders in emulated mode: the UI's grid
//! audition hands the resolved note, instrument and volume to
//! [`crate::mc6809_player::Player::render_authored`] through it instead of
//! opening a preview voice.
//!
//! [`quantize_wavetable`]: crate::song::quantize_wavetable
//! [`resolved_sample_data`]: crate::song::resolved_sample_data

use std::sync::Arc;

use crate::freq;
use crate::song::{Effect, Pattern, Song, WAVE_MAX};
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
    /// PCM sample increments (16.16, note 51 = `0x1_0000`) of the current song:
    /// `freq::pcm_increment` for an authored song, the imported 0x06 file's own
    /// table when `Song::th3_v06` carries one.
    pcm_increments: [u32; 97],
    /// Monotonic trigger counter used to steal the oldest voice.
    age: u64,
    /// Host-rate -> DAC-tick accumulator for the preview voices.
    cycle_acc: f64,
    /// Last mixed preview amplitude (zero-order hold between DAC ticks).
    dac: u8,
}

/// Canonical PCM increment table: `freq::pcm_increment` for notes `0..96`, 0 at
/// `NOTE_PAUSE` (96) — the table `engine::authored_v06_assets` synthesizes.
pub fn canonical_pcm_increments() -> [u32; 97] {
    let mut table = [0u32; 97];
    for (n, slot) in table.iter_mut().enumerate().take(96) {
        *slot = freq::pcm_increment(n as u8);
    }
    table
}

impl PreviewBank {
    /// An empty bank using `freq_table` (see [`crate::engine::freq_table`]) and
    /// the canonical PCM increments ([`canonical_pcm_increments`]).
    pub fn with_freq_table(freq_table: [u16; 97]) -> Self {
        Self::with_tables(freq_table, canonical_pcm_increments())
    }

    /// An empty bank with both tables owned (frequency counters and PCM
    /// increments), so triggering a note does no table lookup outside the bank.
    pub fn with_tables(freq_table: [u16; 97], pcm_increments: [u32; 97]) -> Self {
        PreviewBank {
            voices: [None, None, None],
            freq_table,
            pcm_increments,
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

    /// Replace the PCM increment table (an imported 0x06 file's own table, or
    /// [`canonical_pcm_increments`] for everything else).
    pub fn set_pcm_increments(&mut self, pcm_increments: [u32; 97]) {
        self.pcm_increments = pcm_increments;
    }

    /// PCM increment a sample voice for `note` would use right now.
    pub fn pcm_increment(&self, note: u8) -> u32 {
        self.pcm_increments
            .get(note as usize)
            .copied()
            .unwrap_or(0)
    }

    /// Frequency counter a wavetable voice for `note` would start with.
    pub fn freq(&self, note: u8) -> u16 {
        self.freq_table.get(note as usize).copied().unwrap_or(0)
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
            inc: self.pcm_increment(note),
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

/// One grid-audition cell of the throwaway [`Song`] the catalog 6809 player
/// renders ([`audition_song`]).
///
/// `row` is the pattern row inside the mini song's single order. The pattern
/// grid with a note right now only fills row 0; the slice shape is the
/// multi-row hook for instrument automations (a note followed by per-row effect
/// cells).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuditionCell {
    /// Grid channel (`0..Target::channel_count()`; out-of-range is ignored).
    pub channel: usize,
    /// Row inside the mini song's one order (`0`-based).
    pub row: usize,
    /// `0..=95` semitone, `96` = note off/pause, `None` = the channel's running
    /// state (empty row).
    pub note: Option<u8>,
    /// Instrument index in the real song's instrument list (`None` = keep).
    pub instrument: Option<u8>,
    /// Volume `0..=15` (`None` = keep the player's running level).
    pub volume: Option<u8>,
    /// Column-0 effect, already filtered by the caller to what the target
    /// exports (see [`audition_song`]).
    pub effect: Option<Effect>,
}

/// Pattern length (rows) of the throwaway audition song.
///
/// 64 rows is the same default a real [`Song`] uses, keeps the row count inside
/// the u8 `play_lengths` the 0x06 player table stores, and is long enough that
/// an ordinary song's tempo never wraps the pattern (and so retriggers the note)
/// inside the 0.5 s emulated render: 64 rows at 4 rows/beat and 255 BPM last
/// 3.8 s. Empty trailing rows cost nothing in the payload: the frozen exporters
/// RLE-compress them and the 0x06 serializer folds them into the record's
/// `repeat`.
pub const AUDITION_PATTERN_LENGTH: usize = 64;

/// Build the throwaway [`Song`] a catalog 6809 player renders for a grid
/// audition ([`crate::mc6809_player::Player::render_authored`]).
///
/// The mini song keeps the real song's **target, tempo and assets verbatim**
/// (`bpm`, `rows_per_beat`, `tempo_mode`, `instruments`, `wavetables`,
/// `samples`), so the exporter/serializer writes the same tables and resolves
/// the same instrument/sample indices as for the real song, and every variant's
/// channel rules hold unchanged (`0x04`/`0x06` channel index 2 is the PCM
/// channel, channels 0/1 are wavetable-only). Everything else is a single
/// order `[[0, 0, 0]]` of one sparse pattern per channel holding `cells`.
///
/// `th3_v06` and `v06_raw` are cleared: the mini song is always **authored**, so
/// `render_authored` serializes it (`th3::export` / `serialize_v06`) instead of
/// replaying an imported file's retained payload — which would be the whole
/// file, not the auditioned note. For an imported 0x06 file that also means the
/// mini song uses the **canonical** 0x06 tables rather than the file's own
/// `pcm_increments`/`freq`/`volume_rows`. The caller filters `effect` (see
/// [`audition_effect`]) because a copied `0x0D` break would truncate the order
/// to one row (retriggering the note every row) and a `0xF0` tempo would
/// rewrite the tempo map.
///
/// Pure data construction: no `.olt`, undo, or session state is touched, and the
/// result is dropped as soon as the render completes.
pub fn audition_song(song: &Song, cells: &[AuditionCell]) -> Song {
    let highest = cells.iter().map(|cell| cell.row).max().unwrap_or(0);
    let len = AUDITION_PATTERN_LENGTH.max(highest.saturating_add(1));
    let mut patterns: Vec<Vec<Pattern>> = (0..song.target.channel_count())
        .map(|_| vec![Pattern::new(len)])
        .collect();
    for cell in cells {
        let Some(row) = patterns
            .get_mut(cell.channel)
            .and_then(|channel| channel.first_mut())
            .and_then(|pat| pat.rows.get_mut(cell.row))
        else {
            continue;
        };
        row.note = cell.note;
        row.instrument = cell.instrument;
        row.volume = cell.volume.map(|v| v.min(15));
        row.set_effect(0, cell.effect);
    }
    Song {
        name: song.name.clone(),
        author: song.author.clone(),
        target: song.target,
        bpm: song.bpm,
        rows_per_beat: song.rows_per_beat,
        tempo_mode: song.tempo_mode,
        pattern_length: len,
        effect_columns: 1,
        instruments: song.instruments.clone(),
        wavetables: song.wavetables.clone(),
        samples: song.samples.clone(),
        patterns,
        orders: vec![[0, 0, 0]],
        th3_v06: None,
        v06_raw: None,
    }
}

/// Column-0 effect an audition cell may carry, filtered to what the target
/// actually plays AND what is safe in a one-order audition pattern.
///
/// Keeps only effects the target's [`TargetProfile::allowed_effects`] lists —
/// the 0x06 per-tick effects (`0x00` arpeggio, `0x01`/`0x02` slides) on 0x06,
/// nothing on 0x03/0x04/0x05 — and drops the structural ones:
///
/// - [`EFFECT_BREAK`] (`0x0D`) ends the order at its own row, which in a
///   single-note mini song would wrap the player back to row 0 and retrigger the
///   note every row;
/// - [`EFFECT_BPM`] (`0xF0`) rewrites the tempo map of the audition instead of
///   sounding like the song it came from.
///
/// The 0x06 serializer keeps a copied effect in its per-channel effect memory
/// and re-emits it on every held row (`record.repeat`), so a note carrying an
/// arpeggio or a slide sustains that effect for the whole bounded render.
///
/// [`TargetProfile::allowed_effects`]: crate::song::TargetProfile::allowed_effects
pub fn audition_effect(song: &Song, effect: Option<Effect>) -> Option<Effect> {
    let effect = effect?;
    if !song.target.profile().allowed_effects.contains(&effect.kind) {
        return None;
    }
    if effect.kind == crate::song::EFFECT_BREAK || effect.kind == crate::song::EFFECT_BPM {
        return None;
    }
    Some(effect)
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
    fn custom_pcm_increments_step_the_sample_voice() {
        // An imported 0x06 file carries its own 97-entry PCM increment table:
        // the bank must step sample voices with it, not with the canonical one.
        let mut b = bank();
        let mut inc = canonical_pcm_increments();
        inc[48] = 0x4_0000; // 4 bytes per DAC tick at note 48
        b.set_pcm_increments(inc);
        assert_eq!(b.pcm_increment(48), 0x4_0000);
        let data: Arc<[u8]> = Arc::from(vec![10u8; 13].into_boxed_slice());
        b.trigger(data, VoiceKind::Sample, 48, 15).unwrap();
        // Indices 4, 8, 12 on the first three ticks, then 16 is past the end.
        for _ in 0..3 {
            b.mix_tick();
        }
        assert!(b.is_active());
        b.mix_tick();
        assert!(
            !b.is_active(),
            "the custom increment (4 bytes/tick) must end a 13-byte sample after 3 ticks"
        );
    }

    #[test]
    fn canonical_increments_match_freq_table_and_zero_pause() {
        let inc = canonical_pcm_increments();
        assert_eq!(inc.len(), 97);
        for n in 0..96u8 {
            assert_eq!(inc[n as usize], freq::pcm_increment(n), "note {n}");
        }
        assert_eq!(inc[96], 0, "note 96 (OFF) never steps a sample");
        // `with_freq_table` defaults to the same canonical table.
        let b = PreviewBank::with_freq_table(flat_table(0));
        assert_eq!(b.pcm_increment(51), 0x1_0000, "note 51 is the PCM root");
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

    // --- Emulated-mode grid audition mini song (decision 21 addendum) -------

    /// A 0x04/0x06-shaped song: the default square wavetable instrument plus a
    /// sample instrument on index 1, with a non-default tempo and tempo mode so
    /// the "kept verbatim" assertions bite.
    fn song_with_sample_and_wave(target: Target) -> Song {
        let mut song = Song::new(target);
        song.bpm = 135;
        song.rows_per_beat = 6;
        song.tempo_mode = crate::song::TempoMode::Exact;
        song.pattern_length = 32;
        song.samples.push(crate::song::Sample {
            name: "pcm".into(),
            data: vec![5, 9, 21, 0, 3, 7, 11, 2],
            source: None,
            loop_start: None,
        });
        song.instruments.push(crate::song::Instrument {
            name: "pcm".into(),
            source: crate::song::InstrumentSource::Sample(0),
            volume: 9,
        });
        song
    }

    fn cell(
        channel: usize,
        row: usize,
        note: u8,
        instrument: Option<u8>,
        volume: Option<u8>,
        effect: Option<Effect>,
    ) -> AuditionCell {
        AuditionCell {
            channel,
            row,
            note: Some(note),
            instrument,
            volume,
            effect,
        }
    }

    #[test]
    fn audition_song_keeps_target_tempo_and_assets() {
        let song = song_with_sample_and_wave(Target::Th3V06);
        let mini = audition_song(&song, &[cell(2, 0, 48, Some(1), Some(9), None)]);
        assert_eq!(mini.target, song.target, "the target drives the exporter");
        assert_eq!(mini.bpm, 135, "the note plays at the song's tempo");
        assert_eq!(mini.rows_per_beat, 6);
        assert_eq!(mini.tempo_mode, crate::song::TempoMode::Exact);
        assert_eq!(mini.effect_columns, 1);
        assert_eq!(mini.instruments.len(), song.instruments.len());
        for (a, b) in mini.instruments.iter().zip(&song.instruments) {
            assert_eq!(a.source, b.source, "instrument indices resolve the same");
            assert_eq!(a.volume, b.volume);
        }
        assert_eq!(mini.wavetables.len(), song.wavetables.len());
        assert_eq!(mini.wavetables[0].points, song.wavetables[0].points);
        assert_eq!(mini.samples.len(), song.samples.len());
        assert_eq!(mini.samples[0].data, song.samples[0].data);
        assert_eq!(mini.samples[0].loop_start, song.samples[0].loop_start);
        assert!(
            mini.th3_v06.is_none() && mini.v06_raw.is_none(),
            "the mini song is authored: an imported payload must not be replayed"
        );
        assert_eq!(mini.orders, vec![[0, 0, 0]]);
        assert_eq!(mini.pattern_length, AUDITION_PATTERN_LENGTH);
        assert_eq!(mini.patterns.len(), 3, "one pattern per channel");
        for channel in &mini.patterns {
            assert_eq!(channel.len(), 1);
            assert_eq!(channel[0].rows.len(), AUDITION_PATTERN_LENGTH);
        }
        let row = &mini.patterns[2][0].rows[0];
        assert_eq!(row.note, Some(48));
        assert_eq!(row.instrument, Some(1));
        assert_eq!(row.volume, Some(9));
        assert_eq!(row.primary_effect(), None);
        assert!(mini.patterns[0][0].is_empty(), "channel 0 stays silent");
        assert!(mini.patterns[1][0].is_empty(), "channel 1 stays silent");
        assert!(
            mini.patterns[2][0].rows[1..].iter().all(|r| r.is_empty()),
            "only the auditioned row carries the note"
        );
    }

    #[test]
    fn audition_song_places_every_cell_and_grows_past_the_default_length() {
        let song = song_with_sample_and_wave(Target::Th3V06);
        let arp = Effect {
            kind: 0x00,
            param: 0x37,
        };
        let mini = audition_song(
            &song,
            &[
                cell(0, 0, 36, Some(0), Some(15), None),
                cell(0, 4, 43, None, None, Some(arp)),
                cell(9, 0, 50, None, None, None), // out of range: ignored
            ],
        );
        let ch0 = &mini.patterns[0][0];
        assert_eq!(ch0.rows[0].note, Some(36));
        assert_eq!(ch0.rows[0].volume, Some(15));
        assert_eq!(ch0.rows[4].note, Some(43));
        assert_eq!(ch0.rows[4].primary_effect(), Some(arp));
        assert_eq!(mini.pattern_length, AUDITION_PATTERN_LENGTH);

        let long = AUDITION_PATTERN_LENGTH + 3;
        let grown = audition_song(&song, &[cell(1, long, 40, None, None, None)]);
        assert_eq!(grown.pattern_length, long + 1);
        assert_eq!(grown.patterns[1][0].rows.len(), long + 1);
        assert_eq!(grown.patterns[1][0].rows[long].note, Some(40));
        assert_eq!(grown.patterns[0][0].rows.len(), long + 1);
    }

    #[test]
    fn audition_effect_keeps_per_tick_effects_and_drops_structural_ones() {
        let v06 = song_with_sample_and_wave(Target::Th3V06);
        let arp = Effect {
            kind: 0x00,
            param: 0x37,
        };
        assert_eq!(audition_effect(&v06, Some(arp)), Some(arp));
        let slide = Effect {
            kind: 0x01,
            param: 1,
        };
        assert_eq!(audition_effect(&v06, Some(slide)), Some(slide));
        assert_eq!(
            audition_effect(
                &v06,
                Some(Effect {
                    kind: crate::song::EFFECT_BPM,
                    param: 120,
                })
            ),
            None,
            "a tempo change must not rewrite the audition tempo map"
        );

        // 0x03/0x04 only allow break/BPM, so nothing survives the filter — a
        // copied break would wrap the one-order pattern and retrigger the note.
        for target in [Target::Th3V03, Target::Th3V04] {
            let song = song_with_sample_and_wave(target);
            assert_eq!(audition_effect(&song, Some(arp)), None, "{target:?}");
            assert_eq!(
                audition_effect(
                    &song,
                    Some(Effect {
                        kind: crate::song::EFFECT_BREAK,
                        param: 0,
                    })
                ),
                None,
                "{target:?}"
            );
        }
        assert_eq!(audition_effect(&v06, None), None);
    }

    /// Back from the normalized `f32` render to the 6-bit DAC values the
    /// exporter wrote (inverse of `engine::dac_to_sample`).
    fn rendered_dac(samples: &[f32]) -> Vec<u8> {
        samples
            .iter()
            .map(|s| (((s + 1.0) * 0.5) * 63.0).round().clamp(0.0, 63.0) as u8)
            .collect()
    }

    /// Render `seconds` of `mini` through its own catalog player at 48 kHz.
    fn render_song_authored(
        mini: &Song,
        seconds: f64,
    ) -> Result<Vec<f32>, crate::mc6809_player::PlayerError> {
        let spec = crate::mc6809_player::spec_for_variant(mini.target.variant_id())
            .expect("every catalog variant has a spec");
        let player = crate::mc6809_player::Player::from_spec(spec)
            .expect("the catalog player builds from its own spec");
        player.render_authored(mini, seconds, 48_000)
    }

    /// Render 20 ms of an auditioned note through the real catalog player.
    fn render_audition(target: Target, cells: &[AuditionCell]) -> Vec<u8> {
        let song = song_with_sample_and_wave(target);
        let mini = audition_song(&song, cells);
        let rendered = render_song_authored(&mini, 0.02).expect("the mini song must fit the budget");
        rendered_dac(&rendered)
    }

    #[test]
    fn emulated_audition_sounds_the_note_for_every_catalog_variant() {
        // Wavetable note on channel 0 and (0x04/0x06) sample note on the PCM
        // channel 2, translated through the real player's renderer.
        let cases: [(Target, usize, u8); 5] = [
            (Target::Th3V03, 0, 0),
            (Target::Th3V04, 0, 0),
            (Target::Th3V06, 0, 0),
            (Target::Th3V04, 2, 1),
            (Target::Th3V06, 2, 1),
        ];
        for (target, channel, instrument) in cases {
            let dac = render_audition(
                target,
                &[cell(channel, 0, 48, Some(instrument), Some(15), None)],
            );
            assert!(
                dac.iter().skip(1).any(|&d| d > 0),
                "{target:?} ch{channel} produced no sound"
            );
        }
    }

    #[test]
    fn emulated_audition_carries_the_06_arpeggio_into_the_render() {
        let arp = Effect {
            kind: 0x00,
            param: 0x37,
        };
        let song = song_with_sample_and_wave(Target::Th3V06);
        let plain_song = audition_song(&song, &[cell(0, 0, 48, Some(0), Some(15), None)]);
        let arp_song = audition_song(&song, &[cell(0, 0, 48, Some(0), Some(15), Some(arp))]);
        let plain_payload = crate::th3_v06::serialize_v06(&plain_song).unwrap();
        let arp_payload = crate::th3_v06::serialize_v06(&arp_song).unwrap();
        assert_ne!(
            plain_payload, arp_payload,
            "the copied arpeggio must reach the serialized payload"
        );
        // 150 ms covers several 0x06 ticks (6 ticks per row at 135 BPM).
        let plain = rendered_dac(
            &render_song_authored(&plain_song, 0.15).expect("the plain mini song renders"),
        );
        let arped =
            rendered_dac(&render_song_authored(&arp_song, 0.15).expect("the arp mini song renders"));
        assert_ne!(plain, arped, "the copied arpeggio must reach the player");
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
