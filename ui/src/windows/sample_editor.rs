//! Sample editor (UI_SPEC "Sample editor"). Edits the selected sample:
//! name, source metadata (rate/length, read-only), a zoomable/scrollable waveform
//! plot with drag selection, source-resolution edit operations (trim, cut,
//! reverse, normalize, gain, remove DC, fades, silence), the loop start and an
//! audition "Play note". Beside the source plot the **quantized** bytes for the
//! current target are drawn with the very same resolver the exporter and the
//! audio preview use ([`resolved_sample_data`]), so what is heard/exported is what
//! is shown.
//!
//! Editing works on the retained source (`SourcePcm`, full-resolution i16); a
//! legacy sample without a source is converted once, exactly
//! ([`olitracker_core::song::dequantize_levels`]), so nothing changes in the
//! exported bytes. Every operation is one undo snapshot.
//!
//! WAV import lives in [`crate::app::OliTrackerApp::import_wav`] (File → Import
//! WAV…, or the `wav` button in the Samples list). Low-pass filtering and
//! resampling to another rate are intentionally out of scope.

use eframe::egui;
use olitracker_core::sample_edit::Selection;
use olitracker_core::song::{
    dequantize_levels, resolved_sample_data, sample_size_warning, MAX_SAMPLE_LEN, WAVE_MAX,
};

use crate::app::{AuditionSource, OliTrackerApp, SampleOp};
use crate::windows::wavetable_editor::draw_values;

/// Height of the waveform plots.
const PLOT_H: f32 = 90.0;
/// Zoom limits in source samples per pixel.
const MIN_ZOOM: f32 = 0.05;
const MAX_ZOOM: f32 = 4096.0;

/// Render the sample editor into the given UI (inside the right side panel).
pub fn show(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    let region_start = ui.cursor().min;
    ui.heading("Sample");
    let i = app.selection.sample;
    if app.song.samples.get(i).is_none() {
        ui.weak("no sample selected");
        ui.weak("add one in the Samples list, or File → Import WAV…");
        return;
    }
    // A selection belongs to one sample: switching samples clears it.
    if app.sample_sel_index != i {
        app.sample_sel = None;
        app.sample_sel_index = i;
        app.sample_view_start = 0;
    }

    name_row(app, ui);
    metadata(app, ui);
    transport_row(app, ui);
    view_row(app, ui);
    plots(app, ui);
    operations(app, ui);

    // The editor is a "list" audition panel (the keyboard keeps the instrument
    // rules: clicking here auditions the selected instrument, as in the
    // instrument editor; the Play note button plays this sample instead).
    let drawn = ui.min_rect();
    let region = egui::Rect::from_min_max(region_start, drawn.right_bottom());
    if ui.input(|input| input.pointer.any_click())
        && ui
            .ctx()
            .pointer_interact_pos()
            .map_or(false, |p| region.contains(p))
    {
        app.audition_source = AuditionSource::List;
    }
}

/// Editable sample name.
fn name_row(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    let i = app.selection.sample;
    let mut name = app.song.samples[i].name.clone();
    ui.horizontal(|ui| {
        ui.label("name:");
        let resp = ui.add(
            egui::TextEdit::singleline(&mut name)
                .id_source("sample_editor_name")
                .desired_width(180.0),
        );
        if resp.changed() {
            app.push_undo();
            if let Some(sample) = app.song.samples.get_mut(i) {
                sample.name = name;
            }
        }
    });
}

