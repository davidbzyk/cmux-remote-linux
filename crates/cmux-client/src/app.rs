//! The UI-free app controller: the port of the orchestration in `CmuxRemoteApp.swift` and
//! `CmuxRemoteApp+ConnectionMessage.swift`.
//!
//! The controller owns the current stores and swaps them when a session or demo mode builds
//! new ones, so the UI always reads [`AppController::stores`] fresh. Its methods return at once
//! and do their work on the tokio runtime the app passes in; every change reaches the UI
//! through the [`ChangeNotifier`].

use std::future::Future;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use cmux_proto::{NotificationRecord, PushFrame};
use serde_json::json;
use tokio::runtime::Handle;
use tokio::task::JoinHandle;

use crate::auth::{AuthClient, AuthError};
use crate::config::AppOptions;
use crate::credentials::{AutoStore, CredentialError, CredentialStore};
use crate::demo::{self, DemoRpcDispatch};
use crate::dispatch::OfflineRpcDispatch;
use crate::endpoint::is_allowed_relay_host;
use crate::http::{HttpClient, TcpHttpClient};
use crate::rpc::{RpcCallError, RpcClient, RpcDispatch, require_ok};
use crate::session::{
    LiveRelaySession, NoRemoteFiles, RemoteFilesHook, SessionCallbacks, SessionConfig,
    SessionStores,
};
use crate::stores::{
    ConnectionState, HostStatusStore, NewNotificationHandler, NotificationDeliveryPolicy,
    NotificationStore, SurfaceStore, WorkspaceStore,
};
use crate::util::{ChangeNotifier, lock};
use crate::ws::{
    CLOSE_PAIRING_REMOVED, CLOSE_PREFLIGHT_FAILED, CLOSE_REGISTRATION_DENIED, TungsteniteFactory,
    WsConnectionFactory,
};

/// The message for a host outside Tailscale, set before any session starts.
pub const DISALLOWED_HOST_MESSAGE: &str = "Tailscale host or 100.64.0.0/10 address required";

/// How long demo mode waits before filling the inbox.
pub const DEMO_NOTIFICATION_DELAY: Duration = Duration::from_millis(1500);

/// The text shown for an auth failure: Swift's `connectionMessage(for:)`.
pub fn connection_message(error: &AuthError) -> String {
    match error {
        AuthError::PairingRemoved => {
            "Pairing was removed on the Mac. Select Unpair This Device, then reconnect."
        }
        AuthError::RegistrationDenied => "This Tailscale account is not allowed by the Mac relay.",
        AuthError::RelayUnavailable { .. } => {
            "The Mac relay is waiting for Tailscale and will retry automatically."
        }
        AuthError::DisallowedHost => "Enter a Tailscale IP or tailnet DNS name.",
        AuthError::MissingHost => "Enter the Mac Tailscale address in Settings.",
        AuthError::Transport(_) => "The Mac relay is unreachable.",
        AuthError::InvalidRelayResponse
        | AuthError::MissingBearer
        | AuthError::RelayRejected(_)
        | AuthError::Credentials(_) => "The relay returned an invalid response.",
    }
    .to_owned()
}

/// The banner for a socket close code: Swift's `onClosed` switch.
pub fn connection_state_for_close(code: i32) -> ConnectionState {
    match code {
        CLOSE_PAIRING_REMOVED => {
            ConnectionState::Error(connection_message(&AuthError::PairingRemoved))
        }
        CLOSE_REGISTRATION_DENIED => {
            ConnectionState::Error(connection_message(&AuthError::RegistrationDenied))
        }
        CLOSE_PREFLIGHT_FAILED => {
            ConnectionState::Error(connection_message(&AuthError::InvalidRelayResponse))
        }
        _ => ConnectionState::Disconnected,
    }
}

/// Adjusts a session's config before it starts.
pub type ConfigureSession = Arc<dyn Fn(&mut SessionConfig) + Send + Sync>;

/// The services the controller uses. Tests swap in fakes.
#[derive(Clone)]
pub struct AppDeps {
    /// Where the pairing is kept.
    pub credentials: Arc<dyn CredentialStore>,
    /// The pairing routes' HTTP client.
    pub http: Arc<dyn HttpClient>,
    /// Makes WebSocket connections.
    pub ws_factory: Arc<dyn WsConnectionFactory>,
    /// The M6 seam.
    pub remote_files: Arc<dyn RemoteFilesHook>,
    /// Adjusts each session's config before it starts, for tests.
    pub configure_session: Option<ConfigureSession>,
}

impl std::fmt::Debug for AppDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppDeps").finish_non_exhaustive()
    }
}

