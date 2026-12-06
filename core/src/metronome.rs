//! Ideal row clock ("metronome") on the 6809 CPU-cycle timebase.
//!
//! The DAC engine ([`crate::engine`]) advances pattern rows from the FROZEN
//! `samples_per_row` value, exactly like the hardware player does. That is the
//! right clock to make the *preview sound* like the machine, but it is not the
//! musically-ideal tempo: the frozen formula is empirically tuned and each row is
//! a fraction of a percent off (see `docs/PLAYER_TIMING.md`).
//!
//! This module provides the complementary *ideal* clock. At BPM `b` one pattern
//! row (a quarter of a beat) lasts exactly
//!
//! ```text
//! ideal_row_cycles = 60_000_000 / (4 * b)        CPU cycles (6809E @ 1 MHz)
//! ```
//!
//! so the `k`-th row boundary sits at the exact cycle position
//! `k * ideal_row_cycles`. The clock is deliberately independent of the frozen
//! `samples_per_row` and of the host sample rate: each host sample advances the
//! clock by exactly `1_000_000 / host_rate` cycles and the fractional remainder
//! is carried, so no drift accumulates at any host rate.
//!
//! It is the scheduling clock for tempo diagnostics/calibration and for a
//! metronome/click that must line up with the musical grid.

/// CPU clock of the Thomson machines' 6809E, in Hz (see `docs/THOMSON_DAC.md`).
pub const CPU_HZ: f64 = 1_000_000.0;

/// Exact ideal row length in CPU cycles: `60e6 / (bpm * 4)`.
#[inline]
pub fn ideal_row_cycles(bpm: f64) -> f64 {
    60.0 * CPU_HZ / (bpm * 4.0)
}

/// Exact ideal row length in seconds.
#[inline]
pub fn ideal_row_seconds(bpm: f64) -> f64 {
    ideal_row_cycles(bpm) / CPU_HZ
}

/// A detected row boundary.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowBoundary {
    /// Row index since the start (0 = the boundary at t = 0).
    pub row: u64,
    /// Exact ideal CPU-cycle position of this boundary (`row * ideal_row_cycles`).
    pub cycle: f64,
    /// Exact ideal time in seconds (`cycle / 1_000_000`).
    pub seconds: f64,
    /// Host-sample index at which the boundary was observed (the first sample at
    /// or after the exact ideal time).
    pub sample_index: u64,
}

/// Host-rate-independent row clock. Call [`Metronome::step`] once per output
/// frame; it returns a [`RowBoundary`] on the frames where a row starts.
pub struct Metronome {
    host_rate: u32,
    cycles_per_sample: f64,
    ideal_row_cycles: f64,
    /// Fractional CPU cycles accumulated into the current row (carried residual).
    phase_cycles: f64,
    /// Index of the next row boundary to emit (0 = the t = 0 boundary).
    next_row: u64,
    /// Number of host samples fed so far.
    samples: u64,
    started: bool,
}

impl Metronome {
    /// `bpm` is a float so fractional tempos are supported; `host_rate` is the
    /// output sample rate in Hz.
    pub fn new(bpm: f64, host_rate: u32) -> Self {
        assert!(bpm > 0.0, "bpm must be positive");
        assert!(host_rate > 0, "host_rate must be positive");
        Metronome {
            host_rate,
            cycles_per_sample: CPU_HZ / host_rate as f64,
            ideal_row_cycles: ideal_row_cycles(bpm),
            phase_cycles: 0.0,
            next_row: 0,
            samples: 0,
            started: false,
        }
    }

    pub fn host_rate(&self) -> u32 {
        self.host_rate
    }

    /// Exact ideal row length this clock schedules, in CPU cycles.
    pub fn ideal_row_cycles(&self) -> f64 {
        self.ideal_row_cycles
    }

    /// Exact ideal row length in seconds.
    pub fn ideal_row_seconds(&self) -> f64 {
        self.ideal_row_cycles / CPU_HZ
    }

    /// Advance one host sample and return the row boundary this sample crosses,
    /// if any. The very first call always emits the row-0 boundary (t = 0).
    ///
    /// At audio host rates and the players' BPM range a row spans thousands of
    /// samples, so at most one boundary is emitted per call.
    pub fn step(&mut self) -> Option<RowBoundary> {
        let sample_index = self.samples;
        self.samples += 1;

        if !self.started {
            self.started = true;
            self.next_row = 1;
            return Some(RowBoundary {
                row: 0,
                cycle: 0.0,
                seconds: 0.0,
                sample_index,
            });
        }

        self.phase_cycles += self.cycles_per_sample;
        if self.phase_cycles >= self.ideal_row_cycles {
            self.phase_cycles -= self.ideal_row_cycles;
            let row = self.next_row;
            self.next_row += 1;
            let cycle = row as f64 * self.ideal_row_cycles;
            Some(RowBoundary {
                row,
                cycle,
                seconds: cycle / CPU_HZ,
                sample_index,
            })
        } else {
            None
        }
    }
}
