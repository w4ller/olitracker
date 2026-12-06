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
      MO6/TO8), frozen-variant rule, CoCo = future 0x06+.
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

## In progress

- [ ] Validate demo 0x03 export with the olitracker3v inspector + DCmoto.
- [ ] User smoke test of the UI audio preview (`cargo run -p olitracker-ui`).

## Backlog

- [ ] Milestone 3: pattern editor (note/ins/vol/fx).
- [ ] Milestone 4: wavetable editor (hex + drawable waveform).
- [ ] Milestone 5: sample editor (load/trim/resample/quantize 0..=21).
- [ ] Milestone 6: TH3 0x04 and 0x05 exporters + hardware tests.
- [ ] Song save/load (serde + rmp-serde).
- [ ] CoCo target preset (needs CoCo player addresses first; new variant 0x06+).
- [ ] Toolchain: move to rustc >= 1.85 (removes the pinned dependencies and
      allows eframe 0.29+ with `DragValue::range`).

