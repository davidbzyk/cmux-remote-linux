//! Render rows: styled runs pinned to terminal columns.
//!
//! Ported from `TerminalRenderRow` and `TerminalRenderRun` in `CellGrid.swift`. Each run
//! knows the column it starts at and how many columns it covers, so wide glyphs land on the
//! same columns the remote terminal gave them, and the canvas can draw each run clipped to
//! its own frame.

use std::fmt;
use std::sync::Arc;

use crate::glyph::text_style_string;
use crate::parser::{AnsiAttr, AnsiCell};
use crate::redact::Redacted;
use crate::selection::{ColumnSpan, SelectionRow};
use crate::width::cell_columns;

/// A run of cells that share attributes. `Debug` output leaves the text out.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct RenderRun {
    /// Display text, with text-presentation selectors and glyph substitutions applied.
    pub text: String,
    /// Shared attributes.
    pub attr: AnsiAttr,
    /// First column.
    pub start_column: usize,
    /// Column count; 0 for a run of zero-width scalars that could not join the previous run.
    pub columns: usize,
    /// Whether later width-1 cells may join this run. It is set when the run starts with a
    /// width-1 cell, including one that starts a producer width span. A width-1 cell that
    /// starts a producer span never joins an earlier run.
    pub can_merge_adjacent_cells: bool,
}

/// One row, ready to draw and to select from. `Debug` output leaves the text out.
#[derive(Clone, PartialEq, Eq)]
pub struct RenderRow {
    /// The styled runs, in column order.
    pub runs: Vec<RenderRun>,
    /// Columns the row occupies.
    pub columns: usize,
    /// The row's source text without escape sequences.
    pub plain_text: String,
    selection_row: Arc<SelectionRow>,
}

impl fmt::Debug for RenderRun {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RenderRun")
            .field("text", &Redacted(&self.text))
            .field("attr", &self.attr)
            .field("start_column", &self.start_column)
            .field("columns", &self.columns)
            .field("can_merge_adjacent_cells", &self.can_merge_adjacent_cells)
            .finish()
    }
}

impl fmt::Debug for RenderRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RenderRow")
            .field("runs", &self.runs)
            .field("columns", &self.columns)
            .field("plain_text", &Redacted(&self.plain_text))
            .field("selection_row", &self.selection_row)
            .finish()
    }
}

impl Default for RenderRow {
    fn default() -> Self {
        Self::from_runs(Vec::new(), 0, String::new())
    }
}

impl RenderRow {
    /// Lays out parsed cells. `maximum_columns` is the grid's column count; a producer width
    /// span that would run past it is ignored.
    pub fn new(cells: &[AnsiCell], maximum_columns: Option<usize>) -> Self {
        let mut widths: Vec<usize> = cells.iter().map(|c| cell_columns(c.character)).collect();
        let authoritative = authoritative_starts(cells, &mut widths, maximum_columns);

        let mut runs: Vec<RenderRun> = Vec::new();
        let mut spans: Vec<ColumnSpan> = Vec::new();
        let mut plain_text = String::new();
        let mut column = 0usize;
        // Zero-width scalars seen before the first span. Swift drops them from the copy text
        // (`CellGrid.swift:131`); the port gives them to the first span instead.
        let mut leading_zero_width = String::new();

        for (index, cell) in cells.iter().enumerate() {
            let starts_authoritative_span = authoritative[index].is_some();
            if let Some(source_column) = authoritative[index] {
                column = source_column;
            }
            let cell_columns = widths[index];
            let display = text_style_string(cell.character);
            plain_text.push(cell.character);

            if cell_columns == 0 {
                match spans.last_mut() {
                    Some(last) => last.text.push(cell.character),
                    None => leading_zero_width.push(cell.character),
                }
            } else {
                let start = to_i64(column);
                let mut text = std::mem::take(&mut leading_zero_width);
                text.push(cell.character);
                spans.push(ColumnSpan::new(
                    start..start.saturating_add(to_i64(cell_columns)),
                    text,
                ));
            }

            let last = runs.last_mut();
            match last {
                Some(last) if cell_columns == 0 && last.attr == cell.attr => {
                    last.text.push_str(&display);
                }
                Some(last)
                    if cell_columns == 1
                        && !starts_authoritative_span
                        && last.attr == cell.attr
                        && last.can_merge_adjacent_cells =>
                {
                    last.text.push_str(&display);
                    last.columns += cell_columns;
                }
                _ => runs.push(RenderRun {
                    text: display,
                    attr: cell.attr,
                    start_column: if cell_columns == 0 {
                        column.saturating_sub(1)
                    } else {
                        column
                    },
                    columns: cell_columns,
                    can_merge_adjacent_cells: cell_columns == 1,
                }),
            }
            column += cell_columns;
        }

        Self {
            runs,
            columns: column,
            plain_text,
            selection_row: Arc::new(SelectionRow::new(spans)),
        }
    }

