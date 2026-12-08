//! Std-only WAV support: a 16-bit mono writer (headless tests and previews) and
//! a RIFF/WAVE PCM reader for the sample editor's import.
//!
//! No decoder crate is involved (decision 17): the reader understands
//! uncompressed PCM at 8, 16 or 24 bits, mono or stereo, skips chunks it does
//! not need and rejects everything else with a clear [`WavError`]. Samples are
//! canonicalised to full-scale signed 16-bit mono, which is exactly what
//! [`crate::song::SourcePcm`] stores; the original sample rate, channel count and
//! bit depth are kept as metadata on [`WavPcm`].

use std::fmt;
use std::io::Write;
use std::path::Path;

/// Encode `samples` (in `-1.0..=1.0`) as a 16-bit mono RIFF/WAVE byte buffer.
pub fn to_wav_mono16(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let data_size = (samples.len() * 2) as u32;
    let mut buf: Vec<u8> = Vec::with_capacity(samples.len() * 2 + 44);

    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&(36 + data_size).to_le_bytes());
    buf.extend_from_slice(b"WAVEfmt ");
    buf.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
    buf.extend_from_slice(&1u16.to_le_bytes()); // mono
    buf.extend_from_slice(&sample_rate.to_le_bytes());
    buf.extend_from_slice(&(sample_rate * 2).to_le_bytes()); // byte rate
    buf.extend_from_slice(&2u16.to_le_bytes()); // block align
    buf.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_size.to_le_bytes());
    for s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        buf.extend_from_slice(&v.to_le_bytes());
    }
    buf
}

/// Write [`to_wav_mono16`] to `path`.
pub fn write_wav_mono16(path: &Path, samples: &[f32], sample_rate: u32) -> std::io::Result<()> {
    let buf = to_wav_mono16(samples, sample_rate);
    let mut f = std::fs::File::create(path)?;
    f.write_all(&buf)
}

/// A parsed WAV file: mono full-scale signed 16-bit samples plus the original
/// metadata (shown read-only in the sample editor, never exported).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WavPcm {
    /// Original sample rate in Hz. Kept as metadata: resampling to the target PCM
    /// tick rate happens later in [`crate::song::quantize_sample`].
    pub rate_hz: u32,
    /// Original channel count (1 or 2; stereo is averaged down to mono).
    pub channels: u16,
    /// Original bit depth (8, 16 or 24). Not stored on `Sample`: the retained
    /// source is canonical signed 16-bit.
    pub bits: u16,
    /// Mono, full-scale samples (`-32768..=32767`).
    pub samples: Vec<i16>,
}

impl WavPcm {
    /// The retained source form ([`crate::song::SourcePcm`]) for this import.
    pub fn to_source(&self) -> crate::song::SourcePcm {
        crate::song::SourcePcm {
            rate_hz: self.rate_hz,
            samples: self.samples.clone(),
        }
    }
}

/// Why a WAV file could not be imported. Every variant carries enough detail to
/// be shown verbatim in the status bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WavError {
    /// The `RIFF` container tag is missing (not a RIFF file at all).
    NotRiff,
    /// The `WAVE` form tag is missing (a RIFF file, but not audio).
    NotWave,
    /// No usable `fmt ` chunk: the encoding is unknown.
    MissingFormat,
    /// No `data` chunk: nothing to import.
    MissingData,
    /// A non-PCM encoding (compressed or IEEE float).
    UnsupportedFormat(u16),
    /// A bit depth other than 8, 16 or 24.
    UnsupportedBits(u16),
    /// More than two channels.
    UnsupportedChannels(u16),
    /// A zero sample rate or a zero frame size.
    InvalidLayout,
    /// The `data` chunk holds no complete audio frame.
    EmptyData,
}

impl fmt::Display for WavError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WavError::NotRiff => write!(f, "not a RIFF file"),
            WavError::NotWave => write!(f, "not a WAVE file"),
            WavError::MissingFormat => write!(f, "missing fmt chunk"),
            WavError::MissingData => write!(f, "missing data chunk"),
            WavError::UnsupportedFormat(tag) => write!(
                f,
                "unsupported WAV encoding (format tag {tag}); only uncompressed PCM is supported"
            ),
            WavError::UnsupportedBits(bits) => {
                write!(f, "unsupported bit depth {bits} (PCM 8/16/24 only)")
            }
            WavError::UnsupportedChannels(ch) => {
                write!(f, "unsupported channel count {ch} (mono or stereo only)")
            }
            WavError::InvalidLayout => write!(f, "invalid WAV layout (zero rate or block size)"),
            WavError::EmptyData => write!(f, "the data chunk holds no audio frames"),
        }
    }
}

