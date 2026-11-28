//! The request/response envelope carried over the WebSocket.
//!
//! This is cmux's v2 envelope, not JSON-RPC 2.0: requests are
//! `{"id":"<string>","method":"…","params":<json>}` and responses are
//! `{"id":"…","ok":true,"result":…}` or `{"id":"…","ok":false,"error":{…}}`. The relay sends
//! no reply at all to a request it cannot decode, so `id` must be a string and `params` must
//! always be present. Ported from `SharedKit/JSONRPC.swift` and the `RPCRequest` /
//! `RPCResponse` extensions in `SharedKit/RemoteCapabilities.swift`.

use std::fmt;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::ProtoError;

/// A request sent to the relay.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcRequest {
    /// Correlation identifier, echoed by the response. Must be a string on the wire.
    pub id: String,
    /// Method name, such as `workspace.list`.
    pub method: String,
    /// Method parameters. Always serialized; use `{}` when a method takes none.
    pub params: Value,
}

impl RpcRequest {
    /// Creates a request with raw JSON parameters.
    pub fn new(id: impl Into<String>, method: impl Into<String>, params: Value) -> Self {
        Self {
            id: id.into(),
            method: method.into(),
            params,
        }
    }

    /// Creates a request whose parameters are a typed payload serialized with snake_case keys.
    ///
    /// # Errors
    ///
    /// Returns a serialization error when the payload cannot be represented as JSON.
    pub fn with_payload<P: Serialize + ?Sized>(
        id: impl Into<String>,
        method: impl Into<String>,
        payload: &P,
    ) -> Result<Self, serde_json::Error> {
        Ok(Self::new(id, method, serde_json::to_value(payload)?))
    }
}

/// The error object in a failed response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    /// String error code, such as `method_not_found` or `rate_limited`.
    pub code: String,
    /// Human-readable message.
    pub message: String,
    /// Optional structured details, such as `{"field":"offset"}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for RpcError {}

/// A response from the relay.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcResponse {
    /// Correlation identifier of the request this answers.
    pub id: String,
    /// Optional on the wire: cmux omits `ok` on success and sends `false` on error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    /// Method result on success.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// Error details on failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

impl RpcResponse {
    /// Whether the response is a success: `ok` absent or true, and no error object.
    pub fn is_ok(&self) -> bool {
        self.ok.unwrap_or(true) && self.error.is_none()
    }

    /// Decodes a successful result into its typed payload, consuming the response.
    ///
    /// Mirrors Swift's `decodeResult`: an error object wins, then a missing result is an
    /// invalid `result` field, then the payload is decoded (with contract validation for the
    /// remote-file types). Unlike Swift, `ok: false` without an error object is a failure
    /// too, so this agrees with [`RpcResponse::is_ok`].
    ///
    /// # Errors
    ///
    /// Returns the relay's error, [`ProtoError::NotOk`], an
    /// [`crate::RemoteProtocolError::InvalidField`] for a missing result, or a
    /// decoding/validation error.
    pub fn decode_result<T: WireDecode>(self) -> Result<T, ProtoError> {
        if let Some(error) = self.error {
            return Err(ProtoError::Rpc(error));
        }
        if self.ok == Some(false) {
            return Err(ProtoError::NotOk);
        }
        let result = self
            .result
            .ok_or_else(|| crate::RemoteProtocolError::InvalidField("result".into()))?;
        T::from_wire(result)
    }
}

/// Types that can be decoded from a relay result payload.
///
/// Plain types decode with serde. Remote-file types that validate on decode (for example
/// [`crate::upload::ChunkUploadChunkRequest`]) report typed
/// [`crate::RemoteProtocolError`]s instead of generic JSON errors.
pub trait WireDecode: Sized {
    /// Decodes a result payload.
    ///
    /// # Errors
    ///
    /// Returns a decoding or validation error when the payload does not match.
    fn from_wire(value: Value) -> Result<Self, ProtoError>;
}

/// A request type tied to its method name and its result type.
///
/// Building a request from a `RemoteCall` value means the method string and the decoder can
/// never disagree. Implemented for the relay-owned capability, upload, and artifact methods.
pub trait RemoteCall: Serialize {
    /// The method this request is sent as.
    const METHOD: crate::remote::RemoteRpcMethod;
    /// The type the result decodes into.
    type Output: WireDecode;

    /// Builds the request envelope with the given id.
    ///
    /// # Errors
    ///
    /// Returns a serialization error when the payload cannot be represented as JSON.
    fn to_request(&self, id: impl Into<String>) -> Result<RpcRequest, serde_json::Error> {
        RpcRequest::with_payload(id, Self::METHOD.as_str(), self)
    }
}

