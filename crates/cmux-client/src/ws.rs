//! The reconnecting WebSocket: the port of `Network/WSClient.swift` and its connection seam
//! (`WSClientConnection*.swift`, `URLSessionWebSocket*.swift`).
//!
//! Every connection attempt gets a new generation, and every callback carries the
//! generation it was created for, so a late open or close from a replaced socket can never
//! touch the current one. Sends queue until the current socket has opened; then the queue
//! flushes in order once the open hook (which sends the hello) has finished. Sends made
//! during the open hook go out at once, ahead of older queued texts, as in Swift. The queue
//! survives automatic reconnects but not [`WsClient::connect`] on a live client or
//! [`WsClient::close`].
//!
//! Linux fixes on top of Swift: a queued request carries its RPC id, so a call that times
//! out, is dropped or fails is withdrawn and never runs after a reconnect
//! ([`WsClient::withdraw`]); the queue holds at most [`MAX_QUEUED_SENDS`] texts; the reason a
//! socket closed is kept ([`WsClient::last_close_reason`]).
//!
//! The Swift actor runs one method at a time between awaits. Here the state sits behind a
//! `std` mutex that is never held across an await, and every step after an await re-checks
//! the same guards the Swift code does.

use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::auth::AuthError;
use crate::retrier::SleepFn;
use crate::rpc::{RpcClient, RpcTransport};
use crate::util::{BoxFuture, CancelToken, lock};

/// Close code reported when the preflight finds the pairing removed.
pub const CLOSE_PAIRING_REMOVED: i32 = 4401;
/// Close code reported when the preflight finds registration denied.
pub const CLOSE_REGISTRATION_DENIED: i32 = 4403;
/// Close code reported for any other terminal preflight failure.
pub const CLOSE_PREFLIGHT_FAILED: i32 = 4500;
/// Close code reported once when a send fails.
pub const CLOSE_SEND_FAILED: i32 = -1;
/// Close code for a connection that ended without a close frame.
pub const CLOSE_ABNORMAL: i32 = 1006;
/// The close code a socket reports before any close frame arrives: URLSession's `.invalid`.
/// A dropped connection therefore reports 0, as `closeCode` does on iOS.
pub const CLOSE_INVALID: i32 = 0;
/// The close code for a close frame that carried no code: URLSession's `.noStatusReceived`.
pub const CLOSE_NO_STATUS: i32 = 1005;
/// The total deadline for the WebSocket handshake. URLSession's `timeoutIntervalForRequest`
/// (60 s, which the Swift app never changes) is an idle timeout; a total deadline of the same
/// length also ends a handshake that trickles bytes.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(60);

/// The longest reconnect delay.
const MAX_BACKOFF: Duration = Duration::from_secs(30);

/// The most texts the client queues while the socket is closed. A safety guard: Swift's
/// queue is unbounded. Each queued request is withdrawn when its call ends, so the queue only
/// fills when more than this many calls start within one 10 s deadline.
pub const MAX_QUEUED_SENDS: usize = 256;

/// How long [`TungsteniteConnection::cancel`] waits for its `1001` close frame to be written
/// before it drops the socket. URLSession's `cancel(with:reason:)` returns at once.
const CLOSE_FRAME_WAIT: Duration = Duration::from_secs(1);

/// Why a connection operation failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WsError {
    /// The socket is not open yet.
    #[error("not connected")]
    NotConnected,
    /// The connection was cancelled locally.
    #[error("cancelled")]
    Cancelled,
    /// The peer closed the connection.
    #[error("closed with code {0}")]
    Closed(i32),
    /// The handshake or the stream failed.
    #[error("transport error: {0}")]
    Transport(String),
}

/// Called by a connection when its handshake completes.
pub type OpenCallback = Arc<dyn Fn() -> BoxFuture<'static, ()> + Send + Sync>;
/// Called by a connection when the peer sends a close frame.
pub type CloseCallback = Arc<dyn Fn(i32) -> BoxFuture<'static, ()> + Send + Sync>;
/// Runs before each automatic reconnect; Swift's `beforeReconnect`.
pub type PreflightFn = Arc<dyn Fn() -> BoxFuture<'static, Result<(), AuthError>> + Send + Sync>;
/// The client's open hook, awaited before the queue flushes.
pub type OpenHook = Arc<dyn Fn() -> BoxFuture<'static, ()> + Send + Sync>;

