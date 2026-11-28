//! Terminal artifacts (`terminal.artifact.*`, capability `terminal.artifact.v1`): files a
//! terminal printed paths to, which the client can list, preview, and download.
//!
//! Ported from `SharedKit/TerminalArtifact*.swift`. All keys are snake_case on the wire.
//! Fetch and thumbnail types validate on decode exactly as Swift does; the results arrive
//! from the relay, so their payload sizes are checked before the client trusts them.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::RemoteProtocolError;
use crate::validate::{Fields, decode_canonical_base64};

/// Artifact listing, caching, and size limits shared with the relay.
#[derive(Debug)]
pub struct TerminalArtifactLimits;

impl TerminalArtifactLimits {
    /// Most artifacts one scan returns.
    pub const MAX_SCAN_ITEMS: usize = 200;
    /// Seconds an artifact id stays authorized after a scan.
    pub const AUTHORIZATION_TTL_SECONDS: u64 = 10 * 60;
    /// Scan generations the relay keeps per surface.
    pub const GENERATIONS_PER_SURFACE: usize = 4;
    /// Surfaces the relay keeps scan state for.
    pub const RETAINED_SURFACES: usize = 64;
    /// Raw bytes per fetch chunk: 3 MiB.
    pub const FETCH_CHUNK_BYTES: usize = 3 * 1024 * 1024;
    /// Largest image the relay will decode: 32 MiB.
    pub const MAX_IMAGE_BYTES: i64 = 32 * 1024 * 1024;
    /// Largest image pixel count the relay will decode.
    pub const MAX_IMAGE_PIXELS: i64 = 40_000_000;
    /// Default thumbnail edge in pixels.
    pub const DEFAULT_THUMBNAIL_DIMENSION: i64 = 512;
    /// Smallest thumbnail edge in pixels.
    pub const MIN_THUMBNAIL_DIMENSION: i64 = 64;
    /// Largest thumbnail edge in pixels.
    pub const MAX_THUMBNAIL_DIMENSION: i64 = 1024;
    /// Largest encoded thumbnail: 4 MiB.
    pub const MAX_THUMBNAIL_BYTES: usize = 4 * 1024 * 1024;
}

/// One artifact in a scan result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalArtifact {
    /// Opaque, scan-scoped identifier.
    pub artifact_id: String,
    /// File name.
    pub filename: String,
    /// MIME type.
    pub mime_type: String,
    /// Size in bytes.
    pub bytes: i64,
    /// Content revision; changes when the file changes.
    pub revision: String,
    /// Whether the relay can render a thumbnail.
    pub is_image: bool,
}

/// Parameters for `terminal.artifact.scan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalArtifactScanRequest {
    /// Workspace to scan.
    pub workspace_id: String,
    /// Surface to scan.
    pub surface_id: String,
}

/// Result of `terminal.artifact.scan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalArtifactScanResult {
    /// Scan generation counter.
    pub generation: i64,
    /// Artifacts found, at most [`TerminalArtifactLimits::MAX_SCAN_ITEMS`].
    pub artifacts: Vec<TerminalArtifact>,
}

/// Parameters for `terminal.artifact.stat`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalArtifactStatRequest {
    /// Artifact to describe.
    pub artifact_id: String,
}

/// Result of `terminal.artifact.stat`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalArtifactStatResult {
    /// Artifact identifier.
    pub artifact_id: String,
    /// File name.
    pub filename: String,
    /// MIME type.
    pub mime_type: String,
    /// Size in bytes.
    pub bytes: i64,
    /// Content revision.
    pub revision: String,
    /// Image width in pixels, for images.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<i64>,
    /// Image height in pixels, for images.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<i64>,
}

/// Parameters for `terminal.artifact.fetch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Value")]
pub struct TerminalArtifactFetchRequest {
    /// Artifact to read.
    pub artifact_id: String,
    /// Byte offset to read from; must not be negative.
    pub offset: i64,
}

