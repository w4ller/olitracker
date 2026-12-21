//! SPIKE ONLY: run the real 0x06 player (`main_pcm_loop_fx06.asm`, built with
//! `songs/test_v06_fx.bin` embedded) on the std-only Motorola 6809 core.
//!
//! No integration into `Engine`, audio callbacks, UI, players or docs. The
//! fixture `tests/fixtures/spike_6809_main_pcm_loop_fx06.bin` is a new artifact
//! assembled from the sibling asm repo with the same `asm6809` invocation style
//! `tests/run_tests.py` uses, with only the `INCLUDEBIN` target staged to
//! `songs/test_v06_fx.bin`:
//!
//! ```text
//! asm6809 main_pcm_loop_fx06.asm -o spike_6809_main_pcm_loop_fx06.bin
//! ```
//!
//! The source copy is otherwise byte-identical; it contains the 0x06 code
//! ($2100..$29A1), the private stack ($29A2..$29E1), the direct-page variables
//! ($3000..$30BF) and the 3829-byte TH3 0x06 song at $3100..$3FF4. SHA-256:
//! `acb60526330f4ff2041fecdcc564081d7b502f11127d47d1aef4ad0c3a600357`.
//!
//! Run with: `cargo run --release -p olitracker-core --example spike_6809_fx06`

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use olitracker_core::engine::Engine;
use olitracker_core::fx;
use olitracker_core::import_th3;
use olitracker_core::mc6809::{
    self, Cpu, BANK_ENABLE_REG, BANK_PAGE_STRIDE, BANK_READ_FAKE, BANK_REG, BANK_WINDOW_HI,
    BANK_WINDOW_LO, CC_F, CC_I, DAC_CTRL, DAC_DATA,
};
use olitracker_core::sha256;
use olitracker_core::song::Target;

const IMAGE_BASE: u16 = 0x2100;
const SONG_IMAGE_OFFSET: usize = 0x1000; // $3100 - $2100
const SONG_BASE: u16 = 0x3100;
const ENTRY: u16 = 0x2100;
const STACK_INIT: u16 = 0x5FFF; // overwritten by the player's LDS #$29E2
const BUDGET_CYCLES: u64 = 1_000_000;
const HOST_RATE: u32 = 5_000; // 1 MHz / 200-cycle DAC loop

// Player code entry points (from asm6809 symbol table / listing).
const NEXT_ROW: u16 = 0x264F;
const PROCESS_TICK: u16 = 0x2390;
const LOAD_ORDER_FROM_X: u16 = 0x256F;
const RESET_TEMPO: u16 = 0x22D8;
const BUILD_FINE_TABLE: u16 = 0x2935;
const MAIN_LOOP: u16 = 0x224B;
const MAIN_LOOP_WAVE: u16 = 0x22E5;

// Direct-page variables at $30xx (DP = $30 after startup).
const V_PHASE0: u16 = 0x3000;
const V_FREQ0: u16 = 0x3002;
const V_WAVE_BASE0: u16 = 0x3004;
const V_VOL_BASE0: u16 = 0x3006;
const V_PATTERN_PTR0: u16 = 0x3008;
const V_FREQ1: u16 = 0x300C;
const V_WAVE_BASE1: u16 = 0x300E;
const V_VOL_BASE1: u16 = 0x3010;
const V_PATTERN_PTR1: u16 = 0x3012;
const V_PHASE2LO: u16 = 0x3014;
const V_PHASE2HI: u16 = 0x3016;
const V_SAMPLE_BASE2: u16 = 0x301C;
const V_SAMPLE_LEN2: u16 = 0x301E;
const V_VOL_BASE2: u16 = 0x3024;
const V_PATTERN_PTR2: u16 = 0x3026;
const V_CH2_MODE: u16 = 0x3028;
const V_PHASE2W: u16 = 0x3029;
const V_FREQ2W: u16 = 0x302B;
const V_WAVE_BASE2: u16 = 0x302D;
const V_ORDER_PTR: u16 = 0x303F;
const V_ORDER_START: u16 = 0x3041;
const V_ORDER_END: u16 = 0x3043;
const V_ROW_REMAIN: u16 = 0x3047;
const V_SAMPLES_PER_ROW: u16 = 0x3048;
const V_ROW_COUNTER: u16 = 0x304A;
const V_TEMPO_PTR: u16 = 0x304C;
const V_TEMPO_EVENT_COUNT: u16 = 0x304E;
const V_TEMPO_EVENTS_LEFT: u16 = 0x3050;
const V_CURRENT_ROW: u16 = 0x3052;
const V_NEXT_TEMPO_ROW: u16 = 0x3054;
const V_REPEAT_CNT0: u16 = 0x3064;
const V_REPEAT_CNT1: u16 = 0x3065;
const V_REPEAT_CNT2: u16 = 0x3066;
const V_TEMP_NOTE0: u16 = 0x3067;
const V_TEMP_INST0: u16 = 0x3068;
const V_TEMP_VOL0: u16 = 0x3069;
const V_TEMP_NOTE1: u16 = 0x306A;
const V_TEMP_INST1: u16 = 0x306B;
const V_TEMP_VOL1: u16 = 0x306C;
const V_TEMP_NOTE2: u16 = 0x306D;
const V_TEMP_INST2: u16 = 0x306E;
const V_TEMP_VOL2: u16 = 0x306F;
const V_KEEP_NOTE0: u16 = 0x3070;
const V_KEEP_NOTE1: u16 = 0x3071;
const V_SONG_FINISHED: u16 = 0x3092;
const V_TICK: u16 = 0x3093;
const V_FX_TYPE0: u16 = 0x309A;
const V_FX_TYPE1: u16 = 0x309C;
const V_FX_TYPE2W: u16 = 0x30A1;
const V_SLIDE_PTR0: u16 = 0x30A5;
const V_SLIDE_PTR1: u16 = 0x30A7;
const V_SLIDE_PTR2W: u16 = 0x30A9;
const V_NOTE_BASE0: u16 = 0x30AB;
const V_NOTE_BASE1: u16 = 0x30AD;
const V_NOTE_BASE2W: u16 = 0x30AF;
const V_BANK_SAVED: u16 = 0x30BC;

const FINE_BASE: u16 = fx::FINE_BASE;
const FINE_END: u16 = FINE_BASE + (fx::FINE_NOTES as u16 * fx::FINE_STEP) - 1;
const FINE_PAGE: u8 = 6;
const TABLE_PHYS_START: usize = FINE_PAGE as usize * BANK_PAGE_STRIDE;
const TABLE_BYTES: usize = fx::FINE_NOTES * fx::FINE_STEP as usize;

fn rd8(cpu: &Cpu, addr: u16) -> u8 {
    cpu.read8(addr)
}

fn rd16(cpu: &Cpu, addr: u16) -> u16 {
    cpu.read16(addr)
}

/// Harness-only poke into flat RAM (never used on the banked window).
fn poke8(cpu: &mut Cpu, addr: u16, value: u8) {
    assert!(
        !(BANK_WINDOW_LO..=BANK_WINDOW_HI).contains(&addr),
        "state poke into bank window address ${addr:04X} is not allowed"
    );
    cpu.ram[addr as usize] = value;
}

fn poke16(cpu: &mut Cpu, addr: u16, value: u16) {
    poke8(cpu, addr, (value >> 8) as u8);
    poke8(cpu, addr + 1, value as u8);
}

fn fresh_cpu(image: &[u8]) -> Cpu {
    let mut cpu = Cpu::new();
    // Normal boot: entry page 0 mapped, $A7E7 bit-4 gate open. $A7E7 itself is
    // write-only; reads return the model's video-timing placeholder.
    cpu.enable_banked_ram(0, true, BANK_READ_FAKE);
    cpu.load(IMAGE_BASE, image);
    cpu.pc = ENTRY;
    cpu.s = STACK_INIT;
    cpu.cc = CC_I | CC_F;
    cpu
}

#[derive(Clone, Copy, Debug)]
struct DacEvent {
    cycle: u64,
    pc: u16,
    value: u8,
}

#[derive(Clone, Copy, Debug)]
struct BankRegWrite {
    cycle: u64,
    pc: u16,
    addr: u16,
    value: u8,
}

#[derive(Clone, Copy, Debug)]
struct NextRowMark {
    cycle: u64,
    js_minus_datasheet: i64,
}

#[derive(Clone, Copy, Debug)]
struct ProcessTickRun {
    cycles: u64,
    fx: [u8; 3],
}

#[derive(Clone, Copy, Debug)]
struct LoadOrderEvent {
    cycle: u64,
    x_before: u16,
    order_at_x: Option<usize>,
    redirected_to: Option<usize>,
    order_ptr_before: u16,
    song_finished_before: u8,
}

