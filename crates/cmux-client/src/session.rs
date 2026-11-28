//! One relay connection and its stores: the port of `Network/LiveRelaySession.swift`.
//!
//! [`LiveRelaySession::connect`] prepares credentials (retrying while the relay is not
//! ready), opens the reconnecting WebSocket, builds the stores over an [`RpcClient`], and
//! runs the open sequence on every socket open: hello, remote files, surface resubscribe,
//! workspace refresh, battery refresh.
//!
//! Linux additions, listed in `docs/porting-map.md`: a `cmux.reset` event resubscribes the
//! selected surface, a malformed `screen.*` frame reads the screen again, and a liveness probe
//! forces a reconnect when a call on an open socket times out.

use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use cmux_proto::{EventCategory, HelloFrame, PROTOCOL_VERSION, PushFrame, WS_PATH, WS_SUBPROTOCOL};
use serde_json::json;

use crate::auth::{AuthCredentials, AuthError, CredentialPreparer};
use crate::retrier::{PrepareError, RelayCredentialRetrier, SleepFn};
use crate::rpc::{DEFAULT_RPC_TIMEOUT, Push, RpcCallError, RpcClient, RpcDispatch};
use crate::stores::{
    HostStatusStore, NotificationDeliveryPolicy, NotificationStore, SurfaceStore, WorkspaceStore,
};
use crate::util::{BoxFuture, CancelToken, ChangeNotifier, lock};
use crate::ws::{PreflightFn, TungsteniteFactory, WsClient, WsConnectionFactory};

/// How often the liveness probe runs while the socket is open.
pub const LIVENESS_INTERVAL: Duration = Duration::from_secs(30);

/// The method the liveness probe calls. Any answer, even an error, proves the socket works.
pub const LIVENESS_METHOD: &str = "host.capabilities";

/// How long the relay is said to need after a retryable reconnect preflight failure: Swift's
/// `onRetryWaiting(5)`.
pub const RECONNECT_RETRY_WAIT: Duration = Duration::from_secs(5);

/// The stores one session builds: Swift's `LiveRelaySession.Stores`.
#[derive(Debug, Clone)]
pub struct SessionStores {
    /// Workspaces, surfaces and the connection banner.
    pub workspace: WorkspaceStore,
    /// The subscribed terminal.
    pub surface: SurfaceStore,
    /// The Mac's battery.
    pub host_status: HostStatusStore,
}

/// The M6 seam for attachments and terminal artifacts: Swift's
/// `RemoteFileFeatureCoordinator` as the session and app see it.
pub trait RemoteFilesHook: Send + Sync {
    /// Called in the open sequence, after the hello.
    fn connect(
        &self,
        rpc: Arc<dyn RpcDispatch>,
        host_id: String,
        account_scope: String,
    ) -> BoxFuture<'static, ()>;
    /// Called when the socket closes, on reconnect, and (with `purge_account_cache`) on unpair.
    fn deactivate(&self, purge_account_cache: bool) -> BoxFuture<'static, ()>;
}

/// The hook until M6: does nothing.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoRemoteFiles;

impl RemoteFilesHook for NoRemoteFiles {
    fn connect(&self, _: Arc<dyn RpcDispatch>, _: String, _: String) -> BoxFuture<'static, ()> {
        Box::pin(async {})
    }

    fn deactivate(&self, _: bool) -> BoxFuture<'static, ()> {
        Box::pin(async {})
    }
}

/// What a session reports to the app.
pub struct SessionCallbacks {
    /// The stores and client are built; the socket is about to open.
    pub on_stores_ready: Box<dyn Fn(SessionStores, Arc<RpcClient>) + Send + Sync>,
    /// The socket closed with this code (4401, 4403 and 4500 come from the preflight).
    pub on_closed: Box<dyn Fn(Arc<RpcClient>, i32) + Send + Sync>,
    /// The relay is not ready; the session retries after this delay.
    pub on_retry_waiting: Box<dyn Fn(Duration) + Send + Sync>,
    /// Credentials could not be prepared.
    pub on_failure: Box<dyn Fn(AuthError) + Send + Sync>,
}

impl std::fmt::Debug for SessionCallbacks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionCallbacks").finish_non_exhaustive()
    }
}

