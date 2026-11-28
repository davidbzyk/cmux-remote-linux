//! Property tests. Everything the relay sends is untrusted input, so decoders and the diff
//! applier must never panic, whatever arrives.

// Integration-test helpers panic on failure by design; clippy's test allowances only
// cover `#[test]` functions themselves.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cmux_proto::artifact::{
    TerminalArtifactFetchResult, TerminalArtifactLimits, TerminalArtifactThumbnailResult,
};
use cmux_proto::inbox;
use cmux_proto::upload::{ChunkUploadBeginRequest, ChunkUploadChunkRequest, ChunkUploadLimits};
use cmux_proto::{
    CursorPos, DiffOp, EventCategory, EventFrame, Key, KeyModifier, PushFrame, Screen, WireDecode,
    diff, hasher,
};
use proptest::prelude::*;
use serde_json::{Value, json};

fn arb_json() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(Value::from),
        any::<f64>()
            .prop_filter("finite", |f| f.is_finite())
            .prop_map(Value::from),
        "[a-z_ -]{0,12}".prop_map(Value::String),
        prop_oneof![
            Just("needs input"),
            Just("claude"),
            Just("codex"),
            Just("approval required"),
            Just("notification.created"),
            Just("workspace_id"),
            Just("AA=="),
        ]
        .prop_map(|s| Value::String(s.to_owned())),
    ];
    leaf.prop_recursive(3, 32, 6, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..6).prop_map(Value::Array),
            arb_object_of(inner),
        ]
    })
}

/// A JSON object whose keys are biased toward the ones the decoders read.
fn arb_object_of(inner: impl Strategy<Value = Value>) -> impl Strategy<Value = Value> {
    prop::collection::btree_map(
        prop_oneof![
            "[a-z_]{1,10}",
            Just("type".to_owned()),
            Just("title".to_owned()),
            Just("ts".to_owned()),
            Just("id".to_owned()),
            Just("workspace_id".to_owned()),
            Just("details".to_owned()),
            Just("offset".to_owned()),
            Just("data_base64".to_owned()),
            Just("artifact_id".to_owned()),
        ],
        inner,
        0..6,
    )
    .prop_map(|m| Value::Object(m.into_iter().collect()))
}

fn arb_json_object() -> impl Strategy<Value = Value> {
    arb_object_of(arb_json())
}

/// Canonical base64 of `len` zero bytes.
fn base64_of_len(len: usize) -> String {
    ChunkUploadChunkRequest::new("u", 0, &vec![0; len]).data_base64
}

