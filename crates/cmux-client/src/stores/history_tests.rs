//! Tests for the surface store's history read, a Linux addition that needs the relay fork
//! (`docs/specs/0008-terminal-history.md`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use cmux_proto::RpcResponse;
use cmux_proto::diff::MAX_ROWS;
use serde_json::{Value, json};

use super::*;
use crate::ChangeNotifier;
use crate::rpc::{RpcCallError, RpcDispatch};
use crate::test_support::{Call, error_response, ok_response};
use crate::util::BoxFuture;

/// How the test relay answers one method.
#[derive(Clone)]
enum Answer {
    Result(Value),
    Error(&'static str),
    Lost,
}

/// A relay that answers each method from a table and records every call.
#[derive(Default)]
struct HistoryRpc {
    answers: Mutex<HashMap<&'static str, Answer>>,
    calls: Mutex<Vec<Call>>,
}

impl HistoryRpc {
    fn answer(&self, method: &'static str, answer: Answer) {
        self.answers.lock().unwrap().insert(method, answer);
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    fn methods(&self) -> Vec<String> {
        self.calls().into_iter().map(|(method, _)| method).collect()
    }

    fn clear(&self) {
        self.calls.lock().unwrap().clear();
    }
}

impl RpcDispatch for HistoryRpc {
    fn call<'a>(
        &'a self,
        method: &'a str,
        params: Value,
    ) -> BoxFuture<'a, Result<RpcResponse, RpcCallError>> {
        self.calls.lock().unwrap().push((method.to_owned(), params));
        let answer = self.answers.lock().unwrap().get(method).cloned();
        Box::pin(async move {
            match answer {
                Some(Answer::Result(result)) => Ok(ok_response(result)),
                Some(Answer::Error(code)) => Ok(error_response(code, "refused")),
                Some(Answer::Lost) => Err(RpcCallError::Closed),
                None => Ok(error_response("method_not_found", "unknown method")),
            }
        })
    }
}

fn capabilities(list: &[&str]) -> Answer {
    Answer::Result(json!({ "capabilities": list }))
}

fn history(surface_id: &str, rows: &[&str]) -> Answer {
    Answer::Result(json!({
        "surface_id": surface_id, "rows": rows, "cols": 80,
        "scrollback_rows": rows.len().saturating_sub(1), "truncated": false
    }))
}

fn store_with(rpc: &Arc<HistoryRpc>) -> SurfaceStore {
    SurfaceStore::new(rpc.clone(), ChangeNotifier::none())
}

/// A relay that lists `terminal.history.v1` and answers the read for `S`.
fn supporting_relay(rows: &[&str]) -> Arc<HistoryRpc> {
    let rpc = Arc::new(HistoryRpc::default());
    rpc.answer("host.capabilities", capabilities(&["terminal.history.v1"]));
    rpc.answer("surface.read_history", history("S", rows));
    rpc
}

#[tokio::test]
async fn history_asks_for_the_capabilities_once_then_reads_two_thousand_lines() {
    let rpc = supporting_relay(&["old", "\u{1b}[31mred\u{1b}[0m", "$ now"]);
    let store = store_with(&rpc);
    assert_eq!(store.history_support(), HistorySupport::Unknown);

    let history = store.read_history("W", "S").await.unwrap();

    assert_eq!(
        rpc.calls(),
        vec![
            ("host.capabilities".to_owned(), json!({})),
            (
                "surface.read_history".to_owned(),
                json!({"workspace_id": "W", "surface_id": "S", "lines": 2000})
            ),
        ]
    );
    assert_eq!(history.rows, ["old", "\u{1b}[31mred\u{1b}[0m", "$ now"]);
    assert_eq!(history.cols, 80);
    assert_eq!(history.scrollback_rows, Some(2));
    assert!(!history.truncated);
    assert_eq!(store.history_support(), HistorySupport::Supported);

    rpc.clear();
    store.read_history("W", "S").await.unwrap();
    assert_eq!(rpc.methods(), ["surface.read_history"]);
}

