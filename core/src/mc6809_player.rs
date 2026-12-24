//! Standalone offline renderer for the pinned TH3 6809 players.
//!
//! [`Player`] runs a real 6809 player binary from [`crate::player_catalog`] on
//! the std-only [`crate::mc6809`] core. [`Player::from_spec`] selects any
//! catalog spec (v03, v04, or fx06); its code is copied from
//! `image[..spec.song_image_offset]` to `spec.image_base`, and the raw payload
//! is placed at `image_base + song_image_offset` (up to `spec.song_limit`).
//! [`Player::render_song`] takes raw payload bytes retained for the matching
//! variant (currently [`Song::v06_raw`], populated by the importer for variant
//! 0x06); [`Player::render_authored`] accepts any song whose
//! `target.variant_id()` matches the spec's `variant`, serializing it in memory
//! when no retained payload applies.
//!
//! The renderer is deliberately **offline and standalone**: it does not touch
//! [`crate::engine`] playback, preview, or export paths, and every call boots a
//! fresh CPU from the player's documented reset entry, so output is
//! deterministic. Boot runs the reset path only until the player's first write
//! to `spec.dac_addr` (the `oliv3_InitDAC` `$3F` initialisation); no PC
//! breakpoint or state poke is used. Cycle timestamps in [`DacWrite`] are
//! relative to the first playback DAC write after that boot write (which is
//! cycle `0`), so boot time cannot shift them. [`Player::render_raw`] resamples
//! the captured writes onto the requested host rate with
//! [`crate::engine::dac_to_sample`].
//!
//! The captured values are the real player's output and therefore authoritative:
//! where they disagree with [`crate::engine`] (currently a constant `+11` on the
//! fx fixture's first rows, because the Engine starts channel 2 as a live PCM
//! channel while the player outputs silence), the emulator result is the one
//! tests assert and callers should preserve.
//!
//! The canonical players come from [`crate::player_catalog`], whose images are
//! pinned at compile time from the committed fixture files.
//!
//! ```no_run
//! use olitracker_core::mc6809_player::Player;
//! use olitracker_core::player_catalog::PLAYER_FX06;
//! # fn demo(song: &olitracker_core::song::Song) -> Result<(), Box<dyn std::error::Error>> {
//! let player = Player::from_spec(&PLAYER_FX06)?;
//! let samples = player.render_song(song, 44_100, 44_100)?;
//! # let _ = samples;
//! # Ok(())
//! # }
//! ```

use std::fmt;

use crate::engine::dac_to_sample;
use crate::fx;
use crate::mc6809::{Cpu, BANK_READ_FAKE, BANK_WINDOW_LO, CC_F, CC_I};
use crate::player_catalog::{Mc6809PlayerSpec, PLAYER_FX06, PLAYER_SPECS};
use crate::song::{Song, Target};

/// Find the catalog player spec whose manifest `variant` matches `variant`.
///
/// This is the single song-to-player mapping: callers derive it from
/// [`PLAYER_SPECS`] instead of listing variants themselves, so adding a ready
/// manifest makes that variant available without a caller change.
pub fn spec_for_variant(variant: u8) -> Option<&'static Mc6809PlayerSpec> {
    PLAYER_SPECS
        .iter()
        .copied()
        .find(|spec| spec.variant == variant)
}

/// Where the fx06 player image's first code byte is loaded.
///
/// Kept as a compatibility alias for the fx06 catalog spec; new code should
/// read [`Mc6809PlayerSpec::image_base`].
pub const IMAGE_BASE: u16 = PLAYER_FX06.image_base;
/// Offset of the embedded/song payload in the fx06 player image.
///
/// Kept as a compatibility alias; new code should read
/// [`Mc6809PlayerSpec::song_image_offset`].
pub const SONG_IMAGE_OFFSET: usize = PLAYER_FX06.song_image_offset;
/// Where the raw fx06 song bytes are copied for playback.
///
/// Kept as a compatibility alias; new code should derive
/// `spec.image_base + spec.song_image_offset as u16`.
pub const SONG_BASE: u16 = IMAGE_BASE + SONG_IMAGE_OFFSET as u16;
/// Maximum raw fx06 payload that fits between `$3100` and `$7FFF`.
///
/// Kept as a compatibility alias; new code should read
/// [`Mc6809PlayerSpec::song_max`].
pub const MAX_SONG_BYTES: usize = PLAYER_FX06.song_max;
/// CPU clock: one 6809 cycle is one microsecond.
pub const CPU_HZ: u64 = 1_000_000;
/// Banked-RAM page where the fx06 `BuildFineTable` writes `$8000..$97FF`.
///
/// Kept as a compatibility alias; new code should read the player-specific
/// `PLAYER_*_FINE_TABLE_PAGE` catalog constant.
pub const FINE_PAGE: u8 = 6;
/// Fine table bytes: 96 notes * 32 steps * 2 bytes.
pub const FINE_TABLE_BYTES: usize = fx::FINE_ENTRIES * 2;

