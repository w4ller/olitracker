# Player timing audit

This document records **how** the DAC tick clock and the per-row overhead of the
three player variants were measured, so the numbers baked into
`core/src/engine.rs` (`Timing`) can be reproduced and re-verified.

The single source of truth is the 6809 assembly listing, walked by
`tools/cycle6809.py`. The engine must match the hardware, so all *measured*
timing constants are derived from the listings - never guessed. Two number
families live in `Timing` and must never be conflated:

- **measured** `tick_cycles` / `tick_cycles_wave` / `row_overhead_*` - drive the
  preview render (pitch and tempo match the hardware). Fully regenerated here.
- **frozen** `c_loop` / `overhead` / `tempo_comp` / `use_floor` - the exporter's
  `samples_per_row` inputs. They are tuned independently and are **unchanged** by
  this audit, so the exported TH3 bytes stay byte-identical (see section 7).

## TL;DR - measured values

| Variant | `tick_cycles` (PCM) | `tick_cycles_wave` | `NextRow` min / mean / worst |
|---------|--------------------|--------------------|------------------------------|
| 0x03 | 160 | 160 | 79 / 303.5 / 518 |
| 0x04 | 200 | 200 | 81 / 390.5 / 653 |
| 0x05 | 130 | 130 | 79 / 177 / 275 |

`tick_cycles` is the steady-state MainLoop iteration (one DAC write). For 0x04
the PCM and wavetable MainLoops both measure **200** cycles - the wave loop is
NOP-padded to match the PCM one - so the two columns coincide. No fudge factor
is applied: the measured cycles are used directly (tuning = 1.0).

## 1. Regenerating the listings

The players are assembled with `asm6809` (the reference assembler for the
project) from the sibling `olitracker3v_asm/` checkout. The listings the tool
reads live under `target/asm/`:

```
asm6809 --listing=target/asm/main.lst             ../olitracker3v_asm/main.asm          -o /dev/null
asm6809 --listing=target/asm/main_simple.lst      ../olitracker3v_asm/main_simple.asm   -o /dev/null
asm6809 --listing=target/asm/main_pcm_loop.lst    ../olitracker3v_asm/main_pcm_loop.asm -o /dev/null
# (fx06 self-test fixture, already present: target/asm/main_pcm_loop_fx06.lst)
```

> Some players `INCLUDEBIN` sample data blobs that are not present in this
> checkout; `asm6809` then prints a `file not found` warning but still emits the
> listing, and code-cycle counts never depend on the data blobs.

Then run the cycle walker on the loop label of interest:

```
python3 tools/cycle6809.py --lst target/asm/main.lst          --loop oliv3_MainLoop
python3 tools/cycle6809.py --lst target/asm/main_simple.lst   --loop oliv3_MainLoop
python3 tools/cycle6809.py --lst target/asm/main_pcm_loop.lst --loop oliv3_MainLoop      # PCM ch2
python3 tools/cycle6809.py --lst target/asm/main_pcm_loop.lst --loop oliv3_MainLoopWave  # wave ch2
```

Add `--verbose` for the per-instruction breakdown, and `--expect N` to make a
mismatch exit non-zero. The tool prints its own cycle-table self-test
(58 cases: `LDA A,X = 5`, `LEAX D,X = 8`, `LEAU -1,U = 5`, `LDX <dir> = 5`,
`CMPD <dir> = 7`) on every run; if that fails the table is wrong and nothing
else can be trusted.

## 2. How the walker works

`tools/cycle6809.py` parses the `asm6809` listing into `(address, bytes,
mnemonic)` records, resolves branch targets, and does a depth-first walk from the
requested label back to itself (`--loop`) or out to `RTS` (`--entry`) over every
branch path (taken/not-taken and `Bcc`/`LBcc`/`BRA`/`BSR`/`RTS`/`JMP`). For each
path it sums the per-instruction cost from the MC6809E timing tables and reports
the cycle histogram. `--loop` reports the **minimum** loop-back length as the
steady-state `tick_cycles` (the path the CPU takes on a normal iteration).

Pricing uses the datasheet, not a hand count. The rows that matter for these
players:

- direct-page forms are one cycle cheaper than extended: `LDD <dp>` = 5 vs
  `LDD ext` = 6, `STA <dp>` = 4 vs `STA ext` = 5;
- page-2/page-3 instructions (0x10/0x11 prefix) cost +1/+2 over their page-1
  twins (`CMPD <dp>` = 7, `ADDD <dp>` = 6);
- indexed addressing uses the full Table F-2 matrix: `LEAU -1,U` (5-bit offset)
  = 5, `LEAX D,X` (accumulator offset) = 8, `LDA A,X` = 5, `[n]` indirect = 5.

(An earlier version of the table under-priced the prefixed forms and the `LEA`
offsets; correcting it is what moved the totals below.)

## 3. 0x03 `main.asm` - `oliv3_MainLoop` = 160 cycles

One tick is three channel blocks (each a phase-accumulator advance, a wavetable
lookup, a **per-channel volume-table lookup**, and an accumulate) plus a loop
tail. Channel 0 accumulates into `oliv3_sum` (direct-page `STA`); channel 2
writes the absolute `DAC_DATA` (extended `STA`) as well:

