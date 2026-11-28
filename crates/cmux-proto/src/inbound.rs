//! One entry point for every text message the relay sends.
//!
//! The iOS `RPCClient.handleIncoming` tries an RPC response, then a push frame, and silently
//! drops anything else. That loses two things the Linux client needs: a response whose error
//! object is malformed still names the request it answers, and a malformed `screen.*` frame
//! means the client's screen may now be stale. [`decode`] keeps both.
//!
//! The relay never puts `type` on a response or `id` on a push frame (`docs/protocol.md`), so
//! a message with a string `type` is treated as a push frame and any other message with a
//! string `id` as a response.

use std::fmt;

use serde::Deserialize;
use serde_json::Value;

use crate::rpc::RpcResponse;
use crate::wire::PushFrame;

/// The push-frame types whose loss leaves the client's screen stale.
const SCREEN_FRAME_TYPES: [&str; 3] = ["screen.full", "screen.diff", "screen.checksum"];

/// What an inbound text message turned out to be.
#[derive(Clone, PartialEq)]
pub enum Inbound {
    /// A well-formed RPC response.
    Response(RpcResponse),
    /// A message with a string `id` that does not decode as a response, for example because
    /// its `error` object lacks a `code`. The pending request should fail instead of
    /// waiting for its timeout.
    MalformedResponse {
        /// The request id the message names.
        id: String,
        /// Why decoding failed. Never contains payload text.
        reason: String,
    },
    /// A well-formed push frame.
    Push(PushFrame),
    /// A `screen.full`, `screen.diff`, or `screen.checksum` frame that failed to decode. The
    /// client should ask the relay for a fresh `screen.full` for the surface.
    MalformedScreen {
        /// The frame's `type`.
        frame_type: String,
        /// The frame's `surface_id`, when it is a string.
        surface_id: Option<String>,
        /// Why decoding failed. Never contains row text.
        reason: String,
    },
    /// A frame with a `type` this client does not know, or a known non-screen type that
    /// failed to decode. Safe to ignore.
    Unknown {
        /// The frame's `type`.
        frame_type: String,
    },
    /// Not a JSON object, or an object with neither a string `type` nor a string `id`.
    Invalid,
}

impl fmt::Debug for Inbound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Inbound::Response(response) => f.debug_tuple("Response").field(response).finish(),
            Inbound::MalformedResponse { id, reason } => f
                .debug_struct("MalformedResponse")
                .field("id", id)
                .field("reason", reason)
                .finish(),
            Inbound::Push(frame) => f.debug_tuple("Push").field(frame).finish(),
            Inbound::MalformedScreen {
                frame_type,
                surface_id,
                reason,
            } => f
                .debug_struct("MalformedScreen")
                .field("frame_type", frame_type)
                .field("surface_id", surface_id)
                .field("reason", reason)
                .finish(),
            Inbound::Unknown { frame_type } => f
                .debug_struct("Unknown")
                .field("frame_type", frame_type)
                .finish(),
            Inbound::Invalid => f.write_str("Invalid"),
        }
    }
}

/// Classifies one inbound text message.
pub fn decode(text: &str) -> Inbound {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return Inbound::Invalid;
    };
    let Some(object) = value.as_object() else {
        return Inbound::Invalid;
    };
    if let Some(frame_type) = object.get("type").and_then(Value::as_str) {
        let frame_type = frame_type.to_owned();
        let surface_id = object
            .get("surface_id")
            .and_then(Value::as_str)
            .map(str::to_owned);
        return match PushFrame::deserialize(value) {
            Ok(frame) => Inbound::Push(frame),
            Err(error) if SCREEN_FRAME_TYPES.contains(&frame_type.as_str()) => {
                Inbound::MalformedScreen {
                    frame_type,
                    surface_id,
                    reason: redacted_reason(&error),
                }
            }
            Err(_) => Inbound::Unknown { frame_type },
        };
    }
    if let Some(id) = object.get("id").and_then(Value::as_str) {
        let id = id.to_owned();
        return match RpcResponse::deserialize(value) {
            Ok(response) => Inbound::Response(response),
            Err(error) => Inbound::MalformedResponse {
                id,
                reason: redacted_reason(&error),
            },
        };
    }
    Inbound::Invalid
}