/// One socket: Swift's `WSClientConnection`.
pub trait WsConnection: Send + Sync {
    /// Starts the handshake. The open callback fires when it completes.
    fn resume(&self) -> BoxFuture<'_, ()>;
    /// Sends one text frame.
    fn send(&self, text: String) -> BoxFuture<'_, Result<(), WsError>>;
    /// Waits for the next text frame; `Ok(None)` for a frame to skip.
    fn receive_text(&self) -> BoxFuture<'_, Result<Option<String>, WsError>>;
    /// The close code, once closed.
    fn close_code(&self) -> BoxFuture<'_, i32>;
    /// Closes the socket and fails any pending receive.
    fn cancel(&self) -> BoxFuture<'_, ()>;
}

/// Creates sockets: Swift's `WSClientConnectionFactory`.
pub trait WsConnectionFactory: Send + Sync {
    /// Creates a socket for `url` with `headers` and the offered `protocols`. Nothing is
    /// sent until [`WsConnection::resume`].
    fn make_connection(
        &self,
        url: &str,
        headers: &[(String, String)],
        protocols: &[String],
        on_open: OpenCallback,
        on_close: CloseCallback,
    ) -> BoxFuture<'_, Arc<dyn WsConnection>>;
}

/// The real reconnect delay, clamped to 0–60 s as in Swift.
pub fn default_reconnect_delay() -> SleepFn {
    Arc::new(|delay: Duration| Box::pin(tokio::time::sleep(delay.min(Duration::from_secs(60)))))
}

#[derive(Default)]
struct Callbacks {
    on_text: Option<Arc<dyn Fn(String) + Send + Sync>>,
    on_open: Option<OpenHook>,
    on_close: Option<Arc<dyn Fn(i32) + Send + Sync>>,
}

/// A text waiting for the socket, tagged with its RPC id when it is a request.
struct Queued {
    id: Option<String>,
    text: String,
}

/// A queued request the flush has taken off the queue and is writing now.
struct InFlight {
    id: String,
    /// Its call ended while the write was under way, so a failed write must not queue it
    /// again.
    withdrawn: bool,
}

#[derive(Clone)]
struct Current {
    id: u64,
    connection: Arc<dyn WsConnection>,
}

struct WsState {
    task: Option<Current>,
    next_connection_id: u64,
    generation: u64,
    open_generation: Option<u64>,
    flushing_generation: Option<u64>,
    close_notification_generation: Option<u64>,
    receive_task: Option<JoinHandle<()>>,
    reconnect_task: Option<CancelToken>,
    pending: VecDeque<Queued>,
    in_flight: Vec<InFlight>,
    backoff: Duration,
    should_reconnect: bool,
    last_close_reason: Option<WsError>,
}

impl WsState {
    fn is_current(&self, generation: u64) -> bool {
        self.should_reconnect && self.generation == generation
    }

    fn task_id(&self) -> Option<u64> {
        self.task.as_ref().map(|t| t.id)
    }

    fn clear_markers(&mut self) {
        self.open_generation = None;
        self.flushing_generation = None;
        self.close_notification_generation = None;
    }
}

struct WsInner {
    url: String,
    headers: Vec<(String, String)>,
    factory: Arc<dyn WsConnectionFactory>,
    reconnect_delay: SleepFn,
    before_reconnect: PreflightFn,
    callbacks: Mutex<Callbacks>,
    state: Mutex<WsState>,
}

/// The reconnecting WebSocket client. Cheap to clone; clones share one socket.
#[derive(Clone)]
pub struct WsClient {
    inner: Arc<WsInner>,
}

impl fmt::Debug for WsClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = lock(&self.inner.state);
        f.debug_struct("WsClient")
            .field("generation", &state.generation)
            .field("open", &(state.open_generation == Some(state.generation)))
            .field("pending", &state.pending.len())
            .finish_non_exhaustive()
    }
}

