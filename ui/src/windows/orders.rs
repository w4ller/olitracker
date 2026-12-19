//! Orders window (UI_SPEC "Orders window"): arrange patterns per channel.
//!
//! One column per channel, one pattern index per cell (hex). Clicking a row shows
//! it in the pattern window; left-clicking a pattern cell adds 1 (clamped to an
//! existing pattern), right-clicking one subtracts 1, and typing hex edits the
//! highlighted cell. Right-clicking the `ord` column duplicates that order below
//! (shallow); the toolbar has `+` / `-` / `++` / `↑` / `↓` / `⇓` plus `+ pattern`,
//! where the right-click on `++` deep-clones below and on `⇓` deep-clones at the
//! end. All edits push an undo snapshot. The order (and its cells) currently
//! sounding during playback is highlighted green, and the playing order is
//! scrolled into view when it leaves the visible window (step 8g).
//!
//! This draws the **top half of the left column**; the split with the tabbed lists
//! below (a draggable separator) is [`crate::windows::columns::left`].

use eframe::egui;

use super::{take_hex, take_key, take_key_mod};
use crate::app::{EditFocus, OliTrackerApp, OrderChangeMode, OrderEditMode};

/// Background of the orders edit cursor cell.
const CURSOR_BG: egui::Color32 = egui::Color32::from_rgb(52, 82, 132);
/// Background of the order row that is currently playing.
const PLAY_BG: egui::Color32 = egui::Color32::from_rgb(28, 66, 38);

/// The four order edit modes, in the combo-box order (Furnace's order).
const ORDER_EDIT_MODES: [OrderEditMode; 4] = [
    OrderEditMode::ClickToChange,
    OrderEditMode::TypeNoScroll,
    OrderEditMode::TypeScrollHorizontal,
    OrderEditMode::TypeScrollVertical,
];

/// Label shown for an [`OrderEditMode`] (Furnace's names).
fn edit_mode_label(mode: OrderEditMode) -> &'static str {
    match mode {
        OrderEditMode::ClickToChange => "Click to change",
        OrderEditMode::TypeNoScroll => "Select and type (don't scroll)",
        OrderEditMode::TypeScrollHorizontal => "Select and type (scroll horizontally)",
        OrderEditMode::TypeScrollVertical => "Select and type (scroll vertically)",
    }
}

/// Label shown for an [`OrderChangeMode`] (Furnace's names).
fn change_mode_label(mode: OrderChangeMode) -> &'static str {
    match mode {
        OrderChangeMode::One => "one",
        OrderChangeMode::EntireRow => "entire row",
    }
}

/// Toolbar tooltips (English, Furnace-like wording). The two right-click
/// variants name their deeper action; they are the only deep-clone entry points.
const ADD_HINT: &str = "Add a new order at the end of the song.";
const REMOVE_HINT: &str = "Remove the selected order (at least one order is kept).";
const DUPLICATE_HINT: &str = "Duplicate the selected order below (right-click: deep clone).";
const MOVE_UP_HINT: &str = "Move the selected order up (Alt+Up).";
const MOVE_DOWN_HINT: &str = "Move the selected order down (Alt+Down).";
const TO_END_HINT: &str =
    "Copy the selected order to the end of the song (right-click: deep clone at end).";
const CREATE_PATTERN_HINT: &str = "Append a new pattern and point the highlighted cell at it.";

/// A small toolbar button whose label is a monospace arrow glyph. The default
/// proportional font has no arrow glyphs (they would render as a box), the
/// monospace font does — see `toolbar_glyphs_render_in_the_default_fonts`.
fn arrow_button(ui: &mut egui::Ui, glyph: &str, hint: &str) -> egui::Response {
    ui.add(egui::Button::new(egui::RichText::new(glyph).monospace()))
        .on_hover_text(hint)
}

