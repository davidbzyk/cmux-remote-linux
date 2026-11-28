//! Property tests. Everything the relay sends is untrusted input, so decoders and the diff
//! applier must never panic, whatever arrives.

// Integration-test helpers panic on failure by design; clippy's test allowances only
// cover `#[test]` functions themselves.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cmux_proto::artifact::{TerminalArtifactFetchResult, TerminalArtifactThumbnailResult};
use cmux_proto::inbox;
use cmux_proto::upload::{ChunkUploadBeginRequest, ChunkUploadChunkRequest};
use cmux_proto::{
    CursorPos, DiffOp, EventCategory, EventFrame, Key, KeyModifier, PushFrame, Screen, WireDecode,
    diff, hasher,
};
use proptest::prelude::*;
use serde_json::Value;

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
            .prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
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
    fn apply_inverts_compute_unless_rows_shrink(a in arb_screen(), b in arb_screen()) {
        prop_assume!(b.rows.len() >= a.rows.len());
        let mut patched = a.clone();
        diff::apply(&diff::compute(&a, &b), &mut patched).unwrap();
        prop_assert_eq!(&patched.rows, &b.rows);
        prop_assert_eq!(patched.cursor, b.cursor);
        prop_assert_eq!(hasher::hash(&patched), hasher::hash(&b));
    }

    #[test]
    fn apply_never_panics_and_is_atomic(s in arb_screen(), ops in prop::collection::vec(arb_op(), 0..12)) {
        let mut patched = s.clone();
        match diff::apply(&ops, &mut patched) {
            Ok(()) => prop_assert!(patched.rows.len() <= diff::MAX_ROWS),
            Err(_) => prop_assert_eq!(patched, s),
        }
    }

    #[test]
    fn push_frame_decoding_never_panics(value in arb_json()) {
        let _ = serde_json::from_value::<PushFrame>(value);
    }

    #[test]
    fn push_frame_text_decoding_never_panics(text in "\\PC{0,64}") {
        let _ = serde_json::from_str::<PushFrame>(&text);
    }

    #[test]
    fn validated_decoders_never_panic(value in arb_json()) {
        let _ = ChunkUploadBeginRequest::from_wire(value.clone());
        let _ = ChunkUploadChunkRequest::from_wire(value.clone());
        let _ = TerminalArtifactFetchResult::from_wire(value.clone());
        let _ = TerminalArtifactThumbnailResult::from_wire(value);
    }

    #[test]
    fn inbox_classification_never_panics_and_is_consistent(
        payload in arb_json(),
        name in "[a-z._-]{0,20}",
        category in prop_oneof![
            Just(EventCategory::Notification), Just(EventCategory::Hook),
            Just(EventCategory::Agent), Just(EventCategory::Unknown),
        ],
    ) {
        let event = EventFrame { category, name, payload };
        let is_inbox = inbox::is_inbox_event(&event);
        let record = inbox::record_from_event(&event, 1, || "r".into());
        if !is_inbox {
            prop_assert!(record.is_none());
        }
        if inbox::requires_user_input(&event) {
            prop_assert!(is_inbox);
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
