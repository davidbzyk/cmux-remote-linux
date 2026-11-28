//! Ports of `LiveConnectionOpenSequenceTests`, plus session tests over the fake socket that
//! play the relay: the open order, close codes, the reconnect preflight, close, and the Linux
//! additions.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmux_proto::{EventCategory, EventFrame, PushFrame};
use serde_json::{Value, json};

use super::*;
use crate::stores::ConnectionState;
use crate::test_support::{ScriptedPreparer, SleepGate, eventually, within};
use crate::ws::tests::{FakeConnection, FakeFactory};

#[tokio::test]
async fn immediate_open_completes_initialization_before_initial_refreshes() {
    let events = Arc::new(Mutex::new(Vec::new()));
    let push = |name: &'static str| {
        let events = events.clone();
        async move { events.lock().unwrap().push(name) }
    };

    run_open_sequence(
        push("hello"),
        push("remote-files"),
        push("surface-resubscribe"),
        push("workspace.list"),
        push("host.battery"),
    )
    .await;

    assert_eq!(
        *events.lock().unwrap(),
        [
            "hello",
            "remote-files",
            "surface-resubscribe",
            "workspace.list",
            "host.battery"
        ]
    );
}

#[tokio::test]
async fn reconnect_runs_workspace_and_host_refresh_once_per_open() {
    let counts = Arc::new(Mutex::new([0_u32; 3]));
    let bump = |index: usize| {
        let counts = counts.clone();
        async move { counts.lock().unwrap()[index] += 1 }
    };
    for _ in 0..2 {
        run_open_sequence(async {}, async {}, bump(0), bump(1), bump(2)).await;
    }
    assert_eq!(*counts.lock().unwrap(), [2, 2, 2]);
}

