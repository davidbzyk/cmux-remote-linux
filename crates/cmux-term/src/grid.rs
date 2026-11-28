//! The terminal cell grid.
//!
//! Ported from `CellGrid` in `CellGrid.swift`, plus the rules `Stores/SurfaceStore.swift`
//! applies when a `screen.full` or `screen.diff` arrives. The grid keeps each row twice: the
//! raw ANSI string, which the screen checksum hashes, and the parsed render row, which the
//! canvas draws and selection reads.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

use cmux_proto::diff::{DiffApplyError, MAX_ROWS};
use cmux_proto::{CursorPos, DiffOp, Screen, hasher};

use crate::epoch::EpochChangeReason;
use crate::parser::{AnsiAttr, AnsiCell, parse_limited};
use crate::render::RenderRow;
use crate::selection::SelectionSnapshot;

/// The most columns a grid accepts. Larger column counts from the relay are capped here, and
/// the canvas never grows wider than this many columns. Real terminals stay far below it.
/// A safety guard: Swift has no cap.
pub const MAX_COLUMNS: usize = 2_048;

/// The most scalars parsed into cells from one row: every scalar outside an escape sequence
/// counts, control characters included. The rest of the row is dropped from the render row;
/// the raw row keeps it, so the checksum still matches the relay. A safety guard: Swift has
/// no cap.
pub const MAX_ROW_SCALARS: usize = 4 * MAX_COLUMNS;

/// A full frame (`screen.full` or `surface.read_text`) the grid refuses. The grid is left as
/// it was; the caller should treat the frame as unusable and ask the relay for a fresh one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FullFrameError {
    /// `rowsCount` is negative or larger than `MAX_ROWS`. Swift traps on a negative count and
    /// allocates for any count above `MAX_ROWS`.
    #[error("rowsCount {0} is outside 0..=MAX_ROWS")]
    RowCount(i64),
    /// The frame sends more than `MAX_ROWS` rows.
    #[error("{0} rows exceed MAX_ROWS")]
    TooManyRows(usize),
}

static NEXT_EPOCH_ID: AtomicU64 = AtomicU64::new(1);

fn next_epoch_id() -> u64 {
    NEXT_EPOCH_ID.fetch_add(1, Ordering::Relaxed)
}

/// A terminal screen: raw rows, render rows, column count, and cursor. `Debug` output
/// reports sizes and leaves the rows out.
#[derive(Clone, PartialEq, Eq)]
pub struct CellGrid {
    raw_rows: Vec<String>,
    render_rows: Vec<RenderRow>,
    cols: usize,
    /// How many rows render to each non-zero column count. The largest key is the widest row.
    /// Swift rescans every row, but only when the widest row shrinks.
    row_widths: BTreeMap<usize, usize>,
    /// The cursor exactly as the relay sent it. It may lie outside the grid (`-1, -1` hides
    /// it); see [`crate::TerminalLayoutPolicy::is_cursor_renderable`].
    pub cursor: CursorPos,
    epoch_id: u64,
    epoch_change_reason: EpochChangeReason,
}

impl CellGrid {
    /// A blank grid. Negative sizes become 0; columns cap at [`MAX_COLUMNS`] and rows at
    /// [`MAX_ROWS`].
    pub fn new(cols: i64, rows: i64) -> Self {
        let rows = clamp_count(rows, MAX_ROWS);
        Self {
            raw_rows: vec![String::new(); rows],
            render_rows: vec![RenderRow::default(); rows],
            cols: clamp_count(cols, MAX_COLUMNS),
            row_widths: BTreeMap::new(),
            cursor: CursorPos::new(0, 0),
            epoch_id: next_epoch_id(),
            epoch_change_reason: EpochChangeReason::FullSnapshot,
        }
    }

    /// A grid holding `screen`, as built after an authoritative `surface.read_text`.
    ///
    /// # Errors
    ///
    /// Returns [`FullFrameError::TooManyRows`] when the screen has more than [`MAX_ROWS`]
    /// rows.
    pub fn from_screen(screen: &Screen) -> Result<Self, FullFrameError> {
        if screen.rows.len() > MAX_ROWS {
            return Err(FullFrameError::TooManyRows(screen.rows.len()));
        }
        let rows = i64::try_from(screen.rows.len()).unwrap_or(i64::MAX);
        let mut grid = Self::new(screen.cols, rows);
        for (index, row) in (0i64..).zip(&screen.rows) {
            grid.replace_row(index, row);
        }
        grid.cursor = screen.cursor;
        Ok(grid)
    }