    /// A row built from precomputed runs. It has nothing to select.
    pub fn from_runs(runs: Vec<RenderRun>, columns: usize, plain_text: String) -> Self {
        Self {
            runs,
            columns,
            plain_text,
            selection_row: Arc::new(SelectionRow::EMPTY),
        }
    }

    /// The row's selectable spans.
    pub fn selection_row(&self) -> &SelectionRow {
        &self.selection_row
    }

    pub(crate) fn shared_selection_row(&self) -> Arc<SelectionRow> {
        Arc::clone(&self.selection_row)
    }
}

/// Finds the producer width spans that can be honored, adjusting `widths` inside each, and
/// returns the start column for every cell that begins one.
fn authoritative_starts(
    cells: &[AnsiCell],
    widths: &mut [usize],
    maximum_columns: Option<usize>,
) -> Vec<Option<usize>> {
    let mut starts = vec![None; cells.len()];
    let mut index = 0;
    let mut projected_column = 0usize;

    while index < cells.len() {
        let accepted = cells[index].source.filter(|source| {
            source.scalar_count > 0
                && source.scalar_count <= cells.len() - index
                && source.column == projected_column
                && maximum_columns.is_none_or(|maximum| {
                    maximum
                        .checked_sub(source.column)
                        .is_some_and(|room| source.cell_width <= room)
                })
        });
        let Some(source) = accepted else {
            projected_column += widths[index];
            index += 1;
            continue;
        };

        let range = index..index + source.scalar_count;
        let fallback: Vec<usize> = widths[range.clone()].to_vec();
        let viewer_width: usize = fallback.iter().sum();
        // Shrink wide cells or widen narrow ones until the span matches the producer.
        if source.cell_width < viewer_width {
            let mut excess = viewer_width - source.cell_width;
            for width in &mut widths[range.clone()] {
                if excess == 0 {
                    break;
                }
                if *width > 1 {
                    let reduction = (*width - 1).min(excess);
                    *width -= reduction;
                    excess -= reduction;
                }
            }
            if excess != 0 {
                widths[range.clone()].copy_from_slice(&fallback);
                projected_column += widths[index];
                index += 1;
                continue;
            }
        } else if source.cell_width > viewer_width {
            let mut shortfall = source.cell_width - viewer_width;
            for width in &mut widths[range.clone()] {
                if shortfall == 0 {
                    break;
                }
                if *width > 0 {
                    let addition = 2usize.saturating_sub(*width).min(shortfall);
                    *width += addition;
                    shortfall -= addition;
                }
            }
            if shortfall != 0 {
                widths[range.clone()].copy_from_slice(&fallback);
                projected_column += widths[index];
                index += 1;
                continue;
            }
        }

        starts[index] = Some(source.column);
        projected_column = source.column.saturating_add(source.cell_width);
        index += source.scalar_count;
    }
    starts
}

fn to_i64(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}
