//! Instruments / Wavetables / Samples lists (UI_SPEC "Instruments / Wavetables /
//! Samples lists"). One tab per list (step 8g) in the **bottom half of the left
//! column**: the tab bar, the per-list toolbar, the name row and the scrolling
//! list. Real editing: click an entry to select it (the tabbed editor on the right
//! shows it and its tab switches to the matching kind), then add / duplicate /
//! delete / rename from the per-list toolbar. Deleting an item that is still
//! referenced opens a confirmation listing the users (see
//! [`crate::app::ConfirmDialog`]). IDs are shown in hex (they are editor indices).
//! All edits push an undo snapshot.

use eframe::egui;

use crate::app::{AuditionSource, OliTrackerApp};
use crate::windows::tabs::{self, Column, EditorTab};

/// Render the tabbed lists into the given UI (bottom of the left column).
pub fn show(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    tabs::tab_bar(app, ui, Column::Lists);
    ui.separator();
    match app.tabs.list {
        EditorTab::Instrument => instruments_tab(app, ui),
        EditorTab::Wavetable => wavetables_tab(app, ui),
        EditorTab::Sample => samples_tab(app, ui),
    }
}

/// The per-list toolbar: add / duplicate / delete / move up / move down, plus the
/// Samples-only WAV import button.
fn toolbar(app: &mut OliTrackerApp, ui: &mut egui::Ui, tab: EditorTab) {
    ui.horizontal_wrapped(|ui| {
        if ui.small_button("+").on_hover_text(add_hint(tab)).clicked() {
            match tab {
                EditorTab::Instrument => app.add_instrument(),
                EditorTab::Wavetable => app.add_wavetable(),
                EditorTab::Sample => app.add_sample(),
            }
        }
        if ui.small_button("dup").on_hover_text(dup_hint(tab)).clicked() {
            match tab {
                EditorTab::Instrument => app.duplicate_instrument(),
                EditorTab::Wavetable => app.duplicate_wavetable(),
                EditorTab::Sample => app.duplicate_sample(),
            }
        }
        if ui.small_button("del").on_hover_text(del_hint(tab)).clicked() {
            match tab {
                EditorTab::Instrument => app.delete_instrument(),
                EditorTab::Wavetable => app.delete_wavetable(),
                EditorTab::Sample => app.delete_sample(),
            }
        }
        if ui
            .small_button("↑")
            .on_hover_text("Move the selected item up (rewrites references)")
            .clicked()
        {
            match tab {
                EditorTab::Instrument => app.move_instrument_up(),
                EditorTab::Wavetable => app.move_wavetable_up(),
                EditorTab::Sample => app.move_sample_up(),
            }
        }
        if ui
            .small_button("↓")
            .on_hover_text("Move the selected item down (rewrites references)")
            .clicked()
        {
            match tab {
                EditorTab::Instrument => app.move_instrument_down(),
                EditorTab::Wavetable => app.move_wavetable_down(),
                EditorTab::Sample => app.move_sample_down(),
            }
        }
        if tab == EditorTab::Sample
            && ui
                .small_button("wav")
                .on_hover_text("Import a PCM WAV file as a new sample (or File → Import WAV…)")
                .clicked()
        {
            app.import_wav_dialog();
        }
    });
}

fn add_hint(tab: EditorTab) -> &'static str {
    match tab {
        EditorTab::Instrument => "Add instrument",
        EditorTab::Wavetable => "Add wavetable",
        EditorTab::Sample => "Add empty sample",
    }
}

fn dup_hint(tab: EditorTab) -> &'static str {
    match tab {
        EditorTab::Instrument => "Duplicate selected instrument",
        EditorTab::Wavetable => "Duplicate selected wavetable",
        EditorTab::Sample => "Duplicate selected sample",
    }
}

fn del_hint(tab: EditorTab) -> &'static str {
    match tab {
        EditorTab::Instrument => "Delete selected instrument (confirm if used)",
        EditorTab::Wavetable => "Delete selected wavetable (confirm if used)",
        EditorTab::Sample => "Delete selected sample (confirm if used)",
    }
}

