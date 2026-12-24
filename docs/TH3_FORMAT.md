# TH3 binary format reference

Byte-level reference for the `.bin` files consumed by the olitracker3v 6809
players. The layouts below are transcribed from the Furnace exporters
(`thomsonBin3ch.cpp`, `thomsonBin2ch1pcm.cpp`, `thomsonBin3chSimple.cpp`,
`thomsonCommon.cpp`). **olitracker output must be byte-identical** to the
matching exporter version given the same song data. The v0x03 volume-only flag
below is exporter-versioned: olitracker must apply the same rule to stay
byte-identical. Reference fixtures live in `olitracker3v_asm/tests/fixtures/`
and are checked by both `tests/run_tests.py` and `core/tests/volume_only.rs`.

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
- In variant 0x03 a *volume-only* row sets bit 7 of its `volIdx` byte (see
  below). The flag is one of the compared bytes, so a flagged record never
  merges with an unflagged one, while identical consecutive flagged rows do
  merge.
- The pattern directory stores the **physical record count** per pattern,
  not logical rows.
- Before compression, each pattern is truncated to the max `playLength`
  required by the orders that reference it (see "Pattern break").
- Empty rows fold into the previous record's `repeat` (the held record already
  carries the running note/instrument/volume **and effect pair**, see "Record
  effects" below).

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
3. Pattern directory: `(patCount0 + patCount1 + patCount2) * 3` bytes.
4. Pattern data: 4-byte records `(noteIdx, insIdx, volIdx, repeat)`.
   - `noteIdx`/`volIdx` are indices into the used-notes/used-volumes lists
     (state-based encoding: a record repeats the running note/instrument/
     volume, exactly like the player keeps them).
   - `insIdx` indexes the used-instruments list (wavetable instruments only).
   - **Bit 7 of `volIdx` = volume-only flag.** `volIdx` is a 4-bit value
     (0..15), so bits 4..7 are free. The exporter sets bit 7 on a row that sets
     a volume but carries no explicit note and no explicit instrument (a fade
     row), and keeps it set on the carry rows that follow until the next
     explicit note/instrument, so the whole hold merges into one volume-only
     record instead of splitting into a retriggering full record. The player
     then re-points only the volume-table base
     (`volBase = volPtr + volIdx*22`) and keeps the running wavetable,
     frequency and **phase**, so a fade does not retrigger the note. A record
     with bit 7 clear is a full retrigger (the pre-existing behaviour). Songs
     with no fade rows never set bit 7, so they emit byte-identical records —
     the layout is unchanged and **no variant-ID bump was needed**. Older
     `.bin` files (every `volIdx` < 16, bit 7 clear) decode exactly as before.
     - Force a retrigger on the same note by writing an explicit note (even the
       same one) on the row: that clears the flag and produces a full record.
     - Cost: the player pays one `BMI` per channel on the full-record path
       (+3 cycles/channel only when a row is decoded, never on repeat rows),
       and the fade path is ~66 cycles/channel cheaper than a full retrigger
       because it skips the wavetable/frequency reload and the phase reset.
     - **The carry is required, not cosmetic (approved extension).** A carry
       row stores the running note/instrument/volume, i.e. the same payload a
       full record would have; only the flag tells them apart. If the flag
       stopped at the fade row, the first carry row would look like an ordinary
       record start and the player would re-attack mid-fade. Carrying it keeps
       the fade and its hold in one run. Validated on DCmoto hardware.
     - **No variant-ID bump.** `volIdx` is 4 bits, so bit 7 was unused; a song
       with no fade rows produces byte-identical output and every existing
       `.bin` decodes unchanged, so the format byte stays `0x03`. A file that
       *uses* the flag needs a player with the decode path: `main.asm` (0x03,
       all channels), `main_pcm_loop.asm` (0x04, channels 0/1 - channel 2 is PCM
       and keeps its own `0xFF` "continue" note byte) and
       `main_pcm_loop_fx06.asm` (0x06, channels 0/1, where a flagged row behaves
       exactly like the existing `0xFE` keep). No exporter emits the flag for
       0x04/0x06 yet.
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
3. Pattern directory: `(patCount0 + patCount1 + patCount2) * 3` (same 3-byte
   entries).
4. Pattern data: **2-byte records** `(noteIdx, repeat)` — no instrument, no
   volume.
5. Wavetables: exactly `3 * 256` bytes, one per channel in channel order,
   values scaled to 0..=21 (if max > 21, linear scale `21/max`; padding `0x00`;
   missing instrument = full-scale 0/21 square).
