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

## In progress

- [ ] Validate demo 0x03 export with the olitracker3v inspector + DCmoto.

## Backlog

- [ ] Milestone 2: cpal real-time preview in ui.
- [ ] Milestone 3: pattern editor (note/ins/vol/fx).
- [ ] Milestone 4: wavetable editor (hex + drawable waveform).
- [ ] Milestone 5: sample editor (load/trim/resample/quantize 0..=21).
- [ ] Milestone 6: TH3 0x04 and 0x05 exporters + hardware tests.
- [ ] Song save/load (serde + rmp-serde).
- [ ] CoCo target preset (needs CoCo player addresses first).
- [ ] Toolchain: move to rustc >= 1.85 (removes the pinned dependencies and
      allows eframe 0.29+ with `DragValue::range`).