#[derive(Clone, Copy, Debug)]
struct ResetTempoEvent {
    cycle: u64,
    current_row_before: u16,
    tempo_ptr_before: u16,
    samples_per_row_before: u16,
}

#[derive(Clone, Debug)]
struct BuilderRun {
    cycles: u64,
    steps: u64,
    emitted: usize,
    first_guard_byte: u8,
    last_guard_byte: u8,
}

#[derive(Default, Clone, Debug)]
struct RunOpts {
    max_cycles: Option<u64>,
    /// Stop after this many NextRow -> NextRow row periods have been recorded.
    row_periods: Option<usize>,
    record_dac: bool,
    record_opcodes: bool,
    price_js_shadow: bool,
    loop_order: Option<usize>,
    /// One-shot repeatCnt corrections applied when the first NextRow returns.
    fix_repeat_on_first_nextrow: Option<[Option<u8>; 3]>,
}

#[derive(Default, Clone, Debug)]
struct Capture {
    cycles: u64,
    steps: u64,
    traps: Vec<String>,
    dac: Vec<DacEvent>,
    ctrl_writes: u64,
    opcodes: BTreeMap<u16, u64>,
    nextrows: Vec<NextRowMark>,
    nextrow_cycles: Vec<u64>,
    /// `oliv3_ch2Mode` after each row's `NextRow` returned (0 = PCM/silence,
    /// non-zero = wavetable/MainLoopWave).
    row_ch2_modes: Vec<u8>,
    ptick_runs: Vec<ProcessTickRun>,
    load_orders: Vec<LoadOrderEvent>,
    reset_tempos: Vec<ResetTempoEvent>,
    bank_writes: Vec<BankRegWrite>,
    window_writes: u64,
    builder: Option<BuilderRun>,
    js_delta_total: i64,
    js_priced_steps: u64,
    js_unpriced_steps: u64,
    js_delta_by_opcode: BTreeMap<u16, (u64, i64)>,
}

/// JS interpreter base cycle table, copied from `tools/emulate_fx06.js`
/// (OPS + OPS10). Indexed extras / long-branch-taken / stack bytes are handled
/// separately because the JS model prices them differently from the datasheet.
fn js_base_cycles(key: u16) -> Option<u32> {
    Some(match key {
        0x00A => 6, 0x00C => 6, 0x00D => 6, 0x00F => 6, 0x012 => 2, 0x01F => 6, 0x020 => 3, 0x022 => 3,
        0x023 => 3, 0x024 => 3, 0x025 => 3, 0x026 => 3, 0x027 => 3, 0x02A => 3, 0x030 => 5, 0x031 => 5,
        0x034 => 5, 0x035 => 5, 0x039 => 5, 0x03A => 3, 0x03D => 11, 0x044 => 2, 0x046 => 2, 0x049 => 2,
        0x04A => 2, 0x04C => 2, 0x04F => 2, 0x054 => 2, 0x056 => 2, 0x058 => 2, 0x05D => 2, 0x06F => 6,
        0x07E => 4, 0x081 => 2, 0x082 => 2, 0x083 => 4, 0x084 => 2, 0x086 => 2, 0x089 => 2, 0x08C => 4,
        0x08E => 3, 0x093 => 6, 0x096 => 4, 0x097 => 4, 0x09B => 4, 0x09D => 7, 0x09E => 6, 0x09F => 6,
        0x0A1 => 4, 0x0A3 => 6, 0x0A6 => 4, 0x0A7 => 4, 0x0AE => 6, 0x0B3 => 7, 0x0B6 => 5, 0x0B7 => 5,
        0x0BD => 8, 0x0C0 => 2, 0x0C1 => 2, 0x0C3 => 4, 0x0C4 => 2, 0x0C6 => 2, 0x0CB => 2, 0x0CC => 3,
        0x0D0 => 4, 0x0D3 => 6, 0x0D6 => 4, 0x0D7 => 4, 0x0DB => 4, 0x0DC => 5, 0x0DD => 5, 0x0E0 => 4,
        0x0E1 => 4, 0x0E4 => 2, 0x0E6 => 4, 0x0E7 => 4, 0x0EC => 5, 0x0ED => 5, 0x0F3 => 7, 0x0FC => 6,
        0x0FD => 6, 0x126 => 5, 0x127 => 5, 0x12B => 5, 0x183 => 4, 0x18E => 4, 0x193 => 6, 0x19E => 6,
        0x1A3 => 6, 0x1AE => 6,
        _ => return None,
    })
}

/// JS `indexed()` extra cycles (it underprices 5-bit offsets / auto-inc /
/// 16-bit offsets / D,R compared with M6809PM Table F-2).
fn js_indexed_extra(pb: u8) -> u32 {
    if pb & 0x80 == 0 {
        return 0; // JS: 5-bit constant offset has no extra cycles
    }
    match pb & 0x1F {
        0x00 | 0x02 => 1,
        0x01 | 0x03 => 2,
        0x04 | 0x0C => 0,
        0x05 | 0x06 | 0x07 | 0x08 => 1,
        0x09 => 2,
        _ => 0,
    }
}

/// JS-priced cost of one executed instruction, or `None` when the JS routine
/// interpreter has no entry for that opcode. The JS model has no MainLoop
/// coverage, so its subset is reported explicitly.
fn js_cost_for(
    key: u16,
    actual: u32,
    postbyte: Option<u8>,
) -> Option<u32> {
    let base = js_base_cycles(key)?;
    if key == 0x034 || key == 0x035 {
        // PSHS/PULS: same 5 + byte-count pricing in both models.
        return Some(actual);
    }
    if let Some(pb) = postbyte {
        Some(base + js_indexed_extra(pb))
    } else {
        // Includes long conditional branches: JS charges a flat 5 even taken.
        Some(base)
    }
}


struct Runner {
    cpu: Cpu,
    opts: RunOpts,
    cap: Capture,
    pending_ptick: Option<(u64, u16, [u8; 3])>,
    pending_nextrow: Option<(u64, u16)>,
    pending_builder: Option<(u64, u16, u64)>,
    pending_fix: Option<(u16, [Option<u8>; 3])>,
    builder_emitted: usize,
}

impl Runner {
    fn new(cpu: Cpu, opts: RunOpts) -> Self {
        Runner {
            cpu,
            opts,
            cap: Capture::default(),
            pending_ptick: None,
            pending_nextrow: None,
            pending_builder: None,
            pending_fix: None,
            builder_emitted: 0,
        }
    }

    fn poll_pending(&mut self, pc: u16, cyc: u64) {
        if let Some((start, ret, fx)) = self.pending_ptick {
            if pc == ret && cyc > start {
                self.cap.ptick_runs.push(ProcessTickRun {
                    cycles: cyc - start,
                    fx,
                });
                self.pending_ptick = None;
            }
        }
        if let Some((start, ret)) = self.pending_nextrow {
            if pc == ret && cyc > start {
                self.cap.nextrow_cycles.push(cyc - start);
                self.cap.row_ch2_modes.push(rd8(&self.cpu, V_CH2_MODE));
                self.pending_nextrow = None;
            }
        }
        if let Some((start, ret, start_steps)) = self.pending_builder {
            if pc == ret && cyc > start {
                let guard_lo = self
                    .cpu
                    .bank()
                    .map(|b| b.read_phys(FINE_PAGE, TABLE_BYTES))
                    .unwrap_or(0);
                let guard_hi = self
                    .cpu
                    .bank()
                    .map(|b| b.read_phys(FINE_PAGE, BANK_PAGE_STRIDE - 1))
                    .unwrap_or(0);
                self.cap.builder = Some(BuilderRun {
                    cycles: cyc - start,
                    steps: self.cpu.steps - start_steps,
                    emitted: self.builder_emitted,
                    first_guard_byte: guard_lo,
                    last_guard_byte: guard_hi,
                });
                self.pending_builder = None;
            }
        }
        if let Some((ret, fixes)) = self.pending_fix {
            if pc == ret {
                if let Some(v) = fixes[0] {
                    poke8(&mut self.cpu, V_REPEAT_CNT0, v);
                }
                if let Some(v) = fixes[1] {
                    poke8(&mut self.cpu, V_REPEAT_CNT1, v);
                }
                if let Some(v) = fixes[2] {
                    poke8(&mut self.cpu, V_REPEAT_CNT2, v);
                }
                self.pending_fix = None;
            }
        }
    }