impl WsClient {
    /// A client for `url`. `headers` carries `Authorization` and `Sec-WebSocket-Protocol`.
    pub fn new(
        url: impl Into<String>,
        headers: Vec<(String, String)>,
        factory: Arc<dyn WsConnectionFactory>,
        reconnect_delay: SleepFn,
        before_reconnect: PreflightFn,
    ) -> Self {
        Self {
            inner: Arc::new(WsInner {
                url: url.into(),
                headers,
                factory,
                reconnect_delay,
                before_reconnect,
                callbacks: Mutex::new(Callbacks::default()),
                state: Mutex::new(WsState {
                    task: None,
                    next_connection_id: 0,
                    generation: 0,
                    open_generation: None,
                    flushing_generation: None,
                    close_notification_generation: None,
                    receive_task: None,
                    reconnect_task: None,
                    pending: VecDeque::new(),
                    in_flight: Vec::new(),
                    backoff: Duration::from_secs(1),
                    should_reconnect: true,
                    last_close_reason: None,
                }),
            }),
        }
    }

    /// Sets the handler for inbound text frames.
    pub fn set_on_text(&self, handler: impl Fn(String) + Send + Sync + 'static) {
        lock(&self.inner.callbacks).on_text = Some(Arc::new(handler));
    }

    /// Sets the open hook. Sends made inside it go out before the queued ones.
    pub fn set_on_open(&self, hook: OpenHook) {
        lock(&self.inner.callbacks).on_open = Some(hook);
    }

    /// Sets the close handler: the peer's close code, [`CLOSE_SEND_FAILED`], or a preflight
    /// code ([`CLOSE_PAIRING_REMOVED`], [`CLOSE_REGISTRATION_DENIED`],
    /// [`CLOSE_PREFLIGHT_FAILED`]) after which the client stops reconnecting.
    pub fn set_on_close(&self, handler: impl Fn(i32) + Send + Sync + 'static) {
        lock(&self.inner.callbacks).on_close = Some(Arc::new(handler));
    }

    /// The number of queued texts.
    pub fn pending_count(&self) -> usize {
        lock(&self.inner.state).pending.len()
    }

    /// Opens the socket, replacing any current one. A second call drops the queue.
    pub async fn connect(&self) {
        let clear_pending = lock(&self.inner.state).generation != 0;
        self.start_connection(clear_pending).await;
    }

    /// Sends `text` now if the socket is open and flushed, otherwise queues it.
    pub async fn send(&self, text: String) {
        self.send_queued(Queued { id: None, text }).await;
    }

    /// [`send`](Self::send) for an RPC request: while queued, the text can be withdrawn by
    /// its id. Linux addition.
    pub async fn send_request(&self, id: &str, text: String) {
        let id = Some(id.to_owned());
        self.send_queued(Queued { id, text }).await;
    }

    /// Drops a request that is still queued, so a call that already failed never runs after
    /// a reconnect. A request the flush is writing at that moment may still reach the relay,
    /// but if that write fails it is not queued again. Linux fix for a Swift bug.
    pub fn withdraw(&self, id: &str) {
        let mut state = lock(&self.inner.state);
        state
            .pending
            .retain(|queued| queued.id.as_deref() != Some(id));
        for in_flight in state.in_flight.iter_mut().filter(|f| f.id == id) {
            in_flight.withdrawn = true;
        }
    }

    /// Why the last socket closed: the error its receive ended with. Linux addition, for a
    /// Settings or banner detail; it never holds payload text.
    pub fn last_close_reason(&self) -> Option<WsError> {
        lock(&self.inner.state).last_close_reason.clone()
    }

    async fn send_queued(&self, queued: Queued) {
        let (current, generation, text) = {
            let mut state = lock(&self.inner.state);
            if !state.should_reconnect {
                return;
            }
            let ready = state.open_generation == Some(state.generation)
                && state.flushing_generation != Some(state.generation);
            match state.task.clone() {
                Some(current) if ready => (current, state.generation, queued.text),
                _ => {
                    if state.pending.len() >= MAX_QUEUED_SENDS {
                        log::warn!("send queue full ({MAX_QUEUED_SENDS}); dropping a text");
                    } else {
                        state.pending.push_back(queued);
                    }
                    return;
                }
            }
        };
        if current.connection.send(text).await.is_err() {
            let still_current = {
                let state = lock(&self.inner.state);
                state.is_current(generation) && state.task_id() == Some(current.id)
            };
            if still_current {
                self.notify_send_failure(generation);
            }
        }
    }

