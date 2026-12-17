# olitracker

Furnace-style music tracker in Rust for 6-bit DAC retro machines
(Thomson MO6/TO8 first, Tandy Colour Computer later), cross-platform
for Windows, macOS and Linux.

It produces `.bin` song files in the TH3 format that are **byte-compatible**
with the olitracker3v Furnace exporters, so the existing 6809 players
(`main.asm`, `main_pcm_loop.asm`, `main_simple.asm`) and the HTML inspector
can be used unchanged.

## Layout

| Path            | Contents |
|-----------------|----------|
| `core/`         | Headless crate: song model, 6-bit DAC engine, TH3 exporter, WAV writer. std-only, no external dependencies. |
| `ui/`           | egui/eframe frontend (desktop, native for Win/Mac/Linux). |
| `wavetables/`   | Optional user default wavetables: raw 256-byte `.bin` files under a `0-<max>/` range folder (see `wavetables/0-21/README.md`). |
| `docs/`         | THOMSON_DAC.md (hardware model), TH3_FORMAT.md (byte-level format reference), EXPORT_MATRIX.md (variant → player → machine), PLAYER_TIMING.md (measured 6809 tick/overhead cycle audit). |
| `.clinerules/`  | Cline project rules: `00-project.md` (hard constraints), `01-conventions.md` (git/workflow/style). |
| `memory-bank/`  | Cline memory bank (versioned in git, never in .gitignore). |

## Build and test

```sh
cargo build          # builds core + ui
cargo test -p olitracker-core   # headless render + TH3 structure tests
cargo run -p olitracker-ui      # launches the desktop app
```

## Development workflow (Cline + DeepSeek)

Small, verifiable milestones. After each milestone: `cargo test`, then commit.
The TH3 output is validated with the olitracker3v inspector (green banner)
and on DCmoto / real hardware with the matching player.

1. [x] Workspace skeleton, docs, rules, memory bank, core model + engine + 0x03 exporter
2. [x] Real-time preview in the UI (cpal) driven by `olitracker_core::engine::Engine`
3. [ ] Pattern editor (note / instrument / volume / effect)
4. [x] Wavetable editor (hex view + drawable waveform canvas)
5. [x] Sample editor (WAV import, trim / reverse / gain / fades, quantize to 0..=21)
6. [ ] Exporter variants 0x04 and 0x05 + end-to-end hardware tests
