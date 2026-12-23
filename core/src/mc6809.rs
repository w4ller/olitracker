//! Std-only Motorola 6809 CPU core for the player-emulation spike.
//!
//! Scope: a flat 64 KiB RAM, exact per-instruction cycle counts from the
//! MC6809E datasheet, and a per-step write trace so a harness can snoop DAC
//! writes (`$A7CD`/`$A7CF`) with cycle timestamps. It is deliberately **not**
//! wired into [`crate::engine`], the audio callback or the UI.
//!
//! Implemented instruction set: the full official 6809 set used by the
//! olitracker players (loads/stores, 8/16-bit ALU, compares, shifts/rotates,
//! RMW, LEA, branches/BSR/JSR/RTS, stack push/pull, TFR/EXG, MUL, SEX, DAA,
//! ABX, ORCC/ANDCC, NOP). Page-2/page-3 prefixes are decoded and priced. The
//! interrupt/software-interrupt group (`SYNC`, `RTI`, `CWAI`, `SWI`, `SWI2`,
//! `SWI3`) and every undefined opcode trap loudly instead of being ignored.
//! The polled players mask IRQ/FIRQ and never execute those instructions.

use std::fmt;

/// Flat address-space size (64 KiB).
pub const RAM_SIZE: usize = 0x10000;

/// Condition-code bits (CC).
pub const CC_C: u8 = 0x01;
pub const CC_V: u8 = 0x02;
pub const CC_Z: u8 = 0x04;
pub const CC_N: u8 = 0x08;
pub const CC_I: u8 = 0x10;
pub const CC_H: u8 = 0x20;
pub const CC_F: u8 = 0x40;
pub const CC_E: u8 = 0x80;

/// Thomson DAC data/control registers snooped by the spike harness.
pub const DAC_DATA: u16 = 0xA7CD;
pub const DAC_CTRL: u16 = 0xA7CF;

/// MO6/TO8 bank page register for the `$6000..=$9FFF` window.
pub const BANK_REG: u16 = 0xA7E5;
/// MO6/TO8 bank gate register (bit 4 enables writes to [`BANK_REG`]).
pub const BANK_ENABLE_REG: u16 = 0xA7E7;
/// Physical RAM page stride referenced by the bank window.
pub const BANK_PAGE_STRIDE: usize = 0x4000;
/// Number of pages selected by `$A7E5` (its low three bits).
pub const BANK_PAGE_COUNT: usize = 8;
/// `$A7E7` bit 4: lets a write to `$A7E5` land.
pub const BANK_ENABLE_BIT: u8 = 0x10;
/// Banked window in the CPU address space.
pub const BANK_WINDOW_LO: u16 = 0x6000;
pub const BANK_WINDOW_HI: u16 = 0x9FFF;
/// What the model returns for a read of the write-only `$A7E7` register.
/// Real hardware returns video timing; the value only matters for code that
/// reads the register, which the fx06 player deliberately never does.
pub const BANK_READ_FAKE: u8 = 0x5A;

/// Physical 8-page RAM backing the `$6000..=$9FFF` banked window.
///
/// The mapping follows MAME's `mo6_map` wiring used by `emulate_fx06.js`:
///
/// - `$6000..=$7FFF` -> `page * $4000 + $2000 + (addr - $6000)`
/// - `$8000..=$9FFF` -> `page * $4000 +          (addr - $8000)`
///
/// So the upper 8 KiB window is the second half of the physical page and the
/// lower 8 KiB window is the first half: a contiguous run at `$8000..$97FF`
/// is physically contiguous, and the two halves never alias each other.
///
/// `$A7E5` reads back the live page; a write lands only while `$A7E7` bit 4 is
/// set (masked to 3 bits). `$A7E7` is write-only and reads as
/// [`BANK_READ_FAKE`] in this model. Register writes do not echo into RAM.
/// The window itself is plain read/write RAM and every access resolves through
/// the page selected at that instant.
#[derive(Clone, Debug)]
pub struct BankedRam {
    pub pages: Vec<u8>,
    pub page: u8,
    pub write_enable: bool,
    pub read_fake: u8,
    pub page_writes: u64,
    pub writes_ignored: u64,
    pub window_reads: std::cell::Cell<u64>,
    pub window_writes: u64,
}

impl BankedRam {
    pub fn new(page: u8, write_enable: bool, read_fake: u8) -> Self {
        BankedRam {
            pages: vec![0; BANK_PAGE_STRIDE * BANK_PAGE_COUNT],
            page: page & (BANK_PAGE_COUNT as u8 - 1),
            write_enable,
            read_fake,
            page_writes: 0,
            writes_ignored: 0,
            window_reads: std::cell::Cell::new(0),
            window_writes: 0,
        }
    }

    /// Physical index inside `pages` for a CPU address in the banked window.
    pub fn window_phys(&self, addr: u16) -> usize {
        let off = (addr - BANK_WINDOW_LO) as usize;
        let base = self.page as usize * BANK_PAGE_STRIDE;
        if off < 0x2000 {
            base + 0x2000 + off
        } else {
            base + (off - 0x2000)
        }
    }

    /// Read a byte from physical page-offset space (diagnostics only).
    pub fn read_phys(&self, page: u8, offset: usize) -> u8 {
        self.pages[(page as usize & (BANK_PAGE_COUNT - 1)) * BANK_PAGE_STRIDE + offset]
    }

    /// Slice for one physical page (diagnostics only).
    pub fn physical_page(&self, page: u8) -> &[u8] {
        let base = (page as usize & (BANK_PAGE_COUNT - 1)) * BANK_PAGE_STRIDE;
        &self.pages[base..base + BANK_PAGE_STRIDE]
    }
}

/// One memory write performed by the last executed instruction.
///
/// `cycle` is the CPU cycle count after the instruction completed; for a store
/// to the DAC this is the timestamp used for cadence measurement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemWrite {
    pub cycle: u64,
    pub pc: u16,
    pub addr: u16,
    pub value: u8,
}

/// Loud trap for an opcode/indexed/TFR form this core does not implement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trap {
    IllegalOpcode { pc: u16, opcode: u16 },
    UnsupportedInstruction { pc: u16, opcode: u16, mnemonic: &'static str },
    InvalidIndexedPostbyte { pc: u16, postbyte: u8 },
    InvalidTfrPostbyte { pc: u16, postbyte: u8, exg: bool },
}

impl fmt::Display for Trap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Trap::IllegalOpcode { pc, opcode } => {
                write!(f, "illegal opcode 0x{opcode:03X} at PC=0x{pc:04X}")
            }
            Trap::UnsupportedInstruction { pc, opcode, mnemonic } => {
                write!(f, "unsupported instruction {mnemonic} (opcode 0x{opcode:03X}) at PC=0x{pc:04X}")
            }
            Trap::InvalidIndexedPostbyte { pc, postbyte } => {
                write!(f, "invalid indexed postbyte 0x{postbyte:02X} at PC=0x{pc:04X}")
            }
            Trap::InvalidTfrPostbyte { pc, postbyte, exg } => {
                let op = if *exg { "EXG" } else { "TFR" };
                write!(f, "invalid {op} postbyte 0x{postbyte:02X} at PC=0x{pc:04X}")
            }
        }
    }
}