/// Render the orders grid into the given UI (top half of the left column).
pub fn show(app: &mut OliTrackerApp, ui: &mut egui::Ui) {
    // A half-typed index belongs to the orders window: dropping focus abandons it.
    if app.focus != EditFocus::Orders {
        app.order_typed = None;
    }
    handle_input(app, ui.ctx());
    ui.heading("Orders");

    ui.horizontal_wrapped(|ui| {
        // `+` / `-` / `++` / `↑` / `↓` / `⇓` in this order, then `+ pattern`
        // and the two mode combos. The right-click variants of `++` and `⇓` are
        // the only deep-clone entry points (the grid right-click is the per-cell
        // -1 / duplicate, see [`grid`]).
        if ui
            .button("+")
            .on_hover_text(ADD_HINT)
            .clicked()
        {
            app.add_order();
        }
        if ui
            .button("-")
            .on_hover_text(REMOVE_HINT)
            .clicked()
        {
            app.remove_order();
        }
        let duplicate = ui.button("++").on_hover_text(DUPLICATE_HINT);
        if duplicate.clicked() {
            app.duplicate_order();
        }
        if duplicate.secondary_clicked() {
            app.deep_clone_order();
        }
        if arrow_button(ui, "↑", MOVE_UP_HINT).clicked() {
            app.move_order(-1);
        }
        if arrow_button(ui, "↓", MOVE_DOWN_HINT).clicked() {
            app.move_order(1);
        }
        let to_end = arrow_button(ui, "⇓", TO_END_HINT);
        if to_end.clicked() {
            app.duplicate_order_at_end();
        }
        if to_end.secondary_clicked() {
            app.deep_clone_order_at_end();
        }
        if ui
            .button("+ pattern")
            .on_hover_text(CREATE_PATTERN_HINT)
            .clicked()
        {
            app.create_pattern();
        }

        // Order edit mode and order change mode: session-only settings (never
        // saved, never dirty, never undone), modelled on Furnace's two order
        // buttons. Compact combo boxes so the active mode is readable.
        let edit_combo = egui::ComboBox::from_id_source("order_edit_mode")
            .selected_text(edit_mode_label(app.order_edit_mode))
            .width(170.0)
            .show_ui(ui, |ui| {
                for mode in ORDER_EDIT_MODES {
                    if ui
                        .selectable_value(&mut app.order_edit_mode, mode, edit_mode_label(mode))
                        .changed()
                    {
                        app.order_typed = None;
                    }
                }
            });
        edit_combo.response.on_hover_text(
            "Order edit mode (session only): click-to-change or select-and-type, \
             with optional cursor scroll after the second hex digit.",
        );
        let change_combo = egui::ComboBox::from_id_source("order_change_mode")
            .selected_text(change_mode_label(app.order_change_mode))
            .width(90.0)
            .show_ui(ui, |ui| {
                for mode in [OrderChangeMode::One, OrderChangeMode::EntireRow] {
                    ui.selectable_value(&mut app.order_change_mode, mode, change_mode_label(mode));
                }
            });
        change_combo.response.on_hover_text(
            "Order change mode (session only): change only the highlighted cell \
             or every channel of the order row.",
        );
    });
    ui.label(
        egui::RichText::new(
            "click a row to show it · left-click cell +1 / right-click cell -1 · \
             right-click ord duplicates below · Alt+Up/Down moves",
        )
        .small()
        .weak(),
    );
    ui.separator();

    // Snapshot orders so we can mutate `app` while iterating the grid.
    let orders = app.song.orders.clone();
    let current = app.current_order;
    let focus_orders = app.focus == EditFocus::Orders;
    let channels = app.channel_count();
    // The highlighted cell follows the shared cursor: the shown order (row) and
    // the pattern-view cursor's channel (column) — see [`highlighted_cell`].
    let cursor = highlighted_cell(orders.len(), current, app.cursor_channel(), channels);
    // Order currently playing back, if any (shared with the audio callback).
    let playing_order = app.playing_position().map(|(order, _)| order);

    // Rows visible at the current panel height: the area is user-resizable (see
    // [`crate::windows::columns::left`]), so this changes when the separator is
    // dragged or the window is resized.
    let row_h = super::text_row_height(ui);
    let visible_rows = ((ui.available_height() / row_h).floor() as usize).max(1);

    // Follow the playing order: scroll it back into view when it leaves the window.
    // The index math is the pure [`ensure_visible`]; the offset comes from the
    // previous frame's `orders_top_row`, so a user scroll is only overridden while
    // the playhead is (or would be) off screen.
    let followed_top = playing_order
        .and_then(|target| ensure_visible(app.orders_top_row, visible_rows, target, orders.len()));

    let mut area = egui::ScrollArea::vertical()
        .id_source("orders_scroll")
        .auto_shrink([false; 2]);
    if let Some(top) = followed_top {
        area = area.vertical_scroll_offset(top as f32 * row_h);
    }
    let out = area.show(ui, |ui| {
        grid(app, ui, &orders, channels, current, cursor, focus_orders, playing_order);
    });

    // Remember the scroll position (in rows) for the next follow decision.
    if row_h > 0.0 {
        app.orders_top_row = (out.state.offset.y / row_h).round().max(0.0) as usize;
    }
}