    /// Whether the current socket has opened and has not closed since. Linux addition for
    /// the liveness probe, which must not queue a probe behind a reconnect.
    pub fn is_open(&self) -> bool {
        let state = lock(&self.inner.state);
        state.should_reconnect
            && state.task.is_some()
            && state.open_generation == Some(state.generation)
    }

    /// Drops the current socket as if the network had failed: the close callback gets
    /// [`CLOSE_ABNORMAL`] and the usual backoff reconnect follows. Linux addition, used when
    /// the liveness probe times out on a socket the OS still reports as open.
    pub async fn force_reconnect(&self) {
        let target = {
            let state = lock(&self.inner.state);
            match &state.task {
                Some(current) if state.should_reconnect => {
                    Some((current.clone(), state.generation))
                }
                _ => None,
            }
        };
        let Some((current, generation)) = target else {
            return;
        };
        // Close first: that moves the generation on, so the receive loop that sees the
        // cancelled socket is already stale and reports nothing.
        self.connection_did_close(generation, CLOSE_ABNORMAL).await;
        current.connection.cancel().await;
    }

    /// Closes the socket for good: drops the queue and stops reconnecting.
    pub async fn close(&self) {
        {
            let mut state = lock(&self.inner.state);
            state.should_reconnect = false;
            state.generation = state.generation.wrapping_add(1);
            state.clear_markers();
            state.pending.clear();
            if let Some(token) = state.reconnect_task.take() {
                token.cancel();
            }
        }
        self.stop_current_connection().await;
    }

