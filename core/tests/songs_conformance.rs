//! Conformance suite for the committed TH3 test songs.
//!
//! The asm repository (`olitracker3v_asm`) commits one listenable song per
//! player variant under `songs/`, together with `songs/manifest.txt`: the
//! plain-text contract holding the variant byte, the embedding player, the
//! `.olt` source, the exact size, the SHA-256, the expected round-trip verdict
//! and the importer warnings that are acceptable. This test is the Rust half of
//! that contract. For every song marked `round_trip identical` it checks that
//!
//! 1. the file is a TH3 file of the declared variant with the declared size,
//! 2. the importer reports [`RoundTrip::Identical`], i.e. `th3::export` of the
//!    imported song reproduces the committed bytes exactly,
//! 3. no importer warning appears outside the block's `allow_warning` lines,
//! 4. the `.olt` source exists (the song stays rebuildable), and
//! 5. the player that embeds it really contains `INCLUDEBIN "songs/<file>"`.
//!
//! SHA-256 is deliberately **not** checked here: `core` has no hashing
//! dependency, and the asm repository's `tests/run_tests.py` checks it with
//! `hashlib`. Variant `0x06` has a read-only importer and a registry profile
//! but keeps imported tables verbatim and never re-exports them (only authored
//! songs use the experimental target), so its block says
//! `round_trip unchecked`; the test asserts that `th3::export` refuses the
//! imported song (a `RoundTrip::Unreproducible` verdict) and does not enforce
//! the warning allow-list there, because the manifest predates the importer and
//! is deliberately left unchanged.
//!
//! Manifest-only fixtures exist for the Rust renderer test bench and have no
//! hardware player embedding; `player none` marks them, just as `source none`
//! marks songs without an `.olt` source.
//!
//! The directory is found through `OLITRACKER_SONGS_DIR`, else as a sibling
//! checkout (`../../olitracker3v_asm/songs`). When neither exists every test
//! returns without failing, so `cargo test` stays green on a machine without the
//! asm repository. `songs_local/` is never read: personal songs are not
//! committed and are not part of the contract.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use olitracker_core::import_th3::{self, RoundTrip};
use olitracker_core::th3;

/// One `[song <file>]` block of `songs/manifest.txt`.
struct Song {
    name: String,
    fields: BTreeMap<String, String>,
    allow_warnings: Vec<String>,
}

/// Locate `songs/`: `OLITRACKER_SONGS_DIR`, else the sibling asm checkout.
fn songs_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("OLITRACKER_SONGS_DIR") {
        let dir = PathBuf::from(dir);
        if dir.is_dir() {
            return Some(dir);
        }
        panic!(
            "OLITRACKER_SONGS_DIR is set to {} which is not a directory",
            dir.display()
        );
    }
    let sibling = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent() // the workspace root
        .and_then(Path::parent) // the directory holding both checkouts
        .map(|both| both.join("olitracker3v_asm").join("songs"))?;
    sibling.is_dir().then_some(sibling)
}

/// Parse the manifest. Unknown sections are errors here: the block format is
/// the contract, so a typo must not silently weaken it.
fn manifest(dir: &Path) -> Vec<Song> {
    let path = dir.join("manifest.txt");
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let mut songs: Vec<Song> = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(inner) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            let mut parts = inner.split_whitespace();
            let kind = parts.next().unwrap_or_default();
            assert_eq!(
                kind,
                "song",
                "{}:{}: only `[song <file>]` sections are allowed",
                path.display(),
                index + 1
            );
            let name = parts.next().unwrap_or_else(|| {
                panic!(
                    "{}:{}: `[song]` needs a file name",
                    path.display(),
                    index + 1
                )
            });
            songs.push(Song {
                name: name.to_string(),
                fields: BTreeMap::new(),
                allow_warnings: Vec::new(),
            });
            continue;
        }
        let Some(song) = songs.last_mut() else {
            continue; // `manifest_version` and friends live before the first block
        };
        let (key, value) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let key = key.to_ascii_lowercase();
        let value = value.trim();
        if key == "allow_warning" {
            song.allow_warnings.push(value.to_string());
        } else {
            song.fields.insert(key, value.to_string());
        }
    }
    songs
}
/// Declared variant byte of a block (`variant 0x04`).
fn variant_of(song: &Song) -> u8 {
    let raw = field(song, "variant");
    let digits = raw.trim_start_matches("0x").trim_start_matches("0X");
    u8::from_str_radix(digits, 16).unwrap_or_else(|_| panic!("{}: bad `variant {raw}`", song.name))
}

/// A required manifest field.
fn field<'a>(song: &'a Song, key: &str) -> &'a str {
    song.fields
        .get(key)
        .map(String::as_str)
        .unwrap_or_else(|| panic!("{}: manifest block is missing `{key}`", song.name))
}

