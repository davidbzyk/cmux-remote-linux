//! Ports of `StoresTests.swift` and `ChecksumReconcileTests.swift`, plus tests for the Linux
//! additions, safety guards and Swift bug fixes.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use cmux_proto::diff::MAX_ROWS;
use cmux_proto::{
    CursorPos, DiffOp, EventCategory, EventFrame, Key, KeyModifier, NotificationRecord, PushFrame,
    RpcRequest, RpcResponse, ScreenChecksum, ScreenDiff, ScreenFull,
};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::*;
use crate::ChangeNotifier;
use crate::rpc::tests::RecordingTransport;
use crate::rpc::{RpcCallError, RpcClient, RpcDispatch};
use crate::test_support::{
    Call, FailingRpc, RateLimitingRpc, StubRpc, SubscribeRejectingRpc, UnsubscribeGatingRpc,
    eventually, ok_response, within,
};
use crate::util::BoxFuture;

fn workspace_store(rpc: Arc<dyn RpcDispatch>) -> WorkspaceStore {
    WorkspaceStore::new(rpc, ChangeNotifier::none())
}

fn surface_store(rpc: Arc<dyn RpcDispatch>) -> SurfaceStore {
    SurfaceStore::new(rpc, ChangeNotifier::none())
}

fn notification_store() -> NotificationStore {
    NotificationStore::new(ChangeNotifier::none())
}

fn has_call(calls: &[Call], method: &str, params: &[(&str, Value)]) -> bool {
    calls
        .iter()
        .any(|(m, p)| m == method && params.iter().all(|(key, value)| p.get(*key) == Some(value)))
}

fn full_frame(surface_id: &str, rev: i64, text: &str) -> PushFrame {
    PushFrame::ScreenFull(ScreenFull {
        surface_id: surface_id.into(),
        rev,
        rows: vec![text.into(), String::new()],
        cols: 12,
        rows_count: 2,
        cursor: CursorPos::new(0, 0),
    })
}

fn rows(store: &SurfaceStore) -> Vec<String> {
    store.read(|state| state.screen.rows.clone())
}

fn record(id: &str, workspace_id: &str, ts: i64) -> NotificationRecord {
    NotificationRecord {
        id: id.into(),
        workspace_id: workspace_id.into(),
        surface_id: None,
        title: format!("t-{id}"),
        subtitle: None,
        body: "b".into(),
        ts,
        thread_id: "th".into(),
    }
}

fn event(category: EventCategory, name: &str, payload: Value) -> PushFrame {
    PushFrame::Event(EventFrame {
        category,
        name: name.into(),
        payload,
    })
}

fn collect_banners(store: &NotificationStore) -> Arc<std::sync::Mutex<Vec<String>>> {
    let fired = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = fired.clone();
    store.set_on_new(move |record| sink.lock().unwrap().push(record.id.clone()));
    fired
}

// MARK: workspace store

#[tokio::test]
async fn workspace_refresh_loads_surfaces() {
    let store = workspace_store(Arc::new(StubRpc::new()));
    store.refresh().await;
    let state = store.snapshot();
    assert_eq!(state.workspaces[0].name, "Demo");
    assert_eq!(state.surface_count("w1"), 1);
    assert_eq!(state.connection, ConnectionState::Connected);
}

#[tokio::test]
async fn workspace_refresh_emits_claude_code_needs_input_alert_from_workspace_list_status() {
    let rpc = StubRpc::with(&[("w1", "말겨봐")], &[("s1", "shell")]).with_extras(
        "w1",
        json!({
            "agent": "Claude Code",
            "status": "Claude is waiting for your input",
            "summary": "Claude needs your permission",
            "active_surface_id": "s1",
        }),
    );
    let store = workspace_store(Arc::new(rpc));
    let alerts = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = alerts.clone();
    store.set_on_workspace_alert(move |record| sink.lock().unwrap().push(record));

    store.refresh().await;
    store.refresh().await;

    let alerts = alerts.lock().unwrap();
    assert_eq!(alerts.len(), 1, "a seen alert id is not published again");
    assert_eq!(alerts[0].workspace_id, "w1");
    assert_eq!(alerts[0].surface_id.as_deref(), Some("s1"));
    assert_eq!(alerts[0].title, "Claude Code needs input");
    assert_eq!(alerts[0].body, "Claude is waiting for your input");
    assert!(alerts[0].id.contains("workspace-alert"));
}

#[tokio::test]
async fn workspace_store_creates_surface_and_selects_returned_surface() {
    let rpc = Arc::new(StubRpc::new());
    let store = workspace_store(rpc.clone());
    store.refresh().await;

    let surface = store.create_surface("w1").await.unwrap();

    assert_eq!(surface.id, "s2");
    assert_eq!(store.surface_count("w1"), 2);
    assert!(has_call(
        &rpc.calls(),
        "surface.create",
        &[
            ("workspace_id", json!("w1")),
            ("type", json!("terminal")),
            ("focus", json!(true))
        ]
    ));
}

#[tokio::test]
async fn workspace_store_closes_surface_and_refreshes_list() {
    let rpc = Arc::new(StubRpc::with(
        &[("w1", "Demo")],
        &[("s1", "shell"), ("s2", "logs")],
    ));
    let store = workspace_store(rpc.clone());
    store.refresh().await;

    store.close_surface("w1", "s1").await.unwrap();

    let ids: Vec<String> = store.surfaces("w1").into_iter().map(|s| s.id).collect();
    assert_eq!(ids, ["s2"]);
    assert!(has_call(
        &rpc.calls(),
        "surface.close",
        &[("workspace_id", json!("w1")), ("surface_id", json!("s1"))]
    ));
}

#[tokio::test]
async fn workspace_store_creates_workspace_with_requested_title() {
    let rpc = Arc::new(StubRpc::with(&[("w1", "Demo")], &[("s1", "shell")]));
    let store = workspace_store(rpc.clone());
    store.refresh().await;

    store.create("요술마켓").await.unwrap();

    let names: Vec<String> = store
        .snapshot()
        .workspaces
        .into_iter()
        .map(|w| w.name)
        .collect();
    assert_eq!(names, ["Demo", "요술마켓"]);
    assert!(has_call(
        &rpc.calls(),
        "workspace.create",
        &[("title", json!("요술마켓"))]
    ));
}

#[tokio::test]
async fn workspace_store_renames_workspace_with_title_param() {
    let rpc = Arc::new(StubRpc::with(
        &[("w1", "Demo"), ("w2", "Logs")],
        &[("s1", "shell")],
    ));
    let store = workspace_store(rpc.clone());
    store.refresh().await;

    store.rename("w2", "빌드 로그").await.unwrap();

    let names: Vec<String> = store
        .snapshot()
        .workspaces
        .into_iter()
        .map(|w| w.name)
        .collect();
    assert_eq!(names, ["Demo", "빌드 로그"]);
    assert!(has_call(
        &rpc.calls(),
        "workspace.rename",
        &[("workspace_id", json!("w2")), ("title", json!("빌드 로그"))]
    ));
}

