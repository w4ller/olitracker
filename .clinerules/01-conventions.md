# Conventions

## Language

- Everything in files is in English: code, comments, docs, commit messages.
- The chat with the user may stay in Italian.

## Git

- Small commits, one milestone (or sub-step) each.
- memory-bank/ and .clinerules/ are versioned in git, never in .gitignore.

## Workflow

- Work in small verifiable steps: implement -> `cargo test` -> commit.
- Keep TODO markers explicit, e.g. `TODO(loop): ...`, `TODO(fx): ...`.
- After each significant task update memory-bank/activeContext.md and
  memory-bank/progress.md.
- Timing changes: never mix the two clocks. `samples_per_row` (player/export) is
  frozen; use `core::metronome` for anything musical. New tempo behaviour goes
  behind `TempoMode`, keeping `FurnaceCompat` the default. After any timing
  change, `python3 tools/calibrate.py` must agree with `engine.rs` and
  `cargo test -p olitracker-core` must pass.

## Style

- No unsafe code.
- Prefer explicit integer types (u8/u16/u32) that match the binary format.
- Big-endian writes only via the write16be/patch16be helpers in th3.rs (the
  TH3 format is big-endian). The only exception is core/src/wav.rs, which must
  stay little-endian: RIFF/WAV is LE by spec.
