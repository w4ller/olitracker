#!/usr/bin/env python3
"""cycle6809.py - derive 6809 cycle costs from an asm6809 listing.

Reads the listing produced by

    asm6809 <player>.asm -o <player>.bin -l <player>.lst

and prices instructions from the MC6809E datasheet timing tables. It never
trusts a hand count: every number is summed from the opcodes and addressing
modes that actually appear in the listing, and the per-instruction breakdown is
printed so the total is auditable line by line.

Two questions it answers for the olitracker3v players:

  --loop LABEL    the steady-state cost of one MainLoop iteration, i.e. the
                  number of CPU cycles between two DAC writes. This is the
                  `tick_cycles` value that drives pitch (see
                  docs/PLAYER_TIMING.md). The listing for a MainLoop is a
                  straight run that ends in a branch back to LABEL; that
                  loop-back path (and its breakdown) is the tick. A row-boundary
                  path (branch not taken, runs the row code, JMPs back) is also
                  reported but is NOT the tick.

  --entry LABEL   every path from LABEL to its RTS, grouped by cycle cost. Used
                  for row_overhead_cycles (oliv3_NextRow) and as an isochrony
                  check (oliv3_ProcessTick must be constant on every path).
                  JSR/BSR are straight-line edges: only the JSR instruction is
                  priced, the callee body is not inlined (same convention as the
                  project's own check_cycles_fx06.js, because that is what the
                  exporter's C_ROW placeholder measures).

Usage:
  python3 tools/cycle6809.py --lst target/asm/main.lst --loop oliv3_MainLoop
  python3 tools/cycle6809.py --lst target/asm/main.lst --loop oliv3_MainLoop --expect 160
  python3 tools/cycle6809.py --lst target/asm/main.lst --entry oliv3_NextRow
  python3 tools/cycle6809.py --lst target/asm/main_pcm_loop_fx06.lst \\
          --entry oliv3_ProcessTick --expect 311
  python3 tools/cycle6809.py --selftest

Exit code 0 -> measured cost matches --expect (or, without --expect, a single
               unambiguous value was found).
Exit code 1 -> mismatch, unparsable listing, or an unpriceable instruction.
"""

import argparse
import re
import sys

