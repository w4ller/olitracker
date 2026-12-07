//! Application state and the top-level frame layout for olitracker-ui.
//!
//! Step 8a restructures the milestone-2 single-file UI into modules and adds a
//! top menu, **without** adding any editing features. [`OliTrackerApp`] owns the
//! song, the current selections, a (placeholder) snapshot undo stack and the live
//! audio stream. [`OliTrackerApp::update`] builds the fixed Furnace-like layout
//! from egui top/side/central panels (no docking) and delegates each area to a
//! module under [`crate::windows`].
//!
//! Transport behaviour (target/BPM/tempo/pattern-length/Play/Stop, the "player ≈
//! BPM" label and the audio-error line) is byte-for-byte the milestone-2 code,
//! moved into [`crate::windows::speed`].

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample, StreamConfig};
use eframe::egui;
use olitracker_core::engine::Engine;
use olitracker_core::save;
use olitracker_core::song::{Pattern, Song, Target};

use crate::windows;

/// Snapshot-based undo/redo (decision 13). Placeholder for now: it can report its
/// depth but is never pushed/popped yet, and the Edit menu keeps Undo/Redo
/// disabled.
#[derive(Default)]
pub struct UndoStack {
    /// Previous song states, newest last (empty until step 8b wires edits).
    snapshots: Vec<Song>,
}

impl UndoStack {
    /// Number of stored undo states (always 0 until edits are wired).
    pub fn depth(&self) -> usize {
        self.snapshots.len()
    }
}

/// Current selection per window. Placeholder: only the editors/lists read it in
/// this step (no editing).
#[derive(Clone, Copy, Default)]
pub struct Selection {
    pub instrument: usize,
    pub wavetable: usize,
    pub sample: usize,
}

/// Which windows are visible. All start visible so the milestone-2 layout is
/// preserved; the Window menu toggles them and "Reset layout" turns all back on.
#[derive(Clone, Copy)]
pub struct WindowVisibility {
    pub orders: bool,
    pub pattern: bool,
    pub lists: bool,
    pub instrument_editor: bool,
    pub wavetable_editor: bool,
    pub sample_editor: bool,
    pub speed: bool,
    pub export_popup: bool,
}

impl Default for WindowVisibility {
    fn default() -> Self {
        WindowVisibility {
            orders: true,
            pattern: true,
            lists: true,
            instrument_editor: true,
            wavetable_editor: true,
            sample_editor: true,
            speed: true,
            export_popup: false,
        }
    }
}

impl WindowVisibility {
    /// Show every window again (Window → Reset layout).
    pub fn reset(&mut self) {
        *self = WindowVisibility::default();
        self.export_popup = false;
    }
}

/// Which action a simple path-entry dialog performs. There is no file-dialog
/// dependency (a new crate needs approval), so Open/Save As use a text field.
pub enum PathDialogKind {
    Open,
    SaveAs,
}

/// State for the modal path-entry dialog used by Open / Save As.
pub struct PathDialog {
    pub kind: PathDialogKind,
    pub path: String,
    pub error: Option<String>,
}

/// The application. Field visibility is crate-internal so the `windows` modules
/// can read/write state directly.
pub struct OliTrackerApp {
    /// The edited song (the model is `olitracker_core::song`).
    pub song: Song,
    /// Current selection (placeholder until editors exist).
    pub selection: Selection,
    /// Undo/redo stack (placeholder, decision 13).
    pub undo: UndoStack,
    /// Active cpal output stream; `Some` while previewing. Dropping it stops audio.
    pub stream: Option<cpal::Stream>,
    /// Last audio error, surfaced in the transport bar.
    pub audio_error: Option<String>,
    /// Which windows are currently shown.
    pub windows: WindowVisibility,
    /// Open path-entry dialog, if any (Open / Save As).
    pub dialog: Option<PathDialog>,
    /// Last status message (save/open results), shown in the status bar.
    pub status: Option<String>,
    /// Current project path for Save (None until opened/saved once).
    pub path: Option<PathBuf>,
    /// Set by File → Quit; `update` turns it into a viewport close command.
    pub quit_requested: bool,
    /// Whether the About window is open (Help → About).
    pub show_about: bool,
}