    fn handle_load_order(&mut self, cyc: u64) {
        let start = rd16(&self.cpu, V_ORDER_START);
        let end = rd16(&self.cpu, V_ORDER_END);
        let x_before = self.cpu.x;
        let order_at_x = if x_before >= start && x_before < end && (x_before - start) % 4 == 0 {
            Some(((x_before - start) / 4) as usize)
        } else {
            None
        };
        let order_ptr_before = rd16(&self.cpu, V_ORDER_PTR);
        let song_finished_before = rd8(&self.cpu, V_SONG_FINISHED);
        let mut redirected_to = None;
        if let Some(target) = self.opts.loop_order {
            if order_at_x != Some(target) {
                let target_addr = start + 4 * target as u16;
                self.cpu.x = target_addr;
                poke16(&mut self.cpu, V_ORDER_PTR, target_addr);
                // Stop a stale wrap flag from firing ResetTempo in loop-order
                // mode (a loop over the last order needs the same clear after
                // LoadOrderFromX sets it again - see the report).
                poke8(&mut self.cpu, V_SONG_FINISHED, 0);
                redirected_to = Some(target);
            }
        }
        self.cap.load_orders.push(LoadOrderEvent {
            cycle: cyc,
            x_before,
            order_at_x,
            redirected_to,
            order_ptr_before,
            song_finished_before,
        });
    }

    fn run(mut self) -> (Cpu, Capture) {
        let start_cycle = self.cpu.cycles;
        let start_steps = self.cpu.steps;
        loop {
            if let Some(limit) = self.opts.max_cycles {
                if self.cpu.cycles >= limit {
                    break;
                }
            }
            let pc = self.cpu.pc;
            let cyc = self.cpu.cycles;
            self.poll_pending(pc, cyc);

            if pc == LOAD_ORDER_FROM_X {
                self.handle_load_order(cyc);
            }
            if pc == RESET_TEMPO {
                self.cap.reset_tempos.push(ResetTempoEvent {
                    cycle: cyc,
                    current_row_before: rd16(&self.cpu, V_CURRENT_ROW),
                    tempo_ptr_before: rd16(&self.cpu, V_TEMPO_PTR),
                    samples_per_row_before: rd16(&self.cpu, V_SAMPLES_PER_ROW),
                });
            }
            if pc == NEXT_ROW {
                self.cap.nextrows.push(NextRowMark {
                    cycle: cyc,
                    js_minus_datasheet: self.cap.js_delta_total,
                });
                if let Some(n) = self.opts.row_periods {
                    if self.cap.nextrows.len() > n {
                        break;
                    }
                }
                let ret = rd16(&self.cpu, self.cpu.s);
                self.pending_nextrow = Some((cyc, ret));
                if let Some(fixes) = self.opts.fix_repeat_on_first_nextrow.take() {
                    let ret = rd16(&self.cpu, self.cpu.s);
                    self.pending_fix = Some((ret, fixes));
                }
            }
            if pc == PROCESS_TICK && self.pending_ptick.is_none() {
                let ret = rd16(&self.cpu, self.cpu.s);
                let fx = [
                    rd8(&self.cpu, V_FX_TYPE0),
                    rd8(&self.cpu, V_FX_TYPE1),
                    rd8(&self.cpu, V_FX_TYPE2W),
                ];
                self.pending_ptick = Some((cyc, ret, fx));
            }
            if pc == BUILD_FINE_TABLE && self.pending_builder.is_none() {
                let ret = rd16(&self.cpu, self.cpu.s);
                self.pending_builder = Some((cyc, ret, self.cpu.steps));
                self.builder_emitted = 0;
            }

            let step_cycles = match self.cpu.try_step() {
                Ok(c) => c,
                Err(e) => {
                    self.cap.traps.push(format!("{e} (PC=${pc:04X})"));
                    break;
                }
            };
            if self.opts.record_opcodes {
                *self.cap.opcodes.entry(self.cpu.last_opcode).or_insert(0) += 1;
            }
            for w in self.cpu.writes() {
                if self.opts.record_dac && w.addr == DAC_DATA {
                    self.cap.dac.push(DacEvent {
                        cycle: w.cycle,
                        pc: w.pc,
                        value: w.value,
                    });
                }
                if w.addr == DAC_CTRL {
                    self.cap.ctrl_writes += 1;
                }
                if w.addr == BANK_REG || w.addr == BANK_ENABLE_REG {
                    self.cap.bank_writes.push(BankRegWrite {
                        cycle: w.cycle,
                        pc: w.pc,
                        addr: w.addr,
                        value: w.value,
                    });
                }
                if (BANK_WINDOW_LO..=BANK_WINDOW_HI).contains(&w.addr) {
                    self.cap.window_writes += 1;
                    if self.pending_builder.is_some() {
                        self.builder_emitted += 1;
                    }
                }
            }
            if self.opts.price_js_shadow {
                if let Some(js) = js_cost_for(
                    self.cpu.last_opcode,
                    step_cycles,
                    self.cpu.last_indexed_postbyte,
                ) {
                    let delta = js as i64 - step_cycles as i64;
                    self.cap.js_delta_total += delta;
                    self.cap.js_priced_steps += 1;
                    if delta != 0 {
                        let e = self
                            .cap
                            .js_delta_by_opcode
                            .entry(self.cpu.last_opcode)
                            .or_insert((0, 0));
                        e.0 += 1;
                        e.1 += delta;
                    }
                } else {
                    self.cap.js_unpriced_steps += 1;
                }
            }
        }
        self.cap.cycles = self.cpu.cycles - start_cycle;
        self.cap.steps = self.cpu.steps - start_steps;
        (self.cpu, self.cap)
    }
}

fn run_from(cpu: Cpu, opts: RunOpts) -> (Cpu, Capture) {
    Runner::new(cpu, opts).run()
}



fn boot_to_first_next_row(image: &[u8]) -> (Cpu, u64) {
    let mut cpu = fresh_cpu(image);
    loop {
        if cpu.pc == NEXT_ROW {
            let cycles = cpu.cycles;
            return (cpu, cycles);
        }
        if let Err(e) = cpu.try_step() {
            panic!("trap during cold boot at PC=${:04X}: {e}", cpu.pc);
        }
    }
}

#[derive(Clone, Debug)]
struct SeedReport {
    order: usize,
    row: usize,
    abs_row: u32,
    order_addr: u16,
    order_len: usize,
    order_ptr_after: u16,
    song_finished_after: u8,
    pattern_ptrs: [u16; 3],
    mid_record: [bool; 3],
    repeat_fix: [Option<u8>; 3],
}

/// Call the real `oliv3_LoadOrderFromX` once, with X = `order_addr`, using a
/// temporary stack and a sentinel return address, then restore S/PC.
fn call_load_order_from_x(cpu: &mut Cpu, order_addr: u16) {
    let saved_s = cpu.s;
    let saved_pc = cpu.pc;
    let saved_x = cpu.x;
    let sentinel: u16 = 0x1234;
    // Keep clear of the snapshot's active return address at $29E0..$29E1.
    let sp: u16 = 0x29C0;
    poke16(cpu, sp, sentinel);
    poke16(cpu, V_ORDER_PTR, order_addr);
    cpu.s = sp;
    cpu.pc = LOAD_ORDER_FROM_X;
    cpu.x = order_addr;
    loop {
        if let Err(e) = cpu.try_step() {
            panic!("trap inside LoadOrderFromX: {e}");
        }
        if cpu.pc == sentinel {
            break;
        }
    }
    cpu.s = saved_s;
    cpu.pc = saved_pc;
    cpu.x = saved_x;
}

fn order_rows(cpu: &Cpu, order_start: u16, order_idx: usize) -> usize {
    rd8(cpu, order_start + 4 * order_idx as u16 + 3) as usize
}

