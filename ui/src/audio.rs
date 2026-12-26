//! One persistent cpal output stream shared by the song player and the keyboard
//! audition.
//!
//! Milestone 2 built the stream inside `start_playback_at` and *moved* the
//! [`Engine`] into the callback, so with the transport stopped there was no
//! audio thread at all (and `stop_playback` dropped the stream, tearing the
//! callback down). Audition must sound while stopped, so the stream is now
//! built once — lazily, on the first Play or the first note — and kept alive for
//! the app's lifetime. Both sound sources share it:
//!
//! - the song [`Engine`] (`Some` only while the transport is playing) or, on the
//!   opt-in emulated engine, the pre-rendered [`EmulatedPlayback`],
//! - a fixed-size [`PreviewBank`] of audition voices (the fast, target-unrestricted
//!   path used by the right-hand lists/editors),
//! - a fixed-size bank of pre-rendered **emulated** audition voices
//!   ([`EmulatedVoice`]): the pattern-grid audition in emulated mode renders the
//!   note through the catalog 6809 player and plays that buffer (decision 21
//!   addendum).
//!
//! They are summed on the same 6-bit DAC budget (`0..=63`) by [`AudioShared`],
//! exactly like the hardware mixer, and the callback reaches the state only with
//! `try_lock` so it is never blocked and never allocates. While neither source is
//! sounding the stream writes true silence (`0.0`) instead of the DAC bottom
//! rail, so a permanently open stream carries no DC offset.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::DeviceTrait;
use cpal::{FromSample, SizedSample, StreamConfig};
use olitracker_core::engine::{dac_to_sample, Engine};
use olitracker_core::preview::{PreviewBank, MAX_PREVIEW_VOICES};

use crate::app::{pack_position, PLAYHEAD_IDLE};

/// DAC full scale of the 6-bit output (3 channels x 21).
const DAC_MAX: u16 = 63;

/// Pre-rendered emulated 6809 output wrapped as a one-shot song source.
///
/// The buffer comes from [`olitracker_core::mc6809_player::Player`] already
/// resampled to the host rate (zero-order hold and `dac_to_sample`), so this
/// cursor only has to map each host-rate sample back to the 6-bit DAC scale
/// for [`AudioShared::next_dac`] to mix it with the preview voices. An
/// exhausted buffer is silent and reports inactive, so the callback can stop
/// emitting the DAC bottom rail.
pub struct EmulatedPlayback {
    samples: Vec<f32>,
    pos: usize,
}

impl EmulatedPlayback {
    /// Wrap one rendered buffer (host-rate frames from the emulated player).
    pub fn new(samples: Vec<f32>) -> Self {
        EmulatedPlayback { samples, pos: 0 }
    }

    /// True while at least one rendered frame remains.
    pub fn is_active(&self) -> bool {
        self.pos < self.samples.len()
    }

    /// One host-rate DAC value (`0..=63`), or `0` once the buffer is spent.
    pub fn next_dac(&mut self) -> u8 {
        let Some(&sample) = self.samples.get(self.pos) else {
            return 0;
        };
        self.pos += 1;
        sample_to_dac(sample)
    }

    /// Host-rate frames still unplayed. Used to pick which emulated audition
    /// voice to steal when every slot is busy (the oldest has the fewest left,
    /// because every voice renders the same bounded duration).
    pub fn remaining(&self) -> usize {
        self.samples.len().saturating_sub(self.pos)
    }
}

/// Simultaneous emulated audition voices: one per grid channel, the same DAC
/// budget [`PreviewBank`] uses.
pub const MAX_EMULATED_VOICES: usize = MAX_PREVIEW_VOICES;

/// One pre-rendered emulated catalog-player audition voice (decision 21
/// addendum).
///
/// The buffer is one bounded render of the auditioned note (the pattern-grid
/// audition renders before opening the stream, see
/// [`crate::app::EMULATED_AUDITION_SECONDS`]); the key-up **drops** it
/// instantly, so a released voice leaves the mix on the next sample (a DAC step
/// to the next source's level, not a fade). The voice has no gate of its own:
/// it ends when its buffer runs out or when it is released.
pub struct EmulatedVoice {
    playback: EmulatedPlayback,
    /// Note this voice was started for, so a stale key-up cannot cut a newer
    /// note that reused the same slot.
    note: u8,
}

impl EmulatedVoice {
    /// Wrap a rendered buffer as the audition of `note`.
    pub fn new(playback: EmulatedPlayback, note: u8) -> Self {
        EmulatedVoice { playback, note }
    }

