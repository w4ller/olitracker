# TH3 binary format reference

Byte-level reference for the `.bin` files consumed by the olitracker3v 6809
players. The layouts below are transcribed from the Furnace exporters
(`thomsonBin3ch.cpp`, `thomsonBin2ch1pcm.cpp`, `thomsonBin3chSimple.cpp`,
`thomsonCommon.cpp`). **olitracker output must be byte-identical** given the
same song data.

## Common conventions

- Multi-byte integers are **big-endian** (BE16).
- Magic: `'T' 'H' '3'` + variant ID byte at offset 3. The variant ID is a
  whole byte, not semver: new layouts require a new ID, never a modification.
- Notes: 0..=95 semitones, 96 = pause/OFF. Note 96 must always be present in
  the used-notes list (the exporters force it).
- Volumes: 0..=15 (Furnace volume `>> 4`). The used-volumes list always contains
  15, referenced or not: every record repeats the running level, so the rows
  before the first volume cell read the default 15 and must index its block
  (writers that only stored 15 when no other level existed made those rows read
  the first level in the table instead).
- The players do NOT validate magic/version at runtime: correctness of the
  pairing bin/player is the producer's responsibility.

## RLE pattern records

- Each record is `stride` bytes; the last byte is `repeat = runLength - 1`
  (how many additional logical rows this record covers). `repeat = 0` is the
  normal single-row case.
- A row with an explicit note/OFF, or a row carrying a break, always opens a
  new record.
- The pattern directory stores the **physical record count** per pattern,
  not logical rows.
- Before compression, each pattern is truncated to the max `playLength`
  required by the orders that reference it (see "Pattern break").

## Order table

- `orderCount * 4` bytes: `(patId0, patId1, patId2, playLength)` per order.
- Pattern IDs are compact per-channel indices (0-based, assigned in ascending
  original pattern index order after deduplication).
- `playLength` is the number of logical rows actually played for that order.

## Pattern directory

- `(patCount0 + patCount1 + patCount2) * 3` bytes.
- Entry: `dataOffset` BE16 (absolute, from file start) + `physicalLength` u8.
- Entries are ordered by channel, then by compact pattern ID.
- Offsets are patched after the pattern data pass.

## Pattern break and tempo events

- Effect `0x0D` in any channel marks a break row. The order's `playLength`
  becomes `breakRow + 1`.
- Effect `0xF0` with value 1..=255 on channel 0 changes BPM. The tempo table
  is a list of `(absoluteRow BE16, samplesPerRow BE16)` events; the first
  event is always at row 0. `absoluteRow` counts played rows across orders
  (respecting break truncation). See THOMSON_DAC.md for the `samplesPerRow`
  formula, which is variant-specific.

---

## Variant 0x03 — 3 wavetable channels (full)

Player: `main.asm`. Exporter output: `thomson3ch.bin`.

Header (14 bytes):

| Offset | Field |
|--------|-------|
| 0..2   | `'T' 'H' '3'` |
| 3      | `0x03` |
| 4..5   | orderCount (BE16) |
| 6..8   | patCount[0..2] |
| 9      | usedNotes count |
| 10     | usedVolumes count |
| 11     | usedInstruments count |
| 12..13 | tempoEventCount (BE16) |

Sections, in order:

1. Tempo table: `tempoEventCount * 4` bytes.
2. Order table: `orderCount * 4` bytes.
3. Pattern directory: `(patCount0+1+2) * 3` bytes.
4. Pattern data: 4-byte records `(noteIdx, insIdx, volIdx, repeat)`.
   - `noteIdx`/`volIdx` are indices into the used-notes/used-volumes lists
     (state-based encoding: a record repeats the running note/instrument/
     volume, exactly like the player keeps them).
   - `insIdx` indexes the used-instruments list (wavetable instruments only).
5. Wavetable block: `usedInstruments * 256` bytes, raw wave data (missing
   data padded with `0x80`; missing instrument = 0xFF/0x00 square fallback).
