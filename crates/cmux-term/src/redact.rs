//! `Debug` helpers that keep terminal text out of logs and panic messages.
//!
//! Rows come from the remote terminal and can hold anything the user typed or printed, so
//! row-bearing types report only the size of their text.

use std::fmt;

/// Stands in for a single redacted scalar.
pub(crate) const REDACTED: Redacted<'static> = Redacted("_");

/// Formats as the scalar count of the wrapped text, never the text itself.
pub(crate) struct Redacted<'a>(pub(crate) &'a str);

impl fmt::Debug for Redacted<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<redacted: {} scalars>", self.0.chars().count())
    }
}
