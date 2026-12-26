# UI specification

egui/eframe frontend for olitracker. Fixed Furnace-like panels (no docking for
now, decision 14). The model is `olitracker_core::song`; export is
`olitracker_core::th3`. `core` stays headless and std-only.

## Layout (step 8g)

Furnace-like three-column layout: fixed **left column**, **central pattern**,
**right editor panel**, plus the transport bar on top and the status bar at the
bottom. Every column is user-resizable; nothing about it is stored in the `.olt`
file (sizes and tabs are UI state only, kept by egui/`tabs` while the app runs).

```text
┌ top menu: File Edit Settings View Help ────────────────────────────────────────┐
├ transport bar (target · BPM · tempo mode · length · play · enter mode) ────────┤
│┌ left column ──────┐┌ pattern (centre, unchanged) ────────┐┌ right panel ─────┐│
││ Orders            ││  row │ CH1 .. CHn                  ││ Instrument │Wavetable││
││  (title, toolbar) ││  00 │ .. .. .. ..                 ││ Sample   ☑link tabs││
││  00 01 02 03      ││  01 │ .. .. .. ..                 ││ ────────────────  ││
││  ...  min 8 rows  ││  ...│                             ││ <the editor of   ││
││ ══ drag separator ││     │                             ││  the selected    ││
││ [Ins|Wav|Sample]  ││     │                             ││  item>           ││
││  + dup del ↑ ↓    ││     │                             ││                  ││
││  name: ______     ││     │                             ││                  ││
││  00 Bass     min  ││     │                             ││                  ││
││  8 rows (scroll)  ││     │                             ││                  ││
│└───────────────────┘└───────────────────────────────────┘└──────────────────┘│
├ status bar (cursor / alerts / audition source) ───────────────────────────────┤
```

- **Left column** — one `SidePanel::left` (resizable, default 230 px, clamped
  180..=460 px) with two stacked areas:
  - **TOP: Orders**, drawn in a nested resizable `TopBottomPanel` whose
    separator is the drag handle between the two areas. Minimum height shows
    **8 order rows** without scrolling; longer order lists scroll
    (`ScrollArea::vertical().auto_shrink([false; 2])`). The playing-order
    highlight and the follow behaviour are unchanged, and follow scrolls the
    playing order back into view when it leaves the visible window
    (`windows::orders::ensure_visible`, pure + unit-tested).
  - **BOTTOM: tabbed lists** — one tab per list (`Instruments`, `Wavetables`,
    `Samples`), each with its own toolbar (`+ dup del ↑ ↓`, `wav` in Samples), the
    selected item's `name:` field and the list itself; minimum height ≈ 8 rows,
    longer lists scroll.
- **Right panel** — one `SidePanel::right` (resizable, default 340 px, clamped
  300..=720 px) holding a single tabbed editor panel: `Instrument`,
  `Wavetable`, `Sample`. Each tab is the previous editor content unchanged and
  shows the currently selected item of the matching list.
- **Linked tabs** — the `☑ link tabs` toggle (right panel, default **on**) keeps
  the two tab bars in sync: picking a tab on either side switches the other.
  Selecting an entry in a list always shows its editor tab. Tabs and the toggle
  are UI state (`windows::tabs::TabState`, pure + unit-tested), never saved in the
  `.olt` file.
- **Audition source** is unchanged: a click in a list or in any editor tab makes
  the selected list item the audition source; a click in the pattern grid makes
  the pattern cursor the source (shown in the status bar). The audition source
  only picks **which** instrument/volume sounds: it never takes the keyboard
  away from the pattern grid, so typing in the grid still follows the cursor
  column (see **Column rule** / **Keyboard audition** below).
- **View menu**: `Left column (orders + lists)`, `Editors
  (instrument/wavetable/sample)`, `Pattern`, `Speed / transport`, `Export`,
  `Reset layout`. The old standalone *Orders*, *Lists*, *Instrument editor*,
  *Wavetable editor* and *Sample editor* entries are gone — those areas are now
  parts of the two columns (nothing was lost: each is a tab or a split of a
  column).
- **egui 0.27 notes:** there is no splitter widget, so the Orders/lists split is a
  nested `TopBottomPanel::top(...).resizable(true).show_inside(...)` inside the
  left `SidePanel` — its drag handle is the separator and its height lives in
  egui's `PanelState` memory. `auto_shrink([false; 2])` on the scroll areas keeps
  the minimum heights and the full panel width. `SidePanel::width_range` is the
  0.27 name for the width clamp.

## Conventions

- Notes are shown as musical names: `C-0`..`B-7`, `OFF` for note-off, matching the
  model (0..=95 semitone, 96 = OFF; `C-3` = note `36` = the player's reference note,
  `freq::REF_NOTE`). They are stored/edited as names, never as TH3 frequency
  counters (decision 16).
- A cell field that is `None` is empty/inherited. The grid paints it as the
  greyed `..` placeholder (never as a value) and paints an explicitly set value
  normally; there are no separate "set" flags (decision 3). For the **volume**
  field that means: `..` = inherit the channel's running level (`0F` at song
  start, the engine/exporter semantics), a two-digit hex value = an explicit
  level. The instrument's fixed volume is a list/editor default only and is
  never written into a cell (decision 1 erratum).
- Columns unsupported by the current target are greyed but never cleared
  (decision 4). The set of supported columns comes from `TargetProfile`
  (decision 11).
