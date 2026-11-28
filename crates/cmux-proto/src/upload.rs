//! Chunked file upload (`file.upload.*`, capability `file.upload.v2`).
//!
//! Ported from `SharedKit/ChunkUpload*.swift`. All keys are snake_case on the wire. The two
//! request types the relay validates ([`ChunkUploadBeginRequest`] and
//! [`ChunkUploadChunkRequest`]) validate on decode the same way, in the same order, with the
//! same typed errors. As in Swift, fields are public and constructing a value directly does
//! not validate it; the relay re-validates every request it receives.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::RemoteProtocolError;
use crate::validate::{Fields, decode_canonical_base64, encode_base64};

/// Upload size and lifetime limits shared with the relay.
#[derive(Debug)]
pub struct ChunkUploadLimits;

impl ChunkUploadLimits {
    /// Raw (decoded) bytes per chunk: 512 KiB.
    pub const RAW_CHUNK_BYTES: usize = 512 * 1024;
    /// Largest single file: 100 MiB.
    pub const MAX_FILE_BYTES: i64 = 100 * 1024 * 1024;
    /// Most files in one batch.
    pub const MAX_BATCH_FILES: i64 = 10;
    /// Largest batch total: 250 MiB.
    pub const MAX_BATCH_BYTES: i64 = 250 * 1024 * 1024;
    /// Seconds before the relay discards an abandoned upload.
    pub const ABANDONED_UPLOAD_TTL_SECONDS: u64 = 60 * 60;
}

/// Longest accepted `batch_id`, in UTF-8 bytes.
const MAX_BATCH_ID_BYTES: usize = 128;

/// Parameters for `file.upload.begin`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Value")]
pub struct ChunkUploadBeginRequest {
    /// Client-chosen batch identifier: non-empty, trimmed, at most 128 bytes, no controls.
    pub batch_id: String,
    /// Original file name.
    pub filename: String,
    /// MIME type.
    pub mime_type: String,
    /// File size in bytes, at most [`ChunkUploadLimits::MAX_FILE_BYTES`].
    pub bytes: i64,
    /// Lowercase or uppercase hex SHA-256 of the whole file (64 characters).
    pub sha256: String,
    /// Files in this batch, 1 to [`ChunkUploadLimits::MAX_BATCH_FILES`].
    pub batch_file_count: i64,
    /// Total batch size in bytes, at least `bytes`.
    pub batch_bytes: i64,
}

impl TryFrom<Value> for ChunkUploadBeginRequest {
    type Error = RemoteProtocolError;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        use RemoteProtocolError::{InvalidField, MissingField};
        let f = Fields::of(&value)?;

        if !f.contains("batch_id") {
            return Err(MissingField("batch_id".into()));
        }
        let batch_id = f
            .string("batch_id")
            .filter(|s| is_valid_batch_id(s))
            .ok_or_else(|| InvalidField("batch_id".into()))?;
        let filename = required_non_empty(&f, "filename")?;
        let mime_type = required_non_empty(&f, "mime_type")?;
        if !f.contains("bytes") {
            return Err(MissingField("bytes".into()));
        }
        let bytes = f
            .int("bytes")
            .filter(|b| (0..=ChunkUploadLimits::MAX_FILE_BYTES).contains(b))
            .ok_or_else(|| InvalidField("bytes".into()))?;
        let sha256 = f
            .string("sha256")
            .filter(|s| is_sha256_hex(s))
            .ok_or_else(|| InvalidField("sha256".into()))?;
        let batch_file_count = f
            .int("batch_file_count")
            .filter(|n| (1..=ChunkUploadLimits::MAX_BATCH_FILES).contains(n))
            .ok_or_else(|| InvalidField("batch_file_count".into()))?;
        let batch_bytes = f
            .int("batch_bytes")
            .filter(|n| (0..=ChunkUploadLimits::MAX_BATCH_BYTES).contains(n))
            .ok_or_else(|| InvalidField("batch_bytes".into()))?;
        if bytes > batch_bytes {
            return Err(InvalidField("batch_bytes".into()));
        }

        Ok(Self {
            batch_id: batch_id.to_owned(),
            filename: filename.to_owned(),
            mime_type: mime_type.to_owned(),
            bytes,
            sha256: sha256.to_owned(),
            batch_file_count,
            batch_bytes,
        })
    }
}

/// Result of `file.upload.begin`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkUploadBeginResult {
    /// Relay-assigned upload identifier.
    pub upload_id: String,
    /// Echo of the batch identifier.
    pub batch_id: String,
    /// Raw bytes per chunk the relay expects; currently [`ChunkUploadLimits::RAW_CHUNK_BYTES`].
    pub chunk_bytes: i64,
}

