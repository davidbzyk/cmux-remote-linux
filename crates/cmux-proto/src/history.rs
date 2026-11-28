//! Terminal scrollback (`surface.read_history`, capability `terminal.history.v1`).
//!
//! Ported from `SharedKit/TerminalHistoryRequest.swift` and `TerminalHistoryResult.swift` in
//! Dave's relay fork (davidbzyk/cmux-remote PR #1, merged as `c5d1547`). The 1.1.4 relay has no
//! such method and answers it with `method_not_found`. The relay answers it itself with one cmux
//! `surface.read_text` read that keeps every row; subscriptions and the client's own
//! `surface.read_text` still send viewport-sized screens.

use serde::{Deserialize, Serialize};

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
    /// ANSI rows, oldest first: scrollback rows, then the viewport rows.
    pub rows: Vec<String>,
    /// Terminal width in cells.
    pub cols: i64,
    /// How many of `rows` come before the viewport. Absent when cmux answered with plain text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scrollback_rows: Option<i64>,
    /// True when the oldest rows were dropped to fit [`MAX_ENCODED_ROW_BYTES`].
    pub truncated: bool,
}

crate::rpc::serde_wire_decode!(TerminalHistoryResult);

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
}
