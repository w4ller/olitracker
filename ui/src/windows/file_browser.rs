//! Internal file browser dialog (UI step 8h): the one window used by File → Open,
//! File → Save As, File → Import WAV… and the Export popup's folder picker.
//!
//! There is no file-dialog crate (a new dependency needs approval), so the dialog
//! is drawn with egui itself. Everything that does not need egui — filtering,
//! sorting, `parent`/`join`, the extension rule, the "add the extension" rule of
//! the name field — lives in the pure, unit-tested [`crate::fs_browse`] module;
//! this file adds the state machine ([`FileBrowser`]) and the window ([`show`]).
//!
//! The dialog only *chooses a path*: the caller ([`crate::app`]) performs the
//! open/save/import/export-folder action, so nothing here can touch the song, the
//! `.olt` format or the exported `.bin` bytes.
//!
//! Keyboard: while the dialog is open the Pattern grid takes no keys (the app
//! gates on `browser.is_some()`); closing the dialog surrenders egui focus so the
//! tracker shortcuts work again.

use std::path::PathBuf;

use eframe::egui;

use crate::fs_browse::{self, Entry, FileKind, Mode};

/// Height of the scrollable entry list.
const LIST_HEIGHT: f32 = 280.0;

/// What the user did with the dialog this frame.
pub enum Outcome {
    /// Still open, nothing decided.
    None,
    /// Cancelled (button or Escape): the caller closes it.
    Cancel,
    /// A path was chosen: the caller performs the action and closes the dialog (or
    /// keeps it open with an error message).
    Chosen(PathBuf),
}

/// State of the one open file browser. UI state only: never saved in the `.olt`
/// file and never part of the undo stack.
pub struct FileBrowser {
    pub kind: FileKind,
    pub mode: Mode,
    /// Directory currently listed.
    pub dir: PathBuf,
    /// Editable copy of `dir` for the small "path" row (Enter jumps to it).
    pub dir_edit: String,
    /// Save mode only: the file name to write.
    pub file_name: String,
    /// Highlighted entry name (a directory or a file of `dir`).
    pub selected: Option<String>,
    /// Entries of `dir` after filtering and sorting.
    pub entries: Vec<Entry>,
    pub show_hidden: bool,
    /// Show files whose extension does not match the kind's filter.
    pub show_all: bool,
    /// Last listing/action error, shown in red under the list.
    pub error: Option<String>,
    /// Save mode: a chosen path that already exists, waiting for "Overwrite?".
    pub overwrite: Option<PathBuf>,
}

impl FileBrowser {
    /// A browser in `mode` for `kind`, starting in `dir` and listing it once.
    pub fn new(kind: FileKind, mode: Mode, dir: PathBuf, file_name: String) -> FileBrowser {
        let mut browser = FileBrowser {
            kind,
            mode,
            dir_edit: dir.display().to_string(),
            dir,
            file_name,
            selected: None,
            entries: Vec::new(),
            show_hidden: false,
            show_all: false,
            error: None,
            overwrite: None,
        };
        browser.reload();
        browser
    }

