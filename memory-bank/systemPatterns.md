# System patterns

## Architecture

- Cargo workspace: `core` (headless, std-only) + `ui` (eframe/egui).
- The DAC engine lives in `core::engine` and is used both by headless tests
  (WAV render) and by real-time preview — one source of truth.
- `Engine` owns an `Arc<Song>` snapshot (not a borrow), so it can be moved into
  the cpal audio callback. `Engine::new(song, host_rate, loop_playback)` — UI
  preview passes `loop_playback = true`, headless render passes `false`.
- `AudioShared::emulated` (UI mixer) is the bounded one-shot buffer for the
  opt-in 0x06 emulated preview: no live row playhead and no per-channel mute;
  the measured `Engine` stays the default and owns both.
- Audio output (`cpal`) lives only in `ui`; `core` stays std-only. The UI writes
  the engine's mono signal into every device channel and supports f32/i16/u16.
- Variant IDs, players and machines are bound by `docs/EXPORT_MATRIX.md`. A
  frozen variant is never modified for new hardware: allocate the next ID, add
  an exporter path and a new 6809 player, reuse the Rust synthesis core.

## Module map (core)

| Module   | Role |
|----------|------|
| `song`   | Data model: Song, Pattern, Row, Instrument (Wavetable 256B / Sample <=65535B), Target (0x03/0x04/0x05). |
| `freq`   | 97-entry frequency tables (ref note 36, per-variant ref values), PCM 16.16 increment (root note 51). |
| `volume` | 16x22 volume attenuation table, bit-identical to thomsonCommon.cpp. |
| `engine` | Tick-based 6-bit DAC synthesis (C_LOOP clock, zero-order hold, 16-bit phase accumulators; row clock = frozen `samples_per_row`+`NextRow`). |
| `mc6809` | Std-only 6809 CPU + banked-window RAM model (page register, `BANK_READ_FAKE`) used by the offline player renderer. |
| `mc6809_player` | Runs a pinned 0x06 player image in `mc6809`: boots the payload, captures DAC writes with cycle timestamps, resamples to host rate (`render_song` / `render_authored`). |
| `player_catalog` | Manifest-driven compile-time catalog of pinned player blobs (`tools/players/*.json` -> `tools/gen_player_catalog.py --check` in CI). `Mc6809PlayerSpec`/`PLAYER_FX06` embed the fx06 fixture (`$2100` code, `$3100..$7FFF` payload, `SONG_MAX = 0x4F00`); generated `PLAYER_FX06_*` consts carry SHA/provenance/boot-stop/channel/effect/PCM/banking metadata. |
| `metronome` | Ideal row clock on the 1 MHz CPU-cycle timebase (fractional accumulator, host-rate independent). Musical clock, decoupled from the frozen `samples_per_row`. |
| `th3`    | TH3 exporter for authored songs: frozen 0x03 / 0x04 / 0x05 exporters plus the `Target::Th3V06` dispatch (Decision 27); every catalog variant is gated by `enforce_payload_window` (`spec_for_variant(..).song_max`), 0x05 stays unlimited; imported 0x06 is refused (`Song::th3_v06` verbatim). |
| `th3_v06` | TH3 0x06 serializer for authored songs (Decisions 21 / 27); no disk I/O; `serialize_v06` = unchecked core + catalog payload gate, `SONG_MAX = PLAYER_FX06.song_max = 0x4F00`; refuses imported (verbatim) 0x06 tables. |
| `wav`    | Minimal 16-bit mono WAV writer for headless tests. |

## Encoding patterns worth knowing

- Pattern records are state-based: each record carries the *running*
  note/instrument/volume (inherit semantics), then RLE (`repeat = runLen-1`;
  explicit-note and break rows always open a record).
- Pattern directory stores physical record counts; offsets patched after the
  data pass, absolute from file start, big-endian everywhere.
- Note 96 = pause/OFF is always in the used-notes list; volume 15 is always in
  the used-volumes list, referenced or not (a record repeats the running level,
  so the rows before the first volume cell index that block).
- Mixer budget: 3 channels x 21 = 63 = 6-bit full scale. Never clip.

## Audio-only state (channel mute)

- **State that is not song data never enters `Song`.** The per-channel mute lives
  in `Engine.muted` (core) and `OliTrackerApp.mute` (UI session); it is not in
  the `.olt`, not in the undo stack and not visible to any exporter (they take a
  `Song`). Same rule as `AuditionSource`, `export_dir`, the browser directories
  and the editor view state.
- **Mute at the mix, never at the state machine.** `Engine::tick` still computes
  each channel's amplitude and only skips adding it to `mix`. Anything that
  gates *playing* (skipping `next_row`, freezing a channel's phase, switching the
  0x04 tick clock, dropping effects) would change timing — the tests
  (`core/tests/channel_mute.rs`) pin the playhead sequence, the finish frame and
  the "unmute resumes in phase" property to catch that regression.
- **UI -> live engine path:** every playback action rebuilds the `Engine`, so the
  mask is copied in at start (`apply_mutes`); a toggle while playing writes
  through `Arc<Mutex<AudioShared>>` (`try_lock` in the callback keeps that safe).
  `AudioShared::is_silent` deliberately ignores the mute: it skips `next_dac`
  entirely, which would freeze the playhead.
- **Painted icons, not glyphs:** egui's default font has no speaker symbol, so
  the header toggle is drawn from `speaker_shapes` (pure geometry, unit-tested
  for staying inside its cell) and added by a `Painter` in `speaker_toggle`.

## Timing patterns

- **Two clocks stay separate.** The player/export clock (frozen integer
  `samples_per_row`, incl. `NextRow` overhead) drives `engine` and `th3`; the
  ideal clock (`core::metronome`, `ideal_row_cycles = 60e6/(4*bpm)`) models the
  exact musical row time, host-rate independent.
- `Timing::effective_bpm(spr) = 15e6 / (spr*tick + row_overhead)` reports the
  player's real tempo; the UI shows it next to the requested BPM. It reads the
  exact integer from the bin via `th3::tempo_samples_per_row`.
- `TempoMode` selects only the `samples_per_row` derivation: `Legacy`
  (frozen, default, byte-identical) vs `Exact` (opt-in, matches ideal row time).
- `tick_tuning` / `overhead_tuning` (default 1.0) affect only the diagnostic and
  `Exact`, never the frozen export. `tools/calibrate.py` mirrors `Timing` and
  guards drift via the 775/622/938 @120 BPM anchors.
