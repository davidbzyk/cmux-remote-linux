//! The UI-free app controller: the port of the orchestration in `CmuxRemoteApp.swift` and
//! `CmuxRemoteApp+ConnectionMessage.swift`.
//!
//! The controller owns the current stores and swaps them when a session or demo mode builds
//! new ones, so the UI always reads [`AppController::stores`] fresh. Its methods return at once
//! and do their work on the tokio runtime the app passes in; every change reaches the UI
//! through the [`ChangeNotifier`].

use std::fmt;
use std::future::Future;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use cmux_proto::inbox::workspace_thread_id;
use cmux_proto::{NotificationRecord, PushFrame};
use serde_json::json;
use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::auth::{AuthClient, AuthError};
use crate::config::AppOptions;
use crate::credentials::{AutoStore, CredentialError, CredentialStatus, CredentialStore};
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
use crate::util::{ChangeNotifier, lock, random_uuid_upper};
use crate::ws::{
    CLOSE_PAIRING_REMOVED, CLOSE_PREFLIGHT_FAILED, CLOSE_REGISTRATION_DENIED, TungsteniteFactory,
    WsConnectionFactory,
};

/// The message for a host outside Tailscale, set before any session starts.
pub const DISALLOWED_HOST_MESSAGE: &str = "Tailscale host or 100.64.0.0/10 address required";

/// How long demo mode waits before filling the inbox.
pub const DEMO_NOTIFICATION_DELAY: Duration = Duration::from_millis(1500);

/// Swift's fallback text for an auth failure it has no specific message for.
const INVALID_RELAY_RESPONSE_MESSAGE: &str = "The relay returned an invalid response.";

/// The text shown for an auth failure: Swift's `connectionMessage(for:)`.
///
/// Linux addition: a credential store failure names the keyring or file problem, where Swift
/// shows the generic invalid-response text (the iOS Keychain rarely fails).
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
        AuthError::Credentials(CredentialError(cause)) => {
            return format!(
                "The pairing store failed ({cause}). Unlock the desktop keyring, or check the \
                 credentials file."
            );
        }
        AuthError::InvalidRelayResponse(_)
        | AuthError::MissingBearer
        | AuthError::RelayRejected(_) => INVALID_RELAY_RESPONSE_MESSAGE,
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
        CLOSE_PREFLIGHT_FAILED => ConnectionState::Error(INVALID_RELAY_RESPONSE_MESSAGE.to_owned()),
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
    /// The same store as `credentials` when it is the [`AutoStore`], so Settings can show
    /// which backend holds the pairing and why.
    pub auto_store: Option<Arc<AutoStore>>,
}

impl fmt::Debug for AppDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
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
        let store = Arc::new(AutoStore::for_app()?);
        Ok(Self {
            credentials: store.clone(),
            http: Arc::new(TcpHttpClient),
            ws_factory: Arc::new(TungsteniteFactory),
            remote_files: Arc::new(NoRemoteFiles),
            configure_session: None,
            auto_store: Some(store),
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

/// The unpair step that failed. The UI resets whichever step fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnpairStep {
    /// Reading the saved pairing, so there was nothing to revoke with.
    Read,
    /// Deleting the saved pairing from this machine.
    Wipe,
    /// Revoking the pairing on the Mac (`DELETE /v1/devices/me`).
    Revoke,
}

impl fmt::Display for UnpairStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            UnpairStep::Read => "reading the saved pairing",
            UnpairStep::Wipe => "deleting the saved pairing",
            UnpairStep::Revoke => "revoking the pairing on the Mac",
        })
    }
}

/// One unpair step that failed.
#[derive(Debug, Clone, PartialEq)]
pub struct UnpairFailure {
    /// The step.
    pub step: UnpairStep,
    /// Why it failed.
    pub error: AuthError,
}

impl fmt::Display for UnpairFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} failed: {}", self.step, self.error)
    }
}

