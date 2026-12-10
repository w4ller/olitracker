//! Fixed pixel geometry of the pattern grid (UI_SPEC "Pattern window").
//!
//! The grid is laid out from **constants only**: one width per column kind, a
//! fixed row height and a fixed gap between channel blocks. Nothing is measured
//! from the text, so a cell is exactly as wide when it is empty (`...`) as when it
//! holds a note, and a monospace string of a different length never changes a
//! column width.
//!
//! [`GridLayout`] turns that geometry into rectangles. The two header rows, every
//! data row, the cursor/selection highlights and the mouse hit-testing all come
//! from the same functions, so a header label is guaranteed to sit exactly over the
//! data column it names, and a click lands on the cell drawn under the pointer.
//!
//! Column order inside one channel block (the same order the cursor uses, see
//! [`field_kind_at`]): note, instrument, volume, then `kind` + `param` per effect
//! column. `channel_x(ch) = ROW_NUM_W + ch * pitch()` with
//! `pitch() = block_w() + CHANNEL_GAP_W`, i.e. every channel block has the same
//! width and the same distance from the previous one.

use eframe::egui;

use crate::app::FieldKind;

// --- Fixed column widths, in points ----------------------------------------

/// Width of the row-number gutter (`RR`).
pub(crate) const ROW_NUM_W: f32 = 28.0;
/// Width of the note column: a name (`C-3`, `C#7`) or `OFF`/`...`.
pub(crate) const NOTE_W: f32 = 34.0;
/// Width of the instrument column (two hex digits).
pub(crate) const INST_W: f32 = 24.0;
/// Width of the volume column (two hex digits).
pub(crate) const VOL_W: f32 = 24.0;
/// Width of one effect-kind column (two hex digits).
pub(crate) const FX_KIND_W: f32 = 20.0;
/// Width of one effect-parameter column (two hex digits).
pub(crate) const FX_PARAM_W: f32 = 24.0;
/// Gap between the end of a channel block and the start of the next one.
pub(crate) const CHANNEL_GAP_W: f32 = 12.0;
/// Width of the speaker-toggle slot at the left of a channel header block. It is
/// part of the header block only: a data column never pays for it.
pub(crate) const ICON_SLOT_W: f32 = 18.0;
/// Horizontal padding between a cell's left edge and its text.
pub(crate) const CELL_PAD_L: f32 = 3.0;
/// Size of the speaker icon itself, centred in [`ICON_SLOT_W`]. Small enough to
/// sit inside the slot without touching the `CHn` label.
pub(crate) const SPEAKER_SIZE: egui::Vec2 = egui::vec2(15.0, 13.0);
/// Number of header rows above the data rows: `CHn NN` + field names.
pub(crate) const HEADER_ROWS: usize = 2;

/// Resolve a local field index to its kind: note, instrument, volume, then a
/// `kind`/`param` pair per effect column.
///
/// This is the single definition of the channel field layout: the grid geometry
/// sizes columns from it and [`crate::app::OliTrackerApp::field_kind`] exposes it
/// to the key handling, so the two can never disagree.
pub(crate) fn field_kind_at(local: usize) -> FieldKind {
    match local {
        0 => FieldKind::Note,
        1 => FieldKind::Instrument,
        2 => FieldKind::Volume,
        n => {
            let rest = n - 3;
            if rest % 2 == 0 {
                FieldKind::EffectKind(rest / 2)
            } else {
                FieldKind::EffectParam(rest / 2)
            }
        }
    }
}

/// The fixed metric of the pattern grid for one song layout.
///
/// `Copy` and cheap: build it once per frame from the song's effect-column count
/// and the target's channel count, then ask it for every x position.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GridGeometry {
    /// Effect columns per channel (`song.effect_columns`, at least 1).
    pub effect_columns: usize,
    /// Channels in the song (`Target::channel_count`).
    pub channels: usize,
    /// Height of one row, header rows included.
    pub row_h: f32,
}

impl GridGeometry {
    /// Build the metric. `text_height` is the monospace line height of the current
    /// style; the row is a couple of points taller so cell fills keep a gap.
    pub(crate) fn new(effect_columns: usize, channels: usize, text_height: f32) -> Self {
        Self {
            effect_columns: effect_columns.max(1),
            channels,
            row_h: (text_height + 2.0).max(14.0),
        }
    }

    /// Fields per channel: note, instrument, volume, then a kind/param pair per
    /// effect column (the same count as `OliTrackerApp::fields_per_channel`).
    pub(crate) fn fields_per_channel(&self) -> usize {
        3 + 2 * self.effect_columns
    }