```
 channel 0 : LDD5 ADDD6 STD5 LDX5 LDB4 ABX3 LDA4 LDX5 LDA A,X5 STA4            = 46
 channel 1 : LDD5 ADDD6 STD5 LDX5 LDB4 ABX3 LDA4 LDX5 LDA A,X5 ADDA4 STA4      = 50
 channel 2 : LDD5 ADDD6 STD5 LDX5 LDB4 ABX3 LDA4 LDX5 LDA A,X5 ADDA4 STA DAC5  = 51
 ------------------------------------------------------------------------------
 channels                                                                      = 147
 loop tail : LEAU -1,U 5  +  CMPU #0 5  +  BNE 3                              = 13
 ------------------------------------------------------------------------------
 tick_cycles                                                                   = 160
```

## 4. 0x05 `main_simple.asm` - `oliv3_MainLoop` = 130 cycles

Identical to 0x03 but **without** the per-channel volume lookup (`LDX volBase` +
`LDA A,X`):

```
 channel 0 : LDD5 ADDD6 STD5 LDX5 LDB4 ABX3 LDA4 STA4                          = 36
 channel 1 : LDD5 ADDD6 STD5 LDX5 LDB4 ABX3 LDA4 ADDA4 STA4                    = 40
 channel 2 : LDD5 ADDD6 STD5 LDX5 LDB4 ABX3 LDA4 ADDA4 STA DAC5                = 41
 ------------------------------------------------------------------------------
 channels                                                                      = 117
 loop tail : LEAU -1,U 5  +  CMPU #0 5  +  BNE 3                              = 13
 ------------------------------------------------------------------------------
 tick_cycles                                                                   = 130
```

> Channel 0 stores to `sum` with a direct-page `STA` (4); channel 2 stores to the
> absolute `DAC_DATA` (5). That is the only difference between the three blocks
> of each variant.

### Reconciling the early hand-count (135-137)

An early hand count over-priced this loop. Two independent addressing-mode
errors, both fixed by pricing the actual listing bytes rather than assuming
extended forms:

- `oliv3_*` variables sit on the direct page (`DP = $40`), so `LDD <addr>` is
  **5**, `STD <addr>` **5** and `STA <addr>` **4** - not the extended 6/6/5;
- `LEAU -1,U` is a 5-bit-offset indexed operation, **5** cycles (not 4).

The listing-backed walker therefore reports **130**, which the 0x04 PCM/wavetable
totals (section 6) independently corroborate.

## 5. `NextRow` overhead

`row_overhead_cycles` is the cost of the row-advance path (`oliv3_NextRow`:
pattern read, effect dispatch, DAC setup) that runs on the single tick where a
new row starts. `tools/cycle6809.py --entry oliv3_NextRow` enumerates every path;
the table lists the path-weighted **mean** and the **worst** case. This is
metadata/audit only - during `NextRow` the DAC holds its previous value (which
the zero-order-hold models) - and it never feeds `samples_per_row`.

| Variant | min | mean | worst | paths |
|---------|-----|------|-------|-------|
| 0x03 | 79 | 303.5 | 518 | 54 |
| 0x04 | 81 | 390.5 | 653 | 108 |
| 0x05 | 79 | 177 | 275 | 16 |

For 0x03 the volume-only decode path (`oliv3_volOnlyN`: bit 7 of the volume
byte) adds one branch per channel, so the enumeration splits into 54 paths
instead of 16. Measured on the same listing, one channel decoding a record
costs:

| Path | Cycles | Notes |
|------|--------|-------|
| full record | 155 | wavetable + frequency + volume + phase reset |
| volume-only | 89 | volume base only, phase/note inherited |
| delta | 66 | what a fade saves per channel |

The `BMI` on the full-record path costs 3 cycles, so the path-weighted mean
moves 294 -> **303.5** and the worst case 509 -> **518**; the minimum (all
three channels merely holding their RLE run) stays **79**.

0x04 (`main_pcm_loop.asm`, channels 0/1 only - channel 2 is PCM and untouched)
uses the same per-channel path: full **155**, volume-only **89**, delta **66**.
Its enumeration grows from 48 to **108** paths, mean 384 -> **390.5**, worst
647 -> **653**, minimum 81 unchanged.

0x06 (`main_pcm_loop_fx06.asm`, experimental — see `docs/TH3_FORMAT.md`) is not
an export target and its `NextRow` is too
branchy for `--entry` (path explosion, pre-existing), so its two paths are
priced directly: full **301**, volume-only **159**, delta **142** per channel.
`oliv3_ProcessTick` is untouched: 216 paths, 311..314 cycles (section 9).

## 6. 0x04 `main_pcm_loop.asm` - PCM vs wavetable clocks (both 200)

0x04 has two MainLoops because channel 2 can either stream a PCM sample or play
a wavetable, and both are calibrated to the same tick:

- `oliv3_MainLoop` (channel 2 = **PCM**): **200** cycles steady-state (in
  range). Channels 0/1 are the same 46/50 as 0x03; the channel-2 block is 91
  cycles (phase split across `phase2lo`/`phase2hi`, a `CMPD sampleLen` / `BLO`
  bounds check, then `LDX sampleBase / LEAX D,X / LDA ,X` and the volume
  lookup). 46 + 50 + 91 = 187, + tail 13 = 200. When the sample index is out of
  range (`BLO` not taken), the silence path is **204** cycles, not 200: the
  extended `JMP oliv3_ch2Silence` adds 4 cycles before the 17-cycle padded
  silence (`CLRA` + 6×`NOP` + `BRA`). This inherited asymmetry is recorded in
  decision 22. The 248-cycle alternate reported by `tools/cycle6809.py --loop`
  is a static-walker artifact: the walker does not follow `JMP` and instead falls
  through to `oliv3_ch2Wrap`, pricing the wrap path; the real silence path is
  204 cycles. The steady-state tick is the min, 200.
- `oliv3_MainLoopWave` (channel 2 = **wavetable**): **200** cycles. After channel
  1 the loop inserts a **40-cycle NOP pad** (`MUL 11 + MUL 11 + 9xNOP 18`) so the
  wave channel-2 block (51) plus the pad (40) equals 91 - exactly the PCM block.
  46 + 50 + 40 + 51 = 187, + tail 13 = 200. This is the asm's own
  "Padding 40 cicli ... C_LOOP = 200".

Because both loops are 200, `Timing::tick_cycles` and `tick_cycles_wave` are
equal for 0x04; `tick_cycles_for(ch2_pcm)` still selects via `Engine::ch2_is_pcm`
so the render path is correct, but the clock is the same 200 either way.

## 7. Frozen exporter formula and implied-tick plausibility

The exporter (`th3.rs`) writes `samples_per_row` from the **frozen** inputs, and
those are untouched by this audit:

| Variant | `c_loop` | `overhead` | `tempo_comp` | round/floor |
|---------|----------|------------|--------------|-------------|
| 0x03 | 127 | 382 | 0.79 | round |
| 0x04 | 200 | 427 | 1.0  | floor |
| 0x05 | 105 | 300 | 0.79 | round |

`row_cycles = 60_000_000 / (bpm*4)`; `spr = round_or_floor((row_cycles - overhead) / c_loop * tempo_comp)`.

In code this frozen exporter mode is `TempoMode::Legacy` (the default); the only
other derivation is the opt-in `TempoMode::Exact` (see `tools/calibrate.py`).

A mirror demo export in `Exact` mode is produced by
`cargo run -p olitracker-core --example export_demo_exact` (writes
`demo_v03_exact.bin`). It shares every byte with `demo_v03.bin` except the tempo
table's `samples_per_row` values (a test asserts the two differ only there).

The exporter never reads `tick_cycles`. So a change to the measured clocks does
**not** change a single exported byte - only the preview render. Verified: with
the corrected clocks the demo TH3 export is byte-identical
(md5 `09b211c6...`, sha1 `38ffa25d...`, 345 bytes).

A **plausibility check** (implied ticks): the frozen `spr` times the measured
`tick_cycles` should approximate the hardware row period `60e6/(120*4) = 125000`
cycles. At 120 BPM:

| Variant | `spr(120)` | `tick_cycles` | `spr * tick` | target | error |
|---------|-----------|---------------|--------------|--------|-------|
| 0x03 | 775 | 160 | 124000 | 125000 | -0.8% |
| 0x04 | 622 | 200 | 124400 | 125000 | -0.5% |
| 0x05 | 938 | 130 | 121940 | 125000 | -2.4% |

All within 5%: the independently-frozen exporter tempo and the corrected clocks
agree, a good cross-check that the measured cycles are physically consistent.
This is informational only - the exporter does not read `tick_cycles`.

> The 0x04 and 0x05 exporters now exist (`core::th3::export_v04` /
> `export_v05`) and store exactly these frozen `spr(120)` values - Legacy
> 622 / 938, `TempoMode::Exact` 623 / 960 - guarded by
> `core/tests/export_variants.rs`. 0x03 (`775` Legacy / `779` Exact) is unchanged.

## 8. Independent pitch check (note 36 ~ C3 = 130.81 Hz)

`freq_hz = 1_000_000 / tick_cycles * REF / 65536`. Note 36 is the table's
reference note (`REF_NOTE`), so `freq[36] == REF` exactly:

| Variant | tick | REF | model Hz |
|---------|------|-----|----------|
| 0x03 | 160 | 0x0569 | 132.1 |
| 0x04 | 200 | 0x06BD | 131.6 |
| 0x05 | 130 | 0x045C | 131.0 |

Note 36 is C3 in equal temperament (A4 = 440 Hz), i.e. **130.81 Hz**. With the
corrected clocks every variant lands within ~1.3 Hz of C3; the earlier (buggy)
table gave 128.1 / 128.4 / 129.0 Hz, systematically flat by 2-3 Hz. Since no
tuning factor is applied (tuning = 1.0), this is strong evidence that the
corrected cycle table - not a fudge - is what makes the pitch physically right.
`core/tests/player_timing.rs::note36_pitch_matches_asm_cycle_count` re-derives
these from the rendered DAC output and asserts they match the cycle model.

