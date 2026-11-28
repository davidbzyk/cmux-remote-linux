//! An in-memory relay for testing code built on this crate, such as the egui app.
//!
//! Only this crate's own tests (`cfg(test)`) and the `test-support` feature compile this
//! module, and only dev-dependencies turn that feature on, so release builds never contain it.
//! [`FakeRelay`] stands in for the relay at the crate's two transport seams: the
//! [`HttpClient`] that pairs and the [`WsConnectionFactory`] that opens the socket. Nothing
//! touches the network. RPCs are answered by [`DemoRpcDispatch`], so a paired app shows the
//! demo workspaces. An unknown method, or a call missing a param the relay or cmux needs, is
//! answered with an error, as the relay does (`invalid_params`), so a test sees a wrong call
//! instead of a quiet success. An accepted `surface.subscribe` is followed by the demo
//! surface's `screen.full`, as the relay starts streaming. Each request is noted as it
//! arrives, before any answer ([`FakeRelay::methods`]). A test can make a method fail or
//! give it an answer, hold a method, one call, or the registration or the revoke until it
//! releases it, have the relay refuse registration with `403`, refuse the revoke, or push a
//! frame to every open socket.

use std::collections::{HashMap, VecDeque};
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
const DEVICE_ID: &str = "d1";
/// The bearer token the fake relay hands out.
const TOKEN: &str = "tok-1";

/// A call that waits until the test calls [`Hold::release`]. Cheap to clone; every clone is
/// the same hold.
#[derive(Clone, Default)]
pub struct Hold(Arc<HoldState>);

#[derive(Default)]
struct HoldState {
    started: AtomicBool,
    released: AtomicBool,
    finished: AtomicBool,
    notify: Notify,
}

impl Hold {
    /// Whether a call has reached the hold.
    pub fn started(&self) -> bool {
        self.0.started.load(Ordering::SeqCst)
    }

    /// Whether a held call has been answered: its reply, and for an RPC whatever the relay
    /// sends right after it, is on its way to the app.
    pub fn finished(&self) -> bool {
        self.0.finished.load(Ordering::SeqCst)
    }

