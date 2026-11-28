//! Terminal scrollback (`surface.read_history`, capability `terminal.history.v1`).
//!
//! Mirrors `SharedKit/TerminalHistoryRequest.swift` and `TerminalHistoryResult.swift` in the
//! relay fork (see `docs/protocol.md`); upstream 1.1.4 has no such method and answers it with
//! `method_not_found`. The relay answers it itself with one cmux `surface.read_text` read that
//! keeps every row; subscriptions and the client's own `surface.read_text` still send
//! viewport-sized screens. When cmux's reply carries no render grid, as on cmux 0.65.2, the
//! rows are plain text with no ANSI attributes and `scrollback_rows` is absent
//! (`docs/specs/0008-terminal-history.md`, Limits).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::RemoteProtocolError;
use crate::validate::{Fields, as_int};

/// Line count used when a request sends no `lines`: `TerminalHistoryLimits.defaultLines`.
pub const DEFAULT_LINES: i64 = 2000;

/// Largest line count the relay asks cmux for: `TerminalHistoryLimits.maxLines`.
pub const MAX_LINES: i64 = 2000;

/// Budget for the encoded rows of one response: `TerminalHistoryLimits.maxEncodedRowBytes`.
pub const MAX_ENCODED_ROW_BYTES: usize = 1_000_000;

/// `TerminalHistoryLimits.clampedLines`: a requested line count clamped to `1...MAX_LINES`,
/// with [`DEFAULT_LINES`] when absent.
pub fn clamped_lines(requested: Option<i64>) -> i64 {
    requested.unwrap_or(DEFAULT_LINES).clamp(1, MAX_LINES)
}

/// Parameters for `surface.read_history`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TerminalHistoryRequest {
    /// Workspace containing the terminal surface.
    pub workspace_id: String,
    /// Terminal surface to read.
    pub surface_id: String,
    /// Requested line count; the relay clamps it with [`clamped_lines`]. Left out when `None`,
    /// as Swift's synthesized encoder leaves out a `nil` optional.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lines: Option<i64>,
}

/// Terminal history returned by `surface.read_history`. `Debug` prints the row count, never
/// the rows.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalHistoryResult {
    /// Terminal surface that was read.
    pub surface_id: String,
    /// Rows, oldest first: scrollback rows, then the viewport rows. ANSI-encoded when cmux
    /// sent a render grid, plain text otherwise.
    pub rows: Vec<String>,
    /// Terminal width in cells; at least 1 on the wire.
    pub cols: i64,
    /// How many of `rows` come before the viewport, from 0 to `rows.len()` on the wire.
    /// Absent when cmux answered with plain text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scrollback_rows: Option<i64>,
    /// True when rows were dropped from the oldest end: by the relay to fit
    /// [`MAX_ENCODED_ROW_BYTES`], or by the client's own row cap.
    pub truncated: bool,
}

/// Linux safety guard: the wire decode refuses a width under one column and a scrollback
/// count outside `0..=rows.len()`, which the fork's Swift decoder accepts. Missing and
/// mistyped fields fail as Swift's synthesized decoder fails them.
impl TryFrom<Value> for TerminalHistoryResult {
    type Error = RemoteProtocolError;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        use RemoteProtocolError::{InvalidField, MissingField};
        let f = Fields::of(&value)?;
        let refused = |key: &str| {
            if f.contains(key) {
                InvalidField(key.into())
            } else {
                MissingField(key.into())
            }
        };
        let surface_id = f
            .string("surface_id")
            .ok_or_else(|| refused("surface_id"))?;
        let rows = value
            .get("rows")
            .and_then(Value::as_array)
            .and_then(|rows| {
                rows.iter()
                    .map(|row| row.as_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
            })
            .ok_or_else(|| refused("rows"))?;
        let cols = f.int("cols").ok_or_else(|| refused("cols"))?;
        if cols < 1 {
            return Err(InvalidField("cols".into()));
        }
        let row_count = i64::try_from(rows.len()).unwrap_or(i64::MAX);
        let scrollback_rows = match value.get("scrollback_rows") {
            None | Some(Value::Null) => None,
            Some(count) => Some(
                as_int(count)
                    .filter(|count| (0..=row_count).contains(count))
                    .ok_or_else(|| InvalidField("scrollback_rows".into()))?,
            ),
        };
        let truncated = f.bool("truncated").ok_or_else(|| refused("truncated"))?;
        Ok(Self {
            surface_id: surface_id.to_owned(),
            rows,
            cols,
            scrollback_rows,
            truncated,
        })
    }
}

