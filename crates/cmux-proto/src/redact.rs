//! Hand-written `Debug` for every type that can carry terminal text.
//!
//! Rows, diff text, `surface.send_text` parameters and `surface.read_text` results are
//! terminal contents, which must never reach a log, panic message or test failure output.
//! These impls print sizes and shapes instead.

use std::fmt;

use serde_json::Value;

use crate::diff::DiffOp;
use crate::history::TerminalHistoryResult;
use crate::rpc::{RpcRequest, RpcResponse};
use crate::screen::Screen;
use crate::wire::{ScreenDiff, ScreenFull};

/// Prints `<N rows>` in place of row text.
struct Rows(usize);

impl fmt::Debug for Rows {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{} rows>", self.0)
    }
}

/// Prints the JSON kind (and size, for containers and strings) in place of a value.
struct Shape<'a>(&'a Value);

impl fmt::Debug for Shape<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Value::Null => f.write_str("null"),
            Value::Bool(_) => f.write_str("<bool>"),
            Value::Number(_) => f.write_str("<number>"),
            Value::String(s) => write!(f, "<string, {} bytes>", s.len()),
            Value::Array(items) => write!(f, "<array, {} items>", items.len()),
            Value::Object(map) => {
                let keys: Vec<&str> = map.keys().map(String::as_str).collect();
                write!(f, "<object with keys {keys:?}>")
            }
        }
    }
}

impl fmt::Debug for Screen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Screen")
            .field("rev", &self.rev)
            .field("rows", &Rows(self.rows.len()))
            .field("cols", &self.cols)
            .field("cursor", &self.cursor)
            .finish()
    }
}

impl fmt::Debug for ScreenFull {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScreenFull")
            .field("surface_id", &self.surface_id)
            .field("rev", &self.rev)
            .field("rows", &Rows(self.rows.len()))
            .field("cols", &self.cols)
            .field("rows_count", &self.rows_count)
            .field("cursor", &self.cursor)
            .finish()
    }
}

impl fmt::Debug for TerminalHistoryResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TerminalHistoryResult")
            .field("surface_id", &self.surface_id)
            .field("rows", &Rows(self.rows.len()))
            .field("cols", &self.cols)
            .field("scrollback_rows", &self.scrollback_rows)
            .field("truncated", &self.truncated)
            .finish()
    }
}

impl fmt::Debug for ScreenDiff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScreenDiff")
            .field("surface_id", &self.surface_id)
            .field("rev", &self.rev)
            .field("ops", &self.ops)
            .finish()
    }
}

impl fmt::Debug for DiffOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DiffOp::Row { y, text } => f
                .debug_struct("Row")
                .field("y", y)
                .field("text", &format_args!("<{} bytes>", text.len()))
                .finish(),
            DiffOp::Cursor { x, y } => f
                .debug_struct("Cursor")
                .field("x", x)
                .field("y", y)
                .finish(),
            DiffOp::Clear => f.write_str("Clear"),
        }
    }
}

impl fmt::Debug for RpcRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RpcRequest")
            .field("id", &self.id)
            .field("method", &self.method)
            .field("params", &Shape(&self.params))
            .finish()
    }
}

impl fmt::Debug for RpcResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RpcResponse")
            .field("id", &self.id)
            .field("ok", &self.ok)
            .field("result", &self.result.as_ref().map(Shape))
            .field("error", &self.error)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::screen::CursorPos;

    const SECRET: &str = "hunter2-terminal-row";

    #[test]
    fn row_bearing_types_never_print_row_text() {
        let screen = Screen {
            rev: 1,
            rows: vec![SECRET.into()],
            cols: 20,
            cursor: CursorPos::new(0, 0),
        };
        let full = ScreenFull::from_screen("s", &screen);
        let diff = ScreenDiff {
            surface_id: "s".into(),
            rev: 2,
            ops: vec![
                DiffOp::Row {
                    y: 0,
                    text: SECRET.into(),
                },
                DiffOp::Clear,
            ],
        };
        let request = RpcRequest::new("1", "surface.send_text", json!({"text": SECRET}));
        let response = RpcResponse {
            id: "2".into(),
            ok: Some(true),
            result: Some(json!({"text": SECRET})),
            error: None,
        };
        let history = TerminalHistoryResult {
            surface_id: "s".into(),
            rows: vec![SECRET.into(), String::new()],
            cols: 20,
            scrollback_rows: Some(1),
            truncated: false,
        };
        for text in [
            format!("{screen:?}"),
            format!("{full:?}"),
            format!("{diff:?}"),
            format!("{request:?}"),
            format!("{response:?}"),
            format!("{history:?}"),
        ] {
            assert!(!text.contains(SECRET), "leaked in {text}");
        }
        assert!(format!("{screen:?}").contains("<1 rows>"));
        assert!(format!("{history:?}").contains("<2 rows>"));
        assert!(format!("{request:?}").contains("surface.send_text"));
        assert!(format!("{response:?}").contains("\"text\""));
    }
}