## 9. Isochrony fixture - `main_pcm_loop_fx06.asm`

`main_pcm_loop_fx06.asm` is a self-contained player whose `oliv3_ProcessTick` is
NOP-padded to be isochronous. `tools/cycle6809.py --entry oliv3_ProcessTick`
walks all **216** paths:

| cycles | paths |
|--------|-------|
| 311 | 64 |
| 312 | 96 |
| 313 | 48 |
| 314 | 8 |

So under the datasheet timing table the residual spread is **311..314** (<=3
cycles), not the `min = max = 311` the padding was tuned for: the hand padding
priced a few prefixed/indexed forms slightly cheaper. This is informational -
fx06 has no shipped cycle listing of its own (0x04 exports use
`main_pcm_loop.lst`; authored 0x06 exports go through the Rust serializer,
Decision 27) - and it also serves as the walker's regression fixture
(cf. the asm checkout's own `tools/check_cycles_fx06.js`).

For the Rust preview the two loops measure **200 cycles** each
(`oliv3_MainLoop` and `oliv3_MainLoopWave`, stored as
`variant::measured::V06`). `TICKS_PER_ROW = 6`; each row's sample count comes
from the file's tempo table (`ComputeTicks`: `spr / 6`, the last tick gets the
remainder). An imported 0x06 file keeps that file tempo table and the measured
clock. An authored 0x06 song synthesizes its tempo table with the 0x04-compatible
`Timing` row (`c_loop=200`, `overhead=427`, `tempo_comp=1`, floor), matching the
canonical nominal value at the same BPM; the hardware-speed model below is a
separate milestone that will address both paths uniformly. An authored song
also synthesizes its channel-2 PCM kit from `Song.samples` through the same
5000 Hz `resolved_sample_data` path as 0x04; `V06Playback` still has no PCM
loop wrap, so both authored and imported kits are one-shot for now. The tick
stage is priced at 311 cycles (the asm's `--expect` and the emulator's isochrony
check);
the 311..314 spread above is the datasheet residual, not a per-path budget.

```
python3 tools/cycle6809.py --lst target/asm/main_pcm_loop_fx06.lst --entry oliv3_ProcessTick
```

## 10. Assembler cross-check (asm6809 vs lwasm)

The players were also assembled with `lwasm`; the code bytes are identical for
the functions that matter (`main` 904, `main_simple` 703, `main_pcm_loop` 1271
bytes). The only difference is ORG framing. `lwasm` rejects `main_pcm_loop_fx06`
at line 1175 (`FCB 1, 2, 0`) - an assembler-dialect quirk in that fixture, not a
timing concern.

## 11. 0x06 row clock on hardware: `NextRow` -> `NextRow` cycle delta

Sections 1-10 price the *loop*: one `MainLoop` iteration is 200 cycles, fixed by
the listing and confirmed by the emulator. They do not price a *row*. A row is
`spr` samples plus everything between two `NextRow` calls:

```
row = spr * 200                       (the DAC writes, exact)
    + 6 * oliv3_ProcessTick           (the tick stages; 311 cycles each)
    + 5 ordinary tick boundaries      (RTC compare + branch, per tick)
    + the row-end path
    + oliv3_NextRow                   (RLE hold, or a full record decode)
    + oliv3_ComputeTicks              (spr / 6 iterations, ~20 cycles each)
```

Those terms are a sequence of branches with different lengths, so summing them
from the listing has a residual per path. This is exactly where the exporter and
the preview currently disagree, which is why the row clock must be *measured* on
the real player rather than added up.

### What the Furnace 0x06 exporter assumes today

`thomson/thomsonBin2ch1pcmFx.cpp` in the Furnace tree (read-only here;
olitracker's authored 0x06 export uses its own Rust serializer
`th3_v06::serialize_v06`, not this C++ model) uses a **two-point measured**
model, not the analytic sum:

```
rowCycles = F_MEAS + C_SAMP_MEAS * n     F_MEAS = 2487.3, C_SAMP_MEAS = 207.30
spr       = lround((1e6 * 60 / (bpm * 4) - F_MEAS) / C_SAMP_MEAS)   (clamped 1..65535)
bpm       = 1.5e7 / rowCycles                                        (inverse)
```

- the two points are `(n = 737, 155269 cycles)` and `(n = 416, 88725 cycles)`;
- the analytic estimate `6*C_PT + 5*C_TICK + C_ROW_END + C_NEXTROW_TYPICAL =
  2439` cycles (**`C_ROW = 2439`**, with `C_PT = 311`) is quoted in the source but
  explicitly *superseded*: the analytic terms are "already embedded" in `F_MEAS`;
- `ComputeTicks` is **not** modeled as a term. Its per-sample share is folded into
  `C_SAMP_MEAS = 207.30` (design 200 + ~7.3 cycles/sample of tick bookkeeping).
  The datasheet's 20 cycles/iteration is therefore only a plausibility check on
  the residual, not an input to the formula.

