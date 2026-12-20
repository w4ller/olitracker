# Export matrix — variant IDs → 6809 player → machine

Authoritative mapping between a TH3 **variant ID** (byte 3 of the file, see
[TH3_FORMAT.md](TH3_FORMAT.md)), the 6809 player that consumes it, the
machines it targets, and the name the original olitracker3v exporter gives the
output file. If any of these four values disagree, this table wins and the code
is wrong.

| Variant | Channels                          | Player              | Exporter output       | Machines               |
|---------|-----------------------------------|---------------------|-----------------------|------------------------|
| `0x03`  | 3 wavetable + volume + instruments | `main.asm`          | `thomson3ch.bin`      | Thomson MO6 / TO8      |
| `0x04`  | 2 wavetable + 1 PCM (loop capable) | `main_pcm_loop.asm` | `thomson2ch1pcm.bin`  | Thomson MO6 / TO8      |
| `0x05`  | 3 wavetable, no volume column      | `main_simple.asm`   | `thomson3chsimple.bin`| Thomson MO6 / TO8      |

All three players are 6809 code driving the Thomson 6-bit DAC through the
gate-array port; the hardware model (tick clock, zero-order hold, phase
accumulators) is described in [THOMSON_DAC.md](THOMSON_DAC.md) and is identical
across the three variants. Only the byte layout and the per-frame work differ.

## Freeze rule

The rows above are **frozen**. A variant ID is bound to one player binary and
one byte layout because released `.bin` files, the players and the HTML
inspector already depend on that pairing. Therefore:

- Never change the layout, field meaning or timing constants of an existing
  variant to support new hardware or new features.
- Need something new? Allocate the **next free variant ID** (a new row in this
  table), write a new exporter path in `core/src/th3.rs` and ship a matching
  6809 player. That is a user-approved decision, not an implementation detail.
- Raising/lowering the numbers in [TH3_FORMAT.md](TH3_FORMAT.md) is never
  allowed as a "cleanup".

## Variant IDs beyond 0x05

`0x06` is **already claimed**: the experimental Thomson fx player
`main_pcm_loop_fx06.asm` (exporter counterpart `thomsonBin2ch1pcmFx.cpp`, asm
branch `th3-06-fx`) uses it. Its layout is documented as *experimental* in
[TH3_FORMAT.md](TH3_FORMAT.md). It is neither frozen nor an export target:
olitracker implements a **read-only importer and preview** (`Target::Th3V06`,
a `VariantProfile`, the tick simulator in `core::fx`, imported tables in
`Song::th3_v06` when present, and canonical synthesized assets for an authored
song) but **no exporter** — `th3::export(Th3V06)` refuses it. Authored 0x06
channel 2 supports wavetable and PCM sample instruments; sample instruments
resolve through `Song::samples` into a synthesized kit at `Engine::new`
(imported files keep their own tables/samples). The next free ID is therefore
`0x07`.

## Adding a machine (example: Tandy Colour Computer)

The CoCo also has a 6-bit DAC and could run olitracker songs, but it has a
different memory map, a 6809 with different I/O for the DAC latch, and its own
DOS conventions. It therefore gets:

- a **new variant ID** (next free slot: `0x07` and up — `0x06` is the
  experimental Thomson fx player, see above),
- a **new 6809 player** (addresses and DAC writes differ from the Thomson
  gate array),
- the **same Rust synthesis core** — `core::engine` and the `freq`/`volume`
  tables are hardware-independent and are reused as-is; only the exporter
  layout and the player assembly are new.

CoCo is explicitly **out of scope** for current milestones; it is recorded here
so nobody "extends" 0x03/0x04/0x05 for it.

## Current implementation status

| Variant | Exporter (`core::th3`) | Playback (`core::engine`) | UI preview |
|---------|------------------------|---------------------------|------------|
| `0x03`  | implemented            | implemented               | yes (cpal) |
| `0x04`  | implemented            | implemented               | yes (cpal) |
| `0x05`  | implemented            | implemented               | yes (cpal) |
| `0x06`  | refused (experimental) | preview-only (imported or authored) | yes (experimental; imported tables verbatim + authored canonical) |

All three exporters are implemented and byte-level tested (structure size,
committed-file snapshots, Legacy/Exact tempo-table-only diff) in
`core/tests/export_variants.rs`. 0x04 and 0x05 still need a real-hardware /
DCmoto playback check (see `memory-bank/progress.md`); the DAC engine already
synthesises all three targets, so UI preview works for any selected target.
