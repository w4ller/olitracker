# Decisions

Recorded UI and model decisions for olitracker. Each entry states the decision,
the rationale, and any consequence for the core model or for the TH3 byte
output. The byte-exact guarantee is non-negotiable: the snapshot tests
(`render_and_export.rs`, `export_variants.rs`, `export_v04_pcm.rs`) and the
committed demo binaries (v03, v04, v04_pcm, v05, legacy and exact) must stay
byte-identical.

## Instruments

1. **No instrument macros.** Macros fit chips that have them, not a raw 6-bit
   DAC. An instrument is `name` + a reference to a wavetable or a sample + a
   fixed volume.

   *Consequence:* `Instrument { name, source: InstrumentSource, volume: u8 }`
   with `InstrumentSource = Wavetable(usize) | Sample(usize)`.

   *Volume semantics:* the instrument fixed volume is only a **default the
   editor applies when a note is entered**. It must never multiply or gate the
   cell volume, so neither preview nor export changes (Q3).

2. **Flat lists, no folders.** Instruments, wavetables and samples are three
   flat named lists. An instrument *references* a wavetable/sample by index.

   *Consequence:* `Song { instruments, wavetables, samples, ... }`. The
   exporter keeps `usedInstruments` as **instrument** indices (one wave emitted
   per used instrument), so the byte output of 0x03/0x04/0x05 is unchanged
   (demos have exactly one wavetable instrument, and the PCM fixture adds one
   sample instrument).

## Cells

3. **Strategy A via `Option`.** Every cell conceptually holds note, instrument,
   volume and one or more effect columns. An empty field is `None`
   (empty/inherited, like Furnace); a set field holds the value.

   Keep the existing `Option<u8>` fields on `Row` (note/instrument/volume):
   `Option` already covers strategy A — the data stays in the save even when
   the current target ignores it — and it keeps the exporter RLE behavior
   exactly as it is. **No `Cell` rewrite and no separate `*_set` flags.**

   The only additions are `effects: Vec<Effect>` per cell (each `Effect` carries
   a type + parameter, `None` = empty) and a project field `effect_columns`
   (default 1). Exporters and the engine read only the **first** effect column
   (Q6).

## Export

4. **The target profile decides the export.** Export drops what the target does
   not support and reports it (e.g. "0x05: volumes ignored in N cells"). The
   editor greys out unsupported columns but never deletes their data.

## Orders and layout

5. **One column per channel,** one pattern index per channel. Today's player has
   3 channels; this is a target-profile property (decision 11), not a constant
   baked into the model.

6. **Pattern length is global** for the song, 1..256 rows.

## Tempo

7. **Tempo panel:** BPM, `rows_per_beat`, `TempoMode` (Legacy/Exact) and the
   estimated player BPM (derived from the exact `samples_per_row` stored in the
   bin). No "speed" control until effect/ID 0x06 is ratified.

## Wavetables and samples

8. **Wavetables — variable width and height, source resolution.** A wavetable is
   `Wavetable { name, width: usize, height: u16, points: Vec<u16> }` where every
   point is in `0..=height` and `points.len() == width` (enforced by
   `Wavetable::new`). The standard/default is **256 wide x height 21**
   (`Wavetable::standard`, `height == WAVE_MAX == 21`), which stores DAC-native
   `0..=21` values — the same bytes as the old `Box<[u8; 256]>`.

   Quantization happens only in `quantize_wavetable(&wavetable, &profile) ->
   [u8; 256]`, used by **both** preview ([`Engine`]) and export, so what is heard
   equals what is exported (decision 10):

   - **Resampling width → 256:** nearest-neighbour, integer-only. Output cell `o`
     reads source point `s = o * width / 256` (integer floor). A 256-wide table
     maps one-to-one (`s == o`) and is reproduced exactly; a 32-wide table
     repeats each point 8 times; wider tables decimate.
   - **Rescaling height → `profile.per_channel_max`:** round-to-nearest (half up),
     done in integers as `(2*p*max + height) / (2*height)`, clamped to `0..=max`.

   *Identity guarantee:* when `width == 256` and `height == profile.per_channel_max`
   (the standard `256 x 21` table for a 21-max target) `quantize_wavetable`
   returns the 256 points verbatim, so the demo exports stay byte-identical. The
   exporter still emits exactly 256 bytes per used instrument (0x05: `3 * 256`),
   and quantization touches only the wavetable data. Guarded by unit tests
   (`quantize_standard_wavetable_is_identity`,
   `quantize_short_width_resamples_deterministically`,
   `quantize_rescales_height_within_range`,
   `wavetable_constructor_validates_invariant`) and by the byte-snapshot suites.

9. **Samples — source is authoritative.** `Sample.source: Option<SourcePcm>`
   holds the full-resolution mono source retained from WAV import. When `Some`,
   the source is authoritative and `data` is a derived cache produced by
   `quantize_sample(source, target)`. `None` is only for legacy/demo data, where
   `data` is authoritative (Q2). Optional forward loop.

10. **One `quantize(source, target)`** used by both preview and export, so what
    is heard equals what is exported.

## Target profile

11. **Channels are a target-profile property,** not a constant. Today's only
    player has 3 channels, but 2- and 4-channel profiles must be possible.
    Design now with a `TargetProfile`:

    ```text
    profile = { channels, dac_bits, max level per channel, supports_volume,
                supports_instrument, supports_effects, allowed effects }
    ```

    *Consequence:* `Target` stays a 3-variant enum (exporters and
    `Timing::for_target` stay keyed on it); `Target::profile()` is a **derived**
    view (Q5).

## Export popup

12. **One row per format** (TH3 `.bin` per target), options (tempo mode), a
    summary of used wavetables/samples, size, and warnings.

## Editing and windowing

13. **Undo/redo at song-edit level** (simple snapshots).

14. **Fixed Furnace-like panels** for now; docking only if a dependency is later
    approved.

## Settings

15. **Settings come last:** shortcuts, theme, font, audio device, row highlight.

## Save format

16. **Text, extension `.olt`, versioned, diff-friendly.** Implemented **std-only
    in `core`** (no `serde`), so `core` stays dependency-free (Q4). Notes are
    stored as musical names (`C-3`, `B-2`, `C#4`, `OFF`), never as frequency
    counters. One single marker for an empty cell. Unknown fields are ignored; a
    newer format version reports a clear error. `SAVE` stores the whole project
    (unused instruments, wavetables, samples included). `EXPORT` stays as-is and
    contains only what the song uses.

## Assets

17. **WAV import is parsed std-only** (RIFF/WAV), no new dependency (Q7). Other
    audio formats are out of scope until a decoder crate is explicitly approved.
