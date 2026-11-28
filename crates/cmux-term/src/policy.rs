//! Terminal layout rules and font metric arithmetic.
//!
//! Ported from `TerminalLayoutPolicy`, the static helpers on `TerminalView`, the content-size
//! arithmetic in `TerminalView.body`, and the cell rules in `TerminalFontMetrics`. Measuring
//! glyphs is the renderer's job; this module only combines the measurements.

use cmux_proto::CursorPos;

use crate::geometry::{swift_max, swift_min};
use crate::grid::MAX_COLUMNS;

/// The canvas inset left of column 0.
pub const LEFT_INSET: f64 = 16.0;
/// The canvas inset above row 0.
pub const TOP_INSET: f64 = 8.0;
/// Extra canvas space right of the widest row and below the last row.
pub const TRAILING_CONTENT_PADDING: f64 = 24.0;

/// Sizes and bounds for the terminal canvas.
#[derive(Debug, Clone, Copy)]
pub struct TerminalLayoutPolicy;

impl TerminalLayoutPolicy {
    /// Rows of empty space kept below the last row so it can scroll above the keyboard bar.
    pub const BOTTOM_SCROLL_PADDING_ROWS: f64 = 5.0;
    /// The smallest font size pinch zoom allows.
    pub const MIN_FONT_SIZE: f64 = 8.0;
    /// The largest font size pinch zoom allows.
    pub const MAX_FONT_SIZE: f64 = 32.0;

    /// The starting font size: 11 on a large screen (iPad), 8 on a small one (iPhone).
    pub fn default_font_size(large_screen: bool) -> f64 {
        if large_screen { 11.0 } else { 8.0 }
    }

    /// The bottom scroll padding for a line height.
    pub fn bottom_scroll_padding(line_height: f64) -> f64 {
        line_height * Self::BOTTOM_SCROLL_PADDING_ROWS
    }

    /// Clamps a font size to the pinch-zoom range, as `min(max(size, 8), 32)`.
    pub fn clamp_font_size(size: f64) -> f64 {
        swift_min(swift_max(size, Self::MIN_FONT_SIZE), Self::MAX_FONT_SIZE)
    }

    /// Whether the cursor lies inside a `columns` × `rows` grid. The relay sends `-1, -1` for
    /// a hidden cursor.
    pub fn is_cursor_renderable(cursor: CursorPos, columns: i64, rows: i64) -> bool {
        cursor.x >= 0 && cursor.y >= 0 && cursor.x < columns && cursor.y < rows
    }

    /// The columns a viewport `width` points wide shows, counting a partly visible last
    /// column: `max(0, Int((width - 16) / cell_width) + 1)`, truncating toward zero as Swift's
    /// `Int(_:)` does.
    ///
    /// Safety guards: the result caps at [`MAX_COLUMNS`], and a non-finite quotient (a zero
    /// cell width), where Swift's `Int(_:)` traps, gives 0.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // checked range
    pub fn viewport_columns(width: f64, cell_width: f64) -> usize {
        let columns = ((width - LEFT_INSET) / cell_width).trunc() + 1.0;
        if !columns.is_finite() || columns <= 0.0 {
            return 0;
        }
        (columns.min(MAX_COLUMNS as f64)) as usize
    }

    /// The columns the canvas spans: enough for the viewport, the grid, the cursor, and the
    /// widest row.
    ///
    /// Safety guards: the result caps at [`MAX_COLUMNS`], where Swift's `contentColumns` is
    /// uncapped, so columns past the cap are not drawn; selection and copy still cover the
    /// whole row. `cursor_x + 1` saturates where Swift traps on overflow.
    pub fn content_columns(
        viewport_columns: usize,
        grid_columns: usize,
        cursor_x: i64,
        max_rendered_columns: usize,
    ) -> usize {
        let cursor_columns = usize::try_from(cursor_x.saturating_add(1)).unwrap_or(0);
        viewport_columns
            .max(grid_columns)
            .max(cursor_columns)
            .max(max_rendered_columns)
            .min(MAX_COLUMNS)
    }

    /// The canvas width for `columns`, never narrower than the viewport:
    /// `max(viewport_width, 16 + columns * cell_width + 24)`.
    ///
    /// Safety guard: `columns` caps at [`MAX_COLUMNS`]. Columns from
    /// [`TerminalLayoutPolicy::content_columns`] are already within it, so the cap never
    /// changes their result.
    #[allow(clippy::cast_precision_loss)] // columns are capped at MAX_COLUMNS
    pub fn content_width(viewport_width: f64, columns: usize, cell_width: f64) -> f64 {
        let columns = columns.min(MAX_COLUMNS) as f64;
        swift_max(
            viewport_width,
            LEFT_INSET + columns * cell_width + TRAILING_CONTENT_PADDING,
        )
    }

    /// The canvas height for `rows`, at least one point taller than the viewport so it can
    /// always scroll: `max(viewport_height + 1, rows * line_height + 24)`.
    ///
    /// Safety guard: `rows` caps at `cmux_proto::diff::MAX_ROWS`. A [`crate::CellGrid`] never
    /// holds more rows than that, so the cap never changes the result for a grid's row count.
    #[allow(clippy::cast_precision_loss)] // rows are capped at MAX_ROWS
    pub fn content_height(viewport_height: f64, rows: usize, line_height: f64) -> f64 {
        let rows = rows.min(cmux_proto::diff::MAX_ROWS) as f64;
        swift_max(
            viewport_height + 1.0,
            rows * line_height + TRAILING_CONTENT_PADDING,
        )
    }
}

/// Cell metrics for one font size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FontMetrics {
    /// The font size.
    pub font_size: f64,
    /// The width of one column.
    pub cell_width: f64,
    /// The height of one row.
    pub line_height: f64,
}

impl FontMetrics {
    /// Metrics from measured font values: the advance of `0` in the regular and bold faces
    /// and each face's line height. The cell is as wide as the wider `0`; the line is the
    /// taller line height rounded up, plus 2.
    pub fn from_measurements(
        font_size: f64,
        regular_zero_advance: f64,
        bold_zero_advance: f64,
        regular_line_height: f64,
        bold_line_height: f64,
    ) -> Self {
        Self {
            font_size,
            cell_width: swift_max(regular_zero_advance, bold_zero_advance),
            line_height: swift_max(regular_line_height, bold_line_height).ceil() + 2.0,
        }
    }

    /// The grid layout for these metrics.
    pub fn layout(&self) -> crate::geometry::GridLayout {
        crate::geometry::GridLayout::new(self.cell_width, self.line_height)
    }

    /// The selection geometry for these metrics, at the default canvas origin.
    pub fn geometry(&self) -> crate::geometry::GridGeometry {
        crate::geometry::GridGeometry::new(self.cell_width, self.line_height)
    }
}
