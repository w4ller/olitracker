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
//! - the song [`Engine`] (`Some` only while the transport is playing),
//! - a fixed-size [`PreviewBank`] of audition voices.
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
use olitracker_core::preview::PreviewBank;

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
        (song as u16 + preview as u16).min(DAC_MAX) as u8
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
