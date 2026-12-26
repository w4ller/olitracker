//! Application state and the top-level frame layout for olitracker-ui.
//!
//! Step 8a restructured the milestone-2 single-file UI into modules and added a
//! top menu; step 8b made the Pattern and Orders windows editable. [`OliTrackerApp`]
//! owns the song, the pattern/orders cursors and block selection, a snapshot undo
//! stack and the live audio stream. [`OliTrackerApp::update`] builds the fixed
//! Furnace-like layout from egui top/side/central panels (no docking) and
//! delegates each area to a module under [`crate::windows`].
//!
//! Transport behaviour (target/BPM/tempo/pattern-length/Play/Stop, the "player ≈
//! BPM" label and the audio-error line) lives in [`crate::windows::speed`]; the
//! pattern-length control now resizes patterns for real via
//! [`olitracker_core::song::Song::set_pattern_length`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, StreamConfig};
use eframe::egui;
use olitracker_core::engine::Engine;
use olitracker_core::import_th3;
use olitracker_core::mc6809_player::{spec_for_variant, Player};
use olitracker_core::player_catalog::Mc6809PlayerSpec;
use olitracker_core::preview::{
    audition_effect, audition_song, AuditionCell, PreviewBank, VoiceKind,
};
use olitracker_core::sample_edit;
use olitracker_core::save;
use olitracker_core::song::{
    dequantize_levels, quantize_wavetable, resolved_sample_data, sample_size_warning, Effect,
    Instrument, InstrumentSource, Pattern, Row, Sample as SongSample, Song, SourcePcm, Target,
    TempoMode, Wavetable, MAX_SAMPLE_LEN, NOTE_PAUSE, WAVE_LEN, WAVE_MAX,
};
use olitracker_core::th3;
use olitracker_core::wav;

use crate::audio::{build_stream, AudioShared, EmulatedPlayback};
use crate::windows;

/// Bounded duration of one emulated catalog-player preview render (seconds).
///
/// `Engine` has no full-song duration API, so the opt-in emulated path renders
/// a fixed 10 s at the host rate (the same window as the `fx06_golden` output
/// pin) synchronously into memory. When the buffer ends the transport goes
/// silent; pressing Play renders it again.
pub const EMULATED_PREVIEW_SECONDS: f64 = 10.0;

/// Bounded duration of one emulated **grid-audition** render (seconds).
///
/// In emulated mode the pattern grid's keyboard audition renders the note
/// through the catalog 6809 player ([`Player::render_authored`]) instead of
/// opening a [`PreviewBank`] voice, so what you hear is the real player
/// (decision 21 addendum). A key press is synchronous and unbounded in length,
/// so the render is short: 0.5 s is the same gate the editor "Play note"
/// buttons use, costs ≈ 0.15 s of debug-build CPU (the render happens before the
/// stream is touched), and the key-up drops the buffer. Right-hand lists and the
/// editors keep the fast unrestricted preview path.
pub const EMULATED_AUDITION_SECONDS: f64 = 0.5;

/// Which kind of audition voice a held note key started.
///
/// The two audition paths live side by side in the shared mixer state: the fast
/// [`PreviewBank`] voice (`slot` = bank slot) and the pre-rendered emulated
/// catalog-player render (`slot` = emulated bank slot). A key-up releases the
/// same kind it started, even if the engine mode changed in between (the mode
/// switch already silences both banks).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuditionSlot {
    /// A [`PreviewBank`] voice at this slot index.
    Preview(usize),
    /// A pre-rendered emulated catalog-player voice at this slot index.
    Emulated(usize),
}

/// Snapshot-based undo/redo (decision 13). Each entry is a full [`Song`] clone
/// taken just before an edit; undo/redo swap the live song with a snapshot.
pub struct UndoStack {
    /// Previous song states, oldest first.
    undo: Vec<Song>,
    /// States undone and available to redo, newest last.
    redo: Vec<Song>,
}

/// Maximum number of undo snapshots kept (bounded so a long session cannot grow
/// without limit). Oldest entries are dropped first.
const UNDO_LIMIT: usize = 200;

impl Default for UndoStack {
    fn default() -> Self {
        UndoStack {
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }
}

impl UndoStack {
    /// Push the current song as an undo snapshot and clear the redo stack.
    pub fn push(&mut self, song: &Song) {
        self.undo.push(song.clone());
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Whether there is an undo snapshot available.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Whether there is a redo state available.
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Pop the last snapshot, pushing `current` onto the redo stack.
    pub fn undo(&mut self, current: &Song) -> Option<Song> {
        let prev = self.undo.pop()?;
        self.redo.push(current.clone());
        Some(prev)
    }

    /// Pop the last undone state, pushing `current` back onto the undo stack.
    pub fn redo(&mut self, current: &Song) -> Option<Song> {
        let next = self.redo.pop()?;
        self.undo.push(current.clone());
        Some(next)
    }

    /// Number of stored undo states.
    pub fn depth(&self) -> usize {
        self.undo.len()
    }
}

/// Which window currently receives keyboard editing input.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EditFocus {
    Pattern,
    Orders,
}

/// Which panel last received a click and therefore decides the audition source
/// (the instrument a previewed note would use). `Pattern` follows the pattern
/// cursor; `List` uses the selected instrument (instrument list / editor).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AuditionSource {
    Pattern,
    List,
}

/// A sample editor operation (step 8f), applied to the selection or, when there
/// is no selection, to the whole sample. One undo snapshot each.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SampleOp {
    /// Keep only the selection (trim to selection).
    Trim,
    /// Delete the selection.
    Cut,
    /// Reverse the selection.
    Reverse,
    /// Scale the selection so its peak reaches full scale.
    Normalize,
    /// Scale the selection by this percentage (`100` = unchanged).
    Gain(u16),
    /// Subtract the selection's mean level (remove DC offset).
    RemoveDc,
    /// Linear fade from silence to full level over the selection.
    FadeIn,
    /// Linear fade from full level to silence over the selection.
    FadeOut,
    /// Replace the selection with silence.
    Silence,
}

impl SampleOp {
    /// Short button label, also used in the status bar.
    pub fn label(self) -> String {
        match self {
            SampleOp::Trim => "trim".to_owned(),
            SampleOp::Cut => "cut".to_owned(),
            SampleOp::Reverse => "reverse".to_owned(),
            SampleOp::Normalize => "normalize".to_owned(),
            SampleOp::Gain(p) => format!("gain {p}%"),
            SampleOp::RemoveDc => "remove DC".to_owned(),
            SampleOp::FadeIn => "fade in".to_owned(),
            SampleOp::FadeOut => "fade out".to_owned(),
            SampleOp::Silence => "silence".to_owned(),
        }
    }

    /// Whether the operation changes the sample length (so the selection and the
    /// view must be reset afterwards).
    pub fn resizes(self) -> bool {
        matches!(self, SampleOp::Trim | SampleOp::Cut)
    }
}

/// The pattern-cursor bits the audition resolver needs: which order, channel and
/// row. Kept separate from [`PatternCursor`] so the resolver stays a pure
/// function over plain data.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct AuditionCursor {
    pub order: usize,
    pub channel: usize,
    pub row: usize,
}

/// Resolve the instrument a previewed note (audition) would use, from the
/// last-clicked [`AuditionSource`]. Pure; `selected` is the currently selected
/// instrument index.
///
/// * `List`: the selected instrument (all voices of a chord share it — the
///   audition has a single cursor).
/// * `Pattern`: the instrument in the cursor cell if set, else the last
///   instrument written above the cursor in that channel, else the selected
///   instrument.
///
/// Returns `None` when nothing valid resolves (out-of-range selection and no
/// cell instrument).
pub fn resolve_audition_instrument(
    source: AuditionSource,
    cursor: AuditionCursor,
    song: &Song,
    selected: usize,
) -> Option<usize> {
    match source {
        AuditionSource::List => (selected < song.instruments.len()).then_some(selected),
        AuditionSource::Pattern => {
            if let Some(pat) = song.order_pattern(cursor.order, cursor.channel) {
                // The cursor cell's own instrument wins.
                if let Some(ins) = song
                    .row(cursor.channel, pat, cursor.row)
                    .and_then(|r| r.instrument)
                {
                    return Some(ins as usize);
                }
                // Otherwise the most recent instrument written above the cursor.
                let mut r = cursor.row;
                while r > 0 {
                    r -= 1;
                    if let Some(ins) = song.row(cursor.channel, pat, r).and_then(|row| row.instrument) {
                        return Some(ins as usize);
                    }
                }
            }
            (selected < song.instruments.len()).then_some(selected)
        }
    }
}

/// Resolve the volume a previewed note would use. Pure.
///
/// * **List / editor sources:** the selected instrument's fixed default volume
///   (the same level its editor and the list readout show).
/// * **Pattern source:** the **cell → running level** chain the engine and the
///   exporters play, because an empty (`None`) cell volume means "inherit": the
///   cursor cell's own volume when set, otherwise the most recent explicit
///   volume above the cursor in the same channel/pattern, otherwise `0xF` (the
///   channel's start level). The instrument's fixed volume is deliberately *not*
///   a pattern fallback: it never gates the cell volume (decision 1), so
///   previewing a cell must sound the level the song actually plays.
pub fn resolve_audition_volume(
    source: AuditionSource,
    cursor: AuditionCursor,
    song: &Song,
    instrument: usize,
) -> u8 {
    match source {
        AuditionSource::List => song
            .instruments
            .get(instrument)
            .map(|i| i.volume.min(15))
            .unwrap_or(15),
        AuditionSource::Pattern => {
            if let Some(pat) = song.order_pattern(cursor.order, cursor.channel) {
                // The cursor cell wins, then the last explicit volume above it.
                let mut r = cursor.row + 1;
                while r > 0 {
                    r -= 1;
                    if let Some(v) = song.row(cursor.channel, pat, r).and_then(|row| row.volume) {
                        return v.min(15);
                    }
                }
            }
            15
        }
    }
}

/// How a previewed note resolves for the current target: either the
/// instrument/volume that sounds, or the reason it must stay silent.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum AuditionResolution {
    /// Sound `instrument` at `volume` (`0..=15`).
    Play { instrument: usize, volume: u8 },
    /// The target cannot export this instrument on this channel: play nothing
    /// and report `reason` in the status bar.
    Silent { reason: String },
}

/// Target-faithful audition resolution. Pure; `selected` is the currently
/// selected instrument index.
///
/// * **List / editor sources (`AuditionSource::List`)** stay
///   target-unrestricted: the right-hand panels audition any wavetable or PCM
///   sample with the selected instrument's fixed volume, whatever the song's
///   target.
/// * **Pattern-grid source (`AuditionSource::Pattern`)** mirrors what the
///   target actually exports and plays:
///   - a target without a volume column (0x05) sounds at full level (`15`):
///     the player sums the raw wave bytes (no volume table);
///   - a target with a fixed instrument per channel (0x05) uses
///     [`Song::first_wavetable_instrument_on_channel`] — the exact `scan_v05`
///     rule — falling back to the resolved instrument when the channel never
///     references a wavetable instrument;
///   - a **sample** instrument on a target with no PCM channel (0x03/0x05), or
///     on a wavetable-only channel of a PCM target (0x04/0x06 channels 0/1),
///     stays **silent** with a status hint: the exporter emits no PCM bytes
///     there. On 0x04/0x06 channel 2 the sample auditions normally.
///
/// Returns `None` when nothing resolves (out-of-range selection and no cell
/// instrument).
pub fn resolve_audition_for_target(
    source: AuditionSource,
    cursor: AuditionCursor,
    song: &Song,
    selected: usize,
) -> Option<AuditionResolution> {
    let instrument = resolve_audition_instrument(source, cursor, song, selected)?;
    let volume = resolve_audition_volume(source, cursor, song, instrument);
    if source == AuditionSource::List {
        return Some(AuditionResolution::Play { instrument, volume });
    }
    let profile = song.target.profile();
    // 0x05 has no volume column and no volume table: `VOLUME_TABLE[15]` is the
    // identity, so full level is the only level the player can produce.
    let volume = if profile.supports_volume { volume } else { 15 };
    // 0x05 has no instrument column: the player fixes the first wavetable
    // instrument used on the channel (`scan_v05`).
    let instrument = if profile.supports_instrument {
        instrument
    } else {
        song.first_wavetable_instrument_on_channel(cursor.channel)
            .unwrap_or(instrument)
    };
    if song.is_sample_instrument(instrument) {
        if !song.target.has_pcm_channel() {
            return Some(AuditionResolution::Silent {
                reason: format!(
                    "0x{:02X} has no PCM channel — sample instrument is not exported here",
                    song.target.variant_id()
                ),
            });
        }
        // 0x04/0x06 carry PCM only on channel index 2 (CH2 in the format docs,
        // the third channel in the grid).
        const PCM_CHANNEL: usize = 2;
        if cursor.channel != PCM_CHANNEL {
            return Some(AuditionResolution::Silent {
                reason: format!(
                    "PCM samples only export on channel {} (CH{}) for 0x04/0x06",
                    PCM_CHANNEL + 1,
                    PCM_CHANNEL
                ),
            });
        }
    }
    Some(AuditionResolution::Play { instrument, volume })
}


/// Pattern cursor: a row plus a linear field index that runs across every channel
/// (`channel * fields_per_channel + local field`). The local field order is note,
/// instrument, volume, then `kind`/`param` of each effect column.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct PatternCursor {
    pub row: usize,
    pub field: usize,
}

/// Inclusive rectangle of pattern fields: rows `row0..=row1` and global field
/// indices `field0..=field1`. A field is one **sub-column cell** (note,
/// instrument, volume, effect kind, effect parameter); the global index runs
/// across all channels, so a rectangle can span channel boundaries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectionBounds {
    pub row0: usize,
    pub row1: usize,
    pub field0: usize,
    pub field1: usize,
}

impl SelectionBounds {
    /// Number of selected global field columns.
    pub fn width(&self) -> usize {
        self.field1.saturating_sub(self.field0) + 1
    }

    /// Number of selected rows.
    pub fn height(&self) -> usize {
        self.row1.saturating_sub(self.row0) + 1
    }

    /// Whether the rectangle is exactly one cell (a single field on one row).
    pub fn is_single_cell(&self) -> bool {
        self.width() == 1 && self.height() == 1
    }
}

/// Cell-level selection: a fixed anchor cell and the moving cursor cell. The
/// normalized rectangle comes from [`SelectionRect::bounds`], so dragging the
/// cursor up/left of the anchor inverts the rectangle without special cases.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectionRect {
    pub anchor: PatternCursor,
    pub cursor: PatternCursor,
}

impl SelectionRect {
    /// Build a selection from an anchor and the cursor edge.
    pub fn new(anchor: PatternCursor, cursor: PatternCursor) -> Self {
        Self { anchor, cursor }
    }

    /// Inclusive normalized bounds; an anchor/cursor swap yields the same box.
    pub fn bounds(&self) -> SelectionBounds {
        SelectionBounds {
            row0: self.anchor.row.min(self.cursor.row),
            row1: self.anchor.row.max(self.cursor.row),
            field0: self.anchor.field.min(self.cursor.field),
            field1: self.anchor.field.max(self.cursor.field),
        }
    }

    /// Pure Shift+arrow step: keep `anchor` (creating it at `cursor` when the
    /// selection was collapsed), move the cursor edge by `(delta_row,
    /// delta_field)`, and clamp it to a `rows` × `fields` grid. Growing up/left
    /// keeps the anchor fixed and moves the other edge, which normalizes to the
    /// same rectangle as the opposite drag.
    pub fn extended(
        anchor: Option<PatternCursor>,
        cursor: PatternCursor,
        delta_row: isize,
        delta_field: isize,
        rows: usize,
        fields: usize,
    ) -> Self {
        let anchor = anchor.unwrap_or(cursor);
        let cursor = step_cell(cursor, delta_row, delta_field, rows, fields);
        Self { anchor, cursor }
    }

    /// Column-preserving select-all: stretch the rectangle vertically over
    /// every row (`anchor.row = 0`, `cursor.row = rows - 1`, clamped to `0` for
    /// an empty grid) while leaving both fields untouched. The horizontal span
    /// stays exactly the current selection's columns (or the single cursor
    /// column when the selection is collapsed), a reversed horizontal drag
    /// keeps its direction (`anchor.field > cursor.field`), and repeated calls
    /// are idempotent so they cannot leak into adjacent columns.
    pub fn expanded_to_all_rows(&self, rows: usize) -> Self {
        Self {
            anchor: PatternCursor {
                row: 0,
                field: self.anchor.field,
            },
            cursor: PatternCursor {
                row: rows.saturating_sub(1),
                field: self.cursor.field,
            },
        }
    }
}

/// Move a pattern cell by `(delta_row, delta_field)`, clamped to a grid of
/// `rows` rows and `fields` global field columns. Pure, so cursor and selection
/// clamping share one definition.
pub fn step_cell(
    cursor: PatternCursor,
    delta_row: isize,
    delta_field: isize,
    rows: usize,
    fields: usize,
) -> PatternCursor {
    let rows = rows.max(1) as isize;
    let fields = fields.max(1) as isize;
    PatternCursor {
        row: (cursor.row as isize + delta_row).clamp(0, rows - 1) as usize,
        field: (cursor.field as isize + delta_field).clamp(0, fields - 1) as usize,
    }
}

/// Read one sub-column field of a model row (`None` = empty field).
fn read_pattern_field(row: &Row, local: usize) -> Option<u8> {
    match crate::windows::pattern_geometry::field_kind_at(local) {
        FieldKind::Note => row.note,
        FieldKind::Instrument => row.instrument,
        FieldKind::Volume => row.volume,
        FieldKind::EffectKind(col) => row.effect_at(col).map(|effect| effect.kind),
        FieldKind::EffectParam(col) => row.effect_at(col).map(|effect| effect.param),
    }
}

/// Write one sub-column field of a model row.
///
/// Notes and volumes are clamped to their model domains so a cross-column paste
/// cannot store an invalid value. Effect kind/parameter cells update only that
/// half (creating a zero other half when the slot was empty); an empty effect
/// cell clears the whole effect slot, matching Delete on either effect column.
fn write_pattern_field(row: &mut Row, local: usize, value: Option<u8>) {
    match crate::windows::pattern_geometry::field_kind_at(local) {
        FieldKind::Note => row.note = value.map(|v| v.min(NOTE_PAUSE)),
        FieldKind::Instrument => row.instrument = value,
        FieldKind::Volume => row.volume = value.map(|v| v.min(15)),
        FieldKind::EffectKind(col) => match value {
            None => row.set_effect(col, None),
            Some(kind) => {
                let mut effect = row.effect_at(col).unwrap_or_default();
                effect.kind = kind;
                row.set_effect(col, Some(effect));
            }
        },
        FieldKind::EffectParam(col) => match value {
            None => row.set_effect(col, None),
            Some(param) => {
                let mut effect = row.effect_at(col).unwrap_or_default();
                effect.param = param;
                row.set_effect(col, Some(effect));
            }
        },
    }
}

/// Serialize a copied block as clipboard text: one line per block row, one
/// two-digit uppercase hex token per cell (`..` for an empty cell), e.g.
/// `3C 12` / `3E 34`. This is the text Copy/Cut publish on the OS clipboard
/// and [`parse_clipboard_text`] reads back on `Event::Paste`, so a block
/// round-trips through Ctrl+C/Ctrl+V (also across instances) and can be
/// pasted from any text editor.
fn clipboard_text(clipboard: &[Vec<Option<u8>>]) -> String {
    clipboard
        .iter()
        .map(|row| {
            row.iter()
                .map(|cell| match cell {
                    Some(v) => format!("{v:02X}"),
                    None => "..".to_owned(),
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Parse clipboard text written by [`clipboard_text`] back into a block.
/// Tokens are two-digit hex bytes; `..`, `...` (the grid's empty note) and
/// `--` are empty cells. Blank lines are ignored, so a trailing newline is
/// harmless. Returns `None` when any token is not a byte or placeholder, so
/// unrelated text (a copied URL, say) never replaces the block clipboard.
fn parse_clipboard_text(text: &str) -> Option<Vec<Vec<Option<u8>>>> {
    let text = text.replace("\r\n", "\n");
    let mut rows = Vec::new();
    for line in text.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.is_empty() {
            continue;
        }
        let mut row = Vec::with_capacity(tokens.len());
        for token in tokens {
            if matches!(token, ".." | "..." | "--") {
                row.push(None);
            } else if token.len() <= 2 && token.chars().all(|c| c.is_ascii_hexdigit()) {
                row.push(Some(u8::from_str_radix(token, 16).ok()?));
            } else {
                return None;
            }
        }
        rows.push(row);
    }
    (!rows.is_empty()).then_some(rows)
}

/// The kind of value a pattern field holds, resolved from its local index.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FieldKind {
    Note,
    Instrument,
    Volume,
    EffectKind(usize),
    EffectParam(usize),
}

/// Current selection per window. The instrument/wavetable/sample indices are
/// navigation state for the lists/editors; the pattern uses its own cursor and
/// cell-selection anchor (see [`OliTrackerApp::cursor`] / [`OliTrackerApp::anchor`]).
#[derive(Clone, Copy, Default)]
pub struct Selection {
    pub instrument: usize,
    pub wavetable: usize,
    pub sample: usize,
}


/// Editable export filename plus whether the user has overridden the derived
/// default. UI state only: never stored in `.olt`, never undoable.
#[derive(Clone, Debug, Default)]
pub struct ExportFilenameState {
    /// Current text shown in the export popup's filename field.
    pub text: String,
    /// True once the user has typed in the field manually; subsequent engine
    /// changes leave the filename alone.
    pub edited: bool,
}

impl ExportFilenameState {
    /// Refresh the filename from `default` unless the user edited it; returns
    /// the text to show in the field.
    pub fn sync(&mut self, default: &str) -> String {
        if !self.edited || self.text.trim().is_empty() {
            self.text = default.to_owned();
        }
        self.text.clone()
    }

    /// Record a manual edit; engine changes preserve this name.
    pub fn edit(&mut self, text: String) {
        self.text = text;
        self.edited = true;
    }
}

/// Which window areas are visible (step 8g: the left column bundles Orders and the
/// tabbed lists, the right column the tabbed editors, the pattern stays central).
/// The View menu toggles them and "Reset layout" turns them all back on.
#[derive(Clone, Copy)]
pub struct WindowVisibility {
    /// Left column: Orders (top) above the tabbed Instruments/Wavetables/Samples.
    pub left: bool,
    /// Right column: the tabbed Instrument / Wavetable / Sample editor panel.
    pub editors: bool,
    pub pattern: bool,
    pub speed: bool,
    pub export_popup: bool,
}

impl Default for WindowVisibility {
    fn default() -> Self {
        WindowVisibility {
            left: true,
            editors: true,
            pattern: true,
            speed: true,
            export_popup: false,
        }
    }
}

impl WindowVisibility {
    /// Show every window area again (View → Reset layout).
    pub fn reset(&mut self) {
        *self = WindowVisibility::default();
        self.export_popup = false;
    }
}

/// Which kind of file the internal browser is picking ([`crate::fs_browse::FileKind`]).
/// There is no file-dialog dependency (a new crate needs approval), so Open / Save
/// As / Import WAV / the export folder all use the one internal dialog in
/// [`crate::windows::file_browser`].
pub use crate::fs_browse::FileKind;

/// The last directory each [`FileKind`] was used in, so re-opening a dialog starts
/// where the previous one ended. UI state only: never written to the `.olt` file
/// (indexed with [`FileKind::slot`]).
#[derive(Clone, Default)]
pub struct BrowserDirs {
    dirs: [Option<PathBuf>; 3],
}

impl BrowserDirs {
    /// The remembered directory for `kind`, if any.
    pub fn get(&self, kind: FileKind) -> Option<&Path> {
        self.dirs[kind.slot()].as_deref()
    }

    /// Remember `dir` for `kind` (clears it for `None`).
    pub fn set(&mut self, kind: FileKind, dir: Option<&Path>) {
        self.dirs[kind.slot()] = dir.map(Path::to_path_buf);
    }
}

/// A destructive action that needs explicit confirmation. Shown in a modal
/// [`ConfirmDialog`] window when deleting a referenced list item or reducing the
/// effect-column count would drop data.
#[derive(Clone, Copy)]
pub enum ConfirmAction {
    DeleteWavetable(usize),
    DeleteSample(usize),
    DeleteInstrument(usize),
    /// Reduce the effect-column count to `n` (constructed by the effect-column
    /// control; kept here so confirmations share one modal).
    SetEffectColumns(usize),
}

/// A modal yes/no confirmation. `message` explains what will happen (and lists the
/// users of a referenced item); `action` runs only on "Yes".
pub struct ConfirmDialog {
    pub title: String,
    pub message: String,
    pub action: ConfirmAction,
}

/// A discarding action the user asked for while the song has unsaved changes.
/// It runs only after the "save changes?" modal is answered — or at once when
/// the song is clean.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BlockedDiscard {
    /// File → New: replace the song with a blank project.
    New,
    /// File → Open: (re)open the Open-project browser.
    Open,
    /// File → Import .bin: (re)open the Import browser.
    Import,
    /// File → Quit / the window close button: close the app.
    Quit,
}

/// The "save unsaved changes?" modal: what the user is trying to do and the
/// song title shown in the dialog text.
pub(crate) struct SaveChangesDialog {
    pending: BlockedDiscard,
    title: String,
}

/// The user's answer to the "save changes?" modal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SaveAnswer {
    Save,
    DontSave,
    Cancel,
}

/// Which transport action the Enter shortcut runs when the transport is
/// stopped, chosen by the radio group in the transport bar.
///
/// The radio group is one field, so exactly one variant is always selected
/// (mutually exclusive); [`OliTrackerApp::play_enter_mode`] runs the selected
/// mode's start. Session state only: never saved in the `.olt` file. Clicking a
/// transport button always runs that button's action and never changes the
/// selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnterPlayMode {
    /// Enter starts at row 0 of the **shown order** and then continues through
    /// the following orders as a normal song play (the same start the **Play
    /// order** button uses, and the same song-end loop as **Play**).
    Play,
    /// Enter starts at the pattern cursor (shown order + cursor row) and then
    /// continues through the following orders like **Play** — it does not loop
    /// the single order. The same start as **Play here**, and the default, so
    /// Enter keeps its old behaviour.
    Here,
    /// Enter starts at row 0 of the shown order and **loops that order only**,
    /// never advancing to the next order.
    Order,
}

/// Which preview engine a song uses.
///
/// Session/UI state only: never saved in `.olt`, never part of [`Song`], never
/// undoable, and reset to [`EngineMode::Measured`] when a project is created,
/// opened or imported (like mute/audition state). The emulated mode is offered
/// only when [`PLAYER_SPECS`](olitracker_core::player_catalog::PLAYER_SPECS)
/// has a spec whose `variant` matches the song; every other target always uses
/// the measured engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineMode {
    /// Fast measured-constant [`Engine`] (the default).
    Measured,
    /// Real 6809 player rendered in memory and played through the same mixer
    /// (opt-in, available when the catalog has a player for the song variant).
    Emulated,
}

/// How an order-row edit applies: to the highlighted cell alone or to every
/// channel of the order row (Furnace's "order change mode").
///
/// Session state only: never saved in `.olt`, never part of [`Song`], never in
/// the undo stack, and switching it never marks the song dirty.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderChangeMode {
    /// Change only the highlighted channel's cell.
    One,
    /// Change every channel's cell in the order row.
    EntireRow,
}

/// How the orders window accepts edits (Furnace's "order edit mode").
///
/// Session state only, like [`OrderChangeMode`]. Typing two hex digits always
/// enters a pattern index; the mode decides whether (and where) the cursor
/// advances after the second digit, and [`OrderEditMode::ClickToChange`] also
/// lets a click nudge the value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderEditMode {
    /// Left-click on the highlighted cell adds 1 (Shift+left subtracts 1);
    /// typing still enters two digits without moving the cursor.
    ClickToChange,
    /// Select and type: two hex digits, the cursor stays put.
    TypeNoScroll,
    /// Select and type: two hex digits, then move to the next channel (wraps).
    TypeScrollHorizontal,
    /// Select and type: two hex digits, then move to the next order (clamped).
    TypeScrollVertical,
}

/// The application. Field visibility is crate-internal so the `windows` modules
/// can read/write state directly.
pub struct OliTrackerApp {
    /// The edited song (the model is `olitracker_core::song`).
    pub song: Song,
    /// Current selection for the lists/editors.
    pub selection: Selection,
    /// Undo/redo stack (snapshot based, decision 13).
    pub undo: UndoStack,
    /// Persistent cpal output stream. It carries the song engine *and* the
    /// keyboard-audition voices, so it stays alive across Play/Stop (dropping it
    /// silences everything). `None` until the first Play or note key.
    pub stream: Option<cpal::Stream>,
    /// Mixer state shared with the audio callback; `Some` once built.
    pub audio: Option<Arc<Mutex<AudioShared>>>,
    /// Sample rate of the open stream (0 until it is built).
    pub host_rate: u32,
    /// Whether the song transport is playing (the stream itself is persistent).
    pub playing: bool,
    /// Note keys currently holding an audition voice:
    /// `(key, note, slot, channel)` — `slot` is the [`AuditionSlot`] the key
    /// started (fast preview voice or emulated render), `channel` is the grid
    /// channel the audition was resolved from (`None` when the source is not
    /// channel-scoped, i.e. the lists/editors), so a mute can cut exactly that
    /// channel's held note.
    pub held_keys: Vec<(egui::Key, u8, AuditionSlot, Option<usize>)>,
    /// Last audio error, surfaced in the transport bar.
    pub audio_error: Option<String>,
    /// Which transport action the Enter shortcut runs when stopped (the radio
    /// group in the transport bar; [`EnterPlayMode::Here`] by default, so Enter
    /// keeps starting at the pattern cursor). Session state only: never saved
    /// in `.olt`, never part of the song or the undo stack. While playing,
    /// Enter still stops the transport.
    pub enter_play_mode: EnterPlayMode,
    /// Preview engine: [`EngineMode::Measured`] by default, with
    /// [`EngineMode::Emulated`] as an explicit per-session opt-in when the
    /// catalog has a player for the song variant. UI state only: never in
    /// `.olt`, never undoable, reset on New/Open/Import and every target
    /// change. The radio group in the transport bar is disabled when no catalog
    /// spec matches the song variant.
    pub engine_mode: EngineMode,
    /// Per-channel audio mute (`true` = silent), toggled by the speaker buttons in
    /// the pattern grid header.
    ///
    /// **Session/UI state only:** never saved in the `.olt`, never part of
    /// [`Song`], never in the undo stack, and reset to "all audible" when a
    /// project is created/opened/imported. It only removes a channel from the
    /// preview mix ([`Engine::set_muted`]), so playback timing, the order flow
    /// (tempo events, breaks, loops) and the exported bytes are unaffected.
    pub mute: [bool; 3],
    /// Which windows are currently shown.
    pub windows: WindowVisibility,
    /// The open file browser, if any (Open / Save As / Import WAV / export folder).
    pub browser: Option<crate::windows::file_browser::FileBrowser>,
    /// Last directory used per file kind (UI state, per-session; never in `.olt`).
    pub browser_dirs: BrowserDirs,
    /// Folder chosen for exported `.bin` files; `None` writes next to the project.
    pub export_dir: Option<PathBuf>,
    /// Export popup per-variant selected catalog engine name (`PLAYER_SPECS.name`).
    /// UI state only: never saved in `.olt`, never undoable. 0x05 has no spec and
    /// keeps its pre-catalog flow untouched.
    pub export_engines: BTreeMap<u8, &'static str>,
    /// Export popup per-variant editable filename state, keyed by variant id.
    /// UI state only: never saved in `.olt`, never undoable.
    pub export_filenames: BTreeMap<u8, ExportFilenameState>,
    /// Open confirmation dialog, if any (destructive delete / effect shrink).
    pub confirm: Option<ConfirmDialog>,
    /// Report of the last File → Import .bin…, shown in its own window until
    /// dismissed. UI state only: it never enters the song or the undo stack.
    pub import_report: Option<import_th3::ImportReport>,
    /// Last status message (save/open/edit results), shown in the status bar.
    pub status: Option<String>,
    /// Current project path for Save (None until opened/saved once).
    pub path: Option<PathBuf>,
    /// Set by File → Quit; `update` turns it into a viewport close command.
    pub quit_requested: bool,
    /// Whether the About window is open (Help → About).
    pub show_about: bool,

    // --- Unsaved-changes tracking -------------------------------------------

    /// Unsaved changes since the song was last saved, opened, imported or
    /// replaced by File → New. Every edit sets it (each edit snapshots the
    /// song first via [`push_undo`]); saving, opening, importing and New
    /// clear it. The untouched startup song is clean.
    pub dirty: bool,
    /// The "save unsaved changes?" modal, if one is open (`New`, `Open`,
    /// `Import .bin…` or `Quit` blocked on it).
    pub save_changes: Option<SaveChangesDialog>,
    /// A blocked discard waiting for a Save As (opened by the modal when the
    /// song has no path yet) to finish; it runs once the write succeeds.
    pub save_for_pending: Option<BlockedDiscard>,
    /// Last window title sent to the viewport, so `ViewportCommand::Title` is
    /// only sent when it actually changes (the dirty asterisk).
    pub viewport_title: Option<String>,

    // --- Default wavetables discovered at startup (session state, not saved) ---
    /// User-provided wavetables loaded from the `wavetables/` folder (see
    /// [`crate::default_wavetables`]). Appended after the built-in square in the
    /// preview and in every new project; never merged into an opened/imported
    /// song and never part of the undo stack.
    pub default_wavetables: Vec<Wavetable>,
    /// Files skipped while loading [`Self::default_wavetables`], reported in the
    /// status bar at startup.
    pub default_wavetable_warnings: Vec<String>,

    // --- Wavetable editor view state (not song data; excluded from undo) ---
    /// Wavetable plot as connected Lines (`true`) or Steps (`false`).
    pub wavetable_lines: bool,
    /// Show the numeric row in hex (`true`) or decimal (`false`).
    pub wavetable_hex: bool,
    /// Square-preset duty cycle as a percentage (`1..=99`).
    pub wavetable_duty: u8,
    /// Previous draw position of the in-progress freehand stroke `(index, value)`.
    pub wavetable_draw_prev: Option<(usize, u16)>,

    // --- Sample editor view state (not song data; excluded from undo) ---
    /// Sample plot as connected Lines (`true`) or Steps (`false`).
    pub sample_lines: bool,
    /// First source sample shown in the plot (horizontal scroll).
    pub sample_view_start: usize,
    /// Plot zoom in source samples per pixel (`0.05..=64`, clamped by the editor).
    pub sample_zoom: f32,
    /// Drag selection in source-sample indices; `None` means the whole sample.
    pub sample_sel: Option<sample_edit::Selection>,
    /// Sample the current `sample_sel` belongs to (selecting another one clears it).
    pub sample_sel_index: usize,
    /// Anchor of the in-progress drag selection (source index).
    pub sample_drag_anchor: Option<usize>,
    /// Gain applied by the sample editor's gain button, in percent (`1..=800`).
    pub sample_gain: u16,

    // --- Pattern / orders editing state ---
    /// Which window gets keyboard editing input.
    pub focus: EditFocus,
    /// Pattern-window cursor (row + linear field).
    pub cursor: PatternCursor,
    /// Cell-selection anchor (row + linear field); `None` when collapsed.
    pub anchor: Option<PatternCursor>,
    /// Copied rectangular block of sub-column cells: `clipboard[row][column]`
    /// holds the field value (`None` = empty source cell) at that offset from
    /// the copied block's top-left. Filled by Copy/Cut.
    pub clipboard: Vec<Vec<Option<u8>>>,
    /// Text form of the block copied by Copy/Cut, published on the OS clipboard
    /// (`ctx.copy_text`) at the end of the frame that set it. It keeps
    /// [`OliTrackerApp::copy_selection`] / [`OliTrackerApp::cut_selection`]
    /// context-free while every copy path (Edit menu, pattern toolbar, Ctrl+C/X)
    /// refreshes the OS clipboard, which is what makes egui-winit emit
    /// `Event::Paste` for Ctrl+V (it only does so when the clipboard is
    /// non-empty). Session state only; never saved in `.olt`.
    pub os_clipboard: Option<String>,
    /// Base octave for piano note entry (`0..=7`).
    pub octave: u8,
    /// Whether keyboard data entry (notes/hex/OFF/Delete) is enabled. Toggled by
    /// Space; when off the cursor still moves but nothing is written.
    pub edit_mode: bool,
    /// Rows the cursor advances after a **note** or **`OFF`** write with EDIT ON:
    /// `0` stays on the row (the block selection still collapses), `1` moves to
    /// the next row, `N` jumps `N` rows (clamped at the last pattern row by
    /// [`Self::move_row`]). **Session state only** — never in `Song`, never saved
    /// in `.olt`, never part of an undo snapshot (those clone `Song`). Default
    /// `1`; set it through [`Self::set_edit_step`]. The UI control that would
    /// expose it is deferred (no widget yet).
    pub edit_step: u8,
    /// Deferred value of the transport pattern-length `DragValue`. The widget
    /// edits this buffer every frame (dragging/typing), but the destructive
    /// resize is only applied once, when the edit finishes (see
    /// [`OliTrackerApp::commit_pattern_length`]), so intermediate values typed on
    /// the way to the final number never truncate data.
    pub pattern_len_edit: u32,
    /// Which order the pattern window shows (and the orders edit cursor row).
    pub current_order: usize,
    /// When true and playing, the pattern window follows the playing order (and
    /// reports the playing pattern index in its header). On by default; toggled in
    /// the pattern toolbar.
    pub follow_playback: bool,
    /// Orders window cursor `(order, channel)` for hex pattern-index entry.
    /// Always kept in sync with `(current_order, cursor_channel())`, which is
    /// the cell the orders grid actually highlights and edits.
    pub order_cursor: (usize, usize),
    /// How an order-row edit applies: the highlighted cell or the entire row.
    /// Session state only (never saved in `.olt`, never an undo step).
    pub order_change_mode: OrderChangeMode,
    /// How the orders window accepts edits (click to change / select and type
    /// with optional cursor scroll). Session state only.
    pub order_edit_mode: OrderEditMode,
    /// Pending high nibble of a two-digit order pattern-index entry; `None`
    /// when no edit is half-typed. Session state only.
    pub order_typed: Option<u8>,
    /// Live playback position packed as `order << 16 | row`, or [`PLAYHEAD_IDLE`].
    /// Order/row of the pattern row currently sounding, for the UI playhead.
    pub playhead: Arc<AtomicUsize>,
    /// Tempo mode applied when exporting from the popup (independent of the
    /// project's stored `Song::tempo_mode`, so exporting never edits the project).
    pub export_tempo_mode: TempoMode,
    /// Which panel last received a click, deciding the audition source.
    pub audition_source: AuditionSource,
    /// Left/right column tab selection and the *link tabs* toggle (step 8g). UI
    /// state only: it is never saved in the `.olt` file.
    pub tabs: crate::windows::tabs::TabState,
    /// Topmost visible row of the Orders list, in rows. Kept so the follow logic can
    /// tell whether the playing order is on screen (UI state, never saved).
    pub orders_top_row: usize,
    /// Topmost visible scroll row of the Pattern grid (the two header rows count as
    /// scroll rows 0 and 1), kept so the playback-follow logic can tell whether the
    /// playing row is on screen. UI state, never saved.
    pub pattern_top_row: usize,
}

/// Sentinel stored in [`OliTrackerApp::playhead`] when playback is not running.
pub const PLAYHEAD_IDLE: usize = usize::MAX;

/// Pack an `(order, row)` playhead into one `usize` (`order << 16 | row`).
pub fn pack_position(order: usize, row: usize) -> usize {
    (order << 16) | (row & 0xFFFF)
}

impl Default for OliTrackerApp {
    fn default() -> Self {
        let song = preview_song();
        let pattern_len_edit = song.pattern_length as u32;
        OliTrackerApp {
            song,
            selection: Selection::default(),
            undo: UndoStack::default(),
            stream: None,
            audio: None,
            host_rate: 0,
            playing: false,
            held_keys: Vec::new(),
            audio_error: None,
            enter_play_mode: EnterPlayMode::Here,
            engine_mode: EngineMode::Measured,
            mute: [false; 3],
            windows: WindowVisibility::default(),
            browser: None,
            browser_dirs: BrowserDirs::default(),
            export_dir: None,
            export_engines: BTreeMap::new(),
            export_filenames: BTreeMap::new(),
            confirm: None,
            import_report: None,
            status: None,
            path: None,
            quit_requested: false,
            show_about: false,
            dirty: false,
            save_changes: None,
            save_for_pending: None,
            viewport_title: None,
            default_wavetables: Vec::new(),
            default_wavetable_warnings: Vec::new(),
            wavetable_lines: false,
            wavetable_hex: true,
            wavetable_duty: 50,
            wavetable_draw_prev: None,
            sample_lines: false,
            sample_view_start: 0,
            sample_zoom: 1.0,
            sample_sel: None,
            sample_sel_index: 0,
            sample_drag_anchor: None,
            sample_gain: 100,
            focus: EditFocus::Pattern,
            cursor: PatternCursor::default(),
            anchor: None,
            clipboard: Vec::new(),
            os_clipboard: None,
            octave: 3,
            edit_mode: true,
            edit_step: 1,
            pattern_len_edit,
            current_order: 0,
            follow_playback: true,
            order_cursor: (0, 0),
            order_change_mode: OrderChangeMode::One,
            order_edit_mode: OrderEditMode::ClickToChange,
            order_typed: None,
            playhead: Arc::new(AtomicUsize::new(PLAYHEAD_IDLE)),
            export_tempo_mode: TempoMode::Legacy,
            audition_source: AuditionSource::Pattern,
            tabs: crate::windows::tabs::TabState::default(),
            orders_top_row: 0,
            pattern_top_row: 0,
        }
    }
}

/// Measured DAC tick clock of a song's target. 0x06's two loops still measure
/// 200 cycles (used by the authored 0x06 preview and its experimental export).
pub fn measured_tick_cycles(song: &Song, wave: bool) -> f64 {
    let c = olitracker_core::variant::VariantCycles::for_target(song.target);
    if wave {
        c.tick_cycles_wave
    } else {
        c.tick_cycles
    }
}

/// DAC PCM tick rate (`1 MHz / tick_cycles`): 5000 Hz for 0x04/0x06, the same
/// rate the exporters quantize with.
pub fn song_pcm_rate(song: &Song) -> u32 {
    let c = olitracker_core::variant::VariantCycles::for_target(song.target);
    if c.tick_cycles > 0.0 {
        (1_000_000.0 / c.tick_cycles).round() as u32
    } else {
        0
    }
}

/// Frequency table for keyboard audition: an imported 0x06 file's own 97-entry
/// table wins so previews never switch pitch; every other song (including an
/// authored 0x06) uses the target's canonical table.
pub fn song_freq_table(song: &Song) -> [u16; 97] {
    song.th3_v06
        .as_ref()
        .map(|a| a.freq)
        .or_else(|| olitracker_core::engine::try_freq_table(song.target))
        .unwrap_or([0u16; 97])
}

/// PCM increment table for keyboard audition: an imported 0x06 file's own
/// 97-entry table wins (the table `Engine` steps samples with, decision 18);
/// every other song uses the canonical `freq::pcm_increment` table.
pub fn song_pcm_increments(song: &Song) -> [u32; 97] {
    song.th3_v06
        .as_ref()
        .map(|a| a.pcm_increments)
        .unwrap_or_else(olitracker_core::preview::canonical_pcm_increments)
}


impl OliTrackerApp {
    /// Build the app with the default wavetables loaded from disk at startup.
    ///
    /// They are appended after the built-in square in the preview song and in
    /// every new project (File → New), but an opened or imported song keeps
    /// exactly the wavetables stored in it.
    pub fn with_default_wavetables(loaded: crate::default_wavetables::LoadedDefaults) -> Self {
        let mut app = Self::default();
        app.default_wavetables = loaded.tables;
        app.default_wavetable_warnings = loaded.warnings;
        app.song
            .wavetables
            .extend(app.default_wavetables.iter().cloned());
        app.status = startup_status(&app.default_wavetables, &app.default_wavetable_warnings);
        app
    }

    // --- File actions -----------------------------------------------------

    /// File → New: replace the song with a blank default project.
    pub fn new_song(&mut self) {
        let mut song = Song::new(Target::Th3V03);
        song.wavetables
            .extend(self.default_wavetables.iter().cloned());
        self.song = song;
        self.path = None;
        self.selection = Selection::default();
        self.undo = UndoStack::default();
        self.reset_edit_state();
        self.dirty = false;
        self.status = Some("New project".to_owned());
    }

    /// Open the internal file browser for `kind`/`mode`, starting in the last
    /// directory used for that kind (else next to the project, else the cwd).
    pub fn browser_open(&mut self, kind: FileKind, mode: crate::fs_browse::Mode) {
        let remembered = self.browser_dirs.get(kind).map(Path::to_path_buf);
        let dir = crate::fs_browse::initial_dir(remembered.as_deref(), self.path.as_deref());
        let name = match mode {
            crate::fs_browse::Mode::Save => self
                .path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| kind.default_name().to_owned()),
            _ => String::new(),
        };
        self.browser = Some(crate::windows::file_browser::FileBrowser::new(
            kind, mode, dir, name,
        ));
    }

    /// Remember the directory a browser action ended in (per kind, UI state only).
    fn remember_browser_dir(&mut self, kind: FileKind, dir: Option<&Path>) {
        self.browser_dirs.set(kind, dir);
    }

    /// File → Open: browse for a `.olt` project.
    pub fn open_dialog(&mut self) {
        self.browser_open(FileKind::Project, crate::fs_browse::Mode::Open);
    }

    /// File → Save As: browse for a `.olt` destination, prefilled with the current
    /// file name (or `song.olt`).
    pub fn save_as_dialog(&mut self) {
        self.browser_open(FileKind::Project, crate::fs_browse::Mode::Save);
    }

    /// Export popup → "Change…": pick the folder the `.bin` files are written to.
    pub fn export_dir_dialog(&mut self) {
        self.browser_open(FileKind::Bin, crate::fs_browse::Mode::Folder);
    }

    /// File → Save: write to the known path, or fall back to Save As.
    pub fn save(&mut self) {
        match self.path.clone() {
            Some(path) => {
                let _ = self.write_song(&path);
            }
            None => self.save_as_dialog(),
        }
    }

    // --- WAV import (sample editor, step 8f) -------------------------------

    /// Browse for a `.wav` file (File → Import WAV…, or the Samples list button).
    /// Starts next to the project so an import usually takes two clicks.
    pub fn import_wav_dialog(&mut self) {
        self.browser_open(FileKind::Wav, crate::fs_browse::Mode::Open);
    }

    /// Import `path` as a new sample and select it (one undo snapshot).
    ///
    /// The file is parsed by the std-only [`olitracker_core::wav`] reader, so a
    /// compressed/float or >2-channel WAV is rejected with the parser's message
    /// and nothing is added. The sample keeps the **source** (full-resolution mono
    /// i16 at the file's own rate); the DAC bytes stay derived
    /// ([`Sample::refresh_cache`]), so import never alters what is exported.
    pub fn import_wav(&mut self, path: &Path) -> Result<usize, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let parsed = wav::parse_wav(&bytes).map_err(|e| e.to_string())?;
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("sample {:02X}", self.song.samples.len()));

        let mut sample = SongSample {
            name,
            data: Vec::new(),
            source: Some(parsed.to_source()),
            loop_start: None,
        };
        let profile = self.song.target.profile();
        let rate = song_pcm_rate(&self.song);
        sample.refresh_cache(&profile, rate);

        let idx = self.song.samples.len();
        let warning = sample_size_warning(&sample, &profile, rate);
        let frames = parsed.samples.len();
        let summary = format!(
            "Imported sample {idx:02X} {}: {} Hz, {} bit, {} ch, {frames} frames -> {} B at {rate} Hz",
            sample.name,
            parsed.rate_hz,
            parsed.bits,
            parsed.channels,
            sample.data.len()
        );
        self.push_undo();
        self.song.samples.push(sample);
        self.selection.sample = idx;
        self.status = Some(format!(
            "{summary}{}",
            warning
                .map(|len| format!(" — warning: {len} B exceeds the {MAX_SAMPLE_LEN} B player limit"))
                .unwrap_or_default()
        ));
        Ok(idx)
    }

    /// Atomically write the current song to `path` (temp file + rename). The status
    /// line is updated either way; the error is also returned so the file browser
    /// can show it inline and stay open.
    fn write_song(&mut self, path: &Path) -> Result<(), String> {
        match atomic_save(&self.song, path) {
            Ok(()) => {
                self.path = Some(path.to_path_buf());
                self.status = Some(format!("Saved {}", path.display()));
                self.dirty = false;
                Ok(())
            }
            Err(err) => {
                let message = format!("Save failed: {err}");
                self.status = Some(message.clone());
                Err(message)
            }
        }
    }

    // --- Export ----------------------------------------------------------

    /// Directory + file stem used to place exported `.bin` files: the folder picked
    /// in the Export popup when one was chosen, else next to the project (falling
    /// back to the current dir when unsaved).
    pub fn export_dir_and_stem(&self) -> (PathBuf, String) {
        let (project_dir, stem) = match &self.path {
            Some(path) => {
                let dir = path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| PathBuf::from("."));
                let stem = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "song".to_owned());
                (dir, stem)
            }
            None => (PathBuf::from("."), sanitize_stem(&self.song.name)),
        };
        // The Export popup's folder picker (UI state) wins over the project folder.
        let dir = self.export_dir.clone().unwrap_or(project_dir);
        (dir, stem)
    }

    /// Catalog player specs that execute `target`'s variant, in catalog order.
    ///
    /// The popup builds its engine select from this list; an empty list (0x05)
    /// means there is no engine to offer and the old flow is kept.
    pub fn export_player_specs(&self, target: Target) -> Vec<&'static Mc6809PlayerSpec> {
        crate::windows::export_popup::matching_player_specs(target.variant_id())
    }

    /// Selected catalog engine for `target`.
    ///
    /// A catalog with exactly one matching spec preselects it. With several
    /// specs the user must pick one; with none (0x05) this is `None`.
    pub fn export_player_spec(&self, target: Target) -> Option<&'static Mc6809PlayerSpec> {
        let specs = self.export_player_specs(target);
        if let Some(name) = self.export_engines.get(&target.variant_id()) {
            if let Some(spec) = specs.iter().copied().find(|spec| spec.name == *name) {
                return Some(spec);
            }
        }
        if specs.len() == 1 {
            Some(specs[0])
        } else {
            None
        }
    }

    /// Choose a catalog engine for `target`'s export row.
    ///
    /// Recomputes the filename default unless the user edited the name manually.
    /// Unknown or wrong-variant names are ignored.
    pub fn set_export_engine(&mut self, target: Target, name: &'static str) {
        if !self
            .export_player_specs(target)
            .iter()
            .any(|spec| spec.name == name)
        {
            return;
        }
        self.export_engines.insert(target.variant_id(), name);
        self.sync_export_filename(target);
    }

    /// Default export filename for `target`: `<stem>_vXX_<engine>.bin` when a
    /// catalog engine is selected, else the old `<stem>_vXX.bin` (0x05).
    pub fn default_export_filename(&self, target: Target) -> String {
        let (_, stem) = self.export_dir_and_stem();
        match self.export_player_spec(target) {
            Some(spec) => format!("{stem}_v{:02x}_{}.bin", target.variant_id(), spec.name),
            None => format!("{stem}_v{:02x}.bin", target.variant_id()),
        }
    }

    /// Refresh the row's filename from its default unless the user edited it;
    /// returns the text to put in the field.
    pub fn sync_export_filename(&mut self, target: Target) -> String {
        let default = self.default_export_filename(target);
        if self.export_player_spec(target).is_none() {
            return default;
        }
        let state = self
            .export_filenames
            .entry(target.variant_id())
            .or_default();
        state.sync(&default)
    }

    /// Record a manual filename edit for `target`; engine changes preserve it.
    pub fn edit_export_filename(&mut self, target: Target, filename: String) {
        self.export_filenames
            .entry(target.variant_id())
            .or_default()
            .edit(filename);
    }

    /// Filename the export writes for `target`.
    ///
    /// Catalog-engine rows use the editable field (falling back to the derived
    /// default before the popup initializes it). 0x05 keeps `<stem>_v05.bin`.
    pub fn export_filename(&self, target: Target) -> String {
        if self.export_player_spec(target).is_some() {
            if let Some(state) = self.export_filenames.get(&target.variant_id()) {
                if !state.text.trim().is_empty() {
                    return state.text.clone();
                }
            }
        }
        self.default_export_filename(target)
    }

    /// Full path for exporting `target` (e.g. `<stem>_v03_v03.bin`; 0x05 keeps
    /// `<stem>_v05.bin`).
    pub fn export_path(&self, target: Target) -> PathBuf {
        let (dir, _) = self.export_dir_and_stem();
        dir.join(self.export_filename(target))
    }

    /// Export `target`'s TH3 bytes to the chosen/default filename next to the
    /// project, atomically (the same writer Save uses). Uses the popup's tempo
    /// mode and a clone of the song, so it never edits the project or committed
    /// `.bin`s. Returns the number of bytes written.
    pub fn export_target_to_file(&mut self, target: Target) -> Result<usize, String> {
        let mut song = self.song.clone();
        song.target = target;
        song.tempo_mode = self.export_tempo_mode;
        let (bin, _report) = th3::export_with_report(&song)?;
        let path = self.export_path(target);
        atomic_write_bytes(&path, &bin).map_err(|e| e.to_string())?;
        self.status = Some(format!("Exported {} ({} B)", path.display(), bin.len()));
        Ok(bin.len())
    }

    /// Load a `.olt` file into the app. On error, the message is returned so the
    /// caller (dialog) can show it inline.
    fn open_song(&mut self, path: &Path) -> Result<(), String> {
        let song = save::load_from_file(path).map_err(|e| e.to_string())?;
        self.song = song;
        self.path = Some(path.to_path_buf());
        self.selection = Selection::default();
        self.undo = UndoStack::default();
        self.reset_edit_state();
        self.dirty = false;
        self.status = Some(format!("Opened {}", path.display()));
        Ok(())
    }

    // --- TH3 `.bin` import ------------------------------------------------

    /// Browse for a TH3 `.bin` (File → Import .bin…).
    pub fn import_bin_dialog(&mut self) {
        self.browser_open(FileKind::Bin, crate::fs_browse::Mode::Open);
    }

    /// Import the TH3 binary at `path` as the current song.
    ///
    /// The bytes are decoded by the std-only, read-only
    /// [`olitracker_core::import_th3`] importer, which also re-exports the result
    /// and records whether that re-export is **byte-identical** (the report window
    /// shows both). Nothing here alters the exporter, the layouts or the players:
    /// the bytes only ever travel `.bin` → [`Song`] → `.bin`.
    ///
    /// A rejected file (bad magic / unknown variant / truncated) returns `Err` and
    /// leaves the current project untouched. On success the project is replaced
    /// exactly like File → Open, but `path` stays `None`: the imported song is not
    /// a `.olt` until it is saved, so File → Save asks for a destination.
    pub fn import_bin(&mut self, path: &Path) -> Result<(), String> {
        let imported = import_th3::import_file(path)
            .map_err(|e| format!("Imported nothing, {}: {e}", path.display()))?;
        let import_th3::Imported { song, report } = imported;
        let summary = report.summary.clone();
        let warnings = report.warnings.len();
        let round_trip = report.round_trip.clone();
        let verdict = if round_trip.is_identical() {
            match warnings {
                0 => "re-export byte-identical".to_owned(),
                n => format!("re-export byte-identical, {n} warning(s)"),
            }
        } else if round_trip.is_normalized() {
            match warnings {
                0 => "volume table normalized (see the report)".to_owned(),
                n => format!("volume table normalized, {n} warning(s) (see the report)"),
            }
        } else if matches!(round_trip, import_th3::RoundTrip::Unreproducible(_)) {
            // Imported 0x06 tables are kept verbatim and are never re-exported
            // (only authored 0x06 songs export; Decision 27). The report says
            // exactly that.
            round_trip.describe()
        } else {
            "re-export differs (see the report)".to_owned()
        };

        self.song = song;
        self.path = None;
        self.selection = Selection::default();
        self.undo = UndoStack::default();
        self.reset_edit_state();
        self.dirty = false;
        self.status = Some(format!(
            "Imported {}: TH3 0x{:02X}, {} order(s), {} rows/pattern, {} B file — {}",
            path.display(),
            summary.variant,
            summary.order_count,
            summary.pattern_length,
            summary.file_size,
            verdict
        ));
        self.import_report = Some(report);
        Ok(())
    }

    // --- The "save changes?" guard ------------------------------------------

    /// The song title shown in the "save changes?" dialog: the current file
    /// name when the project has one, else the song's own name
    /// (`"untitled"` for a blank project that was never saved).
    fn song_title(&self) -> String {
        match &self.path {
            Some(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| self.song.name.clone()),
            None => {
                if self.song.name.is_empty() {
                    "untitled".to_owned()
                } else {
                    self.song.name.clone()
                }
            }
        }
    }

    /// Gate a discarding action (`New`, `Open`, `Import .bin…` or `Quit`)
    /// behind the "save unsaved changes?" modal when the song is dirty, and
    /// perform it at once otherwise. The modal is drawn by [`save_changes_ui`]
    /// on the following frames; the action itself runs in [`perform_discard`]
    /// once the user answers.
    pub(crate) fn request_discard(&mut self, pending: BlockedDiscard) {
        if self.dirty {
            self.save_changes = Some(SaveChangesDialog {
                pending,
                title: self.song_title(),
            });
        } else {
            self.perform_discard(pending);
        }
    }

    /// Run a discarding action the user has confirmed (clean song, or "Don't
    /// save", or "Save" that succeeded). Playback is stopped only when the
    /// song is actually replaced — showing the dialog never stops it.
    fn perform_discard(&mut self, pending: BlockedDiscard) {
        match pending {
            BlockedDiscard::New | BlockedDiscard::Open | BlockedDiscard::Import => {
                self.stop_playback();
            }
            BlockedDiscard::Quit => {}
        }
        match pending {
            BlockedDiscard::New => self.new_song(),
            BlockedDiscard::Open => self.open_dialog(),
            BlockedDiscard::Import => self.import_bin_dialog(),
            BlockedDiscard::Quit => self.quit_requested = true,
        }
    }

    /// The user chose "Save" in the modal: run the existing save flow (Save As
    /// when the song has no path yet) and perform the blocked action only when
    /// the write succeeds. A cancelled or failed save aborts the blocked
    /// action.
    fn answer_save(&mut self, pending: BlockedDiscard) {
        match self.path.clone() {
            Some(path) => {
                if self.write_song(&path).is_ok() {
                    self.perform_discard(pending);
                }
            }
            None => {
                self.save_for_pending = Some(pending);
                self.save_as_dialog();
            }
        }
    }

    /// Answer the currently open "save changes?" modal (panics when none is
    /// open): run the chosen branch and close the modal.
    pub(crate) fn answer_save_changes(&mut self, answer: SaveAnswer) {
        let dialog = self.save_changes.take().expect("the save changes modal is open");
        match answer {
            SaveAnswer::Save => self.answer_save(dialog.pending),
            SaveAnswer::DontSave => self.perform_discard(dialog.pending),
            SaveAnswer::Cancel => {} // abort, stay in the app
        }
    }

    /// Draw the "save unsaved changes?" modal while it is open and act on the
    /// answer. Called once per frame from [`frame`](Self::frame).
    fn save_changes_ui(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.save_changes.take() else {
            return;
        };

        let mut answer = None;
        let mut open = true;
        let before = match dialog.pending {
            BlockedDiscard::New => "starting a new project",
            BlockedDiscard::Open => "opening another project",
            BlockedDiscard::Import => "importing",
            BlockedDiscard::Quit => "quitting",
        };
        egui::Window::new("Save changes?")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.label(format!(
                    "Save changes to “{}” before {b}?",
                    dialog.title,
                    b = before
                ));
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        answer = Some(SaveAnswer::Save);
                    }
                    if ui.button("Don't Save").clicked() {
                        answer = Some(SaveAnswer::DontSave);
                    }
                    if ui.button("Cancel").clicked() {
                        answer = Some(SaveAnswer::Cancel);
                    }
                });
            });
        if !open {
            // The window's × button cancels, like the Cancel button.
            answer = Some(SaveAnswer::Cancel);
        }
        match answer {
            None => self.save_changes = Some(dialog), // still open next frame
            Some(answer) => {
                // Re-stage the dialog so `answer_save_changes` (the single
                // implementation of the three answers, also used by the tests)
                // acts on it and closes it.
                self.save_changes = Some(dialog);
                self.answer_save_changes(answer);
            }
        }
    }

    // --- Pattern / orders editing ----------------------------------------

    /// Reset the cursor/selection/playhead state after the song is replaced.
    fn reset_edit_state(&mut self) {
        self.focus = EditFocus::Pattern;
        self.cursor = PatternCursor::default();
        self.anchor = None;
        self.clipboard.clear();
        self.current_order = 0;
        self.follow_playback = true;
        self.order_cursor = (0, 0);
        self.order_change_mode = OrderChangeMode::One;
        self.order_edit_mode = OrderEditMode::ClickToChange;
        self.order_typed = None;
        self.edit_mode = true;
        self.pattern_len_edit = self.song.pattern_length as u32;
        self.playhead.store(PLAYHEAD_IDLE, Ordering::Relaxed);
        self.confirm = None;
        // A replaced song starts with every channel audible and the measured
        // engine: mute and engine mode are session state, so they never
        // travel with a project (New/Open/Import reset them). A running engine
        // is reset for mute too, otherwise the old snapshot would keep the old
        // mutes until the next Play.
        self.mute = [false; 3];
        self.push_mutes();
        self.engine_mode = EngineMode::Measured;
        // A replaced song must not leave an audition voice droning on.
        self.silence_preview();
        // The sample editor's selection/view belong to the old sample list.
        self.sample_sel = None;
        self.sample_drag_anchor = None;
        self.sample_view_start = 0;
    }

    /// Number of fields per channel: note, instrument, volume, then a kind/param
    /// pair per effect column.
    pub fn fields_per_channel(&self) -> usize {
        3 + 2 * self.song.effect_columns.max(1)
    }

    /// Total number of editable fields across all channels for one row.
    pub fn total_fields(&self) -> usize {
        let channels = self.song.target.channel_count();
        (channels * self.fields_per_channel()).max(1)
    }

    /// Resolve a local field index (`0..fields_per_channel`) to its kind.
    ///
    /// Delegates to [`crate::windows::pattern_geometry::field_kind_at`]: the pattern
    /// grid sizes its columns from the same function, so the cursor column and the
    /// painted column can never disagree.
    pub fn field_kind(&self, local: usize) -> FieldKind {
        crate::windows::pattern_geometry::field_kind_at(local)
    }

    /// Channel the cursor sits on (derived from the linear field index).
    pub fn cursor_channel(&self) -> usize {
        (self.cursor.field / self.fields_per_channel())
            .min(self.song.target.channel_count().saturating_sub(1))
    }

    /// Local field index of the cursor within its channel.
    pub fn cursor_local(&self) -> usize {
        self.cursor.field % self.fields_per_channel()
    }

    /// Pattern index that channel `ch` plays at the shown order, if any.
    pub fn pattern_of(&self, ch: usize) -> Option<usize> {
        self.song.order_pattern(self.current_order, ch)
    }

    /// Live playing position `(order, row)`, or `None` when stopped.
    pub fn playing_position(&self) -> Option<(usize, usize)> {
        let v = self.playhead.load(Ordering::Relaxed);
        if v == PLAYHEAD_IDLE {
            None
        } else {
            Some((v >> 16, v & 0xFFFF))
        }
    }

    /// Effective channel count (from the target).
    pub fn channel_count(&self) -> usize {
        self.song.target.channel_count()
    }

    /// Clamp the cursor/order selections into the current song bounds.
    pub fn clamp_cursor(&mut self) {
        let len = self.song.pattern_length.max(1);
        self.cursor.row = self.cursor.row.min(len - 1);
        let total = self.total_fields();
        self.cursor.field = self.cursor.field.min(total - 1);
        if let Some(anchor) = self.anchor.as_mut() {
            anchor.row = anchor.row.min(len - 1);
            anchor.field = anchor.field.min(total - 1);
        }
        if self.song.orders.is_empty() {
            self.current_order = 0;
        } else {
            self.current_order = self.current_order.min(self.song.orders.len() - 1);
        }
        let channels = self.channel_count().max(1);
        self.order_cursor.0 = self
            .order_cursor
            .0
            .min(self.song.orders.len().saturating_sub(1));
        self.order_cursor.1 = self.order_cursor.1.min(channels - 1);
    }

    /// Push the current song onto the undo stack (call before mutating it).
    /// Every edit calls this before mutating the song, so a push means the song
    /// is about to change: mark it dirty.
    pub fn push_undo(&mut self) {
        self.undo.push(&self.song);
        self.dirty = true;
    }

    /// Undo the last edit, if any.
    pub fn undo_edit(&mut self) {
        if let Some(prev) = self.undo.undo(&self.song) {
            self.song = prev;
            self.pattern_len_edit = self.song.pattern_length as u32;
            self.clamp_cursor();
            self.dirty = true;
            self.status = Some("Undo".to_owned());
        }
    }

    /// Redo the last undone edit, if any.
    pub fn redo_edit(&mut self) {
        if let Some(next) = self.undo.redo(&self.song) {
            self.song = next;
            self.pattern_len_edit = self.song.pattern_length as u32;
            self.clamp_cursor();
            self.dirty = true;
            self.status = Some("Redo".to_owned());
        }
    }

    /// Apply a deferred pattern-length change once, when the transport
    /// `DragValue` edit finishes (drag released / field loses focus). Never called
    /// per frame: a shrink drops the tail immediately, so committing intermediate
    /// values (e.g. typing `3` on the way to `32`) would destroy the rows past the
    /// intermediate end. Snapshots first for undo, resizes, clamps the cursor and
    /// reports non-empty rows lost. Returns that count (0 when growing).
    pub fn commit_pattern_length(&mut self, new_len: u32) -> usize {
        let new_len = new_len.max(1) as usize;
        if new_len == self.song.pattern_length {
            self.pattern_len_edit = self.song.pattern_length as u32;
            return 0;
        }
        self.push_undo();
        let lost = self.song.set_pattern_length(new_len);
        self.pattern_len_edit = self.song.pattern_length as u32;
        self.clamp_cursor();
        self.status = Some(if lost > 0 {
            format!("pattern length {new_len}: {lost} row(s) of data dropped")
        } else {
            format!("pattern length {new_len}")
        });
        lost
    }

    /// Normalized cell-level selection rectangle. A collapsed anchor yields the
    /// cursor's single cell.
    pub fn selection_rect(&self) -> SelectionRect {
        SelectionRect::new(self.anchor.unwrap_or(self.cursor), self.cursor)
    }

    /// Inclusive selection bounds (rows and global field columns). A collapsed
    /// anchor yields the cursor's single field cell.
    pub fn selection_bounds(&self) -> SelectionBounds {
        self.selection_rect().bounds()
    }

    /// Whether the selection currently spans more than one sub-column cell.
    pub fn has_block_selection(&self) -> bool {
        !self.selection_bounds().is_single_cell()
    }

    /// Drop the selection highlight without moving the cursor (Escape or an
    /// unshifted arrow; unshifted arrows then move the cursor as usual).
    pub fn clear_selection(&mut self) {
        self.anchor = None;
    }

    /// Grow the selection by one cell step (`delta_row`, `delta_field`), keeping
    /// the anchor fixed. The first Shift+arrow creates the anchor at the old
    /// cursor; the cursor edge is clamped to the pattern grid.
    pub fn extend_selection(&mut self, delta_row: isize, delta_field: isize) {
        let rows = self.song.pattern_length.max(1);
        let fields = self.total_fields();
        let rect =
            SelectionRect::extended(self.anchor, self.cursor, delta_row, delta_field, rows, fields);
        self.anchor = Some(rect.anchor);
        self.cursor = rect.cursor;
    }

    /// Move the cursor by whole rows. `extend` grows a cell selection.
    pub fn move_row(&mut self, delta: isize, extend: bool) {
        if extend {
            self.extend_selection(delta, 0);
            return;
        }
        self.anchor = None;
        let len = self.song.pattern_length.max(1) as isize;
        self.cursor.row = (self.cursor.row as isize + delta).clamp(0, len - 1) as usize;
    }

    /// Move the cursor across fields, wrapping to the adjacent row at the ends
    /// when `wrap` is set. (Tab is `OFF`, so the pattern grid only calls this
    /// unwrapped — Left/Right never leave the row.)
    pub fn move_field(&mut self, delta: isize, wrap: bool) {
        self.anchor = None;
        let total = self.total_fields() as isize;
        let len = self.song.pattern_length.max(1) as isize;
        let mut f = self.cursor.field as isize + delta;
        if wrap {
            if f < 0 {
                if self.cursor.row > 0 {
                    self.cursor.row -= 1;
                }
                f = total - 1;
            } else if f >= total {
                if (self.cursor.row as isize) + 1 < len {
                    self.cursor.row += 1;
                }
                f = 0;
            }
        }
        self.cursor.field = f.clamp(0, total - 1) as usize;
    }

    /// Place the cursor at `(row, field)`; `extend` keeps the current anchor
    /// (the old cursor becomes the anchor when the selection was collapsed).
    pub fn set_cursor(&mut self, row: usize, field: usize, extend: bool) {
        let len = self.song.pattern_length.max(1);
        let total = self.total_fields();
        if extend {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor);
            }
        } else {
            self.anchor = None;
        }
        self.cursor.row = row.min(len - 1);
        self.cursor.field = field.min(total - 1);
    }

    /// Decrease the note-entry octave (floor 0).
    pub fn octave_down(&mut self) {
        self.octave = self.octave.saturating_sub(1);
    }

    /// Increase the note-entry octave (ceiling 7).
    pub fn octave_up(&mut self) {
        self.octave = (self.octave + 1).min(7);
    }

    /// Absolute note (`0..=95`) for a piano semitone offset at the current base
    /// octave, or `None` when the offset would exceed the note range. `semitone`
    /// is `0..=24`: the lower key row is the base octave and the upper row is one
    /// octave above it, so `Q` (offset 12) sounds one octave above `Z` (offset 0).
    pub fn note_for_semitone(&self, semitone: u8) -> Option<u8> {
        let note = self.octave as u16 * 12 + semitone as u16;
        if note <= 95 {
            Some(note as u8)
        } else {
            None
        }
    }

    /// Set how many rows note / `OFF` entry advances the cursor
    /// ([`Self::edit_step`]).
    ///
    /// The value is clamped to `0..=255` (`u8::MAX`); `0` keeps the cursor on the
    /// row (the block selection still collapses), `1` moves to the next row, `N`
    /// jumps `N` rows and the resulting row is clamped at the last pattern row by
    /// [`Self::move_row`]. Session state only — never saved, never an undo step.
    /// Ready for a future toolbar control; no widget calls it yet (tests are
    /// its only caller, hence the `dead_code` allow until that control lands).
    #[allow(dead_code)]
    pub fn set_edit_step(&mut self, step: usize) {
        self.edit_step = step.min(u8::MAX as usize) as u8;
    }

    /// Advance the cursor after a note / `OFF` write (EDIT ON): by
    /// [`Self::edit_step`] rows, same channel and sub-column, clamped at the last
    /// pattern row, collapsing any active block selection. `edit_step == 0` only
    /// collapses the selection and leaves the row where it is.
    fn advance_after_entry(&mut self) {
        self.move_row(self.edit_step as isize, false);
    }

    /// Enter a note from a piano semitone offset (`0..=24`), honoring edit mode.
    ///
    /// With edit mode ON the note is written into the cursor cell (see
    /// [`Self::enter_note`]) and the cursor then advances by
    /// [`Self::edit_step`] rows (default `1`) in the same channel and column
    /// (clamped at the last pattern row, any block selection collapsed), so a
    /// melody can be typed without pressing Down between notes. The key-up
    /// audition release is keyed on the held key, not on the cursor, so the
    /// previewed note still stops when the key is released. With edit mode OFF
    /// nothing is written and the cursor does not move (the key only auditions);
    /// an offset past the note range (`None`) is a no-op too.
    pub fn try_enter_note(&mut self, semitone: u8) {
        if !self.edit_mode {
            return;
        }
        let Some(note) = self.note_for_semitone(semitone) else {
            return;
        };
        self.enter_note(note);
        self.advance_after_entry();
    }

    /// Enter one hex nibble, honoring edit mode (no write when OFF).
    pub fn try_enter_hex(&mut self, digit: u8) {
        if self.edit_mode {
            self.enter_hex(digit);
        }
    }

    /// Write OFF/note-off to the cursor row, honoring edit mode.
    ///
    /// With edit mode ON the `OFF` is written into the cursor row's note column
    /// (from any sub-column, see [`Self::enter_off`]) and the cursor then advances
    /// by [`Self::edit_step`] rows (default `1`), exactly like
    /// [`Self::try_enter_note`]: same channel and sub-column, clamped at the last
    /// pattern row, any block selection collapsed, so a break can be typed
    /// without pressing Down between `OFF`s. With edit mode OFF nothing is
    /// written and the cursor does not move.
    pub fn try_enter_off(&mut self) {
        if self.edit_mode {
            self.enter_off();
            self.advance_after_entry();
        }
    }

    /// Clear the cursor field / block, honoring edit mode.
    pub fn try_delete(&mut self) {
        if self.edit_mode {
            self.delete();
        }
    }

    /// Enter `note` (0..=95) into the cursor cell, snapshotting for undo.
    ///
    /// Per decision 1 (as revised) typing a note writes the **note** and the
    /// **currently selected instrument** only: the cell volume is left exactly as
    /// it was — `None` stays `None` ("inherit" the channel's running level, `0xF`
    /// at song start) and an existing `Some(v)` is preserved. The instrument's
    /// fixed volume is a list/editor default and is never stamped into cells, so
    /// the written cell is the cell the engine and the exporters already play.
    /// When no instrument exists the note is written alone. The cursor is not
    /// moved here (`try_enter_note` advances it).
    pub fn enter_note(&mut self, note: u8) {
        let ins_index = self.selection.instrument;
        // Only stamp an instrument when one is selected.
        let stamp = self
            .song
            .instruments
            .get(ins_index)
            .map(|_| ins_index.min(u8::MAX as usize) as u8);
        self.edit_current_cell(|row| {
            row.note = Some(note);
            if let Some(idx) = stamp {
                row.instrument = Some(idx);
            }
        });
    }

    /// Enter a note-off/pause ([`NOTE_PAUSE`]) into the cursor cell.
    ///
    /// Only the note column of the cursor row is written: instrument and volume
    /// are left exactly as they were. The cursor is not moved here
    /// (`try_enter_off` advances it).
    pub fn enter_off(&mut self) {
        self.edit_current_cell(|row| row.note = Some(NOTE_PAUSE));
    }

    /// Enter one hex nibble into the cursor field (instrument, volume or effect).
    /// Instrument/effect fields are bytes: values shift left by four bits per
    /// keystroke, like a tracker byte field. The **volume** field is a single
    /// nibble (`Row::volume`, documented `0..=15`), so a keystroke *sets* it —
    /// there is no high digit to shift in. (The old `(cur << 4 | digit).min(15)`
    /// turned every keystroke into `15` on any non-empty cell, so the column
    /// looked dead.) Hex entry never moves the cursor.
    pub fn enter_hex(&mut self, digit: u8) {
        let digit = digit & 0x0F;
        match self.field_kind(self.cursor_local()) {
            FieldKind::Instrument => self.edit_current_cell(|row| {
                let cur = row.instrument.unwrap_or(0);
                row.instrument = Some((cur << 4) | digit);
            }),
            FieldKind::Volume => self.edit_current_cell(|row| {
                row.volume = Some(digit);
            }),
            FieldKind::EffectKind(col) => self.edit_current_cell(|row| {
                let mut effect = row.effect_at(col).unwrap_or_default();
                effect.kind = (effect.kind << 4) | digit;
                row.set_effect(col, Some(effect));
            }),
            FieldKind::EffectParam(col) => self.edit_current_cell(|row| {
                let mut effect = row.effect_at(col).unwrap_or_default();
                effect.param = (effect.param << 4) | digit;
                row.set_effect(col, Some(effect));
            }),
            FieldKind::Note => {}
        }
    }

    /// Clear the cursor field, or every selected sub-column cell when a cell
    /// block is active.
    pub fn delete(&mut self) {
        if self.has_block_selection() {
            self.clear_selected_fields();
            return;
        }
        match self.field_kind(self.cursor_local()) {
            FieldKind::Note => self.edit_current_cell(|row| row.note = None),
            FieldKind::Instrument => self.edit_current_cell(|row| row.instrument = None),
            FieldKind::Volume => self.edit_current_cell(|row| row.volume = None),
            FieldKind::EffectKind(col) | FieldKind::EffectParam(col) => {
                self.edit_current_cell(|row| row.set_effect(col, None))
            }
        }
    }

    /// Copy the selected rectangular block of sub-column cells into the
    /// clipboard. A collapsed selection copies one cell. The block is also
    /// queued as text for the OS clipboard (`os_clipboard`), published at the
    /// end of the frame so Ctrl+V (and other apps) can paste it.
    pub fn copy_selection(&mut self) {
        let bounds = self.selection_bounds();
        let mut clip = Vec::with_capacity(bounds.height());
        for row in bounds.row0..=bounds.row1 {
            let mut field_row = Vec::with_capacity(bounds.width());
            for field in bounds.field0..=bounds.field1 {
                field_row.push(self.field_at(row, field));
            }
            clip.push(field_row);
        }
        self.os_clipboard = Some(clipboard_text(&clip));
        self.clipboard = clip;
        self.status = Some(format!("Copied {}x{}", bounds.height(), bounds.width()));
    }

    /// Cut the selected sub-column cells: copy then clear them.
    pub fn cut_selection(&mut self) {
        self.copy_selection();
        self.clear_selected_fields();
    }

    /// Paste the clipboard with its top-left at the cursor, keeping the copied
    /// rectangle's shape and clipping it at the pattern and field-grid edges.
    /// The cursor then lands on the row immediately below the pasted block
    /// (clamped to the last pattern row) with its field unchanged, so repeated
    /// pastes stack the block down the pattern.
    pub fn paste_clipboard(&mut self) {
        if self.clipboard.is_empty() {
            return;
        }
        let clip = self.clipboard.clone();
        let base_row = self.cursor.row;
        let base_field = self.cursor.field;
        let len = self.song.pattern_length;
        let fields = self.total_fields();
        self.push_undo();
        for (di, field_row) in clip.iter().enumerate() {
            let row = base_row + di;
            if row >= len {
                break;
            }
            for (dj, value) in field_row.iter().enumerate() {
                let field = base_field + dj;
                if field >= fields {
                    break;
                }
                self.write_field_at(row, field, *value);
            }
        }
        self.cursor.row = (base_row + clip.len()).min(len.saturating_sub(1));
        self.anchor = None;
        self.status = Some("Pasted".to_owned());
    }

    /// Select every row of the current horizontal sub-column span. The active
    /// selection keeps its columns (a collapsed cursor selects its own single
    /// sub-column; a selection spanning every column of every channel selects
    /// the whole grid) and its horizontal drag direction, so the Edit menu,
    /// the toolbar `Sel all` button and Ctrl+A all share this behavior.
    pub fn select_all(&mut self) {
        let rows = self.song.pattern_length.max(1);
        let rect = self.selection_rect().expanded_to_all_rows(rows);
        self.anchor = Some(rect.anchor);
        self.cursor = rect.cursor;
        self.focus = EditFocus::Pattern;
    }

    /// Read a cell row in the currently shown order.
    fn row_at(&self, row: usize, ch: usize) -> Option<&Row> {
        let pat = self.pattern_of(ch)?;
        self.song.row(ch, pat, row)
    }

    /// Read one global sub-column field `(row, field)` of the shown order.
    fn field_at(&self, row: usize, field: usize) -> Option<u8> {
        let fpc = self.fields_per_channel();
        let ch = field / fpc;
        if ch >= self.channel_count() {
            return None;
        }
        let cell = self.row_at(row, ch)?;
        read_pattern_field(cell, field % fpc)
    }

    /// Write one global sub-column field `(row, field)` of the shown order.
    fn write_field_at(&mut self, row: usize, field: usize, value: Option<u8>) {
        let fpc = self.fields_per_channel();
        let ch = field / fpc;
        if ch >= self.channel_count() {
            return;
        }
        let local = field % fpc;
        let Some(pat) = self.pattern_of(ch) else {
            return;
        };
        if let Some(cell) = self.song.row_mut(ch, pat, row) {
            write_pattern_field(cell, local, value);
        }
    }

    /// Apply a mutation to the cursor cell, snapshotting the song first.
    fn edit_current_cell(&mut self, mutate: impl FnOnce(&mut Row)) {
        let ch = self.cursor_channel();
        let row = self.cursor.row;
        let Some(pat) = self.pattern_of(ch) else {
            return;
        };
        self.push_undo();
        if let Some(cell) = self.song.row_mut(ch, pat, row) {
            mutate(cell);
        }
    }

    /// Clear every selected sub-column field, snapshotting first.
    fn clear_selected_fields(&mut self) {
        let bounds = self.selection_bounds();
        self.push_undo();
        for row in bounds.row0..=bounds.row1 {
            for field in bounds.field0..=bounds.field1 {
                self.write_field_at(row, field, None);
            }
        }
        self.status = Some("Cleared".to_owned());
    }

    // --- Orders editing ---------------------------------------------------

    /// Select an order row (shown in the pattern window and grid focus).
    pub fn select_order(&mut self, order: usize) {
        if self.song.orders.is_empty() {
            return;
        }
        self.current_order = order.min(self.song.orders.len() - 1);
        self.order_cursor = (self.current_order, self.cursor_channel());
        self.anchor = None;
        self.order_typed = None;
    }

    /// Move the orders cursor by rows (also switches the shown order).
    pub fn order_move_row(&mut self, delta: isize) {
        let n = self.song.orders.len().max(1) as isize;
        let o = (self.current_order as isize + delta).clamp(0, n - 1) as usize;
        self.current_order = o;
        self.order_cursor = (o, self.cursor_channel());
        self.anchor = None;
        self.order_typed = None;
    }

    /// Put the pattern-view cursor on channel `ch` (keeping its row and local
    /// field). The orders highlight and edit column follow this channel, so
    /// clicking an order cell or moving across orders channels moves the
    /// pattern cursor's channel too.
    pub fn set_cursor_channel(&mut self, ch: usize) {
        let n = self.channel_count().max(1);
        let ch = ch.min(n - 1);
        let local = self.cursor_local();
        self.cursor.field = (ch * self.fields_per_channel() + local).min(self.total_fields() - 1);
        self.anchor = None;
        self.order_typed = None;
    }

    /// Move the orders cursor across channels (moves the shared pattern-view
    /// cursor, so the highlighted orders column follows).
    pub fn order_move_channel(&mut self, delta: isize) {
        let n = self.channel_count().max(1) as isize;
        let ch = (self.cursor_channel() as isize + delta).clamp(0, n - 1) as usize;
        self.set_cursor_channel(ch);
        self.order_cursor.1 = ch;
    }

    /// Highest valid pattern index for channel `ch`, capped at 255 because an
    /// order cell is a `u8`.
    fn max_pattern_index(&self, ch: usize) -> u8 {
        self.song
            .patterns
            .get(ch)
            .map(|pool| pool.len().saturating_sub(1))
            .unwrap_or(0)
            .min(u8::MAX as usize) as u8
    }

    /// Channels an order edit touches: the highlighted one, or every channel
    /// when [`OrderChangeMode::EntireRow`] is selected.
    fn order_edit_channels(&self, ch: usize) -> Vec<usize> {
        match self.order_change_mode {
            OrderChangeMode::One => vec![ch],
            OrderChangeMode::EntireRow => (0..self.channel_count()).collect(),
        }
    }

    /// Write a pattern index into the highlighted order cell(s), clamped to an
    /// existing pattern per channel and never above 0xFF. Applies to one channel
    /// or the whole row per [`OrderChangeMode`]. One undo snapshot; an
    /// out-of-range order or channel is a no-op.
    pub fn write_order_value(&mut self, order: usize, ch: usize, value: u8) -> bool {
        if order >= self.song.orders.len() || ch >= self.channel_count() {
            return false;
        }
        self.push_undo();
        for c in self.order_edit_channels(ch) {
            let clamped = value.min(self.max_pattern_index(c));
            if let Some(o) = self.song.orders.get_mut(order) {
                o[c] = clamped;
            }
        }
        true
    }

    /// Nudge the order's pattern index by `delta` (for the click-to-change edit
    /// mode), clamped between 0 and the last existing pattern per channel.
    /// Applies to one channel or the whole row per [`OrderChangeMode`]. One undo
    /// snapshot; an out-of-range order or channel is a no-op.
    pub fn nudge_order(&mut self, order: usize, ch: usize, delta: i8) -> bool {
        if order >= self.song.orders.len() || ch >= self.channel_count() {
            return false;
        }
        self.push_undo();
        for c in self.order_edit_channels(ch) {
            let cur = self.song.orders.get(order).map(|o| o[c]).unwrap_or(0) as i16;
            let max = self.max_pattern_index(c) as i16;
            let next = (cur + delta as i16).clamp(0, max) as u8;
            if let Some(o) = self.song.orders.get_mut(order) {
                o[c] = next;
            }
        }
        true
    }

    /// Enter one hex nibble into the highlighted order cell. Digits collect in
    /// [`Self::order_typed`] as the high nibble, then the second digit writes
    /// `hi << 4 | digit` (clamped to an existing pattern, never above 0xFF) and
    /// advances the cursor per [`OrderEditMode`].
    ///
    /// Callers gate this on `EditFocus::Orders` (no modal, browser or text field).
    pub fn enter_order_hex(&mut self, digit: u8) {
        let digit = digit & 0x0F;
        let Some(hi) = self.order_typed else {
            // First digit: buffer the high nibble until the second arrives.
            self.order_typed = Some(digit);
            return;
        };
        self.order_typed = None;
        let value = (hi << 4) | digit;
        let order = self.current_order;
        let ch = self.cursor_channel();
        if !self.write_order_value(order, ch, value) {
            return;
        }
        match self.order_edit_mode {
            OrderEditMode::ClickToChange | OrderEditMode::TypeNoScroll => {}
            OrderEditMode::TypeScrollHorizontal => {
                let n = self.channel_count().max(1);
                self.set_cursor_channel((ch + 1) % n);
            }
            OrderEditMode::TypeScrollVertical => self.order_move_row(1),
        }
    }

    /// Append a new empty order (pattern 0 on every channel) and select it.
    pub fn add_order(&mut self) {
        self.push_undo();
        self.song.orders.push([0, 0, 0]);
        self.current_order = self.song.orders.len() - 1;
        self.order_cursor = (self.current_order, self.cursor_channel());
        self.order_typed = None;
        self.status = Some("Added order".to_owned());
    }

    /// Duplicate the selected order immediately after it.
    pub fn duplicate_order(&mut self) {
        let order = self.current_order;
        let Some(copy) = self.song.orders.get(order).copied() else {
            return;
        };
        self.push_undo();
        self.song.orders.insert(order + 1, copy);
        self.current_order = order + 1;
        self.order_cursor = (self.current_order, self.cursor_channel());
        self.order_typed = None;
        self.status = Some("Duplicated order".to_owned());
    }

    /// Remove the selected order (keeping at least one).
    pub fn remove_order(&mut self) {
        if self.song.orders.len() <= 1 {
            return;
        }
        let order = self.current_order.min(self.song.orders.len() - 1);
        self.push_undo();
        self.song.orders.remove(order);
        self.current_order = order.min(self.song.orders.len() - 1);
        self.order_cursor = (self.current_order, self.cursor_channel());
        self.order_typed = None;
        self.status = Some("Removed order".to_owned());
    }

    /// Move the selected order by `delta` rows (swapping it with its neighbour)
    /// and keep it selected. A move past either end is a no-op with no undo step.
    pub fn move_order(&mut self, delta: isize) {
        let order = self.current_order;
        let n = self.song.orders.len();
        if order >= n || delta == 0 {
            return;
        }
        let target = order as isize + delta;
        if target < 0 || target as usize >= n {
            return;
        }
        let target = target as usize;
        self.push_undo();
        self.song.swap_orders(order, target);
        self.current_order = target;
        self.order_cursor = (target, self.cursor_channel());
        self.order_typed = None;
        self.status = Some(format!("Moved order {order:02X} -> {target:02X}"));
    }

    /// Copy the selected order to the end of the song (shallow: the cells keep
    /// pointing at the same patterns) and select the copy.
    pub fn duplicate_order_at_end(&mut self) {
        let order = self.current_order;
        let Some(copy) = self.song.orders.get(order).copied() else {
            return;
        };
        self.push_undo();
        self.song.orders.push(copy);
        self.current_order = self.song.orders.len() - 1;
        self.order_cursor = (self.current_order, self.cursor_channel());
        self.order_typed = None;
        self.status = Some("Duplicated order at end".to_owned());
    }

    /// Deep-clone the selected order: every channel's referenced pattern is
    /// copied into that channel's next free pattern slot (`Song::clone_pattern_into`
    /// reuses the lowest index of the channel that is unreferenced and empty,
    /// appending a fresh rectangular slot only when none exists), the new order
    /// is inserted right after the source and selected.
    ///
    /// A cell whose pattern cannot be cloned (out-of-range index, or the pools
    /// already at the 256-pattern ceiling with no free slot) keeps its original
    /// index, so the new order never points at a pattern that does not exist.
    /// One undo snapshot.
    pub fn deep_clone_order(&mut self) {
        let order = self.current_order;
        let Some(row) = self.song.orders.get(order).copied() else {
            return;
        };
        self.push_undo();
        let cloned = self.deep_clone_row(order, row);
        self.song.orders.insert(order + 1, cloned);
        self.current_order = order + 1;
        self.order_cursor = (self.current_order, self.cursor_channel());
        self.order_typed = None;
        self.status = Some("Deep-cloned order".to_owned());
    }

    /// Deep-clone the selected order and **append** the copy to the end of the
    /// song (the `⇓` button's right-click variant). Same per-channel cloning as
    /// [`Self::deep_clone_order`] — only the new order's position differs — and
    /// the appended copy is selected. One undo snapshot.
    pub fn deep_clone_order_at_end(&mut self) {
        let order = self.current_order;
        let Some(row) = self.song.orders.get(order).copied() else {
            return;
        };
        self.push_undo();
        let cloned = self.deep_clone_row(order, row);
        self.song.orders.push(cloned);
        self.current_order = self.song.orders.len() - 1;
        self.order_cursor = (self.current_order, self.cursor_channel());
        self.order_typed = None;
        self.status = Some("Deep-cloned order at end".to_owned());
    }

    /// The cloned order row for a deep clone of `order`: each channel's
    /// referenced pattern is copied into that channel's next free pattern slot
    /// through `Song::clone_pattern_into` and the cell points at the copy. A
    /// cell whose pattern cannot be cloned keeps its original index. The caller
    /// pushes the undo snapshot and places the row.
    fn deep_clone_row(&mut self, order: usize, row: [u8; 3]) -> [u8; 3] {
        let mut cloned = row;
        for ch in 0..self.channel_count() {
            let Some(src) = self.song.order_pattern(order, ch) else {
                continue;
            };
            if let Some(idx) = self.song.clone_pattern_into(ch, src) {
                if idx <= u8::MAX as usize {
                    cloned[ch] = idx as u8;
                }
            }
        }
        cloned
    }

    /// Create a new pattern (appended to every channel) and point the
    /// highlighted order cell at it.
    pub fn create_pattern(&mut self) {
        self.push_undo();
        let idx = self.song.add_pattern();
        let (order, ch) = (self.current_order, self.cursor_channel());
        if let Some(o) = self.song.orders.get_mut(order) {
            o[ch] = idx as u8;
        }
        self.order_typed = None;
        self.status = Some(format!("New pattern {idx:02X}"));
    }

    // --- Pattern row editing ---------------------------------------------

    /// Insert an empty row at the cursor across every channel of the shown order
    /// (shifting later rows down, keeping the global pattern length). Snapshots
    /// for undo and reports any row that was shifted off the end.
    pub fn insert_row(&mut self) {
        let order = self.current_order;
        let row = self.cursor.row;
        self.push_undo();
        let lost = self.song.insert_row(order, row);
        self.status = Some(if lost > 0 {
            format!("Insert row {row:02X}: {lost} row(s) shifted off the end")
        } else {
            format!("Insert row {row:02X}")
        });
    }

    /// Delete the row at the cursor across every channel of the shown order
    /// (shifting later rows up, padding an empty row to keep the global pattern
    /// length). Snapshots for undo and reports non-empty rows removed.
    pub fn delete_row(&mut self) {
        let order = self.current_order;
        let row = self.cursor.row;
        self.push_undo();
        let lost = self.song.delete_row(order, row);
        self.status = Some(if lost > 0 {
            format!("Delete row {row:02X}: {lost} non-empty row(s) removed")
        } else {
            format!("Delete row {row:02X}")
        });
    }

    /// Request a new effect-column count. Growing (or a lossless shrink) applies
    /// immediately; a shrink that would drop non-empty effects in higher columns
    /// opens a confirmation first (see [`Song::effects_lost_if_reduced_to`]).
    pub fn request_effect_columns(&mut self, new: usize) {
        let new = new.max(1);
        if new == self.song.effect_columns {
            return;
        }
        if new < self.song.effect_columns {
            let lost = self.song.effects_lost_if_reduced_to(new);
            if lost > 0 {
                self.confirm = Some(ConfirmDialog {
                    title: "Reduce effect columns".to_owned(),
                    message: format!(
                        "Reducing effect columns to {new} drops {lost} non-empty \
                         effect(s) in the higher column(s). Reduce anyway?"
                    ),
                    action: ConfirmAction::SetEffectColumns(new),
                });
                return;
            }
        }
        // Grow, or shrink with nothing to lose: apply now.
        self.push_undo();
        let lost = self.song.set_effect_columns(new);
        self.clamp_cursor();
        self.status = Some(if lost > 0 {
            format!("effect columns set to {new}: {lost} effect(s) dropped")
        } else {
            format!("effect columns set to {new}")
        });
    }

    // --- Lists editing (instruments / wavetables / samples) ---------------
    /// A fresh standard square wavetable (used for new wavetables).
    fn square_wavetable(name: String) -> Wavetable {
        let mut wave = [0u8; WAVE_LEN];
        for w in wave.iter_mut().skip(WAVE_LEN / 2) {
            *w = WAVE_MAX;
        }
        Wavetable::standard(name, &wave)
    }

    /// Append a new instrument and select it. Its source defaults to the first
    /// wavetable (or sample) if any exist, so it is immediately playable.
    pub fn add_instrument(&mut self) {
        self.push_undo();
        let source = if !self.song.wavetables.is_empty() {
            InstrumentSource::Wavetable(0)
        } else if !self.song.samples.is_empty() {
            InstrumentSource::Sample(0)
        } else {
            InstrumentSource::Wavetable(0)
        };
        let idx = self.song.instruments.len();
        self.song.instruments.push(Instrument {
            name: format!("ins {idx:02X}"),
            source,
            volume: 15,
        });
        self.selection.instrument = idx;
        self.status = Some(format!("Added instrument {idx:02X}"));
    }

    /// Duplicate the selected instrument (placed right after it) and select it.
    pub fn duplicate_instrument(&mut self) {
        let i = self.selection.instrument;
        let Some(mut copy) = self.song.instruments.get(i).cloned() else {
            return;
        };
        self.push_undo();
        copy.name = format!("{} copy", copy.name);
        self.song.instruments.insert(i + 1, copy);
        self.selection.instrument = i + 1;
        self.status = Some(format!("Duplicated instrument {i:02X}"));
    }

    /// Delete the selected instrument (confirming when pattern cells use it).
    pub fn delete_instrument(&mut self) {
        let i = self.selection.instrument;
        if i >= self.song.instruments.len() {
            return;
        }
        let users = self.song.cell_count_using_instrument(i);
        if users > 0 {
            let name = self.song.instruments[i].name.clone();
            self.confirm = Some(ConfirmDialog {
                title: "Delete instrument".to_owned(),
                message: format!(
                    "Instrument {i:02X} (\"{name}\") is used by {users} cell(s). \
                     Deleting it clears those cells and renumbers later instruments. \
                     Delete anyway?"
                ),
                action: ConfirmAction::DeleteInstrument(i),
            });
        } else {
            self.apply_delete_instrument(i);
        }
    }

    fn apply_delete_instrument(&mut self, i: usize) {
        self.push_undo();
        let users = self.song.remove_instrument(i);
        let len = self.song.instruments.len();
        self.selection.instrument = self.selection.instrument.min(len.saturating_sub(1));
        self.status = Some(format!(
            "Deleted instrument {i:02X} ({users} cell(s) cleared)"
        ));
    }

    /// Append a new standard wavetable and select it.
    pub fn add_wavetable(&mut self) {
        self.push_undo();
        let idx = self.song.wavetables.len();
        self.song
            .wavetables
            .push(Self::square_wavetable(format!("wave {idx:02X}")));
        self.selection.wavetable = idx;
        self.status = Some(format!("Added wavetable {idx:02X}"));
    }

    /// Duplicate the selected wavetable and select it.
    pub fn duplicate_wavetable(&mut self) {
        let i = self.selection.wavetable;
        let Some(mut copy) = self.song.wavetables.get(i).cloned() else {
            return;
        };
        self.push_undo();
        copy.name = format!("{} copy", copy.name);
        self.song.wavetables.insert(i + 1, copy);
        self.selection.wavetable = i + 1;
        self.status = Some(format!("Duplicated wavetable {i:02X}"));
    }

    /// Delete the selected wavetable (confirming when instruments use it).
    pub fn delete_wavetable(&mut self) {
        let i = self.selection.wavetable;
        if i >= self.song.wavetables.len() {
            return;
        }
        let users = self.song.users_of_wavetable(i);
        if users.is_empty() {
            self.apply_delete_wavetable(i);
        } else {
            let names = users
                .iter()
                .map(|&u| format!("{u:02X} {}", self.song.instruments[u].name))
                .collect::<Vec<_>>()
                .join(", ");
            self.confirm = Some(ConfirmDialog {
                title: "Delete wavetable".to_owned(),
                message: format!(
                    "Wavetable {i:02X} is used by instrument(s): {names}. \
                     They will be repointed to a remaining table. Delete anyway?"
                ),
                action: ConfirmAction::DeleteWavetable(i),
            });
        }
    }

    fn apply_delete_wavetable(&mut self, i: usize) {
        self.push_undo();
        let users = self.song.remove_wavetable(i);
        let len = self.song.wavetables.len();
        self.selection.wavetable = self.selection.wavetable.min(len.saturating_sub(1));
        self.status = Some(format!(
            "Deleted wavetable {i:02X} ({} instrument(s) repointed)",
            users.len()
        ));
    }

    /// Append a new empty sample and select it.
    pub fn add_sample(&mut self) {
        self.push_undo();
        let idx = self.song.samples.len();
        self.song.samples.push(SongSample {
            name: format!("sample {idx:02X}"),
            data: Vec::new(),
            source: None,
            loop_start: None,
        });
        self.selection.sample = idx;
        self.status = Some(format!("Added sample {idx:02X}"));
    }

    /// Duplicate the selected sample and select it.
    pub fn duplicate_sample(&mut self) {
        let i = self.selection.sample;
        let Some(mut copy) = self.song.samples.get(i).cloned() else {
            return;
        };
        self.push_undo();
        copy.name = format!("{} copy", copy.name);
        self.song.samples.insert(i + 1, copy);
        self.selection.sample = i + 1;
        self.status = Some(format!("Duplicated sample {i:02X}"));
    }

    /// Delete the selected sample (confirming when instruments use it).
    pub fn delete_sample(&mut self) {
        let i = self.selection.sample;
        if i >= self.song.samples.len() {
            return;
        }
        let users = self.song.users_of_sample(i);
        if users.is_empty() {
            self.apply_delete_sample(i);
        } else {
            let names = users
                .iter()
                .map(|&u| format!("{u:02X} {}", self.song.instruments[u].name))
                .collect::<Vec<_>>()
                .join(", ");
            self.confirm = Some(ConfirmDialog {
                title: "Delete sample".to_owned(),
                message: format!(
                    "Sample {i:02X} is used by instrument(s): {names}. \
                     They will be repointed to a remaining sample. Delete anyway?"
                ),
                action: ConfirmAction::DeleteSample(i),
            });
        }
    }

    fn apply_delete_sample(&mut self, i: usize) {
        self.push_undo();
        let users = self.song.remove_sample(i);
        let len = self.song.samples.len();
        self.selection.sample = self.selection.sample.min(len.saturating_sub(1));
        self.status = Some(format!(
            "Deleted sample {i:02X} ({} instrument(s) repointed)",
            users.len()
        ));
    }

    // --- List reordering (move up/down, remap references) -----------------

    /// Move the selected instrument one slot up, keeping the selection on it.
    pub fn move_instrument_up(&mut self) {
        self.move_instrument(-1);
    }

    /// Move the selected instrument one slot down, keeping the selection on it.
    pub fn move_instrument_down(&mut self) {
        self.move_instrument(1);
    }

    fn move_instrument(&mut self, delta: isize) {
        let i = self.selection.instrument;
        let Some(target) = step_index(i, delta, self.song.instruments.len()) else {
            return;
        };
        self.push_undo();
        if self.song.swap_instruments(i, target) {
            self.selection.instrument = target;
            self.audition_source = AuditionSource::List;
            self.status = Some(format!("Moved instrument {i:02X} -> {target:02X}"));
        }
    }

    /// Move the selected wavetable one slot up, keeping the selection on it.
    pub fn move_wavetable_up(&mut self) {
        self.move_wavetable(-1);
    }

    /// Move the selected wavetable one slot down, keeping the selection on it.
    pub fn move_wavetable_down(&mut self) {
        self.move_wavetable(1);
    }

    fn move_wavetable(&mut self, delta: isize) {
        let i = self.selection.wavetable;
        let Some(target) = step_index(i, delta, self.song.wavetables.len()) else {
            return;
        };
        self.push_undo();
        if self.song.swap_wavetables(i, target) {
            self.selection.wavetable = target;
            self.status = Some(format!("Moved wavetable {i:02X} -> {target:02X}"));
        }
    }

    /// Move the selected sample one slot up, keeping the selection on it.
    pub fn move_sample_up(&mut self) {
        self.move_sample(-1);
    }

    /// Move the selected sample one slot down, keeping the selection on it.
    pub fn move_sample_down(&mut self) {
        self.move_sample(1);
    }

    fn move_sample(&mut self, delta: isize) {
        let i = self.selection.sample;
        let Some(target) = step_index(i, delta, self.song.samples.len()) else {
            return;
        };
        self.push_undo();
        if self.song.swap_samples(i, target) {
            self.selection.sample = target;
            self.status = Some(format!("Moved sample {i:02X} -> {target:02X}"));
        }
    }

    /// Render the confirmation dialog (if open) and run its action on "Yes".
    pub fn confirm_ui(&mut self, ctx: &egui::Context) {
        let mut take = false;
        let mut cancel = false;
        {
            let Some(dialog) = self.confirm.as_ref() else {
                return;
            };
            let mut open = true;
            egui::Window::new(&dialog.title)
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(&dialog.message);
                    ui.horizontal(|ui| {
                        if ui.button("Yes").clicked() {
                            take = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                });
            if !open {
                cancel = true;
            }
        }
        if cancel {
            self.confirm = None;
            return;
        }
        if take {
            if let Some(dialog) = self.confirm.take() {
                self.run_confirm(dialog.action);
            }
        }
    }

    /// Execute a confirmed action (called only after the user pressed "Yes").
    fn run_confirm(&mut self, action: ConfirmAction) {
        match action {
            ConfirmAction::DeleteWavetable(i) => self.apply_delete_wavetable(i),
            ConfirmAction::DeleteSample(i) => self.apply_delete_sample(i),
            ConfirmAction::DeleteInstrument(i) => self.apply_delete_instrument(i),
            ConfirmAction::SetEffectColumns(n) => {
                self.push_undo();
                let lost = self.song.set_effect_columns(n);
                self.clamp_cursor();
                self.status = Some(if lost > 0 {
                    format!("effect columns set to {n}: {lost} effect(s) dropped")
                } else {
                    format!("effect columns set to {n}")
                });
            }
        }
    }

    /// Draw the internal file browser (if open) and perform the chosen action.
    ///
    /// The browser only chooses a path; Open / Save As / Import WAV and the export
    /// folder are applied here. On an error the dialog stays open with the message
    /// inline (so a bad pick never loses the dialog), and the last directory of each
    /// kind is remembered for the next time (UI state, never in the `.olt`).
    pub fn browser_ui(&mut self, ctx: &egui::Context) {
        use crate::windows::file_browser::Outcome;

        let Some(mut browser) = self.browser.take() else {
            return;
        };
        let (kind, mode) = (browser.kind, browser.mode);
        match crate::windows::file_browser::show(ctx, &mut browser) {
            Outcome::None => self.browser = Some(browser),
            Outcome::Cancel => {
                // A Save As the modal opened for a blocked action is cancelled:
                // abort that action. (A browser opened for any other reason has
                // no pending action, so this is a no-op there.)
                self.save_for_pending = None;
                // Closing the window leaves no widget focused: clear the focus
                // too so the tracker shortcuts work on the very next frame.
                crate::windows::surrender_focus(ctx);
            }
            Outcome::Chosen(path) => match self.apply_browser_choice(kind, mode, &path) {
                Ok(()) => {
                    let dir = match mode {
                        // A folder choice remembers the folder itself.
                        crate::fs_browse::Mode::Folder => Some(path.as_path()),
                        // A file choice remembers its directory.
                        _ => path.parent().filter(|p| !p.as_os_str().is_empty()),
                    };
                    self.remember_browser_dir(kind, dir);
                    crate::windows::surrender_focus(ctx);
                    // A Save As the modal opened on behalf of a blocked action
                    // finishes that action now that the write succeeded.
                    if let Some(pending) = self.save_for_pending.take() {
                        self.perform_discard(pending);
                    }
                }
                Err(err) => {
                    // A failed save aborts the blocked action it was saving for.
                    self.save_for_pending = None;
                    browser.error = Some(err);
                    self.browser = Some(browser);
                }
            },
        }
    }

    /// Perform the action a chosen path stands for. `Err` keeps the dialog open.
    fn apply_browser_choice(
        &mut self,
        kind: FileKind,
        mode: crate::fs_browse::Mode,
        path: &Path,
    ) -> Result<(), String> {
        use crate::fs_browse::Mode;

        if mode == Mode::Folder {
            // The only folder choice is where the export writes (UI state only: the
            // exported bytes and their file names do not change).
            self.export_dir = Some(path.to_path_buf());
            self.status = Some(format!("Export folder: {}", path.display()));
            return Ok(());
        }
        match kind {
            FileKind::Project if mode == Mode::Open => self.open_song(path),
            FileKind::Project => self.write_song(path),
            FileKind::Wav if mode == Mode::Open => self.import_wav(path).map(|_| ()),
            FileKind::Bin if mode == Mode::Open => self.import_bin(path),
            // Exporting writes the `.bin` (`export_target_to_file`); from the UI
            // only its folder is chosen (above).
            _ => Err(format!("{}: no action for this file kind", path.display())),
        }
    }


    // --- Audio (measured engine default, opt-in emulated catalog path) -----

    /// Switch the song target (transport target picker).
    ///
    /// Changing target stops playback, like changing the preview engine: the
    /// running engine snapshot belongs to the old target. Any target change
    /// also resets [`Self::engine_mode`] to Measured so an emulated preview
    /// never leaks across targets, and resyncs the preview bank (tick clock,
    /// frequency/PCM tables) while cutting the voices held under the old target.
    pub fn set_target(&mut self, target: Target) {
        if self.song.target == target {
            return;
        }
        if self.playing {
            self.stop_playback();
        }
        self.song.target = target;
        self.engine_mode = EngineMode::Measured;
        self.resync_preview_tables();
    }

    /// Push the new target's preview clock and tables into the live preview
    /// bank and release every held voice: a voice started under the old target
    /// keeps its old frequency/increment and would otherwise keep sounding
    /// against the new target's DAC clock.
    fn resync_preview_tables(&mut self) {
        let Some(shared) = &self.audio else {
            return;
        };
        let tick = measured_tick_cycles(&self.song, false);
        let freq = song_freq_table(&self.song);
        let increments = song_pcm_increments(&self.song);
        if let Ok(mut guard) = shared.lock() {
            guard.tick_cycles = tick;
            guard.voices.set_freq_table(freq);
            guard.voices.set_pcm_increments(increments);
            guard.release_all_auditions();
        }
        self.held_keys.clear();
    }

    /// Catalog player spec matching the song's variant, if any.
    ///
    /// The lookup uses [`spec_for_variant`] over the generated `PLAYER_SPECS`
    /// manifest list (matching on `Mc6809PlayerSpec::variant`), so adding a
    /// ready player manifest makes its variant offered here without a UI
    /// change.
    pub fn emulated_player_spec(&self) -> Option<&'static Mc6809PlayerSpec> {
        spec_for_variant(self.song.target.variant_id())
    }

    /// Whether the emulated engine toggle is available for this song variant.
    pub fn engine_mode_available(&self) -> bool {
        self.emulated_player_spec().is_some()
    }

    /// The preview engine actually used for playback. The emulated player is
    /// available only when the catalog has a spec for the song's variant;
    /// otherwise playback resolves to Measured even if the session field was
    /// forced.
    pub fn effective_engine_mode(&self) -> EngineMode {
        if self.engine_mode_available() {
            self.engine_mode
        } else {
            EngineMode::Measured
        }
    }

    /// Select the preview engine (session state, never song data).
    ///
    /// Changing the mode while playing stops playback — the user presses Play
    /// again, so the two engines are never swapped mid-stream. Variants whose
    /// catalog has no player spec reject [`EngineMode::Emulated`]. The status
    /// line reports the choice.
    pub fn set_engine_mode(&mut self, mode: EngineMode) {
        if mode == self.engine_mode {
            return;
        }
        if mode == EngineMode::Emulated && !self.engine_mode_available() {
            return;
        }
        self.engine_mode = mode;
        if self.playing {
            self.stop_playback();
        }
        // A held grid audition belongs to the engine that is no longer
        // selected: cut it, so the next key press resumes on the new path.
        self.silence_preview();
        let engine_label = self
            .emulated_player_spec()
            .map(|spec| format!("0x{:02X} preview engine", spec.variant))
            .unwrap_or_else(|| "preview engine".to_owned());
        self.status = Some(format!(
            "{engine_label}: {}",
            match mode {
                EngineMode::Measured => "measured (fast)",
                EngineMode::Emulated => "emulated 6809",
            }
        ));
    }

    /// Play from the very start of the song (order 0, row 0). Same as the Play
    /// button; the song loops at its end (wrap to order 0).
    pub fn start_playback(&mut self) {
        self.start_playback_at(0, 0, None);
    }

    /// Play from the pattern cursor: the shown order and the cursor row, then
    /// through the following orders. Same as the Play here button and — by
    /// default — the Enter toggle when stopped.
    pub fn play_from_cursor(&mut self) {
        let row = self.cursor.row;
        self.start_playback_at(self.current_order, row, None);
    }

    /// Play from the first row of the order shown in the pattern window, then
    /// through the following orders (no single-order loop). The **Play order**
    /// button; Enter reuses it for [`EnterPlayMode::Play`].
    pub fn play_from_order_start(&mut self) {
        self.start_playback_at(self.current_order, 0, None);
    }

    /// Play from the first row of the order shown in the pattern window and
    /// **loop that order only** (`Engine::set_loop_order`), never advancing to
    /// the next order. Enter runs it when [`EnterPlayMode::Order`] is selected;
    /// no transport button does.
    pub fn play_order_looped(&mut self) {
        let order = self.current_order;
        self.start_playback_at(order, 0, Some(order));
    }

    /// Run the transport action chosen for the Enter shortcut
    /// ([`Self::enter_play_mode`]). The caller handles the "already playing ⇒
    /// stop" toggle.
    ///
    /// **Play** reuses the Play order button's start (row 0 of the shown order,
    /// then the following orders); **Play here** is the Play here button's
    /// start (cursor row, then the following orders); **Play order** is the
    /// single-order loop the buttons do not offer.
    pub fn play_enter_mode(&mut self) {
        match self.enter_play_mode {
            EnterPlayMode::Play => self.play_from_order_start(),
            EnterPlayMode::Here => self.play_from_cursor(),
            EnterPlayMode::Order => self.play_order_looped(),
        }
    }

    /// Snapshot the song into an `Arc` and (re)start playback at
    /// `(start_order, start_row)` on the persistent stream. `loop_order` is the
    /// order to repeat forever (`Some`, the "Play order" Enter mode) or `None`
    /// for the normal order flow (Play / Play here and the buttons). Preview
    /// voices are silenced first: the song takes over the DAC budget.
    fn start_playback_at(
        &mut self,
        start_order: usize,
        start_row: usize,
        loop_order: Option<usize>,
    ) {
        let Some(shared) = self.ensure_audio() else {
            return;
        };
        if self.effective_engine_mode() == EngineMode::Emulated {
            self.start_emulated_playback(shared);
            return;
        }
        let mut engine = Engine::with_start(
            Arc::new(self.song.clone()),
            self.host_rate,
            true,
            start_order,
            start_row,
        );
        engine.set_loop_order(loop_order);
        self.apply_mutes(&mut engine);
        if let Ok(mut guard) = shared.lock() {
            guard.release_all_auditions();
            guard.engine = Some(engine);
        }
        self.held_keys.clear();
        self.playing = true;
        self.audio_error = None;
        self.playhead.store(PLAYHEAD_IDLE, Ordering::Relaxed);
    }

    /// Build the opt-in emulated catalog-player song source and install it on
    /// the shared stream instead of the measured [`Engine`].
    ///
    /// The player spec comes from [`Self::emulated_player_spec`] (the generated
    /// catalog matched by song variant), so any catalog variant renders here
    /// without a per-variant branch. Imported songs use their retained raw bytes
    /// when they match the spec; authored songs serialize in memory. The render
    /// is bounded to [`EMULATED_PREVIEW_SECONDS`] at the host rate and lives
    /// only in memory; payload limits come from the selected spec.
    /// The measured engine's transport state (start position/order loop) does
    /// not apply to the pre-rendered buffer in this milestone.
    fn start_emulated_playback(&mut self, shared: Arc<Mutex<AudioShared>>) {
        let Some(spec) = self.emulated_player_spec() else {
            self.stop_playback();
            self.audio_error = Some(format!(
                "emulated preview failed: no catalog player for {}",
                self.song.target.name()
            ));
            return;
        };
        let player = match Player::from_spec(spec) {
            Ok(player) => player,
            Err(err) => {
                self.stop_playback();
                self.audio_error = Some(format!(
                    "emulated 0x{:02X} preview failed: {err}",
                    spec.variant
                ));
                return;
            }
        };
        let rendered =
            player.render_authored(&self.song, EMULATED_PREVIEW_SECONDS, self.host_rate);
        match rendered {
            Ok(samples) => {
                if let Ok(mut guard) = shared.lock() {
                    guard.release_all_auditions();
                    guard.engine = None;
                    guard.emulated = Some(EmulatedPlayback::new(samples));
                }
                self.held_keys.clear();
                self.playing = true;
                self.audio_error = None;
                self.playhead.store(PLAYHEAD_IDLE, Ordering::Relaxed);
            }
            Err(err) => {
                self.stop_playback();
                self.audio_error = Some(format!(
                    "emulated 0x{:02X} preview failed: {err}",
                    spec.variant
                ));
            }
        }
    }

    /// Copy the session mute state into a freshly built engine, so Play/Play here
    /// keep the channels the user muted (the engine is rebuilt on every start).
    fn apply_mutes(&self, engine: &mut Engine) {
        for ch in 0..self.mute.len() {
            engine.set_muted(ch, self.mute[ch]);
        }
    }

    /// Push the session mute mask into the **live** engine (a no-op while nothing
    /// is playing), so a toggle and a project reset take effect without a restart.
    fn push_mutes(&self) {
        if let Some(shared) = &self.audio {
            if let Ok(mut guard) = shared.lock() {
                if let Some(engine) = guard.engine.as_mut() {
                    self.apply_mutes(engine);
                }
            }
        }
    }

    /// Whether channel `ch` (0-based) is muted. Out-of-range channels are audible.
    pub fn is_muted(&self, ch: usize) -> bool {
        self.mute.get(ch).copied().unwrap_or(false)
    }

    /// Toggle channel `ch`'s audio mute (the pattern-header speaker button).
    ///
    /// Audio only, and immediate: while the transport plays, the live [`Engine`]
    /// inside the audio callback is reached through the shared mixer state, so no
    /// restart happens and the row clock keeps running; a note the channel is
    /// auditioning is cut at once. Nothing is written to the song, the undo stack
    /// or the `.olt`, so the exported `.bin` and its self-check stay identical.
    pub fn toggle_mute(&mut self, ch: usize) {
        if ch >= self.channel_count() {
            return; // only existing channels have a toggle
        }
        self.mute[ch] = !self.mute[ch];
        self.push_mutes();
        // A note this channel is auditioning goes quiet with it.
        self.release_preview_voices_of(ch);
        self.status = Some(format!(
            "CH{} {}",
            ch + 1,
            if self.mute[ch] { "muted" } else { "audible" }
        ));
    }

    /// Channel a previewed note belongs to, or `None` when the audition source is
    /// not channel-scoped (the lists and the three editors audition the selected
    /// instrument, which is not tied to a grid channel).
    pub fn audition_channel(&self) -> Option<usize> {
        match self.audition_source {
            AuditionSource::Pattern => Some(self.cursor_channel()),
            AuditionSource::List => None,
        }
    }

    /// Cut the audition voices held by channel `ch`'s key presses (their key-up
    /// events then find nothing to release, which is harmless).
    fn release_preview_voices_of(&mut self, ch: usize) {
        let slots: Vec<AuditionSlot> = self
            .held_keys
            .iter()
            .filter(|(_, _, _, channel)| *channel == Some(ch))
            .map(|(_, _, slot, _)| *slot)
            .collect();
        if slots.is_empty() {
            return;
        }
        if let Some(shared) = &self.audio {
            if let Ok(mut guard) = shared.lock() {
                for slot in slots {
                    match slot {
                        AuditionSlot::Preview(slot) => guard.voices.release_slot(slot),
                        AuditionSlot::Emulated(slot) => guard.release_emulated_slot(slot),
                    }
                }
            }
        }
        self.held_keys.retain(|(_, _, _, channel)| *channel != Some(ch));
    }

    /// Build the shared mixer stream once and return its state.
    ///
    /// Milestone 2 created the stream only while playing; audition needs sound
    /// with the transport stopped, so the stream is persistent and both the song
    /// engine and the preview voices live in the shared state. `None` (with
    /// [`OliTrackerApp::audio_error`] set) when the device cannot be opened.
    fn ensure_audio(&mut self) -> Option<Arc<Mutex<AudioShared>>> {
        if let Some(shared) = &self.audio {
            return Some(Arc::clone(shared));
        }

        let host = cpal::default_host();
        let Some(device) = host.default_output_device() else {
            self.audio_error = Some("no default audio output device".to_owned());
            return None;
        };
        let supported = match device.default_output_config() {
            Ok(config) => config,
            Err(err) => {
                self.audio_error = Some(format!("no default output config: {err}"));
                return None;
            }
        };

        let format = supported.sample_format();
        let config: StreamConfig = supported.config();
        let channels = (config.channels as usize).max(1);
        self.host_rate = config.sample_rate.0;

        // Preview voices run on the same measured DAC tick clock as the engine
        // (the wavetable one: 0x04's PCM loop is padded to the identical 200).
        let shared = Arc::new(Mutex::new(AudioShared {
            engine: None,
            emulated: None,
            voices: PreviewBank::with_tables(
                song_freq_table(&self.song),
                song_pcm_increments(&self.song),
            ),
            emulated_voices: std::array::from_fn(|_| None),
            host_rate: self.host_rate,
            tick_cycles: measured_tick_cycles(&self.song, false),
        }));

        let playhead = Arc::clone(&self.playhead);
        let built = match format {
            SampleFormat::F32 => {
                build_stream::<f32>(&device, &config, Arc::clone(&shared), channels, playhead)
            }
            SampleFormat::I16 => {
                build_stream::<i16>(&device, &config, Arc::clone(&shared), channels, playhead)
            }
            SampleFormat::U16 => {
                build_stream::<u16>(&device, &config, Arc::clone(&shared), channels, playhead)
            }
            other => {
                self.audio_error = Some(format!(
                    "unsupported output sample format {other:?} (f32/i16/u16 only)"
                ));
                return None;
            }
        };

        match built {
            Ok(stream) => match stream.play() {
                Ok(()) => {
                    self.stream = Some(stream);
                    self.audio = Some(Arc::clone(&shared));
                    self.audio_error = None;
                    Some(shared)
                }
                Err(err) => {
                    self.audio_error = Some(format!("cannot start audio stream: {err}"));
                    None
                }
            },
            Err(err) => {
                self.audio_error = Some(format!("cannot build audio stream: {err}"));
                None
            }
        }
    }

    /// Stop the song but keep the stream: keyboard audition keeps working while
    /// the transport is stopped. Preview voices are silenced too.
    pub fn stop_playback(&mut self) {
        if let Some(shared) = &self.audio {
            if let Ok(mut guard) = shared.lock() {
                guard.engine = None;
                guard.emulated = None;
                guard.release_all_auditions();
            }
        }
        self.held_keys.clear();
        self.playing = false;
        self.audio_error = None;
        self.playhead.store(PLAYHEAD_IDLE, Ordering::Relaxed);
    }

    // --- Audible audition (preview voices on the shared stream) ------------

    /// Resolve `ins`'s source into the exact DAC bytes the exporter writes, plus
    /// how the voice must step them. `None` when the source is missing.
    ///
    /// This is the "same resolved data as export" path: wavetables go through
    /// [`quantize_wavetable`] at the target's frame range, samples through
    /// [`resolved_sample_data`] at the target's PCM tick rate.
    fn voice_data_for(&self, ins: usize) -> Option<(Arc<[u8]>, VoiceKind)> {
        let profile = self.song.target.profile();
        match self.song.instruments.get(ins)?.source {
            InstrumentSource::Wavetable(idx) => {
                let wave = self.song.wavetables.get(idx)?;
                let quantized = quantize_wavetable(wave, &profile);
                Some((Arc::from(quantized.as_slice()), VoiceKind::Wavetable))
            }
            InstrumentSource::Sample(idx) => {
                let sample = self.song.samples.get(idx)?;
                let rate = song_pcm_rate(&self.song);
                let data = resolved_sample_data(sample, &profile, rate);
                Some((Arc::from(data.as_ref()), VoiceKind::Sample))
            }
        }
    }

    /// Start an audition voice for `note` using the current audition source and
    /// volume (the same resolver the status-bar readout uses). Returns the
    /// [`AuditionSlot`] the key started, so the matching key-up releases exactly
    /// this voice.
    ///
    /// A pattern-grid audition is target-faithful
    /// ([`resolve_audition_for_target`]): a sample instrument the target cannot
    /// export stays silent and leaves the hint in the status bar instead of
    /// opening the stream. The lists/editors stay target-unrestricted.
    ///
    /// In emulated mode a **grid** audition runs through the real catalog player
    /// ([`Self::emulated_audition_note_on`]); when that render fails the status
    /// line reports it and the note falls back to the fast preview voice, so the
    /// key press always sounds. Lists and editors keep the fast path.
    pub fn preview_note_on(&mut self, note: u8) -> Option<AuditionSlot> {
        // A muted channel auditions nothing, exactly like it plays nothing. Only a
        // channel-scoped audition is affected: the lists/editors preview the
        // selected instrument, which is not tied to a grid channel.
        if let Some(ch) = self.audition_channel().filter(|&ch| self.is_muted(ch)) {
            self.status = Some(format!("CH{} is muted — nothing to audition", ch + 1));
            return None;
        }
        match self.audition_resolution()? {
            AuditionResolution::Play { instrument, volume } => {
                if self.grid_uses_emulated_audition() {
                    if let Some(slot) = self.emulated_audition_note_on(note, instrument, volume) {
                        return Some(AuditionSlot::Emulated(slot));
                    }
                    // The render failed (status already set): fall through to the
                    // fast preview voice so the key press is not silent.
                }
                let (data, kind) = self.voice_data_for(instrument)?;
                self.trigger_preview(data, kind, note, volume, 0)
                    .map(AuditionSlot::Preview)
            }
            AuditionResolution::Silent { reason } => {
                self.status = Some(reason);
                None
            }
        }
    }

    /// Whether a grid audition must go through the catalog 6809 player.
    ///
    /// Only the **pattern grid** (`AuditionSource::Pattern`) in the emulated
    /// engine mode does: the grid audition is the note the user is editing for
    /// the current target, so it should sound like the real player's output,
    /// including the target's channel rules and (on 0x06) the per-tick effects.
    /// The right-hand lists/editors audition the selected instrument while
    /// browsing, so they keep the fast target-unrestricted [`PreviewBank`] path.
    pub fn grid_uses_emulated_audition(&self) -> bool {
        self.audition_source == AuditionSource::Pattern
            && self.effective_engine_mode() == EngineMode::Emulated
    }

    /// Column-0 effect of the cell under the pattern cursor, filtered to what
    /// the target plays and to what is safe inside a one-order audition pattern
    /// ([`audition_effect`]: no `0x0D` break, no `0xF0` BPM).
    fn cursor_audition_effect(&self) -> Option<Effect> {
        let ch = self.cursor_channel();
        let pat = self.pattern_of(ch)?;
        let row = self
            .song
            .patterns
            .get(ch)?
            .get(pat)?
            .rows
            .get(self.cursor.row)?;
        audition_effect(&self.song, row.primary_effect())
    }

    /// Render the auditioned grid cell with the real catalog 6809 player and play
    /// the bounded buffer (decision 21 addendum).
    ///
    /// The throwaway one-note [`Song`] comes from [`audition_song`]: the real
    /// song's target, tempo and assets verbatim, one order, one sparse pattern
    /// holding the cursor cell's channel/note/instrument/volume and its filtered
    /// column-0 effect. It is rendered at the stream's host rate
    /// ([`Self::ensure_audio`] opens the device first so the rate is known) for
    /// [`EMULATED_AUDITION_SECONDS`], and the key-up drops the buffer: the render
    /// is synchronous, so a key press costs ≈ 0.15 s of debug-build CPU and
    /// nothing while the key is held.
    ///
    /// Returns the emulated voice slot, or `None` when the render failed — the
    /// status line carries the reason and the caller falls back to the fast
    /// [`PreviewBank`] voice.
    fn emulated_audition_note_on(
        &mut self,
        note: u8,
        instrument: usize,
        volume: u8,
    ) -> Option<usize> {
        let spec = self.emulated_player_spec()?;
        let instrument = u8::try_from(instrument).ok()?;
        let cell = AuditionCell {
            channel: self.cursor_channel(),
            row: 0,
            note: Some(note),
            instrument: Some(instrument),
            volume: Some(volume.min(15)),
            effect: self.cursor_audition_effect(),
        };
        let mini = audition_song(&self.song, &[cell]);
        let shared = self.ensure_audio()?;
        let rendered = match Player::from_spec(spec) {
            Ok(player) => player.render_authored(&mini, EMULATED_AUDITION_SECONDS, self.host_rate),
            Err(err) => Err(err),
        };
        match rendered {
            Ok(samples) => {
                let mut guard = shared.lock().ok()?;
                Some(guard.trigger_emulated_audition(EmulatedPlayback::new(samples), note))
            }
            Err(err) => {
                // The emulator is the audition source in this mode, so a failed
                // render is reported and the fast voice stands in for it.
                self.status = Some(format!(
                    "emulated 0x{:02X} audition failed ({err}) — using the fast preview",
                    spec.variant
                ));
                None
            }
        }
    }

    /// Audition the **selected** instrument (instrument editor "Play note"),
    /// gated to ~0.5 s of DAC ticks so it stops by itself: a button click has no
    /// matching key-up event.
    pub fn preview_play_note(&mut self, note: u8) {
        let ins = self.selection.instrument;
        let Some(volume) = self.song.instruments.get(ins).map(|i| i.volume.min(15)) else {
            return;
        };
        let Some((data, kind)) = self.voice_data_for(ins) else {
            return;
        };
        let tick = measured_tick_cycles(&self.song, false);
        let ticks = (500_000.0 / tick).max(1.0) as u32;
        let _ = self.trigger_preview(data, kind, note, volume, ticks);
    }

    // --- Sample editing (sample editor, step 8f) ---------------------------

    /// DAC PCM rate the selected sample's resolved bytes are stepped at for the
    /// current target (the same rate the exporter quantizes with).
    pub fn sample_target_rate(&self) -> u32 {
        song_pcm_rate(&self.song)
    }

    /// The selected sample's editable source samples, converting a legacy sample
    /// (`source == None`) first. Returns `None` when nothing is selected.
    ///
    /// The conversion is exact ([`dequantize_levels`] is the inverse of
    /// `quantize_sample` at the same rate), so merely opening/editing a legacy
    /// sample never changes the exported bytes.
    fn sample_source_samples(&self) -> Option<(Vec<i16>, u32)> {
        let sample = self.song.samples.get(self.selection.sample)?;
        let level_max = self.song.target.profile().per_channel_max;
        Some(match &sample.source {
            Some(src) => (src.samples.clone(), src.rate_hz),
            None => (
                dequantize_levels(&sample.data, level_max),
                self.sample_target_rate(),
            ),
        })
    }

    /// Apply `op` to the selection (or the whole sample) of the selected sample.
    ///
    /// Works on the source resolution, pushes **one** undo snapshot, refreshes the
    /// derived DAC cache and keeps the loop start inside the sample. Returns
    /// whether anything changed (a no-op edit is not an undo step).
    pub fn apply_sample_op(&mut self, op: SampleOp) -> bool {
        let Some((src, rate_hz)) = self.sample_source_samples() else {
            return false;
        };
        let range = sample_edit::target_range(self.sample_sel, src.len());
        let mut out = src.clone();
        match op {
            SampleOp::Trim => out = sample_edit::trim(&src, range.clone()),
            SampleOp::Cut => out = sample_edit::cut(&src, range.clone()),
            SampleOp::Reverse => sample_edit::reverse(&mut out, range.clone()),
            SampleOp::Normalize => sample_edit::normalize(&mut out, range.clone()),
            SampleOp::Gain(percent) => sample_edit::gain(&mut out, range.clone(), percent),
            SampleOp::RemoveDc => sample_edit::remove_dc(&mut out, range.clone()),
            SampleOp::FadeIn => sample_edit::fade_in(&mut out, range.clone()),
            SampleOp::FadeOut => sample_edit::fade_out(&mut out, range.clone()),
            SampleOp::Silence => sample_edit::silence(&mut out, range.clone()),
        }
        if out == src {
            return false;
        }

        let profile = self.song.target.profile();
        let rate = self.sample_target_rate();
        let i = self.selection.sample;
        self.push_undo();
        let sample = &mut self.song.samples[i];
        sample.source = Some(SourcePcm {
            rate_hz,
            samples: out,
        });
        sample.refresh_cache(&profile, rate);
        // A resized sample invalidates the indices; an in-place edit keeps them.
        if op.resizes() {
            self.sample_sel = None;
            self.sample_view_start = 0;
        }
        let scope = if range.len() == src.len() {
            "whole sample".to_owned()
        } else {
            format!("{}..{}", range.start, range.end)
        };
        self.status = Some(format!("Sample {i:02X}: {} ({scope})", op.label()));
        true
    }

    /// Set (or clear) the selected sample's forward loop start, clamped to the
    /// resolved length. One undo snapshot; returns whether it changed.
    pub fn set_sample_loop_start(&mut self, start: Option<u16>) -> bool {
        let i = self.selection.sample;
        let Some(sample) = self.song.samples.get(i) else {
            return false;
        };
        let len = sample.data.len();
        let clamped = start.filter(|s| len >= 2 && (*s as usize) < len);
        if sample.loop_start == clamped {
            return false;
        }
        self.push_undo();
        self.song.samples[i].loop_start = clamped;
        self.status = Some(match clamped {
            Some(v) => format!("Sample {i:02X} loop start {v}"),
            None => format!("Sample {i:02X} one-shot"),
        });
        true
    }

    /// Audition the selected **sample** (sample editor "Play note").
    ///
    /// Reuses the shared preview voices and plays the exact resolved bytes of the
    /// current target, gated to ~0.5 s (a click has no key-up). The volume comes
    /// from the first instrument pointing at this sample, so the audition matches
    /// what the song would play; without such an instrument it plays at full
    /// volume.
    pub fn preview_sample_play_note(&mut self, note: u8) {
        let i = self.selection.sample;
        let Some(sample) = self.song.samples.get(i) else {
            return;
        };
        let profile = self.song.target.profile();
        let data = resolved_sample_data(sample, &profile, self.sample_target_rate());
        if data.is_empty() {
            self.status = Some(format!("Sample {i:02X} is empty (nothing to play)"));
            return;
        }
        let volume = self
            .song
            .instruments
            .iter()
            .find(|ins| ins.source == InstrumentSource::Sample(i))
            .map(|ins| ins.volume.min(15))
            .unwrap_or(15);
        let tick = measured_tick_cycles(&self.song, false);
        let ticks = (500_000.0 / tick).max(1.0) as u32;
        let _ = self.trigger_preview(
            Arc::from(data.as_ref()),
            VoiceKind::Sample,
            note,
            volume,
            ticks,
        );
    }

    /// Open the stream if needed and start one preview voice.
    fn trigger_preview(
        &mut self,
        data: Arc<[u8]>,
        kind: VoiceKind,
        note: u8,
        volume: u8,
        ticks: u32,
    ) -> Option<usize> {
        let shared = self.ensure_audio()?;
        let table = song_freq_table(&self.song);
        let increments = song_pcm_increments(&self.song);
        // Keep the preview tick clock in step with the export target (its DAC
        // clock is per variant and can change at runtime).
        let tick = measured_tick_cycles(&self.song, false);
        let mut guard = shared.lock().ok()?;
        guard.tick_cycles = tick;
        guard.voices.set_freq_table(table);
        guard.voices.set_pcm_increments(increments);
        guard.voices.trigger_gated(data, kind, note, volume, ticks)
    }

    /// Release the voice started by a key-up.
    ///
    /// Either kind of [`AuditionSlot`] is released in its own bank; the slot is
    /// the one the key press returned, so a key-up always cuts exactly the voice
    /// it started.
    pub fn preview_note_off(&mut self, slot: AuditionSlot, note: u8) {
        if let Some(shared) = &self.audio {
            if let Ok(mut guard) = shared.lock() {
                match slot {
                    AuditionSlot::Preview(slot) => guard.voices.release_slot_if(slot, note),
                    AuditionSlot::Emulated(slot) => guard.release_emulated_slot_if(slot, note),
                }
            }
        }
    }

    /// Silence every audition voice (fast preview bank and emulated renders) and
    /// forget the held keys.
    pub fn silence_preview(&mut self) {
        if let Some(shared) = &self.audio {
            if let Ok(mut guard) = shared.lock() {
                guard.release_all_auditions();
            }
        }
        self.held_keys.clear();
    }

    /// Whether a note key may start a preview voice right now.
    ///
    /// Note keys only audition where they would also write a note: **outside the
    /// pattern grid** (the lists, the instrument/wavetable/sample editors, Orders
    /// and a hidden pattern window keep auditioning exactly as before) and
    /// **inside it only on the note column**. The **keyboard owner** decides, not
    /// the audition source: `audition_source` only picks *which* instrument /
    /// volume sounds (`List` = the selected list item, `Pattern` = the cursor
    /// cell), while `windows::pattern::handle_input` edits the grid whenever the
    /// grid has focus — so with a list/editor audition source the grid still
    /// takes the key, and a hex column must stay silent. On a hex column `C`,
    /// `D`, `E`, `B`, `2`, `3`, `5`, `6`, `7` are hex digits: they must enter the
    /// digit and stay silent (and with EDIT OFF they do nothing at all). The
    /// decision itself lives in the pure
    /// [`crate::windows::pattern::key_target`].
    fn key_auditions(&self, key: egui::Key) -> bool {
        let pattern_owns_keys = self.focus == EditFocus::Pattern && self.windows.pattern;
        if !pattern_owns_keys {
            return true;
        }
        crate::windows::pattern::key_target(
            self.field_kind(self.cursor_local()),
            key,
            self.edit_mode,
        ) == crate::windows::pattern::KeyTarget::Note
    }

    /// Start/release preview voices for note-key down/up events.
    ///
    /// Works with EDIT OFF (keys play but never write) and EDIT ON (keys play
    /// *and* the pattern editor writes them), in any window, but never while a
    /// text field, the file browser or a modal dialog (yes/no confirmation, "save
    /// changes?") holds the keyboard. Key repeats are ignored, and the
    /// events are **not** consumed, so pattern note entry still sees them. Keys the
    /// pattern grid would route to hex entry never audition
    /// ([`Self::key_auditions`]); a key-up always releases its voice, whatever the
    /// cursor column did in between.
    fn handle_audition_keys(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input()
            || self.browser.is_some()
            || self.confirm.is_some()
            || self.save_changes.is_some()
        {
            return;
        }
        // A lost window focus swallows the key-ups: stop whatever is still held
        // instead of leaving a note droning.
        if !ctx.input(|input| input.focused) {
            if !self.held_keys.is_empty() {
                self.silence_preview();
            }
            return;
        }
        // Snapshot this frame's note-key events first: a `ctx.input` closure may
        // not borrow `self`.
        let mut pressed: Vec<egui::Key> = Vec::new();
        let mut released: Vec<egui::Key> = Vec::new();
        ctx.input(|input| {
            for event in &input.events {
                if let egui::Event::Key {
                    key,
                    pressed: down,
                    repeat,
                    ..
                } = event
                {
                    if crate::windows::note_semitone(*key).is_none() {
                        continue;
                    }
                    if *down {
                        // Repeats are auto-repeat, not a new note.
                        if !*repeat {
                            pressed.push(*key);
                        }
                    } else {
                        released.push(*key);
                    }
                }
            }
        });

        for key in pressed {
            if !self.key_auditions(key) {
                continue; // hex column: the key is a digit, not a note
            }
            if self.held_keys.iter().any(|(held, _, _, _)| *held == key) {
                continue; // already sounding
            }
            let Some(semitone) = crate::windows::note_semitone(key) else {
                continue;
            };
            let Some(note) = self.note_for_semitone(semitone) else {
                continue;
            };
            if let Some(slot) = self.preview_note_on(note) {
                self.held_keys.push((key, note, slot, self.audition_channel()));
            }
        }
        for key in released {
            if let Some(pos) = self.held_keys.iter().position(|(held, _, _, _)| *held == key) {
                let (_, note, slot, _) = self.held_keys.remove(pos);
                self.preview_note_off(slot, note);
            }
        }
    }

    // --- Audition source (status-bar readout + keyboard notes) -------------

    /// The pattern cursor (order/channel/row) used to resolve the audition source.
    pub fn audition_cursor(&self) -> AuditionCursor {
        AuditionCursor {
            order: self.current_order,
            channel: self.cursor_channel(),
            row: self.cursor.row,
        }
    }

    /// Target-aware audition resolution for the current source and cursor
    /// ([`resolve_audition_for_target`]).
    pub fn audition_resolution(&self) -> Option<AuditionResolution> {
        resolve_audition_for_target(
            self.audition_source,
            self.audition_cursor(),
            &self.song,
            self.selection.instrument,
        )
    }

    /// Resolved audition `(instrument index, volume)`, or `None` when nothing
    /// resolves or the pattern-grid audition is silent for this target.
    ///
    /// The status-bar readout goes through [`Self::audition_resolution`] directly;
    /// this convenience form is the test-facing view of the same resolution, so it
    /// is unused in a plain build.
    #[allow(dead_code)]
    pub fn current_audition(&self) -> Option<(usize, u8)> {
        match self.audition_resolution()? {
            AuditionResolution::Play { instrument, volume } => Some((instrument, volume)),
            AuditionResolution::Silent { .. } => None,
        }
    }

    /// Status-bar label for the current audition source, e.g.
    /// `Audition: 02 Bass (pattern CH1)` or `Audition: 02 Bass (list)`.
    ///
    /// A pattern-grid audition the target cannot export shows the reason
    /// instead (`Audition: silent — ...`).
    pub fn audition_status(&self) -> String {
        let panel = match self.audition_source {
            AuditionSource::Pattern => format!("pattern CH{}", self.cursor_channel() + 1),
            AuditionSource::List => "list".to_owned(),
        };
        match self.audition_resolution() {
            Some(AuditionResolution::Play { instrument, .. }) => {
                let name = self
                    .song
                    .instruments
                    .get(instrument)
                    .map(|i| i.name.as_str())
                    .unwrap_or("(missing)");
                format!("Audition: {instrument:02X} {name} ({panel})")
            }
            Some(AuditionResolution::Silent { reason }) => {
                format!("Audition: silent — {reason}")
            }
            None => "Audition: (none)".to_owned(),
        }
    }
}


/// Decide whether Tab belongs to the pattern editor (write `OFF` and suppress
/// egui focus navigation) rather than the normal egui focus traversal. True only
/// in edit mode with the pattern owning the keyboard and no text field or dialog
/// capturing input. With edit mode off — or a text field / dialog focused — Tab
/// keeps its normal egui focus-navigation behaviour (`Shift+Tab` included).
pub fn pattern_captures_tab(
    edit_mode: bool,
    pattern_active: bool,
    text_field_focused: bool,
    dialog_open: bool,
) -> bool {
    edit_mode && pattern_active && !text_field_focused && !dialog_open
}

/// Whether a focused field should release keyboard focus this frame. True only when
/// the field currently holds focus and the user pressed Enter or Escape — the gate
/// used by [`crate::windows::blur_on_enter_esc`] so tracker shortcuts resume right
/// after finishing BPM, pattern-length or any other field.
pub fn should_blur_on_key(focused: bool, enter: bool, escape: bool) -> bool {
    focused && (enter || escape)
}

/// Index `i + delta` when it stays within `0..len`, else `None`. Pure helper for
/// the move-up/down list operations.
fn step_index(i: usize, delta: isize, len: usize) -> Option<usize> {
    let target = i as isize + delta;
    if len == 0 || target < 0 || target as usize >= len {
        None
    } else {
        Some(target as usize)
    }
}

/// Cancel egui's pending Tab focus move for the current frame.
///
/// egui 0.27 resolves the Tab focus direction in `begin_pass` (before `update`
/// runs) and applies it while widgets are laid out, so `consume_key` inside
/// `update` is too late — the focus has already moved. Instead we draw one
/// throwaway focusable widget *first* (via an `Area`, so it is laid out before any
/// real widget): it absorbs the pending "focus next/previous" move, then we
/// surrender the focus again. The net effect is that no widget keeps egui focus,
/// `ctx.wants_keyboard_input()` stays `false` (it is `focused().is_some()`), and
/// the Tab key event is left in the input for [`crate::windows::pattern`] to
/// consume and write `OFF`.
fn absorb_tab_focus(ctx: &egui::Context) {
    let sink = egui::Id::new("olitracker.tab_absorb");
    egui::Area::new(egui::Id::new("olitracker.tab_absorb_area"))
        .fixed_pos(egui::Pos2::ZERO)
        .show(ctx, |ui| {
            let (_, rect) = ui.allocate_space(egui::vec2(1.0, 1.0));
            ui.interact(rect, sink, egui::Sense::focusable_noninteractive());
            ctx.memory_mut(|m| {
                if let Some(focused) = m.focused() {
                    m.surrender_focus(focused);
                }
            });
        });
}

/// One full frame, in the order eframe drives it.
///
/// Split out of [`eframe::App::update`] so tests can run a **real** frame (key
/// handling, then every panel in layout order) without an `eframe::Frame`, which
/// `eframe` does not let other crates construct. `update` only forwards here.
impl OliTrackerApp {
    /// Handle one frame: global keys first, then the menu, the panels, the editors
    /// and finally the pattern window (which is where `handle_input` runs).
    pub(crate) fn frame(&mut self, ctx: &egui::Context) {
        // Keep redrawing while the song is playing: egui otherwise repaints only
        // on input, which makes the playhead highlight jump. The audio stream
        // itself is persistent (keyboard audition needs it while stopped), so
        // request repaints from `playing`, not from the stream, and an idle app
        // stays cheap.
        if self.playing {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }

        // Note keys audition (polyphonic, EDIT ON or OFF) before the windows run:
        // the pattern editor consumes the same events afterwards to write them.
        self.handle_audition_keys(ctx);

        // Keep Tab for the pattern editor while editing: it writes OFF (handled in
        // windows::pattern::handle_input) instead of moving egui keyboard focus.
        // `pattern_captures_tab` gates on edit mode + the pattern owning the
        // keyboard; `absorb_tab_focus` cancels egui's already-decided Tab focus
        // move so no widget steals focus and wants_keyboard_input() stays false,
        // while leaving the Tab event for handle_input to consume. Only acted on
        // the frames a Tab is actually pressed (cheap, no per-frame Area).
        if pattern_captures_tab(
            self.edit_mode,
            self.focus == EditFocus::Pattern && self.windows.pattern,
            ctx.wants_keyboard_input(),
            self.browser.is_some(),
        ) && ctx.input(|i| i.key_pressed(egui::Key::Tab))
        {
            absorb_tab_focus(ctx);
        }

        // Global undo/redo (Ctrl+Z / Ctrl+Y, Ctrl+Shift+Z). Skipped while a text
        // field (the path dialog) has focus so typing is never hijacked.
        if !ctx.wants_keyboard_input() {
            let redo = ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Z)
                    || i.consume_key(egui::Modifiers::COMMAND, egui::Key::Y)
            });
            let undo = ctx
                .input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z));
            if redo {
                self.redo_edit();
            } else if undo {
                self.undo_edit();
            }
        }

        // Transport keys, skipped while a text field has focus or a dialog is
        // open (the file browser, the "save changes?" modal and the yes/no
        // confirmation all own the keyboard, so Enter answers the dialog and
        // never starts playback behind it). Enter is a TOGGLE: when stopped it
        // runs the action chosen in the transport bar's radio group
        // (`enter_play_mode`: Play / Play here / Play order, default Play here),
        // and when playing it stops (same as Stop). It is consumed so it does
        // not also click a keyboard-focused button. Esc is intentionally left
        // unassigned.
        if !ctx.wants_keyboard_input()
            && self.browser.is_none()
            && self.save_changes.is_none()
            && self.confirm.is_none()
        {
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
                if self.playing {
                    self.stop_playback();
                } else {
                    self.play_enter_mode();
                }
            }
            // Space toggles Edit mode. Consumed so it never activates a focused
            // button; the pattern toolbar shows EDIT ON / OFF with a colour change.
            if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Space)) {
                self.edit_mode = !self.edit_mode;
            }

            // Block clipboard: Ctrl+C/X/V arrive as Event::Copy/Cut/Paste in
            // egui 0.27 (not key events). They perform the same actions as the
            // toolbar and Edit menu. Copy/Cut publish the block as text on the
            // OS clipboard at the end of the frame (`os_clipboard`), which is
            // what lets egui-winit turn the next Ctrl+V into `Event::Paste`;
            // the pasted text is parsed back into a block here (so a block
            // copied in another instance or pasted from a text editor works
            // too), and falls back to the in-app clipboard for anything that is
            // not a hex block. Skipped when a text field has focus (guarded by
            // wants_keyboard_input above) or a dialog is open, so text
            // copy/paste is never hijacked.
            let (copy, cut, paste) = ctx.input_mut(|i| {
                let mut copy = false;
                let mut cut = false;
                let mut paste: Option<String> = None;
                i.events.retain(|e| match e {
                    egui::Event::Copy => {
                        copy = true;
                        false
                    }
                    egui::Event::Cut => {
                        cut = true;
                        false
                    }
                    egui::Event::Paste(text) => {
                        paste.get_or_insert_with(|| text.clone());
                        false
                    }
                    _ => true,
                });
                (copy, cut, paste)
            });
            if copy {
                self.focus = EditFocus::Pattern;
                self.copy_selection();
            }
            if cut {
                self.focus = EditFocus::Pattern;
                self.cut_selection();
            }
            if let Some(text) = paste {
                if let Some(block) = parse_clipboard_text(&text) {
                    self.clipboard = block;
                }
                self.focus = EditFocus::Pattern;
                self.paste_clipboard();
            }
        }

        // Menu bar (always visible).
        egui::TopBottomPanel::top("menu_bar").show(ctx, |ui| {
            windows::menu::menu_bar(self, ui);
        });

        // Transport bar (the "speed" window); keeps milestone-2 behaviour.
        if self.windows.speed {
            egui::TopBottomPanel::top("transport").show(ctx, |ui| {
                windows::speed::transport(self, ui);
            });
        }

        // Status line.
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal(|ui| {
                let text = self.status.as_deref().unwrap_or("ready");
                ui.label(egui::RichText::new(text).weak());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(self.audition_status()).small().weak())
                        .on_hover_text(
                            "Instrument a previewed note would use (follows the last-clicked panel).",
                        );
                });
            });
        });

        // Left column: Orders (top, min 8 rows) above the tabbed Instruments /
        // Wavetables / Samples lists (bottom, min 8 rows). The separator between
        // them is the draggable split of the nested panel (step 8g).
        if self.windows.left {
            egui::SidePanel::left("left_panel")
                .resizable(true)
                .default_width(230.0)
                .width_range(180.0..=460.0)
                .show(ctx, |ui| windows::columns::left(self, ui));
        }

        // Right column: one tabbed editor panel (instrument / wavetable / sample).
        if self.windows.editors {
            egui::SidePanel::right("right_panel")
                .resizable(true)
                .default_width(340.0)
                .width_range(300.0..=720.0)
                .show(ctx, |ui| windows::columns::right(self, ui));
        }

        // Central: pattern editor (stub grid). Always render a central panel; the
        // grid itself is gated by visibility.
        egui::CentralPanel::default().show(ctx, |ui| {
            if self.windows.pattern {
                windows::pattern::show(self, ui);
            } else {
                ui.weak("Pattern window hidden — enable it from the View menu.");
            }
        });

        // Overlay windows.
        windows::export_popup::show(self, ctx);
        windows::menu::about(self, ctx);
        windows::menu::import_report(self, ctx);
        self.browser_ui(ctx);
        self.confirm_ui(ctx);
        self.save_changes_ui(ctx);

        // Window close (X button, Alt+F4) is treated like File → Quit: a dirty
        // song gets the "save changes?" modal first and the close is cancelled
        // with `CancelClose` until the user answers. While the modal is open,
        // or while a Save As opened by the modal is still in flight, a close
        // request is neither cancelled nor acted on again.
        if self.save_changes.is_none()
            && self.save_for_pending.is_none()
            && ctx.input(|i| i.viewport().close_requested())
        {
            if self.dirty {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.request_discard(BlockedDiscard::Quit);
            } else {
                self.quit_requested = true;
            }
        }

        // File → Quit (and the `Quit` answered in the "save changes?" modal).
        if self.quit_requested {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        // Keep the window title in sync with the dirty flag: a dirty song gets
        // " *" appended to the title.
        let title = if self.dirty {
            "olitracker *"
        } else {
            "olitracker"
        };
        if self.viewport_title.as_deref() != Some(title) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.to_owned()));
            self.viewport_title = Some(title.to_owned());
        }

        // Publish any block copied/cut this frame on the OS clipboard.
        // egui-winit writes `platform_output.copied_text` to the OS clipboard
        // after the frame and only turns Ctrl+V into `Event::Paste` when that
        // clipboard is non-empty, so the Copy/Cut of the menu, the pattern
        // toolbar and the keyboard all have to keep it filled for Ctrl+V to
        // work at all.
        if let Some(text) = self.os_clipboard.take() {
            ctx.copy_text(text);
        }
    }
}

impl eframe::App for OliTrackerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frame(ctx);
    }
}

/// Audible placeholder song (C major arpeggio on ch0, bass drone on ch1) so the
/// Play button produces sound before the pattern editor exists. The instrument
/// is the square wavetable created by [`Song::new`]; this mirrors the headless
/// demo fixture in `core/tests/render_and_export.rs`. This is the startup song,
/// unchanged from milestone 2 (File → New gives a blank [`Song::new`] instead).
fn preview_song() -> Song {
    let mut song = Song::new(Target::Th3V03);
    song.name = "preview".into();
    song.pattern_length = 16;
    song.patterns = vec![
        vec![Pattern::new(16)],
        vec![Pattern::new(16)],
        vec![Pattern::new(16)],
    ];

    for (i, note) in [36u8, 40, 43, 48].iter().enumerate() {
        let row = &mut song.patterns[0][0].rows[i * 4];
        row.note = Some(*note);
        row.instrument = Some(0);
        row.volume = Some(15);
    }

    let bass = &mut song.patterns[1][0].rows[0];
    bass.note = Some(24);
    bass.instrument = Some(0);

    song
}

/// Startup status line for the discovered default wavetables: silent when the
/// folder is missing/empty (the normal square-only case), a count when tables
/// loaded, and the first skipped file when the loader reported warnings.
fn startup_status(tables: &[Wavetable], warnings: &[String]) -> Option<String> {
    if warnings.is_empty() {
        return (!tables.is_empty())
            .then(|| format!("Loaded {} default wavetable(s)", tables.len()));
    }
    let more = if warnings.len() > 1 {
        format!(" (+{} more)", warnings.len() - 1)
    } else {
        String::new()
    };
    Some(format!(
        "Default wavetables: loaded {}, skipped {}: {}{more}",
        tables.len(),
        warnings.len(),
        warnings[0]
    ))
}

/// Turn a song name into a safe file stem for default export filenames.
fn sanitize_stem(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.trim_matches('_').is_empty() {
        "song".to_owned()
    } else {
        cleaned
    }
}

/// Atomically write `song` to `path`: serialize to `.olt` text, write a temp file
/// in the same directory, then rename it over the destination.
fn atomic_save(song: &Song, path: &Path) -> std::io::Result<()> {
    let text = save::save_to_string(song);
    atomic_write_bytes(path, text.as_bytes())
}

/// Atomically write arbitrary bytes to `path`: write a temp file in the same
/// directory, then rename it over the destination (shared by Save and Export).
fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "song.olt".to_owned());
    let tmp = dir.join(format!(".{file_name}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

// The output stream itself lives in [`crate::audio`]: it is shared by the song
// engine and the keyboard-audition voices (see `OliTrackerApp::ensure_audio`).

#[cfg(test)]
mod tests {
    use super::*;
    use olitracker_core::player_catalog::PLAYER_SPECS;

    /// A fresh, blank song (no preview notes) with the cursor at row 0, field 0.
    fn blank() -> OliTrackerApp {
        let mut app = OliTrackerApp::default();
        app.song = Song::new(Target::Th3V03);
        app.default_wavetables.clear();
        app.default_wavetable_warnings.clear();
        app.pattern_len_edit = app.song.pattern_length as u32;
        app.current_order = 0;
        app.cursor = PatternCursor::default();
        app
    }

    #[test]
    fn song_freq_table_prefers_imported_assets_over_canonical() {
        let mut freq = [0u16; 97];
        for (i, slot) in freq.iter_mut().enumerate().take(96) {
            *slot = 0x0200 + (i as u16) * 3;
        }
        let mut song = Song::new(Target::Th3V06);
        song.th3_v06 = Some(olitracker_core::song::Th3V06Assets {
            freq,
            pcm_increments: [0u32; 97],
            volume_rows: Vec::new(),
            patterns: [Vec::new(), Vec::new(), Vec::new()],
            play_lengths: vec![1],
            tempo: vec![(0, 60)],
        });
        assert_eq!(
            song_freq_table(&song),
            freq,
            "imported file table must win so previews never switch pitch"
        );
        song.th3_v06 = None;
        assert_eq!(
            song_freq_table(&song),
            olitracker_core::engine::freq_table(Target::Th3V06),
            "an authored song falls back to the canonical table"
        );
    }

    fn note_at(app: &OliTrackerApp, row: usize) -> Option<u8> {
        let pat = app.pattern_of(0).unwrap();
        app.song.row(0, pat, row).unwrap().note
    }

    /// Populate one channel row with every sub-column value.
    fn set_row(
        app: &mut OliTrackerApp,
        ch: usize,
        row: usize,
        note: Option<u8>,
        instrument: Option<u8>,
        volume: Option<u8>,
        effect: Option<(u8, u8)>,
    ) {
        let pat = app.pattern_of(ch).unwrap();
        let cell = app.song.row_mut(ch, pat, row).unwrap();
        cell.note = note;
        cell.instrument = instrument;
        cell.volume = volume;
        cell.set_effect(
            0,
            effect.map(|(kind, param)| olitracker_core::song::Effect { kind, param }),
        );
    }

    #[test]
    fn enter_note_and_undo_redo() {
        let mut app = blank();
        app.cursor = PatternCursor { row: 1, field: 0 };
        app.enter_note(50);
        assert_eq!(note_at(&app, 1), Some(50));
        app.undo_edit();
        assert_eq!(note_at(&app, 1), None);
        app.redo_edit();
        assert_eq!(note_at(&app, 1), Some(50));
    }

    #[test]
    fn enter_off_writes_pause() {
        let mut app = blank();
        app.enter_off();
        assert_eq!(note_at(&app, 0), Some(NOTE_PAUSE));
    }

    #[test]
    fn off_entry_writes_pause_only_and_advances_one_row() {
        // `try_enter_off` (Tab): the OFF goes into the note column of the cursor
        // row and the cursor steps down one row, like note entry. Instrument and
        // volume are never stamped.
        let mut app = blank();
        app.selection.instrument = 0;
        app.cursor = PatternCursor { row: 2, field: 0 };
        app.try_enter_off();
        let pat = app.pattern_of(0).unwrap();
        let cell = app.song.row(0, pat, 2).unwrap();
        assert_eq!(cell.note, Some(NOTE_PAUSE));
        assert_eq!(cell.instrument, None, "no instrument is stamped on OFF");
        assert_eq!(cell.volume, None, "no volume is stamped on OFF");
        assert_eq!(
            app.cursor,
            PatternCursor { row: 3, field: 0 },
            "the OFF entry steps down one row, keeping the channel and column"
        );

        // From a hex sub-column the OFF still lands in the note column and the
        // cursor keeps that sub-column while stepping down.
        app.cursor = PatternCursor { row: 4, field: 2 };
        app.try_enter_off();
        assert_eq!(note_at(&app, 4), Some(NOTE_PAUSE));
        assert_eq!(app.song.row(0, pat, 4).unwrap().volume, None);
        assert_eq!(app.cursor, PatternCursor { row: 5, field: 2 });
    }

    #[test]
    fn off_entry_advances_one_row_and_collapses_the_selection() {
        let mut app = blank();
        // A block selection anchored two rows up, cursor on row 2's note column.
        app.anchor = Some(cell(0, 0));
        app.cursor = cell(2, 0);
        app.try_enter_off();
        let pat = app.pattern_of(0).unwrap();
        assert_eq!(app.song.row(0, pat, 2).unwrap().note, Some(NOTE_PAUSE));
        assert_eq!(app.cursor, PatternCursor { row: 3, field: 0 });
        assert_eq!(app.anchor, None, "the block selection collapses");
    }

    #[test]
    fn off_entry_clamps_the_advance_at_the_last_row() {
        let mut app = blank();
        let last = app.song.pattern_length - 1;
        app.cursor = PatternCursor { row: last, field: 0 };
        app.try_enter_off();
        assert_eq!(note_at(&app, last), Some(NOTE_PAUSE), "the OFF is still written");
        assert_eq!(app.cursor.row, last, "the cursor stays on the last row");
        assert_eq!(app.cursor.field, 0, "the column is unchanged");
    }

    #[test]
    fn edit_off_tab_neither_writes_nor_moves() {
        let mut app = blank();
        app.edit_mode = false;
        app.cursor = PatternCursor { row: 2, field: 0 };
        app.try_enter_off();
        assert_eq!(note_at(&app, 2), None, "no OFF written with EDIT OFF");
        assert_eq!(
            app.cursor,
            PatternCursor { row: 2, field: 0 },
            "and no cursor advance either"
        );
        assert!(!app.undo.can_undo(), "no undo snapshot pushed when OFF");
    }

    #[test]
    fn edit_step_defaults_to_one_and_clamps() {
        // `edit_step` is session state: one row by default, settable over
        // `0..=255` (no widget yet — `set_edit_step` is the entry point), and it
        // never lives in the song.
        let mut app = blank();
        assert_eq!(app.edit_step, 1, "default advance is one row");
        app.set_edit_step(4);
        assert_eq!(app.edit_step, 4);
        app.set_edit_step(0);
        assert_eq!(app.edit_step, 0, "0 = stay on the row");
        app.set_edit_step(1000);
        assert_eq!(app.edit_step, u8::MAX, "clamped to 0..=255");
    }

    #[test]
    fn zero_edit_step_writes_and_stays_on_the_row() {
        let mut app = blank();
        app.set_edit_step(0);
        app.selection.instrument = 0;
        // A block selection anchored two rows up still collapses.
        app.anchor = Some(cell(0, 0));
        app.cursor = cell(2, 0);
        app.try_enter_note(0); // Z at octave 3 = C-3 (36)
        assert_eq!(note_at(&app, 2), Some(36), "the note is still written");
        assert_eq!(
            app.cursor,
            PatternCursor { row: 2, field: 0 },
            "edit_step 0 keeps the cursor on the row"
        );
        assert_eq!(app.anchor, None, "the block selection collapses anyway");

        app.anchor = Some(cell(0, 0));
        app.try_enter_off();
        assert_eq!(note_at(&app, 2), Some(NOTE_PAUSE), "the OFF is written");
        assert_eq!(
            app.cursor,
            PatternCursor { row: 2, field: 0 },
            "OFF obeys edit_step 0 as well"
        );
        assert_eq!(app.anchor, None, "and collapses the selection too");
    }

    #[test]
    fn edit_step_jumps_multiple_rows_for_notes_and_off() {
        let mut app = blank();
        app.set_edit_step(4);
        app.selection.instrument = 0;
        app.cursor = PatternCursor { row: 2, field: 0 };
        app.try_enter_note(0);
        assert_eq!(note_at(&app, 2), Some(36));
        assert_eq!(
            app.cursor,
            PatternCursor { row: 6, field: 0 },
            "the note entry jumps edit_step rows in the same channel/column"
        );

        // From a hex sub-column OFF jumps the same way, lands in the note
        // column and stamps no instrument or volume.
        app.cursor = PatternCursor { row: 8, field: 2 };
        app.try_enter_off();
        let pat = app.pattern_of(0).unwrap();
        let cell = app.song.row(0, pat, 8).unwrap();
        assert_eq!(cell.note, Some(NOTE_PAUSE));
        assert_eq!(cell.instrument, None);
        assert_eq!(cell.volume, None);
        assert_eq!(
            app.cursor,
            PatternCursor { row: 12, field: 2 },
            "the OFF entry jumps edit_step rows keeping the sub-column"
        );
    }

    #[test]
    fn edit_step_clamps_the_advance_at_the_last_row() {
        let mut app = blank();
        app.set_edit_step(4);
        let last = app.song.pattern_length - 1;
        // A jump that would overshoot clamps on the last row.
        app.cursor = PatternCursor { row: last - 2, field: 0 };
        app.try_enter_note(0);
        assert_eq!(note_at(&app, last - 2), Some(36), "the note is still written");
        assert_eq!(app.cursor.row, last, "the jump clamps at the last row");

        app.cursor = PatternCursor { row: last - 1, field: 2 };
        app.try_enter_off();
        assert_eq!(note_at(&app, last - 1), Some(NOTE_PAUSE));
        assert_eq!(
            app.cursor,
            PatternCursor { row: last, field: 2 },
            "OFF clamps the same way, keeping the sub-column"
        );

        // Even a maximal step (255 rows) clamps cleanly.
        app.set_edit_step(u8::MAX as usize);
        app.cursor = PatternCursor { row: 0, field: 0 };
        app.try_enter_note(0);
        assert_eq!(note_at(&app, 0), Some(36));
        assert_eq!(app.cursor.row, last);
    }

    #[test]
    fn note_entry_writes_instrument_and_leaves_volume_inherited() {
        // Typing a note stamps the selected instrument only: the cell volume stays
        // `None` ("inherit", decision 1 as revised) and never takes the
        // instrument's fixed default volume.
        let mut app = blank();
        app.song.instruments[0].volume = 9;
        app.selection.instrument = 0;
        app.cursor = PatternCursor { row: 3, field: 0 };
        app.enter_note(48);
        let pat = app.pattern_of(0).unwrap();
        let cell = app.song.row(0, pat, 3).unwrap();
        assert_eq!(cell.note, Some(48));
        assert_eq!(cell.instrument, Some(0));
        assert_eq!(
            cell.volume, None,
            "the instrument default volume is not stamped into the cell"
        );

        // A cell that already has a volume keeps it.
        app.song.row_mut(0, pat, 4).unwrap().volume = Some(3);
        app.cursor = PatternCursor { row: 4, field: 0 };
        app.enter_note(50);
        let cell = app.song.row(0, pat, 4).unwrap();
        assert_eq!(cell.note, Some(50));
        assert_eq!(cell.instrument, Some(0));
        assert_eq!(cell.volume, Some(3), "existing cell volume preserved");
    }

    #[test]
    fn note_entry_advances_one_row_and_collapses_the_selection() {
        let mut app = blank();
        app.selection.instrument = 0;
        // A block selection anchored two rows up, cursor on row 2's note column.
        app.anchor = Some(cell(0, 0));
        app.cursor = cell(2, 0);
        app.try_enter_note(0); // Z at octave 3 = C-3 (36)
        let pat = app.pattern_of(0).unwrap();
        let typed = app.song.row(0, pat, 2).unwrap();
        assert_eq!(typed.note, Some(36));
        assert_eq!(typed.instrument, Some(0));
        assert_eq!(typed.volume, None, "no volume is stamped");
        assert_eq!(
            app.cursor,
            PatternCursor { row: 3, field: 0 },
            "the cursor steps down one row, keeping the channel and column"
        );
        assert_eq!(app.anchor, None, "the block selection collapses");
        assert_eq!(app.song.row(0, pat, 3).unwrap().note, None, "nothing else written");
    }

    #[test]
    fn edit_off_note_entry_neither_writes_nor_moves() {
        let mut app = blank();
        app.edit_mode = false;
        app.cursor = PatternCursor { row: 2, field: 0 };
        app.try_enter_note(0);
        assert_eq!(note_at(&app, 2), None, "no write with EDIT OFF");
        assert_eq!(
            app.cursor,
            PatternCursor { row: 2, field: 0 },
            "and no cursor advance either"
        );
        assert!(!app.undo.can_undo(), "no undo snapshot pushed when OFF");
    }

    #[test]
    fn note_entry_clamps_the_advance_at_the_last_row() {
        let mut app = blank();
        let last = app.song.pattern_length - 1;
        app.cursor = PatternCursor { row: last, field: 0 };
        app.try_enter_note(0);
        assert_eq!(note_at(&app, last), Some(36), "the note is still written");
        assert_eq!(app.cursor.row, last, "the cursor stays on the last row");
        assert_eq!(app.cursor.field, 0, "the column is unchanged");
    }

    #[test]
    fn note_entry_past_the_note_range_writes_and_moves_nothing() {
        let mut app = blank();
        app.octave = 7;
        app.cursor = PatternCursor { row: 5, field: 0 };
        // 7 * 12 + 24 = 108 > 95: no note for this offset.
        app.try_enter_note(24);
        assert_eq!(note_at(&app, 5), None);
        assert_eq!(app.cursor, PatternCursor { row: 5, field: 0 });
        assert!(!app.undo.can_undo(), "nothing was edited");
    }

    #[test]
    fn hex_entry_never_moves_the_cursor() {
        let mut app = blank();
        app.cursor = PatternCursor { row: 2, field: 1 }; // instrument column
        app.try_enter_hex(0x1);
        app.try_enter_hex(0x2);
        assert_eq!(app.cursor, PatternCursor { row: 2, field: 1 });
        app.cursor.field = 2; // volume column
        app.try_enter_hex(0xF);
        assert_eq!(app.cursor, PatternCursor { row: 2, field: 2 });
    }

    #[test]
    fn hex_entry_shifts_nibbles() {
        let mut app = blank();
        app.cursor = PatternCursor { row: 2, field: 1 }; // instrument, channel 0
        app.enter_hex(0xF);
        app.enter_hex(0x2);
        let pat = app.pattern_of(0).unwrap();
        assert_eq!(app.song.row(0, pat, 2).unwrap().instrument, Some(0xF2));
    }

    #[test]
    fn volume_entry_sets_one_nibble() {
        // `Row::volume` is `0..=15`, i.e. **one** nibble, so a hex key sets it
        // instead of shifting like the byte fields: the second keystroke replaces
        // the first. (The old rule shifted and clamped, which collapsed to 15 on
        // any non-empty cell.)
        let mut app = blank();
        app.cursor = PatternCursor { row: 0, field: 2 }; // volume, channel 0
        app.enter_hex(0x1);
        let pat = app.pattern_of(0).unwrap();
        assert_eq!(app.song.row(0, pat, 0).unwrap().volume, Some(1));
        app.enter_hex(0xF);
        assert_eq!(app.song.row(0, pat, 0).unwrap().volume, Some(0x0F));
    }

    #[test]
    fn effect_kind_and_param_entry() {
        let mut app = blank();
        app.cursor = PatternCursor { row: 0, field: 3 }; // effect kind, column 0
        app.enter_hex(0x0D);
        app.cursor.field = 4; // effect param, column 0
        app.enter_hex(0x00);
        let pat = app.pattern_of(0).unwrap();
        let effect = app.song.row(0, pat, 0).unwrap().effect_at(0).unwrap();
        assert_eq!(effect.kind, 0x0D);
        assert_eq!(effect.param, 0x00);
    }

    #[test]
    fn delete_clears_current_field() {
        let mut app = blank();
        app.enter_note(60);
        assert_eq!(note_at(&app, 0), Some(60));
        app.delete();
        assert_eq!(note_at(&app, 0), None);
    }

    #[test]
    fn copy_paste_block_roundtrip() {
        let mut app = blank();
        let pat = app.pattern_of(0).unwrap();
        app.song.row_mut(0, pat, 0).unwrap().note = Some(60);
        // Select the note cell on rows 0..=1 and copy.
        app.anchor = Some(PatternCursor { row: 0, field: 0 });
        app.cursor = PatternCursor { row: 1, field: 0 };
        app.copy_selection();
        // Paste at row 4.
        app.cursor = PatternCursor { row: 4, field: 0 };
        app.paste_clipboard();
        assert_eq!(note_at(&app, 4), Some(60));
        assert_eq!(note_at(&app, 5), None, "second clipboard row was empty");
    }

    // --- Cell-level selection math -----------------------------------------

    fn cell(row: usize, field: usize) -> PatternCursor {
        PatternCursor { row, field }
    }

    #[test]
    fn selection_rect_grows_down_from_an_anchor() {
        let start = cell(0, 0);
        let rect = SelectionRect::extended(None, start, 1, 0, 64, 15);
        assert_eq!(rect.anchor, start);
        assert_eq!(rect.cursor, cell(1, 0));
        assert_eq!(
            rect.bounds(),
            SelectionBounds {
                row0: 0,
                row1: 1,
                field0: 0,
                field1: 0
            },
            "Shift+Down from note-ch0 selects a one-column, two-row notes rectangle"
        );
        let rect = SelectionRect::extended(Some(rect.anchor), rect.cursor, 1, 0, 64, 15);
        assert_eq!(
            rect.bounds(),
            SelectionBounds {
                row0: 0,
                row1: 2,
                field0: 0,
                field1: 0
            },
            "each further Shift+Down extends downward, anchor fixed"
        );
    }

    #[test]
    fn selection_rect_grows_right_then_down_to_a_2x2_block() {
        let start = cell(0, 0);
        let right = SelectionRect::extended(None, start, 0, 1, 64, 15);
        assert_eq!(right.anchor, start);
        assert_eq!(right.cursor, cell(0, 1));
        assert_eq!(
            right.bounds(),
            SelectionBounds {
                row0: 0,
                row1: 0,
                field0: 0,
                field1: 1
            }
        );
        let block = SelectionRect::extended(Some(right.anchor), right.cursor, 1, 0, 64, 15);
        assert_eq!(block.anchor, start);
        assert_eq!(block.cursor, cell(1, 1));
        assert_eq!(
            block.bounds(),
            SelectionBounds {
                row0: 0,
                row1: 1,
                field0: 0,
                field1: 1
            },
            "Shift+Right then Shift+Down is a 2-column x 2-row note+instrument rect"
        );
        assert_eq!((block.bounds().width(), block.bounds().height()), (2, 2));
    }

    #[test]
    fn selection_rect_grows_left_and_up_with_the_anchor_fixed() {
        let start = cell(3, 4);
        let left = SelectionRect::extended(None, start, 0, -1, 10, 15);
        assert_eq!(left.anchor, start);
        assert_eq!(left.cursor, cell(3, 3));
        let left2 = SelectionRect::extended(Some(left.anchor), left.cursor, 0, -1, 10, 15);
        assert_eq!(
            left2.bounds(),
            SelectionBounds {
                row0: 3,
                row1: 3,
                field0: 2,
                field1: 4
            }
        );
        let up = SelectionRect::extended(Some(left2.anchor), left2.cursor, -1, 0, 10, 15);
        assert_eq!(up.anchor, start);
        assert_eq!(up.cursor, cell(2, 2));
        assert_eq!(
            up.bounds(),
            SelectionBounds {
                row0: 2,
                row1: 3,
                field0: 2,
                field1: 4
            }
        );
        // Moving up from a fresh cell anchors on the starting cell too.
        let up_only = SelectionRect::extended(None, cell(5, 0), -1, 0, 10, 15);
        assert_eq!(up_only.anchor, cell(5, 0));
        assert_eq!(up_only.cursor, cell(4, 0));
    }

    #[test]
    fn selection_rect_inversion_is_symmetric() {
        let forward = SelectionRect::new(cell(1, 2), cell(4, 5));
        let backward = SelectionRect::new(cell(4, 5), cell(1, 2));
        assert_eq!(forward.bounds(), backward.bounds());
        assert_eq!(
            forward.bounds(),
            SelectionBounds {
                row0: 1,
                row1: 4,
                field0: 2,
                field1: 5
            }
        );
        // A drag that crosses both the anchor row and column normalizes fully.
        let crossing = SelectionRect::new(cell(3, 6), cell(0, 3));
        assert_eq!(
            crossing.bounds(),
            SelectionBounds {
                row0: 0,
                row1: 3,
                field0: 3,
                field1: 6
            }
        );
    }

    #[test]
    fn selection_rect_clamps_at_the_grid_edges() {
        // At the bottom-right corner, growing down/right stays on the last cell.
        let last = cell(9, 14);
        let down = SelectionRect::extended(None, last, 1, 0, 10, 15);
        assert_eq!(down.cursor, last);
        let right = SelectionRect::extended(None, last, 0, 1, 10, 15);
        assert_eq!(right.cursor, last);
        // At the top-left corner, growing up/left stays on the first cell.
        let first = cell(0, 0);
        let up_left = SelectionRect::extended(None, first, -1, -1, 10, 15);
        assert_eq!(up_left.cursor, first);
        // Growing toward an edge from an anchor clamps the moving edge only.
        let edge = SelectionRect::extended(Some(cell(9, 13)), cell(9, 14), 0, 1, 10, 15);
        assert_eq!(edge.anchor, cell(9, 13));
        assert_eq!(edge.cursor, cell(9, 14));
        assert_eq!(
            edge.bounds(),
            SelectionBounds {
                row0: 9,
                row1: 9,
                field0: 13,
                field1: 14
            }
        );
        // Degenerate grid sizes are treated as one cell, never underflowing.
        let degenerate = SelectionRect::extended(None, cell(5, 5), -1, 1, 0, 0);
        assert_eq!(degenerate.cursor, PatternCursor::default());
    }

    #[test]
    fn selection_rect_expands_to_all_rows_keeping_the_field_span_and_direction() {
        // Forward horizontal drag: anchor stays the left edge, cursor the right.
        let forward = SelectionRect::new(cell(2, 1), cell(4, 3));
        let expanded = forward.expanded_to_all_rows(64);
        assert_eq!(expanded.anchor, cell(0, 1));
        assert_eq!(expanded.cursor, cell(63, 3));
        assert_eq!(
            expanded.bounds(),
            SelectionBounds {
                row0: 0,
                row1: 63,
                field0: 1,
                field1: 3
            }
        );
        // Reversed horizontal drag keeps anchor on the right, cursor on the left.
        let backward = SelectionRect::new(cell(5, 4), cell(2, 2));
        let expanded = backward.expanded_to_all_rows(64);
        assert_eq!(expanded.anchor, cell(0, 4));
        assert_eq!(expanded.cursor, cell(63, 2));
        assert_eq!(
            expanded.bounds(),
            SelectionBounds {
                row0: 0,
                row1: 63,
                field0: 2,
                field1: 4
            }
        );
        // Collapsed single cell and an empty grid both clamp the row to 0.
        let collapsed = SelectionRect::new(cell(3, 1), cell(3, 1)).expanded_to_all_rows(64);
        assert_eq!(collapsed.anchor, cell(0, 1));
        assert_eq!(collapsed.cursor, cell(63, 1));
        let empty = SelectionRect::new(cell(3, 1), cell(3, 1)).expanded_to_all_rows(0);
        assert_eq!(empty.anchor, cell(0, 1));
        assert_eq!(empty.cursor, cell(0, 1));
    }

    #[test]
    fn unshifted_move_clears_the_selection_but_escape_leaves_the_cursor() {
        let mut app = blank();
        app.cursor = cell(2, 1);
        app.extend_selection(1, 0);
        assert!(app.anchor.is_some());
        assert!(app.has_block_selection());
        app.clear_selection();
        assert_eq!(app.anchor, None, "Escape clears only the selection");
        assert_eq!(app.cursor, cell(3, 1), "Escape leaves the cursor where it is");
        app.extend_selection(0, 1);
        app.move_field(1, false);
        assert_eq!(app.anchor, None, "an unshifted arrow clears the selection");
        assert_eq!(app.cursor, cell(3, 3));
        app.extend_selection(1, 0);
        app.move_row(-1, false);
        assert_eq!(app.anchor, None, "unshifted vertical arrows clear it too");
        assert_eq!(app.cursor, cell(3, 3));
    }

    // --- Cell-level copy/paste ---------------------------------------------

    #[test]
    fn copy_only_notes_column_and_paste_leaves_other_fields_alone() {
        let mut app = blank();
        set_row(&mut app, 0, 0, Some(60), Some(0x12), Some(5), Some((0x0D, 0x03)));
        set_row(&mut app, 0, 1, Some(62), Some(0x34), Some(6), Some((0xF0, 0x04)));
        // Destinations carry different values in every field, so a whole-row or
        // whole-channel paste would clobber them.
        set_row(&mut app, 0, 4, Some(70), Some(0xAA), Some(1), Some((0x01, 0x02)));
        set_row(&mut app, 0, 5, Some(71), Some(0xBB), Some(2), Some((0x03, 0x04)));
        app.anchor = Some(cell(0, 0));
        app.cursor = cell(1, 0);
        app.copy_selection();
        assert_eq!(
            app.clipboard,
            vec![vec![Some(60)], vec![Some(62)]],
            "the clipboard is the selected 1-column block, not whole rows"
        );
        app.cursor = cell(4, 0);
        app.paste_clipboard();
        assert_eq!(app.field_at(4, 0), Some(60));
        assert_eq!(app.field_at(5, 0), Some(62));
        for row in [4usize, 5] {
            assert_eq!(app.field_at(row, 1), Some(if row == 4 { 0xAA } else { 0xBB }));
            assert_eq!(app.field_at(row, 2), Some(if row == 4 { 1 } else { 2 }));
            assert_eq!(
                app.field_at(row, 3),
                Some(if row == 4 { 0x01 } else { 0x03 })
            );
            assert_eq!(
                app.field_at(row, 4),
                Some(if row == 4 { 0x02 } else { 0x04 })
            );
        }
        assert_eq!(app.field_at(6, 0), None, "paste stays within the copied height");
    }

    #[test]
    fn copy_2x2_rect_and_paste_keeps_its_shape() {
        let mut app = blank();
        set_row(&mut app, 0, 0, Some(60), Some(0x12), Some(5), Some((0x0D, 0x03)));
        set_row(&mut app, 0, 1, Some(62), Some(0x34), Some(6), Some((0xF0, 0x04)));
        set_row(&mut app, 0, 4, Some(70), Some(0xAA), Some(1), Some((0x01, 0x02)));
        set_row(&mut app, 0, 5, Some(71), Some(0xBB), Some(2), Some((0x03, 0x04)));
        // Select note+instrument on rows 0..=1, copy, paste at row 4.
        app.anchor = Some(cell(0, 0));
        app.cursor = cell(1, 1);
        app.copy_selection();
        assert_eq!(
            app.clipboard,
            vec![vec![Some(60), Some(0x12)], vec![Some(62), Some(0x34)]]
        );
        app.cursor = cell(4, 0);
        app.paste_clipboard();
        assert_eq!(app.field_at(4, 0), Some(60));
        assert_eq!(app.field_at(4, 1), Some(0x12));
        assert_eq!(app.field_at(5, 0), Some(62));
        assert_eq!(app.field_at(5, 1), Some(0x34));
        // The remaining sub-columns and the row below the rectangle are untouched.
        assert_eq!(app.field_at(4, 2), Some(1));
        assert_eq!(app.field_at(4, 3), Some(0x01));
        assert_eq!(app.field_at(5, 2), Some(2));
        assert_eq!(app.field_at(5, 3), Some(0x03));
        assert_eq!(app.field_at(6, 0), None);
    }

    #[test]
    fn single_cell_copy_paste_is_a_single_field_operation() {
        let mut app = blank();
        set_row(&mut app, 0, 0, Some(60), Some(0x12), Some(5), Some((0x0D, 0x03)));
        set_row(&mut app, 0, 4, Some(70), Some(0xAA), Some(1), Some((0x01, 0x02)));
        // Collapsed selection: one cell only.
        app.cursor = cell(0, 0);
        app.copy_selection();
        assert_eq!(app.clipboard, vec![vec![Some(60)]]);
        app.cursor = cell(4, 0);
        app.paste_clipboard();
        assert_eq!(app.field_at(4, 0), Some(60));
        assert_eq!(app.field_at(4, 1), Some(0xAA));
        assert_eq!(app.field_at(4, 2), Some(1));
        assert_eq!(app.field_at(4, 3), Some(0x01));
        assert_eq!(app.field_at(4, 4), Some(0x02));
        assert_eq!(app.field_at(5, 0), None);
    }

    #[test]
    fn effect_kind_and_value_copy_as_independent_subcolumns() {
        let mut app = blank();
        set_row(&mut app, 0, 0, Some(60), None, None, Some((0x0D, 0x03)));
        set_row(&mut app, 0, 4, None, None, None, Some((0xF0, 0x09)));
        // Copy only the fx value (local index 4) and paste over the destination's.
        app.cursor = cell(0, 4);
        app.copy_selection();
        app.cursor = cell(4, 4);
        app.paste_clipboard();
        assert_eq!(app.field_at(4, 3), Some(0xF0), "fx kind preserved");
        assert_eq!(app.field_at(4, 4), Some(0x03), "fx value replaced");
        // Copy only the fx kind (local index 3) and paste over the destination's.
        app.cursor = cell(0, 3);
        app.copy_selection();
        app.cursor = cell(4, 3);
        app.paste_clipboard();
        assert_eq!(app.field_at(4, 3), Some(0x0D), "fx kind replaced");
        assert_eq!(app.field_at(4, 4), Some(0x03), "fx value preserved");
    }

    #[test]
    fn paste_clips_the_rectangle_at_the_grid_edges() {
        let mut app = blank();
        set_row(&mut app, 0, 0, Some(60), Some(0x12), Some(5), Some((0x0D, 0x03)));
        set_row(&mut app, 0, 1, Some(62), Some(0x34), Some(6), Some((0xF0, 0x04)));
        app.anchor = Some(cell(0, 0));
        app.cursor = cell(1, 1);
        app.copy_selection();
        let last_row = app.song.pattern_length - 1;
        let last_field = app.total_fields() - 1;
        set_row(&mut app, 2, last_row, None, None, None, Some((0x0D, 0x03)));
        app.cursor = cell(last_row, last_field);
        app.paste_clipboard();
        // Only the top-left cell of the copied rect fits at the bottom-right.
        assert_eq!(app.field_at(last_row, last_field), Some(60));
        assert_eq!(
            app.field_at(last_row, last_field - 1),
            Some(0x0D),
            "the destination effect kind was not part of the clip"
        );
        assert_eq!(
            app.field_at(last_row - 1, last_field),
            None,
            "the second clipboard row was clipped away"
        );
    }

    #[test]
    fn delete_clears_only_the_selected_cells() {
        let mut app = blank();
        set_row(&mut app, 0, 0, Some(60), Some(0x12), Some(5), Some((0x0D, 0x03)));
        set_row(&mut app, 0, 1, Some(62), Some(0x34), Some(6), Some((0xF0, 0x04)));
        app.anchor = Some(cell(0, 0));
        app.cursor = cell(1, 0);
        app.delete();
        assert_eq!(app.field_at(0, 0), None);
        assert_eq!(app.field_at(1, 0), None);
        assert_eq!(app.field_at(0, 1), Some(0x12), "instrument stays");
        assert_eq!(app.field_at(1, 1), Some(0x34), "instrument stays");
        assert_eq!(app.field_at(0, 2), Some(5), "volume stays");
    }

    #[test]
    fn select_all_from_a_single_cursor_selects_only_that_column() {
        let mut app = blank();
        let last_row = app.song.pattern_length - 1;
        // Cursor mid-pattern on the note sub-column of channel 0, no selection.
        app.cursor = cell(5, 0);
        app.select_all();
        assert_eq!(
            app.selection_bounds(),
            SelectionBounds {
                row0: 0,
                row1: last_row,
                field0: 0,
                field1: 0
            },
            "Ctrl+A keeps the single cursor column and covers every row"
        );
        assert_eq!(app.anchor, Some(cell(0, 0)));
        assert_eq!(app.cursor, cell(last_row, 0));
        assert!(app.has_block_selection());
    }

    #[test]
    fn select_all_from_a_partial_vertical_selection_keeps_its_column() {
        let mut app = blank();
        let last_row = app.song.pattern_length - 1;
        // Shift+Down selected rows 2..=4 of the instrument column (field 1).
        app.anchor = Some(cell(2, 1));
        app.cursor = cell(4, 1);
        app.select_all();
        assert_eq!(
            app.selection_bounds(),
            SelectionBounds {
                row0: 0,
                row1: last_row,
                field0: 1,
                field1: 1
            }
        );
        assert_eq!(app.anchor, Some(cell(0, 1)));
        assert_eq!(app.cursor, cell(last_row, 1));
    }

    #[test]
    fn select_all_from_note_instrument_volume_selects_only_those_columns() {
        let mut app = blank();
        let last_row = app.song.pattern_length - 1;
        // Horizontal selection of note+instrument+volume of channel 0 (0..=2).
        app.anchor = Some(cell(0, 0));
        app.cursor = cell(0, 2);
        app.select_all();
        assert_eq!(
            app.selection_bounds(),
            SelectionBounds {
                row0: 0,
                row1: last_row,
                field0: 0,
                field1: 2
            },
            "Ctrl+A expands only the rows of the selected multi-column span"
        );
        assert_eq!(app.anchor, Some(cell(0, 0)));
        assert_eq!(app.cursor, cell(last_row, 2));
    }

    #[test]
    fn select_all_from_a_full_row_selects_the_whole_grid() {
        let mut app = blank();
        let last_row = app.song.pattern_length - 1;
        let last_field = app.total_fields() - 1;
        // Selection spanning every sub-column of every channel on one row.
        app.anchor = Some(cell(0, 0));
        app.cursor = cell(0, last_field);
        app.select_all();
        assert_eq!(
            app.selection_bounds(),
            SelectionBounds {
                row0: 0,
                row1: last_row,
                field0: 0,
                field1: last_field
            }
        );
        assert_eq!(app.anchor, Some(cell(0, 0)));
        assert_eq!(app.cursor, cell(last_row, last_field));
    }

    #[test]
    fn select_all_preserves_a_reversed_horizontal_drag_direction() {
        let mut app = blank();
        let last_row = app.song.pattern_length - 1;
        let fields = app.fields_per_channel();
        // Anchor at field 7, cursor at field 4 (Shift+Left across channels):
        // the drag runs right-to-left, so anchor stays the right edge.
        let high_field = fields + 2;
        let low_field = fields - 1;
        app.anchor = Some(cell(3, high_field));
        app.cursor = cell(3, low_field);
        app.select_all();
        assert_eq!(
            app.selection_bounds(),
            SelectionBounds {
                row0: 0,
                row1: last_row,
                field0: low_field,
                field1: high_field
            }
        );
        assert_eq!(
            app.anchor,
            Some(cell(0, high_field)),
            "anchor keeps the right edge of a reversed drag"
        );
        assert_eq!(
            app.cursor,
            cell(last_row, low_field),
            "cursor keeps the left edge of a reversed drag"
        );
    }

    #[test]
    fn repeated_select_all_stays_within_the_selected_columns() {
        let mut app = blank();
        let last_row = app.song.pattern_length - 1;
        app.cursor = cell(4, 1);
        app.select_all();
        let first = app.selection_bounds();
        assert_eq!(
            first,
            SelectionBounds {
                row0: 0,
                row1: last_row,
                field0: 1,
                field1: 1
            }
        );
        app.select_all();
        assert_eq!(
            app.selection_bounds(),
            first,
            "a second Ctrl+A must not widen into neighbouring columns"
        );
        assert_eq!(app.anchor, Some(cell(0, 1)));
        assert_eq!(app.cursor, cell(last_row, 1));
    }

    #[test]
    fn pattern_length_resize_drops_and_clamps_cursor() {
        let mut app = blank();
        app.cursor = PatternCursor { row: 5, field: 0 };
        app.enter_note(60);
        app.push_undo();
        let lost = app.song.set_pattern_length(4);
        assert_eq!(lost, 1);
        app.clamp_cursor();
        assert_eq!(app.cursor.row, 3);
    }

    #[test]
    fn create_pattern_and_order_operations() {
        let mut app = blank();
        app.order_cursor = (0, 0);
        app.create_pattern();
        assert_eq!(app.song.patterns[0].len(), 2);
        assert_eq!(app.song.orders[0][0], 1);

        app.add_order();
        assert_eq!(app.song.orders.len(), 2);
        app.duplicate_order();
        assert_eq!(app.song.orders.len(), 3);
        app.remove_order();
        assert_eq!(app.song.orders.len(), 2);
    }

    #[test]
    fn enter_order_hex_clamps_to_existing_patterns() {
        let mut app = blank();
        // Give every channel a second pattern so the clamp target is non-zero.
        app.song.add_pattern();
        app.set_cursor_channel(1);
        assert_eq!(app.cursor_channel(), 1);
        // (0 << 4) | 5 = 5 clamps to the last existing pattern (1).
        app.enter_order_hex(0x0);
        app.enter_order_hex(0x5);
        assert_eq!(app.song.orders[0][1], 1);
        assert_eq!(app.song.orders[0][0], 0, "the cursor channel is the edited cell");
    }

    #[test]
    fn orders_column_follows_the_pattern_cursor_channel() {
        let mut app = blank();
        app.cursor = PatternCursor { row: 3, field: 1 };
        app.set_cursor_channel(2);
        assert_eq!(app.cursor_channel(), 2);
        assert_eq!(app.cursor.row, 3, "the row is kept");
        assert_eq!(app.cursor_local(), 1, "the local field is kept");

        // Arrow keys in the orders window move the shared channel cursor.
        app.order_move_channel(-1);
        assert_eq!(app.cursor_channel(), 1);
        assert_eq!(app.order_cursor, (0, 1));
        app.order_move_channel(1);
        assert_eq!(app.cursor_channel(), 2);
    }

    #[test]
    fn move_order_swaps_neighbours_and_clamps_at_the_ends() {
        let mut app = blank();
        app.song.orders = vec![[0, 0, 0], [1, 1, 1], [2, 2, 2]];
        app.current_order = 1;

        app.move_order(-1);
        assert_eq!(app.current_order, 0);
        assert_eq!(app.song.orders, vec![[1, 1, 1], [0, 0, 0], [2, 2, 2]]);

        // Already at the top: no-op, no undo step.
        let depth = app.undo.depth();
        app.move_order(-1);
        assert_eq!(app.current_order, 0);
        assert_eq!(app.undo.depth(), depth, "a blocked move pushes no undo");

        // One step per call: 0 -> 1, then undo restores the previous arrangement.
        app.move_order(1);
        assert_eq!(app.current_order, 1);
        assert_eq!(app.song.orders, vec![[0, 0, 0], [1, 1, 1], [2, 2, 2]]);
        app.undo_edit();
        assert_eq!(app.song.orders, vec![[1, 1, 1], [0, 0, 0], [2, 2, 2]]);
    }

    #[test]
    fn duplicate_order_at_end_appends_a_shallow_copy() {
        let mut app = blank();
        app.song.add_pattern(); // pattern 1 on every channel
        app.song.orders = vec![[1, 0, 0], [0, 1, 0]];
        app.current_order = 0;

        app.duplicate_order_at_end();
        assert_eq!(app.song.orders, vec![[1, 0, 0], [0, 1, 0], [1, 0, 0]]);
        assert_eq!(app.current_order, 2, "the copy is selected");
        assert_eq!(app.song.orders[2], app.song.orders[0]);
        assert_eq!(app.song.patterns[0].len(), 2, "no new pattern is made");
    }

    #[test]
    fn deep_clone_order_creates_independent_patterns_per_channel() {
        let mut app = blank();
        let src0 = app.song.orders[0][0] as usize;
        app.song.row_mut(0, src0, 2).unwrap().note = Some(40);
        app.song.row_mut(1, 0, 2).unwrap().note = Some(50);
        app.song.row_mut(2, 0, 3).unwrap().note = Some(52);
        let before = app.song.patterns[0].len();
        let channels = app.channel_count();
        assert_eq!(before, 1, "one pattern per channel");

        app.deep_clone_order();

        assert_eq!(app.song.orders.len(), 2, "the clone is inserted below");
        assert_eq!(app.current_order, 1);
        // (00, 00, 00) clones to (01, 01, 01): ch0 has to append slot 1 and the
        // other channels reuse the empty slot that append just padded them with,
        // so the pools grow by one slot for the whole clone, not one per channel.
        assert_eq!(app.song.orders[1], [1, 1, 1]);
        for ch in 0..channels {
            assert_eq!(
                app.song.patterns[ch].len(),
                before + 1,
                "channel {ch}: one new slot for the whole clone"
            );
        }
        // The clone carries each channel's source data...
        assert_eq!(app.song.row(0, 1, 2).unwrap().note, Some(40));
        assert_eq!(app.song.row(1, 1, 2).unwrap().note, Some(50));
        assert_eq!(app.song.row(2, 1, 3).unwrap().note, Some(52));
        // ...and editing it never touches the source.
        app.song.row_mut(0, 1, 2).unwrap().note = Some(60);
        assert_eq!(app.song.row(0, src0, 2).unwrap().note, Some(40));

        // One undo step restores both the order list and the pattern pools.
        assert_eq!(app.undo.depth(), 1, "one snapshot for the whole clone");
        app.undo_edit();
        assert_eq!(app.song.orders.len(), 1);
        for ch in 0..channels {
            assert_eq!(app.song.patterns[ch].len(), before, "channel {ch}");
        }
    }

    #[test]
    fn deep_clone_order_reuses_empty_padding_without_growing_the_pools() {
        let mut app = blank();
        app.song.add_pattern(); // pattern 1 on every channel, unreferenced
        app.song.row_mut(0, 0, 1).unwrap().note = Some(40);
        app.song.row_mut(1, 0, 1).unwrap().note = Some(41);
        app.song.row_mut(2, 0, 1).unwrap().note = Some(42);

        app.deep_clone_order();

        // The unused empty padding slot 1 is free on every channel.
        assert_eq!(app.song.orders[1], [1, 1, 1]);
        for ch in 0..app.channel_count() {
            assert_eq!(app.song.patterns[ch].len(), 2, "channel {ch}: no new slot");
        }
        assert_eq!(app.song.row(0, 1, 1).unwrap().note, Some(40));
        assert_eq!(app.song.row(1, 1, 1).unwrap().note, Some(41));
        assert_eq!(app.song.row(2, 1, 1).unwrap().note, Some(42));
    }

    #[test]
    fn deep_clone_order_uses_each_channels_next_free_slot() {
        let mut app = blank();
        app.song.add_pattern(); // pattern 1 on every channel
        app.song.orders = vec![[0, 0, 0], [1, 0, 0]];
        // ch0[1] is used by order 1; ch1[1] and ch2[1] are unused empty padding.
        app.song.row_mut(0, 1, 0).unwrap().note = Some(30);
        app.song.row_mut(0, 0, 1).unwrap().note = Some(40);
        app.song.row_mut(1, 0, 1).unwrap().note = Some(41);
        app.song.row_mut(2, 0, 1).unwrap().note = Some(42);
        app.current_order = 0;

        app.deep_clone_order();

        // ch0 has both slots in use, so it appends slot 2; ch1 and ch2 reuse the
        // empty padding slot 1.
        assert_eq!(app.song.orders, vec![[0, 0, 0], [2, 1, 1], [1, 0, 0]]);
        assert_eq!(app.current_order, 1);
        for ch in 0..app.channel_count() {
            assert_eq!(app.song.patterns[ch].len(), 3, "channel {ch}");
        }
        // The copies carry each channel's source data...
        assert_eq!(app.song.row(0, 2, 1).unwrap().note, Some(40));
        assert_eq!(app.song.row(1, 1, 1).unwrap().note, Some(41));
        assert_eq!(app.song.row(2, 1, 1).unwrap().note, Some(42));
        // ...the referenced pattern 1 of ch0 keeps its data...
        assert_eq!(app.song.row(0, 1, 0).unwrap().note, Some(30));
        // ...and the sources are untouched.
        assert_eq!(app.song.row(0, 0, 1).unwrap().note, Some(40));
    }

    #[test]
    fn deep_clone_order_never_overwrites_unreferenced_non_empty_patterns() {
        let mut app = blank();
        app.song.add_pattern(); // pattern 1 on every channel
        // ch0[1] is unreferenced but holds data: never a clone target.
        app.song.row_mut(0, 1, 0).unwrap().note = Some(0x11);
        app.song.row_mut(0, 0, 1).unwrap().note = Some(40);

        app.deep_clone_order();

        assert_eq!(app.song.orders, vec![[0, 0, 0], [2, 1, 1]]);
        for ch in 0..app.channel_count() {
            assert_eq!(app.song.patterns[ch].len(), 3, "channel {ch}");
        }
        assert_eq!(app.song.row(0, 1, 0).unwrap().note, Some(0x11), "data kept");
        assert_eq!(app.song.row(0, 2, 1).unwrap().note, Some(40), "copy appended");
    }

    #[test]
    fn deep_clone_order_keeps_the_cell_at_the_256_pattern_ceiling() {
        use olitracker_core::song::MAX_PATTERNS;

        let mut app = blank();
        app.song.set_pattern_length(1);
        for _ in 0..(MAX_PATTERNS - 1) {
            app.song.add_pattern();
        }
        assert_eq!(app.song.patterns[0].len(), MAX_PATTERNS);
        // Every pattern index is referenced on every channel: no free slot.
        app.song.orders = (0..MAX_PATTERNS).map(|i| [i as u8; 3]).collect();
        app.current_order = 0;

        app.deep_clone_order();

        assert_eq!(app.song.orders.len(), 257, "the cloned order is inserted");
        assert_eq!(
            app.song.orders[1],
            [0, 0, 0],
            "cells that cannot be cloned keep their original index"
        );
        for ch in 0..app.channel_count() {
            assert_eq!(app.song.patterns[ch].len(), MAX_PATTERNS, "channel {ch}");
        }
        assert_eq!(app.undo.depth(), 1);
    }


    #[test]
    fn alt_arrows_reorder_orders_while_plain_arrows_move_the_cursor() {
        let ctx = egui::Context::default();
        let mut app = blank();
        app.focus = EditFocus::Orders;
        app.song.orders = vec![[0, 0, 0], [1, 1, 1], [2, 2, 2]];
        app.current_order = 1;
        run_frame(&mut app, &ctx, vec![]);

        run_frame(
            &mut app,
            &ctx,
            vec![key_event_mod(egui::Key::ArrowUp, egui::Modifiers::ALT)],
        );
        assert_eq!(app.current_order, 0, "Alt+Up moved the order up");
        assert_eq!(
            app.song.orders,
            vec![[1, 1, 1], [0, 0, 0], [2, 2, 2]],
            "the rows swapped"
        );

        // Plain arrows still move the cursor only, not the order rows.
        let orders = app.song.orders.clone();
        press_frame(&mut app, &ctx, egui::Key::ArrowDown);
        assert_eq!(app.current_order, 1);
        assert_eq!(app.song.orders, orders, "plain ArrowDown does not reorder");
    }

    #[test]
    fn order_modes_default_to_click_to_change_and_one() {
        let mut app = blank();
        assert_eq!(app.order_edit_mode, OrderEditMode::ClickToChange);
        assert_eq!(app.order_change_mode, OrderChangeMode::One);
        assert_eq!(app.order_typed, None);

        // Session state: switching a mode is not an undo step and never dirties.
        app.order_edit_mode = OrderEditMode::TypeScrollVertical;
        app.order_change_mode = OrderChangeMode::EntireRow;
        assert_eq!(app.undo.depth(), 0);
        assert!(!app.dirty);
    }

    #[test]
    fn two_digit_order_entry_buffers_the_high_nibble_then_commits() {
        let mut app = blank();
        for _ in 0..18 {
            app.song.add_pattern(); // patterns 0x00..=0x12
        }
        app.set_cursor_channel(0);
        app.enter_order_hex(0x1);
        assert_eq!(app.order_typed, Some(1), "first digit is buffered");
        assert_eq!(app.song.orders[0][0], 0, "nothing is written yet");
        assert_eq!(app.undo.depth(), 0, "no undo step for a half-typed value");
        app.enter_order_hex(0x2);
        assert_eq!(app.song.orders[0][0], 0x12);
        assert_eq!(app.order_typed, None);
        assert_eq!(app.undo.depth(), 1, "one snapshot for the whole entry");
    }

    #[test]
    fn two_digit_order_entry_clamps_to_existing_patterns_and_ff() {
        let mut app = blank();
        // Only pattern 0 exists: 0x12 clamps to 0.
        app.enter_order_hex(0x1);
        app.enter_order_hex(0x2);
        assert_eq!(app.song.orders[0][0], 0);

        // A full pool accepts 0xFF exactly and never goes above the u8 ceiling.
        let mut app = blank();
        for _ in 0..260 {
            app.song.add_pattern();
        }
        app.enter_order_hex(0xF);
        app.enter_order_hex(0xF);
        assert_eq!(app.song.orders[0][0], 0xFF);
        app.nudge_order(0, 0, 1);
        assert_eq!(app.song.orders[0][0], 0xFF);
    }

    #[test]
    fn order_edit_modes_advance_the_cursor_after_the_second_digit() {
        fn type_value(app: &mut OliTrackerApp, hi: u8, lo: u8) {
            app.enter_order_hex(hi);
            app.enter_order_hex(lo);
        }

        // TypeNoScroll: the cursor stays on the edited channel.
        let mut app = blank();
        app.song.add_pattern();
        app.order_edit_mode = OrderEditMode::TypeNoScroll;
        app.set_cursor_channel(1);
        type_value(&mut app, 0x0, 0x1);
        assert_eq!(app.song.orders[0][1], 1);
        assert_eq!(app.cursor_channel(), 1);

        // TypeScrollHorizontal: next channel, wrapping from the last to 0.
        let mut app = blank();
        app.song.add_pattern();
        app.order_edit_mode = OrderEditMode::TypeScrollHorizontal;
        app.set_cursor_channel(0);
        type_value(&mut app, 0x0, 0x1);
        assert_eq!(app.cursor_channel(), 1, "moved to the next channel");
        app.set_cursor_channel(2);
        type_value(&mut app, 0x0, 0x1);
        assert_eq!(app.cursor_channel(), 0, "wraps to the first channel");

        // TypeScrollVertical: next order, clamped at the last order.
        let mut app = blank();
        app.song.add_pattern();
        app.song.orders = vec![[0, 0, 0], [0, 0, 0]];
        app.order_edit_mode = OrderEditMode::TypeScrollVertical;
        type_value(&mut app, 0x0, 0x1);
        assert_eq!(app.song.orders[0][0], 1);
        assert_eq!(app.current_order, 1, "moved to the next order");
        type_value(&mut app, 0x0, 0x1);
        assert_eq!(app.current_order, 1, "clamped at the last order");
    }

    #[test]
    fn entire_row_change_mode_edits_every_channel_of_the_order() {
        let mut app = blank();
        app.song.add_pattern(); // pattern 1 on every channel
        app.order_change_mode = OrderChangeMode::EntireRow;

        // A typed value applies to every channel of the order row.
        app.set_cursor_channel(1);
        app.enter_order_hex(0x0);
        app.enter_order_hex(0x1);
        assert_eq!(app.song.orders[0], [1, 1, 1]);

        // Click nudges apply to every channel too, clamped per channel.
        app.set_cursor_channel(0);
        app.nudge_order(0, 0, 1);
        assert_eq!(app.song.orders[0], [1, 1, 1], "clamped at the last pattern");
        app.nudge_order(0, 0, -1);
        assert_eq!(app.song.orders[0], [0, 0, 0]);

        // Change mode "one": only the highlighted channel changes.
        app.order_change_mode = OrderChangeMode::One;
        app.set_cursor_channel(2);
        app.nudge_order(0, 2, 1);
        assert_eq!(app.song.orders[0], [0, 0, 1]);
    }

    #[test]
    fn order_typing_is_gated_by_focus_modals_browser_and_text_fields() {
        let ctx = egui::Context::default();
        // Every channel gets patterns 0x00..=0x12 so typing 0x12 is visible.
        let fresh = || {
            let mut app = blank();
            for _ in 0..18 {
                app.song.add_pattern();
            }
            app.focus = EditFocus::Orders;
            app
        };

        // Focus Orders, nothing in the way: two hex keys write 0x12.
        let mut app = fresh();
        run_frame(&mut app, &ctx, vec![]);
        press_frame(&mut app, &ctx, egui::Key::Num1);
        assert_eq!(app.order_typed, Some(1));
        press_frame(&mut app, &ctx, egui::Key::Num2);
        assert_eq!(app.song.orders[0][0], 0x12);

        // Focus elsewhere (the pattern grid): the orders window ignores typing.
        let mut app = fresh();
        app.focus = EditFocus::Pattern;
        run_frame(&mut app, &ctx, vec![]);
        press_frame(&mut app, &ctx, egui::Key::Num1);
        press_frame(&mut app, &ctx, egui::Key::Num2);
        assert_eq!(app.song.orders[0][0], 0);
        assert_eq!(app.order_typed, None);

        // A modal yes/no confirmation keeps the keyboard.
        let mut app = fresh();
        app.confirm = Some(ConfirmDialog {
            title: "Confirm".into(),
            message: "Sure?".into(),
            action: ConfirmAction::SetEffectColumns(1),
        });
        run_frame(&mut app, &ctx, vec![]);
        press_frame(&mut app, &ctx, egui::Key::Num1);
        press_frame(&mut app, &ctx, egui::Key::Num2);
        assert_eq!(app.song.orders[0][0], 0, "no typing behind a modal");

        // The "save changes?" modal too.
        let mut app = fresh();
        app.push_undo(); // dirty
        app.request_discard(BlockedDiscard::New);
        assert!(app.save_changes.is_some());
        run_frame(&mut app, &ctx, vec![]);
        press_frame(&mut app, &ctx, egui::Key::Num1);
        press_frame(&mut app, &ctx, egui::Key::Num2);
        assert_eq!(app.song.orders[0][0], 0, "no typing behind save changes");

        // The file browser.
        let mut app = fresh();
        app.request_discard(BlockedDiscard::Open); // clean song: opens at once
        assert!(app.browser.is_some());
        run_frame(&mut app, &ctx, vec![]);
        press_frame(&mut app, &ctx, egui::Key::Num1);
        press_frame(&mut app, &ctx, egui::Key::Num2);
        assert_eq!(app.song.orders[0][0], 0, "no typing behind the browser");

        // A focused text field. Focus is requested right before the first press
        // (an empty frame would drop it again, as no widget owns the fake id).
        let mut app = fresh();
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("fake_text_field")));
        press_frame(&mut app, &ctx, egui::Key::Num1);
        assert_eq!(app.order_typed, None, "the text field keeps the digit");
        press_frame(&mut app, &ctx, egui::Key::Num2);
        assert_eq!(app.song.orders[0][0], 0, "no typing behind a text field");
    }

    #[test]
    fn commit_pattern_length_preserves_rows_and_undo_restores() {
        let mut app = blank(); // Song::new -> 64 rows
        // 64 -> 16 (all empty): nothing lost, deferred buffer synced.
        assert_eq!(app.commit_pattern_length(16), 0);
        assert_eq!(app.song.pattern_length, 16);
        assert_eq!(app.pattern_len_edit, 16);

        let pat = app.pattern_of(0).unwrap();
        app.song.row_mut(0, pat, 4).unwrap().note = Some(40);
        app.song.row_mut(0, pat, 12).unwrap().note = Some(43);

        // Growing keeps every row and appends empty ones.
        assert_eq!(app.commit_pattern_length(32), 0);
        assert_eq!(app.song.pattern_length, 32);
        assert_eq!(app.song.row(0, pat, 4).unwrap().note, Some(40));
        assert_eq!(app.song.row(0, pat, 12).unwrap().note, Some(43));

        // Shrinking past row 12 drops it and reports the loss.
        assert_eq!(app.commit_pattern_length(8), 1);
        assert_eq!(app.song.pattern_length, 8);
        assert_eq!(app.song.row(0, pat, 4).unwrap().note, Some(40));

        // Undo restores the previous length, data and the deferred buffer.
        app.undo_edit();
        assert_eq!(app.song.pattern_length, 32);
        assert_eq!(app.song.row(0, pat, 12).unwrap().note, Some(43));
        assert_eq!(app.pattern_len_edit, 32);
    }

    #[test]
    fn default_octave_is_three() {
        assert_eq!(blank().octave, 3);
    }

    #[test]
    fn note_key_rows_are_one_octave_apart() {
        use crate::windows::note_semitone;
        use egui::Key;
        // Lower row = base octave (Z=C .. M=B).
        assert_eq!(note_semitone(Key::Z), Some(0));
        assert_eq!(note_semitone(Key::M), Some(11));
        // Upper row = base octave + 1 (Q=C of next octave, U=B, I=C two up).
        assert_eq!(note_semitone(Key::Q), Some(12));
        assert_eq!(note_semitone(Key::U), Some(23));
        assert_eq!(note_semitone(Key::I), Some(24));
        // Non-note keys map to nothing.
        assert_eq!(note_semitone(Key::A), None);
        assert_eq!(note_semitone(Key::Num1), None);
    }

    #[test]
    fn note_for_semitone_uses_base_octave() {
        let mut app = blank(); // default octave 3
        assert_eq!(app.note_for_semitone(0), Some(36)); // Z -> C-3
        assert_eq!(app.note_for_semitone(12), Some(48)); // Q -> C-4
        // At the top octave an offset that would exceed 95 gives None (no wrap).
        app.octave = 7;
        assert_eq!(app.note_for_semitone(24), None); // 7*12 + 24 = 108
        assert_eq!(app.note_for_semitone(11), Some(95));
    }

    #[test]
    fn edit_mode_off_blocks_note_and_hex_writes() {
        let mut app = blank();
        app.edit_mode = false;
        // Note key (Z = semitone 0) does not write while OFF.
        app.try_enter_note(0);
        assert_eq!(note_at(&app, 0), None);
        assert!(!app.undo.can_undo(), "no snapshot pushed when OFF");

        // Hex entry does not write while OFF.
        app.cursor = PatternCursor { row: 0, field: 1 };
        app.try_enter_hex(0x5);
        let pat = app.pattern_of(0).unwrap();
        assert_eq!(app.song.row(0, pat, 0).unwrap().instrument, None);

        // Turning edit mode back on restores writes (Z at base octave 3 => C-3).
        app.edit_mode = true;
        app.cursor = PatternCursor { row: 0, field: 0 };
        app.try_enter_note(0);
        assert_eq!(note_at(&app, 0), Some(36));
    }

    #[test]
    fn delete_referenced_wavetable_requires_confirmation() {
        let mut app = blank();
        // Song::new: instrument 0 -> Wavetable 0; exactly one wavetable.
        app.add_wavetable(); // adds wavetable 1 (unreferenced)
        // Unreferenced delete (index 1) happens immediately, with no dialog.
        app.selection.wavetable = 1;
        app.delete_wavetable();
        assert!(app.confirm.is_none(), "unreferenced delete needs no confirm");
        assert_eq!(app.song.wavetables.len(), 1);

        // Referenced delete (index 0) opens a confirmation and deletes nothing yet.
        app.selection.wavetable = 0;
        app.delete_wavetable();
        assert!(app.confirm.is_some(), "referenced delete must confirm");
        assert_eq!(app.song.wavetables.len(), 1);

        // Confirming removes it; the instrument repoints to index 0 (dangling is
        // tolerated and resolves to no wavetable).
        let action = app.confirm.take().unwrap().action;
        app.run_confirm(action);
        assert_eq!(app.song.wavetables.len(), 0);
        assert_eq!(app.song.instruments[0].source, InstrumentSource::Wavetable(0));

        // Undo restores the wavetable.
        app.undo_edit();
        assert_eq!(app.song.wavetables.len(), 1);
    }

    #[test]
    fn export_writes_bin_without_touching_project() {
        let mut app = blank();
        let dir = std::env::temp_dir();
        let stem = format!("olitracker_export_test_{}", std::process::id());
        let proj = dir.join(format!("{stem}.olt"));
        app.path = Some(proj);
        let target_before = app.song.target;

        let len = app.export_target_to_file(Target::Th3V03).unwrap();
        let bin_path = dir.join(format!("{stem}_v03_v03.bin"));
        assert_eq!(app.export_path(Target::Th3V03), bin_path);
        let bytes = std::fs::read(&bin_path).unwrap();
        assert_eq!(bytes.len(), len);

        // Bytes equal the exporter run on a v03 clone; the project is untouched.
        let mut clone = app.song.clone();
        clone.target = Target::Th3V03;
        clone.tempo_mode = app.export_tempo_mode;
        assert_eq!(bytes, th3::export(&clone).unwrap());
        assert_eq!(app.song.target, target_before);

        let _ = std::fs::remove_file(&bin_path);
    }

    #[test]
    fn export_writes_authored_v06_fx06_bin_without_touching_project() {
        let mut app = blank();
        let dir = std::env::temp_dir();
        let stem = format!("olitracker_export_v06_test_{}", std::process::id());
        let proj = dir.join(format!("{stem}.olt"));
        app.path = Some(proj);
        let target_before = app.song.target;

        let len = app
            .export_target_to_file(Target::Th3V06)
            .expect("authored 0x06 songs export through the popup path");
        let bin_path = dir.join(format!("{stem}_v06_fx06.bin"));
        assert_eq!(app.export_path(Target::Th3V06), bin_path);
        let bytes = std::fs::read(&bin_path).expect("read the exported 0x06 bin");
        assert_eq!(bytes.len(), len);
        assert_eq!(bytes[3], 0x06, "the header variant byte is 0x06");

        // Bytes equal the exporter run on a v06 clone; the project is untouched.
        let mut clone = app.song.clone();
        clone.target = Target::Th3V06;
        clone.tempo_mode = app.export_tempo_mode;
        assert_eq!(bytes, th3::export(&clone).unwrap());
        assert_eq!(app.song.target, target_before);

        let _ = std::fs::remove_file(&bin_path);
    }

    #[test]
    fn request_effect_columns_confirms_only_when_data_would_be_lost() {
        use olitracker_core::song::Effect;
        let mut app = blank();
        app.song.set_effect_columns(2);
        assert_eq!(app.song.effect_columns, 2);

        // Growing applies immediately, no dialog.
        app.request_effect_columns(3);
        assert!(app.confirm.is_none());
        assert_eq!(app.song.effect_columns, 3);

        // Put an effect in column 2; shrinking to 1 would drop it -> confirm.
        let pat = app.pattern_of(0).unwrap();
        app.song
            .row_mut(0, pat, 0)
            .unwrap()
            .set_effect(2, Some(Effect { kind: 0x0D, param: 0 }));
        app.request_effect_columns(1);
        assert!(app.confirm.is_some(), "lossy shrink must confirm");
        assert_eq!(app.song.effect_columns, 3, "not applied before confirming");

        // Confirming applies the shrink and drops the column-2 effect.
        let action = app.confirm.take().unwrap().action;
        app.run_confirm(action);
        assert_eq!(app.song.effect_columns, 1);

        // A lossless shrink (column 1 empty) applies immediately.
        app.request_effect_columns(2);
        assert!(app.confirm.is_none());
        assert_eq!(app.song.effect_columns, 2);
        app.request_effect_columns(1);
        assert!(app.confirm.is_none(), "empty column 1 shrink is lossless");
        assert_eq!(app.song.effect_columns, 1);
    }

    #[test]
    fn blur_on_key_gating() {
        use super::should_blur_on_key as b;
        // A focused field blurs on Enter or Escape.
        assert!(b(true, true, false));
        assert!(b(true, false, true));
        assert!(b(true, true, true));
        // An unfocused field never blurs, and no key press never blurs.
        assert!(!b(false, true, false));
        assert!(!b(false, false, true));
        assert!(!b(true, false, false));
    }

    #[test]
    fn tab_capture_gating() {
        use super::pattern_captures_tab as cap;
        // Edit on + pattern owns the keyboard, no text field/dialog -> capture Tab
        // (write OFF, suppress egui focus navigation).
        assert!(cap(true, true, false, false));
        // Edit off -> never capture: Tab keeps normal egui focus navigation.
        assert!(!cap(false, true, false, false));
        // A text field (path dialog / DragValue typing) has focus -> normal nav.
        assert!(!cap(true, true, true, false));
        // A modal dialog is open -> normal nav.
        assert!(!cap(true, true, false, true));
        // The pattern is not the active window -> normal nav.
        assert!(!cap(true, false, false, false));
    }

    #[test]
    fn audition_list_uses_selected_instrument() {
        let mut app = blank();
        app.song.instruments.push(Instrument {
            name: "Bass".into(),
            source: InstrumentSource::Wavetable(0),
            volume: 9,
        });
        app.selection.instrument = 1;
        app.audition_source = AuditionSource::List;
        let cursor = app.audition_cursor();
        assert_eq!(
            resolve_audition_instrument(AuditionSource::List, cursor, &app.song, 1),
            Some(1)
        );
        assert_eq!(
            resolve_audition_volume(AuditionSource::List, cursor, &app.song, 1),
            9
        );
        assert_eq!(app.audition_status(), "Audition: 01 Bass (list)");
    }

    #[test]
    fn audition_pattern_prefers_cursor_cell_instrument() {
        let mut app = blank();
        app.song.instruments.push(Instrument {
            name: "Lead".into(),
            source: InstrumentSource::Wavetable(0),
            volume: 12,
        });
        let pat = app.pattern_of(0).unwrap();
        app.song.row_mut(0, pat, 2).unwrap().instrument = Some(1);
        app.selection.instrument = 0;
        app.audition_source = AuditionSource::Pattern;
        app.cursor = PatternCursor {
            row: 2,
            ..Default::default()
        };
        let cursor = app.audition_cursor();
        assert_eq!(
            resolve_audition_instrument(AuditionSource::Pattern, cursor, &app.song, 0),
            Some(1)
        );
        // Volume: no cell volume set and none above -> the channel's start level
        // (15). The instrument's fixed volume (12) is a list/editor default, never
        // a pattern fallback (decision 1 as revised).
        assert_eq!(
            resolve_audition_volume(AuditionSource::Pattern, cursor, &app.song, 1),
            15
        );
    }

    #[test]
    fn audition_pattern_volume_inherits_the_last_explicit_volume_above() {
        let mut app = blank();
        let pat = app.pattern_of(0).unwrap();
        app.song.row_mut(0, pat, 1).unwrap().volume = Some(6);
        app.song.row_mut(0, pat, 4).unwrap().volume = Some(11);
        app.song.instruments[0].volume = 4; // never a pattern fallback
        app.audition_source = AuditionSource::Pattern;

        // The cell's own volume wins.
        app.cursor = PatternCursor { row: 4, ..Default::default() };
        let cursor = app.audition_cursor();
        assert_eq!(
            resolve_audition_volume(AuditionSource::Pattern, cursor, &app.song, 0),
            11
        );

        // An empty volume cell inherits the last explicit volume above it.
        app.cursor = PatternCursor { row: 6, ..Default::default() };
        let cursor = app.audition_cursor();
        assert_eq!(
            resolve_audition_volume(AuditionSource::Pattern, cursor, &app.song, 0),
            11,
            "row 6 inherits row 4's 11"
        );
        app.cursor = PatternCursor { row: 3, ..Default::default() };
        let cursor = app.audition_cursor();
        assert_eq!(
            resolve_audition_volume(AuditionSource::Pattern, cursor, &app.song, 0),
            6,
            "row 3 inherits row 1's 6"
        );

        // Nothing above row 0: the channel start level (15), not the instrument's 4.
        app.cursor = PatternCursor { row: 0, ..Default::default() };
        let cursor = app.audition_cursor();
        assert_eq!(
            resolve_audition_volume(AuditionSource::Pattern, cursor, &app.song, 0),
            15
        );
    }

    #[test]
    fn audition_pattern_falls_back_to_last_above_then_selected() {
        let mut app = blank();
        app.song.instruments.push(Instrument {
            name: "Bass".into(),
            source: InstrumentSource::Wavetable(0),
            volume: 10,
        });
        app.selection.instrument = 0;
        app.audition_source = AuditionSource::Pattern;
        // An instrument written at row 1; the cursor sits at row 4 with an empty cell.
        let pat = app.pattern_of(0).unwrap();
        app.song.row_mut(0, pat, 1).unwrap().instrument = Some(1);
        app.cursor = PatternCursor {
            row: 4,
            ..Default::default()
        };
        let cursor = app.audition_cursor();
        assert_eq!(
            resolve_audition_instrument(AuditionSource::Pattern, cursor, &app.song, 0),
            Some(1),
            "uses the last instrument written above the cursor"
        );
        // With nothing above (row 0), fall back to the selected instrument.
        app.cursor = PatternCursor {
            row: 0,
            ..Default::default()
        };
        let cursor0 = app.audition_cursor();
        assert_eq!(
            resolve_audition_instrument(AuditionSource::Pattern, cursor0, &app.song, 0),
            Some(0)
        );
        // Out-of-range selection with no cell instrument resolves to nothing.
        assert_eq!(
            resolve_audition_instrument(AuditionSource::Pattern, cursor0, &app.song, 9),
            None
        );
    }

    #[test]
    fn audition_pattern_volume_prefers_cell_volume() {
        let mut app = blank();
        app.song.instruments[0].volume = 10;
        let pat = app.pattern_of(0).unwrap();
        app.song.row_mut(0, pat, 3).unwrap().volume = Some(5);
        app.cursor = PatternCursor {
            row: 3,
            ..Default::default()
        };
        let cursor = app.audition_cursor();
        assert_eq!(
            resolve_audition_volume(AuditionSource::Pattern, cursor, &app.song, 0),
            5,
            "cell volume wins over the instrument default"
        );
    }

    #[test]
    fn audition_voice_uses_the_export_wavetable_bytes() {
        // The preview must render exactly the bytes the exporter writes.
        let app = blank();
        let (data, kind) = app.voice_data_for(0).expect("wavetable instrument");
        assert_eq!(kind, VoiceKind::Wavetable);
        let profile = app.song.target.profile();
        let expected = quantize_wavetable(&app.song.wavetables[0], &profile);
        assert_eq!(&data[..], &expected[..], "preview = exported wavetable bytes");
    }

    #[test]
    fn audition_voice_uses_the_resolved_sample_data() {
        let mut app = blank();
        app.song.samples.push(SongSample {
            name: "s".into(),
            data: vec![5, 9, 21, 0],
            source: None,
            loop_start: None,
        });
        app.song.instruments[0].source = InstrumentSource::Sample(0);
        let (data, kind) = app.voice_data_for(0).expect("sample instrument");
        assert_eq!(kind, VoiceKind::Sample);
        assert_eq!(&data[..], &[5, 9, 21, 0], "legacy data is authoritative");
    }

    #[test]
    fn audition_voice_is_none_for_a_missing_source() {
        let mut app = blank();
        app.song.instruments[0].source = InstrumentSource::Wavetable(9);
        assert!(app.voice_data_for(0).is_none(), "missing wavetable is silent");
        assert!(app.voice_data_for(5).is_none(), "missing instrument is silent");
    }

    #[test]
    fn audition_notes_resolve_instrument_and_volume_without_audio() {
        // The note-on path resolves through the same audition resolver the status
        // bar uses; only the cpal stream is device dependent.
        let mut app = blank();
        app.song.instruments[0].volume = 12;
        app.audition_source = AuditionSource::List;
        app.selection.instrument = 0;
        assert_eq!(app.current_audition(), Some((0, 12)));
        assert!(app.voice_data_for(0).is_some());
    }

    // --- Target-faithful audition (pattern grid vs right-hand panels) ------

    /// A song with the built-in wavetable instrument 0, a PCM sample instrument
    /// (index 1, fixed volume 9) and a second wavetable instrument (index 2,
    /// fixed volume 4).
    fn song_with_sample_and_waves(target: Target) -> Song {
        let mut song = Song::new(target);
        song.samples.push(SongSample {
            name: "pcm".into(),
            data: vec![5, 9, 21, 0, 3, 7, 11, 2],
            source: None,
            loop_start: None,
        });
        song.instruments.push(Instrument {
            name: "pcm".into(),
            source: InstrumentSource::Sample(0),
            volume: 9,
        });
        song.instruments.push(Instrument {
            name: "wave".into(),
            source: InstrumentSource::Wavetable(0),
            volume: 4,
        });
        song
    }

    fn cursor_at(channel: usize, row: usize) -> AuditionCursor {
        AuditionCursor {
            order: 0,
            channel,
            row,
        }
    }

    #[test]
    fn target_audition_0x05_forces_full_volume_and_the_channel_wavetable() {
        // 0x05 has no volume column (the player sums the raw wave bytes) and no
        // instrument column: `scan_v05` fixes the first wavetable instrument
        // used on the channel. Whatever the cursor cell says, the grid auditions
        // that fixed wave at full level.
        let mut song = song_with_sample_and_waves(Target::Th3V05);
        song.patterns[0][0].rows[0].instrument = Some(2); // fixed wave for ch0
        song.patterns[0][0].rows[0].volume = Some(3);
        song.patterns[0][0].rows[1].instrument = Some(1); // sample cell
        song.patterns[0][0].rows[1].volume = Some(0);
        let cursor = cursor_at(0, 1);
        assert_eq!(
            resolve_audition_for_target(AuditionSource::Pattern, cursor, &song, 0),
            Some(AuditionResolution::Play {
                instrument: 2,
                volume: 15,
            }),
            "0x05 plays the fixed wavetable instrument at full level"
        );
        // A list/editor audition keeps the selected instrument's fixed volume.
        assert_eq!(
            resolve_audition_for_target(AuditionSource::List, cursor, &song, 1),
            Some(AuditionResolution::Play {
                instrument: 1,
                volume: 9,
            })
        );
    }

    #[test]
    fn target_audition_0x05_without_a_channel_wave_keeps_a_sample_silent() {
        // Channel 0 only ever references the sample: 0x05 has nothing to fix on
        // that channel and no PCM channel, so the grid audition stays silent.
        let mut song = Song::new(Target::Th3V05);
        song.samples.push(SongSample {
            name: "pcm".into(),
            data: vec![5, 9, 21, 0],
            source: None,
            loop_start: None,
        });
        song.instruments.push(Instrument {
            name: "pcm".into(),
            source: InstrumentSource::Sample(0),
            volume: 12,
        });
        song.patterns[0][0].rows[0].instrument = Some(1);
        let cursor = cursor_at(0, 0);
        match resolve_audition_for_target(AuditionSource::Pattern, cursor, &song, 0) {
            Some(AuditionResolution::Silent { reason }) => {
                assert!(reason.contains("0x05 has no PCM channel"), "hint: {reason}")
            }
            other => panic!("expected a silent sample audition, got {other:?}"),
        }
        // The right-hand panels still preview the sample with its own volume.
        assert_eq!(
            resolve_audition_for_target(AuditionSource::List, cursor, &song, 1),
            Some(AuditionResolution::Play {
                instrument: 1,
                volume: 12,
            })
        );
    }

    #[test]
    fn target_audition_0x03_keeps_samples_silent_in_the_grid() {
        let mut song = song_with_sample_and_waves(Target::Th3V03);
        song.patterns[0][0].rows[0].instrument = Some(1);
        let cursor = cursor_at(0, 0);
        match resolve_audition_for_target(AuditionSource::Pattern, cursor, &song, 0) {
            Some(AuditionResolution::Silent { reason }) => {
                assert!(reason.contains("0x03 has no PCM channel"), "hint: {reason}");
                assert!(reason.contains("sample instrument"), "hint: {reason}");
            }
            other => panic!("0x03 has no PCM channel, got {other:?}"),
        }
        // A wavetable cell still sounds with the cell → running volume chain.
        song.patterns[0][0].rows[1].instrument = Some(2);
        song.patterns[0][0].rows[1].volume = Some(6);
        assert_eq!(
            resolve_audition_for_target(AuditionSource::Pattern, cursor_at(0, 1), &song, 0),
            Some(AuditionResolution::Play {
                instrument: 2,
                volume: 6,
            })
        );
        // A list/editor preview stays target-unrestricted.
        assert_eq!(
            resolve_audition_for_target(AuditionSource::List, cursor, &song, 1),
            Some(AuditionResolution::Play {
                instrument: 1,
                volume: 9,
            })
        );
    }

    #[test]
    fn target_audition_0x04_and_0x06_sound_samples_only_on_channel_2() {
        for target in [Target::Th3V04, Target::Th3V06] {
            let mut song = song_with_sample_and_waves(target);
            for ch in 0..3 {
                song.patterns[ch][0].rows[0].instrument = Some(1);
                song.patterns[ch][0].rows[0].volume = Some(11);
            }
            for ch in [0usize, 1] {
                match resolve_audition_for_target(
                    AuditionSource::Pattern,
                    cursor_at(ch, 0),
                    &song,
                    0,
                ) {
                    Some(AuditionResolution::Silent { reason }) => assert!(
                        reason.contains("PCM samples only export on channel 3 (CH2)"),
                        "{target:?} ch{ch}: {reason}"
                    ),
                    other => panic!("{target:?} ch{ch}: expected silent, got {other:?}"),
                }
            }
            // Channel index 2 is the PCM channel: the sample sounds at the cell
            // volume (frequencies/increments come from the target's tables).
            assert_eq!(
                resolve_audition_for_target(AuditionSource::Pattern, cursor_at(2, 0), &song, 0),
                Some(AuditionResolution::Play {
                    instrument: 1,
                    volume: 11,
                })
            );
            // Wavetables still sound on every channel, with the cell volume.
            song.patterns[0][0].rows[1].instrument = Some(2);
            song.patterns[0][0].rows[1].volume = Some(5);
            assert_eq!(
                resolve_audition_for_target(AuditionSource::Pattern, cursor_at(0, 1), &song, 0),
                Some(AuditionResolution::Play {
                    instrument: 2,
                    volume: 5,
                })
            );
            // The lists/editors stay target-unrestricted wherever the cursor is.
            assert_eq!(
                resolve_audition_for_target(AuditionSource::List, cursor_at(0, 0), &song, 1),
                Some(AuditionResolution::Play {
                    instrument: 1,
                    volume: 9,
                })
            );
        }
    }

    // --- Key audition vs hex columns --------------------------------------

    /// An app whose pattern grid owns the keyboard, with the cursor on `field`.
    fn grid_app(field: usize, edit_mode: bool) -> OliTrackerApp {
        let mut app = blank();
        app.focus = EditFocus::Pattern;
        app.windows.pattern = true;
        app.audition_source = AuditionSource::Pattern;
        app.edit_mode = edit_mode;
        app.cursor = PatternCursor { row: 0, field };
        app
    }

    #[test]
    fn note_keys_audition_only_on_the_note_column() {
        use egui::Key;
        // Note column: both edit modes audition (only the write needs EDIT ON).
        for edit_mode in [true, false] {
            let app = grid_app(0, edit_mode);
            for key in [Key::C, Key::D, Key::E, Key::B, Key::Z, Key::Q] {
                assert!(app.key_auditions(key), "{key:?} on the note column");
            }
            for key in [Key::Num2, Key::Num3, Key::Num5, Key::Num6, Key::Num7] {
                assert!(
                    app.key_auditions(key),
                    "{key:?} is a piano key of the upper row"
                );
            }
            // Hex-only keys are not piano keys at all.
            for key in [Key::A, Key::F, Key::Num0, Key::Num9] {
                assert!(!app.key_auditions(key), "{key:?} is not a piano key");
            }
        }
        // Hex columns: nothing auditions. The shared keys are digits (or nothing
        // with EDIT OFF), and note-only keys never play here either.
        for field in [1usize, 2, 3, 4] {
            for edit_mode in [true, false] {
                let app = grid_app(field, edit_mode);
                for key in [
                    Key::C,
                    Key::D,
                    Key::E,
                    Key::B,
                    Key::Num2,
                    Key::Num3,
                    Key::Num5,
                    Key::Num6,
                    Key::Num7,
                    Key::Z,
                    Key::Q,
                    Key::U,
                ] {
                    assert!(
                        !app.key_auditions(key),
                        "{key:?} on field {field} (edit_mode {edit_mode}) must stay silent"
                    );
                }
            }
        }
    }

    #[test]
    fn note_keys_keep_auditioning_outside_the_pattern_grid() {
        use egui::Key;
        let hex_field = 1; // instrument column
        // Orders has the keyboard: the pattern cursor column is irrelevant.
        let mut app = grid_app(hex_field, true);
        app.focus = EditFocus::Orders;
        assert!(app.key_auditions(Key::C));

        // The pattern window is closed: no column to route by.
        let mut app = grid_app(hex_field, true);
        app.windows.pattern = false;
        assert!(app.key_auditions(Key::C));
    }

    #[test]
    fn a_list_audition_source_does_not_lift_the_hex_column_gate() {
        // Clicking a list item or an editor makes the selected instrument the
        // audition source, but it does not take the keyboard away from the
        // pattern grid: typing still edits the grid, so the preview must follow
        // the cursor column (the audition source only picks *what* sounds).
        let mut app = grid_app(1, true); // instrument column
        app.audition_source = AuditionSource::List;
        assert!(
            !app.key_auditions(egui::Key::C),
            "the instrument column is a hex column even with a list audition source"
        );
        // On the note column the same key still auditions (the selected
        // instrument); only the column gate decides.
        let mut app = grid_app(0, true);
        app.audition_source = AuditionSource::List;
        assert!(app.key_auditions(egui::Key::C));
    }

    // --- Keyboard preview through the desktop frame path -------------------
    //
    // The preview must follow the same column routing as the pattern editor:
    // `windows::pattern::handle_input` writes a hex digit on the instrument,
    // volume and effect columns, so those key presses must not start a voice.
    // The audition source only picks *which* instrument/volume sounds. Signal:
    // a device-less `AudioShared` (`fake_audio`) installed as `audio`, so an
    // audition leaves an active voice in the preview bank (`PreviewBank`).

    /// An app whose pattern grid owns the keyboard, driven through full frames
    /// with a fake (device-less) preview bank and the cursor on `field`.
    fn preview_app(audition_source: AuditionSource, field: usize) -> (OliTrackerApp, egui::Context) {
        let mut app = blank();
        app.focus = EditFocus::Pattern;
        app.windows.pattern = true;
        app.audition_source = audition_source;
        app.edit_mode = true;
        app.cursor = cell(0, field);
        app.audio = Some(fake_audio(&app.song));
        (app, egui::Context::default())
    }

    /// Preview voices currently sounding in the fake preview bank.
    fn active_voices(app: &OliTrackerApp) -> usize {
        let shared = app.audio.as_ref().expect("fake audio");
        shared.lock().expect("lock fake audio").voices.active_count()
    }

    /// Emulated audition renders currently sounding in the fake mixer state.
    fn emulated_voices(app: &OliTrackerApp) -> usize {
        let shared = app.audio.as_ref().expect("fake audio");
        shared
            .lock()
            .expect("lock fake audio")
            .active_emulated_count()
    }

    #[test]
    fn pattern_letter_key_previews_and_writes_only_on_the_note_column() {
        // C is both a piano key (semitone 4) and hex 0xC.
        let (mut app, ctx) = preview_app(AuditionSource::Pattern, 0);
        press_frame(&mut app, &ctx, egui::Key::C);
        assert_eq!(active_voices(&app), 1, "the note column auditions");
        assert_eq!(
            cell_at(&app, 0).note,
            Some(app.octave * 12 + 4),
            "and writes the note"
        );
    }

    #[test]
    fn hex_only_letter_keys_stay_silent_and_unwritten_on_the_note_column() {
        // A and F are hex digits only: not piano keys, so the note column
        // neither previews nor writes them.
        for key in [egui::Key::A, egui::Key::F] {
            let (mut app, ctx) = preview_app(AuditionSource::Pattern, 0);
            press_frame(&mut app, &ctx, key);
            assert_eq!(active_voices(&app), 0, "{key:?} is not a piano key");
            assert_eq!(cell_at(&app, 0).note, None, "{key:?} writes no note");
        }
    }

    #[test]
    fn pattern_hex_columns_write_digits_and_never_start_a_preview() {
        // Instrument, volume, effect kind and effect parameter: every letter key
        // A..F is a digit there, and C/D/E/B are also piano keys — they must
        // never sound, whatever the audition source.
        let letters = [
            (egui::Key::A, 0x0A),
            (egui::Key::B, 0x0B),
            (egui::Key::C, 0x0C),
            (egui::Key::D, 0x0D),
            (egui::Key::E, 0x0E),
            (egui::Key::F, 0x0F),
        ];
        for source in [AuditionSource::Pattern, AuditionSource::List] {
            for (key, digit) in letters {
                for field in [1usize, 2, 3, 4] {
                    let (mut app, ctx) = preview_app(source, field);
                    press_frame(&mut app, &ctx, key);
                    assert_eq!(
                        active_voices(&app),
                        0,
                        "{source:?}: {key:?} on field {field} is a hex digit, not a preview"
                    );
                    let row = cell_at(&app, 0);
                    assert_eq!(row.note, None, "{source:?}: field {field} writes no note");
                    match app.field_kind(field) {
                        FieldKind::Instrument => {
                            assert_eq!(row.instrument, Some(digit), "{key:?} -> ins {digit:X}")
                        }
                        FieldKind::Volume => {
                            assert_eq!(row.volume, Some(digit), "{key:?} -> vol {digit:X}")
                        }
                        FieldKind::EffectKind(_) => assert_eq!(
                            row.effect_at(0).map(|e| e.kind),
                            Some(digit),
                            "{key:?} -> fx kind {digit:X}"
                        ),
                        FieldKind::EffectParam(_) => assert_eq!(
                            row.effect_at(0).map(|e| e.param),
                            Some(digit),
                            "{key:?} -> fx param {digit:X}"
                        ),
                        FieldKind::Note => panic!("field {field} is not a hex column"),
                    }
                }
            }
        }
    }

    #[test]
    fn preview_is_silenced_by_text_field_browser_and_modals() {
        // A focused text field owns the keyboard: no preview, no write.
        let (mut app, ctx) = preview_app(AuditionSource::Pattern, 0);
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("fake_text_field")));
        press_frame(&mut app, &ctx, egui::Key::C);
        assert_eq!(active_voices(&app), 0, "a text field keeps the key");
        assert_eq!(cell_at(&app, 0).note, None, "and the grid writes nothing");

        // The file browser owns the keyboard: no preview, no write.
        let (mut app, ctx) = preview_app(AuditionSource::Pattern, 0);
        app.request_discard(BlockedDiscard::Open); // clean song: opens at once
        assert!(app.browser.is_some());
        press_frame(&mut app, &ctx, egui::Key::C);
        assert_eq!(active_voices(&app), 0, "the file browser keeps the key");
        assert_eq!(cell_at(&app, 0).note, None, "and the grid writes nothing");

        // The yes/no confirmation modal owns the keyboard: no preview.
        let (mut app, ctx) = preview_app(AuditionSource::Pattern, 0);
        app.confirm = Some(ConfirmDialog {
            title: "Confirm".into(),
            message: "Sure?".into(),
            action: ConfirmAction::SetEffectColumns(1),
        });
        press_frame(&mut app, &ctx, egui::Key::C);
        assert_eq!(active_voices(&app), 0, "the confirm modal silences the preview");

        // The "save changes?" modal owns the keyboard: no preview.
        let (mut app, ctx) = preview_app(AuditionSource::Pattern, 0);
        app.push_undo(); // dirty
        app.request_discard(BlockedDiscard::New);
        assert!(app.save_changes.is_some());
        press_frame(&mut app, &ctx, egui::Key::C);
        assert_eq!(
            active_voices(&app),
            0,
            "the save-changes modal silences the preview"
        );

        // Orders has the keyboard (focus Orders): the key row keeps auditioning
        // as before — the column gate only applies while the pattern grid owns
        // the keyboard.
        let (mut app, ctx) = preview_app(AuditionSource::Pattern, 1);
        app.focus = EditFocus::Orders;
        press_frame(&mut app, &ctx, egui::Key::C);
        assert_eq!(
            active_voices(&app),
            1,
            "Orders keeps the pre-existing audition"
        );
    }

    // --- Target-faithful audition through the frame path -------------------

    #[test]
    fn grid_sample_audition_stays_silent_on_a_non_pcm_target_but_list_preview_sounds() {
        // 0x03: the grid audition must stay silent (the exporter emits no PCM
        // bytes) and leave the hint in the status bar.
        let (mut app, ctx) = preview_app(AuditionSource::Pattern, 0);
        app.edit_mode = false; // audition only: keep the cell's sample instrument
        app.song = song_with_sample_and_waves(Target::Th3V03);
        app.song.patterns[0][0].rows[0].instrument = Some(1);
        app.audio = Some(fake_audio(&app.song));
        press_frame(&mut app, &ctx, egui::Key::C);
        assert_eq!(
            active_voices(&app),
            0,
            "0x03 cannot export a sample from the grid"
        );
        let status = app.status.clone().unwrap_or_default();
        assert!(
            status.contains("0x03 has no PCM channel"),
            "the status explains the silence: {status}"
        );
        assert!(
            app.audition_status().contains("silent"),
            "the status-bar readout shows the silent resolution: {}",
            app.audition_status()
        );
        assert_eq!(app.current_audition(), None);

        // Same song/cursor, but the instrument list (or editor) is the audition
        // source: the preview is target-unrestricted and the sample sounds.
        let (mut app, ctx) = preview_app(AuditionSource::List, 0);
        app.edit_mode = false;
        app.song = song_with_sample_and_waves(Target::Th3V03);
        app.song.patterns[0][0].rows[0].instrument = Some(1);
        app.selection.instrument = 1;
        app.audio = Some(fake_audio(&app.song));
        press_frame(&mut app, &ctx, egui::Key::C);
        assert_eq!(
            active_voices(&app),
            1,
            "the right-hand panel preview keeps sounding"
        );
        assert_eq!(
            app.current_audition(),
            Some((1, 9)),
            "the list audition uses the selected sample instrument's fixed volume"
        );
    }

    #[test]
    fn grid_sample_audition_sounds_only_on_the_pcm_channel() {
        for target in [Target::Th3V04, Target::Th3V06] {
            let mut app = blank();
            app.song = song_with_sample_and_waves(target);
            for ch in 0..3 {
                app.song.patterns[ch][0].rows[0].instrument = Some(1);
            }
            app.audition_source = AuditionSource::Pattern;
            app.cursor = PatternCursor { row: 0, field: 0 };
            app.audio = Some(fake_audio(&app.song));
            // Channel 0 is wavetable-only on 0x04/0x06: silent + hint.
            assert_eq!(app.preview_note_on(48), None, "{target:?} ch0");
            assert!(
                app.status
                    .as_deref()
                    .unwrap_or_default()
                    .contains("PCM samples only export on channel 3 (CH2)"),
                "{target:?}: {:?}",
                app.status
            );
            assert_eq!(active_voices(&app), 0);
            // Channel index 2 is the PCM channel: the sample sounds.
            let fpc = app.fields_per_channel();
            app.cursor = PatternCursor {
                row: 0,
                field: 2 * fpc,
            };
            assert!(app.preview_note_on(48).is_some(), "{target:?} ch2");
            assert_eq!(active_voices(&app), 1, "{target:?}: the PCM channel sounds");
        }
    }

    #[test]
    fn set_target_resyncs_the_preview_bank_and_releases_held_voices() {
        let mut app = blank();
        app.audition_source = AuditionSource::Pattern;
        app.audio = Some(fake_audio(&app.song));
        let slot = app.preview_note_on(48).expect("a preview voice");
        app.held_keys.push((egui::Key::C, 48, slot, Some(0)));
        assert_eq!(active_voices(&app), 1);

        app.set_target(Target::Th3V04);

        assert!(
            app.held_keys.is_empty(),
            "the key-up has nothing left to release"
        );
        let shared = app.audio.as_ref().unwrap().lock().unwrap();
        assert_eq!(shared.voices.active_count(), 0, "held voices are cut");
        assert_eq!(
            shared.tick_cycles,
            measured_tick_cycles(&app.song, false),
            "the preview DAC clock follows the new target"
        );
        assert_eq!(shared.tick_cycles, 200.0, "0x04's measured DAC clock");
        let expected_freq = olitracker_core::engine::freq_table(Target::Th3V04);
        assert_eq!(
            shared.voices.freq(36),
            expected_freq[36],
            "the new target's frequency table is live"
        );
        assert_eq!(
            shared.voices.pcm_increment(51),
            0x1_0000,
            "a 0x04 song uses the canonical PCM increments"
        );
    }

    #[test]
    fn imported_0x06_sample_audition_uses_the_files_pcm_increments() {
        let mut app = blank();
        app.song = song_with_sample_and_waves(Target::Th3V06);
        app.song.patterns[2][0].rows[0].instrument = Some(1);
        let mut assets = olitracker_core::engine::authored_v06_assets(&app.song);
        assets.pcm_increments[48] = 0x2_0000;
        app.song.th3_v06 = Some(assets);
        assert_eq!(
            song_pcm_increments(&app.song)[48],
            0x2_0000,
            "the imported table wins"
        );
        assert_eq!(
            song_pcm_increments(&Song::new(Target::Th3V06))[51],
            0x1_0000,
            "an authored 0x06 song uses the canonical increments"
        );
        let fpc = app.fields_per_channel();
        app.cursor = PatternCursor {
            row: 0,
            field: 2 * fpc,
        };
        app.audition_source = AuditionSource::Pattern;
        app.audio = Some(fake_audio(&app.song));
        assert!(app.preview_note_on(48).is_some(), "ch2 sample sounds");
        let shared = app.audio.as_ref().unwrap().lock().unwrap();
        assert_eq!(
            shared.voices.pcm_increment(48),
            0x2_0000,
            "the imported 0x06 table drives the preview voice"
        );
    }

    // --- Emulated grid audition (decision 21 addendum) --------------------

    /// A grid-audition app on the emulated engine with a device-less mixer
    /// state whose song engine is stopped, so the audition output is the only
    /// thing sounding.
    fn emulated_preview_app(
        audition_source: AuditionSource,
        field: usize,
    ) -> (OliTrackerApp, egui::Context) {
        let (mut app, ctx) = preview_app(audition_source, field);
        app.engine_mode = EngineMode::Emulated;
        app.host_rate = 48_000;
        app.audio = Some(fake_audio_idle(&app.song));
        (app, ctx)
    }

    #[test]
    fn emulated_grid_audition_renders_the_note_through_the_catalog_player() {
        for (target, channel, instrument) in [
            (Target::Th3V03, 0usize, 0u8),
            (Target::Th3V04, 0, 0),
            (Target::Th3V06, 0, 0),
            (Target::Th3V04, 2, 1),
            (Target::Th3V06, 2, 1),
        ] {
            let mut app = blank();
            app.song = song_with_sample_and_waves(target);
            app.song.patterns[channel][0].rows[0].instrument = Some(instrument);
            app.song.patterns[channel][0].rows[0].volume = Some(15);
            app.audition_source = AuditionSource::Pattern;
            app.engine_mode = EngineMode::Emulated;
            app.host_rate = 48_000;
            let fpc = app.fields_per_channel();
            app.cursor = PatternCursor {
                row: 0,
                field: channel * fpc,
            };
            app.audio = Some(fake_audio_idle(&app.song));
            assert!(app.grid_uses_emulated_audition(), "{target:?}");

            let slot = app.preview_note_on(48).expect("an emulated audition voice");
            assert_eq!(slot, AuditionSlot::Emulated(0), "{target:?} ch{channel}");
            assert_eq!(emulated_voices(&app), 1, "{target:?} ch{channel}");
            assert_eq!(
                active_voices(&app),
                0,
                "{target:?}: nothing goes to the fast preview bank"
            );
            let shared = app.audio.as_ref().unwrap();
            let mut guard = shared.lock().unwrap();
            let rendered: Vec<u8> = (0..2_000).map(|_| guard.next_dac()).collect();
            assert!(
                rendered.iter().any(|&d| d > 0),
                "{target:?} ch{channel}: the catalog player rendered silence"
            );
        }
    }

    #[test]
    fn fast_preview_stays_for_lists_and_measured_mode() {
        // The right-hand lists audition the selected instrument: fast path even
        // in emulated mode.
        let mut app = blank();
        app.song = song_with_sample_and_waves(Target::Th3V06);
        app.audition_source = AuditionSource::List;
        app.selection.instrument = 0;
        app.engine_mode = EngineMode::Emulated;
        app.host_rate = 48_000;
        app.audio = Some(fake_audio_idle(&app.song));
        assert!(!app.grid_uses_emulated_audition(), "a list audition is not the grid");
        let slot = app.preview_note_on(48).expect("a fast preview voice");
        assert_eq!(slot, AuditionSlot::Preview(0));
        assert_eq!(active_voices(&app), 1);
        assert_eq!(emulated_voices(&app), 0);

        // The grid in measured mode is the fast path too.
        let mut app = blank();
        app.audition_source = AuditionSource::Pattern;
        app.engine_mode = EngineMode::Measured;
        app.host_rate = 48_000;
        app.audio = Some(fake_audio_idle(&app.song));
        assert!(!app.grid_uses_emulated_audition());
        let slot = app.preview_note_on(48).expect("a fast preview voice");
        assert_eq!(slot, AuditionSlot::Preview(0));
        assert_eq!(emulated_voices(&app), 0, "no render happens in measured mode");
    }

    #[test]
    fn emulated_grid_audition_key_up_drops_the_render() {
        let mut app = blank();
        app.song = authored_song(Target::Th3V04);
        app.audition_source = AuditionSource::Pattern;
        app.engine_mode = EngineMode::Emulated;
        app.host_rate = 48_000;
        app.audio = Some(fake_audio_idle(&app.song));
        let slot = app.preview_note_on(48).expect("an emulated audition voice");
        app.held_keys.push((egui::Key::C, 48, slot, Some(0)));
        assert_eq!(emulated_voices(&app), 1, "the render is sounding");
        // A stale key-up for another note must not cut it.
        app.preview_note_off(slot, 49);
        assert_eq!(emulated_voices(&app), 1);
        app.preview_note_off(slot, 48);
        assert_eq!(emulated_voices(&app), 0, "the key-up drops the render");
        assert!(
            app.audio.as_ref().unwrap().lock().unwrap().is_silent(),
            "nothing is left sounding"
        );
    }

    #[test]
    fn switching_the_engine_mode_cuts_the_held_emulated_audition() {
        let mut app = blank();
        app.audition_source = AuditionSource::Pattern;
        app.host_rate = 48_000;
        app.audio = Some(fake_audio_idle(&app.song));
        app.set_engine_mode(EngineMode::Emulated);
        let slot = app.preview_note_on(48).expect("an emulated audition voice");
        app.held_keys.push((egui::Key::C, 48, slot, Some(0)));
        assert_eq!(emulated_voices(&app), 1);

        app.set_engine_mode(EngineMode::Measured);
        assert!(
            app.held_keys.is_empty(),
            "the key-up has nothing left to release"
        );
        assert_eq!(emulated_voices(&app), 0, "the emulated render is dropped");
        assert_eq!(active_voices(&app), 0);
    }

    #[test]
    fn muting_a_channel_drops_its_emulated_audition() {
        let mut app = blank();
        app.song = authored_song(Target::Th3V04);
        app.audition_source = AuditionSource::Pattern;
        app.engine_mode = EngineMode::Emulated;
        app.host_rate = 48_000;
        app.audio = Some(fake_audio_idle(&app.song));
        let slot = app.preview_note_on(48).expect("an emulated audition voice");
        app.held_keys.push((egui::Key::C, 48, slot, Some(0)));
        assert_eq!(emulated_voices(&app), 1);

        app.toggle_mute(0);
        assert!(app.held_keys.is_empty(), "the muted channel's note is forgotten");
        assert_eq!(emulated_voices(&app), 0, "the muted channel's render is cut");
    }

    #[test]
    fn a_failed_emulated_audition_render_falls_back_to_the_fast_voice() {
        // A 30 000-byte sample pushes the 0x04 payload past its 0x6F00 window, so
        // the catalog player refuses the mini song: the status line reports it
        // and the key press still sounds on the fast preview voice.
        let mut app = blank();
        let mut song = song_with_sample_and_waves(Target::Th3V04);
        song.samples[0].data = vec![7u8; 30_000];
        song.patterns[2][0].rows[0].instrument = Some(1);
        app.song = song;
        app.audition_source = AuditionSource::Pattern;
        app.engine_mode = EngineMode::Emulated;
        app.host_rate = 48_000;
        let fpc = app.fields_per_channel();
        app.cursor = PatternCursor {
            row: 0,
            field: 2 * fpc,
        };
        app.audio = Some(fake_audio_idle(&app.song));

        let slot = app.preview_note_on(48).expect("the fast voice stands in");
        assert_eq!(slot, AuditionSlot::Preview(0), "the fallback is a preview voice");
        let status = app.status.clone().unwrap_or_default();
        assert!(
            status.contains("emulated 0x04 audition failed"),
            "the render failure is reported: {status}"
        );
        assert!(
            status.contains("fast preview"),
            "the status names the fallback: {status}"
        );
        assert_eq!(emulated_voices(&app), 0, "no emulated voice was opened");
        assert_eq!(active_voices(&app), 1, "the key press still sounds");
    }

    #[test]
    fn emulated_grid_audition_keeps_the_silence_gates_first() {
        // 0x03 has no PCM channel: the target gate fires before any emulator
        // work, so nothing is rendered and the status carries the hint.
        let mut app = blank();
        app.song = song_with_sample_and_waves(Target::Th3V03);
        app.song.patterns[0][0].rows[0].instrument = Some(1);
        app.audition_source = AuditionSource::Pattern;
        app.engine_mode = EngineMode::Emulated;
        app.host_rate = 48_000;
        app.audio = Some(fake_audio_idle(&app.song));
        assert_eq!(app.preview_note_on(48), None);
        assert_eq!(emulated_voices(&app), 0, "no render for a silent resolution");
        assert_eq!(active_voices(&app), 0);
        let status = app.status.clone().unwrap_or_default();
        assert!(status.contains("0x03 has no PCM channel"), "{status}");

        // A muted channel is gated before the emulator too.
        let mut app = blank();
        app.audition_source = AuditionSource::Pattern;
        app.engine_mode = EngineMode::Emulated;
        app.host_rate = 48_000;
        app.audio = Some(fake_audio_idle(&app.song));
        app.toggle_mute(0);
        assert_eq!(app.preview_note_on(48), None);
        assert_eq!(emulated_voices(&app), 0, "a muted channel renders nothing");
        assert!(
            app.status.as_deref().unwrap_or_default().contains("CH1 is muted"),
            "{:?}",
            app.status
        );
    }

    #[test]
    fn emulated_grid_audition_key_press_and_release_through_a_frame() {
        let (mut app, ctx) = emulated_preview_app(AuditionSource::Pattern, 0);
        press_frame(&mut app, &ctx, egui::Key::C);
        assert_eq!(emulated_voices(&app), 1, "the grid key press renders the note");
        assert_eq!(active_voices(&app), 0, "and skips the fast preview bank");
        assert_eq!(
            app.held_keys.len(),
            1,
            "the held key remembers the emulated slot"
        );
        assert!(matches!(app.held_keys[0].2, AuditionSlot::Emulated(_)));

        release_key_frame(&mut app, &ctx, egui::Key::C);
        assert!(app.held_keys.is_empty());
        assert_eq!(emulated_voices(&app), 0, "the key-up drops the render");
    }

    // --- Real-frame harness: the same order as `eframe::App::update` ------
    //
    // `eframe::Frame` is not constructible outside eframe, so `update` forwards to
    // `OliTrackerApp::frame`; these tests drive that, i.e. audition keys, then the
    // menu/panels/editors, then the pattern window (where `handle_input` runs), so
    // they reproduce the desktop path instead of calling `handle_input` alone.

    /// Run one **full frame** with `events`, drawing every panel, and return
    /// everything egui produced. `platform_output.copied_text` is the text
    /// egui-winit writes to the OS clipboard after the frame.
    /// `close` delivers a window close request (X / Alt+F4) to the frame.
    fn frame_output(
        app: &mut OliTrackerApp,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        close: bool,
    ) -> egui::FullOutput {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            focused: true,
            events,
            ..Default::default()
        };
        if close {
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .expect("the ROOT viewport is in the default RawInput")
                .events
                .push(egui::ViewportEvent::Close);
        }
        ctx.run(input, |ctx| app.frame(ctx))
    }

    /// Run one frame with `events` and return the viewport commands it sent.
    fn frame_commands(
        app: &mut OliTrackerApp,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        close: bool,
    ) -> Vec<egui::ViewportCommand> {
        frame_output(app, ctx, events, close)
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|viewport| viewport.commands.clone())
            .unwrap_or_default()
    }

    fn run_frame(app: &mut OliTrackerApp, ctx: &egui::Context, events: Vec<egui::Event>) {
        let _ = frame_commands(app, ctx, events, false);
    }

    fn key_event(key: egui::Key) -> egui::Event {
        key_event_mod(key, egui::Modifiers::default())
    }

    /// A key-press event with explicit modifiers (e.g. Alt+Arrow).
    fn key_event_mod(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    /// One frame that presses `key` once.
    fn press_frame(app: &mut OliTrackerApp, ctx: &egui::Context, key: egui::Key) {
        run_frame(app, ctx, vec![key_event(key)]);
    }

    /// One frame that releases `key` (the key-up half of a held note).
    fn release_key_frame(app: &mut OliTrackerApp, ctx: &egui::Context, key: egui::Key) {
        run_frame(
            app,
            ctx,
            vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: egui::Modifiers::default(),
            }],
        );
    }

    /// Channel 0, `row`, in the order shown.
    fn cell_at(app: &OliTrackerApp, row: usize) -> olitracker_core::song::Row {
        let pat = app.pattern_of(0).unwrap();
        app.song.row(0, pat, row).unwrap().clone()
    }

    // --- Keyboard clipboard (Ctrl+C/X/V) through the desktop frame path -----
    //
    // egui-winit 0.27 turns Ctrl+C/X into `Event::Copy`/`Event::Cut`
    // unconditionally, but Ctrl+V only becomes `Event::Paste(text)` when the OS
    // clipboard holds non-empty text (`on_keyboard_input` reads the clipboard and
    // returns without pushing an event when it is empty). After the frame,
    // `platform_output.copied_text` is what egui-winit stores in the OS
    // clipboard. `OsClipboard` models that bridge across frames so the tests
    // exercise the same sequence as the desktop app: Ctrl+C frame -> OS clipboard
    // -> Ctrl+V frame.

    /// The OS clipboard as egui-winit keeps it between frames.
    #[derive(Default)]
    struct OsClipboard(String);

    impl OsClipboard {
        /// Store `copied_text` after a frame, exactly like
        /// `egui_winit::State::handle_platform_output` (non-empty only).
        fn sync(&mut self, output: &egui::FullOutput) {
            if !output.platform_output.copied_text.is_empty() {
                self.0 = output.platform_output.copied_text.clone();
            }
        }

        /// The event egui-winit pushes for a Ctrl+V key press, if any.
        fn paste_event(&self) -> Option<egui::Event> {
            let contents = self.0.replace("\r\n", "\n");
            if contents.is_empty() {
                None
            } else {
                Some(egui::Event::Paste(contents))
            }
        }
    }

    /// Select a 2x2 note+instrument block on channel 0, rows 0..=1, in the grid.
    fn two_by_two_selection(app: &mut OliTrackerApp) {
        set_row(app, 0, 0, Some(60), Some(0x12), Some(5), Some((0x0D, 0x03)));
        set_row(app, 0, 1, Some(62), Some(0x34), Some(6), Some((0xF0, 0x04)));
        app.focus = EditFocus::Pattern;
        app.anchor = Some(cell(0, 0));
        app.cursor = cell(1, 1);
    }

    #[test]
    fn ctrl_c_publishes_the_copied_block_to_the_platform_clipboard() {
        let ctx = egui::Context::default();
        let mut app = blank();
        two_by_two_selection(&mut app);
        run_frame(&mut app, &ctx, vec![]);
        let out = frame_output(&mut app, &ctx, vec![egui::Event::Copy], false);
        assert_eq!(
            app.clipboard,
            vec![vec![Some(60), Some(0x12)], vec![Some(62), Some(0x34)]],
            "Ctrl+C still fills the in-app block clipboard"
        );
        assert!(
            !out.platform_output.copied_text.is_empty(),
            "Ctrl+C must publish the block as text on the OS clipboard: \
             egui-winit only turns Ctrl+V into Event::Paste when it is non-empty"
        );
    }

    #[test]
    fn ctrl_x_cuts_to_the_platform_clipboard_and_ctrl_v_restores_it() {
        let ctx = egui::Context::default();
        let mut os = OsClipboard::default();
        let mut app = blank();
        two_by_two_selection(&mut app);
        os.sync(&frame_output(&mut app, &ctx, vec![], false));
        os.sync(&frame_output(&mut app, &ctx, vec![egui::Event::Cut], false));
        assert_eq!(app.field_at(0, 0), None, "Ctrl+X clears the source note");
        assert_eq!(app.field_at(0, 1), None, "Ctrl+X clears the source instrument");
        assert_eq!(app.field_at(1, 0), None);
        assert_eq!(app.field_at(1, 1), None);
        assert_eq!(
            app.cursor,
            cell(1, 1),
            "Ctrl+X leaves the cursor on the cut block"
        );

        // Move to another field and press Ctrl+V (desktop bridge).
        app.anchor = None;
        app.cursor = cell(10, 0);
        let paste = os
            .paste_event()
            .expect("Ctrl+X published the block as OS clipboard text");
        os.sync(&frame_output(&mut app, &ctx, vec![paste], false));
        assert_eq!(app.field_at(10, 0), Some(60), "cut block restored at target");
        assert_eq!(app.field_at(10, 1), Some(0x12));
        assert_eq!(app.field_at(11, 0), Some(62));
        assert_eq!(app.field_at(11, 1), Some(0x34));
        assert_eq!(
            app.cursor,
            cell(12, 0),
            "Ctrl+V lands the cursor one row past the pasted block"
        );
    }

    #[test]
    fn ctrl_c_then_ctrl_v_roundtrips_through_the_platform_clipboard() {
        let ctx = egui::Context::default();
        let mut os = OsClipboard::default();
        let mut app = blank();
        two_by_two_selection(&mut app);
        os.sync(&frame_output(&mut app, &ctx, vec![], false));
        os.sync(&frame_output(&mut app, &ctx, vec![egui::Event::Copy], false));
        assert_eq!(
            app.clipboard,
            vec![vec![Some(60), Some(0x12)], vec![Some(62), Some(0x34)]],
            "the selected block was copied"
        );

        // Move to another field and press Ctrl+V: the desktop bridge turns the
        // OS clipboard into Event::Paste only because Copy published it.
        app.anchor = None;
        app.cursor = cell(10, 0);
        let paste = os
            .paste_event()
            .expect("Ctrl+C published the copied block to the OS clipboard");
        os.sync(&frame_output(&mut app, &ctx, vec![paste], false));
        assert_eq!(app.field_at(10, 0), Some(60), "block col 0 at the target field");
        assert_eq!(app.field_at(10, 1), Some(0x12), "block col 1 next to it");
        assert_eq!(app.field_at(11, 0), Some(62));
        assert_eq!(app.field_at(11, 1), Some(0x34));
        assert_eq!(
            app.cursor,
            cell(12, 0),
            "the cursor lands one row after the pasted block, on the target field"
        );
    }

    #[test]
    fn ctrl_v_pastes_the_block_and_puts_the_cursor_one_row_below_it() {
        let ctx = egui::Context::default();
        let mut app = blank();
        two_by_two_selection(&mut app);
        app.copy_selection();
        // Move to another field (instrument column, row 4) and paste.
        app.anchor = None;
        app.cursor = cell(4, 1);
        run_frame(&mut app, &ctx, vec![]);
        // The block's instrument column lands in the target row's volume field,
        // so keep those bytes inside the volume domain (0..=15) to avoid the
        // model clamp asserting on a cross-column paste artefact.
        run_frame(&mut app, &ctx, vec![egui::Event::Paste("3C 0C\n3E 0E".into())]);
        // Columns are pasted relative to the target field (instrument column).
        assert_eq!(app.field_at(4, 1), Some(60));
        assert_eq!(app.field_at(4, 2), Some(0x0C));
        assert_eq!(app.field_at(5, 1), Some(62));
        assert_eq!(app.field_at(5, 2), Some(0x0E));
        assert_eq!(
            app.cursor,
            cell(6, 1),
            "two pasted rows: the cursor advances two rows, same field"
        );
    }

    #[test]
    fn ctrl_v_of_a_single_cell_moves_the_cursor_down_one_row() {
        let ctx = egui::Context::default();
        let mut app = blank();
        set_row(&mut app, 0, 0, Some(60), Some(0x12), Some(5), Some((0x0D, 0x03)));
        app.focus = EditFocus::Pattern;
        app.cursor = cell(0, 0);
        app.copy_selection();
        app.cursor = cell(10, 1);
        run_frame(&mut app, &ctx, vec![]);
        run_frame(&mut app, &ctx, vec![egui::Event::Paste("3C".into())]);
        assert_eq!(
            app.field_at(10, 1),
            Some(60),
            "the copied note cell pasted into the target instrument field"
        );
        assert_eq!(app.cursor, cell(11, 1), "one pasted row: one row down");
    }

    #[test]
    fn ctrl_v_at_the_last_row_clamps_the_cursor_to_the_grid() {
        let ctx = egui::Context::default();
        let mut app = blank();
        two_by_two_selection(&mut app);
        app.copy_selection();
        let last = app.song.pattern_length - 1;
        app.anchor = None;
        app.cursor = cell(last, 0);
        run_frame(&mut app, &ctx, vec![]);
        run_frame(&mut app, &ctx, vec![egui::Event::Paste("3C 12\n3E 34".into())]);
        assert_eq!(app.field_at(last, 0), Some(60), "the first row still lands");
        assert_eq!(
            app.field_at(last - 1, 0),
            None,
            "the second row is clipped away"
        );
        assert_eq!(
            app.cursor,
            cell(last, 0),
            "the cursor never leaves the last pattern row"
        );
    }

    #[test]
    fn clipboard_text_roundtrips_and_rejects_unrelated_text() {
        let block = vec![vec![Some(0x3C), None], vec![None, Some(0x34)]];
        let text = clipboard_text(&block);
        assert_eq!(text, "3C ..\n.. 34", "hex cells, `..` for empty cells");
        assert_eq!(parse_clipboard_text(&text), Some(block.clone()));
        // CRLF (a Windows text editor) and a trailing newline are tolerated,
        // and the grid's `...` empty-note placeholder reads as an empty cell.
        assert_eq!(
            parse_clipboard_text("3c ..\r\n... 34\r\n"),
            Some(block),
            "case-insensitive hex, CRLF, trailing newline, `...` placeholder"
        );
        // Anything that is not a hex block is rejected, so unrelated text
        // never replaces the in-app block clipboard.
        assert_eq!(parse_clipboard_text("https://example.com"), None);
        assert_eq!(parse_clipboard_text("3C hello"), None);
        assert_eq!(parse_clipboard_text(""), None);
    }

    #[test]
    fn keyboard_clipboard_is_gated_by_text_fields_and_dialogs() {
        let shortcuts = || {
            vec![
                egui::Event::Copy,
                egui::Event::Cut,
                egui::Event::Paste("3C 12".into()),
            ]
        };
        // The app every blocked case starts from: a filled source cell, a
        // non-empty block clipboard, and the cursor on an empty cell.
        let blocked_app = || {
            let mut app = blank();
            set_row(&mut app, 0, 0, Some(60), Some(0x12), Some(5), Some((0x0D, 0x03)));
            app.focus = EditFocus::Pattern;
            app.clipboard = vec![vec![Some(60), Some(0x12)]];
            app.cursor = cell(4, 0);
            app
        };
        let assert_untouched = |app: &OliTrackerApp, label: &str| {
            assert_eq!(
                app.clipboard,
                vec![vec![Some(60), Some(0x12)]],
                "{label}: the block clipboard is not replaced"
            );
            assert_eq!(
                app.field_at(0, 0),
                Some(60),
                "{label}: Ctrl+X does not clear the source"
            );
            assert_eq!(
                app.field_at(4, 0),
                None,
                "{label}: Ctrl+V does not paste into the grid"
            );
            assert_eq!(app.cursor, cell(4, 0), "{label}: the cursor does not move");
        };

        // 1. A focused text field keeps the clipboard events.
        let ctx = egui::Context::default();
        let mut app = blocked_app();
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("fake_text_field")));
        let out = frame_output(&mut app, &ctx, shortcuts(), false);
        assert_untouched(&app, "text field");
        assert!(
            out.platform_output.copied_text.is_empty(),
            "text field: nothing is published to the OS clipboard"
        );

        // 2. The file browser owns the keyboard.
        let ctx = egui::Context::default();
        let mut app = blocked_app();
        app.request_discard(BlockedDiscard::Open); // clean song: opens at once
        assert!(app.browser.is_some());
        let out = frame_output(&mut app, &ctx, shortcuts(), false);
        assert_untouched(&app, "file browser");
        assert!(out.platform_output.copied_text.is_empty());

        // 3. The "save changes?" modal owns the keyboard.
        let ctx = egui::Context::default();
        let mut app = blocked_app();
        app.push_undo(); // dirty
        app.request_discard(BlockedDiscard::New);
        assert!(app.save_changes.is_some());
        let out = frame_output(&mut app, &ctx, shortcuts(), false);
        assert_untouched(&app, "save changes modal");
        assert!(out.platform_output.copied_text.is_empty());

        // 4. The yes/no confirmation modal owns the keyboard.
        let ctx = egui::Context::default();
        let mut app = blocked_app();
        app.confirm = Some(ConfirmDialog {
            title: "Confirm".into(),
            message: "Sure?".into(),
            action: ConfirmAction::SetEffectColumns(1),
        });
        let out = frame_output(&mut app, &ctx, shortcuts(), false);
        assert_untouched(&app, "confirm modal");
        assert!(out.platform_output.copied_text.is_empty());

        // 5. Orders focus with a half-typed order byte and an Enter play mode:
        // the clipboard shortcuts never write an order byte, never start or stop
        // playback and never change the Enter selection.
        let ctx = egui::Context::default();
        let mut app = blank();
        app.song.orders = vec![[0, 0, 0]; 3];
        app.host_rate = 48_000;
        app.audio = Some(fake_audio(&app.song));
        app.focus = EditFocus::Orders;
        app.enter_play_mode = EnterPlayMode::Order;
        app.order_typed = Some(1);
        app.clipboard = vec![vec![Some(60)]];
        app.cursor = cell(0, 0);
        run_frame(&mut app, &ctx, vec![]);
        run_frame(
            &mut app,
            &ctx,
            vec![
                egui::Event::Cut,
                egui::Event::Copy,
                egui::Event::Paste("11".into()),
            ],
        );
        assert_eq!(
            app.song.orders,
            vec![[0, 0, 0]; 3],
            "no order byte is written or pasted"
        );
        assert!(!app.playing, "the clipboard shortcuts never start playback");
        assert_eq!(
            app.enter_play_mode,
            EnterPlayMode::Order,
            "the Enter selection is untouched"
        );
    }

    // (a) No earlier code consumes the digit: `handle_audition_keys` only reads the
    // events and the panel widgets never take an unfocused digit, so the key still
    // reaches `handle_input`. (d) `wants_keyboard_input()` is false: the grid click
    // surrenders any DragValue focus and no widget holds focus here. (c) The
    // cursor's logical column matches the drawn column (`fields_per_channel` and
    // `field_kind` are the same functions the grid uses: note/in/vl then a
    // kind/param pair per effect column). The cause was (b), the volume write
    // itself - see `enter_hex`.

    #[test]
    fn volume_column_takes_a_hex_digit_on_an_empty_cell() {
        let ctx = egui::Context::default();
        let mut app = blank();
        app.cursor = PatternCursor { row: 1, field: 2 };
        run_frame(&mut app, &ctx, vec![]);
        assert_eq!(app.field_kind(app.cursor_local()), FieldKind::Volume);
        press_frame(&mut app, &ctx, egui::Key::C);
        let row = cell_at(&app, 1);
        assert_eq!(row.volume, Some(12), "empty cell: C = 0xC");
        assert_eq!(row.note, None, "a hex column never writes a note");
        assert_eq!(row.instrument, None);
    }

    #[test]
    fn volume_column_takes_a_hex_digit_after_a_typed_note() {
        // The desktop repro: a note entry used to stamp the instrument's default
        // volume (15) and the old `(cur << 4 | digit).min(15)` turned every later
        // keystroke back into 15, so the column looked dead. Now the typed note
        // leaves the volume empty (inherit) and steps the cursor down one row; the
        // volume column still sets one nibble per hex key.
        let ctx = egui::Context::default();
        let mut app = blank();
        app.cursor = PatternCursor { row: 1, field: 0 };
        run_frame(&mut app, &ctx, vec![]);
        press_frame(&mut app, &ctx, egui::Key::C);
        let typed = cell_at(&app, 1);
        assert_eq!(typed.note, Some(app.octave * 12 + 4));
        assert_eq!(typed.volume, None, "no instrument volume is stamped");
        assert_eq!(app.cursor.row, 2, "the note entry advanced one row");

        // Walk back up to the typed row and across to its volume column with the
        // real arrow path.
        press_frame(&mut app, &ctx, egui::Key::ArrowUp);
        assert_eq!(app.cursor.row, 1);
        press_frame(&mut app, &ctx, egui::Key::ArrowRight);
        press_frame(&mut app, &ctx, egui::Key::ArrowRight);
        assert_eq!(app.field_kind(app.cursor_local()), FieldKind::Volume);

        press_frame(&mut app, &ctx, egui::Key::Num5);
        assert_eq!(
            cell_at(&app, 1).volume,
            Some(5),
            "5 on an empty (inherited) volume"
        );
        press_frame(&mut app, &ctx, egui::Key::Num0);
        assert_eq!(cell_at(&app, 1).volume, Some(0), "0 is a real volume");
        press_frame(&mut app, &ctx, egui::Key::F);
        assert_eq!(cell_at(&app, 1).volume, Some(15));
        assert_eq!(cell_at(&app, 1).note, typed.note, "the note is untouched");
    }

    #[test]
    fn volume_column_takes_a_hex_digit_with_a_note_and_no_instrument() {
        let ctx = egui::Context::default();
        let mut app = blank();
        let pat = app.pattern_of(0).unwrap();
        app.song.row_mut(0, pat, 2).unwrap().note = Some(40);
        app.cursor = PatternCursor { row: 2, field: 2 };
        run_frame(&mut app, &ctx, vec![]);
        press_frame(&mut app, &ctx, egui::Key::Num7);
        let row = cell_at(&app, 2);
        assert_eq!(row.volume, Some(7));
        assert_eq!(row.instrument, None, "no instrument is invented");
    }

    #[test]
    fn instrument_column_still_shifts_a_byte_by_one_nibble() {
        // The volume field is a single nibble; the instrument byte keeps the
        // tracker shift, so a regression on one must not "fix" the other.
        let ctx = egui::Context::default();
        let mut app = blank();
        app.cursor = PatternCursor { row: 1, field: 1 };
        run_frame(&mut app, &ctx, vec![]);
        press_frame(&mut app, &ctx, egui::Key::Num1);
        press_frame(&mut app, &ctx, egui::Key::Num2);
        assert_eq!(cell_at(&app, 1).instrument, Some(0x12));
    }


    /// A unique temp path for one test (no fixtures, no new dependency).
    fn temp_wav(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("olitracker_test_{}_{name}.wav", std::process::id()))
    }

    #[test]
    fn import_wav_adds_a_source_sample_and_one_undo_step() {
        let path = temp_wav("import_ok");
        // 0.1 s at 22.05 kHz -> 500 bytes at the 5 kHz PCM tick rate.
        let frames = 2_205usize;
        let floats: Vec<f32> = (0..frames)
            .map(|i| ((i % 100) as f32 / 100.0) - 0.5)
            .collect();
        let bytes = wav::to_wav_mono16(&floats, 22_050);
        std::fs::write(&path, &bytes).expect("write the synthetic WAV");

        let mut app = blank();
        assert!(app.undo.depth() == 0, "nothing to undo yet");
        let idx = app.import_wav(&path).expect("import succeeds");
        assert_eq!(idx, 0);
        assert_eq!(app.selection.sample, 0, "the imported sample is selected");
        assert_eq!(app.undo.depth(), 1, "one undo snapshot per import");

        let rate = song_pcm_rate(&app.song);
        let profile = app.song.target.profile();
        let sample = &app.song.samples[0];
        assert_eq!(sample.source.as_ref().unwrap().rate_hz, 22_050, "rate kept");
        assert_eq!(sample.source.as_ref().unwrap().samples.len(), frames);
        assert_eq!(sample.name, path.file_stem().unwrap().to_string_lossy());
        assert_eq!(
            resolved_sample_data(sample, &profile, rate).len(),
            frames * rate as usize / 22_050,
            "the DAC cache is derived at the target PCM rate"
        );
        assert_eq!(
            sample.data,
            resolved_sample_data(sample, &profile, rate).into_owned(),
            "the cache holds exactly the resolved bytes"
        );
        assert!(
            app.status.as_deref().unwrap().contains("Imported sample 00"),
            "status reports the import: {:?}",
            app.status
        );

        // Undo removes the sample again.
        app.undo_edit();
        assert!(app.song.samples.is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn import_wav_rejects_a_non_wav_file_without_touching_the_song() {
        let path = temp_wav("import_bad");
        std::fs::write(&path, b"not a wav file at all").expect("write the bogus file");
        let mut app = blank();
        let err = app.import_wav(&path).expect_err("a bogus file is rejected");
        assert!(err.contains("RIFF"), "the parser message is surfaced: {err}");
        assert!(app.song.samples.is_empty(), "nothing was added");
        assert_eq!(app.undo.depth(), 0, "no undo step for a failed import");
        let _ = std::fs::remove_file(&path);
    }

    // --- File browser (step 8h) --------------------------------------------

    /// A fresh temp directory (removed first) for the browser tests.
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "olitracker_app_browser_{}_{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create the temp dir");
        dir
    }

    #[test]
    fn import_wav_dialog_opens_the_browser_in_wav_mode() {
        let mut app = blank();
        app.path = Some(std::path::PathBuf::from("/tmp/song.olt"));
        app.import_wav_dialog();
        let browser = app.browser.as_ref().expect("browser opens");
        assert_eq!(browser.kind, FileKind::Wav);
        assert_eq!(browser.mode, crate::fs_browse::Mode::Open);
        assert_eq!(browser.dir, PathBuf::from("/tmp"), "starts next to the project");
    }

    #[test]
    fn open_and_save_as_start_in_the_remembered_directory() {
        let dir = temp_dir("remembered");
        let mut app = blank();
        app.path = Some(PathBuf::from("/tmp/song.olt"));
        app.browser_dirs.set(FileKind::Project, Some(&dir));

        app.open_dialog();
        let browser = app.browser.as_ref().expect("browser opens");
        assert_eq!(browser.dir, dir, "the remembered directory wins");
        assert_eq!(browser.mode, crate::fs_browse::Mode::Open);

        app.browser = None;
        app.save_as_dialog();
        let browser = app.browser.as_ref().expect("browser opens");
        assert_eq!(browser.file_name, "song.olt", "prefilled with the current name");
        assert_eq!(browser.mode, crate::fs_browse::Mode::Save);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn browser_choice_opens_a_project() {
        let dir = temp_dir("choice");
        let path = dir.join("song.olt");
        let mut app = blank();
        app.song.name = "saved".into();
        atomic_save(&app.song, &path).expect("write the project");

        app.apply_browser_choice(FileKind::Project, crate::fs_browse::Mode::Open, &path)
            .expect("opening a written project works");
        assert_eq!(app.path.as_deref(), Some(path.as_path()));
        assert_eq!(app.song.name, "saved", "the file's song replaced the live one");
        assert!(app.status.as_deref().unwrap().contains("Opened"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_browser_choice_reports_instead_of_closing() {
        let dir = temp_dir("failed");
        let mut app = blank();
        let missing = dir.join("nope.olt");
        let err = app
            .apply_browser_choice(FileKind::Project, crate::fs_browse::Mode::Open, &missing)
            .expect_err("a missing project is an error");
        assert!(!err.is_empty(), "the dialog shows this message");
        assert_eq!(app.path, None, "the current project path is untouched");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_folder_choice_redirects_only_the_bin_directory() {
        let dir = temp_dir("export_dir");
        let mut app = blank();
        app.path = Some(PathBuf::from("/home/me/songs/song.olt"));
        assert_eq!(
            app.export_path(Target::Th3V03),
            PathBuf::from("/home/me/songs/song_v03_v03.bin"),
            "catalog exports default to song + variant + engine next to the project"
        );
        assert_eq!(
            app.export_path(Target::Th3V06),
            PathBuf::from("/home/me/songs/song_v06_fx06.bin"),
            "0x06 is a catalog row (experimental) with the fx06 engine name"
        );
        assert_eq!(
            app.export_path(Target::Th3V05),
            PathBuf::from("/home/me/songs/song_v05.bin"),
            "0x05 has no catalog engine and keeps its old filename"
        );

        app.apply_browser_choice(FileKind::Bin, crate::fs_browse::Mode::Folder, &dir)
            .expect("a folder choice is accepted");
        assert_eq!(app.export_dir.as_deref(), Some(dir.as_path()));
        assert_eq!(
            app.export_path(Target::Th3V03),
            dir.join("song_v03_v03.bin"),
            "only the directory changes, the file name is unchanged"
        );
        assert_eq!(
            app.export_path(Target::Th3V06),
            dir.join("song_v06_fx06.bin"),
            "0x06 filename is unchanged"
        );
        assert_eq!(
            app.export_path(Target::Th3V05),
            dir.join("song_v05.bin"),
            "0x05 filename is unchanged"
        );
        assert!(app.status.as_deref().unwrap().contains("Export folder"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- TH3 `.bin` import -------------------------------------------------

    /// A one-note 0x03 song exported the way File → Export does it.
    fn exported_v03() -> Vec<u8> {
        let mut song = Song::new(Target::Th3V03);
        song.name = "exported".into();
        song.pattern_length = 16;
        song.patterns = vec![
            vec![Pattern::new(16)],
            vec![Pattern::new(16)],
            vec![Pattern::new(16)],
        ];
        song.patterns[0][0].rows[0].note = Some(48);
        song.patterns[0][0].rows[0].instrument = Some(0);
        song.patterns[0][0].rows[0].volume = Some(15);
        th3::export(&song).expect("the fixture song exports")
    }

    #[test]
    fn import_bin_dialog_opens_the_browser_for_a_th3_file() {
        let mut app = blank();
        app.import_bin_dialog();
        let browser = app.browser.as_ref().expect("browser opens");
        assert_eq!(browser.kind, FileKind::Bin);
        assert_eq!(browser.mode, crate::fs_browse::Mode::Open);
    }

    #[test]
    fn browser_choice_imports_a_th3_bin_and_shows_the_report() {
        let dir = temp_dir("import_bin");
        let path = dir.join("my tune.bin");
        let bin = exported_v03();
        std::fs::write(&path, &bin).expect("write the exported bytes");

        let mut app = blank();
        app.song.name = "live".into();
        app.apply_browser_choice(FileKind::Bin, crate::fs_browse::Mode::Open, &path)
            .expect("importing an exported file works");

        assert_eq!(app.song.name, "my tune", "the song is named after the file");
        assert_eq!(app.path, None, "an imported project has no .olt path yet");
        assert_eq!(app.undo.depth(), 0, "the import is the new baseline");
        assert!(app.status.as_deref().unwrap().contains("Imported"), "{:?}", app.status);

        let report = app.import_report.as_ref().expect("the report window opens");
        assert_eq!(report.summary.variant, 0x03);
        assert!(report.round_trip.is_identical(), "{}", report.round_trip.describe());
        // The window identifies the file and its row clock, so the preview can be
        // compared with a hardware run of the same bytes.
        assert_eq!(report.file_name, "my tune.bin");
        assert_eq!(report.file_sha256.len(), 64);
        assert!(report.summary.samples_per_row.is_some());
        let text = report.text();
        assert!(text.starts_with("File: my tune.bin\nSHA-256: "), "{text}");
        assert!(text.contains("samples/row: "), "{text}");
        assert_eq!(
            th3::export(&app.song).expect("the imported song re-exports"),
            bin,
            "song -> .bin reproduces the imported file"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn importing_a_v06_bin_keeps_raw_in_memory_and_save_drops_it() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("workspace root")
            .join("core/tests/fixtures/test_v06_synth.bin");
        let bin = std::fs::read(&fixture).expect("read the 0x06 fixture");
        let dir = temp_dir("import_v06");
        let path = dir.join("test_v06_synth.bin");
        std::fs::write(&path, &bin).expect("write the fixture copy");

        let mut app = blank();
        app.import_bin(&path).expect("0x06 import works");
        assert_eq!(app.song.target, Target::Th3V06);
        assert_eq!(
            app.song.v06_raw.as_deref(),
            Some(bin.as_slice()),
            "the UI import keeps the exact 0x06 container bytes in memory"
        );

        let olt = dir.join("imported_v06.olt");
        atomic_save(&app.song, &olt).expect("save the imported project");
        let text = std::fs::read_to_string(&olt).expect("read the saved project");
        assert!(
            !text.contains("raw "),
            "the in-memory 0x06 bytes are not serialized into .olt"
        );
        let loaded = save::load_from_file(&olt).expect("reload the saved project");
        assert_eq!(loaded.target, Target::Th3V06);
        assert!(
            loaded.v06_raw.is_none(),
            "reopening the project drops the in-memory raw bytes"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_bin_rejects_a_non_th3_file_without_touching_the_project() {
        let dir = temp_dir("import_bin_bad");
        let path = dir.join("nope.bin");
        std::fs::write(&path, b"not a th3 file at all").expect("write the bogus file");

        let mut app = blank();
        app.song.name = "keep me".into();
        let err = app.import_bin(&path).expect_err("a bogus file is rejected");
        assert!(err.contains("Imported nothing"), "the reason is surfaced: {err}");
        assert_eq!(app.song.name, "keep me", "the project is untouched");
        assert!(app.import_report.is_none(), "no report for a rejected file");

        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- Channel mute (pattern-header speaker toggles) ---------------------

    /// One note per channel, so all three channels sound and the export has
    /// content everywhere.
    fn three_channel_song() -> Song {
        let mut song = Song::new(Target::Th3V03);
        for ch in 0..song.target.channel_count() {
            let row = &mut song.patterns[ch][0].rows[0];
            row.note = Some(36 + ch as u8);
            row.instrument = Some(0);
            row.volume = Some(15);
        }
        song
    }

    /// Minimal authored song for `target` (one 4-row order, note on channel 0).
    fn authored_song(target: Target) -> Song {
        let mut song = Song::new(target);
        song.bpm = 120;
        song.pattern_length = 4;
        song.patterns = vec![
            vec![Pattern::new(4)],
            vec![Pattern::new(4)],
            vec![Pattern::new(4)],
        ];
        song.orders = vec![[0, 0, 0]];
        let row = &mut song.patterns[0][0].rows[0];
        row.note = Some(36);
        row.instrument = Some(0);
        row.volume = Some(15);
        song
    }

    /// Minimal authored 0x06 song (one 4-row order, note on channel 0).
    fn authored_0x06_song() -> Song {
        authored_song(Target::Th3V06)
    }

    /// A built mixer state **without opening a device**: `ensure_audio` returns an
    /// existing `audio`, so the UI can be driven against the engine the callback
    /// would render (the audio tests do the same).
    fn fake_audio(song: &Song) -> Arc<Mutex<AudioShared>> {
        Arc::new(Mutex::new(AudioShared {
            engine: Some(Engine::new(Arc::new(song.clone()), 48_000, true)),
            emulated: None,
            voices: PreviewBank::with_tables(song_freq_table(song), song_pcm_increments(song)),
            emulated_voices: std::array::from_fn(|_| None),
            host_rate: 48_000,
            tick_cycles: 160.0,
        }))
    }

    /// A device-less mixer state with **no song engine**, so a test can look at
    /// the audition output alone (an emulated render writes nothing unless a
    /// voice is sounding).
    fn fake_audio_idle(song: &Song) -> Arc<Mutex<AudioShared>> {
        let shared = fake_audio(song);
        shared.lock().expect("lock fake audio").engine = None;
        shared
    }

    /// The `(order, row)` a freshly (re)started fake engine is positioned at.
    fn engine_start_position(app: &OliTrackerApp) -> (usize, usize) {
        let shared = app.audio.as_ref().expect("fake audio");
        let guard = shared.lock().expect("lock fake audio");
        guard.engine.as_ref().expect("a running engine").position()
    }

    /// Drive the running fake engine until its reported order leaves `order`
    /// (or `frames` host samples are spent): no audio device ticks the engine
    /// in tests, so the row/order flow is advanced by hand. A looped order
    /// never leaves it, so for those the whole budget is rendered.
    fn engine_render_past_order(app: &mut OliTrackerApp, order: usize, frames: usize) {
        let shared = app.audio.as_ref().expect("fake audio");
        let mut guard = shared.lock().expect("lock fake audio");
        let engine = guard.engine.as_mut().expect("a running engine");
        let mut left = frames;
        while left > 0 && engine.position().0 == order {
            let step = left.min(256);
            for _ in 0..step {
                let _ = engine.next_dac();
            }
            left -= step;
        }
    }

    #[test]
    fn mute_is_session_state_and_never_enters_the_song_or_the_undo_stack() {
        let mut app = blank();
        let song_before = save::save_to_string(&app.song);
        let undo_before = app.undo.depth();

        app.toggle_mute(0);
        assert!(app.status.as_deref().unwrap().contains("CH1 muted"));
        app.toggle_mute(2);
        assert_eq!(app.mute, [true, false, true], "each toggle flips one channel");
        assert_eq!(app.undo.depth(), undo_before, "mute is not an undo step");
        assert_eq!(
            save::save_to_string(&app.song),
            song_before,
            "mute is not song data: the .olt text is unchanged"
        );

        app.toggle_mute(2);
        assert!(!app.is_muted(2));
        assert!(app.status.as_deref().unwrap().contains("CH3 audible"));

        // Only existing channels have a toggle.
        app.toggle_mute(app.channel_count());
        assert_eq!(app.mute, [true, false, false], "an out-of-range channel is ignored");
        assert!(!app.is_muted(9), "and reads as audible");
    }

    #[test]
    fn every_target_channel_gets_a_mute_toggle() {
        let mut app = blank();
        for target in [Target::Th3V03, Target::Th3V04, Target::Th3V05] {
            app.song.target = target;
            app.mute = [false; 3];
            assert_eq!(
                app.mute.len(),
                app.channel_count(),
                "{target:?}: one toggle per existing channel"
            );
            for ch in 0..app.channel_count() {
                app.toggle_mute(ch);
            }
            assert_eq!(app.mute, [true; 3], "{target:?}: every channel toggles");
            app.toggle_mute(app.channel_count());
            assert_eq!(app.mute, [true; 3], "{target:?}: nothing past the last channel");
        }
    }

    #[test]
    fn mute_resets_when_a_project_is_opened_or_imported() {
        let dir = temp_dir("mute_reset");

        let project = dir.join("song.olt");
        atomic_save(&Song::new(Target::Th3V03), &project).expect("write the project");
        let mut app = blank();
        app.mute = [true; 3];
        app.apply_browser_choice(FileKind::Project, crate::fs_browse::Mode::Open, &project)
            .expect("the project opens");
        assert_eq!(app.mute, [false; 3], "an opened project starts audible");

        let bin = dir.join("tune.bin");
        std::fs::write(&bin, exported_v03()).expect("write the bin");
        app.mute = [true, false, true];
        app.import_bin(&bin).expect("the bin imports");
        assert_eq!(app.mute, [false; 3], "an imported song starts audible");

        app.mute = [false, true, false];
        app.new_song();
        assert_eq!(app.mute, [false; 3], "a new project starts audible");

        // A replaced song also clears the mutes of an engine that is still playing.
        app.host_rate = 48_000;
        app.audio = Some(fake_audio(&app.song));
        app.start_playback();
        for ch in 0..app.channel_count() {
            app.toggle_mute(ch);
        }
        assert_eq!(
            app.audio.as_ref().unwrap().lock().unwrap().engine.as_ref().unwrap().mutes(),
            [true; 3]
        );
        app.new_song();
        {
            let shared = app.audio.as_ref().unwrap().lock().unwrap();
            let engine = shared.engine.as_ref().expect("the old snapshot keeps playing");
            assert_eq!(engine.mutes(), [false; 3], "the reset reaches the live engine");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- 0x06 emulated preview engine (opt-in, session state) --------------

    #[test]
    fn engine_mode_is_session_state_target_gated_and_resets_on_song_load() {
        let mut app = blank();
        app.set_target(Target::Th3V05);
        assert_eq!(app.engine_mode, EngineMode::Measured, "Measured is the default");
        assert!(
            !app.engine_mode_available(),
            "not offered when no catalog spec matches the song variant"
        );
        assert_eq!(app.effective_engine_mode(), EngineMode::Measured);
        app.set_engine_mode(EngineMode::Emulated);
        assert_eq!(
            app.engine_mode,
            EngineMode::Measured,
            "a variant without a catalog player rejects Emulated"
        );

        app.set_target(Target::Th3V06);
        assert!(app.engine_mode_available());
        let undo_before = app.undo.depth();
        let song_before = save::save_to_string(&app.song);
        app.set_engine_mode(EngineMode::Emulated);
        assert_eq!(app.engine_mode, EngineMode::Emulated);
        assert_eq!(app.undo.depth(), undo_before, "engine mode is not an undo step");
        assert_eq!(
            save::save_to_string(&app.song),
            song_before,
            "engine mode is not song data"
        );

        // A target change drops the emulated selection; forcing the field still
        // resolves to Measured only when the new variant has no catalog player.
        app.set_target(Target::Th3V04);
        assert_eq!(
            app.engine_mode,
            EngineMode::Measured,
            "a target change resets the engine selection"
        );
        app.song.target = Target::Th3V06;
        app.engine_mode = EngineMode::Emulated;
        app.song.target = Target::Th3V05;
        assert_eq!(app.effective_engine_mode(), EngineMode::Measured);
        app.song.target = Target::Th3V04;
        assert_eq!(
            app.effective_engine_mode(),
            EngineMode::Emulated,
            "v04's catalog spec makes Emulated effective"
        );

        let dir = temp_dir("engine_mode_reset");
        let project = dir.join("song.olt");
        atomic_save(&Song::new(Target::Th3V06), &project).expect("write the project");
        let mut app = blank();
        app.song.target = Target::Th3V06;
        app.engine_mode = EngineMode::Emulated;
        app.apply_browser_choice(FileKind::Project, crate::fs_browse::Mode::Open, &project)
            .expect("the project opens");
        assert_eq!(
            app.engine_mode,
            EngineMode::Measured,
            "opening a project resets the engine mode"
        );

        let bin = dir.join("tune.bin");
        std::fs::write(&bin, exported_v03()).expect("write the bin");
        app.song.target = Target::Th3V06;
        app.engine_mode = EngineMode::Emulated;
        app.import_bin(&bin).expect("the bin imports");
        assert_eq!(
            app.engine_mode,
            EngineMode::Measured,
            "importing a song resets the engine mode"
        );

        app.song.target = Target::Th3V06;
        app.engine_mode = EngineMode::Emulated;
        app.new_song();
        assert_eq!(
            app.engine_mode,
            EngineMode::Measured,
            "a new project resets the engine mode"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn changing_engine_mode_stops_playback() {
        let mut app = blank();
        app.song.target = Target::Th3V06;
        app.host_rate = 48_000;
        app.audio = Some(fake_audio(&app.song));
        app.start_playback();
        assert!(app.playing, "measured playback started");

        app.set_engine_mode(EngineMode::Emulated);
        assert!(!app.playing, "changing engine while playing stops the transport");
        assert_eq!(app.playing_position(), None, "the playhead is reset to idle");
        {
            let shared = app.audio.as_ref().unwrap().lock().unwrap();
            assert!(shared.engine.is_none(), "the measured engine was cleared");
            assert!(shared.emulated.is_none(), "no emulated source was started yet");
        }
        assert_eq!(app.engine_mode, EngineMode::Emulated);

        app.set_engine_mode(EngineMode::Measured);
        assert!(!app.playing, "changing mode while stopped does not start playback");
        assert_eq!(app.engine_mode, EngineMode::Measured);
    }

    #[test]
    fn emulated_0x06_preview_produces_non_silent_samples_through_shared_mixer() {
        let mut app = blank();
        app.song = authored_0x06_song();
        app.pattern_len_edit = app.song.pattern_length as u32;
        app.host_rate = 48_000;
        app.audio = Some(fake_audio(&app.song));
        app.engine_mode = EngineMode::Emulated;

        app.start_playback();
        assert!(app.playing, "emulated playback started");
        assert!(app.audio_error.is_none(), "{:?}", app.audio_error);
        {
            let mut guard = app.audio.as_ref().unwrap().lock().unwrap();
            assert!(
                guard.engine.is_none(),
                "the measured engine is not the song source in Emulated mode"
            );
            assert!(
                guard.emulated.as_ref().is_some_and(|e| e.is_active()),
                "the rendered 6809 buffer is installed as the second source"
            );
            let samples: Vec<u8> = (0..4_000).map(|_| guard.next_dac()).collect();
            assert!(
                samples.iter().any(|&d| d > 0),
                "the serialized authored 0x06 song must sound through the 6809 player"
            );
        }

        app.stop_playback();
        let shared = app.audio.as_ref().unwrap().lock().unwrap();
        assert!(shared.emulated.is_none(), "stopping clears the emulated source");
    }

    #[test]
    fn catalog_players_offer_engine_mode_only_for_matching_song_variants() {
        for spec in PLAYER_SPECS {
            let target = Target::from_name(&format!("0x{:02X}", spec.variant))
                .unwrap_or_else(|| panic!("catalog variant 0x{:02X} has no Target", spec.variant));
            let mut app = blank();
            app.set_target(target);
            assert_eq!(
                app.emulated_player_spec().map(|s| (s.name, s.variant)),
                Some((spec.name, spec.variant)),
                "{target:?}: player must be looked up from the spec variant metadata"
            );
            assert!(
                app.engine_mode_available(),
                "{target:?}: matching catalog spec offers emulated playback"
            );
            app.set_engine_mode(EngineMode::Emulated);
            assert_eq!(
                app.engine_mode,
                EngineMode::Emulated,
                "{target:?}: opt-in accepted for a matching catalog spec"
            );
            assert_eq!(
                app.effective_engine_mode(),
                EngineMode::Emulated,
                "{target:?}: emulated mode is effective"
            );
        }

        for target in [
            Target::Th3V03,
            Target::Th3V04,
            Target::Th3V05,
            Target::Th3V06,
        ] {
            let expected = PLAYER_SPECS
                .iter()
                .any(|spec| spec.variant == target.variant_id());
            let mut app = blank();
            app.song.target = target;
            app.engine_mode = EngineMode::Emulated;
            assert_eq!(
                app.emulated_player_spec().is_some(),
                expected,
                "{target:?}: player lookup follows PLAYER_SPECS"
            );
            assert_eq!(
                app.engine_mode_available(),
                expected,
                "{target:?}: availability follows PLAYER_SPECS"
            );
            assert_eq!(
                app.effective_engine_mode(),
                if expected {
                    EngineMode::Emulated
                } else {
                    EngineMode::Measured
                },
                "{target:?}: effective mode follows catalog availability"
            );
            app.engine_mode = EngineMode::Measured;
            app.set_engine_mode(EngineMode::Emulated);
            assert_eq!(
                app.engine_mode,
                if expected {
                    EngineMode::Emulated
                } else {
                    EngineMode::Measured
                },
                "{target:?}: set_engine_mode follows catalog availability"
            );
        }
    }

    #[test]
    fn emulated_v03_v04_preview_reaches_first_dac_write_and_streams_values() {
        for target in [Target::Th3V03, Target::Th3V04] {
            let mut app = blank();
            app.song = authored_song(target);
            app.pattern_len_edit = app.song.pattern_length as u32;
            app.host_rate = 48_000;
            app.audio = Some(fake_audio(&app.song));
            app.engine_mode = EngineMode::Emulated;

            app.start_playback();
            assert!(app.playing, "{target:?}: emulated playback started");
            assert!(
                app.audio_error.is_none(),
                "{target:?}: {:?}",
                app.audio_error
            );
            {
                let mut guard = app.audio.as_ref().unwrap().lock().unwrap();
                assert!(
                    guard.engine.is_none(),
                    "{target:?}: the measured engine is not the song source"
                );
                assert!(
                    guard.emulated.as_ref().is_some_and(|e| e.is_active()),
                    "{target:?}: the rendered 6809 buffer is installed"
                );
                let samples: Vec<u8> = (0..4_000).map(|_| guard.next_dac()).collect();
                let first_post_boot = samples
                    .iter()
                    .position(|&d| d != samples[0])
                    .unwrap_or_else(|| panic!("{target:?}: DAC stream never changes"));
                assert!(
                    first_post_boot < 200,
                    "{target:?}: playback must reach the row-0 writes promptly after the \
                     first DAC write (first change at sample {first_post_boot})"
                );
                assert!(
                    samples.iter().any(|&d| d > 0),
                    "{target:?}: playback reaches a non-silent DAC write"
                );
                assert!(
                    samples.iter().any(|&d| d != samples[0]),
                    "{target:?}: playback streams changing DAC values"
                );
            }
            app.stop_playback();
            assert!(
                app.audio
                    .as_ref()
                    .unwrap()
                    .lock()
                    .unwrap()
                    .emulated
                    .is_none(),
                "{target:?}: stopping clears the emulated source"
            );
        }
    }

    /// A song whose exported payload is guaranteed to exceed the catalog
    /// player's payload ceiling: 10 unique 255-row patterns per channel with
    /// alternating notes (every row is an incompressible 4-byte record).
    fn oversized_song_for(target: Target) -> Song {
        const PATTERNS: usize = 10;
        const ROWS: usize = 255;
        let mut song = Song::new(target);
        song.pattern_length = ROWS;
        let mut patterns = Vec::new();
        for _ch in 0..3 {
            let mut channel = Vec::new();
            for _p in 0..PATTERNS {
                let mut pattern = Pattern::new(ROWS);
                for (i, row) in pattern.rows.iter_mut().enumerate() {
                    row.note = Some(if i % 2 == 0 { 36 } else { 48 });
                    row.instrument = Some(0);
                    row.volume = Some(15);
                }
                channel.push(pattern);
            }
            patterns.push(channel);
        }
        song.patterns = patterns;
        song.orders = (0..PATTERNS as u8).map(|i| [i, i, i]).collect();
        song
    }

    #[test]
    fn oversized_v03_v04_v06_payload_is_refused_with_catalog_spec_limit() {
        for target in [Target::Th3V03, Target::Th3V04, Target::Th3V06] {
            let spec = {
                let mut probe = blank();
                probe.song.target = target;
                probe.emulated_player_spec().expect("catalog spec")
            };
            let song = oversized_song_for(target);
            let payload_len =
                th3::export_payload_len(&song).expect("oversize fixture measures");
            assert!(
                payload_len > spec.song_max,
                "{target:?}: fixture payload {} must exceed spec max {}",
                payload_len,
                spec.song_max
            );
            let export_err = th3::export(&song)
                .expect_err("the serializer must refuse the oversized payload");
            assert!(
                export_err.contains(&format!("maximum is {}", spec.song_max)),
                "{target:?}: serializer error must carry the spec song_max: {export_err}"
            );
            assert!(
                export_err.contains(&format!("0x{:04X}", spec.song_max)),
                "{target:?}: serializer error must carry the spec hex limit: {export_err}"
            );

            let mut app = blank();
            app.song = song;
            app.pattern_len_edit = app.song.pattern_length as u32;
            app.host_rate = 48_000;
            app.audio = Some(fake_audio(&app.song));
            app.engine_mode = EngineMode::Emulated;

            app.start_playback();
            assert!(
                !app.playing,
                "{target:?}: oversized emulated playback is refused"
            );
            let err = app.audio_error.as_deref().expect("refusal message");
            assert!(
                err.contains(&format!(
                    "emulated 0x{:02X} preview failed:",
                    spec.variant
                )),
                "{target:?}: error must identify the spec variant: {err}"
            );
            assert!(
                err.contains(&format!("maximum is {}", spec.song_max)),
                "{target:?}: error must carry the spec song_max: {err}"
            );
            assert!(
                err.contains(&format!("limit ${:04X}", spec.song_limit)),
                "{target:?}: error must carry the spec song_limit: {err}"
            );
            let shared = app.audio.as_ref().unwrap().lock().unwrap();
            assert!(
                shared.engine.is_none(),
                "{target:?}: no measured fallback on refusal"
            );
            assert!(
                shared.emulated.is_none(),
                "{target:?}: no emulated buffer on refusal"
            );
        }
    }

    #[test]
    fn oversized_export_writes_nothing_and_reports_the_variant_limit() {
        for (target, tag) in [
            (Target::Th3V03, "v03"),
            (Target::Th3V04, "v04"),
            (Target::Th3V06, "v06"),
        ] {
            let spec = spec_for_variant(target.variant_id()).expect("catalog spec");
            let dir = temp_dir(&format!("oversize_export_{tag}"));
            let mut app = blank();
            app.song = oversized_song_for(target);
            app.path = Some(dir.join("demo.olt"));
            let path = app.export_path(target);

            let err = app
                .export_target_to_file(target)
                .expect_err("oversized export must be refused");
            assert!(
                err.contains(&format!("TH3 0x{:02X} song payload", spec.variant)),
                "{target:?}: error must identify the variant: {err}"
            );
            assert!(
                err.contains(&format!("maximum is {}", spec.song_max)),
                "{target:?}: error must report the variant's limit: {err}"
            );
            assert!(
                !path.exists(),
                "{target:?}: a refused export must not create {}",
                path.display()
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn muting_channels_never_changes_the_export_or_its_self_check() {
        let dir = temp_dir("mute_export");
        let mut app = blank();
        app.song = three_channel_song();
        app.export_dir = Some(dir.clone());
        let path = app.export_path(Target::Th3V03);

        app.export_target_to_file(Target::Th3V03)
            .expect("export with every channel audible");
        let audible = std::fs::read(&path).expect("read the export");

        // Mute everything, then export again through the same UI path.
        app.mute = [true; 3];
        app.export_target_to_file(Target::Th3V03)
            .expect("export with every channel muted");
        let muted = std::fs::read(&path).expect("read the export");

        assert_eq!(muted, audible, "the mute state never reaches the exporter");
        // Identical bytes => identical import self-check.
        let report = |bin: &[u8]| import_th3::import(bin).expect("the export imports").report;
        let audible_report = report(&audible);
        let muted_report = report(&muted);
        assert!(
            audible_report.round_trip.is_identical(),
            "{}",
            audible_report.round_trip.describe()
        );
        assert_eq!(
            audible_report.round_trip.describe(),
            muted_report.round_trip.describe(),
            "the round-trip self-check is mute-independent"
        );
        assert_eq!(audible_report.warnings.len(), muted_report.warnings.len());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_muted_channel_auditions_nothing() {
        let mut app = blank();
        // Pattern source: the audition belongs to the cursor's channel (CH1).
        app.audition_source = AuditionSource::Pattern;
        app.cursor = PatternCursor { row: 0, field: 0 };
        app.toggle_mute(0);
        // No audio device is needed: the mute gate runs before the stream opens.
        assert_eq!(app.preview_note_on(48), None, "a muted channel plays nothing");
        assert!(app.status.as_deref().unwrap().contains("CH1 is muted"));

        // Engaging a mute cuts the notes that channel was auditioning; an
        // editor/list voice (no channel) is left alone.
        app.toggle_mute(0);
        app.held_keys.push((egui::Key::C, 48, AuditionSlot::Preview(0), Some(0)));
        app.held_keys.push((egui::Key::D, 49, AuditionSlot::Preview(1), Some(0)));
        app.held_keys.push((egui::Key::E, 50, AuditionSlot::Preview(2), None));
        app.toggle_mute(0);
        assert_eq!(app.held_keys.len(), 1, "the muted channel's held notes are dropped");
        assert_eq!(
            app.held_keys[0].3, None,
            "a voice that is not channel-scoped keeps sounding"
        );

        // The lists/editors audition the *selected instrument*, so no channel and
        // therefore no mute applies (documented, not silently decided).
        app.audition_source = AuditionSource::List;
        assert_eq!(app.audition_channel(), None);
        assert_eq!(app.cursor_channel(), 0, "the cursor channel is still CH1");
    }

    #[test]
    fn muting_while_playing_reaches_the_live_engine_without_a_restart() {
        let mut app = blank();
        app.host_rate = 48_000;
        app.audio = Some(fake_audio(&app.song));
        app.start_playback();
        assert!(app.playing, "playback started on the shared state");

        app.toggle_mute(1);
        {
            let shared = app.audio.as_ref().unwrap().lock().unwrap();
            let engine = shared.engine.as_ref().expect("the engine keeps running");
            assert!(engine.is_muted(1), "the live engine is muted immediately");
            assert!(!engine.is_muted(0) && !engine.is_muted(2), "other channels unaffected");
            assert_eq!(engine.mutes(), [false, true, false]);
        }

        app.toggle_mute(1);
        {
            let shared = app.audio.as_ref().unwrap().lock().unwrap();
            let engine = shared.engine.as_ref().expect("still the same engine");
            assert!(!engine.is_muted(1), "and unmuted again, still playing");
        }
        assert!(app.playing, "no restart happened");
    }

    #[test]
    fn playback_starts_with_the_current_mute_state() {
        let mut app = blank();
        app.host_rate = 48_000;
        app.audio = Some(fake_audio(&app.song));
        app.mute = [true, false, true];

        app.start_playback();
        {
            let shared = app.audio.as_ref().unwrap().lock().unwrap();
            let engine = shared.engine.as_ref().expect("playback started");
            assert_eq!(
                engine.mutes(),
                [true, false, true],
                "a newly built engine inherits the session mute"
            );
        }

        app.stop_playback();
        assert!(!app.playing);
        assert_eq!(app.mute, [true, false, true], "stopping keeps the mute state");
    }

    #[test]
    fn enter_starts_playback_from_the_selected_order_like_play_here() {
        let ctx = egui::Context::default();
        let mut app = blank();
        app.song.orders = vec![[0, 0, 0]; 3];
        app.host_rate = 48_000;
        app.audio = Some(fake_audio(&app.song));
        app.select_order(2);
        app.cursor.row = 5;
        run_frame(&mut app, &ctx, vec![]);

        press_frame(&mut app, &ctx, egui::Key::Enter);
        assert!(app.playing, "Enter starts playback when stopped");
        assert_eq!(
            engine_start_position(&app),
            (2, 5),
            "Enter uses Play here: shown order 2 + pattern cursor row"
        );

        press_frame(&mut app, &ctx, egui::Key::Enter);
        assert!(!app.playing, "Enter while playing still stops (the old toggle)");

        app.select_order(2);
        app.cursor.row = 5;
        app.start_playback();
        assert!(app.playing);
        assert_eq!(
            engine_start_position(&app),
            (0, 0),
            "the Play action still starts at order 00"
        );
    }

    #[test]
    fn enter_with_a_text_field_focused_does_not_start_playback() {
        let ctx = egui::Context::default();
        let mut app = blank();
        app.song.orders = vec![[0, 0, 0]; 3];
        app.host_rate = 48_000;
        app.audio = Some(fake_audio(&app.song));
        app.select_order(2);
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("fake_text_field")));

        press_frame(&mut app, &ctx, egui::Key::Enter);
        assert!(!app.playing, "the focused text field keeps Enter");
    }

    #[test]
    fn the_enter_play_mode_is_exclusive_and_defaults_to_play_here() {
        let mut app = blank();
        assert_eq!(
            app.enter_play_mode,
            EnterPlayMode::Here,
            "the default keeps Enter = Play here"
        );

        // One enum field behind the radio group: exactly one variant is ever
        // selected, and selecting one always replaces the previous one.
        let all = [EnterPlayMode::Play, EnterPlayMode::Here, EnterPlayMode::Order];
        for mode in all {
            app.enter_play_mode = mode;
            let selected = all.iter().filter(|m| **m == app.enter_play_mode).count();
            assert_eq!(selected, 1, "{mode:?}: exactly one radio is selected");
        }

        // Clicking a transport button runs that button's own action and never
        // moves the radio selection.
        let mut app = blank();
        app.song.orders = vec![[0, 0, 0]; 3];
        app.host_rate = 48_000;
        app.audio = Some(fake_audio(&app.song));
        app.enter_play_mode = EnterPlayMode::Order;
        app.start_playback();
        app.play_from_cursor();
        app.play_from_order_start();
        assert_eq!(
            app.enter_play_mode,
            EnterPlayMode::Order,
            "the buttons never change the Enter selection"
        );
        assert!(app.playing);
        app.stop_playback();

        // A full frame with the transport bar drawn (radio group included)
        // leaves the selection alone.
        app.windows.speed = true;
        let ctx = egui::Context::default();
        run_frame(&mut app, &ctx, vec![]);
        assert_eq!(app.enter_play_mode, EnterPlayMode::Order);
    }

    #[test]
    fn enter_play_modes_start_and_loop_as_selected() {
        let ctx = egui::Context::default();
        // 4 orders of 8 rows: shown order 2 has an order 3 after it, and one
        // order is 8 rows x 775 ticks x 160 cycles = 0.992 s (~47.6k host
        // samples at 48 kHz), so the budget below is several orders' worth.
        const ORDER_FRAMES: usize = 300_000;
        for mode in [EnterPlayMode::Play, EnterPlayMode::Here, EnterPlayMode::Order] {
            // Shown order 2, cursor row 5: the three modes differ.
            let expected = match mode {
                EnterPlayMode::Play => (2, 0),
                EnterPlayMode::Here => (2, 5),
                EnterPlayMode::Order => (2, 0),
            };
            let mut app = blank();
            app.song.orders = vec![[0, 0, 0]; 4];
            assert_eq!(app.commit_pattern_length(8), 0, "8 empty rows: nothing lost");
            app.host_rate = 48_000;
            app.audio = Some(fake_audio(&app.song));
            app.select_order(2);
            app.cursor.row = 5;
            app.enter_play_mode = mode;
            run_frame(&mut app, &ctx, vec![]);

            press_frame(&mut app, &ctx, egui::Key::Enter);
            assert!(app.playing, "{mode:?}: Enter starts playback when stopped");
            assert_eq!(
                engine_start_position(&app),
                expected,
                "{mode:?}: Enter starts at the selected mode's position"
            );

            // Loop behaviour, read from the same engine position: after playing
            // through order 2, Play / Play here continue to order 3; Play
            // order repeats order 2 for the whole budget instead.
            engine_render_past_order(&mut app, 2, ORDER_FRAMES);
            let (order, row) = engine_start_position(&app);
            match mode {
                EnterPlayMode::Play | EnterPlayMode::Here => {
                    assert_eq!(order, 3, "{mode:?}: continues to the following order")
                }
                EnterPlayMode::Order => {
                    assert_eq!(order, 2, "{mode:?}: loops the shown order only");
                    assert!(row < 8, "{mode:?}: the looped order restarts inside itself");
                }
            }

            // Enter while playing keeps its old toggle semantics: it stops.
            press_frame(&mut app, &ctx, egui::Key::Enter);
            assert!(!app.playing, "{mode:?}: Enter while playing still stops");
        }
    }

    #[test]
    fn the_transport_buttons_keep_their_own_start_and_order_flow() {
        // Shown order 2, cursor row 5, 4 orders of 8 rows: the buttons keep the
        // behaviour they had before the Enter modes — in particular Play order
        // still continues to order 3 instead of looping order 2.
        const ORDER_FRAMES: usize = 300_000;
        let cases: [(&str, fn(&mut OliTrackerApp), (usize, usize)); 3] = [
            ("Play", OliTrackerApp::start_playback, (0, 0)),
            ("Play here", OliTrackerApp::play_from_cursor, (2, 5)),
            ("Play order", OliTrackerApp::play_from_order_start, (2, 0)),
        ];
        for (label, run, expected) in cases {
            let mut app = blank();
            app.song.orders = vec![[0, 0, 0]; 4];
            assert_eq!(app.commit_pattern_length(8), 0, "8 empty rows: nothing lost");
            app.host_rate = 48_000;
            app.audio = Some(fake_audio(&app.song));
            app.select_order(2);
            app.cursor.row = 5;
            run(&mut app);
            assert!(app.playing, "{label}: the button starts playback");
            assert_eq!(
                engine_start_position(&app),
                expected,
                "{label}: the button keeps its own start position"
            );
            engine_render_past_order(&mut app, expected.0, ORDER_FRAMES);
            let (order, _) = engine_start_position(&app);
            assert_eq!(
                order,
                expected.0 + 1,
                "{label}: the button keeps advancing to the next order"
            );
            app.stop_playback();
        }
    }

    #[test]
    fn enter_does_not_start_playback_while_a_dialog_owns_the_keyboard() {
        let ctx = egui::Context::default();

        // The "save changes?" modal: Enter answers the dialog, it must not start
        // playback behind it.
        let mut app = blank();
        app.song.orders = vec![[0, 0, 0]; 3];
        app.host_rate = 48_000;
        app.audio = Some(fake_audio(&app.song));
        app.select_order(2);
        app.cursor.row = 5;
        app.enter_note(48);
        app.request_discard(BlockedDiscard::Quit);
        assert!(app.save_changes.is_some(), "the modal is open");
        run_frame(&mut app, &ctx, vec![]);
        press_frame(&mut app, &ctx, egui::Key::Enter);
        assert!(!app.playing, "the save-changes modal keeps Enter");
        assert!(app.save_changes.is_some(), "and the modal stays open");

        // The yes/no confirmation dialog.
        let mut app = blank();
        app.song.orders = vec![[0, 0, 0]; 3];
        app.host_rate = 48_000;
        app.audio = Some(fake_audio(&app.song));
        app.confirm = Some(ConfirmDialog {
            title: "Delete".into(),
            message: "Delete?".into(),
            action: ConfirmAction::SetEffectColumns(1),
        });
        run_frame(&mut app, &ctx, vec![]);
        press_frame(&mut app, &ctx, egui::Key::Enter);
        assert!(!app.playing, "the confirmation dialog keeps Enter");
        assert!(app.confirm.is_some(), "and the dialog stays open");

        // The file browser (Open / Save As flow): Enter confirms the browser.
        let mut app = blank();
        app.song.orders = vec![[0, 0, 0]; 3];
        app.host_rate = 48_000;
        app.audio = Some(fake_audio(&app.song));
        app.request_discard(BlockedDiscard::Open); // clean song: opens at once
        assert!(app.browser.is_some(), "the Open browser is open");
        run_frame(&mut app, &ctx, vec![]);
        press_frame(&mut app, &ctx, egui::Key::Enter);
        assert!(!app.playing, "the file browser keeps Enter");
        assert!(app.browser.is_some(), "and the browser stays open");
    }

    #[test]
    fn the_channel_header_draws_audible_and_muted_speakers() {
        // The icon is painted (the default font has no speaker glyph), so a real
        // frame must render both shapes without panicking.
        let ctx = egui::Context::default();
        let mut app = blank();
        run_frame(&mut app, &ctx, vec![]);
        app.mute = [true, false, true];
        run_frame(&mut app, &ctx, vec![]);
        run_frame(&mut app, &ctx, vec![]);
        assert_eq!(app.mute, [true, false, true], "drawing never changes the state");
    }

    // --- Sample editing (step 8f, item 2) ----------------------------------

    /// A one-sample song whose sample 0 has `samples` as source at the target
    /// PCM rate (so source index == resolved byte index).
    fn app_with_source_sample(samples: Vec<i16>) -> OliTrackerApp {
        let mut app = blank();
        let rate = app.sample_target_rate();
        app.song.samples.push(SongSample {
            name: "s".into(),
            data: Vec::new(),
            source: Some(SourcePcm {
                rate_hz: rate,
                samples,
            }),
            loop_start: None,
        });
        app.selection.sample = 0;
        app
    }

    /// Resolved DAC bytes of sample 0 for the current target.
    fn resolved(app: &OliTrackerApp) -> Vec<u8> {
        let profile = app.song.target.profile();
        resolved_sample_data(&app.song.samples[0], &profile, app.sample_target_rate()).into_owned()
    }

    #[test]
    fn sample_ops_apply_to_the_selection_with_one_undo_step() {
        let mut app = app_with_source_sample(vec![1000, 2000, 3000, 4000]);
        app.sample_sel = Some(sample_edit::Selection::new(1, 3));
        assert!(app.apply_sample_op(SampleOp::Gain(50)));
        let src = app.song.samples[0].source.as_ref().unwrap();
        assert_eq!(src.samples, vec![1000, 1000, 1500, 4000], "only 1..3 changed");
        assert_eq!(app.undo.depth(), 1, "one snapshot per operation");
        app.undo_edit();
        let src = app.song.samples[0].source.as_ref().unwrap();
        assert_eq!(src.samples, vec![1000, 2000, 3000, 4000], "undo restores");
    }

    #[test]
    fn sample_ops_without_a_selection_use_the_whole_sample() {
        let mut app = app_with_source_sample(vec![1000, -2000, 500]);
        assert!(app.apply_sample_op(SampleOp::Reverse));
        let src = app.song.samples[0].source.as_ref().unwrap();
        assert_eq!(src.samples, vec![500, -2000, 1000]);
        assert!(app.apply_sample_op(SampleOp::Normalize));
        let src = app.song.samples[0].source.as_ref().unwrap();
        assert_eq!(
            src.samples[2], 16384,
            "normalize scales the peak to full scale (1000 * 32767 / 2000, rounded)"
        );
    }

    #[test]
    fn trim_and_cut_resize_the_sample_and_clear_the_selection() {
        let mut app = app_with_source_sample(vec![1, 2, 3, 4]);
        app.sample_sel = Some(sample_edit::Selection::new(1, 3));
        assert!(app.apply_sample_op(SampleOp::Trim));
        assert_eq!(
            app.song.samples[0].source.as_ref().unwrap().samples,
            vec![2, 3]
        );
        assert_eq!(app.sample_sel, None, "a resize drops the stale selection");
        app.sample_sel = Some(sample_edit::Selection::new(0, 1));
        assert!(app.apply_sample_op(SampleOp::Cut));
        assert_eq!(app.song.samples[0].source.as_ref().unwrap().samples, vec![3]);
        // The DAC cache follows the source (same rate -> 1:1 bytes).
        assert_eq!(app.song.samples[0].data, resolved(&app));
    }

    #[test]
    fn sample_op_with_no_effect_is_not_an_undo_step() {
        let mut app = app_with_source_sample(vec![100, 200]);
        assert!(!app.apply_sample_op(SampleOp::Gain(100)), "100% changes nothing");
        assert_eq!(app.undo.depth(), 0);
        assert!(!app.apply_sample_op(SampleOp::Trim), "whole-sample trim is a no-op");
        assert_eq!(app.undo.depth(), 0);
    }

    #[test]
    fn editing_a_legacy_sample_keeps_its_exported_bytes() {
        // No source: the DAC bytes are authoritative. Reverse must convert to a
        // source and produce exactly the reversed original bytes.
        let mut app = blank();
        app.song.samples.push(SongSample {
            name: "legacy".into(),
            data: vec![0, 5, 11, 21],
            source: None,
            loop_start: None,
        });
        app.selection.sample = 0;
        assert_eq!(resolved(&app), vec![0, 5, 11, 21]);
        assert!(app.apply_sample_op(SampleOp::Reverse));
        assert!(app.song.samples[0].source.is_some(), "converted to a source");
        assert_eq!(resolved(&app), vec![21, 11, 5, 0], "bytes follow the edit");
        assert_eq!(
            app.song.samples[0].source.as_ref().unwrap().rate_hz,
            app.sample_target_rate(),
            "the conversion keeps a 1:1 rate so nothing is resampled"
        );
    }

    #[test]
    fn sample_loop_start_is_clamped_and_undoable() {
        let mut app = app_with_source_sample(vec![0; 8]);
        let profile = app.song.target.profile();
        let rate = app.sample_target_rate();
        app.song.samples[0].refresh_cache(&profile, rate);
        assert!(app.set_sample_loop_start(Some(4)));
        assert_eq!(app.song.samples[0].loop_start, Some(4));
        assert_eq!(app.undo.depth(), 1);
        assert!(
            !app.set_sample_loop_start(Some(4)),
            "unchanged is not an undo step"
        );
        // Past the end: cleared instead of stored.
        assert!(app.set_sample_loop_start(Some(99)));
        assert_eq!(app.song.samples[0].loop_start, None);
        app.undo_edit();
        assert_eq!(app.song.samples[0].loop_start, Some(4), "undo restores it");
    }

    #[test]
    fn sample_play_note_refuses_an_empty_sample() {
        // No audio device is needed: the guard runs before the stream is opened.
        let mut app = blank();
        app.song.samples.push(SongSample {
            name: "empty".into(),
            data: Vec::new(),
            source: None,
            loop_start: None,
        });
        app.selection.sample = 0;
        app.preview_sample_play_note(48);
        assert!(
            app.status.as_deref().unwrap().contains("empty"),
            "the status explains why nothing played: {:?}",
            app.status
        );
    }

    fn loaded_defaults(names: &[&str]) -> crate::default_wavetables::LoadedDefaults {
        crate::default_wavetables::LoadedDefaults {
            root: None,
            tables: names
                .iter()
                .map(|name| Wavetable::standard(*name, &[0u8; WAVE_LEN]))
                .collect(),
            warnings: Vec::new(),
        }
    }

    fn wavetable_names(app: &OliTrackerApp) -> Vec<&str> {
        app.song.wavetables.iter().map(|w| w.name.as_str()).collect()
    }

    #[test]
    fn preview_and_new_songs_append_default_wavetables_after_square() {
        let mut loaded = loaded_defaults(&["saw", "sine", "triangle"]);
        loaded.warnings.push("skipped bad.bin".to_owned());
        let mut app = OliTrackerApp::with_default_wavetables(loaded);

        // The startup preview song already lists square first, then the files.
        assert_eq!(
            wavetable_names(&app),
            vec!["square", "saw", "sine", "triangle"]
        );
        assert_eq!(
            app.song.instruments.len(),
            1,
            "no instrument is auto-created for a default wavetable"
        );
        assert_eq!(app.song.instruments[0].source, InstrumentSource::Wavetable(0));
        assert!(
            app.status.as_deref().unwrap().contains("skipped 1"),
            "startup reports the skipped file: {:?}",
            app.status
        );

        // File -> New injects the same deterministic list after square.
        app.new_song();
        assert_eq!(
            wavetable_names(&app),
            vec!["square", "saw", "sine", "triangle"]
        );
        assert_eq!(app.song.instruments.len(), 1);
        assert_eq!(app.song.instruments[0].source, InstrumentSource::Wavetable(0));
        assert_eq!(app.song.wavetables[0].height, WAVE_MAX as u16);
    }

    #[test]
    fn opening_or_importing_a_song_does_not_inject_default_wavetables() {
        let dir = temp_dir("defaults_open");
        let mut app =
            OliTrackerApp::with_default_wavetables(loaded_defaults(&["sine", "triangle"]));
        assert_eq!(wavetable_names(&app), vec!["square", "sine", "triangle"]);

        let project = dir.join("song.olt");
        atomic_save(&Song::new(Target::Th3V03), &project).expect("write the project");
        app.apply_browser_choice(FileKind::Project, crate::fs_browse::Mode::Open, &project)
            .expect("the project opens");
        assert_eq!(
            wavetable_names(&app),
            vec!["square"],
            "an opened song keeps exactly its saved wavetables"
        );

        let bin = dir.join("tune.bin");
        std::fs::write(&bin, exported_v03()).expect("write the bin");
        app.import_bin(&bin).expect("the bin imports");
        assert!(
            !wavetable_names(&app).contains(&"sine"),
            "an imported song is not merged with defaults: {:?}",
            wavetable_names(&app)
        );

        // File -> New still has them: only opening/importing skips the injection.
        app.new_song();
        assert_eq!(wavetable_names(&app), vec!["square", "sine", "triangle"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_default_folder_leaves_only_the_builtin_square() {
        let mut app = OliTrackerApp::with_default_wavetables(
            crate::default_wavetables::LoadedDefaults::default(),
        );
        assert!(app.status.is_none(), "a missing/empty folder is silent");
        assert_eq!(wavetable_names(&app), vec!["square"]);
        app.new_song();
        assert_eq!(wavetable_names(&app), vec!["square"]);
    }

    // --- Unsaved-changes guard (dirty flag + "save changes?" modal) -------

    fn has_command(
        cmds: &[egui::ViewportCommand],
        wanted: impl Fn(&egui::ViewportCommand) -> bool,
    ) -> bool {
        cmds.iter().any(wanted)
    }

    fn has_title(cmds: &[egui::ViewportCommand], title: &str) -> bool {
        cmds.iter()
            .any(|cmd| matches!(cmd, egui::ViewportCommand::Title(t) if t == title))
    }

    #[test]
    fn untouched_startup_song_is_clean() {
        let app = OliTrackerApp::default();
        assert!(!app.dirty, "the startup song is not an edit");
        assert!(app.save_changes.is_none());
        assert!(app.save_for_pending.is_none());
        let app = blank();
        assert!(!app.dirty, "a fresh blank song is clean too");
    }

    #[test]
    fn edits_set_dirty_and_saving_clears_it() {
        let dir = temp_dir("dirty_save");
        let path = dir.join("song.olt");
        let mut app = blank();
        assert!(!app.dirty);
        app.cursor = PatternCursor { row: 1, field: 0 };
        app.enter_note(48);
        assert!(app.dirty, "a pattern edit marks the song dirty");

        app.path = Some(path.clone());
        app.save();
        assert!(path.is_file(), "Save wrote the project");
        assert!(!app.dirty, "a successful save clears the dirty flag");

        app.enter_note(50);
        assert!(app.dirty, "the next edit marks it dirty again");
        app.save();
        assert!(path.is_file());
        assert!(!app.dirty);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn undo_and_redo_keep_the_song_dirty() {
        let mut app = blank();
        // Undoing with an empty stack is a no-op and does not fake an edit.
        app.undo_edit();
        assert!(!app.dirty);

        app.cursor = PatternCursor { row: 2, field: 0 };
        app.enter_note(48);
        assert!(app.dirty);
        app.undo_edit();
        assert_eq!(note_at(&app, 2), None, "the edit was undone");
        assert!(app.dirty, "undoing an edit still leaves the song unsaved");
        app.redo_edit();
        assert_eq!(note_at(&app, 2), Some(48));
        assert!(app.dirty, "redo is an unsaved change too");
    }

    #[test]
    fn new_open_and_import_clear_the_dirty_flag() {
        let dir = temp_dir("dirty_clear");
        let project = dir.join("song.olt");
        atomic_save(&Song::new(Target::Th3V03), &project).expect("write the project");
        let bin = dir.join("tune.bin");
        std::fs::write(&bin, exported_v03()).expect("write the bin");

        let mut app = blank();
        app.enter_note(48);
        assert!(app.dirty);
        app.new_song();
        assert!(!app.dirty, "File → New starts a clean project");

        app.enter_note(48);
        assert!(app.dirty);
        app.apply_browser_choice(FileKind::Project, crate::fs_browse::Mode::Open, &project)
            .expect("the project opens");
        assert!(!app.dirty, "opening a project clears the dirty flag");

        app.enter_note(48);
        assert!(app.dirty);
        app.import_bin(&bin).expect("the bin imports");
        assert!(!app.dirty, "importing a .bin is a clean baseline");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn request_discard_runs_at_once_when_the_song_is_clean() {
        // New replaces the song immediately.
        let mut app = blank();
        app.song.name = "keep".into(); // fixture write; the clean flag stays
        assert!(!app.dirty);
        app.request_discard(BlockedDiscard::New);
        assert!(app.save_changes.is_none(), "no dialog for a clean song");
        assert_eq!(app.song.name, "untitled", "New ran at once");

        let mut app = blank();
        app.request_discard(BlockedDiscard::Open);
        assert!(app.save_changes.is_none());
        let browser = app.browser.as_ref().expect("the Open browser opened");
        assert_eq!(browser.kind, FileKind::Project);
        assert_eq!(browser.mode, crate::fs_browse::Mode::Open);

        let mut app = blank();
        app.request_discard(BlockedDiscard::Import);
        assert!(app.save_changes.is_none());
        let browser = app.browser.as_ref().expect("the Import browser opened");
        assert_eq!(browser.kind, FileKind::Bin);
        assert_eq!(browser.mode, crate::fs_browse::Mode::Open);

        let mut app = blank();
        app.request_discard(BlockedDiscard::Quit);
        assert!(app.save_changes.is_none());
        assert!(app.quit_requested, "Quit ran at once");
    }

    #[test]
    fn request_discard_asks_first_when_the_song_is_dirty() {
        let cases = [
            BlockedDiscard::New,
            BlockedDiscard::Open,
            BlockedDiscard::Import,
            BlockedDiscard::Quit,
        ];
        for pending in cases {
            let mut app = blank();
            app.song.name = "keep".into();
            app.cursor = PatternCursor { row: 1, field: 0 };
            app.enter_note(48);
            assert!(app.dirty);

            app.request_discard(pending);
            let dialog = app
                .save_changes
                .as_ref()
                .unwrap_or_else(|| panic!("{pending:?}: the modal opens"));
            assert_eq!(dialog.pending, pending);
            assert_eq!(dialog.title, "keep", "the dialog names the song");
            // None of the actions ran.
            assert_eq!(app.song.name, "keep");
            assert_eq!(note_at(&app, 1), Some(48), "the song is untouched");
            assert!(app.browser.is_none(), "{pending:?}: no browser opened yet");
            assert!(!app.quit_requested, "{pending:?}: no quit yet");
        }
    }

    #[test]
    fn the_save_changes_dialog_names_the_song() {
        let mut app = blank();
        app.path = Some(PathBuf::from("/tmp/projects/song.olt"));
        app.song.name = "late".into();
        app.enter_note(48);
        app.request_discard(BlockedDiscard::New);
        assert_eq!(
            app.save_changes.as_ref().unwrap().title,
            "song.olt",
            "the file name wins"
        );
        app.answer_save_changes(SaveAnswer::Cancel);

        let mut app = blank();
        app.song.name = "sketch".into();
        app.enter_note(48);
        app.request_discard(BlockedDiscard::New);
        assert_eq!(app.save_changes.as_ref().unwrap().title, "sketch");
        app.answer_save_changes(SaveAnswer::Cancel);

        let mut app = blank();
        app.song.name.clear();
        app.enter_note(48);
        app.request_discard(BlockedDiscard::New);
        assert_eq!(
            app.save_changes.as_ref().unwrap().title,
            "untitled",
            "an unnamed song falls back to untitled"
        );
    }

    #[test]
    fn cancel_keeps_the_song_and_the_dirty_flag() {
        let mut app = blank();
        app.song.name = "keep".into();
        app.cursor = PatternCursor { row: 1, field: 0 };
        app.enter_note(48);
        let undo_depth = app.undo.depth();

        app.request_discard(BlockedDiscard::New);
        assert!(app.save_changes.is_some());
        app.answer_save_changes(SaveAnswer::Cancel);

        assert!(app.save_changes.is_none(), "the modal closed");
        assert!(app.dirty, "Cancel keeps the unsaved changes");
        assert_eq!(app.song.name, "keep");
        assert_eq!(note_at(&app, 1), Some(48));
        assert_eq!(app.undo.depth(), undo_depth, "nothing was pushed or dropped");
        assert!(app.browser.is_none());
        assert!(!app.quit_requested);
    }

    #[test]
    fn dont_save_proceeds_for_every_blocked_action() {
        // New: replaces the song, clears path/undo/dirty.
        let mut app = blank();
        app.path = Some(PathBuf::from("/tmp/song.olt"));
        app.song.name = "discard me".into();
        app.enter_note(48);
        app.request_discard(BlockedDiscard::New);
        app.answer_save_changes(SaveAnswer::DontSave);
        assert!(app.save_changes.is_none());
        assert_eq!(app.song.name, "untitled", "New replaced the song");
        assert_eq!(app.path, None);
        assert_eq!(app.undo.depth(), 0);
        assert!(!app.dirty);

        // Open: the Open browser opens; still dirty until a file is picked.
        let mut app = blank();
        app.song.name = "discard me".into();
        app.enter_note(48);
        app.request_discard(BlockedDiscard::Open);
        app.answer_save_changes(SaveAnswer::DontSave);
        let browser = app.browser.as_ref().expect("the Open browser opened");
        assert_eq!(browser.kind, FileKind::Project);
        assert_eq!(browser.mode, crate::fs_browse::Mode::Open);
        assert!(app.dirty, "still dirty until the open replaces the song");

        // Import: the Bin browser opens.
        let mut app = blank();
        app.enter_note(48);
        app.request_discard(BlockedDiscard::Import);
        app.answer_save_changes(SaveAnswer::DontSave);
        let browser = app.browser.as_ref().expect("the Import browser opened");
        assert_eq!(browser.kind, FileKind::Bin);
        assert_eq!(browser.mode, crate::fs_browse::Mode::Open);

        // Quit: the close runs (sent as a viewport command on the next frame).
        let mut app = blank();
        app.enter_note(48);
        app.request_discard(BlockedDiscard::Quit);
        app.answer_save_changes(SaveAnswer::DontSave);
        assert!(app.quit_requested, "Quit proceeds after Don't Save");
    }

    #[test]
    fn save_with_an_existing_path_writes_then_proceeds() {
        let dir = temp_dir("save_existing");
        let path = dir.join("existing.olt");
        let mut app = blank();
        app.song.name = "edited".into();
        app.path = Some(path.clone());
        app.cursor = PatternCursor { row: 1, field: 0 };
        app.enter_note(48);
        app.request_discard(BlockedDiscard::New);

        app.answer_save_changes(SaveAnswer::Save);

        assert!(path.is_file(), "Save wrote the edited song before New");
        let saved = save::load_from_file(&path).expect("the written project loads");
        assert_eq!(saved.name, "edited");
        let pat = saved.orders[0][0] as usize;
        assert_eq!(saved.row(0, pat, 1).unwrap().note, Some(48));

        assert_eq!(app.song.name, "untitled", "then New replaced the song");
        assert_eq!(app.path, None);
        assert_eq!(app.undo.depth(), 0);
        assert!(!app.dirty);
        assert!(app.save_changes.is_none());
        assert!(app.browser.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_without_a_path_opens_save_as_and_finishes_after_the_write() {
        let dir = temp_dir("save_as_pending");
        let target = dir.join("pending.olt");
        let mut app = blank();
        app.song.name = "edited".into();
        app.cursor = PatternCursor { row: 1, field: 0 };
        app.enter_note(48);
        app.request_discard(BlockedDiscard::New);

        app.answer_save_changes(SaveAnswer::Save);
        assert!(app.save_changes.is_none(), "the modal closed");
        assert_eq!(app.save_for_pending, Some(BlockedDiscard::New));
        assert_eq!(app.song.name, "edited", "the blocked action waits for the save");
        assert_eq!(note_at(&app, 1), Some(48));
        assert!(app.dirty, "nothing was saved yet");
        let browser = app.browser.as_ref().expect("Save As opened");
        assert_eq!(browser.kind, FileKind::Project);
        assert_eq!(browser.mode, crate::fs_browse::Mode::Save);

        // Point the Save As at a fresh file and confirm it (Enter).
        {
            let browser = app.browser.as_mut().expect("Save As is open");
            browser.set_dir(dir.clone());
            browser.file_name = "pending.olt".into();
        }
        let ctx = egui::Context::default();
        run_frame(&mut app, &ctx, vec![key_event(egui::Key::Enter)]);

        assert!(target.is_file(), "the Save As write happened");
        let saved = save::load_from_file(&target).expect("the saved project loads");
        assert_eq!(saved.name, "edited", "the edited song was written");
        let pat = saved.orders[0][0] as usize;
        assert_eq!(saved.row(0, pat, 1).unwrap().note, Some(48));

        assert!(app.browser.is_none(), "the browser closed");
        assert_eq!(app.save_for_pending, None);
        assert_eq!(app.song.name, "untitled", "the pending New ran after the save");
        assert_eq!(app.path, None);
        assert!(!app.dirty);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_save_aborts_the_blocked_action_and_stays_dirty() {
        let dir = temp_dir("save_fail");
        let path = dir.join("does_not_exist").join("song.olt");
        let mut app = blank();
        app.song.name = "edited".into();
        app.path = Some(path.clone());
        app.cursor = PatternCursor { row: 1, field: 0 };
        app.enter_note(48);
        app.request_discard(BlockedDiscard::New);

        app.answer_save_changes(SaveAnswer::Save);

        assert!(app.save_changes.is_none());
        assert!(
            app.status.as_deref().unwrap().contains("Save failed"),
            "the failure is reported: {:?}",
            app.status
        );
        assert!(app.dirty, "the edit is still unsaved");
        assert_eq!(app.song.name, "edited", "New did not run");
        assert_eq!(note_at(&app, 1), Some(48));
        assert_eq!(app.path.as_deref(), Some(path.as_path()));
        assert!(app.save_for_pending.is_none());
        assert!(app.browser.is_none());
        assert!(!app.quit_requested);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cancelled_save_as_aborts_the_blocked_action_and_stays_dirty() {
        let mut app = blank();
        app.song.name = "edited".into();
        app.cursor = PatternCursor { row: 1, field: 0 };
        app.enter_note(48);
        app.request_discard(BlockedDiscard::New);
        app.answer_save_changes(SaveAnswer::Save);
        assert_eq!(app.save_for_pending, Some(BlockedDiscard::New));
        assert!(app.browser.is_some(), "Save As is open");

        let ctx = egui::Context::default();
        run_frame(&mut app, &ctx, vec![key_event(egui::Key::Escape)]);

        assert!(app.browser.is_none(), "Escape closed the Save As");
        assert_eq!(app.save_for_pending, None, "the pending New was dropped");
        assert_eq!(app.song.name, "edited", "New did not run");
        assert_eq!(note_at(&app, 1), Some(48));
        assert!(app.dirty, "still unsaved");
        assert_eq!(app.path, None);
    }

    #[test]
    fn a_close_request_on_a_dirty_song_is_cancelled_and_opens_the_modal() {
        let mut app = blank();
        app.enter_note(48);
        let ctx = egui::Context::default();
        let cmds = frame_commands(&mut app, &ctx, Vec::new(), true);

        assert!(
            has_command(&cmds, |c| matches!(
                c,
                egui::ViewportCommand::CancelClose
            )),
            "the close is cancelled"
        );
        assert!(
            !has_command(&cmds, |c| matches!(c, egui::ViewportCommand::Close)),
            "the window stays open"
        );
        assert!(!app.quit_requested);
        let dialog = app.save_changes.as_ref().expect("the modal opened");
        assert_eq!(dialog.pending, BlockedDiscard::Quit);
        assert!(app.dirty);
    }

    #[test]
    fn a_close_request_is_ignored_while_the_modal_is_open() {
        let mut app = blank();
        app.enter_note(48);
        let ctx = egui::Context::default();
        let first = frame_commands(&mut app, &ctx, Vec::new(), true);
        assert!(has_command(&first, |c| matches!(
            c,
            egui::ViewportCommand::CancelClose
        )));
        assert!(app.save_changes.is_some());

        // A close request while the modal is up is neither cancelled nor turned
        // into a quit: the user still has to answer the modal.
        let second = frame_commands(&mut app, &ctx, Vec::new(), true);
        assert!(!has_command(&second, |c| matches!(
            c,
            egui::ViewportCommand::CancelClose
        )));
        assert!(!has_command(&second, |c| matches!(
            c,
            egui::ViewportCommand::Close
        )));
        assert!(!app.quit_requested);
        let dialog = app.save_changes.as_ref().expect("the modal is still open");
        assert_eq!(dialog.pending, BlockedDiscard::Quit);
        assert!(app.dirty);

        // Answering Don't Save sends the close on the next frame.
        app.answer_save_changes(SaveAnswer::DontSave);
        let third = frame_commands(&mut app, &ctx, Vec::new(), false);
        assert!(has_command(&third, |c| matches!(
            c,
            egui::ViewportCommand::Close
        )));
        assert!(app.quit_requested);
    }

    #[test]
    fn a_close_request_on_a_clean_song_proceeds() {
        let mut app = blank();
        let ctx = egui::Context::default();
        let cmds = frame_commands(&mut app, &ctx, Vec::new(), true);
        assert!(!has_command(&cmds, |c| matches!(
            c,
            egui::ViewportCommand::CancelClose
        )));
        assert!(has_command(&cmds, |c| matches!(
            c,
            egui::ViewportCommand::Close
        )));
        assert!(app.quit_requested);
        assert!(app.save_changes.is_none());
    }

    #[test]
    fn the_window_title_marks_unsaved_changes_with_an_asterisk() {
        let dir = temp_dir("title_dirty");
        let path = dir.join("song.olt");
        let mut app = blank();
        let ctx = egui::Context::default();

        let cmds = frame_commands(&mut app, &ctx, Vec::new(), false);
        assert!(has_title(&cmds, "olitracker"), "a clean song has no asterisk");

        app.cursor = PatternCursor { row: 1, field: 0 };
        app.enter_note(48);
        let cmds = frame_commands(&mut app, &ctx, Vec::new(), false);
        assert!(
            has_title(&cmds, "olitracker *"),
            "a dirty song gets the asterisk"
        );

        // An unchanged title is not sent again.
        let cmds = frame_commands(&mut app, &ctx, Vec::new(), false);
        assert!(!has_command(&cmds, |c| matches!(
            c,
            egui::ViewportCommand::Title(_)
        )));

        app.path = Some(path);
        app.save();
        let cmds = frame_commands(&mut app, &ctx, Vec::new(), false);
        assert!(has_title(&cmds, "olitracker"), "saving removes the asterisk");

        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- Orders toolbar and mouse through real frames ----------------------
    //
    // These frames draw **only** the Orders window (the same `orders::show` the
    // left column calls), so every label in the frame belongs to it and a test can
    // find a widget by its text and click it. egui decides `clicked` /
    // `secondary_clicked` on the frame that releases the button, using the widget
    // rects of the frame before it, hence the move / press / release frames.

    /// Every text egui painted this frame, with the rectangle it occupies (tooltip
    /// texts included: they are ordinary text shapes on the tooltip layer).
    fn collect_texts(shapes: &[egui::epaint::ClippedShape], out: &mut Vec<(egui::Rect, String)>) {
        for clipped in shapes {
            collect_shape_texts(&clipped.shape, out);
        }
    }

    fn collect_shape_texts(shape: &egui::Shape, out: &mut Vec<(egui::Rect, String)>) {
        match shape {
            egui::Shape::Text(text) => out.push((
                egui::Rect::from_min_size(text.pos, text.galley.size()),
                text.galley.text().to_owned(),
            )),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect_shape_texts(shape, out);
                }
            }
            _ => {}
        }
    }

    /// One frame drawing only the Orders window with `events`; returns the text
    /// shapes it painted.
    fn orders_frame(
        app: &mut OliTrackerApp,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> Vec<(egui::Rect, String)> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(420.0, 600.0),
            )),
            focused: true,
            events,
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                crate::windows::orders::show(app, ui);
            });
        });
        let mut texts = Vec::new();
        collect_texts(&out.shapes, &mut texts);
        texts
    }

    /// Rectangle of the Orders-window widget whose label is exactly `label`.
    fn orders_label(texts: &[(egui::Rect, String)], label: &str) -> egui::Rect {
        texts
            .iter()
            .find(|(_, text)| text == label)
            .unwrap_or_else(|| panic!("no orders widget labelled {label:?}"))
            .0
    }

    /// The rects painted in order row `row` of the orders grid, left to right:
    /// the `ord` label first, then one pattern cell per channel. The rows are
    /// the labels below the `ord` header, grouped top to bottom.
    fn orders_row_rects(
        texts: &[(egui::Rect, String)],
        channels: usize,
        row: usize,
    ) -> Vec<egui::Rect> {
        let header = orders_label(texts, "ord");
        let mut below: Vec<egui::Rect> = texts
            .iter()
            .filter(|(rect, _)| rect.center().y > header.center().y)
            .map(|(rect, _)| *rect)
            .collect();
        below.sort_by(|a, b| a.center().y.partial_cmp(&b.center().y).unwrap());
        let tolerance = below.first().map_or(1.0, |rect| rect.height()) * 0.5;
        let mut rows: Vec<Vec<egui::Rect>> = Vec::new();
        for rect in below {
            match rows.last_mut() {
                Some(group) if (rect.center().y - group[0].center().y).abs() < tolerance => {
                    group.push(rect);
                }
                _ => rows.push(vec![rect]),
            }
        }
        let mut cells = rows.get(row).expect("the grid paints that order row").clone();
        cells.sort_by(|a, b| a.center().x.partial_cmp(&b.center().x).unwrap());
        assert_eq!(
            cells.len(),
            channels + 1,
            "the ord label then one cell per channel"
        );
        cells
    }

    /// Click `button` (with `modifiers`) at `pos` in the Orders window: a frame
    /// that moves the pointer there (so the widget is under it), then a press
    /// frame and a release frame.
    fn click_orders_at(
        app: &mut OliTrackerApp,
        ctx: &egui::Context,
        pos: egui::Pos2,
        button: egui::PointerButton,
        modifiers: egui::Modifiers,
    ) {
        orders_frame(app, ctx, vec![egui::Event::PointerMoved(pos)]);
        orders_frame(
            app,
            ctx,
            vec![egui::Event::PointerButton {
                pos,
                button,
                pressed: true,
                modifiers,
            }],
        );
        orders_frame(
            app,
            ctx,
            vec![egui::Event::PointerButton {
                pos,
                button,
                pressed: false,
                modifiers,
            }],
        );
    }

    /// Click `button` (with `modifiers`) on the Orders-window widget labelled
    /// `label` (a toolbar button).
    fn click_orders(
        app: &mut OliTrackerApp,
        ctx: &egui::Context,
        label: &str,
        button: egui::PointerButton,
        modifiers: egui::Modifiers,
    ) {
        let pos = orders_label(&orders_frame(app, ctx, vec![]), label).center();
        click_orders_at(app, ctx, pos, button, modifiers);
    }

    /// Click `button` on the payload of orders grid `row`: `column` 0 is the
    /// `ord` index label, 1..=channels are the pattern cells.
    fn click_orders_grid(
        app: &mut OliTrackerApp,
        ctx: &egui::Context,
        row: usize,
        column: usize,
        button: egui::PointerButton,
        modifiers: egui::Modifiers,
    ) {
        let channels = app.channel_count();
        // egui::Grid hides itself on its first frame while it measures the column
        // widths, so the first frame only warms the grid up: the `ord` header and
        // the rows are painted from the second frame on.
        orders_frame(app, ctx, vec![]);
        let texts = orders_frame(app, ctx, vec![]);
        let pos = orders_row_rects(&texts, channels, row)[column].center();
        click_orders_at(app, ctx, pos, button, modifiers);
    }

    /// An app with patterns `0..=1` on every channel and the orders table `orders`.
    fn orders_app(orders: &[[u8; 3]]) -> OliTrackerApp {
        let mut app = blank();
        app.song.add_pattern(); // pattern 1 on every channel
        app.song.orders = orders.to_vec();
        app.current_order = 0;
        app.focus = EditFocus::Orders;
        app
    }

    /// The left-click / right-click pair used by the toolbar and grid tests.
    const LEFT: egui::PointerButton = egui::PointerButton::Primary;
    const RIGHT: egui::PointerButton = egui::PointerButton::Secondary;

    #[test]
    fn toolbar_and_grid_clicks_are_shallow_and_the_right_click_variants_deep_clone() {
        let ctx = egui::Context::default();
        let channels = blank().channel_count();
        let pool_sizes = |app: &OliTrackerApp| -> Vec<usize> {
            (0..channels).map(|ch| app.song.patterns[ch].len()).collect()
        };

        // `++` left-click: shallow duplicate right below, no new patterns.
        let mut app = orders_app(&[[1, 0, 0], [0, 1, 0]]);
        let before = pool_sizes(&app);
        click_orders(&mut app, &ctx, "++", LEFT, egui::Modifiers::default());
        assert_eq!(app.song.orders, vec![[1, 0, 0], [1, 0, 0], [0, 1, 0]]);
        assert_eq!(app.current_order, 1, "the copy is selected");
        assert_eq!(pool_sizes(&app), before, "a shallow copy makes no pattern");

        // `++` right-click: deep clone right below, each channel's copy going
        // into its next free slot. ch0 has slots 0 and 1 in use, so it appends
        // slot 2 (the pools grow by one and stay rectangular); ch1 reuses slot 2
        // (the empty padding that append just created) and ch2 reuses the unused
        // padding slot 1.
        let mut app = orders_app(&[[1, 0, 0], [0, 1, 0]]);
        let before = pool_sizes(&app);
        click_orders(&mut app, &ctx, "++", RIGHT, egui::Modifiers::default());
        assert_eq!(app.song.orders.len(), 3, "the deep clone is inserted below");
        assert_eq!(app.current_order, 1);
        assert_eq!(app.song.orders[1], [2, 2, 1], "per-channel next free slot");
        for ch in 0..channels {
            assert_eq!(
                app.song.patterns[ch].len(),
                before[ch] + 1,
                "channel {ch}: only ch0 needed a new slot (the pools stay rectangular)"
            );
        }
        assert_eq!(app.song.orders[2], [0, 1, 0], "the next order moved down");
        assert_eq!(app.song.orders[0], [1, 0, 0], "the source order is untouched");

        // `⇓` left-click: shallow copy at the end of the list.
        let mut app = orders_app(&[[1, 0, 0], [0, 1, 0]]);
        let before = pool_sizes(&app);
        click_orders(&mut app, &ctx, "⇓", LEFT, egui::Modifiers::default());
        assert_eq!(app.song.orders, vec![[1, 0, 0], [0, 1, 0], [1, 0, 0]]);
        assert_eq!(app.current_order, 2, "the appended copy is selected");
        assert_eq!(pool_sizes(&app), before, "a shallow copy makes no pattern");

        // `⇓` right-click: deep clone appended at the end, same per-channel
        // next-free-slot placement as the `++` right-click above.
        let mut app = orders_app(&[[1, 0, 0], [0, 1, 0]]);
        let before = pool_sizes(&app);
        click_orders(&mut app, &ctx, "⇓", RIGHT, egui::Modifiers::default());
        assert_eq!(app.song.orders.len(), 3);
        assert_eq!(app.current_order, 2, "the deep clone is appended and selected");
        assert_eq!(app.song.orders[1], [0, 1, 0], "the other orders are kept");
        assert_eq!(app.song.orders[2], [2, 2, 1], "per-channel next free slot");
        for ch in 0..channels {
            assert_eq!(
                app.song.patterns[ch].len(),
                before[ch] + 1,
                "channel {ch}: only ch0 needed a new slot (the pools stay rectangular)"
            );
        }
    }

    #[test]
    fn pattern_cell_left_click_adds_one_and_right_click_subtracts_one() {
        let ctx = egui::Context::default();

        // Left-click on a cell adds 1, clamped to the last existing pattern.
        let mut app = orders_app(&[[0, 0, 0], [1, 1, 1]]);
        click_orders_grid(&mut app, &ctx, 0, 1, LEFT, egui::Modifiers::default());
        assert_eq!(app.song.orders[0], [1, 0, 0], "left-click adds 1 to that cell");
        assert_eq!(app.current_order, 0);
        assert_eq!(app.cursor_channel(), 0, "the cursor follows the clicked cell");
        assert!(app.focus == EditFocus::Orders, "the orders window takes focus");
        assert_eq!(app.undo.depth(), 1);
        click_orders_grid(&mut app, &ctx, 0, 1, LEFT, egui::Modifiers::default());
        assert_eq!(app.song.orders[0], [1, 0, 0], "clamped at the last pattern");

        // Right-click subtracts 1, clamped at pattern 0.
        click_orders_grid(&mut app, &ctx, 0, 1, RIGHT, egui::Modifiers::default());
        assert_eq!(app.song.orders[0], [0, 0, 0], "right-click subtracts 1");
        click_orders_grid(&mut app, &ctx, 0, 1, RIGHT, egui::Modifiers::default());
        assert_eq!(app.song.orders[0], [0, 0, 0], "clamped at pattern 0");

        // Shift+left-click adds 1 like a plain left-click: the old -1 binding is
        // gone, Shift no longer matters.
        click_orders_grid(&mut app, &ctx, 0, 1, LEFT, egui::Modifiers::SHIFT);
        assert_eq!(app.song.orders[0], [1, 0, 0], "Shift+left-click is still +1");

        // A cell of another order is shown (and edited) by the same click: no
        // "first click only selects" step. Channel 1 of row 1: 1 -> 0.
        click_orders_grid(&mut app, &ctx, 1, 2, RIGHT, egui::Modifiers::default());
        assert_eq!(app.song.orders[1], [1, 0, 1], "only the clicked cell changed");
        assert_eq!(app.current_order, 1, "the clicked row is shown");
        assert_eq!(app.cursor_channel(), 1);
        click_orders_grid(&mut app, &ctx, 1, 2, LEFT, egui::Modifiers::default());
        assert_eq!(app.song.orders[1], [1, 1, 1], "left-click adds 1 again");
        click_orders_grid(&mut app, &ctx, 1, 1, LEFT, egui::Modifiers::default());
        assert_eq!(app.song.orders[1], [1, 1, 1], "clamped at the last pattern");

        // The "entire row" change mode applies to clicks like any other edit
        // (the mode combos are untouched): the whole row moves by the click.
        let mut app = orders_app(&[[0, 0, 0], [1, 1, 1]]);
        app.order_change_mode = OrderChangeMode::EntireRow;
        click_orders_grid(&mut app, &ctx, 1, 2, RIGHT, egui::Modifiers::default());
        assert_eq!(app.song.orders[1], [0, 0, 0], "entire row -1");
        assert_eq!(app.song.orders[0], [0, 0, 0], "the other row is untouched");
    }

    #[test]
    fn right_click_on_the_ord_column_duplicates_below_and_the_grid_never_deep_clones() {
        let ctx = egui::Context::default();
        let channels = blank().channel_count();
        let pool_sizes = |app: &OliTrackerApp| -> Vec<usize> {
            (0..channels).map(|ch| app.song.patterns[ch].len()).collect()
        };

        // Right-click on the `ord` column of row 1: a shallow copy right below.
        let mut app = orders_app(&[[1, 0, 0], [0, 1, 0]]);
        let before = pool_sizes(&app);
        click_orders_grid(&mut app, &ctx, 1, 0, RIGHT, egui::Modifiers::default());
        assert_eq!(
            app.song.orders,
            vec![[1, 0, 0], [0, 1, 0], [0, 1, 0]],
            "the copy goes right below the clicked row"
        );
        assert_eq!(app.current_order, 2, "the copy is selected");
        assert_eq!(pool_sizes(&app), before, "a shallow copy makes no pattern");
        assert_eq!(app.undo.depth(), 1, "one snapshot");

        // Right-click on the `ord` column of row 0 duplicates row 0, not the
        // shown order: the clicked row is selected first, then duplicated.
        let mut app = orders_app(&[[1, 0, 0], [0, 1, 0]]);
        app.current_order = 1;
        click_orders_grid(&mut app, &ctx, 0, 0, RIGHT, egui::Modifiers::default());
        assert_eq!(app.song.orders, vec![[1, 0, 0], [1, 0, 0], [0, 1, 0]]);
        assert_eq!(app.current_order, 1, "the copy of the clicked row is shown");
        assert_eq!(app.undo.depth(), 1);

        // Right-click on a pattern cell only subtracts 1: no order is added and
        // no pattern is cloned (the grid has no deep clone any more).
        let mut app = orders_app(&[[1, 1, 0], [0, 1, 0]]);
        let before = pool_sizes(&app);
        click_orders_grid(&mut app, &ctx, 0, 2, RIGHT, egui::Modifiers::default());
        assert_eq!(app.song.orders, vec![[1, 0, 0], [0, 1, 0]]);
        assert_eq!(pool_sizes(&app), before, "no pattern was cloned");
        assert_eq!(app.undo.depth(), 1);
    }

    #[test]
    fn every_orders_toolbar_action_pushes_one_undo_and_dirties_while_remove_keeps_the_last_order() {
        let ctx = egui::Context::default();
        let three_orders = || {
            let mut app = orders_app(&[[1, 0, 0], [0, 1, 0], [1, 1, 0]]);
            app.current_order = 1; // the middle order: both move directions work
            app
        };

        // The `-` button keeps the last remaining order: no edit, no undo.
        let mut app = orders_app(&[[1, 0, 0]]);
        click_orders(&mut app, &ctx, "-", LEFT, egui::Modifiers::default());
        assert_eq!(app.song.orders, vec![[1, 0, 0]], "the last order stays");
        assert_eq!(app.undo.depth(), 0, "a blocked remove pushes no undo");
        assert!(!app.dirty, "a blocked remove does not dirty the song");

        // One click, one undo snapshot, dirty — for every toolbar button and
        // every mouse action in the grid.
        let actions: Vec<(&str, Box<dyn Fn(&mut OliTrackerApp)>)> = vec![
            (
                "+",
                Box::new(|app| click_orders(app, &ctx, "+", LEFT, egui::Modifiers::default())),
            ),
            (
                "-",
                Box::new(|app| click_orders(app, &ctx, "-", LEFT, egui::Modifiers::default())),
            ),
            (
                "++",
                Box::new(|app| click_orders(app, &ctx, "++", LEFT, egui::Modifiers::default())),
            ),
            (
                "++ right-click",
                Box::new(|app| click_orders(app, &ctx, "++", RIGHT, egui::Modifiers::default())),
            ),
            (
                "↑",
                Box::new(|app| click_orders(app, &ctx, "↑", LEFT, egui::Modifiers::default())),
            ),
            (
                "↓",
                Box::new(|app| click_orders(app, &ctx, "↓", LEFT, egui::Modifiers::default())),
            ),
            (
                "⇓",
                Box::new(|app| click_orders(app, &ctx, "⇓", LEFT, egui::Modifiers::default())),
            ),
            (
                "⇓ right-click",
                Box::new(|app| click_orders(app, &ctx, "⇓", RIGHT, egui::Modifiers::default())),
            ),
            (
                "+ pattern",
                Box::new(|app| {
                    click_orders(app, &ctx, "+ pattern", LEFT, egui::Modifiers::default())
                }),
            ),
            (
                "cell left-click",
                Box::new(|app| {
                    click_orders_grid(app, &ctx, 1, 1, LEFT, egui::Modifiers::default())
                }),
            ),
            (
                "cell right-click",
                Box::new(|app| {
                    click_orders_grid(app, &ctx, 1, 1, RIGHT, egui::Modifiers::default())
                }),
            ),
            (
                "ord column right-click",
                Box::new(|app| {
                    click_orders_grid(app, &ctx, 1, 0, RIGHT, egui::Modifiers::default())
                }),
            ),
        ];
        for (name, act) in &actions {
            let mut app = three_orders();
            act(&mut app);
            assert_eq!(app.undo.depth(), 1, "{name}: exactly one undo snapshot");
            assert!(app.dirty, "{name}: the song is marked dirty");
        }
    }

    #[test]
    fn every_orders_toolbar_button_has_a_hover_tooltip() {
        let ctx = egui::Context::default();
        // The tooltip is asked for as soon as the pointer is over the button:
        // no still-pointer wait or delay in the test frame.
        ctx.style_mut(|style| {
            style.interaction.show_tooltips_only_when_still = false;
            style.interaction.tooltip_delay = 0.0;
        });
        let mut app = orders_app(&[[1, 0, 0], [0, 1, 0]]);

        // One entry per button, in the required left-to-right toolbar order:
        // (glyph, hover tooltip, whether the tooltip names a right-click
        // variant of the button).
        let buttons: [(&str, &str, bool); 7] = [
            ("+", "Add a new order at the end of the song.", false),
            (
                "-",
                "Remove the selected order (at least one order is kept).",
                false,
            ),
            (
                "++",
                "Duplicate the selected order below (right-click: deep clone).",
                true,
            ),
            ("↑", "Move the selected order up (Alt+Up).", false),
            ("↓", "Move the selected order down (Alt+Down).", false),
            (
                "⇓",
                "Copy the selected order to the end of the song (right-click: deep clone at end).",
                true,
            ),
            (
                "+ pattern",
                "Append a new pattern and point the highlighted cell at it.",
                false,
            ),
        ];

        // Baseline frame: the pointer is nowhere, so no tooltip is painted.
        let texts = orders_frame(&mut app, &ctx, vec![]);
        for (label, hint, right_click) in buttons {
            assert!(
                texts.iter().all(|(_, text)| text != hint),
                "{label}: the tooltip is only shown while hovering"
            );
            if right_click {
                assert!(
                    hint.contains("right-click"),
                    "{label}: the tooltip mentions the right-click variant"
                );
            }
        }

        // The six order buttons sit left to right in the specified order.
        let xs: Vec<f32> = ["+", "-", "++", "↑", "↓", "⇓"]
            .iter()
            .map(|label| orders_label(&texts, label).center().x)
            .collect();
        assert!(
            xs.windows(2).all(|pair| pair[0] < pair[1]),
            "toolbar order + - ++ ↑ ↓ ⇓ left to right: {xs:?}"
        );

        // Hovering each button in turn paints its tooltip. The tooltip is a
        // brand-new egui area on the frame the pointer lands, and egui keeps a
        // new area hidden for that one measuring frame; the next frame shows it.
        for (label, hint, _) in buttons {
            let pos = orders_label(&texts, label).center();
            orders_frame(&mut app, &ctx, vec![egui::Event::PointerMoved(pos)]);
            let still = orders_frame(&mut app, &ctx, vec![]);
            assert!(
                still.iter().any(|(_, text)| text == hint),
                "{label}: hovering shows {hint:?}"
            );
        }
    }
}
