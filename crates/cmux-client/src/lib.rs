//! Relay connection, pairing, session, and state stores for cmux Remote.
//!
//! The Rust port of the iOS app's `Network/`, `Storage/` and `Stores/` layers. Nothing in
//! here draws: the egui app reads [`stores`] snapshots and calls their async methods on the
//! tokio runtime that [`app::AppController`] is given.

#![forbid(unsafe_code)]

pub mod app;
pub mod auth;
pub mod config;
pub mod credentials;
pub mod decoding;
pub mod demo;
pub mod dispatch;
pub mod endpoint;
pub mod http;
pub mod retrier;
pub mod rpc;
pub mod session;
pub mod stores;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
mod util;
pub mod ws;

#[cfg(test)]
mod fake_relay_tests;
#[cfg(test)]
mod test_support;

pub use util::{BoxFuture, CancelToken, ChangeNotifier};
