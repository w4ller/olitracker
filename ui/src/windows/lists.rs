//! Instruments / Wavetables / Samples lists (UI_SPEC "Instruments / Wavetables /
//! Samples lists"). Real editing: click an entry to select it (the editors show
//! it), then add / duplicate / delete / rename from the per-list toolbar. Deleting
//! an item that is still referenced opens a confirmation listing the users (see
//! [`crate::app::ConfirmDialog`]). IDs are shown in hex (they are editor indices).
//! All edits push an undo snapshot.

use eframe::egui;

use crate::app::{AuditionSource, OliTrackerApp};

/// Render the three flat lists into the given UI (inside the left side panel).
pub fn show(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    ui.heading("Lists");
    egui::ScrollArea::vertical()
        .id_source("lists_scroll")
        .show(ui, |ui| {
            instruments_section(app, ui);
            wavetables_section(app, ui);
            samples_section(app, ui);
        });
}

fn toolbar(app: &mut OliTrackerApp, ui: &mut egui::Ui, kind: ListKind) {
    ui.horizontal(|ui| {
        if ui.small_button("+").on_hover_text(kind.add_hint()).clicked() {
            match kind {
                ListKind::Instrument => app.add_instrument(),
                ListKind::Wavetable => app.add_wavetable(),
                ListKind::Sample => app.add_sample(),
            }
        }
        if ui.small_button("dup").on_hover_text(kind.dup_hint()).clicked() {
            match kind {
                ListKind::Instrument => app.duplicate_instrument(),
                ListKind::Wavetable => app.duplicate_wavetable(),
                ListKind::Sample => app.duplicate_sample(),
            }
        }
        if ui.small_button("del").on_hover_text(kind.del_hint()).clicked() {
            match kind {
                ListKind::Instrument => app.delete_instrument(),
                ListKind::Wavetable => app.delete_wavetable(),
                ListKind::Sample => app.delete_sample(),
            }
        }
        if ui
            .small_button("↑")
            .on_hover_text("Move the selected item up (rewrites references)")
            .clicked()
        {
            match kind {
                ListKind::Instrument => app.move_instrument_up(),
                ListKind::Wavetable => app.move_wavetable_up(),
                ListKind::Sample => app.move_sample_up(),
            }
        }
        if ui
            .small_button("↓")
            .on_hover_text("Move the selected item down (rewrites references)")
            .clicked()
        {
            match kind {
                ListKind::Instrument => app.move_instrument_down(),
                ListKind::Wavetable => app.move_wavetable_down(),
                ListKind::Sample => app.move_sample_down(),
            }
        }
    });
}

#[derive(Clone, Copy)]
enum ListKind {
    Instrument,
    Wavetable,
    Sample,
}

impl ListKind {
    fn add_hint(self) -> &'static str {
        match self {
            ListKind::Instrument => "Add instrument",
            ListKind::Wavetable => "Add wavetable",
            ListKind::Sample => "Add empty sample",
        }
    }
    fn dup_hint(self) -> &'static str {
        match self {
            ListKind::Instrument => "Duplicate selected instrument",
            ListKind::Wavetable => "Duplicate selected wavetable",
            ListKind::Sample => "Duplicate selected sample",
        }
    }
    fn del_hint(self) -> &'static str {
        match self {
            ListKind::Instrument => "Delete selected instrument (confirm if used)",
            ListKind::Wavetable => "Delete selected wavetable (confirm if used)",
            ListKind::Sample => "Delete selected sample (confirm if used)",
        }
    }
}

fn instruments_section(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    ui.collapsing("Instruments", |ui| {
        toolbar(app, ui, ListKind::Instrument);
        if app.song.instruments.is_empty() {
            ui.weak("(none)");
        }
        let items: Vec<(usize, String)> = app
            .song
            .instruments
            .iter()
            .enumerate()
            .map(|(i, ins)| (i, ins.name.clone()))
            .collect();
        for (i, name) in items {
            let selected = app.selection.instrument == i;
            if ui.selectable_label(selected, format!("{i:02X}  {name}")).clicked() {
                app.selection.instrument = i;
                app.audition_source = AuditionSource::List;
            }
        }
        rename(app, ui, "ins_name", ListKind::Instrument);
    });
}

fn wavetables_section(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    ui.collapsing("Wavetables", |ui| {
        toolbar(app, ui, ListKind::Wavetable);
        if app.song.wavetables.is_empty() {
            ui.weak("(none)");
        }
        let items: Vec<(usize, String)> = app
            .song
            .wavetables
            .iter()
            .enumerate()
            .map(|(i, wt)| (i, wt.name.clone()))
            .collect();
        for (i, name) in items {
            let selected = app.selection.wavetable == i;
            if ui.selectable_label(selected, format!("{i:02X}  {name}")).clicked() {
                app.selection.wavetable = i;
            }
        }
        rename(app, ui, "wt_name", ListKind::Wavetable);
    });
}

fn samples_section(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    ui.collapsing("Samples", |ui| {
        toolbar(app, ui, ListKind::Sample);
        if ui
            .small_button("wav")
            .on_hover_text("Import a PCM WAV file as a new sample (or File → Import WAV…)")
            .clicked()
        {
            app.import_wav_dialog();
        }
        if app.song.samples.is_empty() {
            ui.weak("(none)");
        }
        let items: Vec<(usize, String)> = app
            .song
            .samples
            .iter()
            .enumerate()
            .map(|(i, s)| (i, s.name.clone()))
            .collect();
        for (i, name) in items {
            let selected = app.selection.sample == i;
            if ui.selectable_label(selected, format!("{i:02X}  {name}")).clicked() {
                app.selection.sample = i;
            }
        }
        rename(app, ui, "sm_name", ListKind::Sample);
    });
}

/// Current name of the selected item for a list (empty when none selected).
fn selected_name(app: &OliTrackerApp, kind: ListKind) -> Option<String> {
    match kind {
        ListKind::Instrument => app.song.instruments.get(app.selection.instrument).map(|i| i.name.clone()),
        ListKind::Wavetable => app.song.wavetables.get(app.selection.wavetable).map(|w| w.name.clone()),
        ListKind::Sample => app.song.samples.get(app.selection.sample).map(|s| s.name.clone()),
    }
}

fn commit_name(app: &mut OliTrackerApp, kind: ListKind, name: String) {
    match kind {
        ListKind::Instrument => {
            if let Some(ins) = app.song.instruments.get_mut(app.selection.instrument) {
                ins.name = name;
            }
        }
        ListKind::Wavetable => {
            if let Some(wt) = app.song.wavetables.get_mut(app.selection.wavetable) {
                wt.name = name;
            }
        }
        ListKind::Sample => {
            if let Some(s) = app.song.samples.get_mut(app.selection.sample) {
                s.name = name;
            }
        }
    }
}

/// Render a rename `TextEdit` for the selected item. Edits push an undo snapshot
/// before the new name is written back.
fn rename(app: &mut OliTrackerApp, ui: &mut egui::Ui, id: &str, kind: ListKind) {
    let Some(current) = selected_name(app, kind) else {
        return;
    };
    ui.horizontal(|ui| {
        ui.label("name:");
        let mut buf = current;
        let resp = ui.add(
            egui::TextEdit::singleline(&mut buf)
                .id_source(id)
                .desired_width(150.0),
        );
        if resp.changed() {
            app.push_undo();
            commit_name(app, kind, buf);
        }
    });
}