/// Implements [`WireDecode`] through plain serde deserialization.
macro_rules! serde_wire_decode {
    ($($ty:ty),* $(,)?) => {
        $(
            impl $crate::rpc::WireDecode for $ty {
                fn from_wire(value: serde_json::Value) -> Result<Self, $crate::ProtoError> {
                    $crate::rpc::decode_plain(value)
                }
            }
        )*
    };
}
pub(crate) use serde_wire_decode;

/// Implements [`WireDecode`] through a type's `TryFrom<serde_json::Value>` validation.
macro_rules! validated_wire_decode {
    ($($ty:ty),* $(,)?) => {
        $(
            impl $crate::rpc::WireDecode for $ty {
                fn from_wire(value: serde_json::Value) -> Result<Self, $crate::ProtoError> {
                    Ok(<$ty>::try_from(value)?)
                }
            }
        )*
    };
}
pub(crate) use validated_wire_decode;

pub(crate) fn decode_plain<T: DeserializeOwned>(value: Value) -> Result<T, ProtoError> {
    Ok(serde_json::from_value(value)?)
}

serde_wire_decode!(Value);

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn request_encodes_with_id_method_params() {
        let req = RpcRequest::new("req-1", "workspace.list", json!({}));
        let text = serde_json::to_string(&req).unwrap();
        assert!(text.contains(r#""method":"workspace.list""#));
        assert!(text.contains(r#""id":"req-1""#));
        assert!(text.contains(r#""params":{}"#));
        let back: RpcRequest = serde_json::from_str(&text).unwrap();
        assert_eq!(back, req);
    }

    #[test]
    fn success_without_ok_field_is_ok() {
        let resp: RpcResponse =
            serde_json::from_str(r#"{"id":"r1","result":{"workspaces":[]}}"#).unwrap();
        assert_eq!(resp.id, "r1");
        assert_eq!(resp.ok, None);
        assert_eq!(resp.error, None);
        assert_eq!(resp.result, Some(json!({"workspaces": []})));
        assert!(resp.is_ok());
    }

    #[test]
    fn explicit_ok_true_is_ok() {
        let resp: RpcResponse =
            serde_json::from_str(r#"{"id":"r2","ok":true,"result":{"x":1}}"#).unwrap();
        assert_eq!(resp.ok, Some(true));
        assert!(resp.is_ok());
    }

    #[test]
    fn error_response_decodes_with_string_code() {
        let resp: RpcResponse = serde_json::from_str(
            r#"{"id":"r3","ok":false,"error":{"code":"method_not_found","message":"Unknown method"}}"#,
        )
        .unwrap();
        assert_eq!(resp.ok, Some(false));
        let error = resp.error.as_ref().unwrap();
        assert_eq!(error.code, "method_not_found");
        assert_eq!(error.message, "Unknown method");
        assert!(!resp.is_ok());
    }

    #[test]
    fn ok_false_without_error_is_not_ok() {
        let resp: RpcResponse = serde_json::from_str(r#"{"id":"r","ok":false}"#).unwrap();
        assert!(!resp.is_ok());
    }

    #[test]
    fn params_accept_arbitrary_shape() {
        let req: RpcRequest = serde_json::from_str(
            r#"{"id":"r4","method":"events.subscribe","params":{"categories":["notification"]}}"#,
        )
        .unwrap();
        assert_eq!(req.method, "events.subscribe");
        assert_eq!(req.params["categories"][0], "notification");
    }

    #[test]
    fn response_omits_absent_optionals() {
        let resp = RpcResponse {
            id: "x".into(),
            ok: Some(true),
            result: Some(json!({})),
            error: None,
        };
        assert_eq!(
            serde_json::to_string(&resp).unwrap(),
            r#"{"id":"x","ok":true,"result":{}}"#
        );
    }

    #[test]
    fn decode_result_prefers_error_then_requires_result() {
        let failed = RpcResponse {
            id: "e".into(),
            ok: Some(false),
            result: Some(json!({})),
            error: Some(RpcError {
                code: "boom".into(),
                message: "bad".into(),
                data: None,
            }),
        };
        assert!(
            matches!(failed.decode_result::<Value>(), Err(ProtoError::Rpc(e)) if e.code == "boom")
        );

        let empty = RpcResponse {
            id: "n".into(),
            ok: Some(true),
            result: None,
            error: None,
        };
        assert!(matches!(
            empty.decode_result::<Value>(),
            Err(ProtoError::Contract(crate::RemoteProtocolError::InvalidField(f))) if f == "result"
        ));
    }

    #[test]
    fn ok_false_without_error_object_is_not_a_result() {
        let resp: RpcResponse =
            serde_json::from_str(r#"{"id":"r9","ok":false,"result":{"x":1}}"#).unwrap();
        assert!(!resp.is_ok());
        assert!(matches!(
            resp.decode_result::<Value>(),
            Err(ProtoError::NotOk)
        ));
    }
}
