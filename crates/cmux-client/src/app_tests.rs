//! Tests for the app controller: the bootstrap guards, the store swap, close-code banners,
//! unpair with server-side revoke, test notifications, and demo mode.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use tokio::sync::Semaphore;

use super::*;
use crate::auth::BearerToken;
use crate::config::AppOptions;
use crate::credentials::{CredentialError, CredentialStore, MemoryStore};
use crate::http::{HttpError, HttpRequest, HttpResponse, Method};
use crate::session::tests::{methods, play_relay};
use crate::test_support::{eventually, within};
use crate::util::BoxFuture;
use crate::ws::tests::FakeFactory;

const HOST: &str = "100.64.0.7";

/// The pairing routes: register and me succeed, revoke answers `delete_status`. A register
/// can be held until the test adds a permit to `register_gate`. A credential check (`GET
/// /v1/devices/me`) can be held at `me_gate` and then fail as an unreachable relay.
struct RelayHttp {
    requests: Mutex<Vec<(Method, String, Option<String>)>>,
    delete_status: Mutex<u16>,
    register_gate: Mutex<Option<Arc<Semaphore>>>,
    me_gate: Mutex<Option<Arc<Semaphore>>>,
}

impl Default for RelayHttp {
    fn default() -> Self {
        Self {
            requests: Mutex::new(Vec::new()),
            delete_status: Mutex::new(204),
            register_gate: Mutex::new(None),
            me_gate: Mutex::new(None),
        }
    }
}

impl RelayHttp {
    fn gate_register(&self) -> Arc<Semaphore> {
        let gate = Arc::new(Semaphore::new(0));
        *lock(&self.register_gate) = Some(gate.clone());
        gate
    }

    /// Holds every later credential check until the gate gets a permit, then fails it with a
    /// transport error, which is retryable.
    fn gate_me_then_fail(&self) -> Arc<Semaphore> {
        let gate = Arc::new(Semaphore::new(0));
        *lock(&self.me_gate) = Some(gate.clone());
        gate
    }

    fn count(&self, method: Method, path: &str) -> usize {
        lock(&self.requests)
            .iter()
            .filter(|(m, p, _)| *m == method && p == path)
            .count()
    }

    fn paths(&self) -> Vec<(Method, String)> {
        lock(&self.requests)
            .iter()
            .map(|(method, path, _)| (*method, path.clone()))
            .collect()
    }
}

impl HttpClient for RelayHttp {
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, HttpError>> {
        let register =
            (request.method, request.path.as_str()) == (Method::Post, "/v1/devices/me/register");
        let body = match (request.method, request.path.as_str()) {
            (Method::Post, "/v1/devices/me/register") => r#"{"device_id":"d1","token":"tok-1"}"#,
            (Method::Get, "/v1/devices/me") => r#"{"device_id":"d1"}"#,
            _ => "",
        };
        let status = if request.method == Method::Delete {
            *lock(&self.delete_status)
        } else {
            200
        };
        lock(&self.requests).push((
            request.method,
            request.path.clone(),
            request.bearer.as_ref().map(BearerToken::authorization),
        ));
        let response = HttpResponse {
            status,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: body.as_bytes().to_vec(),
        };
        let gate = register
            .then(|| lock(&self.register_gate).clone())
            .flatten();
        let me = (request.method, request.path.as_str()) == (Method::Get, "/v1/devices/me");
        let me_gate = me.then(|| lock(&self.me_gate).clone()).flatten();
        Box::pin(async move {
            if let Some(gate) = gate {
                let _permit = gate.acquire().await;
            }
            if let Some(gate) = me_gate {
                let _permit = gate.acquire().await;
                return Err(HttpError::Transport("relay unreachable".into()));
            }
            Ok(response)
        })
    }
}

/// A [`MemoryStore`] whose wipe can be held or failed and whose reads can be failed.
#[derive(Default)]
struct ScriptedStore {
    inner: MemoryStore,
    wipe_gate: Mutex<Option<Arc<Semaphore>>>,
    fail_wipe: AtomicBool,
    fail_reads: AtomicBool,
}

impl ScriptedStore {
    fn gate_wipe(&self) -> Arc<Semaphore> {
        let gate = Arc::new(Semaphore::new(0));
        *lock(&self.wipe_gate) = Some(gate.clone());
        gate
    }

