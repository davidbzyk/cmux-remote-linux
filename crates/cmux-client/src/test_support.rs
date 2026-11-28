//! Fakes shared by the unit tests: the Rust ports of the Swift test-support types.

use std::collections::VecDeque;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};

use crate::auth::{AuthCredentials, AuthError, CredentialPreparer};
use crate::retrier::SleepFn;
use crate::util::{BoxFuture, lock};

/// `ScriptedCredentialPreparer`: returns scripted results in order, then
/// `invalid_relay_response`.
pub(crate) struct ScriptedPreparer {
    steps: Mutex<VecDeque<Result<AuthCredentials, AuthError>>>,
    validate_steps: Mutex<VecDeque<Result<AuthCredentials, AuthError>>>,
    calls: Mutex<usize>,
}

impl ScriptedPreparer {
    pub(crate) fn new(steps: Vec<Result<AuthCredentials, AuthError>>) -> Self {
        Self {
            steps: Mutex::new(steps.into()),
            validate_steps: Mutex::new(VecDeque::new()),
            calls: Mutex::new(0),
        }
    }

    pub(crate) fn with_validate(self, steps: Vec<Result<AuthCredentials, AuthError>>) -> Self {
        *lock(&self.validate_steps) = steps.into();
        self
    }

    pub(crate) fn calls(&self) -> usize {
        *lock(&self.calls)
    }
}

impl CredentialPreparer for ScriptedPreparer {
    fn prepare_credentials(&self) -> BoxFuture<'_, Result<AuthCredentials, AuthError>> {
        *lock(&self.calls) += 1;
        let step = lock(&self.steps)
            .pop_front()
            .unwrap_or(Err(AuthError::InvalidRelayResponse(
                "no scripted step".into(),
            )));
        Box::pin(async move { step })
    }

    fn validate_stored_credentials(&self) -> BoxFuture<'_, Result<AuthCredentials, AuthError>> {
        let step = lock(&self.validate_steps)
            .pop_front()
            .unwrap_or(Ok(AuthCredentials::new("d1", "token")));
        Box::pin(async move { step })
    }
}

/// `CredentialRetryGate` / `WSClientReconnectGate`: records each requested delay and holds
/// the sleeper until the test releases it. A release with no live sleeper does nothing.
#[derive(Clone)]
pub(crate) struct SleepGate {
    waits_tx: mpsc::UnboundedSender<Duration>,
    waits_rx: Arc<tokio::sync::Mutex<mpsc::UnboundedReceiver<Duration>>>,
    sleepers: Arc<Mutex<VecDeque<oneshot::Sender<()>>>>,
}

impl SleepGate {
    pub(crate) fn new() -> Self {
        let (waits_tx, waits_rx) = mpsc::unbounded_channel();
        Self {
            waits_tx,
            waits_rx: Arc::new(tokio::sync::Mutex::new(waits_rx)),
            sleepers: Arc::default(),
        }
    }

    pub(crate) fn sleep_fn(&self) -> SleepFn {
        let gate = self.clone();
        Arc::new(move |delay| {
            let (tx, rx) = oneshot::channel();
            lock(&gate.sleepers).push_back(tx);
            let _ = gate.waits_tx.send(delay);
            Box::pin(async move {
                let _ = rx.await;
            })
        })
    }

    pub(crate) async fn next_wait(&self) -> Duration {
        tokio::time::timeout(Duration::from_secs(5), self.waits_rx.lock().await.recv())
            .await
            .expect("timed out waiting for a sleep")
            .expect("gate closed")
    }

    pub(crate) fn try_next_wait(&self) -> Option<Duration> {
        self.waits_rx.try_lock().ok()?.try_recv().ok()
    }

    pub(crate) fn release(&self) {
        let mut sleepers = lock(&self.sleepers);
        while let Some(sleeper) = sleepers.pop_front() {
            if sleeper.send(()).is_ok() {
                return;
            }
        }
    }
}

