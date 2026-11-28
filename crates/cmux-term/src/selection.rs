//! The selection model: positions, ranges, selectable spans, immutable snapshots, and
//! selections.
//!
//! Ported from `TerminalGridPosition`, `TerminalTextRange`, `TerminalColumnSpan`,
//! `TerminalSelectionRow`, `TerminalSelectionSnapshot`, and `TerminalSelection`. A snapshot is
//! taken from the grid when a selection starts and never changes afterwards, so later screen
//! updates cannot alter what the user selected. Gesture paths canonicalize a position to the
//! first column of its glyph, and [`Selection::new`] accepts any column a glyph covers, so
//! either column of a wide glyph selects it once.

use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use crate::redact::Redacted;
use crate::render::RenderRow;

/// A cell position in grid coordinates. Ordered by row, then column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GridPosition {
    /// Row index.
    pub row: i64,
    /// Column index.
    pub column: i64,
}

impl GridPosition {
    /// Creates a position.
    pub const fn new(row: i64, column: i64) -> Self {
        Self { row, column }
    }
}

/// A range between two positions, normalized so `start <= end`. Both ends are inclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextRange {
    start: GridPosition,
    end: GridPosition,
}

impl TextRange {
    /// Creates a range from two positions in either order.
    pub fn new(a: GridPosition, b: GridPosition) -> Self {
        if a <= b {
            Self { start: a, end: b }
        } else {
            Self { start: b, end: a }
        }
    }

    /// The earlier position.
    pub fn start(&self) -> GridPosition {
        self.start
    }

    /// The later position.
    pub fn end(&self) -> GridPosition {
        self.end
    }
}

/// The columns one glyph occupies and the source text it copies as, including any combining
/// marks attached to it. `Debug` output leaves the text out.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct ColumnSpan {
    /// The columns, half-open.
    pub columns: Range<i64>,
    /// The source scalars.
    pub text: String,
}

impl ColumnSpan {
    /// Creates a span.
    pub fn new(columns: Range<i64>, text: impl Into<String>) -> Self {
        Self {
            columns,
            text: text.into(),
        }
    }

    /// Whether the span covers `column`.
    pub fn contains(&self, column: i64) -> bool {
        self.columns.contains(&column)
    }
}

impl fmt::Debug for ColumnSpan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ColumnSpan")
            .field("columns", &self.columns)
            .field("text", &Redacted(&self.text))
            .finish()
    }
}

/// The selectable spans of one row, in column order.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct SelectionRow {
    spans: Vec<ColumnSpan>,
}

impl SelectionRow {
    /// A row with nothing to select.
    pub const EMPTY: SelectionRow = SelectionRow { spans: Vec::new() };

    /// Creates a row from spans. Use [`SelectionRow::is_well_formed`] to check them.
    pub fn new(spans: Vec<ColumnSpan>) -> Self {
        Self { spans }
    }

    /// The spans.
    pub fn spans(&self) -> &[ColumnSpan] {
        &self.spans
    }

    /// Whether every span is non-empty, starts at or after column 0, has text, and does not
    /// overlap or precede the span before it.
    pub fn is_well_formed(&self) -> bool {
        let mut previous_upper = 0;
        for span in &self.spans {
            if span.columns.start < 0
                || span.columns.start >= span.columns.end
                || span.columns.start < previous_upper
                || span.text.is_empty()
            {
                return false;
            }
            previous_upper = span.columns.end;
        }
        true
    }

    /// Whether any span covers `column`.
    pub fn contains(&self, column: i64) -> bool {
        self.spans.iter().any(|span| span.contains(column))
    }

    /// The first column of the span covering `column`.
    pub fn canonical_column(&self, column: i64) -> Option<i64> {
        self.spans
            .iter()
            .find(|span| span.contains(column))
            .map(|span| span.columns.start)
    }

    /// The first column of the span nearest to `column`, for drags that leave the text.
    /// Ties between two spans go to the earlier one.
    pub fn clamped_canonical_column(&self, column: i64) -> Option<i64> {
        let first = self.spans.first()?;
        let last = self.spans.last()?;
        if column <= first.columns.start {
            return Some(first.columns.start);
        }
        if column >= last.columns.end {
            return Some(last.columns.start);
        }
        if let Some(contained) = self.canonical_column(column) {
            return Some(contained);
        }
        self.spans.windows(2).find_map(|pair| {
            let (previous, next) = (&pair[0], &pair[1]);
            if column >= previous.columns.end && column < next.columns.start {
                let previous_distance =
                    column.saturating_sub(previous.columns.end.saturating_sub(1));
                let next_distance = next.columns.start.saturating_sub(column);
                Some(if previous_distance <= next_distance {
                    previous.columns.start
                } else {
                    next.columns.start
                })
            } else {
                None
            }
        })
    }

    /// The text of the spans that reach past `lower` and start at or before `upper`. `None`
    /// leaves that side open.
    pub fn text(&self, lower: Option<i64>, upper: Option<i64>) -> String {
        let mut result = String::new();
        for span in self.selected_spans(lower, upper) {
            result.push_str(&span.text);
        }
        result
    }