    fn refuse(&self) -> CredentialError {
        CredentialError("secret service call: locked".into())
    }
}

impl CredentialStore for ScriptedStore {
    fn get<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<Option<String>, CredentialError>> {
        Box::pin(async move {
            if self.fail_reads.load(Ordering::SeqCst) {
                return Err(self.refuse());
            }
            self.inner.get(key).await
        })
    }

    fn set<'a>(
        &'a self,
        key: &'a str,
        value: &'a str,
    ) -> BoxFuture<'a, Result<(), CredentialError>> {
        self.inner.set(key, value)
    }

    fn delete<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<(), CredentialError>> {
        self.inner.delete(key)
    }

    fn wipe(&self) -> BoxFuture<'_, Result<(), CredentialError>> {
        let gate = lock(&self.wipe_gate).clone();
        Box::pin(async move {
            if let Some(gate) = gate {
                let _permit = gate.acquire().await;
            }
            if self.fail_wipe.load(Ordering::SeqCst) {
                return Err(self.refuse());
            }
            self.inner.wipe().await
        })
    }
}

struct Fixture {
    app: AppController,
    factory: Arc<FakeFactory>,
    http: Arc<RelayHttp>,
    credentials: Arc<ScriptedStore>,
    store: MemoryStore,
}

fn options(host: &str, demo: bool) -> AppOptions {
    AppOptions {
        host: host.into(),
        port: 4399,
        demo,
        local_notifications_enabled: true,
    }
}

/// Immediate reconnects and no liveness probe, so paused-time tests stay quiet.
fn quiet(config: &mut SessionConfig) {
    config.reconnect_delay = Arc::new(|_| Box::pin(async {}));
    config.liveness_interval = None;
}

fn fixture(options: AppOptions) -> Fixture {
    fixture_with(options, Arc::new(quiet))
}

fn fixture_with(options: AppOptions, configure: ConfigureSession) -> Fixture {
    let factory = FakeFactory::new();
    let http = Arc::new(RelayHttp::default());
    let credentials = Arc::new(ScriptedStore::default());
    let store = credentials.inner.clone();
    let deps = AppDeps {
        credentials: credentials.clone(),
        http: http.clone(),
        ws_factory: factory.clone(),
        remote_files: Arc::new(NoRemoteFiles),
        configure_session: Some(configure),
        auto_store: None,
    };
    let app = AppController::new(Handle::current(), options, deps, ChangeNotifier::none());
    Fixture {
        app,
        factory,
        http,
        credentials,
        store,
    }
}

/// Lets every spawned task run; time is paused in the tests that call it.
async fn settle() {
    tokio::time::sleep(Duration::from_secs(1)).await;
}

impl Fixture {
    async fn connect_live(&self) -> Arc<crate::ws::tests::FakeConnection> {
        within("bootstrap", self.app.bootstrap()).await.unwrap();
        eventually("the socket", || self.factory.connection_count() == 1).await;
        let connection = self.factory.connection(0);
        tokio::spawn(play_relay(connection.clone()));
        within("open event", connection.emit_open()).await;
        eventually("connected", || {
            self.app.connection() == ConnectionState::Connected
        })
        .await;
        connection
    }
}

#[test]
fn messages_and_close_codes_follow_swift() {
    assert_eq!(
        connection_message(&AuthError::PairingRemoved),
        "Pairing was removed on the Mac. Select Unpair This Device, then reconnect."
    );
    assert_eq!(
        connection_message(&AuthError::Transport("x".into())),
        "The Mac relay is unreachable."
    );
    assert_eq!(
        connection_message(&AuthError::RelayRejected(418)),
        "The relay returned an invalid response."
    );
    assert_eq!(
        connection_message(&AuthError::InvalidRelayResponse(
            "response too large".into()
        )),
        "The relay returned an invalid response."
    );
    assert_eq!(
        connection_message(&AuthError::Credentials(CredentialError(
            "secret service connect: timed out".into()
        ))),
        "The pairing store failed (secret service connect: timed out). Unlock the desktop \
         keyring, or check the credentials file."
    );
    assert_eq!(
        connection_state_for_close(4403),
        ConnectionState::Error("This Tailscale account is not allowed by the Mac relay.".into())
    );
    assert_eq!(
        connection_state_for_close(4500),
        ConnectionState::Error("The relay returned an invalid response.".into())
    );
    for code in [0, 1000, 1005, 1006, -1] {
        assert_eq!(
            connection_state_for_close(code),
            ConnectionState::Disconnected
        );
    }
}