    fn start_connection(&self, clear_pending: bool) -> BoxFuture<'static, ()> {
        let this = self.clone();
        Box::pin(async move {
            let generation = {
                let mut state = lock(&this.inner.state);
                state.should_reconnect = true;
                if let Some(token) = state.reconnect_task.take() {
                    token.cancel();
                }
                state.generation = state.generation.wrapping_add(1);
                state.clear_markers();
                if clear_pending {
                    state.pending.clear();
                }
                state.generation
            };

            this.stop_current_connection().await;

            let protocols = offered_protocols(&this.inner.headers);
            let weak = Arc::downgrade(&this.inner);
            let on_open: OpenCallback = {
                let weak = weak.clone();
                Arc::new(move || {
                    let weak = weak.clone();
                    Box::pin(async move {
                        if let Some(inner) = weak.upgrade() {
                            WsClient { inner }.connection_did_open(generation).await;
                        }
                    })
                })
            };
            let on_close: CloseCallback = {
                let weak = weak.clone();
                Arc::new(move |code| {
                    let weak = weak.clone();
                    Box::pin(async move {
                        if let Some(inner) = weak.upgrade() {
                            WsClient { inner }
                                .connection_did_close(generation, code)
                                .await;
                        }
                    })
                })
            };
            let connection = this
                .inner
                .factory
                .make_connection(
                    &this.inner.url,
                    &this.inner.headers,
                    &protocols,
                    on_open,
                    on_close,
                )
                .await;

            let current = {
                let mut state = lock(&this.inner.state);
                if !state.is_current(generation) {
                    None
                } else {
                    let id = state.next_connection_id;
                    state.next_connection_id += 1;
                    let current = Current {
                        id,
                        connection: connection.clone(),
                    };
                    state.task = Some(current.clone());
                    state.receive_task = Some(tokio::spawn(receive_loop(
                        weak,
                        current.clone(),
                        generation,
                    )));
                    Some(current)
                }
            };
            match current {
                Some(current) => current.connection.resume().await,
                None => connection.cancel().await,
            }
        })
    }

    async fn stop_current_connection(&self) {
        let (task, receive_task) = {
            let mut state = lock(&self.inner.state);
            (state.task.take(), state.receive_task.take())
        };
        if let Some(task) = task {
            task.connection.cancel().await;
        }
        if let Some(handle) = receive_task {
            let _ = handle.await;
        }
    }

    async fn connection_did_open(&self, generation: u64) {
        let hook = {
            let mut state = lock(&self.inner.state);
            if !state.is_current(generation)
                || state.task.is_none()
                || state.open_generation == Some(generation)
            {
                return;
            }
            state.open_generation = Some(generation);
            state.backoff = Duration::from_secs(1);
            lock(&self.inner.callbacks).on_open.clone()
        };
        if let Some(hook) = hook {
            hook().await;
        }
        {
            let mut state = lock(&self.inner.state);
            if !state.is_current(generation)
                || state.open_generation != Some(generation)
                || state.task.is_none()
            {
                return;
            }
            state.flushing_generation = Some(generation);
        }
        self.flush_pending(generation).await;
    }

    async fn flush_pending(&self, generation: u64) {
        loop {
            let (current, queued) = {
                let mut state = lock(&self.inner.state);
                let next = if state.is_current(generation)
                    && state.open_generation == Some(generation)
                {
                    match state.task.clone() {
                        Some(current) => state.pending.pop_front().map(|queued| (current, queued)),
                        None => None,
                    }
                } else {
                    None
                };
                let Some((current, queued)) = next else {
                    // In the same critical section as the checks, as in Swift's actor: a
                    // send arriving after this sees the flush over and goes out directly
                    // instead of waiting in the queue for the next reconnect.
                    if state.generation == generation {
                        state.flushing_generation = None;
                    }
                    return;
                };
                if let Some(id) = &queued.id {
                    state.in_flight.push(InFlight {
                        id: id.clone(),
                        withdrawn: false,
                    });
                }
                (current, queued)
            };
            let result = current.connection.send(queued.text.clone()).await;
            {
                let mut state = lock(&self.inner.state);
                let withdrawn = queued.id.as_deref().is_some_and(|id| {
                    let index = state.in_flight.iter().position(|f| f.id == id);
                    index.is_some_and(|index| state.in_flight.swap_remove(index).withdrawn)
                });
                let Err(error) = result else { continue };
                log::info!("flushing the send queue failed: {error}");
                if !state.is_current(generation) || state.task_id() != Some(current.id) {
                    return;
                }
                if withdrawn {
                    log::info!("dropping a request whose call ended while it was being written");
                } else if state.pending.len() >= MAX_QUEUED_SENDS {
                    log::warn!("send queue full ({MAX_QUEUED_SENDS}); dropping a text");
                } else {
                    state.pending.push_front(queued);
                }
                state.flushing_generation = None;
            }
            self.notify_send_failure(generation);
            return;
        }
    }

    fn connection_did_close(&self, generation: u64, code: i32) -> BoxFuture<'static, ()> {
        let this = self.clone();
        Box::pin(async move {
            let (should_notify, reconnect_generation) = {
                let mut state = lock(&this.inner.state);
                if !state.is_current(generation) || state.task.is_none() {
                    return;
                }
                let should_notify = state.close_notification_generation != Some(generation);
                state.generation = state.generation.wrapping_add(1);
                state.clear_markers();
                (should_notify, state.generation)
            };
            this.stop_current_connection().await;
            if should_notify {
                this.emit_close(code);
            }
            this.schedule_reconnect(reconnect_generation);
        })
    }

    fn notify_send_failure(&self, generation: u64) {
        {
            let mut state = lock(&self.inner.state);
            if state.close_notification_generation == Some(generation) {
                return;
            }
            state.close_notification_generation = Some(generation);
        }
        self.emit_close(CLOSE_SEND_FAILED);
    }

    fn emit_close(&self, code: i32) {
        let handler = lock(&self.inner.callbacks).on_close.clone();
        if let Some(handler) = handler {
            handler(code);
        }
    }

    fn schedule_reconnect(&self, generation: u64) {
        let token = CancelToken::new();
        let delay = {
            let mut state = lock(&self.inner.state);
            if let Some(old) = state.reconnect_task.replace(token.clone()) {
                old.cancel();
            }
            state.backoff.min(MAX_BACKOFF)
        };
        let sleep = (self.inner.reconnect_delay)(delay);
        let weak = Arc::downgrade(&self.inner);
        tokio::spawn(async move {
            tokio::select! {
                () = sleep => {}
                () = token.cancelled() => return,
            }
            if token.is_cancelled() {
                return;
            }
            if let Some(inner) = weak.upgrade() {
                WsClient { inner }
                    .perform_reconnect(generation, delay)
                    .await;
            }
        });
    }

    async fn perform_reconnect(&self, generation: u64, completed_delay: Duration) {
        {
            let mut state = lock(&self.inner.state);
            if !state.is_current(generation) {
                return;
            }
            state.reconnect_task = None;
        }
        let preflight = (self.inner.before_reconnect)().await;
        enum Next {
            Retry,
            Stop(i32),
            Connect,
        }
        let next = {
            let mut state = lock(&self.inner.state);
            if !state.is_current(generation) {
                return;
            }
            match preflight {
                Err(error) if error.is_retryable() => {
                    let retry_after = match &error {
                        AuthError::RelayUnavailable { retry_after, .. } => *retry_after,
                        _ => None,
                    };
                    state.backoff = retry_after.unwrap_or(completed_delay * 2).min(MAX_BACKOFF);
                    Next::Retry
                }
                Err(error) => {
                    state.should_reconnect = false;
                    Next::Stop(preflight_failure_code(&error))
                }
                Ok(()) => {
                    state.backoff = (completed_delay * 2).min(MAX_BACKOFF);
                    Next::Connect
                }
            }
        };
        match next {
            Next::Retry => self.schedule_reconnect(generation),
            Next::Stop(code) => self.emit_close(code),
            Next::Connect => self.start_connection(false).await,
        }
    }
}

