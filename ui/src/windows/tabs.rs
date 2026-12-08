//! Left/right column tabs (step 8g).
//!
//! The left column shows **one** list at a time (Instruments / Wavetables /
//! Samples) and the right column **one** editor (Instrument / Wavetable / Sample),
//! like Furnace. While the *link tabs* toggle is on (default) picking a tab on
//! either side selects the same tab on the other side, and selecting an item in a
//! list always shows it in the matching editor (so "click a list entry, edit it on
//! the right" works with the link off too).
//!
//! Both tab selections and the toggle are **UI state only**: they live on
//! [`crate::app::OliTrackerApp::tabs`] and are never written to the `.olt` file.

use eframe::egui;

use crate::app::OliTrackerApp;

/// One of the three list/editor kinds — the same three tabs exist in both columns,
/// only the labels differ (plural in the lists, singular in the editors).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum EditorTab {
    #[default]
    Instrument,
    Wavetable,
    Sample,
}

impl EditorTab {
    /// All tabs, in tab-bar order.
    pub const ALL: [EditorTab; 3] = [
        EditorTab::Instrument,
        EditorTab::Wavetable,
        EditorTab::Sample,
    ];

    /// Label in the left (lists) tab bar.
    pub fn list_label(self) -> &'static str {
        match self {
            EditorTab::Instrument => "Instruments",
            EditorTab::Wavetable => "Wavetables",
            EditorTab::Sample => "Samples",
        }
    }

    /// Label in the right (editors) tab bar.
    pub fn editor_label(self) -> &'static str {
        match self {
            EditorTab::Instrument => "Instrument",
            EditorTab::Wavetable => "Wavetable",
            EditorTab::Sample => "Sample",
        }
    }
}

/// Which column a tab bar belongs to (decides which selection it edits).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Column {
    /// Left column: the Instruments / Wavetables / Samples lists.
    Lists,
    /// Right column: the Instrument / Wavetable / Sample editors.
    Editors,
}

/// Tab selection of both columns plus the *link tabs* toggle. UI state only (it is
/// not part of the song, so it is not saved in the `.olt` file and not undone).
#[derive(Clone, Copy, Debug)]
pub struct TabState {
    /// Tab shown in the left (lists) column.
    pub list: EditorTab,
    /// Tab shown in the right (editors) column.
    pub editor: EditorTab,
    /// Keep the two columns in sync (default on).
    pub link: bool,
}

impl Default for TabState {
    fn default() -> Self {
        TabState {
            list: EditorTab::default(),
            editor: EditorTab::default(),
            link: true,
        }
    }
}

impl TabState {
    /// The user picked a tab in the **left** column: the right column follows while
    /// the tabs are linked.
    pub fn select_list(&mut self, tab: EditorTab) {
        self.list = tab;
        if self.link {
            self.editor = tab;
        }
    }

    /// The user picked a tab in the **right** column, or an item in a list (which
    /// shows it in its editor): the left column follows while the tabs are linked.
    pub fn select_editor(&mut self, tab: EditorTab) {
        self.editor = tab;
        if self.link {
            self.list = tab;
        }
    }

    /// Set the *link tabs* toggle. Turning the link **on** syncs the editors to the
    /// list that is currently shown, so the two columns never start out disagreeing.
    pub fn set_link(&mut self, link: bool) {
        self.link = link;
        if link {
            self.editor = self.list;
        }
    }

    /// The selection a tab bar of `column` edits.
    pub fn selection(&self, column: Column) -> EditorTab {
        match column {
            Column::Lists => self.list,
            Column::Editors => self.editor,
        }
    }

    /// Record a tab-bar click for `column`.
    pub fn select(&mut self, column: Column, tab: EditorTab) {
        match column {
            Column::Lists => self.select_list(tab),
            Column::Editors => self.select_editor(tab),
        }
    }
}

