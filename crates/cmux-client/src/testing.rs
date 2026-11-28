//! An in-memory relay for testing code built on this crate, such as the egui app.
//!
//! Only the `test-support` feature compiles this module, and only dev-dependencies turn that
//! feature on, so release builds never contain it. [`FakeRelay`] stands in for the relay at
//! the crate's two transport seams: the [`HttpClient`] that pairs and the
//! [`WsConnectionFactory`] that opens the socket. Nothing touches the network. RPCs are
//! answered by [`DemoRpcDispatch`], so a paired app shows the demo workspaces. A test can
//! make a method fail, hold a method or the registration until it releases it, or have the
//! relay refuse registration with `403`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cmux_proto::PushFrame;
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};

use crate::app::AppDeps;
use crate::credentials::MemoryStore;
use crate::demo::{self, DemoRpcDispatch};
use crate::http::{HttpClient, HttpError, HttpRequest, HttpResponse, Method};
use crate::rpc::RpcDispatch;
use crate::session::NoRemoteFiles;
use crate::util::{BoxFuture, CancelToken, lock};
use crate::ws::{CloseCallback, OpenCallback, WsConnection, WsConnectionFactory, WsError};

/// The device id the fake relay hands out.
pub const DEVICE_ID: &str = "d1";
/// The bearer token the fake relay hands out.
pub const TOKEN: &str = "tok-1";

/// A call that waits until the test calls [`Hold::release`]. Cheap to clone; every clone is
/// the same hold.
#[derive(Clone, Default)]
pub struct Hold(Arc<HoldState>);

#[derive(Default)]
struct HoldState {
    started: AtomicBool,
    released: AtomicBool,
    notify: Notify,
}

impl Hold {
    /// Whether a call has reached the hold.
    pub fn started(&self) -> bool {
        self.0.started.load(Ordering::SeqCst)
    }

    /// Lets every held call, and every later one, go on.
    pub fn release(&self) {
        self.0.released.store(true, Ordering::SeqCst);
        self.0.notify.notify_waiters();
    }

    async fn wait(&self) {
        self.0.started.store(true, Ordering::SeqCst);
        loop {
            let notified = self.0.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.0.released.load(Ordering::SeqCst) {
                return;
            }
            notified.await;
        }
    }
}

/// The relay, in memory. Cheap to clone; clones share their state.
#[derive(Clone, Default)]
pub struct FakeRelay {
    inner: Arc<Relay>,
}

#[derive(Default)]
struct Relay {
    dispatch: DemoRpcDispatch,
    credentials: MemoryStore,
    deny_registration: AtomicBool,
    refuse_revoke: AtomicBool,
    registration_hold: Mutex<Option<Hold>>,
    failures: Mutex<HashMap<String, (String, String)>>,
    holds: Mutex<HashMap<String, Hold>>,
    methods: Mutex<Vec<String>>,
    requests: Mutex<Vec<String>>,
}

impl std::fmt::Debug for FakeRelay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeRelay")
            .field("requests", &self.requests())
            .field("methods", &self.methods())
            .finish_non_exhaustive()
    }
}

impl FakeRelay {
    /// A relay that registers every device and answers like the demo.
    pub fn new() -> Self {
        Self::default()
    }

    /// Services for an [`AppController`](crate::app::AppController) that talks to this relay:
    /// an in-memory credential store, this relay as HTTP client and socket factory, no remote
    /// files, and no liveness probe.
    pub fn deps(&self) -> AppDeps {
        AppDeps {
            credentials: Arc::new(self.inner.credentials.clone()),
            http: Arc::new(self.clone()),
            ws_factory: Arc::new(self.clone()),
            remote_files: Arc::new(NoRemoteFiles),
            configure_session: Some(Arc::new(|config| config.liveness_interval = None)),
            auto_store: None,
        }
    }

    /// The credential store [`deps`](Self::deps) uses, for assertions.
    pub fn credentials(&self) -> MemoryStore {
        self.inner.credentials.clone()
    }

    /// Refuses registration with `403`, as a relay whose Tailscale policy denies the device.
    pub fn deny_registration(&self) {
        self.inner.deny_registration.store(true, Ordering::SeqCst);
    }

    /// Answers `DELETE /v1/devices/me` with `500`, so an unpair's revoke step fails.
    pub fn refuse_revoke(&self) {
        self.inner.refuse_revoke.store(true, Ordering::SeqCst);
    }

    /// Holds every registration until the returned hold is released.
    pub fn hold_registration(&self) -> Hold {
        let hold = Hold::default();
        *lock(&self.inner.registration_hold) = Some(hold.clone());
        hold
    }