/// Why the standalone player refused to render or failed during emulation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlayerError {
    /// The player image is shorter than the player's code region.
    ImageTooShort { got: usize },
    /// A raw payload is required but empty.
    SongEmpty,
    /// The payload does not fit in the player's payload window.
    SongTooLarge { got: usize, max: usize },
    /// The payload does not start with the `TH3` signature.
    NotTh3,
    /// The payload is a TH3 variant other than the player's variant.
    UnsupportedVariant(u8),
    /// The song target does not match this catalog player's variant.
    UnsupportedTarget(Target),
    /// The song targets 0x06 but has no imported raw payload.
    MissingRawSong,
    /// Authored 0x06 serialization failed before playback.
    Serialize(String),
    /// Sample rate must be non-zero.
    InvalidSampleRate(u32),
    /// Render duration must be finite, non-negative and fit in memory.
    InvalidDuration,
    /// The reset path never performed its first write to the DAC port.
    BootTimeout { cycles: u64 },
    /// The player never wrote its DAC port after the reset-path boot write.
    FirstWriteTimeout { cycles: u64 },
    /// The 6809 core trapped.
    Trap { pc: u16, message: String },
    /// No DAC write was captured (defensive; normally a timeout fires first).
    NoDacWrites,
}

impl fmt::Display for PlayerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlayerError::ImageTooShort { got } => write!(
                f,
                "player image is {got} bytes; shorter than the player code region"
            ),
            PlayerError::SongEmpty => write!(f, "song payload is empty"),
            PlayerError::SongTooLarge { got, max } => {
                if let Some(spec) = PLAYER_SPECS.iter().copied().find(|s| s.song_max == *max) {
                    let base = spec.image_base + spec.song_image_offset as u16;
                    let end = spec.song_limit - 1;
                    let limit = spec.song_limit;
                    write!(
                        f,
                        "TH3 0x{:02X} song payload is {got} bytes; maximum is {max} (${base:04X}..${end:04X}, limit ${limit:04X})",
                        spec.variant
                    )
                } else {
                    write!(f, "song payload is {got} bytes; maximum is {max} bytes")
                }
            }
            PlayerError::NotTh3 => write!(f, "song does not start with the TH3 signature"),
            PlayerError::UnsupportedVariant(v) => {
                write!(f, "TH3 variant 0x{v:02X} does not match this player")
            }
            PlayerError::UnsupportedTarget(t) => {
                write!(f, "song target is {t:?}, not supported by this player")
            }
            PlayerError::MissingRawSong => write!(
                f,
                "song has no retained raw payload (import the player's .bin in memory first)"
            ),
            PlayerError::Serialize(message) => {
                write!(f, "cannot serialize authored song: {message}")
            }
            PlayerError::InvalidSampleRate(rate) => {
                write!(f, "sample rate must be non-zero (got {rate})")
            }
            PlayerError::InvalidDuration => {
                write!(f, "render duration must be finite and non-negative")
            }
            PlayerError::BootTimeout { cycles } => write!(
                f,
                "6809 player's reset path did not write its DAC port within {cycles} cycles"
            ),
            PlayerError::FirstWriteTimeout { cycles } => write!(
                f,
                "6809 player did not write its DAC port within {cycles} cycles after its boot write"
            ),
            PlayerError::Trap { pc, message } => {
                write!(f, "6809 trap at ${pc:04X}: {message}")
            }
            PlayerError::NoDacWrites => write!(f, "no DAC write was captured"),
        }
    }
}

impl std::error::Error for PlayerError {}