#[tokio::test]
async fn workspace_store_closes_workspace_and_refreshes_selection() {
    let rpc = Arc::new(StubRpc::with(
        &[("w1", "Demo"), ("w2", "Logs")],
        &[("s1", "shell")],
    ));
    let store = workspace_store(rpc.clone());
    store.refresh().await;
    store.select(Some("w1".into()));

    store.close("w1").await.unwrap();

    let state = store.snapshot();
    let ids: Vec<&str> = state.workspaces.iter().map(|w| w.id.as_str()).collect();
    assert_eq!(ids, ["w2"]);
    assert_eq!(state.selected_id.as_deref(), Some("w2"));
    assert!(!state.surfaces_by_workspace_id.contains_key("w1"));
    assert!(has_call(
        &rpc.calls(),
        "workspace.close",
        &[("workspace_id", json!("w1"))]
    ));
}

#[tokio::test]
async fn stores_reset_disconnect_state() {
    let rpc = Arc::new(StubRpc::new());
    let workspaces = workspace_store(rpc.clone());
    workspaces.refresh().await;
    workspaces.reset();
    assert!(workspaces.snapshot().workspaces.is_empty());
    assert_eq!(workspaces.connection(), ConnectionState::Disconnected);

    let surface = surface_store(rpc);
    surface.subscribe("w1", "s1").await;
    surface.reset();
    let state = surface.snapshot();
    assert_eq!(state.subscribed, None);
    assert_eq!(state.screen.rows.len(), 24);
    assert_eq!(state.screen.cols, 80);
}

#[tokio::test]
async fn rate_limited_surface_list_keeps_known_surfaces() {
    let rpc = Arc::new(RateLimitingRpc::new());
    let store = workspace_store(rpc.clone());
    store.refresh().await;
    assert_eq!(store.surfaces("w1")[0].id, "s1");

    rpc.set_limit_surface_list(true);
    store.refresh().await;

    assert_eq!(store.surfaces("w1")[0].id, "s1");
    assert_eq!(store.connection(), ConnectionState::Connected);
}

#[tokio::test]
async fn refresh_over_live_connection_does_not_show_connecting() {
    let rpc = Arc::new(RateLimitingRpc::new());
    let store = workspace_store(rpc.clone());
    store.refresh().await;
    assert_eq!(store.connection(), ConnectionState::Connected);

    rpc.hold_next_workspace_list();
    let reload = tokio::spawn({
        let store = store.clone();
        async move { store.refresh().await }
    });
    rpc.gate.wait_started().await;
    assert_eq!(store.connection(), ConnectionState::Connected);
    rpc.gate.release();
    reload.await.unwrap();
    assert_eq!(store.connection(), ConnectionState::Connected);
}

#[tokio::test]
async fn failed_refresh_shows_the_error() {
    let store = workspace_store(Arc::new(FailingRpc));
    store.refresh().await;
    assert_eq!(
        store.connection(),
        ConnectionState::Error("connection closed".into())
    );
}

// MARK: surface store

#[tokio::test]
async fn surface_subscribe_requests_bounded_terminal_history() {
    let rpc = Arc::new(StubRpc::new());
    let store = surface_store(rpc.clone());

    store.subscribe("w1", "s1").await;

    let calls = rpc.calls();
    assert!(has_call(
        &calls,
        "surface.subscribe",
        &[("lines", json!(120)), ("fps", json!(15))]
    ));
    assert!(has_call(
        &calls,
        "surface.read_text",
        &[("lines", json!(120))]
    ));
}

#[tokio::test]
async fn surface_resubscribe_requests_bounded_terminal_history() {
    let rpc = Arc::new(StubRpc::new());
    let store = surface_store(rpc.clone());
    store.set_selection(Some("w1"), Some("s1"));

    store.resubscribe().await;

    let calls = rpc.calls();
    assert!(has_call(
        &calls,
        "surface.subscribe",
        &[("lines", json!(120))]
    ));
    assert!(has_call(
        &calls,
        "surface.read_text",
        &[("lines", json!(120))]
    ));
}

#[tokio::test]
async fn rejected_subscribe_does_not_present_previous_surface_as_new_selection() {
    let rpc = Arc::new(SubscribeRejectingRpc::new(&["s2"], None));
    let store = surface_store(rpc.clone());
    store.subscribe("w1", "s1").await;
    store.ingest(&full_frame("s1", 1, "WORKSPACE A"));
    assert_eq!(rows(&store)[0], "WORKSPACE A");

    store.subscribe("w2", "s2").await;

    assert!(!rows(&store).contains(&"WORKSPACE A".to_owned()));
    let error = store.snapshot().subscription_error.unwrap();
    assert!(error.contains("surface_subscription_failed"));
    assert_eq!(
        error,
        "Couldn't open this terminal (surface_subscription_failed)"
    );
    let reads_and_focus = rpc
        .calls()
        .into_iter()
        .filter(|(m, _)| m == "surface.read_text" || m == "surface.focus");
    for (_, params) in reads_and_focus {
        assert_eq!(params.get("surface_id"), Some(&json!("s1")));
    }

    store.ingest(&full_frame("s1", 2, "LATE A"));
    assert!(!rows(&store).contains(&"LATE A".to_owned()));
}

#[tokio::test]
async fn successful_surface_switch_clears_previous_screen_until_new_frame() {
    let rpc = Arc::new(SubscribeRejectingRpc::new(&[], None));
    let store = surface_store(rpc);
    store.subscribe("w1", "s1").await;
    store.ingest(&full_frame("s1", 1, "WORKSPACE A"));

    store.subscribe("w2", "s2").await;

    assert!(!rows(&store).contains(&"WORKSPACE A".to_owned()));
    assert_eq!(store.snapshot().subscription_error, None);
    store.ingest(&full_frame("s2", 1, "WORKSPACE B"));
    assert_eq!(rows(&store)[0], "WORKSPACE B");
}

#[tokio::test]
async fn read_from_previous_selection_does_not_land_after_switch() {
    let rpc = Arc::new(SubscribeRejectingRpc::new(&["s2"], Some(("s1", "OLD A"))));
    let store = surface_store(rpc.clone());
    let first = tokio::spawn({
        let store = store.clone();
        async move { store.subscribe("w1", "s1").await }
    });
    rpc.read_gate.wait_started().await;

    store.subscribe("w2", "s2").await;
    rpc.read_gate.release();
    first.await.unwrap();

    assert_eq!(store.snapshot().subscribed.as_deref(), Some("s2"));
    assert!(!rows(&store).contains(&"OLD A".to_owned()));
}

