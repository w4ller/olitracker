//! Instrument editor (UI_SPEC "Instrument editor"). Edit the selected instrument:
//! name, source (wavetable or sample, with its index) and the fixed default
//! volume (0..=$F). A small waveform preview of the resolved source is drawn, the
//! note under the pattern cursor is shown, and "Play note" auditions the
//! instrument through the shared audio stream (the same preview voice a note key
//! starts, gated so it stops by itself). The default volume is editor-only
//! (applied on note entry, decision 1) — it never gates preview or export.

use eframe::egui;
use olitracker_core::engine::Timing;
use olitracker_core::song::{
    quantize_wavetable, resolved_sample_data, sample_size_warning, InstrumentSource, NOTE_PAUSE,
    MAX_SAMPLE_LEN, WAVE_MAX,
};

use crate::app::{AuditionSource, OliTrackerApp};

/// Render the instrument editor into the given UI (inside the right side panel).
pub fn show(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    let region_start = ui.cursor().min;
    ui.heading("Instrument");
    let i = app.selection.instrument;
    if app.song.instruments.get(i).is_none() {
        ui.weak("no instrument selected");
        return;
    }

    // --- Name ----------------------------------------------------------
    let mut name = app.song.instruments[i].name.clone();
    ui.horizontal(|ui| {
        ui.label("name:");
        let resp = ui.add(
            egui::TextEdit::singleline(&mut name)
                .id_source("instrument_editor_name")
                .desired_width(180.0),
        );
        if resp.changed() {
            app.push_undo();
            if let Some(ins) = app.song.instruments.get_mut(i) {
                ins.name = name;
            }
        }
    });

    // --- Source type ---------------------------------------------------
    let has_wt = !app.song.wavetables.is_empty();
    let has_sm = !app.song.samples.is_empty();
    let is_wave = matches!(app.song.instruments[i].source, InstrumentSource::Wavetable(_));
    ui.horizontal(|ui| {
        ui.label("source:");
        if ui.selectable_label(is_wave, "wavetable").clicked() && !is_wave && has_wt {
            app.push_undo();
            if let Some(ins) = app.song.instruments.get_mut(i) {
                ins.source = InstrumentSource::Wavetable(0);
            }
        }
        if ui.selectable_label(!is_wave, "sample").clicked() && is_wave && has_sm {
            app.push_undo();
            if let Some(ins) = app.song.instruments.get_mut(i) {
                ins.source = InstrumentSource::Sample(0);
            }
        }
    });

    // --- Source index (by name) ---------------------------------------
    match app.song.instruments[i].source {
        InstrumentSource::Wavetable(idx) => {
            let items: Vec<(usize, String)> = app
                .song
                .wavetables
                .iter()
                .enumerate()
                .map(|(k, w)| (k, w.name.clone()))
                .collect();
            let current = describe(&items, idx);
            egui::ComboBox::from_label("wt")
                .selected_text(current)
                .show_ui(ui, |ui| {
                    if items.is_empty() {
                        ui.weak("(no wavetables)");
                    }
                    for (k, name) in &items {
                        if ui.selectable_label(*k == idx, format!("{k:02X} {name}")).clicked() {
                            app.push_undo();
                            if let Some(ins) = app.song.instruments.get_mut(i) {
                                ins.source = InstrumentSource::Wavetable(*k);
                            }
                        }
                    }
                });
        }
        InstrumentSource::Sample(idx) => {
            let items: Vec<(usize, String)> = app
                .song
                .samples
                .iter()
                .enumerate()
                .map(|(k, s)| (k, s.name.clone()))
                .collect();
            let current = describe(&items, idx);
            egui::ComboBox::from_label("smp")
                .selected_text(current)
                .show_ui(ui, |ui| {
                    if items.is_empty() {
                        ui.weak("(no samples)");
                    }
                    for (k, name) in &items {
                        if ui.selectable_label(*k == idx, format!("{k:02X} {name}")).clicked() {
                            app.push_undo();
                            if let Some(ins) = app.song.instruments.get_mut(i) {
                                ins.source = InstrumentSource::Sample(*k);
                            }
                        }
                    }
                });
        }
    }

    // --- Default volume (0..=$F) --------------------------------------
    let mut vol = app.song.instruments[i].volume.min(15);
    let vol_resp = ui
        .horizontal(|ui| {
            let resp = ui.add(
                egui::DragValue::new(&mut vol)
                    .clamp_range(0..=15u8)
                    .prefix("vol "),
            );
            ui.weak(format!("${vol:X}"));
            resp
        })
        .inner;
    if vol_resp.changed() {
        app.push_undo();
        if let Some(ins) = app.song.instruments.get_mut(i) {
            ins.volume = vol.min(15);
        }
    }

    // --- Preview -------------------------------------------------------
    ui.separator();
    let cursor_note = current_cursor_note(app);
    match cursor_note {
        Some(n) if n >= NOTE_PAUSE => {
            ui.weak("cursor: OFF");
        }
        Some(n) => {
            ui.label(format!("cursor note: {}", note_name(n)));
        }
        None => {
            ui.weak("cursor: (empty)");
        }
    }
    // Audible audition through the shared audio stream: the same preview voice a
    // note key starts, gated to ~0.5 s so it stops by itself (a click has no
    // key-up event). Uses the cursor note when the cell holds one, else C-4.
    let play_note = match cursor_note {
        Some(n) if n < NOTE_PAUSE => n,
        _ => 48,
    };
    ui.horizontal(|ui| {
        if ui
            .button(format!("Play note ({})", note_name(play_note)))
            .on_hover_text("Audition the selected instrument at the cursor note.")
            .clicked()
        {
            app.preview_play_note(play_note);
        }
    });

    let profile = app.song.target.profile();
    let rate = Timing::for_target(app.song.target).pcm_tick_rate();
    match app.song.instruments[i].source {
        InstrumentSource::Wavetable(idx) => {
            if let Some(wt) = app.song.wavetables.get(idx) {
                let quant = quantize_wavetable(wt, &profile);
                waveform(ui, &quant);
            } else {
                ui.weak("(wavetable not found)");
            }
        }
        InstrumentSource::Sample(idx) => {
            if let Some(sample) = app.song.samples.get(idx) {
                let data = resolved_sample_data(sample, &profile, rate);
                waveform(ui, &data);
                // The same size warning the sample editor and the export popup show.
                if let Some(len) = sample_size_warning(sample, &profile, rate) {
                    ui.colored_label(
                        egui::Color32::YELLOW,
                        format!(
                            "warning: sample {idx:02X} is {len} B at {rate} Hz, over the \
                             {MAX_SAMPLE_LEN} B limit (the export truncates it)"
                        ),
                    );
                }
            } else {
                ui.weak("(sample not found)");
            }
        }
    }
    ui.label(
        egui::RichText::new("waveform preview · audition source shown in the status bar")
            .small()
            .weak(),
    );

    // The instrument editor is a "list" audition panel: a click anywhere in its
    // drawn area makes the selected instrument the audition source.
    let drawn = ui.min_rect();
    let region = egui::Rect::from_min_max(region_start, drawn.right_bottom());
    if ui.input(|i| i.pointer.any_click())
        && ui
            .ctx()
            .pointer_interact_pos()
            .map_or(false, |p| region.contains(p))
    {
        app.audition_source = AuditionSource::List;
    }
}

