//! Port of `Tests/SharedKitTests/RemoteFileProtocolTests.swift`.

// Integration-test helpers panic on failure by design; clippy's test allowances only
// cover `#[test]` functions themselves.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;

use cmux_proto::artifact::{
    TerminalArtifact, TerminalArtifactFetchRequest, TerminalArtifactFetchResult,
    TerminalArtifactLimits, TerminalArtifactScanRequest, TerminalArtifactScanResult,
    TerminalArtifactStatRequest, TerminalArtifactStatResult, TerminalArtifactThumbnailRequest,
    TerminalArtifactThumbnailResult,
};
use cmux_proto::remote::{
    CAPABILITY_CHUNK_UPLOAD_V2, CAPABILITY_TERMINAL_ARTIFACTS_V1, HostCapabilitiesRequest,
    HostCapabilitiesResult, RemoteErrorCode, RemoteRpcMethod,
};
use cmux_proto::upload::{
    ChunkUploadBeginRequest, ChunkUploadBeginResult, ChunkUploadCancelRequest,
    ChunkUploadCancelResult, ChunkUploadChunkRequest, ChunkUploadChunkResult,
    ChunkUploadCommitRequest, ChunkUploadCommitResult, ChunkUploadLimits,
};
use cmux_proto::{ProtoError, PushFrame, RemoteProtocolError, RpcRequest, RpcResponse, WireDecode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

const BATCH: &str = "11111111-2222-3333-4444-555555555555";

fn keys(value: &Value) -> BTreeSet<String> {
    value
        .as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default()
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

/// Encodes `payload` as a response result, checks the envelope and result keys, and decodes
/// it back through `decode_result`.
fn assert_response_round_trip<P>(payload: &P, id: &str, result_keys: &[&str])
where
    P: Serialize + WireDecode + PartialEq + std::fmt::Debug,
{
    let result = serde_json::to_value(payload).unwrap();
    let response = RpcResponse {
        id: id.into(),
        ok: Some(true),
        result: Some(result.clone()),
        error: None,
    };
    let envelope = serde_json::to_value(&response).unwrap();
    assert_eq!(keys(&envelope), set(&["id", "ok", "result"]));
    assert_eq!(keys(&result), set(result_keys), "{id}");
    assert_eq!(&response.decode_result::<P>().unwrap(), payload, "{id}");
}

fn round_trip<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(value: &T) {
    let text = serde_json::to_string(value).unwrap();
    assert_eq!(&serde_json::from_str::<T>(&text).unwrap(), value);
}

fn decode_err<T: WireDecode + std::fmt::Debug>(text: &str) -> RemoteProtocolError {
    match T::from_wire(serde_json::from_str(text).unwrap()) {
        Err(ProtoError::Contract(e)) => e,
        other => panic!("expected a contract error, got {other:?}"),
    }
}

fn sample_begin() -> ChunkUploadBeginRequest {
    ChunkUploadBeginRequest {
        batch_id: BATCH.into(),
        filename: "archive.zip".into(),
        mime_type: "application/zip".into(),
        bytes: 100 * 1024 * 1024,
        sha256: "a".repeat(64),
        batch_file_count: 10,
        batch_bytes: 250 * 1024 * 1024,
    }
}

#[test]
fn capability_request_and_result_use_separate_wire_capabilities() {
    let request = HostCapabilitiesRequest {};
    let result = HostCapabilitiesResult {
        capabilities: vec![
            CAPABILITY_CHUNK_UPLOAD_V2.into(),
            CAPABILITY_TERMINAL_ARTIFACTS_V1.into(),
        ],
    };
    round_trip(&request);
    round_trip(&result);
    assert!(result.supports_chunk_upload_v2());
    assert!(result.supports_terminal_artifacts_v1());

    let envelope = RpcRequest::with_payload(
        "cap-1",
        RemoteRpcMethod::HostCapabilities.as_str(),
        &request,
    )
    .unwrap();
    assert_eq!(envelope.method, "host.capabilities");
    assert_eq!(envelope.params, json!({}));

    let response = RpcResponse {
        id: "cap-1".into(),
        ok: Some(true),
        result: Some(json!({"capabilities": ["file.upload.v2", "terminal.artifact.v1"]})),
        error: None,
    };
    assert_eq!(
        response.decode_result::<HostCapabilitiesResult>().unwrap(),
        result
    );
}

#[test]
fn upload_methods_round_trip_exact_snake_case_keys() {
    let begin = sample_begin();
    let chunk = ChunkUploadChunkRequest::new("u-1", 512 * 1024, &[7, 7, 7, 7]);
    let commit = ChunkUploadCommitRequest {
        upload_id: "u-1".into(),
    };
    let cancel = ChunkUploadCancelRequest {
        upload_id: "u-1".into(),
    };

    assert_eq!(
        keys(&serde_json::to_value(&begin).unwrap()),
        set(&[
            "batch_id",
            "filename",
            "mime_type",
            "bytes",
            "sha256",
            "batch_file_count",
            "batch_bytes"
        ])
    );
    assert_eq!(
        keys(&serde_json::to_value(&chunk).unwrap()),
        set(&["upload_id", "offset", "data_base64"])
    );
    round_trip(&begin);
    round_trip(&chunk);
    round_trip(&commit);
    round_trip(&cancel);

    let envelope =
        RpcRequest::with_payload("req-1", RemoteRpcMethod::UploadBegin.as_str(), &begin).unwrap();
    assert_eq!(envelope.method, "file.upload.begin");
    assert_eq!(
        envelope.params,
        json!({
            "batch_id": BATCH,
            "filename": "archive.zip",
            "mime_type": "application/zip",
            "bytes": 100 * 1024 * 1024,
            "sha256": "a".repeat(64),
            "batch_file_count": 10,
            "batch_bytes": 250 * 1024 * 1024,
        })
    );

    assert_response_round_trip(
        &ChunkUploadBeginResult {
            upload_id: "u-1".into(),
            batch_id: BATCH.into(),
            chunk_bytes: 524_288,
        },
        "begin",
        &["upload_id", "batch_id", "chunk_bytes"],
    );
    assert_response_round_trip(
        &ChunkUploadChunkResult {
            upload_id: "u-1".into(),
            next_offset: 4,
            received_bytes: 4,
        },
        "chunk",
        &["upload_id", "next_offset", "received_bytes"],
    );
    assert_response_round_trip(
        &ChunkUploadCommitResult {
            upload_id: "u-1".into(),
            filename: "archive.zip".into(),
            path: "/Users/test/Downloads/archive.zip".into(),
            bytes: 100 * 1024 * 1024,
            mime_type: "application/zip".into(),
            sha256: "a".repeat(64),
        },
        "commit",
        &[
            "upload_id",
            "filename",
            "path",
            "bytes",
            "mime_type",
            "sha256",
        ],
    );
    assert_response_round_trip(
        &ChunkUploadCancelResult {
            upload_id: "u-1".into(),
            cancelled: true,
        },
        "cancel",
        &["upload_id", "cancelled"],
    );

    let requests = [
        RpcRequest::with_payload("begin", RemoteRpcMethod::UploadBegin.as_str(), &begin).unwrap(),
        RpcRequest::with_payload("chunk", RemoteRpcMethod::UploadChunk.as_str(), &chunk).unwrap(),
        RpcRequest::with_payload("commit", RemoteRpcMethod::UploadCommit.as_str(), &commit)
            .unwrap(),
        RpcRequest::with_payload("cancel", RemoteRpcMethod::UploadCancel.as_str(), &cancel)
            .unwrap(),
    ];
    let methods: Vec<_> = requests.iter().map(|r| r.method.as_str()).collect();
    assert_eq!(
        methods,
        [
            "file.upload.begin",
            "file.upload.chunk",
            "file.upload.commit",
            "file.upload.cancel"
        ]
    );
    let param_keys: Vec<_> = requests.iter().map(|r| keys(&r.params)).collect();
    assert_eq!(
        param_keys,
        [
            set(&[
                "batch_id",
                "filename",
                "mime_type",
                "bytes",
                "sha256",
                "batch_file_count",
                "batch_bytes"
            ]),
            set(&["upload_id", "offset", "data_base64"]),
            set(&["upload_id"]),
            set(&["upload_id"]),
        ]
    );
}

#[test]
fn artifact_methods_round_trip_exact_snake_case_keys() {
    let scan = TerminalArtifactScanRequest {
        workspace_id: "w-1".into(),
        surface_id: "s-1".into(),
    };
    let stat = TerminalArtifactStatRequest {
        artifact_id: "a-1".into(),
    };
    let fetch = TerminalArtifactFetchRequest {
        artifact_id: "a-1".into(),
        offset: 3 * 1024 * 1024,
    };
    let thumbnail = TerminalArtifactThumbnailRequest {
        artifact_id: "a-1".into(),
        dimension: 512,
    };
    let item = TerminalArtifact {
        artifact_id: "a-1".into(),
        filename: "photo.png".into(),
        mime_type: "image/png".into(),
        bytes: 128,
        revision: "r-1".into(),
        is_image: true,
    };
    let scan_result = TerminalArtifactScanResult {
        generation: 2,
        artifacts: vec![item.clone()],
    };
    let stat_result = TerminalArtifactStatResult {
        artifact_id: "a-1".into(),
        filename: "photo.png".into(),
        mime_type: "image/png".into(),
        bytes: 128,
        revision: "r-1".into(),
        width: Some(64),
        height: Some(32),
    };
    let fetch_result = TerminalArtifactFetchResult {
        artifact_id: "a-1".into(),
        offset: 0,
        total_bytes: 8,
        revision: "r-1".into(),
        data_base64: "aGVsbG8=".into(),
        eof: true,
    };
    let thumbnail_result = TerminalArtifactThumbnailResult {
        artifact_id: "a-1".into(),
        revision: "r-1".into(),
        dimension: 512,
        width: 512,
        height: 256,
        mime_type: "image/jpeg".into(),
        data_base64: "/9j/".into(),
    };
    assert_response_round_trip(&scan_result, "scan", &["generation", "artifacts"]);
    assert_response_round_trip(
        &stat_result,
        "stat",
        &[
            "artifact_id",
            "filename",
            "mime_type",
            "bytes",
            "revision",
            "width",
            "height",
        ],
    );
    assert_response_round_trip(
        &fetch_result,
        "fetch",
        &[
            "artifact_id",
            "offset",
            "total_bytes",
            "revision",
            "data_base64",
            "eof",
        ],
    );
    assert_response_round_trip(
        &thumbnail_result,
        "thumbnail",
        &[
            "artifact_id",
            "revision",
            "dimension",
            "width",
            "height",
            "mime_type",
            "data_base64",
        ],
    );

    round_trip(&scan);
    round_trip(&stat);
    round_trip(&fetch);
    round_trip(&thumbnail);
    round_trip(&item);
    round_trip(&scan_result);
    round_trip(&stat_result);

    let requests = [
        RpcRequest::with_payload("scan", RemoteRpcMethod::ArtifactScan.as_str(), &scan).unwrap(),
        RpcRequest::with_payload("stat", RemoteRpcMethod::ArtifactStat.as_str(), &stat).unwrap(),
        RpcRequest::with_payload("fetch", RemoteRpcMethod::ArtifactFetch.as_str(), &fetch).unwrap(),
        RpcRequest::with_payload(
            "thumbnail",
            RemoteRpcMethod::ArtifactThumbnail.as_str(),
            &thumbnail,
        )
        .unwrap(),
    ];
    let methods: Vec<_> = requests.iter().map(|r| r.method.as_str()).collect();
    assert_eq!(
        methods,
        [
            "terminal.artifact.scan",
            "terminal.artifact.stat",
            "terminal.artifact.fetch",
            "terminal.artifact.thumbnail"
        ]
    );
    let param_keys: Vec<_> = requests.iter().map(|r| keys(&r.params)).collect();
    assert_eq!(
        param_keys,
        [
            set(&["workspace_id", "surface_id"]),
            set(&["artifact_id"]),
            set(&["artifact_id", "offset"]),
            set(&["artifact_id", "dimension"]),
        ]
    );
}

#[test]
fn locked_boundary_constants_are_exact() {
    assert_eq!(ChunkUploadLimits::RAW_CHUNK_BYTES, 512 * 1024);
    assert_eq!(ChunkUploadLimits::MAX_FILE_BYTES, 100 * 1024 * 1024);
    assert_eq!(ChunkUploadLimits::MAX_BATCH_FILES, 10);
    assert_eq!(ChunkUploadLimits::MAX_BATCH_BYTES, 250 * 1024 * 1024);
    assert_eq!(ChunkUploadLimits::ABANDONED_UPLOAD_TTL_SECONDS, 60 * 60);
    assert_eq!(TerminalArtifactLimits::MAX_SCAN_ITEMS, 200);
    assert_eq!(TerminalArtifactLimits::AUTHORIZATION_TTL_SECONDS, 10 * 60);
    assert_eq!(TerminalArtifactLimits::GENERATIONS_PER_SURFACE, 4);
    assert_eq!(TerminalArtifactLimits::RETAINED_SURFACES, 64);
    assert_eq!(TerminalArtifactLimits::FETCH_CHUNK_BYTES, 3 * 1024 * 1024);
    assert_eq!(TerminalArtifactLimits::MAX_IMAGE_BYTES, 32 * 1024 * 1024);
    assert_eq!(TerminalArtifactLimits::MAX_IMAGE_PIXELS, 40_000_000);
    assert_eq!(TerminalArtifactLimits::DEFAULT_THUMBNAIL_DIMENSION, 512);
    assert_eq!(TerminalArtifactLimits::MIN_THUMBNAIL_DIMENSION, 64);
    assert_eq!(TerminalArtifactLimits::MAX_THUMBNAIL_DIMENSION, 1024);
    assert_eq!(TerminalArtifactLimits::MAX_THUMBNAIL_BYTES, 4 * 1024 * 1024);
}

#[test]
fn malformed_and_missing_fields_produce_typed_errors() {
    use RemoteProtocolError::{
        InvalidField, InvalidThumbnailDimension, MissingField, NegativeOffset,
    };
    let sha = "a".repeat(64);

    assert_eq!(
        decode_err::<ChunkUploadBeginRequest>(r#"{"filename":"x"}"#),
        MissingField("batch_id".into())
    );
    assert_eq!(
        decode_err::<ChunkUploadBeginRequest>(&format!(
            r#"{{"batch_id":" bad","filename":"x","mime_type":"application/octet-stream","bytes":0,"sha256":"{sha}","batch_file_count":1,"batch_bytes":0}}"#
        )),
        InvalidField("batch_id".into())
    );
    assert_eq!(
        decode_err::<ChunkUploadBeginRequest>(&format!(
            r#"{{"batch_id":"{BATCH}","filename":"x"}}"#
        )),
        MissingField("mime_type".into())
    );
    assert_eq!(
        decode_err::<ChunkUploadBeginRequest>(&format!(
            r#"{{"batch_id":"{BATCH}","filename":"x","mime_type":"application/octet-stream","sha256":"{sha}","batch_file_count":1,"batch_bytes":0}}"#
        )),
        MissingField("bytes".into())
    );
    assert_eq!(
        decode_err::<ChunkUploadChunkRequest>(
            r#"{"upload_id":"u","offset":-1,"data_base64":"AA=="}"#
        ),
        NegativeOffset
    );
    assert_eq!(
        decode_err::<TerminalArtifactFetchRequest>(r#"{"offset":0}"#),
        MissingField("artifact_id".into())
    );
    assert_eq!(
        decode_err::<TerminalArtifactThumbnailRequest>(r#"{"artifact_id":"a","dimension":32}"#),
        InvalidThumbnailDimension
    );

    let oversized =
        ChunkUploadChunkRequest::new("u", 0, &vec![0; ChunkUploadLimits::RAW_CHUNK_BYTES + 1]);
    assert_eq!(
        decode_err::<ChunkUploadChunkRequest>(&serde_json::to_string(&oversized).unwrap()),
        RemoteProtocolError::ChunkTooLarge {
            max_bytes: ChunkUploadLimits::RAW_CHUNK_BYTES
        }
    );
}

/// Cases beyond the Swift suite that pin the remaining validation branches.
#[test]
fn begin_request_validation_branches() {
    use RemoteProtocolError::InvalidField;
    let base = serde_json::to_value(sample_begin()).unwrap();
    let with = |key: &str, value: Value| {
        let mut v = base.clone();
        v[key] = value;
        serde_json::to_string(&v).unwrap()
    };
    let cases = [
        (with("batch_id", json!("")), "batch_id"),
        (with("batch_id", json!("x".repeat(129))), "batch_id"),
        (with("batch_id", json!("a\u{7f}b")), "batch_id"),
        (with("batch_id", json!(5)), "batch_id"),
        (with("filename", json!("")), "filename"),
        (with("bytes", json!(-1)), "bytes"),
        (with("bytes", json!(100 * 1024 * 1024 + 1)), "bytes"),
        (with("sha256", json!("g".repeat(64))), "sha256"),
        (with("sha256", json!("a".repeat(63))), "sha256"),
        (with("batch_file_count", json!(0)), "batch_file_count"),
        (with("batch_file_count", json!(11)), "batch_file_count"),
        (
            with("batch_bytes", json!(250 * 1024 * 1024 + 1)),
            "batch_bytes",
        ),
        (with("batch_bytes", json!(1)), "batch_bytes"),
    ];
    for (text, field) in cases {
        assert_eq!(
            decode_err::<ChunkUploadBeginRequest>(&text),
            InvalidField(field.into()),
            "{text}"
        );
    }
    // A 128-byte batch id is the longest allowed.
    assert!(
        ChunkUploadBeginRequest::from_wire(
            serde_json::from_str(&with("batch_id", json!("x".repeat(128)))).unwrap()
        )
        .is_ok()
    );
    assert!(ChunkUploadBeginRequest::from_wire(base).is_ok());
}

#[test]
fn chunk_and_fetch_validation_branches() {
    use RemoteProtocolError::{
        ChunkTooLarge, InvalidBase64, InvalidField, MissingField, NegativeOffset,
    };
    assert_eq!(
        decode_err::<ChunkUploadChunkRequest>(r#"{"offset":0,"data_base64":"AA=="}"#),
        MissingField("upload_id".into())
    );
    assert_eq!(
        decode_err::<ChunkUploadChunkRequest>(r#"{"upload_id":"u","data_base64":"AA=="}"#),
        InvalidField("offset".into())
    );
    assert_eq!(
        decode_err::<ChunkUploadChunkRequest>(r#"{"upload_id":"u","offset":0}"#),
        MissingField("data_base64".into())
    );
    assert_eq!(
        decode_err::<ChunkUploadChunkRequest>(r#"{"upload_id":"u","offset":0,"data_base64":""}"#),
        InvalidBase64
    );
    assert_eq!(
        decode_err::<ChunkUploadChunkRequest>(r#"{"upload_id":"u","offset":0,"data_base64":"AA"}"#),
        InvalidBase64
    );

    let fetch = |overrides: Value| {
        let mut v = json!({
            "artifact_id": "a", "offset": 0, "total_bytes": 1, "revision": "r", "data_base64": "", "eof": false
        });
        for (k, val) in overrides.as_object().unwrap() {
            v[k] = val.clone();
        }
        serde_json::to_string(&v).unwrap()
    };
    assert!(
        TerminalArtifactFetchResult::from_wire(serde_json::from_str(&fetch(json!({}))).unwrap())
            .is_ok()
    );
    assert_eq!(
        decode_err::<TerminalArtifactFetchResult>(&fetch(json!({"offset": -5}))),
        NegativeOffset
    );
    assert_eq!(
        decode_err::<TerminalArtifactFetchResult>(&fetch(json!({"offset": "0"}))),
        InvalidField("offset".into())
    );
    assert_eq!(
        decode_err::<TerminalArtifactFetchResult>(&fetch(json!({"total_bytes": -1}))),
        InvalidField("total_bytes".into())
    );
    assert_eq!(
        decode_err::<TerminalArtifactFetchResult>(&fetch(json!({"revision": ""}))),
        MissingField("revision".into())
    );
    assert_eq!(
        decode_err::<TerminalArtifactFetchResult>(&fetch(json!({"eof": 1}))),
        MissingField("eof".into())
    );
    assert_eq!(
        decode_err::<TerminalArtifactFetchResult>(&fetch(json!({"data_base64": "!!"}))),
        InvalidBase64
    );

    let oversized = base64_of_len(TerminalArtifactLimits::FETCH_CHUNK_BYTES + 1);
    assert_eq!(
        decode_err::<TerminalArtifactFetchResult>(&fetch(json!({"data_base64": oversized}))),
        ChunkTooLarge {
            max_bytes: TerminalArtifactLimits::FETCH_CHUNK_BYTES
        }
    );
}

#[test]
fn thumbnail_result_validation_branches() {
    use RemoteProtocolError::{InvalidField, InvalidThumbnailDimension, MissingField};
    let thumb = |overrides: Value| {
        let mut v = json!({
            "artifact_id": "a", "revision": "r", "dimension": 512, "width": 10, "height": 10,
            "mime_type": "image/png", "data_base64": "AA=="
        });
        for (k, val) in overrides.as_object().unwrap() {
            v[k] = val.clone();
        }
        serde_json::to_string(&v).unwrap()
    };
    assert_eq!(
        decode_err::<TerminalArtifactThumbnailResult>(&thumb(json!({"dimension": 2048}))),
        InvalidThumbnailDimension
    );
    assert_eq!(
        decode_err::<TerminalArtifactThumbnailResult>(&thumb(json!({"width": 0}))),
        InvalidField("width".into())
    );
    assert_eq!(
        decode_err::<TerminalArtifactThumbnailResult>(&thumb(json!({"height": -1}))),
        InvalidField("height".into())
    );
    assert_eq!(
        decode_err::<TerminalArtifactThumbnailResult>(&thumb(json!({"mime_type": ""}))),
        MissingField("mime_type".into())
    );
    assert_eq!(
        decode_err::<TerminalArtifactThumbnailResult>(&thumb(json!({"revision": null}))),
        MissingField("revision".into())
    );
}

#[test]
fn non_object_payload_is_rejected() {
    assert_eq!(
        decode_err::<ChunkUploadBeginRequest>("[]"),
        RemoteProtocolError::NotAnObject
    );
    assert_eq!(
        decode_err::<TerminalArtifactFetchResult>("null"),
        RemoteProtocolError::NotAnObject
    );
}

#[test]
fn structured_unknown_error_code_is_retained() {
    let response: RpcResponse = serde_json::from_str(
        r#"{"id":"1","ok":false,"error":{"code":"future_code","message":"not understood","data":{"field":"offset"}}}"#,
    )
    .unwrap();
    let error = response.error.as_ref().unwrap();
    assert_eq!(
        RemoteErrorCode::from_wire(&error.code),
        RemoteErrorCode::Unknown("future_code".into())
    );
    assert_eq!(error.data, Some(json!({"field": "offset"})));
    assert_eq!(
        RemoteErrorCode::from_wire("upload_conflict"),
        RemoteErrorCode::UploadConflict
    );
    assert_eq!(
        RemoteErrorCode::from_wire("upload_not_found"),
        RemoteErrorCode::UploadNotFound
    );
    assert_eq!(
        RemoteErrorCode::from_wire("invalid_base64"),
        RemoteErrorCode::InvalidBase64
    );
    assert_eq!(
        RemoteErrorCode::from_wire("invalid_hash"),
        RemoteErrorCode::InvalidHash
    );
    assert_eq!(
        RemoteErrorCode::from_wire("expired"),
        RemoteErrorCode::Expired
    );
    assert_eq!(
        RemoteErrorCode::from_wire("unsupported_media"),
        RemoteErrorCode::UnsupportedMedia
    );
    assert!(
        matches!(response.decode_result::<Value>(), Err(ProtoError::Rpc(e)) if e.code == "future_code")
    );
}

#[test]
fn image_artifact_and_responses_round_trip() {
    let png_header = [137_u8, 80, 78, 71, 13, 10, 26, 10];
    let fetch = TerminalArtifactFetchResult {
        artifact_id: "a-1".into(),
        offset: 0,
        total_bytes: 8,
        revision: "r-1".into(),
        data_base64: "iVBORw0KGgo=".into(),
        eof: true,
    };
    assert_eq!(fetch.decoded_bytes().unwrap(), png_header);
    let thumbnail = TerminalArtifactThumbnailResult {
        artifact_id: "a-1".into(),
        revision: "r-1".into(),
        dimension: 512,
        width: 512,
        height: 256,
        mime_type: "image/jpeg".into(),
        data_base64: "/9j/".into(),
    };
    assert_eq!(thumbnail.decoded_bytes().unwrap(), [255, 216, 255]);
    round_trip(&fetch);
    round_trip(&thumbnail);
}

#[test]
fn response_decode_result_uses_snake_case_wire_keys() {
    let begin = RpcResponse {
        id: "begin".into(),
        ok: Some(true),
        result: Some(json!({"upload_id": "u-1", "batch_id": BATCH, "chunk_bytes": 524_288})),
        error: None,
    };
    assert_eq!(
        begin.decode_result::<ChunkUploadBeginResult>().unwrap(),
        ChunkUploadBeginResult {
            upload_id: "u-1".into(),
            batch_id: BATCH.into(),
            chunk_bytes: 524_288
        }
    );

    let fetch = RpcResponse {
        id: "fetch".into(),
        ok: Some(true),
        result: Some(json!({
            "artifact_id": "a-1", "offset": 0, "total_bytes": 1, "revision": "r-1",
            "data_base64": "YQ==", "eof": true
        })),
        error: None,
    };
    assert_eq!(
        fetch
            .decode_result::<TerminalArtifactFetchResult>()
            .unwrap(),
        TerminalArtifactFetchResult {
            artifact_id: "a-1".into(),
            offset: 0,
            total_bytes: 1,
            revision: "r-1".into(),
            data_base64: "YQ==".into(),
            eof: true,
        }
    );
}

#[test]
fn artifact_response_is_not_a_push_frame() {
    let response = RpcResponse {
        id: "artifact-1".into(),
        ok: Some(true),
        result: Some(json!({"artifact_id": "a-1", "eof": true})),
        error: None,
    };
    let text = serde_json::to_string(&response).unwrap();
    assert!(serde_json::from_str::<PushFrame>(&text).is_err());
}

fn base64_of_len(raw_len: usize) -> String {
    ChunkUploadChunkRequest::new("u", 0, &vec![0; raw_len]).data_base64
}

// ---------------------------------------------------------------------------------------
// Boundary, null-vs-missing, and divergence tests. Expected values come from the Swift
// decoders in `Sources/SharedKit/ChunkUpload*.swift` and `TerminalArtifact*.swift` unless a
// test says it pins a documented divergence (`docs/porting-map.md`).
// ---------------------------------------------------------------------------------------

/// A copy of `base` with each `(key, value)` pair set.
fn overlay(base: Value, fields: &[(&str, Value)]) -> Value {
    let mut value = base;
    for (key, field) in fields {
        value[*key] = field.clone();
    }
    value
}

/// A copy of `base` without `key`.
fn without(base: Value, key: &str) -> Value {
    let mut value = base;
    value.as_object_mut().unwrap().remove(key);
    value
}

fn valid_begin() -> Value {
    serde_json::to_value(sample_begin()).unwrap()
}

fn valid_fetch_result() -> Value {
    json!({
        "artifact_id": "a", "offset": 0, "total_bytes": 1, "revision": "r",
        "data_base64": "AA==", "eof": true
    })
}

fn valid_thumbnail_result() -> Value {
    json!({
        "artifact_id": "a", "revision": "r", "dimension": 512, "width": 10, "height": 10,
        "mime_type": "image/png", "data_base64": "AA=="
    })
}

/// Decodes a value that must pass validation. Prints only the error, since some payloads
/// are megabytes of base64.
fn decode_ok<T: WireDecode>(value: Value) -> T {
    match T::from_wire(value) {
        Ok(decoded) => decoded,
        Err(e) => panic!("expected the payload to decode, got {e}"),
    }
}

/// Decodes a value that must fail contract validation.
fn decode_value_err<T: WireDecode + std::fmt::Debug>(value: Value) -> RemoteProtocolError {
    match T::from_wire(value) {
        Err(ProtoError::Contract(e)) => e,
        Err(other) => panic!("expected a contract error, got {other}"),
        Ok(decoded) => panic!("expected a contract error, but it decoded: {decoded:?}"),
    }
}

/// Checks one payload type at `limit - 1`, `limit`, and `limit + 1` raw bytes: the first two
/// must decode and the last must be rejected as too large.
fn assert_size_ceiling<T: WireDecode + std::fmt::Debug>(
    name: &str,
    limit: usize,
    build: impl Fn(String) -> Value,
    decoded_len: impl Fn(&T) -> usize,
) {
    for len in [limit - 1, limit] {
        let decoded = decode_ok::<T>(build(base64_of_len(len)));
        assert_eq!(decoded_len(&decoded), len, "{name} at {len} bytes");
    }
    assert_eq!(
        decode_value_err::<T>(build(base64_of_len(limit + 1))),
        RemoteProtocolError::ChunkTooLarge { max_bytes: limit },
        "{name} one byte over"
    );
}

#[test]
fn payloads_at_exactly_the_size_ceiling_are_accepted() {
    // `>` versus `>=` in a ceiling check would reject every full-size chunk.
    assert_size_ceiling::<ChunkUploadChunkRequest>(
        "upload chunk",
        ChunkUploadLimits::RAW_CHUNK_BYTES,
        |data| json!({"upload_id": "u", "offset": 0, "data_base64": data}),
        |request| request.decoded_bytes().unwrap().len(),
    );
    assert_size_ceiling::<TerminalArtifactFetchResult>(
        "fetch chunk",
        TerminalArtifactLimits::FETCH_CHUNK_BYTES,
        |data| overlay(valid_fetch_result(), &[("data_base64", json!(data))]),
        |result| result.decoded_bytes().unwrap().len(),
    );
    assert_size_ceiling::<TerminalArtifactThumbnailResult>(
        "thumbnail",
        TerminalArtifactLimits::MAX_THUMBNAIL_BYTES,
        |data| overlay(valid_thumbnail_result(), &[("data_base64", json!(data))]),
        |result| result.decoded_bytes().unwrap().len(),
    );
}

#[test]
fn thumbnail_payload_validation() {
    use RemoteProtocolError::InvalidBase64;
    assert_eq!(
        decode_err::<TerminalArtifactThumbnailResult>(
            r#"{"artifact_id":"a","revision":"r","dimension":512,"width":10,"height":10,"mime_type":"image/png","data_base64":"!!"}"#
        ),
        InvalidBase64
    );
    for bad in ["AA", "AA=", "AB==", " AA==", "AA==\n", "AA==AA=="] {
        assert_eq!(
            decode_value_err::<TerminalArtifactThumbnailResult>(overlay(
                valid_thumbnail_result(),
                &[("data_base64", json!(bad))]
            )),
            InvalidBase64,
            "{bad:?}"
        );
    }
    // Swift lets a thumbnail (and a fetch chunk) carry an empty payload; only a chunk
    // upload request insists on at least one byte.
    let empty = decode_ok::<TerminalArtifactThumbnailResult>(overlay(
        valid_thumbnail_result(),
        &[("data_base64", json!(""))],
    ));
    assert!(empty.decoded_bytes().unwrap().is_empty());
}

#[test]
fn single_file_batches_decode() {
    for bytes in [0_i64, 1, 4096, ChunkUploadLimits::MAX_FILE_BYTES] {
        let request = decode_ok::<ChunkUploadBeginRequest>(overlay(
            valid_begin(),
            &[
                ("bytes", json!(bytes)),
                ("batch_bytes", json!(bytes)),
                ("batch_file_count", json!(1)),
            ],
        ));
        assert_eq!(request.bytes, bytes);
        assert_eq!(request.batch_bytes, bytes);
        assert_eq!(request.batch_file_count, 1);
    }
    // One byte more than the batch total is the first invalid size.
    assert_eq!(
        decode_value_err::<ChunkUploadBeginRequest>(overlay(
            valid_begin(),
            &[("bytes", json!(5)), ("batch_bytes", json!(4))]
        )),
        RemoteProtocolError::InvalidField("batch_bytes".into())
    );
}

#[test]
fn fetch_result_accepts_an_empty_file() {
    let result = decode_ok::<TerminalArtifactFetchResult>(overlay(
        valid_fetch_result(),
        &[
            ("total_bytes", json!(0)),
            ("data_base64", json!("")),
            ("eof", json!(true)),
        ],
    ));
    assert_eq!(result.total_bytes, 0);
    assert!(result.eof);
    assert!(result.decoded_bytes().unwrap().is_empty());
}

#[test]
fn fetch_offsets_follow_swift_int_decoding() {
    use RemoteProtocolError::{InvalidField, NegativeOffset};
    let request = |offset: &str| format!(r#"{{"artifact_id":"a","offset":{offset}}}"#);

    assert_eq!(
        decode_err::<TerminalArtifactFetchRequest>(&request("-1")),
        NegativeOffset
    );
    assert_eq!(
        decode_err::<TerminalArtifactFetchRequest>(&request("-9223372036854775808")),
        NegativeOffset
    );
    for (text, expected) in [
        ("0", 0),
        ("9223372036854775807", i64::MAX),
        ("1e2", 100),
        ("100.0", 100),
        ("4096", 4096),
    ] {
        let decoded = decode_ok::<TerminalArtifactFetchRequest>(
            serde_json::from_str(&request(text)).unwrap(),
        );
        assert_eq!(decoded.offset, expected, "offset {text}");
    }
    // Not an Int: past i64::MAX, fractional, wrong type, or absent.
    for text in [
        "9223372036854775808",
        "18446744073709551615",
        "1.5",
        "1e300",
        r#""0""#,
        "true",
        "null",
        "[]",
    ] {
        assert_eq!(
            decode_err::<TerminalArtifactFetchRequest>(&request(text)),
            InvalidField("offset".into()),
            "offset {text}"
        );
    }
    assert_eq!(
        decode_err::<TerminalArtifactFetchRequest>(r#"{"artifact_id":"a"}"#),
        InvalidField("offset".into())
    );

    // The result and the chunk request share the integer rules.
    let result = |offset: &str| {
        serde_json::to_string(&valid_fetch_result())
            .unwrap()
            .replacen(r#""offset":0"#, &format!(r#""offset":{offset}"#), 1)
    };
    assert_eq!(
        decode_ok::<TerminalArtifactFetchResult>(serde_json::from_str(&result("1e2")).unwrap())
            .offset,
        100
    );
    assert_eq!(
        decode_err::<TerminalArtifactFetchResult>(&result("9223372036854775808")),
        InvalidField("offset".into())
    );
    assert_eq!(
        decode_err::<TerminalArtifactFetchResult>(&result("1.5")),
        InvalidField("offset".into())
    );
    let chunk =
        |offset: &str| format!(r#"{{"upload_id":"u","offset":{offset},"data_base64":"AA=="}}"#);
    assert_eq!(
        decode_ok::<ChunkUploadChunkRequest>(serde_json::from_str(&chunk("1e2")).unwrap()).offset,
        100
    );
    assert_eq!(
        decode_err::<ChunkUploadChunkRequest>(&chunk("9223372036854775808")),
        InvalidField("offset".into())
    );
}

#[test]
fn thumbnail_dimension_bounds_hold_for_request_and_result() {
    use RemoteProtocolError::InvalidThumbnailDimension;
    let request = |dimension: Value| json!({"artifact_id": "a", "dimension": dimension});
    let result = |dimension: Value| overlay(valid_thumbnail_result(), &[("dimension", dimension)]);

    for dimension in [64_i64, 65, 512, 1023, 1024] {
        assert_eq!(
            decode_ok::<TerminalArtifactThumbnailRequest>(request(json!(dimension))).dimension,
            dimension
        );
        assert_eq!(
            decode_ok::<TerminalArtifactThumbnailResult>(result(json!(dimension))).dimension,
            dimension
        );
    }
    for dimension in [
        json!(63),
        json!(0),
        json!(-64),
        json!(1025),
        json!(2048),
        json!(i64::MAX),
        json!(512.5),
        json!("512"),
        json!(null),
        json!(true),
    ] {
        assert_eq!(
            decode_value_err::<TerminalArtifactThumbnailRequest>(request(dimension.clone())),
            InvalidThumbnailDimension,
            "request {dimension}"
        );
        assert_eq!(
            decode_value_err::<TerminalArtifactThumbnailResult>(result(dimension.clone())),
            InvalidThumbnailDimension,
            "result {dimension}"
        );
    }
    // A missing dimension is the same error, not a missing-field error.
    assert_eq!(
        decode_value_err::<TerminalArtifactThumbnailRequest>(json!({"artifact_id": "a"})),
        InvalidThumbnailDimension
    );
    assert_eq!(
        decode_value_err::<TerminalArtifactThumbnailResult>(without(
            valid_thumbnail_result(),
            "dimension"
        )),
        InvalidThumbnailDimension
    );
}

#[test]
fn thumbnail_request_defaults_to_the_default_dimension() {
    let request = TerminalArtifactThumbnailRequest::new("a");
    assert_eq!(request.artifact_id, "a");
    assert_eq!(request.dimension, 512);
    assert_eq!(
        request.dimension,
        TerminalArtifactLimits::DEFAULT_THUMBNAIL_DIMENSION
    );
}

#[test]
fn batch_id_follows_swift_validation() {
    use RemoteProtocolError::InvalidField;
    let with_batch_id = |id: &str| overlay(valid_begin(), &[("batch_id", json!(id))]);

    // Controls below 0x20 and DEL anywhere, edge whitespace of any Unicode kind (Swift trims
    // `.whitespacesAndNewlines`: Zs, Zl, Zp, U+0009-U+000D, U+0085), and more than 128 UTF-8
    // bytes. 43 Hangul syllables are 129 bytes, though only 43 characters.
    let too_long = "한".repeat(43);
    assert_eq!(too_long.len(), 129);
    let invalid = [
        "a\u{1b}b",
        "a\tb",
        "a\0b",
        "a\u{1f}b",
        "a\u{7f}b",
        "\u{1b}",
        too_long.as_str(),
        "\u{a0}abc",
        "abc\u{3000}",
        "\u{85}abc",
        "abc\u{2028}",
        "\u{2003}abc",
        "abc\u{1680}",
        "abc\u{202f}",
        " abc",
        "abc ",
    ];
    for id in invalid {
        assert_eq!(
            decode_value_err::<ChunkUploadBeginRequest>(with_batch_id(id)),
            InvalidField("batch_id".into()),
            "{id:?}"
        );
    }

    // 42 syllables and two ASCII letters are exactly 128 bytes. The C1 control U+009B is
    // above 0x20, so Swift accepts it, and so does the port. Whitespace inside the id is fine.
    let at_limit = format!("{}xx", "한".repeat(42));
    assert_eq!(at_limit.len(), 128);
    for id in [
        at_limit.as_str(),
        "a\u{9b}b",
        "a b",
        "a\u{a0}b",
        "a\u{3000}b",
        "한",
        "~",
    ] {
        let decoded = decode_ok::<ChunkUploadBeginRequest>(with_batch_id(id));
        assert_eq!(decoded.batch_id, id);
    }
}

#[test]
fn null_values_are_invalid_and_missing_keys_depend_on_the_field() {
    use RemoteProtocolError::{InvalidField, MissingField};
    let begin = |fields: &[(&str, Value)]| {
        decode_value_err::<ChunkUploadBeginRequest>(overlay(valid_begin(), fields))
    };

    // Swift's `contains` is true for an explicit null, so null reaches the type check and
    // fails as an invalid field. A fully absent key fails as missing only where Swift says so.
    for key in [
        "batch_id",
        "filename",
        "mime_type",
        "bytes",
        "sha256",
        "batch_file_count",
        "batch_bytes",
    ] {
        assert_eq!(
            begin(&[(key, json!(null))]),
            InvalidField(key.into()),
            "null {key}"
        );
    }
    for (key, expected) in [
        ("batch_id", MissingField("batch_id".into())),
        ("filename", MissingField("filename".into())),
        ("mime_type", MissingField("mime_type".into())),
        ("bytes", MissingField("bytes".into())),
        ("sha256", InvalidField("sha256".into())),
        ("batch_file_count", InvalidField("batch_file_count".into())),
        ("batch_bytes", InvalidField("batch_bytes".into())),
    ] {
        assert_eq!(
            decode_value_err::<ChunkUploadBeginRequest>(without(valid_begin(), key)),
            expected,
            "missing {key}"
        );
    }

    // Chunk, fetch, and thumbnail ids: empty, null, and wrong-typed are all "missing".
    for upload_id in [json!(""), json!(null), json!(5)] {
        assert_eq!(
            decode_value_err::<ChunkUploadChunkRequest>(
                json!({"upload_id": upload_id, "offset": 0, "data_base64": "AA=="})
            ),
            MissingField("upload_id".into()),
            "{upload_id}"
        );
    }
    for artifact_id in [json!(""), json!(null), json!(5)] {
        assert_eq!(
            decode_value_err::<TerminalArtifactFetchRequest>(
                json!({"artifact_id": artifact_id, "offset": 0})
            ),
            MissingField("artifact_id".into()),
            "{artifact_id}"
        );
        assert_eq!(
            decode_value_err::<TerminalArtifactThumbnailRequest>(
                json!({"artifact_id": artifact_id, "dimension": 512})
            ),
            MissingField("artifact_id".into()),
            "{artifact_id}"
        );
    }
    // The chunk's other fields: a null offset is invalid, a null payload is missing.
    assert_eq!(
        decode_value_err::<ChunkUploadChunkRequest>(
            json!({"upload_id": "u", "offset": null, "data_base64": "AA=="})
        ),
        InvalidField("offset".into())
    );
    assert_eq!(
        decode_value_err::<ChunkUploadChunkRequest>(
            json!({"upload_id": "u", "offset": 0, "data_base64": null})
        ),
        MissingField("data_base64".into())
    );
}

#[test]
fn documented_divergences_from_swift_are_pinned() {
    use RemoteProtocolError::{InvalidField, MissingField};

    // Divergence 2: camelCase keys are not accepted for remote-file types, although Swift's
    // `convertFromSnakeCase` decoder would take them.
    let camel = json!({
        "artifactId": "a", "offset": 0, "total_bytes": 1, "revision": "r",
        "data_base64": "AA==", "eof": true
    });
    assert_eq!(
        decode_value_err::<TerminalArtifactFetchResult>(camel),
        MissingField("artifact_id".into())
    );
    assert_eq!(
        decode_value_err::<ChunkUploadBeginRequest>(json!({"batchId": BATCH})),
        MissingField("batch_id".into())
    );

    // Divergence 3: sha256 is ASCII hex. Swift's `isHexDigit` also accepts fullwidth digits,
    // so 64 fullwidth "ａ" would pass there.
    let fullwidth = "\u{ff41}".repeat(64);
    assert_eq!(
        decode_value_err::<ChunkUploadBeginRequest>(overlay(
            valid_begin(),
            &[("sha256", json!(fullwidth))]
        )),
        InvalidField("sha256".into())
    );
    // 64 characters that are not 64 bytes.
    let mixed = format!("{}{}", "a".repeat(32), "\u{ff41}".repeat(16));
    assert_eq!(
        decode_value_err::<ChunkUploadBeginRequest>(overlay(
            valid_begin(),
            &[("sha256", json!(mixed))]
        )),
        InvalidField("sha256".into())
    );
    // Upper and lower case ASCII hex are both fine.
    for sha in [
        "A".repeat(64),
        "0123456789abcdefABCDEF0123456789abcdefABCDEF0123456789abcdef0123".to_owned(),
    ] {
        assert_eq!(sha.len(), 64);
        assert_eq!(
            decode_ok::<ChunkUploadBeginRequest>(overlay(valid_begin(), &[("sha256", json!(sha))]))
                .sha256,
            sha
        );
    }
}
