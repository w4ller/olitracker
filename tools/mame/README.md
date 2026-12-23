# MAME trace harness

`tools/mame/test.lua` is a MAME 0.289 autoboot script used by the micro-spike to
capture cycle-accurate DAC writes from the fx06 player fixture.

## What the script does

1. Waits 0.2 s for MAME autoboot to finish (`emu.wait(0.2)`).
2. Creates the trace output file if it does not exist (needed for MAME's
   `trace >>file` append mode; see gotcha 2).
3. Loads `core/tests/fixtures/spike_6809_main_pcm_loop_fx06.bin` at `$2100`
   (`FX06_FIXTURE` overrides the path).
4. Sets `PC = $2100` and `S = $5FF0`.
5. Installs a byte write watchpoint on the DAC address `$A7CD`.
6. On every DAC write, appends CPU trace output (`trace >>...`) and records a
   `<totalcycles> <pc> <wpdata>\n` line with `tracelog`, then continues.
7. Appends by default to `tools/mame/dac_trace.txt` (`FX06_TRACE` overrides the
   output path). The default path is relative to the repository root.

## Invocation

Run from the repository root:

```sh
mame pro128 -debug -debugger none -autoboot_script tools/mame/test.lua -video none -sound none -seconds_to_run 10
```

Optional environment overrides:

```sh
FX06_FIXTURE=/path/to/fixture.bin FX06_TRACE=/path/to/trace.txt \
  mame pro128 -debug -debugger none -autoboot_script tools/mame/test.lua \
  -video none -sound none -seconds_to_run 10
```

## v03/v04 probe (`probe_players.lua`)

`tools/mame/probe_players.lua` is the generic probe used for the committed
v03/v04 stack and memory-ceiling report (`docs/MAME_PROBE_V03_V04.md`). It
takes `PROBE_TAG`, `PROBE_BASE`, `PROBE_ENTRY`, `PROBE_SONG_END` and
`PROBE_FIXTURE`, and writes `/tmp/probe_<tag>_summary.txt` plus
`/tmp/probe_<tag>_events.trace`; see the report for the exact invocations.
The post-`$3F` playback `DAC` lines from each trace are normalized into
`core/tests/fixtures/<tag>_mame_dac.txt` (cycle-relative to the first playback
write) and pinned by `core/tests/player_mame_trace.rs`; see
`docs/PLAYER_TIMING.md` §11.

## ROM requirement

MAME 0.289 (`mame -version` reports `0.289`) with the `pro128` and `mo6` ROM sets
verified in `~/mame/roms` (`~/mame/roms/pro128.zip` and
`~/mame/roms/mo6.zip`). No ROMs are stored in this repository.

## Output file

Default output: `tools/mame/dac_trace.txt`. It is append-only and can become
large; remove it before a clean run or point `FX06_TRACE` elsewhere. Trace
outputs (`dac_trace.txt`, `trace.txt`, `trace2.txt`, `dac_mame.txt`) are local
artifacts and must not be committed; `tools/mame/.gitignore` ignores `*.txt`.

## MAME 0.289 gotchas

1. **Autoboot timing:** the script needs `emu.wait(0.2)` at the top. Without the
   wait, autoboot runs before the CPU/memory device state is ready and the
   fixture load or watchpoint setup is missed.
2. **Trace append requires an existing file:** `trace <file>` truncates the
   trace file on each watchpoint hit, leaving only the last hit. MAME 0.289's
   append syntax is `trace >>file`, but it opens the file with
   `in|out|ate`, so it fails with `Error opening file '>>...'` and writes no
   trace if the file does not exist yet. `test.lua` therefore creates the
   output file with `io.open(out, "a")` before installing the watchpoint. Do
   not use `trace >>file` with a missing file in ad-hoc scripts.
3. **`cycles` vs `totalcycles`:** `cycles` is the CPU's remaining-cycle counter
   for the current timeslice (`m_exec->cycles_remaining()`), not a cumulative
   timestamp. Use `totalcycles` for the monotonic machine cycle count that
   matches the Rust emulator trace.
