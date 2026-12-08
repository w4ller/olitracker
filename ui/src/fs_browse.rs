//! Pure, std-only helpers for the internal file browser (UI step 8h).
//!
//! There is no file-dialog dependency (a new crate needs approval), so the UI
//! ships its own browser. Everything that does **not** need egui lives here so it
//! can be unit-tested without a window: which extensions a [`FileKind`] accepts,
//! the hidden-file rule, directory listing + sorting (directories first,
//! case-insensitive), the `parent`/`join` path helpers, the initial directory of a
//! dialog and the "add the extension" rule of the Save name field.
//!
//! This module only *chooses* a path; it never reads or writes a `.olt`, `.wav` or
//! `.bin` payload, so exported/saved bytes are unaffected.
//!
//! Windows: the hidden *attribute* is not reachable from `std`, so only the
//! dot-prefix rule applies there; drive letters work because every path goes
//! through [`std::path`] (only the "up" button stops at a root such as `C:\`).

use std::path::{Path, PathBuf};

/// Which files a browser call is looking for. The extensions are used both as the
/// list filter and as the default extension the Save field appends.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileKind {
    /// `.olt` project files (File → Open / Save As).
    Project,
    /// `.wav` samples (File → Import WAV…, the Samples list `wav` button).
    Wav,
    /// `.bin` TH3 files: the export *folder* choice and File → Import .bin….
    Bin,
}

impl FileKind {
    /// Extensions accepted in this kind's file list (lower case, no dot).
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            FileKind::Project => &["olt"],
            FileKind::Wav => &["wav"],
            FileKind::Bin => &["bin"],
        }
    }

    /// Name the Save field starts with when there is no current file yet.
    pub fn default_name(self) -> &'static str {
        match self {
            FileKind::Project => "song.olt",
            FileKind::Wav => "sample.wav",
            FileKind::Bin => "",
        }
    }

    /// Short kind name, used in the window title and the filter line.
    pub fn label(self) -> &'static str {
        match self {
            FileKind::Project => "project",
            FileKind::Wav => "WAV sample",
            FileKind::Bin => "TH3 export",
        }
    }

    /// `.olt`-style description of the filter, shown next to the toggles.
    pub fn filter_label(self) -> String {
        self.extensions()
            .iter()
            .map(|ext| format!(".{ext}"))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Slot of this kind in the app's remembered-directory list, so the last folder
    /// is remembered per kind (UI state only, never in the `.olt` file).
    pub fn slot(self) -> usize {
        match self {
            FileKind::Project => 0,
            FileKind::Wav => 1,
            FileKind::Bin => 2,
        }
    }
}

/// What the browser does with the chosen path.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Pick an existing file.
    Open,
    /// Name a file to write (asks for a name, confirms overwriting).
    Save,
    /// Pick a directory (the export folder).
    Folder,
}

impl Mode {
    /// Label of the confirming button.
    pub fn verb(self) -> &'static str {
        match self {
            Mode::Open => "Open",
            Mode::Save => "Save",
            Mode::Folder => "Choose",
        }
    }

    /// Only Save asks for a file name.
    pub fn wants_name(self) -> bool {
        self == Mode::Save
    }

    /// Only file picking filters by extension; a folder choice lists every file so
    /// the folder content stays recognisable.
    pub fn filters_files(self) -> bool {
        self != Mode::Folder
    }
}

/// Window title for a `(kind, mode)` pair.
pub fn title(kind: FileKind, mode: Mode) -> String {
    match (kind, mode) {
        (FileKind::Project, Mode::Open) => "Open project".to_owned(),
        (FileKind::Project, Mode::Save) => "Save project as".to_owned(),
        (FileKind::Wav, Mode::Open) => "Import WAV sample".to_owned(),
        (FileKind::Bin, Mode::Open) => "Import TH3 .bin".to_owned(),
        (FileKind::Bin, Mode::Folder) => "Choose export folder".to_owned(),
        (kind, mode) => format!("{} {}", mode.verb(), kind.label()),
    }
}

/// One entry of a directory listing. `name` is the file name only (no directory
/// part), so [`join`] rebuilds the path.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
}

impl Entry {
    /// Text shown in the list: directories keep a trailing separator so the two
    /// kinds are distinguishable without an icon font.
    pub fn label(&self) -> String {
        if self.is_dir {
            format!("{}/", self.name)
        } else {
            self.name.clone()
        }
    }
}

/// Dot-files are hidden unless the "hidden" toggle is on (the Unix convention,
/// which also applies to `.olt`/`.wav` backup files created by tools).
pub fn is_hidden(name: &str) -> bool {
    name.starts_with('.')
}