/// Awaits `future`, failing the test instead of hanging when it takes more than 30 s.
pub(crate) async fn within<F: Future>(what: &str, future: F) -> F::Output {
    match tokio::time::timeout(Duration::from_secs(30), future).await {
        Ok(output) => output,
        Err(_) => panic!("timed out: {what}"),
    }
}

/// Polls `condition` until it holds or five seconds pass.
pub(crate) async fn eventually(what: &str, condition: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !condition() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

/// One recorded RPC call.
pub(crate) type Call = (String, serde_json::Value);

/// A success response carrying `result`.
pub(crate) fn ok_response(result: serde_json::Value) -> cmux_proto::RpcResponse {
    cmux_proto::RpcResponse {
        id: "stub".into(),
        ok: Some(true),
        result: Some(result),
        error: None,
    }
}

/// A failure response with an error object.
pub(crate) fn error_response(code: &str, message: &str) -> cmux_proto::RpcResponse {
    cmux_proto::RpcResponse {
        id: "stub".into(),
        ok: Some(false),
        result: None,
        error: Some(cmux_proto::RpcError {
            code: code.into(),
            message: message.into(),
            data: None,
        }),
    }
}

fn param<'v>(params: &'v serde_json::Value, key: &str) -> Option<&'v str> {
    params.get(key).and_then(serde_json::Value::as_str)
}

/// Holds a call until the test releases it; Swift's `while !released { await Task.yield() }`.
#[derive(Default)]
pub(crate) struct Gate {
    started: std::sync::atomic::AtomicBool,
    released: std::sync::atomic::AtomicBool,
    notify: tokio::sync::Notify,
}

impl Gate {
    pub(crate) async fn hold(&self) {
        use std::sync::atomic::Ordering::SeqCst;
        self.started.store(true, SeqCst);
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.released.load(SeqCst) {
                return;
            }
            notified.await;
        }
    }

    pub(crate) fn release(&self) {
        self.released
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub(crate) async fn wait_started(&self) {
        eventually("the gated call", || {
            self.started.load(std::sync::atomic::Ordering::SeqCst)
        })
        .await;
    }
}

/// `StubRPCDispatch`: a tiny in-memory cmux.
pub(crate) struct StubRpc {
    calls: Mutex<Vec<Call>>,
    workspaces: Mutex<Vec<(String, String)>>,
    surfaces: Mutex<Vec<(String, String)>>,
    extras: std::collections::HashMap<String, serde_json::Value>,
}

impl StubRpc {
    pub(crate) fn new() -> Self {
        Self::with(&[("w1", "Demo")], &[("s1", "shell")])
    }

    pub(crate) fn with(workspaces: &[(&str, &str)], surfaces: &[(&str, &str)]) -> Self {
        let own = |list: &[(&str, &str)]| {
            list.iter()
                .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
                .collect()
        };
        Self {
            calls: Mutex::default(),
            workspaces: Mutex::new(own(workspaces)),
            surfaces: Mutex::new(own(surfaces)),
            extras: std::collections::HashMap::new(),
        }
    }

    pub(crate) fn with_extras(mut self, workspace_id: &str, extras: serde_json::Value) -> Self {
        self.extras.insert(workspace_id.to_owned(), extras);
        self
    }

    pub(crate) fn calls(&self) -> Vec<Call> {
        lock(&self.calls).clone()
    }