    /// The column count.
    pub fn cols(&self) -> usize {
        self.cols
    }

    /// The row count.
    pub fn row_count(&self) -> usize {
        self.raw_rows.len()
    }

    /// The raw ANSI rows.
    pub fn raw_rows(&self) -> &[String] {
        &self.raw_rows
    }

    /// The parsed rows.
    pub fn render_rows(&self) -> &[RenderRow] {
        &self.render_rows
    }

    /// The widest render row's column count.
    ///
    /// It is not capped: width-2 glyphs can make a row up to `2 * MAX_ROW_SCALARS` columns
    /// wide, past [`MAX_COLUMNS`]. The canvas width comes from
    /// [`crate::TerminalLayoutPolicy::content_columns`], which clips at [`MAX_COLUMNS`] where
    /// Swift does not. Columns past the clip are not drawn, but selection and copy still cover
    /// the whole row.
    pub fn max_rendered_columns(&self) -> usize {
        self.row_widths
            .last_key_value()
            .map_or(0, |(columns, _)| *columns)
    }

    /// Re-parses row `y` into cells. Empty when the row does not exist.
    pub fn cells(&self, y: usize) -> Vec<AnsiCell> {
        self.raw_rows
            .get(y)
            .map(|raw| parse_limited(raw, AnsiAttr::DEFAULT, MAX_ROW_SCALARS))
            .unwrap_or_default()
    }

    /// Identifies the current grid lifetime. It changes when a new grid is built or the grid
    /// is cleared, and stays the same for row and cursor updates.
    pub fn selection_epoch_id(&self) -> u64 {
        self.epoch_id
    }

    /// Why the current grid lifetime began.
    pub fn selection_epoch_change_reason(&self) -> EpochChangeReason {
        self.epoch_change_reason
    }

    /// An immutable snapshot of the selectable text, for starting a selection.
    pub fn selection_snapshot(&self) -> SelectionSnapshot {
        SelectionSnapshot::from_render_rows(&self.render_rows)
    }

    /// The screen checksum of the raw rows and cursor (see `cmux_proto::hasher`).
    pub fn checksum(&self) -> String {
        hasher::hash_parts(&self.raw_rows, self.cursor.x, self.cursor.y)
    }

    /// The grid as a protocol screen, for diffing or hashing.
    pub fn screen(&self, rev: i64) -> Screen {
        Screen {
            rev,
            rows: self.raw_rows.clone(),
            cols: i64::try_from(self.cols).unwrap_or(i64::MAX),
            cursor: self.cursor,
        }
    }

    /// Replaces row `y`, growing the grid when `y` is past the end. A negative `y` is
    /// ignored, as in Swift, and so is a `y` that would grow the grid past [`MAX_ROWS`].
    pub(crate) fn replace_row(&mut self, y: i64, raw: &str) {
        let Ok(index) = usize::try_from(y) else {
            return;
        };
        if index >= self.raw_rows.len() {
            if index >= MAX_ROWS {
                return;
            }
            self.raw_rows.resize(index + 1, String::new());
            self.render_rows.resize(index + 1, RenderRow::default());
        }
        self.write_row(index, raw);
    }

    /// Blanks every row, keeps the row count, and starts a new grid lifetime.
    pub fn clear(&mut self) {
        self.raw_rows.iter_mut().for_each(String::clear);
        self.render_rows.fill(RenderRow::default());
        self.row_widths.clear();
        self.start_epoch(EpochChangeReason::Clear);
    }

    /// Applies a `screen.full`. The grid is rebuilt (a new lifetime) when the column count or
    /// row count changes, or when the frame sends a different number of rows than its
    /// `rowsCount`; otherwise the rows are replaced in place.
    ///
    /// # Errors
    ///
    /// Returns [`FullFrameError`] without touching the grid when `rows_count` is outside
    /// `0..=MAX_ROWS` or more than [`MAX_ROWS`] rows are sent.
    pub fn apply_full(
        &mut self,
        cols: i64,
        rows_count: i64,
        rows: &[String],
        cursor: CursorPos,
    ) -> Result<(), FullFrameError> {
        let row_count = usize::try_from(rows_count)
            .ok()
            .filter(|count| *count <= MAX_ROWS)
            .ok_or(FullFrameError::RowCount(rows_count))?;
        if rows.len() > MAX_ROWS {
            return Err(FullFrameError::TooManyRows(rows.len()));
        }
        if self.cols != clamp_count(cols, MAX_COLUMNS)
            || self.row_count() != row_count
            || rows.len() != row_count
        {
            *self = Self::new(cols, rows_count);
        }
        for (index, row) in (0i64..).zip(rows) {
            self.replace_row(index, row);
        }
        self.cursor = cursor;
        Ok(())
    }

