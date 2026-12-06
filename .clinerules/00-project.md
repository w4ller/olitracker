# Project rules — olitracker

## Purpose

olitracker is a Furnace-style music tracker in Rust for 6-bit DAC retro
machines (Thomson MO6/TO8 first). Its exports must be **byte-compatible**
with the olitracker3v TH3 format (docs/TH3_FORMAT.md) so the existing 6809
players and inspector keep working unchanged.

## Workspace (three roots)

| # | Root | Path | Mode |
|---|------|------|------|
| 1 | olitracker (this project, Rust) | `/home/lucatognazzi/projects/personal/retro/olitracker` | **read/write** — rules and memory bank live here |
| 2 | olitracker3v_asm (6809 players + inspector) | `/home/lucatognazzi/projects/personal/retro/olitracker3v_asm` | **READ-ONLY reference** |
| 3 | furnace (fork with the `thomsonBin*.cpp` exporters) | `/home/lucatognazzi/projects/personal/furnace` | **READ-ONLY reference** |

- **Writes go only to root 1.** Roots 2 and 3 are separate git repos owned by
  the user: never edit them. If a change there looks necessary, report it and
  let the user decide.
- **Ground truth is split** and must not be silently reconciled:
  - player runtime behaviour (cycle counts, runtime semantics) -> the ASM
    source in root 2;
  - `.bin` / TH3 layouts -> `docs/TH3_FORMAT.md` in root 1.
  If the two disagree, report the conflict and change **neither**.
- Do not confuse the roots with the look-alike copies that also live under
  `retro/`: `olitracker3v` (old app), `olitracker3v_asm (copia)`,
  `olitrackerv3_asm (copia)`, `olitrackerbk`, `olitracker_2v`. Always use the
  absolute paths above.
- Note: root 2 has a player file with a space in its name
  (`main_pcm_loop _fx.asm`) — quote paths in shell commands.

## Hard constraints

- The TH3 layouts in docs/TH3_FORMAT.md are authoritative and FROZEN:
  they mirror released players. Never alter layout or semantics. If a change
  is needed, it requires a new variant ID — which is out of scope unless the
  user explicitly asks for it.
- Timing constants (C_LOOP, OVERHEAD, TEMPO_COMP, freq reference values) are
  intentional per variant. Never unify or "clean them up".
- `core` stays headless and std-only: no external crate may be added to
  `olitracker-core` without explicit user approval. UI/audio crates
  (eframe, cpal, rfd, hound, symphonia, serde) belong to `olitracker-ui`.
- All audio behavior must follow docs/THOMSON_DAC.md: tick clock, zero-order
  hold, 16-bit phase accumulators, 0..=21 amplitudes, 3x21=63 mix budget.
- Toolchain is fixed at **rustc/cargo 1.75** (`rust-version` in Cargo.toml)
  and cannot be upgraded on the dev machine (no rustup). Consequences:
  - `eframe` stays at **0.27** (0.28+ needs rustc 1.76). No `DragValue::range`,
    no fallible `run_native` closure.
  - `Cargo.lock` is committed and several transitive crates are pinned to
    versions that still build on 1.75 / pre-edition-2024 (url, ahash,
    indexmap, thiserror, polling, tokio, wayland-*, home, tempfile, ...).
    Do not run `cargo update` and do not regenerate the lockfile.
  - Raising the MSRV is a user decision, not an implementation detail.

## Testing

- After every change: `cargo test -p olitracker-core` must pass.
- Any change to `core/src/th3.rs` must keep the structure-size test green and
  must be validated against docs/TH3_FORMAT.md byte tables.