/// A replacement for one field of a valid payload. Mostly values that are close to valid, so
/// the inner checks (ranges, base64, size ceilings) run instead of every case failing on the
/// first type check.
fn arb_field_value() -> impl Strategy<Value = Value> {
    let edge_ints = prop_oneof![
        Just(json!(-1)),
        Just(json!(0)),
        Just(json!(1)),
        Just(json!(10)),
        Just(json!(11)),
        Just(json!(63)),
        Just(json!(64)),
        Just(json!(1024)),
        Just(json!(1025)),
        Just(json!(100 * 1024 * 1024)),
        Just(json!(100 * 1024 * 1024 + 1)),
        Just(json!(250 * 1024 * 1024)),
        Just(json!(250 * 1024 * 1024 + 1)),
        Just(json!(i64::MAX)),
        Just(json!(i64::MIN)),
        Just(json!(9_223_372_036_854_775_808_u64)),
        Just(json!(9_223_372_036_854_775_808.0_f64)),
        Just(json!(1e2)),
        Just(json!(1.5)),
    ];
    let strings = prop_oneof![
        Just(json!("")),
        Just(json!(" x")),
        Just(json!("x ")),
        Just(json!("a".repeat(64))),
        Just(json!("A".repeat(64))),
        Just(json!("g".repeat(64))),
        Just(json!("\u{ff41}".repeat(64))),
        Just(json!("a\u{1b}b")),
        Just(json!("\u{a0}a")),
        Just(json!("한".repeat(43))),
        Just(json!("한".repeat(42) + "xx")),
        Just(json!("!!")),
        Just(json!("AA")),
    ];
    // Canonical base64 of random bytes, with and without damage.
    let base64 = prop::collection::vec(any::<u8>(), 0..48).prop_flat_map(|bytes| {
        let text = ChunkUploadChunkRequest::new("u", 0, &bytes).data_base64;
        let damaged = [
            text.clone(),
            format!("{text}="),
            text.trim_end_matches('=').to_owned(),
            format!("{text}\n"),
        ];
        prop::sample::select(damaged.to_vec()).prop_map(Value::String)
    });
    // Payloads sitting on and just past each size ceiling. These are megabytes of base64, so
    // they are rare.
    let ceilings = [
        ChunkUploadLimits::RAW_CHUNK_BYTES,
        TerminalArtifactLimits::FETCH_CHUNK_BYTES,
        TerminalArtifactLimits::MAX_THUMBNAIL_BYTES,
    ];
    let at_ceiling = (0..ceilings.len(), -1_i64..=1).prop_map(move |(which, delta)| {
        let len = ceilings[which].saturating_add_signed(isize::try_from(delta).unwrap());
        Value::String(base64_of_len(len))
    });
    prop_oneof![
        6 => arb_json(),
        4 => edge_ints,
        2 => any::<i64>().prop_map(Value::from),
        2 => (-5_i64..2100).prop_map(Value::from),
        4 => strings,
        4 => base64,
        1 => at_ceiling,
    ]
}

/// Replaces (or, with `None`, removes) one field of `value`, found by following `picks`
/// through objects and arrays. Odd follow-up picks descend into a container child.
fn replace_somewhere(value: &mut Value, picks: &[usize], replacement: Option<Value>) {
    let Some((&pick, rest)) = picks.split_first() else {
        return;
    };
    let descend = rest.first().is_some_and(|p| p % 2 == 1);
    match value {
        Value::Object(map) => {
            let keys: Vec<String> = map.keys().cloned().collect();
            let Some(key) = keys.get(pick % keys.len().max(1)).cloned() else {
                return;
            };
            let child_is_container =
                matches!(map.get(&key), Some(Value::Object(_) | Value::Array(_)));
            if descend && child_is_container {
                if let Some(child) = map.get_mut(&key) {
                    replace_somewhere(child, &rest[1..], replacement);
                }
            } else if let Some(new) = replacement {
                map.insert(key, new);
            } else {
                map.remove(&key);
            }
        }
        Value::Array(items) => {
            let index = pick % items.len().max(1);
            let child_is_container =
                matches!(items.get(index), Some(Value::Object(_) | Value::Array(_)));
            if descend && child_is_container {
                if let Some(child) = items.get_mut(index) {
                    replace_somewhere(child, &rest[1..], replacement);
                }
            } else if let Some(new) = replacement {
                if let Some(slot) = items.get_mut(index) {
                    *slot = new;
                }
            } else if index < items.len() {
                items.remove(index);
            }
        }
        _ => {}
    }
}

fn valid_begin() -> Value {
    json!({
        "batch_id": "batch-1", "filename": "f.txt", "mime_type": "text/plain", "bytes": 10,
        "sha256": "a".repeat(64), "batch_file_count": 1, "batch_bytes": 10
    })
}

