//! Wavetable editor (UI_SPEC "Wavetable editor"). Edits the selected wavetable:
//! name, width and height (any size, default 256x21), freehand drawing on the
//! plot (Steps/Lines view), a Dec/Hex numeric row, and shape presets (sine, saw,
//! square with a duty parameter, triangle, noise) plus clear. The quantized result
//! for the current target is previewed beside the source. Every edit (draw
//! stroke, preset, resize, rename) goes through an undo snapshot.
//!
//! WAV import and the low-pass filter are intentionally out of scope here.

use eframe::egui;
use olitracker_core::song::{quantize_wavetable, Wavetable, WAVE_MAX};

use crate::app::{AuditionSource, OliTrackerApp};

/// Upper bounds on editable wavetable dimensions (points are `u16`; the export
/// stage resamples to the target's 256 slots regardless of width).
const MAX_WT_WIDTH: usize = 4096;
const MAX_WT_HEIGHT: u16 = 1024;

/// Render the wavetable editor into the given UI (inside the right editor panel).
pub fn show(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    let region_start = ui.cursor().min;
    ui.heading("Wavetable");
    let i = app.selection.wavetable;
    if app.song.wavetables.get(i).is_none() {
        ui.weak("no wavetable selected");
        return;
    }

    // --- Name ----------------------------------------------------------
    let mut name = app.song.wavetables[i].name.clone();
    ui.horizontal(|ui| {
        ui.label("name:");
        let resp = ui.add(
            egui::TextEdit::singleline(&mut name)
                .id_source("wavetable_editor_name")
                .desired_width(180.0),
        );
        if resp.changed() {
            app.push_undo();
            if let Some(wt) = app.song.wavetables.get_mut(i) {
                wt.name = name;
            }
        }
    });

    // --- Size (width x height, any size) -------------------------------
    let mut width = app.song.wavetables[i].width;
    let mut height = app.song.wavetables[i].height;
    let mut size_changed = false;
    ui.horizontal(|ui| {
        ui.label("w:");
        if ui
            .add(egui::DragValue::new(&mut width).clamp_range(1..=MAX_WT_WIDTH))
            .changed()
        {
            size_changed = true;
        }
        ui.label("h:");
        if ui
            .add(egui::DragValue::new(&mut height).clamp_range(1..=MAX_WT_HEIGHT))
            .changed()
        {
            size_changed = true;
        }
        ui.weak(format!("{} pts", app.song.wavetables[i].points.len()));
    });
    if size_changed {
        apply_size(app, i, width, height);
    }

    // --- View + numeric base toggles -----------------------------------
    ui.horizontal(|ui| {
        ui.label("view:");
        if ui.selectable_label(!app.wavetable_lines, "steps").clicked() {
            app.wavetable_lines = false;
        }
        if ui.selectable_label(app.wavetable_lines, "lines").clicked() {
            app.wavetable_lines = true;
        }
        ui.separator();
        if ui.selectable_label(!app.wavetable_hex, "dec").clicked() {
            app.wavetable_hex = false;
        }
        if ui.selectable_label(app.wavetable_hex, "hex").clicked() {
            app.wavetable_hex = true;
        }
    });

    // --- Presets -------------------------------------------------------
    let width = app.song.wavetables[i].width;
    let height = app.song.wavetables[i].height;
    let mut chosen: Option<Preset> = None;
    ui.horizontal_wrapped(|ui| {
        if ui.button("sine").clicked() {
            chosen = Some(Preset::Sine);
        }
        if ui.button("saw").clicked() {
            chosen = Some(Preset::Saw);
        }
        if ui.button("square").clicked() {
            chosen = Some(Preset::Square);
        }
        ui.add(
            egui::DragValue::new(&mut app.wavetable_duty)
                .clamp_range(1..=99u8)
                .prefix("duty ")
                .suffix("%"),
        );
        if ui.button("tri").clicked() {
            chosen = Some(Preset::Triangle);
        }
        if ui.button("noise").clicked() {
            chosen = Some(Preset::Noise);
        }
        if ui.button("clear").clicked() {
            chosen = Some(Preset::Clear);
        }
    });
    if let Some(preset) = chosen {
        let points = preset_points(preset, width, height, app.wavetable_duty);
        app.push_undo();
        if let Some(wt) = app.song.wavetables.get_mut(i) {
            wt.points = points;
        }
        app.status = Some(format!("Wavetable preset: {}", preset.label()));
    }

    ui.separator();

    // --- Source plot (editable) beside the quantized preview -----------
    let lines = app.wavetable_lines;
    let total = ui.available_width();
    let each = ((total - 16.0) / 2.0).clamp(70.0, 260.0);
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.weak("source (drag to draw)");
            source_plot(app, i, ui, lines, egui::vec2(each, 78.0));
        });
        ui.separator();
        ui.vertical(|ui| {
            ui.weak("quantized");
            let profile = app.song.target.profile();
            if let Some(wt) = app.song.wavetables.get(i) {
                let quant = quantize_wavetable(wt, &profile);
                draw_values(ui, &quant, WAVE_MAX, egui::vec2(each, 78.0));
            }
        });
    });

    // --- Numeric row (Dec/Hex) -----------------------------------------
    ui.add_space(4.0);
    let pts = app.song.wavetables[i].points.clone();
    let mut row = String::new();
    for (k, &p) in pts.iter().enumerate() {
        if k > 0 {
            row.push(' ');
        }
        if app.wavetable_hex {
            row.push_str(&format!("{p:02X}"));
        } else {
            row.push_str(&p.to_string());
        }
    }
    egui::ScrollArea::horizontal()
        .id_source("wavetable_numeric_row")
        .max_height(20.0)
        .show(ui, |ui| {
            ui.monospace(row);
        });

    // The wavetable editor is a "list" audition panel: a click anywhere in its
    // drawn area makes the selected instrument the audition source (step 8g keeps
    // the rule across the tabbed editor panel).
    let drawn = ui.min_rect();
    let region = egui::Rect::from_min_max(region_start, drawn.right_bottom());
    if ui.input(|i| i.pointer.any_click())
        && ui
            .ctx()
            .pointer_interact_pos()
            .map_or(false, |p| region.contains(p))
    {
        app.audition_source = AuditionSource::List;
    }
}