#[tokio::test]
async fn frames_for_rejected_subscription_are_dropped() {
    let rpc = Arc::new(SubscribeRejectingRpc::new(&["s2"], None));
    let store = surface_store(rpc);
    store.subscribe("w2", "s2").await;
    assert!(store.snapshot().subscription_error.is_some());

    store.ingest(&full_frame("s2", 1, "BUFFERED B"));

    assert!(!rows(&store).contains(&"BUFFERED B".to_owned()));
}

#[tokio::test]
async fn resubscribe_success_clears_subscription_error() {
    let rpc = Arc::new(SubscribeRejectingRpc::new(&["s2"], None));
    let store = surface_store(rpc.clone());
    store.subscribe("w2", "s2").await;
    assert!(store.snapshot().subscription_error.is_some());

    rpc.accept("s2");
    store.resubscribe().await;

    let state = store.snapshot();
    assert_eq!(state.subscription_error, None);
    assert_eq!(state.subscribed.as_deref(), Some("s2"));
}

#[tokio::test]
async fn older_switch_does_not_overwrite_newer_selection() {
    let rpc = Arc::new(UnsubscribeGatingRpc::default());
    let store = surface_store(rpc.clone());
    store.subscribe("w1", "s1").await;
    rpc.hold_next_unsubscribe();
    let to_s2 = tokio::spawn({
        let store = store.clone();
        async move { store.subscribe("w2", "s2").await }
    });
    rpc.gate.wait_started().await;

    store.subscribe("w3", "s3").await;
    rpc.gate.release();
    to_s2.await.unwrap();

    let state = store.snapshot();
    assert_eq!(state.subscribed.as_deref(), Some("s3"));
    assert_eq!(state.subscribed_workspace_id.as_deref(), Some("w3"));
    assert!(!has_call(
        &rpc.calls(),
        "surface.subscribe",
        &[("surface_id", json!("s2"))]
    ));
}

#[tokio::test]
async fn unsubscribe_clears_screen_and_drops_released_surface_frames() {
    let store = surface_store(Arc::new(StubRpc::new()));
    store.subscribe("w1", "s1").await;
    store.ingest(&full_frame("s1", 1, "WORKSPACE A"));

    store.unsubscribe("s1").await;

    assert_eq!(store.snapshot().subscribed, None);
    assert!(!rows(&store).contains(&"WORKSPACE A".to_owned()));
    store.ingest(&full_frame("s1", 2, "LATE A"));
    assert!(!rows(&store).contains(&"LATE A".to_owned()));
}

#[test]
fn a_surface_store_is_the_same_store_only_as_its_clones() {
    let rpc: Arc<dyn RpcDispatch> = Arc::new(StubRpc::new());
    let store = surface_store(rpc.clone());
    let clone = store.clone();
    let other = surface_store(rpc);

    assert!(store.same_store(&clone));
    assert!(clone.same_store(&store));
    assert!(!store.same_store(&other));
}

#[test]
fn surface_store_same_geometry_full_refresh_preserves_selection_epoch() {
    let store = surface_store(Arc::new(StubRpc::new()));
    let frame = |rev, rows: [&str; 2], cursor| {
        PushFrame::ScreenFull(ScreenFull {
            surface_id: "s1".into(),
            rev,
            rows: rows.map(str::to_owned).to_vec(),
            cols: 12,
            rows_count: 2,
            cursor,
        })
    };
    store.ingest(&frame(1, ["old", ""], CursorPos::new(0, 0)));
    let epoch = store.read(|state| state.screen.epoch);

    store.ingest(&frame(2, ["new", "content"], CursorPos::new(3, 1)));

    let state = store.snapshot();
    assert_eq!(state.screen.epoch, epoch);
    assert_eq!(state.screen.rows, ["new", "content"]);
    assert_eq!(state.screen.cursor, CursorPos::new(3, 1));
    assert_eq!(state.rev, 2);
}

#[test]
fn surface_store_geometry_changing_full_refresh_advances_selection_epoch() {
    let store = surface_store(Arc::new(StubRpc::new()));
    store.ingest(&full_frame("s1", 1, "old"));
    let epoch = store.read(|state| state.screen.epoch);

    store.ingest(&PushFrame::ScreenFull(ScreenFull {
        surface_id: "s1".into(),
        rev: 2,
        rows: vec!["new".into(), "content".into(), "row".into()],
        cols: 16,
        rows_count: 3,
        cursor: CursorPos::new(3, 2),
    }));

    let state = store.snapshot();
    assert_ne!(state.screen.epoch, epoch);
    assert_eq!(state.screen.epoch_reason, EpochReason::FullSnapshot);
}

#[test]
fn full_frame_with_short_rows_pads_like_cell_grid() {
    let store = surface_store(Arc::new(StubRpc::new()));
    store.ingest(&PushFrame::ScreenFull(ScreenFull {
        surface_id: "s1".into(),
        rev: 1,
        rows: vec!["only".into()],
        cols: 4,
        rows_count: 3,
        cursor: CursorPos::new(0, 0),
    }));
    assert_eq!(rows(&store), ["only", "", ""]);
}

#[test]
fn diffs_follow_cell_grid_rules() {
    let store = surface_store(Arc::new(StubRpc::new()));
    store.ingest(&full_frame("s1", 1, "a"));
    let epoch = store.read(|state| state.screen.epoch);
    let diff = |rev, ops| {
        PushFrame::ScreenDiff(ScreenDiff {
            surface_id: "s1".into(),
            rev,
            ops,
        })
    };

    store.ingest(&diff(
        2,
        vec![
            DiffOp::Row {
                y: -1,
                text: "ignored".into(),
            },
            DiffOp::Row {
                y: 3,
                text: "grown".into(),
            },
            DiffOp::Cursor { x: 2, y: 3 },
        ],
    ));
    let state = store.snapshot();
    assert_eq!(state.screen.rows, ["a", "", "", "grown"]);
    assert_eq!(state.screen.cursor, CursorPos::new(2, 3));
    assert_eq!(state.rev, 2);
    assert_eq!(state.screen.epoch, epoch);

    store.ingest(&diff(
        3,
        vec![
            DiffOp::Clear,
            DiffOp::Row {
                y: 0,
                text: "b".into(),
            },
        ],
    ));
    let state = store.snapshot();
    assert_eq!(state.screen.rows, ["b", "", "", ""]);
    assert_ne!(state.screen.epoch, epoch);
    assert_eq!(state.screen.epoch_reason, EpochReason::Clear);
}