    /// True while the rendered buffer still has frames left.
    pub fn is_active(&self) -> bool {
        self.playback.is_active()
    }

    /// The note this voice auditions.
    pub fn note(&self) -> u8 {
        self.note
    }

    /// Host-rate frames left in the render (steal-order key).
    fn remaining(&self) -> usize {
        self.playback.remaining()
    }
}

/// Inverse of [`dac_to_sample`] for the exact 63-level grid the emulator emits.
fn sample_to_dac(sample: f32) -> u8 {
    (((sample + 1.0) * 0.5) * DAC_MAX as f32)
        .round()
        .clamp(0.0, DAC_MAX as f32) as u8
}

/// State shared between the UI thread and the audio callback.
pub struct AudioShared {
    /// Song playback engine; `Some` while the transport is playing on the
    /// measured fast path (the default).
    pub engine: Option<Engine>,
    /// Pre-rendered emulated catalog-player song source; `Some` only while
    /// playing with the opt-in emulated engine. Never set together with `engine` in this
    /// milestone.
    pub emulated: Option<EmulatedPlayback>,
    /// Keyboard-audition voices (fixed size, no allocation while rendering).
    pub voices: PreviewBank,
    /// Emulated-mode grid-audition voices: one bounded catalog-player render
    /// each, dropped on key-up. Empty bank while the mode is Measured, so the
    /// ordinary path costs one branch per slice.
    pub emulated_voices: [Option<EmulatedVoice>; MAX_EMULATED_VOICES],
    /// Device sample rate, for the preview voices' own DAC tick clock.
    pub host_rate: u32,
    /// DAC tick clock (cycles) the preview voices advance at.
    pub tick_cycles: f64,
}

impl AudioShared {
    /// One mixed DAC value (`0..=63`) at the host rate: song plus preview
    /// voices, clipped to the same 6-bit range as the hardware.
    pub fn next_dac(&mut self) -> u8 {
        let song = match self.engine.as_mut() {
            Some(engine) => engine.next_dac(),
            None => self
                .emulated
                .as_mut()
                .map(EmulatedPlayback::next_dac)
                .unwrap_or(0),
        };
        let preview = self.voices.next_amp(self.host_rate, self.tick_cycles);
        let emulated_audition = self.next_emulated_audition();
        (song as u16 + preview as u16 + emulated_audition as u16).min(DAC_MAX) as u8
    }

    /// One host-rate DAC value of the emulated audition mix (`0..=63`), dropping
    /// every voice whose buffer just ended so the callback can go silent.
    fn next_emulated_audition(&mut self) -> u8 {
        let mut sum: u16 = 0;
        for slot in self.emulated_voices.iter_mut() {
            let Some(voice) = slot.as_mut() else {
                continue;
            };
            sum += voice.playback.next_dac() as u16;
            if !voice.is_active() {
                *slot = None;
            }
        }
        sum.min(DAC_MAX) as u8
    }

    /// Start one pre-rendered emulated audition voice for `note` and return its
    /// slot index.
    ///
    /// A free (or already-exhausted) slot is used first; when every slot is
    /// sounding, the voice with the fewest frames left — the oldest trigger,
    /// since every voice renders the same bounded duration — is stolen, matching
    /// [`PreviewBank`]'s steal-the-oldest rule. No allocation happens here beyond
    /// the render the caller already built.
    pub fn trigger_emulated_audition(&mut self, playback: EmulatedPlayback, note: u8) -> usize {
        let free = self
            .emulated_voices
            .iter()
            .position(|voice| voice.as_ref().map_or(true, |voice| !voice.is_active()));
        let slot = free.unwrap_or_else(|| {
            (0..MAX_EMULATED_VOICES)
                .min_by_key(|&i| {
                    self.emulated_voices[i]
                        .as_ref()
                        .map_or(0, EmulatedVoice::remaining)
                })
                .unwrap_or(0)
        });
        self.emulated_voices[slot] = Some(EmulatedVoice::new(playback, note));
        slot
    }

    /// Drop the emulated voice in `slot` if it still auditions `note` (a stale
    /// key-up must not cut a newer note).
    pub fn release_emulated_slot_if(&mut self, slot: usize, note: u8) {
        if self
            .emulated_voices
            .get(slot)
            .and_then(|voice| voice.as_ref())
            .is_some_and(|voice| voice.note() == note)
        {
            self.emulated_voices[slot] = None;
        }
    }

    /// Drop the emulated voice in `slot` unconditionally (channel mute).
    pub fn release_emulated_slot(&mut self, slot: usize) {
        if let Some(voice) = self.emulated_voices.get_mut(slot) {
            *voice = None;
        }
    }

