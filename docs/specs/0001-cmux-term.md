# 0001: `cmux-term`, the terminal model

## Goal

Turn the relay's raw ANSI rows into styled, column-pinned runs that the M4 terminal canvas can
draw, and port the selection model so a user can select and copy terminal text exactly as on
iOS. The crate stays free of egui and of any platform API.

## Swift source

At upstream commit `87bf21f`, `ios/CmuxRemote/Terminal/`:

- `ANSIParser.swift`: SGR parsing and the private `ESC[?2026;col;width;count z` width marker
- `CellGrid.swift`: `CellGrid`, `TerminalRenderRow`, `TerminalRenderRun`
- `TerminalCellWidth.swift`, `TerminalColumnSpan.swift`
- `TerminalGridLayout`, `TerminalGridPosition`, `TerminalGridEpoch`,
  `TerminalGridEpochChangeReason`, `TerminalGridGeometry`
- `TerminalSelection`, `TerminalSelectionSnapshot`, `TerminalSelectionRow`, `TerminalTextRange`
- `TerminalSelectionReducer` (+ `Event`, `Effect`, `Phase`), `TerminalSelectionController`
  (minus the clipboard and haptics seams), `TerminalSelectionGesturePolicy`,
  `TerminalSelectionOverlayGeometry`
- From `TerminalView.swift`: `TerminalGlyph`, the ANSI-to-theme color mapping and the 256-color
  palette, `TerminalLayoutPolicy`, the bottom scroll padding, the cursor bounds check, the
  font-size range, and the content-size arithmetic.
- From `Stores/SurfaceStore.swift`: when a `screen.full` rebuilds the grid and how diff ops
  update it.

## Behavior

- **Parsing** follows `ANSIParser` scalar by scalar: CSI sequences end at a byte in
  `0x40...0x7E`, only `m` changes attributes, any other CSI cancels a pending width marker,
  `ESC` followed by anything but `[` drops both scalars, and a trailing lone `ESC` becomes a
  cell. SGR codes split on `;` and skip empty or non-numeric fields; empty args mean reset.
  Supported codes: 0, 1, 4, 22, 24, 30-37, 39, 40-47, 49, 90-97, 100-107, and 38/48 with
  `5;n` or `2;r;g;b` (each component clamped to 0-255).
- **Width marker**: exactly four fields, `?2026`, column >= 0, width > 0, count > 0, and no
  overflow. It annotates the first cell of its declared scalar span once the span completes.
- **Cell width**: a scalar is 0 columns when its general category is Mn, Me, or Cf; 2 when it
  is in the Swift wide table (Hangul, CJK, fullwidth forms, U+2600-U+27BF, U+1F300-U+1FAFF,
  planes 2-3); otherwise 1. Control characters count as 1, as on iOS.
- **Render rows** pin each run to terminal columns. An authoritative width marker overrides
  the viewer's width when it starts at the projected column, fits within `cols`, and can be
  reconciled by shrinking wide or growing narrow cells; otherwise the viewer widths stand.
  Zero-width scalars join the previous run (same attributes) and the previous selection span.
  Only width-1 cells merge into a run.
- **Glyph text**: symbol-range scalars get U+FE0E appended and eight media-control symbols are
  substituted, as `TerminalGlyph` does. The plain text and selection spans keep the source
  scalars.
- **Palette**: the eight named colors and indexed 0-15 resolve to theme tokens, 16-231 to the
  xterm color cube, 232-255 to the gray ramp, `bright` to the same token as its base color.
- **Grid**: `replace_row` grows the grid, `clear` blanks rows and keeps the count, and the
  selection epoch changes only on a new grid or a clear. A `screen.full` rebuilds the grid only
  when the column count, row count, or rows sent differ from the grid, as `SurfaceStore` does.
- **Selection**: positions snap to the first column of a glyph, selected text joins rows with
  `\n` and never trims or pads, and the reducer ignores events from a stale epoch.

### Changes on purpose

- **Caps.** Columns are capped at `MAX_COLUMNS` (2,048) and rows at `cmux_proto::diff::MAX_ROWS`
  (10,000) before anything allocates from them. A row parses at most `MAX_ROW_SCALARS` (8,192)
  printable scalars; the rest are dropped from the render row but kept in the raw row, so the
  checksum still matches the relay. Content-size arithmetic saturates, so a hostile cursor
  value cannot overflow or size the canvas past the cap. The cursor itself is stored as sent,
  because the checksum hashes it.
- **Diffs are validated before they touch the grid**, with the same rules as
  `cmux_proto::diff::apply`.
- **Parsed cells are not stored.** iOS keeps the cells, the raw rows, and the render rows for
  every row; only the raw and render rows are needed, and cells can be re-parsed on demand.
- **Geometry uses `f32`**, egui's float type, where Swift uses `CGFloat` (`f64`).
- **The grid epoch id is a process-wide counter**, not a UUID.
- **The selected character count counts Unicode scalars**, where Swift counts grapheme
  clusters. It only feeds an accessibility summary.
- **No clipboard or haptics seams.** Copying returns the text for the app to put on the
  clipboard, and the moments iOS marks with a haptic come back as `SelectionFeedback` values.
  The accessibility copy action returns the copied text too.
- **`Debug` output leaves terminal text out.** Every type that holds row text reports only its
  size, so a stray `{:?}` in a log or an error cannot leak terminal contents.
- **General categories come from `unicode-properties`**, where Swift asks the platform's ICU.
  The two can disagree on scalars added in different Unicode versions; the relay's width
  marker overrides the viewer's widths wherever it is sent.

## Tests

Ported: `ANSIParserTests`, `CellGridTests`, `TerminalCellWidthTests`, `TerminalGridLayoutTests`,
`TerminalSelectionTests`, `TerminalSelectionGeometryTests`, `TerminalSelectionReducerTests`, and
the logic parts of `TerminalViewTests` (layout policy, gesture policy, handle geometry, drag
sessions, the epoch gate, the controller flows, overlay frames, cursor bounds). New: cap tests
proptest robustness tests (arbitrary rows and diff batches never panic, stay within the caps,
and leave the grid hashing exactly like `cmux_proto::diff::apply`), and a test that `Debug`
output carries no row text.

## Out of scope

Drawing, fonts, scrolling, gestures, the clipboard, and haptics (M4); terminal artifacts (M6).