/// serde_json errors can quote the offending value; keep only the category and position.
fn redacted_reason(error: &serde_json::Error) -> String {
    format!(
        "{:?} error at line {} column {}",
        error.classify(),
        error.line(),
        error.column()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::ScreenChecksum;

    #[test]
    fn decodes_responses() {
        let Inbound::Response(response) = decode(r#"{"id":"7","ok":true,"result":{}}"#) else {
            panic!("expected a response")
        };
        assert_eq!(response.id, "7");
        assert!(response.is_ok());
    }

    #[test]
    fn keeps_the_id_of_a_response_with_a_malformed_error() {
        let inbound = decode(r#"{"id":"9","ok":false,"error":{"message":"no code"}}"#);
        let Inbound::MalformedResponse { id, .. } = inbound else {
            panic!("expected a malformed response, got {inbound:?}")
        };
        assert_eq!(id, "9");

        let inbound = decode(r#"{"id":"10","error":"just a string"}"#);
        assert!(matches!(inbound, Inbound::MalformedResponse { id, .. } if id == "10"));
    }

    #[test]
    fn decodes_push_frames() {
        let inbound = decode(r#"{"type":"screen.checksum","surface_id":"s","rev":1,"hash":"h"}"#);
        assert_eq!(
            inbound,
            Inbound::Push(PushFrame::ScreenChecksum(ScreenChecksum {
                surface_id: "s".into(),
                rev: 1,
                hash: "h".into(),
            }))
        );
    }

    #[test]
    fn malformed_screen_frames_keep_their_surface() {
        for text in [
            r#"{"type":"screen.full","surface_id":"s1","rev":1,"rows":"oops","cols":1,"rowsCount":1,"cursor":{"x":0,"y":0}}"#,
            r#"{"type":"screen.diff","surface_id":"s1","rev":1,"ops":[{"op":"teleport"}]}"#,
            r#"{"type":"screen.checksum","surface_id":"s1","rev":1}"#,
        ] {
            let inbound = decode(text);
            let Inbound::MalformedScreen {
                surface_id,
                frame_type,
                ..
            } = inbound
            else {
                panic!("expected a malformed screen frame, got {inbound:?}")
            };
            assert_eq!(surface_id.as_deref(), Some("s1"));
            assert!(frame_type.starts_with("screen."));
        }
    }

    #[test]
    fn malformed_screen_reason_never_quotes_row_text() {
        let inbound = decode(
            r#"{"type":"screen.full","surface_id":"s1","rev":1,"rows":[1],"cols":"secret-row-text","rowsCount":1,"cursor":{"x":0,"y":0}}"#,
        );
        let Inbound::MalformedScreen { reason, .. } = inbound else {
            panic!("expected a malformed screen frame")
        };
        assert!(!reason.contains("secret-row-text"));
    }

    #[test]
    fn unknown_types_are_not_screen_errors() {
        assert_eq!(
            decode(r#"{"type":"screen.scroll","surface_id":"s1"}"#),
            Inbound::Unknown {
                frame_type: "screen.scroll".into()
            }
        );
        assert_eq!(
            decode(r#"{"type":"event","category":"system"}"#),
            Inbound::Unknown {
                frame_type: "event".into()
            }
        );
    }

    #[test]
    fn rejects_non_objects_and_untyped_messages() {
        assert_eq!(decode("not json"), Inbound::Invalid);
        assert_eq!(decode("[1,2]"), Inbound::Invalid);
        assert_eq!(decode(r#"{"id":7,"result":{}}"#), Inbound::Invalid);
        assert_eq!(decode(r#"{"surface_id":"s1"}"#), Inbound::Invalid);
    }

    #[test]
    fn debug_output_redacts_rows() {
        let inbound = decode(
            r#"{"type":"screen.full","surface_id":"s","rev":1,"rows":["top-secret"],"cols":10,"rowsCount":1,"cursor":{"x":0,"y":0}}"#,
        );
        assert!(!format!("{inbound:?}").contains("top-secret"));
    }
}