# ---------------------------------------------------------------------------
# 6809 cycle table (MC6809E datasheet, M6809PM Appendix D).
#
# A row's *idx* value is the base cost with NO index offset (",R"); the cost of
# any offset / auto-inc-dec / indirect postbyte variation is added on top by
# indexed_extra(), from M6809PM Appendix F Table F-2 "Indexed Addressing Mode
# Data". LEA (indexed only) has base 4. So e.g. "LEAU -1,U" (33 5F: 5-bit
# offset, +1) = 4 + 1 = 5, and "LEAX D,X" (30 8B: D accumulator offset, +4)
# = 4 + 4 = 8. Page-2 / page-3 instructions (0x10 / 0x11 prefix) cost one / two
# cycles more than their page-1 twins, which is why e.g. LDX direct = 5 but
# CMPD direct = 7, and why LDU (page-1, CE/DE/EE/FE) is a cycle cheaper than
# LDS (page-2, 10 CE/DE/EE/FE).
# ---------------------------------------------------------------------------
CYCLES = {
    "LDA": {"imm": 2, "dir": 4, "idx": 4, "ext": 5},
    "LDB": {"imm": 2, "dir": 4, "idx": 4, "ext": 5},
    "LDD": {"imm": 3, "dir": 5, "idx": 5, "ext": 6},
    # LDX (page-1: 8E/9E/AE/BE) and LDU (page-1: CE/DE/EE/FE) share 3/5/5/6.
    # LDY (page-2: 10 8E..) and LDS (page-2: 10 CE..) are +1: 4/6/6/7.
    "LDX": {"imm": 3, "dir": 5, "idx": 5, "ext": 6},
    "LDY": {"imm": 4, "dir": 6, "idx": 6, "ext": 7},
    "LDU": {"imm": 3, "dir": 5, "idx": 5, "ext": 6},
    "LDS": {"imm": 4, "dir": 6, "idx": 6, "ext": 7},

    "STA": {"dir": 4, "idx": 4, "ext": 5},
    "STB": {"dir": 4, "idx": 4, "ext": 5},
    "STD": {"dir": 5, "idx": 5, "ext": 6},
    # STX (page-1: 9F/AF/BF) and STU (page-1: DF/EF/FF) are 5/5/6.
    # STY (page-2: 10 9F..) and STS (page-2: 10 DF..) are +1: 6/6/7.
    "STX": {"dir": 5, "idx": 5, "ext": 6},
    "STY": {"dir": 6, "idx": 6, "ext": 7},
    "STU": {"dir": 5, "idx": 5, "ext": 6},
    "STS": {"dir": 6, "idx": 6, "ext": 7},

    "ADDA": {"imm": 2, "dir": 4, "idx": 4, "ext": 5},
    "ADDB": {"imm": 2, "dir": 4, "idx": 4, "ext": 5},
    "ADCA": {"imm": 2, "dir": 4, "idx": 4, "ext": 5},
    "ADCB": {"imm": 2, "dir": 4, "idx": 4, "ext": 5},
    "ADDD": {"imm": 4, "dir": 6, "idx": 6, "ext": 7},
    "SUBA": {"imm": 2, "dir": 4, "idx": 4, "ext": 5},
    "SUBB": {"imm": 2, "dir": 4, "idx": 4, "ext": 5},
    "SBCA": {"imm": 2, "dir": 4, "idx": 4, "ext": 5},
    "SBCB": {"imm": 2, "dir": 4, "idx": 4, "ext": 5},
    "SUBD": {"imm": 4, "dir": 6, "idx": 6, "ext": 7},
    "CMPA": {"imm": 2, "dir": 4, "idx": 4, "ext": 5},
    "CMPB": {"imm": 2, "dir": 4, "idx": 4, "ext": 5},
    # CMPX (page-1: 8C/9C/AC/BC) is 4/6/6/7.
    # CMPD/CMPY (page-2: 10 8x) and CMPU/CMPS (page-3: 11 8x) are 5/7/7/8.
    "CMPD": {"imm": 5, "dir": 7, "idx": 7, "ext": 8},
    "CMPX": {"imm": 4, "dir": 6, "idx": 6, "ext": 7},
    "CMPY": {"imm": 5, "dir": 7, "idx": 7, "ext": 8},
    "CMPU": {"imm": 5, "dir": 7, "idx": 7, "ext": 8},
    "CMPS": {"imm": 5, "dir": 7, "idx": 7, "ext": 8},
    "ANDA": {"imm": 2, "dir": 4, "idx": 4, "ext": 5},
    "ANDB": {"imm": 2, "dir": 4, "idx": 4, "ext": 5},
    "ORA": {"imm": 2, "dir": 4, "idx": 4, "ext": 5},
    "ORB": {"imm": 2, "dir": 4, "idx": 4, "ext": 5},
    "EORA": {"imm": 2, "dir": 4, "idx": 4, "ext": 5},
    "EORB": {"imm": 2, "dir": 4, "idx": 4, "ext": 5},
    "BITA": {"imm": 2, "dir": 4, "idx": 4, "ext": 5},
    "BITB": {"imm": 2, "dir": 4, "idx": 4, "ext": 5},
    "ANDCC": {"imm": 3},
    "ORCC": {"imm": 3},

    "INC": {"dir": 6, "idx": 6, "ext": 7},
    "DEC": {"dir": 6, "idx": 6, "ext": 7},
    "TST": {"dir": 6, "idx": 6, "ext": 7},
    "CLR": {"dir": 6, "idx": 6, "ext": 7},
    "NEG": {"dir": 6, "idx": 6, "ext": 7},
    "COM": {"dir": 6, "idx": 6, "ext": 7},

    "JMP": {"dir": 3, "idx": 3, "ext": 4},
    "JSR": {"dir": 7, "idx": 7, "ext": 8},
    "BSR": {"rel": 7},

    "NOP": {"inh": 2},
    "RTS": {"inh": 5},
    "RTI": {"inh": 6},
    "SWI": {"inh": 19},
    "SWI2": {"inh": 20},
    "SWI3": {"inh": 20},
    "SYNC": {"inh": 4},
    "SEX": {"inh": 2},
    "MUL": {"inh": 11},
    "ABX": {"inh": 3},
    "DAA": {"inh": 2},
    "TFR": {"inh": 6},
    "EXG": {"inh": 8},

    # LEA family: indexed only, base 4 (+ indexed extra).
    "LEAX": {"idx": 4},
    "LEAY": {"idx": 4},
    "LEAS": {"idx": 4},
    "LEAU": {"idx": 4},

    "LSRA": {"inh": 2}, "LSLA": {"inh": 2}, "LSRB": {"inh": 2}, "LSLB": {"inh": 2},
    "ASRA": {"inh": 2}, "ASLA": {"inh": 2}, "ASRB": {"inh": 2}, "ASLB": {"inh": 2},
    "RORA": {"inh": 2}, "ROLA": {"inh": 2}, "RORB": {"inh": 2}, "ROLB": {"inh": 2},
    "DECA": {"inh": 2}, "DECB": {"inh": 2}, "INCA": {"inh": 2}, "INCB": {"inh": 2},
    "NEGA": {"inh": 2}, "NEGB": {"inh": 2}, "COMA": {"inh": 2}, "COMB": {"inh": 2},
    "CLRA": {"inh": 2}, "CLRB": {"inh": 2}, "TSTA": {"inh": 2}, "TSTB": {"inh": 2},

    "BRA": {"rel": 3}, "BRN": {"rel": 3},
    "BEQ": {"rel": 3}, "BNE": {"rel": 3},
    "BCC": {"rel": 3}, "BCS": {"rel": 3}, "BHS": {"rel": 3}, "BLO": {"rel": 3},
    "BHI": {"rel": 3}, "BLS": {"rel": 3}, "BMI": {"rel": 3}, "BPL": {"rel": 3},
    "BVC": {"rel": 3}, "BVS": {"rel": 3},
    "LBRA": {"rel": 5}, "LBSR": {"rel": 9},
    "LBEQ": {"rel": 5}, "LBNE": {"rel": 5},
    "LBCC": {"rel": 5}, "LBCS": {"rel": 5}, "LBHS": {"rel": 5}, "LBLO": {"rel": 5},
    "LBHI": {"rel": 5}, "LBLS": {"rel": 5}, "LBMI": {"rel": 5}, "LBPL": {"rel": 5},
    "LBVC": {"rel": 5}, "LBVS": {"rel": 5},

    # Push/pull: 5 cycles + one per BYTE transferred (see push_pull_bytes).
    "PSHS": {"inh": 5}, "PULS": {"inh": 5}, "PSHU": {"inh": 5}, "PULU": {"inh": 5},
}