/// Read-only source/DAC metadata for the current target.
fn metadata(app: &OliTrackerApp, ui: &mut egui::Ui) {
    let profile = app.song.target.profile();
    let rate = app.sample_target_rate();
    let Some(sample) = app.song.samples.get(app.selection.sample) else {
        return;
    };
    ui.horizontal_wrapped(|ui| match &sample.source {
        Some(src) => {
            ui.label(format!("source: {} samples @ {} Hz", src.samples.len(), src.rate_hz));
        }
        None => {
            ui.label(format!("legacy data: {} B (no source)", sample.data.len()));
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(format!(
            "DAC: {} B @ {rate} Hz ({} levels, target {})",
            sample.data.len(),
            profile.per_channel_max + 1,
            app.song.target.name()
        ));
    });
    let loop_label = sample
        .loop_start
        .map(|s| s.to_string())
        .unwrap_or_else(|| "none (one-shot)".to_owned());
    ui.label(format!("loop start: {loop_label}"));
    if let Some(len) = sample_size_warning(sample, &profile, rate) {
        ui.colored_label(
            egui::Color32::YELLOW,
            format!(
                "warning: {len} B at {rate} Hz exceeds the {MAX_SAMPLE_LEN} B player limit — \
                 trim or cut it"
            ),
        );
    }
}

/// Audition button, loop start and the one-shot/loop toggle.
fn transport_row(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("Play note (C-4)")
            .on_hover_text("Audition this sample through the shared audio stream (~0.5 s).")
            .clicked()
        {
            app.preview_sample_play_note(48);
        }
        let loop_start = app.song.samples[app.selection.sample].loop_start;
        let mut looping = loop_start.is_some();
        if ui
            .checkbox(&mut looping, "loop")
            .on_hover_text("Forward loop from the start index (one-shot when off).")
            .changed()
        {
            app.set_sample_loop_start(if looping { Some(0) } else { None });
        }
        if let Some(current) = app.song.samples[app.selection.sample].loop_start {
            let mut start = current as u32;
            if ui
                .add(
                    egui::DragValue::new(&mut start)
                        .clamp_range(0..=MAX_SAMPLE_LEN as u32)
                        .prefix("start "),
                )
                .changed()
            {
                app.set_sample_loop_start(Some(start.min(u16::MAX as u32) as u16));
            }
        }
    });
}

/// Steps/Lines toggle, zoom and horizontal scroll.
fn view_row(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    let len = source_len(app);
    ui.horizontal_wrapped(|ui| {
        ui.label("view:");
        if ui.selectable_label(!app.sample_lines, "steps").clicked() {
            app.sample_lines = false;
        }
        if ui.selectable_label(app.sample_lines, "lines").clicked() {
            app.sample_lines = true;
        }
        ui.separator();
        if ui.small_button("−").on_hover_text("Zoom out (more samples per pixel)").clicked() {
            app.sample_zoom = (app.sample_zoom * 2.0).clamp(MIN_ZOOM, MAX_ZOOM);
        }
        ui.weak(format!("{:.2} smp/px", app.sample_zoom));
        if ui.small_button("+").on_hover_text("Zoom in (fewer samples per pixel)").clicked() {
            app.sample_zoom = (app.sample_zoom / 2.0).clamp(MIN_ZOOM, MAX_ZOOM);
        }
        if ui.small_button("fit").on_hover_text("Show the whole sample").clicked() {
            let plot_w = ((ui.available_width() - 16.0) / 2.0).clamp(70.0, 260.0);
            app.sample_view_start = 0;
            app.sample_zoom = (len.max(1) as f32 / plot_w.max(1.0)).clamp(MIN_ZOOM, MAX_ZOOM);
        }
        let mut start = app.sample_view_start as u32;
        if ui
            .add(
                egui::DragValue::new(&mut start)
                    .clamp_range(0..=len.saturating_sub(1) as u32)
                    .prefix("scroll "),
            )
            .changed()
        {
            app.sample_view_start = start as usize;
        }
    });
}