    /// Emulated audition voices still sounding.
    pub fn active_emulated_count(&self) -> usize {
        self.emulated_voices
            .iter()
            .filter(|voice| voice.as_ref().is_some_and(EmulatedVoice::is_active))
            .count()
    }

    /// Release every keyboard-audition voice: the fast preview bank and the
    /// pre-rendered emulated renders alike.
    pub fn release_all_auditions(&mut self) {
        self.voices.release_all();
        for voice in self.emulated_voices.iter_mut() {
            *voice = None;
        }
    }

    /// True when neither the song nor an audition voice is sounding, so the
    /// callback can output true silence (`0.0`).
    ///
    /// An all-zero DAC would otherwise be `dac_to_sample(0) = -1.0` (the DAC's
    /// bottom rail, see [`dac_to_sample`]), which is the faithful mapping while
    /// something is playing but would leave a DC offset on a stream that is now
    /// open all the time.
    pub fn is_silent(&self) -> bool {
        self.engine.is_none()
            && self.emulated.as_ref().map_or(true, |e| !e.is_active())
            && !self.voices.is_active()
            && self.active_emulated_count() == 0
    }

    /// Row to publish to the UI playhead ([`PLAYHEAD_IDLE`] while stopped).
    pub fn playhead(&self) -> usize {
        match self.engine.as_ref() {
            Some(engine) => {
                let (order, row) = engine.position();
                pack_position(order, row)
            }
            None => PLAYHEAD_IDLE,
        }
    }
}