- Undo/redo is snapshot-based at the song level (decision 13).
- Keyboard is primary. Pattern key map (egui 0.27 / eframe 0.27):
  - **Move / cell selection:** Up/Down by row; Left/Right by sub-column field
    (note, instrument, volume, effect kind, effect parameter, then the next
    channel). Shift+Up/Down/Left/Right extend a cell-level rectangular selection
    over `(row, global field)` space: the anchor stays fixed and the cursor
    follows the moving edge (Shift+Down on a note cell selects just that one
    note column; Shift+Right then Shift+Down selects note+instrument over two
    rows; Shift+Left/Up invert the same way, clamped at the grid edges). Escape
    or any unshifted arrow clears the selection; unshifted arrows still move the
    cursor exactly as before. Ctrl+A extends the selection to every row
    (`0..=pattern_length - 1`) while keeping its horizontal sub-column span: a
    collapsed cursor selects all rows of its own single column, a partial or
    multi-column selection expands vertically over just those columns, and a
    selection spanning every column selects the whole grid; a reversed
    Shift+Left/Right drag keeps its direction and repeated Ctrl+A never widens
    the span.
  - **Notes:** lower row `Z S X D C V G B H N J M` is the base octave; upper row
    `Q 2 W 3 E R 5 T 6 Y 7 U I` is one octave higher (`Q` = `C` of base+1). Base
    octave defaults to 3 (`Z` = `C-3`, `Q` = `C-4`). With EDIT ON a note key
    writes the note + selected instrument and advances the cursor by the
    session `edit_step` rows — **one row down** by default — in the same
    channel/column (see **Note entry** above); `Tab` (which writes `OFF`)
    advances the same way; hex keys never move the cursor, and Delete leaves it
    where it is.
  - **Column rule (hex digits vs note keys):** the **cursor column decides the key
    map before the note-key table is consulted** (`windows::pattern::key_target`,
    pure and unit-tested). On the **note** column a piano key enters a note
    (audition always, write only with EDIT ON) and the hex-only keys
    `0 1 4 8 9 A F` do nothing. On **every other column** (instrument, volume,
    effect kind, effect parameter) the keys are **hex digits first**: the nine keys
    that are both (`C D E B 2 3 5 6 7`) enter their **digit** and never play a note;
    with EDIT OFF nothing is written and nothing auditions; note-only keys
    (`Z S X V G H N J M , Q W R T Y U I`) do nothing there. Hex entry is not gated
    by the note-key table.
  - **Octave:** numpad `/` down, numpad `*` up (`[` / `]` are secondary).
  - **Data:** hex `0-9 A-F` edits instrument/volume/effect. **Instrument** and
    **effect** fields are bytes, so a keystroke shifts the value left by four bits
    (`1` then `2` = `0x12`); the **volume** field is a **single nibble**
    (`Row::volume` is `0..=15`), so a keystroke **sets** it (`C` = 12, `0` = a real
    volume 0 — there is no high digit to shift in). Hex entry never moves the
    cursor. Tab writes `OFF` into the cursor's note column from any column and
    advances the cursor by the session `edit_step` rows (default **one row
    down**), exactly like note entry (see **Tab / focus** below); Delete clears.
    Space toggles **edit mode** (OFF =
    note/hex keys do not write and neither a note key nor Tab advances the
    cursor; the cursor still moves with the arrows). The toolbar shows
    `EDIT ON`/`OFF`.
  - **Keyboard audition:** the note keys sound through the preview voices, but only
    where they would also write a note: outside the pattern grid (lists,
    instrument/wavetable/sample editors — the audition source is then the selected
    list item) and inside it **only on the note column**. On a hex column the same
    keys are silent. The **keyboard owner** decides the gate, not the audition
    source: while the pattern grid has focus it receives the keys
    (`windows::pattern::handle_input`), so a hex column stays silent even when a
    list/editor is the audition source — that source only picks the instrument,
    volume and channel the preview resolves (`List` = selected item and its
    fixed default volume; `Pattern` = the cursor cell's instrument and the volume
    the cell plays: its own volume, else the last explicit volume above it in
    that channel/pattern, else `0F`). **Target fidelity:** a `Pattern`-source
    audition follows what the current target actually exports, while a
    `List`-source audition (Instruments/Wavetables/Samples lists and the
    instrument/sample editor Play buttons) stays target-unrestricted so any
    wavetable or PCM sample always previews from the right-hand panels. In the
    grid, on **0x05** (no volume column, one fixed instrument per channel) the
    volume is forced to `0F` and the instrument is the first wavetable
    instrument used on the cursor channel (the `scan_v05` rule, falling back to
    the resolved instrument when the channel references none); a **sample**
    instrument stays **silent** with a status hint where the exporter emits no
    PCM — `0x03 has no PCM channel — sample instrument is not exported here`
    on 0x03/0x05, `PCM samples only export on channel 3 (CH2) for 0x04/0x06`
    on channels 0/1 of 0x04/0x06 — and auditions normally on 0x04/0x06 channel
    index 2 (the third grid channel) with the target's clock and PCM
    increments (an imported 0x06 file keeps its own 97-entry increment table).
    The status-bar readout shows the silent resolution (`Audition: silent — …`)
    and `current_audition` is `None` there. A target change resyncs the preview
    tick clock, frequency table and PCM increments and releases every held
    preview voice. **Emulated mode:** with the catalog toggle on
    **Emulated 6809**, a `Pattern`-source audition renders the note through the
    matched catalog 6809 player instead of opening a preview voice
    (`grid_uses_emulated_audition`): the resolved cursor cell becomes a one-note
    throwaway song (`core::preview::audition_song` — the real target, tempo,
    instruments, wavetables and samples verbatim, one order, a sparse 64-row
    pattern, plus the cursor row's allowed column-0 effect minus `0x0D`
    break/`0xF0` BPM), rendered for a bounded **0.5 s** at the host rate
    (`EMULATED_AUDITION_SECONDS`) and played from a separate fixed-size bank
    mixed on the same 6-bit DAC budget. The key-up drops the render immediately
    (no fade), so a key held longer than 0.5 s goes quiet until it is pressed
    again. If the render fails — e.g. the payload exceeds the spec's `song_max`
    — the status line shows
    `emulated 0xNN audition failed (<reason>) — using the fast preview` and the
    note falls back to the preview voice, so a key press always sounds. A
    `List`/editor audition, and every audition in Measured mode, keeps the fast
    `PreviewBank` path. The mute and silent-resolution gates above still run
    first, so those cases never start a render; switching the engine, muting
    the channel, `set_target` or stopping playback cuts a held render. An
    imported 0x06 file auditions with the **canonical** 0x06 tables (the mini
    song is authored), not with the file's own tables. Nothing auditions while
    a text field, the file browser or a modal dialog (yes/no confirmation, "save
    changes?") owns the keyboard.
    Octave keys, Tab, Backspace/Delete, arrows and the clipboard
    shortcuts are column independent; a key-up always releases the voice its
    key-down started, even if the cursor moved to another column meanwhile.
  - **Tab / focus:** while edit mode is ON and the pattern has the keyboard (no
    text field focused, no dialog open), Tab writes `OFF` into the cursor row's
    note column (from any sub-column) and then advances the cursor by the
    session `edit_step` rows (default **one row down**) in the same channel and
    sub-column (clamped at the last pattern row, any block selection
    collapsed), exactly like note entry; it does **not** move
    egui keyboard focus. Shift+Tab is unassigned and is likewise swallowed — it
    writes no `OFF` and does not move the cursor. With edit mode OFF — or when a
    text field / dialog has focus — Tab and Shift+Tab keep their normal egui
    focus navigation and the grid neither writes nor moves. (egui 0.27 resolves
    the Tab focus move in `begin_pass`, before `update`, so the editor cancels it
    there rather than consuming the key.)
  - **Clipboard:** Ctrl+C / Ctrl+X / Ctrl+V copy/cut/paste only the selected
    rectangular block of sub-column cells (a collapsed selection is a single
    cell). Copy/Cut also publish the block as OS clipboard text — one line per
    block row, two-digit uppercase hex cells, `..` for empty cells (e.g.
    `3C 12` / `3E 34`) — through `ctx.copy_text` at the end of the frame:
    egui-winit only emits `Event::Paste` for Ctrl+V when the OS clipboard is
    non-empty. Ctrl+V parses that text back into a block (a block from another
    instance or a text editor pastes too; `..`, `...` and `--` are empty cells;
    text that is not a hex block keeps the in-app block clipboard). Paste starts
    at the cursor, keeps the copied rectangle's shape and clips at the pattern
    and field-grid edges; fx kind and fx value are separate cells (a non-empty
    paste updates only its half, an empty one clears the effect slot, matching
    Delete). The cursor then moves to the row immediately below the pasted block
    (clamped to the last pattern row, field unchanged) and the block selection
    collapses, so repeated pastes stack the block down the pattern. The Edit
    menu, the toolbar buttons and Ctrl+C/X/V all call the same methods. Skipped
    while a text field has egui keyboard focus or a dialog / the file browser is
    open, so text copy/paste is never hijacked. Ctrl+A extends the selection to
    every row of the current horizontal sub-column span — the active selection's
    columns, or the single cursor sub-column when collapsed; a selection spanning
    all columns selects the whole grid — without widening into other columns
    (pressing it again is idempotent). The Edit menu's Select All and the
    toolbar `Sel all` button call the same method;
    Ctrl+Z / Ctrl+Y undo/redo. In egui 0.27 copy/cut/paste arrive as
    `Event::Copy`/`Event::Cut`/`Event::Paste`, not key events.
  - **Transport:** Enter toggles playback. When stopped it runs the action
    selected in the transport bar's **Enter plays:** radio group (the **shown
    order** is `current_order`, switched by the Orders grid and `select_order`):
    - **Play** — starts at row 0 of the shown order and then continues through
      the following orders as a normal song play (the song loops at its end
      like **Play**). Same start as the **Play order** button
      (`play_from_order_start`); the **Play** button itself still starts at
      order 00 row 0;
    - **Play here** — starts at the shown order + pattern cursor row and
      continues through the following orders like **Play** (it does not loop
      the single order), same as **Play here** (the default, so Enter keeps its
      old behaviour);
    - **Play order** — starts at row 0 of the shown order and **loops that
      order only**, never advancing to the next order
      (`Engine::set_loop_order`, the preview-only loop-order playback state —
      not song data, not saved, invisible to the exporters). No transport
      button does this: the **Play order** button still plays past the order.

    When playing, Enter still stops like **Stop** (unchanged), in every mode.
    The group is a mutually exclusive egui radio group (`radio_value` on one
    enum field, `enter_play_mode`, so exactly one radio is always selected) on
    its own compact row inside the transport bar; the selection is session
    state only and is never written to the `.olt`. Clicking **Play**, **Play
    here**, **Play order** or **Stop** always runs that button's own action and
    does not move the radio. Enter starts the engine via `Engine::with_start`
    at the selected position (no scan-back; `play_enter_mode` calls
    `play_from_order_start` / `play_from_cursor` / `play_order_looped`) and
    passes the order to loop only for **Play order** (`set_loop_order`, `None`
    for the other two). Esc is unassigned. Enter is ignored while a text field
    / DragValue has focus or a dialog is open (the file browser, the "save
    changes?" modal or the yes/no confirmation), so text and numeric entry and
    dialog keys keep working.
  - **Catalog preview engine toggle:** the same compact transport row shows
    `<variant> engine: Measured / Emulated 6809`, with the label derived from
    the matching `PLAYER_SPECS` entry (`0x06 engine:` for 0x06 today). Session/UI
    state only (`engine_mode`, default **Measured**): never in `.olt`, never
    undoable, and reset to Measured on New / Open / Import and every target
    change. The radio group is **catalog-gated**: it is enabled when the
    generated player catalog has a spec whose `variant` matches the song
    target's `variant_id()` (currently 0x03, 0x04 and 0x06), disabled (greyed)
    when no spec matches (0x05), and forcing Emulated without a matching spec
    is ignored (`effective_engine_mode` resolves to Measured). Adding a ready
    player manifest therefore offers its variant without a UI change. Changing
    the engine while playing stops the transport exactly like a target switch,
    so the engines are never swapped mid-stream; press **Play** again. Emulated
    mode synchronously renders the matched real 6809 player for a bounded
    **10 s** at the host rate into an in-memory buffer via
    `Player::render_authored` (retained raw bytes when they carry the spec's
    variant, otherwise `th3::export`: the frozen exporters for 0x03/0x04 and
    the 0x06 serializer for authored 0x06) and feeds it to
    the same cpal callback as the measured engine; no WAV cache is written to
    disk. Payload limits (`song_max`/`song_limit`) come from the selected spec
    and oversized payloads are refused with that limit. The measured Engine
    stays the default preview path. The emulated buffer is a full mix and has
    no live row playhead in this milestone (the playhead atomic stays idle);
    per-channel mute remains the measured-engine mix switch. When the 10 s
    buffer ends the stream returns to true silence; press Play to render it
    again. In the same mode the **pattern-grid keyboard audition** renders each
    key press through the same catalog player for a bounded 0.5 s and plays that
    buffer beside the song (see **Keyboard audition** above); the right-hand
    lists and editors keep the fast preview voices, and switching the toggle
    cuts a held audition.
  - **Note entry:** typing a note (EDIT ON) writes the **note** and stamps the
    **selected instrument** into the cell, then advances the cursor by the
    session `edit_step` rows (default **one row down**, see **Edit step** below)
    in the same channel and column (clamped at the last pattern row, any
    block selection collapsed) so a melody can be typed without pressing Down.
    The cell **volume is left exactly as it was**: `None` stays `None` (inherit
    the channel's running level) and an existing `Some(v)` is preserved — the
    instrument's fixed volume is a list/editor default only and is never stamped
    into cells (decision 1 and its erratum). With EDIT OFF a note key neither
    writes nor moves the cursor (it only auditions), and an offset past the note
    range (`B-7` reached) is a no-op. Hex entry never moves the cursor. A
    pattern-source preview resolves the volume the way the song plays: the
    cursor cell's volume, else the last explicit volume above the cursor in that
    channel/pattern, else `0F` (a list/editor preview uses the instrument's
    fixed volume). The key's own preview is resolved **before** the write and
    the advance (`handle_audition_keys` runs before `windows::pattern::show`),
    so a note key sounds the row it was typed into, and key-up still releases
    the voice its key-down started.
    **`OFF` (`Tab`) follows the same rule:** with EDIT ON it writes `OFF` into
    the cursor row's note column (from any sub-column, stamping no instrument or
    volume) and then advances the cursor by the same `edit_step` rows (default
    one row) in the same channel and sub-column (clamped, block selection
    collapsed); with EDIT OFF, or when a text field / dialog owns the keyboard,
    `Tab` keeps its egui focus navigation and nothing is written or moved, and
    Shift+Tab never writes or moves.
    **Edit step (`OliTrackerApp::edit_step`, session state):** the row advance
    after a note or `OFF` write is configurable. `edit_step` is an internal
    session-only counter, default `1`; `0` writes and stays on the row (the block
    selection still collapses), `N` jumps `N` rows, and any jump that would
    overshoot clamps on the last pattern row. `set_edit_step` clamps to
    `0..=255`. It is never a `Song` field, never written to `.olt` and never
    part of an undo snapshot (the undo stack clones `Song`); EDIT OFF and hex
    entry never advance the cursor whatever the step. **No UI control exposes it
    yet** — the toolbar widget is deferred, so users currently always get the
    default of one row.
  - **Focus:** clicking anywhere in the **Pattern** or **Orders** grid clears any
    egui text-field/DragValue focus (BPM, pattern length, …) so the tracker
    shortcuts resume immediately; pressing Enter/Escape inside those fields also
    drops focus.
  - egui 0.27 has no distinct numpad key variants, so numpad `/` and `*` are
    delivered as text events and handled there; `Key::Slash` covers the
    main-keyboard `/`.

## Top menu

- **Purpose:** global actions.
- **Data read/written:** current song, save/load paths, audio stream.
- **Actions:**
  - *File:* New, Open `.olt`, Import `.bin`…, Save, Save As, Import WAV… (Open /
    Save As / both imports all go through the internal **file browser**, see
    below), Export (opens the Export popup), Quit. New / Open `.olt` /
    Import `.bin`… / Quit are **discarding actions**: with unsaved changes they
    are first gated by the "save changes?" modal (see below); with a clean song
    they run immediately.
  - *Edit:* Undo, Redo, Cut/Copy/Paste (cell and block), Select All (the same
    `select_all` as Ctrl+A: all rows of the selected sub-columns, or the cursor
    sub-column when collapsed).
  - *Settings:* shortcuts, theme, font, audio device, row highlight (added last,
    decision 15).
  - *View:* show/hide the left column, the right editor panel, the pattern and the
    speed/export areas; reset layout.
  - *Help:* About, TH3 format link, variant→player matrix link.
- **Not copied from Furnace:** file-format auto-update dialogs and the multi
  format "save as module" matrix (we have exactly one format: `.olt`).

## Orders window

- **Where:** top half of the left column (step 8g), above the tabbed lists and
  separated from them by a draggable separator; it shows at least 8 order rows and
  scrolls beyond that.
- **Purpose:** arrange patterns per channel per order.
- **Data read/written:** `song.orders` — one column per channel, one pattern
  index per channel (decision 5).
- **Actions:** add/duplicate/duplicate-at-end/remove orders, move the selected
  order up or down, edit a pattern index (two-digit hex), insert a new pattern,
  deep-clone an order. Channel count comes from the target profile
  (decision 11). The order row (and its cells) currently sounding during playback
  is highlighted green (shared `Engine::position()` playhead) and the follow
  scrolls that order into view when it leaves the visible rows.
- **Shared cursor (Furnace-style link):** the highlighted cell is
  `(current_order, cursor_channel())` — the shown order row and the pattern-view
  cursor's channel — computed by the pure `windows::orders::highlighted_cell`
  (clamped into the grid, unit-tested). The blue cursor cell is drawn only while
  the Orders window owns the keyboard (`EditFocus::Orders`); the green playing
  row stays on top. Clicking an order cell puts the pattern cursor on that column
  (`OliTrackerApp::set_cursor_channel`); Left/Right (`order_move_channel`) move
  the same channel cursor, while Up/Down (`order_move_row`) switch the shown
  order (and the pattern window's order). Hex entry edits this shared cell.
- **Buttons (above the grid):** `+ order`, `dup` (insert a shallow copy right
  after the selected order), `remove`, `+ pattern` (append a new pattern and
  point the highlighted cell at it), `up` / `down` (move the selected order one
  row, swapping it with its neighbour — also **Alt+Up / Alt+Down** in the grid),
  `dup end` (append a shallow copy of the selected order to the end of the song).
  Every command pushes one undo snapshot and keeps the moved/copied order
  selected; a move past either end is a no-op with no undo step.
- **Deep clone:** **right-click** on an order row or cell deep-clones that order
  (no confirmation dialog): every channel's referenced pattern is copied into
  that channel's **next free slot** (`core::song::Song::clone_pattern_into` —
  the lowest pattern index of the channel that no order references for that
  channel *and* whose pattern is empty, e.g. an empty rectangular padding slot),
  so `(00, 00, 00)` over a single pattern clones to `(01, 01, 01)` and the pools
  grow by one slot for the whole clone instead of one per channel. Unreferenced
  patterns that still hold data are never overwritten: when no free slot exists
  a fresh rectangular slot is appended (the other channels are padded with empty
  patterns). The new order is inserted right below the source and selected. A
  cell whose pattern cannot be cloned (out-of-range index or the 256-pattern
  ceiling with no free slot) keeps its original index. One undo snapshot.
- **Order edit mode** (combo box, session state only — never saved in `.olt`,
  never dirty, never undone; default **Click to change**):
  - **Click to change** — left-click on the shown order's cell adds 1
    (Shift+left-click subtracts 1), clamped to an existing pattern / 0; clicking
    another order's cell only selects that order first. Hex typing still works
    and does not scroll.
  - **Select and type (don't scroll)** — type two hex digits; the cursor stays.
  - **Select and type (scroll horizontally)** — after the second digit move to
    the next channel, wrapping to CH1.
  - **Select and type (scroll vertically)** — after the second digit move to the
    next order, clamped at the last order.
- **Order change mode** (combo box, session state only; default **one**):
  - **one** — an edit (typed value or click nudge) touches only the highlighted
    channel's cell.
  - **entire row** — the same edit (typed value or ±1) is applied to every
    channel's cell of the order row, each clamped to its own channel's existing
    patterns.
- **Two-digit hex entry:** the first nibble is buffered in
  `OliTrackerApp::order_typed` (no write, no undo step yet); the second commits
  `(hi << 4) | digit`, clamped to the last existing pattern of each edited
  channel and never above `0xFF`. One undo snapshot per committed entry. Moving
  the cursor, switching order, changing the edit mode, leaving the Orders focus
  or a dialog opening drops a half-typed nibble. Typing is gated on
  `EditFocus::Orders` and ignored while a text field/DragValue has focus or the
  file browser, "save changes?" modal or yes/no confirmation is open (the same
  guard as the transport keys).
- **Not copied from Furnace:** per-order tempo/name columns and multiple
  subsongs (out of scope).

## Pattern window

- **Purpose:** edit the song grid.
- **Data read/written:** `song.patterns`, `song.pattern_length` (1..256, global,
  decision 6), `song.effect_columns` (default 1). Each cell: note, instrument,
  volume, and `effect_columns` effects (type + parameter), each field `Option`
  (`None` = empty/inherited, decision 3).
- **Actions:** cursor navigation; note/instrument/volume/effect entry (a typed
  note stamps the selected instrument only and advances the cursor by the
  session `edit_step` rows, default one row down, leaving the cell volume
  empty/inherited — see **Note entry** under
  conventions; the volume byte is one nibble, so a hex key sets it while
  instrument/effect bytes shift, and hex entry never moves the cursor); `OFF` /
  empty (Tab writes `OFF` into the row's note column and, like note entry,
  advances the cursor by `edit_step` rows, default one row down); cell-block
  select, copy, paste, delete (only
  the selected sub-column fields; a collapsed selection is a single-cell
  operation);
  **insert row** / **delete row** via the `+row`/`-row` toolbar buttons (shift
  the rows, keep the global length — `Song::insert_row`/`Song::delete_row`);
  effect-column count via the `fx cols` control; column greying driven by the
  target profile; play-from-cursor.
- **Cell selection:** an anchor cell plus the cursor cell form a rectangular
  block in `(row, global sub-column field)` space (the global field index runs
  across all channels; fields are note, instrument, volume, and kind/param per
  effect column). `SelectionRect::extended` is the pure anchor-fixed,
  edge-clamped math (`SelectionRect::bounds` normalizes inverted drags) and
  `OliTrackerApp::selection_bounds` returns the inclusive bounds.
  `SelectionRect::expanded_to_all_rows` is the pure column-preserving select-all
  (stretch rows to `0..rows-1`, keep both fields and their drag direction);
  `OliTrackerApp::select_all` (Edit menu, toolbar `Sel all`, Ctrl+A) applies it
  to the current selection, so a collapsed cursor selects its own sub-column, a
  partial or multi-column selection expands vertically over just those columns,
  and a full-row selection selects the whole grid. The painter
  fills only the selected cell runs (never whole rows/channels, inter-channel
  gaps unhighlighted) and the cursor fill remains one field cell.
- **Playback follow:** while playing, the window follows the playing order by
  default (toolbar `follow` toggle) and each channel header shows that channel's
  pattern index (`CHn XX`). The sounding row is highlighted; turning follow off
  keeps the shown order fixed so a different order can be edited during playback.
  The playing-row/order highlight and the pattern header index both read the
  read-only `Engine::position()` playhead shared through an `AtomicUsize`.
  While the playing row is highlighted the grid also keeps it visible
  vertically: `follow_offset` is page-style (when the playing row leaves the
  viewport the view jumps so the row is the first visible one, clamped to the
  last full window, and row 0 returns to the top with the headers after a loop).
  A manual wheel scroll stays where the user left it until the playing row
  leaves the window, at which point follow snaps again; stopped playback leaves
  the view put. `OliTrackerApp::pattern_top_row` (UI state, never saved) records
  the top scroll row (headers are scroll rows 0 and 1) for the next follow
  decision.
- **Grid geometry (one source of truth, `ui::windows::pattern_geometry`):** the
  grid is a single fixed-size allocation painted with the `Painter` (never an
  auto-sized `Grid`), so the text length of a cell can never move a column.
  Every column has a constant width in points — `ROW_NUM_W` 28, `NOTE_W` 34,
  `INST_W` 24, `VOL_W` 24, `FX_KIND_W` 20, `FX_PARAM_W` 24 — and every channel
  block is followed by a fixed `CHANNEL_GAP_W` 12. A block is note + instrument
  + volume + one kind/param pair per effect column, so it has the same width for
  every channel and channel *n* starts at `ROW_NUM_W + n * (block_w + gap)`.
  `GridGeometry` derives every x from those constants plus a row height;
  `GridLayout` turns it into the two header rows, the data cells, the
  beat/playing-row bands, the selection and cursor fills, and the inverse
  hit-test (`cell_at`) used by clicks. Header cells and data cells are the
  **same** rectangle, an empty cell (`...`, `..`) is exactly as wide as a filled
  one, and the speaker toggle lives in a fixed `ICON_SLOT_W` 18 slot inside the
  header block, so it never widens the note column. Unit tests assert
  header/cell column equality, the fixed pitch, the hit-test round trip and the
  painted x positions in a real frame.
- **Channel mute (audio only):** each `CHn` header carries a small **speaker
  toggle**, drawn with the `Painter` (a cone plus two waves when audible, a dimmed
  cone with a cross plus a dimmed `CHn` label when muted) because the default egui
  font has no speaker glyph — an emoji would render as a box; tooltip
  `Mute/unmute channel N`. A muted channel is removed from the **preview mix
  only**: `Engine::set_muted` drops its DAC contribution while its phase/PCM
  position, instrument and volume keep running, so the row clock, the order flow,
  tempo events (0xF0 on channel 0), breaks and loops behave exactly as when
  audible. The mute takes effect immediately while playing (the live engine is
  reached through the shared mixer state — no restart, no re-sync) and unmuting
  resumes in phase with an unmuted run. An audition note on a muted channel is
  refused with a status line, and engaging a mute cuts the notes that channel is
  holding; the lists/editors preview the *selected instrument*, which is not
  channel-scoped, so a mute does not apply there (documented, not silent). One
  toggle per `Target::channel_count()` channel. The state is **session/UI only** —
  not in `Song`, not in the `.olt`, not in the undo stack, reset to "all audible"
  on New/Open/Import. Exports are unaffected: `th3::export` takes a `Song` and
  never sees the engine, so the `.bin` and its self-check stay byte-identical
  whatever the mute state.
- **Pattern break (`0x0D`) in playback:** the preview engine plays each order for
  its exported `playLength` — a column-0 `0x0D` on any channel ends the order
  after that row sounds and the playhead (grid highlight, Orders highlight and
  pattern follow) jumps to the next order, row 0. The parameter is ignored,
  extra columns are storage/editor only (decision 19), and **Play order** loops
  the shortened order.
- **BPM changes (`0xF0`) in playback:** the preview engine honors a column-0
  `0xF0` on channel 0 (parameter `1..=255`) from its own row on, with the same
  integer `samples_per_row` the exporter writes: the tempo persists across
  orders, resets to the song's initial tempo on wrap and restores an order's
  entry tempo when **Play order** loops it (decision 20). `0x00`, channels 1/2,
  extra columns and a `0xF0` on or after a break row are inert. The Speed
  panel's "player ≈ BPM" label is unchanged: it still derives from `song.bpm`,
  not from `0xF0` events at the playhead (follow-up).
- **Effect columns:** `song.effect_columns` is resized with
  `Song::set_effect_columns`; reducing it drops the tail columns, so the UI first
  asks `Song::effects_lost_if_reduced_to` how many non-empty effects would be lost
  and asks for confirmation before applying (decision 3). Extra columns are
  storage/editor only.
- **Not copied from Furnace:** multiple effect columns as a first-class export
  feature — the editor can hold more than one (`effect_columns`), but the
  engine and exporters read only the first column until effect ID 0x06+ is
  ratified (decision 3, decision 7).

## Instruments / Wavetables / Samples lists

- **Where:** bottom half of the left column (step 8g) as three **tabs** —
  `Instruments`, `Wavetables`, `Samples` — one list visible at a time, each with
  its own toolbar, its `name:` field and a scrolling list (min ≈ 8 rows).
- **Purpose:** navigate the three flat named lists (decision 2).
- **Data read/written:** `song.instruments`, `song.wavetables`, `song.samples`
  (names only here).
- **Actions:** select (clicking drives the editors), add, duplicate, delete,
  rename, and (Samples row) **import a WAV** with the `wav` button. IDs are
  indices, shown in hex. Deleting an item that is still referenced
  opens a confirmation listing its users (instruments referencing a
  wavetable/sample; cell count for an instrument); on confirm the references are
  reindexed so the song stays consistent (`Song::{remove_wavetable,
  remove_sample, remove_instrument}`, gated by the pure `users_of_wavetable` /
  `users_of_sample` / `cell_count_using_instrument`). Items can be **reordered**
  with the toolbar `↑`/`↓` buttons: adjacent swaps remap every reference
  (`Song::{swap_instruments, swap_wavetables, swap_samples}` remap instrument
  sources and pattern cells via the pure `swap_index`) so the song keeps
  resolving the same data (the list order is only an editor index).
- **Not copied from Furnace:** folders/tags, macro envelopes, per-instrument
  "amiga" flags — our instrument is just a reference + a fixed volume.

## Instrument editor

- **Where:** `Instrument` tab of the right editor panel (step 8g); shows the
  selected instrument of the Instruments list.
- **Purpose:** edit one instrument.
- **Data read/written:** `Instrument { name, source, volume }`.
- **Actions:** rename (`TextEdit`, undo per commit); pick source type (radio
  wavetable vs sample) and index (combo by hex id + name); set the fixed volume
  `0..=$F` (a **default applied when a note is entered**; it never multiplies or
  gates the cell volume — decision 1, Q3); preview = a small waveform of the
  resolved source (`quantize_wavetable` / `resolved_sample_data`, same as export)
  — a sample shows a warning line when its resolved length exceeds
  `MAX_SAMPLE_LEN` — plus the note under the pattern cursor and a **Play note
  (C-4)** button gated to ~0.5 s. Clicking this editor (or the instrument list)
  marks the instrument as the **audition source**, whose resolved
  instrument/volume is shown in the status bar; the keyboard auditions it
  polyphonically on the shared stream (step 8e). While this panel is the audition
  source the key row auditions **the selected instrument** wherever the pattern
  grid does not own the keyboard (Orders, lists, the editors); typing in the
  pattern grid still follows the cursor column, so a hex column stays silent and
  enters its digit (see **Column rule** / **Keyboard audition** above).
- **Not copied from Furnace:** macros, envelopes, arpeggio tables, FM/other
  chip parameters.

## Wavetable editor

- **Where:** `Wavetable` tab of the right editor panel (step 8g).
- **Purpose:** edit one wavetable.
- **Data read/written:** `Wavetable { name, width, height, points }` where each
  point is in `0..=height` and `points.len() == width`. Length (width) and
  amplitude resolution (height) are variable; the default/standard is
  **256 wide x height 21** (`Wavetable::standard`), i.e. DAC-native `0..=21`
  points (decision 8). `quantize_wavetable(&wavetable, &profile)` yields the
  exported/preview `[0..=21; 256]` — nearest-neighbour width resample +
  round-half-up height rescale — and feeds both preview and export
  (decision 10).
- **Actions:** edit `name`; edit **Width** and **Height** (defaults 256 / 21,
  clamped to 4096 x 1024) — a resize **resamples** the existing points
  (nearest-neighbour via the pure `resample_points`) so the shape is kept;
  choose a numeric view (**Dec/Hex**) to inspect and enter points; freehand
  **draw** with interpolation so fast strokes leave no gaps; a **Steps/Lines**
  plot toggle; presets (sine, saw, square + duty, triangle, noise, clear) via
  the pure `preset_points`; a **quantized preview** beside the source for the
  current target. Each stroke / preset / resize / rename is one undo snapshot.
  Width/height edits preserve the `points.len() == width` and `point <= height`
  invariants (`Wavetable::new` rejects violations). WAV import is **not
  implemented yet**.
- **Not copied from Furnace:** chip-specific wavetable packing and the hex-only
  view — we offer both draw and an optional numeric Dec/Hex view. **FM and
  WaveTools are not in scope for now**: a wavetable is a plain point array.

## Default wavetables (startup)

- **Where:** discovered when the UI process starts, from the first existing
  folder of: `$OLITRACKER_WAVETABLES` (authoritative when set), `./wavetables`,
  `<repo>/ui/wavetables`, `<repo>/wavetables`. Format spec:
  `wavetables/0-21/README.md`.
- **Format:** range folders named `0-<max>` (positive decimal, no leading zeros)
  contain `<name>.bin` files of exactly 256 raw bytes, each in `0..=<max>`;
  `height` = `<max>`. Only `*.bin` files are read. Invalid files/folders are
  skipped (non-range folders silently; invalid `.bin` files with a warning), and
  a missing/empty root is silent.
- **Behavior (session state, not saved in `.olt`):** the loader returns validated
  `Wavetable`s ordered by range `<max>` ascending then stem ascending, with
  duplicate stems disambiguated as `<stem>@<max>` (then `-2`, `-3`, ...).
  `main` passes them to `OliTrackerApp::with_default_wavetables`, which appends
  them **after the built-in `square`** in the startup preview song and in every
  **File → New** song. No instruments are auto-created (`instrument 0` still
  references `square`). **Open** and **Import .bin** never merge them in: an
  opened/imported song keeps exactly the wavetables stored in it. The status bar
  shows the loaded count or the first skipped file at startup; nothing is added
  to the undo stack. Target limits are unchanged: `quantize_wavetable` rescales
  a `0-31` table to the target's per-channel max on preview/export.
- **Not copied from Furnace:** no wavetable browser, tags or per-chip packing;
  a dropped-in 256-byte file is all that is needed.

## Sample editor

- **Where:** `Sample` tab of the right editor panel (step 8g).
- **Purpose:** edit one sample at source resolution.
- **Data read/written:** `Sample { name, data, source, loop_start }`.
  `source: Option<SourcePcm>` keeps the full-resolution mono data from WAV
  import; when `Some` it is authoritative and `data` is a derived cache
  produced by `quantize_sample(source, profile, target_rate)` (resample to the
  PCM tick rate, normalize signed i16 → `0..=max`); `None` only for legacy/demo
  data where `data` is authoritative (decision 9). Editing an operation that
  needs a source on a legacy sample converts it once with
  `Sample::ensure_source` (`dequantize_levels`, the exact inverse of
  `quantize_sample` at the target rate) — opening/editing a legacy sample
  changes **zero** exported bytes. `Sample::refresh_cache` re-derives `data` and
  keeps `loop_start` inside the new length; the cache is deliberately **not**
  truncated to `MAX_SAMPLE_LEN`, so `sample_size_warning` can report an
  oversized sample (the exporter truncates it at export time).
- **Imported WAVs:** std-only RIFF/WAVE reader (`core/src/wav.rs`,
  `parse_wav` → `WavPcm { rate_hz, channels, bits, samples }`): PCM 8/16/24-bit,
  mono or stereo (averaged down to mono), extra chunks skipped with the RIFF pad
  byte, sizes clamped. The bit depth is canonicalised to i16 in `source`; the
  file's own depth/channel count is only shown in the status line.
- **Actions:** File → **Import WAV…** (the internal file browser filtered to
  `.wav`; no new dependency) or the `wav` button in the Samples list — one undo
  snapshot, the new sample becomes the selection, status reports rate/length (and
  the oversize warning);
  rename; **drag on the source plot** to select (click clears it — no selection
  means the whole sample); **trim / cut / reverse / normalize / gain (1–800 %) /
  remove DC / fade in / fade out / silence**, each one undo snapshot and a no-op
  when nothing changes; **loop** checkbox + clamped start index (one-shot when
  off); **Play note (C-4)** auditions the resolved bytes on the shared preview
  voices, gated to ~0.5 s, at the volume of the first instrument pointing at the
  sample; **steps/lines** plot mode, zoom ±/fit and a scroll index — zoomed out
  the waveform is a min/max envelope, zoomed in a Steps/Lines trace; a
  **quantized preview** beside the source drawn with `resolved_sample_data` (the
  same resolver as the exporter and the preview), so what is shown is what is
  heard and exported.
- **Not copied from Furnace:** bit-depth/resample dialogs that mutate the source
  in place — we keep the source and quantize as a derived view; no low-pass
  filter, no resampling to an arbitrary rate, no sample-accurate loop points
  beyond the forward loop start.

## Speed / BPM + pattern length panel

- **Purpose:** song-wide tempo and length.
- **Data read/written:** `song.bpm`, `song.rows_per_beat`, `song.tempo_mode`
  (Legacy/Exact), `song.pattern_length`; reads `Timing::effective_bpm_at` for
  the "player ≈ BPM" label (which derives from the exact integer stored in the
  bin, not the requested BPM).
- **Actions:** set BPM, rows-per-beat, tempo mode, pattern length (with a real
  resize that preserves data). The transport buttons **Play** / **Play here** /
  **Play order** start the engine at order 00 row 0, the pattern cursor (shown
  order + cursor row) and the first row of the shown order and then play on
  through the following orders; **Stop** stops. Under them, the **Enter
  plays:** radio group picks what the Enter shortcut runs when stopped — see
  "Keyboard shortcuts". It is UI/session state only (`enter_play_mode`,
  default Play here): never in the `.olt`, never undoable, and the buttons
  never change it. The three modes differ from the buttons: **Play** starts at
  row 0 of the shown order (like **Play order**), **Play here** matches **Play
  here**, and **Play order** loops the shown order only (a single-order loop,
  `Engine::set_loop_order`, that no button performs). No "speed" control
  (decision 7).
- **Not copied from Furnace:** per-order speed/tempo and multiple timing
  "clocks" — there is one global tempo and one global length.
- **0x06 preview:** authored `Th3V06` songs play with canonical 0x06 tables and
  synthesized records; an imported 0x06 `.bin` plays its file tables and
  samples verbatim. The default preview remains the measured `Engine`; the
  transport bar's catalog engine radio group optionally selects the real 6809
  player for a variant with a catalog spec (`EngineMode::Emulated`, see
  **Keyboard shortcuts → Transport**). That path renders one bounded 10 s
  in-memory buffer at the host rate and plays it
  through the shared mixer; it has no live row playhead and does not apply
  per-channel mute yet. Authored channel 2 supports both wavetable and PCM
  sample instruments: a sample instrument resolves through `Song::samples`
  into a kit synthesized at `Engine::new`, so instrument **audition** and song
  **Play** use the same resolved sample bytes (fixing the old
  audition-sample/play-wavetable mismatch). Samples whose instrument is
  missing keep the clamped wavetable fallback. `loop_start` is carried in the
  kit directory, but PCM loop playback remains unimplemented (one-shot like
  imported kits); kit editing is a future milestone, out of scope here.
  Authored 0x06 songs are an **experimental export target** (Decision 27): the
  export popup's 0x06 row runs `serialize_v06` behind the catalog payload
  window (`0x4F00`). Imported 0x06 tables stay verbatim and are never
  re-exported; the row shows that serializer error like any other exporter
  error.

## Export popup

- **Purpose:** write a TH3 `.bin`.
- **Data read/written:** reads the song; writes one `.bin` per target; shows a
  summary (used wavetables/samples, size) and the warnings from the exporter
  (e.g. "0x05: volumes ignored in N cells", decision 4). Effect warnings come from
  `th3::ExportReport` (`ignored_extra_columns`, `ignored_unsupported`) and are
  advisory counts, never errors; samples whose resolved length exceeds
  `MAX_SAMPLE_LEN` get one warning line per target row (same message as the
  sample and instrument editors).
- **Actions:** one row per TH3 target (0x03/0x04/0x05/0x06; the 0x06 row is
  headed `0x06 (experimental)`) showing exported size and the warnings; a
  tempo-mode selector (Legacy/Exact, applied to a **clone** so exporting never
  edits the project); a summary of used wavetable/sample instruments; a
  **folder** row (`Change…` opens the internal file browser in folder mode,
  `reset` returns to the project folder — UI state only, never in the `.olt`);
  and an **Export** button per row that writes its filename in that folder with
  the **same atomic writer as Save**. The committed demo `.bin` files are never
  touched.
- **Catalog-backed rows (0x03/0x04/0x06 and any future ready manifest):**
  - **Engine select:** lists `PLAYER_SPECS` whose `variant` matches the row
    target, populated from the generated catalog; a single spec is preselected
    (`v03`, `v04`, `fx06`). 0x05 has no spec, so its row shows no engine select
    and keeps the original flow (`<stem>_v05.bin`).
  - **Filename:** editable, defaulting to `<song>_v<variant>_<engine>.bin`
    (`<stem>_v03_v03.bin` today, `<stem>_v06_fx06.bin` for 0x06; 0x05 keeps
    `<stem>_v05.bin`). Changing the engine updates the default only while the
    user has not edited the field manually.
  - **Capacity indicator:** live payload bytes vs the selected engine's catalog
    `song_max`, e.g. `4260 / 16384 bytes, 26% used · 12124 bytes free`; yellow
    above 90% and red at oversize. It is shown before the user confirms export.
  - **Hard gate:** the Export button is disabled (greyed) when the payload
    exceeds the selected engine's `song_max`, with the short reason next to it
    (`payload exceeds this engine's 0x4000-byte limit`). Changing the engine
    recomputes the limit, indicator and enabled/disabled state live.
  - **Last-line enforcement:** the serializer applies the same catalog
    `song_max` (`0x4000` v03, `0x6F00` v04, `0x4F00` fx06); the popup gate is
    not the only guard. 0x05 keeps its pre-catalog serializer behavior.
- **Not copied from Furnace:** the multi-format/streaming export queue — this is
  a single TH3 export per target with a plain summary.

## TH3 `.bin` import

- **Purpose:** read a released TH3 binary (0x03/0x04/0x05/0x06) back into a
  project — the inverse of the export popup, for inspecting, patching or
  re-mixing a tune that only exists as `.bin`.
- **Where:** File → **Import `.bin`…** opens the internal file browser filtered to
  `.bin`, then a **report window** (below).
- **Data read/written:** the bytes are decoded by the std-only, **read-only**
  `core/src/import_th3.rs` (`import` / `import_file`). The current song is
  replaced exactly like File → Open, but `path` is cleared: an imported song is
  not a `.olt` until it is saved, so File → Save asks for a destination. A
  rejected file (bad magic, unknown variant, truncated sections) surfaces the
  importer's message in the browser and leaves the project **untouched**.
- **What is reconstructed:** the target/variant, BPM, the orders table, the
  pattern data (per-order `playLength`/`repeat` expanded back into explicit rows,
  with a break written where an order is shorter than the pattern),
  `pattern_length` (the longest play length), the used-note/used-volume tables,
  wavetables (per instrument for 0x03/0x04, per channel for 0x05), PCM samples
  with their loop points (0x04) and tempo changes as `F0` effects. `rows_per_beat`
  is fixed at 4 and `tempo_mode` at `Legacy`, the format's own clock.
- **Volumes are sticky:** every TH3 record repeats the level the channel already
  holds, so the importer writes a cell `volume` only where the level **changes**.
  The channel starts at 15 (the maximum, never written), a row that repeats the
  current level stays empty, and a pattern played by several orders keeps only the
  cells its **first** occurrence in play order needed — a later occurrence never
  injects a volume to compensate for a different entry level. The exporter rebuilds
  the repeated rows from that state, so the re-export bytes do not move.
- **Volume-only rows are reported, never guessed:** a wavetable record (0x03
  channels 0–2, 0x04 channels 0/1) always stores the running note as a frequency
  index, so "this row only changed the volume" and "this row retriggers the note
  already playing" are the **same bytes** — and both players clear the wave phase
  on a record start, so such a row really does retrigger. The importer therefore
  writes the note (the model then retriggers where the hardware does) and adds one
  **info** line to the report, "N record start(s) change only the volume; the
  wavetable players retrigger the note there" (`import_th3::ImportReport::infos`),
  so the written note is not mistaken for an authored one. It is not a warning: it
  changes no cell decision and leaves the round-trip verdict alone. 0x04 channel 2
  is exempt — the record carries `0xFF` for "keep the note" and the player skips
  the trigger path, so a volume-only record there imports with a volume and **no**
  note. 0x05 stores no volume byte at all, so the case cannot arise.
- **Tempo:** the tempo table is inverted through
  `Timing::samples_per_row_mode` (bisection over BPM, `Legacy` first). A table
  that only matches `TempoMode::Exact` is imported as the nearest `Legacy` BPM
  plus a warning, so the reconstructed project always re-exports with the frozen
  integer `samples_per_row`; the difference is then confined to the tempo table.
- **Self-check:** after decoding, the importer **re-exports** the song and
  compares it byte for byte with the file (`import_th3::RoundTrip`). The report
  window says "Re-export is byte-identical to the file." (green), or — when the
  only differences are inside the volume-table region — "Volume table normalized
  to the canonical rows (info)…" (blue, `RoundTrip::Normalized`), or names the
  first differing offset *outside* the volume table, the section it belongs to
  and both values (amber, `RoundTrip::Diff`). For a file the exporter itself
  produced, only an `Exact`-mode tempo table is allowed to differ. A 0x06 file
  keeps its tables verbatim and is never re-exported, so its verdict is
  `RoundTrip::Unreproducible` ("re-export not verified: imported 0x06 tables
  are kept verbatim and cannot be re-exported"), shown in the report window as
  "Not re-exported: imported 0x06 tables are kept verbatim, so there is no
  re-export check." (blue, like the info line).
- **Report window:** a monospace block with the counts read from the header
  (`import_th3::ImportReport::text`), the `info(s)` lines for what the file itself
  cannot be more specific about (above), plus one line per lossy mapping: a frequency
  entry that matches no note exactly, a volume block off the reference levels
  (mapped to the nearest canonical level; a collision takes the nearest free level
  so the cells stay distinct, and the table is normalized on export), regenerated
  0x04 PCM increments, a pattern beyond the 256-row cap, tempo events
  dropped (past the song, past a break, colliding with another effect, or needing
  more than 255 BPM), and any table entry the layout cannot express. It is UI
  state only — never part of the song and never in the undo stack.
- **Invariants:** the importer never touches `th3.rs`, the frozen layouts in
  `docs/TH3_FORMAT.md`, the timing constants or the players; `song → .bin → song
  → .bin` is byte-identical for everything the exporter can emit in `Legacy`
  mode (covered by `core/tests/import_th3.rs`, including the committed
  fixtures). A legacy volume curve is the one tolerated normalization: the table
  is rewritten to the canonical rows, so the difference is confined to the
  volume-table region and reported as `RoundTrip::Normalized`. The exporter
  rebuilds the **used-volume table** from the cells in play order plus the level
  15 it always stores, referenced or not: the rows before the first volume cell
  repeat that block, so they can never read a level that merely sorts first (a
  file that does not store 15 at all cannot be reproduced and is reported as a
  `Diff`, never silently misread).
- **Not copied from Furnace:** no auto-detection of other tracker formats and no
  "import as new module" tab — there is exactly one importable format.

## File browser dialog (step 8h)

- **Where:** one modal `egui::Window` shared by File → Open `.olt`, File → Save As,
  File → Import WAV…, the Samples list `wav` button and the Export popup's folder
  row. There is still **no file-dialog dependency**: the browser is drawn with
  egui and only uses `std::fs`.
- **Purpose:** choose a path — open a file, name a file to write, or choose a
  folder — without the old "type the whole path" text field.
- **Modes:** *Open file*, *Save file* (with a `name:` field, the kind's extension
  added when missing and a one-step **Overwrite?** confirmation) and *Choose
  folder* (used for the export destination).
- **Kinds (extension filters):** `project` → `.olt`, `WAV sample` → `.wav`,
  `TH3 export` → `.bin` (open mode for *File → Import `.bin`…*, folder mode for
  the export destination; folder mode lists every file, unfiltered).
- **Layout:** a small `path:` row first — still editable, **Enter** (or `Go`)
  jumps to the typed path: a directory is entered, a file is selected in its own
  directory — then `Up`, a `⟳` reload, the `hidden` / `all files` toggles with the
  active filter, the scrolling entry list (directories first, trailing `/`) and
  the error line + `Open`/`Save`/`Choose` + `Cancel` buttons. The resolved target
  path is shown on the button row, so the confirm is never a guess.
- **Interaction:** a click selects (and, in Save mode, prefills the name); a
  **double click** opens a directory or selects+confirms a file; Enter confirms;
  Escape (or `Cancel`) closes. Sorting is case-insensitive, directories first.
  Dot-files are hidden unless `hidden` is on; read errors (permissions, a
  directory that disappeared) are shown in red in the dialog and never panic.
- **Remembered state:** the last directory is remembered **per kind** (project /
  WAV / export) and reused next time; a remembered directory that no longer
  exists falls back to the project's folder, then to the working directory. This
  is UI state only — nothing here is written to the `.olt` file, and nothing here
  is undoable.
- **Keyboard rules:** while the dialog is open the Pattern/Orders grids take no
  keys and the transport keys (Enter/Space) are ignored, exactly as before;
  closing the dialog surrenders egui focus so the tracker shortcuts work on the
  next frame.
- **Pure part:** everything that does not need egui (`FileKind`/`Mode`, listing,
  hidden/extension filtering, case-insensitive sorting, `parent`/`join`, the
  initial directory and the "add the extension" rule) lives in `ui/src/fs_browse.rs`
  and is unit-tested there; `ui/src/windows/file_browser.rs` only adds the state
  machine and the window.
- **Not copied from Furnace:** no native/portal file dialogs, no file previews,
  no recent-files list and no multi-select.

## Unsaved-changes guard ("save changes?" modal)

- **Where:** one modal `egui::Window` drawn by `OliTrackerApp::save_changes_ui`
  (egui 0.27 has no `egui::Modal`, so it is a non-collapsible, non-resizable
  `Window`; its × button counts as Cancel).
- **Purpose:** never discard unsaved work silently. A discarding action
  (`BlockedDiscard::New`, `Open`, `Import`, `Quit`) goes through
  `request_discard`; with `dirty == false` it runs at once, with `dirty == true`
  it opens the modal and the action waits.
- **Dirty flag:** `OliTrackerApp::dirty` is set by `push_undo` (every edit
  snapshots the song first) and by `undo_edit`/`redo_edit`; it is cleared by a
  successful `write_song` (File → Save / Save As), `open_song`, `import_bin` and
  `new_song`. The untouched startup song is clean. It is session state only:
  never in the `.olt`, never undoable.
- **Window close (X / Alt+F4):** treated like File → Quit. On a dirty song the
  close is cancelled with `ViewportCommand::CancelClose` and the modal opens for
  `Quit`; it runs once the user answers. While the modal (or a Save As opened on
  its behalf) is already open, further close requests are ignored (neither
  cancelled again nor acted on). A clean song closes at once
  (`ViewportCommand::Close`).
- **Answers:** **Save** runs the normal save flow — the existing path when there
  is one, else Save As (the browser opens in Save mode and the blocked action is
  remembered in `save_for_pending` and runs only after the write succeeds);
  **Don't Save** runs the blocked action; **Cancel** (or the × button) aborts it.
  A failed write or a cancelled/failed Save As also aborts the original action
  and leaves `dirty` set. Playback is stopped only when the song is actually
  replaced, never just because the modal opened.
- **Dialog text:** `Save changes to “<title>” before <action>?` where the title
  is the current file name, else the song's own name, else `untitled`.
- **Window title:** `"olitracker *"` while dirty, `"olitracker"` when clean
  (`ViewportCommand::Title` is sent only when the string changes).
- **Not copied from Furnace:** no auto-save/backup files and no "save on exit"
  prompt — the three explicit answers only.

## Code layout (ui)

The eframe frontend is split into modules (step 8a). `ui/src/main.rs` only starts
eframe; state + layout live in `app`, each panel/menu in `windows`:

- `app.rs` — `OliTrackerApp` (song, list/editor selection, cell-level pattern
  selection + clipboard, placeholder undo stack, audio stream/error, window
  visibility, file browser + remembered directories, export folder, status,
  startup `default_wavetables`/`default_wavetable_warnings`,
  `enter_play_mode`, `engine_mode` (0x06 Measured default / Emulated opt-in),
  `tabs`, `orders_top_row`, `pattern_top_row`, and the unsaved-changes state
  `dirty`/`save_changes`/`save_for_pending`/`viewport_title` with
  `BlockedDiscard`/`SaveAnswer`) and `update` (delegating to `frame`), which
  builds the fixed panel layout (top menu + transport, left column, right editor
  panel, central pattern, bottom status), draws the save-changes modal
  (`request_discard`/`answer_save_changes`/`save_changes_ui`) and delegates to
  the modules below. Also holds the unchanged cpal playback helpers, the atomic
  `.olt` save, `browser_ui`/`apply_browser_choice` (what a chosen path means)
  and the window-close interception + dirty title sync at the end of `frame`.
- `default_wavetables.rs` — std-only startup loader for user default wavetables:
  `discover_root`, `load` (pure over a folder; range-folder validation, 256-byte
  and `0..=<max>` checks, deterministic ordering, `@max` disambiguation) and
  `load_from_disk`; unit-tested with temp folders.
- `fs_browse.rs` — pure, std-only file-browser helpers: `FileKind` / `Mode`,
  `list_dir` (filter + sort), hidden/extension rules, `parent`/`join`,
  `initial_dir`, `save_name`; unit-tested without egui (step 8h).
- `windows/menu.rs` — File / Edit / Settings / View / Help + About.
- `windows/speed.rs` — transport bar (target, BPM, tempo mode, pattern length,
  Play / Play here / Play order / Stop, "player ≈ BPM", audio-error line) plus
  the compact **Enter plays:** radio group (`enter_play_mode`) that selects
  which play action the Enter shortcut runs (Play / Play here keep the order
  flow; Play order loops the shown order through `Engine::set_loop_order`),
  and the catalog-gated **`<variant> engine:`** radio group (`engine_mode`:
  Measured default / Emulated 6809) that is greyed when no player spec matches
  and stops playback when changed.
- `windows/columns.rs` — the left column (Orders + draggable split + tabbed lists)
  and the right tabbed editor panel; holds the minimum-height constants and the
  row→pixel helpers (step 8g).
- `windows/tabs.rs` — `EditorTab` / `TabState` (tab selection of both columns and
  the *link tabs* toggle) and the shared tab-bar renderer; pure selection logic
  with unit tests (step 8g).
- `windows/orders.rs`, `windows/pattern.rs`, `windows/lists.rs` — main windows
  (`orders::ensure_visible` is the unit-tested follow math, and
  `orders::highlighted_cell` is the pure shared-cursor cell; the orders window
  also owns the order edit/change mode combo boxes and the `Alt+Up/Down` /
  right-click handlers).
- `windows/instrument_editor.rs`, `windows/wavetable_editor.rs`,
  `windows/sample_editor.rs` — the three editors (one per tab of the right panel).
- `windows/export_popup.rs` — TH3 export popup (with the folder picker).
- `windows/file_browser.rs` — the internal file browser: `FileBrowser` state
  machine (`set_dir`/`enter`/`up`/`jump`/`confirm_path`, unit-tested) and the
  `show(ctx, &mut browser)` window returning `Outcome::{None, Cancel, Chosen}`
  (step 8h).
- Offline 0x06 renderer (outside the UI): `core/mc6809.rs`,
  `core/mc6809_player.rs`, `core/tests/render_6809.rs`,
  `core/tests/player_catalog.rs`, `core/examples/render_6809.rs`, and the two
  committed player fixtures (`core/tests/fixtures/spike_6809_main_pcm_loop_fx06.bin`
  and `..._fx06_synth.bin`). Rollback warnings: replay without bank emulation
  advertises itself; the synth fixture is hardware-daemon only, never used for
  parity claims.

Steps after 8a fill in the editing behaviour behind these placeholders. Step 8b
made the **Pattern** and **Orders** windows editable (grid, keyboard/mouse cursor,
block copy/cut/paste, snapshot undo/redo, real pattern-length resize); the step-8b
fixes added: repaint-while-playing (smooth playhead), a deferred pattern-length
resize (the DragValue buffer is committed once on release so intermediate values
never truncate rows), one-octave-apart note rows (default octave 3), numpad `/`/`*`
octave via text events, Tab = `OFF`, Enter toggling playback, Space toggling edit
mode, clipboard via `Event::Copy`/`Cut`/`Paste`, and the playing-order highlight +
follow. Step 8c then implemented: note entry that stamps the selected instrument
(since revised to leave the cell volume inherited and advance the cursor — see
the note-entry refinement below); **play from cursor** / **play from order start**
(`Engine::with_start`);
**insert/delete row** (`Song::insert_row`/`delete_row`); real **lists** editing
(add/duplicate/delete/rename, referenced-delete confirmation, reindex-safe
`Song::remove_*`); the **instrument editor**; the working **export popup**
(per-target rows + atomic `.bin` write); and the **effect-column count** control
(confirmed lossy shrink). Step 8d made the **wavetable editor** fully functional
(draw / resize with resample / presets / Dec-Hex / quantized preview), added
list **reordering** (`↑`/`↓` with reference remap) and an **audition-source**
readout in the status bar (the last-clicked panel decides whether the pattern
cursor or the selected list item is the audition source). Step 8e made the
audition **audible** (polyphonic preview voices on one persistent stream, gated
by the target budget/tuning). Step 8f makes the **sample** editor real: std-only
WAV import (`core/src/wav.rs` + pure ops in `core/src/sample_edit.rs`), a
zoomable source plot with drag selection, trim/cut/reverse/normalize/gain/remove
DC/fades/silence on the retained source with one undo snapshot each, loop
toggle/start, an audition button and the quantized preview beside it. Step 8g
rebuilds the **layout only** (no model change): one resizable left `SidePanel`
with Orders above a draggable split and the tabbed lists below, one resizable
right `SidePanel` with the three editors as tabs, linked tab bars with an
opt-in/out `link tabs` toggle, and a View menu of column toggles replacing the old
standalone Orders/Lists/editor entries. The playing-order follow now scrolls the
grid too (`orders::ensure_visible`). Pattern
editing helpers live on the model (`Song::{row, row_mut,
set_pattern_length, insert_row, delete_row, add_pattern, order_pattern}`,
`Row::is_empty`); the sounding row comes from a read-only `Engine::position()`
shared through an `AtomicUsize` by the audio callback. Step 8h replaces the
path text fields with one reusable internal **file browser** (open / save /
choose folder, extension filters, hidden-file toggle, remembered directory per
kind, overwrite confirmation — still no new dependency); it chooses paths only,
so `.olt` content, the TH3 layouts and the exported `.bin` bytes are unchanged
(the export folder is UI state). The unsaved-changes guard adds the `dirty` flag,
the "save changes?" modal and the window-close interception / dirty title sync
in `frame` (see the section above); no `.olt`, TH3, timing or player change.

Furnace-style **order management** adds: the shared-cursor highlight (row =
`current_order`, column = `cursor_channel()`), the `up`/`down` (Alt+Up/Alt+Down)
order moves and `dup end` (shallow copy at the end), right-click deep clone
(per-channel pattern copies through `Song::clone_pattern_into` into each
channel's lowest free slot — unreferenced *and* empty, never an unreferenced
pattern holding data — appending a rectangular slot only when none exists, no
confirmation),
and the two session-only order settings (four **order edit modes** with a
two-digit nibble buffer in `OliTrackerApp::order_typed`, and the **order change
mode** one / entire row) in `windows/orders.rs`. Model helpers added:
`Song::swap_orders` and `Song::clone_pattern_into`. Existing order typing now
uses two digits, clamps to existing patterns, never exceeds `0xFF`, and is
gated behind no dialog/browser/text field; no TH3 layout, timing, player,
`.olt` format or exporter change.

**Note-entry refinement** (decision 1 erratum): typing a note no longer stamps
the instrument's fixed volume into the cell. `OliTrackerApp::enter_note` writes
only the note + the selected instrument — an empty (`None`) cell volume stays
empty, i.e. "inherit" the running level the engine and exporters already play,
and an existing `Some(v)` is kept — and `try_enter_note` then advances the cursor
by the session `edit_step` rows (**one row down** by default) in the same
channel/column (clamped at the last pattern row,
any block selection collapsed; EDIT OFF writes nothing and moves nothing, hex
entry never moves the cursor). `resolve_audition_volume` for the **pattern**
source follows the same running level (cursor cell → last explicit volume above
the cursor in that channel/pattern → `0F`); only a list/editor source keeps the
instrument's fixed volume. **`OFF` (`Tab`) matches note entry:** `try_enter_off`
writes `OFF` into the cursor row's note column (from any sub-column, stamping no
instrument or volume) and then advances the cursor by the same `edit_step` rows
through the shared `advance_after_entry` (`move_row(edit_step as isize, false)`,
clamped at the last pattern row, block selection collapsed), so a break can be
typed without pressing Down. The guards are
unchanged: EDIT OFF — or a focused text field / open dialog — keeps Tab as egui
focus navigation and neither writes nor moves, and Shift+Tab stays
unassigned/swallowed with no write and no move. The hardcoded one-row step was
then lifted into `OliTrackerApp::edit_step` (session state, default `1`,
`set_edit_step` clamped to `0..=255`; `0` stays on the row, `N` jumps `N` rows,
overshoot clamps on the last row) — never a `Song` field, never saved in `.olt`,
never part of undo — with no UI widget wired to it yet. Pure UI change: no model
field, TH3 byte, timing, player or `.olt` change.

**Target-faithful and emulated audition:** the grid's keyboard audition now
resolves against the song's target (0x05 forces full volume and the channel's
first wavetable instrument; a sample on a target/channel that exports no PCM
stays silent with a status hint) while the lists and editors preview any
instrument, and — with the catalog engine toggle on **Emulated 6809** — a grid
key press renders the note through the real 6809 player for a bounded 0.5 s
(`core::preview::audition_song` + `EMULATED_AUDITION_SECONDS`, played from the
shared mixer's emulated-audition bank) instead of opening a preview voice. A
key-up drops the render, a failed render reports itself and falls back to the
preview voice, and a `List`/editor audition (or any audition in Measured mode)
keeps the fast preview path. See **Keyboard audition** and **Catalog preview
engine toggle** above and decision 21's two addenda; no `.olt`, TH3, exporter,
timing, player or catalog change.