/// Whether `name` ends in one of `extensions`, case-insensitively (`A.OLT`
/// matches `olt`).
pub fn has_extension(name: &str, extensions: &[&str]) -> bool {
    let Some(ext) = Path::new(name).extension() else {
        return false;
    };
    let ext = ext.to_string_lossy();
    extensions.iter().any(|want| want.eq_ignore_ascii_case(&ext))
}

/// Directories first, then case-insensitive by name; the raw name is the tie-break
/// so names differing only in case keep a stable order.
pub fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
}

/// List `dir`: sorted, dot-files removed unless `show_hidden`, and files filtered
/// to `extensions` unless `show_all` (an empty `extensions` keeps every file — that
/// is what a folder choice shows). Read errors become a one-line message for the
/// dialog instead of a panic, so an unreadable directory never breaks the UI.
pub fn list_dir(
    dir: &Path,
    extensions: &[&str],
    show_hidden: bool,
    show_all: bool,
) -> Result<Vec<Entry>, String> {
    let read = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut entries = Vec::new();
    for item in read {
        let item = item.map_err(|e| format!("{}: {e}", dir.display()))?;
        let name = item.file_name().to_string_lossy().into_owned();
        if name.is_empty() || (!show_hidden && is_hidden(&name)) {
            continue;
        }
        // `is_dir()` follows symlinks, so a symlinked directory opens like a
        // directory (we never recurse, so a link loop cannot hang the dialog).
        let is_dir = item.path().is_dir();
        if !is_dir && !show_all && !extensions.is_empty() && !has_extension(&name, extensions) {
            continue;
        }
        entries.push(Entry { name, is_dir });
    }
    sort_entries(&mut entries);
    Ok(entries)
}

/// `dir` joined with the `name` of one of its entries.
pub fn join(dir: &Path, name: &str) -> PathBuf {
    dir.join(name)
}

/// Parent of `dir`, or `None` at a filesystem root so "up" is disabled there (on
/// Windows that is the drive root, whose parent `std::path` does not report).
pub fn parent(dir: &Path) -> Option<PathBuf> {
    dir.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
}