#[tokio::test]
async fn surface_store_sends_text_and_keys() {
    let rpc = Arc::new(StubRpc::new());
    let store = surface_store(rpc.clone());

    store.send_text("w1", "s1", "ls\n").await.unwrap();
    store
        .send_key("w1", "s1", &Key::named("c", [KeyModifier::Ctrl]))
        .await
        .unwrap();

    let calls = rpc.calls();
    let methods: Vec<&str> = calls.iter().map(|(m, _)| m.as_str()).collect();
    assert_eq!(
        methods,
        ["surface.send_text", "surface.focus", "surface.send_key"]
    );
    assert_eq!(
        store.snapshot().input_status,
        InputStatus::Sent("Sent ctrl+c".into())
    );
    assert!(has_call(
        &calls,
        "surface.send_text",
        &[("text", json!("ls\n"))]
    ));
    assert!(has_call(
        &calls,
        "surface.focus",
        &[("workspace_id", json!("w1")), ("surface_id", json!("s1"))]
    ));
    assert!(has_call(
        &calls,
        "surface.send_key",
        &[("key", json!("ctrl+c"))]
    ));
}

#[tokio::test]
async fn send_text_status_trims_and_names_blank_text() {
    let store = surface_store(Arc::new(StubRpc::new()));
    store.send_text("w1", "s1", " \n").await.unwrap();
    assert_eq!(
        store.snapshot().input_status,
        InputStatus::Sent("Sent text".into())
    );
    store.send_text("w1", "s1", "  ls -la\n").await.unwrap();
    assert_eq!(
        store.snapshot().input_status,
        InputStatus::Sent("Sent ls -la".into())
    );
}

#[tokio::test]
async fn surface_store_submits_command_as_text_then_enter() {
    let rpc = Arc::new(StubRpc::new());
    let store = surface_store(rpc.clone());

    store.submit_command("w1", "s1", "pwd").await.unwrap();

    let calls = rpc.calls();
    let methods: Vec<&str> = calls.iter().map(|(m, _)| m.as_str()).collect();
    assert_eq!(methods, ["surface.send_text", "surface.send_key"]);
    assert_eq!(
        store.snapshot().input_status,
        InputStatus::Sent("Sent pwd".into())
    );
    assert!(has_call(
        &calls,
        "surface.send_text",
        &[("text", json!("pwd"))]
    ));
    assert!(has_call(
        &calls,
        "surface.send_key",
        &[("key", json!("enter"))]
    ));
}

#[tokio::test]
async fn surface_store_submits_multiline_command_as_single_text_then_enter() {
    let rpc = Arc::new(StubRpc::new());
    let store = surface_store(rpc.clone());
    let command = "alpha\nbeta  gamma\r\ndelta\u{0085}epsilon\u{2028}zeta\u{2029}eta";

    store.submit_command("w1", "s1", command).await.unwrap();

    let calls = rpc.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        calls[0].1["text"],
        json!("alpha beta  gamma delta epsilon zeta eta")
    );
    assert_eq!(calls[1].1["key"], json!("enter"));
}

#[tokio::test]
async fn empty_command_sends_enter_alone() {
    let rpc = Arc::new(StubRpc::new());
    let store = surface_store(rpc.clone());
    store.submit_command("w1", "s1", " \n ").await.unwrap();
    let methods: Vec<String> = rpc.calls().into_iter().map(|(m, _)| m).collect();
    assert_eq!(methods, ["surface.focus", "surface.send_key"]);
    assert_eq!(
        store.snapshot().input_status,
        InputStatus::Sent("Sent enter".into())
    );
}

#[tokio::test]
async fn surface_store_reports_input_dispatch_failure() {
    let store = surface_store(Arc::new(FailingRpc));

    let result = store.send_text("w1", "s1", "ls\n").await;

    assert!(result.is_err());
    let status = store.snapshot().input_status;
    let InputStatus::Failed(message) = &status else {
        panic!("expected a failed status, got {status:?}")
    };
    assert!(message.contains("closed") || message.contains("offline"));
    assert!(status.is_error());
}

// MARK: what a call does before its first await, and input order

/// A surface store on a real [`RpcClient`]: the test reads each request as it goes out and
/// answers it.
fn store_on_client() -> (
    SurfaceStore,
    Arc<RpcClient>,
    mpsc::UnboundedReceiver<String>,
) {
    let (transport, sent) = RecordingTransport::new();
    let rpc = Arc::new(RpcClient::new(transport));
    (surface_store(rpc.clone()), rpc, sent)
}

async fn next_request(sent: &mut mpsc::UnboundedReceiver<String>) -> RpcRequest {
    serde_json::from_str(&within("a request", sent.recv()).await.unwrap()).unwrap()
}

fn answer(rpc: &RpcClient, request: &RpcRequest) {
    rpc.handle_incoming(&json!({"id": request.id, "ok": true}).to_string());
}

/// Swift's `dispatchInput` says `.sending` before its first `await`, and the request is on
/// its way before the call runs.
#[tokio::test]
async fn a_send_says_sending_and_queues_its_request_before_it_runs() {
    let (store, rpc, mut sent) = store_on_client();
    let send = store.send_text("w1", "s1", "ls");
    assert_eq!(store.snapshot().input_status, InputStatus::Sending);
    assert_eq!(rpc.pending_count(), 1);
    let send = tokio::spawn(send);
    let request = next_request(&mut sent).await;
    assert_eq!(request.method, "surface.send_text");
    answer(&rpc, &request);
    within("the send", send).await.unwrap().unwrap();
    assert_eq!(
        store.snapshot().input_status,
        InputStatus::Sent("Sent ls".into())
    );
}

/// The requests a test reads off the transport, as method and key.
async fn next_requests(sent: &mut mpsc::UnboundedReceiver<String>, n: usize) -> Vec<RpcRequest> {
    let mut requests = Vec::with_capacity(n);
    for _ in 0..n {
        requests.push(next_request(sent).await);
    }
    requests
}

fn methods_and_keys(requests: &[RpcRequest]) -> Vec<(String, Value)> {
    requests
        .iter()
        .map(|request| (request.method.clone(), request.params["key"].clone()))
        .collect()
}

/// The relay runs one connection's actions in strict FIFO order, each to completion before
/// the next (`Sources/RelayServer/WSActionQueue.swift:3`), so a key's focus and key are
/// queued back to back and focus still lands first, as Swift's `await` has it. The next
/// key does not wait for the focus reply. Swift ignores the focus result (`try?`).
#[tokio::test]
async fn a_keys_focus_and_key_go_out_together_and_the_next_key_does_not_wait() {
    let (store, rpc, mut sent) = store_on_client();
    let tab = store.send_key("w1", "s1", &Key::Tab);
    let esc = store.send_key("w1", "s1", &Key::Esc);
    assert_eq!(
        rpc.pending_count(),
        4,
        "all four are queued before any reply"
    );
    let (tab, esc) = (tokio::spawn(tab), tokio::spawn(esc));
    let requests = next_requests(&mut sent, 4).await;
    assert_eq!(
        methods_and_keys(&requests),
        [
            ("surface.focus".to_owned(), Value::Null),
            ("surface.send_key".to_owned(), json!("tab")),
            ("surface.focus".to_owned(), Value::Null),
            ("surface.send_key".to_owned(), json!("esc")),
        ]
    );
    for request in requests.iter().rev() {
        answer(&rpc, request);
    }
    within("tab", tab).await.unwrap().unwrap();
    within("esc", esc).await.unwrap().unwrap();
}

