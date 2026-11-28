//! Error types for decoding the relay contract.

use crate::rpc::RpcError;

/// Structured validation failures from remote-file contract decoding.
///
/// Ported from `RemoteProtocolError` in `SharedKit/RemoteCapabilities.swift`. The field
/// names carried by [`RemoteProtocolError::MissingField`] and
/// [`RemoteProtocolError::InvalidField`] are the snake_case wire keys.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RemoteProtocolError {
    /// A required wire field was absent.
    #[error("missing field `{0}`")]
    MissingField(String),
    /// A field was present but had an invalid value or type.
    #[error("invalid field `{0}`")]
    InvalidField(String),
    /// An offset was below zero.
    #[error("offset must not be negative")]
    NegativeOffset,
    /// A chunk exceeded the contract's raw-byte limit.
    #[error("chunk exceeds {max_bytes} bytes")]
    ChunkTooLarge {
        /// The contract's raw-byte limit.
        max_bytes: usize,
    },
    /// A base64 field was not canonical padded base64.
    #[error("data is not canonical base64")]
    InvalidBase64,
    /// A thumbnail dimension was outside the supported range.
    #[error("thumbnail dimension out of range")]
    InvalidThumbnailDimension,
    /// The payload was not a JSON object. (Swift reports this as a generic decoding error.)
    #[error("payload is not a JSON object")]
    NotAnObject,
}

/// Any failure turning a relay response into a typed value.
#[derive(Debug, thiserror::Error)]
pub enum ProtoError {
    /// The relay answered with an error envelope.
    #[error("relay error: {0}")]
    Rpc(RpcError),
    /// The response said `ok: false` but carried no error object.
    #[error("relay reported failure without an error object")]
    NotOk,
    /// The payload failed contract validation.
    #[error("contract violation: {0}")]
    Contract(#[from] RemoteProtocolError),
    /// The payload did not match the expected JSON shape.
    #[error("unexpected JSON shape: {0}")]
    Json(#[from] serde_json::Error),
}
