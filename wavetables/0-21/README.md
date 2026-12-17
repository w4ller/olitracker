# Default wavetables

Drop raw wavetable files here (or in a sibling range folder) to add them to the
**Wavetables** list. They are loaded when the UI starts. No rebuild is needed.

## Folder name = value range

A range folder is named `0-<max>`, where `<max>` is a positive decimal number:
`0-21` holds DAC-native `0..=21` tables; a future `0-31` folder holds
higher-resolution tables. Folders with any other name are ignored.

`<max>` becomes the wavetable's `height`. The usual quantizer
(`quantize_wavetable`) rescales it to the current target's per-channel maximum
(21 for TH3 0x03/0x04/0x05), so a `0-21` table exports exactly as written and a
`0-31` table is scaled down for current targets.

## File format

- One `<name>.bin` per wavetable; the file stem is the wavetable name.
- Exactly **256 bytes** (`WAVE_LEN`), one byte per point, in order.
- Every byte is an unsigned value in `0..=<max>`.
- Only `*.bin` files are read (extension case-insensitive); this `README.md` and
  other files are ignored.

A file of the wrong size or with a byte above `<max>` is skipped, not fatal; the
status bar reports the first skipped file and the count.

Example (a 256-byte `0-21` sine in `wavetables/0-21/sine.bin`):

```sh
python3 - <<'PY'
import math
open("wavetables/0-21/sine.bin", "wb").write(bytes(
    round(10.5 + 10.5 * math.sin(2 * math.pi * i / 256)) for i in range(256)
))
PY
```

## Ordering and names

Range folders load by `<max>` ascending, then files by stem ascending. The
built-in `square` is always index 0; discovered tables follow it. When the same
stem exists in two range folders, the later one (higher `<max>`) becomes
`<stem>@<max>` (e.g. `sine@31`); further collisions get `-2`, `-3`, ... so names
and indices stay stable across saves.

Discovered tables are appended to **new** projects (File → New) and the startup
preview song, after `square`. No instruments are created for them: instrument 0
still uses `square`. Opening or importing a song never merges them in — a song
keeps exactly the wavetables saved in its `.olt`.

## Where the app looks

First existing folder wins:

1. `$OLITRACKER_WAVETABLES` (when set, it is authoritative — no fallback)
2. `./wavetables` (current working directory)
3. `<repo>/ui/wavetables`
4. `<repo>/wavetables` (workspace root)

A missing or empty folder simply leaves the built-in `square`, silently.
