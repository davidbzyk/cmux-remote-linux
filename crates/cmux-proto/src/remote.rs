//! Capability negotiation, relay-owned method names, and remote-file error codes.
//!
//! Ported from `SharedKit/RemoteCapabilities.swift`.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Relay-owned RPC methods for capabilities, uploads, artifacts, and (from Dave's relay fork)
/// terminal history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RemoteRpcMethod {
    /// `host.capabilities`.
    HostCapabilities,
    /// `file.upload.begin`.
    UploadBegin,
    /// `file.upload.chunk`.
    UploadChunk,
    /// `file.upload.commit`.
    UploadCommit,
    /// `file.upload.cancel`.
    UploadCancel,
    /// `terminal.artifact.scan`.
    ArtifactScan,
    /// `terminal.artifact.stat`.
    ArtifactStat,
    /// `terminal.artifact.fetch`.
    ArtifactFetch,
    /// `terminal.artifact.thumbnail`.
    ArtifactThumbnail,
    /// `surface.read_history`, from Dave's relay fork: Swift keeps the name on
    /// `TerminalHistoryRequest.method`.
    TerminalHistory,
}

impl RemoteRpcMethod {
    /// The wire method name.
    pub fn as_str(self) -> &'static str {
        match self {
            RemoteRpcMethod::HostCapabilities => "host.capabilities",
            RemoteRpcMethod::UploadBegin => "file.upload.begin",
            RemoteRpcMethod::UploadChunk => "file.upload.chunk",
            RemoteRpcMethod::UploadCommit => "file.upload.commit",
            RemoteRpcMethod::UploadCancel => "file.upload.cancel",
            RemoteRpcMethod::ArtifactScan => "terminal.artifact.scan",
            RemoteRpcMethod::ArtifactStat => "terminal.artifact.stat",
            RemoteRpcMethod::ArtifactFetch => "terminal.artifact.fetch",
            RemoteRpcMethod::ArtifactThumbnail => "terminal.artifact.thumbnail",
            RemoteRpcMethod::TerminalHistory => "surface.read_history",
        }
    }
}

impl fmt::Display for RemoteRpcMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Capability string for chunked uploads (v2).
pub const CAPABILITY_CHUNK_UPLOAD_V2: &str = "file.upload.v2";

/// Capability string for terminal artifacts (v1).
pub const CAPABILITY_TERMINAL_ARTIFACTS_V1: &str = "terminal.artifact.v1";

/// Capability string for `surface.read_history` scrollback reads (v1), from Dave's relay fork.
pub const CAPABILITY_TERMINAL_HISTORY_V1: &str = "terminal.history.v1";

/// Parameters for `host.capabilities`: an empty object.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostCapabilitiesRequest {}

/// Result of `host.capabilities`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostCapabilitiesResult {
    /// Capability strings the relay supports.
    pub capabilities: Vec<String>,
}

impl HostCapabilitiesResult {
    /// Whether the relay supports chunked uploads.
    pub fn supports_chunk_upload_v2(&self) -> bool {
        self.capabilities
            .iter()
            .any(|c| c == CAPABILITY_CHUNK_UPLOAD_V2)
    }

    /// Whether the relay supports terminal artifacts.
    pub fn supports_terminal_artifacts_v1(&self) -> bool {
        self.capabilities
            .iter()
            .any(|c| c == CAPABILITY_TERMINAL_ARTIFACTS_V1)
    }

    /// Whether the relay serves `surface.read_history`.
    pub fn supports_terminal_history_v1(&self) -> bool {
        self.capabilities
            .iter()
            .any(|c| c == CAPABILITY_TERMINAL_HISTORY_V1)
    }
}