/// Resize the selected wavetable, resampling the existing shape to the new
/// dimensions and pushing one undo snapshot. No-op when the size is unchanged.
fn apply_size(app: &mut OliTrackerApp, index: usize, new_width: usize, new_height: u16) {
    let new_width = new_width.clamp(1, MAX_WT_WIDTH);
    let new_height = new_height.clamp(1, MAX_WT_HEIGHT);
    let (points, name) = {
        let Some(wt) = app.song.wavetables.get(index) else {
            return;
        };
        if new_width == wt.width && new_height == wt.height {
            return;
        }
        (
            resample_points(&wt.points, wt.height, new_width, new_height),
            wt.name.clone(),
        )
    };
    app.push_undo();
    if let Ok(new_wt) = Wavetable::new(name, new_width, new_height, points) {
        app.song.wavetables[index] = new_wt;
        app.status = Some(format!("Wavetable {new_width}x{new_height}"));
    }
}

/// Resample `points` (at `old_h` height) onto `new_w` points scaled to `new_h`.
/// Width uses nearest-neighbour sampling; height scales proportionally (rounded),
/// so a pure width change is an exact resample and a pure height change keeps the
/// shape. Always returns exactly `new_w` clamped points. Pure, testable.
fn resample_points(points: &[u16], old_h: u16, new_w: usize, new_h: u16) -> Vec<u16> {
    let new_w = new_w.max(1);
    let old_w = points.len();
    let mut out = Vec::with_capacity(new_w);
    for i in 0..new_w {
        let src = if old_w == 0 { 0 } else { i * old_w / new_w };
        let p = points.get(src).copied().unwrap_or(0) as u32;
        let scaled = if old_h == 0 {
            0
        } else {
            (p * new_h as u32 + (old_h as u32) / 2) / old_h as u32
        };
        out.push(scaled.min(new_h.max(1) as u32) as u16);
    }
    out
}

