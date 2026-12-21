//! SPIKE ONLY: run the real 0x05 player (`main_simple.asm`) on a std-only
//! Motorola 6809 core for 1,000,000 CPU cycles (1 s of machine time), snoop
//! DAC writes (`$A7CD`/`$A7CF`), and report coverage, cadence, performance and
//! a raw DAC-trace comparison against the current Rust engine.
//!
//! No integration into `Engine`, audio callbacks or the UI. The fixture
//! `tests/fixtures/spike_6809_main_simple.bin` is a new artifact built from the
//! sibling asm repo with the same assembler invocation `tests/run_tests.py`
//! uses:
//!
//! ```text
//! asm6809 main_simple.asm -o spike_6809_main_simple.bin
//! ```
//!
//! It is byte-identical to the prebuilt `main_simple.bin` (SHA-256
//! `699e7f4d398b49395bbe8cfbbf3a74d498ef848405796bfcf47bb1e3ab33bde7`) and
//! ends with the committed `songs/test_v05.bin` (`364e76ec...`). `lwasm -f raw`
//! was also tried with `-DLOCAL_SONG=0`; it assembles but emits only the
//! concatenated code+song bytes (1610 B, no `$4000`-`$5FFF` gap), so it is not
//! a directly loadable flat image.
//!
//! Run with: `cargo run --release -p olitracker-core --example spike_6809`

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use olitracker_core::engine::{Engine, Timing};
use olitracker_core::import_th3;
use olitracker_core::mc6809::{self, Cpu, DAC_CTRL, DAC_DATA, CC_F, CC_I};
use olitracker_core::sha256;
use olitracker_core::song::Target;
use olitracker_core::th3;

const IMAGE_BASE: u16 = 0x3000;
const SONG_IMAGE_OFFSET: usize = 0x3000;
const ENTRY: u16 = 0x3000;
const STACK_INIT: u16 = 0x5FFF;
const BUDGET_CYCLES: u64 = 1_000_000;
const HOST_RATE: u32 = 44_100;
const MAIN_DAC_PC: u16 = 0x30D0;

#[derive(Clone, Copy, Debug)]
struct DacEvent {
    cycle: u64,
    pc: u16,
    addr: u16,
    value: u8,
}

fn fresh_cpu(image: &[u8]) -> Cpu {
    let mut cpu = Cpu::new();
    cpu.load(IMAGE_BASE, image);
    cpu.pc = ENTRY;
    cpu.s = STACK_INIT;
    cpu.cc = CC_I | CC_F;
    cpu
}

#[derive(Clone, Copy)]
struct LevelStats {
    min: u8,
    max: u8,
    mean: f64,
    transitions: u64,
    distinct: usize,
}

fn level_stats(trace: &[u8]) -> LevelStats {
    let mut hist = [0u64; 64];
    let mut min = u8::MAX;
    let mut max = 0u8;
    let mut sum = 0u64;
    for &v in trace {
        hist[(v & 0x3F) as usize] += 1;
        min = min.min(v);
        max = max.max(v);
        sum += v as u64;
    }
    let transitions = trace.windows(2).filter(|w| w[0] != w[1]).count() as u64;
    LevelStats {
        min,
        max,
        mean: sum as f64 / trace.len().max(1) as f64,
        transitions,
        distinct: hist.iter().filter(|&&n| n > 0).count(),
    }
}

/// Reconstruct the host-rate ZOH DAC trace from snooped `$A7CD` writes.
fn emu_host_trace(events: &[DacEvent], frames: usize, host_rate: u32) -> Vec<u8> {
    let mut out = vec![0u8; frames];
    let mut idx = 0usize;
    let mut current = 0u8;
    for (f, slot) in out.iter_mut().enumerate() {
        let t = f as f64 * 1_000_000.0 / host_rate as f64;
        while idx < events.len() && events[idx].cycle as f64 <= t {
            if events[idx].addr == DAC_DATA {
                current = events[idx].value;
            }
            idx += 1;
        }
        *slot = current & 0x3F;
    }
    out
}

#[derive(Clone, Copy)]
struct Alignment {
    lag: i32,
    frames: usize,
    exact: u64,
    mae: f64,
    rms: f64,
    max_diff: u8,
    hist_l1_pct: f64,
}