    /// Extensions the list filters on (empty in folder mode: everything shows).
    fn extensions(&self) -> &'static [&'static str] {
        if self.mode.filters_files() {
            self.kind.extensions()
        } else {
            &[]
        }
    }

    /// Re-list the current directory, keeping an error line on failure.
    pub fn reload(&mut self) {
        match fs_browse::list_dir(&self.dir, self.extensions(), self.show_hidden, self.show_all) {
            Ok(entries) => {
                self.entries = entries;
                self.error = None;
                // Drop a selection that is no longer listed (deleted/filtered out).
                if let Some(name) = &self.selected {
                    if !self.entries.iter().any(|e| &e.name == name) {
                        self.selected = None;
                    }
                }
            }
            Err(err) => {
                self.entries.clear();
                self.selected = None;
                self.error = Some(err);
            }
        }
    }

    /// Enter `dir` (clearing the selection and any pending overwrite) and list it.
    pub fn set_dir(&mut self, dir: PathBuf) {
        self.dir = dir;
        self.dir_edit = self.dir.display().to_string();
        self.selected = None;
        self.overwrite = None;
        self.reload();
    }

    /// Enter the sub-directory `name` of the current directory.
    pub fn enter(&mut self, name: &str) {
        self.set_dir(fs_browse::join(&self.dir, name));
    }

    /// Go to the parent directory; `false` when already at a filesystem root.
    pub fn up(&mut self) -> bool {
        match fs_browse::parent(&self.dir) {
            Some(parent) => {
                self.set_dir(parent);
                true
            }
            None => false,
        }
    }

    /// Jump to the path typed in the "path" row: a directory is entered, a file is
    /// selected inside its own directory. Anything else is an error for the red line.
    pub fn jump(&mut self, typed: &str) -> Result<(), String> {
        let typed = typed.trim();
        if typed.is_empty() {
            return Err("the path is empty".to_owned());
        }
        let path = PathBuf::from(typed);
        if path.is_dir() {
            self.set_dir(path);
            return Ok(());
        }
        if path.is_file() {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            self.set_dir(parent);
            if self.entries.iter().any(|e| e.name == name) {
                self.selected = Some(name.clone());
            }
            if self.mode.wants_name() {
                self.file_name = name;
            }
            return Ok(());
        }
        Err(format!("{typed}: no such directory or file"))
    }

    /// The path the confirming button would return, or why it cannot yet.
    ///
    /// Open: the selected file. Save: `dir` + the name field (with the kind's
    /// extension added when the name has none). Folder: the selected directory,
    /// else the current one.
    pub fn confirm_path(&self) -> Result<PathBuf, String> {
        match self.mode {
            Mode::Folder => {
                if let Some(entry) = self.selected_entry() {
                    if entry.is_dir {
                        return Ok(fs_browse::join(&self.dir, &entry.name));
                    }
                }
                Ok(self.dir.clone())
            }
            Mode::Save => {
                let name = fs_browse::save_name(&self.file_name, self.extensions())?;
                Ok(fs_browse::join(&self.dir, &name))
            }
            Mode::Open => match self.selected_entry() {
                Some(entry) if !entry.is_dir => Ok(fs_browse::join(&self.dir, &entry.name)),
                Some(_) => Err("select a file, not a directory".to_owned()),
                None => Err("select a file".to_owned()),
            },
        }
    }

    /// The highlighted entry, if it is still listed.
    fn selected_entry(&self) -> Option<&Entry> {
        let name = self.selected.as_deref()?;
        self.entries.iter().find(|e| e.name == name)
    }
}