6. Frequency table: `usedNotes * 2` bytes BE16 (`0x0569` reference, note 96 = 0).
7. Volume table: `usedVolumes * 22` bytes (rows of the 16 x 22 volume table).

---

## Variant 0x04 — 2 wavetable channels + 1 PCM channel

Player: `main_pcm_loop.asm`. Exporter output: `thomson2ch1pcm.bin`.

Header (15 bytes): same as 0x03 plus `usedSamples count` at offset 12,
`tempoEventCount` moves to 13..14.

Differences from 0x03:

- Channel 2 pattern records are `(noteByte, sampleIdx|0x80, volIdx, repeat)`:
  - `noteByte`: note index into used-notes, `0x60` = note OFF, `0xFF` = no
    note (inherit; used for RLE-able rows).
  - Bit 7 of the second byte set: the "sample" is actually a wavetable
    (index into usedInstruments); clear: PCM sample index (max 128 samples).
- After the (wave) frequency table: PCM increment table, `usedNotes * 4`
  bytes = `(incLo BE16, incHi BE16)` per note, 16.16 fixed point
  (`round(2^((note-51)/12) * 65536)`, 0 for pause).
- After the volume table: sample directory, `usedSamples * 6` bytes per
  entry: `(dataOffset BE16, length BE16, loopStart BE16)`. `dataOffset` is
  relative to the start of the sample data block; `loopStart = 0xFFFF` means
  one-shot (forward loop only).
- Then the sample data block.

### Sample normalization (export time)

For each used sample (8-bit signed source, truncated to 65535 bytes):

1. `center = round((min+max)/2)` — DC offset correction.
2. `amplitude = max(max-center, center-min)`; the global peak amplitude across
   all samples is the shared reference (relative dynamics preserved).
3. `scale = 127 / referenceAmplitude`, capped at 8.0x; samples with
   `amplitude < 4` get no boost (scale = 1).
4. Per-byte LUT: `v = clamp(round((src - center) * scale), -128..127)`,
   `out = round((v + 128) * 21 / 255)`, clamped to 0..=21.
5. Sample data is stored as these 0..=21 bytes.

Limits: max 16 wavetables (player address table), max 128 PCM samples
(bit 7 reserved), sample length max 65535 bytes.

---

## Variant 0x05 — 3 wavetable channels (simple)

Player: `main_simple.asm`. Exporter output: `thomson3chsimple.bin`.

Header (12 bytes):

| Offset | Field |
|--------|-------|
| 0..2   | `'T' 'H' '3'` |
| 3      | `0x05` |
| 4..5   | orderCount (BE16) |
| 6..8   | patCount[0..2] |
| 9      | N = usedNotes count |
| 10..11 | tempoEventCount (BE16) |

Sections, in order:

1. Tempo table: `tempoEventCount * 4`.
2. Order table: `orderCount * 4`.
3. Pattern directory: `(patCount0+1+2) * 3` (same 3-byte entries).
4. Pattern data: **2-byte records** `(noteIdx, repeat)` — no instrument, no
   volume.
5. Wavetables: exactly `3 * 256` bytes, one per channel in channel order,
   values scaled to 0..=21 (if max > 21, linear scale `21/max`; padding `0x00`;
   missing instrument = full-scale 0/21 square).
6. Frequency table: `N * 2` bytes BE16 (`0x045C` reference, note 96 = 0).

One fixed instrument per channel: the first wavetable instrument used on that
channel. No volume table (the player has no volume handling).

---

## Validation checklist for olitracker exports

1. Magic + variant byte correct.
2. `expectedSize == actualSize` (header + all sections, directory physical
   lengths honored) — same check the inspector "Structure OK" banner does.
3. All directory offsets point inside the pattern data region.
4. Load the `.bin` in the olitracker3v inspector: green banner.
5. Play with the matching player on DCmoto and on real hardware.