    /// Fixed width of the column that holds field `local`.
    pub(crate) fn field_width(&self, local: usize) -> f32 {
        match field_kind_at(local) {
            FieldKind::Note => NOTE_W,
            FieldKind::Instrument => INST_W,
            FieldKind::Volume => VOL_W,
            FieldKind::EffectKind(_) => FX_KIND_W,
            FieldKind::EffectParam(_) => FX_PARAM_W,
        }
    }

    /// Distance from the left edge of a channel block to field `local`.
    pub(crate) fn field_offset(&self, local: usize) -> f32 {
        (0..local).map(|l| self.field_width(l)).sum()
    }

    /// Width of one channel block: all of its fields, without the gap.
    pub(crate) fn block_w(&self) -> f32 {
        self.field_offset(self.fields_per_channel())
    }

    /// Distance between the left edges of two consecutive channel blocks.
    pub(crate) fn pitch(&self) -> f32 {
        self.block_w() + CHANNEL_GAP_W
    }

    /// x of channel `ch`'s block, measured from the grid's left edge.
    pub(crate) fn channel_x(&self, ch: usize) -> f32 {
        ROW_NUM_W + ch as f32 * self.pitch()
    }

    /// x of `(ch, local)`, measured from the grid's left edge. Used for data cells
    /// **and** for header cells, so the two rows cannot drift apart.
    pub(crate) fn field_x(&self, ch: usize, local: usize) -> f32 {
        self.channel_x(ch) + self.field_offset(local)
    }

    /// Total grid width: gutter, every block and the gaps (the last gap is padding).
    pub(crate) fn grid_width(&self) -> f32 {
        ROW_NUM_W + self.channels as f32 * self.pitch()
    }

    /// Total height of the two header rows.
    pub(crate) fn header_height(&self) -> f32 {
        HEADER_ROWS as f32 * self.row_h
    }

    /// y of data row `row`, measured from the grid's top edge.
    pub(crate) fn row_y(&self, row: usize) -> f32 {
        self.header_height() + row as f32 * self.row_h
    }

    /// Total grid height for `rows` data rows.
    pub(crate) fn grid_height(&self, rows: usize) -> f32 {
        self.header_height() + rows as f32 * self.row_h
    }
}

/// A pattern cell: one row, one channel, one field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Cell {
    pub row: usize,
    pub ch: usize,
    pub local: usize,
}

impl Cell {
    /// Linear field index used by the cursor (`ch * fields_per_channel + local`).
    pub(crate) fn field_index(&self, fields_per_channel: usize) -> usize {
        self.ch * fields_per_channel + self.local
    }
}

/// [`GridGeometry`] placed at a concrete screen position.
///
/// Every rectangle the pattern grid draws or hit-tests comes from here: the two
/// header rows, the data cells, the beat/playing-row bands, the block-selection
/// fills, the cursor cell and the mouse hit-test.
#[derive(Clone, Copy, Debug)]
pub(crate) struct GridLayout {
    pub geom: GridGeometry,
    /// Top-left corner of the grid in screen coordinates.
    pub origin: egui::Pos2,
}

impl GridLayout {
    pub(crate) fn new(geom: GridGeometry, origin: egui::Pos2) -> Self {
        Self { geom, origin }
    }

    fn rect(&self, x: f32, y: f32, w: f32, h: f32) -> egui::Rect {
        egui::Rect::from_min_size(
            self.origin + egui::vec2(x, y),
            egui::vec2(w.max(0.0), h.max(0.0)),
        )
    }

    /// The whole grid, header rows included (the allocated size).
    pub(crate) fn bounds(&self, rows: usize) -> egui::Rect {
        self.rect(0.0, 0.0, self.geom.grid_width(), self.geom.grid_height(rows))
    }

    /// Header row 0: the fixed speaker-icon slot of channel `ch`.
    pub(crate) fn speaker_slot(&self, ch: usize) -> egui::Rect {
        self.rect(self.geom.channel_x(ch), 0.0, ICON_SLOT_W, self.geom.row_h)
    }

    /// Header row 0: the icon itself, centred inside [`GridLayout::speaker_slot`].
    pub(crate) fn speaker_icon(&self, ch: usize) -> egui::Rect {
        egui::Rect::from_center_size(self.speaker_slot(ch).center(), SPEAKER_SIZE)
    }

    /// Header row 0: the `CHn NN` label area, right after the icon slot and inside
    /// the same block.
    pub(crate) fn channel_label(&self, ch: usize) -> egui::Rect {
        self.rect(
            self.geom.channel_x(ch) + ICON_SLOT_W,
            0.0,
            self.geom.block_w() - ICON_SLOT_W,
            self.geom.row_h,
        )
    }

