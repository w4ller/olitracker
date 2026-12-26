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

   *Volume semantics:* the instrument fixed volume is a **list/editor default
   only**. It must never multiply or gate the cell volume, so neither preview
   nor export changes (Q3).

   *Erratum (note entry):* the first implementation also **stamped** that
   default into the cell volume when a note was typed into a cell with an empty
   volume. That is reverted: note entry writes the **note and the selected
   instrument only**. `Row::volume` keeps its meaning — `None` = **inherit** the
   channel's running level (`0xF` at song start, the engine/exporter semantics)
   and an existing `Some(v)` is untouched — and the note entry now advances the
   cursor one row down in the same channel/column (clamped at the last row, any
   block selection collapsed) so melodies can be typed without pressing Down.
   `OFF` (`Tab`) follows the same rule: it writes `OFF` into the row's note
   column (no instrument, no volume) and steps the cursor one row down the same
   way; Shift+Tab writes nothing and does not move, and with edit mode OFF Tab
   stays egui focus navigation (no write, no move).
   The advance is the session-only `OliTrackerApp::edit_step` (default `1`, no
   UI control yet): it is not a `Song` field, is never saved in `.olt` and never
   part of undo — so this stays a UI-only concern, not a format or model change.
   A pattern-source audition resolves the volume the same way the song plays
   (cell → last explicit volume above the cursor → `0xF`); only a list/editor
   audition uses the instrument's fixed volume.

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

   The only additions are `effects: Vec<Option<Effect>>` per cell and a project
   field `effect_columns: usize` (default 1, min 1). `Effect { kind: u8,
   param: u8 }`; a cell carries one optional slot per effect column, `None` =
   empty, so an empty column is distinguishable from an absent one
   (`Row::effect_at(column)` / `Row::set_effect(column, ..)`,
   `Row::primary_effect()` = column 0). `Song::set_effect_columns(n)` resizes every
   cell (grows with empty slots, shrinks by dropping the tail) and returns how many
   non-empty effects it dropped; `Song::effects_lost_if_reduced_to(n)` reports that
   count first, so the UI confirms before reducing. Exporters and the engine read
   only the **first** effect column (`primary_effect`, Q6); extra columns are
   storage/editor only. Because the model owns a `Vec`, `Row` is no longer `Copy`.

## Export

4. **The target profile decides the export.** Export drops what the target does
   not support and reports it (e.g. "0x05: volumes ignored in N cells"). The
   editor greys out unsupported columns but never deletes their data. For effects,
   `th3::export_with_report(song)` returns `(bytes, ExportReport)` where
   `ExportReport { ignored_extra_columns, ignored_unsupported }` counts non-empty
   effects in columns `>= 1` and column-0 kinds outside `allowed_effects` — advisory
   values, never an error. `th3::export(song)` returns the identical bytes alone.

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

9. **Samples — source is authoritative.** `Sample` is
   `{ name, data: Vec<u8>, source: Option<SourcePcm>, loop_start: Option<u16> }`.
   `SourcePcm { rate_hz: u32, samples: Vec<i16> }` holds the full-resolution mono
   source retained from WAV import (std-only). When `source` is `Some`, the
   source is authoritative and `data` is a **derived cache** produced by
   `quantize_sample(source, &profile, target_rate)`. When `None` (legacy/demo
   data), `data` is authoritative and exported unchanged. Optional forward loop
   (`loop_start = None` = one-shot). The single resolver
   `resolved_sample_data(&sample, &profile, target_rate) -> Cow<[u8]>` returns
   `quantize_sample(source, …)` when `source` is `Some`, else `data` verbatim, so
   the 0x04 exporter and the audio preview share one path (decision 10).

   `quantize_sample(source, profile, target_rate)` — the PCM counterpart of
   decision 8 — produces `0..=profile.per_channel_max` bytes:

   - **Resampling source rate → `target_rate`:** nearest-neighbour, integer-only.
     Output length `out_len = samples.len() * target_rate / rate_hz` (integer
     floor); output `o` reads source index `o * samples.len() / out_len`. When
     `target_rate == rate_hz` the length/mapping is the identity.
   - **Normalization signed i16 → `0..=max`:** `-32768..=32767` maps linearly onto
     `0..=max`, round-half-up in integers as `(2*q*max + span) / (2*span)` with
     `q = p + 32768`, `span = 65535`, clamped to `0..=max`. Endpoints:
     `-32768 → 0`, `32767 → max`. **Silence (`p == 0`) maps to the middle level
     `round(max/2)`** — 11 for max 21, 16 for max 31 — the DAC-centered
     convention (the engine maps DAC `0..63` around 0.0 and the decaying-tone
     fixture is centered at `10.5`).
   - **`target_rate`:** the DAC PCM tick rate the stored bytes are stepped at,
     `Timing::pcm_tick_rate()` (`1 MHz / tick_cycles`, rounded): **5000 Hz for
     0x04**. Both the exporter and the engine pass this same value, so a
     `source`-bearing sample exports byte-for-byte as it previews.
   - *Guards:* empty source or zero `rate_hz`/`target_rate` → empty vector; zero
     `per_channel_max` → `out_len` zeros.

   The export still writes only **used** samples (the sample directory + data
   block), and the `source = None` PCM fixture stays byte-identical because
   `resolved_sample_data` returns `data` unchanged.

