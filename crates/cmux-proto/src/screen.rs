//! The terminal screen model shared by `screen.full`, diffs, and checksums.
//!
//! Ported from `SharedKit/Screen.swift`. The relay-internal `snapshotMetadata` and
//! `requiresFullReset` are not ported: the metadata never crosses the wire, and only the
//! relay decides when to send a full reset.

use serde::{Deserialize, Serialize};

/// A cursor position in retained-screen coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CursorPos {
    /// Column, zero-based.
    pub x: i64,
    /// Row, zero-based.
    pub y: i64,
}

impl CursorPos {
    /// The wire sentinel for a cursor that must not be painted.
    pub const HIDDEN: CursorPos = CursorPos { x: -1, y: -1 };

    /// Creates a cursor position.
    pub const fn new(x: i64, y: i64) -> Self {
        Self { x, y }
    }

    /// Whether the cursor occupies a cell inside a grid of `columns` × `rows`.
    pub fn is_renderable(self, columns: i64, rows: i64) -> bool {
        self.x >= 0 && self.y >= 0 && self.x < columns && self.y < rows
    }
}

/// An authoritative terminal screen snapshot.
///
/// `rows` are raw ANSI strings (truecolor SGR plus the relay's private width marker); the
/// viewer parses them. Hashing and diffs operate on the raw strings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Screen {
    /// Relay-owned delivery revision.
    pub rev: i64,
    /// Raw ANSI rows.
    pub rows: Vec<String>,
    /// Render-grid column count.
    pub cols: i64,
    /// Cursor position.
    pub cursor: CursorPos,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_cursor_is_never_renderable() {
        assert!(!CursorPos::HIDDEN.is_renderable(80, 24));
    }

    #[test]
    fn renderable_checks_both_bounds() {
        assert!(CursorPos::new(0, 0).is_renderable(1, 1));
        assert!(CursorPos::new(79, 23).is_renderable(80, 24));
        assert!(!CursorPos::new(80, 0).is_renderable(80, 24));
        assert!(!CursorPos::new(0, 24).is_renderable(80, 24));
        assert!(!CursorPos::new(0, 0).is_renderable(0, 0));
    }

    #[test]
    fn screen_encodes_exactly_four_fields() {
        let screen = Screen {
            rev: 1,
            rows: vec!["a".into()],
            cols: 1,
            cursor: CursorPos::new(0, 0),
        };
        let value = serde_json::to_value(&screen).unwrap();
        let mut keys: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["cols", "cursor", "rev", "rows"]);
    }
}
