//! Source-resolution editing operations for PCM samples (sample editor, step 8f).
//!
//! Every operation is a pure function over the **retained source** (full-scale
//! signed 16-bit mono, `-32768..=32767`) and never touches the DAC-quantized
//! bytes: quantization to the current target stays the single shared
//! [`quantize_sample`] / [`resolved_sample_data`] path used by the exporter and
//! the audio preview (decisions 9 and 10). The UI applies one undo snapshot per
//! operation, so nothing here needs to know about undo.
//!
//! In-place edits keep the length ([`reverse`], [`normalize`], [`gain`],
//! [`remove_dc`], [`fade_in`], [`fade_out`], [`silence`]) and return nothing;
//! edits that change it ([`trim`], [`cut`]) return the new sample vector.
//!
//! [`quantize_sample`]: crate::song::quantize_sample
//! [`resolved_sample_data`]: crate::song::resolved_sample_data

use std::ops::Range;

/// A selection in source-sample indices, `start..end` (end exclusive).
///
/// The editor keeps the anchor and the drag position separately and normalizes
/// them with [`Selection::new`]; an empty selection (`start == end`) means "no
/// selection", so operations apply to the whole sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub start: usize,
    pub end: usize,
}

impl Selection {
    /// A normalized selection (`start <= end`) from two indices.
    pub fn new(a: usize, b: usize) -> Self {
        Selection {
            start: a.min(b),
            end: a.max(b),
        }
    }

    /// Whether the selection holds no samples (treated as "whole sample").
    pub fn is_empty(&self) -> bool {
        self.start >= self.end
    }
}

/// The index range an operation applies to: `selected` when it is non-empty,
/// else the whole sample, always clamped into `0..len`.
pub fn target_range(selected: Option<Selection>, len: usize) -> Range<usize> {
    match selected {
        Some(sel) if !sel.is_empty() => {
            let start = sel.start.min(len);
            let end = sel.end.min(len);
            start..end
        }
        _ => 0..len,
    }
}

/// Keep only `range` (trim to selection). Returns the new samples.
pub fn trim(samples: &[i16], range: Range<usize>) -> Vec<i16> {
    let clamped = clamp_range(range, samples.len());
    samples[clamped].to_vec()
}

/// Remove `range` (cut the selection). Returns the new samples.
pub fn cut(samples: &[i16], range: Range<usize>) -> Vec<i16> {
    let clamped = clamp_range(range, samples.len());
    let mut out = Vec::with_capacity(samples.len() - clamped.len());
    out.extend_from_slice(&samples[..clamped.start]);
    out.extend_from_slice(&samples[clamped.end..]);
    out
}

/// Reverse the sample order inside `range` (identity outside it).
pub fn reverse(samples: &mut [i16], range: Range<usize>) {
    let clamped = clamp_range(range, samples.len());
    samples[clamped].reverse();
}

/// Scale `range` so its loudest absolute value reaches full scale (`32767`).
///
/// A silent range is left untouched (nothing to normalize).
pub fn normalize(samples: &mut [i16], range: Range<usize>) {
    let clamped = clamp_range(range, samples.len());
    let peak = samples[clamped.clone()]
        .iter()
        .map(|v| (*v as i32).unsigned_abs())
        .max()
        .unwrap_or(0);
    if peak == 0 {
        return;
    }
    for v in &mut samples[clamped] {
        *v = scale_i16(*v as i64, 32767, peak as i64);
    }
}

/// Apply `percent` gain (`100` = unchanged) to `range`, clamping to full scale.
pub fn gain(samples: &mut [i16], range: Range<usize>, percent: u16) {
    let clamped = clamp_range(range, samples.len());
    for v in &mut samples[clamped] {
        *v = scale_i16(*v as i64, percent as i64, 100);
    }
}