6. Frequency table: `N * 2` bytes BE16 (`0x045C` reference, note 96 = 0).

One fixed instrument per channel: the first wavetable instrument used on that
channel. No volume table (the player has no volume handling).

---

## Variant 0x06 — 2 wavetable channels + 1 PCM/wavetable channel, per-channel FX (*experimental*)

> **Status: experimental (authored 0x06 is an export target since Decision 27).**
> Player: `main_pcm_loop_fx06.asm` (asm branch `th3-06-fx`); exporter
> counterpart `thomsonBin2ch1pcmFx.cpp` on the same branch. olitracker implements
> a **read-only importer and preview**: `Target::Th3V06`, a `VariantProfile` in
> `core::variant`, the tick simulator in `core::fx`, and the file's raw tables
> in `Song::th3_v06` (frequency table, PCM increments, volume rows, 6-byte RLE
> records, play lengths and tempo events, all preserved verbatim). A
> **hand-authored** 0x06 song has no raw tables and previews with canonical
> 0x06 assets synthesized from the song (frequency, PCM increments, volume rows,
> records, lengths and tempo events); imported files always keep their own
> tables. Authored 0x06 channel 2 supports both wavetable and PCM sample
> instruments: sample instruments resolve through `Song::samples` into a kit
> synthesized at `Engine::new` using the same resolved bytes/5000 Hz rate as the
> 0x04 exporter, with a byte-addressed contiguous `(offset, length, loopStart)`
> directory (no alignment padding; `loopStart` carried, playback currently
> one-shot like imported kits). A **serializer** for authored songs
> (`core::th3_v06::serialize_v06`, Decision 21) packs the same canonical
> assets/kit into the exact layout below; since Decision 27 it is the path behind
> `th3::export(Th3V06)`, gated by the catalog payload window (`$3100..$7FFF`,
> `0x4F00` bytes), so authored 0x06 songs are an **experimental export target**.
> Imported 0x06 songs keep their tables verbatim and the serializer refuses them
> (never re-exported). The layout below is the ground truth for the importer,
> serializer and preview engine.
>
> Everything below is transcribed from the player's own decode code. Where the
> player only *reads* a table the format does not constrain (frequency values,
> increments, volume rows, sample bytes), the field is marked **undefined**
> instead of being copied from an exporter, which would make this section a
> second, drifting source of truth.

Header (15 bytes):

| Offset | Field |
|--------|-------|
| 0..2   | `'T' 'H' '3'` |
| 3      | `0x06` |
| 4..5   | orderCount (BE16) |
| 6      | patCount0 |
| 7      | patCount1 |
| 8      | patCount2 |
| 9      | N = frequency-table entry count, **fixed 97** (notes 0..=95 + pause) |
| 10     | V = volume-row count |
| 11     | I = wavetable-instrument count |
| 12     | S = sample count |
| 13..14 | tempoEventCount (BE16) |

Sections, in order (the same order as 0x04):

1. Tempo table: `tempoEventCount * 4` bytes, `(absoluteRow BE16,
   samplesPerRow BE16)` — identical to 0x03/0x04.
2. Order table: `orderCount * 4` bytes,
   `(patId0, patId1, patId2, playLength)`.
3. Pattern directory: `(patCount0 + patCount1 + patCount2) * 3` bytes, entry
   `(dataOffset BE16, physicalLength u8)`. `dataOffset` is file-absolute (the
   player patches it with `+= SONGDATA`, i.e. the load address of the file) and
   `physicalLength` counts **6-byte** records, so a pattern holds at most 255
   records.
4. Pattern data: `physicalLength * 6` bytes per pattern; channel order and
   compact pattern IDs exactly as 0x03..0x05.
5. Wavetable block: `I * 256` bytes of raw wave data, one block per instrument
   (`waveBase = wavePtr + insIdx*256`). Limit: `I <= 16` (the player's address
   table is 32 bytes).
6. Frequency table: `N * 2` bytes BE16, **always 97 entries** (`N` is fixed
   here, it is not a used-notes count as in 0x03..0x05). Indexed by the raw
   note number; slot 96 is the pause slot and the player expects it to hold 0.
   - **Undefined by the player:** the reference counter the values are computed
     from. The `0x0569` reference of the 0x03 section is *not* guaranteed here;
     whatever the exporter writes is what the player plays.
7. PCM increment table: `N * 4` bytes, `(incLo BE16, incHi BE16)` per note, 16.16
   fixed point — the same shape as 0x04, but with 97 entries.
   - **Undefined by the player:** the increment formula and reference note (the
     decode path only adds `note*4` to `pcmFreqPtr`).
