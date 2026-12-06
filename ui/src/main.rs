//! olitracker-ui: egui frontend. Milestone 2: transport panel (target, BPM,
//! pattern length) + real-time audio preview via `cpal`; pattern grid is still
//! a stub.

use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, StreamConfig};
use eframe::egui;
use olitracker_core::engine::{Engine, Timing};
use olitracker_core::song::{Pattern, Song, Target, TempoMode};

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1024.0, 720.0]),
        ..Default::default()
    };
    eframe::run_native(
        "olitracker",
        options,
        Box::new(|_cc| Box::new(OliTrackerApp::default())),
    )
}

/// Audible placeholder song (C major arpeggio on ch0, bass drone on ch1) so the
/// Play button produces sound before the pattern editor exists. The instrument
/// is the square wavetable created by [`Song::new`]; this mirrors the headless
/// demo fixture in `core/tests/render_and_export.rs`.
fn preview_song() -> Song {
    let mut song = Song::new(Target::Th3V03);
    song.name = "preview".into();
    song.pattern_length = 16;
    song.patterns = vec![
        vec![Pattern::new(16)],
        vec![Pattern::new(16)],
        vec![Pattern::new(16)],
    ];

    for (i, note) in [36u8, 40, 43, 48].iter().enumerate() {
        let row = &mut song.patterns[0][0].rows[i * 4];
        row.note = Some(*note);
        row.instrument = Some(0);
        row.volume = Some(15);
    }

    let bass = &mut song.patterns[1][0].rows[0];
    bass.note = Some(24);
    bass.instrument = Some(0);

    song
}

struct OliTrackerApp {
    song: Song,
    /// Active cpal output stream; `Some` while previewing. Dropping it stops audio.
    stream: Option<cpal::Stream>,
    /// Last audio error, surfaced in the transport bar.
    audio_error: Option<String>,
}

impl Default for OliTrackerApp {
    fn default() -> Self {
        OliTrackerApp {
            song: preview_song(),
            stream: None,
            audio_error: None,
        }
    }
}

impl OliTrackerApp {
    /// Snapshot the song into an `Arc` and start a looping cpal stream whose
    /// callback owns the [`Engine`]. Any previous stream is dropped first, so
    /// pressing Play while playing simply restarts preview.
    fn start_playback(&mut self) {
        self.stream = None;
        self.audio_error = None;

        let host = cpal::default_host();
        let device = match host.default_output_device() {
            Some(device) => device,
            None => {
                self.audio_error = Some("no default audio output device".to_owned());
                return;
            }
        };
        let supported = match device.default_output_config() {
            Ok(config) => config,
            Err(err) => {
                self.audio_error = Some(format!("no default output config: {err}"));
                return;
            }
        };

        let format = supported.sample_format();
        let config = supported.config();
        let channels = (config.channels as usize).max(1);
        // Run the engine at the device rate; per-variant timing constants still
        // come from `Timing::for_target`.
        let engine = Engine::new(Arc::new(self.song.clone()), config.sample_rate.0, true);

        let built = match format {
            SampleFormat::F32 => build_stream::<f32>(&device, &config, engine, channels),
            SampleFormat::I16 => build_stream::<i16>(&device, &config, engine, channels),
            SampleFormat::U16 => build_stream::<u16>(&device, &config, engine, channels),
            other => {
                self.audio_error =
                    Some(format!("unsupported output sample format {other:?} (f32/i16/u16 only)"));
                return;
            }
        };

        match built {
            Ok(stream) => match stream.play() {
                Ok(()) => self.stream = Some(stream),
                Err(err) => self.audio_error = Some(format!("cannot start audio stream: {err}")),
            },
            Err(err) => self.audio_error = Some(format!("cannot build audio stream: {err}")),
        }
    }

    fn stop_playback(&mut self) {
        // Dropping the stream tears down the callback thread.
        self.stream = None;
        self.audio_error = None;
    }
}