/// Draw the order grid: one row per order, one column per channel.
///
/// Everything it needs is passed in, so the caller keeps ownership of `app` and can
/// react to clicks afterwards (the grid itself only moves the cursor/selection).
#[allow(clippy::too_many_arguments)]
fn grid(
    app: &mut OliTrackerApp,
    ui: &mut egui::Ui,
    orders: &[[u8; 3]],
    channels: usize,
    current: usize,
    cursor: (usize, usize),
    focus_orders: bool,
    playing_order: Option<usize>,
) {
    egui::Grid::new("orders_grid")
        .striped(true)
        .show(ui, |ui| {
            ui.label("ord");
            for ch in 0..channels {
                ui.label(format!("CH{}", ch + 1));
            }
            ui.end_row();

            for (o, order) in orders.iter().enumerate() {
                let is_playing = playing_order == Some(o);
                // Order index: bold when it is the shown order, green when it is
                // the order currently playing back.
                let mut ord_rt = egui::RichText::new(format!("{o:02X}")).monospace();
                if o == current {
                    ord_rt = ord_rt.strong();
                }
                if is_playing {
                    ord_rt = ord_rt
                        .color(egui::Color32::LIGHT_GREEN)
                        .background_color(PLAY_BG);
                }
                let ord_resp = ui.add(
                    egui::Label::new(ord_rt)
                        .selectable(false)
                        .sense(egui::Sense::click()),
                );
                if ord_resp.clicked() {
                    super::surrender_focus(ui.ctx());
                    app.focus = EditFocus::Orders;
                    app.select_order(o);
                }
                if ord_resp.secondary_clicked() {
                    // Right-click on the `ord` column: duplicate that order
                    // below (shallow — the copy keeps pointing at the same
                    // patterns). Deep clone lives on the toolbar only.
                    super::surrender_focus(ui.ctx());
                    app.focus = EditFocus::Orders;
                    app.select_order(o);
                    app.duplicate_order();
                }
                for ch in 0..channels {
                    let idx = order.get(ch).copied().unwrap_or(0);
                    let mut rt = egui::RichText::new(format!("{idx:02X}")).monospace();
                    if focus_orders && cursor == (o, ch) {
                        rt = rt.background_color(CURSOR_BG);
                    } else if is_playing {
                        rt = rt
                            .color(egui::Color32::LIGHT_GREEN)
                            .background_color(PLAY_BG);
                    }
                    let resp = ui
                        .add(egui::Label::new(rt).selectable(false).sense(egui::Sense::click()));
                    if resp.clicked() {
                        // Left-click on a pattern cell: show that order, point
                        // the shared cursor at the cell and add 1 (clamped to an
                        // existing pattern). Shift no longer subtracts.
                        super::surrender_focus(ui.ctx());
                        app.focus = EditFocus::Orders;
                        app.set_cursor_channel(ch);
                        app.select_order(o);
                        app.nudge_order(o, ch, 1);
                    }
                    if resp.secondary_clicked() {
                        // Right-click on a pattern cell: subtract 1 (clamped at
                        // pattern 0). Never a deep clone — that is on the toolbar.
                        super::surrender_focus(ui.ctx());
                        app.focus = EditFocus::Orders;
                        app.set_cursor_channel(ch);
                        app.select_order(o);
                        app.nudge_order(o, ch, -1);
                    }
                }

                ui.end_row();
            }
        });
}