/// Subtract the mean level of `range` from every sample in it (remove DC offset).
pub fn remove_dc(samples: &mut [i16], range: Range<usize>) {
    let clamped = clamp_range(range, samples.len());
    let n = clamped.len();
    if n == 0 {
        return;
    }
    let sum: i64 = samples[clamped.clone()].iter().map(|v| *v as i64).sum();
    let mean = div_round(sum, n as i64);
    for v in &mut samples[clamped] {
        *v = (*v as i64 - mean).clamp(i16::MIN as i64, i16::MAX as i64) as i16;
    }
}


/// Linear fade from silence (first sample of `range`) to full level (last).
pub fn fade_in(samples: &mut [i16], range: Range<usize>) {
    fade(samples, range, true);
}

/// Linear fade from full level (first sample of `range`) to silence (last).
pub fn fade_out(samples: &mut [i16], range: Range<usize>) {
    fade(samples, range, false);
}

/// Replace `range` with silence (`0`, the signed-source silence level).
pub fn silence(samples: &mut [i16], range: Range<usize>) {
    let clamped = clamp_range(range, samples.len());
    for v in &mut samples[clamped] {
        *v = 0;
    }
}

/// Shared linear fade; `rising` selects fade-in over fade-out.
fn fade(samples: &mut [i16], range: Range<usize>, rising: bool) {
    let clamped = clamp_range(range, samples.len());
    let n = clamped.len();
    if n < 2 {
        // A single sample cannot ramp: leave it at full level (no audible click).
        return;
    }
    let last = (n - 1) as i64;
    for (i, v) in samples[clamped].iter_mut().enumerate() {
        let pos = if rising { i as i64 } else { last - i as i64 };
        *v = scale_i16(*v as i64, pos, last);
    }
}

/// `value * num / den` with rounding half away from zero, clamped to `i16`.
fn scale_i16(value: i64, num: i64, den: i64) -> i16 {
    div_round(value.saturating_mul(num), den).clamp(i16::MIN as i64, i16::MAX as i64) as i16
}

/// Integer division rounding half away from zero.
fn div_round(num: i64, den: i64) -> i64 {
    if den == 0 {
        return 0;
    }
    let (num, den) = if den < 0 { (-num, -den) } else { (num, den) };
    let half = den / 2;
    if num >= 0 {
        (num + half) / den
    } else {
        -((-num + half) / den)
    }
}

