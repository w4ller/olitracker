//! TH3 export popup (UI_SPEC "Export popup", decision 12). One row per TH3 target
//! with a tempo-mode selector, a summary of used wavetable/sample instruments, the
//! exported size and the exporter's advisory [`ExportReport`] warnings.
//!
//! Rows for variants present in the player catalog (0x03, 0x04 and the
//! experimental 0x06) get a catalog-driven engine select, an editable output
//! filename, a live capacity indicator (`payload / song_max`) and a hard export
//! gate that greys the button out with the engine's limit next to it. 0x05 has no
//! catalog spec and keeps the pre-catalog flow (`<stem>_v05.bin`, no engine
//! select) untouched.
//!
//! 0x06 is marked "(experimental)" in its row heading: it is a normal catalog row
//! (`fx06`, `song_max` 0x4F00), so the gate and the capacity readout apply to it
//! unchanged (Decision 27). Only *authored* 0x06 songs export; an imported 0x06
//! song keeps its verbatim tables and is refused by the serializer, which the
//! row reports like any other exporter error.
//!
//! Exporting writes the selected/default filename next to the project with the
//! same atomic writer Save uses; it works on a clone of the song, so it never
//! edits the project or the committed demo `.bin` files. The serializer enforces
//! the same catalog `song_max` ceilings, so the popup gate is not the only guard.

use std::collections::BTreeSet;

use eframe::egui;
use olitracker_core::player_catalog::{Mc6809PlayerSpec, PLAYER_SPECS};
use olitracker_core::song::{
    sample_size_warning, InstrumentSource, Song, Target, TempoMode, MAX_SAMPLE_LEN,
};
use olitracker_core::th3;

use crate::app::OliTrackerApp;

/// The four TH3 targets shown, one row each (0x06 is marked experimental).
const TARGETS: [Target; 4] = [
    Target::Th3V03,
    Target::Th3V04,
    Target::Th3V05,
    Target::Th3V06,
];

/// Row heading: the variant id, with the experimental tag on 0x06 (the same
/// wording the transport target picker uses, `speed.rs`).
fn target_heading(target: Target) -> String {
    match target {
        Target::Th3V06 => "0x06 (experimental)".to_owned(),
        other => format!("0x{:02X}", other.variant_id()),
    }
}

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
                egui::RichText::new(format!(
                    "default: {stem}_vXX_<engine>.bin (0x05 keeps {stem}_v05.bin) in {}",
                    dir.display()
                ))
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

/// Catalog player specs that execute `variant`, in catalog order.
///
/// This is the single source for the popup's engine select: 0x03/0x04/0x06
/// currently return one spec each, 0x05 returns none (no select), and any future
/// ready manifest appears here automatically.
pub(crate) fn matching_player_specs(variant: u8) -> Vec<&'static Mc6809PlayerSpec> {
    PLAYER_SPECS
        .iter()
        .copied()
        .filter(|spec| spec.variant == variant)
        .collect()
}

/// Capacity line: payload bytes, engine limit, percent used and bytes free.
pub(crate) fn capacity_text(payload: usize, limit: usize) -> String {
    if limit == 0 {
        return format!("{payload} / 0 bytes, 0% used · 0 bytes free");
    }
    let percent = if payload > limit {
        // Oversize always reports >100%, even one byte past the ceiling.
        (payload as f64 * 100.0 / limit as f64).ceil() as usize
    } else {
        (payload as f64 * 100.0 / limit as f64).round() as usize
    };
    let free = limit.saturating_sub(payload);
    format!("{payload} / {limit} bytes, {percent}% used · {free} bytes free")
}

/// Warning palette for the capacity line: red at oversize, yellow above 90%.
pub(crate) fn capacity_color(payload: usize, limit: usize) -> Option<egui::Color32> {
    if limit == 0 {
        return None;
    }
    if payload > limit {
        Some(egui::Color32::RED)
    } else if payload.saturating_mul(10) > limit.saturating_mul(9) {
        Some(egui::Color32::YELLOW)
    } else {
        None
    }
}

