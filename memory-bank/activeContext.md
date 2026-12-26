# Active context

## Workspace roots (three, confirmed 2026-06-12)

| # | Root | Path | Mode |
|---|------|------|------|
| 1 | olitracker (this project) | `/home/lucatognazzi/projects/personal/retro/olitracker` | read/write — rules + memory bank |
| 2 | olitracker3v_asm (6809 players + inspector) | `/home/lucatognazzi/projects/personal/retro/olitracker3v_asm` | **READ-ONLY** |
| 3 | furnace (fork, `thomsonBin*.cpp` exporters) | `/home/lucatognazzi/projects/personal/furnace` | **READ-ONLY** |

Ground truth: player behaviour/cycles -> root 2 ASM; `.bin`/TH3 layouts ->
`docs/TH3_FORMAT.md`. On disagreement: report, change neither.

Root 2 `.asm` inventory (6 files, more than the 3 in EXPORT_MATRIX.md):

- `main.asm` (19766 B) — release player, variant 0x03
- `main_pcm_loop.asm` (28592 B) — release player, variant 0x04
- `main_simple.asm` (17693 B) — release player, variant 0x05
- `main_pcm_loop_fx06.asm` (84790 B) — **experimental** player, header claims
  "THOMSON variant 0x06": 6-byte pattern records (note/ins/vol/fxType/fxParam/
  repeat-RLE) + fixed 97-entry freq table + tempo split in 6 ticks/row.
- `main_pcm_loop _fx.asm` (31865 B) — fx **test harness** on the 0x04 layout
  (header still 0x04, ROW_SIZE 4, effects gated by the compile-time
  `FX_TEST_VALUE`); a bench tool, not a shipped player.
- `tools/testdata/fx06_baseline.asm` — test baseline, not a player.
- also present: `main.bin` / `main.lst` (build output), `demo_v03.bin` (the
  cross-repo reference artifact), `tools/inspector`, `tools/check_cycles_fx06.js`,
  `tools/emulate_fx06.js`.

Root 3 relevant exporters (`src/engine/export/`): `thomsonBin.cpp` (shared) +
`thomson/` `thomsonBin3ch.cpp`, `thomsonBin2ch1pcm.cpp`,
`thomsonBin3chSimple.cpp`, `thomsonBin2ch1pcmFx.cpp` (branch `th3-06-fx`).
`thomsonBin2ch1pcmFx.cpp` is the exporter counterpart of the 0x06 player.

Deviations from the original brief, for the record:
- `furnace` is at `projects/personal/furnace`, i.e. a sibling of `retro/`,
  not `retro/furnace`.
- The ASM root holds fx/experimental players in addition to the three
  released ones.

## RESOLVED: variant 0x06 (fx = 0x06, CoCo = 0x07+)

- Ground truth A (`main_pcm_loop_fx06.asm`): variant 0x06 exists, EXPERIMENTAL,
  with a 6-byte pattern record layout and an fx vocabulary (arp 0x00, slide
  up 0x01, slide down 0x02, 0x03 reserved).
- Ground truth B (`docs/TH3_FORMAT.md`): 0x06 is now documented, explicitly as
  **experimental / not an export target**, transcribed from that player's decode
  code; exporter-only fields are marked "undefined by the player".
- Decision recorded in `docs/EXPORT_MATRIX.md` ("Variant IDs beyond 0x05") and
  `docs/THOMSON_DAC.md`: **0x06 stays the Thomson fx player, CoCo takes 0x07 and
  up**. Nothing about 0x06 is frozen; it has no importer, exporter or
  `VariantProfile` in this crate (`variant::for_variant(0x06)` is `None`, and
  `core/tests/variant_profile.rs` asserts that).
- *Update (kept for history):* 0x06 has since gained an importer, a
  `VariantProfile`, the serializer and — since Decision 27 — an **experimental
  authored export target**. The ID allocation (0x06 = Thomson fx, CoCo = 0x07+)
  and "not frozen" still hold.

## Current state

Milestone 2 (real-time preview) is implemented on top of the completed
Milestone 1; the workspace is green:

- Project renamed `thomtracker` -> `olitracker` (crates `olitracker-core`,
  `olitracker-ui`, imports, window title, README, docs, memory bank).
- Workspace, core (model/freq/volume/engine/th3 0x03/wav) + ui (eframe).
- `core::engine::Engine` now **owns an `Arc<Song>` snapshot** (no lifetime),
  so it can be moved into the audio callback:
  `Engine::new(song: Arc<Song>, host_rate: u32, loop_playback: bool)`.
  `loop_playback = true` wraps to order 0 instead of setting `finished`.
- UI milestone 2: **Play/Stop** buttons in the transport bar start/stop a
  `cpal 0.15.3` output stream that owns the `Engine` in its callback. The
  engine's mono signal is written to every device channel; f32/i16/u16 output
  formats are supported, other formats surface an error in the transport bar.
  Play while playing rebuilds the stream (restart); Stop drops it.
  *(Superseded by "Audible audition (UI step 8e)" below: there is now a single
  persistent stream and Stop only drops the `Engine`.)*
- `docs/EXPORT_MATRIX.md` (new, authoritative): variant 0x03→`main.asm`,
  0x04→`main_pcm_loop.asm`, 0x05→`main_simple.asm`, all MO6/TO8; frozen-variant
  rule; CoCo = future 0x07+ (0x06 is the experimental Thomson fx player) with a
  new exporter + new 6809 player reusing the Rust synthesis core.
- docs/THOMSON_DAC.md and docs/TH3_FORMAT.md (authoritative references).
- `.clinerules/` (00-project.md = hard constraints, 01-conventions.md =
  git/workflow/style) + memory bank.
- `cargo build --workspace --all-targets` and `cargo test -p olitracker-core`
  pass with **no warnings** (3 tests: TH3 0x03 structure, DAC render, loop).
  `Cargo.lock` is committed.
- `core/examples/export_demo.rs` writes `demo_v03.bin` (345 bytes) to the
  workspace root via `olitracker_core::th3::export`; committed as the reference
  artifact for the olitracker3v inspector / DCmoto checks.

## Stage B — timing diagnostics (done)

Player, TH3 layout and root 2 were left untouched.

- `core::metronome`: ideal row clock on the 1 MHz CPU-cycle timebase
  (`ideal_row_cycles = 60e6/(4*bpm)`), host-rate independent fractional
  accumulator; boundaries land on `ideal_row_cycles` exactly. Decoupled from the
  frozen `samples_per_row` (the engine keeps using it).
- Effective-BPM diagnostic: `Timing::effective_bpm(spr) = 15e6/(spr*tick +
  NextRow overhead)`, fed the exact bin integer via `th3::tempo_samples_per_row`.
  UI shows a weak "player ≈ BPM" label next to the song BPM.
- `TempoMode { Legacy, Exact }` on `Song` for the `samples_per_row`
  derivation only. Legacy (default) is byte-identical, guarded by a
  snapshot test against the committed `demo_v03.bin`; Exact is opt-in.
- `Timing.tick_tuning` / `Timing.overhead_tuning` (default 1.0) affect only the
  diagnostic and Exact mode. `tools/calibrate.py` mirrors `Timing`, fails on the
  775/622/938 @120 anchor drift, and prints FC vs EX effective-BPM tables.
- **Player effective BPM shown for the demo at 120 BPM:** 0x03 ≈120.7,
  0x04 ≈120.2, 0x05 ≈122.8 (Legacy, the shipped default). With
  `TempoMode::Exact` all three land at ≈120.0.
- `core/examples/export_demo_exact.rs` exports the demo in Exact mode to
  `demo_v03_exact.bin` (deterministic); it differs from `demo_v03.bin` only in the
  tempo-table `samples_per_row` bytes (test `exact_and_legacy_differ_only_in_tempo_table`).
- Tests: `core` now has metronome (4) + player_timing (8) + render_and_export (6)
  + tempo_mode (3) = 21 green, warning-free; UI builds.

## TH3 0x04 / 0x05 exporters (done)

`core::th3::export_v04` / `export_v05` are implemented and dispatched from
`export()`. `build_patterns` is now stride/encoder-generic so all three variants
share the order/directory/RLE logic, and `tempo_samples_per_row` is
variant-aware (0x03/0x04/0x05). 0x03 stays byte-identical (snapshot green).

- 0x04 (15-byte header): channels 0/1 use the 0x03 record; ch2 uses
  `(noteByte, sampleIdx|0x80, volIdx, repeat)` (`0x60`=OFF, `0xFF`=inherit,
  bit7=wavetable). Adds the PCM increment table (`usedNotes*4`), volume table,
  and sample directory (`usedSamples*6`) + sample data after the volume table.
  `InstrumentData::Sample` bytes are already 0..=21, written as-is.
- 0x05 (12-byte header): 2-byte `(noteIdx, repeat)` records, exactly `3*256`
  fixed per-channel wavetables (first wavetable instrument per channel; missing
  -> full-scale `0x15`/`0x00` square), no volume table, REF `0x045C`.
- Demo bins (same notes as `demo_v03.bin`, 0x04 ch2 silent): `demo_v04_legacy.bin`
  / `demo_v04_exact.bin` (370 B), `demo_v05_legacy.bin` / `demo_v05_exact.bin`
  (821 B). Frozen `spr` @120: 0x04 622/623, 0x05 938/960.
- 0x04 PCM fixture: `core/examples/export_demo_v04_pcm.rs` ->
  `demo_v04_pcm_legacy.bin` / `demo_v04_pcm_exact.bin` (444 B). Channel 2 plays
  a 64-byte deterministic decaying tone
  (`InstrumentData::Sample`), exercising the sample directory (offset 0,
  len 64, loop `0xFFFF`) and sample-data block. Tests in `export_v04_pcm`:
  structure + exact sample bytes, snapshots, tempo-only diff.
- Tests: `export_variants` adds 7 + `export_v04_pcm` adds 3 -> 31 green total.

## UI plan and target profile (steps 1-2 done)

- `docs/DECISIONS.md` + `docs/UI_SPEC.md` written (from the approved plan, with
  corrections): Option-based cells kept (no `Cell` rewrite, no `*_set` flags);
  instrument volume is an editor default only; wavetable points stored at
  **source resolution** and quantized by `quantize_wavetable`; samples keep
  `source: Option<SourcePcm>` authoritative; `.olt` is std-only text; WAV import
  std-only; `TargetProfile` is derived from `Target`.
- `core::song`: additive `Target::profile() -> TargetProfile` (channels,
  dac_bits, per_channel_max, supports_volume/instrument/effects, allowed_effects)
  + `EFFECT_BREAK = 0x0D` / `EFFECT_BPM = 0xF0`. 0x03/0x04 have volume+instrument;
  0x05 has neither (fixed per-channel instrument) but honors break/BPM. No
  exporter/byte change; snapshot tests green (33 core tests).

## Split instrument model (step 3 done)

- `core::song` drops the inline `InstrumentData` enum for three flat `Song`
  lists: `instruments: Vec<Instrument>`, `wavetables: Vec<Wavetable>`,
  `samples: Vec<Sample>`. `Wavetable { name, data: Box<[u8; WAVE_LEN]> }`;
  `Sample { name, data: Vec<u8>, loop_start: Option<u16> }`.