/// Source plot (with drag selection) beside the quantized preview.
fn plots(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    let i = app.selection.sample;
    let len = source_len(app);
    let each = ((ui.available_width() - 16.0) / 2.0).clamp(70.0, 260.0);
    let lines = app.sample_lines;
    let size = egui::vec2(each, PLOT_H);
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            let span = visible_span(len, app.sample_view_start, app.sample_zoom, each);
            ui.weak(format!("source {}-{} of {len}", span.start, span.end));
            let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
            // Input first, so the plot shows the new selection immediately.
            let pos = response.interact_pointer_pos();
            if response.drag_started() {
                app.sample_drag_anchor = pos.map(|p| index_at(&span, rect, p.x));
            }
            if let Some(anchor) = app.sample_drag_anchor {
                if let Some(p) = pos {
                    let idx = index_at(&span, rect, p.x);
                    let (lo, hi) = (anchor.min(idx), anchor.max(idx));
                    app.sample_sel = Some(Selection::new(lo, hi + 1));
                    app.sample_sel_index = i;
                }
            }
            if response.drag_stopped() {
                app.sample_drag_anchor = None;
            }
            if response.clicked() {
                // A plain click clears the selection: operations then use the
                // whole sample again.
                app.sample_sel = None;
            }
            // Keep the stored scroll inside the sample (zoom changes shrink it).
            app.sample_view_start = span.start;
            paint_source(app, ui.painter_at(rect), rect, &span, lines);
        });
        ui.separator();
        ui.vertical(|ui| {
            ui.weak("quantized (this target)");
            let profile = app.song.target.profile();
            let rate = app.sample_target_rate();
            if let Some(sample) = app.song.samples.get(i) {
                let quant = resolved_sample_data(sample, &profile, rate);
                draw_values(ui, &quant, WAVE_MAX, size);
            }
        });
    });
}

/// Draw the source waveform, the zero line and the selection shading.
fn paint_source(
    app: &OliTrackerApp,
    painter: egui::Painter,
    rect: egui::Rect,
    span: &std::ops::Range<usize>,
    lines: bool,
) {
    painter.rect_filled(rect, 2.0, egui::Color32::from_gray(24));
    // Selection shading first, so the waveform stays readable on top of it.
    if let Some(sel) = app.sample_sel {
        if !sel.is_empty() {
            let x0 = x_at(rect, span, sel.start);
            let x1 = x_at(rect, span, sel.end);
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x0, rect.top()),
                    egui::pos2(x1.max(x0 + 1.0), rect.bottom()),
                ),
                0.0,
                egui::Color32::from_rgb(40, 60, 90),
            );
        }
    }
    painter.line_segment(
        [
            egui::pos2(rect.left(), rect.center().y),
            egui::pos2(rect.right(), rect.center().y),
        ],
        egui::Stroke::new(1.0, egui::Color32::from_gray(50)),
    );
    let Some(sample) = app.song.samples.get(app.selection.sample) else {
        return;
    };
    match &sample.source {
        Some(src) => draw_samples(&painter, rect, &src.samples, span, lines),
        None => {
            let level_max = app.song.target.profile().per_channel_max;
            let legacy = dequantize_levels(&sample.data, level_max);
            draw_samples(&painter, rect, &legacy, span, lines);
        }
    }
}

/// Draw `samples[span]` as a min/max envelope (zoomed out) or as a Steps/Lines
/// trace (zoomed in), full-scale i16 on the vertical axis.
fn draw_samples(
    painter: &egui::Painter,
    rect: egui::Rect,
    samples: &[i16],
    span: &std::ops::Range<usize>,
    lines: bool,
) {
    if span.is_empty() || samples.is_empty() {
        return;
    }
    let color = egui::Color32::LIGHT_GREEN;
    let stroke = egui::Stroke::new(1.0, color);
    let y_at = |v: i16| rect.center().y - (v as f32 / 32768.0) * (rect.height() / 2.0);
    let cols = rect.width().max(1.0) as usize;
    if span.len() > cols {
        for (c, (lo, hi)) in envelope(samples, span.clone(), cols).iter().enumerate() {
            let x = rect.left() + rect.width() * (c as f32 / cols as f32);
            painter.line_segment(
                [egui::pos2(x, y_at(*hi)), egui::pos2(x, y_at(*lo))],
                stroke,
            );
        }
        return;
    }
    let n = span.len();
    let denom = (n.saturating_sub(1)).max(1) as f32;
    let x_of = |k: usize| rect.left() + rect.width() * (k as f32 / denom);
    let y_of = |k: usize| y_at(samples[span.start + k]);
    if lines {
        let path: Vec<egui::Pos2> = (0..n).map(|k| egui::pos2(x_of(k), y_of(k))).collect();
        painter.add(egui::Shape::line(path, stroke));
    } else {
        for k in 0..n {
            let x0 = x_of(k);
            let x1 = if k + 1 < n { x_of(k + 1) } else { rect.right() };
            painter.line_segment([egui::pos2(x0, y_of(k)), egui::pos2(x1, y_of(k))], stroke);
            if k + 1 < n {
                painter.line_segment(
                    [egui::pos2(x1, y_of(k)), egui::pos2(x1, y_of(k + 1))],
                    egui::Stroke::new(0.5, egui::Color32::from_gray(70)),
                );
            }
        }
    }
}