/// A shape preset for the wavetable points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Preset {
    Sine,
    Saw,
    Square,
    Triangle,
    Noise,
    Clear,
}

impl Preset {
    fn label(self) -> &'static str {
        match self {
            Preset::Sine => "sine",
            Preset::Saw => "saw",
            Preset::Square => "square",
            Preset::Triangle => "triangle",
            Preset::Noise => "noise",
            Preset::Clear => "clear",
        }
    }
}

/// Generate `width` preset points in `0..=height`. Pure and deterministic (noise
/// uses a fixed-seed LCG), so it is safe to unit-test. `duty_percent` only affects
/// [`Preset::Square`].
fn preset_points(
    preset: Preset,
    width: usize,
    height: u16,
    duty_percent: u8,
) -> Vec<u16> {
    let w = width.max(1);
    let h = height.max(1) as f32;
    let duty = (duty_percent.clamp(1, 99) as f32) / 100.0;
    let mut out = Vec::with_capacity(w);
    // Deterministic noise seed so the generated table is reproducible.
    let mut lcg: u32 = 0x1234_5678;
    for i in 0..w {
        let t = i as f32 / w as f32; // one cycle, 0.0 .. 1.0 (exclusive end)
        let v = match preset {
            Preset::Sine => ((std::f32::consts::TAU * t).sin() * 0.5 + 0.5) * h,
            Preset::Saw => t * h,
            Preset::Square => {
                if t < duty {
                    h
                } else {
                    0.0
                }
            }
            Preset::Triangle => {
                let tri = if t < 0.5 { t * 2.0 } else { 2.0 - t * 2.0 };
                tri * h
            }
            Preset::Noise => {
                lcg = lcg.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((lcg >> 16) as f32 / 65535.0) * h
            }
            Preset::Clear => 0.0,
        };
        out.push(v.round().clamp(0.0, h) as u16);
    }
    out
}


/// Editable source plot: paints the current points (Steps or Lines) and handles
/// freehand drawing. A whole stroke is one undo snapshot; intermediate indices are
/// interpolated so fast drags stay connected.
fn source_plot(
    app: &mut OliTrackerApp,
    index: usize,
    ui: &mut egui::Ui,
    lines: bool,
    size: egui::Vec2,
) {
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());

    let (width, height) = match app.song.wavetables.get(index) {
        Some(wt) => (wt.width, wt.height),
        None => return,
    };

    // Process input before painting so the plot reflects the edit immediately.
    let interacting = response.clicked() || response.dragged();
    if response.drag_started() || response.clicked() {
        app.push_undo();
        app.wavetable_draw_prev = None;
    }
    if interacting {
        if let Some(pos) = response.interact_pointer_pos() {
            let (idx, val) = map_to_point(rect, pos, width, height);
            let prev = app.wavetable_draw_prev;
            apply_stroke(app, index, prev, idx, val);
            app.wavetable_draw_prev = Some((idx, val));
        }
    }
    if response.drag_stopped() {
        app.wavetable_draw_prev = None;
    }

    // Paint.
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, egui::Color32::from_gray(24));
    painter.line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        egui::Stroke::new(1.0, egui::Color32::from_gray(60)),
    );
    if let Some(wt) = app.song.wavetables.get(index) {
        draw_points(
            &painter,
            rect,
            &wt.points,
            wt.height,
            lines,
            egui::Color32::LIGHT_GREEN,
        );
    }
}

/// Map a pointer position inside `rect` to a `(point index, value)` pair.
fn map_to_point(rect: egui::Rect, pos: egui::Pos2, width: usize, height: u16) -> (usize, u16) {
    let w = width.max(1);
    let h = height.max(1);
    let x = (pos.x - rect.left()) / rect.width().max(1.0);
    let idx = (x.clamp(0.0, 1.0) * (w.saturating_sub(1)) as f32).round() as usize;
    let y = (rect.bottom() - pos.y) / rect.height().max(1.0);
    let val = (y.clamp(0.0, 1.0) * h as f32).round() as u16;
    (idx.min(w - 1), val.min(h))
}