/// Directory a dialog starts in: the remembered one when it still exists, else the
/// folder of the currently open project file, else the process working directory.
pub fn initial_dir(remembered: Option<&Path>, current_file: Option<&Path>) -> PathBuf {
    if let Some(dir) = remembered.filter(|dir| dir.is_dir()) {
        return dir.to_path_buf();
    }
    if let Some(dir) = current_file
        .and_then(Path::parent)
        .filter(|dir| !dir.as_os_str().is_empty() && dir.is_dir())
    {
        return dir.to_path_buf();
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// File name typed into the Save field: trimmed, rejected when empty or when it
/// carries a path separator, and given the kind's default extension when it has
/// none (`song` → `song.olt`; `song.txt` is kept as typed). Pure: the caller joins
/// the result onto the current directory.
pub fn save_name(typed: &str, extensions: &[&str]) -> Result<String, String> {
    let name = typed.trim();
    if name.is_empty() {
        return Err("the file name is empty".to_owned());
    }
    if name.contains('/') || name.contains('\\') {
        return Err("the file name must not contain a path separator".to_owned());
    }
    if name == "." || name == ".." {
        return Err("the file name must not be `.` or `..`".to_owned());
    }
    if extensions.is_empty() || Path::new(name).extension().is_some() {
        return Ok(name.to_owned());
    }
    Ok(format!("{name}.{}", extensions[0]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh, empty directory under the system temp dir (removed first so a
    /// previous failed run cannot leak entries into this one).
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "olitracker_fsbrowse_{}_{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create the temp dir");
        dir
    }

    fn names(entries: &[Entry]) -> Vec<String> {
        entries.iter().map(Entry::label).collect()
    }

    #[test]
    fn hidden_and_extension_rules() {
        assert!(is_hidden(".olt_backup"));
        assert!(!is_hidden("song.olt"));
        assert!(has_extension("A.OLT", &["olt"]), "extension match is case-insensitive");
        assert!(has_extension("song.olt", FileKind::Project.extensions()));
        assert!(!has_extension("song.olt", FileKind::Wav.extensions()));
        assert!(!has_extension("song", &["olt"]), "no extension at all");
        assert!(!has_extension("song.olt", &[]), "an empty filter matches nothing");
    }

    #[test]
    fn kinds_and_modes_describe_themselves() {
        assert_eq!(FileKind::Project.extensions(), &["olt"]);
        assert_eq!(FileKind::Wav.default_name(), "sample.wav");
        assert_eq!(FileKind::Project.filter_label(), ".olt");
        assert_eq!(FileKind::Project.slot(), 0);
        assert_eq!(FileKind::Wav.slot(), 1);
        assert_eq!(FileKind::Bin.slot(), 2);
        assert!(Mode::Save.wants_name() && Mode::Save.filters_files());
        assert!(Mode::Open.filters_files() && !Mode::Open.wants_name());
        assert!(!Mode::Folder.filters_files(), "a folder choice lists every file");
        assert_eq!(Mode::Folder.verb(), "Choose");
        assert_eq!(title(FileKind::Project, Mode::Open), "Open project");
        assert_eq!(title(FileKind::Bin, Mode::Folder), "Choose export folder");
    }

    #[test]
    fn sort_puts_directories_first_case_insensitively() {
        let mut entries = vec![
            Entry { name: "zeta.olt".into(), is_dir: false },
            Entry { name: "Beta".into(), is_dir: true },
            Entry { name: "Alpha.olt".into(), is_dir: false },
            Entry { name: "alpha".into(), is_dir: true },
        ];
        sort_entries(&mut entries);
        // Directories first (case-insensitively: alpha before Beta), then files.
        assert_eq!(
            entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            vec!["alpha", "Beta", "Alpha.olt", "zeta.olt"]
        );
    }

    #[test]
    fn list_dir_filters_sorts_and_hides_dotfiles() {
        let dir = temp_dir("list");
        std::fs::write(dir.join("zeta.olt"), b"x").unwrap();
        std::fs::write(dir.join("Alpha.olt"), b"x").unwrap();
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        std::fs::write(dir.join(".hidden.olt"), b"x").unwrap();
        std::fs::create_dir(dir.join("sub")).unwrap();
        std::fs::create_dir(dir.join("Another")).unwrap();

        // Default: dot-files hidden, only `.olt` files, directories first.
        let entries = list_dir(&dir, FileKind::Project.extensions(), false, false).unwrap();
        assert_eq!(
            names(&entries),
            vec!["Another/", "sub/", "Alpha.olt", "zeta.olt"]
        );
        assert!(entries[0].is_dir && !entries[2].is_dir);

        // "all files" keeps the other extensions but not the dot-files.
        let entries = list_dir(&dir, FileKind::Project.extensions(), false, true).unwrap();
        assert_eq!(
            names(&entries),
            vec!["Another/", "sub/", "Alpha.olt", "notes.txt", "zeta.olt"]
        );

        // "hidden" shows the dot-file, still filtered by extension.
        let entries = list_dir(&dir, FileKind::Project.extensions(), true, false).unwrap();
        assert_eq!(
            names(&entries),
            vec!["Another/", "sub/", ".hidden.olt", "Alpha.olt", "zeta.olt"]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_dir_reports_a_missing_directory() {
        let dir = temp_dir("missing").join("nope");
        let err = list_dir(&dir, FileKind::Project.extensions(), false, false)
            .expect_err("a missing directory is an error");
        assert!(
            err.contains("nope") && !err.contains('\n'),
            "one-line message with the path: {err}"
        );
    }

    #[test]
    fn parent_and_join() {
        assert_eq!(parent(Path::new("/a/b")), Some(PathBuf::from("/a")));
        assert_eq!(parent(Path::new("/")), None, "the root has no parent");
        assert_eq!(parent(Path::new("relative")), None, "an empty parent is none");
        assert_eq!(join(Path::new("/a"), "b.olt"), PathBuf::from("/a/b.olt"));
        assert_eq!(Entry { name: "sub".into(), is_dir: true }.label(), "sub/");
        assert_eq!(Entry { name: "a.olt".into(), is_dir: false }.label(), "a.olt");
    }

    #[test]
    fn save_name_adds_the_extension_only_when_missing() {
        let ext = FileKind::Project.extensions();
        assert_eq!(save_name("song", ext).unwrap(), "song.olt");
        assert_eq!(save_name("  spaced  ", ext).unwrap(), "spaced.olt");
        assert_eq!(save_name("song.OLT", ext).unwrap(), "song.OLT", "kept as typed");
        assert_eq!(save_name("song.txt", ext).unwrap(), "song.txt", "already has one");
        assert!(save_name("", ext).is_err());
        assert!(save_name("   ", ext).is_err());
        assert!(save_name("a/b.olt", ext).is_err());
        assert!(save_name("..", ext).is_err());
        assert_eq!(save_name("anything", &[]).unwrap(), "anything");
    }

    #[test]
    fn initial_dir_prefers_remembered_then_project_then_cwd() {
        let dir_a = temp_dir("init_a");
        let dir_b = temp_dir("init_b");
        let project = dir_b.join("song.olt");

        // The remembered directory wins while it still exists.
        assert_eq!(initial_dir(Some(&dir_a), Some(&project)), dir_a);
        // A remembered directory that disappeared falls back to the project's.
        let stale = dir_a.join("gone");
        assert_eq!(initial_dir(Some(&stale), Some(&project)), dir_b);
        // With no usable project path: the process working directory.
        let cwd = std::env::current_dir().expect("cwd");
        assert_eq!(initial_dir(None, Some(Path::new("song.olt"))), cwd);
        assert_eq!(initial_dir(None, None), cwd);

        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
    }
}