/// The orders cell the shared cursor points at: the shown order (row) and the
/// pattern-view cursor's channel (column), both clamped into the grid.
///
/// The orders window highlights this one cell and the hex entry edits it, so the
/// two windows share a single cursor (the pattern-view cursor's channel picks the
/// orders column). Pure, so the link is testable without a frame.
pub fn highlighted_cell(
    order_count: usize,
    current_order: usize,
    cursor_channel: usize,
    channels: usize,
) -> (usize, usize) {
    let row = current_order.min(order_count.saturating_sub(1));
    let col = cursor_channel.min(channels.saturating_sub(1));
    (row, col)
}

/// Smallest scroll offset **in rows** that brings `target` inside a window of
/// `visible` rows starting at `top`, or `None` when it is already visible.
///
/// The result is clamped to the last full window (`total - visible`), so following
/// the playhead never scrolls past the end and never parks the last orders alone at
/// the top. Pure, so the follow behaviour is testable without a window.
pub fn ensure_visible(top: usize, visible: usize, target: usize, total: usize) -> Option<usize> {
    let visible = visible.max(1);
    if target >= top && target < top + visible {
        return None;
    }
    let want = if target < top {
        target
    } else {
        // Land the target on the last visible row: the playhead then walks down the
        // window and only scrolls again when it reaches the bottom edge.
        target + 1 - visible
    };
    let max_top = total.saturating_sub(visible);
    Some(want.min(max_top))
}

/// Process keyboard editing for the orders window (only when it has focus and
/// no dialog or text field owns the keyboard).
fn handle_input(app: &mut OliTrackerApp, ctx: &egui::Context) {
    if app.focus != EditFocus::Orders {
        return;
    }
    // Never edit behind a text field, the file browser or a modal (the "save
    // changes?" and yes/no confirmation dialogs own the keyboard while open).
    // A half-typed index is abandoned so it can never combine with a later digit.
    if ctx.wants_keyboard_input()
        || app.browser.is_some()
        || app.confirm.is_some()
        || app.save_changes.is_some()
    {
        app.order_typed = None;
        return;
    }
    // Alt+Up/Alt+Down move the selected order; plain Up/Down move the cursor.
    // The Alt combos are matched first because egui's `consume_key` ignores extra
    // Alt/Shift modifiers (a plain `take_key(ArrowUp)` would otherwise eat them).
    if take_key_mod(ctx, egui::Modifiers::ALT, egui::Key::ArrowUp) {
        app.move_order(-1);
    } else if take_key_mod(ctx, egui::Modifiers::ALT, egui::Key::ArrowDown) {
        app.move_order(1);
    } else if take_key(ctx, egui::Key::ArrowUp) {
        app.order_move_row(-1);
    } else if take_key(ctx, egui::Key::ArrowDown) {
        app.order_move_row(1);
    }
    if take_key(ctx, egui::Key::ArrowLeft) {
        app.order_move_channel(-1);
    }
    if take_key(ctx, egui::Key::ArrowRight) {
        app.order_move_channel(1);
    }
    if take_key(ctx, egui::Key::Insert) {
        app.add_order();
    }
    if take_key(ctx, egui::Key::Delete) {
        app.remove_order();
    }
    if ctx.input(|i| i.modifiers.command || i.modifiers.alt) {
        return;
    }
    if let Some(digit) = take_hex(ctx) {
        app.enter_order_hex(digit);
    }
}