8. Volume table: `V * 22` bytes, 22-byte rows; `volIdx` addresses a row
   (`volBase = volPtr + volIdx*22`). The volume-only path masks `volIdx` to 4
   bits (see below), so in practice `V <= 16`.
   - **Undefined by the player:** the 22 levels inside a row.
9. Sample directory: `S * 6` bytes, `(dataOffset BE16, length BE16,
   loopStart BE16)` per entry. `dataOffset` is relative to the sample data
   block; `loopStart = 0xFFFF` means one-shot (forward loop only).
10. Sample data block: the bytes the PCM channel streams out.
    - **Undefined by the player:** the value range / normalization of those
      bytes; the player feeds them to the DAC as-is.

### Pattern records (6 bytes)

`(noteIdx, insIdx, volIdx, fxType, fxParam, repeat)`; `repeat` is read **last**
(`runLength - 1`, as in every variant). `oliv3_NextRow` reads the volume byte
`(offset 2)` before anything else on channels 0/1 to test its bit 7.

Channels 0/1, and channel 2 when `insIdx` bit 7 is set (shared wavetable):

| Offset | Field | Meaning |
|--------|-------|---------|
| 0 | `noteIdx` | 0..=95 semitones; 96 = pause (ch0/ch1 only, freq 0 in the table); `0xFE` = **keep** |
| 1 | `insIdx` | wavetable index (on ch2 bit 7 = "wavetable, not sample") |
| 2 | `volIdx` | volume-row index; **bit 7 = volume-only flag** (ch0/ch1) |
| 3 | `fxType` | effect id, see below |
| 4 | `fxParam` | effect parameter |
| 5 | `repeat` | RLE hold count, read last |

- **Keep (`0xFE`)**: no new note — the frequency is not reloaded and neither the
  waveform phase nor the arpeggio phase is reset; the record's `fxType`/
  `fxParam`, `volIdx` and `insIdx` are applied as usual. Channel 2 also accepts
  the legacy `0xFF` keep that pre-0x06 exports emit.
- **Channel 2 extra sentinel**: on ch2's wavetable path `0x60` is OFF and is
  tested *before* the pause note, so note 96 is only reachable on channels 0/1.
- **Volume-only flag (ch0/ch1 only)**: bit 7 of `volIdx` re-points the volume
  base and nothing else — no note, instrument or phase change; the fx bytes are
  still applied. The player masks the byte with `0x0F` on that path, so a
  flagged record addresses volume rows 0..15. Same semantics as 0x03/0x04; ch2
  has no such branch.

Channel 2 sample records (`insIdx` bit 7 clear):

| `noteIdx` | Meaning |
|-----------|---------|
| `0xFF` | continue: keep pitch and sample |
| `0x60` | note off (silence) |
| 0..=95 | trigger `freq2 = pcmFreqPtr[note]`, sample `insIdx & 0x7F` |

`fxType`/`fxParam` are still stored for those records but the player forces the
wavetable FX state to `0x03` (`FX_NONE`) on the sample path, so the bytes have
no audible effect: ch2 sample rows cannot carry effects in this player version.

### Record effects (`fxType` / `fxParam`)

Applied on channels 0/1 always and on channel 2 only in wavetable mode:

| `fxType` | Effect | `fxParam` |
|----------|--------|-----------|
| `0x00` | arpeggio | `0xXY`: X semitones on tick 1, Y on tick 2, base note on tick 0 |
| `0x01` | slide up | 8-bit unsigned delta added to the phase increment every tick |
| `0x02` | slide down | same delta subtracted |
| `0x03` | no effect (reserved) | the player rewrites `(0x00, 0x00)` to this pair |
| other | no effect | — |

Slides are **raw linear deltas on the 16-bit increment**, not semitone-quantized.
A `(0x00, 0x00)` pair is rewritten to `0x03` so the arpeggio stage never runs
with a zero offset. Pitch is read from a 6144-byte fine-pitch table (32 steps
per semitone) that the player builds at startup in the banked window at
`$8000..$97FF`; it is **not** part of the file. The serialized payload itself
runs from `$3100` to `$7FFF` at most (`$4F00` bytes): the `$6000..$7FFF` tail
lives in the lower half of banked-window page 0 (the startup page the player
restores after every fine-table page-6 switch) and never overlaps the
`$8000..$97FF` table.