/// One captured write to the player's DAC data port (`spec.dac_addr`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DacWrite {
    /// CPU cycles relative to the first playback DAC write (after boot).
    pub cycle: u64,
    /// Raw DAC byte as written by the player (6-bit value `0..=63`).
    pub value: u8,
    /// Program counter of the instruction that performed the write.
    pub pc: u16,
}

/// Result of booting the player and running it for a number of cycles.
#[derive(Clone)]
pub struct Capture {
    /// CPU state at the end of the capture.
    pub cpu: Cpu,
    /// Playback DAC writes, timestamped relative to the first one.
    pub dac: Vec<DacWrite>,
    /// CPU cycles spent in the reset/boot path up to the consumed boot write.
    pub boot_cycles: u64,
    /// CPU cycles from the end of boot to the first playback DAC write.
    pub first_write_cycles: u64,
    /// CPU cycles executed from the first playback DAC write to the end.
    pub cycles: u64,
    /// 6809 instructions executed by the capture loop after boot.
    pub steps: u64,
}

impl fmt::Debug for Capture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Capture")
            .field("dac", &self.dac)
            .field("boot_cycles", &self.boot_cycles)
            .field("first_write_cycles", &self.first_write_cycles)
            .field("cycles", &self.cycles)
            .field("steps", &self.steps)
            .finish_non_exhaustive()
    }
}

/// A pinned 6809 player binary, ready to boot for offline rendering.
#[derive(Clone, Debug)]
pub struct Player {
    spec: &'static Mc6809PlayerSpec,
    code: Vec<u8>,
}

impl Player {
    /// Load the canonical player from a pinned [`Mc6809PlayerSpec`].
    ///
    /// The spec's image is embedded in the catalog; its first
    /// `spec.song_image_offset` bytes are copied as the player code.
    pub fn from_spec(spec: &'static Mc6809PlayerSpec) -> Result<Self, PlayerError> {
        Self::with_code(spec, spec.image)
    }

    /// Extract a player code template from an arbitrary image.
    ///
    /// The image is matched against the code templates of [`PLAYER_SPECS`] so
    /// v03/v04/fx06 fixtures keep their own payload ceiling and variant checks.
    /// Unrecognised images fall back to the fx06 spec for backwards
    /// compatibility. Anything after the spec's code region is ignored.
    pub fn from_image(image: &[u8]) -> Result<Self, PlayerError> {
        let spec = PLAYER_SPECS
            .iter()
            .copied()
            .find(|spec| {
                image.len() >= spec.song_image_offset
                    && image[..spec.song_image_offset]
                        == spec.image[..spec.song_image_offset]
            })
            .unwrap_or(&PLAYER_FX06);
        Self::with_code(spec, image)
    }

    /// Extract a player code template from an image using an explicit spec.
    ///
    /// This is the unambiguous form of [`Player::from_image`] for arbitrary
    /// code images that are not byte-identical to a catalog template.
    pub fn from_image_with_spec(
        spec: &'static Mc6809PlayerSpec,
        image: &[u8],
    ) -> Result<Self, PlayerError> {
        Self::with_code(spec, image)
    }

    fn with_code(spec: &'static Mc6809PlayerSpec, image: &[u8]) -> Result<Self, PlayerError> {
        if image.len() < spec.song_image_offset {
            return Err(PlayerError::ImageTooShort { got: image.len() });
        }
        Ok(Player {
            spec,
            code: image[..spec.song_image_offset].to_vec(),
        })
    }

    /// Validate raw 0x06 song bytes against the fx06 catalog spec.
    ///
    /// Kept as the fx06 compatibility helper; catalog-driven callers validate
    /// automatically against the selected spec in [`Player::capture`] and
    /// [`Player::render_raw`].
    pub fn validate_song(raw: &[u8]) -> Result<(), PlayerError> {
        validate_song_bytes(raw, &PLAYER_FX06)
    }

    fn validate_song_for(&self, raw: &[u8]) -> Result<(), PlayerError> {
        validate_song_bytes(raw, self.spec)
    }