    fn answer(&self, method: &str, params: &serde_json::Value) -> cmux_proto::RpcResponse {
        use serde_json::json;
        lock(&self.calls).push((method.to_owned(), params.clone()));
        match method {
            "workspace.list" => {
                let workspaces = lock(&self.workspaces);
                let list: Vec<_> = workspaces
                    .iter()
                    .enumerate()
                    .map(|(index, (id, title))| {
                        let mut payload = json!({"id": id, "title": title, "index": index});
                        if let (Some(object), Some(serde_json::Value::Object(extra))) =
                            (payload.as_object_mut(), self.extras.get(id))
                        {
                            object.extend(extra.clone());
                        }
                        payload
                    })
                    .collect();
                ok_response(json!({"workspaces": list}))
            }
            "workspace.create" => {
                let mut workspaces = lock(&self.workspaces);
                let title = param(params, "title")
                    .or_else(|| param(params, "name"))
                    .map_or_else(
                        || format!("Terminal {}", workspaces.len() + 1),
                        str::to_owned,
                    );
                let id = format!("w{}", workspaces.len() + 1);
                workspaces.push((id.clone(), title));
                ok_response(json!({"workspace_id": id}))
            }
            "workspace.rename" => {
                if let (Some(id), Some(title)) =
                    (param(params, "workspace_id"), param(params, "title"))
                    && let Some(entry) = lock(&self.workspaces).iter_mut().find(|w| w.0 == id)
                {
                    entry.1 = title.to_owned();
                }
                ok_response(json!({}))
            }
            "workspace.close" => {
                if let Some(id) = param(params, "workspace_id") {
                    lock(&self.workspaces).retain(|w| w.0 != id);
                    lock(&self.surfaces).clear();
                }
                ok_response(json!({}))
            }
            "surface.list" => {
                let list: Vec<_> = lock(&self.surfaces)
                    .iter()
                    .enumerate()
                    .map(|(index, (id, title))| json!({"id": id, "title": title, "index": index}))
                    .collect();
                ok_response(json!({"surfaces": list}))
            }
            "surface.create" => {
                let mut surfaces = lock(&self.surfaces);
                let id = format!("s{}", surfaces.len() + 1);
                let title = format!("shell {}", surfaces.len() + 1);
                surfaces.push((id.clone(), title));
                ok_response(json!({"surface_id": id}))
            }
            "surface.close" => {
                if let Some(id) = param(params, "surface_id") {
                    lock(&self.surfaces).retain(|s| s.0 != id);
                }
                ok_response(json!({}))
            }
            "surface.read_text" => ok_response(json!({"text": "fresh"})),
            "host.battery" => ok_response(json!({
                "available": true,
                "percent": 88,
                "state": "charged",
                "is_charging": true,
                "power_source": "AC Power",
            })),
            _ => ok_response(json!({})),
        }
    }
}

impl crate::rpc::RpcDispatch for StubRpc {
    fn call<'a>(
        &'a self,
        method: &'a str,
        params: serde_json::Value,
    ) -> BoxFuture<'a, Result<cmux_proto::RpcResponse, crate::rpc::RpcCallError>> {
        let response = self.answer(method, &params);
        Box::pin(async move { Ok(response) })
    }
}

/// `FailingRPCDispatch`: every call fails as if the connection closed.
pub(crate) struct FailingRpc;

impl crate::rpc::RpcDispatch for FailingRpc {
    fn call<'a>(
        &'a self,
        _method: &'a str,
        _params: serde_json::Value,
    ) -> BoxFuture<'a, Result<cmux_proto::RpcResponse, crate::rpc::RpcCallError>> {
        Box::pin(async { Err(crate::rpc::RpcCallError::Closed) })
    }
}

/// `SubscribeRejectingRPCDispatch`.
pub(crate) struct SubscribeRejectingRpc {
    calls: Mutex<Vec<Call>>,
    rejected: Mutex<std::collections::HashSet<String>>,
    gated_read: Option<(String, String)>,
    pub(crate) read_gate: Gate,
}

impl SubscribeRejectingRpc {
    pub(crate) fn new(rejected: &[&str], gated_read: Option<(&str, &str)>) -> Self {
        Self {
            calls: Mutex::default(),
            rejected: Mutex::new(rejected.iter().map(|s| (*s).to_owned()).collect()),
            gated_read: gated_read.map(|(s, t)| (s.to_owned(), t.to_owned())),
            read_gate: Gate::default(),
        }
    }

    pub(crate) fn accept(&self, surface_id: &str) {
        lock(&self.rejected).remove(surface_id);
    }

