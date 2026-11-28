//! Tests for the app controller: the bootstrap guards, the store swap, close-code banners,
//! unpair with server-side revoke, test notifications, and demo mode.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;

use super::*;
use crate::config::AppOptions;
use crate::credentials::MemoryStore;
use crate::http::{HttpError, HttpRequest, HttpResponse, Method};
use crate::session::tests::{methods, play_relay};
use crate::test_support::eventually;
use crate::util::BoxFuture;
use crate::ws::tests::FakeFactory;

const HOST: &str = "100.64.0.7";

/// The pairing routes: register, me and revoke always succeed.
#[derive(Default)]
struct RelayHttp {
    requests: Mutex<Vec<(Method, String, Option<String>)>>,
}

impl HttpClient for RelayHttp {
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, HttpError>> {
        let body = match (request.method, request.path.as_str()) {
            (Method::Post, "/v1/devices/me/register") => r#"{"device_id":"d1","token":"tok-1"}"#,
            (Method::Get, "/v1/devices/me") => r#"{"device_id":"d1"}"#,
            _ => "",
        };
        let status = if request.method == Method::Delete {
            204
        } else {
            200
        };
        lock(&self.requests).push((request.method, request.path.clone(), request.bearer.clone()));
        let response = HttpResponse {
            status,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: body.as_bytes().to_vec(),
        };
        Box::pin(async move { Ok(response) })
    }
}

struct Fixture {
    app: AppController,
    factory: Arc<FakeFactory>,
    http: Arc<RelayHttp>,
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

fn fixture(options: AppOptions) -> Fixture {
    let factory = FakeFactory::new();
    let http = Arc::new(RelayHttp::default());
    let store = MemoryStore::new();
    let deps = AppDeps {
        credentials: Arc::new(store.clone()),
        http: http.clone(),
        ws_factory: factory.clone(),
        remote_files: Arc::new(NoRemoteFiles),
        configure_session: Some(Arc::new(|config: &mut SessionConfig| {
            config.reconnect_delay = Arc::new(|_| Box::pin(async {}));
            config.liveness_interval = None;
        })),
    };
    let app = AppController::new(Handle::current(), options, deps, ChangeNotifier::none());
    Fixture {
        app,
        factory,
        http,
        store,
    }
}

impl Fixture {
    async fn connect_live(&self) -> Arc<crate::ws::tests::FakeConnection> {
        self.app.bootstrap().await.unwrap();
        eventually("the socket", || self.factory.connection_count() == 1).await;
        let connection = self.factory.connection(0);
        tokio::spawn(play_relay(connection.clone()));
        connection.emit_open().await;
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
    missing.app.bootstrap().await.unwrap();
    assert_eq!(
        missing.app.connection(),
        ConnectionState::Error("Enter the Mac Tailscale address in Settings.".into())
    );

    let public = fixture(options("example.com", false));
    public.app.bootstrap().await.unwrap();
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

    fixture.app.bootstrap().await.unwrap();
    assert_eq!(fixture.factory.connection_count(), 1, "bootstrap runs once");
}

#[tokio::test]
async fn pairing_removed_close_shows_the_unpair_message() {
    let fixture = fixture(options(HOST, false));
    let connection = fixture.connect_live().await;

    connection.emit_close(CLOSE_PAIRING_REMOVED).await;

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

    fixture.app.disconnect().await.unwrap();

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
            Some("tok-1".to_owned())
        )
    );
}

#[tokio::test]
async fn reconnect_closes_the_old_socket_and_opens_a_new_one() {
    let fixture = fixture(options(HOST, false));
    let first = fixture.connect_live().await;

    fixture.app.reconnect().await.unwrap();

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
    result.round_trip.unwrap().await.unwrap().unwrap();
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

    fixture.app.bootstrap().await.unwrap();

    let stores = fixture.app.stores();
    assert_eq!(stores.workspace.snapshot().workspaces.len(), 7);
    assert_eq!(stores.workspace.connection(), ConnectionState::Connected);
    assert_eq!(stores.host_status.battery().percent, Some(88));
    let inbox = stores.notifications.snapshot().items;
    assert_eq!(inbox.len(), 1, "the agent alert from the workspace list");
    assert_eq!(inbox[0].title, "Claude Code needs input");

    stores.surface.subscribe("WS-DEMO-1", "SF-DEMO-1A").await;
    assert_eq!(
        stores.surface.read(|s| s.screen.rows[0].clone()),
        "$ claude code"
    );

    tokio::time::sleep(DEMO_NOTIFICATION_DELAY + Duration::from_millis(10)).await;
    assert_eq!(stores.notifications.snapshot().items.len(), 4);
    assert_eq!(fixture.factory.connection_count(), 0);
}