/// Build an output stream for a concrete sample type. The engine is mono, so its
/// single sample is copied into every channel of each device frame.
fn build_stream<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    engine: Engine,
    channels: usize,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: SizedSample + FromSample<f32>,
{
    let mut engine = engine;
    device.build_output_stream(
        config,
        move |data: &mut [T], _info: &cpal::OutputCallbackInfo| {
            write_mono(data, channels, &mut engine);
        },
        |err| eprintln!("olitracker: audio stream error: {err}"),
        None,
    )
}

fn write_mono<T>(data: &mut [T], channels: usize, engine: &mut Engine)
where
    T: Sample + FromSample<f32>,
{
    for frame in data.chunks_mut(channels) {
        let value = T::from_sample(engine.next_sample());
        for sample in frame.iter_mut() {
            *sample = value;
        }
    }
}

impl eframe::App for OliTrackerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        egui::TopBottomPanel::top("transport").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("olitracker");
                ui.separator();

                egui::ComboBox::from_label("target")
                    .selected_text(format!("{:?}", self.song.target))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.song.target, Target::Th3V03, "TH3 0x03 (3ch)");
                        ui.selectable_value(&mut self.song.target, Target::Th3V04, "TH3 0x04 (2ch+PCM)");
                        ui.selectable_value(&mut self.song.target, Target::Th3V05, "TH3 0x05 (3ch simple)");
                    });

                ui.add(egui::DragValue::new(&mut self.song.bpm).clamp_range(32..=255).prefix("BPM "));

                // The player's real tempo differs slightly from the requested BPM
                // because it advances rows by the exact integer samples-per-row
                // stored in the .bin (frozen formula), not the ideal tempo. Show
                // it next to the requested value: spr * tick + NextRow overhead.
                let timing = Timing::for_target(self.song.target);
                let player_bpm = timing.effective_bpm_at(self.song.bpm as u32);
                let _ = ui
                    .label(egui::RichText::new(format!("(player ≈ {player_bpm:.1} BPM)")).weak())
                    .on_hover_text(
                        "Effective tempo the 6809 player produces: exact bin samples_per_row \
                         x measured tick clock + NextRow overhead",
                    );

                ui.separator();
                ui.label("tempo");
                ui.selectable_value(&mut self.song.tempo_mode, TempoMode::Legacy, "Legacy")
                    .on_hover_text("Frozen exporter formula, byte-identical to the previous exports.");
                ui.selectable_value(&mut self.song.tempo_mode, TempoMode::Exact, "Exact")
                    .on_hover_text("Match the ideal row time; changes the exported tempo table.");

                let mut len = self.song.pattern_length as u32;
                if ui
                    .add(egui::DragValue::new(&mut len).clamp_range(1..=256).prefix("pattern length "))
                    .changed()
                {
                    // TODO(ui): resize existing patterns preserving data.
                    self.song.pattern_length = len as usize;
                }

                ui.separator();
                if ui.button("Play").clicked() {
                    self.start_playback();
                }
                if ui.button("Stop").clicked() {
                    self.stop_playback();
                }
                if self.stream.is_some() {
                    ui.colored_label(egui::Color32::LIGHT_GREEN, "playing");
                }
            });

            if let Some(err) = &self.audio_error {
                ui.colored_label(egui::Color32::RED, err);
            }
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.label("Pattern editor stub - milestone 3");
            ui.label("Preview plays the built-in demo arpeggio; the grid is read-only for now.");
            ui.separator();
            egui::Grid::new("pattern_grid").striped(true).show(ui, |ui| {
                ui.label("row");
                for ch in 0..self.song.target.channel_count() {
                    ui.label(format!("CH{}  note ins vol fx", ch + 1));
                }
                ui.end_row();
                for row in 0..16 {
                    ui.monospace(format!("{row:02X}"));
                    for _ch in 0..self.song.target.channel_count() {
                        ui.monospace("...  ..  ..  ...");
                    }
                    ui.end_row();
                }
            });
        });
    }
}
