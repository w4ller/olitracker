//! Render a TH3 0x06 song offline with the real 6809 player core.
//!
//! Usage:
//!
//! ```text
//! cargo run --release -p olitracker-core --example render_6809 -- \
//!   <image.bin> <out.wav> [seconds=5] [rate=48000]
//! ```
//!
//! `<image.bin>` is a full player image with the song embedded via
//! `INCLUDEBIN` (e.g. `main_pcm_loop_fx06.asm`): the first 4096 bytes are the
//! player code at `$2100..$30FF` and the raw TH3 0x06 payload starts at
//! `SONG_IMAGE_OFFSET` (`$3100`), extracted internally (no `dd` step needed).

use std::env;
use std::fs;
use std::process;

use olitracker_core::import_th3;
use olitracker_core::mc6809_player::{Player, SONG_IMAGE_OFFSET};
use olitracker_core::wav;

fn usage(program: &str) -> ! {
    eprintln!(
        "usage: {program} <image.bin> <out.wav> [seconds=5] [rate=48000]"
    );
    process::exit(2);
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let all: Vec<String> = env::args().collect();
    let program = all.first().map(String::as_str).unwrap_or("render_6809");
    let args = &all[1..];
    if args.len() < 2 || args.len() > 4 {
        usage(program);
    }

    let seconds: f64 = match args.get(2) {
        Some(s) => s.parse()?,
        None => 5.0,
    };
    if !seconds.is_finite() || seconds < 0.0 {
        return Err("seconds must be a finite non-negative number".into());
    }
    let rate: u32 = match args.get(3) {
        Some(s) => s.parse()?,
        None => 48_000,
    };
    let frames = (seconds * rate as f64).round() as usize;

    let image = fs::read(&args[0])?;
    let player = Player::from_image(&image)?;
    let song_bytes = image
        .get(SONG_IMAGE_OFFSET..)
        .filter(|bytes| !bytes.is_empty())
        .ok_or("player image has no embedded TH3 0x06 song payload at $3100")?;
    let imported = import_th3::import(song_bytes)?;
    let samples = player.render_song(&imported.song, rate, frames)?;
    let wav_bytes = wav::to_wav_mono16(&samples, rate);
    fs::write(&args[1], &wav_bytes)?;

    println!(
        "rendered {} frames at {} Hz ({:.3} s) from {} byte(s) of TH3 0x06 (sha256 {}) -> {} ({} bytes)",
        frames,
        rate,
        frames as f64 / rate as f64,
        song_bytes.len(),
        imported.report.file_sha256,
        args[1],
        wav_bytes.len()
    );
    Ok(())
}