/// Compare `engine[f]` with `emu[f + lag]` and pick the lag with the lowest
/// mean absolute DAC-level error.
fn best_alignment(engine: &[u8], emu: &[u8], max_lag: i32) -> Alignment {
    let mut best: Option<(i32, f64)> = None;
    for lag in -max_lag..=max_lag {
        let f_start = 0i32.max(-lag);
        let f_end = (engine.len() as i32).min(emu.len() as i32 - lag);
        if f_end <= f_start {
            continue;
        }
        let mut sum_abs = 0u64;
        let n = (f_end - f_start) as u64;
        for f in f_start..f_end {
            let e = engine[f as usize] as i32;
            let m = emu[(f + lag) as usize] as i32;
            sum_abs += (e - m).unsigned_abs() as u64;
        }
        let mae = sum_abs as f64 / n as f64;
        if best.map(|(_, b)| mae < b).unwrap_or(true) {
            best = Some((lag, mae));
        }
    }
    let (lag, _) = best.expect("at least lag 0 overlaps");
    let f_start = 0i32.max(-lag);
    let f_end = (engine.len() as i32).min(emu.len() as i32 - lag);
    let n = (f_end - f_start) as usize;
    let mut exact = 0u64;
    let mut sum_abs = 0u64;
    let mut sum_sq = 0u64;
    let mut max_diff = 0u8;
    let mut eh = [0u64; 64];
    let mut mh = [0u64; 64];
    for f in f_start..f_end {
        let e = engine[f as usize] & 0x3F;
        let m = emu[(f + lag) as usize] & 0x3F;
        let d = (e as i32 - m as i32).unsigned_abs() as u8;
        if d == 0 {
            exact += 1;
        }
        sum_abs += d as u64;
        sum_sq += (d as u64) * (d as u64);
        max_diff = max_diff.max(d);
        eh[e as usize] += 1;
        mh[m as usize] += 1;
    }
    let hist_l1: u64 = eh.iter().zip(mh.iter()).map(|(a, b)| a.abs_diff(*b)).sum();
    Alignment {
        lag,
        frames: n,
        exact,
        mae: sum_abs as f64 / n.max(1) as f64,
        rms: (sum_sq as f64 / n.max(1) as f64).sqrt(),
        max_diff,
        hist_l1_pct: hist_l1 as f64 / (2.0 * n.max(1) as f64) * 100.0,
    }
}