impl Default for OliTrackerApp {
    fn default() -> Self {
        OliTrackerApp {
            song: preview_song(),
            selection: Selection::default(),
            undo: UndoStack::default(),
            stream: None,
            audio_error: None,
            windows: WindowVisibility::default(),
            dialog: None,
            status: None,
            path: None,
            quit_requested: false,
            show_about: false,
        }
    }
}

impl OliTrackerApp {
    // --- File actions -----------------------------------------------------

    /// File → New: replace the song with a blank default project.
    pub fn new_song(&mut self) {
        self.song = Song::new(Target::Th3V03);
        self.path = None;
        self.selection = Selection::default();
        self.undo = UndoStack::default();
        self.status = Some("New project".to_owned());
    }

    /// File → Open: open the path-entry dialog for a `.olt` file.
    pub fn open_dialog(&mut self) {
        self.dialog = Some(PathDialog {
            kind: PathDialogKind::Open,
            path: self
                .path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            error: None,
        });
    }

    /// File → Save As: open the path-entry dialog prefilled with the current path.
    pub fn save_as_dialog(&mut self) {
        let path = self
            .path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "song.olt".to_owned());
        self.dialog = Some(PathDialog {
            kind: PathDialogKind::SaveAs,
            path,
            error: None,
        });
    }

    /// File → Save: write to the known path, or fall back to Save As.
    pub fn save(&mut self) {
        match self.path.clone() {
            Some(path) => self.write_song(&path),
            None => self.save_as_dialog(),
        }
    }

    /// Atomically write the current song to `path` (temp file + rename).
    fn write_song(&mut self, path: &Path) {
        match atomic_save(&self.song, path) {
            Ok(()) => {
                self.path = Some(path.to_path_buf());
                self.status = Some(format!("Saved {}", path.display()));
            }
            Err(err) => self.status = Some(format!("Save failed: {err}")),
        }
    }

    /// Load a `.olt` file into the app. On error, the message is returned so the
    /// caller (dialog) can show it inline.
    fn open_song(&mut self, path: &Path) -> Result<(), String> {
        let song = save::load_from_file(path).map_err(|e| e.to_string())?;
        self.song = song;
        self.path = Some(path.to_path_buf());
        self.selection = Selection::default();
        self.undo = UndoStack::default();
        self.status = Some(format!("Opened {}", path.display()));
        Ok(())
    }

    /// Render the path-entry dialog (if open) and act on OK/Cancel.
    pub fn path_dialog_ui(&mut self, ctx: &egui::Context) {
        let mut confirm = false;
        let mut cancel = false;
        {
            let Some(dialog) = self.dialog.as_mut() else {
                return;
            };
            let mut open = true;
            let title = match dialog.kind {
                PathDialogKind::Open => "Open project (.olt)",
                PathDialogKind::SaveAs => "Save project as (.olt)",
            };
            egui::Window::new(title)
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label("Path to .olt file:");
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut dialog.path).desired_width(420.0),
                    );
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        confirm = true;
                    }
                    if let Some(err) = &dialog.error {
                        ui.colored_label(egui::Color32::RED, err);
                    }
                    ui.horizontal(|ui| {
                        if ui.button("OK").clicked() {
                            confirm = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                });
            if !open {
                cancel = true;
            }
        }

        if cancel {
            self.dialog = None;
            return;
        }
        if !confirm {
            return;
        }

        let Some(dialog) = self.dialog.take() else {
            return;
        };
        let path = PathBuf::from(dialog.path.trim());
        match dialog.kind {
            PathDialogKind::Open => {
                if let Err(err) = self.open_song(&path) {
                    self.dialog = Some(PathDialog {
                        kind: PathDialogKind::Open,
                        path: dialog.path,
                        error: Some(err),
                    });
                }
            }
            PathDialogKind::SaveAs => {
                if path.as_os_str().is_empty() {
                    self.dialog = Some(PathDialog {
                        kind: PathDialogKind::SaveAs,
                        path: dialog.path,
                        error: Some("path is empty".to_owned()),
                    });
                    return;
                }
                self.write_song(&path);
            }
        }
    }


    // --- Audio (unchanged from milestone 2) -------------------------------

    /// Snapshot the song into an `Arc` and start a looping cpal stream whose
    /// callback owns the [`Engine`]. Any previous stream is dropped first, so
    /// pressing Play while playing simply restarts preview.
    pub fn start_playback(&mut self) {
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

    /// Stop previewing: drop the stream (tears down the callback thread).
    pub fn stop_playback(&mut self) {
        self.stream = None;
        self.audio_error = None;
    }
}


