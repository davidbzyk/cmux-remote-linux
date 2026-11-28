//! Relay connection and state for cmux Remote.
//!
//! This crate will pair with `cmux-relay`, hold the WebSocket session, reconnect with
//! backoff, and keep the workspace, surface, notification, and host-status stores the UI
//! reads. It is a port of the iOS app's `Network/` and `Stores/` logic (milestone M2; see
//! `docs/porting-map.md`).