/// Error codes the relay uses for remote-file methods. Unrecognized codes are kept verbatim
/// in [`RemoteErrorCode::Unknown`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RemoteErrorCode {
    /// `invalid_request`.
    InvalidRequest,
    /// `missing_field`.
    MissingField,
    /// `invalid_field`.
    InvalidField,
    /// `invalid_offset`.
    InvalidOffset,
    /// `chunk_too_large`.
    ChunkTooLarge,
    /// `size_limit_exceeded`.
    SizeLimitExceeded,
    /// `hash_mismatch`.
    HashMismatch,
    /// `forbidden`.
    Forbidden,
    /// `file_changed`.
    FileChanged,
    /// `not_found`.
    NotFound,
    /// `method_not_found`.
    MethodNotFound,
    /// `upload_conflict`.
    UploadConflict,
    /// `upload_not_found`.
    UploadNotFound,
    /// `invalid_base64`.
    InvalidBase64,
    /// `invalid_hash`.
    InvalidHash,
    /// `expired`.
    Expired,
    /// `unsupported_media`.
    UnsupportedMedia,
    /// Any other code.
    Unknown(String),
}

impl RemoteErrorCode {
    /// The wire string for this code.
    pub fn as_str(&self) -> &str {
        match self {
            RemoteErrorCode::InvalidRequest => "invalid_request",
            RemoteErrorCode::MissingField => "missing_field",
            RemoteErrorCode::InvalidField => "invalid_field",
            RemoteErrorCode::InvalidOffset => "invalid_offset",
            RemoteErrorCode::ChunkTooLarge => "chunk_too_large",
            RemoteErrorCode::SizeLimitExceeded => "size_limit_exceeded",
            RemoteErrorCode::HashMismatch => "hash_mismatch",
            RemoteErrorCode::Forbidden => "forbidden",
            RemoteErrorCode::FileChanged => "file_changed",
            RemoteErrorCode::NotFound => "not_found",
            RemoteErrorCode::MethodNotFound => "method_not_found",
            RemoteErrorCode::UploadConflict => "upload_conflict",
            RemoteErrorCode::UploadNotFound => "upload_not_found",
            RemoteErrorCode::InvalidBase64 => "invalid_base64",
            RemoteErrorCode::InvalidHash => "invalid_hash",
            RemoteErrorCode::Expired => "expired",
            RemoteErrorCode::UnsupportedMedia => "unsupported_media",
            RemoteErrorCode::Unknown(raw) => raw,
        }
    }

    /// Parses a wire code, keeping unknown codes verbatim.
    pub fn from_wire(raw: &str) -> Self {
        match raw {
            "invalid_request" => RemoteErrorCode::InvalidRequest,
            "missing_field" => RemoteErrorCode::MissingField,
            "invalid_field" => RemoteErrorCode::InvalidField,
            "invalid_offset" => RemoteErrorCode::InvalidOffset,
            "chunk_too_large" => RemoteErrorCode::ChunkTooLarge,
            "size_limit_exceeded" => RemoteErrorCode::SizeLimitExceeded,
            "hash_mismatch" => RemoteErrorCode::HashMismatch,
            "forbidden" => RemoteErrorCode::Forbidden,
            "file_changed" => RemoteErrorCode::FileChanged,
            "not_found" => RemoteErrorCode::NotFound,
            "method_not_found" => RemoteErrorCode::MethodNotFound,
            "upload_conflict" => RemoteErrorCode::UploadConflict,
            "upload_not_found" => RemoteErrorCode::UploadNotFound,
            "invalid_base64" => RemoteErrorCode::InvalidBase64,
            "invalid_hash" => RemoteErrorCode::InvalidHash,
            "expired" => RemoteErrorCode::Expired,
            "unsupported_media" => RemoteErrorCode::UnsupportedMedia,
            other => RemoteErrorCode::Unknown(other.to_owned()),
        }
    }
}

impl fmt::Display for RemoteErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for RemoteErrorCode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for RemoteErrorCode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Ok(RemoteErrorCode::from_wire(&raw))
    }
}

crate::rpc::serde_wire_decode!(HostCapabilitiesRequest, HostCapabilitiesResult);

/// Ties each relay-owned request type to its method and result.
macro_rules! remote_calls {
    ($($request:ty => $method:ident, $output:ty;)*) => {
        $(
            impl crate::rpc::RemoteCall for $request {
                const METHOD: RemoteRpcMethod = RemoteRpcMethod::$method;
                type Output = $output;
            }
        )*
    };
}