impl eframe::App for OliTrackerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Menu bar (always visible).
        egui::TopBottomPanel::top("menu_bar").show(ctx, |ui| {
            windows::menu::menu_bar(self, ui);
        });

        // Transport bar (the "speed" window); keeps milestone-2 behaviour.
        if self.windows.speed {
            egui::TopBottomPanel::top("transport").show(ctx, |ui| {
                windows::speed::transport(self, ui);
            });
        }

        // Status line.
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal(|ui| {
                let text = self.status.as_deref().unwrap_or("ready");
                ui.label(egui::RichText::new(text).weak());
            });
        });

        // Left column: orders (top) + lists (bottom).
        if self.windows.orders || self.windows.lists {
            egui::SidePanel::left("left_panel")
                .resizable(true)
                .default_width(230.0)
                .show(ctx, |ui| {
                    if self.windows.orders {
                        windows::orders::show(self, ui);
                        ui.separator();
                    }
                    if self.windows.lists {
                        windows::lists::show(self, ui);
                    }
                });
        }

        // Right column: the three editors.
        if self.windows.instrument_editor
            || self.windows.wavetable_editor
            || self.windows.sample_editor
        {
            egui::SidePanel::right("right_panel")
                .resizable(true)
                .default_width(300.0)
                .show(ctx, |ui| {
                    if self.windows.instrument_editor {
                        windows::instrument_editor::show(self, ui);
                        ui.separator();
                    }
                    if self.windows.wavetable_editor {
                        windows::wavetable_editor::show(self, ui);
                        ui.separator();
                    }
                    if self.windows.sample_editor {
                        windows::sample_editor::show(self, ui);
                    }
                });
        }

        // Central: pattern editor (stub grid). Always render a central panel; the
        // grid itself is gated by visibility.
        egui::CentralPanel::default().show(ctx, |ui| {
            if self.windows.pattern {
                windows::pattern::show(self, ui);
            } else {
                ui.weak("Pattern window hidden — enable it from the Window menu.");
            }
        });

        // Overlay windows.
        windows::export_popup::show(self, ctx);
        windows::menu::about(self, ctx);
        self.path_dialog_ui(ctx);

        // File → Quit.
        if self.quit_requested {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}


/// Audible placeholder song (C major arpeggio on ch0, bass drone on ch1) so the
/// Play button produces sound before the pattern editor exists. The instrument
/// is the square wavetable created by [`Song::new`]; this mirrors the headless
/// demo fixture in `core/tests/render_and_export.rs`. This is the startup song,
/// unchanged from milestone 2 (File → New gives a blank [`Song::new`] instead).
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

/// Atomically write `song` to `path`: serialize to `.olt` text, write a temp file
/// in the same directory, then rename it over the destination.
fn atomic_save(song: &Song, path: &Path) -> std::io::Result<()> {
    let text = save::save_to_string(song);
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "song.olt".to_owned());
    let tmp = dir.join(format!(".{file_name}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, text)?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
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