#[cfg(test)]
mod tests {
    use super::{ensure_visible, highlighted_cell};
    use eframe::egui;

    #[test]
    fn toolbar_glyphs_render_in_the_default_fonts() {
        // The arrow buttons draw with the monospace family: egui's built-in
        // proportional font has no arrows, so `↑`/`↓`/`⇓` there would be a box.
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        let mono = egui::FontId::monospace(14.0);
        for glyph in ["↑", "↓", "⇓"] {
            assert!(
                ctx.fonts(|f| f.has_glyph(&mono, glyph.chars().next().unwrap())),
                "{glyph:?} is missing from the default monospace font"
            );
        }
    }

    #[test]
    fn the_highlighted_cell_follows_the_shown_order_and_cursor_channel() {
        // Row = shown order, column = pattern-view cursor channel.
        assert_eq!(highlighted_cell(4, 2, 1, 3), (2, 1));
        assert_eq!(highlighted_cell(8, 0, 2, 3), (0, 2));
        // Out-of-range inputs are clamped into the grid instead of panicking.
        assert_eq!(highlighted_cell(4, 9, 7, 3), (3, 2));
        assert_eq!(highlighted_cell(0, 5, 1, 3), (0, 1));
        assert_eq!(highlighted_cell(4, 0, 0, 0), (0, 0));
    }

    #[test]
    fn a_visible_target_is_left_alone() {
        // 8 rows shown, playhead inside them: no scroll at all.
        assert_eq!(ensure_visible(0, 8, 0, 32), None);
        assert_eq!(ensure_visible(0, 8, 7, 32), None);
        assert_eq!(ensure_visible(4, 8, 4, 32), None);
        assert_eq!(ensure_visible(4, 8, 11, 32), None);
    }

    #[test]
    fn a_target_below_the_window_lands_on_the_last_row() {
        // Top 0, 8 visible: order 8 scrolls to 8 + 1 - 8 = 1 so it is the last row.
        assert_eq!(ensure_visible(0, 8, 8, 32), Some(1));
        assert_eq!(ensure_visible(0, 8, 12, 32), Some(5));
        assert_eq!(ensure_visible(10, 8, 25, 40), Some(18));
    }

    #[test]
    fn a_target_above_the_window_becomes_the_top() {
        assert_eq!(ensure_visible(10, 8, 9, 32), Some(9));
        assert_eq!(ensure_visible(10, 8, 0, 32), Some(0));
    }

    #[test]
    fn the_window_never_scrolls_past_the_end() {
        // 40 orders, 8 visible: the last full window starts at 32.
        assert_eq!(ensure_visible(0, 8, 39, 40), Some(32));
        assert_eq!(ensure_visible(30, 8, 39, 40), Some(32));
        // The whole song fits: nothing to scroll.
        assert_eq!(ensure_visible(0, 8, 5, 6), None);
        assert_eq!(ensure_visible(0, 8, 0, 0), None);
    }

    #[test]
    fn a_degenerate_visible_count_still_shows_the_target() {
        // Panel too short for one row: treat it as one row instead of dividing by 0.
        assert_eq!(ensure_visible(0, 0, 3, 10), Some(3));
        assert_eq!(ensure_visible(0, 0, 0, 10), None);
    }

    #[test]
    fn following_walks_down_one_row_at_a_time() {
        // Playing orders 0..16 with 8 rows visible: nothing scrolls until the
        // playhead leaves the window at row 8, then the window follows row by row
        // (the playhead stays on the bottom edge).
        let mut top = 0;
        let mut scrolls = Vec::new();
        for target in 0..16 {
            if let Some(new_top) = ensure_visible(top, 8, target, 64) {
                top = new_top;
                scrolls.push((target, top));
            }
        }
        let expected: Vec<(usize, usize)> = (8..16).map(|t| (t, t - 7)).collect();
        assert_eq!(scrolls, expected);
    }
}