For `test_v06_fx.bin` (`spr = 591`) that model predicts
`2487.3 + 207.30 * 591 = 125002` cycles/row = **120.00 BPM**, while the raw
`591 * 200 = 118200` DAC loop runs it at **126.90 BPM**. The 6,802-cycle gap
(5.4%) is the row overhead. The listing-driven model below charges it (step 1,
reporting) and **step 2 wires it into the audio clock as a zero-order hold**:
`cargo test -p olitracker-core --test fx06_duration -- --nocapture` now measures
**122.30 BPM** over the first order of its primary synthetic fixture
(`core/tests/fixtures/test_v06_synth.bin`) and **126.90 BPM** in "clean preview";
the `#[ignore]`d external validation measures **122.32 BPM** on
`test_v06_fx.bin` itself (Δ ≈ -0.02 BPM). The residual to the hardware capture is
an open item.

### Protocol (DCmoto)

Measure one file, once, with a cycle counter. No metronome, no tap test.

1. **Pin the file.** `sha256sum <file>.bin` must equal the import report's
   `SHA-256:` line and the `sha256` line of the file's `[song ...]` block in
   `songs/manifest.txt`. The Rust test asserts that match already; print the same
   digest with the hardware result so both sides name one file.
2. **Build the player around that exact file** (`main_pcm_loop_fx06.asm` with its
   `INCLUDEBIN` pointing at it), and keep the tempo constant: one tempo event, no
   `0x0D` break in the measured run - both restart paths and change `spr`.
3. **Break on the `oliv3_NextRow` call site** (the `JSR`/`BSR` instruction, not
   inside the routine), so every hit *is* a row boundary and the hit order is the
   row order.
4. **Read the cycle counter at each hit.** For two consecutive rows
   `n` and `n+1` at that same address,
   `rowCycles = counter(n+1) - counter(n)`. Take at least 16 deltas inside the
   first order and report the mean, min and max: the RLE has two NextRow costs.
5. **Report both paths separately:**
   - *hold*: the run is folded (`repeat > 0`), NextRow applies the running record
     without a full decode - the common case, and the one `F_MEAS` was measured
     on;
   - *decode*: a fresh record (explicit note/volume/effect or a break row start),
     roughly 300 cycles more per the exporter's note.
   The same 6-byte record repeated with `repeat = N` is *not* N rows: one record
   costs `repeat + 1` rows of time. A row count that disagrees with the file
   length by exactly the folded rows means the breakpoint was placed inside the
   RLE loop.
6. **Convert and publish** (1 MHz, 4 rows/beat):
   `bpm = 1.5e7 / rowCycles`, `cyclesPerSample = (rowCycles - fixed) / spr`.
   Report per file: `name`, `sha256`, `spr`, `rows measured`, `rowCycles`
   (mean/min/max, hold and decode), `bpm`, and where the break sat (address and
   symbol). One line per path is enough; a screenshot of two consecutive hits
   makes the delta auditable.
7. **Check the residual.** `rowCycles - spr * 200` is the whole per-row overhead.
   With `spr = 591` that should be a few thousand cycles, and the `ComputeTicks`
   share alone is `ceil(591 / 6) = 99` iterations at the datasheet's 20
   cycles/iteration = 1980 cycles: a residual far below that means the loop cost
   is lower than 200, far above it means a path is longer than the datasheet
   table prices. `tools/cycle6809.py --entry oliv3_ProcessTick --expect 311`
   fixes the tick stage, so any tension is in the boundary/row-end/NextRow paths.

### Result table (fill once per file)

| path | spr | rows | rowCycles (mean) | min / max | bpm |
|------|-----|------|------------------|-----------|-----|
| hold   | 591 |  |  |  |  |
| decode | 591 |  |  |  |  |

The numbers go into the step-1 timing model (`core/src/engine.rs`, not into the
frozen exporter formula, which stays tuned independently so the exported bytes do
not move).

### Modelled row timing (step 1, landed)

`core/src/engine.rs` carries this model and reports every 0x06 row through
`Engine::v06_row_cycles` / `Engine::v06_effective_bpm`, and the audio clock now
charges it (see "Audio clock" below):

```
rowCycles = spr * 200 + V06_ROW_FIXED_CYCLES + oliv3_NextRow(row)
```

- `V06_ROW_FIXED_CYCLES = 4172` = ComputeTicks 1906 + 6 * ProcessTick (311)
  + 5 * 47 tick-boundary tails + 45 row-end tail + 6 * 20 dispatches, measured
  from `main_pcm_loop_fx06.lst` with `tools/cycle6809.py` and the 6809
  interpreter (`olitracker3v_asm/tools/emulate_fx06.js`).
- `oliv3_NextRow(row)` is charged per decoding channel from the four measured
  row classes: all-hold `98`, `+148` channel 0, `+177` channel 1, `+279`
  channel 2 PCM.

For `test_v06_fx.bin` (`spr = 591`) this reproduces the measured classes
exactly: common keep+slide `122618`, row 0 (triple decode) `123074` (`+456`),
row 58 (all-hold) `122470` (`-148`), rows 60-63 (ch2 PCM) `122897` (`+279`).
Mean over the 64-row order = **122640.25 cycles/row = 122.31 BPM** (zero-overhead
preview = 126.90 BPM). `core/tests/fx06_row_timing.rs` pins these structural rows
and the modelled mean BPM.

