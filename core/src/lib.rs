//! olitracker-core: headless core for the olitracker music tracker.
//!
//! - [`song`]: data model (song, patterns, instruments, samples)
//! - [`freq`]: frequency tables and PCM increment math (mirrors the Furnace exporters)
//! - [`volume`]: 16x22 volume attenuation table (bit-identical to `thomsonCommon.cpp`)
//! - [`engine`]: 6-bit DAC synthesis engine (mirrors the 6809 players)
//! - [`mc6809_player`]: standalone offline renderer running the real 0x06 6809 player
//! - [`player_catalog`]: compile-time pinned 6809 player images and their memory layout
//! - [`fx`]: TH3 0x06 record decode and per-tick FX (experimental, imported or authored)
//! - [`metronome`]: ideal row clock (musical tempo) on the CPU-cycle timebase
//! - [`preview`]: polyphonic keyboard-audition voices on the same DAC budget
//! - [`sample_edit`]: source-resolution sample edits (trim/cut/reverse/fades…)
//! - [`th3`]: TH3 binary exporter (byte-compatible with the olitracker3v exporters)
//! - [`th3_v06`]: in-memory TH3 0x06 serializer for authored songs (Decision 21)
//! - [`import_th3`]: TH3 (`.bin`) importer with round-trip self-check
//! - [`save`]: `.olt` project save/load (versioned, std-only text format)
//! - [`sha256`]: std-only SHA-256, used to label an imported `.bin`
//! - [`wav`]: std-only WAV writer (tests/previews) and RIFF PCM reader (import)

pub mod engine;
pub mod freq;
pub mod fx;
pub mod import_th3;
pub mod mc6809;
pub mod mc6809_player;
pub mod metronome;
pub mod player_catalog;
pub mod preview;
pub mod sample_edit;
pub mod save;
pub mod sha256;
pub mod song;
pub mod th3;
pub mod th3_v06;
pub mod variant;
pub mod volume;
pub mod wav;
