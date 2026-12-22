//! PCM sample `source` / `quantize_sample` integration tests.
//!
//! These prove the source-authoritative export path (0x04) runs through the same
//! quantizer the preview uses, that a legacy `source = None` sample is exported
//! byte-for-byte unchanged, and that resampling a `SourcePcm` to the PCM tick
//! rate yields the expected sample length. Function-level rules (silence,
//! endpoints, determinism, guards) are covered by the unit tests in `song.rs`.

use olitracker_core::song::*;
use olitracker_core::th3;

/// Build a 0x04 song whose channel-2 PCM instrument references `sample`.
fn pcm_song(sample: Sample) -> Song {
    let mut wave = [0u8; WAVE_LEN];
    for w in wave.iter_mut().skip(WAVE_LEN / 2) {
        *w = WAVE_MAX;
    }
    let wave_ins = Instrument {
        name: "square".into(),
        source: InstrumentSource::Wavetable(0),
        volume: 15,
    };
    let sample_ins = Instrument {
        name: sample.name.clone(),
        source: InstrumentSource::Sample(0),
        volume: 15,
    };

    let mut p0 = Pattern::new(16);
    p0.rows[0].note = Some(36);
    p0.rows[0].instrument = Some(0);
    let mut p1 = Pattern::new(16);
    p1.rows[0].note = Some(24);
    p1.rows[0].instrument = Some(0);
    let mut p2 = Pattern::new(16);
    p2.rows[0].note = Some(36);
    p2.rows[0].instrument = Some(1);
    p2.rows[0].volume = Some(15);

    Song {
        name: "sample_src".into(),
        author: String::new(),
        target: Target::Th3V04,
        bpm: 120,
        rows_per_beat: 4,
        tempo_mode: TempoMode::Legacy,
        pattern_length: 16,
        effect_columns: 1,
        instruments: vec![wave_ins, sample_ins],
        wavetables: vec![Wavetable::standard("square", &wave)],
        samples: vec![sample],
        patterns: vec![vec![p0], vec![p1], vec![p2]],
        orders: vec![[0, 0, 0]],
        th3_v06: None,
        v06_raw: None,
    }
}

/// Locate the 0x04 sample directory base, the sample data block base, and the
/// sample count by walking the header counts and the pattern directory.
fn sample_block(bin: &[u8]) -> (usize, usize, usize) {
    assert_eq!(bin[3], 0x04, "not a 0x04 file");
    let order_count = u16::from_be_bytes([bin[4], bin[5]]) as usize;
    let pat_total = bin[6] as usize + bin[7] as usize + bin[8] as usize;
    let notes = bin[9] as usize;
    let vols = bin[10] as usize;
    let ins = bin[11] as usize;
    let samples = bin[12] as usize;
    let tempo = u16::from_be_bytes([bin[13], bin[14]]) as usize;

    let dir = 15 + tempo * 4 + order_count * 4;
    let mut data = dir + pat_total * 3;
    for i in 0..pat_total {
        data += bin[dir + i * 3 + 2] as usize * 4;
    }
    data += ins * 256 + notes * 2 + notes * 4 + vols * 22;
    let sdir = data;
    let sdata = sdir + samples * 6;
    (sdir, sdata, samples)
}

#[test]
fn source_none_data_is_exported_verbatim() {
    // With `source = None` the `data` field is authoritative: the export copies
    // it unchanged (this is the legacy/demo path the PCM fixture uses).
    let data = vec![0u8, 5, 10, 15, 21, 3, 7];
    let sample = Sample {
        name: "legacy".into(),
        data: data.clone(),
        source: None,
        loop_start: None,
    };
    let bin = th3::export(&pcm_song(sample)).expect("export 0x04");
    let (sdir, sdata, samples) = sample_block(&bin);
    assert_eq!(samples, 1, "exactly one PCM sample must be used");
    let len = u16::from_be_bytes([bin[sdir + 2], bin[sdir + 3]]) as usize;
    assert_eq!(len, data.len(), "source=None length must equal data.len()");
    assert_eq!(
        &bin[sdata..sdata + len],
        &data[..],
        "source=None data must be exported verbatim"
    );
}

#[test]
fn source_some_quantizes_within_range_deterministic_and_length() {
    // A 4410-sample ramp at 44100 Hz resamples to 500 bytes at the 5000 Hz PCM
    // tick rate. Stale/empty `data` must be ignored in favour of the source.
    let n = 4410usize;
    let samples: Vec<i16> = (0..n)
        .map(|i| (((i as f64 / n as f64) * 2.0 - 1.0) * 32767.0) as i16)
        .collect();
    let sample = Sample {
        name: "src".into(),
        data: Vec::new(), // derived cache left empty; the source is authoritative
        source: Some(SourcePcm {
            rate_hz: 44100,
            samples,
        }),
        loop_start: None,
    };

    let bin_a = th3::export(&pcm_song(sample.clone())).expect("export 0x04");
    let bin_b = th3::export(&pcm_song(sample)).expect("export 0x04");
    assert_eq!(bin_a, bin_b, "export must be deterministic");

    let (sdir, sdata, samples_n) = sample_block(&bin_a);
    assert_eq!(samples_n, 1, "exactly one PCM sample must be used");
    let len = u16::from_be_bytes([bin_a[sdir + 2], bin_a[sdir + 3]]) as usize;
    assert_eq!(len, 4410 * 5000 / 44100, "resampled length at 5000 Hz");
    assert_eq!(len, 500);

    assert!(
        bin_a[sdata..sdata + len].iter().all(|&b| b <= WAVE_MAX),
        "every exported byte must be in 0..=21"
    );
    assert_eq!(bin_a[sdata], 0, "source minimum must map to 0");
    assert_eq!(
        bin_a[sdata + len - 1],
        WAVE_MAX,
        "source maximum must map to max"
    );
}

#[test]
fn source_some_silence_maps_to_middle_level() {
    // A silent source (all zero) must consistently map to the middle level 11,
    // the DAC-centered convention (documented in `quantize_sample`).
    let sample = Sample {
        name: "silence".into(),
        data: Vec::new(),
        source: Some(SourcePcm {
            rate_hz: 5000,
            samples: vec![0i16; 32],
        }),
        loop_start: None,
    };
    let bin = th3::export(&pcm_song(sample)).expect("export 0x04");
    let (sdir, sdata, samples) = sample_block(&bin);
    assert_eq!(samples, 1);
    let len = u16::from_be_bytes([bin[sdir + 2], bin[sdir + 3]]) as usize;
    assert_eq!(len, 32, "identity resample at the native 5000 Hz rate");
    assert!(
        bin[sdata..sdata + len].iter().all(|&b| b == 11),
        "silence must map to 11 for max 21"
    );
}