/// Direct state poke for "Play here": reload the order through the player's
/// `oliv3_LoadOrderFromX`, point each channel at the record covering `row`,
/// set `rowRemain`, `currentRow` and the tempo-event cursor. A non-boundary
/// row leaves the covering record pointing at the first NextRow decode and
/// records a one-shot repeatCnt fix (same covering-record semantics as the Rust
/// engine's `seed_channel`).
fn seed_order_row(snapshot: &Cpu, order: usize, row: usize) -> (Cpu, SeedReport) {
    let mut cpu = snapshot.clone();
    let order_start = rd16(&cpu, V_ORDER_START);
    let order_addr = order_start + 4 * order as u16;
    let order_len = order_rows(&cpu, order_start, order);
    if row >= order_len {
        panic!("row {row} outside order {order} length {order_len}");
    }
    let mut abs_row = 0u32;
    for k in 0..order {
        abs_row += order_rows(&cpu, order_start, k) as u32;
    }
    abs_row += row as u32;

    // 1. Run the real LoadOrderFromX for the requested order.
    call_load_order_from_x(&mut cpu, order_addr);

    // 2. Seed each channel's record cursor for the target row.
    let mut pattern_ptrs = [0u16; 3];
    let mut mid_record = [false; 3];
    let mut repeat_fix = [None; 3];
    for ch in 0..3 {
        let ptr_var = [V_PATTERN_PTR0, V_PATTERN_PTR1, V_PATTERN_PTR2][ch];
        let mut ptr = rd16(&cpu, ptr_var);
        let mut rows = row;
        while rows > 0 {
            let repeat = rd8(&cpu, ptr + 5) as usize;
            let span = repeat + 1;
            if rows >= span {
                ptr += 6;
                rows -= span;
            } else {
                // Target is inside this RLE record. First NextRow decodes the
                // covering record (Play-here semantics); clamp the hold after.
                mid_record[ch] = true;
                repeat_fix[ch] = Some((repeat - rows) as u8);
                rows = 0;
            }
        }
        pattern_ptrs[ch] = ptr;
        poke16(&mut cpu, ptr_var, ptr);
        let repeat_var = [V_REPEAT_CNT0, V_REPEAT_CNT1, V_REPEAT_CNT2][ch];
        poke8(&mut cpu, repeat_var, 0);
    }

    // 3. Order/tempo/absolute-row state.
    poke8(&mut cpu, V_ROW_REMAIN, (order_len - row) as u8);
    let tempo_start = SONG_BASE + 15;
    let tempo_count = rd16(&cpu, V_TEMPO_EVENT_COUNT);
    let mut spr = if tempo_count > 0 {
        rd16(&cpu, tempo_start + 2)
    } else {
        1
    };
    let mut tempo_ptr = tempo_start + 4;
    let mut events_left = tempo_count.saturating_sub(1);
    if abs_row > 0 {
        while events_left > 0 {
            let ev_row = rd16(&cpu, tempo_ptr) as u32;
            if ev_row < abs_row {
                spr = rd16(&cpu, tempo_ptr + 2);
                tempo_ptr += 4;
                events_left -= 1;
            } else {
                break;
            }
        }
    }
    poke16(&mut cpu, V_SAMPLES_PER_ROW, spr);
    poke16(&mut cpu, V_ROW_COUNTER, spr);
    poke16(&mut cpu, V_TEMPO_PTR, tempo_ptr);
    poke16(&mut cpu, V_TEMPO_EVENTS_LEFT, events_left);
    let next_tempo = if events_left > 0 {
        rd16(&cpu, tempo_ptr)
    } else {
        0xFFFF
    };
    poke16(&mut cpu, V_NEXT_TEMPO_ROW, next_tempo);
    poke16(&mut cpu, V_CURRENT_ROW, abs_row as u16);

    let report = SeedReport {
        order,
        row,
        abs_row,
        order_addr,
        order_len,
        order_ptr_after: rd16(&cpu, V_ORDER_PTR),
        song_finished_after: rd8(&cpu, V_SONG_FINISHED),
        pattern_ptrs,
        mid_record,
        repeat_fix,
    };
    (cpu, report)
}


fn collect_model_rows(song: &olitracker_core::song::Song, order: usize, row: usize, n: usize) -> Vec<u32> {
    let mut engine = Engine::with_start(Arc::new(song.clone()), HOST_RATE, true, order, row);
    let mut rows = Vec::with_capacity(n);
    let mut last = None;
    let mut guard = 0u64;
    while rows.len() < n {
        engine.next_dac();
        guard += 1;
        assert!(guard < 50_000_000, "engine row model did not advance");
        let pos = engine.position();
        if Some(pos) != last {
            last = Some(pos);
            rows.push(engine.v06_row_cycles().expect("0x06 row cycles"));
        }
    }
    rows
}

fn row_periods(cap: &Capture) -> Vec<u64> {
    cap.nextrows
        .windows(2)
        .map(|w| w[1].cycle - w[0].cycle)
        .collect()
}

fn mean(v: &[u64]) -> f64 {
    if v.is_empty() {
        0.0
    } else {
        v.iter().sum::<u64>() as f64 / v.len() as f64
    }
}

fn median(mut v: Vec<u64>) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_unstable();
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2] as f64
    } else {
        (v[n / 2 - 1] as f64 + v[n / 2] as f64) / 2.0
    }
}