fn main() {
    let fixture_path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/spike_6809_main_simple.bin");
    let image = std::fs::read(&fixture_path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", fixture_path.display()));
    assert!(image.len() > SONG_IMAGE_OFFSET, "image too short for embedded song");
    let song_bin = &image[SONG_IMAGE_OFFSET..];
    assert_eq!(&song_bin[..3], b"TH3");
    assert_eq!(song_bin[3], 0x05);

    let last_addr = IMAGE_BASE as usize + image.len() - 1;
    println!("fixture : {} ({} bytes)", fixture_path.display(), image.len());
    println!("sha256  : {}", sha256::hex(&image));
    println!(
        "mapping : image @ $3000..=${last_addr:04X} (file offset 0), song @ $6000 / file offset 0x3000 ({} bytes)",
        song_bin.len()
    );
    println!(
        "starts  : PC=$3000 S=${STACK_INIT:04X} DP=$00 CC=$50; ORCC #$50 at entry; no interrupts emulated"
    );

    let mut cpu = fresh_cpu(&image);
    let mut opcode_counts: BTreeMap<u16, u64> = BTreeMap::new();
    let mut dac_events: Vec<DacEvent> = Vec::new();
    let trace_start = Instant::now();
    while cpu.cycles < BUDGET_CYCLES {
        cpu.step();
        *opcode_counts.entry(cpu.last_opcode).or_insert(0) += 1;
        for w in cpu.writes() {
            if w.addr == DAC_DATA || w.addr == DAC_CTRL {
                dac_events.push(DacEvent {
                    cycle: w.cycle,
                    pc: w.pc,
                    addr: w.addr,
                    value: w.value,
                });
            }
        }
    }
    let trace_elapsed = trace_start.elapsed();
    let traced_cycles = cpu.cycles;
    let traced_steps = cpu.steps;

    let mut bare = fresh_cpu(&image);
    let bare_start = Instant::now();
    while bare.cycles < BUDGET_CYCLES {
        bare.step();
    }
    let bare_elapsed = bare_start.elapsed();

    let trace_cps = traced_cycles as f64 / trace_elapsed.as_secs_f64();
    let bare_cps = bare.cycles as f64 / bare_elapsed.as_secs_f64();
    println!();
    println!("run     : {} cycles in {} instructions (budget {} cycles)", traced_cycles, traced_steps, BUDGET_CYCLES);
    println!(
        "perf    : instrumented {:.1} ms = {:.0} cycles/s ({:.1}x real-time); bare {:.1} ms = {:.0} cycles/s ({:.1}x real-time)",
        trace_elapsed.as_secs_f64() * 1e3,
        trace_cps,
        trace_cps / 1_000_000.0,
        bare_elapsed.as_secs_f64() * 1e3,
        bare_cps,
        bare_cps / 1_000_000.0,
    );
    println!(
        "budget  : 1,000,000 emulated cycles/s; headroom (bare) = {:.1}x",
        bare_cps / 1_000_000.0
    );

    let implemented = mc6809::implemented_opcodes();
    let unsupported = mc6809::unsupported_opcodes();
    println!();
    println!(
        "coverage: {} distinct opcode keys executed of {} implemented; {} official interrupt instructions intentionally trap ({})",
        opcode_counts.len(),
        implemented.len(),
        unsupported.len(),
        unsupported.iter().map(|(_, name)| *name).collect::<Vec<_>>().join(", ")
    );
    for (key, count) in &opcode_counts {
        let name = mc6809::opcode_mnemonic(*key).unwrap_or("<trap>");
        println!("  0x{key:03X} {name:<6} {count}");
    }

    let timing = Timing::for_target(Target::Th3V05);
    assert_eq!(timing.tick_cycles, 130.0, "pinned 0x05 tick");
    let tick = timing.tick_cycles as u64;
    let spr = th3::tempo_samples_per_row(song_bin, 0)
        .expect("test_v05.bin row-0 tempo event") as u64;
    assert_eq!(spr, 938, "pinned test_v05 samples_per_row");

    let mut data_by_pc: BTreeMap<u16, u64> = BTreeMap::new();
    let mut ctrl_by_pc: BTreeMap<u16, u64> = BTreeMap::new();
    for e in &dac_events {
        if e.addr == DAC_DATA {
            *data_by_pc.entry(e.pc).or_insert(0) += 1;
        } else if e.addr == DAC_CTRL {
            *ctrl_by_pc.entry(e.pc).or_insert(0) += 1;
        }
    }
    let main_pc = data_by_pc
        .iter()
        .max_by_key(|&(_, &n)| n)
        .map(|(&pc, _)| pc)
        .unwrap_or(MAIN_DAC_PC);
    assert_eq!(main_pc, MAIN_DAC_PC, "MainLoop DAC store PC from main_simple.lst");
    let main_writes: Vec<DacEvent> = dac_events
        .iter()
        .copied()
        .filter(|e| e.addr == DAC_DATA && e.pc == main_pc)
        .collect();

    println!();
    println!(
        "DAC snoop: $A7CD {} writes, $A7CF {} writes",
        data_by_pc.values().sum::<u64>(),
        ctrl_by_pc.values().sum::<u64>()
    );
    for (&pc, &n) in &data_by_pc {
        println!("  $A7CD @ PC=0x{pc:04X}: {n}");
    }
    for (&pc, &n) in &ctrl_by_pc {
        println!("  $A7CF @ PC=0x{pc:04X}: {n}");
    }
    println!(
        "  MainLoop writes: {} (first at cycle {}); init DAC_DATA writes: {}",
        main_writes.len(),
        main_writes.first().map(|e| e.cycle).unwrap_or(0),
        data_by_pc.values().sum::<u64>() - main_writes.len() as u64
    );

    let mut gap_hist: BTreeMap<u64, u64> = BTreeMap::new();
    for pair in main_writes.windows(2) {
        let gap = pair[1].cycle - pair[0].cycle;
        *gap_hist.entry(gap).or_insert(0) += 1;
    }
    let steady = *gap_hist.get(&tick).unwrap_or(&0);
    println!(
        "inter-write gaps (cycles: count): steady {tick}: {steady}; all: {}",
        gap_hist
            .iter()
            .map(|(g, n)| format!("{g}:{n}"))
            .collect::<Vec<_>>()
            .join(", ")
    );

    let mut row_starts = vec![0usize];
    for (i, pair) in main_writes.windows(2).enumerate() {
        if pair[1].cycle - pair[0].cycle > tick {
            row_starts.push(i + 1);
        }
    }
    let mut periods = Vec::new();
    let mut writes_per_row = Vec::new();
    for pair in row_starts.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        periods.push(main_writes[b].cycle - main_writes[a].cycle);
        writes_per_row.push((b - a) as u64);
    }
    let expected_row_cycles = spr as f64 * timing.tick_cycles + timing.row_overhead_cycles;
    let expected_bpm = timing.effective_bpm(spr as u32);
    let avg_period = if periods.is_empty() {
        0.0
    } else {
        periods.iter().sum::<u64>() as f64 / periods.len() as f64
    };
    let min_period = periods.iter().copied().min().unwrap_or(0);
    let max_period = periods.iter().copied().max().unwrap_or(0);
    let base_row_cycles = spr * tick;
    let overheads: Vec<u64> = periods
        .iter()
        .map(|&p| p.saturating_sub(base_row_cycles))
        .collect();
    let avg_overhead = if overheads.is_empty() {
        0.0
    } else {
        overheads.iter().sum::<u64>() as f64 / overheads.len() as f64
    };
    let min_overhead = overheads.iter().copied().min().unwrap_or(0);
    let max_overhead = overheads.iter().copied().max().unwrap_or(0);
    let trace_bpm = if avg_period > 0.0 { 15_000_000.0 / avg_period } else { 0.0 };
    let min_wpr = writes_per_row.iter().copied().min().unwrap_or(0);
    let max_wpr = writes_per_row.iter().copied().max().unwrap_or(0);

    println!();
    println!("row cadence:");
    println!(
        "  pinned: spr={spr}, tick={tick} cyc, Timing row_overhead={:.1} cyc, expected row={:.1} cyc, expected BPM={:.4}",
        timing.row_overhead_cycles, expected_row_cycles, expected_bpm
    );
    println!(
        "  trace : completed rows={}, writes/row={}..{} (expected {spr}), row period min/avg/max={}/{:.1}/{}",
        periods.len(),
        min_wpr,
        max_wpr,
        min_period,
        avg_period,
        max_period
    );
    println!(
        "  overhead (row period - spr*tick): min/avg/max={}/{:.1}/{}; trace BPM={:.4} (delta {:+.4})",
        min_overhead,
        avg_overhead,
        max_overhead,
        trace_bpm,
        trace_bpm - expected_bpm
    );

    let imported = import_th3::import(song_bin)
        .unwrap_or_else(|e| panic!("cannot import embedded test_v05.bin: {e}"));
    let frames = (BUDGET_CYCLES * HOST_RATE as u64 / 1_000_000) as usize;
    let emu_trace = emu_host_trace(&dac_events, frames, HOST_RATE);
    let mut engine = Engine::new(Arc::new(imported.song), HOST_RATE, true);
    let engine_trace: Vec<u8> = (0..frames).map(|_| engine.next_dac()).collect();
    let emu_levels = level_stats(&emu_trace);
    let eng_levels = level_stats(&engine_trace);
    let align = best_alignment(&engine_trace, &emu_trace, 256);
    let lag_ms = align.lag as f64 * 1000.0 / HOST_RATE as f64;
    let lag_cycles = align.lag as f64 * 1_000_000.0 / HOST_RATE as f64;

    println!();
    println!(
        "DAC trace comparison (raw 6-bit levels, host-rate ZOH @ {} Hz, engine.next_dac; no f32 audio):",
        HOST_RATE
    );
    println!("  frames: {frames} emulator / {} engine", engine_trace.len());
    println!(
        "  emulator levels: min={} max={} mean={:.3} distinct={} transitions={}",
        emu_levels.min,
        emu_levels.max,
        emu_levels.mean,
        emu_levels.distinct,
        emu_levels.transitions
    );
    println!(
        "  engine   levels: min={} max={} mean={:.3} distinct={} transitions={}",
        eng_levels.min,
        eng_levels.max,
        eng_levels.mean,
        eng_levels.distinct,
        eng_levels.transitions
    );
    println!(
        "  best offset: engine[f] vs emulator[f{:+}] = {:+} frames ({:+.2} ms / {:+.0} cycles; positive = emulator later)",
        align.lag, align.lag, lag_ms, lag_cycles
    );
    println!(
        "  aligned overlap: {} frames, exact={:.2}%, MAE={:.3} levels, RMS={:.3}, max|diff|={}, level-hist L1={:.2}%",
        align.frames,
        align.exact as f64 / align.frames.max(1) as f64 * 100.0,
        align.mae,
        align.rms,
        align.max_diff,
        align.hist_l1_pct
    );
}
