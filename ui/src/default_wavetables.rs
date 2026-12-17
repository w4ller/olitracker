//! User-provided default wavetables loaded from disk at startup.
//!
//! Layout: `<root>/<min>-<max>/<name>.bin`. Only `0-<max>` range folders are
//! accepted (`min` must be `0`, matching [`Wavetable`]'s `0..=height` invariant).
//! Each `.bin` file is exactly [`WAVE_LEN`] raw bytes; every byte must be
//! `<= max`, and `height` is set to `max` (so `0-21` is DAC-native and a future
//! `0-31` folder loads at height 31 and is rescaled by [`quantize_wavetable`]).
//!
//! Loading never fails: a missing or empty root yields no tables and no warnings
//! (the built-in `square` from [`Song::new`] is always there), while an invalid
//! file is skipped with a warning. Ordering is deterministic — range folders by
//! `max` ascending, then file stems ascending — and a duplicate stem (the same
//! name in two range folders, or a literal `name@max` file) is disambiguated
//! with an `@max` suffix so saved projects keep stable indices.
//!
//! Discovery (first existing directory wins): the `OLITRACKER_WAVETABLES`
//! environment variable, then `./wavetables`, then `<CARGO_MANIFEST_DIR>/wavetables`,
//! then the workspace root `<CARGO_MANIFEST_DIR>/../wavetables`. This keeps the
//! binary usable both from `cargo run` and from a working directory holding its
//! own `wavetables/` folder.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use olitracker_core::song::{Wavetable, WAVE_LEN};

/// Environment variable that overrides the default wavetable folder.
pub const ENV_VAR: &str = "OLITRACKER_WAVETABLES";

/// Result of the startup load: the root that was used (if any), the validated
/// tables, and one warning per skipped file/folder.
#[derive(Clone, Debug, Default)]
pub struct LoadedDefaults {
    pub root: Option<PathBuf>,
    pub tables: Vec<Wavetable>,
    pub warnings: Vec<String>,
}

/// Find the wavetable root at startup. Returns `None` when no candidate exists,
/// which is the normal "square only" case.
pub fn discover_root() -> Option<PathBuf> {
    if let Some(raw) = std::env::var_os(ENV_VAR) {
        let path = PathBuf::from(raw);
        // An explicit override is authoritative: do not fall back to the repo
        // folder when the user pointed somewhere else.
        return path.is_dir().then_some(path);
    }
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut candidates = vec![PathBuf::from("wavetables"), manifest.join("wavetables")];
    if let Some(workspace) = manifest.parent() {
        candidates.push(workspace.join("wavetables"));
    }
    candidates.into_iter().find(|dir| dir.is_dir())
}

/// Discover the root and load it. Never panics; a missing root is the normal
/// square-only startup.
pub fn load_from_disk() -> LoadedDefaults {
    match discover_root() {
        Some(root) => {
            let (tables, warnings) = load(&root);
            LoadedDefaults {
                root: Some(root),
                tables,
                warnings,
            }
        }
        None => LoadedDefaults::default(),
    }
}

/// Load and validate every range folder under `root`.
///
/// Missing/empty roots return `(vec![], vec![])`; invalid files are skipped and
/// reported in the warning list (with the file path and the reason).
pub fn load(root: &Path) -> (Vec<Wavetable>, Vec<String>) {
    let mut tables = Vec::new();
    let mut warnings = Vec::new();
    if !root.is_dir() {
        return (tables, warnings);
    }
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(err) => {
            warnings.push(format!("{}: cannot read folder: {err}", root.display()));
            return (tables, warnings);
        }
    };

    let mut ranges: Vec<(u16, PathBuf)> = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => {
                warnings.push(format!("{}: cannot read entry: {err}", root.display()));
                continue;
            }
        };
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(max) = parse_range_dir(&name) {
            ranges.push((max, path));
        }
    }
    ranges.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));

    let mut used_names: HashSet<String> = HashSet::new();
    for (max, dir) in ranges {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(err) => {
                warnings.push(format!("{}: cannot read folder: {err}", dir.display()));
                continue;
            }
        };
        let mut files: Vec<PathBuf> = Vec::new();
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    warnings.push(format!("{}: cannot read entry: {err}", dir.display()));
                    continue;
                }
            };
            let path = entry.path();
            if path.is_file() && has_bin_extension(&path) {
                files.push(path);
            }
        }
        files.sort_by(|a, b| file_sort_key(a).cmp(&file_sort_key(b)));

        for path in files {
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            if stem.is_empty() {
                continue;
            }
            let bytes = match std::fs::read(&path) {
                Ok(bytes) => bytes,
                Err(err) => {
                    warnings.push(format!("{}: cannot read file: {err}", path.display()));
                    continue;
                }
            };
            if bytes.len() != WAVE_LEN {
                warnings.push(format!(
                    "{}: expected {WAVE_LEN} bytes, got {}",
                    path.display(),
                    bytes.len()
                ));
                continue;
            }
            if let Some((index, &value)) = bytes
                .iter()
                .enumerate()
                .find(|(_, &value)| value as u16 > max)
            {
                warnings.push(format!(
                    "{}: byte {index} = {value} exceeds range 0..={max}",
                    path.display()
                ));
                continue;
            }
            let points: Vec<u16> = bytes.iter().map(|&b| b as u16).collect();
            match Wavetable::new(stem.clone(), WAVE_LEN, max, points) {
                Ok(mut wavetable) => {
                    wavetable.name = unique_name(&mut used_names, &stem, max);
                    tables.push(wavetable);
                }
                Err(err) => warnings.push(format!("{}: {err}", path.display())),
            }
        }
    }
    (tables, warnings)
}