/// Write a stroke segment from `prev` to `(idx, val)`, interpolating intermediate
/// points. Clamps values into `0..=height`.
fn apply_stroke(
    app: &mut OliTrackerApp,
    index: usize,
    prev: Option<(usize, u16)>,
    idx: usize,
    val: u16,
) {
    let Some(wt) = app.song.wavetables.get_mut(index) else {
        return;
    };
    let h = wt.height;
    let max_idx = wt.points.len().saturating_sub(1);
    let idx = idx.min(max_idx);
    let val = val.min(h);
    let set = |points: &mut [u16], k: usize, v: u16| {
        if let Some(p) = points.get_mut(k) {
            *p = v.min(h);
        }
    };
    match prev {
        Some((pi, pv)) if pi != idx => {
            let (lo, hi, lo_v, hi_v) = if pi < idx {
                (pi, idx, pv, val)
            } else {
                (idx, pi, val, pv)
            };
            for k in lo..=hi {
                let t = if hi == lo {
                    0.0
                } else {
                    (k - lo) as f32 / (hi - lo) as f32
                };
                let v = (lo_v as f32 + (hi_v as f32 - lo_v as f32) * t).round() as u16;
                set(&mut wt.points, k, v);
            }
        }
        _ => set(&mut wt.points, idx, val),
    }
}

/// Paint `points` (each in `0..=height`) as Steps or a connected Line.
fn draw_points(
    painter: &egui::Painter,
    rect: egui::Rect,
    points: &[u16],
    height: u16,
    lines: bool,
    color: egui::Color32,
) {
    if points.is_empty() {
        return;
    }
    let h = height.max(1) as f32;
    let n = points.len();
    let denom = (n.saturating_sub(1)).max(1) as f32;
    let x_at = |i: usize| rect.left() + rect.width() * (i as f32 / denom);
    let y_at = |v: u16| rect.bottom() - rect.height() * (v as f32 / h);
    if lines {
        let path: Vec<egui::Pos2> = points
            .iter()
            .enumerate()
            .map(|(i, &v)| egui::pos2(x_at(i), y_at(v)))
            .collect();
        painter.add(egui::Shape::line(path, egui::Stroke::new(1.0, color)));
    } else {
        for (i, &v) in points.iter().enumerate() {
            let x0 = x_at(i);
            let x1 = if i + 1 < n { x_at(i + 1) } else { rect.right() };
            let y = y_at(v);
            painter.line_segment(
                [egui::pos2(x0, y), egui::pos2(x1, y)],
                egui::Stroke::new(1.0, color),
            );
            if i + 1 < n {
                let y2 = y_at(points[i + 1]);
                painter.line_segment(
                    [egui::pos2(x1, y), egui::pos2(x1, y2)],
                    egui::Stroke::new(0.5, egui::Color32::from_gray(70)),
                );
            }
        }
    }
}