    /// Boot a fresh CPU and run the documented reset path until its first
    /// write to `spec.dac_addr`.
    ///
    /// Each player's reset routine `oliv3_InitDAC` performs exactly one DAC
    /// write (`$3F`) before parsing the song and building its tables. That
    /// write is consumed as part of boot; [`Player::capture`] starts after it,
    /// so the next DAC write is row 0. This uses only the player's natural
    /// reset flow (no PC/symbol breakpoint and no state poke).
    fn boot(&self, raw: &[u8]) -> Result<Cpu, PlayerError> {
        let mut cpu = Cpu::new();
        let banked = self.spec.banking_mode == "banked";
        if banked {
            // Cold-boot hardware state: page 0 mapped in the $6000-$9FFF window
            // and the $A7E7 write gate open. The player's BankSetup reads the
            // live page and restores it; no player variable is pre-seeded.
            cpu.enable_banked_ram(0, true, BANK_READ_FAKE);
        }
        let song_base = self.spec.image_base + self.spec.song_image_offset as u16;
        debug_assert_eq!(
            song_base as usize + self.spec.song_max,
            self.spec.song_limit as usize
        );
        cpu.load(self.spec.image_base, &self.code);
        load_payload(
            &mut cpu,
            song_base,
            raw,
            self.spec.song_limit,
            banked,
        );
        cpu.pc = self.spec.entry;
        cpu.s = self.spec.stack_init;
        cpu.cc = CC_I | CC_F;
        let boot_start = cpu.cycles;
        loop {
            if cpu.cycles.saturating_sub(boot_start) > self.spec.boot_cycle_limit {
                return Err(PlayerError::BootTimeout {
                    cycles: self.spec.boot_cycle_limit,
                });
            }
            let pc = cpu.pc;
            cpu.try_step().map_err(|e| PlayerError::Trap {
                pc,
                message: e.to_string(),
            })?;
            if cpu.writes().iter().any(|w| w.addr == self.spec.dac_addr) {
                return Ok(cpu);
            }
        }
    }

    /// Emulate the player for `cycles` after the first playback DAC write.
    ///
    /// Boot consumes the reset path up to and including `oliv3_InitDAC`'s `$3F`
    /// write; that write is ignored. The returned [`Capture::dac`] starts at
    /// cycle `0` (the first playback write, row 0) and contains every later
    /// write to `spec.dac_addr` up to roughly `cycles` later.
    pub fn capture(&self, raw: &[u8], cycles: u64) -> Result<Capture, PlayerError> {
        self.validate_song_for(raw)?;
        let mut cpu = self.boot(raw)?;
        let start_cycles = cpu.cycles;
        let mut origin: Option<u64> = None;
        let mut dac: Vec<DacWrite> = Vec::new();
        let mut steps = 0u64;

        loop {
            if let Some(origin) = origin {
                if cpu.cycles >= origin.saturating_add(cycles) {
                    break;
                }
            } else if cpu.cycles.saturating_sub(start_cycles) > self.spec.first_write_cycle_limit
            {
                return Err(PlayerError::FirstWriteTimeout {
                    cycles: self.spec.first_write_cycle_limit,
                });
            }

            let pc = cpu.pc;
            cpu.try_step().map_err(|e| PlayerError::Trap {
                pc,
                message: e.to_string(),
            })?;
            steps += 1;

            for w in cpu.writes() {
                if w.addr == self.spec.dac_addr {
                    let origin_cycle = *origin.get_or_insert(w.cycle);
                    dac.push(DacWrite {
                        cycle: w.cycle - origin_cycle,
                        value: w.value,
                        pc: w.pc,
                    });
                }
            }
        }

        let origin = origin.ok_or(PlayerError::NoDacWrites)?;
        Ok(Capture {
            boot_cycles: start_cycles,
            first_write_cycles: origin.saturating_sub(start_cycles),
            cycles: cpu.cycles.saturating_sub(origin),
            steps,
            cpu,
            dac,
        })
    }