    fn finish(&self) {
        self.0.finished.store(true, Ordering::SeqCst);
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
    revoke_hold: Mutex<Option<Hold>>,
    failures: Mutex<HashMap<String, (String, String)>>,
    answers: Mutex<HashMap<String, Value>>,
    holds: Mutex<HashMap<String, Hold>>,
    next_holds: Mutex<HashMap<String, VecDeque<Hold>>>,
    /// Every RPC request as it arrived: its method and params.
    calls: Mutex<Vec<(String, Value)>>,
    requests: Mutex<Vec<String>>,
    /// The inbound side of every socket opened so far.
    sockets: Mutex<Vec<mpsc::UnboundedSender<String>>>,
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

    /// Holds every revoke (`DELETE /v1/devices/me`) until the returned hold is released.
    pub fn hold_revoke(&self) -> Hold {
        let hold = Hold::default();
        *lock(&self.inner.revoke_hold) = Some(hold.clone());
        hold
    }

    /// Answers every later call of `method` with an error object.
    pub fn fail(&self, method: &str, code: &str, message: &str) {
        lock(&self.inner.failures).insert(method.to_owned(), (code.to_owned(), message.to_owned()));
    }

    /// Answers every later call of `method` with `result`, in place of the demo's answer.
    pub fn answer(&self, method: &str, result: Value) {
        lock(&self.inner.answers).insert(method.to_owned(), result);
    }

    /// Holds every later call of `method` until the returned hold is released.
    pub fn hold(&self, method: &str) -> Hold {
        let hold = Hold::default();
        lock(&self.inner.holds).insert(method.to_owned(), hold.clone());
        hold
    }

    /// Holds only the next call of `method` that no earlier `hold_next` has claimed. Two
    /// calls hold the next two calls, one each.
    pub fn hold_next(&self, method: &str) -> Hold {
        let hold = Hold::default();
        lock(&self.inner.next_holds)
            .entry(method.to_owned())
            .or_default()
            .push_back(hold.clone());
        hold
    }

    /// Sends `frame` to every socket still open, as the relay pushes screens and events.
    pub fn push(&self, frame: &PushFrame) {
        let Ok(text) = serde_json::to_string(frame) else {
            return;
        };
        lock(&self.inner.sockets).retain(|socket| socket.send(text.clone()).is_ok());
    }

    /// The RPC methods received so far, in the order they arrived, held or answered or not.
    pub fn methods(&self) -> Vec<String> {
        lock(&self.inner.calls)
            .iter()
            .map(|(method, _)| method.clone())
            .collect()
    }

    /// The params of every `method` call received so far, in the order they arrived.
    pub fn params_of(&self, method: &str) -> Vec<Value> {
        lock(&self.inner.calls)
            .iter()
            .filter(|(name, _)| name == method)
            .map(|(_, params)| params.clone())
            .collect()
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
                        hold.finish();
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
                    let hold = lock(&self.inner.revoke_hold).clone();
                    if let Some(hold) = hold {
                        hold.wait().await;
                        hold.finish();
                    }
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
        lock(&self.inner.sockets).push(incoming_tx.clone());
        let connection: Arc<dyn WsConnection> = Arc::new(MemoryConnection {
            relay: self.inner.clone(),
            on_open,
            replies: Arc::new(Mutex::new(())),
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
    /// Held while a reply, and what follows it, goes to the app, so no other reply lands
    /// between a subscribe's reply and its screen.
    replies: Arc<Mutex<()>>,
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
            lock(&self.relay.calls).push((method.clone(), params.clone()));
            let relay = self.relay.clone();
            let replies = self.replies.clone();
            let incoming = self.incoming_tx.clone();
            tokio::spawn(async move {
                let (reply, holds) = relay.answer(&id, &method, params.clone()).await;
                let accepted = serde_json::from_str::<Value>(&reply)
                    .is_ok_and(|reply| reply.get("ok") == Some(&Value::Bool(true)));
                // A relay streams only a surface it subscribed.
                let screen = if method == "surface.subscribe" && accepted {
                    screen_after_subscribe(&params)
                } else {
                    None
                };
                let _replying = lock(&replies);
                let _ = incoming.send(reply);
                if let Some(screen) = screen {
                    let _ = incoming.send(screen);
                }
                holds.iter().for_each(Hold::finish);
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

/// The `screen.full` the relay sends after a subscribe that names a demo surface.
fn screen_after_subscribe(params: &Value) -> Option<String> {
    let surface_id = params.get("surface_id")?.as_str()?;
    let frame = demo::screen_full(surface_id)?;
    serde_json::to_string(&PushFrame::ScreenFull(frame)).ok()
}

impl Relay {
    /// The reply to a request, and the holds it waited on.
    async fn answer(&self, id: &str, method: &str, params: Value) -> (String, Vec<Hold>) {
        let mut holds = Vec::new();
        let next = lock(&self.next_holds)
            .get_mut(method)
            .and_then(VecDeque::pop_front);
        if let Some(hold) = next {
            hold.wait().await;
            holds.push(hold);
        }
        let hold = lock(&self.holds).get(method).cloned();
        if let Some(hold) = hold {
            hold.wait().await;
            holds.push(hold);
        }
        (self.reply(id, method, params).await, holds)
    }

    async fn reply(&self, id: &str, method: &str, params: Value) -> String {
        let failure = lock(&self.failures).get(method).cloned();
        if let Some((code, message)) = failure {
            return error_reply(id, &code, &message);
        }
        if let Err((code, message)) = check_call(method, &params) {
            return error_reply(id, code, &message);
        }
        let answer = lock(&self.answers).get(method).cloned();
        if let Some(result) = answer {
            return json!({"id": id, "ok": true, "result": result}).to_string();
        }
        match self.dispatch.call(method, params).await {
            Ok(mut response) => {
                response.id = id.to_owned();
                serde_json::to_string(&response).unwrap_or_else(|error| {
                    error_reply(id, "internal", &format!("encoding the reply: {error}"))
                })
            }
            Err(crate::rpc::RpcCallError::Rpc { code, message }) => {
                error_reply(id, &code, &message)
            }
            Err(error) => error_reply(id, "internal", &error.to_string()),
        }
    }
}

fn error_reply(id: &str, code: &str, message: &str) -> String {
    json!({"id": id, "ok": false, "error": {"code": code, "message": message}}).to_string()
}

/// The params each method needs before the relay or cmux can act on it: the ids it acts on
/// and the text it sets. `None` for a method the relay does not know.
fn required_params(method: &str) -> Option<&'static [&'static str]> {
    Some(match method {
        "host.capabilities" | "host.battery" | "workspace.list" => &[],
        "workspace.create" => &["title"],
        "workspace.rename" => &["workspace_id", "title"],
        "workspace.select" | "workspace.close" | "surface.list" | "surface.create" => {
            &["workspace_id"]
        }
        "surface.subscribe" | "surface.unsubscribe" | "surface.read_text" | "surface.focus" => {
            &["surface_id"]
        }
        "surface.close" | "surface.read_history" => &["workspace_id", "surface_id"],
        "surface.send_text" => &["surface_id", "text"],
        "surface.send_key" => &["surface_id", "key"],
        "notification.create" => &["title"],
        // The remote-file methods arrive with M6; their payloads are checked by `cmux-proto`.
        _ if method.starts_with("file.upload.") || method.starts_with("terminal.artifact.") => &[],
        _ => return None,
    })
}

/// An error code and message when `method` is unknown or `params` misses a required key.
fn check_call(method: &str, params: &Value) -> Result<(), (&'static str, String)> {
    let Some(required) = required_params(method) else {
        return Err(("method_not_found", format!("unknown method {method}")));
    };
    let missing: Vec<&str> = required
        .iter()
        .copied()
        .filter(|key| params.get(key).is_none_or(Value::is_null))
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err((
            "invalid_params",
            format!("{method} needs {}", missing.join(", ")),
        ))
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
    async fn a_next_call_hold_holds_one_call_each() {
        let relay = FakeRelay::new();
        let app = controller(&relay);
        within("bootstrap", app.bootstrap()).await.unwrap();
        eventually("connected", || {
            app.connection() == ConnectionState::Connected
        })
        .await;
        let workspace = app.stores().workspace;
        let first = relay.hold_next("workspace.list");
        let second = relay.hold_next("workspace.list");
        let one = tokio::spawn({
            let workspace = workspace.clone();
            async move { workspace.refresh().await }
        });
        eventually("the first held call", || first.started()).await;
        let two = tokio::spawn({
            let workspace = workspace.clone();
            async move { workspace.refresh().await }
        });
        eventually("the second held call", || second.started()).await;
        first.release();
        within("the first refresh", one).await.unwrap();
        assert!(!two.is_finished());
        second.release();
        within("the second refresh", two).await.unwrap();
        // Later calls are not held.
        within("a third refresh", workspace.refresh()).await;
    }

    #[tokio::test]
    async fn unknown_methods_and_missing_params_are_errors() {
        let relay = FakeRelay::new();
        let answer = |method: &'static str, params: Value| {
            let relay = relay.clone();
            async move {
                let text = relay.inner.reply("7", method, params).await;
                serde_json::from_str::<Value>(&text).unwrap()
            }
        };

        let unknown = answer("workspace.nope", json!({})).await;
        assert_eq!(unknown["ok"], json!(false));
        assert_eq!(unknown["id"], json!("7"));
        assert_eq!(unknown["error"]["code"], json!("method_not_found"));

        let missing = answer("workspace.rename", json!({"title": "x"})).await;
        assert_eq!(missing["ok"], json!(false));
        assert_eq!(missing["error"]["code"], json!("invalid_params"));
        assert!(
            missing["error"]["message"]
                .as_str()
                .unwrap()
                .contains("workspace_id"),
            "{missing}"
        );

        let fine = answer(
            "workspace.rename",
            json!({"workspace_id": "WS-DEMO-1", "title": "x"}),
        )
        .await;
        assert_eq!(fine["ok"], json!(true));
    }

    /// The relay fork's `surface.read_history` needs both ids, as its request decoder does.
    #[tokio::test]
    async fn the_history_read_needs_both_ids() {
        let relay = FakeRelay::new();
        let reply = |params: Value| {
            let relay = relay.clone();
            async move {
                let text = relay.inner.reply("7", "surface.read_history", params).await;
                serde_json::from_str::<Value>(&text).unwrap()
            }
        };
        let missing = reply(json!({"surface_id": "SF-DEMO-1A"})).await;
        assert_eq!(missing["error"]["code"], json!("invalid_params"));
        let fine = reply(json!({"workspace_id": "WS-DEMO-1", "surface_id": "SF-DEMO-1A"})).await;
        assert_eq!(fine["ok"], json!(true));
        assert!(
            fine["result"]["rows"]
                .as_array()
                .is_some_and(|rows| !rows.is_empty())
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_pushed_frame_reaches_the_stores() {
        let relay = FakeRelay::new();
        let app = controller(&relay);
        within("bootstrap", app.bootstrap()).await.unwrap();
        eventually("connected", || {
            app.connection() == ConnectionState::Connected
        })
        .await;
        let surface = app.stores().surface;
        within("subscribe", surface.subscribe("WS-DEMO-1", "SF-DEMO-1A")).await;
        eventually("the screen", || surface.read(|s| s.rev > 0)).await;

        relay.push(&PushFrame::ScreenFull(cmux_proto::ScreenFull {
            surface_id: "SF-DEMO-1A".to_owned(),
            rev: 99,
            rows: vec!["pushed".to_owned()],
            cols: 6,
            rows_count: 1,
            cursor: cmux_proto::CursorPos::new(0, 0),
        }));

        eventually("the pushed screen", || {
            surface.read(|s| s.rev == 99 && s.screen.rows == ["pushed"])
        })
        .await;
    }

    /// A socket to `relay`, with callbacks that do nothing.
    async fn socket(relay: &FakeRelay) -> Arc<dyn WsConnection> {
        let on_open: OpenCallback = Arc::new(|| Box::pin(async {}));
        let on_close: CloseCallback = Arc::new(|_| Box::pin(async {}));
        relay
            .make_connection("ws://test", &[], &[], on_open, on_close)
            .await
    }

    async fn send(socket: &Arc<dyn WsConnection>, id: &str, method: &str, params: Value) {
        let request = json!({"id": id, "method": method, "params": params});
        socket.send(request.to_string()).await.unwrap();
    }

    async fn receive(socket: &Arc<dyn WsConnection>) -> String {
        within("a text", socket.receive_text())
            .await
            .unwrap()
            .unwrap()
    }

    /// The texts a socket receives for one `surface.subscribe`: its reply, then whatever
    /// comes before the reply to a request sent after it.
    async fn subscribe_traffic(relay: &FakeRelay) -> Vec<String> {
        let socket = socket(relay).await;
        let params = json!({"workspace_id": "WS-DEMO-1", "surface_id": "SF-DEMO-1A"});
        send(&socket, "r1", "surface.subscribe", params).await;
        let mut texts = vec![receive(&socket).await];
        send(&socket, "sentinel", "host.capabilities", json!({})).await;
        loop {
            let text = receive(&socket).await;
            if text.contains(r#""id":"sentinel""#) {
                return texts;
            }
            texts.push(text);
        }
    }

    /// The relay notes a request as it arrives, before it answers, so a held call keeps
    /// its place among the ones after it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn requests_are_noted_in_arrival_order_before_any_answer() {
        let relay = FakeRelay::new();
        let focus = relay.hold("surface.focus");
        let socket = socket(&relay).await;
        let ids = json!({"workspace_id": "WS-DEMO-1", "surface_id": "SF-DEMO-1A"});
        send(&socket, "r1", "surface.focus", ids.clone()).await;
        let mut key = ids;
        key["key"] = json!("tab");
        send(&socket, "r2", "surface.send_key", key).await;
        assert_eq!(relay.methods(), ["surface.focus", "surface.send_key"]);
        assert_eq!(relay.params_of("surface.send_key")[0]["key"], "tab");
        focus.release();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_hold_is_finished_once_its_reply_is_out() {
        let relay = FakeRelay::new();
        let hold = relay.hold("host.battery");
        let socket = socket(&relay).await;
        send(&socket, "r1", "host.battery", json!({})).await;
        eventually("the held call", || hold.started()).await;
        assert!(!hold.finished());
        hold.release();
        assert!(receive(&socket).await.contains(r#""id":"r1""#));
        eventually("the finished hold", || hold.finished()).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_method_can_be_given_its_answer() {
        let relay = FakeRelay::new();
        relay.answer("host.battery", json!({"available": true, "percent": 41}));
        let socket = socket(&relay).await;
        send(&socket, "r1", "host.battery", json!({})).await;
        let reply: Value = serde_json::from_str(&receive(&socket).await).unwrap();
        assert_eq!(reply["id"], json!("r1"));
        assert_eq!(reply["ok"], json!(true));
        assert_eq!(reply["result"]["percent"], json!(41));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_accepted_subscribe_is_followed_by_the_screen() {
        let texts = subscribe_traffic(&FakeRelay::new()).await;
        assert_eq!(texts.len(), 2, "{texts:?}");
        assert!(texts[1].contains("screen.full"), "{texts:?}");
    }

    /// A relay streams only a surface it subscribed.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_refused_subscribe_gets_no_screen() {
        let relay = FakeRelay::new();
        relay.fail("surface.subscribe", "not_found", "no such surface");
        let texts = subscribe_traffic(&relay).await;
        assert_eq!(texts.len(), 1, "{texts:?}");
        assert!(texts[0].contains("not_found"), "{texts:?}");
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