/// A safety guard: the store keeps at most `MAX_ROWS` rows, the newest, and recounts the
/// scrollback rows left, as the relay does when it drops rows for its byte budget.
#[tokio::test]
async fn history_keeps_the_newest_rows_within_the_row_cap() {
    let rows: Vec<String> = (0..MAX_ROWS + 5).map(|n| format!("row-{n}")).collect();
    let rpc = supporting_relay(&[]);
    rpc.answer(
        "surface.read_history",
        Answer::Result(json!({
            "surface_id": "S", "rows": rows, "cols": 80,
            "scrollback_rows": MAX_ROWS + 3, "truncated": false
        })),
    );
    let history = store_with(&rpc).read_history("W", "S").await.unwrap();
    assert_eq!(history.rows.len(), MAX_ROWS);
    assert_eq!(history.rows[0], "row-5");
    assert_eq!(history.rows[MAX_ROWS - 1], format!("row-{}", MAX_ROWS + 4));
    assert!(history.truncated);
    assert_eq!(
        history.scrollback_rows,
        Some(i64::try_from(MAX_ROWS - 2).unwrap())
    );
}

#[tokio::test]
async fn a_relay_without_the_capability_is_unsupported_and_never_read() {
    let rpc = Arc::new(HistoryRpc::default());
    rpc.answer("host.capabilities", capabilities(&["file.upload.v2"]));
    let store = store_with(&rpc);

    assert_eq!(
        store.read_history("W", "S").await,
        Err(HistoryError::Unsupported)
    );
    assert_eq!(rpc.methods(), ["host.capabilities"]);
    assert_eq!(store.history_support(), HistorySupport::Unsupported);

    rpc.clear();
    assert_eq!(
        store.read_history("W", "S").await,
        Err(HistoryError::Unsupported)
    );
    assert!(rpc.calls().is_empty(), "a known answer is not asked again");
}

/// A relay too old to know `host.capabilities` lacks history too.
#[tokio::test]
async fn a_relay_without_host_capabilities_is_unsupported() {
    let rpc = Arc::new(HistoryRpc::default());
    rpc.answer("host.capabilities", Answer::Error("method_not_found"));
    let store = store_with(&rpc);
    assert_eq!(
        store.read_history("W", "S").await,
        Err(HistoryError::Unsupported)
    );
    assert_eq!(store.history_support(), HistorySupport::Unsupported);
}

/// Only an answer without the capability, or `method_not_found`, turns history off. A probe
/// that fails another way (refused, malformed) says nothing about the relay: the read fails
/// with the code, support stays unknown, and the next read asks again. Swift's
/// `RemoteFileFeatureCoordinator` reads any failed answer as no capabilities instead.
#[tokio::test]
async fn a_failed_probe_leaves_the_support_unknown_and_the_next_read_asks_again() {
    for (answer, reason) in [
        (Answer::Error("offline"), "offline"),
        (Answer::Error("rate_limited"), "rate_limited"),
        (Answer::Result(json!({})), "unexpected result"),
    ] {
        let rpc = Arc::new(HistoryRpc::default());
        rpc.answer("host.capabilities", answer);
        let store = store_with(&rpc);
        assert_eq!(
            store.read_history("W", "S").await,
            Err(HistoryError::Failed(reason.to_owned())),
            "{reason}"
        );
        assert_eq!(store.history_support(), HistorySupport::Unknown, "{reason}");
        assert_eq!(rpc.methods(), ["host.capabilities"], "{reason}");

        rpc.answer("host.capabilities", capabilities(&["terminal.history.v1"]));
        rpc.answer("surface.read_history", history("S", &["a"]));
        rpc.clear();
        store.read_history("W", "S").await.unwrap();
        assert_eq!(
            rpc.methods(),
            ["host.capabilities", "surface.read_history"],
            "{reason}"
        );
    }
}

/// The fallback for a relay that lists the capability but lacks the method.
#[tokio::test]
async fn method_not_found_on_the_read_marks_the_relay_unsupported() {
    let rpc = supporting_relay(&[]);
    rpc.answer("surface.read_history", Answer::Error("method_not_found"));
    let store = store_with(&rpc);
    assert_eq!(
        store.read_history("W", "S").await,
        Err(HistoryError::Unsupported)
    );
    assert_eq!(store.history_support(), HistorySupport::Unsupported);
}

#[tokio::test]
async fn a_refused_read_reports_its_code_and_keeps_the_support() {
    let rpc = supporting_relay(&[]);
    rpc.answer("surface.read_history", Answer::Error("not_found"));
    let store = store_with(&rpc);
    assert_eq!(
        store.read_history("W", "S").await,
        Err(HistoryError::Failed("not_found".to_owned()))
    );
    assert_eq!(store.history_support(), HistorySupport::Supported);
}