#[test]
fn hello_keys_are_sorted_like_the_swift_deterministic_encoder() {
    assert_eq!(
        hello_text("d1", "0.1.0").as_deref(),
        Some(r#"{"appVersion":"0.1.0","deviceId":"d1","protocolVersion":1}"#)
    );
}

struct Harness {
    factory: Arc<FakeFactory>,
    session: LiveRelaySession,
    events: Arc<Mutex<Vec<String>>>,
    stores: Arc<Mutex<Option<SessionStores>>>,
}

impl Harness {
    fn new(preparer: ScriptedPreparer, liveness: Option<Duration>, rpc_timeout: Duration) -> Self {
        Self::with(preparer, liveness, rpc_timeout, |_| {})
    }

    fn with(
        preparer: ScriptedPreparer,
        liveness: Option<Duration>,
        rpc_timeout: Duration,
        adjust: impl FnOnce(&mut SessionConfig),
    ) -> Self {
        let factory = FakeFactory::new();
        let notifications = NotificationStore::new(ChangeNotifier::none());
        let mut config = SessionConfig::new(
            "100.64.0.1",
            4399,
            Arc::new(preparer),
            notifications,
            ChangeNotifier::none(),
        );
        config.ws_factory = factory.clone();
        config.app_version = "9.9.9".into();
        config.retrier = RelayCredentialRetrier::new(Arc::new(|_| Box::pin(async {})));
        config.reconnect_delay = Arc::new(|_| Box::pin(async {}));
        config.rpc_timeout = rpc_timeout;
        config.liveness_interval = liveness;
        adjust(&mut config);
        Self {
            factory,
            session: LiveRelaySession::new(config),
            events: Arc::default(),
            stores: Arc::default(),
        }
    }

    fn connect(&self) {
        let event = |events: &Arc<Mutex<Vec<String>>>| {
            let events = events.clone();
            move |text: String| events.lock().unwrap().push(text)
        };
        let stores_ready = event(&self.events);
        let closed = event(&self.events);
        let waiting = event(&self.events);
        let failed = event(&self.events);
        let slot = self.stores.clone();
        self.session.connect(SessionCallbacks {
            on_stores_ready: Box::new(move |stores, _rpc| {
                *slot.lock().unwrap() = Some(stores);
                stores_ready("stores-ready".into());
            }),
            on_closed: Box::new(move |_rpc, code| closed(format!("closed {code}"))),
            on_retry_waiting: Box::new(move |delay| {
                waiting(format!("waiting {}", delay.as_secs()))
            }),
            on_failure: Box::new(move |error| failed(format!("failure {error:?}"))),
        });
    }

    fn events(&self) -> Vec<String> {
        self.events.lock().unwrap().clone()
    }

    fn stores(&self) -> SessionStores {
        self.stores.lock().unwrap().clone().unwrap()
    }

    async fn open(&self, index: usize) -> Arc<FakeConnection> {
        eventually("the connection", || self.factory.connection_count() > index).await;
        let connection = self.factory.connection(index);
        tokio::spawn(play_relay(connection.clone()));
        within("open event", connection.emit_open()).await;
        connection
    }
}

fn credentials() -> AuthCredentials {
    AuthCredentials::new("d1", "tok-1")
}

/// Answers each request the way a small relay would; `host.capabilities` is never answered,
/// so the liveness probe times out.
pub(crate) async fn play_relay(connection: Arc<FakeConnection>) {
    let mut sends = connection.sends();
    while let Some(text) = sends.recv().await {
        let Ok(request) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let (Some(id), Some(method)) = (request["id"].as_str(), request["method"].as_str()) else {
            continue;
        };
        let result = match method {
            "workspace.list" => json!({"workspaces": [{"id": "w1", "title": "one", "index": 0}]}),
            "surface.list" => json!({"surfaces": [{"id": "s1", "title": "sh", "index": 0}]}),
            "surface.read_text" => json!({"text": "hi"}),
            "host.battery" => json!({"available": true, "percent": 88, "is_charging": false}),
            "host.capabilities" => continue,
            _ => json!({}),
        };
        connection.deliver(json!({"id": id, "ok": true, "result": result}).to_string());
    }
}

pub(crate) fn methods(connection: &FakeConnection) -> Vec<String> {
    connection
        .sent()
        .iter()
        .filter_map(|text| serde_json::from_str::<Value>(text).ok())
        .filter_map(|value| value["method"].as_str().map(str::to_owned))
        .collect()
}

#[tokio::test]
async fn connect_opens_with_bearer_and_runs_the_open_sequence_in_order() {
    let harness = Harness::new(
        ScriptedPreparer::new(vec![Ok(credentials())]),
        None,
        Duration::from_secs(5),
    );
    harness.connect();

    let connection = harness.open(0).await;
    let stores = harness.stores();
    eventually("connected", || {
        stores.workspace.connection() == ConnectionState::Connected
            && stores.host_status.battery().percent == Some(88)
    })
    .await;

    assert_eq!(harness.events(), ["stores-ready"]);
    assert!(
        harness
            .factory
            .headers(0)
            .contains(&("Authorization".into(), "Bearer tok-1".into()))
    );
    assert_eq!(harness.factory.protocols(0), ["cmuxremote.v1"]);
    assert_eq!(
        connection.sent()[0],
        r#"{"appVersion":"9.9.9","deviceId":"d1","protocolVersion":1}"#
    );
    assert_eq!(
        methods(&connection),
        ["workspace.list", "surface.list", "host.battery"]
    );
    assert!(harness.session.rpc().is_some());
    within("close", harness.session.close()).await;
}

#[tokio::test(start_paused = true)]
async fn a_session_stopped_before_connect_never_prepares() {
    // Linux guard: unpair can stop a session on another thread between the app installing
    // it and calling `connect`; that late `connect` must not register or open anything.
    let harness = Harness::new(
        ScriptedPreparer::new(vec![Ok(credentials())]),
        None,
        Duration::from_secs(5),
    );
    harness.session.cancel_preparation();
    harness.connect();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(harness.events().is_empty(), "{:?}", harness.events());
    assert_eq!(harness.factory.connection_count(), 0);
}

#[tokio::test]
async fn preparation_failure_reports_and_opens_nothing() {
    let harness = Harness::new(
        ScriptedPreparer::new(vec![Err(AuthError::PairingRemoved)]),
        None,
        Duration::from_secs(5),
    );
    harness.connect();
    eventually("the failure", || !harness.events().is_empty()).await;
    assert_eq!(harness.events(), ["failure PairingRemoved"]);
    assert_eq!(harness.factory.connection_count(), 0);
}

#[tokio::test]
async fn preflight_close_codes_reach_on_closed() {
    let harness = Harness::new(
        ScriptedPreparer::new(vec![Ok(credentials())])
            .with_validate(vec![Err(AuthError::PairingRemoved)]),
        None,
        Duration::from_secs(5),
    );
    harness.connect();
    let connection = harness.open(0).await;

    within("close event", connection.emit_close(1006)).await;

    eventually("the preflight close", || {
        harness.events().contains(&"closed 4401".to_owned())
    })
    .await;
    assert_eq!(
        harness.events(),
        ["stores-ready", "closed 1006", "closed 4401"]
    );
    assert_eq!(
        harness.factory.connection_count(),
        1,
        "no reconnect after 4401"
    );
    within("close", harness.session.close()).await;
}

#[tokio::test]
async fn retryable_reconnect_preflight_reports_a_five_second_wait() {
    let preparer = ScriptedPreparer::new(vec![Ok(credentials())]).with_validate(vec![Err(
        AuthError::RelayUnavailable {
            status: 503,
            retry_after: None,
        },
    )]);
    let harness = Harness::new(preparer, None, Duration::from_secs(5));
    harness.connect();
    let connection = harness.open(0).await;

    within("close event", connection.emit_close(1006)).await;

    eventually("the replacement", || {
        harness.factory.connection_count() == 2
    })
    .await;
    assert_eq!(
        harness.events(),
        ["stores-ready", "closed 1006", "waiting 5"]
    );
    within("close", harness.session.close()).await;
}

#[tokio::test(start_paused = true)]
async fn close_cancels_the_socket_and_ignores_later_callbacks() {
    let harness = Harness::new(
        ScriptedPreparer::new(vec![Ok(credentials())]),
        None,
        Duration::from_secs(5),
    );
    harness.connect();
    let connection = harness.open(0).await;

    within("close", harness.session.close()).await;

    assert!(connection.is_cancelled());
    assert!(harness.session.rpc().is_none());
    within("close event", connection.emit_close(1006)).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(harness.events(), ["stores-ready"]);
}

#[tokio::test]
async fn cmux_reset_resubscribes_the_selected_surface() {
    let harness = Harness::new(
        ScriptedPreparer::new(vec![Ok(credentials())]),
        None,
        Duration::from_secs(5),
    );
    harness.connect();
    let connection = harness.open(0).await;
    let stores = harness.stores();
    within("subscribe", stores.surface.subscribe("w1", "s1")).await;
    stores
        .surface
        .set_history_support_for_test(crate::stores::HistorySupport::Supported);
    let subscribes = |c: &FakeConnection| {
        methods(c)
            .iter()
            .filter(|m| *m == "surface.subscribe")
            .count()
    };
    assert_eq!(subscribes(&connection), 1);

    let reset = PushFrame::Event(EventFrame {
        category: EventCategory::System,
        name: "cmux.reset".into(),
        payload: Value::Null,
    });
    connection.deliver(serde_json::to_string(&reset).unwrap());

    eventually("the resubscribe", || subscribes(&connection) == 2).await;
    // The terminal history support is asked again after a reset.
    assert_eq!(
        stores.surface.history_support(),
        crate::stores::HistorySupport::Unknown
    );
    within("close", harness.session.close()).await;
}

#[tokio::test(start_paused = true)]
async fn a_cmux_reset_from_another_category_does_not_resubscribe() {
    let harness = Harness::new(
        ScriptedPreparer::new(vec![Ok(credentials())]),
        None,
        Duration::from_secs(5),
    );
    harness.connect();
    let connection = harness.open(0).await;
    within("subscribe", harness.stores().surface.subscribe("w1", "s1")).await;
    let subscribes = |c: &FakeConnection| {
        methods(c)
            .iter()
            .filter(|m| *m == "surface.subscribe")
            .count()
    };
    let reset = |category| {
        let frame = PushFrame::Event(EventFrame {
            category,
            name: "cmux.reset".into(),
            payload: Value::Null,
        });
        serde_json::to_string(&frame).unwrap()
    };

    for category in [
        EventCategory::Workspace,
        EventCategory::Agent,
        EventCategory::Unknown,
    ] {
        connection.deliver(reset(category));
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        subscribes(&connection),
        1,
        "only a system cmux.reset resubscribes"
    );

    connection.deliver(reset(EventCategory::System));
    eventually("the resubscribe", || subscribes(&connection) == 2).await;
    within("close", harness.session.close()).await;
}

#[tokio::test(start_paused = true)]
async fn a_reconnect_resubscribes_before_refreshing_workspaces_and_battery() {
    let harness = Harness::new(
        ScriptedPreparer::new(vec![Ok(credentials())]),
        None,
        Duration::from_secs(5),
    );
    harness.connect();
    let first = harness.open(0).await;
    within("subscribe", harness.stores().surface.subscribe("w1", "s1")).await;

    within("close event", first.emit_close(1006)).await;
    let second = harness.open(1).await;
    let battery = "host.battery".to_owned();
    eventually("the open sequence", || methods(&second).contains(&battery)).await;

    let open_steps: Vec<String> = methods(&second)
        .into_iter()
        .filter(|m| ["surface.subscribe", "workspace.list", "host.battery"].contains(&m.as_str()))
        .collect();
    assert_eq!(
        open_steps,
        ["surface.subscribe", "workspace.list", "host.battery"]
    );
    assert_eq!(
        methods(&second).first().map(String::as_str),
        Some("surface.subscribe"),
        "the resubscribe is the first request after the hello"
    );
    within("close", harness.session.close()).await;
}

#[tokio::test]
async fn malformed_screen_frame_reads_the_screen_again() {
    let harness = Harness::new(
        ScriptedPreparer::new(vec![Ok(credentials())]),
        None,
        Duration::from_secs(5),
    );
    harness.connect();
    let connection = harness.open(0).await;
    let stores = harness.stores();
    within("subscribe", stores.surface.subscribe("w1", "s1")).await;
    let reads = |c: &FakeConnection| {
        methods(c)
            .iter()
            .filter(|m| *m == "surface.read_text")
            .count()
    };
    let before = reads(&connection);

    connection.deliver(r#"{"type":"screen.full","surface_id":"s1","rev":"not a number"}"#);

    eventually("the read", || reads(&connection) == before + 1).await;
    within("close", harness.session.close()).await;
}

#[tokio::test(start_paused = true)]
async fn timed_out_liveness_probe_forces_one_reconnect() {
    let harness = Harness::new(
        ScriptedPreparer::new(vec![Ok(credentials())]),
        Some(Duration::from_secs(2)),
        Duration::from_secs(1),
    );
    harness.connect();
    let connection = harness.open(0).await;

    eventually("the forced reconnect", || {
        harness.factory.connection_count() >= 2
    })
    .await;

    assert!(connection.is_cancelled());
    assert!(methods(&connection).contains(&LIVENESS_METHOD.to_owned()));
    assert_eq!(harness.events(), ["stores-ready", "closed 1006"]);
    within("close", harness.session.close()).await;
}

#[tokio::test(start_paused = true)]
async fn answered_liveness_probe_keeps_the_socket() {
    let harness = Harness::new(
        ScriptedPreparer::new(vec![Ok(credentials())]),
        Some(Duration::from_secs(2)),
        Duration::from_secs(10),
    );
    harness.connect();
    eventually("the connection", || harness.factory.connection_count() == 1).await;
    let connection = harness.factory.connection(0);
    let replies = connection.clone();
    tokio::spawn(async move {
        let mut sends = replies.sends();
        while let Some(text) = sends.recv().await {
            if let Ok(request) = serde_json::from_str::<Value>(&text)
                && let Some(id) = request["id"].as_str()
            {
                let error = json!({"id": id, "ok": false, "error": {"code": "method_not_found", "message": "no"}});
                replies.deliver(error.to_string());
            }
        }
    });
    within("open event", connection.emit_open()).await;

    tokio::time::sleep(Duration::from_secs(15)).await;
    let probes = methods(&connection)
        .iter()
        .filter(|m| *m == LIVENESS_METHOD)
        .count();
    assert!(probes >= 5, "{probes} probes");
    assert_eq!(
        harness.factory.connection_count(),
        1,
        "an error answer proves liveness"
    );
    assert!(!connection.is_cancelled());
    within("close", harness.session.close()).await;
}

#[tokio::test(start_paused = true)]
async fn the_liveness_probe_is_skipped_while_the_socket_is_closed() {
    let gate = SleepGate::new();
    let harness = Harness::with(
        ScriptedPreparer::new(vec![Ok(credentials())]),
        Some(Duration::from_secs(2)),
        Duration::from_secs(30),
        |config| config.reconnect_delay = gate.sleep_fn(),
    );
    harness.connect();
    let first = harness.open(0).await;
    let battery = "host.battery".to_owned();
    eventually("the open sequence", || methods(&first).contains(&battery)).await;

    within("close event", first.emit_close(1006)).await;
    gate.next_wait().await;
    tokio::time::sleep(Duration::from_secs(7)).await;
    gate.release();
    let second = harness.open(1).await;
    eventually("the open sequence", || methods(&second).contains(&battery)).await;

    let probe = LIVENESS_METHOD.to_owned();
    assert!(!methods(&first).contains(&probe));
    assert!(
        !methods(&second).contains(&probe),
        "no probe was queued while the socket was closed"
    );
    within("close", harness.session.close()).await;
}
