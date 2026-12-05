# Active context

## Current state

Milestone 1 (skeleton) is complete and the workspace is green:

- Project renamed `thomtracker` -> `olitracker` (crates `olitracker-core`,
  `olitracker-ui`, imports, window title, README, docs, memory bank).
- Workspace, core (model/freq/volume/engine/th3 0x03/wav) + ui (eframe skeleton
  with transport panel: target, BPM, pattern length; pattern grid stub).
- docs/THOMSON_DAC.md and docs/TH3_FORMAT.md (authoritative references).
- `.clinerules/` (00-project.md = hard constraints, 01-conventions.md =
  git/workflow/style) + memory bank initialized/updated.
- `cargo build` and `cargo test -p olitracker-core` pass with no warnings
  (2 tests: TH3 0x03 structure + DAC render). `Cargo.lock` is committed.
- `core/examples/export_demo.rs` builds the demo song (16-row C major
  arpeggio, Th3V03, 120 BPM — same fixture as the test) and writes
  `demo_v03.bin` to the workspace root via `olitracker_core::th3::export`.
  Regenerate with `cargo run -p olitracker-core --example export_demo`; the
  produced `demo_v03.bin` (345 bytes) is committed as the reference artifact
  for the olitracker3v inspector / DCmoto checks. The output path is resolved
  from `CARGO_MANIFEST_DIR`, so it does not depend on the shell's CWD.

## Toolchain constraints (important)

The machine has rustc/cargo **1.75.0** (no rustup); both crates declare
`rust-version = "1.75"` (inherited from `[workspace.package]`), so:

- `ui` uses **eframe 0.27** (0.28+ requires rustc 1.76). API notes for 0.27:
  `use eframe::egui;`, `DragValue::clamp_range`, `run_native` closure returns
  `Box<dyn App>` directly.
- Several transitive crates were pinned in `Cargo.lock` because their current
  releases need rustc >= 1.76 or edition 2024 (`home`, `tempfile`, `url`,
  `ahash`, `num_enum`, `indexmap`, `thiserror`, `rustc-hash`, `polling`,
  `async-lock`, `async-signal`, `jobserver`, `smithay-clipboard`,
  `wayland-protocols*`, `wayland-scanner`, `quick-xml`, `tokio`, `uds_windows`).
  If the lockfile is regenerated from scratch these will have to be re-pinned
  (or the toolchain upgraded to 1.85+, after which eframe 0.29+ becomes possible).

## Next steps (in order)

1. Verify the committed `demo_v03.bin` (345 bytes, magic `TH3\x03`, 1 order,
   1 tempo event) in the olitracker3v inspector (green banner expected), then
   on DCmoto with main.asm.
2. Milestone 2: real-time preview in ui via cpal, feeding Engine on the audio
   thread (song snapshot shared via Arc/Mutex or command channel — decide).
3. Milestone 3: pattern editor widget (keyboard-driven, Furnace-style).
4. Optional: re-evaluate eframe 0.29 once a newer toolchain is available.

## Open decisions

- Effect set for the tracker UI: start with 0x0D (break) and 0xF0 (BPM),
  which are the only ones the players understand today.
- Song file format: MessagePack via rmp-serde planned (serde not added yet).