    /// Render raw payload bytes to `frames` mono samples at `out_rate`.
    ///
    /// Each output frame time is `floor(frame * 1_000_000 / out_rate)` CPU
    /// cycles after the first captured write; the most recent DAC write is
    /// held and mapped with [`crate::engine::dac_to_sample`]. Output is
    /// deterministic: every call boots a fresh CPU from the same immutable
    /// player code.
    pub fn render_raw(
        &self,
        raw: &[u8],
        out_rate: u32,
        frames: usize,
    ) -> Result<Vec<f32>, PlayerError> {
        self.validate_song_for(raw)?;
        if out_rate == 0 {
            return Err(PlayerError::InvalidSampleRate(out_rate));
        }
        if frames == 0 {
            return Ok(Vec::new());
        }
        let cycles = cycles_for_frames(out_rate, frames)?;
        let capture = self.capture(raw, cycles)?;
        let held = resample_dac(&capture.dac, out_rate, frames)?;
        Ok(held.into_iter().map(dac_to_sample).collect())
    }

    /// Render a [`Song`] that carries an imported raw payload for this player.
    ///
    /// Returns [`PlayerError::MissingRawSong`] when [`Song::v06_raw`] is absent
    /// or does not carry this spec's variant (hand-authored songs, other
    /// targets, or a song reloaded from `.olt`, which does not persist the raw
    /// bytes).
    pub fn render_song(
        &self,
        song: &Song,
        out_rate: u32,
        frames: usize,
    ) -> Result<Vec<f32>, PlayerError> {
        if song.target.variant_id() != self.spec.variant {
            return Err(PlayerError::UnsupportedTarget(song.target));
        }
        let raw = song
            .v06_raw
            .as_deref()
            .filter(|raw| raw.get(3) == Some(&self.spec.variant))
            .ok_or(PlayerError::MissingRawSong)?;
        self.render_raw(raw, out_rate, frames)
    }

    /// Render an authored or imported [`Song`] for `seconds` at `out_rate`.
    ///
    /// The song target must match this spec's `variant` metadata
    /// (`song.target.variant_id() == spec.variant`). Retained raw bytes are
    /// used when they carry this player's variant (imported files); otherwise
    /// the song is serialized in memory through the TH3 exporter (the 0x06
    /// serializer included). The player template code and payload
    /// are spliced into one image at [`Mc6809PlayerSpec::song_image_offset`],
    /// then the shared capture/resample pipeline renders and validates it
    /// against this spec's payload limit.
    ///
    /// The output length is `round(seconds * out_rate)` frames; zero seconds
    /// returns an empty buffer. Non-finite/negative durations and zero rates
    /// are rejected instead of producing a truncated or malformed render.
    pub fn render_authored(
        &self,
        song: &Song,
        seconds: f64,
        out_rate: u32,
    ) -> Result<Vec<f32>, PlayerError> {
        if song.target.variant_id() != self.spec.variant {
            return Err(PlayerError::UnsupportedTarget(song.target));
        }
        if out_rate == 0 {
            return Err(PlayerError::InvalidSampleRate(out_rate));
        }
        if !seconds.is_finite() || seconds < 0.0 {
            return Err(PlayerError::InvalidDuration);
        }
        let frames_f = seconds * out_rate as f64;
        if !frames_f.is_finite() || frames_f < 0.0 || frames_f > usize::MAX as f64 {
            return Err(PlayerError::InvalidDuration);
        }
        let frames = frames_f.round() as usize;
        if frames == 0 {
            return Ok(Vec::new());
        }

        let serialized;
        let raw: &[u8] = match song
            .v06_raw
            .as_deref()
            .filter(|raw| raw.get(3) == Some(&self.spec.variant))
        {
            Some(raw) => raw,
            None => {
                serialized = serialize_song_payload(song)?;
                &serialized
            }
        };

        // Splice the template code and the payload at the song offset, the
        // same image shape `Player::from_image` consumes. The rehydrated player
        // runs the shared capture/resample pipeline on the validated payload.
        let mut image = Vec::with_capacity(self.spec.song_image_offset + raw.len());
        image.extend_from_slice(&self.code);
        debug_assert_eq!(image.len(), self.spec.song_image_offset);
        image.extend_from_slice(raw);
        let player = Self::with_code(self.spec, &image)?;
        player.render_raw(raw, out_rate, frames)
    }
}

