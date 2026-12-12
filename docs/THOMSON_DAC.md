# Thomson 6-bit DAC audio — hardware and synthesis model

This document is the authoritative reference for how olitracker must sound.
It mirrors the olitracker3v players (6809 assembly) and Furnace exporters.

## Machines

- **Thomson MO6/TO8 family**: Motorola 6809E @ 1 MHz, no sound chip.
  Audio is produced by software writing a 6-bit DAC (the olitracker3v players
  use `$A7CD`/`$A7CF`). All timing math in the project assumes 1 cycle = 1 µs.
- **Tandy Colour Computer**: also 6-bit DAC audio; the synthesis core is
  identical, only the hardware addresses and player differ. CoCo is a planned
  target: new player + new target preset, no changes to the core engine. Its
  variant ID will be `0x07` or later — `0x06` is already the experimental
  Thomson fx player (see [EXPORT_MATRIX.md](EXPORT_MATRIX.md)).

## The MainLoop tick

Each player runs a MainLoop that writes the DAC once every **measured**
`tick_cycles` CPU cycles (see the table below). The DAC therefore updates at a
fixed tick rate:

```
tick_rate = 1_000_000 / tick_cycles   [Hz]
```

Between ticks the DAC holds its value (zero-order hold). The olitracker engine
(`core/src/engine.rs`, `Engine::next_sample`) reproduces this exact behavior and
must never "smooth" the output: the preview must sound like the hardware. Both
pitch and tempo derive from this tick clock, so it must be the *real* cycle
count of the player, not an empirical constant.

> Historical note: earlier revisions used `C_LOOP` (a tempo-formula constant) as
> the tick clock, which played everything ~30% fast and sharp. `C_LOOP` is only
> the divisor inside the frozen `samples_per_row` formula (below); the physical
> tick is `tick_cycles`, measured from the assembly listings by
> `tools/cycle6809.py` (full audit in `docs/PLAYER_TIMING.md`).

## Wavetable channels

- 16-bit phase accumulator per channel; every tick: `phase += freq_counter`.
- Wave index = `phase >> 8` into a 256-byte wavetable.
- Wavetable values are amplitudes in 0..=21 (`WAVE_MAX`).
- The frequency counter comes from a 97-entry table:
  `freq[i] = round(REF * 2^((i - 36) / 12))`, `freq[96] = 0` (pause).
- Reference value `REF` is variant-specific (see the table below) — this is
  intentional, the values are tuned per player. Do NOT unify them.

## Volume

- 16 volume levels (Furnace volume column `>> 4`).
- The DAC value is `VOLUME_TABLE[vol][amplitude]`, a 16 x 22 attenuation
  table copied bit-identically from `thomsonCommon.cpp` into
  `core/src/volume.rs`.

## Mixer

```
DAC = sum over channels of VOLUME_TABLE[vol_ch][amp_ch]      (0..=63)
```

3 channels x 21 = 63 = full 6-bit range: the mixer can never clip by
construction. The UI must expose the same budget to the user.

## PCM channel (variant 0x04)

- 16.16 fixed-point position accumulator; every tick: `pos += inc`.
- `inc = round(2^((note - 51) / 12) * 65536)`; root note is 51 (A#4), where
  `inc = 0x00010000` (one source byte per tick).
- Sample bytes are pre-quantized to 0..=21 at export time (see TH3_FORMAT.md,
  "Sample normalization") and then attenuated by the volume table like waves.
- Forward loop via `loop_start`; `0xFFFF` in the directory = one-shot.

## Row timing (samples per row)

```
row_cycles = 60 * 1_000_000 / (bpm * 4)
spr = round_or_floor((row_cycles - OVERHEAD) / C_LOOP * TEMPO_COMP)
spr clamped to 1..=65535
```

| Variant | Player | C_LOOP (divisor) | OVERHEAD | TEMPO_COMP | rounding |
|---------|--------|------------------|----------|------------|----------|
| 0x03 | main.asm          | 127 | 382         | 0.79 | round |
| 0x04 | main_pcm_loop.asm | 200 | 427 (403+24)| 1.00 | floor |
| 0x05 | main_simple.asm   | 105 | 300         | 0.79 | round |

These constants are the **frozen** exporter inputs: they define `samples_per_row`
and therefore the bytes of the exported TH3. They are intentional per-variant
values — never factor them out or unify them. They were empirically tuned so
that `samples_per_row * tick_cycles ≈ row_cycles`, but they are **not** the DAC
tick clock and must never be used as one.

### Measured DAC tick clock (`tick_cycles`)

| Variant | Player / loop | tick_cycles | tick_rate | NextRow min/mean/worst |
|---------|---------------|-------------|-----------|------------------------|
| 0x03 | main.asm `oliv3_MainLoop`                  | 160 | 6250 Hz | 79 / 303.5 / 518 |
| 0x04 | main_pcm_loop.asm `oliv3_MainLoop` (PCM ch2)| 200 | 5000 Hz | 81 / 390.5 / 653 |
| 0x04 | main_pcm_loop.asm `oliv3_MainLoopWave` (wave ch2) | 200 | 5000 Hz | — |
| 0x05 | main_simple.asm `oliv3_MainLoop`           | 130 | 7692 Hz | 79 / 177 / 275 |

0x04 has two MainLoops; both measure **200** cycles because the wavetable loop is
NOP-padded +40 to match the PCM one. `Timing::tick_cycles_for` / `Engine::ch2_is_pcm`
still pick the correct render path, but the clock is the same 200 either way. All
numbers are measured by `tools/cycle6809.py` from the asm6809 listings; the
per-instruction audit, the implied-tick plausibility check and the note-36 pitch
check live in `docs/PLAYER_TIMING.md`.

| Variant | freq REF (note 36) | exporter output file |
|---------|--------------------|----------------------|
| 0x03 | 0x0569 | thomson3ch.bin       |
| 0x04 | 0x06BD | thomson2ch1pcm.bin   |
| 0x05 | 0x045C | thomson3chsimple.bin |

The physical pitch of the reference note is `freq_hz = 1_000_000 / tick_cycles *
REF / 65536` (one phase advance per tick, table index `phase >> 8`, 16-bit
accumulator). Note 36 is C3 (≈130.81 Hz); with the corrected clocks it yields
≈132.1 Hz on 0x03 (`1e6/160 * 0x0569/65536`), ≈131.0 Hz on 0x05 (`1e6/130 *
0x045C/65536`) and ≈131.6 Hz on 0x04 (`1e6/200 * 0x06BD/65536`) — all within
~1.3 Hz of C3, with no tuning factor applied.
`core/tests/player_timing.rs::note36_pitch_matches_asm_cycle_count` re-derives
these from the rendered DAC output and asserts they match the cycle model.

## Note numbering

- Tracker note index: 0..=95 semitones (Furnace raw note minus 60).
- 96 = pause / note OFF (freq table entry 0).
- A pause freezes the phase accumulator (freq = 0); the DAC keeps the last
  amplitude. This is what the hardware does and the engine reproduces it.