impl AppDeps {
    /// Secret Service with the file fallback, the TCP HTTP client, tungstenite sockets, and no
    /// remote files.
    ///
    /// # Errors
    ///
    /// Fails when neither `XDG_STATE_HOME` nor `HOME` is set.
    pub fn production() -> Result<Self, CredentialError> {
        Ok(Self {
            credentials: Arc::new(AutoStore::for_app()?),
            http: Arc::new(TcpHttpClient),
            ws_factory: Arc::new(TungsteniteFactory),
            remote_files: Arc::new(NoRemoteFiles),
            configure_session: None,
        })
    }
}

/// The stores the UI draws. Cheap to clone; re-read after every repaint, since a reconnect or
/// demo bootstrap replaces them.
#[derive(Debug, Clone)]
pub struct AppStores {
    /// Workspaces, surfaces and the connection banner.
    pub workspace: WorkspaceStore,
    /// The subscribed terminal.
    pub surface: SurfaceStore,
    /// The Mac's battery.
    pub host_status: HostStatusStore,
    /// The inbox; the same store for the whole run.
    pub notifications: NotificationStore,
}

/// What [`AppController::trigger_test_notification`] did: Swift's `TestNotificationResult`.
#[derive(Debug)]
pub struct TestNotificationResult {
    /// Whether the record asked for a desktop banner.
    pub local_banner_requested: bool,
    /// The relay round trip (`notification.create`), when connected.
    pub round_trip: Option<JoinHandle<Result<(), RpcCallError>>>,
}

struct AppState {
    options: AppOptions,
    workspace: WorkspaceStore,
    surface: SurfaceStore,
    host_status: HostStatusStore,
    active_session: Option<LiveRelaySession>,
    active_rpc: Option<Arc<RpcClient>>,
    bootstrapped: bool,
    presenter: Option<NewNotificationHandler>,
}

struct AppInner {
    runtime: Handle,
    deps: AppDeps,
    notifier: ChangeNotifier,
    notifications: NotificationStore,
    state: Mutex<AppState>,
}

/// The app's connection lifecycle. Cheap to clone.
#[derive(Clone)]
pub struct AppController {
    inner: Arc<AppInner>,
}

impl std::fmt::Debug for AppController {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = lock(&self.inner.state);
        f.debug_struct("AppController")
            .field("options", &state.options)
            .field("bootstrapped", &state.bootstrapped)
            .finish_non_exhaustive()
    }
}

impl AppController {
    /// A controller whose stores start offline. Work runs on `runtime`, which the caller keeps
    /// alive for as long as the controller is used.
    pub fn new(
        runtime: Handle,
        options: AppOptions,
        deps: AppDeps,
        notifier: ChangeNotifier,
    ) -> Self {
        let offline = || -> Arc<dyn RpcDispatch> { Arc::new(OfflineRpcDispatch::new()) };
        let notifications = NotificationStore::new(notifier.clone());
        let state = AppState {
            options,
            workspace: WorkspaceStore::new(offline(), notifier.clone()),
            surface: SurfaceStore::new(offline(), notifier.clone()),
            host_status: HostStatusStore::new(offline(), notifier.clone()),
            active_session: None,
            active_rpc: None,
            bootstrapped: false,
            presenter: None,
        };
        Self {
            inner: Arc::new(AppInner {
                runtime,
                deps,
                notifier,
                notifications,
                state: Mutex::new(state),
            }),
        }
    }

    /// The current stores.
    pub fn stores(&self) -> AppStores {
        let state = lock(&self.inner.state);
        AppStores {
            workspace: state.workspace.clone(),
            surface: state.surface.clone(),
            host_status: state.host_status.clone(),
            notifications: self.inner.notifications.clone(),
        }
    }

    /// The connection banner.
    pub fn connection(&self) -> ConnectionState {
        self.stores().workspace.connection()
    }

    /// The options the next bootstrap uses.
    pub fn options(&self) -> AppOptions {
        lock(&self.inner.state).options.clone()
    }

    /// Replaces the options, as editing Settings does. Call [`reconnect`](Self::reconnect)
    /// to apply a new host or port.
    pub fn set_options(&self, options: AppOptions) {
        let enabled = options.local_notifications_enabled;
        lock(&self.inner.state).options = options;
        self.inner
            .notifications
            .set_local_notifications_enabled(enabled);
    }

    /// Turns desktop banners on or off now and for later bootstraps.
    pub fn set_local_notifications_enabled(&self, enabled: bool) {
        lock(&self.inner.state).options.local_notifications_enabled = enabled;
        self.inner
            .notifications
            .set_local_notifications_enabled(enabled);
    }

    /// Sets what shows a desktop banner, Swift's `notifPresenter`. Installed on bootstrap.
    pub fn set_notification_presenter(
        &self,
        presenter: impl Fn(&NotificationRecord) + Send + Sync + 'static,
    ) {
        lock(&self.inner.state).presenter = Some(Arc::new(presenter));
    }