/// Maps a terminal preflight failure to the client's internal close code.
pub fn preflight_failure_code(error: &AuthError) -> i32 {
    match error {
        AuthError::PairingRemoved => CLOSE_PAIRING_REMOVED,
        AuthError::RegistrationDenied => CLOSE_REGISTRATION_DENIED,
        _ => CLOSE_PREFLIGHT_FAILED,
    }
}

fn offered_protocols(headers: &[(String, String)]) -> Vec<String> {
    headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("Sec-WebSocket-Protocol"))
        .map(|(_, value)| {
            value
                .split(',')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

async fn receive_loop(weak: Weak<WsInner>, current: Current, generation: u64) {
    let still_current = |inner: &WsInner| {
        let state = lock(&inner.state);
        state.is_current(generation) && state.task_id() == Some(current.id)
    };
    let close_code = loop {
        match weak.upgrade() {
            Some(inner) if still_current(&inner) => {}
            _ => return,
        }
        match current.connection.receive_text().await {
            Ok(text) => {
                let Some(inner) = weak.upgrade() else { return };
                if !still_current(&inner) {
                    return;
                }
                if let Some(text) = text {
                    let handler = lock(&inner.callbacks).on_text.clone();
                    if let Some(handler) = handler {
                        handler(text);
                    }
                }
            }
            Err(error) => {
                log::info!("relay socket closed: {error}");
                if let Some(inner) = weak.upgrade() {
                    lock(&inner.state).last_close_reason = Some(error);
                }
                break current.connection.close_code().await;
            }
        }
    };
    // Handled on a separate task: closing joins this one.
    tokio::spawn(async move {
        if let Some(inner) = weak.upgrade() {
            WsClient { inner }
                .connection_did_close(generation, close_code)
                .await;
        }
    });
}

/// Routes the socket's inbound frames to `rpc`, holding it weakly so the pair can be dropped:
/// the wiring [`crate::session::LiveRelaySession`] uses, public for tools such as the live
/// smoke example.
pub fn route_incoming(ws: &WsClient, rpc: &Arc<RpcClient>) {
    let weak = Arc::downgrade(rpc);
    ws.set_on_text(move |text| {
        if let Some(rpc) = weak.upgrade() {
            rpc.handle_incoming(&text);
        }
    });
}

impl RpcTransport for WsClient {
    fn send(&self, text: String) -> BoxFuture<'_, ()> {
        Box::pin(WsClient::send(self, text))
    }

    fn send_request<'a>(&'a self, id: &'a str, text: String) -> BoxFuture<'a, ()> {
        Box::pin(WsClient::send_request(self, id, text))
    }

    fn withdraw(&self, id: &str) {
        WsClient::withdraw(self, id);
    }

    fn close(&self) -> BoxFuture<'_, ()> {
        Box::pin(WsClient::close(self))
    }
}

type Sink = futures_util::stream::SplitSink<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    tungstenite::Message,
>;

/// Creates [`TungsteniteConnection`]s: plain `ws://`, an 8 MiB inbound cap, no `Origin`.
#[derive(Debug, Clone, Copy, Default)]
pub struct TungsteniteFactory;