/// Build the output stream for a concrete sample type. The mix is mono, so its
/// single sample is copied into every channel of each device frame.
pub fn build_stream<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    shared: Arc<Mutex<AudioShared>>,
    channels: usize,
    playhead: Arc<AtomicUsize>,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: SizedSample + FromSample<f32>,
{
    // Last written sample, repeated if the UI thread happens to hold the lock
    // (the callback must never block or allocate).
    let mut last = 0.0f32;
    device.build_output_stream(
        config,
        move |data: &mut [T], _info: &cpal::OutputCallbackInfo| {
            // One lock per callback: a single miss repeats the previous sample
            // for this whole buffer instead of glitching mid-buffer.
            match shared.try_lock() {
                Ok(mut guard) => {
                    let mut silent = guard.is_silent();
                    // The measured engine stays active for the whole buffer;
                    // only the device-less sources (preview gates or a bounded
                    // emulated render) can fall silent partway through it.
                    let can_fall_silent = guard.engine.is_none();
                    for frame in data.chunks_mut(channels) {
                        if can_fall_silent && !silent && guard.is_silent() {
                            silent = true;
                        }
                        last = if silent { 0.0 } else { dac_to_sample(guard.next_dac()) };
                        let value = T::from_sample(last);
                        for out in frame.iter_mut() {
                            *out = value;
                        }
                    }
                    playhead.store(guard.playhead(), Ordering::Relaxed);
                }
                Err(_) => {
                    // Contention: hold the previous sample, drop nothing.
                    let value = T::from_sample(last);
                    for out in data.iter_mut() {
                        *out = value;
                    }
                }
            }
        },
        |err| eprintln!("olitracker: audio stream error: {err}"),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use olitracker_core::engine::freq_table;
    use olitracker_core::preview::{VoiceKind, MAX_PREVIEW_VOICES};
    use olitracker_core::song::{Song, Target};

    /// A max-amplitude wavetable: every tick yields `WAVE_MAX` (21).
    fn max_wave() -> Arc<[u8]> {
        Arc::from(vec![21u8; 256].into_boxed_slice())
    }

    /// 256-cell square wave (period = 2 x 128 cells at the same increment).
    fn square_wave() -> Arc<[u8]> {
        Arc::from(
            (0..256)
                .map(|i| if i < 128 { 21u8 } else { 0 })
                .collect::<Vec<u8>>()
                .into_boxed_slice(),
        )
    }

    fn shared(engine: Option<Engine>) -> AudioShared {
        AudioShared {
            engine,
            emulated: None,
            voices: PreviewBank::with_freq_table(freq_table(Target::Th3V03)),
            emulated_voices: std::array::from_fn(|_| None),
            host_rate: 48_000,
            tick_cycles: 160.0,
        }
    }

    /// A one-note song on channel 0 (square wave, full volume).
    fn one_note_song() -> Song {
        let mut song = Song::new(Target::Th3V03);
        song.patterns[0][0].rows[0].note = Some(36);
        song.patterns[0][0].rows[0].instrument = Some(0);
        song.patterns[0][0].rows[0].volume = Some(15);
        song
    }

    fn render(shared: &mut AudioShared, frames: usize) -> Vec<u8> {
        (0..frames).map(|_| shared.next_dac()).collect()
    }

    #[test]
    fn mixer_sums_song_and_preview_inside_the_dac_range() {
        let engine = Engine::new(Arc::new(one_note_song()), 48_000, true);
        let mut shared = shared(Some(engine));

        let song_only = render(&mut shared, 2000);
        assert!(song_only.iter().any(|&d| d > 0), "the song sounds");
        assert!(
            song_only.iter().all(|&d| d <= 21),
            "one channel alone stays within 21"
        );

        for _ in 0..MAX_PREVIEW_VOICES {
            shared
                .voices
                .trigger(max_wave(), VoiceKind::Wavetable, 48, 15)
                .unwrap();
        }
        let mixed = render(&mut shared, 2000);
        assert!(mixed.iter().all(|&d| d <= 63), "never past the 6-bit range");
        assert!(mixed.contains(&63), "song + 3 voices reach full scale");
    }

    #[test]
    fn preview_sounds_with_the_transport_stopped() {
        // The whole point of the persistent stream: audition without Play.
        let mut shared = shared(None);
        assert_eq!(shared.next_dac(), 0, "silent while nothing is sounding");
        shared
            .voices
            .trigger(max_wave(), VoiceKind::Wavetable, 48, 15)
            .unwrap();
        let preview = render(&mut shared, 500);
        assert!(preview.iter().any(|&d| d > 0), "audition sounds while stopped");
        shared.voices.release_all();
        let after = render(&mut shared, 100);
        assert!(after.iter().all(|&d| d == 0), "released voices are silent");
    }

    #[test]
    fn idle_stream_is_true_silence() {
        // Nothing playing and nothing held: no DAC bottom-rail DC on the device.
        let mut shared = shared(None);
        assert!(shared.is_silent());
        shared
            .voices
            .trigger(max_wave(), VoiceKind::Wavetable, 48, 15)
            .unwrap();
        assert!(!shared.is_silent(), "a held note is not silence");
        shared.voices.release_all();
        assert!(shared.is_silent());
        shared.engine = Some(Engine::new(Arc::new(one_note_song()), 48_000, true));
        assert!(!shared.is_silent(), "the transport is never silence");
    }

    // --- Emulated grid-audition voices (decision 21 addendum) --------------

    /// A rendered buffer holding DAC value `dac` for `frames` host frames.
    fn emulated_buffer(dac: u8, frames: usize) -> EmulatedPlayback {
        EmulatedPlayback::new(vec![dac_to_sample(dac); frames])
    }

    #[test]
    fn emulated_audition_voice_sounds_and_drops_on_release() {
        let mut shared = shared(None);
        assert!(shared.is_silent(), "nothing sounding yet");
        let slot = shared.trigger_emulated_audition(emulated_buffer(21, 100), 48);
        assert_eq!(shared.active_emulated_count(), 1);
        assert!(!shared.is_silent(), "a rendered note is not silence");
        assert_eq!(shared.next_dac(), 21, "the render plays at its own level");
        // A stale key-up (another note) must not cut this voice.
        shared.release_emulated_slot_if(slot, 49);
        assert_eq!(shared.active_emulated_count(), 1);
        shared.release_emulated_slot_if(slot, 48);
        assert_eq!(shared.active_emulated_count(), 0);
        assert_eq!(shared.next_dac(), 0, "the key-up drops the voice, no fade");
        assert!(shared.is_silent());
    }

    #[test]
    fn emulated_audition_buffer_ends_by_itself() {
        let mut shared = shared(None);
        shared.trigger_emulated_audition(emulated_buffer(9, 3), 48);
        assert_eq!(render(&mut shared, 2), vec![9, 9]);
        assert!(!shared.is_silent(), "one frame left");
        assert_eq!(shared.next_dac(), 9);
        assert_eq!(shared.active_emulated_count(), 0, "the spent voice is dropped");
        assert!(shared.is_silent(), "a spent render leaves the stream silent");
    }

    #[test]
    fn emulated_audition_steals_the_oldest_voice_at_capacity() {
        let mut shared = shared(None);
        let first = shared.trigger_emulated_audition(emulated_buffer(21, 50), 40);
        for note in [44u8, 47] {
            shared.trigger_emulated_audition(emulated_buffer(21, 200), note);
        }
        assert_eq!(shared.active_emulated_count(), MAX_EMULATED_VOICES);
        // One mixed frame: the oldest render now has the fewest frames left.
        shared.next_dac();
        let fourth = shared.trigger_emulated_audition(emulated_buffer(21, 500), 52);
        assert_eq!(fourth, first, "the oldest slot is reused");
        let note = shared.emulated_voices[fourth].as_ref().map(|v| v.note());
        assert_eq!(note, Some(52), "the stolen slot audits the new note");
        assert_eq!(
            shared.active_emulated_count(),
            MAX_EMULATED_VOICES,
            "still one voice per slot"
        );
    }

    #[test]
    fn emulated_audition_mixes_with_the_song_on_the_same_dac_budget() {
        let mut shared = shared(None);
        shared.emulated = Some(EmulatedPlayback::new(vec![dac_to_sample(42); 8]));
        shared.trigger_emulated_audition(emulated_buffer(10, 8), 48);
        assert_eq!(
            shared.next_dac(),
            52,
            "the emulated song and audition share the 63-step budget"
        );
        // A louder render clips at full scale instead of overflowing.
        shared.trigger_emulated_audition(emulated_buffer(30, 8), 50);
        assert_eq!(shared.next_dac(), 63);
    }

    #[test]
    fn release_all_auditions_clears_both_banks() {
        let mut shared = shared(None);
        shared
            .voices
            .trigger(max_wave(), VoiceKind::Wavetable, 48, 15)
            .unwrap();
        shared.trigger_emulated_audition(emulated_buffer(21, 100), 48);
        assert!(!shared.is_silent());
        shared.release_all_auditions();
        assert_eq!(shared.active_emulated_count(), 0, "emulated renders cut");
        assert!(!shared.voices.is_active(), "preview voices cut");
        assert!(shared.is_silent());
        assert_eq!(shared.next_dac(), 0);
    }

    #[test]
    fn playhead_is_idle_while_stopped() {
        let mut shared = shared(None);
        assert_eq!(shared.playhead(), PLAYHEAD_IDLE);
        shared.engine = Some(Engine::new(Arc::new(one_note_song()), 48_000, true));
        assert_eq!(shared.playhead(), pack_position(0, 0));
    }

    /// Hardware smoke test: builds the real output stream and plays a short
    /// chord through it. Ignored by default (it needs an output device and it
    /// makes sound):
    ///
    /// ```text
    /// cargo test -p olitracker-ui -- --ignored audio_device_renders_the_preview
    /// ```
    ///
    /// A gated voice only ends when the audio callback ticks the bank, so this
    /// fails if the device path is broken.
    #[test]
    #[ignore = "needs an audio output device"]
    fn audio_device_renders_the_preview() {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
        use std::time::Duration;

        let host = cpal::default_host();
        let device = host.default_output_device().expect("output device");
        let supported = device.default_output_config().expect("output config");
        let config = supported.config();
        let channels = (config.channels as usize).max(1);

        let shared = Arc::new(Mutex::new(AudioShared {
            engine: None,
            emulated: None,
            voices: PreviewBank::with_freq_table(freq_table(Target::Th3V03)),
            emulated_voices: std::array::from_fn(|_| None),
            host_rate: config.sample_rate.0,
            tick_cycles: 160.0,
        }));
        let playhead = Arc::new(AtomicUsize::new(PLAYHEAD_IDLE));
        let build = |format| match format {
            cpal::SampleFormat::F32 => build_stream::<f32>(
                &device,
                &config,
                Arc::clone(&shared),
                channels,
                Arc::clone(&playhead),
            ),
            cpal::SampleFormat::I16 => build_stream::<i16>(
                &device,
                &config,
                Arc::clone(&shared),
                channels,
                Arc::clone(&playhead),
            ),
            cpal::SampleFormat::U16 => build_stream::<u16>(
                &device,
                &config,
                Arc::clone(&shared),
                channels,
                Arc::clone(&playhead),
            ),
            other => panic!("unsupported sample format {other:?}"),
        };
        let stream = build(supported.sample_format()).expect("stream builds");
        stream.play().expect("stream starts");

        // A C-E-G chord (a square wave so the pitch is audible and analysable)
        // held for ~450 ms of DAC ticks.
        for note in [36u8, 40, 43] {
            shared
                .lock()
                .unwrap()
                .voices
                .trigger_gated(square_wave(), VoiceKind::Wavetable, note, 15, 2_200)
                .expect("voice slot");
        }
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(
            shared.lock().unwrap().voices.active_count(),
            0,
            "the audio callback never consumed the gated voices"
        );
    }
}