10. **One quantization path** used by both preview and export, so what is heard
    equals what is exported: `quantize_wavetable` for wavetables (decision 8) and
    `quantize_sample` (+ `resolved_sample_data`) for PCM samples (decision 9).
    The engine pre-resolves both into per-index caches at construction
    (`wave_tables`, `samples`); the exporters call the same functions per used
    instrument/sample.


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
    summary of used wavetables/samples, size, and warnings. Catalog-backed rows
    (variants with a ready `PLAYER_SPECS` entry) add a catalog-driven engine
    select (only matching specs; a single spec is preselected), an editable
    output filename defaulting to `<song>_v<variant>_<engine>.bin` (engine
    changes update only an unedited default), a live
    `payload / song_max` capacity indicator (yellow >90%, red at oversize), and
    a hard Export gate that disables the button with
    `payload exceeds this engine's 0x....-byte limit` next to it. 0x05 has no
    catalog spec, shows no engine select and keeps its pre-catalog flow
    (`<stem>_v05.bin`). The serializer enforces the same catalog `song_max`, so
    the popup gate is not the only guard (decision 26).

## Editing and windowing

13. **Undo/redo at song-edit level** (simple snapshots).

14. **Fixed Furnace-like panels** for now; docking only if a dependency is later
    approved.

## Settings

15. **Settings come last:** shortcuts, theme, font, audio device, row highlight.

## Save format

16. **Text, extension `.olt`, versioned, diff-friendly.** Implemented **std-only
    in `core`** (`core::save`, no `serde`), so `core` stays dependency-free (Q4).
    Header is `olitracker <version>`; then fixed-order sections — `[song]`,
    `[wavetable]`, `[sample]`, `[instrument]`, `[orders]`, `[pattern ch idx]` — one
    `key value` per line, `#` comments and blank lines ignored, lists wrapped to a
    fixed count per line. `[song]` keys: `title`, `author`, `target` (by name),
    `bpm`, `rows_per_beat`, `tempo_mode` (via `name()`/`from_name()`),
    `pattern_length`, `effect_columns`, `channels` (derived from the target).
    Wavetables store `width`/`height`/`points`; samples store `loop_start` plus
    `source` (rate_hz + i16 list) when present, else the u8 `data`; instruments
    store `source` (`wavetable N` | `sample N`) and `volume`; orders are one line
    of per-channel pattern indices; patterns are one block per pattern, one row
    per line, each channel cell as `NOTE INS VOL FX...`. Notes are stored as
    musical names using the existing note model — `C-3` is the player's reference
    note (`36` = `freq::REF_NOTE`), pitch class `n % 12`, octave `n / 12`, so the
    model covers `C-0`..`B-7` plus `OFF` (`96`) — never as frequency counters. A
    **fully empty cell** is the single marker `...`; inside a partial cell an empty
    field is `---` (note), `..` (instrument/volume) or `....` (effect). Unknown
    keys/sections are ignored; a newer format version reports a clear error with
    its line number (no panics). `SAVE` stores the whole project (unused
    instruments, wavetables, samples included). `EXPORT` stays as-is and contains
    only what the song uses.

    **Numeric conventions.** Every index the editor shows is hex: the cell
    instrument and volume bytes, `[instrument]` `volume` and `source` index
    (wavetable/sample N), effect kind and param, `[orders]` pattern indices, and
    the `[pattern <ch> <idx>]` indices. Written in **decimal** are the scalar
    counts/timing and raw data: the wavetable `width`/`height`/`points`, the
    sample `data` and `source` lists (and their `rate_hz`), `loop_start`, and the
    `[song]` scalars (`bpm`, `rows_per_beat`, `pattern_length`,
    `effect_columns`, `channels`). **Volume is 4-bit (`$0`..`$F`).** Future
    importer note: Furnace per-cell volume `$00..$FF` maps to this 4-bit volume
    by taking the high nibble (`v >> 4`).

## Assets

17. **WAV import is parsed std-only** (RIFF/WAV), no new dependency (Q7). Other
    audio formats are out of scope until a decoder crate is explicitly approved.

## Experimental 0x06