PUSH_PULL = {"PSHS", "PULS", "PSHU", "PULU"}
REG_BYTES = {"A": 1, "B": 1, "D": 2, "X": 2, "Y": 2, "U": 2, "S": 2, "PC": 2, "CC": 1, "DP": 1}
LEA = {"LEAX", "LEAY", "LEAS", "LEAU"}
REG_ONLY = {"TFR", "EXG"}


# ---------------------------------------------------------------------------
# Operand classification
# ---------------------------------------------------------------------------
def strip_comment(text):
    i = text.find(";")
    return (text[:i] if i >= 0 else text).strip()


def push_pull_bytes(mnemonic, operand):
    """PSHS/PULS/PSHU/PULU cost 5 + one per byte moved. Returns (bytes, error)."""
    op = operand.strip()
    if op == "":
        return None, "%s needs a register list" % mnemonic
    regs = [s.strip() for s in op.split(",")]
    total = 0
    seen = set()
    for r in regs:
        if r == "":
            return None, '%s with an empty register in "%s"' % (mnemonic, operand)
        up = r.upper()
        w = REG_BYTES.get(up)
        if w is None:
            return None, '%s: unknown register "%s"' % (mnemonic, r)
        if up in seen:
            return None, '%s: duplicate register "%s"' % (mnemonic, r)
        if up == "D" and ("A" in seen or "B" in seen):
            return None, "%s: D cannot be mixed with A/B" % mnemonic
        if up in ("A", "B") and "D" in seen:
            return None, "%s: A/B cannot be mixed with D" % mnemonic
        seen.add(up)
        total += w
    return total, None


def addressing_mode(mnemonic, operand):
    spec = CYCLES.get(mnemonic)
    if spec is None:
        return None
    if "rel" in spec:
        return "rel"
    if mnemonic in REG_ONLY or mnemonic in PUSH_PULL:
        return "inh"
    if mnemonic in LEA:
        return "idx"
    op = operand.strip()
    if "inh" in spec and op == "":
        return "inh"
    if op == "":
        return "inh" if "inh" in spec else None
    if op.startswith("#"):
        return "imm"
    if op.startswith("<"):
        return "dir"
    if op.startswith(">"):
        return "ext"
    if "[" in op or "," in op:
        return "idx"
    return "ext"  # a bare symbol assembles to extended/absolute


