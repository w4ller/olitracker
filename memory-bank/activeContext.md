# Active context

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
- `docs/EXPORT_MATRIX.md` (new, authoritative): variant 0x03→`main.asm`,
  0x04→`main_pcm_loop.asm`, 0x05→`main_simple.asm`, all MO6/TO8; frozen-variant
  rule; CoCo = future 0x06+ with a new exporter + new 6809 player reusing the
  Rust synthesis core.
- docs/THOMSON_DAC.md and docs/TH3_FORMAT.md (authoritative references).
- `.clinerules/` (00-project.md = hard constraints, 01-conventions.md =
  git/workflow/style) + memory bank.
- `cargo build --workspace --all-targets` and `cargo test -p olitracker-core`
  pass with **no warnings** (3 tests: TH3 0x03 structure, DAC render, loop).
  `Cargo.lock` is committed.
- `core/examples/export_demo.rs` writes `demo_v03.bin` (345 bytes) to the
  workspace root via `olitracker_core::th3::export`; committed as the reference
  artifact for the olitracker3v inspector / DCmoto checks.

## Not verified yet (needs the user)

- **Audio was not smoke-tested here** (no desktop session). Run
  `cargo run -p olitracker-ui`, press Play: the built-in demo arpeggio should
  loop; Stop should silence it. The default song is seeded with that arpeggio
  (`preview_song()` in `ui/src/main.rs`) because the pattern editor does not
  exist yet (milestone 3).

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

1. User smoke test: `cargo run -p olitracker-ui` (Play/Stop audio).
2. Verify the committed `demo_v03.bin` (345 bytes, magic `TH3\x03`, 1 order,
   1 tempo event) in the olitracker3v inspector (green banner expected), then
   on DCmoto with main.asm.
3. Milestone 3: pattern editor widget (keyboard-driven, Furnace-style).
4. Optional: re-evaluate eframe 0.29 once a newer toolchain is available.

## Open decisions

- Effect set for the tracker UI: start with 0x0D (break) and 0xF0 (BPM),
  which are the only ones the players understand today.
- Live song edits while previewing: currently the engine holds a snapshot and
  the stream is rebuilt on Play; a command channel / `Arc<Mutex>` hot-reload is
  postponed to milestone 3 (pattern editor).
- Song file format: MessagePack via rmp-serde planned (serde not added yet).