/// Paint a read-only quantized preview as a connected line (values `0..=max`).
///
/// Shared with the sample editor, which previews the resolved sample bytes with
/// the same palette.
pub(crate) fn draw_values(ui: &mut egui::Ui, data: &[u8], max: u8, size: egui::Vec2) {
    let (rect, _resp) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, egui::Color32::from_gray(24));
    if data.is_empty() {
        return;
    }
    let m = max.max(1) as f32;
    let n = data.len();
    let denom = (n.saturating_sub(1)).max(1) as f32;
    let path: Vec<egui::Pos2> = data
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            egui::pos2(
                rect.left() + rect.width() * (i as f32 / denom),
                rect.bottom() - rect.height() * (v as f32 / m),
            )
        })
        .collect();
    painter.add(egui::Shape::line(
        path,
        egui::Stroke::new(1.0, egui::Color32::LIGHT_BLUE),
    ));
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resample_identity_when_size_unchanged() {
        let pts: Vec<u16> = vec![0, 5, 10, 21];
        let out = resample_points(&pts, 21, 4, 21);
        assert_eq!(out, pts);
    }

    #[test]
    fn resample_width_uses_nearest_neighbour() {
        // 4 -> 2 keeps indices 0 and 2 (i * 4 / 2).
        let pts: Vec<u16> = vec![0, 5, 10, 21];
        assert_eq!(resample_points(&pts, 21, 2, 21), vec![0, 10]);
        // 2 -> 4 repeats each point twice (i * 2 / 4).
        assert_eq!(resample_points(&[0, 21], 21, 4, 21), vec![0, 0, 21, 21]);
    }

    #[test]
    fn resample_height_scales_and_clamps() {
        // Half height rounds to half values, never above the new max.
        let out = resample_points(&[0, 21, 10], 21, 3, 10);
        assert_eq!(out, vec![0, 10, 5]);
        assert!(out.iter().all(|&v| v <= 10));
        // Growing height scales up but stays within range.
        let up = resample_points(&[0, 5, 10], 10, 3, 21);
        assert_eq!(up, vec![0, 11, 21]);
        assert!(up.iter().all(|&v| v <= 21));
    }

    #[test]
    fn resample_empty_source_is_zeroed() {
        let out = resample_points(&[], 21, 3, 21);
        assert_eq!(out, vec![0, 0, 0]);
        assert_eq!(out.len(), 3);
    }

    #[test]
    fn preset_sine_oscillates_around_center() {
        let pts = preset_points(Preset::Sine, 256, 21, 50);
        assert_eq!(pts.len(), 256);
        // A sine starts at its zero crossing, i.e. the DAC mid level: round(21/2).
        assert_eq!(pts[0], 11, "sine starts at the mid level");
        assert_eq!(*pts.iter().min().unwrap(), 0, "sine reaches the bottom");
        assert_eq!(*pts.iter().max().unwrap(), 21, "sine reaches the top");
        assert!(pts.iter().all(|&v| v <= 21), "values stay within height");
    }

    #[test]
    fn preset_saw_is_a_ramp() {
        let pts = preset_points(Preset::Saw, 10, 21, 50);
        assert_eq!(pts[0], 0);
        assert!(pts.windows(2).all(|w| w[0] <= w[1]), "saw is monotonic");
        // t = i/10, so the last sample is 0.9 * 21 = 18.9 -> 19 (never wraps).
        assert_eq!(*pts.iter().max().unwrap(), 19, "ramp stops below full height");
    }

    #[test]
    fn preset_square_respects_duty() {
        // 25% duty on 100 points: first 25 high, the rest low.
        let pts = preset_points(Preset::Square, 100, 21, 25);
        let high = pts.iter().filter(|&&v| v == 21).count();
        let low = pts.iter().filter(|&&v| v == 0).count();
        assert_eq!(high, 25);
        assert_eq!(low, 75);
    }

    #[test]
    fn preset_triangle_endpoints_and_middle() {
        let pts = preset_points(Preset::Triangle, 100, 21, 50);
        assert_eq!(pts[0], 0);
        assert_eq!(pts[50], 21, "triangle peaks in the middle");
        assert!(pts.iter().all(|&v| v <= 21));
    }

    #[test]
    fn preset_noise_is_deterministic_and_in_range() {
        let a = preset_points(Preset::Noise, 64, 21, 50);
        let b = preset_points(Preset::Noise, 64, 21, 50);
        assert_eq!(a, b, "noise uses a fixed seed, so it is reproducible");
        assert!(a.iter().all(|&v| v <= 21));
        assert!(a.iter().any(|&v| v != a[0]), "noise is not a flat line");
    }

    #[test]
    fn preset_clear_is_all_zero() {
        assert_eq!(preset_points(Preset::Clear, 8, 21, 50), vec![0; 8]);
    }
}