/// Reason the hard export gate blocks `payload`, or `None` when it fits.
pub(crate) fn export_block_reason(payload: usize, limit: usize) -> Option<String> {
    (payload > limit).then(|| format!("payload exceeds this engine's 0x{limit:04X}-byte limit"))
}

/// One export row: catalog controls when a spec exists, else the untouched
/// pre-catalog flow.
fn target_row(app: &mut OliTrackerApp, ui: &mut egui::Ui, target: Target) {
    if app.export_player_specs(target).is_empty() {
        legacy_row(app, ui, target);
    } else {
        catalog_row(app, ui, target);
    }
}

/// The original row for a target without a catalog spec (0x05): exported size,
/// warnings and an Export button, `<stem>_v05.bin`.
fn legacy_row(app: &mut OliTrackerApp, ui: &mut egui::Ui, target: Target) {
    let mut song = app.song.clone();
    song.target = target;
    song.tempo_mode = app.export_tempo_mode;
    let result = th3::export_with_report(&song);
    let path = app.export_path(target);

    ui.horizontal(|ui| {
        ui.monospace(target_heading(target));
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

/// One catalog-backed row: engine select, editable filename, capacity indicator
/// and the hard export gate. Everything below the select is recomputed from the
/// selected engine's `song_max` each frame, so changing the engine updates the
/// limit, capacity readout and enabled/disabled state live.
fn catalog_row(app: &mut OliTrackerApp, ui: &mut egui::Ui, target: Target) {
    let specs = app.export_player_specs(target);
    let mut selected = app.export_player_spec(target);

    ui.horizontal(|ui| {
        ui.monospace(target_heading(target));
        ui.label("engine:");
        let selected_text = selected.map(|spec| spec.name).unwrap_or("select engine");
        let mut chosen: Option<&'static Mc6809PlayerSpec> = None;
        egui::ComboBox::from_id_source(("export_engine", target.variant_id()))
            .selected_text(selected_text)
            .show_ui(ui, |ui| {
                for spec in &specs {
                    let is_selected = selected.is_some_and(|current| current.name == spec.name);
                    if ui
                        .selectable_label(
                            is_selected,
                            format!("{} ({} B max)", spec.name, spec.song_max),
                        )
                        .clicked()
                    {
                        chosen = Some(*spec);
                    }
                }
            });
        if let Some(spec) = chosen {
            app.set_export_engine(target, spec.name);
            selected = Some(spec);
        }
    });

    let mut filename = app.sync_export_filename(target);
    ui.horizontal(|ui| {
        ui.label("file name:");
        let response = ui.add(
            egui::TextEdit::singleline(&mut filename)
                .desired_width(320.0)
                .hint_text("output .bin filename"),
        );
        if response.changed() {
            app.edit_export_filename(target, filename.clone());
        }
    });
    let path = app.export_path(target);

    let mut song = app.song.clone();
    song.target = target;
    song.tempo_mode = app.export_tempo_mode;
    let result = th3::export_with_report(&song);
    let payload_len = match &result {
        Ok((bin, _)) => Some(bin.len()),
        Err(_) => th3::export_payload_len(&song).ok(),
    };

    let gate = match selected {
        Some(spec) => payload_len.and_then(|len| export_block_reason(len, spec.song_max)),
        None if !specs.is_empty() => Some("select an engine".to_owned()),
        None => None,
    };

    if let (Some(spec), Some(len)) = (selected, payload_len) {
        let text = capacity_text(len, spec.song_max);
        match capacity_color(len, spec.song_max) {
            Some(color) => {
                ui.colored_label(color, text);
            }
            None => {
                ui.label(text);
            }
        }
    }

    match &result {
        Ok((bin, report)) => {
            ui.horizontal(|ui| {
                ui.label(format!("{} B", bin.len()));
                let warn = report.ignored_extra_columns + report.ignored_unsupported;
                if warn > 0 {
                    ui.colored_label(egui::Color32::YELLOW, format!("{warn} warning(s)"));
                } else {
                    ui.weak("ok");
                }
            });
        }
        Err(e) if gate.is_none() => {
            ui.colored_label(egui::Color32::RED, e);
        }
        Err(_) => {}
    }

    ui.horizontal(|ui| {
        let clicked = ui
            .add_enabled(
                gate.is_none(),
                egui::Button::new(format!("Export {}", target.name())),
            )
            .clicked();
        if let Some(reason) = &gate {
            ui.colored_label(egui::Color32::RED, reason);
        }
        if clicked {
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
    // Measured PCM clock (the same clock the 0x06 player uses for its authored
    // preview; every target resolves it).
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::ExportFilenameState;
    use std::path::PathBuf;

    fn blank() -> OliTrackerApp {
        let mut app = OliTrackerApp::default();
        app.song = Song::new(Target::Th3V03);
        app.song.name = "demo".into();
        app.path = Some(PathBuf::from("/songs/demo.olt"));
        app
    }

    #[test]
    fn engine_select_populates_from_catalog_and_skips_0x05() {
        let expected = [
            (Target::Th3V03, "v03"),
            (Target::Th3V04, "v04"),
            (Target::Th3V06, "fx06"),
        ];
        for (target, name) in expected {
            let specs = matching_player_specs(target.variant_id());
            assert_eq!(specs.len(), 1, "{target:?}: one ready engine");
            assert_eq!(specs[0].name, name);
        }
        assert!(
            matching_player_specs(Target::Th3V05.variant_id()).is_empty(),
            "0x05 has no catalog spec, so no select is offered"
        );

        let app = blank();
        assert_eq!(
            app.export_player_spec(Target::Th3V03).map(|spec| spec.name),
            Some("v03"),
            "a single matching spec is preselected"
        );
        assert_eq!(
            app.export_player_spec(Target::Th3V04).map(|spec| spec.name),
            Some("v04")
        );
        assert_eq!(
            app.export_player_spec(Target::Th3V06).map(|spec| spec.name),
            Some("fx06"),
            "0x06 lists fx06 like any catalog row"
        );
        assert!(
            app.export_player_spec(Target::Th3V05).is_none(),
            "0x05 keeps its no-engine flow"
        );
    }

    #[test]
    fn target_rows_cover_all_four_variants_and_tag_0x06_experimental() {
        assert_eq!(
            TARGETS,
            [
                Target::Th3V03,
                Target::Th3V04,
                Target::Th3V05,
                Target::Th3V06
            ]
        );
        assert_eq!(target_heading(Target::Th3V03), "0x03");
        assert_eq!(target_heading(Target::Th3V04), "0x04");
        assert_eq!(target_heading(Target::Th3V05), "0x05");
        assert_eq!(target_heading(Target::Th3V06), "0x06 (experimental)");
    }

    #[test]
    fn capacity_indicator_reports_used_percent_free_bytes_and_warning_palette() {
        assert_eq!(
            capacity_text(4260, 16384),
            "4260 / 16384 bytes, 26% used · 12124 bytes free"
        );
        assert_eq!(capacity_color(4260, 16384), None);

        let almost_full = 16384 * 9 / 10 + 1;
        assert_eq!(capacity_color(almost_full, 16384), Some(egui::Color32::YELLOW));
        assert_eq!(
            capacity_color(16384, 16384),
            Some(egui::Color32::YELLOW),
            "100% used is still in the >90% warning band, not oversize"
        );
        assert_eq!(capacity_color(16385, 16384), Some(egui::Color32::RED));
        assert_eq!(
            capacity_text(16385, 16384),
            "16385 / 16384 bytes, 101% used · 0 bytes free"
        );
    }

    #[test]
    fn export_gate_greys_out_oversize_and_recomputes_live_with_the_engine_limit() {
        let payload = 0x5000; // 20 480 B: fits v04 (0x6F00), exceeds v03 (0x4000) and fx06 (0x4F00)
        let v03 = matching_player_specs(Target::Th3V03.variant_id())[0];
        let v04 = matching_player_specs(Target::Th3V04.variant_id())[0];
        let fx06 = matching_player_specs(Target::Th3V06.variant_id())[0];

        assert_eq!(
            export_block_reason(payload, v03.song_max).as_deref(),
            Some("payload exceeds this engine's 0x4000-byte limit")
        );
        assert_eq!(
            export_block_reason(payload, v04.song_max),
            None,
            "switching to the larger engine limit re-enables the button live"
        );
        assert_eq!(
            export_block_reason(payload, fx06.song_max).as_deref(),
            Some("payload exceeds this engine's 0x4F00-byte limit"),
            "0x06 is gated by the same catalog song_max"
        );
        assert_eq!(capacity_color(payload, v03.song_max), Some(egui::Color32::RED));
        assert_eq!(capacity_color(payload, v04.song_max), None);
        assert_eq!(capacity_color(payload, fx06.song_max), Some(egui::Color32::RED));
        assert_eq!(
            export_block_reason(v03.song_max, v03.song_max),
            None,
            "exactly song_max bytes is allowed"
        );
        assert!(
            export_block_reason(v03.song_max + 1, v03.song_max).is_some(),
            "one byte over song_max disables the Export button"
        );
    }

    #[test]
    fn filename_follows_engine_default_until_user_edits_it() {
        let mut app = blank();
        assert_eq!(app.default_export_filename(Target::Th3V03), "demo_v03_v03.bin");
        assert_eq!(app.default_export_filename(Target::Th3V04), "demo_v04_v04.bin");
        assert_eq!(
            app.default_export_filename(Target::Th3V06),
            "demo_v06_fx06.bin",
            "0x06 uses the catalog engine default like any catalog row"
        );
        assert_eq!(
            app.default_export_filename(Target::Th3V05),
            "demo_v05.bin",
            "0x05 keeps the pre-catalog default"
        );
        assert_eq!(
            app.export_path(Target::Th3V03),
            PathBuf::from("/songs/demo_v03_v03.bin")
        );
        assert_eq!(
            app.export_path(Target::Th3V06),
            PathBuf::from("/songs/demo_v06_fx06.bin")
        );
        assert_eq!(
            app.export_path(Target::Th3V05),
            PathBuf::from("/songs/demo_v05.bin")
        );

        let mut state = ExportFilenameState::default();
        assert_eq!(state.sync("demo_v03_v03.bin"), "demo_v03_v03.bin");
        assert_eq!(
            state.sync("demo_v03_future_engine.bin"),
            "demo_v03_future_engine.bin",
            "an unedited filename follows a changed engine default"
        );
        state.edit("my_tune.bin".into());
        assert_eq!(
            state.sync("demo_v03_v03.bin"),
            "my_tune.bin",
            "a manually edited filename is preserved across engine changes"
        );

        app.sync_export_filename(Target::Th3V03);
        app.edit_export_filename(Target::Th3V03, "my_tune.bin".into());
        assert_eq!(
            app.export_path(Target::Th3V03),
            PathBuf::from("/songs/my_tune.bin")
        );
    }

    #[test]
    fn export_popup_renders_headlessly_with_catalog_and_legacy_rows() {
        let mut app = blank();
        app.windows.export_popup = true;
        let ctx = egui::Context::default();
        let output = ctx.run(Default::default(), |ctx| show(&mut app, ctx));
        assert!(
            !output.shapes.is_empty(),
            "the popup must render all four target rows"
        );
        assert_eq!(app.export_filename(Target::Th3V03), "demo_v03_v03.bin");
        assert_eq!(app.export_filename(Target::Th3V04), "demo_v04_v04.bin");
        assert_eq!(app.export_filename(Target::Th3V05), "demo_v05.bin");
        assert_eq!(app.export_filename(Target::Th3V06), "demo_v06_fx06.bin");
    }
}
