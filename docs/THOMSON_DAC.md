# Thomson 6-bit DAC audio — hardware and synthesis model

This document is the authoritative reference for how thomtracker must sound.
It mirrors the olitracker3v players (6809 assembly) and Furnace exporters.

## Machines

- **Thomson MO6/TO8 family**: Motorola 6809E @ 1 MHz, no sound chip.
  Audio is produced by software writing a 6-bit DAC (the olitracker3v players
  use `$A7CD`/`$A7CF`). All timing math in the project assumes 1 cycle = 1 µs.
- **Tandy Colour Computer**: also 6-bit DAC audio; the synthesis core is
  identical, only the hardware addresses and player differ. CoCo is a planned
  target: new player + new target preset, no changes to the core engine.

## The MainLoop tick

Each player runs a MainLoop that writes the DAC once every `C_LOOP` CPU cycles.
The DAC therefore updates at a fixed tick rate:

```
tick_rate = 1_000_000 / C_LOOP   [Hz]
```

Between ticks the DAC holds its value (zero-order hold). The thomtracker
engine (`core/src/engine.rs`) reproduces this exact behavior and must never
"smooth" the output: the preview must sound like the hardware.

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

| Variant | Player | C_LOOP | OVERHEAD | TEMPO_COMP | rounding | tick rate |
|---------|--------|--------|----------|------------|----------|-----------|
| 0x03 | main.asm          | 127 | 382         | 0.79 | round | ~7874 Hz |
| 0x04 | main_pcm_loop.asm | 200 | 427 (403+24)| 1.00 | floor | 5000 Hz  |
| 0x05 | main_simple.asm   | 105 | 300         | 0.79 | round | ~9524 Hz |

These constants encode the measured cycle cost of each player. They are
intentional per-variant values — never factor them out.

| Variant | freq REF (note 36) | exporter output file |
|---------|--------------------|----------------------|
| 0x03 | 0x0569 | thomson3ch.bin       |
| 0x04 | 0x06BD | thomson2ch1pcm.bin   |
| 0x05 | 0x045C | thomson3chsimple.bin |

## Note numbering

- Tracker note index: 0..=95 semitones (Furnace raw note minus 60).
- 96 = pause / note OFF (freq table entry 0).
- A pause freezes the phase accumulator (freq = 0); the DAC keeps the last
  amplitude. This is what the hardware does and the engine reproduces it.