/// Everything a session needs. [`SessionConfig::new`] fills in the production parts.
#[derive(Clone)]
pub struct SessionConfig {
    /// Relay host.
    pub host: String,
    /// Relay port.
    pub port: u16,
    /// Pairing: usually an [`AuthClient`](crate::auth::AuthClient).
    pub auth: Arc<dyn CredentialPreparer>,
    /// Makes WebSocket connections.
    pub ws_factory: Arc<dyn WsConnectionFactory>,
    /// The app's inbox, shared across sessions.
    pub notifications: NotificationStore,
    /// Told about every store change.
    pub notifier: ChangeNotifier,
    /// The M6 seam.
    pub remote_files: Arc<dyn RemoteFilesHook>,
    /// Sent in the hello.
    pub app_version: String,
    /// Retries credential preparation.
    pub retrier: RelayCredentialRetrier,
    /// The WebSocket's reconnect sleep.
    pub reconnect_delay: SleepFn,
    /// The RPC deadline.
    pub rpc_timeout: Duration,
    /// The liveness probe interval; `None` turns the probe off.
    pub liveness_interval: Option<Duration>,
}

impl std::fmt::Debug for SessionConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("app_version", &self.app_version)
            .field("rpc_timeout", &self.rpc_timeout)
            .field("liveness_interval", &self.liveness_interval)
            .finish_non_exhaustive()
    }
}

impl SessionConfig {
    /// A production config: tungstenite sockets, no remote files, the crate version as the
    /// app version, the default retrier and backoff, a 10 s RPC deadline and a 30 s probe.
    pub fn new(
        host: impl Into<String>,
        port: u16,
        auth: Arc<dyn CredentialPreparer>,
        notifications: NotificationStore,
        notifier: ChangeNotifier,
    ) -> Self {
        Self {
            host: host.into(),
            port,
            auth,
            ws_factory: Arc::new(TungsteniteFactory),
            notifications,
            notifier,
            remote_files: Arc::new(NoRemoteFiles),
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            retrier: RelayCredentialRetrier::default(),
            reconnect_delay: crate::ws::default_reconnect_delay(),
            rpc_timeout: DEFAULT_RPC_TIMEOUT,
            liveness_interval: Some(LIVENESS_INTERVAL),
        }
    }
}

/// The stores the socket callbacks reach, emptied on close so the client, the socket and the
/// stores do not keep each other alive.
type StoresSlot = Arc<Mutex<Option<SessionStores>>>;

#[derive(Default)]
struct State {
    generation: u64,
    /// Set by [`LiveRelaySession::cancel_preparation`]; a stopped session never connects.
    stopped: bool,
    preparation: Option<CancelToken>,
    liveness: Option<CancelToken>,
    rpc: Option<Arc<RpcClient>>,
    stores: Option<StoresSlot>,
}

struct Inner {
    id: u64,
    config: SessionConfig,
    state: Mutex<State>,
}

/// One relay connection. Cheap to clone; clones are the same session.
#[derive(Clone)]
pub struct LiveRelaySession {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for LiveRelaySession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveRelaySession")
            .field("id", &self.inner.id)
            .field("host", &self.inner.config.host)
            .field("port", &self.inner.config.port)
            .finish_non_exhaustive()
    }
}

static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);

