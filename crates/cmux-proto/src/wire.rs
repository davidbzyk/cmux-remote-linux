//! The hello frame and the frames the relay pushes without an RPC id.
//!
//! Ported from `SharedKit/WireProtocol.swift`. Key casing is mixed on purpose: the hello
//! frame is camelCase, and `screen.full` uses `surface_id` next to `rowsCount`. Both match
//! the relay byte for byte.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::diff::{DiffOp, MAX_ROWS};
use crate::models::EventCategory;
use crate::screen::{CursorPos, Screen};

/// The first frame a client sends after the WebSocket upgrade.
///
/// The relay closes the socket when it does not arrive within 100 ms.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelloFrame {
    /// The device id the relay issued at registration.
    pub device_id: String,
    /// Client version string.
    pub app_version: String,
    /// Protocol version; currently [`crate::PROTOCOL_VERSION`].
    pub protocol_version: i64,
}

/// A complete screen snapshot for one surface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenFull {
    /// Surface the snapshot belongs to.
    pub surface_id: String,
    /// Delivery revision.
    pub rev: i64,
    /// Raw ANSI rows.
    pub rows: Vec<String>,
    /// Column count.
    pub cols: i64,
    /// Row count as the relay reports it. camelCase on the wire.
    #[serde(rename = "rowsCount")]
    pub rows_count: i64,
    /// Cursor position.
    pub cursor: CursorPos,
}

impl ScreenFull {
    /// Builds a full frame from a screen snapshot.
    pub fn from_screen(surface_id: impl Into<String>, screen: &Screen) -> Self {
        Self {
            surface_id: surface_id.into(),
            rev: screen.rev,
            rows: screen.rows.clone(),
            cols: screen.cols,
            rows_count: i64::try_from(screen.rows.len()).unwrap_or(i64::MAX),
            cursor: screen.cursor,
        }
    }

    /// Checks the frame's geometry and turns it into a [`Screen`].
    ///
    /// The relay always sends `rowsCount` equal to the number of rows. When the two differ,
    /// the rows are kept as sent; the surface store decides how to size the grid, as the
    /// iOS `SurfaceStore` does.
    ///
    /// # Errors
    ///
    /// Returns [`ScreenFrameError`] for a negative column count, a row count outside
    /// `0..=MAX_ROWS`, or more than [`crate::diff::MAX_ROWS`] rows.
    pub fn into_screen(self) -> Result<Screen, ScreenFrameError> {
        if self.cols < 0 {
            return Err(ScreenFrameError::NegativeCols(self.cols));
        }
        let in_range = usize::try_from(self.rows_count).is_ok_and(|n| n <= MAX_ROWS);
        if !in_range {
            return Err(ScreenFrameError::RowCount(self.rows_count));
        }
        if self.rows.len() > MAX_ROWS {
            return Err(ScreenFrameError::TooManyRows(self.rows.len()));
        }
        Ok(Screen {
            rev: self.rev,
            rows: self.rows,
            cols: self.cols,
            cursor: self.cursor,
        })
    }
}

/// Why [`ScreenFull::into_screen`] rejected a frame.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ScreenFrameError {
    /// `cols` was negative.
    #[error("column count {0} is negative")]
    NegativeCols(i64),
    /// `rowsCount` was negative or above [`MAX_ROWS`].
    #[error("row count {0} is outside 0..={MAX_ROWS}")]
    RowCount(i64),
    /// The frame carried more than [`MAX_ROWS`] rows.
    #[error("frame carries {0} rows, more than {MAX_ROWS}")]
    TooManyRows(usize),
}

/// Incremental row changes for one surface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenDiff {
    /// Surface the diff applies to.
    pub surface_id: String,
    /// Revision after applying the ops.
    pub rev: i64,
    /// Ops to apply in order.
    pub ops: Vec<DiffOp>,
}

/// The relay's checksum of a surface's current screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenChecksum {
    /// Surface the checksum covers.
    pub surface_id: String,
    /// Revision the checksum was computed at.
    pub rev: i64,
    /// 16 hex characters; see [`crate::hasher::hash`].
    pub hash: String,
}