/// Draw the dialog and report what the user decided this frame.
///
/// Not modal in the egui sense (the panels behind stay drawn), but the app ignores
/// tracker/transport keys while a browser is open, so typing never leaks into the
/// pattern grid. Escape cancels; Enter (and a double click) opens the selected
/// directory or confirms a file; Enter in the path row jumps instead.
pub fn show(ctx: &egui::Context, b: &mut FileBrowser) -> Outcome {
    let (enter, escape) = ctx.input(|i| {
        (
            i.key_pressed(egui::Key::Enter),
            i.key_pressed(egui::Key::Escape),
        )
    });
    let filters_before = (b.show_hidden, b.show_all);

    let mut confirm = false;
    let mut cancel = escape;
    let mut jump = false;
    let mut go_up = false;
    let mut refresh = false;
    let mut overwrite: Option<PathBuf> = None;
    let mut enter_handled = false;

    egui::Window::new(fs_browse::title(b.kind, b.mode))
        .collapsible(false)
        .resizable(true)
        .default_width(560.0)
        .show(ctx, |ui| {
            // --- path row: the old text field, still here as a shortcut ---------
            ui.horizontal(|ui| {
                ui.label("path:");
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut b.dir_edit)
                        .desired_width(300.0)
                        .hint_text("/home/you/songs"),
                );
                if resp.lost_focus() && enter {
                    jump = true;
                    enter_handled = true;
                }
                if ui
                    .button("Go")
                    .on_hover_text("Jump to the typed path (Enter)")
                    .clicked()
                {
                    jump = true;
                }
                if ui
                    .add_enabled(
                        fs_browse::parent(&b.dir).is_some(),
                        egui::Button::new("Up"),
                    )
                    .on_hover_text("Parent directory")
                    .clicked()
                {
                    go_up = true;
                }
                if ui
                    .small_button("⟳")
                    .on_hover_text("Reload this directory")
                    .clicked()
                {
                    refresh = true;
                }
            });

            // --- filter row -----------------------------------------------------
            ui.horizontal(|ui| {
                let _ = ui
                    .checkbox(&mut b.show_hidden, "hidden")
                    .on_hover_text("Show dot-files");
                if b.mode.filters_files() {
                    let _ = ui
                        .checkbox(&mut b.show_all, "all files")
                        .on_hover_text("Ignore the extension filter");
                    let _ = ui.weak(format!("({})", b.kind.filter_label()));
                } else {
                    let _ = ui.weak("(folder: every file is listed)");
                }
            });

            // --- name row (Save mode only) --------------------------------------
            if b.mode.wants_name() {
                ui.horizontal(|ui| {
                    ui.label("name:");
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut b.file_name).desired_width(240.0),
                    );
                    if resp.lost_focus() && enter {
                        confirm = true;
                        enter_handled = true;
                    }
                });
            }

            ui.separator();

            // --- entry list -----------------------------------------------------
            let mut clicked: Option<(String, bool, bool)> = None;
            egui::ScrollArea::vertical()
                .max_height(LIST_HEIGHT)
                .auto_shrink([false; 2])
                .id_source("file_browser_list")
                .show(ui, |ui| {
                    if b.entries.is_empty() {
                        let _ = ui.weak("(no entries — try the path row or Up)");
                    }
                    for entry in &b.entries {
                        let selected = b.selected.as_deref() == Some(entry.name.as_str());
                        let resp = ui.selectable_label(selected, entry.label());
                        if resp.double_clicked() {
                            clicked = Some((entry.name.clone(), entry.is_dir, true));
                        } else if resp.clicked() {
                            clicked = Some((entry.name.clone(), entry.is_dir, false));
                        }
                    }
                });
            // A click selects (and prefills the name field); a double click opens a
            // directory or confirms a file.
            if let Some((name, is_dir, double)) = clicked {
                b.overwrite = None;
                b.selected = Some(name.clone());
                if is_dir {
                    if double {
                        b.enter(&name);
                    }
                } else {
                    if b.mode.wants_name() {
                        b.file_name = name;
                    }
                    if double {
                        confirm = true;
                    }
                }
            }
            // Enter opens the selected directory, else confirms the choice (when no
            // text field took the key this frame).
            if enter && !enter_handled && !ctx.wants_keyboard_input() {
                let dir_name = b
                    .selected_entry()
                    .filter(|entry| entry.is_dir)
                    .map(|entry| entry.name.clone());
                match dir_name {
                    Some(name) => b.enter(&name),
                    None => confirm = true,
                }
            }

            // --- error line, overwrite confirmation, buttons ---------------------
            if let Some(err) = &b.error {
                let _ = ui.colored_label(egui::Color32::RED, err);
            }
            if let Some(path) = b.overwrite.clone() {
                ui.horizontal(|ui| {
                    let _ = ui.colored_label(
                        egui::Color32::YELLOW,
                        format!("{} exists. Overwrite?", path.display()),
                    );
                    if ui.button("Overwrite").clicked() {
                        overwrite = Some(path.clone());
                    }
                    if ui.button("no").clicked() {
                        b.overwrite = None;
                    }
                });
            }
            ui.separator();
            ui.horizontal(|ui| {
                let target = b.confirm_path();
                if ui
                    .add_enabled(target.is_ok(), egui::Button::new(b.mode.verb()))
                    .clicked()
                {
                    confirm = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    match &target {
                        Ok(path) => {
                            let _ = ui.weak(path.display().to_string());
                        }
                        Err(why) => {
                            let _ = ui.weak(why.as_str());
                        }
                    }
                });
            });
        });

    // Toggling a filter re-lists once (directory changes reload through `set_dir`).
    if (b.show_hidden, b.show_all) != filters_before {
        b.reload();
    }
    if jump {
        let typed = b.dir_edit.clone();
        if let Err(err) = b.jump(&typed) {
            b.error = Some(err);
        }
    } else if go_up {
        b.up();
    } else if refresh {
        b.reload();
    }
    if cancel {
        return Outcome::Cancel;
    }
    if let Some(path) = overwrite {
        return Outcome::Chosen(path);
    }
    if confirm {
        match b.confirm_path() {
            Ok(path) => {
                // Save mode: never clobber silently, ask once.
                if b.mode == Mode::Save && path.exists() {
                    b.error = None;
                    b.overwrite = Some(path);
                } else {
                    return Outcome::Chosen(path);
                }
            }
            Err(err) => b.error = Some(err),
        }
    }
    Outcome::None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh temp directory with a couple of files and one sub-directory.
    fn fixture(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "olitracker_browser_{}_{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("songs")).unwrap();
        std::fs::write(dir.join("song.olt"), b"x").unwrap();
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        std::fs::write(dir.join(".backup.olt"), b"x").unwrap();
        std::fs::write(dir.join("songs").join("deep.olt"), b"x").unwrap();
        dir
    }

    fn names(b: &FileBrowser) -> Vec<String> {
        b.entries.iter().map(Entry::label).collect()
    }

    #[test]
    fn listing_enter_and_up() {
        let dir = fixture("walk");
        let mut b = FileBrowser::new(FileKind::Project, Mode::Open, dir.clone(), String::new());
        assert_eq!(names(&b), vec!["songs/", "song.olt"], "filtered and sorted");

        b.enter("songs");
        assert_eq!(b.dir, dir.join("songs"));
        assert_eq!(b.dir_edit, dir.join("songs").display().to_string());
        assert_eq!(names(&b), vec!["deep.olt"]);

        assert!(b.up());
        assert_eq!(b.dir, dir, "up returns to the parent");
        assert_eq!(b.selected, None, "changing directory clears the selection");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hidden_and_all_files_toggles_change_the_listing() {
        let dir = fixture("toggles");
        let mut b = FileBrowser::new(FileKind::Project, Mode::Open, dir.clone(), String::new());
        assert!(!names(&b).contains(&".backup.olt".to_string()));

        b.show_hidden = true;
        b.reload();
        assert!(names(&b).contains(&".backup.olt".to_string()));

        b.show_hidden = false;
        b.show_all = true;
        b.reload();
        assert!(names(&b).contains(&"notes.txt".to_string()), "all files shows non-.olt");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn jump_enters_a_directory_or_selects_a_file() {
        let dir = fixture("jump");
        let mut b = FileBrowser::new(FileKind::Project, Mode::Open, dir.clone(), String::new());

        b.jump(&dir.join("songs").display().to_string()).unwrap();
        assert_eq!(b.dir, dir.join("songs"));

        b.jump(&dir.join("song.olt").display().to_string()).unwrap();
        assert_eq!(b.dir, dir, "a file jumps to its own directory");
        assert_eq!(b.selected.as_deref(), Some("song.olt"));

        assert!(b.jump("").is_err(), "an empty path is an error");
        let missing = dir.join("nope");
        assert!(b.jump(&missing.display().to_string()).is_err());
        assert_eq!(b.dir, dir, "a failed jump leaves the listing alone");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn confirm_path_per_mode() {
        let dir = fixture("confirm");
        let file = dir.join("song.olt");

        // Open needs a file selection; a directory is refused.
        let mut open = FileBrowser::new(FileKind::Project, Mode::Open, dir.clone(), String::new());
        assert!(open.confirm_path().is_err());
        open.selected = Some("songs".into());
        assert!(open.confirm_path().is_err(), "a directory is not a file");
        open.selected = Some("song.olt".into());
        assert_eq!(open.confirm_path().unwrap(), file);

        // Save derives the path from the name field and adds the extension.
        let mut save = FileBrowser::new(FileKind::Project, Mode::Save, dir.clone(), "take1".into());
        assert_eq!(save.confirm_path().unwrap(), dir.join("take1.olt"));
        save.file_name = "  ".into();
        assert!(save.confirm_path().is_err(), "an empty name cannot be saved");

        // Folder: the selected directory, else the current one.
        let mut folder = FileBrowser::new(FileKind::Wav, Mode::Folder, dir.clone(), String::new());
        assert_eq!(folder.confirm_path().unwrap(), dir);
        folder.selected = Some("songs".into());
        assert_eq!(folder.confirm_path().unwrap(), dir.join("songs"));
        folder.selected = Some("song.olt".into());
        assert_eq!(folder.confirm_path().unwrap(), dir, "a file is not a folder");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn listing_errors_land_in_the_error_line() {
        let dir = fixture("missing").join("gone");
        let b = FileBrowser::new(FileKind::Wav, Mode::Open, dir, String::new());
        assert!(b.entries.is_empty());
        assert!(b.error.as_deref().unwrap().contains("gone"));
    }

    /// Headless smoke test: one real egui pass drawing the dialog in every mode
    /// (no display needed). It cannot check pixels, only that the window, the list
    /// and the buttons build without panicking.
    #[test]
    fn dialog_renders_headlessly_in_every_mode() {
        let dir = fixture("render");
        let ctx = egui::Context::default();
        for (kind, mode) in [
            (FileKind::Project, Mode::Open),
            (FileKind::Project, Mode::Save),
            (FileKind::Bin, Mode::Folder),
        ] {
            let mut b = FileBrowser::new(kind, mode, dir.clone(), kind.default_name().to_owned());
            let output = ctx.run(Default::default(), |ctx| {
                assert!(matches!(show(ctx, &mut b), Outcome::None), "nothing chosen");
            });
            assert!(!output.shapes.is_empty(), "{mode:?} must draw something");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