impl LiveRelaySession {
    /// A session that has not connected yet.
    pub fn new(config: SessionConfig) -> Self {
        Self {
            inner: Arc::new(Inner {
                id: NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed),
                config,
                state: Mutex::new(State::default()),
            }),
        }
    }

    /// A process-unique id, for Swift's `activeSession === session` checks.
    pub fn id(&self) -> u64 {
        self.inner.id
    }

    /// The relay host.
    pub fn host(&self) -> &str {
        &self.inner.config.host
    }

    /// The relay port.
    pub fn port(&self) -> u16 {
        self.inner.config.port
    }

    /// The current client, once the socket has been set up.
    pub fn rpc(&self) -> Option<Arc<RpcClient>> {
        lock(&self.inner.state).rpc.clone()
    }

    /// Prepares credentials and opens the socket in the background. A later `connect` or
    /// [`close`](Self::close) supersedes this one, and a session that was closed or had its
    /// preparation cancelled ignores it. Must be called inside a tokio runtime.
    pub fn connect(&self, callbacks: SessionCallbacks) {
        let callbacks = Arc::new(callbacks);
        let (generation, token) = {
            let mut state = lock(&self.inner.state);
            if state.stopped {
                return;
            }
            state.generation = state.generation.wrapping_add(1);
            if let Some(old) = state.preparation.take() {
                old.cancel();
            }
            let token = CancelToken::new();
            state.preparation = Some(token.clone());
            (state.generation, token)
        };
        let weak = Arc::downgrade(&self.inner);
        tokio::spawn(async move {
            let Some(inner) = weak.upgrade() else { return };
            let alive = {
                let weak = weak.clone();
                move || {
                    weak.upgrade()
                        .is_some_and(|inner| lock(&inner.state).generation == generation)
                }
            };
            let waiting = {
                let callbacks = callbacks.clone();
                move |delay| (callbacks.on_retry_waiting)(delay)
            };
            let prepared = inner
                .config
                .retrier
                .prepare(&*inner.config.auth, &token, &alive, &waiting)
                .await;
            let current = || lock(&inner.state).generation == generation;
            match prepared {
                Ok(credentials) => {
                    if current() && !token.is_cancelled() {
                        inner.open(generation, credentials, callbacks).await;
                    }
                }
                Err(PrepareError::Cancelled) => {}
                Err(PrepareError::Auth(error)) => {
                    if current() {
                        (callbacks.on_failure)(error);
                    }
                }
            }
        });
    }

    /// Stops preparing credentials and the liveness probe at once, without waiting, and for
    /// good: a later [`connect`](Self::connect) does nothing. Unpair calls this before its
    /// wipe so a registration in flight cannot store a pairing after it.
    /// [`close`](Self::close) does this too.
    pub fn cancel_preparation(&self) {
        let mut state = lock(&self.inner.state);
        state.stopped = true;
        state.generation = state.generation.wrapping_add(1);
        for token in [state.preparation.take(), state.liveness.take()]
            .into_iter()
            .flatten()
        {
            token.cancel();
        }
    }

    /// Stops preparing, stops the probe, and closes the client and its socket for good.
    pub async fn close(&self) {
        self.cancel_preparation();
        let (rpc, stores) = {
            let mut state = lock(&self.inner.state);
            (state.rpc.take(), state.stores.take())
        };
        if let Some(stores) = stores {
            *lock(&stores) = None;
        }
        if let Some(rpc) = rpc {
            rpc.close().await;
        }
    }
}

impl Inner {
    async fn open(
        &self,
        generation: u64,
        credentials: AuthCredentials,
        callbacks: Arc<SessionCallbacks>,
    ) {
        let config = &self.config;
        let url = format!("ws://{}:{}{}", config.host, config.port, WS_PATH);
        let headers = vec![
            (
                "Sec-WebSocket-Protocol".to_owned(),
                WS_SUBPROTOCOL.to_owned(),
            ),
            (
                "Authorization".to_owned(),
                credentials.bearer.authorization(),
            ),
        ];
        let before_reconnect: PreflightFn = {
            let auth = config.auth.clone();
            let callbacks = callbacks.clone();
            Arc::new(move || {
                let auth = auth.clone();
                let callbacks = callbacks.clone();
                Box::pin(async move {
                    match auth.validate_stored_credentials().await {
                        Ok(_) => Ok(()),
                        Err(error) => {
                            if error.is_retryable() {
                                (callbacks.on_retry_waiting)(RECONNECT_RETRY_WAIT);
                            }
                            Err(error)
                        }
                    }
                })
            })
        };
        let ws = WsClient::new(
            url,
            headers,
            config.ws_factory.clone(),
            config.reconnect_delay.clone(),
            before_reconnect,
        );
        let rpc = Arc::new(RpcClient::with_timeout(
            Arc::new(ws.clone()),
            config.rpc_timeout,
        ));
        let dispatch: Arc<dyn RpcDispatch> = rpc.clone();
        let stores = SessionStores {
            workspace: WorkspaceStore::new(dispatch.clone(), config.notifier.clone()),
            surface: SurfaceStore::new(dispatch.clone(), config.notifier.clone()),
            host_status: HostStatusStore::new(dispatch, config.notifier.clone()),
        };
        {
            let notifications = config.notifications.clone();
            stores.workspace.set_on_workspace_alert(move |record| {
                notifications.append(record, NotificationDeliveryPolicy::UserInputRequired);
            });
        }
        let slot: StoresSlot = Arc::new(Mutex::new(Some(stores.clone())));
        let liveness = CancelToken::new();
        {
            // Swift sets `self.rpc` with no await since the generation check; here another
            // thread may have closed the session in between, so check again.
            let mut state = lock(&self.state);
            if state.generation != generation {
                return;
            }
            state.rpc = Some(rpc.clone());
            state.stores = Some(slot.clone());
            if let Some(old) = state.liveness.replace(liveness.clone()) {
                old.cancel();
            }
        }
        (callbacks.on_stores_ready)(stores, rpc.clone());

        rpc.on_push({
            let slot = slot.clone();
            let notifications = config.notifications.clone();
            move |push| {
                let Some(stores) = lock(&slot).clone() else {
                    return;
                };
                match push {
                    Push::Frame(frame) => {
                        stores.surface.ingest(&frame);
                        notifications.ingest(&frame);
                        if is_cmux_reset(&frame)
                            && let Ok(runtime) = tokio::runtime::Handle::try_current()
                        {
                            runtime.spawn(async move { stores.surface.resubscribe().await });
                        }
                    }
                    Push::MalformedScreen { surface_id } => {
                        stores
                            .surface
                            .resync_after_malformed_frame(surface_id.as_deref());
                    }
                }
            }
        });
        let weak_rpc = Arc::downgrade(&rpc);
        crate::ws::route_incoming(&ws, &rpc);
        ws.set_on_close({
            let weak_rpc = weak_rpc.clone();
            let callbacks = callbacks.clone();
            move |code| {
                if let Some(rpc) = weak_rpc.upgrade() {
                    (callbacks.on_closed)(rpc, code);
                }
            }
        });
        ws.set_on_open({
            let weak_rpc = weak_rpc.clone();
            let remote_files = config.remote_files.clone();
            let host = config.host.clone();
            let device_id = credentials.device_id.clone();
            let app_version = config.app_version.clone();
            Arc::new(move || {
                let open = OpenContext {
                    rpc: weak_rpc.upgrade(),
                    stores: lock(&slot).clone(),
                    remote_files: remote_files.clone(),
                    host: host.clone(),
                    device_id: device_id.clone(),
                    app_version: app_version.clone(),
                };
                Box::pin(open.run())
            })
        });
        if let Some(interval) = config.liveness_interval {
            tokio::spawn(liveness_loop(ws.clone(), weak_rpc, interval, liveness));
        }
        ws.connect().await;
    }
}

