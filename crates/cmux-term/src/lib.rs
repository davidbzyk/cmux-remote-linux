//! Terminal row parsing and layout for cmux Remote.
//!
//! The relay sends each terminal row as a string carrying truecolor SGR sequences and a
//! private `ESC[?2026;col;width;count z` width marker. This crate will turn those rows into
//! styled cell runs ready to draw. It is a port of the iOS app's `ANSIParser`, `CellGrid`,
//! and `TerminalCellWidth` (milestone M1; see `docs/porting-map.md`).