18. **0x06 is preview-only, never an export target; authored and imported songs
    share the player.** `Target::Th3V06` has a `VariantProfile` (6-byte records,
    15-byte header, 97 fixed frequency entries, 6 ticks per row), a read-only
    importer and a preview player. `core::fx` reproduces
    `oliv3_NextRow`/`oliv3_ProcessTick` (verified per tick against
    `olitracker3v_asm/tools/emulate_fx06.js`), and `V06Playback` replays raw
    records so `0xFE` keeps and volume-only rows survive.
    - **Imported 0x06 stays byte-verbatim.** The file's 97-entry frequency
      table, 97 PCM increments, 22-byte volume rows, raw 6-byte RLE records,
      play lengths and tempo events are copied into `Song::th3_v06`; the player
      treats them as opaque and never re-derives them from canonical tables.
      `Engine::new` prefers `song.th3_v06` whenever it is present, and the
      imported path keeps the file's tempo table and measured clock.
      `song_freq_table` also prefers `th3_v06.freq` so editor/audition previews
      never switch pitch.
    - **Authored 0x06 synthesizes canonical `Th3V06Assets`.** When
      `song.th3_v06` is `None`, `engine::authored_v06_assets` builds the
      canonical 0x06 tables: frequency = `generate_freq_table(REF_NOTE=36,
      REF_V04=0x06BD)` (note 96 = 0), PCM increments = `freq::pcm_increment`
      (root note 51 -> `0x10000`, 0 at 96), volume rows = `VOLUME_TABLE`
      (16 x 22), plus raw records, play lengths (with `0x0D` break truncation)
      and tempo events synthesized from the song itself. It plays through the
      same `V06Playback`.
    - **`Timing::for_target(Th3V06)` mirrors 0x04** for the authored path:
      `c_loop=200.0`, `overhead=427.0`, `tempo_comp=1.0`, `use_floor=true`,
      `tick_cycles=200.0`, `row_overhead_cycles=390.5` (worst 653.0). The
      frozen 0x03/0x04/0x05 values are untouched. **Why the 0x04 formula:**
      it matches the canonical nominal value the Furnace exporter counterpart
      (`thomsonBin2ch1pcmFx.cpp`) would emit at the same BPM, so an authored
      song and an imported `.bin` at the same BPM sound identical in preview
      and stay consistent with fixtures. Hardware-speed fidelity (the measured
      390.5 cycles/row model with its unexplained +529.5 residual) is a
      separate milestone that will address **both** paths uniformly — no
      correction is baked into the authored synthesis alone.
    - **PCM kit synthesis (supersedes Rider B):** authored 0x06 channel 2
      supports **both** wavetable and sample instruments. An
      `InstrumentSource::Sample(idx)` resolves through `Song::samples`;
      `engine::authored_v06_kit` builds the kit at `Engine::new` in order of
      first use on channel 2 (keyed by instrument, max 128), through the same
      `resolved_sample_data` pipeline as the 0x04 exporter/preview at the 0x06
      PCM tick rate (5000 Hz) and 0..=21 range (`source: None` data verbatim,
      lengths capped at `MAX_SAMPLE_LEN`). The directory stores
      `(offset, length, loop_start)` with **byte-addressed, contiguous**
      offsets exactly like the 0x04 exporter/importer and the 0x06 player
      (`sampleBase2 = sampleDataPtr + offset`; there is no 128-byte alignment
      or padding in this format); `loop_start` is carried (`None` = one-shot,
      `0xFFFF` on disk). Channel-2 records carry the kit index with bit 7 clear
      for samples and `WAVETABLE_MARKER | index` for wavetables, so mixed songs
      work; two patterns reusing an instrument share one kit entry. A sample
      instrument whose sample is missing/out of range keeps the safe clamped
      wavetable fallback. `loop_start` is carried but `V06Playback` does not
      implement PCM loop wrap yet, so authored samples play one-shot exactly
      like imported kits (a separate known gap). Kit editing remains out of
      scope.
    - `th3::export(Th3V06)` still returns `Err` (no exporter). `.olt` persists
      imported tables in an optional `[th3_v06]` section; an authored 0x06 song
      has none and round-trips through the song model (including its samples).
      `Engine::unavailable()` is a transitional compatibility shim returning
      `None`, kept only until the frozen import tests are next reopened.
    - *Erratum:* the "preview-only, never an export target" headline and the
      "`th3::export(Th3V06)` still returns `Err` (no exporter)" sentence above
      are superseded by Decision 27 — authored 0x06 songs are now an
      **experimental export target** behind the catalog payload window, while
      imported 0x06 tables stay verbatim and are still never re-exported.
      Everything else in this decision stands unchanged.

## Playback

19. **Pattern break (`0x0D`) is honored by the preview engine, like the
    exporter.** A row carrying `0x0D` in the **first effect column** of any
    channel ends its order after that row sounds: the playhead then jumps to the
    next order, row 0. The engine precomputes each order's effective length at
    construction the way `th3::build_patterns` derives `playLength` (the first
    row with a column-0 break on any of the three channels, so the order lasts
    `break_row + 1` rows; no break = `song.pattern_length`), so `next_row` only
    compares integers and the audible result matches the exported `playLength`.

    *Consequence:* the effect parameter is ignored (`0D05` == `0D00`), extra
    effect columns are storage/editor only (decision 3), and a break is an
    **early order end**: `loop_playback` (`false` finishes after the break row,
    `true` wraps to order 0), `loop_order` (repeats the shortened order) and
    `finished` keep their meaning; `Engine::with_start` clamps a start row past
    the break to the order's last played row. The song model, the exporters and
    every `.bin`/snapshot byte are unchanged. 0x06 keeps no break logic of its
    own: `V06Playback` already walks the imported `playLength`s. (0xF0 tempo
    changes during playback are honored as of decision 20.)