/// Parse a range folder name: exactly `0-<max>` with a positive decimal `max`
/// and no leading zeros. Returns the folder's amplitude height.
fn parse_range_dir(name: &str) -> Option<u16> {
    let (min, max) = name.split_once('-')?;
    if min != "0" || max.is_empty() || max.len() > 5 {
        return None;
    }
    if !max.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if max.len() > 1 && max.starts_with('0') {
        return None;
    }
    let max: u16 = max.parse().ok()?;
    (max >= 1).then_some(max)
}

fn has_bin_extension(path: &Path) -> bool {
    path.extension()
        .map(|ext| ext.to_string_lossy().eq_ignore_ascii_case("bin"))
        .unwrap_or(false)
}

/// Deterministic file order: stem first, then the full file name as a tiebreak.
fn file_sort_key(path: &Path) -> (String, String) {
    (
        path.file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
        path.file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default(),
    )
}

/// Keep the file stem as the name when unused, else `stem@max`, else
/// `stem@max-2`, `stem@max-3`, ... so every table in the folder has a stable,
/// unique name.
fn unique_name(used: &mut HashSet<String>, stem: &str, max: u16) -> String {
    if used.insert(stem.to_owned()) {
        return stem.to_owned();
    }
    let base = format!("{stem}@{max}");
    if used.insert(base.clone()) {
        return base;
    }
    let mut n = 2u32;
    loop {
        let candidate = format!("{base}-{n}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        n += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use olitracker_core::song::{quantize_wavetable, Target, WAVE_MAX};

    fn temp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "olitracker_default_wavetables_{}_{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create the temp root");
        dir
    }

    fn write_file(root: &Path, range: &str, file: &str, bytes: &[u8]) {
        let dir = root.join(range);
        std::fs::create_dir_all(&dir).expect("create the range dir");
        std::fs::write(dir.join(file), bytes).expect("write the fixture");
    }

    fn ramp() -> Vec<u8> {
        (0..WAVE_LEN).map(|i| (i % 22) as u8).collect()
    }

    #[test]
    fn missing_and_empty_roots_are_square_only_without_warnings() {
        let missing = temp_root("missing").join("does-not-exist");
        let (tables, warnings) = load(&missing);
        assert!(tables.is_empty());
        assert!(warnings.is_empty(), "a missing folder is normal: {warnings:?}");

        let empty = temp_root("empty");
        std::fs::create_dir_all(empty.join("not-a-range")).expect("create a stray dir");
        let (tables, warnings) = load(&empty);
        assert!(tables.is_empty());
        assert!(warnings.is_empty(), "an empty folder is normal: {warnings:?}");
        let _ = std::fs::remove_dir_all(&empty);
    }

    #[test]
    fn valid_files_load_sorted_with_height_from_folder_name() {
        let root = temp_root("sorted");
        let wave = ramp();
        write_file(&root, "0-21", "triangle.bin", &wave);
        write_file(&root, "0-21", "sine.bin", &wave);
        write_file(&root, "0-21", "saw.bin", &wave);

        let (tables, warnings) = load(&root);
        assert!(warnings.is_empty(), "{warnings:?}");
        let names: Vec<&str> = tables.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, vec!["saw", "sine", "triangle"]);
        for table in &tables {
            assert_eq!(table.width, WAVE_LEN);
            assert_eq!(table.height, WAVE_MAX as u16);
            assert_eq!(table.points.len(), WAVE_LEN);
        }
        assert_eq!(
            tables[0].points,
            wave.iter().map(|&b| b as u16).collect::<Vec<_>>()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn non_bin_files_and_readme_are_ignored() {
        let root = temp_root("nonbin");
        write_file(&root, "0-21", "README.md", b"# docs");
        write_file(&root, "0-21", "notes.txt", b"hello");
        write_file(&root, "0-21", "sine.BIN", &ramp());

        let (tables, warnings) = load(&root);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].name, "sine");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wrong_size_files_are_skipped_with_warnings() {
        let root = temp_root("size");
        write_file(&root, "0-21", "short.bin", &vec![0u8; WAVE_LEN - 1]);
        write_file(&root, "0-21", "long.bin", &vec![0u8; WAVE_LEN + 1]);

        let (tables, warnings) = load(&root);
        assert!(tables.is_empty());
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings
            .iter()
            .any(|w| w.contains("short.bin") && w.contains("255")));
        assert!(warnings
            .iter()
            .any(|w| w.contains("long.bin") && w.contains("257")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn out_of_range_bytes_are_skipped_with_warnings() {
        let root = temp_root("range");
        let mut bad = vec![0u8; WAVE_LEN];
        bad[5] = 22;
        write_file(&root, "0-21", "bad.bin", &bad);
        let mut edge = vec![0u8; WAVE_LEN];
        edge[0] = 21;
        write_file(&root, "0-21", "edge.bin", &edge);

        let (tables, warnings) = load(&root);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("bad.bin"));
        assert!(warnings[0].contains("byte 5 = 22"));
        assert!(warnings[0].contains("0..=21"));
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].name, "edge");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn malformed_range_folders_are_ignored() {
        let root = temp_root("malformed");
        for dir in ["21-0", "0-", "-21", "0-x", "0-021", "1-21", "0-0", "00-21"] {
            write_file(&root, dir, "sine.bin", &ramp());
        }
        let (tables, warnings) = load(&root);
        assert!(tables.is_empty());
        assert!(
            warnings.is_empty(),
            "non-range folders are not wavetable folders"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn future_range_31_folder_loads_height_31_and_quantizes_to_the_target() {
        let root = temp_root("range31");
        let mut wave = vec![0u8; WAVE_LEN];
        for (i, value) in wave.iter_mut().enumerate() {
            *value = (i % 32) as u8;
        }
        write_file(&root, "0-31", "sine.bin", &wave);

        let (tables, warnings) = load(&root);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].height, 31);
        let profile = Target::Th3V03.profile();
        let quantized = quantize_wavetable(&tables[0], &profile);
        assert_eq!(quantized.len(), WAVE_LEN);
        assert!(quantized.iter().all(|&p| p <= profile.per_channel_max));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ranges_order_by_max_then_files_by_name() {
        let root = temp_root("order");
        write_file(&root, "0-31", "a.bin", &vec![0u8; WAVE_LEN]);
        write_file(&root, "0-21", "z.bin", &vec![0u8; WAVE_LEN]);

        let (tables, warnings) = load(&root);
        assert!(warnings.is_empty(), "{warnings:?}");
        let names: Vec<&str> = tables.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, vec!["z", "a"]);
        assert_eq!(tables[0].height, 21);
        assert_eq!(tables[1].height, 31);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn duplicate_stems_across_ranges_are_disambiguated_with_at_max() {
        let root = temp_root("dupes");
        write_file(&root, "0-21", "sine.bin", &ramp());
        write_file(&root, "0-31", "sine.bin", &vec![0u8; WAVE_LEN]);

        let (tables, warnings) = load(&root);
        assert!(warnings.is_empty(), "{warnings:?}");
        let names: Vec<&str> = tables.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, vec!["sine", "sine@31"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_literal_at_name_does_not_collide_with_a_disambiguated_one() {
        let root = temp_root("collide");
        write_file(&root, "0-21", "sine.bin", &ramp());
        write_file(&root, "0-21", "sine@31.bin", &ramp());
        write_file(&root, "0-31", "sine.bin", &vec![0u8; WAVE_LEN]);

        let (tables, warnings) = load(&root);
        assert!(warnings.is_empty(), "{warnings:?}");
        let names: Vec<&str> = tables.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, vec!["sine", "sine@31", "sine@31-2"]);
        let _ = std::fs::remove_dir_all(&root);
    }
}