/// Instruments tab: toolbar, name row, then the scrolling list.
fn instruments_tab(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    toolbar(app, ui, EditorTab::Instrument);
    rename(app, ui, "ins_name", EditorTab::Instrument);
    let items: Vec<(usize, String)> = app
        .song
        .instruments
        .iter()
        .enumerate()
        .map(|(i, ins)| (i, ins.name.clone()))
        .collect();
    egui::ScrollArea::vertical()
        .id_source("instruments_scroll")
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            if items.is_empty() {
                ui.weak("(none)");
            }
            for (i, name) in items {
                let selected = app.selection.instrument == i;
                if ui
                    .selectable_label(selected, format!("{i:02X}  {name}"))
                    .clicked()
                {
                    app.selection.instrument = i;
                    app.audition_source = AuditionSource::List;
                    app.tabs.select_editor(EditorTab::Instrument);
                }
            }
        });
}

/// Wavetables tab.
fn wavetables_tab(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    toolbar(app, ui, EditorTab::Wavetable);
    rename(app, ui, "wt_name", EditorTab::Wavetable);
    let items: Vec<(usize, String)> = app
        .song
        .wavetables
        .iter()
        .enumerate()
        .map(|(i, wt)| (i, wt.name.clone()))
        .collect();
    egui::ScrollArea::vertical()
        .id_source("wavetables_scroll")
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            if items.is_empty() {
                ui.weak("(none)");
            }
            for (i, name) in items {
                let selected = app.selection.wavetable == i;
                if ui
                    .selectable_label(selected, format!("{i:02X}  {name}"))
                    .clicked()
                {
                    app.selection.wavetable = i;
                    app.audition_source = AuditionSource::List;
                    app.tabs.select_editor(EditorTab::Wavetable);
                }
            }
        });
}

/// Samples tab (with the WAV import button in its toolbar).
fn samples_tab(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    toolbar(app, ui, EditorTab::Sample);
    rename(app, ui, "sm_name", EditorTab::Sample);
    let items: Vec<(usize, String)> = app
        .song
        .samples
        .iter()
        .enumerate()
        .map(|(i, s)| (i, s.name.clone()))
        .collect();
    egui::ScrollArea::vertical()
        .id_source("samples_scroll")
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            if items.is_empty() {
                ui.weak("(none)");
            }
            for (i, name) in items {
                let selected = app.selection.sample == i;
                if ui
                    .selectable_label(selected, format!("{i:02X}  {name}"))
                    .clicked()
                {
                    app.selection.sample = i;
                    app.audition_source = AuditionSource::List;
                    app.tabs.select_editor(EditorTab::Sample);
                }
            }
        });
}

/// Current name of the selected item for a list (empty when none selected).
fn selected_name(app: &OliTrackerApp, tab: EditorTab) -> Option<String> {
    match tab {
        EditorTab::Instrument => app
            .song
            .instruments
            .get(app.selection.instrument)
            .map(|i| i.name.clone()),
        EditorTab::Wavetable => app
            .song
            .wavetables
            .get(app.selection.wavetable)
            .map(|w| w.name.clone()),
        EditorTab::Sample => app
            .song
            .samples
            .get(app.selection.sample)
            .map(|s| s.name.clone()),
    }
}

fn commit_name(app: &mut OliTrackerApp, tab: EditorTab, name: String) {
    match tab {
        EditorTab::Instrument => {
            if let Some(ins) = app.song.instruments.get_mut(app.selection.instrument) {
                ins.name = name;
            }
        }
        EditorTab::Wavetable => {
            if let Some(wt) = app.song.wavetables.get_mut(app.selection.wavetable) {
                wt.name = name;
            }
        }
        EditorTab::Sample => {
            if let Some(s) = app.song.samples.get_mut(app.selection.sample) {
                s.name = name;
            }
        }
    }
}

/// Render a rename `TextEdit` for the selected item. Edits push an undo snapshot
/// before the new name is written back. It sits above the scrolling list so it is
/// always visible whatever the panel height.
fn rename(app: &mut OliTrackerApp, ui: &mut egui::Ui, id: &str, tab: EditorTab) {
    let Some(current) = selected_name(app, tab) else {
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
            commit_name(app, tab, buf);
        }
    });
}

