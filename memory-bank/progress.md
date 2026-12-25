# Progress

## Done

- [x] Milestone 1: workspace skeleton, core model + DAC engine + TH3 0x03
      exporter, headless tests (render + structure), eframe UI skeleton,
      documentation (THOMSON_DAC, TH3_FORMAT), Cline rules + memory bank.
- [x] Project rename `thomtracker` -> `olitracker`: root folder, crates
      (`olitracker-core`, `olitracker-ui`), imports/usages, window title,
      README, docs, memory bank (committed on its own).
- [x] First `cargo build` / `cargo test -p olitracker-core` run and fixes:
      eframe pinned to 0.27 + API adaptation, transitive dependencies pinned in
      the newly committed `Cargo.lock` for rustc 1.75 / pre-edition-2024,
      `unused_assignments` warning removed from `core::th3::compress_pattern`.
      Result: build and 2 tests pass, warning-free.
- [x] Milestone 2: real-time preview.
      - `core::engine::Engine` refactored to own `Arc<Song>` (lifetime dropped)
        and gained `loop_playback` (wrap to order 0 instead of `finished`);
        `Engine::new(song, host_rate, loop_playback)`. New core test
        `engine_loops_at_song_end_only_when_flag_set`.
      - `ui` depends on `cpal 0.15.3`; Play/Stop in the transport bar start/stop
        a looping stream that owns the engine; mono written to all channels;
        f32/i16/u16 formats. `cargo build --workspace --all-targets` and 3 core
        tests green, warning-free. Audio not smoke-tested in CI (desktop only).
- [x] `docs/EXPORT_MATRIX.md`: authoritative variant → player → machine table
      (0x03/`main.asm`, 0x04/`main_pcm_loop.asm`, 0x05/`main_simple.asm`, all
      MO6/TO8), frozen-variant rule, CoCo = future variant ID. *(The matrix then
      said 0x06+; superseded — 0x06 is the experimental Thomson fx player, CoCo
      moves to 0x07+ — see the "variant 0x06 documented as experimental" entry
      below.)*
- [x] Stage B — timing diagnostics (player, TH3 layout and root 2 untouched):
      - `core::metronome`: ideal row clock on the CPU-cycle timebase with a
        fractional accumulator; boundaries land on `ideal_row_cycles` exactly,
        independent of the frozen `samples_per_row` and of the host rate.
        Tests: 60 s render at BPM 60/100/120/150/240 x host 44100/48000/96000,
        every boundary within 0.1 ms.
      - Effective-BPM diagnostic: `Timing::effective_bpm(_at)` +
        `th3::tempo_samples_per_row`; UI shows "player ≈ BPM" next to the song BPM.
      - `TempoMode { Legacy, Exact }` for `samples_per_row` only;
        Legacy stays the default and byte-identical (snapshot test vs
        committed `demo_v03.bin`); Exact is opt-in.
      - `tools/calibrate.py` + profile tuning fields `tick_tuning`/
        `overhead_tuning` (default 1.0, only affect diagnostic/Exact).
      - Demo player effective BPM @120: 0x03 ≈120.68, 0x04 ≈120.21, 0x05 ≈122.83;
        Exact ≈120.0 for all three.
      - `core/examples/export_demo_exact.rs` writes `demo_v03_exact.bin` (Exact
        tempo mode); identical to `demo_v03.bin` except the tempo-table
        `samples_per_row` bytes (test-guarded).
- [x] TH3 0x04 / 0x05 exporters (`core::th3::export_v04` / `export_v05`),
      byte-level tested (structure size, committed snapshots, Legacy/Exact
      tempo-table-only diff) in `core/tests/export_variants.rs`:
      - `core/examples/export_demo_variants.rs` -> `demo_v04_legacy.bin` (370 B),
        `demo_v04_exact.bin` (370 B), `demo_v05_legacy.bin` (821 B),
        `demo_v05_exact.bin` (821 B); same note content as `demo_v03.bin`, 0x04
        keeps ch2 silent (`usedSamples = 0`).
      - 0x04: 15-byte header, `(note, sample|0x80, vol, repeat)` ch2 records, PCM
        increment table, volume table, sample dir/data. 0x05: 12-byte header,
        2-byte records, exactly `3*256` fixed wavetables, no volume table.
      - Frozen `spr` @120: 0x04 622/623, 0x05 938/960 (Legacy/Exact); 0x03 unchanged.
      - `th3::tempo_samples_per_row` is now variant-aware (0x03/0x04/0x05).
      - 0x04 PCM fixture: `core/examples/export_demo_v04_pcm.rs` ->
        `demo_v04_pcm_legacy.bin` / `demo_v04_pcm_exact.bin` (444 B); channel 2
        plays a 64-byte deterministic decaying tone (a PCM `Sample`)
        with sample dir (offset 0, len 64, loop `0xFFFF`) + data block, guarding
        the PCM path (`export_v04_pcm` tests: structure + exact sample bytes,
        snapshots, tempo-only diff).
- [x] UI plan docs (steps 1-2): `docs/DECISIONS.md` (17 decisions, corrected) +
      `docs/UI_SPEC.md` (one section per window). Option-based cells (no Cell
      rewrite, no `*_set` flags), source-resolution wavetables + `quantize_wavetable`,
      samples keep `source: Option<SourcePcm>` authoritative, `.olt` std-only text,
      WAV import std-only, derived `TargetProfile`.
- [x] `core::song`: additive `TargetProfile` + `Target::profile()` and effect ID
      consts (`EFFECT_BREAK = 0x0D`, `EFFECT_BPM = 0xF0`); 2 unit tests. No byte
      change (snapshot tests green, 33 core tests).
- [x] `core::song` split-model (step 3): `InstrumentData` replaced by three flat
      `Song` lists — `instruments`, `wavetables` (`Wavetable { name, data }`) and
      `samples` (`Sample { name, data, loop_start }`). `Instrument` now holds
      `name` + `source: InstrumentSource` (`Wavetable(usize) | Sample(usize)`) +
      a fixed default `volume` (editor-only, never gates cell volume). Exporters
      keep one wavetable block per used instrument and resolve the reference
      (`Song::wavetable_of`/`sample_of`); the engine resolves via the same helpers
      (`channel_amplitude`, `ch2_is_pcm`). Builders migrated mechanically. New lib
      test `new_song_wires_instrument_to_wavetable`. No `.bin`/snapshot change
      (34 core tests, warning-free). Commits `f0b2f87` (core src) + `0b001a9`
      (examples/tests builders).
- [x] `core::song` variable-wavetable + quantize (step 4): `Wavetable { name,
      width, height, points }` with a validating `Wavetable::new` (rejects
      `len != width` / point > height) and `Wavetable::standard` (256 x 21).
      `quantize_wavetable(&wavetable, &profile) -> [u8; 256]` resamples width
      (nearest-neighbour) and rescales height (round-half-up) to the target max,
      identity for `256 x 21`. Exporters (0x03/0x04/0x05) and the engine preview
      both use it; the engine caches a pre-quantized `Vec<[u8;256]>`. 4 new lib
      tests. No `.bin`/snapshot change (38 tests, warning-free). Commits
      `71e4f3b` (core src) + `4b834b5` (builders) + `bfa14da` (docs).
- [x] `core::song` sample source + quantize (step 5): `Sample { name, data,
      source: Option<SourcePcm>, loop_start }` with a new std-only `SourcePcm {
      rate_hz: u32, samples: Vec<i16> }` (full-resolution mono from WAV import).
      When `source` is `Some` it is authoritative and `data` is a derived cache;
      `None` (legacy/demo) keeps `data` authoritative and exported unchanged.
      `quantize_sample(&SourcePcm, &TargetProfile, target_rate) -> Vec<u8>`
      resamples the rate (nearest-neighbour, `out_len = len*target_rate/rate_hz`)
      and normalizes signed i16 → `0..=max` (round-half-up; silence → `round(max/2)`
      = 11/21, 16/31). `resolved_sample_data(...) -> Cow<[u8]>` is the single
      resolver used by both the 0x04 exporter and the engine preview at the same
      `target_rate = Timing::pcm_tick_rate()` (5000 Hz for 0x04), so preview ==
      export. The engine caches a per-index `Vec<Vec<u8>>`. 6 new lib tests + new
      `tests/sample_source.rs` (3). No `.bin`/snapshot change (47 tests,
      warning-free).

- [x] `core::song` effect columns (step 6): `Row` gains
      `effects: Vec<Option<Effect>>` (one slot per effect column; `Effect { kind,
      param }`) replacing the old `effect`/`effect_value` pair; `Row` is no longer
      `Copy` (uses `.cloned()` at read sites). `Song.effect_columns` (default 1,
      min 1) with `Song::set_effect_columns` (resize, returns dropped count) and
      `Song::effects_lost_if_reduced_to` (pure pre-check). Exporters/engine read
      only column 0 (`Row::primary_effect()`). New `th3::export_with_report` +
      `ExportReport { ignored_extra_columns, ignored_unsupported }` (advisory; extra
      columns counted, never applied); `export()` returns the same bytes. New lib
      tests (effect slots; columns grow/shrink + loss count) + `tests/effects.rs`
      (4). DECISIONS #3/#4 + UI_SPEC updated. No `.bin`/snapshot change (53 tests,
      warning-free).

- [x] Song save/load (`.olt` text, std-only in `core`; step 7): new `core::save`
      (`VERSION = 1`, magic `olitracker`, fixed-order sections `[song]`,
      `[wavetable]`, `[sample]`, `[instrument]`, `[orders]`, `[pattern ch idx]`)
      with `save_to_string` / `load_from_str` / `save_to_file` / `load_from_file`.
      `SaveError { line, message }` carries 1-based line numbers and never panics
      on user input. Unknown keys/sections ignored; a newer version is rejected.
      Notes use musical names on the existing model (`C-3 = 36 = freq::REF_NOTE`,
      `OFF = 96`, model `C-0`..`B-7`); a fully empty cell is `...`, partial-cell
      empties are `---` / `..` / `....`; bytes are upper-case hex. `Song` gained
      `author` + `rows_per_beat` (initialized in `Song::new`, builders updated).
      `SAVE` stores the whole project; `EXPORT` unchanged. New `tests/save.rs`
      (11): full round-trip, `save∘load∘save` stability, tempo-mode spellings,
      bad magic / newer version / bad note / bad instrument index / bad order
      index / truncated file (each with a line number), unknown keys ignored, and
      export-equality for the demo songs (v03/v04/v05 x Legacy/Exact + PCM v04).
      DECISIONS #16 + UI_SPEC note range updated. No `.bin`/snapshot change (64
      core tests, warning-free).
- [x] `.olt` numeric-convention clarification (no export change): every index
      the editor shows is upper-case hex. Converted `[instrument] volume` +
      `source` index, `[orders]` values and `[pattern ch idx]` indices from
      decimal to hex (cells/effects were already hex; identical text for values
      < 10). Decimal scalars/data documented: bpm, rows_per_beat,
      pattern_length, effect_columns, channels, wavetable width/height/points,
      sample loop_start/rate_hz/data/source lists. Volume is 4-bit ($0..$F);
      DECISIONS #16 adds a Furnace `$00..$FF -> (v >> 4)` importer note. New
      tests `instrument_and_cell_bytes_are_hex_and_round_trip`,
      `order_values_and_pattern_indices_are_hex_and_round_trip`,
      `instrument_source_indices_are_hex_and_round_trip`. No `.bin`/snapshot
      change (67 core tests, warning-free).
- [x] UI step 8a: split `ui/src/main.rs` into `app.rs` + `windows/` and add the
      top menu (no new editing features). `app::OliTrackerApp` owns the song, a
      placeholder `Selection`/`UndoStack`, the cpal `stream`/`audio_error`, and
      the window-visibility flags; `update` builds a fixed Furnace-like layout
      (top menu + transport top panel, left orders/lists, right editors, central
      pattern, bottom status) with no docking. Transport moved verbatim into
      `windows/speed.rs`. File menu: New/Open/Save/Save As/Export/Quit; Edit
      (Undo/Redo disabled), Settings (disabled), Window (show/hide each window +
      reset), Help (About). Open/Save use `core::save` + `std::fs`; Save is
      atomic (temp file in the same dir + rename). No file-dialog dependency:
      Open/Save As use a path text field in a modal `egui::Window`. Placeholders:
      orders/pattern/lists/instrument/wavetable/sample editors + export popup.
      Core/engine/player/TH3/root 2 untouched; no `.bin` change; workspace builds
      warning-free.
