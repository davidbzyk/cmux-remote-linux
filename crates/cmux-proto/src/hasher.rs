//! The screen checksum carried by `screen.checksum` frames.
//!
//! Ported from `SharedKit/ScreenHasher.swift`. Client and relay must agree on every byte:
//! SHA-256 over each row's UTF-8 bytes followed by `0x0A`, then one `0xFF` byte, then the
//! cursor `x` and `y` as little-endian `i64`. The checksum is the lowercase hex of the first
//! eight digest bytes.

use std::fmt::Write as _;

use sha2::{Digest, Sha256};

use crate::screen::Screen;

/// Number of digest bytes kept in a checksum (16 hex characters).
const PREFIX_BYTES: usize = 8;

/// Computes the checksum of a full screen (rows and cursor).
pub fn hash(screen: &Screen) -> String {
    hash_parts(&screen.rows, screen.cursor.x, screen.cursor.y)
}

/// Computes the checksum from its parts, without building a [`Screen`].
pub fn hash_parts<S: AsRef<str>>(rows: &[S], cursor_x: i64, cursor_y: i64) -> String {
    let mut hasher = Sha256::new();
    for row in rows {
        hasher.update(row.as_ref().as_bytes());
        hasher.update([0x0A]);
    }
    hasher.update([0xFF]);
    hasher.update(cursor_x.to_le_bytes());
    hasher.update(cursor_y.to_le_bytes());
    hex_prefix(&hasher.finalize())
}

/// Computes the per-row hash the relay uses for row-change detection.
pub fn row_hash(row: &str) -> String {
    hex_prefix(&Sha256::digest(row.as_bytes()))
}

fn hex_prefix(digest: &[u8]) -> String {
    let mut out = String::with_capacity(PREFIX_BYTES * 2);
    for byte in digest.iter().take(PREFIX_BYTES) {
        // Writing to a String cannot fail.
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screen::CursorPos;

    fn screen(rows: &[&str], x: i64, y: i64) -> Screen {
        Screen {
            rev: 1,
            rows: rows.iter().map(|r| (*r).to_owned()).collect(),
            cols: 80,
            cursor: CursorPos::new(x, y),
        }
    }

    #[test]
    fn equal_screens_hash_equal() {
        assert_eq!(
            hash(&screen(&["a", "b"], 0, 0)),
            hash(&screen(&["a", "b"], 0, 0))
        );
    }

    #[test]
    fn cursor_change_changes_hash() {
        assert_ne!(hash(&screen(&["a"], 0, 0)), hash(&screen(&["a"], 1, 0)));
    }

    #[test]
    fn rev_and_cols_do_not_affect_hash() {
        let mut other = screen(&["a"], 0, 0);
        other.rev = 99;
        other.cols = 3;
        assert_eq!(hash(&screen(&["a"], 0, 0)), hash(&other));
    }

    #[test]
    fn hash_is_sixteen_lowercase_hex_chars() {
        let h = hash(&screen(&["x"], 0, 0));
        assert_eq!(h.len(), 16);
        assert!(
            h.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
    }

    #[test]
    fn row_hash_is_sixteen_chars() {
        assert_eq!(row_hash("hello world").len(), 16);
    }

    /// Vectors computed independently with Python's `hashlib` from the documented algorithm.
    #[test]
    fn matches_independent_vectors() {
        assert_eq!(hash(&screen(&["a", "b"], 0, 0)), "c82d4c69d2206773");
        assert_eq!(hash(&screen(&[], 0, 0)), "35d00b1d70cd91cb");
        assert_eq!(
            hash(&screen(&["\u{1b}[38;5;202mhot\u{1b}[0m", "plain"], 1, 0)),
            "7326c9e46608aab3"
        );
        assert_eq!(hash(&screen(&["x"], -1, -1)), "0488e194d680a50b");
        assert_eq!(hash(&screen(&["A한B", ""], 3, 0)), "d6b45cce46a06677");
        assert_eq!(row_hash("hello world"), "b94d27b9934d3e08");
    }
}