    /// Header row 1: the field-name cell of `(ch, local)`. Same x and width as
    /// [`GridLayout::cell`] — this is what keeps the header over its columns.
    pub(crate) fn field_header(&self, ch: usize, local: usize) -> egui::Rect {
        self.rect(
            self.geom.field_x(ch, local),
            self.geom.row_h,
            self.geom.field_width(local),
            self.geom.row_h,
        )
    }

    /// A data cell: one row, one channel, one field.
    pub(crate) fn cell(&self, row: usize, ch: usize, local: usize) -> egui::Rect {
        self.rect(
            self.geom.field_x(ch, local),
            self.geom.row_y(row),
            self.geom.field_width(local),
            self.geom.row_h,
        )
    }

    /// A data row band across the whole grid (row numbers and gaps included), for
    /// the beat / playing-row fill.
    pub(crate) fn row_band(&self, row: usize) -> egui::Rect {
        self.rect(
            0.0,
            self.geom.row_y(row),
            self.geom.grid_width(),
            self.geom.row_h,
        )
    }

    /// The `RR` gutter cell of a data row.
    pub(crate) fn row_number(&self, row: usize) -> egui::Rect {
        self.rect(0.0, self.geom.row_y(row), ROW_NUM_W, self.geom.row_h)
    }

    /// A whole channel block across `rows` data rows, used for a block selection.
    pub(crate) fn channel_block(&self, ch: usize, rows: usize) -> egui::Rect {
        self.rect(
            self.geom.channel_x(ch),
            self.geom.header_height(),
            self.geom.block_w(),
            rows as f32 * self.geom.row_h,
        )
    }

    /// The clickable data area: everything below the two header rows, right of the
    /// gutter.
    pub(crate) fn data_area(&self, rows: usize) -> egui::Rect {
        self.rect(
            ROW_NUM_W,
            self.geom.header_height(),
            self.geom.grid_width() - ROW_NUM_W,
            rows as f32 * self.geom.row_h,
        )
    }