impl TryFrom<Value> for TerminalArtifactFetchRequest {
    type Error = RemoteProtocolError;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        let f = Fields::of(&value)?;
        let artifact_id = required_id(&f)?;
        let offset = f
            .int("offset")
            .ok_or_else(|| RemoteProtocolError::InvalidField("offset".into()))?;
        if offset < 0 {
            return Err(RemoteProtocolError::NegativeOffset);
        }
        Ok(Self {
            artifact_id: artifact_id.to_owned(),
            offset,
        })
    }
}

/// Result of `terminal.artifact.fetch`: one chunk of the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Value")]
pub struct TerminalArtifactFetchResult {
    /// Artifact identifier.
    pub artifact_id: String,
    /// Offset of this chunk.
    pub offset: i64,
    /// Total file size.
    pub total_bytes: i64,
    /// Content revision; a change mid-download means the file changed.
    pub revision: String,
    /// Canonical base64 of at most [`TerminalArtifactLimits::FETCH_CHUNK_BYTES`] bytes.
    pub data_base64: String,
    /// Whether this is the last chunk.
    pub eof: bool,
}

impl TerminalArtifactFetchResult {
    /// Decodes and checks the chunk payload. An empty payload is allowed.
    ///
    /// # Errors
    ///
    /// [`RemoteProtocolError::InvalidBase64`] or [`RemoteProtocolError::ChunkTooLarge`].
    pub fn decoded_bytes(&self) -> Result<Vec<u8>, RemoteProtocolError> {
        bounded_base64(&self.data_base64, TerminalArtifactLimits::FETCH_CHUNK_BYTES)
    }
}

impl TryFrom<Value> for TerminalArtifactFetchResult {
    type Error = RemoteProtocolError;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        use RemoteProtocolError::{InvalidField, MissingField, NegativeOffset};
        let f = Fields::of(&value)?;
        let artifact_id = required_id(&f)?;
        let offset = match f.int("offset") {
            Some(offset) if offset >= 0 => offset,
            Some(_) => return Err(NegativeOffset),
            None => return Err(InvalidField("offset".into())),
        };
        let total_bytes = f
            .int("total_bytes")
            .filter(|n| *n >= 0)
            .ok_or_else(|| InvalidField("total_bytes".into()))?;
        let revision = f
            .string("revision")
            .filter(|s| !s.is_empty())
            .ok_or_else(|| MissingField("revision".into()))?;
        let data_base64 = f
            .string("data_base64")
            .ok_or_else(|| MissingField("data_base64".into()))?;
        let eof = f.bool("eof").ok_or_else(|| MissingField("eof".into()))?;

        let result = Self {
            artifact_id: artifact_id.to_owned(),
            offset,
            total_bytes,
            revision: revision.to_owned(),
            data_base64: data_base64.to_owned(),
            eof,
        };
        result.decoded_bytes()?;
        Ok(result)
    }
}

/// Parameters for `terminal.artifact.thumbnail`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Value")]
pub struct TerminalArtifactThumbnailRequest {
    /// Artifact to preview.
    pub artifact_id: String,
    /// Longest edge in pixels, 64 to 1024.
    pub dimension: i64,
}

impl TerminalArtifactThumbnailRequest {
    /// A request at the default dimension.
    pub fn new(artifact_id: impl Into<String>) -> Self {
        Self {
            artifact_id: artifact_id.into(),
            dimension: TerminalArtifactLimits::DEFAULT_THUMBNAIL_DIMENSION,
        }
    }
}

impl TryFrom<Value> for TerminalArtifactThumbnailRequest {
    type Error = RemoteProtocolError;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        let f = Fields::of(&value)?;
        let artifact_id = required_id(&f)?;
        let dimension = thumbnail_dimension(&f)?;
        Ok(Self {
            artifact_id: artifact_id.to_owned(),
            dimension,
        })
    }
}