remote_calls! {
    HostCapabilitiesRequest => HostCapabilities, HostCapabilitiesResult;
    crate::upload::ChunkUploadBeginRequest => UploadBegin, crate::upload::ChunkUploadBeginResult;
    crate::upload::ChunkUploadChunkRequest => UploadChunk, crate::upload::ChunkUploadChunkResult;
    crate::upload::ChunkUploadCommitRequest => UploadCommit, crate::upload::ChunkUploadCommitResult;
    crate::upload::ChunkUploadCancelRequest => UploadCancel, crate::upload::ChunkUploadCancelResult;
    crate::artifact::TerminalArtifactScanRequest => ArtifactScan, crate::artifact::TerminalArtifactScanResult;
    crate::artifact::TerminalArtifactStatRequest => ArtifactStat, crate::artifact::TerminalArtifactStatResult;
    crate::artifact::TerminalArtifactFetchRequest => ArtifactFetch, crate::artifact::TerminalArtifactFetchResult;
    crate::artifact::TerminalArtifactThumbnailRequest => ArtifactThumbnail, crate::artifact::TerminalArtifactThumbnailResult;
    crate::history::TerminalHistoryRequest => TerminalHistory, crate::history::TerminalHistoryResult;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::RpcResponse;
    use serde_json::json;

    #[test]
    fn remote_calls_name_their_method() {
        use crate::rpc::RemoteCall;
        let request = HostCapabilitiesRequest {}.to_request("1").unwrap();
        assert_eq!(request.method, "host.capabilities");
        assert_eq!(request.params, json!({}));
        assert_eq!(
            <crate::artifact::TerminalArtifactFetchRequest as RemoteCall>::METHOD.as_str(),
            "terminal.artifact.fetch"
        );
    }

    #[test]
    fn method_names_match_the_relay() {
        assert_eq!(
            RemoteRpcMethod::HostCapabilities.as_str(),
            "host.capabilities"
        );
        assert_eq!(RemoteRpcMethod::UploadBegin.as_str(), "file.upload.begin");
        assert_eq!(RemoteRpcMethod::UploadChunk.as_str(), "file.upload.chunk");
        assert_eq!(RemoteRpcMethod::UploadCommit.as_str(), "file.upload.commit");
        assert_eq!(RemoteRpcMethod::UploadCancel.as_str(), "file.upload.cancel");
        assert_eq!(
            RemoteRpcMethod::ArtifactScan.as_str(),
            "terminal.artifact.scan"
        );
        assert_eq!(
            RemoteRpcMethod::ArtifactStat.as_str(),
            "terminal.artifact.stat"
        );
        assert_eq!(
            RemoteRpcMethod::ArtifactFetch.as_str(),
            "terminal.artifact.fetch"
        );
        assert_eq!(
            RemoteRpcMethod::ArtifactThumbnail.as_str(),
            "terminal.artifact.thumbnail"
        );
    }

    #[test]
    fn capabilities_request_encodes_as_empty_object() {
        assert_eq!(
            serde_json::to_string(&HostCapabilitiesRequest {}).unwrap(),
            "{}"
        );
    }

    #[test]
    fn capability_flags() {
        let result = HostCapabilitiesResult {
            capabilities: vec![
                CAPABILITY_CHUNK_UPLOAD_V2.into(),
                CAPABILITY_TERMINAL_ARTIFACTS_V1.into(),
            ],
        };
        assert!(result.supports_chunk_upload_v2());
        assert!(result.supports_terminal_artifacts_v1());
        let empty = HostCapabilitiesResult {
            capabilities: vec![],
        };
        assert!(!empty.supports_chunk_upload_v2());
        assert!(!empty.supports_terminal_artifacts_v1());
        assert!(!empty.supports_terminal_history_v1());
    }

    /// The fork's `terminal.history.v1` flag (davidbzyk/cmux-remote PR #1).
    #[test]
    fn the_history_flag_reads_its_own_capability() {
        assert_eq!(CAPABILITY_TERMINAL_HISTORY_V1, "terminal.history.v1");
        let result = HostCapabilitiesResult {
            capabilities: vec![CAPABILITY_TERMINAL_HISTORY_V1.into()],
        };
        assert!(result.supports_terminal_history_v1());
        assert!(!result.supports_terminal_artifacts_v1());
        assert_eq!(
            RemoteRpcMethod::TerminalHistory.as_str(),
            "surface.read_history"
        );
    }

    #[test]
    fn decode_result_reads_capabilities() {
        let resp: RpcResponse = serde_json::from_value(json!({
            "id": "1", "ok": true, "result": {"capabilities": ["file.upload.v2"]}
        }))
        .unwrap();
        let result: HostCapabilitiesResult = resp.decode_result().unwrap();
        assert!(result.supports_chunk_upload_v2());
        assert!(!result.supports_terminal_artifacts_v1());
    }

    #[test]
    fn error_codes_round_trip_and_keep_unknown() {
        for raw in [
            "invalid_request",
            "hash_mismatch",
            "unsupported_media",
            "method_not_found",
        ] {
            let code = RemoteErrorCode::from_wire(raw);
            assert!(!matches!(code, RemoteErrorCode::Unknown(_)), "{raw}");
            assert_eq!(code.as_str(), raw);
        }
        let unknown: RemoteErrorCode = serde_json::from_str(r#""future_code""#).unwrap();
        assert_eq!(unknown, RemoteErrorCode::Unknown("future_code".into()));
        assert_eq!(serde_json::to_string(&unknown).unwrap(), r#""future_code""#);
    }

    /// Every known code with its wire string, from `RemoteErrorCode.rawValue` in Swift.
    fn all_codes() -> Vec<(RemoteErrorCode, &'static str)> {
        use RemoteErrorCode::*;
        vec![
            (InvalidRequest, "invalid_request"),
            (MissingField, "missing_field"),
            (InvalidField, "invalid_field"),
            (InvalidOffset, "invalid_offset"),
            (ChunkTooLarge, "chunk_too_large"),
            (SizeLimitExceeded, "size_limit_exceeded"),
            (HashMismatch, "hash_mismatch"),
            (Forbidden, "forbidden"),
            (FileChanged, "file_changed"),
            (NotFound, "not_found"),
            (MethodNotFound, "method_not_found"),
            (UploadConflict, "upload_conflict"),
            (UploadNotFound, "upload_not_found"),
            (InvalidBase64, "invalid_base64"),
            (InvalidHash, "invalid_hash"),
            (Expired, "expired"),
            (UnsupportedMedia, "unsupported_media"),
        ]
    }

    /// Fails to compile when a variant is added, so `all_codes` cannot silently fall behind.
    fn assert_listed(code: &RemoteErrorCode) {
        use RemoteErrorCode::*;
        match code {
            InvalidRequest | MissingField | InvalidField | InvalidOffset | ChunkTooLarge
            | SizeLimitExceeded | HashMismatch | Forbidden | FileChanged | NotFound
            | MethodNotFound | UploadConflict | UploadNotFound | InvalidBase64 | InvalidHash
            | Expired | UnsupportedMedia | Unknown(_) => {}
        }
    }

    #[test]
    fn all_seventeen_error_codes_round_trip() {
        let codes = all_codes();
        assert_eq!(codes.len(), 17);
        for (code, wire) in &codes {
            assert_listed(code);
            assert_eq!(code.as_str(), *wire);
            assert_eq!(code.to_string(), *wire);
            assert_eq!(RemoteErrorCode::from_wire(wire), *code, "{wire}");
            assert_eq!(RemoteErrorCode::from_wire(code.as_str()), *code, "{wire}");

            let json = serde_json::to_string(code).unwrap();
            assert_eq!(json, format!("\"{wire}\""));
            assert_eq!(
                serde_json::from_str::<RemoteErrorCode>(&json).unwrap(),
                *code
            );
        }
        // No two codes share a wire string, and no wire string decodes to `Unknown`.
        let mut wires: Vec<&str> = codes.iter().map(|(_, wire)| *wire).collect();
        wires.sort_unstable();
        wires.dedup();
        assert_eq!(wires.len(), 17);
    }

    #[test]
    fn near_miss_codes_stay_unknown_and_verbatim() {
        for raw in [
            "",
            "Invalid_Request",
            "invalid-request",
            "invalid_request ",
            " forbidden",
            "file_change",
            "chunk_to_large",
            "unknown",
        ] {
            let code = RemoteErrorCode::from_wire(raw);
            assert_eq!(code, RemoteErrorCode::Unknown(raw.to_owned()), "{raw:?}");
            assert_eq!(code.as_str(), raw);
            assert_eq!(code.to_string(), raw);
        }
    }
}