impl std::error::Error for Trap {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Inherent,
    Immediate,
    Direct,
    Indexed,
    Extended,
    Relative8,
    Relative16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reg8 {
    A,
    B,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reg16 {
    D,
    X,
    Y,
    U,
    S,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RmwKind {
    Neg,
    Com,
    Lsr,
    Ror,
    Asr,
    Asl,
    Rol,
    Dec,
    Inc,
    Tst,
    Clr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RmwTarget {
    Mem,
    AccA,
    AccB,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BranchCond {
    Always,
    Never,
    Hi,
    Ls,
    Cc,
    Cs,
    Ne,
    Eq,
    Vc,
    Vs,
    Pl,
    Mi,
    Ge,
    Lt,
    Gt,
    Le,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Rmw8(RmwKind, RmwTarget),
    Sub8(Reg8),
    Cmp8(Reg8),
    Sbc8(Reg8),
    And8(Reg8),
    Bit8(Reg8),
    Ld8(Reg8),
    St8(Reg8),
    Eor8(Reg8),
    Adc8(Reg8),
    Or8(Reg8),
    Add8(Reg8),
    Sub16(Reg16),
    Add16(Reg16),
    Cmp16(Reg16),
    Ld16(Reg16),
    St16(Reg16),
    Lea(Reg16),
    Jmp,
    Jsr,
    Bsr,
    Lbsr,
    Rts,
    Abx,
    Mul,
    Sex,
    Daa,
    Nop,
    Branch8(BranchCond),
    Branch16(BranchCond),
    Lbranch,
    Orcc,
    Andcc,
    PushS,
    PullS,
    PushU,
    PullU,
    Tfr,
    Exg,
}

#[derive(Clone, Copy)]
struct OpcodeSpec {
    key: u16,
    mnemonic: &'static str,
    mode: Mode,
    cycles: u8,
    op: Op,
}

/// Official instructions intentionally left unimplemented (interrupt group).
const UNSUPPORTED: &[(u16, &str)] = &[
    (0x0013, "SYNC"),
    (0x003B, "RTI"),
    (0x003C, "CWAI"),
    (0x003F, "SWI"),
    (0x013F, "SWI2"),
    (0x023F, "SWI3"),
];

use BranchCond::*;
use Mode::*;
use Op::*;
use Reg16::*;
use Reg8::*;
use RmwKind::*;
use RmwTarget::*;

macro_rules! spec {
    ($key:expr, $mnemonic:literal, $mode:ident, $cycles:expr, $op:expr) => {
        OpcodeSpec {
            key: $key,
            mnemonic: $mnemonic,
            mode: $mode,
            cycles: $cycles,
            op: $op,
        }
    };
}

/// Every implemented opcode, sorted by key. Page-1 keys are `0x00..=0xFF`,
/// page-2 keys are `0x100 | opcode`, page-3 keys are `0x200 | opcode`.
const OPCODES: &[OpcodeSpec] = &[
    spec!(0x00, "NEG", Direct, 6, Rmw8(Neg, Mem)),
    spec!(0x03, "COM", Direct, 6, Rmw8(Com, Mem)),
    spec!(0x04, "LSR", Direct, 6, Rmw8(Lsr, Mem)),
    spec!(0x06, "ROR", Direct, 6, Rmw8(Ror, Mem)),
    spec!(0x07, "ASR", Direct, 6, Rmw8(Asr, Mem)),
    spec!(0x08, "ASL", Direct, 6, Rmw8(Asl, Mem)),
    spec!(0x09, "ROL", Direct, 6, Rmw8(Rol, Mem)),
    spec!(0x0A, "DEC", Direct, 6, Rmw8(Dec, Mem)),
    spec!(0x0C, "INC", Direct, 6, Rmw8(Inc, Mem)),
    spec!(0x0D, "TST", Direct, 6, Rmw8(Tst, Mem)),
    spec!(0x0E, "JMP", Direct, 3, Jmp),
    spec!(0x0F, "CLR", Direct, 6, Rmw8(Clr, Mem)),
    spec!(0x12, "NOP", Inherent, 2, Nop),
    spec!(0x16, "LBRA", Relative16, 5, Lbranch),
    spec!(0x17, "LBSR", Relative16, 9, Lbsr),
    spec!(0x19, "DAA", Inherent, 2, Daa),
    spec!(0x1A, "ORCC", Immediate, 3, Orcc),
    spec!(0x1C, "ANDCC", Immediate, 3, Andcc),
    spec!(0x1D, "SEX", Inherent, 2, Sex),
    spec!(0x1E, "EXG", Inherent, 8, Exg),
    spec!(0x1F, "TFR", Inherent, 6, Tfr),
    spec!(0x20, "BRA", Relative8, 3, Branch8(Always)),
    spec!(0x21, "BRN", Relative8, 3, Branch8(Never)),
    spec!(0x22, "BHI", Relative8, 3, Branch8(Hi)),
    spec!(0x23, "BLS", Relative8, 3, Branch8(Ls)),
    spec!(0x24, "BCC", Relative8, 3, Branch8(Cc)),
    spec!(0x25, "BCS", Relative8, 3, Branch8(Cs)),
    spec!(0x26, "BNE", Relative8, 3, Branch8(Ne)),
    spec!(0x27, "BEQ", Relative8, 3, Branch8(Eq)),
    spec!(0x28, "BVC", Relative8, 3, Branch8(Vc)),
    spec!(0x29, "BVS", Relative8, 3, Branch8(Vs)),
    spec!(0x2A, "BPL", Relative8, 3, Branch8(Pl)),
    spec!(0x2B, "BMI", Relative8, 3, Branch8(Mi)),
    spec!(0x2C, "BGE", Relative8, 3, Branch8(Ge)),
    spec!(0x2D, "BLT", Relative8, 3, Branch8(Lt)),
    spec!(0x2E, "BGT", Relative8, 3, Branch8(Gt)),
    spec!(0x2F, "BLE", Relative8, 3, Branch8(Le)),
    spec!(0x30, "LEAX", Indexed, 4, Lea(X)),
    spec!(0x31, "LEAY", Indexed, 4, Lea(Y)),
    spec!(0x32, "LEAS", Indexed, 4, Lea(S)),
    spec!(0x33, "LEAU", Indexed, 4, Lea(U)),
    spec!(0x34, "PSHS", Inherent, 5, PushS),
    spec!(0x35, "PULS", Inherent, 5, PullS),
    spec!(0x36, "PSHU", Inherent, 5, PushU),
    spec!(0x37, "PULU", Inherent, 5, PullU),
    spec!(0x39, "RTS", Inherent, 5, Rts),
    spec!(0x3A, "ABX", Inherent, 3, Abx),
    spec!(0x3D, "MUL", Inherent, 11, Mul),
    spec!(0x40, "NEGA", Inherent, 2, Rmw8(Neg, AccA)),
    spec!(0x43, "COMA", Inherent, 2, Rmw8(Com, AccA)),
    spec!(0x44, "LSRA", Inherent, 2, Rmw8(Lsr, AccA)),
    spec!(0x46, "RORA", Inherent, 2, Rmw8(Ror, AccA)),
    spec!(0x47, "ASRA", Inherent, 2, Rmw8(Asr, AccA)),
    spec!(0x48, "ASLA", Inherent, 2, Rmw8(Asl, AccA)),
    spec!(0x49, "ROLA", Inherent, 2, Rmw8(Rol, AccA)),
    spec!(0x4A, "DECA", Inherent, 2, Rmw8(Dec, AccA)),
    spec!(0x4C, "INCA", Inherent, 2, Rmw8(Inc, AccA)),
    spec!(0x4D, "TSTA", Inherent, 2, Rmw8(Tst, AccA)),
    spec!(0x4F, "CLRA", Inherent, 2, Rmw8(Clr, AccA)),
    spec!(0x50, "NEGB", Inherent, 2, Rmw8(Neg, AccB)),
    spec!(0x53, "COMB", Inherent, 2, Rmw8(Com, AccB)),
    spec!(0x54, "LSRB", Inherent, 2, Rmw8(Lsr, AccB)),
    spec!(0x56, "RORB", Inherent, 2, Rmw8(Ror, AccB)),
    spec!(0x57, "ASRB", Inherent, 2, Rmw8(Asr, AccB)),
    spec!(0x58, "LSLB", Inherent, 2, Rmw8(Asl, AccB)),
    spec!(0x59, "ROLB", Inherent, 2, Rmw8(Rol, AccB)),
    spec!(0x5A, "DECB", Inherent, 2, Rmw8(Dec, AccB)),
    spec!(0x5C, "INCB", Inherent, 2, Rmw8(Inc, AccB)),
    spec!(0x5D, "TSTB", Inherent, 2, Rmw8(Tst, AccB)),
    spec!(0x5F, "CLRB", Inherent, 2, Rmw8(Clr, AccB)),
    spec!(0x60, "NEG", Indexed, 6, Rmw8(Neg, Mem)),
    spec!(0x63, "COM", Indexed, 6, Rmw8(Com, Mem)),
    spec!(0x64, "LSR", Indexed, 6, Rmw8(Lsr, Mem)),
    spec!(0x66, "ROR", Indexed, 6, Rmw8(Ror, Mem)),
    spec!(0x67, "ASR", Indexed, 6, Rmw8(Asr, Mem)),
    spec!(0x68, "ASL", Indexed, 6, Rmw8(Asl, Mem)),
    spec!(0x69, "ROL", Indexed, 6, Rmw8(Rol, Mem)),
    spec!(0x6A, "DEC", Indexed, 6, Rmw8(Dec, Mem)),
    spec!(0x6C, "INC", Indexed, 6, Rmw8(Inc, Mem)),
    spec!(0x6D, "TST", Indexed, 6, Rmw8(Tst, Mem)),
    spec!(0x6E, "JMP", Indexed, 3, Jmp),
    spec!(0x6F, "CLR", Indexed, 6, Rmw8(Clr, Mem)),
    spec!(0x70, "NEG", Extended, 7, Rmw8(Neg, Mem)),
    spec!(0x73, "COM", Extended, 7, Rmw8(Com, Mem)),
    spec!(0x74, "LSR", Extended, 7, Rmw8(Lsr, Mem)),
    spec!(0x76, "ROR", Extended, 7, Rmw8(Ror, Mem)),
    spec!(0x77, "ASR", Extended, 7, Rmw8(Asr, Mem)),
    spec!(0x78, "ASL", Extended, 7, Rmw8(Asl, Mem)),
    spec!(0x79, "ROL", Extended, 7, Rmw8(Rol, Mem)),
    spec!(0x7A, "DEC", Extended, 7, Rmw8(Dec, Mem)),
    spec!(0x7C, "INC", Extended, 7, Rmw8(Inc, Mem)),
    spec!(0x7D, "TST", Extended, 7, Rmw8(Tst, Mem)),
    spec!(0x7E, "JMP", Extended, 4, Jmp),
    spec!(0x7F, "CLR", Extended, 7, Rmw8(Clr, Mem)),
    spec!(0x80, "SUBA", Immediate, 2, Sub8(A)),
    spec!(0x81, "CMPA", Immediate, 2, Cmp8(A)),
    spec!(0x82, "SBCA", Immediate, 2, Sbc8(A)),
    spec!(0x83, "SUBD", Immediate, 4, Sub16(D)),
    spec!(0x84, "ANDA", Immediate, 2, And8(A)),
    spec!(0x85, "BITA", Immediate, 2, Bit8(A)),
    spec!(0x86, "LDA", Immediate, 2, Ld8(A)),
    spec!(0x88, "EORA", Immediate, 2, Eor8(A)),
    spec!(0x89, "ADCA", Immediate, 2, Adc8(A)),
    spec!(0x8A, "ORA", Immediate, 2, Or8(A)),
    spec!(0x8B, "ADDA", Immediate, 2, Add8(A)),
    spec!(0x8C, "CMPX", Immediate, 4, Cmp16(X)),
    spec!(0x8D, "BSR", Relative8, 7, Bsr),
    spec!(0x8E, "LDX", Immediate, 3, Ld16(X)),
    spec!(0x90, "SUBA", Direct, 4, Sub8(A)),
    spec!(0x91, "CMPA", Direct, 4, Cmp8(A)),
    spec!(0x92, "SBCA", Direct, 4, Sbc8(A)),
    spec!(0x93, "SUBD", Direct, 6, Sub16(D)),
    spec!(0x94, "ANDA", Direct, 4, And8(A)),
    spec!(0x95, "BITA", Direct, 4, Bit8(A)),
    spec!(0x96, "LDA", Direct, 4, Ld8(A)),
    spec!(0x97, "STA", Direct, 4, St8(A)),
    spec!(0x98, "EORA", Direct, 4, Eor8(A)),
    spec!(0x99, "ADCA", Direct, 4, Adc8(A)),
    spec!(0x9A, "ORA", Direct, 4, Or8(A)),
    spec!(0x9B, "ADDA", Direct, 4, Add8(A)),
    spec!(0x9C, "CMPX", Direct, 6, Cmp16(X)),
    spec!(0x9D, "JSR", Direct, 7, Jsr),
    spec!(0x9E, "LDX", Direct, 5, Ld16(X)),
    spec!(0x9F, "STX", Direct, 5, St16(X)),
    spec!(0xA0, "SUBA", Indexed, 4, Sub8(A)),
    spec!(0xA1, "CMPA", Indexed, 4, Cmp8(A)),
    spec!(0xA2, "SBCA", Indexed, 4, Sbc8(A)),
    spec!(0xA3, "SUBD", Indexed, 6, Sub16(D)),
    spec!(0xA4, "ANDA", Indexed, 4, And8(A)),
    spec!(0xA5, "BITA", Indexed, 4, Bit8(A)),
    spec!(0xA6, "LDA", Indexed, 4, Ld8(A)),
    spec!(0xA7, "STA", Indexed, 4, St8(A)),
    spec!(0xA8, "EORA", Indexed, 4, Eor8(A)),
    spec!(0xA9, "ADCA", Indexed, 4, Adc8(A)),
    spec!(0xAA, "ORA", Indexed, 4, Or8(A)),
    spec!(0xAB, "ADDA", Indexed, 4, Add8(A)),
    spec!(0xAC, "CMPX", Indexed, 6, Cmp16(X)),
    spec!(0xAD, "JSR", Indexed, 7, Jsr),
    spec!(0xAE, "LDX", Indexed, 5, Ld16(X)),
    spec!(0xAF, "STX", Indexed, 5, St16(X)),
    spec!(0xB0, "SUBA", Extended, 5, Sub8(A)),
    spec!(0xB1, "CMPA", Extended, 5, Cmp8(A)),
    spec!(0xB2, "SBCA", Extended, 5, Sbc8(A)),
    spec!(0xB3, "SUBD", Extended, 7, Sub16(D)),
    spec!(0xB4, "ANDA", Extended, 5, And8(A)),
    spec!(0xB5, "BITA", Extended, 5, Bit8(A)),
    spec!(0xB6, "LDA", Extended, 5, Ld8(A)),
    spec!(0xB7, "STA", Extended, 5, St8(A)),
    spec!(0xB8, "EORA", Extended, 5, Eor8(A)),
    spec!(0xB9, "ADCA", Extended, 5, Adc8(A)),
    spec!(0xBA, "ORA", Extended, 5, Or8(A)),
    spec!(0xBB, "ADDA", Extended, 5, Add8(A)),
    spec!(0xBC, "CMPX", Extended, 7, Cmp16(X)),
    spec!(0xBD, "JSR", Extended, 8, Jsr),
    spec!(0xBE, "LDX", Extended, 6, Ld16(X)),
    spec!(0xBF, "STX", Extended, 6, St16(X)),
    spec!(0xC0, "SUBB", Immediate, 2, Sub8(B)),
    spec!(0xC1, "CMPB", Immediate, 2, Cmp8(B)),
    spec!(0xC2, "SBCB", Immediate, 2, Sbc8(B)),
    spec!(0xC3, "ADDD", Immediate, 4, Add16(D)),
    spec!(0xC4, "ANDB", Immediate, 2, And8(B)),
    spec!(0xC5, "BITB", Immediate, 2, Bit8(B)),
    spec!(0xC6, "LDB", Immediate, 2, Ld8(B)),
    spec!(0xC8, "EORB", Immediate, 2, Eor8(B)),
    spec!(0xC9, "ADCB", Immediate, 2, Adc8(B)),
    spec!(0xCA, "ORB", Immediate, 2, Or8(B)),
    spec!(0xCB, "ADDB", Immediate, 2, Add8(B)),
    spec!(0xCC, "LDD", Immediate, 3, Ld16(D)),
    spec!(0xCE, "LDU", Immediate, 3, Ld16(U)),
    spec!(0xD0, "SUBB", Direct, 4, Sub8(B)),
    spec!(0xD1, "CMPB", Direct, 4, Cmp8(B)),
    spec!(0xD2, "SBCB", Direct, 4, Sbc8(B)),
    spec!(0xD3, "ADDD", Direct, 6, Add16(D)),
    spec!(0xD4, "ANDB", Direct, 4, And8(B)),
    spec!(0xD5, "BITB", Direct, 4, Bit8(B)),
    spec!(0xD6, "LDB", Direct, 4, Ld8(B)),
    spec!(0xD7, "STB", Direct, 4, St8(B)),
    spec!(0xD8, "EORB", Direct, 4, Eor8(B)),
    spec!(0xD9, "ADCB", Direct, 4, Adc8(B)),
    spec!(0xDA, "ORB", Direct, 4, Or8(B)),
    spec!(0xDB, "ADDB", Direct, 4, Add8(B)),
    spec!(0xDC, "LDD", Direct, 5, Ld16(D)),
    spec!(0xDD, "STD", Direct, 5, St16(D)),
    spec!(0xDE, "LDU", Direct, 5, Ld16(U)),
    spec!(0xDF, "STU", Direct, 5, St16(U)),
    spec!(0xE0, "SUBB", Indexed, 4, Sub8(B)),
    spec!(0xE1, "CMPB", Indexed, 4, Cmp8(B)),
    spec!(0xE2, "SBCB", Indexed, 4, Sbc8(B)),
    spec!(0xE3, "ADDD", Indexed, 6, Add16(D)),
    spec!(0xE4, "ANDB", Indexed, 4, And8(B)),
    spec!(0xE5, "BITB", Indexed, 4, Bit8(B)),
    spec!(0xE6, "LDB", Indexed, 4, Ld8(B)),
    spec!(0xE7, "STB", Indexed, 4, St8(B)),
    spec!(0xE8, "EORB", Indexed, 4, Eor8(B)),
    spec!(0xE9, "ADCB", Indexed, 4, Adc8(B)),
    spec!(0xEA, "ORB", Indexed, 4, Or8(B)),
    spec!(0xEB, "ADDB", Indexed, 4, Add8(B)),
    spec!(0xEC, "LDD", Indexed, 5, Ld16(D)),
    spec!(0xED, "STD", Indexed, 5, St16(D)),
    spec!(0xEE, "LDU", Indexed, 5, Ld16(U)),
    spec!(0xEF, "STU", Indexed, 5, St16(U)),
    spec!(0xF0, "SUBB", Extended, 5, Sub8(B)),
    spec!(0xF1, "CMPB", Extended, 5, Cmp8(B)),
    spec!(0xF2, "SBCB", Extended, 5, Sbc8(B)),
    spec!(0xF3, "ADDD", Extended, 7, Add16(D)),
    spec!(0xF4, "ANDB", Extended, 5, And8(B)),
    spec!(0xF5, "BITB", Extended, 5, Bit8(B)),
    spec!(0xF6, "LDB", Extended, 5, Ld8(B)),
    spec!(0xF7, "STB", Extended, 5, St8(B)),
    spec!(0xF8, "EORB", Extended, 5, Eor8(B)),
    spec!(0xF9, "ADCB", Extended, 5, Adc8(B)),
    spec!(0xFA, "ORB", Extended, 5, Or8(B)),
    spec!(0xFB, "ADDB", Extended, 5, Add8(B)),
    spec!(0xFC, "LDD", Extended, 6, Ld16(D)),
    spec!(0xFD, "STD", Extended, 6, St16(D)),
    spec!(0xFE, "LDU", Extended, 6, Ld16(U)),
    spec!(0xFF, "STU", Extended, 6, St16(U)),
    spec!(0x121, "LBRN", Relative16, 5, Branch16(Never)),
    spec!(0x122, "LBHI", Relative16, 5, Branch16(Hi)),
    spec!(0x123, "LBLS", Relative16, 5, Branch16(Ls)),
    spec!(0x124, "LBCC", Relative16, 5, Branch16(Cc)),
    spec!(0x125, "LBCS", Relative16, 5, Branch16(Cs)),
    spec!(0x126, "LBNE", Relative16, 5, Branch16(Ne)),
    spec!(0x127, "LBEQ", Relative16, 5, Branch16(Eq)),
    spec!(0x128, "LBVC", Relative16, 5, Branch16(Vc)),
    spec!(0x129, "LBVS", Relative16, 5, Branch16(Vs)),
    spec!(0x12A, "LBPL", Relative16, 5, Branch16(Pl)),
    spec!(0x12B, "LBMI", Relative16, 5, Branch16(Mi)),
    spec!(0x12C, "LBGE", Relative16, 5, Branch16(Ge)),
    spec!(0x12D, "LBLT", Relative16, 5, Branch16(Lt)),
    spec!(0x12E, "LBGT", Relative16, 5, Branch16(Gt)),
    spec!(0x12F, "LBLE", Relative16, 5, Branch16(Le)),
    spec!(0x183, "CMPD", Immediate, 5, Cmp16(D)),
    spec!(0x18C, "CMPY", Immediate, 5, Cmp16(Y)),
    spec!(0x18E, "LDY", Immediate, 4, Ld16(Y)),
    spec!(0x193, "CMPD", Direct, 7, Cmp16(D)),
    spec!(0x19C, "CMPY", Direct, 7, Cmp16(Y)),
    spec!(0x19E, "LDY", Direct, 6, Ld16(Y)),
    spec!(0x19F, "STY", Direct, 6, St16(Y)),
    spec!(0x1A3, "CMPD", Indexed, 7, Cmp16(D)),
    spec!(0x1AC, "CMPY", Indexed, 7, Cmp16(Y)),
    spec!(0x1AE, "LDY", Indexed, 6, Ld16(Y)),
    spec!(0x1AF, "STY", Indexed, 6, St16(Y)),
    spec!(0x1B3, "CMPD", Extended, 8, Cmp16(D)),
    spec!(0x1BC, "CMPY", Extended, 8, Cmp16(Y)),
    spec!(0x1BE, "LDY", Extended, 7, Ld16(Y)),
    spec!(0x1BF, "STY", Extended, 7, St16(Y)),
    spec!(0x1CE, "LDS", Immediate, 4, Ld16(S)),
    spec!(0x1DE, "LDS", Direct, 6, Ld16(S)),
    spec!(0x1DF, "STS", Direct, 6, St16(S)),
    spec!(0x1EE, "LDS", Indexed, 6, Ld16(S)),
    spec!(0x1EF, "STS", Indexed, 6, St16(S)),
    spec!(0x1FE, "LDS", Extended, 7, Ld16(S)),
    spec!(0x1FF, "STS", Extended, 7, St16(S)),
    spec!(0x283, "CMPU", Immediate, 5, Cmp16(U)),
    spec!(0x28C, "CMPS", Immediate, 5, Cmp16(S)),
    spec!(0x293, "CMPU", Direct, 7, Cmp16(U)),
    spec!(0x29C, "CMPS", Direct, 7, Cmp16(S)),
    spec!(0x2A3, "CMPU", Indexed, 7, Cmp16(U)),
    spec!(0x2AC, "CMPS", Indexed, 7, Cmp16(S)),
    spec!(0x2B3, "CMPU", Extended, 8, Cmp16(U)),
    spec!(0x2BC, "CMPS", Extended, 8, Cmp16(S)),
];

/// Public coverage list: every opcode key this core implements.
pub fn implemented_opcodes() -> Vec<(u16, &'static str)> {
    OPCODES.iter().map(|s| (s.key, s.mnemonic)).collect()
}

/// Public trap list: official but intentionally out-of-scope instructions.
pub fn unsupported_opcodes() -> &'static [(u16, &'static str)] {
    UNSUPPORTED
}

/// Mnemonic for an opcode key (`0x100|op` / `0x200|op` for pages 2/3).
pub fn opcode_mnemonic(key: u16) -> Option<&'static str> {
    lookup(key).map(|s| s.mnemonic)
}

fn lookup(key: u16) -> Option<&'static OpcodeSpec> {
    OPCODES.binary_search_by_key(&key, |s| s.key).ok().map(|i| &OPCODES[i])
}

/// Motorola 6809 CPU with flat 64 KiB RAM and a per-step write trace.
///
/// Flat mode is the default. Call [`Cpu::enable_banked_ram`] to put the
/// physical MO6/TO8 bank window over `$6000..=$9FFF`; code and data outside the
/// window keep using the flat 64 KiB array.
#[derive(Clone)]
pub struct Cpu {
    pub a: u8,
    pub b: u8,
    pub x: u16,
    pub y: u16,
    pub u: u16,
    pub s: u16,
    pub dp: u8,
    pub pc: u16,
    pub cc: u8,
    pub ram: Vec<u8>,
    pub cycles: u64,
    pub steps: u64,
    /// Last decoded opcode key: page 1 `0x00..=0xFF`, page 2 `0x100|op`,
    /// page 3 `0x200|op`.
    pub last_opcode: u16,
    /// Base datasheet cycle count of the last instruction, before indexed
    /// extras / long-branch-taken / push-pull bytes. Diagnostics only.
    pub last_base_cycles: u16,
    /// Indexed postbyte of the last instruction when it used indexed mode.
    /// Diagnostics only (used to compare pricing tables without changing the
    /// datasheet cycle model).
    pub last_indexed_postbyte: Option<u8>,
    /// Optional physical banked window (flat mode = `None`).
    pub bank: Option<BankedRam>,
    writes: Vec<MemWrite>,
    pending: Vec<(u16, u8)>,
}

impl Default for Cpu {
    fn default() -> Self {
        Self::new()
    }
}

impl Cpu {
    pub fn new() -> Self {
        Cpu {
            a: 0,
            b: 0,
            x: 0,
            y: 0,
            u: 0,
            s: 0,
            dp: 0,
            pc: 0,
            cc: 0,
            ram: vec![0; RAM_SIZE],
            cycles: 0,
            steps: 0,
            last_opcode: 0,
            last_base_cycles: 0,
            last_indexed_postbyte: None,
            bank: None,
            writes: Vec::new(),
            pending: Vec::new(),
        }
    }

