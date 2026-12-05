# System patterns

## Architecture

- Cargo workspace: `core` (headless, std-only) + `ui` (eframe/egui).
- The DAC engine lives in `core::engine` and is used both by headless tests
  (WAV render) and by real-time preview — one source of truth.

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