/// An unpair that did not finish every step. New for Linux: Swift ignores a failed wipe
/// (`try?`). Every failed step is kept, in the order the steps ran, and when the wipe worked
/// the text says the pairing on this computer is already gone.
#[derive(Debug, Clone, PartialEq)]
pub struct UnpairError {
    /// The steps that failed, never empty.
    pub failures: Vec<UnpairFailure>,
}

impl UnpairError {
    /// The steps that failed, in order.
    pub fn steps(&self) -> Vec<UnpairStep> {
        self.failures.iter().map(|failure| failure.step).collect()
    }

    /// Whether the pairing on this computer was deleted.
    pub fn wiped(&self) -> bool {
        !self
            .failures
            .iter()
            .any(|failure| failure.step == UnpairStep::Wipe)
    }
}

impl fmt::Display for UnpairError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("unpair: ")?;
        for (index, failure) in self.failures.iter().enumerate() {
            if index > 0 {
                f.write_str("; ")?;
            }
            write!(f, "{failure}")?;
        }
        if self.wiped() {
            f.write_str(". The pairing on this computer is already gone.")?;
        }
        Ok(())
    }
}

impl std::error::Error for UnpairError {}

struct AppState {
    options: AppOptions,
    /// Bumped by every unpair and reconnect. A bootstrap started under an older generation
    /// does nothing, so an unpair cannot be undone by a bootstrap already queued.
    generation: u64,
    /// Unpairs started; a bootstrap waits until `AppInner::unpairs_done` catches up.
    unpairs_started: u64,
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
    /// Unpairs whose wipe has finished. Swift's wipe is synchronous; here a bootstrap waits on
    /// this so it never reads a pairing that an unpair is deleting.
    unpairs_done: watch::Sender<u64>,
}

/// The app's connection lifecycle. Cheap to clone.
#[derive(Clone)]
pub struct AppController {
    inner: Arc<AppInner>,
}