**Authored effect memory (serpentine `fxType`/`fxParam`, olitracker only):**
the player keeps no effect memory of its own — `oliv3_NextRow` loads each
record's pair into `oliv3_fxType0/1/2w` and rewrites `(0x00, 0x00)` to
`FX_NONE` (`0x03`) — so a repeated effect must be written into every record.
Authored 0x06 synthesis (`engine::synthesize_v06_patterns`) mirrors the Furnace
exporter's "Effect memory (Furnace-compatible 'continued slides/arps')"
(`thomsonBin2ch1pcmFx.cpp`): per pattern, an explicit effect cell overwrites a
remembered `(fxType, fxParam)` (an all-zero arpeggio `0000` clears it), the
`0x0D` break leaves it untouched, an empty effect cell keeps it, and the
remembered pair is emitted on every record and re-applied by `repeat` hold runs.
While the channel has no real note (before the pattern's first note or after a
pause note) the memory stays pending and the emitted pair is `(0x00, 0x00)`.
The memory is per pattern (patterns are shared by orders, the player decodes
statelessly) and channel 2 wavetable records follow the same rule even though
Furnace leaves ch2 per-row, because this player applies the fx bytes on those
records. Empty rows fold into the previous record's `repeat` unconditionally
(that record already carries the running pair). Imported files are not affected:
their raw records are replayed verbatim. See `docs/DECISIONS.md` 23.

### Timing

`TICKS_PER_ROW = 6`: a row is divided into 6 ticks and `oliv3_ProcessTick` runs
once per tick boundary, never inside the sample loop (which keeps its constant
cycle count). Each tick costs 311 cycles on every path (isochronous; checked by
the asm side's `tools/check_cycles_fx06.js`), so a row costs `6 * 311` plus the
boundary/NextRow tail. Tempo events still carry `samplesPerRow` and the player
splits each one into 6 tick lengths. An imported file carries its own tempo
table; an authored song synthesizes one with the 0x04-compatible formulas
(`Timing::samples_per_row_mode`), matching the canonical nominal value at the
same BPM. The preview engine's measured hardware row model is shared by both
paths.

The asm header prices a row at `C_ROW = 2439` and itself flags it
**provisional** (the `NextRow` term is a placeholder and `ComputeTicks` has a
sample-count-dependent cost). It is not a calibration source.

### Offline renderer (v1)

- **Player image and spec:** the committed fx06 player-image template is the
  4096-byte code region `$2100..$30FF` (SHA-256
  `548d7c9ca4701e4f1d727421e2bd8fea8df6559cc0d914e8a481fc167d260999`), shared
  by both committed fixtures. Spec: entry/image base `$2100`, song image offset
  `$1000` (payload at `$3100`), max payload `$4F00` (≈19.75 KiB, `$3100..$7FFF`,
  with `$6000..$7FFF` in banked-window page 0 below the `$8000..$97FF`
  fine-pitch table), stack `$5FFF`, DAC `$A7CD`.
- **Boot convention:** boot runs the reset path only until the player's first
  `$A7CD` write (`oliv3_InitDAC` `$3F`), consumes that write, and timestamps
  playback from the next write at cycle 0.
- **Pinned period estimators:** fx `125_064.86 ± 2`, synth `124_103.10 ± 10`
  (arithmetic mean of the 64 full DAC-write row periods, `spr = 591`, rows
  0..=63; MAME 0.289 `tools/mame/test.lua`, cycle-for-cycle), plus the exact
  204-cycle `oliv3_MainLoop` out-of-range gap class (rows 0..=63) at 60/64 and
  32/64 rows. **Rollback warnings:** replay without bank emulation advertises
  itself; the synth fixture is hardware-daemon only, never used for parity
  claims.

### Differences from 0x04

- 6-byte records with an fx pair; `repeat` stays the last byte.
- `N` is fixed at 97, so `noteIdx` is a raw semitone instead of an index into a
  used-notes list, and `volIdx` indexes the `V` volume rows directly.
- `0xFE` keep on wavetable records (plus the legacy `0xFF` on ch2), `0x60` OFF
  on ch2's wavetable path.
- Effects vocabulary `0x00`/`0x01`/`0x02` with `0x03` reserved.
- 6 ticks per row instead of one DAC-paced row.
- Sample-byte range, increment formula and volume-row contents are left to the
  exporter and are **undefined** here.

---

## Validation checklist for olitracker exports

1. Magic + variant byte correct.
2. `expectedSize == actualSize` (header + all sections, directory physical
   lengths honored) — same check the inspector "Structure OK" banner does.
3. All directory offsets point inside the pattern data region.
4. Load the `.bin` in the olitracker3v inspector: green banner.
5. Play with the matching player on DCmoto and on real hardware.