    /// Enable the physical banked window at `$6000..=$9FFF`.
    ///
    /// `page` is the initial `$A7E5` value (0..7), `write_enable` the initial
    /// `$A7E7` bit-4 gate, and `read_fake` the byte a read of `$A7E7` returns.
    pub fn enable_banked_ram(&mut self, page: u8, write_enable: bool, read_fake: u8) {
        self.bank = Some(BankedRam::new(page, write_enable, read_fake));
    }

    pub fn bank(&self) -> Option<&BankedRam> {
        self.bank.as_ref()
    }

    pub fn bank_mut(&mut self) -> Option<&mut BankedRam> {
        self.bank.as_mut()
    }

    /// Copy `bytes` into RAM starting at `start` (wrapping at 64 KiB).
    pub fn load(&mut self, start: u16, bytes: &[u8]) {
        for (i, &b) in bytes.iter().enumerate() {
            let addr = start.wrapping_add(i as u16);
            self.ram[addr as usize] = b;
        }
    }

    pub fn read8(&self, addr: u16) -> u8 {
        if let Some(bank) = &self.bank {
            if addr == BANK_REG {
                return bank.page;
            }
            if addr == BANK_ENABLE_REG {
                return bank.read_fake;
            }
            if (BANK_WINDOW_LO..=BANK_WINDOW_HI).contains(&addr) {
                bank.window_reads.set(bank.window_reads.get() + 1);
                return bank.pages[bank.window_phys(addr)];
            }
        }
        self.ram[addr as usize]
    }

    pub fn read16(&self, addr: u16) -> u16 {
        ((self.read8(addr) as u16) << 8) | self.read8(addr.wrapping_add(1)) as u16
    }

    /// Writes performed by the most recently stepped instruction.
    pub fn writes(&self) -> &[MemWrite] {
        &self.writes
    }

    /// Execute one instruction, panicking loudly on any trap.
    pub fn step(&mut self) -> u32 {
        match self.try_step() {
            Ok(cycles) => cycles,
            Err(trap) => panic!("6809 trap: {trap}"),
        }
    }

    /// Execute one instruction, returning a [`Trap`] instead of panicking.
    pub fn try_step(&mut self) -> Result<u32, Trap> {
        self.writes.clear();
        self.pending.clear();
        let start_pc = self.pc;
        let first = self.fetch8();
        let key = if first == 0x10 || first == 0x11 {
            let op = self.fetch8() as u16;
            let page = if first == 0x10 { 0x100 } else { 0x200 };
            page | op
        } else {
            first as u16
        };
        self.last_opcode = key;
        let spec = match lookup(key) {
            Some(s) => *s,
            None => {
                if let Some((_, name)) = UNSUPPORTED.iter().find(|(k, _)| *k == key) {
                    return Err(Trap::UnsupportedInstruction {
                        pc: start_pc,
                        opcode: key,
                        mnemonic: name,
                    });
                }
                return Err(Trap::IllegalOpcode { pc: start_pc, opcode: key });
            }
        };
        self.last_base_cycles = spec.cycles as u16;
        self.last_indexed_postbyte = None;

        let mut extra = 0u32;
        let mut ea = None;
        let mut imm_addr = 0u16;
        let mut branch_offset = 0i32;

        match spec.mode {
            Inherent => {}
            Immediate => {
                imm_addr = self.pc;
                let width = if is_word_op(spec.op) { 2 } else { 1 };
                self.pc = self.pc.wrapping_add(width);
            }
            Direct => {
                let disp = self.fetch8();
                ea = Some(((self.dp as u16) << 8) | disp as u16);
            }
            Extended => ea = Some(self.fetch16()),
            Indexed => {
                let (addr, idx_extra) = self.resolve_indexed()?;
                ea = Some(addr);
                extra = idx_extra;
            }
            Relative8 => branch_offset = self.fetch8() as i8 as i32,
            Relative16 => branch_offset = self.fetch16() as i16 as i32,
        }

        let mut cycles = spec.cycles as u32 + extra;
        self.execute(spec, imm_addr, ea, branch_offset, &mut cycles)?;

        self.cycles += cycles as u64;
        for (addr, value) in self.pending.drain(..) {
            self.writes.push(MemWrite {
                cycle: self.cycles,
                pc: start_pc,
                addr,
                value,
            });
        }
        self.steps += 1;
        Ok(cycles)
    }

    fn fetch8(&mut self) -> u8 {
        let value = self.read8(self.pc);
        self.pc = self.pc.wrapping_add(1);
        value
    }

    fn fetch16(&mut self) -> u16 {
        let hi = self.fetch8() as u16;
        let lo = self.fetch8() as u16;
        (hi << 8) | lo
    }