    /// The cell under `pos`, or `None` in the header rows, on a row number, in an
    /// inter-channel gap or outside the grid.
    ///
    /// Exact inverse of [`GridLayout::cell`]: the click path and the painting use
    /// the same numbers.
    pub(crate) fn cell_at(&self, pos: egui::Pos2, rows: usize) -> Option<Cell> {
        if rows == 0 || !self.data_area(rows).contains(pos) {
            return None;
        }
        let rel_x = pos.x - self.origin.x - ROW_NUM_W;
        let pitch = self.geom.pitch();
        let ch = (rel_x / pitch) as usize;
        if ch >= self.geom.channels {
            return None;
        }
        let within_block = rel_x - ch as f32 * pitch;
        if within_block >= self.geom.block_w() {
            return None; // the gap between two channel blocks
        }
        let row = ((pos.y - self.origin.y - self.geom.header_height()) / self.geom.row_h) as usize;
        if row >= rows {
            return None;
        }
        let mut x = 0.0;
        for local in 0..self.geom.fields_per_channel() {
            if within_block < x + self.geom.field_width(local) {
                return Some(Cell { row, ch, local });
            }
            x += self.geom.field_width(local);
        }
        None
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use olitracker_core::song::Target;

    /// The layouts that exist today: every released target (all 3 channels, see
    /// `Target::channel_count`) with 1..=3 effect columns (the editor allows 1..=3).
    fn layouts() -> Vec<GridGeometry> {
        let mut out = Vec::new();
        for target in [Target::Th3V03, Target::Th3V04, Target::Th3V05] {
            for cols in 1..=3usize {
                out.push(GridGeometry::new(cols, target.channel_count(), 12.0));
            }
        }
        out
    }

    fn layout(channels: usize, cols: usize) -> GridLayout {
        GridLayout::new(
            GridGeometry::new(cols, channels, 12.0),
            egui::pos2(37.0, 11.0),
        )
    }

    #[test]
    fn header_cells_share_the_data_cell_columns() {
        for geom in layouts() {
            let layout = GridLayout::new(geom, egui::pos2(37.0, 11.0));
            let fpc = geom.fields_per_channel();
            for ch in 0..geom.channels {
                for local in 0..fpc {
                    let header = layout.field_header(ch, local);
                    for row in [0usize, 1, 7, 63] {
                        let cell = layout.cell(row, ch, local);
                        assert_eq!(
                            (header.left(), header.width()),
                            (cell.left(), cell.width()),
                            "ch{ch} local{local} header must sit over the data column"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn channel_blocks_have_one_fixed_width_and_pitch() {
        for geom in layouts() {
            let expected_block = NOTE_W
                + INST_W
                + VOL_W
                + geom.effect_columns as f32 * (FX_KIND_W + FX_PARAM_W);
            assert_eq!(
                geom.block_w(),
                expected_block,
                "block width is the sum of its columns"
            );
            assert_eq!(geom.channel_x(0), ROW_NUM_W);
            for ch in 1..geom.channels {
                assert_eq!(
                    geom.channel_x(ch) - geom.channel_x(ch - 1),
                    geom.pitch(),
                    "every channel starts at the same pitch"
                );
            }
            // The right edge of the last data cell stays inside the grid.
            let last = geom.channel_x(geom.channels - 1) + geom.block_w();
            assert!(last <= geom.grid_width());
        }
    }

    #[test]
    fn the_speaker_slot_never_widens_a_data_column() {
        let layout = layout(3, 1);
        let geom = layout.geom;
        let fpc = geom.fields_per_channel();
        // The icon slot is header-only: field 0 still starts at the block's left edge.
        assert_eq!(geom.field_offset(0), 0.0);
        assert_eq!(geom.field_width(0), NOTE_W);
        assert_eq!(geom.field_offset(1), NOTE_W);
        for ch in 0..geom.channels {
            let slot = layout.speaker_slot(ch);
            let icon = layout.speaker_icon(ch);
            let label = layout.channel_label(ch);
            assert!(slot.contains_rect(icon), "icon stays inside its slot");
            assert_eq!(slot.left(), layout.cell(0, ch, 0).left());
            assert!(slot.right() <= label.left(), "label starts after the slot");
            assert!(
                label.right() <= layout.cell(0, ch, fpc - 1).right(),
                "label stays inside the channel block"
            );
        }
    }

    #[test]
    fn field_kinds_follow_the_column_order() {
        let geom = GridGeometry::new(2, 3, 12.0);
        let kinds: Vec<FieldKind> = (0..geom.fields_per_channel()).map(field_kind_at).collect();
        assert_eq!(
            kinds,
            vec![
                FieldKind::Note,
                FieldKind::Instrument,
                FieldKind::Volume,
                FieldKind::EffectKind(0),
                FieldKind::EffectParam(0),
                FieldKind::EffectKind(1),
                FieldKind::EffectParam(1),
            ]
        );
    }

    #[test]
    fn hit_test_inverts_the_painted_layout() {
        let layout = layout(3, 2);
        let geom = layout.geom;
        let rows = 8;
        let fpc = geom.fields_per_channel();
        for row in 0..rows {
            for ch in 0..geom.channels {
                for local in 0..fpc {
                    let cell = layout.cell(row, ch, local);
                    let want = Some(Cell { row, ch, local });
                    assert_eq!(layout.cell_at(cell.center(), rows), want);
                    assert_eq!(
                        layout.cell_at(cell.left_top() + egui::vec2(0.5, 0.5), rows),
                        want
                    );
                    assert_eq!(
                        layout.cell_at(cell.right_bottom() - egui::vec2(0.5, 0.5), rows),
                        want
                    );
                    assert!(
                        layout.bounds(rows).contains_rect(cell),
                        "every cell is inside the allocated grid"
                    );
                }
            }
        }
        // Row numbers, header rows, inter-channel gaps and the trailing gap hit
        // nothing, so a click there cannot move the cursor to another column.
        assert_eq!(layout.cell_at(layout.row_number(0).center(), rows), None);
        assert_eq!(layout.cell_at(layout.field_header(0, 0).center(), rows), None);
        let y = layout.cell(0, 0, 0).center().y;
        let gap_x = layout.origin.x + geom.channel_x(0) + geom.block_w() + CHANNEL_GAP_W / 2.0;
        assert_eq!(layout.cell_at(egui::pos2(gap_x, y), rows), None);
        let tail_x = layout.bounds(rows).right() - 1.0;
        assert_eq!(layout.cell_at(egui::pos2(tail_x, y), rows), None);
        let below = layout.bounds(rows).right_bottom() - egui::vec2(1.0, 1.0);
        assert_eq!(layout.cell_at(below, rows), None);
    }

    #[test]
    fn a_cell_maps_to_the_cursor_field_index() {
        let geom = GridGeometry::new(1, 3, 12.0);
        let fpc = geom.fields_per_channel();
        let cell = Cell {
            row: 4,
            ch: 2,
            local: 3,
        };
        let field = cell.field_index(fpc);
        assert_eq!(field, 2 * fpc + 3);
        // The linear index resolves back to the same cell (what the cursor does).
        assert_eq!(field / fpc, cell.ch);
        assert_eq!(field % fpc, cell.local);
        let layout = layout(3, 1);
        assert!(layout.cell(cell.row, cell.ch, cell.local).width() > 0.0);
    }
}

