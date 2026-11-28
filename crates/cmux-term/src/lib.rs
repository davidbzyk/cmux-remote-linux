//! The terminal model for cmux Remote.
//!
//! The relay sends each terminal row as a string carrying truecolor SGR sequences and a
//! private `ESC[?2026;col;width;count z` width marker. This crate turns those rows into
//! styled runs pinned to terminal columns, keeps the grid the screen checksum covers, and
//! models text selection. It is a port of the iOS app's terminal model at upstream commit
//! `87bf21f` (see `docs/porting-map.md` and `docs/specs/0001-cmux-term.md`). It has no UI or
//! platform dependency; the app draws what it produces.
//!
//! Rows are untrusted input. Nothing here panics on them, sizes are capped
//! ([`MAX_COLUMNS`], `cmux_proto::diff::MAX_ROWS`, [`MAX_ROW_SCALARS`]), and no row content is
//! logged.

#![forbid(unsafe_code)]

mod color;
mod controller;
mod epoch;
mod geometry;
mod glyph;
mod grid;
mod parser;
mod policy;
mod redact;
mod reducer;
mod render;
mod selection;
mod width;

pub use color::{AnsiColor, NamedColor, PaletteColor, Rgb, ThemeColor, indexed_color};
pub use controller::{
    AccessibilityAction, AccessibilityOutcome, CopyOutcome, SelectionController, SelectionFeedback,
};
pub use epoch::{EpochChangeReason, GridEpoch};
pub use geometry::{
    BoundaryDragSession, BoundaryDragUpdate, GesturePolicy, GridGeometry, GridLayout,
    OverlayGeometry, Point, Rect,
};
pub use glyph::{TEXT_PRESENTATION_SELECTOR, text_style_string};
pub use grid::{CellGrid, FullFrameError, MAX_COLUMNS, MAX_ROW_SCALARS};
pub use parser::{AnsiAttr, AnsiCell, SourceGeometry, parse, parse_limited};
pub use policy::{
    FontMetrics, LEFT_INSET, TOP_INSET, TRAILING_CONTENT_PADDING, TerminalLayoutPolicy,
};
pub use reducer::{SelectionEffect, SelectionEvent, SelectionPhase, SelectionReducer};
pub use render::{RenderRow, RenderRun};
pub use selection::{
    Boundary, ColumnSpan, GridPosition, Selection, SelectionRow, SelectionSnapshot, TextRange,
};
pub use width::{cell_columns, row_columns};