    /// Runs `future` on the controller's runtime, for UI actions such as
    /// `stores.surface.subscribe(..)`.
    pub fn spawn<F>(&self, future: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.inner.runtime.spawn(future)
    }

    /// Connects (or starts demo mode) once: Swift's `bootstrapOnce`.
    pub fn bootstrap(&self) -> JoinHandle<()> {
        let inner = self.inner.clone();
        self.inner
            .runtime
            .spawn(async move { inner.bootstrap_once().await })
    }

    /// Drops the session, resets the stores and bootstraps again.
    pub fn reconnect(&self) -> JoinHandle<()> {
        let session = self.inner.forget_session();
        let inner = self.inner.clone();
        self.inner.runtime.spawn(async move {
            inner.deps.remote_files.deactivate(false).await;
            if let Some(session) = session {
                session.close().await;
            }
            inner.bootstrap_once().await;
        })
    }

    /// Unpairs: forgets the pairing, resets the stores and closes the session. New for Linux,
    /// the relay is also asked to revoke the pairing (`DELETE /v1/devices/me`), best effort,
    /// with the credentials read before the local wipe.
    pub fn disconnect(&self) -> JoinHandle<()> {
        let (host, port) = {
            let state = lock(&self.inner.state);
            match &state.active_session {
                Some(session) => (session.host().to_owned(), session.port()),
                None => (state.options.host.clone(), state.options.port),
            }
        };
        let session = self.inner.forget_session();
        let inner = self.inner.clone();
        self.inner.runtime.spawn(async move {
            let deps = &inner.deps;
            let auth = AuthClient::new(host, port, deps.credentials.clone(), deps.http.clone());
            let captured = auth.stored_credentials().await.ok().flatten();
            let _ = deps.credentials.wipe().await;
            deps.remote_files.deactivate(true).await;
            if let Some(session) = session {
                session.close().await;
            }
            if let Some(credentials) = captured {
                let _ = auth.unregister(&credentials).await;
            }
        })
    }

    /// Adds a test record to the inbox and, when connected, asks the relay to send one back
    /// through cmux: Swift's `triggerTestNotification`.
    pub fn trigger_test_notification(&self) -> TestNotificationResult {
        let (workspace_id, enabled, rpc) = {
            let state = lock(&self.inner.state);
            let workspace_id = state
                .workspace
                .read(|w| {
                    w.selected_id
                        .clone()
                        .or_else(|| w.workspaces.first().map(|ws| ws.id.clone()))
                })
                .unwrap_or_else(|| "test-workspace".to_owned());
            (
                workspace_id,
                state.options.local_notifications_enabled,
                state.active_rpc.clone(),
            )
        };
        let record = NotificationRecord {
            id: format!(
                "local-test-{}",
                uuid::Uuid::new_v4().to_string().to_uppercase()
            ),
            workspace_id: workspace_id.clone(),
            surface_id: None,
            title: "cmux test notification".to_owned(),
            subtitle: Some("Settings → SEND TEST NOTIFICATION".to_owned()),
            body: "This should appear in Inbox and as a desktop notification while the app is \
                   in the background."
                .to_owned(),
            ts: crate::stores::now_unix(),
            thread_id: format!("workspace-{workspace_id}"),
        };
        let notifications = &self.inner.notifications;
        notifications.set_local_notifications_enabled(enabled);
        notifications.append(
            record,
            if enabled {
                NotificationDeliveryPolicy::UserInitiatedTest
            } else {
                NotificationDeliveryPolicy::InboxOnly
            },
        );
        let round_trip = rpc.map(|rpc| {
            self.inner.runtime.spawn(async move {
                let params = json!({
                    "workspace_id": workspace_id,
                    "title": "cmux round-trip",
                    "body": "relay → cmux → events.stream → Linux",
                });
                require_ok(rpc.call("notification.create", params).await?)?;
                Ok(())
            })
        });
        TestNotificationResult {
            local_banner_requested: enabled,
            round_trip,
        }
    }
}

impl AppInner {
    /// Clears the session and resets the stores, the synchronous half of Swift's `reconnect`
    /// and `disconnect`.
    fn forget_session(&self) -> Option<LiveRelaySession> {
        let mut state = lock(&self.state);
        let session = state.active_session.take();
        state.active_rpc = None;
        state.workspace.reset();
        state.surface.reset();
        state.host_status.reset();
        state.bootstrapped = false;
        session
    }

    fn workspace(&self) -> WorkspaceStore {
        lock(&self.state).workspace.clone()
    }