/// The note at the pattern cursor (channel/row), if any.
fn current_cursor_note(app: &OliTrackerApp) -> Option<u8> {
    let ch = app.cursor_channel();
    let pat = app.pattern_of(ch)?;
    app.song.row(ch, pat, app.cursor.row)?.note
}

const NOTE_CLASSES: [&str; 12] = [
    "C-", "C#", "D-", "D#", "E-", "F-", "F#", "G-", "G#", "A-", "A#", "B-",
];

fn note_name(n: u8) -> String {
    if n >= NOTE_PAUSE {
        "OFF".to_owned()
    } else {
        format!("{}{}", NOTE_CLASSES[(n % 12) as usize], n / 12)
    }
}

fn describe(items: &[(usize, String)], idx: usize) -> String {
    items
        .get(idx)
        .map(|(_, name)| format!("{idx:02X} {name}"))
        .unwrap_or_else(|| format!("{idx:02X} (missing)"))
}

/// Draw the resolved source as a small filled monospace-free waveform line.
fn waveform(ui: &mut egui::Ui, data: &[u8]) {
    let width = ui.available_width().min(260.0).max(120.0);
    let (rect, _resp) = ui.allocate_exact_size(egui::vec2(width, 60.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, egui::Color32::from_gray(24));
    if data.is_empty() {
        return;
    }
    let max = WAVE_MAX.max(1) as f32;
    let n = data.len();
    let denom = (n.saturating_sub(1)).max(1) as f32;
    let points: Vec<egui::Pos2> = data
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let x = rect.left() + rect.width() * (i as f32 / denom);
            let y = rect.bottom() - rect.height() * (v as f32 / max);
            egui::pos2(x, y)
        })
        .collect();
    painter.add(egui::Shape::line(
        points,
        egui::Stroke::new(1.0, egui::Color32::LIGHT_GREEN),
    ));
}