/// A focus that fails changes nothing: Swift's `try?` drops it and the key goes on.
#[tokio::test]
async fn a_failed_focus_still_sends_the_key() {
    let (store, rpc, mut sent) = store_on_client();
    let tab = tokio::spawn(store.send_key("w1", "s1", &Key::Tab));
    let requests = next_requests(&mut sent, 2).await;
    rpc.handle_incoming(
        &json!({"id": requests[0].id, "ok": false, "error": {"code": "not_found", "message": "gone"}})
            .to_string(),
    );
    answer(&rpc, &requests[1]);
    within("tab", tab).await.unwrap().unwrap();
    assert_eq!(
        store.snapshot().input_status,
        InputStatus::Sent("Sent tab".into())
    );
}

/// Linux fix: in Swift a key's focus round trip lets a text typed after the key reach the
/// relay first. Here the text is queued right after the key, before any reply.
#[tokio::test]
async fn a_text_typed_after_a_key_goes_out_after_the_key() {
    let (store, rpc, mut sent) = store_on_client();
    let key = store.send_key("w1", "s1", &Key::Tab);
    let text = store.send_text("w1", "s1", "a");
    assert_eq!(
        rpc.pending_count(),
        3,
        "the text does not wait for the focus reply"
    );
    let (key, text) = (tokio::spawn(key), tokio::spawn(text));
    let requests = next_requests(&mut sent, 3).await;
    let methods: Vec<&str> = requests.iter().map(|r| r.method.as_str()).collect();
    assert_eq!(
        methods,
        ["surface.focus", "surface.send_key", "surface.send_text"]
    );
    for request in requests.iter().rev() {
        answer(&rpc, request);
    }
    within("the key", key).await.unwrap().unwrap();
    within("the text", text).await.unwrap().unwrap();
}

fn refuse(rpc: &RpcClient, request: &RpcRequest) {
    rpc.handle_incoming(
        &json!({"id": request.id, "ok": false, "error": {"code": "denied", "message": "no"}})
            .to_string(),
    );
}

/// Swift bug fixed: `sendOK` is two sends, so a key typed while the `OK` text is out can
/// reach the relay between the text and its Enter. Here OK is one send: Enter (with its
/// focus) goes after the text reply, and a later key waits until Enter has started.
#[tokio::test]
async fn ok_sends_enter_after_its_text_and_before_a_later_key() {
    let (store, rpc, mut sent) = store_on_client();
    let ok = store.send_ok("w1", "s1");
    let tab = store.send_key("w1", "s1", &Key::Tab);
    assert_eq!(
        rpc.pending_count(),
        1,
        "only the text goes out before its reply"
    );
    let (ok, tab) = (tokio::spawn(ok), tokio::spawn(tab));
    let text = next_request(&mut sent).await;
    assert_eq!(text.method, "surface.send_text");
    assert_eq!(text.params["text"], json!("OK"));
    answer(&rpc, &text);
    let requests = next_requests(&mut sent, 4).await;
    assert_eq!(
        methods_and_keys(&requests),
        [
            ("surface.focus".to_owned(), Value::Null),
            ("surface.send_key".to_owned(), json!("enter")),
            ("surface.focus".to_owned(), Value::Null),
            ("surface.send_key".to_owned(), json!("tab")),
        ]
    );
    answer(&rpc, &requests[0]);
    answer(&rpc, &requests[1]);
    within("OK", ok).await.unwrap().unwrap();
    assert_eq!(
        store.snapshot().input_status,
        InputStatus::Sent("Sent enter".into())
    );
    answer(&rpc, &requests[2]);
    answer(&rpc, &requests[3]);
    within("tab", tab).await.unwrap().unwrap();
}

/// `sendOK` stops at the first failure: a refused text sends no Enter. A key typed after it
/// still goes out.
#[tokio::test]
async fn a_refused_ok_text_sends_no_enter_and_a_later_key_still_goes() {
    let (store, rpc, mut sent) = store_on_client();
    let ok = tokio::spawn(store.send_ok("w1", "s1"));
    let tab = tokio::spawn(store.send_key("w1", "s1", &Key::Tab));
    let text = next_request(&mut sent).await;
    refuse(&rpc, &text);
    assert!(within("OK", ok).await.unwrap().is_err());
    assert!(matches!(
        store.snapshot().input_status,
        InputStatus::Failed(_)
    ));
    let requests = next_requests(&mut sent, 2).await;
    assert_eq!(
        methods_and_keys(&requests),
        [
            ("surface.focus".to_owned(), Value::Null),
            ("surface.send_key".to_owned(), json!("tab")),
        ]
    );
    answer(&rpc, &requests[0]);
    answer(&rpc, &requests[1]);
    within("tab", tab).await.unwrap().unwrap();
    assert!(sent.try_recv().is_err(), "no Enter went out");
}

/// Swift switches the identity before its first `await`, so the old surface's rows never
/// show under the new selection.
#[tokio::test]
async fn a_subscribe_switches_the_surface_before_it_runs() {
    let (store, rpc, _sent) = store_on_client();
    store.set_selection(Some("w1"), Some("s1"));
    store.ingest(&full_frame("s1", 1, "old"));
    let subscribe = store.subscribe("w1", "s2");
    let state = store.snapshot();
    assert_eq!(state.subscribed.as_deref(), Some("s2"));
    assert!(state.screen.rows.iter().all(String::is_empty));
    assert_eq!(rpc.pending_count(), 1, "the unsubscribe of s1 is queued");
    drop(subscribe);
}

/// Linux addition: Swift's `catch` always ends on `.failed`. A send that stops before it
/// ends, here by panicking, must not leave the status at Sending.
#[tokio::test]
async fn a_send_that_panics_ends_failed_not_sending() {
    struct Panics;
    impl RpcDispatch for Panics {
        fn call<'a>(
            &'a self,
            _method: &'a str,
            _params: Value,
        ) -> BoxFuture<'a, Result<RpcResponse, RpcCallError>> {
            Box::pin(async { panic!("dispatch blew up") })
        }
    }
    let store = surface_store(Arc::new(Panics));
    let send = tokio::spawn(store.send_text("w1", "s1", "ls"));
    assert!(send.await.unwrap_err().is_panic());
    let status = store.snapshot().input_status;
    assert!(matches!(status, InputStatus::Failed(_)), "{status:?}");
}

// MARK: read_text resync