    pub(crate) fn calls(&self) -> Vec<Call> {
        lock(&self.calls).clone()
    }
}

impl crate::rpc::RpcDispatch for SubscribeRejectingRpc {
    fn call<'a>(
        &'a self,
        method: &'a str,
        params: serde_json::Value,
    ) -> BoxFuture<'a, Result<cmux_proto::RpcResponse, crate::rpc::RpcCallError>> {
        use serde_json::json;
        Box::pin(async move {
            lock(&self.calls).push((method.to_owned(), params.clone()));
            let Some(surface_id) = param(&params, "surface_id") else {
                return Ok(ok_response(json!({})));
            };
            let rejected = lock(&self.rejected).contains(surface_id);
            let gated = self.gated_read.as_ref().filter(|(s, _)| s == surface_id);
            Ok(match method {
                "surface.subscribe" if rejected => {
                    error_response("surface_subscription_failed", "subscribe rejected")
                }
                "surface.read_text" => match gated {
                    Some((_, text)) => {
                        self.read_gate.hold().await;
                        ok_response(json!({"text": text}))
                    }
                    None => error_response("snapshot_unavailable", "no active subscription"),
                },
                _ => ok_response(json!({})),
            })
        })
    }
}

/// `UnsubscribeGatingRPCDispatch`.
#[derive(Default)]
pub(crate) struct UnsubscribeGatingRpc {
    calls: Mutex<Vec<Call>>,
    hold_next: std::sync::atomic::AtomicBool,
    pub(crate) gate: Gate,
}

impl UnsubscribeGatingRpc {
    pub(crate) fn hold_next_unsubscribe(&self) {
        self.hold_next
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub(crate) fn calls(&self) -> Vec<Call> {
        lock(&self.calls).clone()
    }
}

impl crate::rpc::RpcDispatch for UnsubscribeGatingRpc {
    fn call<'a>(
        &'a self,
        method: &'a str,
        params: serde_json::Value,
    ) -> BoxFuture<'a, Result<cmux_proto::RpcResponse, crate::rpc::RpcCallError>> {
        Box::pin(async move {
            lock(&self.calls).push((method.to_owned(), params));
            if method == "surface.unsubscribe"
                && self
                    .hold_next
                    .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                self.gate.hold().await;
            }
            Ok(ok_response(serde_json::json!({})))
        })
    }
}

/// `RateLimitingRPCDispatch`: the stub plus cmux's polling refusal and a hold on
/// `workspace.list`.
pub(crate) struct RateLimitingRpc {
    stub: StubRpc,
    limit_surface_list: std::sync::atomic::AtomicBool,
    hold_next: std::sync::atomic::AtomicBool,
    pub(crate) gate: Gate,
}

impl RateLimitingRpc {
    pub(crate) fn new() -> Self {
        Self {
            stub: StubRpc::new(),
            limit_surface_list: std::sync::atomic::AtomicBool::new(false),
            hold_next: std::sync::atomic::AtomicBool::new(false),
            gate: Gate::default(),
        }
    }

    pub(crate) fn set_limit_surface_list(&self, value: bool) {
        self.limit_surface_list
            .store(value, std::sync::atomic::Ordering::SeqCst);
    }

    pub(crate) fn hold_next_workspace_list(&self) {
        self.hold_next
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

impl crate::rpc::RpcDispatch for RateLimitingRpc {
    fn call<'a>(
        &'a self,
        method: &'a str,
        params: serde_json::Value,
    ) -> BoxFuture<'a, Result<cmux_proto::RpcResponse, crate::rpc::RpcCallError>> {
        use std::sync::atomic::Ordering::SeqCst;
        Box::pin(async move {
            if method == "surface.list" && self.limit_surface_list.load(SeqCst) {
                return Ok(error_response(
                    "rate_limited",
                    "Polling rate limited for this connection",
                ));
            }
            if method == "workspace.list" && self.hold_next.swap(false, SeqCst) {
                self.gate.hold().await;
            }
            self.stub.call(method, params).await
        })
    }
}
