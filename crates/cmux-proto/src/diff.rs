//! Row-level screen diffs carried by `screen.diff` frames.
//!
//! Ported from `SharedKit/DiffOp.swift`. Geometry never travels in a diff: the relay sends
//! `screen.full` whenever the column or row count changes (`RelayCore/Session.swift`). That
//! matters because `clear` keeps the row count, so a diff can grow a screen but never shrink
//! it.
//!
//! Unlike the Swift original, [`apply`] treats ops as untrusted input. Swift traps on a
//! negative row index and grows without bound on a huge one; here every op is checked
//! before any is applied, so a bad frame leaves the screen untouched and the caller can
//! ask the relay for a fresh snapshot.

use serde::{Deserialize, Serialize};

use crate::screen::{CursorPos, Screen};

/// The highest row count [`apply`] will grow a screen to.
///
/// The relay sends the viewport plus at most a few hundred lines of scrollback, so this
/// leaves ample headroom while bounding memory against a hostile or corrupt frame.
pub const MAX_ROWS: usize = 10_000;

/// One diff operation. Encoded as `{"op":"row","y":…,"text":…}`, `{"op":"cursor","x":…,"y":…}`,
/// or `{"op":"clear"}`; an unknown `op` fails to decode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum DiffOp {
    /// Replace row `y` with `text`, growing the screen when `y` is past the end.
    Row {
        /// Zero-based row index.
        y: i64,
        /// Raw ANSI row text.
        text: String,
    },
    /// Move the cursor.
    Cursor {
        /// Column.
        x: i64,
        /// Row.
        y: i64,
    },
    /// Blank every row while keeping the row count.
    Clear,
}

/// Why [`apply`] rejected a batch of ops.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DiffApplyError {
    /// A row op had a negative index.
    #[error("row index {0} is negative")]
    NegativeRow(i64),
    /// A row op would grow the screen past [`MAX_ROWS`].
    #[error("row index {0} exceeds the {MAX_ROWS}-row limit")]
    RowLimit(i64),
}

/// Computes the ops that turn `old` into `new`.
///
/// A row-count change emits `clear` followed by every row of `new`; otherwise only changed
/// rows are emitted. A cursor change is emitted last.
pub fn compute(old: &Screen, new: &Screen) -> Vec<DiffOp> {
    let mut ops = Vec::new();
    if old.rows.len() != new.rows.len() {
        ops.push(DiffOp::Clear);
        ops.extend(new.rows.iter().enumerate().map(|(i, row)| DiffOp::Row {
            y: index_to_i64(i),
            text: row.clone(),
        }));
    } else {
        for (i, (before, after)) in old.rows.iter().zip(&new.rows).enumerate() {
            if before != after {
                ops.push(DiffOp::Row {
                    y: index_to_i64(i),
                    text: after.clone(),
                });
            }
        }
    }
    if old.cursor != new.cursor {
        ops.push(DiffOp::Cursor {
            x: new.cursor.x,
            y: new.cursor.y,
        });
    }
    ops
}

/// Applies ops in order to `screen`.
///
/// Every op is validated first; on error nothing is changed.
///
/// # Errors
///
/// Returns [`DiffApplyError`] when a row index is negative or beyond [`MAX_ROWS`].
pub fn apply(ops: &[DiffOp], screen: &mut Screen) -> Result<(), DiffApplyError> {
    for op in ops {
        if let DiffOp::Row { y, .. } = op {
            row_index(*y)?;
        }
    }
    for op in ops {
        match op {
            DiffOp::Clear => screen.rows.iter_mut().for_each(String::clear),
            DiffOp::Row { y, text } => {
                let y = row_index(*y)?;
                if y >= screen.rows.len() {
                    screen.rows.resize(y + 1, String::new());
                }
                screen.rows[y].clone_from(text);
            }
            DiffOp::Cursor { x, y } => screen.cursor = CursorPos::new(*x, *y),
        }
    }
    Ok(())
}

fn row_index(y: i64) -> Result<usize, DiffApplyError> {
    let index = usize::try_from(y).map_err(|_| DiffApplyError::NegativeRow(y))?;
    if index >= MAX_ROWS {
        return Err(DiffApplyError::RowLimit(y));
    }
    Ok(index)
}