/// Safety guard: a `read_text` reply with more rows than a screen frame may carry is
/// dropped like a failed read, as `screen.full` frames over the cap are.
#[tokio::test]
async fn a_read_text_over_the_row_cap_leaves_the_screen_as_it_was() {
    struct HugeRead;
    impl RpcDispatch for HugeRead {
        fn call<'a>(
            &'a self,
            method: &'a str,
            _params: Value,
        ) -> BoxFuture<'a, Result<RpcResponse, RpcCallError>> {
            let result = match method {
                "surface.read_text" => json!({"text": "x\n".repeat(MAX_ROWS + 1)}),
                _ => json!({}),
            };
            Box::pin(async move { Ok(ok_response(result)) })
        }
    }
    let store = surface_store(Arc::new(HugeRead));
    within("subscribe", store.subscribe("w1", "s1")).await;
    let state = store.snapshot();
    assert_eq!(state.subscribed.as_deref(), Some("s1"));
    assert_eq!(state.rev, 0);
    assert!(state.screen.rows.len() <= MAX_ROWS);
    assert!(state.screen.rows.iter().all(String::is_empty));
}

// MARK: checksum reconcile (ChecksumReconcileTests)

#[tokio::test]
async fn mismatch_triggers_full_request() {
    let rpc = Arc::new(StubRpc::new());
    let store = surface_store(rpc.clone());
    store.set_selection(Some("w"), Some("s"));
    let frame: ScreenFull = serde_json::from_str(
        r#"{"surface_id":"s","rev":1,"rows":["a","b"],"cols":1,"rowsCount":2,"cursor":{"x":0,"y":0}}"#,
    )
    .unwrap();
    store.ingest(&PushFrame::ScreenFull(frame));
    store.ingest(&PushFrame::ScreenChecksum(ScreenChecksum {
        surface_id: "s".into(),
        rev: 1,
        hash: "deadbeef00000000".into(),
    }));

    eventually("read_text", || {
        has_call(&rpc.calls(), "surface.read_text", &[])
    })
    .await;
    eventually("the fresh screen", || rows(&store) == ["fresh"]).await;
    assert_eq!(store.snapshot().rev, 2);
}

#[tokio::test(start_paused = true)]
async fn matching_checksum_uses_raw_ansi_rows_and_avoids_full_request() {
    let rpc = Arc::new(StubRpc::new());
    let store = surface_store(rpc.clone());
    store.set_selection(Some("w"), Some("s"));
    let raw = vec![
        "\u{1B}[38;5;202mhot\u{1B}[0m".to_owned(),
        "plain".to_owned(),
    ];
    let cursor = CursorPos::new(1, 0);
    store.ingest(&PushFrame::ScreenFull(ScreenFull {
        surface_id: "s".into(),
        rev: 2,
        rows: raw.clone(),
        cols: 5,
        rows_count: 2,
        cursor,
    }));

    // The checksum of these raw rows and cursor (1, 0), computed with Python's hashlib; the
    // same vector is pinned in cmux-proto's hasher tests.
    store.ingest(&PushFrame::ScreenChecksum(ScreenChecksum {
        surface_id: "s".into(),
        rev: 2,
        hash: "7326c9e46608aab3".into(),
    }));

    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!has_call(&rpc.calls(), "surface.read_text", &[]));
}

#[tokio::test(start_paused = true)]
async fn checksum_for_another_surface_is_ignored() {
    let rpc = Arc::new(StubRpc::new());
    let store = surface_store(rpc.clone());
    store.set_selection(Some("w"), Some("s"));
    store.ingest(&PushFrame::ScreenChecksum(ScreenChecksum {
        surface_id: "other".into(),
        rev: 1,
        hash: "deadbeef00000000".into(),
    }));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(rpc.calls().is_empty());
}

// MARK: Linux additions, safety guards and Swift bug fixes

#[tokio::test(start_paused = true)]
async fn malformed_screen_frame_reads_the_subscribed_surface_again() {
    let rpc = Arc::new(StubRpc::new());
    let store = surface_store(rpc.clone());
    store.set_selection(Some("w"), Some("s"));

    store.resync_after_malformed_frame(Some("other"));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(
        rpc.calls().is_empty(),
        "a frame for another surface is ignored"
    );

    store.resync_after_malformed_frame(Some("s"));
    eventually("read_text", || {
        has_call(
            &rpc.calls(),
            "surface.read_text",
            &[("surface_id", json!("s"))],
        )
    })
    .await;
}

/// The skipped row also keeps the diff's revision from being marked applied (Linux fix): the
/// screen is not the one the relay has at that revision.
#[tokio::test]
async fn diff_row_past_the_growth_guard_is_skipped_and_resyncs() {
    let rpc = Arc::new(StubRpc::new());
    let store = surface_store(rpc.clone());
    store.set_selection(Some("w"), Some("s"));
    store.ingest(&full_frame("s", 1, "a"));

    store.ingest(&PushFrame::ScreenDiff(ScreenDiff {
        surface_id: "s".into(),
        rev: 2,
        ops: vec![DiffOp::Row {
            y: i64::MAX,
            text: "far".into(),
        }],
    }));

    assert_eq!(rows(&store).len(), 2, "the grid did not grow");
    assert_eq!(
        store.snapshot().rev,
        1,
        "the refused diff's revision is not applied"
    );
    eventually("read_text", || {
        has_call(&rpc.calls(), "surface.read_text", &[])
    })
    .await;
}

#[tokio::test]
async fn full_frame_with_negative_row_count_resyncs_instead_of_trapping() {
    let rpc = Arc::new(StubRpc::new());
    let store = surface_store(rpc.clone());
    store.set_selection(Some("w"), Some("s"));
    for (cols, rows_count) in [(12, -1), (12, i64::MAX), (-1, 2)] {
        store.ingest(&PushFrame::ScreenFull(ScreenFull {
            surface_id: "s".into(),
            rev: 1,
            rows: vec!["x".into()],
            cols,
            rows_count,
            cursor: CursorPos::new(0, 0),
        }));
    }
    assert_eq!(rows(&store).len(), 24, "the screen was left alone");
    eventually("read_text", || {
        has_call(&rpc.calls(), "surface.read_text", &[])
    })
    .await;
}

#[tokio::test]
async fn read_text_at_max_rev_does_not_overflow() {
    let rpc = Arc::new(StubRpc::new());
    let store = surface_store(rpc.clone());
    store.set_selection(Some("w"), Some("s"));
    store.ingest(&PushFrame::ScreenFull(ScreenFull {
        surface_id: "s".into(),
        rev: i64::MAX,
        rows: vec!["a".into()],
        cols: 1,
        rows_count: 1,
        cursor: CursorPos::new(0, 0),
    }));
    store.ingest(&PushFrame::ScreenChecksum(ScreenChecksum {
        surface_id: "s".into(),
        rev: i64::MAX,
        hash: "deadbeef00000000".into(),
    }));
    eventually("the fresh screen", || rows(&store) == ["fresh"]).await;
    assert_eq!(store.snapshot().rev, i64::MAX);
}