    fn write8(&mut self, addr: u16, value: u8) {
        let mut handled = false;
        if let Some(bank) = self.bank.as_mut() {
            if addr == BANK_REG {
                if bank.write_enable {
                    bank.page = value & (BANK_PAGE_COUNT as u8 - 1);
                    bank.page_writes += 1;
                } else {
                    bank.writes_ignored += 1;
                }
                handled = true;
            } else if addr == BANK_ENABLE_REG {
                bank.write_enable = value & BANK_ENABLE_BIT != 0;
                handled = true;
            } else if (BANK_WINDOW_LO..=BANK_WINDOW_HI).contains(&addr) {
                let phys = bank.window_phys(addr);
                bank.pages[phys] = value;
                bank.window_writes += 1;
                handled = true;
            }
        }
        if !handled {
            self.ram[addr as usize] = value;
        }
        self.pending.push((addr, value));
    }

    fn write16(&mut self, addr: u16, value: u16) {
        self.write8(addr, (value >> 8) as u8);
        self.write8(addr.wrapping_add(1), value as u8);
    }

    fn push8(&mut self, addr: &mut u16, value: u8) {
        *addr = addr.wrapping_sub(1);
        self.write8(*addr, value);
    }

    fn push16(&mut self, addr: &mut u16, value: u16) {
        self.push8(addr, value as u8);
        self.push8(addr, (value >> 8) as u8);
    }

    fn pull8(&mut self, addr: &mut u16) -> u8 {
        let value = self.read8(*addr);
        *addr = addr.wrapping_add(1);
        value
    }

    fn pull16(&mut self, addr: &mut u16) -> u16 {
        let hi = self.pull8(addr) as u16;
        let lo = self.pull8(addr) as u16;
        (hi << 8) | lo
    }

    fn set_flag(&mut self, bit: u8, on: bool) {
        if on {
            self.cc |= bit;
        } else {
            self.cc &= !bit;
        }
    }

    fn set_nz8(&mut self, v: u8) {
        self.set_flag(CC_N, v & 0x80 != 0);
        self.set_flag(CC_Z, v == 0);
    }

    fn set_nzv8(&mut self, v: u8) {
        self.set_nz8(v);
        self.set_flag(CC_V, false);
    }

    fn set_nzv16(&mut self, v: u16) {
        self.set_flag(CC_N, v & 0x8000 != 0);
        self.set_flag(CC_Z, v == 0);
        self.set_flag(CC_V, false);
    }

    fn add8_flags(&mut self, a: u8, b: u8, carry: u8) -> u8 {
        let sum = a as u16 + b as u16 + carry as u16;
        let r = sum as u8;
        self.set_flag(CC_H, (a ^ b ^ r) & 0x10 != 0);
        self.set_flag(CC_N, r & 0x80 != 0);
        self.set_flag(CC_Z, r == 0);
        self.set_flag(CC_V, (!(a ^ b) & (a ^ r) & 0x80) != 0);
        self.set_flag(CC_C, sum > 0xFF);
        r
    }

    fn sub8_flags(&mut self, a: u8, b: u8, borrow: u8) -> u8 {
        let diff = a as i16 - b as i16 - borrow as i16;
        let r = diff as u8;
        self.set_flag(CC_H, (a ^ b ^ r) & 0x10 != 0);
        self.set_flag(CC_N, r & 0x80 != 0);
        self.set_flag(CC_Z, r == 0);
        self.set_flag(CC_V, ((a ^ b) & (a ^ r) & 0x80) != 0);
        self.set_flag(CC_C, diff < 0);
        r
    }

    fn add16_flags(&mut self, a: u16, b: u16) -> u16 {
        let sum = a as u32 + b as u32;
        let r = sum as u16;
        self.set_flag(CC_N, r & 0x8000 != 0);
        self.set_flag(CC_Z, r == 0);
        self.set_flag(CC_V, (!(a ^ b) & (a ^ r) & 0x8000) != 0);
        self.set_flag(CC_C, sum > 0xFFFF);
        r
    }

    fn sub16_flags(&mut self, a: u16, b: u16) -> u16 {
        let diff = a as i32 - b as i32;
        let r = diff as u16;
        self.set_flag(CC_N, r & 0x8000 != 0);
        self.set_flag(CC_Z, r == 0);
        self.set_flag(CC_V, ((a ^ b) & (a ^ r) & 0x8000) != 0);
        self.set_flag(CC_C, diff < 0);
        r
    }

    fn rmw8_flags(&mut self, kind: RmwKind, m: u8) -> u8 {
        match kind {
            Neg => {
                let r = 0u8.wrapping_sub(m);
                self.set_nz8(r);
                self.set_flag(CC_V, m == 0x80);
                self.set_flag(CC_C, m != 0);
                r
            }
            Com => {
                let r = !m;
                self.set_nz8(r);
                self.set_flag(CC_V, false);
                self.set_flag(CC_C, true);
                r
            }
            Lsr => {
                self.set_flag(CC_C, m & 1 != 0);
                let r = m >> 1;
                self.set_flag(CC_N, false);
                self.set_flag(CC_Z, r == 0);
                r
            }
            Ror => {
                let old_c = self.cc & CC_C != 0;
                self.set_flag(CC_C, m & 1 != 0);
                let r = (m >> 1) | if old_c { 0x80 } else { 0 };
                self.set_nz8(r);
                r
            }
            Asr => {
                self.set_flag(CC_C, m & 1 != 0);
                let r = ((m as i8) >> 1) as u8;
                self.set_nz8(r);
                r
            }
            Asl => {
                self.set_flag(CC_C, m & 0x80 != 0);
                let r = m << 1;
                self.set_flag(CC_N, r & 0x80 != 0);
                self.set_flag(CC_Z, r == 0);
                self.set_flag(CC_V, ((m & 0x40) != 0) != ((m & 0x80) != 0));
                r
            }
            Rol => {
                let old_c = self.cc & CC_C != 0;
                self.set_flag(CC_C, m & 0x80 != 0);
                let r = (m << 1) | if old_c { 1 } else { 0 };
                self.set_flag(CC_N, r & 0x80 != 0);
                self.set_flag(CC_Z, r == 0);
                self.set_flag(CC_V, ((m & 0x40) != 0) != ((m & 0x80) != 0));
                r
            }
            Dec => {
                let r = m.wrapping_sub(1);
                self.set_nz8(r);
                self.set_flag(CC_V, m == 0x80);
                r
            }
            Inc => {
                let r = m.wrapping_add(1);
                self.set_nz8(r);
                self.set_flag(CC_V, m == 0x7F);
                r
            }
            Tst => {
                self.set_nz8(m);
                self.set_flag(CC_V, false);
                m
            }
            Clr => {
                self.set_flag(CC_N, false);
                self.set_flag(CC_Z, true);
                self.set_flag(CC_V, false);
                self.set_flag(CC_C, false);
                0
            }
        }
    }

    fn get_reg8(&self, reg: Reg8) -> u8 {
        match reg {
            A => self.a,
            B => self.b,
        }
    }

    fn set_reg8(&mut self, reg: Reg8, value: u8) {
        match reg {
            A => self.a = value,
            B => self.b = value,
        }
    }

    fn get_reg16(&self, reg: Reg16) -> u16 {
        match reg {
            D => ((self.a as u16) << 8) | self.b as u16,
            X => self.x,
            Y => self.y,
            U => self.u,
            S => self.s,
        }
    }

    fn set_reg16(&mut self, reg: Reg16, value: u16) {
        match reg {
            D => {
                self.a = (value >> 8) as u8;
                self.b = value as u8;
            }
            X => self.x = value,
            Y => self.y = value,
            U => self.u = value,
            S => self.s = value,
        }
    }

    fn get_ireg(&self, idx: usize) -> u16 {
        match idx {
            0 => self.x,
            1 => self.y,
            2 => self.u,
            _ => self.s,
        }
    }

    fn set_ireg(&mut self, idx: usize, value: u16) {
        match idx {
            0 => self.x = value,
            1 => self.y = value,
            2 => self.u = value,
            _ => self.s = value,
        }
    }

    fn resolve_indexed(&mut self) -> Result<(u16, u32), Trap> {
        let post_addr = self.pc;
        let pb = self.fetch8();
        self.last_indexed_postbyte = Some(pb);
        let ireg = ((pb >> 5) & 3) as usize;
        let base = self.get_ireg(ireg);

        if pb & 0x80 == 0 {
            let off = if pb & 0x10 != 0 {
                (pb & 0x0F) as i16 - 16
            } else {
                (pb & 0x0F) as i16
            };
            return Ok((base.wrapping_add(off as u16), 1));
        }

        if pb == 0x9F {
            let ptr = self.fetch16();
            return Ok((self.read16(ptr), 5));
        }

        let indirect = pb & 0x10 != 0;
        let mode = pb & 0x0F;
        if indirect && (mode == 0x0 || mode == 0x2) {
            return Err(Trap::InvalidIndexedPostbyte { pc: post_addr, postbyte: pb });
        }

        let (addr, extra) = match mode {
            0x0 => {
                self.set_ireg(ireg, base.wrapping_add(1));
                (base, 2)
            }
            0x1 => {
                self.set_ireg(ireg, base.wrapping_add(2));
                (base, 3)
            }
            0x2 => {
                let next = base.wrapping_sub(1);
                self.set_ireg(ireg, next);
                (next, 2)
            }
            0x3 => {
                let next = base.wrapping_sub(2);
                self.set_ireg(ireg, next);
                (next, 3)
            }
            0x4 => (base, 0),
            0x5 => {
                let off = self.b as i8 as i16;
                (base.wrapping_add(off as u16), 1)
            }
            0x6 => {
                let off = self.a as i8 as i16;
                (base.wrapping_add(off as u16), 1)
            }
            0x8 => {
                let off = self.fetch8() as i8 as i16;
                (base.wrapping_add(off as u16), 1)
            }
            0x9 => {
                let off = self.fetch16() as i16;
                (base.wrapping_add(off as u16), 4)
            }
            0xB => {
                let off = ((self.a as u16) << 8) | self.b as u16;
                (base.wrapping_add(off), 4)
            }
            0xC => {
                let off = self.fetch8() as i8 as i16;
                (self.pc.wrapping_add(off as u16), 1)
            }
            0xD => {
                let off = self.fetch16() as i16;
                (self.pc.wrapping_add(off as u16), 5)
            }
            _ => return Err(Trap::InvalidIndexedPostbyte { pc: post_addr, postbyte: pb }),
        };

        if indirect {
            Ok((self.read16(addr), extra + 3))
        } else {
            Ok((addr, extra))
        }
    }

    fn read_operand8(&self, mode: Mode, imm_addr: u16, ea: Option<u16>) -> u8 {
        match mode {
            Immediate => self.read8(imm_addr),
            _ => self.read8(ea.expect("non-immediate operand has an effective address")),
        }
    }

    fn read_operand16(&self, mode: Mode, imm_addr: u16, ea: Option<u16>) -> u16 {
        match mode {
            Immediate => self.read16(imm_addr),
            _ => self.read16(ea.expect("non-immediate operand has an effective address")),
        }
    }

