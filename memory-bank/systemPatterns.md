# System patterns

## Architecture

- Cargo workspace: `core` (headless, std-only) + `ui` (eframe/egui).
- The DAC engine lives in `core::engine` and is used both by headless tests
  (WAV render) and by real-time preview — one source of truth.
- `Engine` owns an `Arc<Song>` snapshot (not a borrow), so it can be moved into
  the cpal audio callback. `Engine::new(song, host_rate, loop_playback)` — UI
  preview passes `loop_playback = true`, headless render passes `false`.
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
| `engine` | Tick-based 6-bit DAC synthesis (C_LOOP clock, zero-order hold, 16-bit phase accumulators). |
| `th3`    | TH3 exporter. 0x03 implemented (scan -> tempo table -> patterns+RLE -> header/sections). 0x04/0x05 TODO. |
| `wav`    | Minimal 16-bit mono WAV writer for headless tests. |

## Encoding patterns worth knowing

- Pattern records are state-based: each record carries the *running*
  note/instrument/volume (inherit semantics), then RLE (`repeat = runLen-1`;
  explicit-note and break rows always open a record).
- Pattern directory stores physical record counts; offsets patched after the
  data pass, absolute from file start, big-endian everywhere.
- Note 96 = pause/OFF is always in the used-notes list; volume 15 is always
  in the used-volumes list.
- Mixer budget: 3 channels x 21 = 63 = 6-bit full scale. Never clip.