20. **Tempo changes (`0xF0`) are honored by the preview engine, mirroring the
    players.** All three release players carry the same tempo machinery:
    `oliv3_NextRow` calls `oliv3_CheckTempo` for the row about to be loaded;
    `CheckTempo` compares the absolute played-row counter `oliv3_currentRow`
    with `oliv3_nextTempoRow` (`CMPD`/`BNE`) and loads the event's
    `samplesPerRow` (`main.asm` 537/588/541, `main_pcm_loop.asm` 744/795/748,
    `main_simple.asm` 508/561/512); `oliv3_ResetTempo` clears the counter,
    re-points `tempoPtr` at event 0 and re-runs `oliv3_InitTempo` on song wrap
    (`main.asm` 304, `main_pcm_loop.asm` 440, `main_simple.asm` 276), and
    `oliv3_currentRow` increments at the end of `NextRow` (`main.asm` 813,
    `main_pcm_loop.asm` 1100, `main_simple.asm` 666). A `0xF0` in **column 0 of
    channel 0** with parameter `1..=255` sets the row time **from its own row
    on** (`samples_per_row_mode(param, song.tempo_mode)` — the same integer the
    exporter stores, so what is heard equals what is exported); `0x00`,
    channels 1/2 and columns `>= 1` are inert. `Engine::with_start` precomputes
    the whole map once with ONE walk in play order over the break-truncated
    `order_lengths` (decision 19), as `absoluteRow -> samples_per_row` events
    plus the reset-on-wrap sentinel (`total_rows` -> event 0's tempo);
    `next_row` looks the loaded row up, so the tempo persists across orders,
    wrapping to order 0 restores event 0 (a `0xF0` on row 0 is event 0, as the
    exporter overwrites `table[0]`) and a `loop_order` wrap re-enters at that
    order's entry tempo. A `0xF0` after the break row is never walked and a
    `0xF0` on the break row is skipped too (both inert); the exporter's table
    may carry the break-row event — the difference is intentional.

    *Consequence:* row duration is exactly the event's integer `samples_per_row`
    DAC ticks; the DAC tick phase is the single continuous `cycle_acc` and is
    never re-synchronised at a row boundary (row boundaries land on the global
    tick grid, the host-rate conversion accumulates fractionally). `Timing`,
    `samples_per_row_mode`, the exporters and every `.bin`/snapshot byte are
    unchanged. 0x06 keeps its own path: `V06Playback` already reads the imported
    `(absoluteRow, spr)` tempo table (pinned, no new logic). The Speed panel's
    "player ≈ BPM" label still reads `song.bpm` and does not follow `0xF0`
    changes at the playhead — a follow-up.


21. Preview sound comes from an emulated 6809 running the real player binaries. 
    The tracker model (notes, volumes, effect vocabulary, .olt) is frozen and
    player-independent. Audible preview is produced by a std-only 6809 CPU emulator 
    executing the actual player .bin (frozen release players, SHA-256 pinned blobs),
    snooping DAC writes ($A7CD/$A7CF) with cycle timestamps into the existing 
    ZOH/dactosample chain. Preview ≡ hardware by construction, quirks included.
    Authored songs are serialized to TH3 in memory first — preview ≡ export for 
    free; the synthesized 0x06 assets are the 0x06 serialization path, so 
    enabling th3::export(Th3V06) later needs no new synthesis. Engine-level 
    features are re-expressed on the emulated player state (addresses from the 
    player listings); mute stays a mix-level switch; instrument audition keeps 
    the simple resolver path. The measured-constant engines remain as fast paths 
    and cross-validation references with DAC-equality tests. DAC/RC output-stage 
    modelling stays in THOMSON_DAC.md; DCmoto capture remains the ground-truth 
    validator. Roll-out: spike 0x05 → fx06 → 0x03/0x04, both paths green at every step.
    The 0x06 offline renderer (`mc6809_player` + `Player::from_spec` +
    `Mc6809PlayerSpec` catalog) has landed as its first step. The player catalog
    is manifest-driven: `tools/players/*.json` is the source of truth for the
    pinned blobs, SHA-256/provenance, layout, boot-stop, channel/effect/PCM and
    banking metadata, `tools/gen_player_catalog.py` generates
    `core/src/player_catalog.rs`, and CI runs `--check` to reject drift. The authored
    in-memory serialization path has landed (`core::th3_v06::serialize_v06`);
    `th3::export(Th3V06)` remains refused. The earlier display number "122.654
    cycles/row" from the measured Engine model is withdrawn as a hardware
    figure — it was the synth-average of the model, not a measured fx property.
    The **catalog UI preview** has landed: `ui::app::EngineMode { Measured,
    Emulated }` is an opt-in per-session transport toggle offered when
    `PLAYER_SPECS` has a spec whose `variant` matches the song target (v03/v04
    and fx06 now; v05 has no player spec; Measured stays the default; reset on
    New/Open/Import and every target change; changing it while playing stops
    playback). Emulated mode renders the matched real 6809 player in memory for
    a bounded 10 s at the host rate through `Player::render_authored` (retained
    raw bytes when they match the spec's variant, otherwise the TH3 exporter or
    `serialize_v06` for preview-only 0x06) and feeds that buffer into the same
    cpal mixer as the measured engine; nothing is cached on disk. The lookup is
    `spec_for_variant(song.target.variant_id())` over the generated catalog, so
    a new ready manifest needs no UI change. Measured/emulated DAC equality on
    a pinned fixture (exact on the synth fixture; the documented constant +11 fx
    offset on the first rows) is the standing cross-validation. The measured
    Engine remains the default fast path and still owns the live playhead and
    per-channel mute; the bounded emulated buffer has no live row playhead and
    is a full mix, so per-channel mute does not reach it in this milestone.
    `th3::export(Th3V06)` remains refused. The 0x06 payload ceiling is `$4F00`
    (`$3100..$7FFF`, previously `$2F00`/`$3100..$5FFF`): the `$6000..$7FFF`
    tail is the lower half of banked-window page 0, the startup page the asm
    player saves and restores, and stops at `$8000`, where the fixed page-6
    fine-pitch table (`$8000..$97FF`) begins. The Rust boot loader writes that
    tail through page 0's physical backing store; a `$4F00` synthetic payload
    whose only audible sample bytes lie above `$5FFF` reaches the DAC in both
    `from_spec`/`from_image` captures and in MAME 0.289 `pro128` (first
    non-zero playback write at total cycle 584208; first playback write
    408909). The 0x06 asm payload guard is `SONGEND EQU *` after `SONGDATA` at
    column 0 (asm6809 treats an indented label as an instruction), followed by
    `IF SONGEND>$8000` / `FATAL_SONGDATA_OVERLAPS_FINE_TABLE` / `ENDIF`: a
    payload reaching the `$8000..$97FF` fine-pitch table fails the build. The
    asm guard, `tools/players/fx06.json` (`song_max`/`song_limit`) and the
    manifest payload wording must be updated together; a future
    `gen_player_catalog.py` cross-check reading the EQU from the `.lst` is an
    accepted hardening item. The fixture manifest has five entries (the four
    embedded-player songs across the four variants plus the manifest-only 0x06
    synth bench). `player none` is the supported sentinel in both gates
    (`olitracker` `songs_conformance` and root 2 `tests/run_tests.py`, mirroring
    `source none`) for manifest-only Rust-bench fixtures: both skip the player
    file/`INCLUDEBIN` check and assembly, and the manifest set must match
    `songs/*.bin` instead of a hard-coded entry count. Commits: `30cef21`
    (`olitracker`), `e373477` and `c9f9458` (`olitracker3v_asm`); the "four
    variants" entry-count wording is stale.
    *Erratum:* the three "`th3::export(Th3V06)` remains refused" sentences and
    the "`serialize_v06` for preview-only 0x06" / "enabling
    `th3::export(Th3V06)` later needs no new synthesis" wording above are
    superseded by Decision 27 — that enablement happened exactly as predicted
    here (no new synthesis, the serializer is the export path), and imported
    0x06 songs are still never re-exported.

    *Addendum (target-faithful keyboard audition):* the "instrument audition
    keeps the simple resolver path" sentence above stands, with one
    clarification. The **pattern-grid** audition (`AuditionSource::Pattern`)
    resolves against the song's target through the pure
    `ui::app::resolve_audition_for_target`: on 0x05 the volume is forced to
    `0F` and the instrument is `Song::first_wavetable_instrument_on_channel`
    (the exact `scan_v05` rule — the exporter now calls the same helper, its
    bytes unchanged); a `Sample` instrument stays **silent** with a status hint
    where the exporter emits no PCM (0x03/0x05, and channels 0/1 of 0x04/0x06)
    and auditions normally on 0x04/0x06 ch2. The right-hand lists/editors
    (`AuditionSource::List`, `preview_play_note`, `preview_sample_play_note`)
    stay target-unrestricted. `PreviewBank` owns a `[u32; 97]` PCM increment
    table (`freq::pcm_increment`, or the imported 0x06 file's own
    `th3_v06.pcm_increments`), so an imported 0x06 sample auditions with the
    same step as `Engine`; `set_target` resyncs the preview tick clock,
    frequency and increment tables and releases held voices. Emulated playback
    stays transport-only — audition always uses the measured preview voices.
    No exporter byte, `.olt` field, `Timing` constant or `PLAYER_SPECS` entry
    changes.

    *Addendum (emulated-mode grid audition, supersedes the "transport-only"
    sentence above):* in `EngineMode::Emulated` the **pattern-grid** keyboard
    audition no longer opens a `PreviewBank` voice. `preview_note_on` hands the
    resolved cell to `OliTrackerApp::emulated_audition_note_on`, which builds a
    throwaway one-note `Song` (`core::preview::audition_song` + `AuditionCell`:
    the real target, `bpm`, `rows_per_beat`, `tempo_mode`, instruments,
    wavetables and samples verbatim, `orders = [[0, 0, 0]]`, one sparse
    `AUDITION_PATTERN_LENGTH` (64)-row pattern per channel, `effect_columns = 1`,
    `th3_v06`/`v06_raw` cleared so the mini song is always **authored** and
    `render_authored` serializes it through the unchanged Decision 27 path —
    `th3::export`, i.e. `serialize_v06` for authored 0x06, imported bytes are
    never replayed and never re-exported) and renders
    `EMULATED_AUDITION_SECONDS = 0.5` s at the stream's host rate with
    `Player::render_authored`. The buffer plays from a new fixed-size
    `AudioShared::emulated_voices` bank (`EmulatedVoice` over the existing
    `EmulatedPlayback`, `MAX_EMULATED_VOICES = MAX_PREVIEW_VOICES`,
    steal-the-oldest at capacity) summed with the song and the preview bank on
    the same `0..=63` DAC budget, so the audio callback still allocates nothing.
    The cell carries the cursor channel, the resolved instrument and volume, and
    the cursor row's column-0 effect filtered by
    `core::preview::audition_effect` — only `TargetProfile::allowed_effects`
    (0x06 `0x00`/`0x01`/`0x02`, nothing on 0x03/0x04/0x05), minus `0x0D` break
    (in a one-order mini song it would wrap to row 0 and retrigger the note
    every row) and `0xF0` BPM (it would rewrite the audition's tempo map); the
    0x06 serializer's decision-23 effect memory then re-emits a copied
    arpeggio/slide on every held row, so it sustains for the whole render. The
    key-up **drops** the buffer instantly (no gain ramp): the voice leaves the
    mix on the next sample. `held_keys` now stores
    `AuditionSlot { Preview(usize), Emulated(usize) }`, so a key-up, a channel
    mute, `stop_playback`, `set_target` and `release_all_auditions` cut exactly
    the voice a key-down started; `set_engine_mode` calls `silence_preview` on a
    real change so a render from the other engine cannot keep sounding.
    `AuditionSource::List` and the editor/button previews (`preview_play_note`,
    `preview_sample_play_note`) keep the fast target-unrestricted `PreviewBank`
    path, and Measured mode is untouched. The target gates of the earlier
    addendum run **first**: a muted channel or a `Silent` resolution never
    reaches the emulator. A failed render (oversized authored payload surfaces
    as `PlayerError::Serialize`) sets the status line
    `emulated 0xNN audition failed (<reason>) — using the fast preview` and
    falls back to the preview voice, so a key press always sounds. Two accepted
    limitations: a key held longer than 0.5 s goes quiet until pressed again
    (the render is synchronous — ≈ 0.15 s of debug-build CPU per key press, and
    nothing while held), and an **imported** 0x06 file auditions with the
    canonical 0x06 tables because the mini song is authored (its own
    `pcm_increments`/`freq`/`volume_rows` stay on the `PreviewBank` path).
    Frozen-path invariants: no exporter byte, `.olt` field, `Timing` constant,
    `PLAYER_SPECS`/catalog entry, player image or `th3`/`th3_v06`/`import_th3`/
    `engine`/`mc6809_player`/`mc6809`/`variant` change; `core` stays std-only
    and no dependency is added. Pinned by `core::preview::tests`
    (`audition_song_keeps_target_tempo_and_assets`,
    `audition_song_places_every_cell_and_grows_past_the_default_length`,
    `audition_effect_keeps_per_tick_effects_and_drops_structural_ones`,
    `emulated_audition_sounds_the_note_for_every_catalog_variant`,
    `emulated_audition_carries_the_06_arpeggio_into_the_render`), `ui::audio`
    `tests` (`emulated_audition_voice_sounds_and_drops_on_release`,
    `emulated_audition_buffer_ends_by_itself`,
    `emulated_audition_steals_the_oldest_voice_at_capacity`,
    `emulated_audition_mixes_with_the_song_on_the_same_dac_budget`,
    `release_all_auditions_clears_both_banks`) and `ui::app` `tests`
    (`emulated_grid_audition_renders_the_note_through_the_catalog_player`,
    `emulated_grid_audition_key_up_drops_the_render`,
    `emulated_grid_audition_key_press_and_release_through_a_frame`,
    `emulated_grid_audition_keeps_the_silence_gates_first`,
    `fast_preview_stays_for_lists_and_measured_mode`,
    `switching_the_engine_mode_cuts_the_held_emulated_audition`,
    `muting_a_channel_drops_its_emulated_audition`,
    `a_failed_emulated_audition_render_falls_back_to_the_fast_voice`).

## fx06 MainLoop timing

22. **The fx06 `MainLoop` channel-2 out-of-range path is 4 cycles slower, and
    that is kept as-is.** The micro-spike clock arbitration is closed: the Rust
    emulator matches MAME 0.289 cycle-for-cycle (Δ = 0, rows 0–63, both
    `spike_6809_main_pcm_loop_fx06.bin` and
    `spike_6809_main_pcm_loop_fx06_synth.bin` fixtures), and the hand cycle
    count confirms `oliv3_MainLoop` is **200 cycles in range** and **204 cycles
    out of range**. The +4 is the extended `JMP oliv3_ch2Silence` (4 cycles) that
    precedes the 17-cycle `CLRA` + 6×`NOP` + `BRA` padded silence; the nearby
    "both paths ... 17 cycles" comment omits that `JMP`. The asymmetry is
    **inherited from our 0x04 player lineage** (`olitracker3v_asm/main_pcm_loop.asm`,
    present since commit `d83a462`); presence in any historical Olivetti/Thomson
    ROM player is **NOT verified** — no external source was available. **Decision:
    keep the experimental 0x06 player exactly as-is, asymmetry included.** Any
    timing fix belongs to a future versioned player, not to this one. The
    consequence is that emulated playback of 0x06 songs runs slower than the
    pinned 122.302 BPM model spec by design of the player code; that lower BPM
    is expected behaviour and must never be treated as a test regression.
    `docs/PLAYER_TIMING.md` §6 previously reported a 248-cycle alternate path
    from `tools/cycle6809.py`; that number is a static-walker artifact (the
    walker does not follow `JMP` and prices the wrap path instead of the
    silence path), and the real silence path is 204 cycles. The §6 text has
    been corrected accordingly; no other docs/memory-bank reference carried the
    248 figure. The MAME trace harness is `tools/mame/test.lua`, documented in
    `tools/mame/README.md`.

## 0x06 effect persistence

23. **0x06 effect persistence follows the Furnace convention — authored effect
    memory is carried.** (Supersedes the earlier "a slide or arpeggio dies on the
    next empty row" reading.) The Furnace exporter
    (`src/engine/export/thomson/thomsonBin2ch1pcmFx.cpp`, section "Effect memory
    (Furnace-compatible 'continued slides/arps')") keeps a per-channel
    `(fxType, fxParam)` memory: an explicit effect cell overwrites it (an
    all-zero arpeggio `0000` clears it), the `0x0D` break is not a pitch effect
    and leaves it untouched, and an empty effect cell keeps the remembered pair,
    which is written into every record the channel emits; while a pending pair
    has no real note under it the exporter emits `(0x00, 0x00)`. The 6809 player
    has no effect memory of its own: `oliv3_NextRow` overwrites
    `oliv3_fxType0`/`1`/`2w` with each decoded record's pair and rewrites
    `(0x00, 0x00)` to `FX_NONE` (`0x03`)
    (`olitracker3v_asm/main_pcm_loop_fx06.asm` L107–110, L445–446, L1549–1558,
    L1657–1664, L1738–1749), so persistence has to live in the record bytes;
    `repeat` re-applies the same pair on every held row. Authored 0x06
    (`engine::synthesize_v06_patterns`, **authored path only**) therefore
    synthesizes that memory: explicit overwrites, `0000` clears, `0x0D` leaves,
    empty effect cell continues, held runs re-apply the same pair, nothing is
    emitted while the channel has no real note (before the first note of the
    pattern or after a pause note, the memory stays pending), and the memory is
    **private to one pattern** — patterns are shared by orders and the player
    decodes records statelessly, so the bytes cannot depend on the preceding
    pattern. Channel 2 uses the same rule even though Furnace's exporter leaves
    ch2 per-row ("this exporter has NOT been brought up to date"), because the
    player applies the fx bytes on ch2 wavetable records (sample records force
    `FX_NONE`). Empty rows fold into the preceding record's `repeat`
    unconditionally: the held record already carries the running pair, so folding
    cannot change its duration. Imported 0x06 stays hardware-faithful: raw RLE
    records with repeat are replayed exactly as the player would, persistence
    included, and `Song::th3_v06` bytes are never rewritten. No format byte
    change, no `.olt` change; only the authored record stream changes and the
    committed `test_v06_synth.bin` fixture (built from assets directly) is
    unaffected. Pinned by `core/tests/fx06_authored.rs`
    (`authored_effect_memory_carries_arpeggio_and_slide_across_rows`,
    `authored_effect_memory_clear_break_and_pending_rules`,
    `authored_channel2_wavetable_effect_memory_persists`,
    `authored_slide_persists_across_empty_rows_in_playback`).

## 0x03/0x04 payload ceiling and stack

24. **The 0x03/0x04 players cap the embedded song at `$A000` at assembly time,
    and declare no stack setup.** `olitracker3v_asm/main.asm` and
    `main_pcm_loop.asm` end their `SONGDATA` region with `SONGEND EQU *`
    (column 0), `IF SONGEND>$A000`, an indented
    `FATAL_SONGDATA_OVERLAPS_IO`, and `ENDIF`, placed after the
    `IF LOCAL_SONG`/`ELSE`/`ENDIF` `INCLUDEBIN` block so both the default and
    local-song branches are checked; the guard emits no bytes, so both committed
    fixture images keep their exact SHA-256. The boundary is `$A000`: `$9FFF` is
    the last real RAM byte (the probe found no non-`$FF` bytes above the embedded
    songs up to `$FFFF`) and `$A000` is I/O. That gives `song_limit = $A000` and
    `song_max = $A000 - song_base` (`$4000` for v03 at `$6000`, `$6F00` for v04
    at `$3100`); one byte more fails assembly. The stack is untouched by both
    players: MAME 0.289 (`pro128`) starts and ends every traced song with
    `S = $20B3`, never executes `LDS`, and only balanced `PSHS D`/`ADDD ,S++`
    touch the painted-stack bytes `$20AF..$20B2`. `stack_init = $20B3` is
    therefore an observed caller/ROM value, not a player setup, and the players
    remain unchanged (no added `LDS`). Full method, trace fixtures and raw
    excerpts are in `docs/MAME_PROBE_V03_V04.md`; the probe harness is
    `tools/mame/probe_players.lua`. `tools/players/v03.json` and `v04.json` are
    now `status: "ready"` and `core/src/player_catalog.rs` emits both specs.
    Catalog readiness is metadata/emulation-table publication only:
    `mc6809_player` still pins `PLAYER_FX06` and its RAM bounds, so generic
    v03/v04 offline rendering remains a follow-up. Root 2 commit: `24994e7`.
    Erratum: the original fx06 guard was inert (measured before its
    `INCLUDEBIN`, so `SONGEND` was always `$3100`) and is now active, moved
    after the `INCLUDEBIN` block (root 2 `60c1001`); the
    placement-after-`INCLUDEBIN` rule applies to all future `SONGEND` guards.
    Erratum: the "generic v03/v04 offline rendering remains a follow-up"
    sentence is superseded by commit `13bee56` (this repo), which makes
    `Player::from_spec` load both catalog specs; Decision 25 pins the resulting
    DAC output against fresh MAME 0.289 traces.

## 0x03/0x04 offline renderer cross-validation

25. **The spec-driven 6809 renderer matches MAME 0.289 DAC-for-DAC on v03 and
    v04, so those traces are now golden pins.** Fresh MAME 0.289 (`pro128`,
    2026-12-23 UTC) runs of `tools/mame/probe_players.lua` on
    `spike_6809_main.bin` (v03) and `spike_6809_main_pcm_loop.bin` (v04)
    produced natural-boot traces whose post-`$3F` playback portions contain
    **5098** and **3997** DAC events (62 and 47 distinct values), starting at
    `totalcycles` 201852 / 202185 after the boot write at 200033. Relative to
    the first playback write, `Player::from_spec` reproduces every
    `(cycle, value)` pair exactly, with first playback writes at
    `first_write_cycles` **1819** / **2152** (MAME boot-to-first-write gap =
    renderer), `boot_cycles` **38**, and all guards (`2_000_000` boot /
    `1_000_000` first-write) far from the observed values. The cycle deltas are
    identical event-for-event (**zero offset, zero drift**, stronger than the
    fx06 `±2`-cycle period tolerance): v03 has base tick **160** (5091 gaps)
    with row-boundary gaps after every 775th output at indices
    774/1549/2324/3099/3874/4649 -> `415/276/276/418/276/276`; v04 has **204**
    out-of-range gaps (3915) plus **200** in-range gaps (75, the opening gaps
    0..74) and row-boundary gaps after every 622nd output at indices
    621/1243/1865/2487/3109/3731 -> `560/338/338/480/338/338`.
    The cycle-relative transcripts are committed as
    `core/tests/fixtures/v03_mame_dac.txt` and
    `core/tests/fixtures/v04_mame_dac.txt` (provenance headers carry MAME
    version/date, fixture SHA-256 and absolute boot/first-write cycles) and are
    replayed by `core/tests/player_mame_trace.rs`. The players remain
    unchanged: no asm or fixture byte edits. Any future value or cycle change
    fails in that test with the first differing event index; do not retune the
    golden without a new MAME run. Full tables are in `docs/PLAYER_TIMING.md`
    §11 ("Offline renderer v03/v04 MAME cross-validation").

## Catalog-driven export payload limits

26. **Export payload ceilings are the catalog spec's `song_max`, enforced in the
    serializer.** `th3::export_v03` / `export_v04` (and therefore
    `th3::export` / `export_with_report`) refuse a serialized payload larger
    than `spec_for_variant(variant).song_max`: `0x4000` (16384 B) for v03,
    `0x6F00` (28416 B) for v04, and `0x4F00` (20224 B) for fx06 via
    `th3_v06::SONG_MAX = PLAYER_FX06.song_max` and the derived `$3100..$7FFF`
    window. Errors keep the `PlayerError::SongTooLarge` shape and name the
    variant's own decimal/hex limit and payload window. `th3::export_payload_len`
    is a measurement-only helper used by the export popup to show oversize
    capacity; it never returns bytes or replaces the gate. 0x05 has no catalog
    spec and keeps its previous unlimited/naming behavior everywhere. No
    serializer bytes or export formats change.

## Authored 0x06 export target

27. **Authored 0x06 songs are an experimental export target; imported 0x06 songs
    are never re-exported.** `th3::export` / `export_with_report` now dispatch
    `Target::Th3V06` to `th3_v06::serialize_v06_unchecked` and gate the result
    with the same `enforce_payload_window` every catalog variant uses
    (`PLAYER_FX06.song_max = 0x4F00`, window `$3100..$7FFF`, limit `$8000`). The
    error keeps the shared catalog shape (`TH3 0x06 song payload is N bytes;
    maximum is 20224 (0x4F00) ($3100..$7FFF, limit $8000)`) instead of the old
    bespoke "serialized 0x06 song is ..." text. `th3::enforce_payload_window`
    became `pub(crate)` and the public `th3_v06::serialize_v06` is now the same
    unchecked core plus that gate, so the direct serializer and the dispatcher
    return the identical limit error; `serialize_v06_unchecked` is `pub(crate)`
    and reserved for `th3::export` and the measurement-only
    `th3::export_payload_len` (Decision 26: the popup needs the oversize byte
    count, so that helper stays ungated). Imported 0x06 is untouched:
    `Song::th3_v06` / `Song::v06_raw` still carry the file's tables verbatim and
    the serializer refuses them (`serialize_v06 is for authored 0x06 songs;
    imported songs already carry Song::v06_raw`), so `th3::export` of an imported
    0x06 song still returns `Err` and no byte of `Song::th3_v06` is ever
    rewritten. The importer's `RoundTrip::Unreproducible` reason and the UI
    import report label were reworded from "no exporter" to "imported 0x06
    tables are kept verbatim and cannot be re-exported" / "Not re-exported:
    imported 0x06 tables are kept verbatim, so there is no re-export check.".
    This supersedes the "preview-only / export refused" wording of Decisions 18
    and 21 (errata added there); the 0x06 layout stays **experimental and not
    frozen**, the frozen 0x03/0x04/0x05 exporters, committed `.bin` fixtures and
    `.olt` are byte-unchanged, and `tools/players/fx06.json` (`status: "ready"`,
    `song_max = 0x4F00`) already described the payload window, so no
    catalog/manifest change was needed. The emulated preview path
    (`mc6809_player::serialize_song_payload` -> `th3::export`) now reaches 0x06
    through the same dispatch (doc comment updated, behaviour unchanged).
    `core/examples/gen_v06_fixture.rs` stays independent of the serializer (it
    packs `Th3V06Assets` itself, so regenerating `test_v06_synth.bin` never
    depends on the code under test). Export popup: `TARGETS` now has four rows
    (`0x03, 0x04, 0x05, 0x06`), the new `target_heading` renders
    `0x06 (experimental)` (same wording as the transport target picker), and
    0x06 is a normal catalog-backed row: engine select `fx06`, default filename
    `<stem>_v06_fx06.bin`, live capacity indicator, hard gate at `0x4F00`
    (`payload exceeds this engine's 0x4F00-byte limit`). An imported 0x06 song
    still shows the row, and its export error is displayed in the row like any
    other exporter error; 0x05 keeps its legacy row. Tests:
    `core/tests/export_limits.rs` now loops over v03/v04/**v06**
    (`export`, `export_payload_len` and the direct `th3_v06::serialize_v06`
    error equality), `fx06_engine::imported_v06_tables_are_not_reexported`
    replaces `export_refuses_v06`, and `th3_v06_serialize`, `import_th3`
    (`v06_imports_tables_verbatim_and_refuses_export`) and `songs_conformance`
    (the `unchecked` block) keep pinning that imported tables never re-export;
    UI `export_popup` tests
    (`target_rows_cover_all_four_variants_and_tag_0x06_experimental`, the `fx06`
    engine select, the 0x4F00 gate/palette, the `demo_v06_fx06.bin` default, the
    headless four-row render) and app tests
    (`export_writes_authored_v06_fx06_bin_without_touching_project`, oversized
    v06 refused with the catalog limit, `_v06_fx06.bin` export paths). Docs:
    `EXPORT_MATRIX.md`, `TH3_FORMAT.md` 0x06 status block, `UI_SPEC.md` (0x06
    preview + export popup), `PLAYER_TIMING.md`.
