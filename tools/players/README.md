# Player manifests

`tools/players/*.json` is the source of truth for the real 6809 player blobs
and their memory-layout metadata. `tools/gen_player_catalog.py` reads the
manifests and generates `core/src/player_catalog.rs`; there is no runtime JSON
parsing and the core crate stays std-only.

The 0x06 player (`fx06.json`) is complete. `v03.json` and `v04.json` are TODO
stubs: the generator reads and validates their identity but skips them until
`status` becomes `"ready"` and every field is filled.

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
   - `banking` (window, pages, fine-table range, read-fake byte, prose notes).

2. **Pin the blob.** Put the assembled image under `core/tests/fixtures/` and
   record its full SHA-256, byte length, and the SHA-256/length of its code
   template (`image[..song_image_offset]`). The generator verifies all four
   against the bytes on disk and rejects a mismatch.

3. **Run the generator.** From the repository root:

   ```sh
   python3 tools/gen_player_catalog.py
   ```

   It rewrites `core/src/player_catalog.rs`. Existing
   `Mc6809PlayerSpec` fields stay unchanged; manifest-only metadata is emitted
   as `PLAYER_<NAME>_*` constants.

4. **Run the checks.**

   ```sh
   python3 tools/gen_player_catalog.py --check
   cargo test -p olitracker-core --test player_catalog
   ```

   CI runs `--check`; the test suite pins the blob SHA-256 and the
   `song_max == song_limit - song_base` geometry. Do not edit
   `core/src/player_catalog.rs` by hand.
