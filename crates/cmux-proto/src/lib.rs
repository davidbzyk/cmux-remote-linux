//! Wire contract for the cmux Remote relay.
//!
//! `cmux-relay` runs on the Mac next to cmux and speaks plain HTTP plus a WebSocket at
//! `/v1/ws`. This crate holds every type that crosses that boundary, ported from the iOS
//! app's `SharedKit` module so the Linux client and the relay agree byte for byte:
//!
//! - [`rpc`]: the request/response envelope (cmux's own format, not JSON-RPC 2.0).
//! - [`wire`]: the hello frame and the server-pushed frames (`screen.full`, `screen.diff`,
//!   `screen.checksum`, `event`).
//! - [`screen`], [`diff`], [`hasher`]: the terminal screen model, row diffs, and the
//!   checksum used to detect drift.
//! - [`keys`]: the key-name vocabulary for `surface.send_key`.
//! - [`models`], [`inbox`], [`tally`]: workspace/surface models and notification inbox rules.
//! - [`remote`], [`upload`], [`artifact`]: capability negotiation, chunked uploads, and
//!   terminal artifacts.
//!
//! Wire keys are snake_case unless a type documents otherwise. The relay's exact behavior is
//! described in `docs/protocol.md`.

pub mod artifact;
pub mod diff;
pub mod error;
pub mod hasher;
pub mod inbox;
pub mod keys;
pub mod models;
pub mod remote;
pub mod rpc;
pub mod screen;
pub mod tally;
pub mod upload;
pub mod wire;

mod validate;

pub use diff::DiffOp;
pub use error::{ProtoError, RemoteProtocolError};
pub use keys::{Key, KeyModifier};
pub use models::{EventCategory, NotificationRecord, Surface, Workspace};
pub use rpc::{RpcError, RpcRequest, RpcResponse, WireDecode};
pub use screen::{CursorPos, Screen};
pub use serde_json::Value as JsonValue;
pub use wire::{EventFrame, HelloFrame, PushFrame, ScreenChecksum, ScreenDiff, ScreenFull};

/// The WebSocket path the relay upgrades.
pub const WS_PATH: &str = "/v1/ws";

/// The subprotocol a client offers first on the WebSocket upgrade.
pub const WS_SUBPROTOCOL: &str = "cmuxremote.v1";

/// The protocol version a client sends in its [`HelloFrame`].
pub const PROTOCOL_VERSION: i64 = 1;

/// The relay's default TCP port.
pub const DEFAULT_PORT: u16 = 4399;