/// Parameters for `file.upload.chunk`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Value")]
pub struct ChunkUploadChunkRequest {
    /// Upload identifier from `file.upload.begin`.
    pub upload_id: String,
    /// Byte offset of this chunk; must not be negative.
    pub offset: i64,
    /// Canonical base64 of 1 to [`ChunkUploadLimits::RAW_CHUNK_BYTES`] raw bytes.
    pub data_base64: String,
}

impl ChunkUploadChunkRequest {
    /// Builds a chunk request from raw bytes.
    pub fn new(upload_id: impl Into<String>, offset: i64, data: &[u8]) -> Self {
        Self {
            upload_id: upload_id.into(),
            offset,
            data_base64: encode_base64(data),
        }
    }

    /// Decodes and checks the chunk payload.
    ///
    /// # Errors
    ///
    /// [`RemoteProtocolError::InvalidBase64`] for empty or non-canonical base64, or
    /// [`RemoteProtocolError::ChunkTooLarge`] above the raw chunk limit.
    pub fn decoded_bytes(&self) -> Result<Vec<u8>, RemoteProtocolError> {
        let data = decode_canonical_base64(&self.data_base64)
            .filter(|d| !d.is_empty())
            .ok_or(RemoteProtocolError::InvalidBase64)?;
        if data.len() > ChunkUploadLimits::RAW_CHUNK_BYTES {
            return Err(RemoteProtocolError::ChunkTooLarge {
                max_bytes: ChunkUploadLimits::RAW_CHUNK_BYTES,
            });
        }
        Ok(data)
    }
}

impl TryFrom<Value> for ChunkUploadChunkRequest {
    type Error = RemoteProtocolError;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        use RemoteProtocolError::{InvalidField, MissingField, NegativeOffset};
        let f = Fields::of(&value)?;

        let upload_id = f
            .string("upload_id")
            .filter(|s| !s.is_empty())
            .ok_or_else(|| MissingField("upload_id".into()))?;
        let offset = f
            .int("offset")
            .ok_or_else(|| InvalidField("offset".into()))?;
        if offset < 0 {
            return Err(NegativeOffset);
        }
        let data_base64 = f
            .string("data_base64")
            .ok_or_else(|| MissingField("data_base64".into()))?;

        let request = Self {
            upload_id: upload_id.to_owned(),
            offset,
            data_base64: data_base64.to_owned(),
        };
        request.decoded_bytes()?;
        Ok(request)
    }
}

/// Result of `file.upload.chunk`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkUploadChunkResult {
    /// Upload identifier.
    pub upload_id: String,
    /// Offset the relay expects next.
    pub next_offset: i64,
    /// Bytes received so far.
    pub received_bytes: i64,
}

/// Parameters for `file.upload.commit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkUploadCommitRequest {
    /// Upload identifier.
    pub upload_id: String,
}

/// Result of `file.upload.commit`: where the file landed on the Mac.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkUploadCommitResult {
    /// Upload identifier.
    pub upload_id: String,
    /// Final file name.
    pub filename: String,
    /// Absolute path on the Mac.
    pub path: String,
    /// File size in bytes.
    pub bytes: i64,
    /// MIME type.
    pub mime_type: String,
    /// Hex SHA-256 of the stored file.
    pub sha256: String,
}

/// Parameters for `file.upload.cancel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkUploadCancelRequest {
    /// Upload identifier.
    pub upload_id: String,
}

/// Result of `file.upload.cancel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkUploadCancelResult {
    /// Upload identifier.
    pub upload_id: String,
    /// Always true on success.
    pub cancelled: bool,
}

fn required_non_empty<'a>(f: &Fields<'a>, key: &str) -> Result<&'a str, RemoteProtocolError> {
    if !f.contains(key) {
        return Err(RemoteProtocolError::MissingField(key.into()));
    }
    f.string(key)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RemoteProtocolError::InvalidField(key.into()))
}

fn is_valid_batch_id(id: &str) -> bool {
    !id.is_empty()
        && id == id.trim()
        && id.len() <= MAX_BATCH_ID_BYTES
        && !id.chars().any(|c| (c as u32) < 0x20 || c as u32 == 0x7F)
}

fn is_sha256_hex(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

crate::rpc::validated_wire_decode!(ChunkUploadBeginRequest, ChunkUploadChunkRequest);
crate::rpc::serde_wire_decode!(
    ChunkUploadBeginResult,
    ChunkUploadChunkResult,
    ChunkUploadCommitRequest,
    ChunkUploadCommitResult,
    ChunkUploadCancelRequest,
    ChunkUploadCancelResult,
);