    /// Answers every later call of `method` with an error object.
    pub fn fail(&self, method: &str, code: &str, message: &str) {
        lock(&self.inner.failures).insert(method.to_owned(), (code.to_owned(), message.to_owned()));
    }

    /// Holds every later call of `method` until the returned hold is released.
    pub fn hold(&self, method: &str) -> Hold {
        let hold = Hold::default();
        lock(&self.inner.holds).insert(method.to_owned(), hold.clone());
        hold
    }

    /// The RPC methods received so far, in order.
    pub fn methods(&self) -> Vec<String> {
        lock(&self.inner.methods).clone()
    }

    /// The HTTP requests received so far, as `METHOD /path`.
    pub fn requests(&self) -> Vec<String> {
        lock(&self.inner.requests).clone()
    }
}

impl HttpClient for FakeRelay {
    fn send(&self, request: HttpRequest) -> BoxFuture<'_, Result<HttpResponse, HttpError>> {
        Box::pin(async move {
            lock(&self.inner.requests).push(format!(
                "{} {}",
                request.method.as_str(),
                request.path
            ));
            let response = match (request.method, request.path.as_str()) {
                (Method::Post, "/v1/devices/me/register") => {
                    let hold = lock(&self.inner.registration_hold).clone();
                    if let Some(hold) = hold {
                        hold.wait().await;
                    }
                    if self.inner.deny_registration.load(Ordering::SeqCst) {
                        HttpResponse::new(403, "")
                    } else {
                        HttpResponse::new(
                            200,
                            json!({"device_id": DEVICE_ID, "token": TOKEN}).to_string(),
                        )
                    }
                }
                (Method::Get, "/v1/devices/me") => {
                    HttpResponse::new(200, json!({"device_id": DEVICE_ID}).to_string())
                }
                (Method::Delete, "/v1/devices/me") => {
                    if self.inner.refuse_revoke.load(Ordering::SeqCst) {
                        HttpResponse::new(500, "")
                    } else {
                        HttpResponse::new(204, "")
                    }
                }
                _ => HttpResponse::new(404, ""),
            };
            Ok(response)
        })
    }
}

impl WsConnectionFactory for FakeRelay {
    fn make_connection(
        &self,
        _url: &str,
        _headers: &[(String, String)],
        _protocols: &[String],
        on_open: OpenCallback,
        _on_close: CloseCallback,
    ) -> BoxFuture<'_, Arc<dyn WsConnection>> {
        let (incoming_tx, incoming_rx) = mpsc::unbounded_channel();
        let connection: Arc<dyn WsConnection> = Arc::new(MemoryConnection {
            relay: self.inner.clone(),
            on_open,
            incoming_tx,
            incoming_rx: tokio::sync::Mutex::new(incoming_rx),
            cancel: CancelToken::new(),
        });
        Box::pin(async move { connection })
    }
}

/// One socket to the in-memory relay.
struct MemoryConnection {
    relay: Arc<Relay>,
    on_open: OpenCallback,
    incoming_tx: mpsc::UnboundedSender<String>,
    incoming_rx: tokio::sync::Mutex<mpsc::UnboundedReceiver<String>>,
    cancel: CancelToken,
}

impl WsConnection for MemoryConnection {
    fn resume(&self) -> BoxFuture<'_, ()> {
        // A real socket reports the open after its handshake, on another task.
        let on_open = self.on_open.clone();
        Box::pin(async move {
            tokio::spawn(on_open());
        })
    }

    fn send(&self, text: String) -> BoxFuture<'_, Result<(), WsError>> {
        Box::pin(async move {
            if self.cancel.is_cancelled() {
                return Err(WsError::Cancelled);
            }
            // The hello carries no `method`; the relay accepts it without a reply.
            let Some((id, method, params)) = request(&text) else {
                return Ok(());
            };
            let relay = self.relay.clone();
            let incoming = self.incoming_tx.clone();
            tokio::spawn(async move {
                let reply = relay.answer(&id, &method, params.clone()).await;
                let _ = incoming.send(reply);
                if method == "surface.subscribe"
                    && let Some(frame) = params
                        .get("surface_id")
                        .and_then(Value::as_str)
                        .and_then(demo::screen_full)
                    && let Ok(text) = serde_json::to_string(&PushFrame::ScreenFull(frame))
                {
                    let _ = incoming.send(text);
                }
            });
            Ok(())
        })
    }

    fn receive_text(&self) -> BoxFuture<'_, Result<Option<String>, WsError>> {
        Box::pin(async move {
            let mut incoming = self.incoming_rx.lock().await;
            tokio::select! {
                text = incoming.recv() => text.map(Some).ok_or(WsError::Closed(1000)),
                () = self.cancel.cancelled() => Err(WsError::Cancelled),
            }
        })
    }

    fn close_code(&self) -> BoxFuture<'_, i32> {
        Box::pin(async { 1000 })
    }

    fn cancel(&self) -> BoxFuture<'_, ()> {
        self.cancel.cancel();
        Box::pin(async {})
    }
}