    /// The spans [`SelectionRow::text`] copies.
    pub(crate) fn selected_spans(
        &self,
        lower: Option<i64>,
        upper: Option<i64>,
    ) -> impl Iterator<Item = &ColumnSpan> {
        self.spans.iter().filter(move |span| {
            lower.is_none_or(|lower| span.columns.end > lower)
                && upper.is_none_or(|upper| span.columns.start <= upper)
        })
    }
}

/// An immutable copy of every row's selectable spans. Cloning is cheap.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SelectionSnapshot {
    rows: Arc<[Arc<SelectionRow>]>,
}

impl SelectionSnapshot {
    /// A snapshot of the given rows.
    pub fn new(rows: Vec<SelectionRow>) -> Self {
        Self {
            rows: rows.into_iter().map(Arc::new).collect(),
        }
    }

    /// A snapshot of a grid's render rows.
    pub fn from_render_rows(rows: &[RenderRow]) -> Self {
        Self {
            rows: rows.iter().map(RenderRow::shared_selection_row).collect(),
        }
    }

    /// The rows.
    pub fn rows(&self) -> &[Arc<SelectionRow>] {
        &self.rows
    }

    /// The row at `index`, if it exists.
    pub fn row(&self, index: i64) -> Option<&SelectionRow> {
        let index = usize::try_from(index).ok()?;
        self.rows.get(index).map(AsRef::as_ref)
    }

    /// Whether every row is well formed.
    pub fn is_well_formed(&self) -> bool {
        self.rows.iter().all(|row| row.is_well_formed())
    }

    /// Whether `position` names a selectable column.
    pub fn contains(&self, position: GridPosition) -> bool {
        self.row(position.row)
            .is_some_and(|row| row.contains(position.column))
    }

    /// The text between the two ends of `range`, rows joined with `\n`. Returns `None` when
    /// either end is not a selectable position.
    pub fn text(&self, range: TextRange) -> Option<String> {
        if !self.contains(range.start) || !self.contains(range.end) {
            return None;
        }
        let mut lines = Vec::new();
        for row_index in range.start.row..=range.end.row {
            let row = self.row(row_index)?;
            let lower = (row_index == range.start.row).then_some(range.start.column);
            let upper = (row_index == range.end.row).then_some(range.end.column);
            lines.push(row.text(lower, upper));
        }
        Some(lines.join("\n"))
    }
}

/// Which end of a selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Boundary {
    /// The earlier end.
    Start,
    /// The later end.
    End,
}

/// A selection over an immutable snapshot. The anchor is where it began and the focus is
/// where it currently ends; either may come first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    snapshot: SelectionSnapshot,
    anchor: GridPosition,
    focus: GridPosition,
}

impl Selection {
    /// Creates a selection when both positions are selectable in `snapshot`.
    pub fn new(
        snapshot: SelectionSnapshot,
        anchor: GridPosition,
        focus: GridPosition,
    ) -> Option<Self> {
        (snapshot.contains(anchor) && snapshot.contains(focus)).then_some(Self {
            snapshot,
            anchor,
            focus,
        })
    }

    /// The snapshot the selection was made on.
    pub fn snapshot(&self) -> &SelectionSnapshot {
        &self.snapshot
    }

    /// Where the selection began.
    pub fn anchor(&self) -> GridPosition {
        self.anchor
    }

    /// Where the selection currently ends.
    pub fn focus(&self) -> GridPosition {
        self.focus
    }

    /// The normalized range.
    pub fn range(&self) -> TextRange {
        TextRange::new(self.anchor, self.focus)
    }

    /// The selected text. Never trimmed or padded; rows are joined with `\n`.
    pub fn text(&self) -> String {
        self.snapshot.text(self.range()).unwrap_or_default()
    }

    /// The same selection with a new focus, if it is selectable.
    pub fn updating_focus(&self, focus: GridPosition) -> Option<Self> {
        Self::new(self.snapshot.clone(), self.anchor, focus)
    }

    /// Moves one boundary to `position`. When the move crosses the other boundary, the
    /// boundaries swap and the returned boundary is the one now being dragged.
    pub fn adjusting(
        &self,
        boundary: Boundary,
        position: GridPosition,
    ) -> Option<(Self, Boundary)> {
        let range = self.range();
        let (active, updated) = match boundary {
            Boundary::Start => {
                let fixed = range.end;
                if position <= fixed {
                    (Boundary::Start, TextRange::new(position, fixed))
                } else {
                    (Boundary::End, TextRange::new(fixed, position))
                }
            }
            Boundary::End => {
                let fixed = range.start;
                if position >= fixed {
                    (Boundary::End, TextRange::new(fixed, position))
                } else {
                    (Boundary::Start, TextRange::new(position, fixed))
                }
            }
        };
        let selection = Self::new(self.snapshot.clone(), updated.start, updated.end)?;
        Some((selection, active))
    }
}

/// Converts a row or column index to the `i64` the selection model uses. Values past
/// `i64::MAX` saturate.
pub(crate) fn to_i64(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}