fn index_to_i64(index: usize) -> i64 {
    // Row counts are far below i64::MAX on every supported platform.
    i64::try_from(index).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(rows: &[&str], x: i64, y: i64) -> Screen {
        Screen {
            rev: 0,
            rows: rows.iter().map(|r| (*r).to_owned()).collect(),
            cols: 80,
            cursor: CursorPos::new(x, y),
        }
    }

    #[test]
    fn identical_screens_produce_no_ops() {
        let a = screen(&["x", "y"], 0, 0);
        assert!(compute(&a, &a).is_empty());
    }

    #[test]
    fn changed_rows_only() {
        let a = screen(&["x", "y", "z"], 0, 0);
        let b = screen(&["x", "Y", "z"], 0, 0);
        assert_eq!(
            compute(&a, &b),
            [DiffOp::Row {
                y: 1,
                text: "Y".into()
            }]
        );
    }

    #[test]
    fn cursor_only_change() {
        let a = screen(&["x"], 0, 0);
        let b = screen(&["x"], 1, 0);
        assert_eq!(compute(&a, &b), [DiffOp::Cursor { x: 1, y: 0 }]);
    }

    #[test]
    fn row_count_change_clears_then_replaces_every_row() {
        let a = screen(&["x"], 0, 0);
        let b = screen(&["x", "y"], 0, 0);
        assert_eq!(
            compute(&a, &b),
            [
                DiffOp::Clear,
                DiffOp::Row {
                    y: 0,
                    text: "x".into()
                },
                DiffOp::Row {
                    y: 1,
                    text: "y".into()
                },
            ]
        );
    }

    #[test]
    fn apply_is_the_inverse_of_compute() {
        let a = screen(&["one", "two", "three"], 0, 0);
        let b = screen(&["one", "TWO", "three"], 2, 1);
        let mut patched = a.clone();
        apply(&compute(&a, &b), &mut patched).unwrap();
        assert_eq!(patched.rows, b.rows);
        assert_eq!(patched.cursor, b.cursor);
    }

    #[test]
    fn clear_keeps_row_count() {
        let mut s = screen(&["a", "b"], 0, 0);
        apply(&[DiffOp::Clear], &mut s).unwrap();
        assert_eq!(s.rows, ["", ""]);
    }

    #[test]
    fn clear_cannot_shrink_a_screen() {
        let a = screen(&["a", "b"], 0, 0);
        let b = screen(&[], 0, 0);
        let mut patched = a.clone();
        apply(&compute(&a, &b), &mut patched).unwrap();
        assert_eq!(patched.rows, ["", ""], "shrinks must arrive as screen.full");
    }

    #[test]
    fn row_past_end_grows_screen() {
        let mut s = screen(&["a"], 0, 0);
        apply(
            &[DiffOp::Row {
                y: 3,
                text: "d".into(),
            }],
            &mut s,
        )
        .unwrap();
        assert_eq!(s.rows, ["a", "", "", "d"]);
    }

    #[test]
    fn invalid_row_rejects_the_whole_batch() {
        let original = screen(&["a"], 0, 0);
        for bad in [-1, i64::try_from(MAX_ROWS).unwrap(), i64::MAX] {
            let mut s = original.clone();
            let ops = [
                DiffOp::Clear,
                DiffOp::Row {
                    y: bad,
                    text: "x".into(),
                },
            ];
            assert!(apply(&ops, &mut s).is_err(), "y = {bad}");
            assert_eq!(s, original, "screen must be untouched for y = {bad}");
        }
    }

    #[test]
    fn row_op_encodes_op_y_text() {
        let text = serde_json::to_string(&DiffOp::Row {
            y: 3,
            text: "hi".into(),
        })
        .unwrap();
        assert!(text.contains(r#""op":"row""#));
        assert!(text.contains(r#""y":3"#));
        assert!(text.contains(r#""text":"hi""#));
    }

    #[test]
    fn cursor_and_clear_encode() {
        let cursor = serde_json::to_string(&DiffOp::Cursor { x: 4, y: 5 }).unwrap();
        assert!(cursor.contains(r#""op":"cursor""#));
        assert!(cursor.contains(r#""x":4"#));
        assert!(cursor.contains(r#""y":5"#));
        assert_eq!(
            serde_json::to_string(&DiffOp::Clear).unwrap(),
            r#"{"op":"clear"}"#
        );
    }

    #[test]
    fn unknown_op_fails_to_decode() {
        assert!(serde_json::from_str::<DiffOp>(r#"{"op":"scroll","n":1}"#).is_err());
        assert!(serde_json::from_str::<DiffOp>(r#"{"y":1,"text":"x"}"#).is_err());
    }
}