#[tokio::test]
async fn every_mutation_notifies() {
    let count = Arc::new(AtomicUsize::new(0));
    let notifier = {
        let count = count.clone();
        ChangeNotifier::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        })
    };
    let rpc: Arc<dyn RpcDispatch> = Arc::new(StubRpc::new());
    let surface = SurfaceStore::new(rpc.clone(), notifier.clone());
    surface.ingest(&full_frame("s1", 1, "a"));
    assert!(count.load(Ordering::SeqCst) >= 1);

    let before = count.load(Ordering::SeqCst);
    let host = HostStatusStore::new(rpc.clone(), notifier.clone());
    host.refresh_battery().await;
    assert!(count.load(Ordering::SeqCst) > before);

    let before = count.load(Ordering::SeqCst);
    NotificationStore::new(notifier)
        .append(record("n", "w", 1), NotificationDeliveryPolicy::InboxOnly);
    assert!(count.load(Ordering::SeqCst) > before);
}

// MARK: host status store

#[tokio::test]
async fn host_status_store_refreshes_battery() {
    let store = HostStatusStore::new(Arc::new(StubRpc::new()), ChangeNotifier::none());

    store.refresh_battery().await;

    let battery = store.battery();
    assert_eq!(battery.percent, Some(88));
    assert_eq!(battery.display_text(), "88% ↯");
    assert_eq!(
        battery.accessibility_text(),
        "MacBook battery 88 percent, charging"
    );
}

#[tokio::test]
async fn host_status_failure_shows_unavailable() {
    let store = HostStatusStore::new(Arc::new(FailingRpc), ChangeNotifier::none());
    store.refresh_battery().await;
    assert_eq!(store.battery(), HostBatteryState::UNAVAILABLE);
    assert_eq!(store.battery().display_text(), "--");
    store.reset();
    assert_eq!(store.battery(), HostBatteryState::UNKNOWN);
}

#[test]
fn battery_text_rules() {
    let state = |available, percent, is_charging, power: Option<&str>| HostBatteryState {
        available,
        percent,
        state: None,
        is_charging,
        power_source: power.map(str::to_owned),
    };
    assert_eq!(
        state(true, Some(40), Some(false), None).display_text(),
        "40%"
    );
    assert_eq!(
        state(false, Some(40), None, Some("AC Power")).display_text(),
        "AC"
    );
    assert_eq!(state(true, None, None, None).display_text(), "--");
    assert_eq!(
        state(true, Some(40), None, None).accessibility_text(),
        "MacBook battery 40 percent"
    );
    assert_eq!(
        state(false, None, None, None).accessibility_text(),
        "MacBook battery unavailable"
    );
}

// MARK: notification store

#[test]
fn notification_store_ingests_full_notification_event() {
    let store = notification_store();
    store.ingest(&event(
        EventCategory::Notification,
        "notification.created",
        json!({
            "id": "n1",
            "workspace_id": "w1",
            "surface_id": "s1",
            "title": "작업 완료",
            "subtitle": "요술마켓",
            "body": "테스트가 끝났습니다.",
            "ts": 42,
            "thread_id": "th1",
        }),
    ));

    let items = store.snapshot().items;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, "n1");
    assert_eq!(items[0].workspace_id, "w1");
    assert_eq!(items[0].surface_id.as_deref(), Some("s1"));
    assert_eq!(items[0].title, "작업 완료");
}

#[test]
fn notification_store_keeps_partial_cmux_notification_events_visible() {
    let store = notification_store();
    store.ingest(&event(
        EventCategory::Notification,
        "notification.created",
        json!({"id": "n-partial", "workspace_id": "w1", "message": "새 알림이 도착했습니다."}),
    ));

    let items = store.snapshot().items;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, "n-partial");
    assert_eq!(items[0].title, "cmux notification");
    assert_eq!(items[0].body, "새 알림이 도착했습니다.");
    assert_eq!(items[0].thread_id, "workspace-w1");
}

#[test]
fn notification_store_stores_generic_notification_created_without_on_new() {
    let store = notification_store();
    let fired = collect_banners(&store);
    store.ingest(&event(
        EventCategory::Notification,
        "notification.created",
        json!({"id": "generic-1", "workspace_id": "w1", "title": "Build finished", "body": "Generic notification"}),
    ));

    let state = store.snapshot();
    assert_eq!(state.items.len(), 1);
    assert_eq!(state.unread_count, 1);
    assert!(fired.lock().unwrap().is_empty());
}

fn needs_input(id: &str) -> PushFrame {
    event(
        EventCategory::Surface,
        "claude.needs_input",
        json!({"id": id, "workspace_id": "w1", "surface_id": "s1", "title": "Claude Code", "body": "needs input"}),
    )
}

#[test]
fn notification_store_suppresses_local_callback_when_disabled() {
    let store = notification_store();
    store.set_local_notifications_enabled(false);
    let fired = collect_banners(&store);

    store.ingest(&needs_input("need-disabled"));

    let state = store.snapshot();
    assert_eq!(state.items.len(), 1);
    assert_eq!(state.unread_count, 1);
    assert!(fired.lock().unwrap().is_empty());
}

#[test]
fn notification_store_fires_local_callback_for_needs_input_when_enabled() {
    let store = notification_store();
    let fired = collect_banners(&store);

    store.ingest(&needs_input("need-enabled"));

    assert_eq!(store.snapshot().unread_count, 1);
    assert_eq!(*fired.lock().unwrap(), ["need-enabled"]);
}

#[test]
fn notification_store_mark_all_read_clears_unread_counts() {
    let store = notification_store();
    store.append(record("n1", "w1", 1), NotificationDeliveryPolicy::InboxOnly);
    store.append(record("n2", "w2", 2), NotificationDeliveryPolicy::InboxOnly);
    assert_eq!(store.snapshot().unread_count, 2);

    store.mark_all_read();

    let state = store.snapshot();
    assert_eq!(state.unread_count, 0);
    assert!(state.unread_by_workspace.is_empty());
}

#[test]
fn notification_store_default_append_is_inbox_only() {
    let store = notification_store();
    let fired = collect_banners(&store);

    store.append(
        record("demo-1", "w1", 1),
        NotificationDeliveryPolicy::default(),
    );

    assert_eq!(store.snapshot().items.len(), 1);
    assert!(fired.lock().unwrap().is_empty());
}

#[test]
fn notification_store_ignores_non_notification_events() {
    let store = notification_store();
    store.ingest(&event(
        EventCategory::Workspace,
        "workspace.updated",
        json!({"id": "w1"}),
    ));
    assert!(store.snapshot().items.is_empty());
}