def indexed_extra(operand):
    """Extra cycles added on top of a row's idx base, per M6809PM Table F-2.

    Table F-2 (Indexed Addressing Mode Data), non-indirect:
        ,R   0 | n,R 5-bit 1 | n,R 8-bit 1 | n,R 16-bit 4
        A,R  1 | B,R   1     | D,R      4
        ,R+  2 | ,R++  3     | ,-R  2 | ,--R  3
        n,PCR 8-bit 1 | n,PCR 16-bit 5
    Indirect:
        [,R] 3 | [n,R] 8-bit 4 | [n,R] 16-bit 7
        [A,R] 4 | [B,R] 4 | [D,R] 7
        [,R++] 6 | [,--R] 6 | [n,PCR] 8-bit 4 | [n,PCR] 16-bit 8
        [n] extended indirect 5
    """
    op = operand.strip()

    def _int(tok):
        try:
            return int(tok, 0)
        except ValueError:
            return None

    # --- Indirect postbyte: the operand is wrapped in [ ... ] --------------
    if op.startswith("["):
        inner = op.strip("[]").strip()
        parts = [s.strip() for s in inner.split(",")]
        if len(parts) == 1:
            # [n] extended indirect: 16-bit absolute address, +5.
            return 5
        if len(parts) != 2:
            return None
        offset, reg = parts[0], parts[1]
        up = reg.upper()
        if up == "PCR":
            v = _int(offset)
            if v is None:
                return None
            return 4 if -128 <= v <= 127 else 8
        if offset == "":
            if reg.startswith("--") or reg.endswith("++"):
                return 6  # [,--R]  [,R++]
            return 3  # [,R]
        up_off = offset.upper()
        if up_off in ("A", "B"):
            return 4  # [A,R]  [B,R]
        if up_off == "D":
            return 7  # [D,R]
        v = _int(offset)
        if v is None:
            return None
        return 4 if -128 <= v <= 127 else 7  # [n,R] 8-bit / 16-bit

    # --- Non-indirect postbyte --------------------------------------------
    parts = [s.strip() for s in op.split(",")]
    if len(parts) != 2:
        return None
    offset, reg = parts[0], parts[1]
    up = reg.upper()
    if up == "PCR":
        v = _int(offset)
        if v is None:
            return None
        return 1 if -128 <= v <= 127 else 5  # PCR 8-bit / 16-bit
    up_off = offset.upper()
    if up_off in ("A", "B"):
        return 1  # A,R  B,R
    if up_off == "D":
        return 4  # D,R
    if offset == "":
        if reg.startswith("--"):
            return 3  # ,--R
        if reg.startswith("-"):
            return 2  # ,-R
        if reg.endswith("++"):
            return 3  # ,R++
        if reg.endswith("+"):
            return 2  # ,R+
        return 0  # ,R
    v = _int(offset)
    if v is None:
        return None
    if -16 <= v <= 15:
        return 1  # 5-bit constant offset
    if -128 <= v <= 127:
        return 1  # 8-bit constant offset
    return 4  # 16-bit constant offset


def instruction_cycles(mnemonic, operand):
    """Return (cycles, mode) or (None, error-string)."""
    spec = CYCLES.get(mnemonic)
    if spec is None:
        return None, "unknown mnemonic %s" % mnemonic
    mode = addressing_mode(mnemonic, operand)
    if mode is None:
        return None, 'cannot classify operand "%s" for %s' % (operand, mnemonic)
    if mode == "rel":
        return spec["rel"], mode
    if mode == "inh":
        if mnemonic in PUSH_PULL:
            nbytes, err = push_pull_bytes(mnemonic, operand)
            if err:
                return None, err
            return 5 + nbytes, mode
        if "inh" not in spec:
            return None, "%s is not an inherent instruction" % mnemonic
        return spec["inh"], mode
    if mode == "imm":
        if "imm" not in spec:
            return None, "%s has no immediate form" % mnemonic
        return spec["imm"], mode
    if mode == "dir":
        if "dir" not in spec:
            return None, "%s has no direct form" % mnemonic
        return spec["dir"], mode
    if mode == "ext":
        if "ext" not in spec:
            return None, "%s has no extended form" % mnemonic
        return spec["ext"], mode
    if "idx" not in spec:
        return None, "%s has no indexed form" % mnemonic
    extra = indexed_extra(operand)
    if extra is None:
        return None, 'cannot price indexed operand "%s" for %s' % (operand, mnemonic)
    return spec["idx"] + extra, "idx"