/// `(id, method, params)` when `text` is an RPC request.
fn request(text: &str) -> Option<(String, String, Value)> {
    let value: Value = serde_json::from_str(text).ok()?;
    let id = value.get("id")?.as_str()?.to_owned();
    let method = value.get("method")?.as_str()?.to_owned();
    let params = value.get("params").cloned().unwrap_or_else(|| json!({}));
    Some((id, method, params))
}

impl Relay {
    async fn answer(&self, id: &str, method: &str, params: Value) -> String {
        lock(&self.methods).push(method.to_owned());
        let hold = lock(&self.holds).get(method).cloned();
        if let Some(hold) = hold {
            hold.wait().await;
        }
        let failure = lock(&self.failures).get(method).cloned();
        if let Some((code, message)) = failure {
            return json!({"id": id, "ok": false, "error": {"code": code, "message": message}})
                .to_string();
        }
        let result = match self.dispatch.call(method, params).await {
            Ok(response) => response.result.unwrap_or_else(|| json!({})),
            Err(_) => json!({}),
        };
        json!({"id": id, "ok": true, "result": result}).to_string()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::runtime::Handle;

    use super::*;
    use crate::app::AppController;
    use crate::config::AppOptions;
    use crate::stores::ConnectionState;
    use crate::test_support::{eventually, within};
    use crate::util::ChangeNotifier;

    fn controller(relay: &FakeRelay) -> AppController {
        let options = AppOptions {
            host: "127.0.0.1".to_owned(),
            port: 4399,
            demo: false,
            local_notifications_enabled: true,
        };
        AppController::new(
            Handle::current(),
            options,
            relay.deps(),
            ChangeNotifier::none(),
        )
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_app_pairs_and_loads_the_demo_workspaces() {
        let relay = FakeRelay::new();
        let app = controller(&relay);
        within("bootstrap", app.bootstrap()).await.unwrap();
        eventually("connected", || {
            app.connection() == ConnectionState::Connected
                && app.stores().workspace.read(|w| w.workspaces.len()) == demo::workspaces().len()
        })
        .await;
        assert_eq!(relay.requests(), ["POST /v1/devices/me/register"]);
        assert_eq!(
            relay.methods().first().map(String::as_str),
            Some("workspace.list")
        );
        assert_eq!(
            relay.credentials().keys().len(),
            3,
            "device id, bearer and host"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_denied_registration_shows_the_relay_denial() {
        let relay = FakeRelay::new();
        relay.deny_registration();
        let app = controller(&relay);
        within("bootstrap", app.bootstrap()).await.unwrap();
        eventually("denied", || {
            app.connection()
                == ConnectionState::Error(
                    "This Tailscale account is not allowed by the Mac relay.".to_owned(),
                )
        })
        .await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn failures_and_holds_apply_to_one_method() {
        let relay = FakeRelay::new();
        let app = controller(&relay);
        within("bootstrap", app.bootstrap()).await.unwrap();
        eventually("connected", || {
            app.connection() == ConnectionState::Connected
        })
        .await;
        let workspace = app.stores().workspace;

        relay.fail("workspace.rename", "denied", "not allowed");
        let error = within("rename", workspace.rename("WS-DEMO-1", "x"))
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), "denied: not allowed");

        let hold = relay.hold("workspace.close");
        let close = tokio::spawn({
            let workspace = workspace.clone();
            async move { workspace.close("WS-DEMO-2").await }
        });
        eventually("the held close", || hold.started()).await;
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!close.is_finished());
        hold.release();
        within("close", close).await.unwrap().unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_subscribe_pushes_the_demo_screen() {
        let relay = FakeRelay::new();
        let app = controller(&relay);
        within("bootstrap", app.bootstrap()).await.unwrap();
        eventually("connected", || {
            app.connection() == ConnectionState::Connected
        })
        .await;
        let surface = app.stores().surface;
        within("subscribe", surface.subscribe("WS-DEMO-1", "SF-DEMO-1A")).await;
        eventually("the screen", || surface.read(|s| !s.screen.rows.is_empty())).await;
    }
}