struct OpenContext {
    rpc: Option<Arc<RpcClient>>,
    stores: Option<SessionStores>,
    remote_files: Arc<dyn RemoteFilesHook>,
    host: String,
    device_id: String,
    app_version: String,
}

impl OpenContext {
    async fn run(self) {
        let (Some(rpc), Some(stores)) = (self.rpc, self.stores) else {
            return;
        };
        let dispatch: Arc<dyn RpcDispatch> = rpc.clone();
        run_open_sequence(
            async {
                if let Some(text) = hello_text(&self.device_id, &self.app_version) {
                    rpc.send_raw(text).await;
                }
            },
            async {
                self.remote_files
                    .connect(dispatch, self.host.clone(), self.device_id.clone())
                    .await;
            },
            stores.surface.resubscribe(),
            stores.workspace.refresh(),
            stores.host_status.refresh_battery(),
        )
        .await;
    }
}

/// The steps run on every socket open, in order: Swift's `runOpenSequence`. Each step is a
/// future that does nothing until awaited, so a step starts only after the one before it
/// finished.
pub async fn run_open_sequence(
    send_hello: impl Future<Output = ()>,
    initialize_remote_files: impl Future<Output = ()>,
    resubscribe_surface: impl Future<Output = ()>,
    refresh_workspace: impl Future<Output = ()>,
    refresh_host: impl Future<Output = ()>,
) {
    send_hello.await;
    initialize_remote_files.await;
    resubscribe_surface.await;
    refresh_workspace.await;
    refresh_host.await;
}

/// The hello text, with keys sorted as Swift's deterministic encoder sorts them.
pub fn hello_text(device_id: &str, app_version: &str) -> Option<String> {
    let hello = HelloFrame {
        device_id: device_id.to_owned(),
        app_version: app_version.to_owned(),
        protocol_version: PROTOCOL_VERSION,
    };
    // `serde_json::Value` keeps object keys sorted, which is what `.sortedKeys` produces.
    serde_json::to_value(hello)
        .ok()
        .map(|value| value.to_string())
}

fn is_cmux_reset(frame: &PushFrame) -> bool {
    matches!(frame, PushFrame::Event(event)
        if event.category == EventCategory::System && event.name == "cmux.reset")
}

async fn liveness_loop(ws: WsClient, rpc: Weak<RpcClient>, interval: Duration, token: CancelToken) {
    loop {
        tokio::select! {
            () = tokio::time::sleep(interval) => {}
            () = token.cancelled() => return,
        }
        if !ws.is_open() {
            continue;
        }
        let Some(client) = rpc.upgrade() else { return };
        let result = client.call(LIVENESS_METHOD, json!({})).await;
        drop(client);
        if token.is_cancelled() {
            return;
        }
        if matches!(result, Err(RpcCallError::Timeout)) && ws.is_open() {
            ws.force_reconnect().await;
        }
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
pub(crate) mod tests;
