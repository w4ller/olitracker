//! TH3 export popup (UI_SPEC "Export popup", decision 12). One row per TH3 target
//! with a tempo-mode selector, a summary of used wavetable/sample instruments, the
//! exported size and the exporter's advisory [`ExportReport`] warnings. Exporting
//! writes `\<project\>_vXX.bin` next to the project with the same atomic writer Save
//! uses; it works on a clone of the song, so it never edits the project or the
//! committed demo `.bin` files.

use std::collections::BTreeSet;

use eframe::egui;
use olitracker_core::song::{
    sample_size_warning, InstrumentSource, Song, Target, TempoMode, MAX_SAMPLE_LEN,
};
use olitracker_core::th3;

use crate::app::OliTrackerApp;

/// The three TH3 targets shown, one row each.
const TARGETS: [Target; 3] = [Target::Th3V03, Target::Th3V04, Target::Th3V05];

/// Render the export popup if it is open (an overlay window, not a panel).
pub fn show(app: &mut OliTrackerApp, ctx: &egui::Context) {
    if !app.windows.export_popup {
        return;
    }
    let mut open = app.windows.export_popup;
    egui::Window::new("Export")
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(460.0)
        .show(ctx, |ui| {
            ui.heading("Export TH3 .bin");

            ui.horizontal(|ui| {
                ui.label("tempo:");
                ui.selectable_value(&mut app.export_tempo_mode, TempoMode::Legacy, "Legacy")
                    .on_hover_text("Frozen exporter formula (byte-identical to previous exports).");
                ui.selectable_value(&mut app.export_tempo_mode, TempoMode::Exact, "Exact")
                    .on_hover_text("Match the ideal row time (changes the tempo table).");
            });

            let (wt, sm) = used_source_counts(&app.song);
            ui.label(format!(
                "used: {wt} wavetable instrument(s), {sm} sample instrument(s)"
            ));
            let (dir, stem) = app.export_dir_and_stem();
            ui.horizontal(|ui| {
                ui.label("folder:");
                ui.monospace(dir.display().to_string());
                if ui
                    .button("Change…")
                    .on_hover_text("Pick the folder the .bin files are written to")
                    .clicked()
                {
                    app.export_dir_dialog();
                }
                if app.export_dir.is_some()
                    && ui
                        .small_button("reset")
                        .on_hover_text("Write next to the project again")
                        .clicked()
                {
                    app.export_dir = None;
                }
            });
            ui.label(
                egui::RichText::new(format!("writes {stem}_vXX.bin in {}", dir.display()))
                    .small()
                    .weak(),
            );
            ui.separator();

            for target in TARGETS {
                target_row(app, ui, target);
            }

            ui.separator();
            ui.label(
                egui::RichText::new(
                    "Export never modifies the project or the committed demo .bin files.",
                )
                .small()
                .weak(),
            );
            ui.label(format!("project target: {}", app.song.target.name()));
        });
    app.windows.export_popup = open;
}

/// One export row: size, warnings and an Export button for `target`.
fn target_row(app: &mut OliTrackerApp, ui: &mut egui::Ui, target: Target) {
    let mut song = app.song.clone();
    song.target = target;
    song.tempo_mode = app.export_tempo_mode;
    let result = th3::export_with_report(&song);
    let path = app.export_path(target);

    ui.horizontal(|ui| {
        ui.monospace(format!("0x{:02X}", target.variant_id()));
        match &result {
            Ok((bin, report)) => {
                ui.label(format!("{} B", bin.len()));
                let warn = report.ignored_extra_columns + report.ignored_unsupported;
                if warn > 0 {
                    ui.colored_label(egui::Color32::YELLOW, format!("{warn} warning(s)"));
                } else {
                    ui.weak("ok");
                }
            }
            Err(e) => {
                ui.colored_label(egui::Color32::RED, e);
            }
        }
        if ui.button(format!("Export {}", target.name())).clicked() {
            if let Err(e) = app.export_target_to_file(target) {
                app.status = Some(format!("Export failed: {e}"));
            }
        }
    });
    ui.label(
        egui::RichText::new(format!("  -> {}", path.display()))
            .small()
            .weak(),
    );
    if let Ok((_, report)) = &result {
        if report.ignored_extra_columns > 0 || report.ignored_unsupported > 0 {
            ui.label(
                egui::RichText::new(format!(
                    "  ignored: {} extra-column, {} unsupported effect(s)",
                    report.ignored_extra_columns, report.ignored_unsupported
                ))
                .small()
                .weak(),
            );
        }
    }
    // Oversized samples: the exporter truncates them, so warn here as well as in
    // the sample and instrument editors.
    for (index, len) in oversized_used_samples(app, target) {
        ui.colored_label(
            egui::Color32::YELLOW,
            format!(
                "  warning: sample {index:02X} is {len} B, over the {} B player limit (truncated)",
                MAX_SAMPLE_LEN
            ),
        );
    }
}

/// Samples referenced by instruments used by a cell whose resolved length exceeds
/// the player budget for `target` (`(sample index, length)`).
///
/// Only targets with a PCM channel export samples at all, and only *used*
/// instruments are emitted, so this mirrors exactly what the exporter truncates.
fn oversized_used_samples(app: &OliTrackerApp, target: Target) -> Vec<(usize, usize)> {
    if !target.has_pcm_channel() {
        return Vec::new();
    }
    let profile = target.profile();
    // Measured PCM clock (`Timing` is absent for import-only 0x06; this helper
    // stays valid for every target, including a future 0x06 row).
    let cycles = olitracker_core::variant::VariantCycles::for_target(target);
    let rate = if cycles.tick_cycles > 0.0 {
        (1_000_000.0 / cycles.tick_cycles).round() as u32
    } else {
        0
    };
    let mut samples = BTreeSet::new();
    for channel in &app.song.patterns {
        for pattern in channel {
            for row in &pattern.rows {
                let Some(ins) = row.instrument else {
                    continue;
                };
                if let Some(InstrumentSource::Sample(s)) =
                    app.song.instruments.get(ins as usize).map(|i| i.source)
                {
                    samples.insert(s);
                }
            }
        }
    }
    samples
        .into_iter()
        .filter_map(|s| {
            let sample = app.song.samples.get(s)?;
            let len = sample_size_warning(sample, &profile, rate)?;
            Some((s, len))
        })
        .collect()
}

/// Count the distinct instruments referenced by any cell, split by source type.
fn used_source_counts(song: &Song) -> (usize, usize) {
    let mut used = std::collections::BTreeSet::new();
    for channel in &song.patterns {
        for pattern in channel {
            for row in &pattern.rows {
                if let Some(i) = row.instrument {
                    used.insert(i as usize);
                }
            }
        }
    }
    let (mut wt, mut sm) = (0, 0);
    for i in used {
        match song.instruments.get(i).map(|x| x.source) {
            Some(InstrumentSource::Wavetable(_)) => wt += 1,
            Some(InstrumentSource::Sample(_)) => sm += 1,
            None => {}
        }
    }
    (wt, sm)
}