# ---------------------------------------------------------------------------
# Self-test of the timing table (runs before any listing is opened).
# ---------------------------------------------------------------------------
def self_test():
    # (mnemonic, operand, expected cycles). Every number is a M6809PM
    # Appendix D base cost plus, for indexed operands, the Appendix F Table
    # F-2 postbyte extra. The comment names the real opcode/postbyte asm6809
    # emits, so this pins BOTH the base table and indexed_extra() at once. If
    # one of these drifts, every tick total the tool reports is a lie.
    cases = [
        # Inherent / relative / register-transfer.
        ("NOP", "", 2),               # 12
        ("RTS", "", 5),               # 39
        ("MUL", "", 11),              # 3D
        ("ABX", "", 3),               # 3A
        ("TFR", "D,X", 6),            # 1F
        ("EXG", "D,X", 8),            # 1E
        # 8-bit load / store: page-1 base costs.
        ("LDA", "<$30", 4),           # 96 dir
        ("LDA", ">$8000", 5),         # B6 ext
        ("LDB", "<foo", 4),           # D6 dir
        ("LDD", ",X", 5),             # EC 84
        ("LDD", "<foo", 5),           # DC dir
        ("LDD", ">$8000", 6),         # FC ext
        ("STA", ">$A7CD", 5),         # B7 ext
        ("STB", "<foo", 4),           # D7 dir
        ("STD", "<foo", 5),           # DD dir
        ("ADDD", ",S++", 9),          # E3 81: base 6 + auto-inc-2 (3)
        ("ADDD", "<foo", 6),          # D3 dir
        ("SUBD", "4,X", 7),           # A3 04: base 6 + 5-bit (1)
        # 16-bit index-register load/store: page-1 base 5, page-2 base 6.
        ("LDX", "<foo", 5),           # 9E dir  (page-1 twin of LDY, NOT 6)
        ("LDX", ",X", 5),             # AE 84
        ("LDX", "256,X", 9),          # AE 89 ..: base 5 + 16-bit offset (4)
        ("LDU", "#0", 3),             # CE imm  (page-1 twin of LDS, NOT 4)
        ("LDU", "<foo", 5),           # DE dir
        ("STX", "<foo", 5),           # 9F dir
        ("STU", "<foo", 5),           # DF dir
        ("STX", ",Y++", 8),           # AF 21: base 5 + auto-inc-2 (3)
        # Compare family: page-1 CMPX 6/7, page-2/3 CMP* 7/8.
        ("CMPA", "#0", 2),            # 81
        ("CMPD", "#0", 5),            # 1083 imm
        ("CMPD", "<foo", 7),          # 1093 dir (page-2, +1 vs LDX)
        ("CMPX", "#0", 4),            # 8C imm (page-1)
        ("CMPX", "<foo", 6),          # 9C dir
        ("CMPY", "<foo", 7),          # 109C dir
        ("CMPU", "<foo", 7),          # 1193 dir (page-3)
        ("CMPS", "<foo", 7),          # 119C dir (page-3)
        # LEA family: indexed only, base 4 + Table F-2 postbyte extra.
        ("LEAU", "-1,U", 5),          # 33 5F: 5-bit (1)
        ("LEAU", ",U", 4),            # 33 C4: no offset (0)
        ("LEAX", "5,X", 5),           # 30 05: 5-bit (1)
        ("LEAX", "A,X", 5),           # 30 86: A acc (1)
        ("LEAX", "D,X", 8),           # 30 8B: D acc (4)
        ("LEAX", "100,X", 5),         # 30 88 64: 8-bit (1)
        ("LEAX", "1000,X", 8),        # 30 89 ..: 16-bit (4)
        # Indexed ALU addressing variants on LDA (base 4).
        ("LDA", ",X", 4),             # A6 84: no offset (0)
        ("LDA", "A,X", 5),            # A6 86: A acc (1)
        ("LDA", "B,X", 5),            # A6 85: B acc (1)
        ("LDA", "D,X", 8),            # A6 8B: D acc (4)
        ("LDA", ",X+", 6),            # A6 80: auto-inc-1 (2)
        ("LDA", "[$1234]", 9),        # A6 9F ..: extended indirect (5)
        ("LDA", "[D,X]", 11),         # A6 DB: indirect D acc (7)
        ("LDA", "100,PCR", 5),        # A6 8C ..: PCR 8-bit (1)
        # Condition-code logic and the stack.
        ("ANDCC", "#$10", 3),         # 1C imm (NOT 1)
        ("ORCC", "#$50", 3),          # 1A imm (NOT 1)
        ("PSHS", "A", 6),             # 34 5 + 1 byte
        ("PSHS", "D", 7),             # 34 5 + 2 bytes
        ("PSHS", "X,Y,U", 11),        # 34 5 + 6 bytes
        ("PULS", "A,B,CC", 8),        # 35 5 + 3 bytes
        # Shift/clear/inc: inherent 2, memory dir 6 / idx 6 / ext 7.
        ("CLRA", "", 2),              # 4F
        ("CLR", "<foo", 6),           # 0F dir
        ("INC", ",X", 6),             # 6C 84
    ]
    bad = []
    for m, o, want in cases:
        got, mode = instruction_cycles(m, o)
        if got is None:
            bad.append("%s %s: %s" % (m, o, mode))
        elif got != want:
            bad.append("%s %s: %d != %d" % (m, o, got, want))
    if bad:
        print("SELF-TEST FAIL (cycle table):", file=sys.stderr)
        for b in bad:
            print("  " + b, file=sys.stderr)
        return False
    print("self-test: cycle table ok (%d cases: LDA A,X=5, LEAX D,X=8, "
          "LEAU -1,U=5, LDX dir=5, CMPD dir=7)" % len(cases))
    return True