    /// Applies a `screen.diff`. Every op is checked first, with the rules of
    /// `cmux_proto::diff::apply`; on error the grid is untouched and the caller should ask
    /// the relay for a fresh `screen.full`.
    ///
    /// # Errors
    ///
    /// Returns [`DiffApplyError`] when a row index is negative or would grow the grid past
    /// [`MAX_ROWS`].
    pub fn apply_diff(&mut self, ops: &[DiffOp]) -> Result<(), DiffApplyError> {
        let existing = self.row_count();
        for op in ops {
            if let DiffOp::Row { y, .. } = op {
                let index = usize::try_from(*y).map_err(|_| DiffApplyError::NegativeRow(*y))?;
                if index >= MAX_ROWS && index >= existing {
                    return Err(DiffApplyError::RowLimit(*y));
                }
            }
        }
        // Rows written since the last clear; `None` until the first clear has blanked them
        // all. Later clears blank only these. Every other row is already blank, so the result
        // is the same as Swift's full clear, and with `row_widths` each blank costs O(log n):
        // a batch costs time linear in its length plus one pass over the rows.
        let mut written: Option<Vec<usize>> = None;
        for op in ops {
            match op {
                DiffOp::Clear => {
                    match written.as_mut() {
                        None => self.clear(),
                        Some(rows) => {
                            for y in rows.drain(..) {
                                self.write_row(y, "");
                            }
                            self.start_epoch(EpochChangeReason::Clear);
                        }
                    }
                    written.get_or_insert_with(Vec::new);
                }
                DiffOp::Row { y, text } => {
                    self.replace_row(*y, text);
                    if let (Some(rows), Ok(index)) = (written.as_mut(), usize::try_from(*y)) {
                        rows.push(index);
                    }
                }
                DiffOp::Cursor { x, y } => self.cursor = CursorPos::new(*x, *y),
            }
        }
        Ok(())
    }

    fn write_row(&mut self, index: usize, raw: &str) {
        let Some(slot) = self.raw_rows.get_mut(index) else {
            return;
        };
        let old_columns = self.render_rows[index].columns;
        let cells = parse_limited(raw, AnsiAttr::DEFAULT, MAX_ROW_SCALARS);
        let row = RenderRow::new(&cells, Some(self.cols));
        let new_columns = row.columns;
        raw.clone_into(slot);
        self.render_rows[index] = row;
        if old_columns != new_columns {
            if old_columns > 0
                && let Some(count) = self.row_widths.get_mut(&old_columns)
            {
                *count -= 1;
                if *count == 0 {
                    self.row_widths.remove(&old_columns);
                }
            }
            if new_columns > 0 {
                *self.row_widths.entry(new_columns).or_insert(0) += 1;
            }
        }
    }

    fn start_epoch(&mut self, reason: EpochChangeReason) {
        self.epoch_id = next_epoch_id();
        self.epoch_change_reason = reason;
    }
}

impl fmt::Debug for CellGrid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CellGrid")
            .field("cols", &self.cols)
            .field("row_count", &self.raw_rows.len())
            .field("max_rendered_columns", &self.max_rendered_columns())
            .field("cursor", &self.cursor)
            .field("epoch_id", &self.epoch_id)
            .field("epoch_change_reason", &self.epoch_change_reason)
            .finish_non_exhaustive()
    }
}

fn clamp_count(value: i64, max: usize) -> usize {
    usize::try_from(value).map_or(0, |value| value.min(max))
}

#[cfg(test)]
mod tests {
    use super::*;

    // `CellGrid.replaceRow` starts with `guard y >= 0 else { return }`.
    #[test]
    fn replace_row_ignores_negative_rows_like_swift() {
        let mut grid = CellGrid::new(80, 1);
        grid.replace_row(-1, "y");
        assert_eq!(grid.raw_rows(), [""]);
    }

    // Safety guard: Swift grows the grid for any row index.
    #[test]
    fn replace_row_never_grows_past_the_row_cap() {
        let mut grid = CellGrid::new(80, 1);
        grid.replace_row(i64::try_from(MAX_ROWS).unwrap_or(i64::MAX), "x");
        grid.replace_row(i64::MAX, "x");
        assert_eq!(grid.row_count(), 1);
    }
}
