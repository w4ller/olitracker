//! Export `.olt` project files to TH3 binaries, then prove the round trip.
//!
//! This is the authoring half of the cross-repo song suite: the committed
//! `songs/src/*.olt` files in `olitracker3v_asm` are the readable sources, and
//! this example turns each one into the `.bin` its player embeds with
//! `INCLUDEBIN`. For every song it also imports the bytes it just wrote and
//! reports [`import_th3::RoundTrip`], failing (exit code 1) unless the imported
//! song re-exports to the very same bytes - the property `songs/manifest.txt`
//! promises to the Rust conformance test.
//!
//! Run with:
//! ```text
//! cargo run -p olitracker-core --example export_olt -- \
//!     ../olitracker3v_asm/songs/src/test_v03.olt --out ../olitracker3v_asm/songs
//! ```
//!
//! Without `--out`, each `.bin` is written next to its `.olt`.

use std::path::{Path, PathBuf};

use olitracker_core::import_th3;
use olitracker_core::save;
use olitracker_core::th3;

fn print_usage() {
    println!(
        "usage: export_olt [--out DIR] <song.olt>...\n\
         \n\
         Exports every .olt project to <stem>.bin (next to the source, or in DIR)\n\
         and checks that importing the result re-exports byte-identically."
    );
}

fn main() {
    let mut out_dir: Option<PathBuf> = None;
    let mut inputs: Vec<PathBuf> = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out" | "-o" => match args.next() {
                Some(dir) => out_dir = Some(PathBuf::from(dir)),
                None => {
                    eprintln!("--out needs a directory");
                    print_usage();
                    std::process::exit(2);
                }
            },
            "--help" | "-h" => {
                print_usage();
                return;
            }
            other if other.starts_with('-') => {
                eprintln!("unknown option `{other}`");
                print_usage();
                std::process::exit(2);
            }
            other => inputs.push(PathBuf::from(other)),
        }
    }
    if inputs.is_empty() {
        eprintln!("no .olt file given");
        print_usage();
        std::process::exit(2);
    }

    let mut failures = 0usize;
    for input in &inputs {
        if let Err(err) = export_one(input, out_dir.as_deref()) {
            eprintln!("{err}");
            failures += 1;
        }
    }
    if failures > 0 {
        eprintln!("{failures} song(s) failed");
        std::process::exit(1);
    }
}

/// Load one `.olt`, export it, write the `.bin`, then import those bytes back
/// and require a byte-identical re-export.
fn export_one(input: &Path, out_dir: Option<&Path>) -> Result<(), String> {
    let song =
        save::load_from_file(input).map_err(|e| format!("{}: {e}", input.display()))?;
    let bin = th3::export(&song)
        .map_err(|e| format!("{}: export failed: {e}", input.display()))?;

    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("{}: no file name to build the .bin from", input.display()))?;
    let dir = match out_dir {
        Some(dir) => dir.to_path_buf(),
        None => input
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(".")),
    };
    let out_path = dir.join(format!("{stem}.bin"));
    std::fs::write(&out_path, &bin)
        .map_err(|e| format!("cannot write {}: {e}", out_path.display()))?;
    println!(
        "wrote {} ({} bytes) from {}",
        out_path.display(),
        bin.len(),
        input.display()
    );

    let imported = import_th3::import(&bin)
        .map_err(|e| format!("{}: import failed: {e}", out_path.display()))?;
    let summary = &imported.report.summary;
    println!(
        "  variant 0x{:02X}: {} order(s), {} pattern(s) ({}/{}/{}), {} note(s), {} volume(s), {} wavetable(s), {} sample(s), {} row(s)",
        summary.variant,
        summary.order_count,
        summary.pattern_count.iter().sum::<usize>(),
        summary.pattern_count[0],
        summary.pattern_count[1],
        summary.pattern_count[2],
        summary.used_notes,
        summary.used_volumes,
        summary.wavetable_blocks,
        summary.used_samples,
        summary.pattern_length,
    );
    println!("  round trip: {}", imported.report.round_trip.describe());
    for info in &imported.report.infos {
        println!("  info: {info}");
    }
    for warning in &imported.report.warnings {
        println!("  warn: {warning}");
    }
    if !imported.report.round_trip.is_identical() {
        return Err(format!(
            "{}: the imported song does not re-export to the same bytes; a committed song must round-trip exactly",
            out_path.display()
        ));
    }
    Ok(())
}
