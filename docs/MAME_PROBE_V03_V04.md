# MAME 0.289 probe: v03/v04 stack and payload ceiling

This report grounds the `stack_init`, `song_limit` and `song_max` values in
`tools/players/v03.json` and `tools/players/v04.json`. The probe is read-only:
it loads each committed player fixture into MAME 0.289 `pro128`, runs the
player unchanged, and records the CPU stack pointer, the touched stack bytes
and the RAM ceiling. It does not patch player code or add a stack setup.

## Fixtures

| Player | Fixture | Size | SHA-256 | Base / entry | Song payload |
|--------|---------|------|---------|--------------|--------------|
| v03 (`main.asm`) | `core/tests/fixtures/spike_6809_main.bin` | 13625 | `2186bbeb8d8916366f28e24f5db7d1488de54942de2ef679641b03b905b193e0` | `$3000` / `$3000` | `$6000..$6538` (1337 bytes) |
| v04 (`main_pcm_loop.asm`) | `core/tests/fixtures/spike_6809_main_pcm_loop.bin` | 5358 | `04f64e97090d30cea7b5730b16ffd902f3f389a66fc7cb00d1b65ddf15e88043` | `$2100` / `$2100` | `$3100..$35ED` (1262 bytes) |

## Method

The probe script is `tools/mame/probe_players.lua` (MAME 0.289, `pro128`,
`-debug -debugger none -autoboot_script ... -video none -sound none`). It:

1. Reads the boot state (`PC`, `S`, `U`, `X`, `Y`, `DP`, `A`, `B`, `CC`) and
   the bank/gate registers `$A7E4..$A7E7`.
2. Calibrates the bank window by writing `$A7E5` and observing whether
   `$6000` aliases `$2000` (restoring the original register afterwards).
3. Probes the RAM ceiling: writes `$5A` to `$9FFF` and `$A000` and reads back.
4. Scans `song_end + 1 .. $9FFF` for non-`$FF` bytes before loading.
5. Loads the fixture at its base, verifies readback, paints `$2000..$20FF`
   with `$EE`, and installs write watchpoints on `$A7CD`, `$A7E4..$A7E7`,
   `$A7DA..$A7DD` and `song_end + 1 .. $9FFF`.
6. Runs the player and samples the CPU state eight times; then reports the
   final `S`, sampled `S` min/max and the painted-stack bytes that changed.

Invocation used for each fixture (outputs land in `/tmp/probe_<tag>_summary.txt`
and `/tmp/probe_<tag>_events.trace`):

```sh
PROBE_TAG=v03 PROBE_BASE=3000 PROBE_ENTRY=3000 PROBE_SONG_END=6538 \
PROBE_FIXTURE=core/tests/fixtures/spike_6809_main.bin \
mame pro128 -debug -debugger none \
  -autoboot_script tools/mame/probe_players.lua \
  -video none -sound none -seconds_to_run 1

PROBE_TAG=v04 PROBE_BASE=2100 PROBE_ENTRY=2100 PROBE_SONG_END=35ED \
PROBE_FIXTURE=core/tests/fixtures/spike_6809_main_pcm_loop.bin \
mame pro128 -debug -debugger none \
  -autoboot_script tools/mame/probe_players.lua \
  -video none -sound none -seconds_to_run 1
```

The post-`$3F` playback `DAC` lines from these traces are normalized into the
cycle-relative goldens `core/tests/fixtures/v03_mame_dac.txt` and
`core/tests/fixtures/v04_mame_dac.txt` and replayed by
`core/tests/player_mame_trace.rs`; the cross-validation figures are in
`docs/PLAYER_TIMING.md` §11.

## Observed stack pointer

Neither player loads `S`: `main.asm` and `main_pcm_loop.asm` contain no
`LDS`, `LEAS`, `STS`, `PULS`, `PSHU`, `PULU` or `TFR ...,S` instruction. Their
only stack use is balanced `PSHS D` / `ADDD ,S++` address-arithmetic pairs
(seven in `main.asm`, ten in `main_pcm_loop.asm`).

MAME reports `S = $20B3` at boot, after fixture load (`S0 = $20B3`), in every
sample and at the end for both players:

| Probe field | v03 | v04 |
|-------------|-----|-----|
| `after_wait` / `S0` | `S=20B3` | `S=20B3` |
| `sampled_S min=max` | `20B3` | `20B3` |
| `final S` | `20B3` | `20B3` |
| `stack_painted_changed` | `bytes=4 lo=20AF hi=20B2` | `bytes=4 lo=20AF hi=20B2` |

The only other stack value seen is the transient `S=$20B1` in the first trace
record, during `oliv3_InitDAC`'s `JSR` (`DAC ... 3f S=20b1`); the next write is
already back at `S=$20B3`. The four touched bytes are `$20AF..$20B2`, matching
the push/pull pairs. There is no evidence of a deeper stack use and no player
instruction changes `S`.

**Manifest value:** `stack_init = $20B3`.

## Observed RAM ceiling

Both fixtures show the same memory-map result:

- `$9FFF` is real RAM: saving it, writing `$5A` and reading back returns `$5A`.
- `$A000` is not RAM: writing `$5A` there reads back `$00` (the `$A000` page is
  I/O; the DAC port is `$A7CD`).
- No non-`$FF` bytes exist above the embedded song:
  `preload_above_song range=6539..9FFF nonFF=0` (v03) and
  `range=35EE..9FFF nonFF=0` (v04).
- Boot bank page is 2 (`gate_read A7E5=02`), remains 2 after playback
  (`gate_after A7E5=02`), and neither player generates a bank/gate write:
  the trace contains only `DAC` events (5099 for v03, 3998 for v04), with zero
  `GATE`, `VREG` or `HIGH` events.

Thus a contiguous payload may end at `$9FFF` (last included byte), and its
exclusive limit is `$A000`. With the two `SONGDATA` bases:

| Player | `song_base` | Exclusive `song_limit` | `song_max` |
|--------|-------------|------------------------|------------|
| v03 | `$6000` | `$A000` | `$A000 - $6000 = $4000` |
| v04 | `$3100` | `$A000` | `$A000 - $3100 = $6F00` |

The assembly-time guard added after the `INCLUDEBIN` blocks is
`SONGEND EQU *` (column 0) followed by `IF SONGEND>$A000` /
`FATAL_SONGDATA_OVERLAPS_IO` / `ENDIF` (`main.asm:941-944`,
`main_pcm_loop.asm:1243-1246`). It emits no bytes: reassembling both players
with asm6809 reproduces the committed fixture images byte-for-byte (the sizes
and SHA-256 values in the fixture table above). Boundary checks with a synthetic
`LOCAL_SONG` payload confirm the guard accepts the exact maxima (16384 bytes for
v03, 28416 for v04) and fails one byte above them.

## Raw summary excerpts

v03:

```
after_wait PC=FC62 S=20B3 U=FDF7 X=0466 Y=0000 DP=20 A=88 B=88 CC=D8
ceiling 9FFF: saved=FF wrote=5A read=5A (RAM=true) ; A000: saved=00 wrote=5A read=00 (RAM=false)
preload_above_song range=6539..9FFF nonFF=0 first=- last=- samples=
fixture bytes=13625 loaded=3000..6538 readback_mismatch=0 S0=20B3
stack_painted 2000..20FF sentinel=EE
start PC=3000 S=20B3 ...
final PC=30F7 S=20B3 ...
sampled_S min=20B3 max=20B3
stack_painted_changed bytes=4 lo=20AF hi=20B2
```

v04:

```
after_wait PC=FC62 S=20B3 U=FDF7 X=0466 Y=0000 DP=20 A=88 B=88 CC=D8
ceiling 9FFF: saved=FF wrote=5A read=5A (RAM=true) ; A000: saved=00 wrote=5A read=00 (RAM=false)
preload_above_song range=35EE..9FFF nonFF=0 first=- last=- samples=
fixture bytes=5358 loaded=2100..35ED readback_mismatch=0 S0=20B3
stack_painted 2000..20FF sentinel=EE
start PC=2100 S=20B3 ...
final PC=2228 S=20B3 ...
sampled_S min=20B3 max=20B3
stack_painted_changed bytes=4 lo=20AF hi=20B2
```