/// Serialize an authored song with the existing in-memory paths.
///
/// The TH3 exporter handles the frozen variants and the experimental 0x06
/// serializer; the fallback keeps the 0x06 error reachable for any target whose
/// exporter refused. Keeping the selection here lets the UI render every catalog
/// spec uniformly.
fn serialize_song_payload(song: &Song) -> Result<Vec<u8>, PlayerError> {
    match crate::th3::export(song) {
        Ok(raw) => Ok(raw),
        Err(export_err) => match crate::th3_v06::serialize_v06(song) {
            Ok(raw) => Ok(raw),
            Err(v06_err) => {
                if song.target == Target::Th3V06 {
                    Err(PlayerError::Serialize(v06_err))
                } else {
                    Err(PlayerError::Serialize(export_err))
                }
            }
        },
    }
}

/// Copy a song payload at `base`.
///
/// Unbanked players address flat RAM directly. For banked players,
/// [`Cpu::load`] writes flat RAM only while reads in `$6000..$9FFF` resolve
/// through [`crate::mc6809::BankedRam`], so bytes past `$5FFF` must land in
/// page 0's physical window (`$6000..$7FFF` is the second half, `$8000..$9FFF`
/// the first half). [`Player::boot`] pins the entry page to 0. `limit` is the
/// spec's exclusive payload ceiling and may be `$A000`, placing the last byte
/// at `$9FFF`.
fn load_payload(cpu: &mut Cpu, base: u16, raw: &[u8], limit: u16, banked: bool) {
    let end = base as usize + raw.len();
    debug_assert!(end <= limit as usize);
    if !banked {
        cpu.load(base, raw);
        return;
    }
    let flat_len = (BANK_WINDOW_LO.saturating_sub(base) as usize).min(raw.len());
    cpu.load(base, &raw[..flat_len]);
    let tail = &raw[flat_len..];
    if tail.is_empty() {
        return;
    }
    let start = base as usize + flat_len;
    debug_assert!(start >= BANK_WINDOW_LO as usize);
    debug_assert!(limit as usize <= crate::mc6809::BANK_WINDOW_HI as usize + 1);
    let bank = cpu.bank.as_mut().expect("boot enables banked RAM");
    for (i, &byte) in tail.iter().enumerate() {
        let phys = bank.window_phys((start + i) as u16);
        bank.pages[phys] = byte;
    }
}

fn validate_song_bytes(raw: &[u8], spec: &Mc6809PlayerSpec) -> Result<(), PlayerError> {
    if raw.is_empty() {
        return Err(PlayerError::SongEmpty);
    }
    if raw.len() > spec.song_max {
        return Err(PlayerError::SongTooLarge {
            got: raw.len(),
            max: spec.song_max,
        });
    }
    if raw.len() < 4 || &raw[..3] != b"TH3" {
        return Err(PlayerError::NotTh3);
    }
    if raw[3] != spec.variant {
        return Err(PlayerError::UnsupportedVariant(raw[3]));
    }
    Ok(())
}

/// CPU cycles needed to cover all `frames` output frame times at `out_rate`.
pub fn cycles_for_frames(out_rate: u32, frames: usize) -> Result<u64, PlayerError> {
    if out_rate == 0 {
        return Err(PlayerError::InvalidSampleRate(out_rate));
    }
    if frames == 0 {
        return Ok(0);
    }
    Ok(frame_cycle(frames - 1, out_rate))
}

/// Zero-order hold `events` onto `frames` output frames at `out_rate`.
///
/// Returns the raw held DAC values; callers map them with
/// [`crate::engine::dac_to_sample`]. An empty event list holds DAC `0`.
pub fn resample_dac(
    events: &[DacWrite],
    out_rate: u32,
    frames: usize,
) -> Result<Vec<u8>, PlayerError> {
    if out_rate == 0 {
        return Err(PlayerError::InvalidSampleRate(out_rate));
    }
    let mut out = Vec::with_capacity(frames);
    let mut held: u8 = 0;
    let mut next = 0usize;
    for frame in 0..frames {
        let t = frame_cycle(frame, out_rate);
        while next < events.len() && events[next].cycle <= t {
            held = events[next].value & 0x3F;
            next += 1;
        }
        out.push(held);
    }
    Ok(out)
}