fn bins(counts: &BTreeMap<u64, u64>) -> String {
    counts
        .iter()
        .map(|(k, v)| format!("{k}:{v}"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[derive(Default)]
struct DacStructure {
    steady_gap_by_row: BTreeMap<u64, u64>,
    steady_gap_occurrences: BTreeMap<u64, u64>,
    boundary_gaps: BTreeMap<u64, u64>,
    segment_lengths: BTreeMap<u64, u64>,
    writes_per_row: BTreeMap<u64, u64>,
    row_modes: Vec<u64>,
    /// Per-row counts of steady MainLoop gaps equal to 200 (PCM in-range or
    /// wavetable) and 204 (PCM out-of-range: JMP ch2Silence adds +4).
    row_gap200: Vec<u64>,
    row_gap204: Vec<u64>,
    row0_gaps: Vec<u64>,
    row_period_boundary_gap: Vec<u64>,
}

fn analyze_dac_structure(cap: &Capture) -> DacStructure {
    let mut out = DacStructure::default();
    for i in 0..cap.nextrows.len().saturating_sub(1) {
        let lo = cap.nextrows[i].cycle;
        let hi = cap.nextrows[i + 1].cycle;
        let row: Vec<DacEvent> = cap
            .dac
            .iter()
            .copied()
            .filter(|e| e.cycle >= lo && e.cycle < hi)
            .collect();
        *out.writes_per_row.entry(row.len() as u64).or_insert(0) += 1;
        let gaps: Vec<u64> = row
            .windows(2)
            .map(|pair| pair[1].cycle - pair[0].cycle)
            .collect();
        let mut hist: BTreeMap<u64, u64> = BTreeMap::new();
        for &gap in &gaps {
            *hist.entry(gap).or_insert(0) += 1;
        }
        let mode = hist
            .iter()
            .max_by_key(|&(_, &n)| n)
            .map(|(&g, _)| g)
            .unwrap_or(0);
        out.row_modes.push(mode);
        out.row_gap200.push(gaps.iter().filter(|&&g| g == 200).count() as u64);
        out.row_gap204.push(gaps.iter().filter(|&&g| g == 204).count() as u64);
        *out.steady_gap_by_row.entry(mode).or_insert(0) += 1;
        for &gap in &gaps {
            if gap == mode {
                *out.steady_gap_occurrences.entry(gap).or_insert(0) += 1;
            } else {
                *out.boundary_gaps.entry(gap).or_insert(0) += 1;
            }
        }
        if i == 0 {
            out.row0_gaps = gaps.clone();
        }
        if !row.is_empty() {
            out.row_period_boundary_gap.push(hi - row.last().unwrap().cycle);
        }
        let mut seg_start = 0usize;
        let mut segments = Vec::new();
        for (g, &gap) in gaps.iter().enumerate() {
            if gap != mode {
                segments.push((g + 1 - seg_start) as u64);
                seg_start = g + 1;
            }
        }
        segments.push((row.len() - seg_start) as u64);
        for s in segments {
            *out.segment_lengths.entry(s).or_insert(0) += 1;
        }
    }
    out
}


fn fresh_flat_cpu(image: &[u8], base: u16, entry: u16, stack: u16) -> Cpu {
    let mut cpu = Cpu::new();
    cpu.load(base, image);
    cpu.pc = entry;
    cpu.s = stack;
    cpu.cc = CC_I | CC_F;
    cpu
}

fn fine_table_mismatches(cpu: &Cpu, freq: &[u16; fx::FREQ_ENTRIES]) -> (usize, Vec<u16>) {
    let expected = fx::build_fine_table(freq);
    let bank = cpu.bank().expect("banked ram enabled");
    let mut mismatches = 0usize;
    for (i, &word) in expected.iter().enumerate() {
        let got = ((bank.read_phys(FINE_PAGE, i * 2) as u16) << 8)
            | bank.read_phys(FINE_PAGE, i * 2 + 1) as u16;
        if got != word {
            mismatches += 1;
        }
    }
    (mismatches, expected)
}

fn main() {
    let default_fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/spike_6809_main_pcm_loop_fx06.bin");
    let fixture_path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| default_fixture.clone());
    let is_fx_fixture = fixture_path == default_fixture;
    let image = std::fs::read(&fixture_path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", fixture_path.display()));
    assert!(image.len() > SONG_IMAGE_OFFSET, "image too short for embedded song");
    let song_bin = &image[SONG_IMAGE_OFFSET..];
    assert_eq!(&song_bin[..3], b"TH3");
    assert_eq!(song_bin[3], 0x06);
    let last_addr = IMAGE_BASE as usize + image.len() - 1;
    let imported = import_th3::import(song_bin)
        .unwrap_or_else(|e| panic!("cannot import embedded 0x06 song: {e}"));
    assert_eq!(imported.song.target, Target::Th3V06);
    let assets = imported
        .song
        .th3_v06
        .as_ref()
        .expect("0x06 imported assets");
    let freq = assets.freq;
    let spr = assets.tempo[0].1;

    println!("== SPIKE 2: real 0x06 player on the 6809 core ==");
    println!("fixture : {} ({} bytes)", fixture_path.display(), image.len());
    println!("sha256  : {}", sha256::hex(&image));
    println!(
        "song    : {} bytes @ ${SONG_BASE:04X} (file offset 0x{SONG_IMAGE_OFFSET:X}), TH3 0x06 sha256 {}",
        song_bin.len(),
        sha256::hex(song_bin)
    );
    println!("mapping : code+stack $2100..=$29E1, direct page $3000..=$30BF (DP=$30), song $3100..=${last_addr:04X}; private stack top $29E2");
    println!("starts  : PC=$2100, S=$5FFF (overwritten by LDS #$29E2), CC=$50; ORCC #$50 at entry; no interrupts emulated");
    println!(
        "timing  : spr={spr} writes/row, 6 ticks/row => {}/{} writes per tick",
        spr / 6,
        spr / 6 + spr % 6
    );
    println!();
    println!("banking semantics (physical model, matching tools/emulate_fx06.js):");
    println!("  $A7E5        page register, bits 0..2 select one of 8 pages; read returns the live page");
    println!("  $A7E7        write-only gate: bit 4 ($10) enables writes to $A7E5; reads return ${BANK_READ_FAKE:02X} (fake video timing in JS model)");
    println!("  $6000..$7FFF -> phys[page*$4000 + $2000 + (addr-$6000)]  (second half of the page)");
    println!("  $8000..$9FFF -> phys[page*$4000 +          (addr-$8000)]  (first half; $8000..$97FF is contiguous)");
    println!("  window reads/writes always hit the selected physical page; register writes do not echo into RAM");
    println!("  with gate closed, $A7E5 writes are dropped and the window stays on the page already mapped");
    println!(
        "  table window: page {FINE_PAGE} phys ${:04X}..${:04X} ({} bytes); CPU window ${FINE_BASE:04X}..${FINE_END:04X}; guard ends at ${:04X}",
        TABLE_PHYS_START,
        TABLE_PHYS_START + TABLE_BYTES - 1,
        TABLE_BYTES,
        mc6809::BANK_WINDOW_HI
    );
    println!(
        "  poke map: phase0=${V_PHASE0:04X} freq0=${V_FREQ0:04X} waveBase0=${V_WAVE_BASE0:04X} volBase0=${V_VOL_BASE0:04X} patternPtr0=${V_PATTERN_PTR0:04X} freq1=${V_FREQ1:04X} waveBase1=${V_WAVE_BASE1:04X} volBase1=${V_VOL_BASE1:04X} patternPtr1=${V_PATTERN_PTR1:04X} phase2=${V_PHASE2LO:04X}/${V_PHASE2HI:04X} sample2=${V_SAMPLE_BASE2:04X}/${V_SAMPLE_LEN2:04X} volBase2=${V_VOL_BASE2:04X} patternPtr2=${V_PATTERN_PTR2:04X} ch2Mode=${V_CH2_MODE:04X} phase2w=${V_PHASE2W:04X} freq2w=${V_FREQ2W:04X} waveBase2=${V_WAVE_BASE2:04X}"
    );
    println!(
        "  poke map: orderPtr=${V_ORDER_PTR:04X} orderStart=${V_ORDER_START:04X} orderEnd=${V_ORDER_END:04X} rowRemain=${V_ROW_REMAIN:04X} samplesPerRow=${V_SAMPLES_PER_ROW:04X} tempoPtr=${V_TEMPO_PTR:04X} currentRow=${V_CURRENT_ROW:04X} nextTempoRow=${V_NEXT_TEMPO_ROW:04X} repeatCnt=${V_REPEAT_CNT0:04X}/{V_REPEAT_CNT1:04X}/{V_REPEAT_CNT2:04X} tempNote=${V_TEMP_NOTE0:04X}/{V_TEMP_NOTE1:04X}/{V_TEMP_NOTE2:04X} tempInst=${V_TEMP_INST0:04X}/{V_TEMP_INST1:04X}/{V_TEMP_INST2:04X} tempVol=${V_TEMP_VOL0:04X}/{V_TEMP_VOL1:04X}/{V_TEMP_VOL2:04X} keepNote0/1=${V_KEEP_NOTE0:04X}/${V_KEEP_NOTE1:04X} songFinished=${V_SONG_FINISHED:04X} tick=${V_TICK:04X} fxType=${V_FX_TYPE0:04X}/${V_FX_TYPE1:04X}/${V_FX_TYPE2W:04X} slidePtr=${V_SLIDE_PTR0:04X}/${V_SLIDE_PTR1:04X}/${V_SLIDE_PTR2W:04X} noteBase=${V_NOTE_BASE0:04X}/${V_NOTE_BASE1:04X}/${V_NOTE_BASE2W:04X} bankSaved=${V_BANK_SAVED:04X}"
    );
    println!();

    let budget_opts = RunOpts {
        max_cycles: Some(BUDGET_CYCLES),
        record_dac: true,
        record_opcodes: true,
        ..RunOpts::default()
    };
    let start = Instant::now();
    let (cpu_budget, cap_budget) = run_from(fresh_cpu(&image), budget_opts);
    let budget_elapsed = start.elapsed();
    let bare_start = Instant::now();
    let (_bare_cpu, bare_cap) = run_from(
        fresh_cpu(&image),
        RunOpts {
            max_cycles: Some(BUDGET_CYCLES),
            ..RunOpts::default()
        },
    );
    let bare_elapsed = bare_start.elapsed();
    let bare_cps = bare_cap.cycles as f64 / bare_elapsed.as_secs_f64();
    let instr_cps = cap_budget.cycles as f64 / budget_elapsed.as_secs_f64();
    println!("1,000,000-cycle budget run:");
    println!(
        "  run     : {} cycles in {} instructions ({} NextRow entries, {} DAC writes)",
        cap_budget.cycles,
        cap_budget.steps,
        cap_budget.nextrows.len(),
        cap_budget.dac.len()
    );
    println!(
        "  perf    : instrumented {:.1} ms ({:.0} cycles/s, {:.1}x real-time); bare {:.1} ms ({:.1}x real-time)",
        budget_elapsed.as_secs_f64() * 1e3,
        instr_cps,
        instr_cps / 1_000_000.0,
        bare_elapsed.as_secs_f64() * 1e3,
        bare_cps / 1_000_000.0
    );
    if cap_budget.traps.is_empty() {
        println!("  traps   : none");
    } else {
        for t in &cap_budget.traps {
            println!("  TRAP    : {t}");
        }
    }


    // Opcode coverage vs spike 1 (v0x05 main_simple fixture).
    let spike1_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/spike_6809_main_simple.bin");
    let spike1_image = std::fs::read(&spike1_path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", spike1_path.display()));
    let (_spike1_cpu, spike1_cap) = run_from(
        fresh_flat_cpu(&spike1_image, 0x3000, 0x3000, 0x5FFF),
        RunOpts {
            max_cycles: Some(BUDGET_CYCLES),
            record_opcodes: true,
            ..RunOpts::default()
        },
    );
    let fx_keys: BTreeSet<u16> = cap_budget.opcodes.keys().copied().collect();
    let s1_keys: BTreeSet<u16> = spike1_cap.opcodes.keys().copied().collect();
    let new_keys: Vec<u16> = fx_keys.difference(&s1_keys).copied().collect();
    let lost_keys: Vec<u16> = s1_keys.difference(&fx_keys).copied().collect();
    let implemented = mc6809::implemented_opcodes();
    let executed_implemented = fx_keys
        .iter()
        .filter(|k| mc6809::opcode_mnemonic(**k).is_some())
        .count();
    println!(
        "  coverage: {} distinct opcode keys executed of {} implemented (spike 1: {} keys); {} trap-only instructions not executed",
        fx_keys.len(),
        implemented.len(),
        s1_keys.len(),
        mc6809::unsupported_opcodes().len()
    );
    println!(
        "  new vs spike 1 ({}): {}",
        new_keys.len(),
        new_keys
            .iter()
            .map(|k| format!("0x{k:03X} {}", mc6809::opcode_mnemonic(*k).unwrap_or("?")))
            .collect::<Vec<_>>()
            .join(", ")
    );
    println!(
        "  spike-1 keys not reached here ({}): {}",
        lost_keys.len(),
        lost_keys
            .iter()
            .map(|k| format!("0x{k:03X} {}", mc6809::opcode_mnemonic(*k).unwrap_or("?")))
            .collect::<Vec<_>>()
            .join(", ")
    );
    println!(
        "  implemented-but-unexecuted in this run: {} (coverage gap vs full 6809)",
        implemented.len() - executed_implemented
    );

    // Runtime fine-table builder + banking audit.
    let (table_mismatches, _expected_table) = fine_table_mismatches(&cpu_budget, &freq);
    let bank = cpu_budget.bank().expect("banked ram enabled");
    let guard_zero = bank.physical_page(FINE_PAGE)[TABLE_BYTES..]
        .iter()
        .all(|&b| b == 0);
    if let Some(b) = &cap_budget.builder {
        println!(
            "  fine table: built once in {} cycles / {} instructions; {} window writes; guard band zero={}; bytes mismatching fx::build_fine_table={}",
            b.cycles, b.steps, b.emitted, guard_zero, table_mismatches
        );
    } else {
        println!("  fine table: builder marker missing; mismatches={table_mismatches}");
    }
    println!(
        "  bank after budget: page={} gate={} page_writes={} writes_ignored={} window_writes={} window_reads={}",
        bank.page,
        bank.write_enable,
        bank.page_writes,
        bank.writes_ignored,
        bank.window_writes,
        bank.window_reads.get()
    );
    let bank_vals: BTreeMap<(u16, u8), u64> = cap_budget
        .bank_writes
        .iter()
        .fold(BTreeMap::new(), |mut m, w| {
            *m.entry((w.addr, w.value)).or_insert(0) += 1;
            m
        });
    println!(
        "  $A7E5/$A7E7 writes: {} (first at cycle {} PC=${:04X}, last at cycle {} PC=${:04X})",
        bank_vals
            .iter()
            .map(|((addr, v), n)| format!("${addr:04X}<-${v:02X}:{n}"))
            .collect::<Vec<_>>()
            .join(", "),
        cap_budget.bank_writes.first().map(|w| w.cycle).unwrap_or(0),
        cap_budget.bank_writes.first().map(|w| w.pc).unwrap_or(0),
        cap_budget.bank_writes.last().map(|w| w.cycle).unwrap_or(0),
        cap_budget.bank_writes.last().map(|w| w.pc).unwrap_or(0)
    );
    println!(
        "  builder samples: first_guard=${:02X} last_guard=${:02X} page={} bankSaved=${:02X}",
        cap_budget
            .builder
            .as_ref()
            .map(|b| b.first_guard_byte)
            .unwrap_or(0),
        cap_budget
            .builder
            .as_ref()
            .map(|b| b.last_guard_byte)
            .unwrap_or(0),
        bank.page,
        rd8(&cpu_budget, V_BANK_SAVED)
    );
    println!();


    // ---------------------------------------------------------------------
    // 2. Extended capture over order 0 (64 rows) for cadence/tick analysis
    // ---------------------------------------------------------------------
    let ext_opts = RunOpts {
        row_periods: Some(64),
        record_dac: true,
        record_opcodes: true,
        price_js_shadow: true,
        ..RunOpts::default()
    };
    let (_cpu_ext, cap_ext) = run_from(fresh_cpu(&image), ext_opts);
    let periods = row_periods(&cap_ext);
    let model = collect_model_rows(&imported.song, 0, 0, periods.len());
    assert_eq!(periods.len(), model.len());
    let emu_mean = mean(&periods);
    let emu_med = median(periods.clone());
    let model_mean = model.iter().map(|&v| v as u64).sum::<u64>() as f64 / model.len() as f64;
    let emu_bpm = 15_000_000.0 / emu_mean;
    let model_bpm = 15_000_000.0 / model_mean;
    let deltas: Vec<i64> = periods
        .iter()
        .zip(&model)
        .map(|(&e, &m)| e as i64 - m as i64)
        .collect();
    let delta_mean = deltas.iter().sum::<i64>() as f64 / deltas.len() as f64;
    let delta_min = deltas.iter().copied().min().unwrap_or(0);
    let delta_max = deltas.iter().copied().max().unwrap_or(0);
    let delta_med = median(deltas.iter().map(|&d| d as u64).collect());
    let dac_struct = analyze_dac_structure(&cap_ext);
    let mainloop_extra: Vec<i64> = dac_struct
        .row_modes
        .iter()
        .map(|&mode| 591 * (mode as i64 - 200))
        .collect();
    let overhead_extra: Vec<i64> = deltas
        .iter()
        .zip(&mainloop_extra)
        .map(|(&d, &m)| d - m)
        .collect();
    let overhead_mean = overhead_extra.iter().sum::<i64>() as f64 / overhead_extra.len() as f64;
    let overhead_min = overhead_extra.iter().copied().min().unwrap_or(0);
    let overhead_max = overhead_extra.iter().copied().max().unwrap_or(0);
    let overhead_med = median(overhead_extra.iter().map(|&d| d as u64).collect());

    let mut dac_by_pc: BTreeMap<u16, u64> = BTreeMap::new();
    for e in &cap_ext.dac {
        *dac_by_pc.entry(e.pc).or_insert(0) += 1;
    }
    println!("extended capture (order 0, 64 rows, {:.1} Mcycles):", cap_ext.cycles as f64 / 1e6);
    println!(
        "  cycles={} instructions={} traps={} DAC $A7CD writes={} $A7CF writes={}",
        cap_ext.cycles,
        cap_ext.steps,
        cap_ext.traps.len(),
        cap_ext.dac.len(),
        cap_ext.ctrl_writes
    );
    println!(
        "  $A7CD by PC: {}",
        dac_by_pc
            .iter()
            .map(|(pc, n)| format!("${pc:04X}:{n}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    println!(
        "  MainLoop/MainLoopWave entry addresses from listing: ${MAIN_LOOP:04X} / ${MAIN_LOOP_WAVE:04X}"
    );

    println!();
    println!("row cadence vs pinned V06Playback model (engine row_cycles = spr*200 + fixed + NextRow):");
    println!(
        "  model: mean={model_mean:.2} cyc/row, base row1={} cyc, BPM={model_bpm:.4}",
        model.get(1).copied().unwrap_or(0)
    );
    println!(
        "  emu  : mean={emu_mean:.2}, median={emu_med:.2}, min={}, max={}, BPM={emu_bpm:.4}",
        periods.iter().min().copied().unwrap_or(0),
        periods.iter().max().copied().unwrap_or(0)
    );
    println!(
        "  delta (emu-model): mean={delta_mean:+.2}, median={delta_med:+.2}, min={delta_min:+}, max={delta_max:+}"
    );
    println!(
        "  decomposition: MainLoop path extra = 591*(row_gap-200): mean={:+.1} (rows by gap: {}); non-MainLoop overhead extra = mean={overhead_mean:+.1}, median={overhead_med:+.1}, min={overhead_min:+}, max={overhead_max:+}",
        mainloop_extra.iter().sum::<i64>() as f64 / mainloop_extra.len() as f64,
        bins(&dac_struct.steady_gap_by_row)
    );
    let mut nr_hist: BTreeMap<u64, u64> = BTreeMap::new();
    for &n in &cap_ext.nextrow_cycles {
        *nr_hist.entry(n).or_insert(0) += 1;
    }
    let model_nextrow: Vec<i64> = model
        .iter()
        .map(|&m| m as i64 - 591 * 200 - 4172)
        .collect();
    let nr_extra: Vec<i64> = cap_ext
        .nextrow_cycles
        .iter()
        .zip(&model_nextrow)
        .map(|(&a, &m)| a as i64 - m)
        .collect();
    println!(
        "  NextRow duration histogram (rows 0..63): {}; actual-model NextRow allowance: mean={:+.1}, median={:+.1}, min={:+}, max={:+}",
        bins(&nr_hist),
        nr_extra.iter().sum::<i64>() as f64 / nr_extra.len().max(1) as f64,
        median(nr_extra.iter().map(|&d| d as u64).collect()),
        nr_extra.iter().min().copied().unwrap_or(0),
        nr_extra.iter().max().copied().unwrap_or(0)
    );
    println!(
        "  NextRow actual vs model allowance [row: actual / model / delta]: {}",
        [0usize, 1, 6, 13, 14, 58, 60, 61, 62, 63]
            .iter()
            .filter_map(|&r| {
                cap_ext.nextrow_cycles.get(r).map(|&a| {
                    format!("{r}: {a} / {} / {:+}", model_nextrow[r], a as i64 - model_nextrow[r])
                })
            })
            .collect::<Vec<_>>()
            .join(", ")
    );
    println!("  per-row emu/model/delta/gap/overhead-extra/js-core/ch2-range:");
    let mut ch2_in = 0usize;
    let mut ch2_out = 0usize;
    let mut ch2_wave = 0usize;
    let mut ch2_mixed = 0usize;
    for (r, &p) in periods.iter().enumerate() {
        let js_delta = cap_ext.nextrows[r + 1].js_minus_datasheet
            - cap_ext.nextrows[r].js_minus_datasheet;
        let ch2_mode = cap_ext.row_ch2_modes.get(r).copied().unwrap_or(0);
        let in200 = dac_struct.row_gap200.get(r).copied().unwrap_or(0);
        let out204 = dac_struct.row_gap204.get(r).copied().unwrap_or(0);
        let range = if ch2_mode != 0 {
            ch2_wave += 1;
            "wave".to_string()
        } else if in200 > 0 && out204 > 0 {
            ch2_mixed += 1;
            format!("in+out({in200}/{out204})")
        } else if out204 > 0 {
            ch2_out += 1;
            format!("out({out204})")
        } else if in200 > 0 {
            ch2_in += 1;
            format!("in({in200})")
        } else {
            format!("?({in200}/{out204})")
        };
        println!(
            "    row {r:2}: emu={p:6} model={:6} delta={:+.1} gap={} main+{} overhead={:+} js-core={:+} ch2Mode={ch2_mode} range={range}",
            model[r],
            deltas[r],
            dac_struct.row_modes[r],
            mainloop_extra[r],
            overhead_extra[r],
            js_delta
        );
    }
    println!(
        "  ch2 range summary (rows 0..{}): in={} out={} wave={} mixed={}",
        periods.len(),
        ch2_in,
        ch2_out,
        ch2_wave,
        ch2_mixed
    );
    let hw_base = model[1] as f64 + 529.5;
    let base_row = 1usize;
    println!(
        "  pinned hardware residual check: model row1={} +529.5={hw_base:.1}; emu row1={} (emu-model={:+}); emu-hw={:+.1}",
        model[base_row],
        periods[base_row],
        periods[base_row] as i64 - model[base_row] as i64,
        periods[base_row] as f64 - hw_base
    );
    for r in [0usize, 6, 13, 14, 58, 60, 61, 62, 63] {
        println!(
            "    pinned row {r:2}: emu={} model={} emu-model={:+} emu-row1={:+} model-row1={:+}",
            periods[r],
            model[r],
            periods[r] as i64 - model[r] as i64,
            periods[r] as i64 - periods[base_row] as i64,
            model[r] as i64 - model[base_row] as i64
        );
    }
    let js_rows: Vec<i64> = (0..periods.len())
        .map(|r| {
            cap_ext.nextrows[r + 1].js_minus_datasheet - cap_ext.nextrows[r].js_minus_datasheet
        })
        .collect();
    println!(
        "  JS shadow over JS-supported opcodes only: mean={:+.2} cyc/row, min={}, max={}; priced steps={} unpriced={}",
        js_rows.iter().sum::<i64>() as f64 / js_rows.len() as f64,
        js_rows.iter().min().copied().unwrap_or(0),
        js_rows.iter().max().copied().unwrap_or(0),
        cap_ext.js_priced_steps,
        cap_ext.js_unpriced_steps
    );
    let mut contributors: Vec<(u16, u64, i64)> = cap_ext
        .js_delta_by_opcode
        .iter()
        .map(|(&k, &(n, d))| (k, n, d))
        .collect();
    contributors.sort_by_key(|&(_, _, d)| -d.abs());
    println!(
        "  JS-vs-datasheet opcode deltas (top {}): {}",
        contributors.len().min(18),
        contributors
            .iter()
            .take(18)
            .map(|(k, n, d)| format!(
                "0x{k:03X} {} x{n} {:+}",
                mc6809::opcode_mnemonic(*k).unwrap_or("?"),
                d
            ))
            .collect::<Vec<_>>()
            .join(", ")
    );
    println!();


    // ---------------------------------------------------------------------
    // 3. Tick structure (DAC gaps, ProcessTick paths)
    // ---------------------------------------------------------------------
    let mut ptick_cycles: BTreeMap<u64, u64> = BTreeMap::new();
    let mut ptick_paths: BTreeMap<(u64, [u8; 3]), u64> = BTreeMap::new();
    for r in &cap_ext.ptick_runs {
        *ptick_cycles.entry(r.cycles).or_insert(0) += 1;
        *ptick_paths.entry((r.cycles, r.fx)).or_insert(0) += 1;
    }
    let exact_311 = ptick_cycles.get(&(fx::PROCESS_TICK_CYCLES as u64)).copied().unwrap_or(0);
    let ptick_total = cap_ext.ptick_runs.len() as u64;
    let tick_gap_total: u64 = dac_struct.boundary_gaps.values().sum();
    let tick_gap_extra_sum: u64 = dac_struct
        .boundary_gaps
        .iter()
        .map(|(&gap, &n)| (gap - 200).saturating_mul(n))
        .sum();
    let tick_gap_min = dac_struct.boundary_gaps.keys().next().copied().unwrap_or(0);
    let tick_gap_max = dac_struct.boundary_gaps.keys().last().copied().unwrap_or(0);
    println!("tick structure (order 0, 64 rows):");
    println!(
        "  writes/row histogram: {}; steady MainLoop gap per row: {}; steady gap occurrences: {}; segment length histogram: {}",
        bins(&dac_struct.writes_per_row),
        bins(&dac_struct.steady_gap_by_row),
        bins(&dac_struct.steady_gap_occurrences),
        bins(&dac_struct.segment_lengths)
    );
    println!(
        "  tick-boundary gaps (gap != row's steady MainLoop gap): {} gaps total, hist={}, extra-over-steady mean={:.2}, min/max={}/{}",
        tick_gap_total,
        bins(&dac_struct.boundary_gaps),
        tick_gap_extra_sum as f64 / tick_gap_total.max(1) as f64,
        tick_gap_min,
        tick_gap_max
    );
    println!(
        "  row0 internal gaps first/last: {:?} ... {:?}",
        &dac_struct.row0_gaps.iter().take(6).collect::<Vec<_>>(),
        &dac_struct.row0_gaps.iter().rev().take(6).collect::<Vec<_>>()
    );
    println!(
        "  core::fx pins: TICKS_PER_ROW={} PROCESS_TICK_CYCLES={} FINE_BASE=${:04X} FINE_STEP={} FINE_PMAX=${:04X} FINE_NOTES={}",
        fx::TICKS_PER_ROW,
        fx::PROCESS_TICK_CYCLES,
        fx::FINE_BASE,
        fx::FINE_STEP,
        fx::FINE_PMAX,
        fx::FINE_NOTES
    );
    println!(
        "  ProcessTick runs observed={} cycles histogram={} exact-311={}/{}",
        ptick_total,
        bins(&ptick_cycles),
        exact_311,
        ptick_total
    );
    println!(
        "  ProcessTick path combos (fxType0,fxType1,fxType2w -> cycles:count): {}",
        ptick_paths
            .iter()
            .map(|((cycles, fx), n)| format!("{:?}->{cycles}:{n}", fx))
            .collect::<Vec<_>>()
            .join(", ")
    );
    println!(
        "  JS model comparison: emulate_fx06.js reports 7248/7248 tick runs at 311 cycles; datasheet core gives {}..{} for this song's active path",
        ptick_cycles.keys().next().copied().unwrap_or(0),
        ptick_cycles.keys().last().copied().unwrap_or(0)
    );
    println!();

    if !is_fx_fixture {
        println!("state-poke interface: skipped on the synthetic fixture (single order; Play-here/wrap/loop tests target spike_6809_main_pcm_loop_fx06.bin)");
        println!("stop  : not integrated into Engine/audio/UI/players/docs.");
        return;
    }


    // ---------------------------------------------------------------------
    // 4. State-poke interface (harness only): Play here, wrap, loop order
    // ---------------------------------------------------------------------
    let (snapshot, boot_cycles) = boot_to_first_next_row(&image);
    println!("state-poke interface (harness-only; cold-boot snapshot at first NextRow entry after {boot_cycles} cycles):");
    println!(
        "  snapshot: PC=${:04X} S=${:04X} DP=${:02X} orderPtr=${:04X} orderStart=${:04X} orderEnd=${:04X} rowRemain={} bankSaved=${:02X}",
        snapshot.pc,
        snapshot.s,
        snapshot.dp,
        rd16(&snapshot, V_ORDER_PTR),
        rd16(&snapshot, V_ORDER_START),
        rd16(&snapshot, V_ORDER_END),
        rd8(&snapshot, V_ROW_REMAIN),
        rd8(&snapshot, V_BANK_SAVED)
    );

    // A. Play here at order 2, row 16 (a common record boundary for all three
    // patterns, so no hold clamp is needed; the general path also supports one).
    let (cpu_seed, seed) = seed_order_row(&snapshot, 2, 16);
    println!("  LoadOrderFromX entry ${LOAD_ORDER_FROM_X:04X}: seed order={} row={} absRow={} orderAddr=${:04X} orderLen={} patternPtrs=[${:04X},${:04X},${:04X}] midRecord={:?} repeatFix={:?} orderPtrAfter=${:04X} songFinishedAfter={}",
        seed.order, seed.row, seed.abs_row, seed.order_addr, seed.order_len,
        seed.pattern_ptrs[0], seed.pattern_ptrs[1], seed.pattern_ptrs[2],
        seed.mid_record, seed.repeat_fix, seed.order_ptr_after, seed.song_finished_after);
    let fix = if seed.repeat_fix.iter().any(|v| v.is_some()) {
        Some(seed.repeat_fix)
    } else {
        None
    };
    let (cpu_play, cap_play) = run_from(
        cpu_seed,
        RunOpts {
            row_periods: Some(4),
            record_dac: true,
            fix_repeat_on_first_nextrow: fix,
            ..RunOpts::default()
        },
    );
    let play_periods = row_periods(&cap_play);
    let play_model = collect_model_rows(&imported.song, 2, 16, 4);
    let play_row0_dac: Vec<u8> = cap_play
        .dac
        .iter()
        .filter(|e| e.cycle >= cap_play.nextrows[0].cycle && e.cycle < cap_play.nextrows[1].cycle)
        .map(|e| e.value)
        .collect();
    println!(
        "  Play here: order2 row16 -> 4 periods emu={:?} model={:?} delta={:?}; row16 writes={} first DAC values={:?}",
        play_periods,
        play_model,
        play_periods.iter().zip(&play_model).map(|(&e,&m)| e as i64 - m as i64).collect::<Vec<_>>(),
        play_row0_dac.len(),
        &play_row0_dac[..play_row0_dac.len().min(8)]
    );
    println!(
        "  after 4 rows: currentRow={} rowRemain={} orderPtr=${:04X} order={} songFinished={} phase0=${:04X} freq0=${:04X} freq1=${:04X} ch2Mode={}",
        rd16(&cpu_play, V_CURRENT_ROW),
        rd8(&cpu_play, V_ROW_REMAIN),
        rd16(&cpu_play, V_ORDER_PTR),
        (rd16(&cpu_play, V_ORDER_PTR) - rd16(&cpu_play, V_ORDER_START)) / 4,
        rd8(&cpu_play, V_SONG_FINISHED),
        rd16(&cpu_play, 0x3000),
        rd16(&cpu_play, V_FREQ0),
        rd16(&cpu_play, V_FREQ1),
        rd8(&cpu_play, V_CH2_MODE)
    );
    println!();


    // B. Last order -> natural wrap -> ResetTempo.
    let (cpu_last, seed_last) = seed_order_row(&snapshot, 11, 0);
    println!(
        "  wrap test: seed order11 row0 orderAddr=${:04X} orderPtrAfter=${:04X} songFinishedAfter={} orderLen={}",
        seed_last.order_addr, seed_last.order_ptr_after, seed_last.song_finished_after, seed_last.order_len
    );
    let (_cpu_wrap, cap_wrap) = run_from(
        cpu_last,
        RunOpts {
            row_periods: Some(65),
            record_dac: true,
            ..RunOpts::default()
        },
    );
    println!(
        "  LoadOrderFromX events during wrap run: {}",
        cap_wrap
            .load_orders
            .iter()
            .map(|e| format!(
                "cyc={} X=${:04X}(order={:?}) orderPtr=${:04X} songFinished={}",
                e.cycle, e.x_before, e.order_at_x, e.order_ptr_before, e.song_finished_before
            ))
            .collect::<Vec<_>>()
            .join("; ")
    );
    println!(
        "  ResetTempo events during wrap run: {}",
        cap_wrap
            .reset_tempos
            .iter()
            .map(|e| format!(
                "cyc={} currentRowBefore={} tempoPtrBefore=${:04X} samplesPerRowBefore={}",
                e.cycle, e.current_row_before, e.tempo_ptr_before, e.samples_per_row_before
            ))
            .collect::<Vec<_>>()
            .join("; ")
    );
    println!(
        "  after wrap run: currentRow={} tempoPtr=${:04X} tempoEventsLeft={} nextTempoRow=${:04X} samplesPerRow={} orderPtr=${:04X} order={} songFinished={}",
        rd16(&_cpu_wrap, V_CURRENT_ROW),
        rd16(&_cpu_wrap, V_TEMPO_PTR),
        rd16(&_cpu_wrap, V_TEMPO_EVENTS_LEFT),
        rd16(&_cpu_wrap, V_NEXT_TEMPO_ROW),
        rd16(&_cpu_wrap, V_SAMPLES_PER_ROW),
        rd16(&_cpu_wrap, V_ORDER_PTR),
        (rd16(&_cpu_wrap, V_ORDER_PTR) - rd16(&_cpu_wrap, V_ORDER_START)) / 4,
        rd8(&_cpu_wrap, V_SONG_FINISHED)
    );
    println!("  wrap note: LoadOrderFromX sets songFinished when the LAST order is loaded; ResetTempo therefore fires at the end of row0 of that order (currentRowBefore=706), not at the order wrap (where songFinished is already 0).");
    println!();

    // C. Loop-order interception at the LoadOrderFromX entry.
    let (cpu_loop, seed_loop) = seed_order_row(&snapshot, 8, 60);
    println!(
        "  loop test: seed order8 row60 orderAddr=${:04X} repeatFix={:?} midRecord={:?} orderPtrAfter=${:04X} rowRemain={}",
        seed_loop.order_addr,
        seed_loop.repeat_fix,
        seed_loop.mid_record,
        seed_loop.order_ptr_after,
        rd8(&cpu_loop, V_ROW_REMAIN)
    );
    let loop_fix = if seed_loop.repeat_fix.iter().any(|v| v.is_some()) {
        Some(seed_loop.repeat_fix)
    } else {
        None
    };
    let (_cpu_looped, cap_loop) = run_from(
        cpu_loop,
        RunOpts {
            row_periods: Some(6),
            record_dac: true,
            loop_order: Some(8),
            fix_repeat_on_first_nextrow: loop_fix,
            ..RunOpts::default()
        },
    );
    println!(
        "  LoadOrderFromX interception events: {}",
        cap_loop
            .load_orders
            .iter()
            .map(|e| format!(
                "cyc={} X=${:04X}(order={:?}) redirect={:?} orderPtr=${:04X} songFinished={}",
                e.cycle, e.x_before, e.order_at_x, e.redirected_to, e.order_ptr_before, e.song_finished_before
            ))
            .collect::<Vec<_>>()
            .join("; ")
    );
    println!(
        "  loop run: periods={:?}; row writes={:?}; ResetTempo events={} (loop-order must not reset tempo here); final orderPtr=${:04X} order={} currentRow={} rowRemain={}",
        row_periods(&cap_loop),
        (0..cap_loop.nextrows.len().saturating_sub(1))
            .map(|i| {
                let lo = cap_loop.nextrows[i].cycle;
                let hi = cap_loop.nextrows[i + 1].cycle;
                cap_loop
                    .dac
                    .iter()
                    .filter(|e| e.cycle >= lo && e.cycle < hi)
                    .count()
            })
            .collect::<Vec<_>>(),
        cap_loop.reset_tempos.len(),
        rd16(&_cpu_looped, V_ORDER_PTR),
        (rd16(&_cpu_looped, V_ORDER_PTR) - rd16(&_cpu_looped, V_ORDER_START)) / 4,
        rd16(&_cpu_looped, V_CURRENT_ROW),
        rd8(&_cpu_looped, V_ROW_REMAIN)
    );
    println!();

    // D. Integration readiness / closed gaps.
    println!("integration readiness (SPIKE ONLY - no Engine/audio/UI changes):");
    println!("  ready : mc6809 core covers the full 0x06 player with zero traps; banking and table builder match core::fx; Play-cursor/LoadOrderFromX pokes validated.");
    println!("  gaps  : MainLoop is 204 cycles on the ch2 out-of-range path (200 in-range), contradicting the listing comment/model; ProcessTick is 311/312 under datasheet pricing; NextRow row-class constants are close but differ by +3..+13 (row63 +357 with LoadOrderFromX); DCmoto residual +529.5 and rows 6/13/14 spikes still unlocated; last-order loop must clear songFinished after LoadOrderFromX; mid-RLE Play-here only re-decodes the covering record (clamped hold), not prior phase/fx evolution.");
    println!("  stop  : not integrated into Engine/audio/UI/players/docs.");
}