The constants live in `engine.rs`, not `variant::measured::V06`, because
`cycle6809.py` cannot enumerate `oliv3_NextRow` for 0x06 (path budget), so
`gen_profiles.py` keeps that struct's `row_overhead_*` fields at `0.0`.

### Audio clock: zero-order hold (step 2, landed)

`Engine::next_dac` charges each 0x06 row's overhead to the wall clock without
touching the waveform:

- a DAC tick still costs `200` cycles (`spr * 200` samples per row), so the pitch
  stays exactly the 200-sample equivalent - frequency is unchanged;
- at each of the six tick boundaries `V06Playback` adds
  `(row_cycles - spr * 200) / 6` to `pending_hold`; the next DAC tick waits
  `200 + pending_hold` cycles, so the DAC **keeps its last value** (zero-order
  hold, no phase advance) and the row's wall-clock length is `row_cycles`;
- the sixth boundary's share is the row tail: it delays the next row's first
  sample, so the first row after a start loads only five of its six shares (its
  first output interval is `row_cycles - share`, i.e. 612 samples for row 0 of
  `test_v06_fx.bin`, not 591).

Two modes, hardware the default:

- **Hardware exact** (`Engine::v06_hardware_timing() == true`, default): the ZOH
  above, ≈**122.31 BPM** for `test_v06_fx.bin`.
- **Clean preview** (`Engine::set_v06_hardware_timing(false)`): zero hold, i.e.
  the raw `spr * 200` loop, ≈**126.90 BPM** - what an emulator with no row
  overhead produces.

Neither mode changes pitch, the tick maths, or any non-0x06 target; the switch
takes effect on the next row load. `core/tests/fx06_duration.rs` proves both on
its **primary fixture** `core/tests/fixtures/test_v06_synth.bin` (built by
`core/examples/gen_v06_fixture.rs`, not a Furnace export): over the first order it
measures **122646.88 cycles/row = 122.302 BPM** (hardware) and the raw
`591 * 200` loop (**126.900 BPM** clean preview; the one-tick difference from
126.904 is the single-order loop wrap), and ten seconds of 48 kHz output crosses
the boundaries the hardware clock predicts (span ≈122.30 BPM, so the resampler
keeps the tempo).

**External validation.** The Furnace-authored `test_v06_fx.bin` is compared in a
separate `#[ignore]`d test (it needs the sibling `olitracker3v_asm/songs/`
checkout), `cargo test -p olitracker-core --test fx06_duration -- --ignored`:
**122.321 BPM** for that file vs **122.302 BPM** for the synthetic fixture
(Δ ≈ **-0.02 BPM**), confirming the ZOH clock is a property of the player model,
not of how the `.bin` was authored.

### Fast-path cross-validation: measured residual (bounded, not tuned)

The model is structural; it does **not** reproduce the DCmoto capture exactly and
must not be bent to it. Against the 20 DCmoto `NextRow -> NextRow` deltas:

- the **base** sits `+529.5` cyc/row above the model (median 123147.5 vs
  modelled 122618, `+0.43%`; mean `+822` cyc/row, `+0.67%`). Closing it would take
  the model from 122.31 toward the ~121.5 measured BPM.
- three `~+2100`-cycle spikes sit at capture positions **6, 13, 14** and map to
  no record kind (the model's largest step is `+456`), so they are a separate,
  still-unidentified component - a per-row `NextRow` effect it is not.
- the per-channel NextRow split only covers the four classes in this file; a
  channel-2 wavetable decode reuses channel 1's `+177` (not measured on its own).

These observations stay open as historical DCmoto evidence. The Engine fast
path is cross-validated against the deterministic 6809 capture below and the
residual is **unexplained but bounded** (Option C); no fudge term was added to
`V06_ROW_FIXED_CYCLES`.

### Fast-path cross-validation probe (rows 0..=63)

Temporary probe `core/tests/v06_residual_probe.rs` (deleted after the report):
for each committed fixture, drive
`Mc6809Player::from_spec(PLAYER_FX06).capture()` over rows 0..=63 and compare
each full DAC-write period (`dac[(row+1)*591].cycle - dac[row*591].cycle`) with
the Engine's implied row time (`Engine::v06_row_cycles()` driven at 5 kHz on the
default hardware-timing path). The model under test is the §11 structural model
(`spr * 200 + 4172 + NextRow`, mean 122640.25 cycles fx / 122654.38 synth);
`Timing::for_target(Th3V06).row_overhead_cycles = 390.5` is the authored
tempo-formula mirror of 0x04 and is not this row clock.

Summary (mean over 64 rows; 204-class = modal internal DAC-write gap 204):

| fixture | real mean | model mean | residual mean | 204-class rows | post-204 mean | raw residual min..max | post-204 min..max |
|---------|----------:|-----------:|--------------:|---------------:|--------------:|----------------------:|------------------:|
| fx `spike_6809_main_pcm_loop_fx06.bin` | 125064.86 | 122640.25 | **+2424.61** | 60/64 | +208.36 | +205..+2849 | -259..+549 |
| synth `spike_6809_main_pcm_loop_fx06_synth.bin` | 124103.20 | 122654.38 | **+1448.83** | 32/64 | +266.83 | -174..+3506 | -354..+1142 |