crate::rpc::validated_wire_decode!(TerminalHistoryResult);

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::rpc::RemoteCall;

    #[test]
    fn lines_clamp_to_the_relay_limits() {
        assert_eq!(clamped_lines(None), 2000);
        assert_eq!(clamped_lines(Some(0)), 1);
        assert_eq!(clamped_lines(Some(-5)), 1);
        assert_eq!(clamped_lines(Some(150)), 150);
        assert_eq!(clamped_lines(Some(50_000)), 2000);
        assert_eq!(MAX_ENCODED_ROW_BYTES, 1_000_000);
    }

    #[test]
    fn the_request_encodes_snake_case_and_drops_absent_lines() {
        let request = TerminalHistoryRequest {
            workspace_id: "W".into(),
            surface_id: "S".into(),
            lines: Some(2000),
        };
        let envelope = request.to_request("7").unwrap();
        assert_eq!(envelope.method, "surface.read_history");
        assert_eq!(
            envelope.params,
            json!({"workspace_id": "W", "surface_id": "S", "lines": 2000})
        );
        let without = TerminalHistoryRequest {
            lines: None,
            ..request
        };
        assert_eq!(
            serde_json::to_value(&without).unwrap(),
            json!({"workspace_id": "W", "surface_id": "S"})
        );
    }

    #[test]
    fn the_result_decodes_with_and_without_scrollback_rows() {
        let result: TerminalHistoryResult = serde_json::from_value(json!({
            "surface_id": "S", "rows": ["old", "\u{1b}[31mred\u{1b}[0m", "now"],
            "cols": 80, "scrollback_rows": 2, "truncated": true
        }))
        .unwrap();
        assert_eq!(result.rows.len(), 3);
        assert_eq!(result.cols, 80);
        assert_eq!(result.scrollback_rows, Some(2));
        assert!(result.truncated);

        let plain: TerminalHistoryResult = serde_json::from_value(json!({
            "surface_id": "S", "rows": ["a"], "cols": 1, "truncated": false
        }))
        .unwrap();
        assert_eq!(plain.scrollback_rows, None);
    }

    /// Swift's synthesized decoder requires every non-optional field.
    #[test]
    fn the_result_needs_its_required_fields() {
        for missing in ["surface_id", "rows", "cols", "truncated"] {
            let mut value = json!({
                "surface_id": "S", "rows": [], "cols": 1, "truncated": false
            });
            value.as_object_mut().unwrap().remove(missing);
            assert!(
                serde_json::from_value::<TerminalHistoryResult>(value).is_err(),
                "{missing} is required"
            );
        }
    }

    /// A Linux safety guard on the wire decode: at least one column, and a scrollback count
    /// from none to every row, or absent.
    #[test]
    fn the_wire_decode_refuses_impossible_geometry() {
        use crate::rpc::WireDecode;
        let result = |cols: i64, scrollback: Value| {
            TerminalHistoryResult::from_wire(json!({
                "surface_id": "S", "rows": ["a", "b"], "cols": cols,
                "scrollback_rows": scrollback, "truncated": false
            }))
        };
        for (cols, scrollback) in [
            (0, json!(1)),
            (-1, json!(1)),
            (80, json!(-1)),
            (80, json!(3)),
        ] {
            assert!(
                result(cols, scrollback.clone()).is_err(),
                "{cols} {scrollback}"
            );
        }
        for (cols, scrollback) in [(1, json!(0)), (80, json!(2)), (80, json!(null))] {
            assert!(
                result(cols, scrollback.clone()).is_ok(),
                "{cols} {scrollback}"
            );
        }
        assert!(TerminalHistoryResult::from_wire(json!({"surface_id": "S"})).is_err());
    }
}