/// Selection summary, the operation buttons and the gain control.
fn operations(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    let len = source_len(app);
    let sel = app.sample_sel.filter(|s| !s.is_empty());
    ui.horizontal_wrapped(|ui| match sel {
        Some(sel) => {
            let start = sel.start.min(len);
            let end = sel.end.min(len);
            ui.label(format!("selection: {start}..{end} ({} samples)", end.saturating_sub(start)));
            if ui.small_button("clear").clicked() {
                app.sample_sel = None;
            }
        }
        None => {
            ui.weak("no selection: operations use the whole sample");
        }
    });
    ui.horizontal_wrapped(|ui| {
        for op in [
            SampleOp::Trim,
            SampleOp::Cut,
            SampleOp::Reverse,
            SampleOp::Normalize,
        ] {
            op_button(app, ui, op);
        }
        ui.add(
            egui::DragValue::new(&mut app.sample_gain)
                .clamp_range(1..=800u16)
                .prefix("gain ")
                .suffix("%"),
        );
        op_button(app, ui, SampleOp::Gain(app.sample_gain));
        for op in [
            SampleOp::RemoveDc,
            SampleOp::FadeIn,
            SampleOp::FadeOut,
            SampleOp::Silence,
        ] {
            op_button(app, ui, op);
        }
    });
}

/// One operation button: runs the op and reports a no-op in the status bar.
fn op_button(app: &mut OliTrackerApp, ui: &mut egui::Ui, op: SampleOp) {
    let hover = match op {
        SampleOp::Trim => "Keep only the selection",
        SampleOp::Cut => "Delete the selection",
        SampleOp::Reverse => "Reverse the selection in time",
        SampleOp::Normalize => "Scale the selection so its peak reaches full scale",
        SampleOp::Gain(_) => "Scale the selection by the gain percentage",
        SampleOp::RemoveDc => "Subtract the selection's mean level (centre it on zero)",
        SampleOp::FadeIn => "Linear fade in over the selection",
        SampleOp::FadeOut => "Linear fade out over the selection",
        SampleOp::Silence => "Replace the selection with silence",
    };
    if ui.small_button(op.label()).on_hover_text(hover).clicked() {
        if !app.apply_sample_op(op) {
            app.status = Some(format!("{}: nothing changed", op.label()));
        }
    }
}

/// Length of the selected sample's source (`0` when nothing is selected).
fn source_len(app: &OliTrackerApp) -> usize {
    match app.song.samples.get(app.selection.sample) {
        Some(sample) => match &sample.source {
            Some(src) => src.samples.len(),
            None => sample.data.len(),
        },
        None => 0,
    }
}

/// The visible source range: `width_px * zoom` samples from `start`, clamped into
/// `0..len`. Pure, so the zoom/scroll maths is unit-tested.
pub(crate) fn visible_span(
    len: usize,
    start: usize,
    zoom: f32,
    width_px: f32,
) -> std::ops::Range<usize> {
    if len == 0 {
        return 0..0;
    }
    let zoom = if zoom.is_finite() { zoom.max(MIN_ZOOM) } else { 1.0 };
    let count = (width_px.max(1.0) * zoom).round().max(1.0) as usize;
    let count = count.min(len);
    let start = start.min(len - count);
    start..start + count
}