/// CPU cycle time of output frame `frame`, rounded down.
fn frame_cycle(frame: usize, out_rate: u32) -> u64 {
    ((frame as u128) * CPU_HZ as u128 / out_rate as u128) as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import_th3;
    use crate::song::Pattern;
    use crate::th3_v06::serialize_v06;

    /// Minimal authored 0x06 song matching `tests/th3_v06_serialize.rs`.
    fn authored_v06_song() -> Song {
        let mut song = Song::new(Target::Th3V06);
        song.bpm = 120;
        song.pattern_length = 4;
        song.patterns = vec![
            vec![Pattern::new(4)],
            vec![Pattern::new(4)],
            vec![Pattern::new(4)],
        ];
        song.orders = vec![[0, 0, 0]];
        let row = &mut song.patterns[0][0].rows[0];
        row.note = Some(36);
        row.instrument = Some(0);
        row.volume = Some(15);
        song
    }

    #[test]
    fn frame_cycle_matches_floor_timebase() {
        assert_eq!(frame_cycle(0, 44_100), 0);
        assert_eq!(frame_cycle(1, 44_100), 22);
        assert_eq!(frame_cycle(44_100, 44_100), 1_000_000);
        assert_eq!(frame_cycle(5_000, 5_000), 1_000_000);
    }

    #[test]
    fn resample_holds_events_until_the_next_write() {
        let events = [
            DacWrite {
                cycle: 0,
                value: 10,
                pc: 0,
            },
            DacWrite {
                cycle: 100,
                value: 20,
                pc: 0,
            },
        ];
        // 1000 Hz => one frame every 1000 cycles, so the write at 100 is
        // already held at frame 1.
        let held = resample_dac(&events, 1_000, 4).unwrap();
        assert_eq!(held, vec![10, 20, 20, 20]);
        assert_eq!(
            resample_dac(&events, 0, 4),
            Err(PlayerError::InvalidSampleRate(0))
        );
        assert_eq!(resample_dac(&events, 1_000, 0).unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn render_authored_matches_the_serializer_golden_capture() {
        const RATE: u32 = 48_000;
        const SECONDS: f64 = 0.5;
        const FRAMES: usize = (RATE as usize) / 2;
        const CAPTURE_CYCLES: u64 = 500_000;

        let song = authored_v06_song();
        let player = Player::from_spec(&PLAYER_FX06).expect("load catalog player");
        let rendered = player
            .render_authored(&song, SECONDS, RATE)
            .expect("render authored 0x06");

        let bin = serialize_v06(&song).expect("serialize authored 0x06");
        let mut image = PLAYER_FX06.image[..PLAYER_FX06.song_image_offset].to_vec();
        image.extend_from_slice(&bin);
        assert_eq!(&image[PLAYER_FX06.song_image_offset..], bin.as_slice());

        let from_image = Player::from_image(&image).expect("load template + payload image");
        let golden = from_image
            .capture(&bin, CAPTURE_CYCLES)
            .expect("golden serializer capture");
        let catalog = player
            .capture(&bin, CAPTURE_CYCLES)
            .expect("catalog capture");
        assert_eq!(
            golden.dac, catalog.dac,
            "serializer golden capture must match the catalog player"
        );

        let expected_dac = resample_dac(&golden.dac, RATE, FRAMES).expect("resample golden");
        let expected: Vec<f32> = expected_dac
            .into_iter()
            .map(crate::engine::dac_to_sample)
            .collect();
        assert_eq!(
            rendered, expected,
            "render_authored must equal the serializer golden capture pipeline"
        );
    }

    #[test]
    fn render_authored_imported_song_matches_render_song() {
        const RATE: u32 = 48_000;
        const SECONDS: f64 = 0.25;
        const FRAMES: usize = (RATE as usize) / 4;

        let raw = &PLAYER_FX06.image[PLAYER_FX06.song_image_offset..];
        let imported = import_th3::import(raw).expect("import fx fixture");
        assert!(imported.song.v06_raw.is_some(), "raw payload retained");

        let player = Player::from_spec(&PLAYER_FX06).expect("load catalog player");
        let via_authored = player
            .render_authored(&imported.song, SECONDS, RATE)
            .expect("render imported through render_authored");
        let via_song = player
            .render_song(&imported.song, RATE, FRAMES)
            .expect("render imported through render_song");
        assert_eq!(
            via_authored, via_song,
            "imported songs must use their retained raw bytes"
        );

        assert_eq!(
            player.render_authored(&Song::new(Target::Th3V03), SECONDS, RATE),
            Err(PlayerError::UnsupportedTarget(Target::Th3V03))
        );
    }
}