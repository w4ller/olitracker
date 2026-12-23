# Player manifests

`tools/players/*.json` is the source of truth for the real 6809 player blobs
and their memory-layout metadata. `tools/gen_player_catalog.py` reads the
manifests and generates `core/src/player_catalog.rs`; there is no runtime JSON
parsing and the core crate stays std-only.

The 0x06 (`fx06.json`), 0x03 (`v03.json`) and 0x04 (`v04.json`) players are
complete and emit catalog entries once `status` is `"ready"`. The v03/v04
`stack_init` and `$A000` payload-limit values are grounded in the committed
MAME probe report `docs/MAME_PROBE_V03_V04.md`.

## Banking modes

`banking.mode` is optional. Omitting it means `"banked"`, the legacy shape, so
an existing manifest keeps validating and rendering exactly as before: the
`banking` object must supply `window_lo`, `window_hi`, `entry_page`,
`fine_table_page`, `fine_table_base`, `fine_table_end`, and `read_fake` in
addition to `notes`. The generator emits the bank-window/fine-table comments
and the `PLAYER_<NAME>_BANK_*` / `PLAYER_<NAME>_FINE_TABLE_*` constants, and
emits no `PLAYER_<NAME>_BANKING_MODE` constant.

The only other valid value is `"unbanked"`:

```json
"banking": {
  "mode": "unbanked",
  "notes": ["..."]
}
```

An unbanked manifest carries only `mode` and `notes`; bank-window/fine-table
keys are rejected rather than silently ignored. The generator skips the
bank-window/fine-table comments and all bank constants, emits
`PLAYER_<NAME>_BANKING_MODE = "unbanked"`, and still emits
`PLAYER_<NAME>_BANKING_NOTES`. An explicit `"mode": "banked"` is accepted as
the same banked shape but tags the generated spec with
`PLAYER_<NAME>_BANKING_MODE = "banked"`; omitting `mode` stays the
backward-compatible default. The player's fixed memory map and any
page-0/video-mirror assumptions belong in `notes`.

## Adding a player

1. **Write the manifest.** Copy `fx06.json` to `<name>.json` and fill in:
   - `variant` and `description`;
   - `image.path`, `image.bytes`, `image.sha256`, `image.code_bytes`,
     `image.code_sha256`, and `image.provenance` (source, branch, assembler,
     command, fixture commit, note);
   - `entry`, `image_base`, `song_image_offset`, `song_base`, `song_max`,
     `song_limit`, `stack_init`, `dac_addr`;
   - `channels` and `channel_layout` (`wavetable`, `volume_only`);
   - `boot_stop` (`rule`, `dac_addr`, `consume`, cycle limits);
   - `effects` (`id`, `name`, `param` for every vocabulary entry);
   - `pcm` (`enabled`, `mode`, `channels`, `rate_hz`, sentinels, loop mode,
     wavetable marker);
   - `banking` (`notes`, optional `mode`; banked window/pages/fine-table/read-fake fields, or the unbanked `mode` + `notes` shape described above).

2. **Pin the blob.** Put the assembled image under `core/tests/fixtures/` and
   record its full SHA-256, byte length, and the SHA-256/length of its code
   template (`image[..song_image_offset]`). The generator verifies all four
   against the bytes on disk and rejects a mismatch.

3. **Run the generator.** From the repository root:

   ```sh
   python3 tools/gen_player_catalog.py
   ```

   It rewrites `core/src/player_catalog.rs`. Existing `Mc6809PlayerSpec`
   fields and values stay stable (the address/guard fields come straight from
   the manifest); manifest-only metadata is emitted as `PLAYER_<NAME>_*`
   constants.

4. **Run the checks.**

   ```sh
   python3 tools/gen_player_catalog.py --check
   cargo test -p olitracker-core --test player_catalog
   ```

   CI runs `--check`; the test suite pins the blob SHA-256 and the
   `song_max == song_limit - song_base` geometry. Do not edit
   `core/src/player_catalog.rs` by hand.
