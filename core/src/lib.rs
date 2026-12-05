//! thomtracker-core: headless core for the thomtracker music tracker.
//!
//! - [`song`]: data model (song, patterns, instruments, samples)
//! - [`freq`]: frequency tables and PCM increment math (mirrors the Furnace exporters)
//! - [`volume`]: 16x22 volume attenuation table (bit-identical to `thomsonCommon.cpp`)
//! - [`engine`]: 6-bit DAC synthesis engine (mirrors the 6809 players)
//! - [`th3`]: TH3 binary exporter (byte-compatible with the olitracker3v exporters)
//! - [`wav`]: minimal WAV writer used by headless tests

pub mod engine;
pub mod freq;
pub mod song;
pub mod th3;
pub mod volume;
pub mod wav;