# ---------------------------------------------------------------------------
# Listing parser (asm6809 format).
#   "30C7 DC00                     LDD     <oliv3_phase0"
#   "30C7                  oliv3_MainLoop:"
# i.e. 4-hex address, the assembled bytes as a contiguous run of hex digits,
# then optionally the mnemonic + operand.
# ---------------------------------------------------------------------------
def parse_listing(path):
    with open(path, "r", encoding="utf-8") as fh:
        lines = fh.read().splitlines()
    instructions = []
    labels = {}
    for i, line in enumerate(lines):
        m = re.match(r"^([0-9A-Fa-f]{4})(.*)$", line)
        if not m:
            continue
        addr = int(m.group(1), 16)
        rest = m.group(2).lstrip()

        nbytes = None
        bm = re.match(r"^(?:[0-9A-Fa-f]{2})+(?=\s|$)", rest)
        if bm:
            nbytes = len(bm.group(0)) // 2
            rest = rest[len(bm.group(0)):].lstrip()

        text = strip_comment(rest)
        if text == "":
            continue

        lm = re.match(r"^([A-Za-z_.][A-Za-z0-9_.]*):(.*)$", text)
        if lm:
            labels[lm.group(1)] = addr
            text = lm.group(2).strip()
            if text == "":
                continue

        im = re.match(r"^([A-Za-z][A-Za-z0-9_]*)\s*(.*)$", text)
        if not im:
            continue
        mnemonic = im.group(1).upper()
        operand = im.group(2).strip()
        if mnemonic not in CYCLES:
            continue  # directive or data byte line, not an instruction

        instructions.append({
            "addr": addr,
            "len": nbytes,
            "mnemonic": mnemonic,
            "operand": operand,
            "lst_line": i + 1,
        })

    for i, ins in enumerate(instructions):
        ins["next_addr"] = instructions[i + 1]["addr"] if i + 1 < len(instructions) else None
    return instructions, labels


# ---------------------------------------------------------------------------
# Control-flow graph (built lazily; only reachable instructions are priced).
# ---------------------------------------------------------------------------
def is_branch(m):
    spec = CYCLES.get(m)
    return spec is not None and "rel" in spec


def is_unconditional(m):
    return m in ("BRA", "LBRA", "JMP", "LBSR")


def is_terminal(m):
    return m in ("RTS", "RTI")


class Graph:
    def __init__(self, instructions, labels, errors):
        self.instrs = instructions
        self.labels = labels
        self.errors = errors
        self.index_by_addr = {}
        for i, ins in enumerate(instructions):
            self.index_by_addr.setdefault(ins["addr"], i)
        self._cache = {}

    def resolve_target(self, ins):
        op = ins["operand"].strip()
        if op in self.labels:
            return self.labels[op]
        m = re.match(r"^([A-Za-z_.][A-Za-z0-9_.]*)([+-]\d+)$", op)
        if m and m.group(1) in self.labels:
            return (self.labels[m.group(1)] + int(m.group(2), 10)) & 0xFFFF
        if re.match(r"^[0-9]+$", op):
            return int(op)
        return None

    def successors(self, i):
        if i in self._cache:
            return self._cache[i]
        ins = self.instrs[i]
        out = []
        mn = ins["mnemonic"]

        if is_terminal(mn):
            self._cache[i] = out
            return out

        if is_branch(mn):
            target = self.resolve_target(ins)
            if target is None:
                self.errors.append('line %d: cannot resolve branch target "%s"' % (ins["lst_line"], ins["operand"]))
            elif target not in self.index_by_addr:
                self.errors.append("line %d: branch target 0x%04X is not an instruction" % (ins["lst_line"], target))
            else:
                out.append(self.index_by_addr[target])
            if not is_unconditional(mn) and mn != "BSR":
                if i + 1 >= len(self.instrs):
                    self.errors.append("line %d: conditional branch at end of listing" % ins["lst_line"])
                else:
                    out.append(i + 1)
        else:
            # JSR/BSR are straight-line edges: the callee body is not inlined.
            if i + 1 >= len(self.instrs):
                self.errors.append("line %d: instruction falls off the end of the listing" % ins["lst_line"])
            else:
                nxt = self.instrs[i + 1]
                if ins["len"] is not None and nxt["addr"] != ins["addr"] + ins["len"]:
                    self.errors.append(
                        "line %d: address gap after %s (0x%04X+%d != 0x%04X) - a directive/unknown opcode sits in the fall-through path"
                        % (ins["lst_line"], mn, ins["addr"], ins["len"], nxt["addr"])
                    )
                out.append(i + 1)

        self._cache[i] = out
        return out


# ---------------------------------------------------------------------------
# Path enumeration
# ---------------------------------------------------------------------------
def node_label(ins):
    return "%s %s" % (ins["mnemonic"], ins["operand"]) if ins["operand"] else ins["mnemonic"]


