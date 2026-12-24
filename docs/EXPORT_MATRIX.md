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

## Variant 0x06 (experimental; authored export target)

`0x06` is **already claimed** by the experimental Thomson fx player
`main_pcm_loop_fx06.asm` (exporter counterpart `thomsonBin2ch1pcmFx.cpp`, asm
branch `th3-06-fx`). Its layout is documented as *experimental* in
[TH3_FORMAT.md](TH3_FORMAT.md). It is **not frozen**. Since Decision 27 it is
also an **experimental export target for authored songs**: `th3::export(Th3V06)`
runs the serializer below behind the catalog payload window (`0x4F00`). Imported
0x06 songs keep their tables verbatim and are never re-exported. The next free ID
is therefore `0x07`.

- **Raw imported bytes:** `Song::v06_raw: Option<Arc<[u8]>>` retains the exact
  imported 0x06 container bytes (set by `import_th3` for variant 0x06 only). It
  is in-memory only and is never written to `.olt`: the `[th3_v06]` tables
  round-trip, but raw bytes are available again only by re-importing the `.bin`.
- **Serializer (Decision 21; export path since Decision 27):**
  `core::th3_v06::serialize_v06(song)` packs the canonical authored assets/kit
  plus quantized wavetables into the exact 0x06 container layout in memory. It
  performs no disk I/O; the public helper wraps the unchecked core in the
  catalog payload gate (`th3::enforce_payload_window`), and `th3::export` /
  `th3::export_with_report` dispatch `Target::Th3V06` to it. Imported 0x06 songs
  are refused by the serializer (their tables stay verbatim). Authored channel 2
  supports wavetable and PCM sample instruments through the same canonical kit
  as the measured engine.
- **Emulated preview:** `EngineMode::Emulated` is an opt-in, per-session
  transport toggle offered whenever `PLAYER_SPECS` has a spec whose `variant`
  matches the song target (currently 0x03, 0x04 and 0x06; 0x05 has no player).
  Default `Measured`; the radio is greyed when no spec matches; reset on
  New/Open/Import and every target change; switching while playing stops
  playback. It renders the matched real 6809 player in memory for a bounded
  **10 s** buffer at host rate via `Player::render_authored` (retained raw bytes
  when they match the spec's variant, otherwise `th3::export` — the frozen
  exporters for 0x03/0x04, the serializer for authored 0x06), then feeds
  `AudioShared::emulated`; nothing is cached on disk. Payload limits come from
  the selected spec and oversized payloads are refused with that spec's limit.
  The buffer is one-shot, has no live row playhead and is a full mix, so
  per-channel mute remains measured-only; the measured `Engine` stays the
  default path.
- **Player catalog:** `core::player_catalog::Mc6809PlayerSpec` / `PLAYER_FX06`
  embeds the pinned fixture blob (`spike_6809_main_pcm_loop_fx06.bin`, SHA-256
  `acb60526…`; its 4096-byte code template has SHA-256 `548d7c9c…`) and pins
  the emulator
  memory layout: image base `$2100`, payload base `$3100`, `SONG_MAX = 0x4F00`
  (`$3100..$7FFF`, with `$6000..$7FFF` in banked-window page 0 below the fixed
  `$8000..$97FF` fine-pitch table), and DAC port `$A7CD`.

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
| `0x03`  | implemented            | implemented               | yes (cpal; opt-in emulated 6809) |
| `0x04`  | implemented            | implemented               | yes (cpal; opt-in emulated 6809) |
| `0x05`  | implemented            | implemented               | yes (cpal) |
| `0x06`  | implemented (experimental; authored songs only) | implemented (experimental; measured + opt-in emulated 6809) | yes (experimental; imported tables verbatim + authored canonical) |

All four exporters are implemented and byte-level tested (structure size,
committed-file snapshots, Legacy/Exact tempo-table-only diff) in
`core/tests/export_variants.rs` (0x06 additionally in
`core/tests/th3_v06_serialize.rs`). Export payload ceilings are catalog-driven:
the serializer refuses v03 above `0x4000`, v04 above `0x6F00` and fx06 above
`0x4F00` (`th3_v06::SONG_MAX = PLAYER_FX06.song_max`), matching the export
popup's live capacity indicator and hard gate. 0x05 has no catalog spec and
keeps its pre-catalog behavior. 0x04 and 0x05 still need a real-hardware /
DCmoto playback check (see `memory-bank/progress.md`); the DAC engine already
synthesises all four targets, so UI preview works for any selected target.
0x06 is an **experimental** export target (Decision 27): authored songs export
through `th3_v06::serialize_v06`, while imported 0x06 songs keep their tables
verbatim and are never re-exported.