impl fmt::Debug for AppController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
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
            generation: 0,
            unpairs_started: 0,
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
                unpairs_done: watch::Sender::new(0),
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

    /// Which backend holds the pairing and, for the file, why; `None` until the store is
    /// first used or when the store is not the [`AutoStore`]. New for Linux, for Settings.
    pub fn credential_status(&self) -> Option<CredentialStatus> {
        self.inner.deps.auto_store.as_ref()?.status()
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

    /// Connects (or starts demo mode) once: Swift's `bootstrapOnce`. Does nothing if an
    /// unpair or reconnect starts before it runs.
    pub fn bootstrap(&self) -> JoinHandle<()> {
        let generation = lock(&self.inner.state).generation;
        let inner = self.inner.clone();
        self.inner
            .runtime
            .spawn(async move { inner.bootstrap_once(generation).await })
    }

    /// Drops the session, resets the stores and bootstraps again.
    pub fn reconnect(&self) -> JoinHandle<()> {
        let (session, generation) = self.inner.forget_session();
        let inner = self.inner.clone();
        self.inner.runtime.spawn(async move {
            inner.deps.remote_files.deactivate(false).await;
            if let Some(session) = session {
                session.close().await;
            }
            inner.bootstrap_once(generation).await;
        })
    }

    /// Unpairs: forgets the pairing, resets the stores and closes the session. New for Linux,
    /// the relay is also asked to revoke the pairing (`DELETE /v1/devices/me`), with the
    /// credentials read before the local wipe, and the result says which step failed. The
    /// stores reset at once whatever fails.
    pub fn disconnect(&self) -> JoinHandle<Result<(), UnpairError>> {
        let (host, port) = {
            let mut state = lock(&self.inner.state);
            state.unpairs_started = state.unpairs_started.wrapping_add(1);
            match &state.active_session {
                Some(session) => (session.host().to_owned(), session.port()),
                None => (state.options.host.clone(), state.options.port),
            }
        };
        let (session, _) = self.inner.forget_session();
        let inner = self.inner.clone();
        self.inner.runtime.spawn(async move {
            let deps = &inner.deps;
            let auth = AuthClient::new(host, port, deps.credentials.clone(), deps.http.clone());
            let mut failures = Vec::new();
            let captured = auth.stored_credentials().await.unwrap_or_else(|error| {
                failures.push(UnpairFailure {
                    step: UnpairStep::Read,
                    error,
                });
                None
            });
            if let Err(error) = deps.credentials.wipe().await {
                failures.push(UnpairFailure {
                    step: UnpairStep::Wipe,
                    error: error.into(),
                });
            }
            inner
                .unpairs_done
                .send_modify(|done| *done = done.wrapping_add(1));
            deps.remote_files.deactivate(true).await;
            if let Some(session) = session {
                session.close().await;
            }
            if let Some(credentials) = captured
                && let Err(error) = auth.unregister(&credentials).await
            {
                failures.push(UnpairFailure {
                    step: UnpairStep::Revoke,
                    error,
                });
            }
            for failure in &failures {
                log::warn!("unpair: {failure}");
            }
            if failures.is_empty() {
                Ok(())
            } else {
                Err(UnpairError { failures })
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
            id: format!("local-test-{}", random_uuid_upper()),
            workspace_id: workspace_id.clone(),
            surface_id: None,
            title: "cmux test notification".to_owned(),
            subtitle: Some("Settings → SEND TEST NOTIFICATION".to_owned()),
            body: "This should appear in Inbox and as a desktop notification while the app is \
                   in the background."
                .to_owned(),
            ts: crate::stores::now_unix(),
            thread_id: workspace_thread_id(&workspace_id),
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
    /// and `disconnect`, then installs fresh offline stores. Also starts a new generation and
    /// stops the old session preparing credentials at once, so neither a queued bootstrap nor
    /// a registration in flight can pair again behind an unpair. Returns the new generation.
    fn forget_session(&self) -> (Option<LiveRelaySession>, u64) {
        let mut state = lock(&self.state);
        state.generation = state.generation.wrapping_add(1);
        let session = state.active_session.take();
        if let Some(session) = &session {
            session.cancel_preparation();
        }
        state.active_rpc = None;
        state.workspace.reset();
        state.surface.reset();
        state.host_status.reset();
        // Swift bug fix: Swift keeps the reset stores, so after demo mode (or a session) a
        // bootstrap that installs none, such as one with no host, leaves the next refresh
        // talking to the old dispatch. Fresh offline stores stop that, and a call still
        // running on the old stores writes only to them.
        let offline = || -> Arc<dyn RpcDispatch> { Arc::new(OfflineRpcDispatch::new()) };
        state.workspace = WorkspaceStore::new(offline(), self.notifier.clone());
        state.surface = SurfaceStore::new(offline(), self.notifier.clone());
        state.host_status = HostStatusStore::new(offline(), self.notifier.clone());
        state.bootstrapped = false;
        (session, state.generation)
    }

    fn workspace(&self) -> WorkspaceStore {
        lock(&self.state).workspace.clone()
    }

    async fn bootstrap_once(self: &Arc<Self>, generation: u64) {
        let unpairs = lock(&self.state).unpairs_started;
        let _ = self
            .unpairs_done
            .subscribe()
            .wait_for(|done| *done >= unpairs)
            .await;
        let (options, presenter) = {
            let mut state = lock(&self.state);
            if state.bootstrapped || state.generation != generation {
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
            // An unpair or reconnect may have run since the check above (the configure hook,
            // or another thread); the check and the install share this critical section.
            if state.generation != generation {
                return;
            }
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
                    if state.active_session.as_ref().map(LiveRelaySession::id) != Some(session_id) {
                        return;
                    }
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
            // Swift bug fix: Swift's `onRetryWaiting` has no session check. A reconnect's
            // credential check cannot be cancelled once it runs, so one that fails after an
            // unpair or reconnect would mark the stores that replaced its session.
            on_retry_waiting: Box::new(move |_| {
                let Some(app) = waiting() else { return };
                let workspace = {
                    let state = lock(&app.state);
                    if state.active_session.as_ref().map(LiveRelaySession::id) != Some(session_id) {
                        return;
                    }
                    state.workspace.clone()
                };
                workspace.set_connection(ConnectionState::Recovering);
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