def price(ins, errors):
    cy, val = instruction_cycles(ins["mnemonic"], ins["operand"])
    if cy is None:
        errors.append("line %d: %s" % (ins["lst_line"], val))
    return cy


def enumerate_paths_to_terminal(graph, entry_index, errors, max_paths=200000):
    """All paths from entry to a terminal (RTS/RTI). Returns [(cost, trail)]."""
    paths = []
    stack = [(entry_index, 0, [])]
    steps = 0
    while stack:
        node, cost, trail = stack.pop()
        steps += 1
        if steps > 2_000_000:
            errors.append("path enumeration exceeded the step budget")
            break
        ins = graph.instrs[node]
        cy = price(ins, errors)
        if cy is None:
            continue
        total = cost + cy
        newtrail = trail + [(node_label(ins), cy)]
        outs = graph.successors(node)
        if not outs:
            if not is_terminal(ins["mnemonic"]):
                errors.append("line %d: path ends on %s without RTS" % (ins["lst_line"], ins["mnemonic"]))
                continue
            paths.append((total, newtrail))
            if len(paths) > max_paths:
                errors.append("more than %d paths - refusing to continue" % max_paths)
                break
            continue
        for nxt in outs:
            stack.append((nxt, total, newtrail))
    return paths


def enumerate_loop(graph, entry_index, errors, max_paths=200000):
    """Paths from a MainLoop entry that branch back to it.

    Returns [(cost, kind, trail)] where kind is 'loop' (a real loop-back that
    closes one MainLoop iteration), 'back-edge' (a nested loop we stop at),
    'exit' (left the loop) or 'deadend'. Only 'loop' paths are iterations.
    """
    results = []
    stack = [(entry_index, 0, [], frozenset())]
    steps = 0
    while stack:
        node, cost, trail, path = stack.pop()
        steps += 1
        if steps > 2_000_000:
            errors.append("loop enumeration exceeded the step budget")
            break
        ins = graph.instrs[node]
        cy = price(ins, errors)
        if cy is None:
            continue
        total = cost + cy
        newtrail = trail + [(node_label(ins), cy)]
        newpath = path | {node}
        looped = False
        cont = []
        for o in graph.successors(node):
            if o == entry_index:
                looped = True
            elif o in newpath:
                results.append((total, "back-edge", newtrail))
            else:
                cont.append(o)
        if looped:
            results.append((total, "loop", newtrail))
        if not cont:
            if not looped:
                kind = "exit" if is_terminal(ins["mnemonic"]) else "deadend"
                results.append((total, kind, newtrail))
            continue
        if len(results) > max_paths:
            errors.append("more than %d loop paths - refusing to continue" % max_paths)
            break
        for o in cont:
            stack.append((o, total, newtrail, newpath))
    return results


def print_breakdown(trail):
    for text, cy in trail:
        print("  %-32s %3d" % (text, cy))
    print("  %-32s %3d" % ("----- total", sum(c for _, c in trail)))


def entry_index(graph, labels, name, errors):
    addr = labels.get(name)
    if addr is None:
        errors.append('entry label "%s" not found' % name)
        return None
    idx = graph.index_by_addr.get(addr)
    if idx is None:
        errors.append('no instruction at entry label "%s" (0x%04X)' % (name, addr))
        return None
    return idx, addr


def flush_errors(errors):
    for e in errors:
        print("ERROR " + e, file=sys.stderr)


# ---------------------------------------------------------------------------
# --entry: paths from LABEL to its RTS, grouped by cost
# ---------------------------------------------------------------------------
def run_entry(args, graph, labels, errors):
    res = entry_index(graph, labels, args.entry, errors)
    if res is None:
        flush_errors(errors)
        return 1
    idx, addr = res
    paths = enumerate_paths_to_terminal(graph, idx, errors)
    if errors:
        flush_errors(errors)
        return 1
    if not paths:
        print("no complete path from %s to an RTS was found" % args.entry, file=sys.stderr)
        return 1

    by_cost = {}
    executed = set()
    for cost, trail in paths:
        by_cost.setdefault(cost, []).append(trail)
        for text, _ in trail:
            executed.add(text)
    costs = sorted(by_cost)

    print("entry   : %s (0x%04X)" % (args.entry, addr))
    print("paths   : %d complete paths, %d distinct instructions executed" % (len(paths), len(executed)))
    print("")
    print("  cycles   paths")
    print("  ------   -----")
    for c in costs:
        mark = "   <- expected" if (args.expect is not None and c == args.expect) else ""
        print("  %6d   %5d%s" % (c, len(by_cost[c]), mark))
    print("")

    if args.verbose:
        print("path detail:")
        for cost, trail in paths:
            print("  %4d | %s" % (cost, " ; ".join(t for t, _ in trail)))
        print("")

    if args.expect is not None:
        bad = [c for c in costs if c != args.expect]
        if bad:
            print("FAIL: %s is not isochronous - expected %d cycles on every path." % (args.entry, args.expect), file=sys.stderr)
            for c in bad:
                print("  %d cycles (%+d), %d path(s)" % (c, c - args.expect, len(by_cost[c])), file=sys.stderr)
            return 1
        print("OK: every path through %s costs exactly %d cycles." % (args.entry, args.expect))
    return 0