impl WsConnectionFactory for TungsteniteFactory {
    fn make_connection(
        &self,
        url: &str,
        headers: &[(String, String)],
        protocols: &[String],
        on_open: OpenCallback,
        on_close: CloseCallback,
    ) -> BoxFuture<'_, Arc<dyn WsConnection>> {
        let (incoming_tx, incoming_rx) = mpsc::unbounded_channel();
        let connection = TungsteniteConnection {
            url: url.to_owned(),
            headers: headers
                .iter()
                .filter(|(name, _)| !name.eq_ignore_ascii_case("Sec-WebSocket-Protocol"))
                .cloned()
                .collect(),
            protocols: protocols.to_vec(),
            on_open,
            on_close,
            writer: Arc::new(tokio::sync::Mutex::new(None)),
            incoming_tx,
            incoming_rx: tokio::sync::Mutex::new(incoming_rx),
            cancel: CancelToken::new(),
            close_code: Arc::new(AtomicI32::new(CLOSE_INVALID)),
        };
        Box::pin(async move { Arc::new(connection) as Arc<dyn WsConnection> })
    }
}

/// A `tokio-tungstenite` socket behind the [`WsConnection`] seam.
pub struct TungsteniteConnection {
    url: String,
    headers: Vec<(String, String)>,
    protocols: Vec<String>,
    on_open: OpenCallback,
    on_close: CloseCallback,
    writer: Arc<tokio::sync::Mutex<Option<Sink>>>,
    incoming_tx: mpsc::UnboundedSender<Result<String, WsError>>,
    incoming_rx: tokio::sync::Mutex<mpsc::UnboundedReceiver<Result<String, WsError>>>,
    cancel: CancelToken,
    close_code: Arc<AtomicI32>,
}

impl fmt::Debug for TungsteniteConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TungsteniteConnection")
            .field("protocols", &self.protocols)
            .finish_non_exhaustive()
    }
}

/// Where a tungstenite error happened, for its label.
#[derive(Clone, Copy)]
enum Phase {
    Handshake,
    Stream,
}

/// A [`WsError::Transport`] that names the cause without any payload text.
fn transport_error(error: &tungstenite::Error, phase: Phase) -> WsError {
    let reason = match error {
        tungstenite::Error::Http(response) => format!("HTTP {}", response.status().as_u16()),
        tungstenite::Error::Io(e) => e.kind().to_string(),
        tungstenite::Error::Protocol(e) => format!("protocol: {e}"),
        tungstenite::Error::Url(_) => "invalid URL".to_owned(),
        tungstenite::Error::Capacity(_) => "message too large".to_owned(),
        tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed => {
            "connection closed".to_owned()
        }
        _ => match phase {
            Phase::Handshake => "handshake failed".to_owned(),
            Phase::Stream => "stream failed".to_owned(),
        },
    };
    WsError::Transport(reason)
}

impl TungsteniteConnection {
    fn build_request(&self) -> Result<tungstenite::handshake::client::Request, WsError> {
        let mut request = self
            .url
            .as_str()
            .into_client_request()
            .map_err(|e| transport_error(&e, Phase::Handshake))?;
        let headers = request.headers_mut();
        for (name, value) in &self.headers {
            let name = tungstenite::http::HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| WsError::Transport("invalid header name".into()))?;
            let value = tungstenite::http::HeaderValue::from_str(value)
                .map_err(|_| WsError::Transport("invalid header value".into()))?;
            headers.insert(name, value);
        }
        if !self.protocols.is_empty() {
            let value = tungstenite::http::HeaderValue::from_str(&self.protocols.join(", "))
                .map_err(|_| WsError::Transport("invalid subprotocol".into()))?;
            headers.insert("Sec-WebSocket-Protocol", value);
        }
        Ok(request)
    }
}