/// Result of `terminal.artifact.thumbnail`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Value")]
pub struct TerminalArtifactThumbnailResult {
    /// Artifact identifier.
    pub artifact_id: String,
    /// Content revision the thumbnail was rendered from.
    pub revision: String,
    /// Requested dimension.
    pub dimension: i64,
    /// Thumbnail width in pixels, above zero.
    pub width: i64,
    /// Thumbnail height in pixels, above zero.
    pub height: i64,
    /// Thumbnail MIME type.
    pub mime_type: String,
    /// Canonical base64 of at most [`TerminalArtifactLimits::MAX_THUMBNAIL_BYTES`] bytes.
    pub data_base64: String,
}

impl TerminalArtifactThumbnailResult {
    /// Decodes and checks the thumbnail payload.
    ///
    /// # Errors
    ///
    /// [`RemoteProtocolError::InvalidBase64`] or [`RemoteProtocolError::ChunkTooLarge`].
    pub fn decoded_bytes(&self) -> Result<Vec<u8>, RemoteProtocolError> {
        bounded_base64(
            &self.data_base64,
            TerminalArtifactLimits::MAX_THUMBNAIL_BYTES,
        )
    }
}

impl TryFrom<Value> for TerminalArtifactThumbnailResult {
    type Error = RemoteProtocolError;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        use RemoteProtocolError::{InvalidField, MissingField};
        let f = Fields::of(&value)?;
        let artifact_id = required_id(&f)?;
        let revision = f
            .string("revision")
            .filter(|s| !s.is_empty())
            .ok_or_else(|| MissingField("revision".into()))?;
        let dimension = thumbnail_dimension(&f)?;
        let width = f
            .int("width")
            .filter(|n| *n > 0)
            .ok_or_else(|| InvalidField("width".into()))?;
        let height = f
            .int("height")
            .filter(|n| *n > 0)
            .ok_or_else(|| InvalidField("height".into()))?;
        let mime_type = f
            .string("mime_type")
            .filter(|s| !s.is_empty())
            .ok_or_else(|| MissingField("mime_type".into()))?;
        let data_base64 = f
            .string("data_base64")
            .ok_or_else(|| MissingField("data_base64".into()))?;

        let result = Self {
            artifact_id: artifact_id.to_owned(),
            revision: revision.to_owned(),
            dimension,
            width,
            height,
            mime_type: mime_type.to_owned(),
            data_base64: data_base64.to_owned(),
        };
        result.decoded_bytes()?;
        Ok(result)
    }
}

fn required_id<'a>(f: &Fields<'a>) -> Result<&'a str, RemoteProtocolError> {
    f.string("artifact_id")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| RemoteProtocolError::MissingField("artifact_id".into()))
}

fn thumbnail_dimension(f: &Fields<'_>) -> Result<i64, RemoteProtocolError> {
    let range = TerminalArtifactLimits::MIN_THUMBNAIL_DIMENSION
        ..=TerminalArtifactLimits::MAX_THUMBNAIL_DIMENSION;
    f.int("dimension")
        .filter(|d| range.contains(d))
        .ok_or(RemoteProtocolError::InvalidThumbnailDimension)
}

/// Decodes canonical base64 (empty allowed) and enforces a raw-byte ceiling.
fn bounded_base64(text: &str, max_bytes: usize) -> Result<Vec<u8>, RemoteProtocolError> {
    let data = decode_canonical_base64(text).ok_or(RemoteProtocolError::InvalidBase64)?;
    if data.len() > max_bytes {
        return Err(RemoteProtocolError::ChunkTooLarge { max_bytes });
    }
    Ok(data)
}

crate::rpc::validated_wire_decode!(
    TerminalArtifactFetchRequest,
    TerminalArtifactFetchResult,
    TerminalArtifactThumbnailRequest,
    TerminalArtifactThumbnailResult,
);
crate::rpc::serde_wire_decode!(
    TerminalArtifact,
    TerminalArtifactScanRequest,
    TerminalArtifactScanResult,
    TerminalArtifactStatRequest,
    TerminalArtifactStatResult,
);