`post-204` subtracts the known `spr * (204 - 200) = 591 * 4 = 2364`-cycle
MainLoop term on a 204-class row. That class alone accounts for 2216.25 of the
fx residual mean and 1182.00 of the synth residual mean; the remaining
per-row component stays within `[-400, +1200]` cycles.

Per record path class (`ch0/ch1/ch2`; Full = full record decode, Fade =
volume-only record, Keep = `0xFE`/legacy `0xFF`, Carry = RLE carry row):

| fixture | gap class | path classes | rows | real mean | model mean | residual mean |
|---------|-----------|--------------|-----:|----------:|-----------:|--------------:|
| fx | 200 | Keep/Carry/Full | 4 | 123271.50 | 122897.00 | +374.50 |
| fx | 204 | Keep/Carry/Carry | 58 | 125184.50 | 122618.00 | +2566.50 |
| fx | 204 | Carry/Carry/Carry (row 58) | 1 | 125185.00 | 122470.00 | +2715.00 |
| fx | 204 | Full/Full/Keep (row 0) | 1 | 125179.00 | 123074.00 | +2105.00 |
| synth | 200 | Fade/Keep/Carry (rows 8, 40) | 2 | 122808.00 | 122795.00 | +13.00 |
| synth | 200 | Full/Full/Full (rows 0, 32) | 2 | 122867.50 | 122972.00 | -104.50 |
| synth | 200 | Full/Carry/Carry | 8 | 122833.00 | 122618.00 | +215.00 |
| synth | 200 | Keep/Carry/Carry | 20 | 122941.90 | 122618.00 | +323.90 |
| synth | 204 | Fade/Full/Carry + Fade/Keep/Carry | 2 | 125184.00 | 122795.00 | +2389.00 |
| synth | 204 | Full/Full/Full | 2 | 125132.00 | 123074.00 | +2058.00 |
| synth | 204 | Full/Carry/Carry | 8 | 125212.00 | 122618.00 | +2594.00 |
| synth | 204 | Keep/Carry/Carry | 20 | 125371.20 | 122618.00 | +2753.20 |

**Decision: Option C - accept and pin a bound.** Option A does not apply: the
residual is structural and far outside the old +529.5-cycle note. Option B
(path-class-weighted `NextRow`) cannot close it either: the dominant term is
the 204-cycle **MainLoop** path (already characterised and not a `NextRow`
branch), the remaining per-row deltas vary even within one class
(`Keep/Carry/Carry` on gap-200 synth rows spans +184..+924), and this
milestone's scope excludes `V06Playback`/the imported path. Changing constants
or weighting only the authored synthesis would violate DECISIONS 18. The
residual is therefore documented as **unexplained but bounded**, not tuned:
every row stays within `[-400, +1200]` cycles after the 204 term (observed
`[-354, +1142]`), i.e. within about -0.33%/+1.0% of a 122618-cycle row, and the
mean post-204 residual is pinned to ±2 cycles. Any future move outside the
bound fails in `core/tests/fx06_golden.rs` with the fixture and row named.

`core/tests/fx06_golden.rs` (std-only, deterministic) pins: fixture length +
first/last 64-byte SHA-256 for both committed fixtures; the Engine model period
at every row 0..=63 (fx mean 122640.25, synth mean 122654.375); the 204-class
counts 60/64 and 32/64; the bounded residual above; and one output checksum
(16-bit mono WAV SHA-256
`ce51b3d712be41b2ad59286b85b2e3243254c900f32d1416593dd438153db806`) for the fx
fixture rendered through the **Engine default** path for 10 s at 48 kHz.
Hardware-default mode only: clean preview
(`Engine::set_v06_hardware_timing(false)`) is excluded by design because it
deliberately bypasses the measured row overhead (the raw `spr * 200` loop) and
is pinned separately by `fx06_duration.rs`.

### Offline renderer v1 (landed)

- **Template/spec:** the committed fx06 player-image template is the 4096-byte
  code region `$2100..$30FF` (SHA-256
  `548d7c9ca4701e4f1d727421e2bd8fea8df6559cc0d914e8a481fc167d260999`); spec
  constants are entry/image base `$2100`, song offset `$1000` (payload
  `$3100`), max payload `$4F00` (≈19.75 KiB, `$3100..$7FFF`; the `$6000..$7FFF`
  tail is banked-window page 0 below the `$8000..$97FF` fine-pitch table),
  stack `$5FFF`, DAC `$A7CD`. The asm source guards the window with
  `SONGEND EQU *` at column 0 after `SONGDATA` and `IF SONGEND>$8000` /
  `FATAL_SONGDATA_OVERLAPS_FINE_TABLE` / `ENDIF`, so a payload reaching the
  `$8000..$97FF` fine-pitch table fails assembly. The asm guard,
  `tools/players/fx06.json` (`song_max`/`song_limit`) and the manifest payload
  wording must move together; a future `gen_player_catalog.py` EQU-from-`.lst`
  cross-check is accepted hardening. The fixture manifest has five entries;
  `player none` is the manifest-only sentinel skipped by both conformance gates.