impl std::error::Error for WavError {}

/// Little-endian `u16` at `off`, if the buffer is long enough.
fn le16(bytes: &[u8], off: usize) -> Option<u16> {
    let b = bytes.get(off..off + 2)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}

/// Little-endian `u32` at `off`, if the buffer is long enough.
fn le32(bytes: &[u8], off: usize) -> Option<u32> {
    let b = bytes.get(off..off + 4)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// The `fmt ` chunk fields the reader needs.
struct Fmt {
    format: u16,
    channels: u16,
    rate_hz: u32,
    bits: u16,
}

/// Parse a RIFF/WAVE buffer into mono signed 16-bit samples.
///
/// Supported: **uncompressed PCM** (`fmt ` format tag 1) at 8, 16 or 24 bits,
/// mono or stereo. Unknown chunks (`LIST`, `fact`, `cue `, `smpl`, …) are
/// skipped, including their odd-size pad byte, and chunk order does not matter.
/// Everything else is rejected with a [`WavError`].
///
/// Conversions, all integer-only:
/// - **8-bit** PCM is unsigned: `(v - 128) * 256` (0 -> `-32768`, 128 -> 0).
/// - **24-bit** PCM keeps the top 16 bits (`b1 | b2 << 8`, sign from `b2`), i.e.
///   truncation toward negative infinity.
/// - **Stereo** is mixed down by averaging the channels, rounding halves away
///   from zero.
///
/// A trailing partial frame (a `data` chunk that is not a whole multiple of the
/// frame size) is ignored, and a declared chunk size that overruns the buffer is
/// clamped to it (hand-edited files are common).
pub fn parse_wav(bytes: &[u8]) -> Result<WavPcm, WavError> {
    if bytes.len() < 12 || bytes.get(0..4) != Some(b"RIFF") {
        return Err(WavError::NotRiff);
    }
    if bytes.get(8..12) != Some(b"WAVE") {
        return Err(WavError::NotWave);
    }

    // One pass over the chunk list: keep `fmt ` and the first `data`, skip the
    // rest. A chunk whose declared size overruns the buffer is clamped, so a
    // missing terminator is not an error by itself.
    let mut fmt: Option<Fmt> = None;
    let mut data: Option<&[u8]> = None;
    let mut off = 12usize;
    while off + 8 <= bytes.len() {
        let id = &bytes[off..off + 4];
        let declared = le32(bytes, off + 4).unwrap_or(0) as usize;
        let start = off + 8;
        let end = start.saturating_add(declared).min(bytes.len());
        let payload = &bytes[start..end];
        if id == b"fmt " {
            let (Some(format), Some(channels)) = (le16(payload, 0), le16(payload, 2)) else {
                return Err(WavError::MissingFormat);
            };
            let (Some(rate_hz), Some(bits)) = (le32(payload, 4), le16(payload, 14)) else {
                return Err(WavError::MissingFormat);
            };
            fmt = Some(Fmt {
                format,
                channels,
                rate_hz,
                bits,
            });
        } else if id == b"data" && data.is_none() {
            data = Some(payload);
        }
        // Advance past the chunk plus its odd-size pad byte.
        off = start.saturating_add(declared) + (declared & 1);
        if end == bytes.len() {
            break;
        }
    }

    let fmt = fmt.ok_or(WavError::MissingFormat)?;
    let data = data.ok_or(WavError::MissingData)?;
    if fmt.format != 1 {
        return Err(WavError::UnsupportedFormat(fmt.format));
    }
    if !matches!(fmt.bits, 8 | 16 | 24) {
        return Err(WavError::UnsupportedBits(fmt.bits));
    }
    if fmt.channels == 0 || fmt.channels > 2 {
        return Err(WavError::UnsupportedChannels(fmt.channels));
    }
    if fmt.rate_hz == 0 {
        return Err(WavError::InvalidLayout);
    }
    let width = (fmt.bits / 8) as usize;
    let channels = fmt.channels as usize;
    // The frame size comes from the bit depth, not from the (sometimes wrong)
    // `block_align` field.
    let stride = width * channels;
    let frames = data.len() / stride;
    if frames == 0 {
        return Err(WavError::EmptyData);
    }

    let mut samples = Vec::with_capacity(frames);
    for frame in 0..frames {
        let base = frame * stride;
        let mut sum: i32 = 0;
        for ch in 0..channels {
            let at = base + ch * width;
            let v = match width {
                // 8-bit PCM is unsigned with 128 as the centre.
                1 => (data[at] as i32 - 128) * 256,
                2 => i16::from_le_bytes([data[at], data[at + 1]]) as i32,
                // 24-bit -> keep the top 16 bits (truncation toward -inf).
                _ => (data[at + 1] as i32) | ((data[at + 2] as i8 as i32) << 8),
            };
            sum += v;
        }
        let mono = if channels == 1 {
            sum
        } else {
            // Average, rounding halves away from zero (no downward DC bias).
            let half = channels as i32 / 2;
            if sum >= 0 {
                (sum + half) / channels as i32
            } else {
                -((-sum + half) / channels as i32)
            }
        };
        samples.push(mono.clamp(i16::MIN as i32, i16::MAX as i32) as i16);
    }

    Ok(WavPcm {
        rate_hz: fmt.rate_hz,
        channels: fmt.channels,
        bits: fmt.bits,
        samples,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `fmt ` payload for a chunk list, so tests can reorder chunks.
    fn fmt_chunk(tag: u16, channels: u16, rate: u32, bits: u16) -> Vec<u8> {
        let block = ((bits / 8) as u16) * channels;
        let mut fmt = Vec::new();
        fmt.extend_from_slice(&tag.to_le_bytes());
        fmt.extend_from_slice(&channels.to_le_bytes());
        fmt.extend_from_slice(&rate.to_le_bytes());
        fmt.extend_from_slice(&(rate * block as u32).to_le_bytes()); // byte rate
        fmt.extend_from_slice(&block.to_le_bytes());
        fmt.extend_from_slice(&bits.to_le_bytes());
        fmt
    }

    /// Wrap `(id, payload)` chunks in a RIFF/WAVE container, padding odd sizes.
    fn container(chunks: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut body = b"WAVE".to_vec();
        for (id, payload) in chunks {
            body.extend_from_slice(id.as_bytes());
            body.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            body.extend_from_slice(payload);
            if payload.len() % 2 == 1 {
                body.push(0); // pad byte, not counted in the size
            }
        }
        let mut out = b"RIFF".to_vec();
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    /// A well-formed WAV with one `fmt ` and one `data` chunk.
    fn wav(tag: u16, channels: u16, rate: u32, bits: u16, data: &[u8]) -> Vec<u8> {
        container(&[
            ("fmt ", fmt_chunk(tag, channels, rate, bits)),
            ("data", data.to_vec()),
        ])
    }

    fn i16_bytes(values: &[i16]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    #[test]
    fn parses_mono_16_bit_and_keeps_metadata() {
        let pcm = [0i16, 1000, -1000, i16::MAX, i16::MIN];
        let parsed = parse_wav(&wav(1, 1, 22_050, 16, &i16_bytes(&pcm))).expect("valid WAV");
        assert_eq!(parsed.samples, pcm.to_vec());
        assert_eq!(parsed.rate_hz, 22_050);
        assert_eq!(parsed.channels, 1);
        assert_eq!(parsed.bits, 16);
        assert_eq!(parsed.to_source().rate_hz, 22_050);
    }

    #[test]
    fn parses_8_bit_pcm_as_unsigned() {
        // 8-bit WAV is unsigned: 0 -> -32768, 128 -> 0, 255 -> 32512.
        let parsed = parse_wav(&wav(1, 1, 8_000, 8, &[0, 128, 255])).expect("valid WAV");
        assert_eq!(parsed.samples, vec![-32768, 0, 32512]);
        assert_eq!(parsed.bits, 8);
    }

    #[test]
    fn parses_24_bit_pcm_by_keeping_the_top_16_bits() {
        // +full scale = 0x7FFFFF -> 0x7FFF, -full scale = 0x800000 -> 0x8000.
        let data = [0xFFu8, 0xFF, 0x7F, 0x00, 0x00, 0x80];
        let parsed = parse_wav(&wav(1, 1, 44_100, 24, &data)).expect("valid WAV");
        assert_eq!(parsed.samples, vec![i16::MAX, i16::MIN]);
        assert_eq!(parsed.bits, 24);
    }

    #[test]
    fn stereo_is_averaged_down_to_mono() {
        // L/R pairs: (100, 100) -> 100, (100, 101) -> 101 (halves round away
        // from zero), (-100, -101) -> -101.
        let pcm = [100i16, 100, 100, 101, -100, -101, 0, 0];
        let parsed = parse_wav(&wav(1, 2, 44_100, 16, &i16_bytes(&pcm))).expect("valid WAV");
        assert_eq!(parsed.samples, vec![100, 101, -101, 0]);
        assert_eq!(parsed.channels, 2);
    }

    #[test]
    fn unknown_chunks_are_skipped() {
        // A LIST chunk with an odd size (so the pad byte is exercised) before the
        // fmt/data chunks, and a stray smpl chunk after them.
        let chunks = [
            ("LIST", b"INFOhello".to_vec()),
            ("fmt ", fmt_chunk(1, 1, 11_025, 16)),
            ("data", i16_bytes(&[7, -7])),
            ("smpl", vec![1, 2, 3]),
        ];
        let parsed = parse_wav(&container(&chunks)).expect("chunk order/padding is handled");
        assert_eq!(parsed.samples, vec![7, -7]);
        assert_eq!(parsed.rate_hz, 11_025);
    }

    #[test]
    fn rejects_float_and_compressed_formats() {
        // 3 = IEEE float, 6 = A-law, 0xFFFE = WAVE_FORMAT_EXTENSIBLE.
        for tag in [3u16, 6, 0xFFFE] {
            assert_eq!(
                parse_wav(&wav(tag, 1, 44_100, 16, &[0, 0])),
                Err(WavError::UnsupportedFormat(tag))
            );
        }
    }

    #[test]
    fn rejects_unsupported_layouts() {
        assert_eq!(
            parse_wav(&wav(1, 1, 44_100, 32, &[0; 8])),
            Err(WavError::UnsupportedBits(32))
        );
        assert_eq!(
            parse_wav(&wav(1, 6, 44_100, 16, &[0; 12])),
            Err(WavError::UnsupportedChannels(6))
        );
        assert_eq!(
            parse_wav(&wav(1, 1, 44_100, 16, &[])),
            Err(WavError::EmptyData)
        );
        assert_eq!(
            parse_wav(&wav(1, 1, 0, 16, &[0, 0])),
            Err(WavError::InvalidLayout)
        );
    }

    #[test]
    fn rejects_non_wav_buffers() {
        assert_eq!(parse_wav(&[]), Err(WavError::NotRiff));
        assert_eq!(parse_wav(b"RIFF"), Err(WavError::NotRiff));
        let mut not_wave = b"RIFF\x04\x00\x00\x00AVI ".to_vec();
        not_wave.extend_from_slice(&[0; 8]);
        assert_eq!(parse_wav(&not_wave), Err(WavError::NotWave));
        // A WAVE container without fmt/data.
        assert_eq!(
            parse_wav(&container(&[("LIST", b"INFO".to_vec())])),
            Err(WavError::MissingFormat)
        );
    }

    #[test]
    fn a_trailing_partial_frame_is_ignored() {
        // 3 bytes of 16-bit data: one whole frame plus a stray byte.
        let parsed = parse_wav(&wav(1, 1, 8_000, 16, &[1, 0, 9])).expect("valid WAV");
        assert_eq!(parsed.samples, vec![1]);
    }

    #[test]
    fn the_writer_output_round_trips_through_the_reader() {
        let bytes = to_wav_mono16(&[0.0, 0.5, -0.5, 1.0, -1.0], 44_100);
        let parsed = parse_wav(&bytes).expect("our own writer output parses");
        assert_eq!(parsed.rate_hz, 44_100);
        assert_eq!(parsed.bits, 16);
        assert_eq!(parsed.channels, 1);
        assert_eq!(
            parsed.samples,
            vec![0, 16383, -16383, 32767, -32767],
            "float samples quantize to 16-bit exactly once"
        );
    }
}