    fn execute(
        &mut self,
        spec: OpcodeSpec,
        imm_addr: u16,
        ea: Option<u16>,
        branch_offset: i32,
        cycles: &mut u32,
    ) -> Result<(), Trap> {
        match spec.op {
            Rmw8(kind, target) => match target {
                Mem => {
                    let addr = ea.expect("memory RMW has an address");
                    let m = self.read8(addr);
                    let r = self.rmw8_flags(kind, m);
                    if kind != Tst {
                        self.write8(addr, r);
                    }
                }
                AccA => {
                    let r = self.rmw8_flags(kind, self.a);
                    if kind != Tst {
                        self.a = r;
                    }
                }
                AccB => {
                    let r = self.rmw8_flags(kind, self.b);
                    if kind != Tst {
                        self.b = r;
                    }
                }
            },
            Sub8(reg) => {
                let m = self.read_operand8(spec.mode, imm_addr, ea);
                let a = self.get_reg8(reg);
                let r = self.sub8_flags(a, m, 0);
                self.set_reg8(reg, r);
            }
            Cmp8(reg) => {
                let m = self.read_operand8(spec.mode, imm_addr, ea);
                let a = self.get_reg8(reg);
                let _ = self.sub8_flags(a, m, 0);
            }
            Sbc8(reg) => {
                let m = self.read_operand8(spec.mode, imm_addr, ea);
                let a = self.get_reg8(reg);
                let borrow = if self.cc & CC_C != 0 { 1 } else { 0 };
                let r = self.sub8_flags(a, m, borrow);
                self.set_reg8(reg, r);
            }
            And8(reg) => {
                let m = self.read_operand8(spec.mode, imm_addr, ea);
                let r = self.get_reg8(reg) & m;
                self.set_nzv8(r);
                self.set_reg8(reg, r);
            }
            Bit8(reg) => {
                let m = self.read_operand8(spec.mode, imm_addr, ea);
                let r = self.get_reg8(reg) & m;
                self.set_nzv8(r);
            }
            Ld8(reg) => {
                let v = self.read_operand8(spec.mode, imm_addr, ea);
                self.set_reg8(reg, v);
                self.set_nzv8(v);
            }
            St8(reg) => {
                let v = self.get_reg8(reg);
                self.write8(ea.expect("store has an address"), v);
                self.set_nzv8(v);
            }
            Eor8(reg) => {
                let m = self.read_operand8(spec.mode, imm_addr, ea);
                let r = self.get_reg8(reg) ^ m;
                self.set_nzv8(r);
                self.set_reg8(reg, r);
            }
            Adc8(reg) => {
                let m = self.read_operand8(spec.mode, imm_addr, ea);
                let a = self.get_reg8(reg);
                let carry = if self.cc & CC_C != 0 { 1 } else { 0 };
                let r = self.add8_flags(a, m, carry);
                self.set_reg8(reg, r);
            }
            Or8(reg) => {
                let m = self.read_operand8(spec.mode, imm_addr, ea);
                let r = self.get_reg8(reg) | m;
                self.set_nzv8(r);
                self.set_reg8(reg, r);
            }
            Add8(reg) => {
                let m = self.read_operand8(spec.mode, imm_addr, ea);
                let a = self.get_reg8(reg);
                let r = self.add8_flags(a, m, 0);
                self.set_reg8(reg, r);
            }
            Sub16(reg) => {
                let m = self.read_operand16(spec.mode, imm_addr, ea);
                let a = self.get_reg16(reg);
                let r = self.sub16_flags(a, m);
                self.set_reg16(reg, r);
            }
            Add16(reg) => {
                let m = self.read_operand16(spec.mode, imm_addr, ea);
                let a = self.get_reg16(reg);
                let r = self.add16_flags(a, m);
                self.set_reg16(reg, r);
            }
            Cmp16(reg) => {
                let m = self.read_operand16(spec.mode, imm_addr, ea);
                let a = self.get_reg16(reg);
                let _ = self.sub16_flags(a, m);
            }
            Ld16(reg) => {
                let v = self.read_operand16(spec.mode, imm_addr, ea);
                self.set_reg16(reg, v);
                self.set_nzv16(v);
            }
            St16(reg) => {
                let v = self.get_reg16(reg);
                self.write16(ea.expect("store has an address"), v);
                self.set_nzv16(v);
            }
            Lea(reg) => {
                let addr = ea.expect("LEA is indexed");
                self.set_reg16(reg, addr);
                if matches!(reg, X | Y) {
                    self.set_flag(CC_Z, addr == 0);
                }
            }
            Jmp => self.pc = ea.expect("JMP has an address"),
            Jsr => {
                let ret = self.pc;
                let mut sp = self.s;
                self.push16(&mut sp, ret);
                self.s = sp;
                self.pc = ea.expect("JSR has an address");
            }
            Bsr => {
                let target = self.pc.wrapping_add(branch_offset as u16);
                let ret = self.pc;
                let mut sp = self.s;
                self.push16(&mut sp, ret);
                self.s = sp;
                self.pc = target;
            }
            Lbsr => {
                let target = self.pc.wrapping_add(branch_offset as u16);
                let ret = self.pc;
                let mut sp = self.s;
                self.push16(&mut sp, ret);
                self.s = sp;
                self.pc = target;
            }
            Rts => {
                let mut sp = self.s;
                let ret = self.pull16(&mut sp);
                self.s = sp;
                self.pc = ret;
            }
            Abx => self.x = self.x.wrapping_add(self.b as u16),
            Mul => self.do_mul(),
            Sex => self.do_sex(),
            Daa => self.do_daa(),
            Nop => {}
            Branch8(cond) => {
                if self.branch_cond(cond) {
                    self.pc = self.pc.wrapping_add(branch_offset as u16);
                }
            }
            Branch16(cond) => {
                if self.branch_cond(cond) {
                    self.pc = self.pc.wrapping_add(branch_offset as u16);
                    *cycles += 1;
                }
            }
            Lbranch => self.pc = self.pc.wrapping_add(branch_offset as u16),
            Orcc => {
                let v = self.read8(imm_addr);
                self.cc |= v;
            }
            Andcc => {
                let v = self.read8(imm_addr);
                self.cc &= v;
            }
            PushS | PullS | PushU | PullU => {
                let mask = self.fetch8();
                let bytes = (mask & 0xF0).count_ones() * 2 + (mask & 0x0F).count_ones();
                *cycles += bytes;
                let pull = matches!(spec.op, PullS | PullU);
                let stack_is_s = matches!(spec.op, PushS | PullS);
                self.stack_push_pull(stack_is_s, mask, pull);
            }
            Tfr => self.exec_tfr_exg(false)?,
            Exg => self.exec_tfr_exg(true)?,
        }
        Ok(())
    }

    fn branch_cond(&self, cond: BranchCond) -> bool {
        let n = self.cc & CC_N != 0;
        let z = self.cc & CC_Z != 0;
        let v = self.cc & CC_V != 0;
        let c = self.cc & CC_C != 0;
        match cond {
            Always => true,
            Never => false,
            Hi => !c && !z,
            Ls => c || z,
            Cc => !c,
            Cs => c,
            Ne => !z,
            Eq => z,
            Vc => !v,
            Vs => v,
            Pl => !n,
            Mi => n,
            Ge => n == v,
            Lt => n != v,
            Gt => !z && n == v,
            Le => z || n != v,
        }
    }

    fn do_mul(&mut self) {
        let result = (self.a as u16) * (self.b as u16);
        self.a = (result >> 8) as u8;
        self.b = result as u8;
        self.set_flag(CC_Z, result == 0);
        self.set_flag(CC_C, result & 0x80 != 0);
    }

    fn do_sex(&mut self) {
        let d = (self.b as i8 as i16) as u16;
        self.a = (d >> 8) as u8;
        self.set_flag(CC_N, d & 0x8000 != 0);
        self.set_flag(CC_Z, d == 0);
    }

    fn do_daa(&mut self) {
        let msn = self.a & 0xF0;
        let lsn = self.a & 0x0F;
        let mut corr = 0u8;
        if lsn > 9 || self.cc & CC_H != 0 {
            corr |= 0x06;
        }
        if msn > 0x80 && lsn > 0x09 {
            corr |= 0x60;
        }
        if msn > 0x90 || self.cc & CC_C != 0 {
            corr |= 0x60;
        }
        let old_c = self.cc & CC_C != 0;
        let sum = self.a as u16 + corr as u16;
        self.a = sum as u8;
        self.set_flag(CC_N, self.a & 0x80 != 0);
        self.set_flag(CC_Z, self.a == 0);
        self.set_flag(CC_V, false);
        self.set_flag(CC_C, sum > 0xFF || old_c);
    }

    fn stack_push_pull(&mut self, stack_is_s: bool, mask: u8, pull: bool) {
        let mut sp = if stack_is_s { self.s } else { self.u };
        if !pull {
            if mask & 0x80 != 0 {
                let v = self.pc;
                self.push16(&mut sp, v);
            }
            if mask & 0x40 != 0 {
                let v = if stack_is_s { self.u } else { self.s };
                self.push16(&mut sp, v);
            }
            if mask & 0x20 != 0 {
                let v = self.y;
                self.push16(&mut sp, v);
            }
            if mask & 0x10 != 0 {
                let v = self.x;
                self.push16(&mut sp, v);
            }
            if mask & 0x08 != 0 {
                let v = self.dp;
                self.push8(&mut sp, v);
            }
            if mask & 0x04 != 0 {
                let v = self.b;
                self.push8(&mut sp, v);
            }
            if mask & 0x02 != 0 {
                let v = self.a;
                self.push8(&mut sp, v);
            }
            if mask & 0x01 != 0 {
                let v = self.cc;
                self.push8(&mut sp, v);
            }
        } else {
            if mask & 0x01 != 0 {
                let v = self.pull8(&mut sp);
                self.cc = v;
            }
            if mask & 0x02 != 0 {
                let v = self.pull8(&mut sp);
                self.a = v;
            }
            if mask & 0x04 != 0 {
                let v = self.pull8(&mut sp);
                self.b = v;
            }
            if mask & 0x08 != 0 {
                let v = self.pull8(&mut sp);
                self.dp = v;
            }
            if mask & 0x10 != 0 {
                let v = self.pull16(&mut sp);
                self.x = v;
            }
            if mask & 0x20 != 0 {
                let v = self.pull16(&mut sp);
                self.y = v;
            }
            if mask & 0x40 != 0 {
                let v = self.pull16(&mut sp);
                if stack_is_s {
                    self.u = v;
                } else {
                    self.s = v;
                }
            }
            if mask & 0x80 != 0 {
                let v = self.pull16(&mut sp);
                self.pc = v;
            }
        }
        if stack_is_s {
            self.s = sp;
        } else {
            self.u = sp;
        }
    }

    fn tfr_is_16(code: u8) -> Option<bool> {
        match code {
            0..=5 => Some(true),
            8..=11 => Some(false),
            _ => None,
        }
    }

    fn read_tfr_reg(&self, code: u8) -> u16 {
        match code {
            0 => self.get_reg16(D),
            1 => self.x,
            2 => self.y,
            3 => self.u,
            4 => self.s,
            5 => self.pc,
            8 => self.a as u16,
            9 => self.b as u16,
            10 => self.cc as u16,
            11 => self.dp as u16,
            _ => unreachable!("TFR code validated before read"),
        }
    }

    fn write_tfr_reg(&mut self, code: u8, value: u16) {
        match code {
            0 => self.set_reg16(D, value),
            1 => self.x = value,
            2 => self.y = value,
            3 => self.u = value,
            4 => self.s = value,
            5 => self.pc = value,
            8 => self.a = value as u8,
            9 => self.b = value as u8,
            10 => self.cc = value as u8,
            11 => self.dp = value as u8,
            _ => unreachable!("TFR code validated before write"),
        }
    }

    fn exec_tfr_exg(&mut self, exg: bool) -> Result<(), Trap> {
        let post_addr = self.pc;
        let pb = self.fetch8();
        let src = pb >> 4;
        let dst = pb & 0x0F;
        let src16 = match Self::tfr_is_16(src) {
            Some(v) => v,
            None => return Err(Trap::InvalidTfrPostbyte { pc: post_addr, postbyte: pb, exg }),
        };
        let dst16 = match Self::tfr_is_16(dst) {
            Some(v) => v,
            None => return Err(Trap::InvalidTfrPostbyte { pc: post_addr, postbyte: pb, exg }),
        };
        if src16 != dst16 {
            return Err(Trap::InvalidTfrPostbyte { pc: post_addr, postbyte: pb, exg });
        }
        let src_value = self.read_tfr_reg(src);
        if exg {
            let dst_value = self.read_tfr_reg(dst);
            self.write_tfr_reg(dst, src_value);
            self.write_tfr_reg(src, dst_value);
        } else {
            self.write_tfr_reg(dst, src_value);
        }
        Ok(())
    }
}

fn is_word_op(op: Op) -> bool {
    matches!(op, Sub16(_) | Add16(_) | Cmp16(_) | Ld16(_) | St16(_))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cpu_with(code: &[u8]) -> Cpu {
        let mut c = Cpu::new();
        c.load(0x1000, code);
        c.pc = 0x1000;
        c.s = 0x4F00;
        c.u = 0x4E00;
        c.cc = 0;
        c
    }

    fn nzvc(c: &Cpu) -> (bool, bool, bool, bool) {
        (
            c.cc & CC_N != 0,
            c.cc & CC_Z != 0,
            c.cc & CC_V != 0,
            c.cc & CC_C != 0,
        )
    }

    #[test]
    fn nop_cc_and_alu8_flags_cycles() {
        let mut c = cpu_with(&[0x12]);
        assert_eq!(c.step(), 2);
        assert_eq!(c.pc, 0x1001);

        let mut c = cpu_with(&[0x1A, 0x50]);
        assert_eq!(c.step(), 3);
        assert_eq!(c.cc, 0x50);
        let mut c = cpu_with(&[0x1C, 0xEF]);
        c.cc = 0x50;
        assert_eq!(c.step(), 3);
        assert_eq!(c.cc, 0x40);

        // ADDA #1: 0x7F + 1 = 0x80, half-carry and signed overflow.
        let mut c = cpu_with(&[0x8B, 0x01]);
        c.a = 0x7F;
        c.cc = CC_C;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0x80);
        assert_eq!(nzvc(&c), (true, false, true, false));
        assert!(c.cc & CC_H != 0);

        // ADCA #1 with C=1: 0x7F + 1 + 1 = 0x81.
        let mut c = cpu_with(&[0x89, 0x01]);
        c.a = 0x7F;
        c.cc = CC_C;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0x81);
        assert_eq!(nzvc(&c), (true, false, true, false));
        assert!(c.cc & CC_H != 0);