- [x] UI step 8b: editable Pattern + Orders windows (no new dependencies).
      - Pattern window: real grid (rows × channels from the target profile) with
        note / instrument / volume / effect columns; notes shown as `C-3`/`OFF`,
        hex bytes for the rest, `...` empty marker. Columns the `TargetProfile`
        does not support are greyed but never cleared. Cursor by arrows / Tab /
        Shift-Tab / mouse; beat rows (every `rows_per_beat`) and the playing row
        highlighted. Piano entry (two tracker rows, `[` `]` octave), hex entry for
        ins/vol/effect (nibble-shift like Furnace), `` ` `` = OFF, Delete clears.
        Block selection (Shift+arrows) with Ctrl+C/X/V/A and Copy/Cut/Paste/Clear
        toolbar + Edit menu. Every cell write snapshots the song first.
      - Orders window: editable grid (one column per channel, hex index); add /
        duplicate / remove order, create a new pattern (appended to every channel,
        keeps lists rectangular), edit a pattern index (clamped to existing).
        Clicking an order shows it in the pattern window.
      - Undo/redo wired: snapshot stack (bounded to 200); Ctrl+Z / Ctrl+Y (+
        Ctrl+Shift+Z) and the Edit menu. Pattern-length control in the transport
        now does a real resize (`Song::set_pattern_length`) preserving data and
        reporting rows dropped on shrink.
      - Core additions (small, tested, no `.bin`/snapshot change): `Row::is_empty`,
        `Song::{order_pattern, row, row_mut, set_pattern_length, add_pattern}`, and
        a read-only `Engine::position()` (+ playhead atomic shared by the audio
        callback) so the editor can highlight the sounding row. Workspace builds
        warning-free; core + UI tests green; player/TH3/timing/root 2 untouched.
- [x] UI step 8b-fix (small commits): editable-window polish, no new deps.
      - Repaint while playing (`request_repaint_after(16 ms)`) so the playhead
        animates smoothly; no repaint when stopped.
      - Pattern-length resize fixed: the transport `DragValue` now edits a deferred
        buffer (`pattern_len_edit`) and commits once on drag-release / focus-loss
        (`OliTrackerApp::commit_pattern_length`), so intermediate values typed on
        the way to the final number never truncate rows. Two core regression tests
        (`set_pattern_length_grow_then_shrink_back_keeps_all_data`,
        `set_pattern_length_intermediate_shrink_destroys_tail`) + an app-level
        commit/undo test pin the semantics.
      - Note keys: upper row (`Q2W3ER5T6Y7UI`) is one octave above the lower row
        (`ZSXDCVGBHNJM`); default base octave 3 (`Z`=C-3, `Q`=C-4). Pure
        `windows::note_semitone` + `OliTrackerApp::note_for_semitone` unit-tested.
      - Numpad `/` down / `*` up for octave (egui 0.27 has no numpad key variants:
        handled via `Event::Text` + `Key::Slash`); `[`/`]` secondary. Octave shown
        in the toolbar.
      - Tab writes `OFF` (replaces backtick), consumed so egui does not move focus;
        Shift+Tab unassigned; column nav is Left/Right only.
      - Enter toggles playback (Play-from-start / Stop), consumed; Esc unassigned.
      - Space toggles Edit mode: OFF => note/hex/OFF/Delete keys do not write (the
        cursor still moves); toolbar shows `EDIT ON`/`OFF` with a colour change.
        Gating unit-tested (`edit_mode_off_blocks_note_and_hex_writes`).
      - Clipboard shortcuts read `Event::Copy`/`Cut`/`Paste` (not key events) and do
        the same as the toolbar / Edit menu; skipped while a text field has focus.
      - Playing-order highlight in Orders + follow in Pattern (default on, toolbar
        toggle) + per-channel pattern index in the Pattern header.
      - Workspace builds warning-free; 90 tests pass; no `Cargo.toml`/`lock` change;
        no `.bin`/snapshot change; player/TH3/timing/root 2 untouched.
- [x] UI step 8c (no new dependencies): richer editing across the windows.
      - Note entry stamps the selected instrument + its default volume when the cell
        volume is empty (decision 1, editor-only; `note_entry_writes_instrument_and_default_volume`).
      - Play from cursor / play from order start: new `Engine::with_start(song, rate,
        loop, order, row)` (clamps into range, no scan-back; `new` delegates to it).
        Transport gained **Play here** / **Play order**
        (`start_playback` -> `start_playback_at(order,row)`);
        `with_start_begins_at_requested_position_and_clamps`.
      - Insert/delete row in the Pattern window (`+row`/`-row`): `Song::insert_row` /
        `delete_row` shift every channel's rows at the shown order and keep the
        global length, reporting dropped/removed non-empty rows
        (`insert_and_delete_row_shift_across_channels_keeping_length`).
      - Lists are editable: add/duplicate/delete/rename (hex ids). Deleting a
        referenced item opens a confirmation listing its users; confirm reindexes
        (`Song::{users_of_wavetable, users_of_sample, cell_count_using_instrument,
        remove_instrument, remove_wavetable, remove_sample}`), tested in core and at
        the app level (`delete_referenced_wavetable_requires_confirmation`).
      - Instrument editor: rename, source type (wavetable/sample) + index, default
        volume `0..=$F`, and a waveform preview of the resolved source + the cursor
        note (audible audition is still a placeholder).
      - Export popup: one row per TH3 target with size + `ExportReport` warnings, a
        tempo-mode selector (applied to a clone), used wavetable/sample counts, and
        an Export button that writes `<project>_vXX.bin` next to the project using
        the same atomic writer as Save (`atomic_write_bytes`);
        `export_writes_bin_without_touching_project`.
      - Effect-column count control (`fx cols`): grow applies immediately; a lossy
        shrink is confirmed via `Song::effects_lost_if_reduced_to`
        (`request_effect_columns_confirms_only_when_data_would_be_lost`).
      - Focus addendum: clicking anywhere in the Pattern/Orders grid surrenders egui
        focus (so shortcuts resume after editing BPM/pattern length), and Enter/Esc
        inside the BPM/pattern-length fields drops focus; gating is the pure
        `should_blur_on_key` (`blur_on_key_gating`).
      - Committed per item (`4f57155`, `fe382ae`, `2dbf31a`, `da2c84f`, `86856c8`,
        `293d978`, `658120f`, `899eefa`). Workspace builds warning-free; no
        `Cargo.toml`/`lock` change; no `.bin`/snapshot change; player/TH3/timing/
        root 2 untouched.
- [x] UI step 8d (no new dependencies, committed per item `6371f1d`, `1ef8850`,
      `ee998aa`): audition-source readout, full wavetable editor, list reordering.
      - **Audition source**: `AuditionSource { Pattern, List }` + app
        `audition_source` (default `Pattern`); pattern-grid click -> `Pattern`,
        instrument-list / instrument-editor click -> `List`. Pure
        `resolve_audition_instrument` / `resolve_audition_volume`;
        `current_audition()` / `audition_status()` drive a right-aligned status-bar
        label. No audio played yet (needs a second stream).
      - **Wavetable editor** (from placeholder): name, Width/Height (clamped
        4096x1024, `resample_points` keeps the shape on resize), interpolated
        freehand draw, Steps/Lines, Dec/Hex row, presets (sine/saw/square+duty/
        triangle/noise/clear via `preset_points`), quantized preview; one undo
        snapshot per stroke/preset/resize/rename. 10 new tests (`resample_points`,
        `preset_points`). Conventions: `0..=21`; sine centred at 11; saw ramps
        `t=i/width` (last step 19, no wrap duplicate).
      - **List reordering**: `Song::swap_wavetables` / `swap_samples` /
        `swap_instruments` (+ `swap_index`) remap instrument sources and pattern
        cells; app `move_*_{up,down}`; `↑`/`↓` toolbar buttons. Tests for source +
        pattern-cell remap and no-op/out-of-range.
      - Each commit builds + tests green in isolation (git worktrees); core 30 +
        UI 35 unit tests and the core integration suites pass, warning-free; no
        `.bin`/snapshot/Cargo change; player/TH3/timing/root 2 untouched.

- [x] UI step 8e — audible polyphonic keyboard audition (max 3 voices), no new
      dependencies (commits `446b128`, `f77a1fe`, `52c37ae`).
      - **One persistent stream.** `ui/src/audio.rs` (new) owns
        `AudioShared { engine: Option<Engine>, voices: PreviewBank, host_rate,
        tick_cycles }` behind a single `Mutex`, shared with the callback through
        an `Arc`; `build_stream::<T>` (f32/i16/u16) takes it with `try_lock`
        once per buffer (never blocks, never allocates; contention repeats the
        last sample) and sums song + preview voices on the same 6-bit budget,
        clipped to `0..=63`. The playhead atomic is published from here.
      - `ensure_audio()` builds the stream lazily on the first Play *or* note
        key and keeps it alive; `start_playback_at` installs a fresh `Engine` and
        silences the preview voices, `stop_playback` drops only the engine.
        `app.playing` (not `stream.is_some()`) drives the repaint loop and the
        transport's "playing" label.
      - **No DC offset when idle:** `AudioShared::is_silent()` (no engine, no
        active voice) makes the callback write true silence `0.0` instead of
        `dac_to_sample(0) = -1.0` (the DAC bottom rail), which matters now that
        the stream is open all the time. Everything that sounds still uses the
        frozen mapping.
      - **Preview == export bytes:** `voice_data_for()` resolves the instrument
        through `quantize_wavetable` / `resolved_sample_data` at
        `Timing::for_target(..).pcm_tick_rate()`, the same path the exporters use.
        `preview_note_on` / `preview_note_off` are slot-matched to the held key;
        `preview_play_note` gates ~0.5 s; `handle_audition_keys` maps note keys
        (EDIT ON and OFF, key repeats ignored, events left unconsumed so note
        entry still writes them, any window, blocked while a text field/dialog
        has the keyboard) and silences held notes on focus loss. New/replaced
        song and Play both silence the preview. The voice tick clock follows
        `tick_cycles_for(false)` and the increment table `engine::freq_table(target)`.
      - **Instrument editor:** a "Play note (C-4)" button auditions the selected
        instrument at the cursor note, gated so it stops by itself (a click has
        no key-up); the "audible audition not implemented yet" note is gone.
      - Tests: core `max_voices_matches_every_target_channel_count`,
        `wavetable_period_matches_the_freq_table`,
        `gated_voice_lasts_its_tick_budget_at_the_host_rate`; UI
        `mixer_sums_song_and_preview_inside_the_dac_range`,
        `preview_sounds_with_the_transport_stopped`,
        `idle_stream_is_true_silence`, `playhead_is_idle_while_stopped`, the four
        audition `voice_data_for`/resolver tests, plus the `--ignored`
        `audio_device_renders_the_preview` hardware test.
      - Hardware check (monitor capture of the device, `parec`): three gated
        voices on notes 36/40/43 gave a single 360 ms burst whose peaks are
        exactly 130/165/200 Hz (+ 3rd harmonics at 395/500/595), i.e. the C/E/G
        chord in tune with the demo's `freq_table`, and the stream returns to
        exact zeros at rest — no DC. 141 tests green, warning-free; no `.bin`,
        snapshot, `Cargo.toml`/`Cargo.lock` change; player/TH3/timing/root 2
        untouched.

- [x] UI step 8f — real sample editor + std-only WAV import (milestone 5).
      - **Item 1, WAV reader** (`core/src/wav.rs`, commit `0522928`): `to_wav_mono16`
        / `write_wav_mono16` split, `WavPcm { rate_hz, channels, bits, samples }`,
        `WavError` (9 variants + `Display`) and `parse_wav` — PCM 8/16/24-bit, mono
        or stereo (averaged down to mono), unknown chunks skipped including the RIFF
        pad byte, clamped sizes, no external crate. 9 tests.
      - **Item 2, edit ops + source model** (commit `33060fb`): `core/src/sample_edit.rs`
        (pure `Selection`, `target_range`, `trim`, `cut`, `reverse`, `normalize`,
        `gain`, `remove_dc`, `fade_in/out`, `silence`, `div_round` half-away-from-zero,
        `clamp_range`) + `Sample::ensure_source` / `Sample::refresh_cache` /
        `dequantize_levels` (revised to `round(n*65535/max)-32768`, the exact inverse
        of `quantize_sample`) and `sample_size_warning` vs `MAX_SAMPLE_LEN`. 13 tests.
      - **Item 1 (UI), import** (commit `43f59f8`): `PathDialogKind::ImportWav`,
        `import_wav_dialog`, `import_wav` (one undo snapshot, selects the new sample,
        status with rate/length + size warning), File → Import WAV… and a `wav`
        button in the Samples list. 3 tests with synthetic temp WAVs.
      - **Item 2 (UI), editor** (commit `42ad85d`): `windows/sample_editor.rs` is a
        real editor now — name row, read-only source/DAC/loop metadata + oversize
        warning, transport row (Play note C-4, loop checkbox + clamped start), view
        row (steps/lines, zoom ±, fit, scroll), a source plot with drag selection
        beside the quantized preview (`resolved_sample_data`, same bytes as the
        exporter/preview), and the nine operations; min/max envelope when zoomed
        out, Steps/Lines trace when zoomed in. App side: `SampleOp` (+`label`,
        `resizes`), view state, `sample_target_rate`, `apply_sample_op`,
        `set_sample_loop_start`, `preview_sample_play_note` (shared preview voices,
        ~0.5 s gate, volume of the first instrument using the sample). 11 new tests,
        including "editing a legacy sample keeps the exported bytes".
      - **Item 3** (commit `63262a2`): the oversize warning also shows in the
        instrument editor (under the sample waveform, with rate) and in the export
        popup (one line per oversized sample actually used by a cell of a target
        with a PCM channel).
      - 179 tests green (1 hardware test ignored), warning-free; no `.bin`, snapshot,
        `Cargo.toml`/`Cargo.lock` change; player/TH3/timing/root 2 untouched.
        `docs/UI_SPEC.md` updated (sample editor, WAV import, export popup,
        instrument editor, code layout).
      - **Bug fix after 7e5ce60 — the volume column wrote nothing.** Root cause was
        **not** key routing (already fixed there) but `app::enter_hex`: the volume
        arm accumulated like a byte field, `((cur << 4) | digit).min(15)`. Since
        `Row::volume` is a **single nibble** (`0..=15`) and typing a note stamps the
        instrument's default volume (15), every later keystroke became `>= 16` and
        the clamp turned it back into `15` — the cell stayed at 15, so the column
        looked dead (pressing `5` and `0` both left `Some(15)`). Reproduced with a
        real frame sequence, fixed by making a volume keystroke **set** the nibble
        (`row.volume = Some(digit)`); instrument and effect fields keep the
        nibble-shift. Also: `eframe::Frame` is not constructible outside eframe, so
        the `update` body moved to `OliTrackerApp::frame(&mut self, ctx)` (update
        just forwards) — that is what the new tests drive, in the real order
        (`handle_audition_keys` -> global keys -> panels/editors -> pattern window ->
        `handle_input`). 4 new tests (empty cell, note-then-volume, note without
        instrument, instrument byte still shifts) + `volume_entry_sets_one_nibble`
        replacing `volume_entry_clamps_to_15`. Answers to the four questions: (a) no
        earlier code consumed the digit, (b) **this** was the cause, (c) the logical
        column matches the drawn one (both use `fields_per_channel`/`field_kind`),
        (d) `wants_keyboard_input()` was false. 198 tests green (1 ignored
        hardware test), warning-free; no `.bin`, snapshot, player/TH3/timing or
        Cargo change. `docs/UI_SPEC.md` states the single-nibble volume rule.
      - **Small fix after 8f — hex entry vs note keys / audition.** The cursor
        column now decides the key map **before** the note-key table: new pure
        `windows::pattern::key_target(column, key, edit_mode) -> Note | Hex | None`
        (`Note` only on the note column, in both edit modes; `Hex` only on
        instrument/volume/effect columns with EDIT ON, `None` with EDIT OFF ⇒ no
        write and no audition). `handle_input` consumes digits through the new
        `windows::take_hex_if` + `windows::hex_digit`, so the nine shared keys
        `C D E B 2 3 5 6 7` are digits there and never notes. The keyboard audition
        is gated by `OliTrackerApp::key_auditions` (same `key_target`): silent when
        the pattern grid owns the keys and the cursor is off the note column; the
        lists and the instrument/wavetable/sample editors (`audition_source ==
        List`), Orders and a hidden pattern window keep auditioning, and a key-up
        always releases its own voice. +15 tests (7 `key_target`/key-map, 6
        input-level through `egui::Context::run`, 2 `key_auditions`). 194 tests
        green (1 ignored hardware test), warning-free; player/TH3/timing, `.bin`,
        snapshots and the Cargo files untouched.
- [x] UI step 8g — left-column rework + tabbed right editor panel (**layout
      only, no model/song/TH3/timing change**; no new dependencies, eframe 0.27,
      rustc 1.75, Cargo files untouched, no `.bin`/snapshot change).
      - **Left column** = one `SidePanel::left` (resizable, default 230 px,
        `width_range 180..=460`): Orders on top in a **nested resizable
        `TopBottomPanel`** (the separator between the two areas is its drag
        handle) and the tabbed lists below. Minimum heights in **rows**
        (`ORDERS_MIN_ROWS`/`LISTS_MIN_ROWS` = 8) converted with the real monospace
        row height (`windows::text_row_height`) plus a documented chrome
        estimate; both areas scroll with `ScrollArea::vertical()
        .auto_shrink([false; 2])`. On a short window the Orders area gives way
        until its own minimum.
      - **Follow**: `windows::orders::ensure_visible` (pure, 6 tests) decides the
        new top row; `OliTrackerApp::orders_top_row` remembers where the grid is
        so a user scroll is only overridden while the playing order is off screen
        (target lands on the last visible row, clamped to `total - visible`).
      - **Lists tabs**: Instruments / Wavetables / Samples, each with its own
        toolbar (`+ dup del ↑ ↓`, `wav` in Samples), the selected item's `name:`
        field and a scrolling list. Clicking an entry selects it, sets the
        audition source to `List` and shows the matching editor tab.
      - **Right column** = one `SidePanel::right` (resizable, default 340 px,
        `width_range 300..=720`) with a single tabbed panel: Instrument /
        Wavetable / Sample, the three existing editors unchanged (content only
        moved into tabs, scroll area `auto_shrink([false; 2])`).
      - **Linked tabs**: `windows::tabs::TabState` (`list`, `editor`, `link`)
        with `select_list`/`select_editor`/`set_link`, pure + 7 tests; the
        `☑ link tabs` toggle (right tab bar, default ON) and both tab selections
        are UI state only — never in the `.olt` file. Turning the link on syncs
        the editors to the shown list.
      - **Menu**: the Window menu became **View** with column toggles (`Left
        column (orders + lists)`, `Editors (instrument/wavetable/sample)`,
        `Pattern`, `Speed / transport`, `Export`, `Reset layout`).
        `WindowVisibility` dropped `orders`, `lists`, `instrument_editor`,
        `wavetable_editor`, `sample_editor` and gained `left`, `editors`. Nothing
        was removed functionally: the five old standalone windows are now the
        Orders split, the lists tabs and the editor tabs.
      - **Audition source** rules unchanged; the wavetable editor gained the same
        "click in the editor ⇒ `List`" region check the instrument/sample editors
        already had (tabs do not change the rule).
      - New modules `windows/columns.rs` + `windows/tabs.rs`; `windows/lists.rs`
        and `windows/orders.rs` rewritten around them. 15 new tests (7 tabs, 6
        `ensure_visible`, 2 headless column smoke tests); 213 workspace tests
        green (1 ignored hardware test), build warning-free; `tools/calibrate.py`
        unchanged.
- [x] UI step 8h — internal file browser dialog (**no new dependencies**; eframe
      0.27, rustc 1.75, Cargo files untouched, no `.bin`/snapshot change;
      player/TH3/timing/root 2 untouched).
      - Replaces the three "type the whole path" text prompts (Open `.olt`, Save
        As `.olt`, Import WAV) with one reusable `egui::Window`: modes *Open file*
        / *Save file* / *Choose folder*, kinds `.olt` / `.wav` / `.bin`.
      - Layout: small editable `path:` row (Enter = jump: a directory is entered,
        a file is selected in its own folder), `Up`, `⟳` reload, `hidden` /
        `all files` toggles plus the active filter, the scrolling entry list
        (directories first with a trailing `/`, then files, case-insensitive
        sort) and the error line + confirm/Cancel buttons. Click selects (Save
        also prefills `name:`), double click opens a directory or confirms a
        file, Enter confirms, Escape cancels; Save asks **Overwrite?** once. The
        resolved target path is printed on the button row.
      - The last directory is remembered **per kind**
        (`OliTrackerApp::browser_dirs`, indexed by `FileKind::slot`) — UI state
        only: never in the `.olt`, never undoable. A directory that disappeared
        falls back to the project folder, then to the working directory.
      - Export popup gained a `folder:` row (`Change…` opens the browser in
        folder mode, `reset` restores the project folder) feeding
        `export_dir_and_stem`; the exported file names and bytes are unchanged.
      - Keyboard gating unchanged: `browser.is_some()` replaces `dialog.is_some()`
        in `handle_audition_keys`, `pattern_captures_tab`, the transport keys and
        `windows::pattern`/`windows::orders::handle_input`; closing the dialog
        calls `surrender_focus`.
      - Pure part in `ui/src/fs_browse.rs` (std-only, no egui): `FileKind`/`Mode`,
        `list_dir` (filter + sort + `show_all`), `is_hidden`/`has_extension`,
        `sort_entries`, `parent`/`join`, `initial_dir`, `save_name`; the state
        machine (`set_dir`/`enter`/`up`/`jump`/`confirm_path`) lives in
        `windows/file_browser.rs` and is unit-tested without egui. 19 new tests
        (8 `fs_browse`; 6 `file_browser`, one of them a headless one-pass render
        per mode; 5 app-level: remembered dir, open, failure, export folder) with
        the old path-dialog test replaced: 213 -> 231 workspace tests green (1
        ignored hardware test), build warning-free; `tools/calibrate.py`
        unchanged.

- [x] TH3 `.bin` importer (read-only, **no new dependencies**, `core` stays
      headless/std-only; player/TH3 layouts/timing/root 2 untouched).
      - New `core/src/import_th3.rs` (std-only, exported from `lib.rs`): decodes
        the three frozen variants (0x03/0x04/0x05) back into a `Song` — target,
        BPM (tempo-table inversion), orders, pattern data (`playLength`/`repeat`
        expanded into rows, plus a break where an order is shorter than the
        pattern), `pattern_length` = longest play length, used-note/volume
        tables, wavetables (per instrument on 0x03/0x04, per channel on 0x05),
        PCM samples with loop points (0x04) and tempo changes as `0xF0` effects.
        `rows_per_beat` = 4 and `tempo_mode` = `Legacy` always: the format's own
        clock, so the frozen `samples_per_row` integers are reproduced.
      - Tempo inversion is a **bisection over BPM** through
        `Timing::samples_per_row_mode` (non-increasing in BPM in both modes):
        `Legacy` first, `Exact` as a fallback, `nearest_bpm` as the last resort —
        every fallback pushes a warning. No 65535-entry table is allocated
        (`bpm_for_spr` / `nearest_bpm` take `&Timing` + `TempoMode`).
      - Empty tables are respected: `volume()` returns `None` on an empty volume
        list and `instrument()` on `wave_count + sample_count == 0` (the exporter
        writes a running index 0 there), so a normal export raises no spurious
        warning.
      - Self-check: the importer re-exports the imported song and compares it
        byte for byte (`RoundTrip::Identical` / `Diff { offset, field, in_file,
        reexport }` / `Unreproducible`). `ImportReport` carries the header counts
        (`Summary`), the warnings and the round-trip result; `text()` renders it
        for the UI. Truncated/corrupt input is rejected or imported with
        warnings, never panics.
      - `core/tests/import_th3.rs` — 11 tests: the four Legacy fixtures (345 /
        370 / 444 / 821 B) round trip byte-identically; the four `Exact`
        snapshots re-export to the matching Legacy file and differ **only** inside
        the tempo table (`header_len..header_len + 4*tempo_events`); every
        truncation prefix of `demo_v03.bin` and random byte flips never panic;
        plus synthetic multi-order / shorter-order (break) / `0xF0` tempo change /
        looped PCM / 0x05 per-channel wavetables / pattern shrinking / file-name
        derivation / report text.
      - UI: File → **Import `.bin`…** (`OliTrackerApp::import_bin_dialog` →
        `FileKind::Bin` in `Open` mode, new browser title "Import TH3 .bin") →
        `import_bin(path)` replaces the song exactly like File → Open, clears
        `path` (an imported song is not a `.olt` yet), resets undo/selection and
        opens the **report window** (`windows::menu::import_report`: green
        "byte-identical" or amber first-diff line, then the monospace report;
        `app.import_report` is UI state only, never in the undo stack). A
        rejected file surfaces the importer's message in the browser and leaves
        the project untouched.
      - 14 new tests (11 core + 3 UI: dialog kind/mode, import through
        `apply_browser_choice` with an identical self-check + re-export,
        rejection): 231 -> 245 workspace tests green (1 ignored hardware test),
        build warning-free; `tools/calibrate.py` unchanged (775/622/938 @120).
        `docs/UI_SPEC.md` gained the "TH3 `.bin` import" section and the File
        menu line.



- [x] Legacy volume-table normalization on import (option (c); no schema, `.olt`
      or exporter change; player / TH3 layouts / timing untouched).
      - `import_th3::assign_volume_levels` maps every stored 22-byte block to a
        canonical `VOLUME_TABLE` row: exact matches are assigned first, then each
        remaining block takes the **nearest still-free** level (L1 distance, ties
        to the lower level). The assignment stays injective, so two distinct
        blocks never collapse onto one level and the cells that referenced them
        stay distinct in the song (the old loop mapped both to the same level).
      - Re-export always writes `VOLUME_TABLE` rows, so legacy curves are
        intentionally normalized. Warnings reworded: "matches no reference level
        exactly; mapped to the nearest level N and the volume table is normalized
        on export", plus a collision line "would otherwise share level N …
        imported as level M to keep the cells distinct".
      - `RoundTrip` gained a `Normalized { bytes, blocks }` variant (and
        `is_normalized()`): the self-check classifies differences, treats those
        confined to the volume-table region as an intentional normalization info
        line, and flags `Diff` at the first offset **outside** the volume table
        only for differences elsewhere. UI report header + status are tri-state
        (identical / normalized / differs).
      - `core/tests/import_th3.rs` — 2 new tests (13 total): a legacy curve nearest
        to level 10 re-exports to the canonical row and is reported
        `Normalized { blocks: 1, bytes: 5 }`; two blocks that both match level 10
        stay distinct (the second takes the nearest free level 11) with the
        collision warning and a `Normalized` self-check. Workspace tests green
        (1 ignored hardware test), build warning-free; `tools/calibrate.py`
        unchanged (775/622/938 @120). `docs/UI_SPEC.md` updated.

- [x] Sticky volumes on import (no schema/exporter/player change): the importer no
      longer writes a volume on every pattern row.
      - A TH3 record carries the *running* level on every row, so the old importer
        stamped one `cell.volume` per record start. It now keeps the decoded level
        per row (`row_levels[ch][pid][row]`) and walks the orders in play order with
        one sticky state per channel (`[u8; 3]`, initial **15**): a cell gets a
        volume only where the row's level differs from the state, then the state
        follows the level. Rows that repeat the level and the untouched initial 15
        stay empty, so a pattern holding one volume carries a single cell.
      - Shared patterns: `materialized[ch][pid]` marks a pattern after its first
        occurrence, so a later order never adds volumes to compensate for a
        different entry level (its rows still advance the carried state). Exactly
        what a user writing the pattern once and reusing it would have.
      - Exporter unchanged: it rebuilds the repeated rows from the state, so every
        committed fixture still round-trips byte-identically (0x03/0x04/0x05, PCM,
        `Exact` tempo-only diff, legacy volume-curve `Normalized`). One documented
        consequence: the used-volume **table** is rebuilt from the cells, so a level
        that only ever appears where the channel already holds it (typically 15)
        loses its block and the self-check reports a `Diff` there.
      - `core/tests/import_th3.rs` — 4 new tests (17 total): no volume changes ⇒
        every cell empty; a repeated volume is written once (first row only); a
        change across orders is written where it happens; a shared pattern keeps
        only its first play's cell. `multi_order_song_with_a_shorter_order_round_trips`
        now writes no explicit 15 (it is the sticky default and would only add a
        used-volume block). Workspace tests green (251, 1 ignored), build
        warning-free, `tools/calibrate.py` unchanged (775/622/938 @120).

- [x] Volume-only record starts: report them on import, and always store level 15
      in the export (two commits; no player, TH3 layout, schema or timing change).
      - **Commit 1 — `core: report volume-only TH3 record starts on import`:** a
        wavetable record stores the running note, so a volume-only row and a
        same-note retrigger are the same bytes, and both players reset the wave
        phase on a record start — the row *is* a retrigger, so the note stays in the
        cell. `ImportReport` gained `infos: Vec<String>`: one line per file, "N
        record start(s) change only the volume; the wavetable players retrigger the
        note there", rendered by `text()` after the self-check line. Infos are not
        warnings: `has_warnings()`, the UI verdict and the round-trip result ignore
        them. Counted: 0x03 ch0-2 and 0x04 ch0/1, comparing consecutive records of
        one pattern (note + instrument index equal, decoded level different), so a
        pattern's first record is never counted. 0x04 ch2 is exempt (it stores
        `0xFF` = continue and `main_pcm_loop.asm` jumps before the trigger path), and
        0x05 has no volume byte. 2 new tests (N>0; N=0 across a fixture, 0x05 and a
        ch2 volume-only record that imports with a volume and no note).
      - **Commit 2 — `core: always store volume level 15 in the TH3 export`:**
        `th3::scan` pushed 15 only when no cell wrote a volume, so a song whose
        leading rows carry no volume cell exported them with `volIdx 0` — the first
        level in the table, i.e. a silent level loss. `scan` now always includes 15
        (as `scan_v04` already did, per `docs/TH3_FORMAT.md`), and
        `check_references` mirrors it, so an old file without the block is reported
        ("the volume table does not store level(s) 15, which the exporter adds")
        instead of being read back at a later level. Regression test: row 0 without
        a volume + row 8 at level 8 ⇒ 2 blocks `[8, 15]`, row 0's record indexes 1,
        the import leaves row 0 empty and re-exports byte-identically; plus the
        table-without-15 case (warning + `Diff`). Two synthetic `bin[10]`
        expectations moved (1→2, 2→3) because those songs now store 15 too.
        **No fixture, `.bin`, snapshot or calibration anchor changed** — every
        committed fixture stores exactly one block (the level-15 ramp).
      - 254 workspace tests green (1 ignored), build warning-free,
        `tools/calibrate.py` unchanged (775/622/938 @120). `docs/UI_SPEC.md`,
        `docs/TH3_FORMAT.md`, `memory-bank/` updated.

- [x] Per-channel audio mute in the pattern grid header (**audio only**; no
      player, TH3 layout, timing, exporter or schema change).
      - `core::engine`: `muted: [bool; 3]` + `set_muted` / `is_muted` / `mutes`.
        `tick` still computes every channel's amplitude and then skips adding a
        muted one to the mix, so rows, the order flow (0xF0, break, loop), the
        0x04 tick clock and the channel state are untouched: muting is a live mix
        switch, unmuting resumes in phase.
      - UI session state `OliTrackerApp::mute` (not `Song`, not `.olt`, not undo,
        reset on New/Open/Import); `toggle_mute` clamps to `channel_count()` and
        writes through `AudioShared` into the live engine (immediate while
        playing), cuts that channel's held preview notes, status line. Play
        copies the mask into the new engine; a channel-scoped audition on a muted
        channel is refused (`held_keys` now records the audition channel; the
        lists/editors preview the selected instrument and stay audible).
      - Grid header: painted speaker toggle (`speaker_shapes`, cross when muted,
        tooltip `Mute/unmute channel N`, dimmed `CHn` label) — no font glyph.
      - 15 new tests (269 green, 1 ignored), build warning-free,
        `tools/calibrate.py` unchanged; `docs/UI_SPEC.md` + memory bank updated.

- [x] Pattern grid geometry: one source of truth (UI only; no player, TH3
      layout, timing, exporter or `.bin` change).
      - Symptom fixed: the auto-sized `egui::Grid` sized each column from its own
        text (padded note column, two-space effect-parameter header, icon
        allocated inside a cell), so the `CHn` headers drifted between channels
        and `fx`/`..` columns moved when a cell changed content.
      - New `ui/src/windows/pattern_geometry.rs`: column constants
        (`ROW_NUM_W`/`NOTE_W`/`INST_W`/`VOL_W`/`FX_KIND_W`/`FX_PARAM_W`,
        `CHANNEL_GAP_W`, `ICON_SLOT_W`, `HEADER_H`), `GridGeometry`
        (constant x per field, identical block width and pitch per channel) and
        `GridLayout` (headers, cells, row bands, channel blocks, `bounds` and the
        inverse `cell_at`). `field_kind_at` is the single column-order definition
        (`app::field_kind` delegates to it).
      - `ui::windows::pattern` now paints the grid in one fixed-size allocation
        (`paint_headers`, `paint_rows`, `handle_grid_pointer`) instead of
        laying out widgets; `field_display` no longer pads its strings, the
        speaker toggle uses the fixed icon slot, and clicks hit-test through
        `cell_at`.
      - 7 new tests (276 green, 1 ignored): 6 geometry unit tests + a headless
        real-frame test asserting the painted header/data x positions agree for
        1/2/3 effect columns and that muting moves nothing (verified to fail on a
        1.5 px drift). Build warning-free, `tools/calibrate.py` unchanged
        (775/622/938 @120). `docs/UI_SPEC.md` + memory bank updated.
- [x] Cross-repo song suite (`olitracker3v_asm/songs/`) + Step 5 conformance:
      - `core/examples/export_olt.rs`: `.olt` -> TH3 `.bin` (std-only, `--out`),
        then imports what it wrote and **fails** (exit 1) unless the re-export is
        byte-identical, so a non-round-trippable song cannot be committed.
      - Root 2 now commits one listenable song per embedded-player variant:
        `test_v03/v04/v05.bin` authored from `songs/src/*.olt`, plus
        `test_v06_fx.bin` (the fx player's own 3829-byte song; the old target
        `progidi.bin` was 7202 B and did not fit `$3100..$3FFF`); later the
        manifest-only 0x06 synth bench `test_v06_synth.bin` (`player none`)
        joined it, making five entries. `songs/manifest.txt` is the contract
        (variant, player, source, size, SHA-256, round-trip verdict, allowed
        warnings) and `songs/README.md` explains each song. All four
        `INCLUDEBIN` sites became `IF LOCAL_SONG / songs_local/<player>.bin /
        ELSE / songs/test_vNN.bin`, with `songs_local/` git-ignored; without the
        define (asm6809 treats an undefined symbol as 0) a plain build uses the
        committed song, and lwasm needs `-DLOCAL_SONG=0`. A clean clone now
        assembles all four players.
      - Content measured in the inspector: v03 = 3 channels, ch0 13 FULL + 15
        VOLONLY (vol 14 -> 0), ch2 1 FULL + 3 VOLONLY (12 -> 5); v04 = fades on
        ch0 *and* ch1 plus 5 PCM records (one-shot + looped sample + note-off);
        v05 = 16/8/16 records, 3 distinct wave blocks, one instrument each.
      - `core/tests/songs_conformance.rs` (Step 5): reads `OLITRACKER_SONGS_DIR`
        or the sibling checkout and skips cleanly without it; asserts
        `RoundTrip::Identical`, a byte-identical `th3::export`, the declared
        size/variant, the `.olt` source, the player's `INCLUDEBIN` line and that
        every warning is inside the block's `allow_warning` list. SHA-256 stays
        on the asm side (`tests/run_tests.py`, `hashlib`): `core` has no hashing
        dependency. Variant 0x06 must be `round_trip unchecked` (no 0x06
        importer), asserted against the variant registry.
- [x] CI + vendored asm listings (offline drift gate for `measured.rs`):
      - `tools/gen_profiles.py` gained `--source {auto,sibling,vendor}` (auto =
        the sibling checkout when it has the three `.lst`, else the vendored
        copies) and `--vendor` (copy the live sibling `.lst` + pin `COMMIT`).
      - `tools/vendor/asm/{main,main_pcm_loop,main_simple}.lst` are the asm6809
        2.17 listings of commit `3bc4819`, built from a clean checkout with
        zero-filled placeholders in place of the players' `INCLUDEBIN` test
        songs. The payload sits after all code and labels, so every address and
        instruction is unchanged: verified against a build with the real
        `provafade.bin` (only the `INCLUDEBIN` line differs, same numbers), and
        no personal song bytes reach the repository (payload region is all
        zeros; a needle from the real song is absent). `tools/vendor/README.md`
        records the provenance and the refresh recipe.
      - `measured.rs` now also carries `ASM_LST_SHA256`: SHA-256 over the *code
        region* of the three listings (every line before the `SONGDATA:`
        label). `--check` compares that hash and the measured numbers — and
        takes `ASM_COMMIT` from the committed file — so an unrelated asm commit
        (HEAD moved, listings identical) or a different song payload no longer
        fails, while a changed instruction byte does. All four cases verified.
        `ASM_COMMIT` is informational only.
      - `.github/workflows/ci.yml`: `ubuntu-latest`, checkout this repo only,
        `setup-python`, `gen_profiles.py --check --source vendor`,
        `dtolnay/rust-toolchain@1.75.0`, apt alsa/x11/gl/wayland, then
        `cargo test --workspace --locked` (green here: 70 core unit + 89
        integration + 129 UI) and `cargo build --workspace --all-targets
        --locked` (0 warnings). `core/tests/songs_conformance.rs` self-skips
        without the sibling `songs/`; documented in the workflow.
- [x] Variant 0x06 documented as **experimental**; ID assignment closed
      (**fx = 0x06, CoCo = 0x07+**), no 0x06 code in this crate:
      - `docs/TH3_FORMAT.md`: new "Variant 0x06 — 2 wavetable channels + 1
        PCM/wavetable channel, per-channel FX (**experimental**)" section,
        transcribed from `main_pcm_loop_fx06.asm`'s own decode code. The section
        order was checked against the 0x04 section: 15-byte header (N **fixed
        97**, V, I, S, tempoEventCount at 13..14) → tempo → order → directory →
        6-byte records → wavetables → freq → PCM increment → volume → sample
        directory → sample data. Records: `(noteIdx, insIdx, volIdx, fxType,
        fxParam, repeat)`, `repeat` read last; ch0/ch1 `0xFE` keep and bit 7
        volume-only on `volIdx`; ch2 wavetable `0xFE`/legacy `0xFF` keep and
        `0x60` OFF (tested before the pause note, so 96 is ch0/ch1 only), ins
        bit 7 = wavetable; ch2 sample `0xFF` continue / `0x60` off / 0..95
        trigger, with fx forced to `0x03` (no effects on sample records). fx
        vocabulary arp / slide up / slide down / `0x03` reserved, slides are raw
        deltas on the 16.16 increment, pitch comes from a 6 KiB fine-pitch table
        built at startup (not in the file). 6 ticks per row, `ProcessTick` = 311
        cycles on every path. Fields only the exporter defines (freq reference,
        increment formula, 22-level volume rows, sample-byte range, the
        provisional `C_ROW = 2439`) are marked **undefined by the player**
        instead of being copied from an exporter.
      - Fixed the pattern-directory formula in the 0x03 and 0x05 sections:
        `(patCount0+1+2) * 3` → `(patCount0 + patCount1 + patCount2) * 3`.
      - `docs/EXPORT_MATRIX.md`: new "Variant IDs beyond 0x05" section (0x06
        claimed and experimental, neither frozen nor an export target; next free
        = `0x07`) and the CoCo example now says `0x07` and up.
        `docs/THOMSON_DAC.md` machine list and `docs/PLAYER_TIMING.md` updated
        to match; `memory-bank/activeContext.md` turns the 0x06 conflict into a
        resolved decision.
      - No Rust 0x06 profile: `variant::for_variant(0x06)` stays `None`, still
        asserted by `core/tests/variant_profile.rs`; the docs say so explicitly.
- [x] Pattern playback follow — keep the highlighted playing row visible
      (vertical viewport only; no model/song/TH3/timing/export change):
      - `windows::pattern::follow_offset(top, visible, target, total)` is pure,
        in **scroll rows** (the two header rows are slots 0 and 1, data row `r`
        is slot `HEADER_ROWS + r`). It returns `None` when the playing row is
        already in the window and otherwise a page-style snap so the row becomes
        the first visible slot, clamped to the last full window; row 0 returns
        to the true top (headers visible) after a pattern loop.
      - `pattern_grid` computes `visible = floor(available_height / row_h)`,
        asks `follow_offset` only when the shown order is the playing one, passes
        `ScrollArea::vertical_scroll_offset` only on a snap, and records the
        actual `out.state.offset.y` in the new `OliTrackerApp::pattern_top_row`
        UI state every frame. A manual wheel scroll is therefore kept while the
        playing row stays visible, follow snaps back only when the row leaves,
        and stopped playback leaves the view where it is. Cursor/keyboard edit
        logic untouched.
      - Tests in `ui/src/windows/pattern.rs`: 7 pure follow tests (visible rows,
        page walk, loop-to-top, manual-scroll preservation, end clamp, degenerate
        viewports) + 1 real-frame test driving `show` in a short 1000x320 panel
        (`pattern_top_row` follows rows 40 -> 63 -> 0).
- [x] Pattern cell-level selection + copy/paste (sub-column rectangles):
      - `OliTrackerApp::anchor` is now `Option<PatternCursor>` (row + global
        sub-column field index) instead of `Option<(row, channel)>`. Added pure
        `SelectionRect { anchor, cursor }`, `SelectionBounds` and `step_cell`;
        `SelectionRect::extended` keeps the anchor fixed, moves the cursor edge
        one cell, normalizes inverted drags and clamps at row/field edges.
        `extend_selection`, `clear_selection`, `selection_bounds` and
        `has_block_selection` drive Shift+arrows / Escape / mouse shift-click.
        Shift+Left/Right now move across sub-column cells (note, instrument,
        volume, fx kind, fx param, then next channel), not whole channels.
        Unshifted arrows keep their old movement and just clear the selection;
        Escape clears only the selection. Ctrl+A still selects the whole grid
        (cursor at the last field).
      - Clipboard is now a rows x fields matrix of `Option<u8>` (one field cell
        per entry, empty = `None`). Copy/Cut/Delete touch only the selected
        sub-column cells; Paste starts at the cursor, preserves the rectangle
        shape and clips at the pattern/field-grid edges; a collapsed selection
        is a 1x1 operation. Fx kind and fx value are independent cells (Some
        updates its half preserving the other; empty clears the effect slot like
        Delete). `read_pattern_field`/`write_pattern_field` centralize model
        access (note clamped to <= OFF, volume to <= 15).
      - `paint_rows` fills only the selected cell runs (one per selected row per
        channel; inter-channel gap stays unhighlighted) instead of whole channel
        blocks; the cursor fill remains one field cell. Removed the now-unused
        `GridLayout::channel_block`.
      - Tests (+15, UI 137 -> 152 passed / 0 failed / 1 ignored): 5 pure
        `SelectionRect` tests (grow down/right/left/up, inversion, edge clamps),
        1 selection-clearing test, 7 copy/paste/delete/select-all tests
        (single-column notes, 2x2 rect, single cell, fx kind/value, edge clip,
        delete, select-all), 1 Shift-arrow + Escape key test and 1 real-frame
        painter test (2x2 cells -> 2 runs of NOTE_W+INST_W; cursor = INST_W).
      - Workspace build warning-free, `gen_profiles.py --check --source vendor`
        OK, `tools/calibrate.py` unchanged; no core/song/TH3/timing/export change.
- [x] Return/Enter transport shortcut: Enter now starts playback through
      `OliTrackerApp::play_from_cursor` (same as Play here: shown order +
      pattern cursor row) instead of `start_playback` (order 00); when playing
      it still stops (toggle). The text-field/dialog guard is unchanged, so
      Enter inside a focused text/DragValue still belongs to the widget, and the
      Play button / `start_playback` still start at order 00. Tests (+2, UI 152
      -> 154 passed / 0 failed / 1 ignored): real-frame Enter from selected
      order 2 + cursor row starts at (2, 5), second Enter stops, Play still
      starts (0, 0); focused text-field Enter does not start playback.
      `docs/UI_SPEC.md` transport shortcut updated.

- [x] User default wavetables (startup disk discovery):
      - `ui/src/default_wavetables.rs` (std-only, no `core` changes):
        `discover_root` checks `OLITRACKER_WAVETABLES` (authoritative when set),
        `./wavetables`, `ui/wavetables`, workspace `wavetables` (first existing).
        `load(root)` accepts only `0-<max>` range folders (positive decimal, no
        leading zeros), only `*.bin` (case-insensitive), exactly 256 raw bytes,
        every byte `0..=<max>`, `height = max`. Deterministic order: max
        ascending then stem ascending; duplicate stems become `stem@max` then
        `-2`, `-3`, ... Missing/empty root is silent; invalid `.bin` files are
        skipped with warnings (wrong size, out-of-range byte, unreadable).
      - `main` calls `load_from_disk` and passes it to
        `OliTrackerApp::with_default_wavetables`: appends the tables **after the
        built-in `square`** in the startup preview song and in **File → New**
        only. No auto-created instruments (`instrument 0` still `square`);
        Open / Import .bin keep the saved song's wavetables; startup status shows
        loaded count or first skipped file. `OliTrackerApp::default()` stays
        disk-free (tests hermetic). Defaults are session state, not in undo.
      - `0-31` folders load at height 31 and quantize down through the existing
        `quantize_wavetable` (tested against `Target::Th3V03.profile()`); save/load
        round-trips `sine@31` name + height 31; TH3 0x03/0x04/0x05 export and
        re-import succeed with the `@` name (TH3 has no name table).
      - Docs: `wavetables/0-21/README.md` (format spec, ordering, discovery,
        example), `docs/UI_SPEC.md` "Default wavetables (startup)" section +
        code layout, root README layout row. The `.bin` samples stay untracked.
      - Gates: UI 154 -> 168 passed / 1 ignored (+14: 10 loader, 3 app, 1
        headless list); core save 15 -> 16 (+1); workspace green excluding the
        two external `songs_conformance` tests; build all-targets,
        `gen_profiles.py --check --source vendor`, `tools/calibrate.py`,
        `git diff --check` all OK.

- [x] Unsaved-changes guard ("save changes?" modal) — **UI/session state only**
      (no `.olt`, TH3, timing, player or export change; no new dependency).
      - **Dirty flag** `OliTrackerApp::dirty`: set by `push_undo` (every edit
        snapshots the song first, and an audit confirmed every `self.song`
        mutation in `app.rs`/`windows/` is guarded that way or explicitly
        sets/clears the flag) and by `undo_edit`/`redo_edit`; cleared by a
        successful `write_song`, `open_song`, `import_bin` and `new_song`. The
        untouched startup song is clean.
      - **Discarding actions** (`BlockedDiscard::{New, Open, Import, Quit}`,
        `SaveAnswer::{Save, DontSave, Cancel}`, `SaveChangesDialog`): File → New
        / Open `.olt`… / Import `.bin`… / Quit and the window close all route
        through `request_discard`: clean ⇒ runs at once; dirty ⇒ opens the
        modal (`save_changes_ui`, an egui 0.27 `Window` with `.open()`, × =
        Cancel) and the action waits. Dialog text names the song
        (`song_title`: file name, else `song.name`, else `untitled`).
      - **Answers** via `answer_save_changes`: Cancel aborts; Don't Save runs the
        action; Save writes the existing path (or opens Save As with the action
        remembered in `save_for_pending` and run only after a successful write).
        A failed write or a cancelled/failed Save As aborts the action and
        keeps `dirty`. Playback stops only in `perform_discard`, never on open.
      - **Window close (X / Alt+F4):** dirty ⇒ `ViewportCommand::CancelClose` +
        modal for `Quit`; ignored while the modal or its Save As is already
        open; clean ⇒ `ViewportCommand::Close`. Window title is
        `"olitracker *"` while dirty, `"olitracker"` when clean, sent only when
        it changes (`viewport_title`).
      - 17 new tests in `ui/src/app.rs`: dirty lifecycle (startup clean, edit,
        save, undo/redo, new/open/import); `request_discard` clean vs dirty;
        Cancel / Don't Save for all four actions; Save existing path; Save
        without path → Save As Enter frame completes the pending action; failed
        write; Escape-cancelled Save As; close request dirty / already open /
        clean; title asterisk + dedup. `answer_save_changes` is exercised so the
        dead-code warning is gone.
      - Gates: UI 168 -> 185 passed / 1 ignored, build warning-free;
        `docs/UI_SPEC.md` gained the "Unsaved-changes guard" section + menu and
        code-layout notes.

- [x] Enter play mode (transport radio group) — **UI/session state only**
      (no `core/`, exporter, timing, player or `.olt` change; no new
      dependency). *(Start/loop semantics of the three modes refined in the
      next entry — Play is no longer order 00 and Play order now loops the
      shown order.)*
      - **State:** `EnterPlayMode::{Play, Here, Order}` and
        `OliTrackerApp::enter_play_mode`, default `Here` (so Enter keeps
        starting at the pattern cursor). Session state only: never in the
        `.olt`, never undoable, not reset by New/Open/Import. The app persists
        no UI settings (no eframe storage / config file), so there is nowhere
        else to store it.
      - **UI:** `windows/speed.rs` draws an **Enter plays:** radio group
        (`ui.radio_value` on the one enum field: mutually exclusive, exactly
        one always selected) on its own compact row inside the transport bar —
        the main transport row already fills the default 1024-px window
        (~980 px of content), so inline radios would clip. The Play / Play
        here / Play order / Stop buttons keep their direct actions and never
        move the radio; the radio only chooses what Enter runs.
      - **Enter:** still a toggle — when stopped it calls `play_enter_mode()`,
        which dispatches to the matching button's own method (`start_playback`
        / `play_from_cursor` / `play_from_order_start`; Play order reuses the
        shown order `current_order`), and when playing it still stops. The
        transport keys now also skip while the "save changes?" modal or the
        yes/no confirmation is open (the file browser already did), so Enter
        can never start playback behind a dialog; text-field / DragValue focus
        blocks them as before. No duplicated start logic.
      - Tests (+3 in `ui/src/app.rs`): radio exclusivity + default Play here +
        buttons never move the selection (real frame with the transport bar);
        Enter in each mode starts at (0,0) / (2,5) / (2,0), matching the
        button's own method via `engine_start_position`, and still stops while
        playing; Enter ignored with the save-changes modal, the confirmation
        dialog and the file browser open (verified to fail with the old guard).
      - Gates: UI 185 -> 188 passed / 0 failed / 1 ignored; workspace green
        excluding the two external `songs_conformance` tests; build
        all-targets warning-free; `gen_profiles.py --check --source vendor`,
        `tools/calibrate.py`, `git diff --check` OK. Docs: `docs/UI_SPEC.md`
        transport shortcuts, Speed panel, diagram and code-layout notes.

- [x] Enter play modes: start and loop behaviour fixed — **change only what
      Enter does**; the Play / Play here / Play order / Stop buttons keep
      their own actions (no exporter, timing, `.olt` or dialog-guard change).
      - **Buttons (unchanged):** Play = `start_playback` (order 00 row 0);
        Play here = `play_from_cursor` (shown order + cursor row); Play order =
        `play_from_order_start` (row 0 of the shown order). All three start via
        `Engine::with_start` and continue through the following orders, wrapping
        to order 0 at song end (`loop_playback = true`).
      - **Enter (`play_enter_mode`, still a toggle — stops while playing):**
        **Play** → `play_from_order_start` (row 0 of the shown order, then the
        following orders, same song-end loop as Play); **Play here** →
        `play_from_cursor` (cursor row of the shown order, then the following
        orders, no single-order loop); **Play order** → `play_order_looped`
        (row 0 of the shown order, **loops that order only**). Default `Here`
        and the radio group are unchanged.
      - **Engine loop parameter:** the engine had no single-order loop
        (`loop_playback` only wraps to order 0 at song end), so `Engine` gained
        `set_loop_order(Option<usize>)` + `loop_order` (and the same field on
        the 0x06 `V06Playback`), a **preview-only** playback state like
        `loop_playback`/`muted`: default `None` leaves every existing path
        identical, never song data, never saved, invisible to the exporters, row
        clock/`Timing` untouched — only the order chosen at a row wrap changes.
        `start_playback_at(start_order, start_row, loop_order)` passes it on.
      - Tests: core `set_loop_order_repeats_that_order_only` (+1: normal flow
        advances, a looped order stays for many orders' worth of samples,
        `None` restores the flow); `ui/src/app.rs`
        `enter_play_modes_start_and_loop_as_selected` (shown order 2, cursor row
        5, 4 orders of 8 rows: Enter starts at (2,0) / (2,5) / (2,0); after
        playing past order 2 it is at order 3 for Play/Play here and still
        order 2 for Play order; Enter stops while playing in every mode) and
        `the_transport_buttons_keep_their_own_start_and_order_flow` (the three
        buttons keep (0,0) / (2,5) / (2,0) and keep advancing). The old
        "matching its button" Enter test was replaced where it asserted the old
        Enter semantics; both new tests were verified to fail with the loop
        wiring / `set_loop_order` disabled.
      - Gates: UI 188 -> 189 passed / 0 failed / 1 ignored; workspace excluding
        the two pre-existing external `songs_conformance` failures 374 -> 376
        passed / 2 ignored; build all-targets warning-free;
        `gen_profiles.py --check --source vendor`, `tools/calibrate.py`,
        `git diff --check` OK. Docs: `docs/UI_SPEC.md` transport shortcuts,
        Speed panel, `speed.rs` code-layout note; radio tooltips in
        `windows/speed.rs`.

- [x] **Furnace-style order management** — UI + two std-only model helpers; no
      TH3 layout, timing, player, `.olt` format or exporter change.
      - **Model:** `Song::swap_orders(a, b) -> bool` and
        `Song::clone_pattern_into(ch, src) -> Option<usize>` (`core/src/song.rs`).
      - **Shared cursor:** the orders highlight/edited cell is
        `(current_order, cursor_channel())` via the pure, unit-tested
        `windows::orders::highlighted_cell`; clicking a cell / Left-Right move
        the pattern cursor channel (`set_cursor_channel`), `enter_order_hex`
        and `create_pattern` edit that cell (`order_cursor` kept in sync).
      - **Commands:** `move_order(±1)` (swap, no-op without undo at the ends),
        `duplicate_order_at_end()` (shallow), `deep_clone_order()` (per-channel
        pattern copies, new order below; right-click on a row or cell, no
        confirmation); buttons `up`, `down`, `dup end`; `Alt+Up`/`Alt+Down`
        matched before plain arrows.
      - **Modes** (session state only, defaults `ClickToChange` / `One`):
        `OrderEditMode::{ClickToChange, TypeNoScroll, TypeScrollHorizontal,
        TypeScrollVertical}` and `OrderChangeMode::{One, EntireRow}` combo
        boxes; Click to change = left +1 / Shift+left −1 on the shown order's
        cell; entire row applies typed values and nudges to every channel
        (clamped per channel).
      - **Two-digit entry:** `OliTrackerApp::order_typed` buffers the high
        nibble; the second digit commits `(hi << 4) | digit`, clamped to
        existing patterns and never above `0xFF` (one undo step), then advances
        per edit mode. Gated on `EditFocus::Orders` and skipped behind a text
        field, file browser, `confirm` or `save_changes`; half-typed nibbles are
        dropped on focus loss/mode switch/cursor moves.
      - Tests: core +2 (`swap_orders_swaps_rows_and_refuses_out_of_range`,
        `clone_pattern_into_appends_an_independent_copy`); UI +12 (highlight
        cell, column link, move/dup/clone, Alt vs plain arrows, mode defaults,
        two-digit buffer/clamp/0xFF, each scroll mode, entire-row, gating by
        focus/modal/browser/text field). Gates: UI 189 → 201 passed / 0 failed /
        1 ignored; core lib 73 → 75; every other core target green; only the two
        pre-existing external `songs_conformance` failures remain (read-only
        `olitracker3v_asm` manifest drift); build all-targets warning-free.
      - Docs: `docs/UI_SPEC.md` Orders window, code-layout, step narrative;
        `memory-bank/activeContext.md` section; this entry + smoke-test item.

- [x] **Pattern break (0x0D) in preview playback** — engine only; no song model,
      exporter, timing or `.bin`/snapshot change.
      - **Fix (`core/src/engine.rs`):** `effective_order_length` computes each
        order's length like `th3::build_patterns`'s `playLength` (first row with
        a column-0 `EFFECT_BREAK` on any of the 3 channels -> `r + 1`, else
        `pattern_length`); `Engine::with_start` precomputes it once
        (`order_lengths`, never rescanned in `next_row`) and clamps the start row
        into the shortened order; `next_row` wraps on `order_length(order)`, so
        `loop_playback`/`loop_order`/`finished` keep their meaning. Parameter
        ignored (`0D05` == `0D00`), extra columns storage/editor only (decision
        19). 0x06 untouched (`V06Playback` already uses the imported
        `playLength`s).
      - **Tests (`core/tests/pattern_break.rs`, +11):** break at row r of order o
        -> `(o+1, 0)`; `0D05` == `0D00`; break at row 0 -> one row; break on one
        channel; last order finishes (`loop_playback=false`) or wraps (`true`);
        column >= 1 ignored; mute leaves the break flow identical; finish frame
        == hand-truncated song; `loop_order` wraps at the break; `with_start`
        clamps past the break; V06 pin on imported `playLength`s. 10 of 11 fail
        before the fix (the V06 pin guards existing behaviour).
      - Gates: full workspace tests green except the two pre-existing external
        `songs_conformance` failures; UI 220 passed; build --all-targets
        warning-free; `gen_profiles.py --check --source vendor` OK;
        `calibrate.py` exit 0; `git diff --check` clean; no `.bin`/snapshot byte
        changed. Docs: `docs/DECISIONS.md` 19, `docs/UI_SPEC.md` pattern window
        playback bullet, `memory-bank/activeContext.md` section.

- [x] **Tempo changes (0xF0) in preview playback** — engine only; no song model,
      exporter, timing, player or `.bin`/snapshot change.
      - **Evidence:** all three players share the tempo machinery (`oliv3_NextRow`
        -> `oliv3_CheckTempo`, `CMPD nextTempoRow` + `samplesPerRow` load,
        `oliv3_ResetTempo` on song wrap): `main.asm` 537/541/588, 304, 813;
        `main_pcm_loop.asm` 744/748/795, 440, 1100; `main_simple.asm`
        508/512/561, 276, 666.
      - **Fix (`core/src/engine.rs`):** `build_tempo_events` precomputes
        `(absoluteRow, spr)` events in `with_start` with one walk in play order
        over `order_lengths` (row 0 seeded from `song.bpm`, a row-0 F0 replaces
        it; break rows skipped, rows after a break never walked; reset-on-wrap
        sentinel at `total_rows` = event 0). `order_starts` maps `(order,row)`
        to absolute rows; `next_row` uses `tempo_spr(order, row)` (row r owns its
        new spr, persistence across orders, wrap reset, `loop_order` entry
        tempo). `row_has_break` shared with `effective_order_length`. Continuous
        `cycle_acc` untouched (no mid-row re-sync).
      - **Tests (`core/tests/tempo_f0.rs`, +14):** mid-order, row 0 + wrap,
        ch1/ch2, 0x00, column >= 1, persistence + wrap reset, loop_order entry,
        F0 after/on break inert (and differs from exporter table), finish frame
        == equivalent two-order song, mute invariance, Exact mode, 48 kHz
        continuous tick grid, V06 imported tempo-table pin. 9 of 14 fail before
        the fix.
      - Gates: workspace green except the two pre-existing external
        `songs_conformance` failures; build --all-targets warning-free;
        `gen_profiles.py --check --source vendor` OK; `calibrate.py` exit 0;
        `git diff --check` clean. Docs: `docs/DECISIONS.md` 20,
        `docs/UI_SPEC.md` playback bullet, `memory-bank/activeContext.md`
        section; UI BPM label follow-up noted.

- [x] **Hand-authored 0x06 preview: canonical tables + synthesized assets**
      — engine/UI/docs only; imported 0x06 stays byte-verbatim and
      `th3::export(Th3V06)` remains refused.
      - **Core (`core/src/engine.rs`):** `authored_v06_assets` builds canonical
        `Th3V06Assets` when `song.th3_v06` is `None`: canonical freq
        (`REF_NOTE=36`, `REF_V04=0x06BD`, note 96 = 0), PCM increments
        (`pcm_increment`, root 51 -> `0x10000`, 0 at 96), `VOLUME_TABLE`
        volume rows, raw 6-byte records (running state, channel-2 wavetable
        marker `0x80`, `0xFE`/`0x60`/`0xFF` sentinels, RLE hold folding),
        order play lengths with `0x0D` truncation and tempo events from
        `build_tempo_events`. `Engine::new` prefers imported `song.th3_v06`,
        else synthesizes; same `V06Playback`. `Timing::for_target/try_for_target`
        and `freq_table/try_freq_table` now include 0x06: Timing mirrors 0x04
        (`c_loop=200`, `overhead=427`, `tempo_comp=1`, floor; tick 200;
        row_overhead 390.5 / worst 653) so authored tempo matches the canonical
        nominal Furnace counterpart at the same BPM, while imported files keep
        their own tempo table and measured clock. `Engine::unavailable()` is a
        transitional shim returning `None`; `v06_unavailable` field and tick
        early-out removed.
      - **PCM kit boundary (Rider B, superseded below):** authored 0x06 was
        channel 2 wavetable only; synthesized channel-2 records always set bit 7,
        and instrument `> 0` without a kit fell back to the wavetable index
        (clamped, no panic, no silence).
      - **UI (`ui/src/app.rs`, windows):** `song_freq_table` prefers imported
        `th3_v06.freq` (pinned) before the canonical fallback; target label is
        "TH3 0x06 (experimental fx)" with boundary hover; playback no longer
        refuses authored 0x06; import-report wording updated.
      - **Tests-first:** new `core/tests/fx06_authored.rs` (8: canonical table /
        PCM / volume / Timing pins, authored playback + note-36 ≈131.6 Hz in
        clean preview, 0xF0 + 0x0D + finish frame, mute, channel-2 kitless
        fallback `0x81`, imported precedence, `.olt` round-trip, export refusal);
        `core/tests/fx06_engine.rs` updated to the new contract (canonical
        Timing/table available, authored song plays); UI test
        `song_freq_table_prefers_imported_assets_over_canonical` (221 UI tests).
      - Gates: core tests green except the two pre-existing external
        `songs_conformance` failures; UI 221 passed / 1 ignored; `cargo build
        --workspace --all-targets` warning-free; `gen_profiles.py --check
        --source vendor` OK (measured.rs regenerated comment only); `calibrate.py`
        exit 0; `git diff --check` clean. Docs: `DECISIONS.md` 18 (Rider A
        rationale + Rider B boundary), `TH3_FORMAT.md`, `PLAYER_TIMING.md`,
        `EXPORT_MATRIX.md`, `UI_SPEC.md`, module/test docs.

- [x] **Authored 0x06 PCM kit synthesis: channel 2 sample instruments** —
  supersedes Rider B; imported 0x06 stays byte-verbatim and
  `th3::export(Th3V06)` remains refused.
  - **Core (`core/src/engine.rs`):** new `authored_v06_kit` / `V06Kit` /
    `V06KitEntry`: channel-2 sample instruments resolve through `Song.samples`
    in first-use order (keyed by instrument, max 128) via
    `resolved_sample_data` at the 0x06 PCM rate (5000 Hz) / 0..=21 range
    (`source: None` data verbatim, truncated to `MAX_SAMPLE_LEN`). Directory
    `(offset, length, loop_start)` is byte-addressed/contiguous exactly like
    the 0x04 exporter/importer and 0x06 player (`sampleBase2 = sampleDataPtr +
    offset`; no 128-byte alignment/padding); `loop_start` is carried but
    `V06Playback` has no PCM loop wrap yet, so playback is one-shot like
    imported kits. Synthesized channel-2 records carry the kit index with bit 7
    clear for samples, `WAVETABLE_MARKER | index` for wavetables; mixed songs
    work, patterns share one entry per instrument, missing samples keep the
    clamped wavetable fallback. `Engine::new` uses kit-ordered samples for an
    authored 0x06 song only; the imported path resolves `song.samples` in file
    order unchanged.
  - **UI:** speed-bar 0x06 hover now describes synthesized PCM kits and
    imported-verbatim samples; no playback refusal. Instrument audition and
    song Play now both resolve the same `Song.samples` bytes.
  - **Tests-first:** `fx06_authored.rs` grew to 12 tests: kit quantization /
    contiguous directory / loop start, sample vs wavetable `ins` bytes + shared
    kit entries across patterns, authored render == equivalent imported render,
    differs from old marker fallback, one-shot loop gap pin, mixed
    sample+wavetable rows, missing-sample fallback, `.olt` sample round-trip;
    `fx06_engine` / `fx06_duration` / `fx06_row_timing` untouched and green.
  - **Docs:** `DECISIONS.md` 18 Rider B superseded by kit synthesis,
    `TH3_FORMAT.md` 0x06 note, `UI_SPEC.md` audition-vs-play note,
    `EXPORT_MATRIX.md`, `PLAYER_TIMING.md`, `activeContext.md`.

- [x] **Authored 0x06 export target (Decision 27)** — `th3::export(Th3V06)` no
      longer refuses: authored 0x06 songs are an **experimental export target**
      behind the catalog payload window; imported 0x06 tables stay verbatim and
      are never re-exported.
  - **Dispatch:** `th3::export` / `export_with_report` route `Target::Th3V06`
    to `th3_v06::serialize_v06_unchecked` + the shared
    `enforce_payload_window` (`PLAYER_FX06.song_max = 0x4F00`, `$3100..$7FFF`,
    `limit $8000`), so the error keeps the catalog shape
    (`TH3 0x06 song payload is N bytes; maximum is 20224 (0x4F00)
    ($3100..$7FFF, limit $8000)`) instead of the old bespoke text.
    `enforce_payload_window` is `pub(crate)`; public `serialize_v06` wraps the
    unchecked core in the same gate so direct and dispatched calls return the
    identical error; `export_payload_len` stays ungated (measurement only).
  - **Imported 0x06:** `Song::th3_v06` / `v06_raw` untouched; the serializer
    refuses them and `RoundTrip::Unreproducible` / the UI report label were
    reworded ("imported 0x06 tables are kept verbatim and cannot be
    re-exported" / "Not re-exported: imported 0x06 tables are kept verbatim, so
    there is no re-export check."). Emulated preview unchanged (goes through
    `th3::export`); `mc6809_player::serialize_song_payload` doc updated.
  - **UI:** export popup `TARGETS` = 0x03/0x04/0x05/**0x06**, new
    `target_heading` renders `0x06 (experimental)` (same wording as the
    transport picker), 0x06 is a catalog row (engine `fx06`, default
    `<stem>_v06_fx06.bin`, live capacity indicator, hard gate at `0x4F00`);
    0x05 keeps its legacy row. New app test
    `export_writes_authored_v06_fx06_bin_without_touching_project`.
  - **No drift:** 0x06 layout still experimental/not frozen; 0x03/0x04/0x05
    bytes, committed `.bin` fixtures and `.olt` untouched; `gen_v06_fixture.rs`
    stays independent of the serializer; `tools/players/fx06.json` already
    described the `0x4F00` window (no catalog change,
    `gen_player_catalog.py --check` OK).
  - **Tests:** `core/tests/export_limits.rs` loops over v03/v04/**v06**
    (dispatch, `export_payload_len`, direct `serialize_v06` error equality);
    `fx06_engine::imported_v06_tables_are_not_reexported` replaces
    `export_refuses_v06`; `import_th3`, `th3_v06_serialize` and
    `songs_conformance` keep pinning "imported tables never re-export". Core
    272 passed / 0 failed / 1 ignored (`songs_conformance` now 3/3); UI 236
    passed / 0 failed / 1 ignored; build --all-targets warning-free;
    `git diff --check` clean.
  - **Docs:** `DECISIONS.md` 27 (+ errata on 18 and 21), `EXPORT_MATRIX.md`,
    `TH3_FORMAT.md` 0x06 status block, `UI_SPEC.md` (preview, export popup,
    import report), `PLAYER_TIMING.md`, `activeContext.md`,
    `systemPatterns.md`.

- [x] **Authored 0x06 effect memory (supersedes decision 23's "fx dies on the
      next empty row")** — authored path only; imported `Song::th3_v06` bytes
      stay verbatim (and, since Decision 27, are never re-exported).
  - **Rule (Furnace `thomsonBin2ch1pcmFx.cpp`, "Effect memory (Furnace-compatible
    'continued slides/arps')"):** per-pattern `(fxType, fxParam)` memory; an
    explicit effect cell overwrites it (all-zero arp `0000` clears it), `0x0D`
    leaves it untouched, an empty effect cell keeps it and the remembered pair is
    written into every record / re-applied by `repeat` hold runs. While the
    channel has no real note (before the first note or after a pause) the memory
    stays pending and the emitted pair is `(0, 0)`. Memory is per pattern
    (patterns are shared by orders; the player decodes statelessly) and ch2
    wavetable records use the same rule (this player applies fx on ch2 wavetable
    records) although Furnace leaves ch2 per-row.
  - **Core (`core/src/engine.rs::synthesize_v06_patterns`):** new `fx_mem`
    per pattern, `row_active` gate (`Some(n) => n < NOTE_PAUSE`,
    `None => note_active`), `EFFECT_BREAK` excluded from the overwrite; the old
    `prev_has_fx` fold guard is gone — empty rows fold into `repeat`
    unconditionally since the held record already carries the running pair.
    `FX_NONE` import dropped. The 6809 player keeps no memory
    (`oliv3_NextRow` overwrites `oliv3_fxType0/1/2w` and rewrites `(0,0)` to
    `FX_NONE`; `main_pcm_loop_fx06.asm` L107-110, L445-446, L1549-1558,
    L1657-1664, L1738-1749), so persistence has to be in the bytes.
  - **Tests:** `core/tests/fx06_authored.rs` grew to 16: carried arp/slide across
    rows + retrigger, clear/break/pending rules, ch2 wavetable persistence,
    audible slide persistence in preview (row-edge counts drop by >20% over 4
    rows, flat control holds). `fx06_engine` (imported assets), `fx06_duration`,
    `fx06_ticks`, `fx06_row_timing`, `fx06_golden`, `th3_v06_serialize`
    unchanged and green (`test_v06_synth.bin` is built from assets directly and
    is unaffected).
  - **Docs:** `DECISIONS.md` 23 rewritten, `TH3_FORMAT.md` RLE + "Record
    effects" authored-memory note, `activeContext.md`.

- [x] **0x06 offline renderer v1** — closed in four commits (`5d8a730`,
      `ee53915`, `f8afd22`, `42a4222`); rendering is 100x-class (offline). At
      v1 there was no interleaved emulation or real-time preview; the opt-in
      emulated UI preview landed later (below).

- [x] **0x06 renderer docs commit (`318b3f1`):** recorded the renderer v1
      landing, the Furnace fx convention and the renderer safety warnings in
      `DECISIONS.md`, `PLAYER_TIMING.md`, `TH3_FORMAT.md`, `UI_SPEC.md` and the
      memory bank.

- [x] **0x06 fast-path cross-validation + Engine golden (`85baf95`):**
      re-titled the row-model residual as fast-path cross-validation with
      Option C pinned; rows 0..=63 probe on both committed fixtures; Option C
      accepts the residual as unexplained but bounded (`[-400,+1200]` after the
      known 204-cycle MainLoop term); pin model rows, 204-class counts and the
      default 48 kHz/10 s WAV checksum in `core/tests/fx06_golden.rs`; docs
      `PLAYER_TIMING.md` §11.
- [x] **Authored 0x06 in-memory TH3 byte serializer (Decision 21):** new
      `core/src/th3_v06.rs` `serialize_v06` packs the canonical
      `engine::authored_v06_bundle` assets/kit + quantized wavetables into the
      exact 0x06 layout (header, tempo/order tables, pattern directory/data,
      wavetables, 97-entry freq, PCM increments, 16×22 volume rows, contiguous
      sample directory/data). `engine::authored_v06_bundle` became `pub(crate)`
      (visibility only; Engine path unchanged); `SONG_MAX = 0x2F00` overflow
      errors clearly; `th3::export(Th3V06)` stays refused. Tests
      `core/tests/th3_v06_serialize.rs` (4) cover structure/content parity,
      mixed-kit directory, `0x0D`/`0xF0` round-trip + re-import exact echo,
      Engine preview equality, 6809 `Player::from_image` capture and overflow.
      Docs `TH3_FORMAT.md` §0x06, `DECISIONS.md` 21.
- [x] **Emulated 0x06 UI preview (real-time, opt-in):** `Player::render_authored`
      (serializer for authored, retained raw for imported, spliced template +
      payload, shared capture pipeline) + new `PlayerError::Serialize`/
      `InvalidDuration`. UI `EngineMode { Measured, Emulated }` in the transport
      bar (0x06-only, greyed elsewhere, default Measured, reset on
      New/Open/Import, mode or target switch stops playback); emulated path
      renders one bounded 10 s in-memory buffer at host rate and feeds
      `AudioShared::emulated` alongside the measured engine/preview mixer (no
      disk cache). Full UI 225 passed / 1 ignored; core `render_authored` 2
      tests; `fx06_golden` and markers unaffected; docs `DECISIONS.md` 21,
      `UI_SPEC.md`, memory bank.
- [x] **0x06 payload ceiling raised to `$4F00` (`$3100..$7FFF`):** audit
      confirmed `$6000..$7FFF` is banked-window page 0's lower half, below the
      fixed page-6 fine-pitch table `$8000..$97FF`; the asm player saves and
      restores the page-0 startup page after its per-tick page-6 switch.
      `core/src/mc6809_player.rs` now derives `MAX_SONG_BYTES` from
      `RAM_END = fx::FINE_BASE` (`$8000`) and its boot loader writes the
      `$6000..$7FFF` tail through `BankedRam` page 0's physical backing store
      (`Cpu::load` is flat RAM only). `player_catalog.rs` `song_max` is
      `0x8000 - 0x3100`; serializer/player error text and docs (`TH3_FORMAT`,
      `PLAYER_TIMING`, `DECISIONS` 21) pin `$3100..$7FFF`. Tests:
      `player_catalog.rs` pins the ceiling derivation; `th3_v06_serialize.rs`
      adds an exact-`$4F00` synthetic song whose only audible sample bytes lie
      above `$5FFF` and asserts non-silent, identical `from_spec`/`from_image`
      DAC captures; overflow error still clear. MAME 0.289 `pro128` verified
      the same `$4F00` fixture (first non-zero playback write total cycle
      584208 vs first playback write 408909).

- [x] **Manifest-driven player catalog:** `tools/players/fx06.json` records
      the pinned blob SHA-256/code-template SHA-256, provenance, layout
      (including `song_base`/`song_limit`), boot-stop, channels, effect
      vocabulary, PCM config and banking notes; `v03.json`/`v04.json` were
      `status: "todo"` stubs and are now `status: "ready"` after the MAME probe
      below. New stdlib `tools/gen_player_catalog.py`
      validates blob bytes/SHA/geometry and regenerates
      `core/src/player_catalog.rs`, with `--check` gated in CI. Existing
      `Mc6809PlayerSpec`/`PLAYER_FX06` stay unchanged; new `PlayerProvenance`
      + `PLAYER_FX06_*` consts expose the metadata. `player_catalog` tests keep
      the old pins and add manifest-SHA / `song_max == song_limit - song_base`
      drift guards plus metadata-vs-VariantProfile checks (5/5 green, build
      warning-free; only pre-existing external `songs_conformance` failures
      remain). Docs: `tools/players/README.md`, `DECISIONS.md` 21.

- [x] **Player-none sentinel + five-entry fixture manifest (Decision 21):**
      root 2 registers `test_v06_synth.bin` with `player none` (`e373477`) and
      both conformance gates skip the player file/`INCLUDEBIN` check and
      assembly for that sentinel (`30cef21` olitracker, `c9f9458` root 2);
      manifest/disk agreement replaces the hard-coded four-entry check.
      `SONGEND EQU *` moved to column 0 so asm6809 accepts the
      `IF SONGEND>$8000 FATAL_SONGDATA_OVERLAPS_FINE_TABLE` guard; both gates
      green (`run_tests.py` exit 0, `songs_conformance` 3/3). Docs record the
      guard/ceiling sync requirement, the future `.lst` EQU cross-check
      hardening, and that the manifest now has five entries (four embedded
      songs + the manifest-only 0x06 synth bench; "four variants" entry-count
      wording is stale).

- [x] **v03/v04 ready: MAME stack/RAM probe + `$A000` payload guard (Decision
      24):** `tools/mame/probe_players.lua` ran both committed fixtures under
      MAME 0.289 `pro128` and found `S = $20B3` at boot/`S0`/every sample/final
      (no `LDS`; only balanced `PSHS D`/`ADDD ,S++`, touching `$20AF..$20B2`).
      `$9FFF` saves/restores RAM, `$A000` is I/O, and no non-`$FF` bytes sit
      above either embedded song through `$FFFF`, giving exclusive
      `song_limit = $A000` (`song_max = $4000` v03 / `$6F00` v04). Added a
      zero-byte `SONGEND EQU *` (column 0) / `IF SONGEND>$A000` / indented
      `FATAL_SONGDATA_OVERLAPS_IO` / `ENDIF` guard after the `INCLUDEBIN`
      blocks in both players (`main.asm:941-944`,
      `main_pcm_loop.asm:1243-1246`; root 2 `24994e7`); reassembly is
      byte-identical (13625 B / 5358 B fixtures), boundary synthetic
      `LOCAL_SONG` checks accept 16384/28416 and fail at +1. New
      `docs/MAME_PROBE_V03_V04.md`; `v03.json`/`v04.json` are `ready` with
      `stack_init=0x20B3`, `song_max`/`song_limit` filled and citations
      updated; `core/src/player_catalog.rs` now emits `PLAYER_V03`/`PLAYER_V04`.
      Validation: `gen_player_catalog.py --check` OK, workspace 225 UI + core
      tests green, root 2 `tests/run_tests.py` green. `mc6809_player` still
      hard-codes the fx06 `RAM_END`/banked loader, so generic v03/v04 offline
      rendering remains a follow-up.

- [x] Catalog-driven export limits + popup (close export loop):
      `th3::export_v03`/`export_v04` enforce the catalog spec's `song_max`
      (`0x4000` v03 / `0x6F00` v04; fx06 `SONG_MAX = PLAYER_FX06.song_max` with
      spec-derived window) and return a `SongTooLarge`-style error naming the
      variant limit/window; `th3::export_payload_len` measures oversize payloads
      for UI only. Export popup's catalog rows gained a `PLAYER_SPECS` engine
      select (preselected when one; none/legacy flow for 0x05), editable
      `<stem>_vXX_<engine>.bin` filename (engine updates only unedited defaults),
      live capacity indicator (yellow >90%, red oversize), and a hard export
      gate (`payload exceeds this engine's 0x....-byte limit`, greyed button).
      No serializer bytes/format change; 0x05 unchanged. Tests: core
      `export_limits.rs` (3), popup unit tests (5), app oversize export no-write;
      workspace cargo, catalog `--check`, root 2 `run_tests.py` green. Docs:
      `DECISIONS.md` 12/26, `UI_SPEC.md` Export popup, `EXPORT_MATRIX.md`.

- [x] **Note-entry refinement (decision 1 erratum) — no auto-stamped volume,
      cursor advances.** `app::enter_note` now writes only the note + the
      selected instrument: an empty (`Row::volume == None`) cell stays empty
      ("inherit" the channel's running level, `0xF` at song start — the
      engine/exporter semantics), an existing `Some(v)` is kept; the
      instrument's fixed volume is a list/editor default only.
      `app::try_enter_note` steps the cursor one row down after the write (same
      channel/column, clamped at the last pattern row, block selection
      collapsed; EDIT OFF writes nothing and moves nothing, an out-of-range
      offset is a no-op, hex entry never moves). `resolve_audition_volume` for
      `AuditionSource::Pattern` follows the same running level (cursor cell →
      last explicit volume above the cursor in that channel/pattern → `0xF`);
      only `AuditionSource::List` keeps the instrument's fixed volume, so a
      pattern preview sounds what the song plays. No model/`.olt`/TH3/timing/
      player change. Tests: `note_entry_writes_instrument_and_leaves_volume_inherited`
      (renamed), `note_entry_advances_one_row_and_collapses_the_selection`,
      `edit_off_note_entry_neither_writes_nor_moves`,
      `note_entry_clamps_the_advance_at_the_last_row`,
      `note_entry_past_the_note_range_writes_and_moves_nothing`,
      `hex_entry_never_moves_the_cursor`,
      `audition_pattern_volume_inherits_the_last_explicit_volume_above`,
      `windows::pattern::tests::note_column_note_key_advances_one_row_and_leaves_volume_inherited`,
      `note_column_note_key_writes_nothing_and_does_not_move_with_edit_off`,
      `hex_column_keys_write_and_do_not_move_the_cursor`,
      `an_empty_volume_cell_paints_the_dim_placeholder_not_a_value`;
      `volume_column_takes_a_hex_digit_after_a_typed_note` reworked for the
      advancing cursor. Workspace tests green (246 UI). Docs: `DECISIONS.md`
      decision 1 erratum, `UI_SPEC.md` Conventions / Pattern window / history.

- [x] **`Tab` (`OFF`) advances the cursor one row, like note entry.**
      `app::try_enter_off` keeps `enter_off`'s write (only the cursor row's note
      column becomes `OFF`; no instrument, no volume) and then calls
      `move_row(1, false)`: same channel and sub-column, clamped at the last
      pattern row, block selection collapsed. Guards unchanged — with EDIT OFF
      (or a focused text field / open dialog) `Tab` keeps its egui focus
      navigation and neither writes nor moves (`pattern_captures_tab`,
      `absorb_tab_focus`), and `Shift+Tab` stays unassigned/swallowed with no
      write and no move. Tests (+9, 255 UI): app
      `off_entry_writes_pause_only_and_advances_one_row` (note column and a hex
      sub-column), `off_entry_advances_one_row_and_collapses_the_selection`,
      `off_entry_clamps_the_advance_at_the_last_row`,
      `edit_off_tab_neither_writes_nor_moves`; `windows::pattern`
      `tab_writes_off_and_advances_one_row`,
      `tab_writes_off_and_advances_from_a_hex_sub_column`,
      `tab_writes_off_and_clamps_at_the_last_row`,
      `tab_with_edit_off_writes_nothing_and_does_not_move`,
      `shift_tab_with_edit_on_writes_nothing_and_does_not_move`.
      Docs: `DECISIONS.md` decision 1 erratum, `UI_SPEC.md` Keyboard (Notes /
      Data / Tab-focus), Note entry, Pattern window actions, note-entry
      refinement paragraph. UI only: no model/`.olt`/TH3/timing/player change.

- [x] **Configurable note/`OFF` advance: `edit_step` session state (default 1).**
      New `OliTrackerApp::edit_step: u8` (default `1`) replaces the hardcoded
      one-row advance: both `try_enter_note` and `try_enter_off` now call the
      shared `advance_after_entry` → `move_row(edit_step as isize, false)`
      (same channel/sub-column, clamped at `pattern_length - 1`, block selection
      collapsed). `edit_step == 0` writes the note/`OFF` and collapses the
      selection while the cursor stays on the row; `N` jumps `N` rows; overshoot
      clamps. `set_edit_step(usize)` clamps to `0..=255` (`u8::MAX`) — ready for
      a future toolbar control, **no widget added yet**. Session/UI state only:
      never in `Song`, never in `.olt`, never in an undo snapshot (the undo
      stack clones `Song`). EDIT OFF and hex entry still never move. Tests (+5,
      260 UI): `app::tests::edit_step_defaults_to_one_and_clamps`,
      `zero_edit_step_writes_and_stays_on_the_row`,
      `edit_step_jumps_multiple_rows_for_notes_and_off`,
      `edit_step_clamps_the_advance_at_the_last_row`,
      `windows::pattern::tests::note_key_and_tab_advance_by_the_edit_step`.
      Docs: `UI_SPEC.md` Keyboard (Notes/Data/Tab-focus), Note entry (new
      **Edit step** paragraph), Pattern window actions, refinement paragraph;
      `DECISIONS.md` decision 1 erratum. UI only: no core/`.olt`/TH3/timing/
      player/catalog change.

- [x] **Column-preserving `Ctrl+A` / Select All.** New pure
      `SelectionRect::expanded_to_all_rows(rows)` stretches the active
      selection to rows `0..=pattern_length - 1` while keeping its horizontal
      fields and drag direction; `OliTrackerApp::select_all` applies it to
      `selection_rect()` (collapsed cursor selects its own sub-column). Edit
      menu Select All, toolbar `Sel all` and pattern `Ctrl+A` share the method;
      focus guards untouched. Tests: one pure rect test + six app select-all
      tests (single column, partial vertical, note+ins+vol subset, full-row
      whole grid, reversed horizontal drag, repeated press) + two pattern
      key-wiring/focus-guard tests. Docs: `UI_SPEC.md` updated. UI only: no
      core/`.olt`/TH3/timing/player/catalog change.

- [x] **Orders deep clone reuses per-channel free slots.** `Song::clone_pattern_into`
      now places the copy in the channel's next **free** slot — the lowest
      pattern index of that channel that no order references for it *and* whose
      `Pattern::is_empty()` holds (empty rectangular padding), never the source
      itself and never an unreferenced pattern that still holds data. Only when
      no free slot exists does it append a fresh rectangular slot (other channels
      padded with empty patterns), and it refuses (`None`, nothing modified) once
      the pools reach `MAX_PATTERNS = 256` (the u8 order cell / `.olt`
      `pattern_count` ceiling); out-of-range stays `None`. `add_pattern`
      (`+ pattern`) and `ui::app::deep_clone_row` logic are unchanged (a cell
      that cannot be cloned keeps its original index). Result: `(00, 00, 00)`
      over a single pattern deep-clones to `(01, 01, 01)` with one new slot
      instead of `(01, 02, 03)` with three. Tests: core
      `clone_pattern_into_appends_when_no_free_slot_exists`,
      `..._reuses_per_channel_free_slots`,
      `..._never_overwrites_unreferenced_non_empty_patterns`,
      `..._respects_the_256_pattern_ceiling`; UI
      `deep_clone_order_creates_independent_patterns_per_channel` (rewritten:
      `[1, 1, 1]`, pools `+1`),
      `deep_clone_order_reuses_empty_padding_without_growing_the_pools`,
      `deep_clone_order_uses_each_channels_next_free_slot` (`[2, 1, 1]`),
      `deep_clone_order_never_overwrites_unreferenced_non_empty_patterns`,
      `deep_clone_order_keeps_the_cell_at_the_256_pattern_ceiling`, plus the
      toolbar right-click assertions (`[2, 2, 1]`, pools `+1`). Docs:
      `UI_SPEC.md` Orders deep clone + milestone narrative. No
      `.olt`/TH3/exporter/timing/player/catalog change.

## In progress
- [ ] Emulated 0x03/0x04 rollout (Decision 21): Phase A audit, then fixture
      pinning and UI/cross-validation wiring.
- [ ] Validate demo 0x03 export with the olitracker3v inspector + DCmoto.
- [ ] User smoke test of the UI audio preview (`cargo run -p olitracker-ui`).
- [ ] User smoke test of the opt-in emulated 0x06 preview: the `0x06 engine`
      radio group appears only on 0x06 (greyed elsewhere); Play an imported
      0x06 song in Measured and Emulated modes and compare; switching mode
      while playing stops transport and Play restarts on the new engine; an
      authored 0x06 song plays in Emulated mode (serializer path).
- [ ] User smoke test of the **pattern grid alignment** after the geometry
      rework: headers over their columns, block selection / playing-row band /
      cursor on the cells, at 1 and 3 effect columns, window narrower and wider
      than the grid, clicking a cell edge still selects it.
- [ ] User smoke test of the sample editor (import 8/16/24-bit + stereo WAV, drag
      selection, each operation + undo, loop toggle, Play note).
- [ ] User smoke test of the pattern key routing: on a hex column `C D E B 2 3 5 6 7`
      write the digit and stay silent; on the note column they still play; EDIT OFF
      stays silent on hex columns; the instrument/sample editors keep auditioning.
- [ ] User smoke test of **volume entry** after the `7e5ce60` fix and the
      note-entry refinement: typing a note leaves `vl` empty (`..`, inherited) and
      steps the cursor one row down; `vl` then takes `0-9 A-F` with one nibble per
      key (`0` is a real volume) and the cursor does not move.
- [ ] User smoke test of the **unsaved-changes guard**: edit a pattern (the
      window title shows `olitracker *`), then File → New / Open / Import `.bin` /
      Quit and the window X each open the "Save changes?" modal; Cancel keeps the
      song, Don't Save proceeds, Save writes then proceeds (Save As when the song
      has no path yet), and cancelling Save As aborts the action. With a clean
      song the same actions run immediately.
- [ ] User smoke test of the **Enter play mode** radio group: the transport
      bar shows "Enter plays: Play / Play here / Play order" with Play here
      selected by default; Enter starts at row 0 of the shown order / the cursor
      row of the shown order / row 0 of the shown order looping that order only
      per selection; the transport buttons still run their own action (Play
      from order 00, Play order past the shown order) and leave the radio
      alone; Enter still stops while playing and does nothing behind the
      save-changes modal.
- [ ] User smoke test of **Furnace-style order management**: the orders grid
      highlights `(shown order, pattern cursor channel)` (clicking a cell moves
      the pattern cursor to that channel; the green playing row stays on top);
      `up` / `down` and `Alt+Up` / `Alt+Down` swap the selected order (no-op at
      the ends), `dup end` appends a shallow copy, right-click on a row/cell
      deep-clones the order into fresh patterns (no dialog, Undo restores);
      typing two hex digits sets the pattern index (clamped, one undo); the two
      combo boxes switch the edit mode (Click to change / don't scroll / scroll
      horizontally / scroll vertically) and change mode (one / entire row),
      defaulting to Click to change / one; typing is ignored behind the file
      browser, a modal or a focused field.

## Backlog

- [ ] Milestone 3: pattern editor (note/ins/vol/fx).
- [ ] Milestone 4: wavetable editor (hex + drawable waveform).
- [x] Milestone 5: sample editor (load/trim/resample/quantize 0..=21) — step 8f.
- [ ] Milestone 6: hardware/DCmoto playback tests for 0x04/0x05 (exporters + byte-level tests done).
- [ ] **Audition while playing — free-channel polyphony** (design below; next item,
      the sample editor it waited for is done). Today
      `start_playback_at` calls `silence_preview()`, so the keyboard is dead while
      the song runs. Goal: keyboard voices use only the channels the song is
      **not** currently sounding — song has priority, the pattern-cursor channel
      is tried first. Hard constraint: a *read-only* engine accessor; the player,
      the timing constants, `samples_per_row` and the exports stay untouched.
      Sketch:
      1. `core::engine`: `Engine::channel_sounding(ch) -> bool` (+
         `sounding_channels() -> [bool; 3]`), a pure `&self` query over state
         `next_row`/`tick` already maintain: a channel sounds when its increment
         is non-zero (`freq` for wavetable channels, `pcm_inc` for the 0x04 PCM
         channel), its volume is non-zero (`VOLUME_TABLE[0][*]` is all zeros, so
         a volume-0 channel adds nothing to the DAC) and `!finished`. No effect on
         row scheduling, tick clocks or `Timing`.
      2. `core::preview`: give each `Voice` a `channel: usize`; add
         `trigger_on(channel, …)` / `trigger_gated_on(…)`, `release_channel(ch)`,
         `slot_channel(slot)` and `set_busy([bool; 3])` (a voice whose channel
         became busy stops contributing). At most one voice per channel, so the
         preview can only ever claim the free channels' budget: song ≤ 63 by
         construction, preview only on free channels => the sum is already ≤ 63
         and `mix_tick`'s `min(63)` stays a pure safety net.
      3. `ui::audio::AudioShared::next_dac`: hand the engine's mask to the preview
         before mixing (once per buffer — the lock makes it stable for the whole
         buffer), so the song takes a channel back without the UI thread.
      4. `ui::app`: `preview_note_on` picks a free channel — `cursor_channel()`
         first, then the remaining ones — and returns `None` with a status hint
         ("all channels busy") when none is free; `start_playback_at` stops
         calling `silence_preview()` and reconciles instead (voices on channels
         the song now sounds are dropped). `held_keys` keeps the channel so a
         key-up releases exactly that voice.
      5. Tests: core (`channel_sounding` for empty / OFF / volume-0 / finished;
         per-channel allocate, reject, release; one voice per channel), ui (song
         + preview never exceeds 63; a voice on a channel the song takes goes
         silent; cursor-channel-first allocation; key-up after a takeover does not
         cut the song).
      Open decision inside the item: a preview voice on a channel the song takes
      over is either **released** (the key must be re-pressed) or **muted and
      resumed** when that channel frees up again (OFF / empty rows). Proposal:
      release — predictable and cheap; "resume" needs per-voice ducking state.
      Side note: 0x05 has no instrument/volume columns, so per-channel takeover
      there is purely frequency based.
- [ ] CoCo target preset (needs CoCo player addresses first; new variant `0x07`
      or later — `0x06` is the experimental Thomson fx player).
- [ ] Toolchain: move to rustc >= 1.85 (removes the pinned dependencies and
      allows eframe 0.29+ with `DragValue::range`).