fn valid_chunk() -> Value {
    json!({"upload_id": "u", "offset": 0, "data_base64": "AA=="})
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

fn valid_push_frames() -> Vec<Value> {
    vec![
        json!({"type": "screen.full", "surface_id": "s", "rev": 1, "rows": ["a", "b"],
               "cols": 80, "rowsCount": 2, "cursor": {"x": 0, "y": 1}}),
        json!({"type": "screen.diff", "surface_id": "s", "rev": 2,
               "ops": [{"op": "row", "y": 0, "text": "x"}, {"op": "cursor", "x": 1, "y": 0},
                       {"op": "clear"}]}),
        json!({"type": "screen.checksum", "surface_id": "s", "rev": 3, "hash": "0123456789abcdef"}),
        json!({"type": "event", "category": "notification", "name": "notification.created",
               "payload": {"title": "t", "details": {"id": "d"}}}),
        json!({"type": "ping", "ts": 1}),
        json!({"type": "pong", "ts": 2}),
    ]
}

fn arb_screen() -> impl Strategy<Value = Screen> {
    (
        prop::collection::vec("[a-c ]{0,4}", 0..8),
        -2_i64..10,
        -2_i64..10,
    )
        .prop_map(|(rows, x, y)| Screen {
            rev: 0,
            rows,
            cols: 80,
            cursor: CursorPos::new(x, y),
        })
}

/// A screen and an edited copy: some rows replaced, rows maybe appended, the cursor and the
/// column count maybe changed. The copy never has fewer rows, so (unlike two independent
/// screens) almost every pair is usable.
fn arb_edited_pair() -> impl Strategy<Value = (Screen, Screen)> {
    (
        arb_screen(),
        prop::collection::vec(prop::option::of("[a-c ]{0,4}"), 0..8),
        prop::collection::vec("[a-c ]{0,4}", 0..4),
        prop::option::of((-2_i64..10, -2_i64..10)),
        prop::option::of(1_i64..200),
    )
        .prop_map(|(a, edits, appended, cursor, cols)| {
            let mut b = a.clone();
            for (row, edit) in b.rows.iter_mut().zip(edits) {
                if let Some(text) = edit {
                    *row = text;
                }
            }
            b.rows.extend(appended);
            if let Some((x, y)) = cursor {
                b.cursor = CursorPos::new(x, y);
            }
            if let Some(cols) = cols {
                b.cols = cols;
            }
            (a, b)
        })
}

fn arb_op() -> impl Strategy<Value = DiffOp> {
    prop_oneof![
        Just(DiffOp::Clear),
        (any::<i64>(), "[a-z]{0,3}").prop_map(|(y, text)| DiffOp::Row { y, text }),
        (0_i64..64, "[a-z]{0,3}").prop_map(|(y, text)| DiffOp::Row { y, text }),
        (any::<i64>(), any::<i64>()).prop_map(|(x, y)| DiffOp::Cursor { x, y }),
    ]
}

fn arb_modifiers() -> impl Strategy<Value = Vec<KeyModifier>> {
    prop::collection::vec(
        prop_oneof![
            Just(KeyModifier::Ctrl),
            Just(KeyModifier::Alt),
            Just(KeyModifier::Shift),
            Just(KeyModifier::Cmd),
        ],
        1..4,
    )
}

proptest! {
    /// `clear` keeps the row count, so a diff cannot shrink a screen. The relay never relies
    /// on that: any row-count or column change goes out as `screen.full`
    /// (`RelayCore/Session.swift`, `requiresFullReset`). Growth still round-trips.
    #[test]
    fn apply_inverts_compute_when_rows_do_not_shrink((a, b) in arb_edited_pair()) {
        let ops = diff::compute(&a, &b);
        let mut patched = a.clone();
        diff::apply(&ops, &mut patched).unwrap();
        prop_assert_eq!(&patched.rows, &b.rows);
        prop_assert_eq!(patched.cursor, b.cursor);
        prop_assert_eq!(hasher::hash(&patched), hasher::hash(&b));
        // Geometry never rides on a diff: `cols` neither changes the ops nor the applied screen.
        prop_assert_eq!(patched.cols, a.cols);
        prop_assert_eq!(ops.is_empty(), a.rows == b.rows && a.cursor == b.cursor);
    }

    #[test]
    fn apply_never_panics_and_is_atomic(s in arb_screen(), ops in prop::collection::vec(arb_op(), 0..12)) {
        let mut patched = s.clone();
        match diff::apply(&ops, &mut patched) {
            Ok(()) => prop_assert!(patched.rows.len() <= diff::MAX_ROWS),
            Err(_) => prop_assert_eq!(patched, s),
        }
    }

    /// Starts from a valid frame and damages one field, so decoding gets past the `type` tag.
    #[test]
    fn push_frame_decoding_never_panics(
        which in 0_usize..6,
        picks in prop::collection::vec(any::<usize>(), 3),
        replacement in prop::option::weighted(0.9, arb_field_value()),
    ) {
        let mut value = valid_push_frames()[which].clone();
        replace_somewhere(&mut value, &picks, replacement);
        if let Ok(frame) = serde_json::from_value::<PushFrame>(value) {
            // A frame that decodes encodes back to something that decodes to the same frame.
            let again = serde_json::from_value::<PushFrame>(serde_json::to_value(&frame).unwrap());
            prop_assert_eq!(again.as_ref().ok(), Some(&frame));
            match frame {
                PushFrame::ScreenFull(full) => {
                    if let Ok(screen) = full.into_screen() {
                        prop_assert!(screen.rows.len() <= diff::MAX_ROWS);
                    }
                }
                PushFrame::ScreenDiff(d) => {
                    let mut screen = Screen {
                        rev: 0,
                        rows: vec!["a".into()],
                        cols: 1,
                        cursor: CursorPos::HIDDEN,
                    };
                    let _ = diff::apply(&d.ops, &mut screen);
                    prop_assert!(screen.rows.len() <= diff::MAX_ROWS);
                }
                _ => {}
            }
        }
    }

    #[test]
    fn push_frame_decoding_never_panics_on_arbitrary_json(value in arb_json()) {
        let _ = serde_json::from_value::<PushFrame>(value);
    }

    #[test]
    fn push_frame_text_decoding_never_panics(text in "\\PC{0,64}") {
        let _ = serde_json::from_str::<PushFrame>(&text);
    }

    /// Starts from a valid payload for each decoder and damages one field. Whatever decodes
    /// must honour the contract's limits.
    #[test]
    fn validated_decoders_never_panic(
        picks in prop::collection::vec(any::<usize>(), 3),
        replacement in prop::option::weighted(0.9, arb_field_value()),
    ) {
        let damaged = |base: Value| {
            let mut value = base;
            replace_somewhere(&mut value, &picks, replacement.clone());
            value
        };

        if let Ok(begin) = ChunkUploadBeginRequest::from_wire(damaged(valid_begin())) {
            prop_assert!(begin.batch_id == begin.batch_id.trim() && !begin.batch_id.is_empty());
            prop_assert!(begin.batch_id.len() <= 128);
            prop_assert!(!begin.batch_id.chars().any(|c| u32::from(c) < 0x20 || u32::from(c) == 0x7f));
            prop_assert!(!begin.filename.is_empty() && !begin.mime_type.is_empty());
            prop_assert!((0..=ChunkUploadLimits::MAX_FILE_BYTES).contains(&begin.bytes));
            prop_assert!((1..=ChunkUploadLimits::MAX_BATCH_FILES).contains(&begin.batch_file_count));
            prop_assert!(begin.bytes <= begin.batch_bytes);
            prop_assert!(begin.batch_bytes <= ChunkUploadLimits::MAX_BATCH_BYTES);
            prop_assert!(begin.sha256.len() == 64 && begin.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
        }

        if let Ok(chunk) = ChunkUploadChunkRequest::from_wire(damaged(valid_chunk())) {
            let data = chunk.decoded_bytes().unwrap();
            prop_assert!(!data.is_empty() && data.len() <= ChunkUploadLimits::RAW_CHUNK_BYTES);
            prop_assert!(chunk.offset >= 0 && !chunk.upload_id.is_empty());
        }

        if let Ok(fetch) = TerminalArtifactFetchResult::from_wire(damaged(valid_fetch_result())) {
            let data = fetch.decoded_bytes().unwrap();
            prop_assert!(data.len() <= TerminalArtifactLimits::FETCH_CHUNK_BYTES);
            prop_assert!(fetch.offset >= 0 && fetch.total_bytes >= 0);
            prop_assert!(!fetch.artifact_id.is_empty() && !fetch.revision.is_empty());
        }

        if let Ok(thumbnail) = TerminalArtifactThumbnailResult::from_wire(damaged(valid_thumbnail_result())) {
            let data = thumbnail.decoded_bytes().unwrap();
            prop_assert!(data.len() <= TerminalArtifactLimits::MAX_THUMBNAIL_BYTES);
            let dimensions = TerminalArtifactLimits::MIN_THUMBNAIL_DIMENSION
                ..=TerminalArtifactLimits::MAX_THUMBNAIL_DIMENSION;
            prop_assert!(dimensions.contains(&thumbnail.dimension));
            prop_assert!(thumbnail.width > 0 && thumbnail.height > 0);
            prop_assert!(!thumbnail.mime_type.is_empty() && !thumbnail.revision.is_empty());
        }
    }

    #[test]
    fn validated_decoders_never_panic_on_arbitrary_json(value in arb_json()) {
        let _ = ChunkUploadBeginRequest::from_wire(value.clone());
        let _ = ChunkUploadChunkRequest::from_wire(value.clone());
        let _ = TerminalArtifactFetchResult::from_wire(value.clone());
        let _ = TerminalArtifactThumbnailResult::from_wire(value);
    }

    #[test]
    fn inbox_classification_never_panics_and_is_consistent(
        payload in prop_oneof![arb_json(), arb_json_object()],
        name in "[a-z._-]{0,20}",
        category in prop_oneof![
            Just(EventCategory::Notification), Just(EventCategory::Hook),
            Just(EventCategory::Agent), Just(EventCategory::Unknown),
        ],
    ) {
        let object_payload = payload.is_object();
        let event = EventFrame { category, name, payload };
        let is_inbox = inbox::is_inbox_event(&event);
        let record = inbox::record_from_event(&event, 1, || "r".into());
        if !is_inbox {
            prop_assert!(record.is_none());
        }
        if inbox::requires_user_input(&event) {
            prop_assert!(is_inbox);
        }
        // An inbox event with an object payload always yields a record; only a payload that
        // is not an object can be an inbox event with nothing to build from.
        if is_inbox && object_payload {
            prop_assert!(record.is_some());
        }
    }

    #[test]
    fn modified_keys_round_trip(name in "[a-z0-9\\[\\]]{1,6}", mods in arb_modifiers()) {
        let key = Key::named(name, mods);
        prop_assert_eq!(Key::decode(&key.encode()), Some(key));
    }

    #[test]
    fn key_decoding_never_panics(text in "\\PC{0,24}") {
        let _ = Key::decode(&text);
    }
}

/// Swift's `split(separator: "+")` drops empty pieces, so a trailing `+` after a name is
/// ignored: `"ctrl++"` is the single piece `ctrl`, which has no modifiers and no special
/// meaning, so it is the plain named key `ctrl`.
#[test]
fn doubled_trailing_plus_decodes_as_the_plain_named_key() {
    assert_eq!(Key::decode("ctrl++"), Some(Key::named("ctrl", [])));
    assert_eq!(Key::decode("ctrl+"), Some(Key::named("ctrl", [])));
    assert_eq!(Key::decode("+ctrl"), Some(Key::named("ctrl", [])));
    assert_eq!(
        Key::decode("ctrl++").map(|k| k.encode()),
        Some("ctrl".into())
    );
}