- `Instrument { name, source: InstrumentSource, volume: u8 }` with
  `InstrumentSource = Wavetable(usize) | Sample(usize)`. `volume` is an
  editor-only default (applied on note entry); it never multiplies/gates the
  cell volume, so preview and export are unaffected (DECISIONS #1).
- Helpers `Song::wavetable_of` / `sample_of` / `is_wavetable_instrument` /
  `is_sample_instrument`. Exporters keep `usedInstruments` as **instrument**
  indices (one wave per used instrument) and resolve the reference, so the TH3
  0x03/0x04/0x05 bytes are unchanged; the engine resolves through the same
  helpers (`channel_amplitude`, `ch2_is_pcm`). Wavetable/sample data and source
  resolution are untouched this step (step 4 adds `quantize_wavetable`; sample
  source resolution stays deferred).
- Commits `f0b2f87` (core src) + `0b001a9` (examples/tests builders). 34 core
  tests green, warning-free, no `.bin` changed.

## Variable wavetable + quantize (step 4 done)

- `core::song::Wavetable` is now `{ name, width: usize, height: u16, points:
  Vec<u16> }` (each point in `0..=height`, invariant `points.len() == width`).
  `Wavetable::new` validates it (rejects `len != width` / point > height, returns
  `Result`); `Wavetable::standard(name, &[u8])` builds the default `256 x 21`
  table (DAC-native `0..=21`, byte-identical to the old `Box<[u8; 256]>`).
- `quantize_wavetable(&Wavetable, &TargetProfile) -> [u8; 256]`: nearest-neighbour
  width resample (`s = o*width/256`, floor) + round-half-up height rescale
  (`(2*p*max + height) / (2*height)`, clamped to `0..=max`). Pure identity when
  `width == 256 && height == per_channel_max`. Used by **both** all three
  exporters (0x03/0x04/0x05; 256 bytes per used instrument, `3*256` for 0x05) and
  the engine preview. The engine pre-quantizes every wavetable once into a
  `Vec<[u8; 256]>` cache (via `Song::wavetable_index_of`) so the DAC tick loop has
  no per-tick math/allocation; preview == export by construction.
- 4 new lib tests: identity (256x21), short-width (32→256) resample,
  height rescale (63→21 and 21→31, endpoints preserved, within range), and
  constructor-invariant rejection. No snapshot-assertion or `.bin` change
  (regenerated demos are byte-identical). Commits `71e4f3b` (core src) +
  `4b834b5` (examples/tests builders) + `bfa14da` (docs: DECISIONS #8 / UI_SPEC).
  38 tests green, warning-free.

## Sample source + quantize (step 5 done)

- `core::song::Sample` is now `{ name, data: Vec<u8>, source:
  Option<SourcePcm>, loop_start: Option<u16> }`. New std-only
  `SourcePcm { rate_hz: u32, samples: Vec<i16> }` keeps the full-resolution mono
  source from WAV import. When `source` is `Some` it is **authoritative** and
  `data` is a derived cache; when `None` (legacy/demo) `data` is authoritative
  and exported unchanged.
- `quantize_sample(&SourcePcm, &TargetProfile, target_rate) -> Vec<u8>` (PCM
  counterpart of `quantize_wavetable`): nearest-neighbour length resample
  (`out_len = len*target_rate/rate_hz`, floor; index `o*len/out_len`) + signed→
  unsigned normalize `-32768..=32767 → 0..=max` round-half-up
  (`(2*q*max + 65535)/(2*65535)`, `q = p+32768`), clamped. Endpoints
  `-32768→0`, `32767→max`; **silence (`0`) → `round(max/2)`** = 11 (max 21) /
  16 (max 31), the DAC-centered convention. Guards: empty/zero-rate → empty;
  zero max → zeros of `out_len`.
- Single resolver `resolved_sample_data(&Sample, &TargetProfile, target_rate) ->
  Cow<[u8]>` = `quantize_sample(source,…)` when `Some`, else `data` verbatim.
  Both the 0x04 exporter (`export_v04`) and the engine preview use it at the
  **same `target_rate = Timing::pcm_tick_rate()`** (= `1e6/tick_cycles`, **5000
  Hz** for 0x04), so preview == export for `source`-bearing samples. The engine
  caches a per-index `Vec<Vec<u8>>` (via `Song::sample_index_of`) at construction.
- `source = None` path is unchanged: `resolved_sample_data` returns `data`
  borrowed, so the PCM fixture and every demo bin stay byte-identical.
- 6 new lib tests (silence→middle 21/31, endpoints+monotonic, in-range+
  deterministic 21/31, resample length 44100/22050/88200, guards,
  resolved-prefers-source) + new `tests/sample_source.rs` (3: source=None
  verbatim, source=Some in-range+deterministic+length 4410@44100→500@5000,
  silence→11). DECISIONS #9/#10 + UI_SPEC updated. 47 tests green, warning-free,
  no `.bin` changed.

## Effect columns (step 6 done)

- `core::song::Row` now stores effects as an explicit `effects: Vec<Option<Effect>>`,
  one slot per effect column; note/instrument/volume stay `Option<u8>`. New
  `Effect { kind: u8, param: u8 }`. `Row` is **no longer `Copy`** (owns a `Vec`);
  the exporters/engine read a cell with `.cloned()` instead of `.copied()`.
  Helpers: `Row::effect_at(col)`, `Row::set_effect(col, Option<Effect>)` (grows the
  vec), `Row::primary_effect()` (= column 0), `Row::with_effect(kind, param)`.
- `Song.effect_columns: usize` (default 1, min 1). `Song::set_effect_columns(n)`
  resizes every cell (grows with `None`, shrinks by dropping the tail) and returns
  the number of non-empty effects dropped; `Song::effects_lost_if_reduced_to(n)`
  reports that count first (pure) so the UI confirms before reducing.
- Exporters read **only column 0** via `primary_effect()` — identical to the old
  single `effect`/`effect_value` behavior (0x0D break, 0xF0 BPM on ch0). New
  `th3::export_with_report(song) -> (bytes, ExportReport)`; `ExportReport {
  ignored_extra_columns, ignored_unsupported }` counts non-empty columns `>= 1` and
  column-0 kinds outside `allowed_effects` — advisory, never an error. `export()`
  returns the identical bytes alone. Engine preview still ignores effects (TODO).
- Old `Row.effect` / `Row.effect_value` removed; every single-effect row maps to
  column 0. No builder set effects, so all demos/snapshots are byte-identical. New
  lib tests (row effect slots; effect_columns grow/shrink + loss count) + new
  `tests/effects.rs` (4: extra-column ignored+counted, unsupported column-0 counted,
  column-0 BPM honored / column-1 not, column-0 break truncates / column-1 not).
  DECISIONS #3/#4 + UI_SPEC updated. 53 tests green, warning-free, no `.bin` change.

## UI step 8c (done)

Richer editing across the windows, no new dependencies (commits `4f57155`,
`fe382ae`, `2dbf31a`, `da2c84f`, `86856c8`, `293d978`, `658120f`, `899eefa`):

- Note entry stamps the selected instrument when the cell volume is empty
  (decision 1, editor-only). **Superseded** by the note-entry refinement: a note
  now writes the note + selected instrument only (cell volume stays empty =
  inherit) and steps the cursor one row down; `Tab` (`OFF`) does the same (writes
  `OFF` to the row's note column, then steps down one row; Shift+Tab and EDIT
  OFF neither write nor move); the advance is now the session-only
  `OliTrackerApp::edit_step` (default `1`, `0` = stay, `N` = jump `N` rows,
  `set_edit_step` clamped to `0..=255`, no UI control yet); see `progress.md`.
- `Engine::with_start(song, host_rate, loop, order, row)` (clamps into range, no
  scan-back); `new` delegates to it. Transport: Play / **Play here** (cursor) /
  **Play order** / Stop via `start_playback_at`.
- `Song::insert_row` / `delete_row` (shift all channels at the shown order, keep
  the global length, return dropped/removed non-empty count); `+row`/`-row`
  buttons.
- Lists editable (add/duplicate/delete/rename, hex ids). Referenced delete opens a
  `ConfirmDialog` listing the users, then reindexes via
  `Song::{remove_instrument, remove_wavetable, remove_sample}` (pure pre-checks
  `users_of_wavetable` / `users_of_sample` / `cell_count_using_instrument`).
- Instrument editor: name, source type + index, default volume `0..=$F`, waveform
  preview of the resolved source + cursor note (plus an oversize warning for a
  sample source, step 8f), and an audible "Play note" (step 8e).
- Export popup: one row per TH3 target (size + `ExportReport` warnings), tempo
  selector on a clone, used wavetable/sample counts, Export writes
  `<project>_vXX.bin` next to the project via the shared `atomic_write_bytes`.
- Effect-column count `fx cols`: grow immediate, lossy shrink confirmed via
  `effects_lost_if_reduced_to`.
- Focus addendum: clicking the Pattern/Orders grid surrenders egui focus; Enter/Esc
  in BPM/pattern-length drops focus (gate `should_blur_on_key`).
- Wavetable editor fully implemented (step 8d), sample editor fully implemented
  (step 8f). No `.bin`/snapshot change; player/TH3/timing/root 2 untouched.

## UI step 8d (done)

Audition-source readout, a full wavetable editor, and list reordering
(commits `6371f1d`, `1ef8850`, `ee998aa`); no new dependencies.

- Audition source: tracks which panel last received a click (`AuditionSource`
  `Pattern`/`List`, app field `audition_source`, default `Pattern`). Pattern-grid
  click -> `Pattern`; instrument-list click and instrument-editor region click ->
  `List`. Pure `resolve_audition_instrument` / `resolve_audition_volume` map the
  source to `(instrument, volume)` (pattern: the cell at the cursor on the shown
  order; list: the selected instrument). `current_audition()` / `audition_status()`
  render a right-aligned status-bar label (`Audition: 02 Bass (pattern CH1)` /
  `… (list)`). **No audio is played yet** (still needs a second stream).
- Wavetable editor (rewritten from placeholder): editable name; Width/Height
  (clamped 4096x1024) via the pure `resample_points` (nearest-neighbour, keeps the
  shape on resize); interpolated freehand draw (one snapshot per stroke);
  Steps/Lines toggle; Dec/Hex numeric row; presets sine/saw/square+duty/triangle/
  noise/clear via the pure `preset_points` (deterministic LCG noise); quantized
  preview beside the source. Each stroke/preset/resize/rename is one undo
  snapshot. `resample_points`/`preset_points` are module-private and unit-tested
  (10). Conventions: full-scale `0..=21`; sine centred at `round(21/2)=11`; saw
  ramps `t=i/width` so the last step is `0.9*21 -> 19` (no wrapping duplicate).
- List reordering: `Song::swap_wavetables` / `swap_samples` / `swap_instruments`
  (+ pure `swap_index`) remap instrument sources and pattern cells so a swap keeps
  every reference resolving; `move_{instrument,wavetable,sample}_{up,down}` in the
  app do adjacent swaps (early return at the ends); `↑`/`↓` toolbar buttons.
  Tests: source + pattern-cell remap, and no-op / out-of-range left untouched.
- Each commit was verified to build + pass tests in isolation (git worktrees with
  the shared target dir). Final: core lib 30 + UI 35 unit tests and the core
  integration suites all green, warning-free; no `.bin`/snapshot/Cargo change;
  player/TH3/timing/root 2 untouched. `cargo fmt` is unavailable on this machine
  (no rustfmt) — code kept rustfmt-styled by hand.

## Audible audition (UI step 8e, done)

`ui/src/audio.rs` (new) holds **one persistent cpal stream** for the whole app
lifetime, shared by the song engine and the keyboard-audition voices
(`AudioShared { engine, voices, host_rate, tick_cycles }` in one `Mutex`, taken
by the callback with `try_lock`; mono mix summed on the 6-bit `0..=63` budget and
written to every channel; f32/i16/u16). It is opened lazily by `ensure_audio()`
on the first Play *or* note key, so audition sounds while the transport is
stopped. `app.playing` (not `stream.is_some()`) now means "playing".

- Preview data is the **exporter's own bytes** (`quantize_wavetable` /
  `resolved_sample_data` at `pcm_tick_rate()`), the increment table is
  `engine::freq_table(target)` and the voice tick clock is
  `Timing::for_target(..).tick_cycles_for(false)` — preview and export cannot
  drift apart.
- Up to 3 voices (`MAX_PREVIEW_VOICES` = one per target channel, oldest stolen);
  note keys work with EDIT ON and OFF, events are left unconsumed so pattern note
  entry still writes them, repeats ignored, focus loss silences held notes, Play
  and loading a song silence the preview. Instrument editor has "Play note".
- Idle (no engine, no active voice) writes true silence `0.0` instead of
  `dac_to_sample(0) = -1.0`, so the always-open stream carries no DC offset.
- Verified on the real device by capturing the monitor output: 3 gated voices on
  notes 36/40/43 = one 360 ms burst peaking at 130/165/200 Hz (C/E/G, in tune
  with the freq table), exact zeros at rest. 141 tests green, warning-free.

## Sample editor + WAV import (UI step 8f, done)

Milestone 5 is complete: a real source-resolution sample editor, std-only WAV
import, and the same quantized path for preview and export.

- **WAV import** (`core/src/wav.rs`, no dependency): `parse_wav` →
  `WavPcm { rate_hz, channels, bits, samples }` (PCM 8/16/24-bit, mono or stereo
  averaged down, chunk skip + RIFF pad, clamped sizes) with `WavError`; UI entry
  points are File → **Import WAV…** (reuses the path text-field dialog,
  `PathDialogKind::ImportWav`) and the `wav` button in the Samples list. Import
  is one undo snapshot and selects the new sample (source rate is kept, the DAC
  bytes are resampled to the target's `pcm_tick_rate()`).
- **Editing works on the retained source** (`SourcePcm`, full-resolution i16):
  the pure ops live in `core/src/sample_edit.rs` (`target_range`, `trim`, `cut`,
  `reverse`, `normalize`, `gain`, `remove_dc`, `fade_in/out`, `silence`,
  `div_round`, `clamp_range`). `app::apply_sample_op` is the only entry point:
  one undo snapshot, `refresh_cache` afterwards, selection cleared only by the
  resizing ops.
- **Exactness contract:** a legacy sample (`source == None`, `data`
  authoritative) is converted with `Sample::ensure_source` →
  `dequantize_levels` (`round(n*65535/max) - 32768`), the verified inverse of
  `quantize_sample` at the same rate, so opening/editing a legacy sample changes
  **zero** exported bytes (test `editing_a_legacy_sample_keeps_its_exported_bytes`).
  The DAC bytes always come from `resolved_sample_data`, i.e. the exporter's own
  bytes are what the plots and the audition use.
- **Oversize reporting:** `refresh_cache` deliberately does *not* truncate to
  `MAX_SAMPLE_LEN`; `sample_size_warning` reports the length and the UI shows it
  in the sample editor, the instrument editor and the export popup (the exporter
  truncates at export time, which is a frozen behaviour).
- **Editor UI** (`ui/src/windows/sample_editor.rs`): name row, read-only
  source/DAC/loop metadata, transport row (Play note C-4 ≈0.5 s on the shared
  preview voices at the volume of the first instrument using the sample, loop
  checkbox + clamped start), view row (steps/lines, zoom ±, fit, scroll), source
  plot with drag selection (click clears; no selection ⇒ whole sample) beside the
  quantized preview, and the operation buttons. Zoomed out = min/max envelope,
  zoomed in = Steps/Lines trace. Pure helpers `visible_span` / `index_at` /
  `envelope` are unit-tested (4 tests), the app-side behaviour has 7 more.
- 179 tests green (1 ignored hardware test), warning-free; no `.bin`, snapshot,
  `Cargo.toml`/`Cargo.lock` change; player/TH3/timing/root 2 untouched.
## Internal file browser (UI step 8h, done)

No new dependency (a file-dialog crate needs approval): the browser is an
`egui::Window` drawn by the app, `std::fs` only. eframe 0.27, rustc 1.75,
`Cargo.toml`/`Cargo.lock`, `.bin`, snapshots, player/TH3/timing and root 2
untouched.

- **One dialog, three modes** (`fs_browse::Mode`): *Open file*, *Save file* (with
  a `name:` field, extension appended when missing, one-step **Overwrite?**) and
  *Choose folder*. Three kinds (`fs_browse::FileKind`) give the extension filter:
  `Project` → `.olt`, `Wav` → `.wav`, `Bin` → `.bin` (folder mode lists every
  file). Triggers: File → Open / Save As / Import WAV…, the Samples `wav` button
  and the Export popup's `folder: Change…`.
- **Layout** (`windows/file_browser.rs::show`): editable `path:` row first — the
  old text field survives as this shortcut, Enter or `Go` jumps (directory ⇒
  enter it, file ⇒ select it in its own folder) — then `Up`, `⟳` reload, the
  `hidden` / `all files` toggles with the active filter, a 280 px scrolling list
  and the error line + confirm/Cancel. Click selects (Save also prefills the
  name), double click opens a directory or confirms a file, Enter confirms,
  Escape/`Cancel` closes. The resolved target path is drawn on the button row.
- **State machine** (`FileBrowser`, unit-tested without egui): `new` (lists once),
  `reload`, `set_dir`, `enter`, `up`, `jump`, `confirm_path` (Open = selected
  file, Save = dir + name, Folder = selected dir else the current one). Filter
  toggles re-list once per change (compared before/after the frame); directory
  changes reload inside `set_dir`, so the list is never read every frame.
- **Pure helpers** (`ui/src/fs_browse.rs`, std-only): `list_dir` (dot-files
  hidden unless asked, extension filter unless `show_all`, directories first then
  case-insensitive, `is_dir()` follows symlinks, read errors as a one-line
  `String`), `sort_entries`, `is_hidden`, `has_extension` (case-insensitive),
  `parent` (`None` at a root, so Windows drive roots simply disable "up"),
  `join`, `initial_dir` and `save_name`.
- **Remembered directories**: `OliTrackerApp::browser_dirs` (`BrowserDirs`,
  `[Option<PathBuf>; 3]` indexed by `FileKind::slot`), set after a successful
  action (folder choice remembers the folder, file choice its directory). UI
  state only — never in the `.olt`, never undoable; `initial_dir` skips a
  remembered directory that no longer exists.
- **Export folder**: `OliTrackerApp::export_dir` (UI state) overrides the
  project folder in `export_dir_and_stem`; the file *names* (`<stem>_vXX.bin`)
  and the bytes are untouched, and `reset` in the popup restores the old
  behaviour.
- **Keyboard rules unchanged**: the gate is now `app.browser.is_some()` (instead
  of `dialog.is_some()`) in `handle_audition_keys`, `pattern_captures_tab`, the
  transport keys and both grid `handle_input`s; closing the dialog calls
  `windows::surrender_focus` so shortcuts resume on the next frame.
- `write_song` now returns `Result<(), String>` so a failed Save keeps the dialog
  open with the message inline (File → Save just ignores it: the status bar
  already reports it). `PathDialog`/`PathDialogKind` are gone.
- 19 new tests (one old path-dialog test replaced): 8 `fs_browse`
  (hidden/extension, kinds/modes/titles, sort,
  `list_dir` filter+hidden, missing dir, parent/join, `save_name`, `initial_dir`),
  6 `file_browser` (walk/enter/up, toggles, jump, `confirm_path` per mode,
  listing error, headless one-pass render per mode), 5 app-level (WAV dialog
  opens in WAV mode, remembered dir + Save prefill, open succeeds, failure
  reports instead of closing, export folder redirects only the directory).
  213 -> 231 workspace tests green (1 ignored), build warning-free.

## Left-column rework + tabbed right panel (UI step 8g, done)

Layout only: no song/model/TH3/timing change, no new dependencies, eframe 0.27,
rustc 1.75, `Cargo.toml`/`Cargo.lock`, `.bin`, snapshots and root 2 untouched.

- **Left column** (`windows/columns.rs::left`): one `SidePanel::left` (resizable,
  default 230 px, `width_range(180..=460)`, id `left_panel`). Inside it a **nested
  resizable `TopBottomPanel::top("orders_panel")`** draws the Orders area and owns
  the draggable separator; the rest of the panel is the tabbed lists. Minimum
  heights are in rows (`ORDERS_MIN_ROWS`/`LISTS_MIN_ROWS` = 8) converted with
  `windows::text_row_height(ui)` (monospace text height + `item_spacing.y`) plus a
  documented chrome estimate; both areas use `ScrollArea::vertical()
  .auto_shrink([false; 2])`, so 8 rows are always fully visible. On a short window
  the Orders area shrinks first (`max_height` = available − lists minimum).
- **Follow** (`windows/orders.rs`): pure `ensure_visible(top, visible, target,
  total) -> Option<usize>` returns the new top row only when the playing order is
  outside the window (target lands on the last visible row; clamped to
  `total - visible`), applied with `ScrollArea::vertical_scroll_offset`. The grid
  stores its top row in `OliTrackerApp::orders_top_row` after each frame, so
  manual scrolling is respected while the playhead is on screen.
- **Lists** (`windows/lists.rs`): three tabs, each with its own toolbar (`+ dup
  del ↑ ↓`, `wav` in Samples), `name:` field and scrolling list; an entry click
  selects it, sets `audition_source = List` and switches the editor tab to the
  matching kind.
- **Right column** (`windows/columns.rs::right`): one `SidePanel::right` (default
  340 px, `width_range(300..=720)`, id `right_panel`) with the tab bar + the
  selected editor inside a `ScrollArea::vertical().auto_shrink([false; 2])`. The
  three editors are unchanged; the wavetable editor gained the same
  "click ⇒ `List` audition source" region check as the other two.
- **Tabs** (`windows/tabs.rs`): `EditorTab { Instrument, Wavetable, Sample }`,
  `Column { Lists, Editors }`, `TabState { list, editor, link }` with
  `select_list`/`select_editor`/`set_link`/`selection`/`select` (pure, 7 tests);
  `tab_bar()` renders the tabs plus the `☑ link tabs` checkbox (default on,
  turning it on syncs editors ← list). All UI state: not in `.olt`, not undone.
- **Menu**: `Window` → **`View`** with `Left column (orders + lists)`,
  `Editors (instrument/wavetable/sample)`, `Pattern`, `Speed / transport`,
  `Export`, `Reset layout`. `WindowVisibility` lost `orders`, `lists`,
  `instrument_editor`, `wavetable_editor`, `sample_editor`; gained `left`,
  `editors`. The old standalone windows are gone but nothing is lost: they are
  the Orders split / lists tabs / editor tabs.
- 15 new tests (7 `tabs::TabState`, 6 `orders::ensure_visible`, 2 headless
  `columns` smoke tests: one egui pass drawing both columns in every tab, plus the
  "min 8 rows" height check); 213 workspace tests green (1 ignored hardware
  test), build warning-free. `cargo fmt` is *not* enforced in this repo (it was
  already dirty before 8g).



## Pattern key routing: hex vs note keys (done)

Small fix after step 8f: on a hex column the note keys `C D E B 2 3 5 6 7` used to
start a preview voice (and looked like they ate the digit).

- **Decision is column-first.** `ui/src/windows/pattern.rs::key_target(column,
  key, edit_mode) -> KeyTarget::{Note, Hex, None}` is pure and unit-tested: on the
  note column a piano key is `Note` in **both** edit modes (audition always, the
  write is gated by `try_enter_note`), and the hex-only keys `0 1 4 8 9 A F` do
  nothing there; on instrument/volume/effect columns a hex key is `Hex` only with
  EDIT ON (`None` with EDIT OFF ⇒ no write, no audition) and note-only keys are
  `None`. `handle_input` consumes digits through the new
  `windows::take_hex_if(ctx, |key| key_target(..) == Hex)` (built on the new pure
  `windows::hex_digit`), so hex entry is no longer gated by the note-key table.
- **Audition gate.** `OliTrackerApp::key_auditions(key)` (same `key_target`) makes
  `handle_audition_keys` skip the note-on when the **pattern grid owns the keys**
  (`focus == Pattern && windows.pattern` — the `audition_source == Pattern` clause
  was a bug, see "Note preview gate" below) and the cursor is off the note column.
  Lists, instrument/wavetable/sample editors (`audition_source == List`), Orders
  and a hidden pattern window keep auditioning. Key-ups are untouched, so a voice
  started on the note column is always released.
- Unchanged: player, TH3, timing, `.bin`/snapshots, `Cargo.toml`/`Cargo.lock`.
  194 tests green (1 ignored hardware test), warning-free, +15 tests
  (7 `key_target`/key-map, 6 input-level through a real `egui::Context::run`, 2
  `key_auditions`). `docs/UI_SPEC.md` key map updated (Column rule + audition
  bullet).
- Note: in an input-level test the hex write already worked before this change —
  the observable bug was the audition; the tests now pin both halves.

## Volume column wrote nothing: `enter_hex` clamp (fixed after `7e5ce60`)

The desktop repro was "EDIT ON, cursor on `vl`, press `0-9 A-F` → nothing". Key
routing was **not** the cause any more; the write itself was:

- `app::enter_hex` treated the volume like a byte field:
  `row.volume = Some(((cur << 4) | digit).min(15))`. `Row::volume` is a **single
  nibble** (`0..=15`, documented in `core/src/song.rs`), and `enter_note` stamps
  the selected instrument's default volume (15), so `(15 << 4 | d) >= 240` clamped
  to 15 on every keystroke: the cell never changed. Reproduced in real frames
  (`press 5` and `press 0` left `Some(15)`).
- **Fix:** a volume keystroke **sets** the nibble (`row.volume = Some(digit)`);
  `0` is a real volume. Instrument and effect columns keep the byte nibble-shift.
- **Test harness:** `eframe::Frame` cannot be built outside eframe, so the
  `update` body moved into `OliTrackerApp::frame(&mut self, ctx)` (`update` only
  forwards). Tests now drive a **real frame order** (`handle_audition_keys` →
  global keys → panels/editors → pattern window → `handle_input`) instead of
  `handle_input` alone; that gap is why the old input-level tests passed.
- Diagnosed alternatives, ruled out with evidence: (a) nothing earlier consumes
  the digit, (c) the logical column equals the drawn one (grid and cursor share
  `fields_per_channel`/`field_kind`), (d) `wants_keyboard_input()` is false (the
  audition path would also have been dead).
- 4 new real-frame tests + `volume_entry_sets_one_nibble` (renamed from
  `volume_entry_clamps_to_15`). 198 tests green (1 ignored hardware test),
  warning-free; no player/TH3/timing/`.bin`/snapshot/`Cargo.*` change.
  `docs/UI_SPEC.md` states the one-nibble volume rule.

## TH3 `.bin` importer (done)

- **Module:** `core/src/import_th3.rs` — std-only, read-only, no `eframe`/UI
  dependency and no new crate. `import(&[u8]) -> Result<Imported, String>`,
  `import_file(&Path)` (names the song after the file stem),
  `Imported { song, report }`.
- **Reverse of the exporter, variant by variant:** 0x03/0x04 share the 3-channel
  layout, 0x04 adds the PCM channel + sample directory, 0x05 has per-channel
  wavetables and no volume table. Rebuilt: target, `bpm`, orders (3 pattern
  indices + `playLength`), pattern rows from the compressed records
  (`repeat` RLE expanded; a **break** is written where an order is shorter than
  the pattern and the row allows it), `pattern_length` = longest play length
  (capped at 256 rows with a warning), used-note/used-volume tables, wavetables,
  samples (data, `loop_start`), and later tempo events as `0xF0` effects on
  channel 0 at their absolute row. `rows_per_beat` = 4, `tempo_mode` = `Legacy`.
- **Tempo inversion:** bisection over BPM with
  `Timing::samples_per_row_mode` (`Legacy` then `Exact`, then
  `nearest_bpm`); every non-exact fallback pushes a warning. `Legacy` values are
  the frozen ones, so a `Legacy` file re-exports byte-identically and an `Exact`
  file differs only inside the tempo table.
- **Volume normalization:** the stored 22-byte blocks are mapped to `VOLUME_TABLE`
  rows (`assign_volume_levels`): exact matches first, then each remaining block
  takes the **nearest still-free** level, so distinct blocks keep distinct levels
  (cells that used different volumes never collapse) and the re-export always
  writes the canonical rows. Legacy curves from the original olitracker3v are
  therefore intentionally normalized; the warnings say so.
- **Sticky volumes:** a TH3 record carries the *running* level on every row, so the
  importer stores the decoded level per row (`row_levels[ch][pid][row]`) and then
  walks the orders in play order with one sticky state per channel (`[u8; 3]`,
  initial **15**): a cell gets `volume` only where the row's level differs from the
  state, and the state then follows the level. Repeated levels and the untouched
  initial 15 stay empty (a pattern holding one level carries one cell; a song with
  no volume change carries none). `materialized[ch][pid]` makes a shared pattern
  keep only what its **first** occurrence in play order needed — a later order
  never injects a compensating volume for a different entry level, though its rows
  still advance the carried state. The exporter rebuilds the repeated rows from the
  state, so the bytes do not move. A level that only ever appears where the channel
  already holds it has no cell left, but only 15 can sit in that position and the
  exporter now always stores it (next bullet), so the rebuilt used-volume table is
  complete and the self-check stays `Identical`.
- **Volume-only record starts are reported, never guessed:** a wavetable record
  always stores the running note as a frequency index, so "this row only changed
  the volume" and "this row retriggers the note already playing" are the **same
  bytes** — and both players clear the wave phase on a record start, so the row
  really does retrigger. The importer keeps writing the note and fills
  `ImportReport.infos`: one line per file, "N record start(s) change only the
  volume; the wavetable players retrigger the note there", rendered by `text()`
  after the self-check line. Infos never touch `warnings`, `has_warnings()` or the
  round-trip verdict. Counted: 0x03 ch0–2 and 0x04 ch0/1, comparing consecutive
  records of the same pattern (note and instrument index equal, decoded level
  different), so a pattern's first record is never counted. 0x04 ch2 is exempt
  (`0xFF` = continue, and `main_pcm_loop.asm` jumps before the trigger path), so a
  volume-only record there imports with a volume and no note; 0x05 has no volume
  byte.
- **The exporter always stores level 15** (`th3::scan`, fixed): every record
  repeats the running level, so the rows before the first volume cell read the
  default 15 and must index its block. Forcing 15 only when the list was empty made
  those rows read whatever level sorted first (silent level loss).
  `check_references` mirrors the rule, so a file without the 15 block is reported
  as a re-export `Diff` instead of being read back at a later level.
- **Self-check + report:** `RoundTrip::{Identical, Normalized{bytes, blocks},
  Diff{offset, field, in_file, reexport}, Unreproducible}` from re-exporting the
  imported song; `Normalized` means the only differences are inside the
  volume-table region (an info line), while `Diff` names the first offset
  **outside** it. `ImportReport { summary, warnings, round_trip }` with `text()`
  for the UI.
- **UI:** File → **Import `.bin`…** → `FileKind::Bin` browser in `Open` mode
  (`ui/src/fs_browse.rs` title "Import TH3 .bin") → `OliTrackerApp::import_bin`
  (replaces the song like Open, `path = None`, undo cleared) → modal
  **report window** (`windows::menu::import_report`, `app.import_report`).
- **Tests:** `core/tests/import_th3.rs` (20: a legacy-curve normalization fixture,
  a colliding-block distinctness fixture, 4 sticky-volume cases, 2 volume-only
  info-line cases (N>0 and N=0 including the ch2/0x05 exemptions) and a
  default-level case: row 0 without a volume keeps level 15 in the bytes, and a
  file whose table lacks the block is reported as a `Diff`) + 3 app-level UI tests;
  254 workspace tests green, build warning-free, `tools/calibrate.py` unchanged
  (775/622/938 @120).
- **No unsaved-changes prompt:** the app has no dirty tracking, so File → Open
  and File → New already replace the song silently; the import matches that
  (and clears `path`, so the status line plus File → Save asking for a
  destination make the replacement visible). Adding a dirty flag would have to
  cover Open/New/Quit too — a separate decision, not part of the importer.

## Not verified yet (needs the user)

- **Interactive audition was not smoke-tested here** (no desktop session). The
  device path itself *is* verified: capturing the monitor output of the default
  sink while `cargo test -p olitracker-ui -- --ignored
  audio_device_renders_the_preview` runs shows the three notes' fundamentals.
  Still to check by hand in `cargo run -p olitracker-ui`:
  `Q`+`E`+`T` together give a chord (highest 3 voices), `Z`-row notes an octave
  below; EDIT OFF still plays without writing to the pattern; START silences the
  preview; the instrument editor's "Play note" sounds and stops by itself; losing
  window focus stops a held drone; Play still loops the demo arpeggio
  (`preview_song()` in `ui/src/main.rs`) and Stop silences it.
- **Sample editor not smoke-tested here** (no desktop session; the logic is
  unit-tested, the drawing is not). To check in `cargo run -p olitracker-ui`:
  File → Import WAV… with an 8-, 16- and 24-bit WAV plus a stereo one (status
  reports rate/bits/length); drag on the source plot to select and confirm the
  shading follows the pointer; run every operation and undo each; `trim`/`cut`
  drop the selection; the loop checkbox stores a start and switches to one-shot;
  Play note sounds the resolved bytes and stops by itself; zoom ±/fit/scroll keep
  the plot sensible; the quantized preview matches the export (export after an
  edit and inspect the `.bin`).
- **TH3 import not smoke-tested by hand** (no desktop session; decoding and the
  byte-for-byte self-check are unit-tested). To check in
  `cargo run -p olitracker-ui`: File → Import `.bin`… on `demo_v03.bin` (green
  "Re-export is byte-identical" line, status names the file, File → Save asks for
  an `.olt` path), then on `demo_v04_pcm_legacy.bin` (the sample shows up in the
  Samples list with its loop) and `demo_v05_legacy.bin` (3 per-channel
  wavetables); export each target and `cmp` the result against the file. Also
  point the browser at a non-TH3 file and confirm the red error line keeps the
  dialog open with the project unchanged.

## Channel mute (audio only, done)

Reported by the user as a grid-header feature; the players, TH3 layouts, timing
and exporters were not touched (no `.bin`, snapshot or calibration anchor
changed).

- **Engine (`core::engine`):** new `muted: [bool; 3]` field with `set_muted(ch,
  muted)` / `is_muted(ch)` / `mutes()` (out-of-range indices are no-ops). `tick`
  computes each channel's amplitude as before and then `continue`s on a muted
  channel, so **only the mix contribution is dropped**: phase/PCM position,
  instrument, volume, `next_row`, the row clock, `ch2_is_pcm` (the 0x04 tick
  clock therefore does not switch) and the order flow keep running. Consequence:
  muting is a live mix switch — no restart, no re-sync, unmute resumes in phase —
  and tempo events (0xF0 on channel 0), breaks and loops behave identically.
- **UI state:** `OliTrackerApp::mute: [bool; 3]` (session only; not in `Song`,
  `.olt`, undo; reset in `reset_edit_state`, i.e. New/Open/Import).
  `toggle_mute(ch)` clamps to `channel_count()`, pushes the state into the live
  `Engine` inside `AudioShared` (immediate while playing), cuts the preview voices
  that channel holds and writes a status line (`CH2 muted` / `CH2 audible`).
  `start_playback_at` copies the mask into each new engine (`apply_mutes`).
- **Preview:** `preview_note_on` refuses a channel-scoped audition on a muted
  channel (status line, no stream opened). `held_keys` now carries the audition
  channel (`Option<usize>`; `None` = lists/editors, which preview the *selected
  instrument* and are not channel-scoped — left audible on purpose, documented in
  UI_SPEC).
- **Grid header (`ui::windows::pattern`):** `speaker_toggle(ui, rect, ch, muted)`
  paints the icon (`speaker_shapes`: convex cone + two 9-point wave arcs, or a
  cone + a cross when muted) because the default egui font has no speaker glyph;
  tooltip `Mute/unmute channel N`; the `CHn` label is dimmed while muted. The
  rect always comes from `GridLayout::speaker_icon`, i.e. a fixed `ICON_SLOT_W`
  (18 px) slot inside the header block, so the icon can never widen the note
  column (the earlier "allocated before the label in the same grid cell" layout
  was replaced by the fixed geometry below).
- **Tests (+15, 254 -> 269 green, 1 ignored):** `core/tests/channel_mute.rs` (5:
  mute removes exactly one channel / muting only lowers the mix / mid-render
  mute+unmute equals an unmuted run / playhead+finish-frame identical with 0xF0
  and break cells / export bytes unchanged) and `ui/src/app.rs` (8: session state
  + no undo/no `.olt` change, one toggle per target channel, reset on
  open/import/new, export + round-trip self-check identical while everything is
  muted, muted channel auditions nothing + held notes cut, live engine reached
  while playing, new engine inherits the mask, header draws both shapes in a real
  frame) plus 2 icon-geometry tests in `ui/src/windows/pattern.rs`.
- `cargo build --workspace --all-targets` warning-free; `tools/calibrate.py` exit
  0 with the 775/622/938 @120 anchors unchanged.
- **Not smoke-tested by hand** (no desktop session): to check in
  `cargo run -p olitracker-ui` — mute CH2 during playback (channel goes silent
  instantly, playhead/rows keep moving), unmute (resumes in phase), confirm the
  export of a muted song is byte-identical, and that CH1's tempo effect keeps
  running with CH1 muted.

## Pattern grid geometry (one source of truth, done)

Reported by the user as a layout bug: the pattern grid misaligned — the `CHn`
headers drifted across channels, `fx`/`..` columns moved, and columns shifted
when a cell went from empty (`...`) to a note. Root cause: the grid was an
auto-sized `egui::Grid` where every label sized its column from its own text
(`short_field_name` returned two spaces for the effect *parameter* header, the
note column was padded to four characters, and the padded speaker icon was
allocated *inside* a cell), so a cell's text length decided the column width.
Header columns and data columns were therefore computed from different content.

- **New module `ui/src/windows/pattern_geometry.rs`** (UI only — core, `th3`,
  timing, players, `.bin` bytes and the calibration anchors untouched):
  - width constants `ROW_NUM_W` 28, `NOTE_W` 34, `INST_W` 24, `VOL_W` 24,
    `FX_KIND_W` 20, `FX_PARAM_W` 24, `CHANNEL_GAP_W` 12, `CELL_PAD_L` 3,
    `HEADER_H` 16, `SPEAKER_W`/`SPEAKER_H` 15x13, `ICON_SLOT_W` 18 (the icon
    slot is the icon plus its padding).
  - `GridGeometry { effect_columns, channels, row_h }` with a *constant* row
    height (`row_h.max(14.0)`), `fields_per_channel() = 3 + 2 * effect_columns`,
    `field_offset/field_width/field_x` (local field index -> x), `channel_x`
    (`ROW_NUM_W + ch * (block_w + gap)`, identical for every channel) and
    `grid_width`/`grid_height`.
  - `GridLayout { geom, origin }` (screen space): `row_number`, `speaker_icon`,
    `channel_label`, `field_header`, `cell`, `row_band`, `channel_block`,
    `data_area`, `bounds`, plus the inverse `cell_at(pos, rows)` returning a
    `CellHit` (`row`, `ch`, `local`) used by clicks; `CellHit::field_index(fpc)`
    maps the local index to the flat cursor field. `field_kind_at(local)` is now
    the single definition of the column order and `app::field_kind` just
    delegates to it.
- **`ui/src/windows/pattern.rs`** paints the grid instead of laying it out with
  widgets: `pattern_grid` allocates one fixed rect (`GridLayout::bounds`) inside
  the existing `ScrollArea`, then `paint_headers` (icon slot + `CHn NN` + field
  names), `paint_rows` (beat/playing-row bands, selection, cursor, row numbers,
  cell text) and `handle_grid_pointer` (speaker toggles via `ui.interact` on the
  slot rect, `CHn` hover text, one click region over the cells resolved through
  `cell_at`). `field_display` no longer pads its strings: the width now lives in
  the geometry, so `...` and a note occupy the same box.
- **Tests (+7, 269 -> 276 green, 1 ignored):** 6 in `pattern_geometry` (field
  order, header/cell column equality, one fixed block width and pitch, icon slot
  never widens a column, `cell_at` inverts the painted layout, cell -> cursor
  field index) and 1 real-frame test in `pattern.rs`
  (`the_headers_sit_exactly_over_the_data_cells`) that renders the window
  headlessly for 1..=3 effect columns and compares *painted* x positions: every
  field header sits exactly over its data cells, every `CHn` label starts at its
  own block's icon slot, every `...`/`..` cell keeps its column, and muting
  channels moves nothing. Verified to fail on a 1.5 px header drift.
- `cargo build --workspace --all-targets` warning-free, `cargo test --workspace`
  green, `tools/calibrate.py` exit 0 (775/622/938 @120 unchanged).
- **Not smoke-tested by hand** (no desktop session): check in
  `cargo run -p olitracker-ui` that the grid, the header rows, the block
  selection, the playing-row band and the cursor line up at 1/2/3 fx columns,
  with the window both narrower and wider than the grid, and that clicking the
  left/right edge of a cell still selects it.

## Toolchain constraints (important)

The machine has rustc/cargo **1.75.0** (no rustup); both crates declare
`rust-version = "1.75"` (inherited from `[workspace.package]`), so:

- `ui` uses **eframe 0.27** (0.28+ requires rustc 1.76). API notes for 0.27:
  `use eframe::egui;`, `DragValue::clamp_range`, `run_native` closure returns
  `Box<dyn App>` directly.
- `ui` uses **cpal 0.15.3** (rust-version 1.70). Do **not** bump to 0.16 (mac
  `objc2-*` deps carry a newer edition) or 0.17+ (needs rustc 1.77). On Linux
  cpal pulls `alsa 0.9.1` / `alsa-sys 0.3` / `dasp_sample 0.11`, which build on
  1.75 as-is (no new pins were needed).
- Several transitive crates were pinned in `Cargo.lock` because their current
  releases need rustc >= 1.76 or edition 2024 (`home`, `tempfile`, `url`,
  `ahash`, `num_enum`, `indexmap`, `thiserror`, `rustc-hash`, `polling`,
  `async-lock`, `async-signal`, `jobserver`, `smithay-clipboard`,
  `wayland-protocols*`, `wayland-scanner`, `quick-xml`, `tokio`, `uds_windows`).
  If the lockfile is regenerated from scratch these will have to be re-pinned
  (or the toolchain upgraded to 1.85+, after which eframe 0.29+ becomes possible).

## Next steps (in order)

1. User smoke test: `cargo run -p olitracker-ui` (Play/Stop audio, sample editor
   with an imported WAV, File → Import `.bin`… on the three demo files).
2. Verify the committed `demo_v03.bin` (345 bytes, magic `TH3\x03`, 1 order,
   1 tempo event) in the olitracker3v inspector (green banner expected), then
   on DCmoto with main.asm.
3. Backlog: **audition while playing** (free-channel polyphony) — the sample
   editor it was waiting for is done; the two open choices are "takeover =
   release vs duck" and "volume-0 channel counts as free or busy".
4. Milestone 3: pattern editor widget (keyboard-driven, Furnace-style).
5. Optional: re-evaluate eframe 0.29 once a newer toolchain is available.

## Open decisions

- Effect set for the tracker UI: start with 0x0D (break) and 0xF0 (BPM),
  which are the only ones the players understand today. Decided (see
  `docs/DECISIONS.md` #3/#6): effect columns are editor/storage only; the
  exporter and engine read only the first column until effect ID 0x06 is
  ratified.
- Live song edits while previewing: the stream is now persistent and the mixer
  state sits behind an `Arc<Mutex<AudioShared>>`, so swapping the engine or
  voices takes effect immediately; a full command channel (send edits into the
  running engine without restarting the row) is still postponed to milestone 3.
- Audition while the song plays (free-channel polyphony): recorded in
  `progress.md` backlog with a design sketch — a read-only
  `Engine::channel_sounding(ch)` query, per-voice channel assignment in
  `PreviewBank`, the mask handed to the mixer from the audio callback, and the
  cursor channel tried first. Next item (the sample editor it waited for is
  done, step 8f). Pending choice: when the song takes a channel over, drop
  the preview voice (proposal) or mute it and resume when the channel frees.
- Song file format: decided (`docs/DECISIONS.md` #16) — hand-rolled, std-only,
  versioned text `.olt` in `core` (no serde). The earlier MessagePack/rmp-serde
  idea is dropped.



## TH3 0x03 volume-only flag (frozen 2026-10-12)

Root 2 (asm) and root 3 (furnace) were touched for this feature on explicit
user instruction; the "read-only" note above is the default mode, not a
blanket rule.

- **Rule:** bit 7 of the 4-byte record's `volIdx` byte = volume-only. The
  player re-points `volBase` only, keeping wavetable/frequency/phase. The
  exporter sets it on fade rows (volume, no note/instrument) and carries it
  across the following hold rows so the fade + hold is one RLE run. An explicit
  note (even the same one) clears it and retriggers.
- **No variant bump:** `volIdx` is 4 bits; songs without fade rows are
  byte-identical and every existing fixture still round-trips.
- **Where:** `core/src/th3.rs` (emit), `core/src/import_th3.rs` (decode: import
  the volume with no note/instrument, count it in `infos`, and keep an explicit
  volume cell on a flagged record even when the level is unchanged so the
  record boundary survives a re-export), `core/src/engine.rs` (already correct:
  phase resets only on a note cell). Tests: `core/tests/volume_only.rs`;
  fixtures in `core/tests/fixtures/` (copy of `olitracker3v_asm/tests/fixtures`).
- **Measured cycles:** 0x03 `oliv3_NextRow` min 79 / mean 303.5 / worst 518
  (54 paths); per channel full 155 / fade 89 / delta 66. 0x04 min 81 / mean
  390.5 / worst 653 (108 paths). 0x06 full 301 / fade 159 per channel;
  `oliv3_ProcessTick` unchanged at 311..314.
- **Tempo:** the overhead recalibration moves a 120 BPM row by +9.5 cycles =
  +76 ppm (Legacy anchors stay frozen at 775/622/938). The earlier "Exact mode
  ~3 % low" note was wrong: Exact is ~0.045 % low at 120 BPM from integer
  `spr` rounding.


## Cross-repo song suite + Step 5 conformance (done)

Root 2 is user-owned (read-only here), so the asm-side change ships as a
three-commit patch series, validated on a copy of the working tree and delivered
in `~/projects/personal/retro/olitracker3v_asm_songs_patch/` (`APPLY.md` +
`0001..0003-*.patch`). Applied with `git apply` it reproduces the validated tree
byte for byte; `git am` also works once the user's work-in-progress is committed.

- **Root 1 (`olitracker`).** `core/examples/export_olt.rs` loads a `.olt`,
  exports it, writes `<stem>.bin`, then imports those bytes and exits non-zero
  unless the re-export is identical. `core/tests/songs_conformance.rs` is Step 5:
  it finds `songs/` via `OLITRACKER_SONGS_DIR` (else the sibling checkout),
  returns silently when neither exists, and for every `round_trip identical`
  manifest block asserts the variant byte, the declared size,
  `RoundTrip::Identical`, a byte-identical `th3::export`, the existence of the
  `.olt` source, the player's `INCLUDEBIN "songs/<file>"` line, and that each
  importer warning matches one of the block's `allow_warning` lines. It also
  checks that exactly one song per supported variant is round-tripped and that
  `songs/*.bin` and the manifest agree. A block may only say
  `round_trip unchecked` when `variant::for_variant(id)` is `None` (today: 0x06).
- **SHA-256 stays in root 2** (`tests/run_tests.py`, `hashlib`): adding a hashing
  crate to `core` for a test would break the std-only rule.
- **Root 2.** `songs/{test_v03,test_v04,test_v05}.bin` authored from
  `songs/src/*.olt` (canonical text: load -> save is a fixed point) and
  `songs/test_v06_fx.bin` = the user's `updownfxvol06.bin` byte for byte
  (3829 B, 11 bytes inside `$3100..$3FFF`; `progidi.bin` is 7202 B and never
  fit). `songs/manifest.txt` + `songs/README.md` carry the contract and the
  story; `tests/run_tests.py` gained `test_songs_manifest` (magic, variant, size,
  SHA-256, source, `INCLUDEBIN` target, no stray `.bin`) and
  `test_players_assemble` (asm6809 builds all four and each image *ends* with its
  song). The four `INCLUDEBIN` sites now read
  `IF LOCAL_SONG / INCLUDEBIN "songs_local/<player>.bin" / ELSE / INCLUDEBIN
  "songs/test_vNN.bin" / ENDIF`, with `songs_local/` git-ignored: asm6809 treats
  the undefined symbol as 0 so a plain build is reproducible, `-d LOCAL_SONG=1`
  embeds a personal song, and lwasm needs `-DLOCAL_SONG=0` (it errors on an
  undefined `IF` symbol).
- **Songs (inspector-verified):** v03 = square melody with a 15->0 fade (13 FULL
  + 15 VOLONLY), saw bass, triangle pad stepped 15/12/8/5; v04 = the same melody
  fading on ch0 plus a bass fade on ch1 (the only two channels 0x04 flags) and a
  PCM ch2 with a one-shot *and* a looped sample (`loopStart = 0`) then a
  note-off; v05 = square/saw/triangle, one fixed instrument per channel, three
  distinct wave blocks.
- **Known preview gap:** `Engine` still has `TODO(loop)` for PCM, so the looped
  v04 sample sustains on the player but plays only its first pass in the preview
  (documented in `songs/README.md`; the bytes are unaffected).
- **Follow-ups:** the user applies the patch series; the inspector's over-broad
  ch2 fx warning is a separate commit; the players still have no guard for a song
  that overflows its window (only the fx06 stack has one) - an
  `IF SONG_END>$4000 / FATAL_... / ENDIF` after `SONGDATA` would have caught
  `progidi.bin`.

## Pattern playback follow (UI viewport)

- `windows::pattern::follow_offset(top, visible, target, total)` (pure, scroll
  rows: headers are slots 0/1, data row `r` is slot `HEADER_ROWS + r`) decides
  the page-style vertical snap: `None` while the playing row is visible,
  otherwise the row becomes the first visible slot, clamped to the last full
  window, with row 0 returning to offset 0 (headers back) after a pattern loop.
- `pattern_grid` uses it only when the playing order is the shown order, passes
  `ScrollArea::vertical_scroll_offset` only for a snap, and stores the actual
  offset (`out.state.offset.y / row_h`) in `OliTrackerApp::pattern_top_row`
  every frame: manual wheel scrolling is preserved until the playing row leaves
  the viewport; stopped playback leaves the view put; cursor/edit input is
  unchanged.
- Tests: `ui/src/windows/pattern.rs` follow section (7 pure + 1 real-frame).

## Pattern cell-level selection + copy/paste (done)

- **Model:** `PatternCursor { row, field }` is a cell position where `field` is a
  global sub-column index across channels (`channel * fields_per_channel +
  local`; local order note, instrument, volume, fx kind, fx param per effect
  column). `OliTrackerApp::anchor: Option<PatternCursor>` is the fixed anchor;
  `SelectionRect { anchor, cursor }` normalizes to inclusive `SelectionBounds {
  row0,row1,field0,field1 }` (`SelectionRect::bounds`). Pure
  `SelectionRect::extended` / `step_cell` do anchor-fixed one-cell growth and
  clamping; inverted drags match identically because bounds use min/max.
- **Keyboard:** Shift+Up/Down/Left/Right call `move_row(..., true)` /
  `extend_selection(0, ±1)` and move one row or one global field cell (not one
  channel). Escape calls `clear_selection`; unshifted arrows also clear the
  anchor through `move_row`/`move_field` while keeping their exact old cursor
  movement. Shift-click still sets the cursor/anchor via `set_cursor`.
  Ctrl+A (`select_all`) extends the selection to every row while keeping the
  current horizontal sub-column span (`SelectionRect::expanded_to_all_rows`): a
  collapsed cursor selects its own single column, a partial or multi-column
  selection expands vertically over just those columns, a full-row selection
  selects the whole grid, a reversed Shift+Left/Right drag keeps its direction,
  and repeated presses never widen the span. `clamp_cursor` also clamps the
  anchor.
- **Clipboard:** `clipboard: Vec<Vec<Option<u8>>>` is a rows x fields matrix;
  one entry is one sub-column cell value (`None` = empty source). Copy/Cut/Delete
  operate on the selected rect's fields only; Paste starts at the cursor, keeps
  the copied shape and clips at the pattern and field-grid edges; a collapsed
  selection copies/pastes/cuts one field cell. Fx kind and fx param are separate
  cells: a `Some` paste updates only its half (kind/param zero if the effect slot
  was empty); a `None` paste clears the effect slot like Delete. Notes are
  clamped to `NOTE_PAUSE`, volumes to 15 (`read_pattern_field`/
  `write_pattern_field`).
- **Painter:** `paint_rows` walks the selected row/field bounds and paints at
  most one contiguous rect per selected row per channel (using `first.union(
  last)` over the selected cells), so channel gaps and unselected fields stay
  unhighlighted; the single cursor cell is painted `CURSOR_BG` last.
  `GridLayout::channel_block` was removed as dead.
- **Tests:** UI 152 passed / 0 failed / 1 ignored (+15): 5 pure selection-rect
  tests, 1 escape/unshifted clear test, 7 copy/paste/delete/select-all tests,
  1 Shift-arrow key-wiring test, 1 real-frame painter test (2x2 selection = two
  `NOTE_W+INST_W` runs; cursor width `INST_W`). Build warning-free;
  `gen_profiles.py --check --source vendor` OK; `tools/calibrate.py` unchanged.

## Return starts playback like Play here (done)

- `OliTrackerApp::frame` now calls `play_from_cursor()` for the Enter toggle
  when stopped (same handler as the Play here button: shown order + pattern
  cursor row); Enter while playing still calls `stop_playback()`. The existing
  `!ctx.wants_keyboard_input() && self.browser.is_none()` guard is unchanged,
  so focused text/DragValue fields and dialogs keep Enter. `start_playback()`
  and the Play button remain order 00, row 0.
- Tests (UI 154 passed / 0 failed / 1 ignored, +2): a real-frame test selects
  order 2 with cursor row 5, Enter -> engine at (2, 5), Enter again stops, and
  Play -> (0, 0); a focused text-field test confirms Enter does not start
  playback. `docs/UI_SPEC.md` transport shortcut updated.

## Default wavetables (done)

- `ui/src/default_wavetables.rs` is the std-only startup loader. Discovery
  (`discover_root`) picks the first existing of `$OLITRACKER_WAVETABLES`
  (authoritative when set), `./wavetables`, `<repo>/ui/wavetables`,
  `<repo>/wavetables`. `load(root)` reads only `0-<max>` range folders (positive
  decimal max, no leading zeros), only `*.bin` files, requires exactly 256 bytes
  with every byte `<= max`, and builds `Wavetable::new(stem, 256, max, points)`
  so `height = max`. Order is max ascending then stem ascending; duplicate stems
  become `stem@max`, then `-2`, `-3`, ... Missing/empty root is silent; invalid
  files are skipped with warnings.
- `main` passes `load_from_disk()` to `OliTrackerApp::with_default_wavetables`,
  which appends the tables after the built-in `square` in the startup preview
  song and in File → New. No auto instruments; instrument 0 stays `square`.
  Open and Import .bin keep exactly the song's wavetables. Defaults and warnings
  live on the app struct (session state, not saved/undo); startup status shows
  the loaded count or first skipped file. `OliTrackerApp::default()` does no disk
  I/O so headless tests stay hermetic.
- Format spec: `wavetables/0-21/README.md`; `docs/UI_SPEC.md` has the startup
  section and code-layout bullet. `0-31` files load at height 31 and are rescaled
  by `quantize_wavetable`; `.olt` round-trips `sine@31` + height 31; TH3
  0x03/0x04/0x05 export/re-import succeed (the format has no wavetable names).
  Gates: UI 168 passed / 1 ignored (+14), core save 16 (+1), workspace green
  excluding the two external songs-conformance tests; build all-targets,
  `gen_profiles --check`, `calibrate.py`, `git diff --check` OK.

## Unsaved-changes guard (done)

- Code lives in `ui/src/app.rs`; `ui/src/windows/menu.rs` routes File → New /
  Open `.olt`… / Import `.bin`… / Quit through `app.request_discard`. UI/session
  state only: no `.olt`/TH3/timing/player/export change, no new dependency.
- New state on `OliTrackerApp`: `dirty: bool`,
  `save_changes: Option<SaveChangesDialog>` (`{ pending: BlockedDiscard, title:
  String }`), `save_for_pending: Option<BlockedDiscard>`, `viewport_title:
  Option<String>`. Enums `BlockedDiscard::{New, Open, Import, Quit}` and
  `SaveAnswer::{Save, DontSave, Cancel}` (crate-visible).
- Dirty lifecycle: `push_undo` sets `dirty = true`; an audit confirmed every
  `self.song` mutation in `app.rs`/`windows/` is either preceded by `push_undo`
  or explicitly sets/clears the flag. `undo_edit`/`redo_edit` set it;
  `new_song`, the Ok branch of `write_song`, `open_song` and `import_bin` clear
  it. The untouched startup song (and a blank `Song::new`) is clean.
- Flow: `request_discard(pending)` runs `perform_discard` at once when clean;
  when dirty it opens the modal (`save_changes_ui` — egui 0.27 has no
  `egui::Modal`, so an `egui::Window` with `.open(&mut open)`, × = Cancel).
  `answer_save_changes(SaveAnswer)` is the answer entry point. Save → existing
  path: `write_song` then `perform_discard`; no path: `save_for_pending =
  Some(pending)` + `save_as_dialog()`, and `browser_ui` runs `perform_discard`
  only after `apply_browser_choice` succeeds (Outcome::Cancel or Err drops the
  pending, leaving `dirty`). Don't Save → `perform_discard`; Cancel → nothing.
  Playback stops only in `perform_discard` (New/Open/Import).
- `frame()` end: window close (`ctx.input(|i| i.viewport().close_requested())`)
  is intercepted when `save_changes.is_none() && save_for_pending.is_none()` —
  dirty ⇒ `ViewportCommand::CancelClose` + `request_discard(Quit)` (ignored
  while the modal/Save As is already open), clean ⇒ `quit_requested = true`
  (`ViewportCommand::Close`). Title sync `"olitracker *"` / `"olitracker"` via
  `ViewportCommand::Title`, sent only on change (`ViewportCommand::Title` has no
  other caller). Dialog text uses `song_title()` = file name, else `song.name`,
  else `untitled`.
- Tests: +17 in `ui/src/app.rs` (UI 168 → 185 passed / 0 failed / 1 ignored),
  build warning-free (the temporary `answer_save_changes` dead-code warning is
  gone). Real-frame tests use a `frame_commands` helper: `RawInput` with
  `ViewportEvent::Close` on ROOT, reading
  `FullOutput.viewport_output[ROOT].commands` for `Title`/`CancelClose`/`Close`;
  a Save-As completion runs a real frame with Enter, an Escape frame covers the
  cancellation.
- Docs: `docs/UI_SPEC.md` gained the "Unsaved-changes guard" section + Top menu
  and code-layout notes; memory-bank `progress.md` entry + smoke-test item.

## Enter play mode (done)

- **State:** `EnterPlayMode::{Play, Here, Order}` + `OliTrackerApp::enter_play_mode`
  (default `Here` — Enter keeps starting at the pattern cursor). Session state
  only: not in `.olt`, not undoable, not reset by New/Open/Import; the app has
  no UI-settings persistence (no eframe storage / config file), so nothing else
  stores it.
- **UI:** `windows/speed.rs` adds an **Enter plays:** `radio_value` group
  (Play / Play here / Play order) on a second compact row of the transport bar.
  The main row already spans ~980 px at the default 1024-px window, so inline
  radios would clip. The transport buttons keep their own direct actions and
  never change the radio.
- **Enter start/loop per mode** (`play_enter_mode`, still a toggle — stops
  while playing): **Play** → `play_from_order_start` (row 0 of the shown order,
  then the following orders, song-end loop like Play); **Play here** →
  `play_from_cursor` (cursor row, then the following orders, no single-order
  loop); **Play order** → `play_order_looped` (row 0 of the shown order,
  **loops that order only** through `Engine::set_loop_order`).
- **Buttons unchanged:** Play `start_playback` (00,0), Play here
  `play_from_cursor`, Play order `play_from_order_start`; all continue through
  the following orders, wrapping to order 0 at song end.
- **Engine:** `core::engine::Engine::set_loop_order(Option<usize>)` +
  `loop_order` field (also on the 0x06 `V06Playback`) — preview-only playback
  state like `loop_playback`/`muted`: default `None`, never song data, not
  saved, invisible to exporters, row clock/`Timing` untouched; only the order
  chosen at a row wrap changes. `start_playback_at(start_order, start_row,
  loop_order)` passes it on.
- **Enter guard:** transport keys skip while `save_changes`/`confirm` is open
  (browser already did), so Enter never starts playback behind a dialog.
- Tests (`ui/src/app.rs` +1, core +1): radio exclusivity/default/buttons-don't-
  move-selection; `enter_play_modes_start_and_loop_as_selected` (shown order 2,
  cursor row 5, 4 orders of 8 rows: Enter starts at (2,0)/(2,5)/(2,0), order 3
  after playing past order 2 for Play/Play here, still order 2 for Play order,
  Enter stops in every mode); `the_transport_buttons_keep_their_own_start_and_
  order_flow`; core `set_loop_order_repeats_that_order_only`; Enter ignored
  with save-changes modal, confirm dialog and file browser (fails with the old
  guard). UI 189 passed / 0 failed / 1 ignored; workspace 376 passed / 2
  ignored excluding the two pre-existing external `songs_conformance` failures.
- Docs: `docs/UI_SPEC.md` transport shortcuts, Speed panel, `speed.rs`
  code-layout; `memory-bank/progress.md` entries + smoke-test item.

## Furnace-style order management (done)

- **Model (`core/src/song.rs`, std-only):** `Song::swap_orders(a, b) -> bool`
  (swaps two order rows, refuses out-of-range/self-swap) and
  `Song::clone_pattern_into(ch, src) -> Option<usize>` (deep-copies a channel's
  pattern into a fresh pattern appended to every channel, padding pools to stay
  rectangular; out-of-range returns `None`). No layout/timing/player change.
- **Shared cursor (`ui/src/windows/orders.rs` + `ui/src/app.rs`):** the orders
  highlight/edited cell is `(current_order, cursor_channel())`, computed by the
  pure, unit-tested `orders::highlighted_cell` (clamped). Clicking an order cell
  calls `set_cursor_channel(ch)`; `order_move_channel` moves the shared pattern
  cursor channel; `enter_order_hex`/`create_pattern` edit the shared cell;
  `order_cursor` stays as the synced mirror. Blue cursor only while
  `EditFocus::Orders`, green playing row on top.
- **Commands:** `move_order(±1)` (swap with neighbour, no-op without undo at the
  ends), `duplicate_order_at_end()` (shallow copy appended + selected),
  `deep_clone_order()` (every valid channel's referenced pattern cloned through
  `clone_pattern_into`, new order inserted below, cells that cannot be cloned
  keep their index; one undo snapshot each). Buttons `up`/`down`/`dup end`,
  `Alt+Up`/`Alt+Down` (matched before plain arrows because egui `consume_key`
  ignores extra Alt) and right-click on an order row/cell = deep clone (no
  dialog).
- **Modes (session state only, defaults `ClickToChange` / `One`, reset by
  `reset_edit_state`, never saved/dirty/undone):** `OrderEditMode` (Click to
  change; Select and type (don't scroll); (scroll horizontally) wraps channels;
  (scroll vertically) advances/clamps orders) and `OrderChangeMode` (one /
  entire row, applied to typed values and click nudges, clamped per channel).
  Click to change: left click +1, Shift+left −1 on the shown order's cell.
- **Two-digit buffer:** `OliTrackerApp::order_typed: Option<u8>` holds the high
  nibble (no write/undo); the second digit writes `(hi << 4) | digit`, clamped
  to the existing patterns per channel and never above `0xFF`, one undo step,
  then advance per edit mode. Cursor moves, order ops, mode switches, focus loss
  and dialogs drop the half-typed nibble. `handle_input` now also skips while a
  text field is focused or `confirm`/`save_changes` is open (browser already
  did).
- Tests: core +2 (`swap_orders_swaps_rows_and_refuses_out_of_range`,
  `clone_pattern_into_appends_an_independent_copy`); UI +12 (highlight cell,
  column link, move/dup/clone, Alt vs plain arrows, mode defaults, two-digit
  buffer/clamp/0xFF, each scroll mode, entire-row, gating by focus/modal/
  browser/text field). UI 189 → 201 passed / 0 failed / 1 ignored; core lib
  73 → 75; all core targets green except the two pre-existing external
  `songs_conformance` failures (read-only `olitracker3v_asm` manifest drift);
  build all-targets warning-free.
- Commits: `core: add order swap and pattern deep-clone helpers`,
  `ui: orders highlight and edit column follow the pattern cursor channel`,
  `ui: move, duplicate-at-end and deep-clone order commands`,
  `ui: order edit/change modes and two-digit order entry`, docs commit.

## Keyboard clipboard Ctrl+C/X/V restored (done)

- **Root cause:** `copy_selection` stored the block only in `app.clipboard` and
  never wrote the OS clipboard, and egui-winit 0.27 emits `Event::Paste` for
  Ctrl+V only when the OS clipboard is non-empty (it reads it in
  `on_keyboard_input`), so Ctrl+V produced no event at all while Edit > Paste
  (reading `app.clipboard` directly) worked. `Event::Copy`/`Cut` were fine.
- **Fix (`ui/src/app.rs`):** `copy_selection`/`cut_selection` also queue the
  block as text (`os_clipboard: Option<String>`, session state), published by
  `ctx.copy_text` at the end of `frame`; text form = one line per block row,
  two-digit uppercase hex cells, `..` for empty (`clipboard_text` /
  `parse_clipboard_text`, identical format for every copy path: Edit menu,
  pattern toolbar, Ctrl+C/X). The global `Event::Paste(text)` handler parses the
  text back into a block (non-hex text keeps the in-app block clipboard), then
  calls `paste_clipboard`; `paste_clipboard` now leaves the cursor on the row
  immediately below the pasted block (clamped to the last pattern row, field
  kept) and collapses the block selection, so Edit > Paste, the toolbar and
  Ctrl+V behave identically. Guards unchanged: `wants_keyboard_input()`,
  browser / confirm / save-changes none, so focused text fields keep their own
  copy/paste; Orders focus/Enter mode/`order_typed` untouched. No core/exporter/
  `.olt`/asm change.
- **Tests (UI +8 → 209 passed / 0 failed / 1 ignored):** `OsClipboard` models
  the egui-winit bridge across frames; `ctrl_c_publishes_the_copied_block_to_
  the_platform_clipboard`, `ctrl_x_cuts_to_the_platform_clipboard_and_ctrl_v_
  restores_it`, `ctrl_c_then_ctrl_v_roundtrips_through_the_platform_clipboard`,
  `ctrl_v_pastes_the_block_and_puts_the_cursor_one_row_below_it`,
  `ctrl_v_of_a_single_cell_moves_the_cursor_down_one_row`, `ctrl_v_at_the_last_
  row_clamps_the_cursor_to_the_grid`, `clipboard_text_roundtrips_and_rejects_
  unrelated_text`, `keyboard_clipboard_is_gated_by_text_fields_and_dialogs`
  (text field, file browser, save-changes modal, confirm modal, Orders focus +
  Enter play + half-typed order). 5 of the 7 Ctrl tests fail before the fix;
  `ctrl_v_at_the_last_row_clamps_the_cursor_to_the_grid` (the pre-fix cursor
  never moved, which trivially satisfies the clamp), the helper roundtrip test
  and the gating test pass both ways.
- Gates: UI 209 green; workspace green excluding the two pre-existing external
  `songs_conformance` failures; `cargo build --workspace --all-targets --locked`
  clean; `gen_profiles --check` OK; `calibrate.py` exit 0; `git diff --check`
  clean. Docs: `docs/UI_SPEC.md` clipboard bullet.

## Note preview gate: cursor column, not audition source (done)

- **Symptom:** typing in the pattern grid previewed a note on **every** column
  (instrument, volume, effect), not only on the note column, as soon as the
  audition source was not `Pattern`.
- **Cause:** no audition code changed in the orders/clipboard work. The weak
  gate from `7e5ce60` — `key_auditions` only routed by cursor column when
  `focus == Pattern && windows.pattern && audition_source == Pattern` — was
  already wrong: `windows::pattern::handle_input` edits the grid whenever
  `focus == Pattern && windows.pattern` (it ignores `audition_source`), while
  clicking a list item or anywhere in the instrument/wavetable/sample editor
  sets `audition_source = List` without taking the keyboard away from the grid
  (the editors are now permanently visible in the right column, so the state is
  reached just by picking an instrument). Keys then entered hex digits **and**
  auditioned, because `key_auditions` returned `true` whenever the source was
  `List`. Offending line: `ui/src/app.rs`, `key_auditions`'s
  `&& self.audition_source == AuditionSource::Pattern`.
- **Fix (minimal, `ui/src/app.rs::key_auditions` only):** drop the
  `audition_source` clause — the pattern grid owns the keys when
  `focus == EditFocus::Pattern && windows.pattern`, and the existing
  `pattern::key_target(field_kind(cursor_local()), key, edit_mode) == KeyTarget::Note`
  decides; `audition_source` only picks *which* instrument/volume/channel the
  preview resolves. Guards: `handle_audition_keys` still returns early on
  `wants_keyboard_input()` / open browser, and now also on an open
  `confirm` / `save_changes` modal (the same modals `orders::handle_input` and
  the clipboard handler already gate on; they used to let the preview sound
  through). EditFocus and the Orders/hidden-pattern audition are unchanged.
- **Tests (UI +5 → 214 passed / 0 failed / 1 ignored):** `key_auditions`-level
  `a_list_audition_source_does_not_lift_the_hex_column_gate`; frame-level (full
  `frame`, signal = `PreviewBank::active_count()` through a device-less
  `fake_audio`) `pattern_letter_key_previews_and_writes_only_on_the_note_column`,
  `pattern_hex_columns_write_digits_and_never_start_a_preview` (A..F × ins/vol/fx
  kind/fx param × {Pattern, List} source), `hex_only_letter_keys_stay_silent_
  and_unwritten_on_the_note_column`, `preview_is_silenced_by_text_field_browser_
  and_modals` (also pins that Orders focus keeps auditioning). `note_keys_keep_
  auditioning_outside_the_pattern_grid` lost
  its `List` case (that was the bug). Two of the new tests fail before the fix.
  `docs/UI_SPEC.md` audition source / keyboard audition / instrument editor text
  corrected: the keyboard owner decides the column gate.

## Pattern break (0x0D) in preview playback (done)

- **Symptom:** the exporter truncated an order's `playLength` at a column-0
  `0x0D` on any channel, but the preview `Engine::next_row` ignored effects
  (`TODO(fx)`), so playback ran the full global `pattern_length`.
- **Fix (`core/src/engine.rs`):** `effective_order_length(song, order)` mirrors
  `th3::build_patterns`: first row carrying `EFFECT_BREAK` in column 0
  (`primary_effect`) of any of the 3 channels -> order lasts `row + 1`, else
  `song.pattern_length`. `Engine::with_start` computes `order_lengths: Vec<usize>`
  once (no per-row rescan) and clamps the start row to the shortened order;
  `next_row` wraps at `self.order_length(self.order)`. Parameter ignored
  (`0D05` == `0D00`); extra columns are storage/editor only (like the exporter,
  decision 3). Break is an early order end: `loop_playback`, `loop_order` and
  `finished` semantics unchanged. 0x06 gets no new logic: `V06Playback` already
  walks the imported `playLength`s. No song model, exporter, timing or
  `.bin`/snapshot change.
- **Tests (`core/tests/pattern_break.rs`, 11):** break at row r of order o ->
  `(o+1, 0)`; `0D05` == `0D00`; break at row 0 -> one row; break on one channel;
  last order finishes (`loop_playback=false`) / wraps (`true`); column >= 1 not
  honored; mute leaves the playhead sequence unchanged; finish frame identical to
  a hand-truncated song; `loop_order` wraps at the break; `with_start` clamps a
  row past the break; V06 pin on imported `playLength`s. 10 of 11 fail before the
  fix (the V06 pin passes both ways by design).
- Gates: workspace tests green except the two pre-existing external
  `songs_conformance` failures; UI 220 passed / 1 ignored; build `--all-targets`
  warning-free; `gen_profiles.py --check --source vendor` OK; `calibrate.py`
  exit 0; `git diff --check` clean.
- Docs: `docs/DECISIONS.md` 19, `docs/UI_SPEC.md` Pattern window playback line.

## Tempo changes (0xF0) in preview playback (done)

- **Symptom:** the exporter wrote 0xF0 tempo-table events and all three players
  honor them (`oliv3_CheckTempo` from `oliv3_NextRow`, `oliv3_ResetTempo` on
  wrap), but the preview `Engine::next_row` always used `song.bpm` (`TODO(fx)`).
- **0x04/0x05 evidence (before the fix):** `main_pcm_loop.asm` (InitTempo 683,
  CheckTempo 744 `CMPD nextTempoRow` 749 / spr store 762, `JSR CheckTempo` 795,
  ResetTempo 440-450 called at 434/521, currentRow++ 1100-1102, dispatch
  `LDU samplesPerRow` 288) and `main_simple.asm` (InitTempo 447, CheckTempo 508
  cmp 513 / store 526, `JSR CheckTempo` 561, ResetTempo 276-286 called at 269,
  currentRow++ 666-668, `LDU` 272) carry the same structure as `main.asm`
  (InitTempo 476, CheckTempo 537, call 588, ResetTempo 304, currentRow++ 813,
  `LDU` 300): no contradiction.
- **Fix (`core/src/engine.rs`):** `build_tempo_events` precomputes
  `(absolute_row, samples_per_row)` events in `with_start` with ONE walk in play
  order over `order_lengths` (decision 19): row 0 seeded with `song.bpm` (a row-0
  `0xF0` overwrites it like the exporter), each column-0 `0xF0` on channel 0 with
  param 1..=255 emits `samples_per_row_mode(param, song.tempo_mode)` at its own
  absolute row, rows after a break are not walked and the break row itself is
  skipped (inert), plus the reset-on-wrap sentinel at `total_rows` carrying
  event 0's tempo. `order_starts` (prefix sums of `order_lengths`) maps a
  `(order,row)` position to absolute rows; `next_row` sets `row_ticks_left =
  tempo_spr(order, row)`, so a `0xF0` applies from its own row, persists across
  orders, resets on wrap to order 0 and re-enters a `loop_order` at its order's
  entry tempo. `row_has_break` shared with `effective_order_length`; no row
  rescan. Row duration is the integer `spr` DAC ticks on the continuous
  `cycle_acc` (no mid-row tick re-sync). No exporter, th3, timing constant,
  player or `.bin`/snapshot change.
- **Tests (`core/tests/tempo_f0.rs`, 14):** mid-order change (row r owns the new
  spr, rows < r unchanged, same spr as the exporter table); row-0 0xF0 (whole
  order + wrap); ch1/ch2 ignored; 0x00 inert; column >= 1 inert; persistence
  across orders + reset on wrap; `loop_order` entry tempo; 0xF0 after / on a
  break row inert (and pinned: the exporter table does carry the break-row
  event); finish frame + DAC equality with a hand-split two-order song; mute
  invariance of timeline/finish frame; TempoMode::Exact plumb-through; 48 kHz
  continuous tick-grid phase; V06 pin on the imported tempo table (rows 0-1
  spr 60, rows 2-3 spr 120, wrap re-arms event 0; `with_start` covering event).
  9 of 14 fail before the fix (inert pins + V06 pin guard existing behaviour).
- Gates: `cargo test --workspace --locked` green except the two pre-existing
  external `songs_conformance` failures; `cargo build --workspace --all-targets
  --locked` warning-free; `gen_profiles.py --check --source vendor` OK;
  `calibrate.py` exit 0; `git diff --check` clean; no `.bin` byte changed.
- Docs: `docs/DECISIONS.md` 20 (and 19's out-of-scope note updated),
  `docs/UI_SPEC.md` playback bullet; UI label/player-BPM readout unchanged
  (follow-up: follow 0xF0 at the playhead).

## Hand-authored 0x06 preview (done)

- **Contract:** `Target::Th3V06` is preview-only (no exporter). Imported files
  still copy their own raw `Th3V06Assets` verbatim into `Song::th3_v06` and play
  from them; a hand-authored 0x06 song (`th3_v06 = None`) synthesizes canonical
  assets instead. `Engine::new` prefers `song.th3_v06` whenever present.
  *Superseded for export by Decision 27:* authored 0x06 now exports through the
  serializer behind the catalog payload window; imported tables stay verbatim
  and are never re-exported.
- **Canonical authored assets (`engine::authored_v06_assets`):** freq
  `generate_freq_table(REF_NOTE=36, REF_V04=0x06BD)` (note 96 = 0); PCM
  increments `freq::pcm_increment` for 0..=95 and 0 at 96; `VOLUME_TABLE` as
  16x22 volume rows; raw records from each pattern's running note/ins/vol/fx
  state (channel 2: sample instrument -> kit index with bit 7 clear, wavetable
  -> `WAVETABLE_MARKER | index`; note sentinels `0xFE`/`0x60`/`0xFF`; empty
  rows fold into the previous record's `repeat` unconditionally — the held
  record already carries the running note/ins/vol **and effect pair**);
  play lengths via `effective_order_length`; tempo via `build_tempo_events`.
- **Authored effect memory (supersedes the "fx dies on the next empty row"
  reading of decision 23):** `synthesize_v06_patterns` keeps a per-pattern
  `(fxType, fxParam)` memory following the Furnace exporter's "Effect memory
  (Furnace-compatible 'continued slides/arps')"
  (`thomsonBin2ch1pcmFx.cpp`): an explicit effect cell overwrites it (all-zero
  arp `0000` clears it), `0x0D` leaves it untouched, an empty effect cell keeps
  it, and the pair is emitted on every record / re-applied by `repeat` hold runs.
  While the channel has no real note (before the first note, or after a pause)
  the memory is pending and the emitted pair is `(0,0)`. The memory is per
  pattern (patterns are shared by orders; the player decodes statelessly) and
  ch2 wavetable records use the same rule (the player applies fx on ch2
  wavetable records) although Furnace leaves ch2 per-row. The 6809 player has no
  memory: `oliv3_NextRow` overwrites `oliv3_fxType0/1/2w` per record and rewrites
  `(0,0)` to `FX_NONE` (`main_pcm_loop_fx06.asm` L107-110, L445-446, L1549-1558,
  L1657-1664, L1738-1749). Imported 0x06 stays byte-verbatim. Docs:
  `DECISIONS.md` 23, `TH3_FORMAT.md` "Record effects".
- **Timing:** `Timing::for_target/try_for_target(Th3V06)` now exist and mirror
  0x04 (`c_loop=200`, `overhead=427`, `tempo_comp=1`, floor, tick 200,
  row_overhead 390.5 / worst 653). Reason: matches the canonical nominal value
  the Furnace exporter counterpart would emit at the same BPM, so authored and
  imported `.bin` at the same BPM sound identical in preview and stay fixture-
  consistent. Measured hardware row speed (390.5 model, unexplained +529.5
  residual) is a separate milestone for both paths uniformly — no authored-only
  correction. Imported files keep their file tempo table + measured clock.
  `freq_table/try_freq_table(Th3V06)` return the canonical table.
- **PCM kit synthesis (supersedes Rider B):** authored 0x06 channel 2 supports
  both wavetable and sample instruments. `engine::authored_v06_kit` builds the
  kit at `Engine::new` from `Song::samples` in first-use order on channel 2
  (keyed by instrument, max 128), through `resolved_sample_data` at the 0x06
  PCM rate (5000 Hz) / 0..=21 range (`source: None` data verbatim, truncated to
  `MAX_SAMPLE_LEN`). Directory `(offset, length, loop_start)` is byte-addressed
  and contiguous exactly like the 0x04 exporter/importer and 0x06 player
  (`sampleBase2 = sampleDataPtr + offset`; no 128-byte alignment/padding);
  `loop_start` is carried but `V06Playback` has no PCM loop wrap yet, so
  authored samples play one-shot like imported kits (separate gap). Mixed
  sample/wavetable records work; repeated patterns share one kit entry; a
  sample instrument whose sample is missing keeps the clamped wavetable
  fallback. Kit editing remains out of scope.
- **UI:** `song_freq_table` checks `th3_v06.freq` first (pinned), then canonical
  fallback; target label "TH3 0x06 (experimental fx)" + boundary hover;
  playback refusal removed; `Engine::unavailable()` kept as transitional
  compatibility shim returning `None` (remove when frozen import tests reopen).
- **Tests:** `core/tests/fx06_authored.rs` (16: includes kit quantization /
  directory, record ins bytes, authored-vs-imported sample render equality,
  old wavetable-marker difference, mixed sample+wavetable, missing-sample
  fallback, `.olt` sample round-trip, and the four effect-memory tests: carried
  arp/slide across rows + retrigger, clear/break/pending rules, ch2 wavetable
  persistence, audible slide persistence in preview), updated
  `core/tests/fx06_engine.rs`; UI
  precedence test. Gates:
  core green except the two pre-existing external `songs_conformance` failures;
  UI 221/1 ignored; build --all-targets warning-free; gen_profiles --check OK
  (comment-only measured.rs); calibrate exit 0; git diff --check clean.
- **Docs:** `DECISIONS.md` 18 (Rider A rationale + kit synthesis superseding
  Rider B), `TH3_FORMAT.md`, `PLAYER_TIMING.md`, `EXPORT_MATRIX.md`,
  `UI_SPEC.md`. Export refusal (`th3.rs:45`) left in place and reworded — that
  refusal is now the imported-tables guard (Decision 27).

## Offline 0x06 renderer v1 (done)

Renderer v1 closed in four commits (`5d8a730`, `ee53915`, `f8afd22`, `42a4222`);
rendering is 100x-class (offline). No interleaved emulation or real-time preview
exists.

The asm-sibling cleanup has landed: `test_v06_synth.bin` is registered as
`player none` (root 2 `e373477`), `player none` is supported by both gates
(`30cef21` olitracker `songs_conformance`, `c9f9458` root 2 `run_tests.py`),
the fx06 `INCLUDEBIN` is restored, and `SONGEND EQU *` sits at column 0 above
the active `IF SONGEND>$8000 FATAL_SONGDATA_OVERLAPS_FINE_TABLE` guard. The
fixture manifest has five entries (four embedded-player songs + the
manifest-only 0x06 synth bench); the "four variants" entry-count wording is
stale. Both gates are green (`run_tests.py` exit 0, `songs_conformance` 3/3).
Next: emulated rollout to 0x03/0x04 (Decision 21), starting with the Phase A
audit.

## 0x06 fast-path cross-validation (done)

- Probe rows 0..=63 on both committed fixtures: the residual is dominated by
  the known 204-cycle MainLoop class (`591 * 4 = 2364` cycles on 60/64 fx and
  32/64 synth rows); after that term every row is inside `[-400,+1200]` cycles
  (observed `[-354,+1142]`). Option C pins the bound, Engine model rows,
  204-class counts and one default-path 48 kHz/10 s WAV checksum in
  `core/tests/fx06_golden.rs`; docs `PLAYER_TIMING.md` §11.

## Authored 0x06 in-memory TH3 byte serializer (done)

- New `core/src/th3_v06.rs`: `pub fn serialize_v06(song: &Song) ->
  Result<Vec<u8>, String>` packs the canonical `engine::authored_v06_bundle`
  assets and channel-2 kit, plus quantized `Song::wavetables`, into the exact
  0x06 layout (15-byte header, tempo/order tables, pattern directory/data,
  wavetable blocks, 97-entry frequency table, PCM increments, 16×22 volume
  rows, contiguous byte-addressed sample directory/data). `SONG_MAX` is the
  pinned player payload window `0x4F00` (`$3100..$7FFF`, previously
  `0x2F00`/`$3100..$5FFF`); `$6000..$7FFF` is banked-window page 0's lower half
  below the fixed `$8000..$97FF` fine-pitch table. Overflow returns a clear
  error instead of a truncated file.
- Visibility-only refactor: `engine::authored_v06_bundle` is now `pub(crate)`
  so the serializer and `Engine::new` use one synthesis path. Engine playback
  behaviour, player spec, `V06Playback`, importer and fixtures are unchanged;
  `th3::export(Th3V06)` is still refused and the serializer writes nothing to
  disk. *Superseded by Decision 27:* `th3::export(Th3V06)` now dispatches to
  `serialize_v06` behind the catalog payload gate (writes still nothing to
  disk); imported 0x06 tables stay refused.
- Payload ceiling raised to `$4F00` (`$3100..$7FFF`): `RAM_END = fx::FINE_BASE`
  (`$8000`), `song_max = $8000 - $3100`, and the emulator loader routes the
  `$6000..$7FFF` tail through banked-window page 0's physical backing store.
  MAME 0.289 `pro128` verified with a ceiling-sized payload whose only audible
  sample tail is above `$5FFF` (first non-zero playback write at total cycle
  584208, first playback write 408909). Tests: `player_catalog.rs` pins
  `$4F00`/`$3100 + $4F00 == $8000`; `th3_v06_serialize.rs` adds the exact
  ceiling + non-silent `from_spec`/`from_image` DAC capture and keeps the
  overflow error check (`$3100..$7FFF`).
- Tests: `core/tests/th3_v06_serialize.rs` (5 tests) pin layout/section sums,
  directory offsets, canonical table/record parity, contiguous kit directory,
  both fixture classes (`0x0D` wavetable-only and `0xF0` mixed kit), re-import
  exact byte echo (`Song::v06_raw`/`th3_v06`), Engine preview equality and a
  real 6809 `Player::from_image` capture. Docs: `TH3_FORMAT.md` §0x06,
  `DECISIONS.md` 21.

## Emulated 0x06 UI preview (done)

- Core glue: `Player::render_authored(song, seconds, out_rate)` in
  `core/src/mc6809_player.rs` picks `Song::v06_raw` for imported songs and
  calls `serialize_v06` for authored ones, splices the player template code +
  payload at `SONG_IMAGE_OFFSET`, then runs the existing capture/resample
  pipeline. New `PlayerError::Serialize(String)` / `InvalidDuration`; no
  template, spec, `V06Playback`, importer, exporter or fixture change.
- UI: `EngineMode { Measured, Emulated }` session state in `ui/src/app.rs`,
  default Measured, target-gated to 0x06, reset on New/Open/Import and when
  leaving 0x06, never in `.olt`/undo. Transport bar radio group greyed on
  other targets; changing mode (or target) while playing stops playback.
- Emulated playback: `start_playback_at` renders one bounded **10 s** buffer
  at the host rate (fixed cap because no `Engine::duration_samples` API
  exists; same window as the `fx06_golden` pin) using `render_song` for
  imported and `render_authored` for authored. `AudioShared::emulated:
  Option<EmulatedPlayback>` is a second one-shot song source; `next_dac`
  maps its f32 frames back to the 6-bit DAC scale and mixes with preview
  voices. No disk WAV cache. The bounded buffer returns true silence at the
  end; it has no live row playhead and is a full mix (per-channel mute
  remains measured-only). Mute/session state and the playhead atomic keep
  the measured path's start/stop semantics.
- Tests: core 2 (`render_authored` golden-capture equality, imported equals
  `render_song`); UI 3 (engine-mode session/gating/reset, mode switch stops
  playback, headless authored 0x06 Emulated render non-silent through
  `AudioShared::next_dac`). Full UI 225 passed / 1 ignored; measured path and
  `fx06_golden` untouched. Docs: `DECISIONS.md` 21, `UI_SPEC.md`.

## Manifest-driven player catalog (done)

- `tools/players/fx06.json` is the source of truth for the pinned 0x06 blob:
  image path/length/SHA-256 + code-template SHA-256, provenance, layout
  (`image_base`, `entry`, `song_image_offset`, `song_base`, `song_max`,
  `song_limit`, `stack_init`, `dac_addr`), channels/layout, boot-stop rule +
  cycle limits, effect vocabulary, PCM config and banking notes.
- `tools/players/v03.json` and `v04.json` are now `status: "ready"`: the MAME
  0.289 `pro128` probe (`tools/mame/probe_players.lua`, documented in
  `docs/MAME_PROBE_V03_V04.md`) measured `stack_init = 0x20B3` (neither player
  loads `S`; only balanced `PSHS D`/`ADDD ,S++` touch `$20AF..$20B2`) and the
  `$9FFF` RAM / `$A000` I/O ceiling, fixing `song_limit = 0xA000` and
  `song_max = 0x4000` (v03) / `0x6F00` (v04). Both players now end `SONGDATA`
  with a zero-byte `SONGEND EQU *` / `IF SONGEND>$A000` / indented
  `FATAL_SONGDATA_OVERLAPS_IO` guard after the `INCLUDEBIN` block
  (`main.asm:941-944`, `main_pcm_loop.asm:1243-1246`) and still reassemble
  byte-identically. The generator now emits `PLAYER_V03` and `PLAYER_V04`.
- `tools/gen_player_catalog.py` (stdlib only) reads every manifest, verifies
  blob bytes/length/SHA-256, code-template SHA-256 and address geometry
  (`image_base + song_image_offset == song_base`,
  `song_base + song_max == song_limit`), and regenerates
  `core/src/player_catalog.rs`; `--check` prints a unified diff and exits 1 on
  drift. CI runs it next to `gen_profiles.py --check`, before the Rust
  toolchain step.
- The existing `Mc6809PlayerSpec` struct and `PLAYER_FX06` fields/values are
  unchanged. The generated catalog adds `PlayerProvenance` and
  `PLAYER_FX06_*` consts for SHA/length/provenance, song geometry, channels,
  effects, boot-stop, PCM and banking.
- `core/tests/player_catalog.rs` keeps its existing pins and adds guards:
  manifest SHA-256 matches the blob and code template, `song_max ==
  song_limit - song_base == MAX_SONG_BYTES`, and the metadata agrees with
  `VariantProfile`, `fx` and the player/mc6809 constants.
- Validation: `gen_player_catalog.py --check` OK;
  `cargo test -p olitracker-core --test player_catalog` 5/5;
  `cargo build --workspace --all-targets --locked` warning-free. The external
  `songs_conformance` cleanup has since landed (root 2 `e373477`/`c9f9458`,
  olitracker `30cef21`): `test_v06_synth.bin` is registered with
  `player none`, the manifest has five entries and `songs_conformance` is 3/3
  green.

## Catalog-driven export limits + popup (done)

- Serializer gates: `core::th3::export_v03`/`export_v04` (and thus
  `export`/`export_with_report`) refuse payloads over `spec_for_variant(..).song_max`
  (`0x4000` v03, `0x6F00` v04) with a `SongTooLarge`-style message naming the
  variant, decimal+hex limit and `$base..$end`, `limit $A000` window. fx06's
  `th3_v06::SONG_MAX = PLAYER_FX06.song_max` now derives its error window from
  the spec too. `th3::export_payload_len` is a bytes-free measurement helper for
  the UI capacity indicator. 0x05 has no spec and stays unlimited/named as before.
- Popup: catalog-backed rows add engine select (matching `PLAYER_SPECS`,
  preselected when single; 0x05 has none/legacy flow), editable filename default
  `<stem>_vXX_<engine>.bin` (engine changes only update an unedited field),
  live `payload / song_max` capacity text (`N / max bytes, P% used · F bytes
  free`; yellow >90%, red oversize) and a hard Export gate
  (`payload exceeds this engine's 0x....-byte limit`, greyed button; 0x05 row
  untouched). UI state only, never `.olt`/undo.
- Tests: `core/tests/export_limits.rs` (3; v03/v04 direct+dispatch limits,
  fx06 spec alias, 0x05 unlimited), popup unit tests (catalog select population,
  capacity format/palette, live gate by changing spec limit, filename tracking,
  headless render), app oversize export no-write. Gates green: workspace cargo
  (234 UI + core suites), `gen_player_catalog.py --check`, root 2
  `tests/run_tests.py`; docs `UI_SPEC.md`, `EXPORT_MATRIX.md`, `DECISIONS.md` 12/26.

## Authored 0x06 export target + export popup row (done)

- **Dispatch (Decision 27):** `th3::export` / `export_with_report` dispatch
  `Target::Th3V06` to `th3_v06::serialize_v06_unchecked` plus the shared
  `enforce_payload_window` (`PLAYER_FX06.song_max = 0x4F00`, `$3100..$7FFF`,
  `limit $8000`), so the oversize error has the same catalog shape as v03/v04
  (`TH3 0x06 song payload is N bytes; maximum is 20224 (0x4F00) ($3100..$7FFF,
  limit $8000)`). `enforce_payload_window` is `pub(crate)`; `serialize_v06`
  (public) wraps the unchecked core in that gate so direct and dispatched calls
  return the identical error; `export_payload_len` stays ungated (measurement
  only).
- **Imported 0x06 untouched:** `Song::th3_v06` / `v06_raw` stay verbatim and
  the serializer refuses them; the `RoundTrip::Unreproducible` reason and the
  UI report label were reworded ("imported 0x06 tables are kept verbatim and
  cannot be re-exported" / "Not re-exported: imported 0x06 tables are kept
  verbatim, so there is no re-export check."). The emulated preview path is
  unchanged (it goes through `th3::export`; `mc6809_player::
  serialize_song_payload` doc updated).
- **UI export popup:** `TARGETS` = 0x03, 0x04, 0x05, **0x06**; new
  `target_heading` renders `0x06 (experimental)`; 0x06 is a catalog row
  (engine `fx06`, default `<stem>_v06_fx06.bin`, live capacity, hard gate at
  `0x4F00`); 0x05 keeps its legacy row. New app test
  `export_writes_authored_v06_fx06_bin_without_touching_project`.
- **No format/fixture drift:** the 0x06 layout stays experimental (not frozen);
  0x03/0x04/0x05 bytes, committed `.bin` fixtures and `.olt` are untouched;
  `gen_v06_fixture.rs` stays independent of the serializer;
  `tools/players/fx06.json` already described the `0x4F00` window.
- **Gates:** `cargo test -p olitracker-core --locked` 272 passed / 0 failed /
  1 ignored (`songs_conformance` 3/3 — the external cleanup landed); UI 236
  passed / 0 failed / 1 ignored; `cargo build --workspace --all-targets
  --locked` warning-free; `gen_player_catalog.py --check` OK;
  `git diff --check` clean.
- **Docs:** `DECISIONS.md` 27 (+ errata on 18 and 21), `EXPORT_MATRIX.md`,
  `TH3_FORMAT.md` 0x06 status block, `UI_SPEC.md` (preview, export popup,
  import report), `PLAYER_TIMING.md`, `memory-bank/systemPatterns.md`,
  `progress.md`.

## Column-preserving select-all (done)

- New pure `SelectionRect::expanded_to_all_rows(rows)` stretches the selection
  vertically to `0..rows-1` while leaving `anchor.field`/`cursor.field`
  untouched, so the horizontal sub-column span and drag direction are
  preserved; repeated calls are idempotent.
- `OliTrackerApp::select_all` now applies it to `self.selection_rect()` instead
  of jumping to `(0,0)..=(last_row, last_field)`: a collapsed cursor selects
  all rows of its own column, a partial/multi-column selection expands only
  those columns, a full-row selection selects the whole grid, and a reversed
  Shift+Left drag keeps `anchor.field > cursor.field`.
- Edit -> Select All, the toolbar `Sel all` button and the pattern `Ctrl+A`
  binding all call `select_all`; keyboard/focus guards (`EditFocus::Pattern`,
  `wants_keyboard_input`, file browser) are unchanged.
- Tests: `app::tests` (one pure `SelectionRect` expansion test + six
  `select_all` app tests: single cursor, partial vertical column,
  note+instrument+volume subset, full-row whole grid, reversed horizontal drag,
  repeated Ctrl+A) and `windows::pattern::tests` (`Ctrl+A` key wiring plus
  Orders-focus guard). UI only: no `olitracker-core`, `.olt`, TH3 exporter,
  player catalog or timing change.
- Docs: `UI_SPEC.md` Keyboard (Move/cell selection), Clipboard, Edit menu and
  Cell selection sections; `memory-bank/progress.md` updated.

## Orders deep clone reuses per-channel free slots (done)

- **Model:** new `core::song::MAX_PATTERNS = 256` (the u8 order-cell / `.olt`
  `pattern_count` ceiling) and `Pattern::is_empty()`
  (`rows.iter().all(Row::is_empty)`). `Song::clone_pattern_into(ch, src)` now
  targets `Song::next_free_pattern_slot(ch, src)` — the lowest index in `ch`'s
  pool (`0..min(pool_len, 256)`) that no order references for `ch`, whose
  pattern is empty, and that is not `src`. The copy replaces that slot in place
  (no pool growth, other channels untouched). Only with no free slot does it
  append a rectangular slot (copy in `ch`, empty `Pattern::new(pattern_length)`
  elsewhere) while `idx < MAX_PATTERNS`; otherwise `None` with nothing modified.
  Out-of-range `ch`/`src` still `None`. Unreferenced non-empty patterns are
  never overwritten; `add_pattern` is unchanged.
- **UI:** `deep_clone_row` / `deep_clone_order` / `deep_clone_order_at_end`
  logic unchanged (a cell keeps its original index when the core returns
  `None`). `(00, 00, 00)` → `(01, 01, 01)` with pools `+1`;
  `orders (00, 00, 00) + (01, 00, 00)` deep-cloning order 0 → `(02, 01, 01)`;
  the `orders_app(&[[1, 0, 0], [0, 1, 0]])` toolbar case → `[2, 2, 1]`.
- **Tests:** four core `song::tests` (`..._appends_when_no_free_slot_exists`,
  `..._reuses_per_channel_free_slots`,
  `..._never_overwrites_unreferenced_non_empty_patterns`,
  `..._respects_the_256_pattern_ceiling`) and five UI `app::tests` (rewritten
  `deep_clone_order_creates_independent_patterns_per_channel`, new
  `..._reuses_empty_padding_without_growing_the_pools`,
  `..._uses_each_channels_next_free_slot`,
  `..._never_overwrites_unreferenced_non_empty_patterns`,
  `..._keeps_the_cell_at_the_256_pattern_ceiling`, updated toolbar right-click
  assertions).
- **Docs:** `UI_SPEC.md` Orders deep clone and milestone narrative; no
  `.olt`/TH3/exporter/timing/player/catalog change.

## Target-faithful keyboard audition (done)

- **Core:** `Song::first_wavetable_instrument_on_channel(ch)` (first wavetable
  instrument in play order, samples skipped) — `th3::scan_v05` now calls it
  (0x05 export bytes unchanged). `PreviewBank` owns a `[u32; 97]` PCM
  increment table (`canonical_pcm_increments()` = `freq::pcm_increment` for
  0..96, 0 at OFF; `with_tables`, `set_pcm_increments`, read-only
  `pcm_increment(note)` / `freq(note)`); `trigger_gated` steps samples with
  the bank's table instead of `freq::pcm_increment` directly.
- **UI:** pure `resolve_audition_for_target` → `AuditionResolution::{Play,
  Silent}`. `AuditionSource::Pattern` is target-faithful: 0x05 forces volume
  `15` and uses the fixed channel wavetable (falling back to the resolved
  instrument); a `Sample` instrument is **silent with a status hint** on
  targets without PCM (0x03/0x05: `0xNN has no PCM channel — sample instrument
  is not exported here`) and on channels 0/1 of 0x04/0x06 (`PCM samples only
  export on channel 3 (CH2) for 0x04/0x06`), and sounds normally on 0x04/0x06
  channel index 2. `AuditionSource::List` (lists, editors, instrument/sample
  Play buttons) stays target-unrestricted. `current_audition` is `None` on a
  silent resolution, `audition_status` shows `Audition: silent — …`. New
  `song_pcm_increments(song)` prefers `th3_v06.pcm_increments` (imported 0x06)
  else canonical; `ensure_audio` / `trigger_preview` push it into the bank.
  `set_target` calls `resync_preview_tables` (tick clock, freq table, PCM
  increments, release_all + clear `held_keys`).
- **Tests:** core `preview::tests` (`custom_pcm_increments_step_the_sample_voice`,
  `canonical_increments_match_freq_table_and_zero_pause`), `song::tests`
  (`first_wavetable_instrument_on_channel_follows_play_order`),
  `th3::tests::scan_v05_channel_instruments_match_the_song_helper`; UI
  `app::tests` (`target_audition_0x05_*`, `target_audition_0x03_*`,
  `target_audition_0x04_and_0x06_*`, `grid_sample_audition_*`,
  `set_target_resyncs_the_preview_bank_and_releases_held_voices`,
  `imported_0x06_sample_audition_uses_the_files_pcm_increments`).
- **Docs:** `docs/UI_SPEC.md` Keyboard audition (target fidelity),
  `docs/DECISIONS.md` Decision 21 addendum. No exporter byte, `.olt` field,
  `Timing` constant or `PLAYER_SPECS` change.
