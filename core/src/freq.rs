//! Frequency table math, mirroring `thomson::generateFreqTable` in thomsonCommon.cpp.

/// Note index for pause/OFF (table entry forced to 0).
pub const NOTE_PAUSE: u8 = 96;
/// Reference note used by all olitracker3v exporters.
pub const REF_NOTE: i32 = 36;
/// Reference counter values, one per variant (intentional, do not unify).
pub const REF_V03: u16 = 0x0569;
pub const REF_V04: u16 = 0x06BD;
pub const REF_V05: u16 = 0x045C;

/// Builds the 97-entry frequency counter table:
/// `table[i] = round(ref_value * 2^((i - ref_note) / 12))`, `table[96] = 0`.
pub fn generate_freq_table(ref_note: i32, ref_value: u16) -> [u16; 97] {
    let mut table = [0u16; 97];
    for (i, slot) in table.iter_mut().enumerate().take(96) {
        let ratio = 2f64.powf((i as i32 - ref_note) as f64 / 12.0);
        *slot = (ref_value as f64 * ratio).round() as u16;
    }
    table
}

/// PCM playback increment (16.16 fixed point), mirroring `calcPcmIncrement`.
///
/// Root note is 51 (A#4): at the root note the increment is exactly 0x00010000,
/// i.e. one source byte per MainLoop tick.
pub fn pcm_increment(note: u8) -> u32 {
    const ROOT_NOTE: i32 = 51;
    let ratio = 2f64.powf((note as i32 - ROOT_NOTE) as f64 / 12.0);
    (ratio * 65536.0).round().clamp(0.0, u32::MAX as f64) as u32
}