#[test]
fn notification_store_ingests_claude_needs_input_event() {
    let store = notification_store();
    store.ingest(&needs_input("need-1"));
    let items = store.snapshot().items;
    assert_eq!(items[0].id, "need-1");
    assert_eq!(items[0].surface_id.as_deref(), Some("s1"));
    assert_eq!(items[0].title, "Claude Code");
    assert_eq!(items[0].body, "needs input");
}

#[test]
fn notification_store_dedupes_needs_input_without_explicit_id() {
    let store = notification_store();
    let fired = collect_banners(&store);
    let frame = event(
        EventCategory::Unknown,
        "surface.needs-input",
        json!({"workspaceId": "w1", "surfaceId": "s1", "source": "Claude Code", "status": "needs input"}),
    );

    store.ingest(&frame);
    store.ingest(&frame);

    let items = store.snapshot().items;
    let fired = fired.lock().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(fired.len(), 1);
    assert_eq!(items[0].id, fired[0]);
    assert_eq!(items[0].title, "Claude Code needs input");
    assert_eq!(items[0].body, "needs input");
}

#[test]
fn notification_store_ingests_nested_claude_needs_attention_event() {
    let store = notification_store();
    store.ingest(&event(
        EventCategory::Unknown,
        "notification",
        json!({"workspace": "w2", "surface": "s2", "details": {"message": "Claude Code needs your attention"}}),
    ));
    let items = store.snapshot().items;
    assert_eq!(items[0].workspace_id, "w2");
    assert_eq!(items[0].surface_id.as_deref(), Some("s2"));
    assert_eq!(items[0].title, "Claude Code needs input");
    assert_eq!(items[0].body, "Claude Code needs your attention");
}

#[test]
fn notification_store_ingests_codex_hook_permission_prompt_event() {
    let store = notification_store();
    store.ingest(&event(
        EventCategory::Hook,
        "codex.permission_prompt",
        json!({"workspace_id": "w3", "surface_id": "s3", "source": "Codex", "message": "approval required"}),
    ));
    let items = store.snapshot().items;
    assert_eq!(items[0].title, "Codex needs input");
    assert_eq!(items[0].body, "approval required");
}

#[test]
fn notification_store_does_not_alarm_generic_approval_noise() {
    let store = notification_store();
    store.ingest(&event(
        EventCategory::Workspace,
        "workspace.updated",
        json!({"workspace_id": "w4", "source": "billing", "message": "approval required"}),
    ));
    assert!(store.snapshot().items.is_empty());
}

#[test]
fn notification_store_labels_unknown_hook_needs_input_as_cmux_hook() {
    let store = notification_store();
    store.ingest(&event(
        EventCategory::Hook,
        "surface.needs-input",
        json!({"workspace_id": "w5", "message": "needs input"}),
    ));
    let items = store.snapshot().items;
    assert_eq!(items[0].title, "cmux hook needs input");
    assert_eq!(items[0].body, "needs input");
}

#[test]
fn notification_store_fires_on_new_once_for_repeated_needs_input_id() {
    let store = notification_store();
    let fired = collect_banners(&store);
    let frame = event(
        EventCategory::Surface,
        "surface.needs-input",
        json!({"id": "dup-1", "workspace_id": "w1", "source": "Claude Code", "body": "needs input"}),
    );
    store.ingest(&frame);
    store.ingest(&frame);
    assert_eq!(*fired.lock().unwrap(), ["dup-1"]);
}

#[test]
fn notification_store_caps_newest_first() {
    let store = notification_store();
    for i in 0..205 {
        store.append(
            record(&format!("n{i}"), "w", i),
            NotificationDeliveryPolicy::InboxOnly,
        );
    }
    let items = store.snapshot().items;
    assert_eq!(items.len(), NOTIFICATION_LIMIT);
    assert_eq!(items[0].id, "n204");
    assert_eq!(items[NOTIFICATION_LIMIT - 1].id, "n5");
}

#[test]
fn notification_store_unread_count_drops_when_workspace_seen() {
    let store = notification_store();
    store.append(record("n1", "w1", 1), NotificationDeliveryPolicy::InboxOnly);
    store.append(record("n2", "w2", 2), NotificationDeliveryPolicy::InboxOnly);

    store.mark_workspace_seen("w1");

    let state = store.snapshot();
    assert_eq!(state.unread_count, 1);
    assert!(!state.unread_by_workspace.contains_key("w1"));
    assert_eq!(state.unread_by_workspace.get("w2"), Some(&1));
}

#[test]
fn evicting_an_old_duplicate_keeps_the_newer_copy_read_and_seen() {
    // Swift bug fixed (NotificationStore.swift:25-31): evicting a record forgets its id in
    // `seenIds` and `readIds` even when a newer record with the same id is still in the
    // inbox, so that copy turns unread again and the next duplicate raises a second banner.
    let store = notification_store();
    let fired = collect_banners(&store);
    store.append(
        record("dup", "w", 0),
        NotificationDeliveryPolicy::UserInputRequired,
    );
    for i in 1..NOTIFICATION_LIMIT - 1 {
        store.append(
            record(&format!("n{i}"), "w", 1),
            NotificationDeliveryPolicy::InboxOnly,
        );
    }
    store.append(
        record("dup", "w", 2),
        NotificationDeliveryPolicy::UserInputRequired,
    );
    assert_eq!(
        store.snapshot().items.len(),
        NOTIFICATION_LIMIT,
        "nothing evicted yet"
    );
    store.mark_all_read();

    // One more record evicts the oldest, the first "dup", after everything was read.
    store.append(
        record("last", "w", 3),
        NotificationDeliveryPolicy::InboxOnly,
    );

    let state = store.snapshot();
    assert_eq!(state.items.iter().filter(|r| r.id == "dup").count(), 1);
    assert_eq!(
        state.unread_count, 1,
        "only \"last\" is unread; the kept \"dup\" stays read"
    );
    store.append(
        record("dup", "w", 4),
        NotificationDeliveryPolicy::UserInputRequired,
    );
    assert_eq!(
        *fired.lock().unwrap(),
        ["dup"],
        "the kept id raises no second banner"
    );
}

#[test]
fn debug_output_never_contains_the_typed_text() {
    let sent = InputStatus::Sent("Sent ls -la /secret".into());
    let failed = InputStatus::Failed("relay said: no /secret".into());
    assert_eq!(format!("{sent:?}"), "Sent(<19 bytes>)");
    assert_eq!(format!("{failed:?}"), "Failed(<22 bytes>)");
    assert_eq!(format!("{:?}", InputStatus::Sending), "Sending");
    let mut state = SurfaceStore::new(
        Arc::new(crate::dispatch::OfflineRpcDispatch::new()),
        ChangeNotifier::none(),
    )
    .snapshot();
    state.input_status = sent;
    assert!(!format!("{state:?}").contains("secret"));
}