/// Render one tab bar: the three tabs of `column` and, in the editors column (it
/// has the width for it), the *link tabs* toggle.
///
/// A click on a tab only updates [`TabState`]; each column draws its content after
/// its tab bar, so the switch is visible on the same frame.
pub fn tab_bar(app: &mut OliTrackerApp, ui: &mut egui::Ui, column: Column) {
    ui.horizontal_wrapped(|ui| {
        for tab in EditorTab::ALL {
            let selected = app.tabs.selection(column) == tab;
            let label = match column {
                Column::Lists => tab.list_label(),
                Column::Editors => tab.editor_label(),
            };
            if ui.selectable_label(selected, label).clicked() {
                app.tabs.select(column, tab);
            }
        }
        if column == Column::Editors {
            let mut link = app.tabs.link;
            if ui
                .checkbox(&mut link, "link tabs")
                .on_hover_text("Selecting a tab on one side also switches the other side")
                .changed()
            {
                app.tabs.set_link(link);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_state_shows_the_instrument_list_and_editor_linked() {
        let tabs = TabState::default();
        assert_eq!(tabs.list, EditorTab::Instrument);
        assert_eq!(tabs.editor, EditorTab::Instrument);
        assert!(tabs.link, "the tabs start linked");
        assert_eq!(tabs.selection(Column::Lists), EditorTab::Instrument);
        assert_eq!(tabs.selection(Column::Editors), EditorTab::Instrument);
    }

    #[test]
    fn linked_tabs_follow_the_clicked_side() {
        let mut tabs = TabState::default();
        tabs.select_list(EditorTab::Sample);
        assert_eq!(tabs.list, EditorTab::Sample);
        assert_eq!(tabs.editor, EditorTab::Sample, "linked: the editor follows");
        tabs.select_editor(EditorTab::Wavetable);
        assert_eq!(tabs.editor, EditorTab::Wavetable);
        assert_eq!(tabs.list, EditorTab::Wavetable, "linked: the list follows");
    }

    #[test]
    fn unlinked_tabs_are_independent() {
        let mut tabs = TabState::default();
        tabs.set_link(false);
        tabs.select_list(EditorTab::Sample);
        assert_eq!(tabs.list, EditorTab::Sample);
        assert_eq!(tabs.editor, EditorTab::Instrument, "unlinked: no follow");
        tabs.select_editor(EditorTab::Wavetable);
        assert_eq!(tabs.editor, EditorTab::Wavetable);
        assert_eq!(tabs.list, EditorTab::Sample, "unlinked: no follow back");
    }

    #[test]
    fn select_routes_by_column() {
        let mut tabs = TabState::default();
        tabs.set_link(false);
        tabs.select(Column::Lists, EditorTab::Wavetable);
        assert_eq!((tabs.list, tabs.editor), (EditorTab::Wavetable, EditorTab::Instrument));
        tabs.select(Column::Editors, EditorTab::Sample);
        assert_eq!((tabs.list, tabs.editor), (EditorTab::Wavetable, EditorTab::Sample));
    }

    #[test]
    fn selecting_a_list_item_shows_its_editor_even_when_unlinked() {
        let mut tabs = TabState::default();
        tabs.set_link(false);
        tabs.select_list(EditorTab::Wavetable);
        // Clicking an entry of the Wavetables list shows the wavetable editor.
        tabs.select_editor(EditorTab::Wavetable);
        assert_eq!(tabs.editor, EditorTab::Wavetable);
        assert_eq!(tabs.list, EditorTab::Wavetable, "the clicked list stays shown");
    }

    #[test]
    fn linking_syncs_the_editors_to_the_shown_list() {
        let mut tabs = TabState::default();
        tabs.set_link(false);
        tabs.select_list(EditorTab::Wavetable);
        tabs.select_editor(EditorTab::Sample);
        assert_ne!(tabs.list, tabs.editor);
        tabs.set_link(true);
        assert_eq!(tabs.editor, tabs.list, "linking adopts the shown list");
        // Unlinking changes nothing, it only stops the follow.
        tabs.set_link(false);
        assert_eq!(tabs.editor, tabs.list);
    }

    #[test]
    fn every_tab_has_a_label_for_both_columns() {
        assert_eq!(EditorTab::ALL.len(), 3);
        for tab in EditorTab::ALL {
            assert!(!tab.list_label().is_empty());
            assert!(!tab.editor_label().is_empty());
        }
        assert_eq!(EditorTab::ALL[0], EditorTab::Instrument);
        assert_eq!(EditorTab::ALL[2], EditorTab::Sample);
    }
}