/// Clamp `range` into `0..len` (an out-of-order or past-the-end selection from a
/// stale UI state is harmless).
fn clamp_range(range: Range<usize>, len: usize) -> Range<usize> {
    let start = range.start.min(len);
    let end = range.end.min(len);
    start..end.max(start)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(n: usize) -> Vec<i16> {
        (0..n).map(|i| (i as i16) * 100).collect()
    }

    #[test]
    fn selection_normalizes_and_empty_means_whole_sample() {
        assert_eq!(Selection::new(7, 3), Selection { start: 3, end: 7 });
        assert!(Selection::new(4, 4).is_empty());
        assert_eq!(
            target_range(Some(Selection::new(2, 5)), 10),
            2..5,
            "a non-empty selection is used"
        );
        assert_eq!(
            target_range(Some(Selection::new(4, 4)), 10),
            0..10,
            "a collapsed selection means the whole sample"
        );
        assert_eq!(target_range(None, 3), 0..3);
        assert_eq!(
            target_range(Some(Selection::new(8, 40)), 10),
            8..10,
            "past-the-end selections are clamped"
        );
    }

    #[test]
    fn trim_keeps_only_the_range() {
        assert_eq!(trim(&ramp(6), 1..4), vec![100, 200, 300]);
        // A range past the end clamps instead of panicking.
        assert_eq!(trim(&ramp(3), 1..99), vec![100, 200]);
        assert_eq!(trim(&ramp(3), 2..2), Vec::<i16>::new());
    }

    #[test]
    fn cut_removes_the_range() {
        assert_eq!(cut(&ramp(5), 1..3), vec![0, 300, 400]);
        assert_eq!(cut(&ramp(3), 0..3), Vec::<i16>::new());
        assert_eq!(cut(&ramp(3), 3..9), vec![0, 100, 200], "clamped no-op");
    }

    #[test]
    fn reverse_only_touches_the_range_and_is_its_own_inverse() {
        let mut v = ramp(5);
        reverse(&mut v, 1..4);
        assert_eq!(v, vec![0, 300, 200, 100, 400]);
        reverse(&mut v, 1..4);
        assert_eq!(v, ramp(5));
    }

    #[test]
    fn normalize_scales_the_range_peak_to_full_scale() {
        let mut v = vec![0i16, 1000, -2000, 500];
        normalize(&mut v, 0..4);
        assert_eq!(v, vec![0, 16384, -32767, 8192]);
        // Silence is left alone (no division by a zero peak).
        let mut silent = vec![0i16, 0, 0];
        normalize(&mut silent, 0..3);
        assert_eq!(silent, vec![0, 0, 0]);
        // Only the selection is scaled.
        let mut partial = vec![100i16, 100, 100];
        normalize(&mut partial, 0..1);
        assert_eq!(partial, vec![32767, 100, 100]);
    }

    #[test]
    fn gain_scales_and_clamps() {
        let mut v = vec![1000i16, -1000, 30000];
        gain(&mut v, 0..3, 50);
        assert_eq!(v, vec![500, -500, 15000]);
        gain(&mut v, 0..3, 300);
        assert_eq!(v, vec![1500, -1500, i16::MAX], "clamped to full scale");
        gain(&mut v, 0..3, 100);
        assert_eq!(v, vec![1500, -1500, i16::MAX], "100% is a no-op");
    }

    #[test]
    fn remove_dc_centers_the_range() {
        let mut v = vec![1000i16, 2000, 3000, 4000];
        remove_dc(&mut v, 0..4);
        assert_eq!(v, vec![-1500, -500, 500, 1500]);
        assert_eq!(v.iter().map(|x| *x as i64).sum::<i64>(), 0);
        // Outside the selection nothing changes.
        let mut w = vec![500i16, 500, 500, 500];
        remove_dc(&mut w, 0..2);
        assert_eq!(w, vec![0, 0, 500, 500]);
    }

    #[test]
    fn fades_ramp_linearly_to_and_from_silence() {
        let mut v = vec![1000i16; 5];
        fade_in(&mut v, 0..5);
        assert_eq!(v, vec![0, 250, 500, 750, 1000]);
        let mut w = vec![1000i16; 5];
        fade_out(&mut w, 0..5);
        assert_eq!(w, vec![1000, 750, 500, 250, 0]);
        // Single-sample ranges are left untouched.
        let mut one = vec![777i16];
        fade_in(&mut one, 0..1);
        assert_eq!(one, vec![777]);
    }

    #[test]
    fn silence_zeroes_only_the_range() {
        let mut v = vec![100i16, 200, 300, 400];
        silence(&mut v, 1..3);
        assert_eq!(v, vec![100, 0, 0, 400]);
    }

    #[test]
    fn operations_tolerate_empty_and_out_of_order_ranges() {
        // Every in-place operation must survive a degenerate range.
        let mut v = vec![5i16, -5, 5];
        for range in [0..0, 3..3, 9..12] {
            reverse(&mut v, range.clone());
            normalize(&mut v, range.clone());
            gain(&mut v, range.clone(), 200);
            remove_dc(&mut v, range.clone());
            fade_in(&mut v, range.clone());
            fade_out(&mut v, range.clone());
            silence(&mut v, range);
        }
        let mut empty: Vec<i16> = Vec::new();
        silence(&mut empty, 0..0);
        remove_dc(&mut empty, 0..0);
        fade_in(&mut empty, 0..0);
        assert!(empty.is_empty());
    }
}