/// A cmux or relay event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventFrame {
    /// Event category.
    pub category: EventCategory,
    /// Event name, such as `notification.created` or `cmux.reset`.
    pub name: String,
    /// Event payload; shape depends on the event.
    pub payload: Value,
}

/// A ping or pong frame. The current relay never sends these; they are kept for parity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PingFrame {
    /// Sender timestamp.
    pub ts: i64,
}

/// A server-pushed frame, discriminated by its `type` field.
///
/// A frame with an unknown or missing `type` fails to decode. RPC responses are not push
/// frames: they carry an `id` and no `type`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum PushFrame {
    /// `screen.full`.
    #[serde(rename = "screen.full")]
    ScreenFull(ScreenFull),
    /// `screen.diff`.
    #[serde(rename = "screen.diff")]
    ScreenDiff(ScreenDiff),
    /// `screen.checksum`.
    #[serde(rename = "screen.checksum")]
    ScreenChecksum(ScreenChecksum),
    /// `event`.
    #[serde(rename = "event")]
    Event(EventFrame),
    /// `ping`.
    #[serde(rename = "ping")]
    Ping(PingFrame),
    /// `pong`.
    #[serde(rename = "pong")]
    Pong(PingFrame),
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decodes_screen_full() {
        let frame: PushFrame = serde_json::from_str(
            r#"{"type":"screen.full","surface_id":"s1","rev":3,"rows":["a","b"],"cols":80,"rowsCount":2,"cursor":{"x":1,"y":0}}"#,
        )
        .unwrap();
        let PushFrame::ScreenFull(full) = frame else {
            panic!("expected screen.full")
        };
        assert_eq!(full.surface_id, "s1");
        assert_eq!(full.rev, 3);
        assert_eq!(full.rows, ["a", "b"]);
        assert_eq!(full.cols, 80);
        assert_eq!(full.rows_count, 2);
        assert_eq!(full.cursor, CursorPos::new(1, 0));
    }

    #[test]
    fn decodes_screen_diff() {
        let frame: PushFrame = serde_json::from_str(
            r#"{"type":"screen.diff","surface_id":"s1","rev":4,"ops":[{"op":"row","y":0,"text":"x"},{"op":"clear"}]}"#,
        )
        .unwrap();
        let PushFrame::ScreenDiff(diff) = frame else {
            panic!("expected screen.diff")
        };
        assert_eq!(
            diff.ops,
            [
                DiffOp::Row {
                    y: 0,
                    text: "x".into()
                },
                DiffOp::Clear
            ]
        );
    }

    #[test]
    fn decodes_screen_checksum() {
        let frame: PushFrame = serde_json::from_str(
            r#"{"type":"screen.checksum","surface_id":"s1","rev":5,"hash":"0123456789abcdef"}"#,
        )
        .unwrap();
        assert_eq!(
            frame,
            PushFrame::ScreenChecksum(ScreenChecksum {
                surface_id: "s1".into(),
                rev: 5,
                hash: "0123456789abcdef".into()
            })
        );
    }

    #[test]
    fn decodes_events_including_agent_hook_and_unknown_categories() {
        for (raw, category) in [
            ("notification", EventCategory::Notification),
            ("agent", EventCategory::Agent),
            ("hook", EventCategory::Hook),
            ("brand_new", EventCategory::Unknown),
        ] {
            let text = format!(
                r#"{{"type":"event","category":"{raw}","name":"x.y","payload":{{"k":1}}}}"#
            );
            let PushFrame::Event(event) = serde_json::from_str(&text).unwrap() else {
                panic!("expected event")
            };
            assert_eq!(event.category, category);
            assert_eq!(event.name, "x.y");
            assert_eq!(event.payload, json!({"k": 1}));
        }
    }

    #[test]
    fn decodes_ping() {
        let frame: PushFrame = serde_json::from_str(r#"{"type":"ping","ts":42}"#).unwrap();
        assert_eq!(frame, PushFrame::Ping(PingFrame { ts: 42 }));
    }

    #[test]
    fn rejects_unknown_or_missing_type() {
        assert!(serde_json::from_str::<PushFrame>(r#"{"type":"screen.scroll"}"#).is_err());
        assert!(serde_json::from_str::<PushFrame>(r#"{"surface_id":"s1"}"#).is_err());
    }

    #[test]
    fn rpc_response_is_not_a_push_frame() {
        assert!(serde_json::from_str::<PushFrame>(r#"{"id":"1","ok":true,"result":{}}"#).is_err());
    }

    #[test]
    fn hello_uses_camel_case_keys_and_round_trips() {
        let hello = HelloFrame {
            device_id: "d".into(),
            app_version: "0.1.0".into(),
            protocol_version: 1,
        };
        let value = serde_json::to_value(&hello).unwrap();
        assert_eq!(
            value,
            json!({"deviceId":"d","appVersion":"0.1.0","protocolVersion":1})
        );
        assert_eq!(serde_json::from_value::<HelloFrame>(value).unwrap(), hello);
    }

    #[test]
    fn screen_full_from_screen_counts_rows() {
        let screen = Screen {
            rev: 9,
            rows: vec!["a".into(), "b".into()],
            cols: 2,
            cursor: CursorPos::HIDDEN,
        };
        let full = ScreenFull::from_screen("s", &screen);
        assert_eq!(full.rows_count, 2);
        assert_eq!(full.into_screen(), Ok(screen));
    }

    #[test]
    fn into_screen_rejects_impossible_geometry() {
        let frame = |cols: i64, rows_count: i64, rows: usize| ScreenFull {
            surface_id: "s".into(),
            rev: 1,
            rows: vec![String::new(); rows],
            cols,
            rows_count,
            cursor: CursorPos::new(0, 0),
        };
        let max = i64::try_from(MAX_ROWS).unwrap();
        assert_eq!(
            frame(-5, 2, 2).into_screen(),
            Err(ScreenFrameError::NegativeCols(-5))
        );
        assert_eq!(
            frame(80, -1, 2).into_screen(),
            Err(ScreenFrameError::RowCount(-1))
        );
        assert_eq!(
            frame(80, max + 1, 2).into_screen(),
            Err(ScreenFrameError::RowCount(max + 1))
        );
        assert_eq!(
            frame(80, 2, MAX_ROWS + 1).into_screen(),
            Err(ScreenFrameError::TooManyRows(MAX_ROWS + 1))
        );
        // A count that differs from the rows sent is left to the surface store, which pads
        // the grid the way the iOS `SurfaceStore` does.
        let padded = frame(80, 40, 2).into_screen().unwrap();
        assert_eq!(padded.rows.len(), 2);
        assert_eq!(padded.cols, 80);
    }

    #[test]
    fn screen_full_encodes_mixed_case_keys() {
        let screen = Screen {
            rev: 1,
            rows: vec![],
            cols: 1,
            cursor: CursorPos::new(0, 0),
        };
        let value =
            serde_json::to_value(PushFrame::ScreenFull(ScreenFull::from_screen("s", &screen)))
                .unwrap();
        let object = value.as_object().unwrap();
        assert_eq!(object["type"], "screen.full");
        assert!(object.contains_key("surface_id"));
        assert!(object.contains_key("rowsCount"));
    }

    #[test]
    fn diff_encoding_has_no_cols_or_rows_count() {
        let diff = ScreenDiff {
            surface_id: "s".into(),
            rev: 1,
            ops: vec![DiffOp::Clear],
        };
        let text = serde_json::to_string(&PushFrame::ScreenDiff(diff)).unwrap();
        assert!(!text.contains("cols"));
        assert!(!text.contains("rowsCount"));
    }

    #[test]
    fn push_frames_round_trip() {
        let screen = Screen {
            rev: 3,
            rows: vec!["row \u{1b}[31mred\u{1b}[0m".into(), String::new()],
            cols: 40,
            cursor: CursorPos::new(2, 1),
        };
        let frames = [
            PushFrame::ScreenFull(ScreenFull::from_screen("s", &screen)),
            PushFrame::ScreenDiff(ScreenDiff {
                surface_id: "s".into(),
                rev: 4,
                ops: vec![
                    DiffOp::Row {
                        y: 1,
                        text: "hello".into(),
                    },
                    DiffOp::Cursor { x: 0, y: 1 },
                    DiffOp::Clear,
                ],
            }),
            PushFrame::ScreenChecksum(ScreenChecksum {
                surface_id: "s".into(),
                rev: 1,
                hash: "h".into(),
            }),
            PushFrame::Event(EventFrame {
                category: EventCategory::System,
                name: "cmux.reset".into(),
                payload: json!(null),
            }),
            PushFrame::Event(EventFrame {
                category: EventCategory::Agent,
                name: "claude.needs_input".into(),
                payload: json!({"status": "needs input", "nested": {"n": [1, 2.5, null]}}),
            }),
            PushFrame::Ping(PingFrame { ts: 7 }),
            PushFrame::Pong(PingFrame { ts: 1 }),
        ];
        for frame in frames {
            let text = serde_json::to_string(&frame).unwrap();
            assert_eq!(serde_json::from_str::<PushFrame>(&text).unwrap(), frame);
        }
    }

    #[test]
    fn screen_diff_frame_encodes_type_surface_and_ops() {
        // Port of the Swift `pushFrameEncodeRoundTrip` wire assertions.
        let frame = PushFrame::ScreenDiff(ScreenDiff {
            surface_id: "s1".into(),
            rev: 7,
            ops: vec![
                DiffOp::Row {
                    y: 1,
                    text: "hello".into(),
                },
                DiffOp::Cursor { x: 0, y: 1 },
            ],
        });
        assert_eq!(
            serde_json::to_value(&frame).unwrap(),
            json!({
                "type": "screen.diff", "surface_id": "s1", "rev": 7,
                "ops": [
                    {"op": "row", "y": 1, "text": "hello"},
                    {"op": "cursor", "x": 0, "y": 1},
                ],
            })
        );
    }

    #[test]
    fn screen_full_from_screen_carries_geometry_and_styled_rows() {
        // Port of the Swift `screenFullFromSnapshotCarriesGeometryAndStyledRows`. The values
        // are chosen so that no two numbers coincide (12 columns, 2 rows, rev 9, cursor
        // (5, 0)); equal values would hide a field mix-up.
        let styled = "\u{1b}[38;2;234;234;234;48;2;40;50;40mgreen\u{1b}[0m";
        let screen = Screen {
            rev: 9,
            rows: vec![styled.to_owned(), String::new()],
            cols: 12,
            cursor: CursorPos::new(5, 0),
        };

        let full = ScreenFull::from_screen("surface", &screen);

        assert_eq!(full.surface_id, "surface");
        assert_eq!(full.rev, 9);
        assert_eq!(full.rows, [styled, ""]);
        assert_eq!(full.cols, 12);
        assert_eq!(full.rows_count, 2);
        assert_eq!(full.cursor, CursorPos::new(5, 0));

        let value = serde_json::to_value(PushFrame::ScreenFull(full.clone())).unwrap();
        assert_eq!(value["cols"], 12);
        assert_eq!(value["rowsCount"], 2);
        assert_eq!(value["rev"], 9);
        assert_eq!(value["cursor"], json!({"x": 5, "y": 0}));
        assert_eq!(full.into_screen(), Ok(screen));
    }

    #[test]
    fn into_screen_accepts_the_geometry_limits() {
        let frame = |cols: i64, rows_count: i64, rows: usize| ScreenFull {
            surface_id: "s".into(),
            rev: 1,
            rows: vec![String::new(); rows],
            cols,
            rows_count,
            cursor: CursorPos::HIDDEN,
        };
        let max = i64::try_from(MAX_ROWS).unwrap();
        // An empty screen, and a screen at exactly the row limit, are valid.
        assert_eq!(frame(0, 0, 0).into_screen().unwrap().cols, 0);
        assert_eq!(
            frame(80, max, MAX_ROWS).into_screen().unwrap().rows.len(),
            MAX_ROWS
        );
        // The relay-reported count alone can be at the limit while few rows arrive.
        assert!(frame(80, max, 1).into_screen().is_ok());
        assert_eq!(
            frame(80, max + 1, MAX_ROWS).into_screen(),
            Err(ScreenFrameError::RowCount(max + 1))
        );
        assert_eq!(
            frame(80, max, MAX_ROWS + 1).into_screen(),
            Err(ScreenFrameError::TooManyRows(MAX_ROWS + 1))
        );
    }
}