        // SUBA #1 from zero: 0xFF, borrow set, no signed overflow.
        let mut c = cpu_with(&[0x80, 0x01]);
        c.cc = CC_V;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0xFF);
        assert_eq!(nzvc(&c), (true, false, false, true));

        // CMPA #0x80 from 0: 0x80, signed overflow, unsigned borrow.
        let mut c = cpu_with(&[0x81, 0x80]);
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0);
        assert_eq!(nzvc(&c), (true, false, true, true));

        // Logical ops clear V, keep C, and BIT leaves A untouched.
        let mut c = cpu_with(&[0x84, 0xF0]);
        c.a = 0x8F;
        c.cc = CC_C | CC_V;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0x80);
        assert_eq!(nzvc(&c), (true, false, false, true));

        let mut c = cpu_with(&[0x8A, 0x01]);
        c.a = 0x80;
        c.cc = CC_C | CC_V;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0x81);
        assert_eq!(nzvc(&c), (true, false, false, true));

        let mut c = cpu_with(&[0x88, 0xFF]);
        c.a = 0xFF;
        c.cc = CC_C | CC_V;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0x00);
        assert_eq!(nzvc(&c), (false, true, false, true));

        let mut c = cpu_with(&[0x85, 0x0F]);
        c.a = 0x80;
        c.cc = CC_V | CC_C;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0x80);
        assert_eq!(nzvc(&c), (false, true, false, true));
    }

    #[test]
    fn load_store_cycles_and_flags() {
        let mut c = cpu_with(&[0x86, 0x80]);
        c.cc = CC_C | CC_V;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0x80);
        assert_eq!(nzvc(&c), (true, false, false, true));

        let mut c = cpu_with(&[0x97, 0x10]);
        c.dp = 0x20;
        c.a = 0x80;
        c.cc = CC_C | CC_V;
        assert_eq!(c.step(), 4);
        assert_eq!(c.read8(0x2010), 0x80);
        assert_eq!(nzvc(&c), (true, false, false, true));

        let mut c = cpu_with(&[0xD6, 0x10]);
        c.dp = 0x20;
        c.ram[0x2010] = 0x00;
        c.cc = CC_N | CC_V;
        assert_eq!(c.step(), 4);
        assert_eq!(c.b, 0x00);
        assert_eq!(nzvc(&c), (false, true, false, false));

        let mut c = cpu_with(&[0xF7, 0x23, 0x45]);
        c.b = 0x80;
        c.cc = CC_V | CC_C;
        assert_eq!(c.step(), 5);
        assert_eq!(c.read8(0x2345), 0x80);
        assert_eq!(nzvc(&c), (true, false, false, true));

        let mut c = cpu_with(&[0x9B, 0x10]);
        c.dp = 0x20;
        c.ram[0x2010] = 0x01;
        c.a = 0x7F;
        assert_eq!(c.step(), 4);
        assert_eq!(c.a, 0x80);
        assert_eq!(nzvc(&c), (true, false, true, false));

        let mut c = cpu_with(&[0xBB, 0x23, 0x45]);
        c.ram[0x2345] = 0xFF;
        c.a = 0x01;
        assert_eq!(c.step(), 5);
        assert_eq!(c.a, 0x00);
        assert_eq!(nzvc(&c), (false, true, false, true));
    }

    #[test]
    fn alu16_page2_page3_cycles_and_flags() {
        let mut c = cpu_with(&[0xCC, 0x80, 0x00]);
        c.cc = CC_C | CC_V;
        assert_eq!(c.step(), 3);
        assert_eq!(c.get_reg16(D), 0x8000);
        assert_eq!(nzvc(&c), (true, false, false, true));

        let mut c = cpu_with(&[0xC3, 0x00, 0x01]);
        c.set_reg16(D, 0x7FFF);
        assert_eq!(c.step(), 4);
        assert_eq!(c.get_reg16(D), 0x8000);
        assert_eq!(nzvc(&c), (true, false, true, false));

        let mut c = cpu_with(&[0x93, 0x10]);
        c.dp = 0x20;
        c.ram[0x2010] = 0x00;
        c.ram[0x2011] = 0x01;
        assert_eq!(c.step(), 6);
        assert_eq!(c.get_reg16(D), 0xFFFF);
        assert_eq!(nzvc(&c), (true, false, false, true));

        let mut c = cpu_with(&[0xF3, 0x23, 0x45]);
        c.set_reg16(D, 0xFFFF);
        c.ram[0x2345] = 0x00;
        c.ram[0x2346] = 0x01;
        assert_eq!(c.step(), 7);
        assert_eq!(c.get_reg16(D), 0);
        assert_eq!(nzvc(&c), (false, true, false, true));

        // ADDD ,S++: auto-increment by 2 costs 3 extra cycles (6 + 3 = 9).
        let mut c = cpu_with(&[0xE3, 0xE1]);
        c.set_reg16(D, 1);
        c.ram[0x4F00] = 0x00;
        c.ram[0x4F01] = 0x02;
        assert_eq!(c.step(), 9);
        assert_eq!(c.get_reg16(D), 3);
        assert_eq!(c.s, 0x4F02);

        let mut c = cpu_with(&[0x8C, 0x00, 0x01]);
        c.x = 0x8000;
        assert_eq!(c.step(), 4);
        assert_eq!(nzvc(&c), (false, false, true, false));

        // Page 2: LDY #imm is 4 cycles, CMPD #imm/dir/idx/ext are 5/7/7/8.
        let mut c = cpu_with(&[0x10, 0x8E, 0x12, 0x34]);
        c.cc = CC_C;
        assert_eq!(c.step(), 4);
        assert_eq!(c.y, 0x1234);
        assert_eq!(nzvc(&c), (false, false, false, true));

        let mut c = cpu_with(&[0x10, 0x83, 0x00, 0x01]);
        assert_eq!(c.step(), 5);
        assert_eq!(nzvc(&c), (true, false, false, true));

        let mut c = cpu_with(&[0x10, 0x93, 0x10]);
        c.dp = 0x20;
        c.set_reg16(D, 0x1234);
        c.ram[0x2010] = 0x12;
        c.ram[0x2011] = 0x34;
        assert_eq!(c.step(), 7);
        assert_eq!(nzvc(&c), (false, true, false, false));

        let mut c = cpu_with(&[0x10, 0xA3, 0x84]);
        c.x = 0x2000;
        c.set_reg16(D, 1);
        c.ram[0x2000] = 0x00;
        c.ram[0x2001] = 0x01;
        assert_eq!(c.step(), 7);
        assert_eq!(nzvc(&c), (false, true, false, false));

        let mut c = cpu_with(&[0x10, 0xB3, 0x20, 0x00]);
        c.set_reg16(D, 0x0100);
        c.ram[0x2000] = 0x00;
        c.ram[0x2001] = 0x0F;
        assert_eq!(c.step(), 8);
        assert_eq!(nzvc(&c), (false, false, false, false));

        let mut c = cpu_with(&[0x10, 0x8C, 0x00, 0x01]);
        c.y = 1;
        assert_eq!(c.step(), 5);
        assert_eq!(nzvc(&c), (false, true, false, false));

        // Page 2 loads/stores: LDY/LDS, STY/STS.
        let mut c = cpu_with(&[0x10, 0xCE, 0x4F, 0xFF]);
        assert_eq!(c.step(), 4);
        assert_eq!(c.s, 0x4FFF);
        let mut c = cpu_with(&[0x10, 0xDF, 0x10]);
        c.dp = 0x20;
        c.s = 0x4FFF;
        assert_eq!(c.step(), 6);
        assert_eq!(c.read16(0x2010), 0x4FFF);
        let mut c = cpu_with(&[0x10, 0xEE, 0x84]);
        c.x = 0x2000;
        c.ram[0x2000] = 0x12;
        c.ram[0x2001] = 0x34;
        assert_eq!(c.step(), 6);
        assert_eq!(c.s, 0x1234);
        let mut c = cpu_with(&[0x10, 0xFF, 0x23, 0x45]);
        c.s = 0xABCD;
        assert_eq!(c.step(), 7);
        assert_eq!(c.read16(0x2345), 0xABCD);
        let mut c = cpu_with(&[0x10, 0xBF, 0x23, 0x45]);
        c.y = 0x1357;
        assert_eq!(c.step(), 7);
        assert_eq!(c.read16(0x2345), 0x1357);

        // Page 3: CMPU/CMPS use the same 5/7/7/8 timing.
        let mut c = cpu_with(&[0x11, 0x83, 0x00, 0x01]);
        c.u = 0x8000;
        assert_eq!(c.step(), 5);
        assert_eq!(nzvc(&c), (false, false, true, false));

        let mut c = cpu_with(&[0x11, 0x9C, 0x10]);
        c.dp = 0x20;
        c.s = 0x4F00;
        c.ram[0x2010] = 0x4F;
        c.ram[0x2011] = 0x00;
        assert_eq!(c.step(), 7);
        assert_eq!(nzvc(&c), (false, true, false, false));

        let mut c = cpu_with(&[0x11, 0xA3, 0x84]);
        c.x = 0x2000;
        c.u = 2;
        c.ram[0x2000] = 0x00;
        c.ram[0x2001] = 0x01;
        assert_eq!(c.step(), 7);
        assert_eq!(nzvc(&c), (false, false, false, false));

        let mut c = cpu_with(&[0x11, 0xBC, 0x20, 0x00]);
        c.s = 0x8000;
        c.ram[0x2000] = 0x00;
        c.ram[0x2001] = 0x01;
        assert_eq!(c.step(), 8);
        assert_eq!(nzvc(&c), (false, false, true, false));
    }

    #[test]
    fn rmw_shifts_cycles_and_flags() {
        let mut c = cpu_with(&[0x40]);
        c.a = 0x80;
        c.cc = CC_H;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0x80);
        assert_eq!(nzvc(&c), (true, false, true, true));
        assert!(c.cc & CC_H != 0);

        let mut c = cpu_with(&[0x43]);
        c.a = 0x0F;
        c.cc = CC_H;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0xF0);
        assert_eq!(nzvc(&c), (true, false, false, true));
        assert!(c.cc & CC_H != 0);

        // LSR leaves V untouched and clears N.
        let mut c = cpu_with(&[0x44]);
        c.a = 0x01;
        c.cc = CC_V;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0x00);
        assert_eq!(nzvc(&c), (false, true, true, true));

        // ASR leaves V untouched, keeps the sign, shifts bit 0 into C.
        let mut c = cpu_with(&[0x47]);
        c.a = 0x80;
        c.cc = CC_V;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0xC0);
        assert_eq!(nzvc(&c), (true, false, true, false));

        // ROR leaves V untouched and shifts C into bit 7.
        let mut c = cpu_with(&[0x46]);
        c.a = 0x01;
        c.cc = CC_V;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0x00);
        assert_eq!(nzvc(&c), (false, true, true, true));

        // ROL: V = old bit6 XOR old bit7, C = old bit7.
        let mut c = cpu_with(&[0x49]);
        c.a = 0x80;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0x00);
        assert_eq!(nzvc(&c), (false, true, true, true));

        // ASL/LSL: 0x40 -> 0x80 overflows (old bits 6^7 = 1); 0xC0 -> 0x80 does not.
        let mut c = cpu_with(&[0x48]);
        c.a = 0x40;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0x80);
        assert_eq!(nzvc(&c), (true, false, true, false));

        let mut c = cpu_with(&[0x48]);
        c.a = 0xC0;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0x80);
        assert_eq!(nzvc(&c), (true, false, false, true));

        // LSLB alias behaves identically on B.
        let mut c = cpu_with(&[0x58]);
        c.b = 0x40;
        assert_eq!(c.step(), 2);
        assert_eq!(c.b, 0x80);
        assert_eq!(nzvc(&c), (true, false, true, false));

        // INC/DEC set V only at the signed boundaries and leave C alone.
        let mut c = cpu_with(&[0x4A]);
        c.a = 0x80;
        c.cc = CC_C;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0x7F);
        assert_eq!(nzvc(&c), (false, false, true, true));

        let mut c = cpu_with(&[0x4C]);
        c.a = 0x7F;
        c.cc = CC_C;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0x80);
        assert_eq!(nzvc(&c), (true, false, true, true));

        // TST clears V, keeps C; CLR clears N/V/C and sets Z.
        let mut c = cpu_with(&[0x4D]);
        c.a = 0x80;
        c.cc = CC_C | CC_V;
        assert_eq!(c.step(), 2);
        assert_eq!(nzvc(&c), (true, false, false, true));

        let mut c = cpu_with(&[0x4F]);
        c.a = 0x55;
        c.cc = CC_C | CC_V | CC_N;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0);
        assert_eq!(nzvc(&c), (false, true, false, false));

        // Memory RMW timing: dir 6, indexed 6+extra, extended 7.
        let mut c = cpu_with(&[0x0C, 0x10]);
        c.dp = 0x20;
        c.ram[0x2010] = 0x7F;
        assert_eq!(c.step(), 6);
        assert_eq!(c.read8(0x2010), 0x80);
        assert_eq!(nzvc(&c), (true, false, true, false));

        let mut c = cpu_with(&[0x6F, 0x84]);
        c.x = 0x2000;
        c.ram[0x2000] = 0x55;
        c.cc = CC_C | CC_V | CC_N;
        assert_eq!(c.step(), 6);
        assert_eq!(c.read8(0x2000), 0);
        assert_eq!(nzvc(&c), (false, true, false, false));

        let mut c = cpu_with(&[0x70, 0x23, 0x45]);
        c.ram[0x2345] = 0x01;
        assert_eq!(c.step(), 7);
        assert_eq!(c.read8(0x2345), 0xFF);
        assert_eq!(nzvc(&c), (true, false, false, true));

        let mut c = cpu_with(&[0x6D, 0x84]);
        c.x = 0x2000;
        c.ram[0x2000] = 0x80;
        c.cc = CC_C | CC_V;
        assert_eq!(c.step(), 6);
        assert_eq!(nzvc(&c), (true, false, false, true));
        assert!(c.writes().is_empty(), "TST must not write memory");
    }

    #[test]
    fn mul_sex_daa_abx_cycles_and_flags() {
        let mut c = cpu_with(&[0x3D]);
        c.a = 2;
        c.b = 0x40;
        c.cc = CC_N | CC_V;
        assert_eq!(c.step(), 11);
        assert_eq!(c.get_reg16(D), 0x0080);
        assert_eq!(nzvc(&c), (true, false, true, true));

        let mut c = cpu_with(&[0x3D]);
        c.a = 0;
        c.b = 5;
        c.cc = CC_N | CC_C;
        assert_eq!(c.step(), 11);
        assert_eq!(c.get_reg16(D), 0);
        assert_eq!(nzvc(&c), (true, true, false, false));

        // SEX extends B into A and sets N/Z without changing V/C.
        let mut c = cpu_with(&[0x1D]);
        c.b = 0x80;
        c.cc = CC_V | CC_C;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0xFF);
        assert_eq!(nzvc(&c), (true, false, true, true));

        let mut c = cpu_with(&[0x1D]);
        c.b = 0;
        c.cc = CC_C;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0);
        assert_eq!(nzvc(&c), (false, true, false, true));

        // ABX has no flag effects.
        let mut c = cpu_with(&[0x3A]);
        c.x = 0xFFFF;
        c.b = 2;
        c.cc = 0xA5;
        assert_eq!(c.step(), 3);
        assert_eq!(c.x, 0x0001);
        assert_eq!(c.cc, 0xA5);

        // DAA: BCD adjust, carry preservation, V cleared, N/Z from result.
        let mut c = cpu_with(&[0x19]);
        c.a = 0x9A;
        c.cc = CC_V;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0x00);
        assert_eq!(nzvc(&c), (false, true, false, true));

        let mut c = cpu_with(&[0x19]);
        c.a = 0x00;
        c.cc = CC_C;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0x60);
        assert_eq!(nzvc(&c), (false, false, false, true));

        let mut c = cpu_with(&[0x19]);
        c.a = 0x15;
        c.cc = CC_H;
        assert_eq!(c.step(), 2);
        assert_eq!(c.a, 0x1B);
        assert_eq!(nzvc(&c), (false, false, false, false));
    }

    #[test]
    fn branches_subroutines_cycles() {
        let mut c = cpu_with(&[0x26, 0x02]);
        assert_eq!(c.step(), 3);
        assert_eq!(c.pc, 0x1004);
        let mut c = cpu_with(&[0x26, 0x02]);
        c.cc = CC_Z;
        assert_eq!(c.step(), 3);
        assert_eq!(c.pc, 0x1002);

        let mut c = cpu_with(&[0x2E, 0x01]); // BGT taken (Z=0, N=V)
        c.cc = CC_N | CC_V;
        assert_eq!(c.step(), 3);
        assert_eq!(c.pc, 0x1003);
        let mut c = cpu_with(&[0x2F, 0x01]); // BLE taken (Z=1)
        c.cc = CC_Z;
        assert_eq!(c.step(), 3);
        assert_eq!(c.pc, 0x1003);

        let mut c = cpu_with(&[0x8D, 0x05]);
        assert_eq!(c.step(), 7);
        assert_eq!(c.pc, 0x1007);
        assert_eq!(c.s, 0x4EFE);
        assert_eq!(c.read16(0x4EFE), 0x1002);

        let mut c = cpu_with(&[0x39]);
        c.ram[0x4F00] = 0x12;
        c.ram[0x4F01] = 0x34;
        assert_eq!(c.step(), 5);
        assert_eq!(c.pc, 0x1234);
        assert_eq!(c.s, 0x4F02);

        let mut c = cpu_with(&[0x9D, 0x10]);
        c.dp = 0x20;
        assert_eq!(c.step(), 7);
        assert_eq!(c.pc, 0x2010);
        assert_eq!(c.read16(0x4EFE), 0x1002);

        let mut c = cpu_with(&[0xBD, 0x12, 0x34]);
        assert_eq!(c.step(), 8);
        assert_eq!(c.pc, 0x1234);
        assert_eq!(c.read16(0x4EFE), 0x1003);

        let mut c = cpu_with(&[0xAD, 0x84]);
        c.x = 0x2345;
        assert_eq!(c.step(), 7);
        assert_eq!(c.pc, 0x2345);
        assert_eq!(c.read16(0x4EFE), 0x1002);

        let mut c = cpu_with(&[0x0E, 0x10]);
        c.dp = 0x20;
        assert_eq!(c.step(), 3);
        assert_eq!(c.pc, 0x2010);
        let mut c = cpu_with(&[0x7E, 0x12, 0x34]);
        assert_eq!(c.step(), 4);
        assert_eq!(c.pc, 0x1234);
        let mut c = cpu_with(&[0x6E, 0x84]);
        c.x = 0x2345;
        assert_eq!(c.step(), 3);
        assert_eq!(c.pc, 0x2345);

        let mut c = cpu_with(&[0x16, 0x00, 0x05]);
        assert_eq!(c.step(), 5);
        assert_eq!(c.pc, 0x1008);

        let mut c = cpu_with(&[0x10, 0x21, 0x00, 0x05]);
        assert_eq!(c.step(), 5);
        assert_eq!(c.pc, 0x1004);

        // LBNE: 5 cycles not taken, 6 when taken.
        let mut c = cpu_with(&[0x10, 0x26, 0x00, 0x05]);
        assert_eq!(c.step(), 6);
        assert_eq!(c.pc, 0x1009);
        let mut c = cpu_with(&[0x10, 0x26, 0x00, 0x05]);
        c.cc = CC_Z;
        assert_eq!(c.step(), 5);
        assert_eq!(c.pc, 0x1004);

        let mut c = cpu_with(&[0x10, 0x27, 0x00, 0x05]);
        c.cc = CC_Z;
        assert_eq!(c.step(), 6);
        assert_eq!(c.pc, 0x1009);

        let mut c = cpu_with(&[0x17, 0x00, 0x05]);
        assert_eq!(c.step(), 9);
        assert_eq!(c.pc, 0x1008);
        assert_eq!(c.s, 0x4EFE);
        assert_eq!(c.read16(0x4EFE), 0x1003);
    }

    #[test]
    fn stack_push_pull_transfer_cycles() {
        let mut c = cpu_with(&[0x34, 0x02]);
        c.a = 0x12;
        assert_eq!(c.step(), 6);
        assert_eq!(c.s, 0x4EFF);
        assert_eq!(c.read8(0x4EFF), 0x12);

        let mut c = cpu_with(&[0x34, 0x06]);
        c.a = 0x12;
        c.b = 0x34;
        assert_eq!(c.step(), 7);
        assert_eq!(c.s, 0x4EFE);
        assert_eq!(c.read16(0x4EFE), 0x1234);

        let mut c = cpu_with(&[0x34, 0x70]);
        c.x = 0x1234;
        c.y = 0x5678;
        c.u = 0x9ABC;
        assert_eq!(c.step(), 11);
        assert_eq!(c.s, 0x4EFA);
        assert_eq!(c.read16(0x4EFA), 0x1234);
        assert_eq!(c.read16(0x4EFC), 0x5678);
        assert_eq!(c.read16(0x4EFE), 0x9ABC);

        let mut c = cpu_with(&[0x35, 0x07]);
        c.ram[0x4F00] = 0xAA;
        c.ram[0x4F01] = 0x11;
        c.ram[0x4F02] = 0x22;
        assert_eq!(c.step(), 8);
        assert_eq!(c.cc, 0xAA);
        assert_eq!(c.a, 0x11);
        assert_eq!(c.b, 0x22);
        assert_eq!(c.s, 0x4F03);

        let mut c = cpu_with(&[0x34, 0x80]);
        assert_eq!(c.step(), 7);
        assert_eq!(c.s, 0x4EFE);
        assert_eq!(c.read16(0x4EFE), 0x1002);

        // On S, mask bit 6 is U; on U, mask bit 6 is S.
        let mut c = cpu_with(&[0x34, 0x40]);
        c.u = 0x2468;
        assert_eq!(c.step(), 7);
        assert_eq!(c.read16(0x4EFE), 0x2468);

        let mut c = cpu_with(&[0x36, 0x40]);
        c.s = 0x4F00;
        c.u = 0x4E00;
        assert_eq!(c.step(), 7);
        assert_eq!(c.u, 0x4DFE);
        assert_eq!(c.read16(0x4DFE), 0x4F00);
        assert_eq!(c.s, 0x4F00);

        // TFR/EXG: 6/8 cycles, no flag changes unless CC is the destination.
        let mut c = cpu_with(&[0x1F, 0x8B]);
        c.a = 0x40;
        c.cc = 0xA5;
        assert_eq!(c.step(), 6);
        assert_eq!(c.dp, 0x40);
        assert_eq!(c.cc, 0xA5);

        let mut c = cpu_with(&[0x1F, 0x89]);
        c.a = 0x7F;
        c.cc = 0xA5;
        assert_eq!(c.step(), 6);
        assert_eq!(c.b, 0x7F);
        assert_eq!(c.cc, 0xA5);

        let mut c = cpu_with(&[0x1F, 0x01]);
        c.set_reg16(D, 0x1234);
        assert_eq!(c.step(), 6);
        assert_eq!(c.x, 0x1234);

        let mut c = cpu_with(&[0x1F, 0x8A]);
        c.a = 0x50;
        assert_eq!(c.step(), 6);
        assert_eq!(c.cc, 0x50);

        let mut c = cpu_with(&[0x1E, 0x01]);
        c.set_reg16(D, 0x1234);
        c.x = 0x5678;
        assert_eq!(c.step(), 8);
        assert_eq!(c.get_reg16(D), 0x5678);
        assert_eq!(c.x, 0x1234);

        let mut c = cpu_with(&[0x1E, 0x89]);
        c.a = 0x12;
        c.b = 0x34;
        assert_eq!(c.step(), 8);
        assert_eq!(c.a, 0x34);
        assert_eq!(c.b, 0x12);

        let mut c = cpu_with(&[0x1F, 0x81]); // TFR A,X: mixed sizes
        assert_eq!(
            c.try_step(),
            Err(Trap::InvalidTfrPostbyte { pc: 0x1001, postbyte: 0x81, exg: false })
        );
    }

    #[test]
    fn indexed_modes_cycles_and_updates() {
        let mut c = cpu_with(&[0xA6, 0x84]);
        c.x = 0x2000;
        c.ram[0x2000] = 0x55;
        assert_eq!(c.step(), 4);
        assert_eq!(c.a, 0x55);

        let mut c = cpu_with(&[0xA6, 0x05]);
        c.x = 0x2000;
        c.ram[0x2005] = 0x66;
        assert_eq!(c.step(), 5);
        assert_eq!(c.a, 0x66);

        let mut c = cpu_with(&[0xA6, 0x1F]);
        c.x = 0x2001;
        c.ram[0x2000] = 0x77;
        assert_eq!(c.step(), 5);
        assert_eq!(c.a, 0x77);

        let mut c = cpu_with(&[0xA6, 0x88, 0x64]);
        c.x = 0x2000;
        c.ram[0x2064] = 0x88;
        assert_eq!(c.step(), 5);
        assert_eq!(c.a, 0x88);

        let mut c = cpu_with(&[0xA6, 0x89, 0x03, 0xE8]);
        c.x = 0x2000;
        c.ram[0x23E8] = 0x99;
        assert_eq!(c.step(), 8);
        assert_eq!(c.a, 0x99);

        // A/B/D accumulator offsets are signed (A/B) or modulo-16-bit (D).
        let mut c = cpu_with(&[0xA6, 0x86]);
        c.a = 0xFE;
        c.x = 0x2000;
        c.ram[0x1FFE] = 0x11;
        assert_eq!(c.step(), 5);
        assert_eq!(c.a, 0x11);

        let mut c = cpu_with(&[0xA6, 0x85]);
        c.b = 0x05;
        c.x = 0x2000;
        c.ram[0x2005] = 0x22;
        assert_eq!(c.step(), 5);
        assert_eq!(c.a, 0x22);

        let mut c = cpu_with(&[0xA6, 0x8B]);
        c.set_reg16(D, 0x0010);
        c.x = 0x2000;
        c.ram[0x2010] = 0x33;
        assert_eq!(c.step(), 8);
        assert_eq!(c.a, 0x33);

        // Auto increment/decrement: ,R+ / ,R++ / ,-R / ,--R timing 2/3/2/3 extra.
        let mut c = cpu_with(&[0xA6, 0x80]);
        c.x = 0x2000;
        c.ram[0x2000] = 0x44;
        assert_eq!(c.step(), 6);
        assert_eq!(c.a, 0x44);
        assert_eq!(c.x, 0x2001);

        let mut c = cpu_with(&[0xA6, 0x81]);
        c.x = 0x2000;
        c.ram[0x2000] = 0x45;
        assert_eq!(c.step(), 7);
        assert_eq!(c.a, 0x45);
        assert_eq!(c.x, 0x2002);

        let mut c = cpu_with(&[0xA6, 0x82]);
        c.x = 0x2001;
        c.ram[0x2000] = 0x46;
        assert_eq!(c.step(), 6);
        assert_eq!(c.a, 0x46);
        assert_eq!(c.x, 0x2000);

        let mut c = cpu_with(&[0xA6, 0x83]);
        c.x = 0x2002;
        c.ram[0x2000] = 0x47;
        assert_eq!(c.step(), 7);
        assert_eq!(c.a, 0x47);
        assert_eq!(c.x, 0x2000);

        let mut c = cpu_with(&[0xA6, 0xA0]); // LDA ,Y+
        c.y = 0x3000;
        c.ram[0x3000] = 0x48;
        assert_eq!(c.step(), 6);
        assert_eq!(c.a, 0x48);
        assert_eq!(c.y, 0x3001);

        // LEA timing is 4 + indexed extra; only LEAX/LEAY touch Z.
        let mut c = cpu_with(&[0x30, 0x05]);
        c.x = 0x2000;
        c.cc = CC_N | CC_C;
        assert_eq!(c.step(), 5);
        assert_eq!(c.x, 0x2005);
        assert_eq!(c.cc, CC_N | CC_C);

        let mut c = cpu_with(&[0x30, 0x84]);
        c.x = 0;
        c.cc = CC_N;
        assert_eq!(c.step(), 4);
        assert_eq!(c.x, 0);
        assert_eq!(c.cc, CC_N | CC_Z);

        let mut c = cpu_with(&[0x33, 0x5F]);
        c.u = 0x4E00;
        c.cc = CC_N | CC_C;
        assert_eq!(c.step(), 5);
        assert_eq!(c.u, 0x4DFF);
        assert_eq!(c.cc, CC_N | CC_C);

        let mut c = cpu_with(&[0x31, 0x3F]);
        c.y = 0;
        assert_eq!(c.step(), 5);
        assert_eq!(c.y, 0xFFFF);

        let mut c = cpu_with(&[0x30, 0x8B]);
        c.x = 0x1000;
        c.set_reg16(D, 0x0010);
        assert_eq!(c.step(), 8);
        assert_eq!(c.x, 0x1010);

        let mut c = cpu_with(&[0x32, 0x65]);
        c.s = 0x4F00;
        c.cc = CC_C;
        assert_eq!(c.step(), 5);
        assert_eq!(c.s, 0x4F05);
        assert_eq!(c.cc, CC_C);
    }

    #[test]
    fn indexed_indirect_pcr_and_traps() {
        let mut c = cpu_with(&[0xA6, 0x94]);
        c.x = 0x2000;
        c.ram[0x2000] = 0x23;
        c.ram[0x2001] = 0x45;
        c.ram[0x2345] = 0xAB;
        assert_eq!(c.step(), 7);
        assert_eq!(c.a, 0xAB);

        let mut c = cpu_with(&[0xA6, 0x91]); // LDA [,X++]
        c.x = 0x2000;
        c.ram[0x2000] = 0x23;
        c.ram[0x2001] = 0x45;
        c.ram[0x2345] = 0xAC;
        assert_eq!(c.step(), 10);
        assert_eq!(c.a, 0xAC);
        assert_eq!(c.x, 0x2002);

        let mut c = cpu_with(&[0xA6, 0x98, 0x05]); // LDA [5,X]
        c.x = 0x2000;
        c.ram[0x2005] = 0x23;
        c.ram[0x2006] = 0x45;
        c.ram[0x2345] = 0xAD;
        assert_eq!(c.step(), 8);
        assert_eq!(c.a, 0xAD);

        let mut c = cpu_with(&[0xA6, 0x9B]); // LDA [D,X]
        c.x = 0x2000;
        c.set_reg16(D, 0x0010);
        c.ram[0x2010] = 0x23;
        c.ram[0x2011] = 0x45;
        c.ram[0x2345] = 0xAE;
        assert_eq!(c.step(), 11);
        assert_eq!(c.a, 0xAE);

        let mut c = cpu_with(&[0xA6, 0x9F, 0x23, 0x45]); // LDA [$2345]
        c.ram[0x2345] = 0x30;
        c.ram[0x2346] = 0x00;
        c.ram[0x3000] = 0xCD;
        assert_eq!(c.step(), 9);
        assert_eq!(c.a, 0xCD);

        let mut c = cpu_with(&[0xA6, 0x99, 0x03, 0xE8]); // LDA [1000,X]
        c.x = 0x2000;
        c.ram[0x23E8] = 0x30;
        c.ram[0x23E9] = 0x00;
        c.ram[0x3000] = 0xEF;
        assert_eq!(c.step(), 11);
        assert_eq!(c.a, 0xEF);

        // PC-relative base is the address after the postbyte and offset bytes.
        let mut c = cpu_with(&[0xA6, 0x8C, 0x05]);
        c.ram[0x1008] = 0x5A;
        assert_eq!(c.step(), 5);
        assert_eq!(c.a, 0x5A);

        let mut c = cpu_with(&[0xA6, 0x8D, 0x01, 0x00]);
        c.ram[0x1104] = 0x5B;
        assert_eq!(c.step(), 9);
        assert_eq!(c.a, 0x5B);

        let mut c = cpu_with(&[0xA6, 0x9C, 0x05]); // LDA [5,PCR]
        c.ram[0x1008] = 0x23;
        c.ram[0x1009] = 0x45;
        c.ram[0x2345] = 0x6B;
        assert_eq!(c.step(), 8);
        assert_eq!(c.a, 0x6B);

        let mut c = cpu_with(&[0xA6, 0x9D, 0x01, 0x00]); // LDA [0x100,PCR]
        c.ram[0x1104] = 0x23;
        c.ram[0x1105] = 0x45;
        c.ram[0x2345] = 0x6C;
        assert_eq!(c.step(), 12);
        assert_eq!(c.a, 0x6C);

        let mut c = cpu_with(&[0xA6, 0x9E]);
        assert_eq!(
            c.try_step(),
            Err(Trap::InvalidIndexedPostbyte { pc: 0x1001, postbyte: 0x9E })
        );
        let mut c = cpu_with(&[0xA6, 0x90]); // [,X+] is not a legal indirect form
        assert_eq!(
            c.try_step(),
            Err(Trap::InvalidIndexedPostbyte { pc: 0x1001, postbyte: 0x90 })
        );
    }

    #[test]
    fn traps_write_trace_and_coverage_table() {
        let mut c = cpu_with(&[0x01]);
        assert_eq!(
            c.try_step(),
            Err(Trap::IllegalOpcode { pc: 0x1000, opcode: 0x01 })
        );

        let mut c = cpu_with(&[0x3F]);
        assert_eq!(
            c.try_step(),
            Err(Trap::UnsupportedInstruction { pc: 0x1000, opcode: 0x3F, mnemonic: "SWI" })
        );
        let mut c = cpu_with(&[0x10, 0x3F]);
        assert_eq!(
            c.try_step(),
            Err(Trap::UnsupportedInstruction { pc: 0x1000, opcode: 0x13F, mnemonic: "SWI2" })
        );
        let mut c = cpu_with(&[0x11, 0x3F]);
        assert_eq!(
            c.try_step(),
            Err(Trap::UnsupportedInstruction { pc: 0x1000, opcode: 0x23F, mnemonic: "SWI3" })
        );
        let mut c = cpu_with(&[0x13]);
        assert_eq!(
            c.try_step(),
            Err(Trap::UnsupportedInstruction { pc: 0x1000, opcode: 0x13, mnemonic: "SYNC" })
        );

        // DAC write snooping: timestamp is the cycle count after the store.
        let mut c = cpu_with(&[0xB7, 0xA7, 0xCD]);
        c.a = 0x2A;
        assert_eq!(c.step(), 5);
        let w = c.writes();
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].cycle, 5);
        assert_eq!(w[0].pc, 0x1000);
        assert_eq!(w[0].addr, DAC_DATA);
        assert_eq!(w[0].value, 0x2A);

        let ops = implemented_opcodes();
        assert!(ops.windows(2).all(|w| w[0].0 < w[1].0), "table must be sorted and unique");
        assert_eq!(opcode_mnemonic(0x26), Some("BNE"));
        assert_eq!(opcode_mnemonic(0x183), Some("CMPD"));
        assert_eq!(opcode_mnemonic(0x283), Some("CMPU"));
        assert_eq!(opcode_mnemonic(0x1DE), Some("LDS"));
        assert_eq!(unsupported_opcodes().len(), 6);
    }

    #[test]
    fn banked_window_is_physical_and_gated() {
        let mut c = Cpu::new();
        c.enable_banked_ram(0, true, BANK_READ_FAKE);
        // LDA #6 / STA $A7E5 / LDA #$2A / STA $6000 / LDA #$55 / STA $8000
        c.load(
            0x1000,
            &[
                0x86, 0x06, 0xB7, 0xA7, 0xE5, 0x86, 0x2A, 0xB7, 0x60, 0x00, 0x86, 0x55, 0xB7,
                0x80, 0x00,
            ],
        );
        c.pc = 0x1000;
        for _ in 0..6 {
            c.step();
        }
        assert_eq!(c.read8(BANK_REG), 6, "$A7E5 reads the live page");
        assert_eq!(c.read8(BANK_ENABLE_REG), BANK_READ_FAKE);
        {
            let b = c.bank().expect("banked ram");
            assert_eq!(b.page, 6);
            // $6000 is the second half of the page, $8000 the first half.
            assert_eq!(b.read_phys(6, 0x2000), 0x2A);
            assert_eq!(b.read_phys(6, 0x0000), 0x55);
            assert_eq!(b.window_writes, 2);
        }
        // Register writes do not echo into the flat RAM behind $A7E5/$A7E7.
        assert_eq!(c.ram[BANK_REG as usize], 0);
        assert_eq!(c.ram[BANK_ENABLE_REG as usize], 0);

        // Page 3 is independent; switching back returns to page 6's bytes.
        c.load(0x2000, &[0x86, 0x03, 0xB7, 0xA7, 0xE5, 0x86, 0x77, 0xB7, 0x80, 0x00]);
        c.pc = 0x2000;
        for _ in 0..5 {
            c.step();
        }
        assert_eq!(c.read8(0x8000), 0x77);
        assert_eq!(c.read8(0x6000), 0x00);
        c.load(0x3000, &[0x86, 0x06, 0xB7, 0xA7, 0xE5]);
        c.pc = 0x3000;
        for _ in 0..3 {
            c.step();
        }
        assert_eq!(c.read8(0x8000), 0x55);
        assert_eq!(c.read8(0x6000), 0x2A);

        // Last window read/writes are traced at their CPU addresses.
        c.load(0x4000, &[0x86, 0x11, 0xB7, 0x9F, 0xFF]);
        c.pc = 0x4000;
        c.step();
        c.step();
        let w = c.writes();
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].addr, 0x9FFF);
        assert_eq!(w[0].value, 0x11);
        assert_eq!(c.bank().unwrap().read_phys(6, 0x1FFF), 0x11);
        // $9FFF is the inclusive upper edge of the bank window; $A000 is
        // outside it and stays on flat RAM.
        assert_eq!(c.read8(0x9FFF), 0x11);
        assert_eq!(
            c.bank().unwrap().window_phys(0x9FFF),
            6 * BANK_PAGE_STRIDE + 0x1FFF
        );
        assert_eq!(c.read8(0xA000), c.ram[0xA000]);

        // Closing the $A7E7 bit-4 gate makes $A7E5 writes no-ops, while the
        // window keeps reading the page that was already mapped.
        c.load(0x5000, &[0x86, 0x00, 0xB7, 0xA7, 0xE7, 0x86, 0x02, 0xB7, 0xA7, 0xE5]);
        c.pc = 0x5000;
        for _ in 0..6 {
            c.step();
        }
        let b = c.bank().unwrap();
        assert_eq!(b.page, 6);
        assert!(!b.write_enable);
        assert_eq!(b.writes_ignored, 1);
        assert_eq!(c.read8(0x8000), 0x55);

        // Bit 4 re-opens the gate and the low three bits select the page.
        c.load(0x4200, &[0x86, 0x10, 0xB7, 0xA7, 0xE7, 0x86, 0x0B, 0xB7, 0xA7, 0xE5]);
        c.pc = 0x4200;
        for _ in 0..6 {
            c.step();
        }
        assert_eq!(c.bank().unwrap().page, 3);
    }
}
