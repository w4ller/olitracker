# Vendored asm6809 listings

`tools/vendor/asm/` holds the three asm6809 listings that
`tools/gen_profiles.py` measures to produce `core/src/variant/measured.rs`:

| File                | Player           | TH3 variant |
|---------------------|------------------|-------------|
| `main.lst`          | `main.asm`       | `0x03`      |
| `main_pcm_loop.lst` | `main_pcm_loop.asm` | `0x04`   |
| `main_simple.lst`   | `main_simple.asm` | `0x05`     |

They are committed so `python3 tools/gen_profiles.py --check --source vendor`
runs with no `olitracker3v_asm` checkout at all (GitHub CI). The commit they
were produced from lives in [`asm/COMMIT`](asm/COMMIT); `measured.rs` records a
SHA-256 over the **code region** of the three files (every line before the
`SONGDATA:` label that starts the embedded song payload) and `--check` compares
that hash, so neither an unrelated asm commit nor a different song payload can
fail the check — only changed player code can.

## How they were produced

From a clean checkout of the commit in `asm/COMMIT` (tracked files only — the
personal test songs the players `INCLUDEBIN` are *not* in the repository):

```sh
git clone <olitracker3v_asm> /tmp/asmclean
git -C /tmp/asmclean checkout -q "$(cat tools/vendor/asm/COMMIT)"
cd /tmp/asmclean
asm6809 main.asm          -o main.bin          -l main.lst
asm6809 main_pcm_loop.asm -o main_pcm_loop.bin -l main_pcm_loop.lst
asm6809 main_simple.asm   -o main_simple.bin   -l main_simple.lst
```

`asm6809 2.17` (the version the measured numbers were calibrated with).

### The embedded song payload

Each player ends with `ORG $6000` (0x03/0x05) or `ORG $3100` (0x04) and an
`INCLUDEBIN` of the author's private test song. A listing contains that payload
as hex text, so the vendored listings are built with **zero-filled placeholder
files of the expected names** in place of the songs (the sources are untouched):

| Player            | `INCLUDEBIN` name       | Placeholder |
|-------------------|-------------------------|-------------|
| `main.asm`        | `provafade.bin`         | 908 zero bytes |
| `main_pcm_loop.asm` | `bettyslament2.2.bin` | 1024 zero bytes |
| `main_simple.asm` | `thurrican3vsimple.bin` | 1024 zero bytes |

This is content-neutral: the payload sits after all code and labels, so every
address and every instruction in the listing is the byte-for-byte same as a
build with the real song. Verified at vendoring time:

- listings built with the real song and with a different-length placeholder
  differ **only** on the `INCLUDEBIN` line payload;
- the measured numbers are unchanged (`0x03` 160/303.5/518, `0x04`
  200/390.5/653, `0x05` 130/177/275 — exactly what `measured.rs` held before
  the listings were vendored).

**No personal song bytes are in this directory.** If a re-vendor is done,
re-check it: a long hex needle taken from the song must not appear in any
`.lst`.

## Refreshing after an asm change

On a machine with the sibling checkout:

```sh
python3 tools/gen_profiles.py --vendor   # copy the live .lst + write COMMIT
python3 tools/gen_profiles.py            # rewrite measured.rs
python3 tools/gen_profiles.py --check    # must be OK
```

`--vendor` refuses to run unless the sibling listings exist; it is the only way
this directory is updated, so the provenance stays a single documented step.