- **Boot:** reset path only to the player's first `$A7CD` write
  (`oliv3_InitDAC` `$3F`), consumed as boot; playback timestamps start at cycle
  0 on the next write.
- **Pins/provenance:** fx `125_064.86 ± 2`, synth `124_103.10 ± 10` (mean of
  the full DAC-write row periods, `spr = 591`, rows 0..=63; MAME 0.289
  `tools/mame/test.lua`, cycle-for-cycle), and the exact 204-cycle
  `oliv3_MainLoop` out-of-range gap class at 60/64 (fx) and 32/64 (synth) rows.
  **Rollback warnings:** replay without bank emulation advertises itself; the
  synth fixture is hardware-daemon only, never used for parity claims.

### Offline renderer v03/v04 MAME cross-validation (landed)

`core/tests/player_mame_trace.rs` boots both committed fixture songs through
`Player::from_spec(&PLAYER_V03)` / `Player::from_spec(&PLAYER_V04)` and
replays the cycle-relative golden traces
`core/tests/fixtures/v03_mame_dac.txt` and
`core/tests/fixtures/v04_mame_dac.txt`. The goldens come from fresh MAME 0.289
(`pro128`, 2026-12-23 UTC) runs of `tools/mame/probe_players.lua` with the same
fixtures. The consumed `$3F` boot write is stripped, and the cycle column is
relative to the first playback DAC write (MAME `totalcycles`; the ~200k-cycle
autoboot lead-in is irrelevant, so only the boot-to-first-write gap is
compared).

| Player | Fixture | MAME boot -> first playback write (`totalcycles`) | `first_write_cycles` (MAME = renderer) | `boot_cycles` (renderer) | Playback events | Distinct DAC values |
|--------|---------|---------------------------------------------------|----------------------------------------|--------------------------|----------------:|--------------------:|
| v03 | `spike_6809_main.bin` | `200033 -> 201852` | `1_819` | `38` | `5_098` | `62` |
| v04 | `spike_6809_main_pcm_loop.bin` | `200033 -> 202185` | `2_152` | `38` | `3_997` | `47` |

The first playback writes are v03 `$02` and v04 `$0B` (11), matching the
catalog assertions. Both `boot_cycles` and `first_write_cycles` are far inside
the shared guards (`2_000_000` / `1_000_000`). Every golden event matches on
`(cycle, value)` exactly: DAC value sequence, per-event cycle and cycle delta
all match MAME with **zero offset and zero growing drift**, stronger than the
`±2`-cycle period tolerance used for the fx06 pin.

| Player | Base cadence | Row-boundary gaps after every 775th (v03) / 622nd (v04) output | Histogram (all 5097 / 3996 gaps) |
|--------|--------------|----------------------------------------------------------------|---------------------------------|
| v03 | `160` cycles | gap indices `774, 1549, 2324, 3099, 3874, 4649` -> `415, 276, 276, 418, 276, 276` | `160×5_091, 276×4, 415, 418` |
| v04 | `200` in-range (opening 75 gaps, indices `0..74`) / `204` out-of-range | gap indices `621, 1243, 1865, 2487, 3109, 3731` -> `560, 338, 338, 480, 338, 338` | `200×75, 204×3_915, 338×4, 480, 560` |

The committed test pins both event counts, both distinct-value counts, the
exact histograms and the row-boundary gap positions; any changed value or cycle
fails with the first differing event index. Golden provenance (MAME version,
run date, fixture SHA-256 and MAME absolute boot/playback cycles) is in each
file's header. To refresh, run the two probe invocations in
`docs/MAME_PROBE_V03_V04.md`, then rewrite each golden with the post-boot `DAC`
lines and cycles relative to the first playback write.

## 12. Reproduce

```
python3 tools/cycle6809.py --lst target/asm/main.lst            --loop oliv3_MainLoop --verbose
python3 tools/cycle6809.py --lst target/asm/main_simple.lst     --loop oliv3_MainLoop --verbose
python3 tools/cycle6809.py --lst target/asm/main_pcm_loop.lst   --loop oliv3_MainLoop      --verbose
python3 tools/cycle6809.py --lst target/asm/main_pcm_loop.lst   --loop oliv3_MainLoopWave  --verbose
python3 tools/cycle6809.py --lst target/asm/main.lst --entry oliv3_NextRow
cd core && cargo test --test player_timing
cargo test -p olitracker-core --test player_mame_trace -- --nocapture # v03/v04 DAC trace vs fresh MAME 0.289 goldens
cargo test -p olitracker-core --test fx06_duration -- --nocapture   # 0x06 audio clock on the synthetic fixture: 122.30 BPM hardware / 126.90 preview (10 s @ 48 kHz)
cargo test -p olitracker-core --test fx06_duration -- --ignored     # external validation vs Furnace test_v06_fx.bin (delta ~ -0.02 BPM)
cargo test -p olitracker-core --test fx06_row_timing -- --nocapture # 0x06 per-row model (structural rows + mean BPM)
python3 tools/gen_profiles.py --source vendor --check              # measured.rs is regenerated, not hand-edited
```