#[test]
fn every_committed_song_round_trips() {
    let Some(dir) = songs_dir() else {
        eprintln!("songs conformance: no songs/ checkout found (set OLITRACKER_SONGS_DIR), skipped");
        return;
    };
    let songs = manifest(&dir);
    assert!(
        !songs.is_empty(),
        "{} lists no songs",
        dir.join("manifest.txt").display()
    );

    for song in &songs {
        let path = dir.join(&song.name);
        let bin = std::fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));

        // 1. header, declared variant and declared size.
        let variant = variant_of(song);
        assert!(
            bin.len() > 4,
            "{}: {} byte(s) cannot hold a TH3 header",
            song.name,
            bin.len()
        );
        assert_eq!(&bin[..3], b"TH3", "{}: not a TH3 file", song.name);
        assert_eq!(
            bin[3], variant,
            "{}: variant byte is {:#04x}, manifest says {variant:#04x}",
            song.name, bin[3]
        );
        let size: usize = field(song, "size")
            .parse()
            .unwrap_or_else(|_| panic!("{}: bad `size {}`", song.name, field(song, "size")));
        assert_eq!(bin.len(), size, "{}: size", song.name);

        // 2. the source it can be rebuilt from.
        let source = field(song, "source");
        if source != "none" {
            let src = dir.join(source);
            assert!(
                src.is_file(),
                "{}: source {} is missing",
                song.name,
                src.display()
            );
        }

        // 3. the player that embeds it (skipped for a detached songs/ copy or `player none`).
        let repo_root = dir.parent().map(Path::to_path_buf);
        let attached = repo_root
            .as_deref()
            .map(|root| root.join("main.asm").is_file())
            .unwrap_or(false);
        if let (true, Some(root)) = (attached, repo_root) {
            let player = field(song, "player");
            if player != "none" {
                let player_path = root.join(player);
                let text = std::fs::read_to_string(&player_path).unwrap_or_else(|e| {
                    panic!("{}: read {}: {e}", song.name, player_path.display())
                });
                let needle = format!("INCLUDEBIN \"songs/{}\"", song.name);
                assert!(
                    text.contains(&needle),
                    "{}: {player} does not contain `{needle}`",
                    song.name
                );
            }
        }

        // 4. the round trip, for the variants this crate can represent.
        match field(song, "round_trip") {
            "identical" => {}
            "unchecked" => {
                // Imported tables for this variant are verbatim, so they
                // cannot be re-exported. If the crate can at least import it,
                // prove the self-check reports that instead of pretending the
                // file is reproducible.
                if olitracker_core::variant::for_variant(variant).is_none() {
                    continue;
                }
                let imported = import_th3::import(&bin)
                    .unwrap_or_else(|e| panic!("{}: import failed: {e}", song.name));
                assert!(
                    matches!(imported.report.round_trip, RoundTrip::Unreproducible(_)),
                    "{}: expected Unreproducible, got {}",
                    song.name,
                    imported.report.round_trip.describe()
                );
                assert!(
                    th3::export(&imported.song).is_err(),
                    "{}: imported tables of an `unchecked` variant must not re-export",
                    song.name
                );
                continue;
            }
            other => panic!("{}: unknown `round_trip {other}`", song.name),
        }
        let imported = import_th3::import(&bin)
            .unwrap_or_else(|e| panic!("{}: import failed: {e}", song.name));
        assert_eq!(
            imported.report.round_trip,
            RoundTrip::Identical,
            "{}: {}",
            song.name,
            imported.report.round_trip.describe()
        );
        let reexport = th3::export(&imported.song)
            .unwrap_or_else(|e| panic!("{}: re-export failed: {e}", song.name));
        assert_eq!(reexport, bin, "{}: re-export differs from the file", song.name);

        // 5. warnings: only the ones the manifest allows.
        for warning in &imported.report.warnings {
            assert!(
                song.allow_warnings
                    .iter()
                    .any(|allow| warning.contains(allow.as_str())),
                "{}: unexpected importer warning: {warning}",
                song.name
            );
        }
    }
}
#[test]
fn one_round_tripped_song_per_supported_variant() {
    let Some(dir) = songs_dir() else {
        return;
    };
    let songs = manifest(&dir);
    for variant in [0x03u8, 0x04, 0x05] {
        let count = songs
            .iter()
            .filter(|song| variant_of(song) == variant && field(song, "round_trip") == "identical")
            .count();
        assert_eq!(
            count, 1,
            "expected exactly one round-tripped song for variant {variant:#04x}"
        );
    }
}

#[test]
fn manifest_lists_every_song_binary() {
    let Some(dir) = songs_dir() else {
        return;
    };
    let mut listed: Vec<String> = manifest(&dir)
        .into_iter()
        .map(|song| song.name)
        .filter(|name| name.ends_with(".bin"))
        .collect();
    listed.sort();
    let mut found: Vec<String> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".bin"))
        .collect();
    found.sort();
    assert_eq!(found, listed, "and the files in {} disagree", dir.display());
}
