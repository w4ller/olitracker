//! Speed / transport bar (UI_SPEC "Speed / BPM + pattern length panel").
//!
//! This is the milestone-2 transport, moved into its own module **without
//! changes**: export target picker, BPM, the "player ≈ BPM" diagnostic label,
//! tempo mode (Legacy/Exact), global pattern length, Play/Stop, the "playing"
//! indicator and the audio-error line.

use eframe::egui;
use olitracker_core::engine::Timing;
use olitracker_core::song::{Target, TempoMode};

use crate::app::OliTrackerApp;

/// Render the transport bar. Called from the top panel in [`crate::app`].
pub fn transport(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.heading("olitracker");
        ui.separator();

        egui::ComboBox::from_label("target")
            .selected_text(format!("{:?}", app.song.target))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut app.song.target, Target::Th3V03, "TH3 0x03 (3ch)");
                ui.selectable_value(&mut app.song.target, Target::Th3V04, "TH3 0x04 (2ch+PCM)");
                ui.selectable_value(&mut app.song.target, Target::Th3V05, "TH3 0x05 (3ch simple)");
            });

        ui.add(egui::DragValue::new(&mut app.song.bpm).clamp_range(32..=255).prefix("BPM "));

        // The player's real tempo differs slightly from the requested BPM because
        // it advances rows by the exact integer samples-per-row stored in the
        // .bin (frozen formula), not the ideal tempo. Show it next to the
        // requested value: spr * tick + NextRow overhead.
        let timing = Timing::for_target(app.song.target);
        let player_bpm = timing.effective_bpm_at(app.song.bpm as u32);
        let _ = ui
            .label(egui::RichText::new(format!("(player ≈ {player_bpm:.1} BPM)")).weak())
            .on_hover_text(
                "Effective tempo the 6809 player produces: exact bin samples_per_row \
                 x measured tick clock + NextRow overhead",
            );

        ui.separator();
        ui.label("tempo");
        ui.selectable_value(&mut app.song.tempo_mode, TempoMode::Legacy, "Legacy")
            .on_hover_text("Frozen exporter formula, byte-identical to the previous exports.");
        ui.selectable_value(&mut app.song.tempo_mode, TempoMode::Exact, "Exact")
            .on_hover_text("Match the ideal row time; changes the exported tempo table.");

        let mut len = app.song.pattern_length as u32;
        if ui
            .add(egui::DragValue::new(&mut len).clamp_range(1..=256).prefix("pattern length "))
            .changed()
        {
            // Real resize: preserve rows that fit, pad when growing, and report
            // how many non-empty rows a shrink dropped.
            app.push_undo();
            let lost = app.song.set_pattern_length(len as usize);
            app.clamp_cursor();
            app.status = Some(if lost > 0 {
                format!("pattern length {len}: {lost} row(s) of data dropped")
            } else {
                format!("pattern length {len}")
            });
        }

        ui.separator();
        if ui.button("Play").clicked() {
            app.start_playback();
        }
        if ui.button("Stop").clicked() {
            app.stop_playback();
        }
        if app.stream.is_some() {
            ui.colored_label(egui::Color32::LIGHT_GREEN, "playing");
        }
    });

    if let Some(err) = &app.audio_error {
        ui.colored_label(egui::Color32::RED, err);
    }
}
