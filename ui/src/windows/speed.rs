//! Speed / transport bar (UI_SPEC "Speed / BPM + pattern length panel").
//!
//! This is the milestone-2 transport, moved into its own module: export target
//! picker, BPM, the "player ≈ BPM" diagnostic label, tempo mode
//! (Legacy/Exact), global pattern length, Play / Play here / Play order / Stop,
//! the "playing" indicator, the audio-error line and — on a second compact row
//! of the same bar — the mutually exclusive **Enter play mode** radio group
//! (which start and order loop the Enter shortcut runs when stopped).

use eframe::egui;
use olitracker_core::engine::Timing;
use olitracker_core::song::{Target, TempoMode};

use crate::app::{EngineMode, EnterPlayMode, OliTrackerApp};

/// Render the transport bar. Called from the top panel in [`crate::app`].
pub fn transport(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.heading("olitracker");
        ui.separator();

        let mut target = app.song.target;
        egui::ComboBox::from_label("target")
            .selected_text(format!("{target:?}"))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut target, Target::Th3V03, "TH3 0x03 (3ch)");
                ui.selectable_value(&mut target, Target::Th3V04, "TH3 0x04 (2ch+PCM)");
                ui.selectable_value(&mut target, Target::Th3V05, "TH3 0x05 (3ch simple)");
                ui.selectable_value(
                    &mut target,
                    Target::Th3V06,
                    "TH3 0x06 (experimental fx)",
                )
                .on_hover_text(
                    "Authored 0x06 previews with canonical tables and a synthesized channel-2 \
                     PCM kit from the song's samples (wavetable instruments still work); \
                     imported 0x06 files keep their own tables and samples. 0x06 is an \
                     experimental export target (catalog engine fx06); imported 0x06 files are \
                     never re-exported.",
                );
            });
        if target != app.song.target {
            app.set_target(target);
        }

        let bpm_resp = ui.add(
            egui::DragValue::new(&mut app.song.bpm)
                .clamp_range(32..=255)
                .prefix("BPM "),
        );
        // Enter/Escape inside the BPM field drops its focus so the tracker
        // shortcuts work again immediately.
        let _ = super::blur_on_enter_esc(ui.ctx(), &bpm_resp);

        // The player's real tempo differs slightly from the requested BPM because
        // it advances rows by the exact integer samples-per-row stored in the
        // .bin (frozen formula), not the ideal tempo. Show it next to the
        // requested value: spr * tick + NextRow overhead.
        match Timing::try_for_target(app.song.target) {
            Some(timing) => {
                let player_bpm = timing.effective_bpm_at(app.song.bpm as u32);
                let _ = ui
                    .label(egui::RichText::new(format!("(player ≈ {player_bpm:.1} BPM)")).weak())
                    .on_hover_text(
                        "Effective tempo the 6809 player produces: exact bin samples_per_row \
                         x measured tick clock + NextRow overhead",
                    );
            }
            None => {
                // 0x06 has no BPM formula: each row's sample count lives in the
                // imported tempo table, so only that exact table is meaningful.
                let _ = ui
                    .label(egui::RichText::new("(0x06: row length from the file)").weak())
                    .on_hover_text(
                        "The 0x06 player stores each row's samples in the imported tempo \
                         table; there is no BPM formula to invert.",
                    );
            }
        }

        ui.separator();
        ui.label("tempo");
        ui.selectable_value(&mut app.song.tempo_mode, TempoMode::Legacy, "Legacy")
            .on_hover_text("Frozen exporter formula, byte-identical to the previous exports.");
        ui.selectable_value(&mut app.song.tempo_mode, TempoMode::Exact, "Exact")
            .on_hover_text("Match the ideal row time; changes the exported tempo table.");

        let mut len = app.pattern_len_edit;
        let resp = ui.add(
            egui::DragValue::new(&mut len)
                .clamp_range(1..=256)
                .prefix("pattern length "),
        );
        // Keep the deferred buffer live across frames so a drag/typing session can
        // accumulate, but only resize once the edit finishes. Resizing on every
        // `.changed()` would truncate the tail at intermediate values (typing "3"
        // on the way to "32" would drop everything past row 3).
        app.pattern_len_edit = len;
        // Enter/Escape while editing the field commits the deferred length and
        // drops focus (so shortcuts work again); drag-release / focus-loss commit
        // too. `commit_pattern_length` is idempotent, so a double call is harmless.
        if super::blur_on_enter_esc(ui.ctx(), &resp) {
            app.commit_pattern_length(len);
        }
        if resp.drag_stopped() || resp.lost_focus() {
            app.commit_pattern_length(len);
        }

        ui.separator();
        if ui.button("Play").clicked() {
            app.start_playback();
        }
        if ui
            .button("Play here")
            .on_hover_text("Play from the pattern cursor (shown order + cursor row).")
            .clicked()
        {
            app.play_from_cursor();
        }
        if ui
            .button("Play order")
            .on_hover_text(
                "Play from the first row of the order shown in the pattern window, \
                 then continue through the following orders.",
            )
            .clicked()
        {
            app.play_from_order_start();
        }
        if ui.button("Stop").clicked() {
            app.stop_playback();
        }
        if app.playing {
            ui.colored_label(egui::Color32::LIGHT_GREEN, "playing");
        }
    });

    // Enter play mode: which start and order loop the Enter shortcut runs when
    // the transport is stopped (while playing, Enter still stops). One enum
    // field behind `radio_value`, so the three radios are mutually exclusive
    // and exactly one is always selected (default: Play here, the old Enter
    // behaviour). Its own compact row inside the transport bar: the transport
    // row above already fills the default 1024-px window width, so inline
    // radios would clip. The buttons keep their direct actions and never change
    // the selection.
    ui.horizontal(|ui| {
        ui.label("Enter plays:").on_hover_text(
            "Action the Enter key runs when the transport is stopped. \
             While playing, Enter still stops (same as Stop).",
        );
        ui.radio_value(&mut app.enter_play_mode, EnterPlayMode::Play, "Play")
            .on_hover_text(
                "Enter starts at row 0 of the shown order and continues through the \
                 following orders like Play (the song loops at its end).",
            );
        ui.radio_value(&mut app.enter_play_mode, EnterPlayMode::Here, "Play here")
            .on_hover_text(
                "Enter starts at the cursor row of the shown order and continues \
                 through the following orders like Play (no single-order loop).",
            );
        ui.radio_value(&mut app.enter_play_mode, EnterPlayMode::Order, "Play order")
            .on_hover_text(
                "Enter starts at row 0 of the shown order and loops that order only \
                 (never advances to the next order).",
            );

        ui.separator();
        let spec = app.emulated_player_spec();
        let available = spec.is_some();
        let label = match spec {
            Some(spec) => format!("0x{:02X} engine:", spec.variant),
            None => "emulated engine:".to_owned(),
        };
        ui.label(label).on_hover_text(
            "Preview engine for the song variant when the player catalog has a spec for it. \
             Measured is the fast default; Emulated runs the real 6809 player in memory \
             (opt-in). Switching while playing stops the transport.",
        );
        let mut mode = app.engine_mode;
        ui.add_enabled_ui(available, |ui| {
            ui.radio_value(&mut mode, EngineMode::Measured, "Measured")
                .on_hover_text("Fast measured-constant Engine (default).");
            ui.radio_value(&mut mode, EngineMode::Emulated, "Emulated 6809")
                .on_hover_text(
                    "Real 6809 player rendered in memory for up to 10 s; imported songs use \
                     their retained bytes, authored songs serialize first.",
                );
        });
        if mode != app.engine_mode {
            app.set_engine_mode(mode);
        }
    });

    if let Some(err) = &app.audio_error {
        ui.colored_label(egui::Color32::RED, err);
    }
}