# ---------------------------------------------------------------------------
# --loop: steady-state cost of one MainLoop iteration (the DAC tick clock)
# ---------------------------------------------------------------------------
def run_loop(args, graph, labels, errors):
    res = entry_index(graph, labels, args.loop, errors)
    if res is None:
        flush_errors(errors)
        return 1
    idx, addr = res
    results = enumerate_loop(graph, idx, errors)
    if errors:
        flush_errors(errors)
        return 1

    loop_paths = [(c, t) for (c, k, t) in results if k == "loop"]
    other_kinds = {}
    for (c, k, t) in results:
        if k != "loop":
            other_kinds[k] = other_kinds.get(k, 0) + 1
    if not loop_paths:
        print("no loop-back path found from %s" % args.loop, file=sys.stderr)
        return 1

    loop_paths.sort(key=lambda x: x[0])
    tick_cost, tick_trail = loop_paths[0]

    by_cost = {}
    first_trail = {}
    for c, t in loop_paths:
        by_cost[c] = by_cost.get(c, 0) + 1
        first_trail.setdefault(c, t)

    print("loop    : %s (0x%04X)" % (args.loop, addr))
    print("loop-back paths: %d" % len(loop_paths))
    print("")
    print("  cycles   paths")
    print("  ------   -----")
    for c in sorted(by_cost):
        mark = "   <- tick (min)" if c == tick_cost else ""
        print("  %6d   %5d%s" % (c, by_cost[c], mark))
    print("")
    print("tick breakdown (steady-state iteration, %d cycles):" % tick_cost)
    print_breakdown(tick_trail)
    print("")
    if args.all_paths:
        for c in sorted(by_cost):
            if c == tick_cost:
                continue
            print("alternate loop-back path (%d cycles, e.g. a row-boundary iteration):" % c)
            print_breakdown(first_trail[c])
            print("")
    if other_kinds:
        print("non-loop paths: " + ", ".join("%s=%d" % (k, v) for k, v in sorted(other_kinds.items())))
        print("")
    print("tick_cycles = %d" % tick_cost)
    if args.expect is not None:
        if tick_cost != args.expect:
            print("FAIL: tick = %d, expected %d" % (tick_cost, args.expect), file=sys.stderr)
            return 1
        print("OK: tick matches --expect %d" % args.expect)
    return 0


# ---------------------------------------------------------------------------
# main
# ---------------------------------------------------------------------------
def main(argv):
    ap = argparse.ArgumentParser(
        description="Derive 6809 cycle costs from an asm6809 listing.",
        epilog="see docs/PLAYER_TIMING.md",
    )
    ap.add_argument("--lst", help="asm6809 listing (.lst) to read")
    ap.add_argument("--loop", help="MainLoop entry label; prints the steady-state iteration cost")
    ap.add_argument("--entry", help="routine entry label; enumerates every path to its RTS")
    ap.add_argument("--expect", type=int, help="expected cycle count (mismatch is an error)")
    ap.add_argument("--all-paths", dest="all_paths", action="store_true", help="--loop: breakdown every loop-back path")
    ap.add_argument("--verbose", "-v", action="store_true", help="--entry: print every path")
    ap.add_argument("--selftest", action="store_true", help="run the cycle-table self-test and exit")
    args = ap.parse_args(argv)

    if args.selftest:
        return 0 if self_test() else 1
    if not args.lst or (args.loop is None and args.entry is None):
        ap.print_help()
        return 2

    if not self_test():
        return 1

    try:
        instructions, labels = parse_listing(args.lst)
    except OSError as exc:
        print("cannot read listing %s: %s" % (args.lst, exc), file=sys.stderr)
        return 1
    if not instructions:
        print("no instructions parsed from %s" % args.lst, file=sys.stderr)
        return 1

    errors = []
    graph = Graph(instructions, labels, errors)
    print("listing : %s" % args.lst)
    print("parsed  : %d instructions, %d labels" % (len(instructions), len(labels)))

    if args.loop is not None:
        return run_loop(args, graph, labels, errors)
    return run_entry(args, graph, labels, errors)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
