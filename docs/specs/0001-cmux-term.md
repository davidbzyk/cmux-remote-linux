# 0001: `cmux-term`, the terminal model

## Goal

Turn the relay's raw ANSI rows into styled, column-pinned runs that the M4 terminal canvas can
draw, and port the selection model so a user can select and copy terminal text exactly as on
iOS. The crate stays free of egui and of any platform API.

## Swift source

At upstream commit `87bf21f`, `ios/CmuxRemote/Terminal/`:

- `ANSIParser.swift`: SGR parsing and the private `ESC[?2026;col;width;count z` width marker
- `CellGrid.swift`: `CellGrid`, `TerminalRenderRow`, `TerminalRenderRun`
- `TerminalCellWidth.swift`, `TerminalColumnSpan.swift`, `TerminalFontMetrics.swift` (cell and
  line arithmetic)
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
  the viewer's width when it starts at the projected column, fits within `cols`, its scalar
  count fits in the row, and it can be reconciled by shrinking wide or growing narrow cells;
  otherwise the viewer widths stand.
  Zero-width scalars join the previous run (same attributes) and the previous selection span.
  A width-1 cell joins the previous run when the attributes match, the previous run started
  with a width-1 cell, and the cell does not itself start a producer span. A run whose first
  cell starts a producer span still accepts later width-1 cells.
- **Glyph text**: symbol-range scalars get U+FE0E appended and eight media-control symbols are
  substituted, as `TerminalGlyph` does. The plain text and selection spans keep the source
  scalars.
- **Palette**: the eight named colors and indexed 0-14 resolve to theme tokens, indexed 15 to
  exact white, 16-231 to the xterm color cube, 232-255 to the gray ramp, and `bright` to the
  same token as its base color.
- **Grid**: a diff row past the end grows the grid, `clear` blanks rows and keeps the count, and
  the selection epoch changes only on a new grid or a clear. A `screen.full` rebuilds the grid
  only when the column count, row count, or rows sent differ from the grid, as `SurfaceStore`
  does.
- **Selection**: gesture paths snap positions to the first column of a glyph, selected text
  joins rows with `\n` and never trims or pads, and the reducer ignores events from a
  different epoch. The selected character count counts grapheme clusters, like Swift's
  `String.count`. Copying returns the text and the `CopyCompleted` feedback iOS plays on every
  copy.
- **Geometry** is `f64`, like `CGFloat`. `max` and `min` follow Swift's definitions, NaN
  included, and rectangle edges follow `CGRect`'s standardized edges for negative sizes. The M4
  view converts to `f32` for egui.
- **Epoch bridges (done in M4).** The crate keeps the grid's epoch and the reducer's epoch as
  two counters, as Swift does. M4 ports the three `onChange` bridges from
  `TerminalView.swift:174-183` in `views::terminal::TerminalUi::bridge_epochs`, in Swift's
  order: a change of the grid's `selectionEpochID` calls `advance_grid_epoch(reason)` with the
  grid's reason, a change of the subscribed surface calls it with `SurfaceChanged`, and a
  change of `rev` calls `ordinary_revision_changed`.

### Changes on purpose

Every function computes what its Swift original computes. The differences are safety guards,
platform differences, efficiency changes with identical output, and fixed Swift bugs. Each one
is listed with its reason in `docs/porting-map.md` under "Divergences in `cmux-term`" and
"Swift bugs fixed in the port". In short:

- **Caps (safety guard).** Columns are capped at `MAX_COLUMNS` (2,048) and rows at
  `cmux_proto::diff::MAX_ROWS` (10,000) before anything allocates from them. A row parses at
  most `MAX_ROW_SCALARS` (8,192) scalars, counting every scalar outside an escape sequence,
  control characters included; the rest are dropped from the render row but kept in the raw
  row, so the checksum still matches the relay. A `screen.full` or `surface.read_text` above
  the row cap is rejected whole with a `FullFrameError`, and the grid is left as it was. The
  cursor is stored as sent, because the checksum hashes it.
- **Diffs are validated before they touch the grid (safety guard)**, with the same rules as
  `cmux_proto::diff::apply`. A bad batch is rejected whole so the caller can resync.
- **Efficiency with identical output.** Parsed cells are not stored, a width map keeps the
  widest row in O(log n), and a batch of many clears blanks only rows written since the last
  clear.
- **Platform.** No clipboard or haptics seams (a copy returns a `CopyOutcome`), a process-wide
  counter for the epoch id, `Debug` output that leaves terminal text out, general categories
  from `unicode-properties` and grapheme clusters from `unicode-segmentation` instead of
  Swift's Unicode data (how far they differ is not verified).
- **Swift bugs fixed.** A zero-width scalar before a row's first glyph stays in the copy. The
  port already matched two more fixes, now pinned by tests: a row ending in a carriage return
  still counts as its own line, and a target row more than 2^53 rows away picks the nearest
  row exactly.

## Tests

Ported: `ANSIParserTests`, `CellGridTests`, `TerminalCellWidthTests`, `TerminalGridLayoutTests`,
`TerminalSelectionTests`, `TerminalSelectionGeometryTests`, `TerminalSelectionReducerTests`, and
the logic parts of `TerminalViewTests` (layout policy, gesture policy, handle geometry, drag
sessions, the epoch gate, the controller flows, overlay frames, cursor bounds, and the grid
half of the truecolor canvas test). New: cap and boundary tests, a test for each fixed Swift
bug, producer-span edge cases, and proptest robustness tests (arbitrary rows, full frames, and
diff batches never panic, stay within the caps, leave a rejected grid untouched, and hash
exactly like `cmux_proto::diff::apply`; a row without escapes copies verbatim unless all its
scalars are zero-width, when it selects nothing; accepted
producer spans set the columns), and a test that `Debug` output carries no row text.

## Out of scope

Drawing, fonts, scrolling, gestures, the clipboard, and haptics (M4); terminal artifacts (M6).