impl WsConnection for TungsteniteConnection {
    fn resume(&self) -> BoxFuture<'_, ()> {
        let request = self.build_request();
        let cancel = self.cancel.clone();
        let incoming = self.incoming_tx.clone();
        let writer = self.writer.clone();
        let on_open = self.on_open.clone();
        let on_close = self.on_close.clone();
        let close_code = self.close_code.clone();
        Box::pin(async move {
            let request = match request {
                Ok(request) => request,
                Err(error) => {
                    let _ = incoming.send(Err(error));
                    return;
                }
            };
            tokio::spawn(async move {
                let config = WebSocketConfig::default()
                    .max_message_size(Some(cmux_proto::MAX_INBOUND_MESSAGE_BYTES))
                    .max_frame_size(Some(cmux_proto::MAX_INBOUND_MESSAGE_BYTES));
                let handshake = tokio::time::timeout(
                    HANDSHAKE_TIMEOUT,
                    tokio_tungstenite::connect_async_with_config(request, Some(config), true),
                );
                let stream = tokio::select! {
                    result = handshake => match result {
                        Ok(Ok((stream, _response))) => stream,
                        Ok(Err(error)) => {
                            let _ = incoming.send(Err(transport_error(&error, Phase::Handshake)));
                            return;
                        }
                        Err(_) => {
                            let _ = incoming.send(Err(WsError::Transport("timed out".into())));
                            return;
                        }
                    },
                    () = cancel.cancelled() => return,
                };
                let (sink, mut source) = stream.split();
                *writer.lock().await = Some(sink);
                tokio::spawn(on_open());
                loop {
                    let message = tokio::select! {
                        message = source.next() => message,
                        () = cancel.cancelled() => return,
                    };
                    match message {
                        Some(Ok(tungstenite::Message::Text(text))) => {
                            let _ = incoming.send(Ok(text.as_str().to_owned()));
                        }
                        Some(Ok(tungstenite::Message::Binary(bytes))) => {
                            let text = String::from_utf8(bytes.to_vec()).unwrap_or_default();
                            let _ = incoming.send(Ok(text));
                        }
                        Some(Ok(tungstenite::Message::Close(frame))) => {
                            let code =
                                frame.map_or(CLOSE_NO_STATUS, |f| i32::from(u16::from(f.code)));
                            close_code.store(code, Ordering::SeqCst);
                            let _ = incoming.send(Err(WsError::Closed(code)));
                            tokio::spawn(on_close(code));
                            return;
                        }
                        Some(Ok(_)) => {}
                        Some(Err(error)) => {
                            let _ = incoming.send(Err(transport_error(&error, Phase::Stream)));
                            return;
                        }
                        None => {
                            let _ = incoming.send(Err(WsError::Closed(CLOSE_ABNORMAL)));
                            return;
                        }
                    }
                }
            });
        })
    }

    fn send(&self, text: String) -> BoxFuture<'_, Result<(), WsError>> {
        Box::pin(async move {
            // Race both the lock and the write against the cancel token, so a send stuck on
            // a full socket can never hold up `cancel` (and with it `close` and
            // `force_reconnect`).
            let mut writer = tokio::select! {
                writer = self.writer.lock() => writer,
                () = self.cancel.cancelled() => return Err(WsError::Cancelled),
            };
            if self.cancel.is_cancelled() {
                return Err(WsError::Cancelled);
            }
            let sink = writer.as_mut().ok_or(WsError::NotConnected)?;
            tokio::select! {
                result = sink.send(tungstenite::Message::Text(text.into())) => {
                    result.map_err(|e| transport_error(&e, Phase::Stream))
                }
                () = self.cancel.cancelled() => Err(WsError::Cancelled),
            }
        })
    }

    fn receive_text(&self) -> BoxFuture<'_, Result<Option<String>, WsError>> {
        Box::pin(async move {
            if self.cancel.is_cancelled() {
                return Err(WsError::Cancelled);
            }
            let mut incoming = self.incoming_rx.lock().await;
            tokio::select! {
                message = incoming.recv() => match message {
                    Some(Ok(text)) => Ok(Some(text)),
                    Some(Err(error)) => Err(error),
                    None => Err(WsError::Closed(CLOSE_ABNORMAL)),
                },
                () = self.cancel.cancelled() => Err(WsError::Cancelled),
            }
        })
    }

    fn close_code(&self) -> BoxFuture<'_, i32> {
        let code = self.close_code.load(Ordering::SeqCst);
        Box::pin(async move { code })
    }

    fn cancel(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.cancel.cancel();
            let sink = self.writer.lock().await.take();
            if let Some(mut sink) = sink {
                let close = sink.send(tungstenite::Message::Close(Some(
                    tungstenite::protocol::CloseFrame {
                        code: tungstenite::protocol::frame::coding::CloseCode::Away,
                        reason: "".into(),
                    },
                )));
                let _ = tokio::time::timeout(CLOSE_FRAME_WAIT, close).await;
            }
        })
    }
}

#[cfg(test)]
#[path = "ws_tests.rs"]
pub(crate) mod tests;
