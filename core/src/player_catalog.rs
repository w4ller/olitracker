//! Pinned catalog of the real 6809 player images.
//!
//! The images are the committed fixtures under `core/tests/fixtures/`; the
//! files on disk stay the single source of truth and are embedded at compile
//! time with `include_bytes!`. The first 4096 bytes of the fx06 and fx06_synth
//! fixtures (`$2100..$30FF`) are byte-identical: the synth image only differs
//! in its embedded song payload at `$3100`, which the renderer takes from
//! `Song::v06_raw` anyway. One [`PLAYER_FX06`] spec therefore covers both
//! committed images.

/// SHA/address metadata for one real 6809 player binary.
#[derive(Clone, Copy, Debug)]
pub struct Mc6809PlayerSpec {
    /// Catalog name.
    pub name: &'static str,
    /// TH3 song variant this player executes.
    pub variant: u8,
    /// Full player+INCLUDEBIN image; only `[..song_image_offset]` is code.
    pub image: &'static [u8],
    /// Load address of the image's first code byte.
    pub image_base: u16,
    /// CPU reset entry point.
    pub entry: u16,
    /// File offset of the song payload in `image` (`$3100 - $2100`).
    pub song_image_offset: usize,
    /// Maximum raw song bytes that fit in player RAM.
    pub song_max: usize,
    /// Initial stack pointer before reset.
    pub stack_init: u16,
    /// DAC data port the player writes.
    pub dac_addr: u16,
}

/// The real `main_pcm_loop_fx06.asm` player from the committed fx06 fixture.
pub const PLAYER_FX06: Mc6809PlayerSpec = Mc6809PlayerSpec {
    name: "fx06",
    variant: 0x06,
    image: include_bytes!("../tests/fixtures/spike_6809_main_pcm_loop_fx06.bin"),
    image_base: 0x2100,
    entry: 0x2100,
    song_image_offset: 0x1000,
    // `$3100..$7FFF`: `$6000..$7FFF` is banked-window page 0's lower half and
    // `$8000` starts the fixed fine-pitch table page.
    song_max: 0x8000 - 0x3100,
    stack_init: 0x5FFF,
    dac_addr: 0xA7CD,
};