/// A lost connection says nothing about the relay, so the next read asks again.
#[tokio::test]
async fn a_lost_connection_leaves_the_support_unknown() {
    let rpc = Arc::new(HistoryRpc::default());
    rpc.answer("host.capabilities", Answer::Lost);
    let store = store_with(&rpc);
    assert_eq!(
        store.read_history("W", "S").await,
        Err(HistoryError::Failed("closed".to_owned()))
    );
    assert_eq!(store.history_support(), HistorySupport::Unknown);

    rpc.answer("host.capabilities", capabilities(&["terminal.history.v1"]));
    rpc.answer("surface.read_history", history("S", &["a"]));
    rpc.clear();
    store.read_history("W", "S").await.unwrap();
    assert_eq!(rpc.methods(), ["host.capabilities", "surface.read_history"]);
}

/// A safety guard: a reply of the wrong shape, with impossible geometry, or for another
/// surface, is not shown.
#[tokio::test]
async fn a_reply_of_the_wrong_shape_or_for_another_surface_fails() {
    let reply = |cols: i64, scrollback: Value| {
        Answer::Result(json!({
            "surface_id": "S", "rows": ["a", "b"], "cols": cols,
            "scrollback_rows": scrollback, "truncated": false
        }))
    };
    for answer in [
        Answer::Result(json!({})),
        Answer::Result(json!({"surface_id": "S", "rows": "x", "cols": 1, "truncated": false})),
        reply(0, json!(1)),
        reply(-3, json!(1)),
        reply(80, json!(-1)),
        reply(80, json!(3)),
        history("OTHER", &["a"]),
    ] {
        let rpc = supporting_relay(&[]);
        rpc.answer("surface.read_history", answer);
        assert_eq!(
            store_with(&rpc).read_history("W", "S").await,
            Err(HistoryError::Failed("unexpected result".to_owned()))
        );
    }
    // The edges pass: one column, and scrollback from none to every row.
    for answer in [
        reply(1, json!(0)),
        reply(80, json!(2)),
        reply(80, Value::Null),
    ] {
        let rpc = supporting_relay(&[]);
        rpc.answer("surface.read_history", answer);
        store_with(&rpc).read_history("W", "S").await.unwrap();
    }
}

/// A new socket may reach a relay restarted with another build, so a resubscribe forgets
/// what the old one supported.
#[tokio::test]
async fn resubscribing_forgets_the_relay_support() {
    let rpc = supporting_relay(&["a"]);
    rpc.answer("surface.subscribe", Answer::Result(json!({})));
    let store = store_with(&rpc);
    store.read_history("W", "S").await.unwrap();
    assert_eq!(store.history_support(), HistorySupport::Supported);

    store.set_selection(Some("W"), Some("S"));
    store.resubscribe().await;
    assert_eq!(store.history_support(), HistorySupport::Unknown);
}

/// A read still out at a disconnect returns, but its answer about the old socket's relay is
/// not recorded, because the generation it started in has ended.
#[tokio::test]
async fn a_read_still_out_at_a_reset_records_no_support() {
    let rpc = supporting_relay(&["a"]);
    let store = store_with(&rpc);
    let read = store.read_history("W", "S");
    store.reset();
    assert_eq!(read.await.map(|h| h.rows), Ok(vec!["a".to_owned()]));
    assert_eq!(store.history_support(), HistorySupport::Unknown);
}

/// A read started before a reconnect or a disconnect still returns, but what it learned
/// about the old socket's relay is not recorded for the new one.
#[tokio::test]
async fn a_read_from_before_a_reconnect_records_no_support() {
    let rpc = supporting_relay(&["a"]);
    rpc.answer("surface.subscribe", Answer::Result(json!({})));
    let store = store_with(&rpc);
    store.set_selection(Some("W"), Some("S"));
    let read = store.read_history("W", "S");
    store.resubscribe().await;
    assert_eq!(read.await.map(|h| h.rows), Ok(vec!["a".to_owned()]));
    assert_eq!(store.history_support(), HistorySupport::Unknown);

    let rpc = supporting_relay(&[]);
    rpc.answer("surface.read_history", Answer::Error("method_not_found"));
    let store = store_with(&rpc);
    let read = store.read_history("W", "S");
    store.reset();
    assert_eq!(read.await, Err(HistoryError::Unsupported));
    assert_eq!(store.history_support(), HistorySupport::Unknown);
}

#[test]
fn history_errors_never_print_rows() {
    assert_eq!(
        format!("{:?}", HistoryError::Failed("not_found".to_owned())),
        "Failed(\"not_found\")"
    );
}