/// Source index under a horizontal pointer position inside `rect`.
pub(crate) fn index_at(span: &std::ops::Range<usize>, rect: egui::Rect, x: f32) -> usize {
    if span.is_empty() {
        return span.start;
    }
    let rel = ((x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 0.999_999);
    let idx = span.start + (rel * span.len() as f32) as usize;
    idx.min(span.end - 1)
}

/// Horizontal pixel position of source index `idx` inside `rect`.
fn x_at(rect: egui::Rect, span: &std::ops::Range<usize>, idx: usize) -> f32 {
    if span.is_empty() {
        return rect.left();
    }
    let rel = (idx.saturating_sub(span.start)) as f32 / span.len() as f32;
    rect.left() + rect.width() * rel.clamp(0.0, 1.0)
}

/// Min/max of each of `cols` equal slices of `samples[span]`, for the zoomed-out
/// envelope. Always returns `cols` entries (empty columns are `(0, 0)`). Pure.
pub(crate) fn envelope(
    samples: &[i16],
    span: std::ops::Range<usize>,
    cols: usize,
) -> Vec<(i16, i16)> {
    let cols = cols.max(1);
    let len = span.len();
    let mut out = Vec::with_capacity(cols);
    if len == 0 || samples.is_empty() {
        return vec![(0, 0); cols];
    }
    for c in 0..cols {
        let start = (span.start + c * len / cols).min(span.end);
        let end = (span.start + (c + 1) * len / cols).max(start + 1).min(span.end);
        let slice = samples.get(start..end).unwrap_or(&[]);
        let (mut lo, mut hi) = (i16::MAX, i16::MIN);
        for v in slice {
            lo = lo.min(*v);
            hi = hi.max(*v);
        }
        out.push(if slice.is_empty() { (0, 0) } else { (lo, hi) });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect() -> egui::Rect {
        egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(100.0, 90.0))
    }

    #[test]
    fn visible_span_clamps_start_and_count() {
        // 1000 samples, 1 sample/px, 100 px: the first screenful.
        assert_eq!(visible_span(1000, 0, 1.0, 100.0), 0..100);
        // Scrolling past the end clamps to the last screenful.
        assert_eq!(visible_span(1000, 5000, 1.0, 100.0), 900..1000);
        assert_eq!(visible_span(1000, 400, 1.0, 100.0), 400..500);
        // Zoomed out far enough, the whole sample is shown.
        assert_eq!(visible_span(1000, 0, 20.0, 100.0), 0..1000);
        // A short sample never yields a span past its end.
        assert_eq!(visible_span(3, 0, 1.0, 100.0), 0..3);
        assert_eq!(visible_span(3, 9, 1.0, 100.0), 0..3);
        // Degenerate inputs stay sane.
        assert_eq!(visible_span(0, 0, 1.0, 100.0), 0..0);
        assert_eq!(visible_span(100, 0, 0.0, 0.0), 0..1);
    }

    #[test]
    fn index_at_maps_pixels_to_source_indices() {
        let span = 200..300;
        assert_eq!(index_at(&span, rect(), 0.0), 200);
        assert_eq!(index_at(&span, rect(), 99.9), 299, "the last pixel is the last sample");
        assert_eq!(index_at(&span, rect(), 50.0), 250);
        // Positions outside the rect clamp into the span.
        assert_eq!(index_at(&span, rect(), -20.0), 200);
        assert_eq!(index_at(&span, rect(), 400.0), 299);
        // An empty span degrades to its start.
        assert_eq!(index_at(&(7..7), rect(), 40.0), 7);
    }

    #[test]
    fn envelope_reduces_to_one_min_max_per_column() {
        let samples: Vec<i16> = (0..100).map(|i| (i as i16) * 100 - 5000).collect();
        let cols = envelope(&samples, 0..100, 10);
        assert_eq!(cols.len(), 10);
        assert_eq!(cols[0].0, -5000, "first column starts at the lowest value");
        assert_eq!(cols[9].1, 4900, "last column reaches the highest value");
        assert!(cols.iter().all(|(lo, hi)| lo <= hi));
        // A single column covers the whole span.
        let one = envelope(&samples, 0..100, 1);
        assert_eq!(one, vec![(-5000, 4900)]);
        // Empty inputs stay sized.
        assert_eq!(envelope(&[], 0..0, 3), vec![(0, 0); 3]);
        assert_eq!(envelope(&samples, 50..50, 2), vec![(0, 0); 2]);
    }

    #[test]
    fn x_at_inverts_index_at() {
        let span = 0..100;
        for idx in [0usize, 1, 42, 99] {
            let x = x_at(rect(), &span, idx);
            assert_eq!(index_at(&span, rect(), x), idx, "index {idx} round-trips");
        }
    }
}

