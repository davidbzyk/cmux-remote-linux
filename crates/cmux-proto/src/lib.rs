//! Wire contract for the cmux Remote relay.
//!
//! `cmux-relay` runs on the Mac next to cmux and speaks plain HTTP plus a WebSocket at
//! `/v1/ws`. This crate holds every type that crosses that boundary, ported from the iOS
//! app's `SharedKit` module so the Linux client and the relay agree byte for byte:
//!
//! - [`rpc`]: the request/response envelope (cmux's own format, not JSON-RPC 2.0).
//! - [`inbound`]: one classifier for every message the relay sends.
//! - [`wire`]: the hello frame and the server-pushed frames (`screen.full`, `screen.diff`,
//!   `screen.checksum`, `event`).
//! - [`screen`], [`diff`], [`hasher`]: the terminal screen model, row diffs, and the
//!   checksum used to detect drift.
//! - [`keys`]: the key-name vocabulary for `surface.send_key`.
//! - [`models`], [`inbox`], [`tally`]: workspace/surface models and notification inbox rules.
//! - [`lenient`]: readers for loosely typed payloads passed through from cmux hooks.
//! - [`remote`], [`upload`], [`artifact`]: capability negotiation, chunked uploads, and
//!   terminal artifacts.
//! - [`history`]: terminal scrollback, from Dave's relay fork (`surface.read_history`).
//!
//! Wire keys are snake_case unless a type documents otherwise. The relay's exact behavior is
//! described in `docs/protocol.md`.

pub mod artifact;
pub mod diff;
pub mod error;
pub mod hasher;
pub mod history;
pub mod inbound;
pub mod inbox;
pub mod keys;
pub mod lenient;
pub mod models;
pub mod remote;
pub mod rpc;
pub mod screen;
pub mod tally;
pub mod upload;
pub mod wire;

mod redact;
mod validate;

pub use diff::DiffOp;
pub use error::{ProtoError, RemoteProtocolError};
pub use inbound::Inbound;
pub use keys::{Key, KeyModifier};
pub use models::{EventCategory, NotificationRecord, Surface, Workspace};
pub use rpc::{RemoteCall, RpcError, RpcRequest, RpcResponse, WireDecode};
pub use screen::{CursorPos, Screen};
pub use serde_json::Value as JsonValue;
pub use wire::{
    EventFrame, HelloFrame, PushFrame, ScreenChecksum, ScreenDiff, ScreenFrameError, ScreenFull,
};

/// The WebSocket path the relay upgrades.
pub const WS_PATH: &str = "/v1/ws";

/// The subprotocol a client offers first on the WebSocket upgrade.
pub const WS_SUBPROTOCOL: &str = "cmuxremote.v1";

/// The protocol version a client sends in its [`HelloFrame`].
pub const PROTOCOL_VERSION: i64 = 1;

/// The relay's default TCP port.
pub const DEFAULT_PORT: u16 = 4399;

/// The largest inbound WebSocket message the client accepts: 8 MiB.
///
/// The biggest response the contract allows is a terminal-artifact thumbnail of
/// [`artifact::TerminalArtifactLimits::MAX_THUMBNAIL_BYTES`] (4 MiB), which is about 5.3 MiB
/// (5.6 MB) once base64-encoded. Relay 1.1.4 cannot send any message over its 2 MiB outbound
/// queue (it closes the connection instead), so from that relay nothing over 2 MiB arrives.
pub const MAX_INBOUND_MESSAGE_BYTES: usize = 8 * 1024 * 1024;

#[cfg(test)]
mod tests {
    use super::*;
    use artifact::TerminalArtifactLimits;

    #[test]
    fn inbound_cap_admits_the_largest_legal_response() {
        let base64_len = |raw: usize| raw.div_ceil(3) * 4;
        let envelope_slack = 64 * 1024;
        let largest = base64_len(TerminalArtifactLimits::MAX_THUMBNAIL_BYTES)
            .max(base64_len(TerminalArtifactLimits::FETCH_CHUNK_BYTES));
        assert!(MAX_INBOUND_MESSAGE_BYTES >= largest + envelope_slack);
    }
}