    async fn bootstrap_once(self: &Arc<Self>) {
        let (options, presenter) = {
            let mut state = lock(&self.state);
            if state.bootstrapped {
                return;
            }
            state.bootstrapped = true;
            (state.options.clone(), state.presenter.clone())
        };
        self.notifications
            .set_local_notifications_enabled(options.local_notifications_enabled);
        if let Some(presenter) = presenter {
            self.notifications
                .set_on_new(move |record| presenter(record));
        }
        if options.demo {
            self.bootstrap_demo().await;
            return;
        }
        let (host, port) = (options.host, options.port);
        if host.is_empty() {
            self.workspace()
                .set_connection(ConnectionState::Error(connection_message(
                    &AuthError::MissingHost,
                )));
            return;
        }
        if !is_allowed_relay_host(&host) {
            self.workspace()
                .set_connection(ConnectionState::Error(DISALLOWED_HOST_MESSAGE.to_owned()));
            return;
        }

        let deps = &self.deps;
        let auth = AuthClient::new(
            host.clone(),
            port,
            deps.credentials.clone(),
            deps.http.clone(),
        );
        let mut config = SessionConfig::new(
            host,
            port,
            Arc::new(auth),
            self.notifications.clone(),
            self.notifier.clone(),
        );
        config.ws_factory = deps.ws_factory.clone();
        config.remote_files = deps.remote_files.clone();
        if let Some(configure) = &deps.configure_session {
            configure(&mut config);
        }
        let session = LiveRelaySession::new(config);
        let workspace = {
            let mut state = lock(&self.state);
            state.active_session = Some(session.clone());
            state.workspace.clone()
        };
        workspace.set_connection(ConnectionState::Connecting);
        session.connect(self.session_callbacks(session.id()));
    }

    fn session_callbacks(self: &Arc<Self>, session_id: u64) -> SessionCallbacks {
        let weak = Arc::downgrade(self);
        let app = move || Weak::upgrade(&weak);
        let (ready, closed, waiting, failed) = (app.clone(), app.clone(), app.clone(), app);
        SessionCallbacks {
            on_stores_ready: Box::new(move |stores: SessionStores, rpc| {
                let Some(app) = ready() else { return };
                {
                    let mut state = lock(&app.state);
                    state.workspace = stores.workspace;
                    state.surface = stores.surface;
                    state.host_status = stores.host_status;
                    state.active_rpc = Some(rpc);
                }
                app.notifier.notify();
            }),
            on_closed: Box::new(move |rpc, code| {
                let Some(app) = closed() else { return };
                let workspace = {
                    let state = lock(&app.state);
                    if !state
                        .active_rpc
                        .as_ref()
                        .is_some_and(|active| Arc::ptr_eq(active, &rpc))
                    {
                        return;
                    }
                    state.workspace.clone()
                };
                workspace.set_connection(connection_state_for_close(code));
                app.runtime.spawn(app.deps.remote_files.deactivate(false));
            }),
            on_retry_waiting: Box::new(move |_| {
                if let Some(app) = waiting() {
                    app.workspace().set_connection(ConnectionState::Recovering);
                }
            }),
            on_failure: Box::new(move |error| {
                let Some(app) = failed() else { return };
                let workspace = {
                    let state = lock(&app.state);
                    if state.active_session.as_ref().map(LiveRelaySession::id) != Some(session_id) {
                        return;
                    }
                    state.workspace.clone()
                };
                workspace.set_connection(ConnectionState::Error(connection_message(&error)));
            }),
        }
    }

    async fn bootstrap_demo(self: &Arc<Self>) {
        let rpc = Arc::new(DemoRpcDispatch::new());
        let dispatch: Arc<dyn RpcDispatch> = rpc.clone();
        let workspace = WorkspaceStore::new(dispatch.clone(), self.notifier.clone());
        let surface = SurfaceStore::new(dispatch.clone(), self.notifier.clone());
        let host_status = HostStatusStore::new(dispatch.clone(), self.notifier.clone());
        {
            let notifications = self.notifications.clone();
            workspace.set_on_workspace_alert(move |record| {
                notifications.append(record, NotificationDeliveryPolicy::UserInputRequired);
            });
        }
        {
            let mut state = lock(&self.state);
            state.workspace = workspace.clone();
            state.surface = surface.clone();
            state.host_status = host_status.clone();
        }
        self.notifier.notify();
        self.deps
            .remote_files
            .connect(dispatch, "demo-host".to_owned(), "demo-account".to_owned())
            .await;
        {
            let surface = surface.clone();
            rpc.set_on_subscribe(move |surface_id| {
                if let Some(frame) = demo::screen_full(surface_id) {
                    surface.ingest(&PushFrame::ScreenFull(frame));
                }
            });
        }
        workspace.refresh().await;
        host_status.refresh_battery().await;
        let notifications = self.notifications.clone();
        self.runtime.spawn(async move {
            tokio::time::sleep(DEMO_NOTIFICATION_DELAY).await;
            for record in demo::notifications() {
                notifications.append(record, NotificationDeliveryPolicy::InboxOnly);
            }
        });
    }
}

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;