#[tokio::test]
async fn bootstrap_refuses_a_missing_or_non_tailscale_host() {
    let missing = fixture(options("", false));
    within("bootstrap", missing.app.bootstrap()).await.unwrap();
    assert_eq!(
        missing.app.connection(),
        ConnectionState::Error("Enter the Mac Tailscale address in Settings.".into())
    );

    let public = fixture(options("example.com", false));
    within("bootstrap", public.app.bootstrap()).await.unwrap();
    assert_eq!(
        public.app.connection(),
        ConnectionState::Error(DISALLOWED_HOST_MESSAGE.into())
    );
    assert_eq!(public.factory.connection_count(), 0);
}

#[tokio::test]
async fn live_bootstrap_pairs_swaps_stores_and_connects_once() {
    let fixture = fixture(options(HOST, false));
    let offline = fixture.app.stores().workspace;

    let connection = fixture.connect_live().await;

    assert_eq!(
        offline.connection(),
        ConnectionState::Connecting,
        "set on the old store"
    );
    let stores = fixture.app.stores();
    assert_eq!(stores.workspace.snapshot().workspaces[0].id, "w1");
    assert_eq!(stores.host_status.battery().percent, Some(88));
    assert_eq!(
        methods(&connection),
        ["workspace.list", "surface.list", "host.battery"]
    );
    let paths: Vec<String> = lock(&fixture.http.requests)
        .iter()
        .map(|r| r.1.clone())
        .collect();
    assert_eq!(paths, ["/v1/devices/me/register"]);

    within("bootstrap", fixture.app.bootstrap()).await.unwrap();
    assert_eq!(fixture.factory.connection_count(), 1, "bootstrap runs once");
}

#[tokio::test]
async fn pairing_removed_close_shows_the_unpair_message() {
    let fixture = fixture(options(HOST, false));
    let connection = fixture.connect_live().await;

    within("close event", connection.emit_close(CLOSE_PAIRING_REMOVED)).await;

    eventually("the banner", || {
        matches!(fixture.app.connection(), ConnectionState::Error(_))
    })
    .await;
    assert_eq!(
        fixture.app.connection(),
        connection_state_for_close(CLOSE_PAIRING_REMOVED)
    );
}

#[tokio::test]
async fn disconnect_wipes_revokes_and_closes() {
    let fixture = fixture(options(HOST, false));
    let connection = fixture.connect_live().await;
    assert!(!fixture.store.keys().is_empty());

    within("unpair", fixture.app.disconnect())
        .await
        .unwrap()
        .unwrap();

    assert!(fixture.store.keys().is_empty(), "the pairing is wiped");
    assert!(connection.is_cancelled());
    assert_eq!(fixture.app.connection(), ConnectionState::Disconnected);
    assert!(
        fixture
            .app
            .stores()
            .workspace
            .snapshot()
            .workspaces
            .is_empty()
    );
    let last = lock(&fixture.http.requests).last().cloned().unwrap();
    assert_eq!(
        last,
        (
            Method::Delete,
            "/v1/devices/me".to_owned(),
            Some("Bearer tok-1".to_owned())
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_bootstrap_queued_before_an_unpair_does_not_pair_again() {
    let fixture = fixture(options(HOST, false));

    let bootstrap = fixture.app.bootstrap();
    let unpair = fixture.app.disconnect();
    within("bootstrap", bootstrap).await.unwrap();
    within("unpair", unpair).await.unwrap().unwrap();
    settle().await;

    assert!(fixture.store.keys().is_empty(), "nothing was stored");
    assert!(fixture.http.paths().is_empty(), "nothing was sent");
    assert_eq!(fixture.factory.connection_count(), 0);
    assert_eq!(fixture.app.connection(), ConnectionState::Disconnected);
}

#[tokio::test(start_paused = true)]
async fn an_unpair_while_the_session_is_being_built_keeps_it_out() {
    // The configure hook runs after the bootstrap's generation check and before the session
    // is installed, so an unpair started there lands exactly in that window.
    type Unpair = JoinHandle<Result<(), UnpairError>>;
    let app_slot: Arc<Mutex<Option<AppController>>> = Arc::default();
    let unpair_slot: Arc<Mutex<Option<Unpair>>> = Arc::default();
    let hook: ConfigureSession = {
        let (app_slot, unpair_slot) = (app_slot.clone(), unpair_slot.clone());
        Arc::new(move |config: &mut SessionConfig| {
            quiet(config);
            if let Some(app) = app_slot.lock().unwrap().take() {
                *unpair_slot.lock().unwrap() = Some(app.disconnect());
            }
        })
    };
    let fixture = fixture_with(options(HOST, false), hook);
    *app_slot.lock().unwrap() = Some(fixture.app.clone());

    within("bootstrap", fixture.app.bootstrap()).await.unwrap();
    let unpair = unpair_slot.lock().unwrap().take();
    within("unpair", unpair.expect("the hook ran"))
        .await
        .unwrap()
        .unwrap();
    settle().await;

    assert!(fixture.store.keys().is_empty(), "nothing was stored");
    assert!(fixture.http.paths().is_empty(), "no registration");
    assert_eq!(fixture.factory.connection_count(), 0);
    assert_eq!(fixture.app.connection(), ConnectionState::Disconnected);
}

#[tokio::test(start_paused = true)]
async fn an_unpair_right_after_a_reconnect_is_not_undone() {
    // Swift bug fixed: `reconnect`'s task calls `bootstrapOnce` after awaiting
    // `session.close()`, so an unpair in between is followed by a fresh registration.
    let fixture = fixture(options(HOST, false));
    fixture.connect_live().await;
    let before = fixture.http.paths().len();

    let reconnect = fixture.app.reconnect();
    let unpair = fixture.app.disconnect();
    within("reconnect", reconnect).await.unwrap();
    within("unpair", unpair).await.unwrap().unwrap();
    settle().await;

    assert!(fixture.store.keys().is_empty(), "the pairing stays wiped");
    assert_eq!(
        fixture.http.paths()[before..],
        [(Method::Delete, "/v1/devices/me".to_owned())],
        "no registration after the unpair"
    );
    assert_eq!(fixture.factory.connection_count(), 1, "no new socket");
    assert_eq!(fixture.app.connection(), ConnectionState::Disconnected);
}

#[tokio::test(start_paused = true)]
async fn a_registration_in_flight_when_unpair_starts_is_never_stored() {
    let fixture = fixture(options(HOST, false));
    let register = fixture.http.gate_register();
    let wipe = fixture.credentials.gate_wipe();
    within("bootstrap", fixture.app.bootstrap()).await.unwrap();
    eventually("the register request", || fixture.http.paths().len() == 1).await;

    let unpair = fixture.app.disconnect();
    register.add_permits(1);
    settle().await;
    assert!(
        fixture.store.keys().is_empty(),
        "the session stopped before the wipe began"
    );
    assert_eq!(fixture.factory.connection_count(), 0);

    wipe.add_permits(1);
    within("unpair", unpair).await.unwrap().unwrap();
    settle().await;
    assert!(
        fixture.store.keys().is_empty(),
        "the late pairing is dropped"
    );
    assert_eq!(fixture.factory.connection_count(), 0);
    assert_eq!(fixture.app.connection(), ConnectionState::Disconnected);
}

#[tokio::test(start_paused = true)]
async fn a_bootstrap_after_unpair_waits_for_the_wipe_and_pairs_fresh() {
    let fixture = fixture(options(HOST, false));
    fixture.connect_live().await;
    let before = fixture.http.paths().len();
    let gate = fixture.credentials.gate_wipe();

    let unpair = fixture.app.disconnect();
    let bootstrap = fixture.app.bootstrap();
    settle().await;
    assert_eq!(
        fixture.http.paths().len(),
        before,
        "the old pairing is not used while the wipe runs"
    );

    gate.add_permits(1);
    within("unpair", unpair).await.unwrap().unwrap();
    within("bootstrap", bootstrap).await.unwrap();
    let register = (Method::Post, "/v1/devices/me/register".to_owned());
    eventually("a fresh registration", || {
        fixture.http.paths()[before..].contains(&register)
    })
    .await;
    assert!(
        !fixture.http.paths()[before..]
            .iter()
            .any(|(method, _)| *method == Method::Get),
        "the wiped pairing is never validated again"
    );
}

#[tokio::test]
async fn stores_from_a_session_that_is_no_longer_active_are_ignored() {
    let fixture = fixture(options(HOST, false));
    fixture.connect_live().await;
    let rpc = lock(&fixture.app.inner.state).active_rpc.clone().unwrap();
    let offline: Arc<dyn RpcDispatch> = Arc::new(OfflineRpcDispatch::new());
    let stale = SessionStores {
        workspace: WorkspaceStore::new(offline.clone(), ChangeNotifier::none()),
        surface: SurfaceStore::new(offline.clone(), ChangeNotifier::none()),
        host_status: HostStatusStore::new(offline, ChangeNotifier::none()),
    };

    let callbacks = fixture.app.inner.session_callbacks(u64::MAX);
    (callbacks.on_stores_ready)(stale, rpc);

    let stores = fixture.app.stores();
    assert_eq!(stores.workspace.snapshot().workspaces[0].id, "w1");
    assert_eq!(stores.host_status.battery().percent, Some(88));
}

#[tokio::test]
async fn a_failed_reconnect_check_shows_recovering() {
    // `onRetryWaiting` sets `.recovering` (CmuxRemoteApp.swift:198-200).
    let fixture = fixture(options(HOST, false));
    let connection = fixture.connect_live().await;
    let gate = fixture.http.gate_me_then_fail();
    connection.emit_close(1006).await;
    gate.add_permits(1);
    eventually("recovering", || {
        fixture.app.connection() == ConnectionState::Recovering
    })
    .await;
}

#[tokio::test]
async fn a_stale_reconnect_check_does_not_mark_the_stores_that_replaced_it() {
    // The reconnect preflight runs after the socket client dropped its cancel token, so an
    // unpair cannot stop a credential check already in flight. When that check then fails
    // with a retryable error it reports retry waiting, which must not reach the stores the
    // unpair installed. Swift's `onRetryWaiting` has no guard (CmuxRemoteApp.swift:198-200).
    let fixture = fixture(options(HOST, false));
    let connection = fixture.connect_live().await;
    let gate = fixture.http.gate_me_then_fail();
    let checks = fixture.http.count(Method::Get, "/v1/devices/me");
    connection.emit_close(1006).await;
    eventually("the reconnect's credential check", || {
        fixture.http.count(Method::Get, "/v1/devices/me") > checks
    })
    .await;

    within("unpair", fixture.app.disconnect())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(fixture.app.connection(), ConnectionState::Disconnected);

    gate.add_permits(1);
    eventually("the check to fail", || gate.available_permits() == 0).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(fixture.app.connection(), ConnectionState::Disconnected);
}

#[tokio::test]
async fn a_failed_revoke_still_wipes_resets_and_is_reported() {
    let fixture = fixture(options(HOST, false));
    fixture.connect_live().await;
    *lock(&fixture.http.delete_status) = 500;

    let error = within("unpair", fixture.app.disconnect())
        .await
        .unwrap()
        .unwrap_err();

    assert_eq!(error.steps(), [UnpairStep::Revoke]);
    assert!(
        matches!(
            error.failures[0].error,
            AuthError::RelayUnavailable { status: 500, .. }
        ),
        "{error:?}"
    );
    assert!(error.wiped());
    assert!(
        error
            .to_string()
            .ends_with("The pairing on this computer is already gone."),
        "{error}"
    );
    assert!(fixture.store.keys().is_empty(), "the pairing is wiped");
    assert_eq!(fixture.app.connection(), ConnectionState::Disconnected);
    assert!(
        fixture
            .app
            .stores()
            .workspace
            .snapshot()
            .workspaces
            .is_empty()
    );
}

#[tokio::test]
async fn a_failed_wipe_is_reported_and_the_ui_still_resets() {
    let fixture = fixture(options(HOST, false));
    fixture.connect_live().await;
    fixture.credentials.fail_wipe.store(true, Ordering::SeqCst);

    let error = within("unpair", fixture.app.disconnect())
        .await
        .unwrap()
        .unwrap_err();

    assert_eq!(error.steps(), [UnpairStep::Wipe]);
    assert!(!error.wiped());
    assert!(error.to_string().contains("locked"), "{error}");
    assert!(!error.to_string().contains("already gone"), "{error}");
    assert_eq!(fixture.app.connection(), ConnectionState::Disconnected);
    assert!(
        fixture
            .app
            .stores()
            .workspace
            .snapshot()
            .workspaces
            .is_empty()
    );
    assert_eq!(
        fixture.http.paths().last(),
        Some(&(Method::Delete, "/v1/devices/me".to_owned())),
        "the revoke still goes out"
    );
}

#[tokio::test]
async fn every_failed_unpair_step_is_reported() {
    let fixture = fixture(options(HOST, false));
    fixture.connect_live().await;
    fixture.credentials.fail_wipe.store(true, Ordering::SeqCst);
    *lock(&fixture.http.delete_status) = 500;

    let error = within("unpair", fixture.app.disconnect())
        .await
        .unwrap()
        .unwrap_err();

    assert_eq!(error.steps(), [UnpairStep::Wipe, UnpairStep::Revoke]);
    let text = error.to_string();
    assert!(
        text.starts_with("unpair: deleting the saved pairing failed: "),
        "{text}"
    );
    assert!(
        text.contains("; revoking the pairing on the Mac failed: "),
        "{text}"
    );
    assert!(!text.contains("tok-1"), "{text}");
}

#[tokio::test]
async fn a_failed_read_skips_the_revoke_and_still_wipes() {
    let fixture = fixture(options(HOST, false));
    fixture.connect_live().await;
    fixture.credentials.fail_reads.store(true, Ordering::SeqCst);

    let error = within("unpair", fixture.app.disconnect())
        .await
        .unwrap()
        .unwrap_err();

    assert_eq!(error.steps(), [UnpairStep::Read]);
    assert!(fixture.store.keys().is_empty(), "the pairing is wiped");
    assert!(
        !fixture
            .http
            .paths()
            .iter()
            .any(|(method, _)| *method == Method::Delete),
        "nothing to revoke with"
    );
    assert_eq!(fixture.app.connection(), ConnectionState::Disconnected);
}

#[tokio::test]
async fn reconnect_closes_the_old_socket_and_opens_a_new_one() {
    let fixture = fixture(options(HOST, false));
    let first = fixture.connect_live().await;

    within("reconnect", fixture.app.reconnect()).await.unwrap();

    assert!(first.is_cancelled());
    eventually("the new socket", || fixture.factory.connection_count() == 2).await;
    let paths: Vec<String> = lock(&fixture.http.requests)
        .iter()
        .map(|r| r.1.clone())
        .collect();
    assert_eq!(
        paths,
        ["/v1/devices/me/register", "/v1/devices/me"],
        "the pairing is reused"
    );
}

#[tokio::test]
async fn test_notification_raises_a_banner_and_round_trips() {
    let fixture = fixture(options(HOST, false));
    let banners = Arc::new(Mutex::new(Vec::new()));
    {
        let banners = banners.clone();
        fixture.app.set_notification_presenter(move |record| {
            banners.lock().unwrap().push(record.title.clone())
        });
    }
    let connection = fixture.connect_live().await;

    let result = fixture.app.trigger_test_notification();

    assert!(result.local_banner_requested);
    within("round trip", result.round_trip.unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(*banners.lock().unwrap(), ["cmux test notification"]);
    let items = fixture.app.stores().notifications.snapshot().items;
    assert_eq!(items[0].workspace_id, "w1");
    assert_eq!(items[0].thread_id, "workspace-w1");
    assert!(items[0].id.starts_with("local-test-"));
    let sent = connection.sent();
    let create = sent
        .iter()
        .find(|text| text.contains("notification.create"))
        .unwrap();
    let request: serde_json::Value = serde_json::from_str(create).unwrap();
    assert_eq!(
        request["params"],
        json!({"workspace_id": "w1", "title": "cmux round-trip", "body": "relay → cmux → events.stream → Linux"})
    );
}

#[tokio::test]
async fn test_notification_offline_stays_in_the_inbox_when_banners_are_off() {
    let fixture = fixture(options("", false));
    fixture.app.set_local_notifications_enabled(false);
    let result = fixture.app.trigger_test_notification();
    assert!(!result.local_banner_requested);
    assert!(result.round_trip.is_none());
    let items = fixture.app.stores().notifications.snapshot().items;
    assert_eq!(items[0].workspace_id, "test-workspace");
}

#[tokio::test(start_paused = true)]
async fn demo_bootstrap_fills_the_stores_then_the_inbox() {
    let fixture = fixture(options("", true));

    within("bootstrap", fixture.app.bootstrap()).await.unwrap();

    let stores = fixture.app.stores();
    assert_eq!(stores.workspace.snapshot().workspaces.len(), 7);
    assert_eq!(stores.workspace.connection(), ConnectionState::Connected);
    assert_eq!(stores.host_status.battery().percent, Some(88));
    let inbox = stores.notifications.snapshot().items;
    assert_eq!(inbox.len(), 1, "the agent alert from the workspace list");
    assert_eq!(inbox[0].title, "Claude Code needs input");

    within(
        "subscribe",
        stores.surface.subscribe("WS-DEMO-1", "SF-DEMO-1A"),
    )
    .await;
    assert_eq!(
        stores.surface.read(|s| s.screen.rows[0].clone()),
        "$ claude code"
    );

    tokio::time::sleep(DEMO_NOTIFICATION_DELAY + Duration::from_millis(10)).await;
    assert_eq!(stores.notifications.snapshot().items.len(), 4);
    assert_eq!(fixture.factory.connection_count(), 0);
}

#[tokio::test(start_paused = true)]
async fn leaving_demo_with_no_host_stops_routing_to_the_demo() {
    // Swift bug: `reconnect` resets the demo stores but keeps them (CmuxRemoteApp.swift:284-297)
    // and the no-host bootstrap installs none (:153-156), so the list's next refresh shows the
    // demo workspaces as a connected Mac.
    let fixture = fixture(options("", true));
    within("bootstrap", fixture.app.bootstrap()).await.unwrap();
    let demo_store = fixture.app.stores().workspace;

    fixture.app.set_options(options("", false));
    within("reconnect", fixture.app.reconnect()).await.unwrap();

    assert_eq!(
        fixture.app.connection(),
        ConnectionState::Error(connection_message(&AuthError::MissingHost))
    );
    let workspace = fixture.app.stores().workspace;
    within("refresh", workspace.refresh()).await;
    let state = workspace.snapshot();
    assert!(state.workspaces.is_empty(), "{:?}", state.workspaces);
    assert_eq!(
        state.connection,
        ConnectionState::Error("offline: Configure Mac host in Settings".to_owned())
    );

    // A refresh still running on the old demo store never reaches the live one.
    within("late refresh", demo_store.refresh()).await;
    assert!(
        fixture
            .app
            .stores()
            .workspace
            .snapshot()
            .workspaces
            .is_empty()
    );
}

#[tokio::test]
async fn credential_status_reports_the_auto_store_backend_once_chosen() {
    let fixture = fixture(options(HOST, false));
    assert_eq!(fixture.app.credential_status(), None, "not an AutoStore");

    let path = std::env::temp_dir()
        .join(format!("cmux-app-test-{}", uuid::Uuid::new_v4().simple()))
        .join("credentials.json");
    let refuse: crate::credentials::KeyringConnector = Arc::new(|| {
        Box::pin(async {
            Err(crate::credentials::KeyringError::Failed(CredentialError(
                "secret service connect: no bus".into(),
            )))
        })
    });
    let store = Arc::new(AutoStore::with_keyring("cmux-remote", &path, refuse));
    let mut deps = AppDeps::production().unwrap();
    deps.credentials = store.clone();
    deps.auto_store = Some(store.clone());
    let app = AppController::new(
        Handle::current(),
        options(HOST, false),
        deps,
        ChangeNotifier::none(),
    );
    assert_eq!(app.credential_status(), None, "nothing chosen yet");

    within("backend", store.resolve_backend()).await;
    let status = app.credential_status().unwrap();
    assert_eq!(status.backend, crate::credentials::CredentialBackend::File);
    assert!(status.fallback_reason.unwrap().contains("no bus"));
}
