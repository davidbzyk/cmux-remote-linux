//! Request/response matching over the WebSocket: the port of `Network/RPCClient.swift` and
//! the `requireOk`/`unwrapResult` helpers in `Stores/RPCDecoding.swift`.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmux_proto::inbound::{self, Inbound};
use cmux_proto::{PushFrame, RemoteCall, RpcRequest, RpcResponse, WireDecode};
use serde_json::Value;
use tokio::sync::oneshot;

use crate::util::{BoxFuture, lock, random_uuid_upper};

/// The default deadline for one call.
pub const DEFAULT_RPC_TIMEOUT: Duration = Duration::from_secs(10);

/// Why a call produced no usable result.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RpcCallError {
    /// The relay or cmux answered with an error object: Swift's `CmuxRemoteRPCError.rpc`.
    #[error("{code}: {message}")]
    Rpc {
        /// The error code, such as `rate_limited` or `offline`.
        code: String,
        /// The human-readable message.
        message: String,
    },
    /// A success response without a `result`: Swift's `CmuxRemoteRPCError.missingResult`.
    #[error("response {id} has no result")]
    MissingResult {
        /// The response id.
        id: String,
    },
    /// The request could not be encoded.
    #[error("request encoding failed")]
    Encoding,
    /// No response arrived in time.
    #[error("request timed out")]
    Timeout,
    /// The connection closed before the response arrived.
    #[error("connection closed")]
    Closed,
    /// The caller dropped the call.
    #[error("request cancelled")]
    Cancelled,
    /// The relay answered with an envelope this client cannot decode.
    #[error("malformed response: {reason}")]
    MalformedResponse {
        /// Why decoding failed; never contains payload text.
        reason: String,
    },
    /// The result did not match the expected shape.
    #[error("unexpected result: {0}")]
    Decode(String),
}

impl RpcCallError {
    /// A shorthand for [`RpcCallError::Rpc`].
    pub fn rpc(code: impl Into<String>, message: impl Into<String>) -> Self {
        RpcCallError::Rpc {
            code: code.into(),
            message: message.into(),
        }
    }

    /// The RPC error code, when this is an RPC error.
    pub fn rpc_code(&self) -> Option<&str> {
        match self {
            RpcCallError::Rpc { code, .. } => Some(code),
            _ => None,
        }
    }

    /// A fixed name for the kind of failure, for logs: never a message, id or payload text.
    pub fn kind(&self) -> &'static str {
        match self {
            RpcCallError::Rpc { .. } => "rpc error",
            RpcCallError::MissingResult { .. } => "missing result",
            RpcCallError::Encoding => "encoding",
            RpcCallError::Timeout => "timeout",
            RpcCallError::Closed => "closed",
            RpcCallError::Cancelled => "cancelled",
            RpcCallError::MalformedResponse { .. } => "malformed response",
            RpcCallError::Decode(_) => "unexpected result",
        }
    }
}

/// Anything that answers RPC calls: the live client, the offline stub, the demo and the
/// test fakes. Swift's `RPCDispatch`.
pub trait RpcDispatch: Send + Sync + 'static {
    /// Sends `method` with `params` and waits for the response.
    fn call<'a>(
        &'a self,
        method: &'a str,
        params: Value,
    ) -> BoxFuture<'a, Result<RpcResponse, RpcCallError>>;

    /// Starts a call now and returns the wait for its response. Swift's main actor starts
    /// each call's `Task` in order, and each reaches the RPC actor in that order; an
    /// [`RpcClient`] queues the request here, so requests go out in the order their calls
    /// started, whichever future runs first. A dispatch with no socket answers when the
    /// future runs.
    fn start(
        self: Arc<Self>,
        method: &str,
        params: Value,
    ) -> BoxFuture<'static, Result<RpcResponse, RpcCallError>> {
        let method = method.to_owned();
        Box::pin(async move { self.call(&method, params).await })
    }
}

/// Fails on an error object; Swift's `RPCResponse.requireOk()`.
///
/// # Errors
///
/// [`RpcCallError::Rpc`] when the response carries an error.
pub fn require_ok(response: RpcResponse) -> Result<RpcResponse, RpcCallError> {
    match &response.error {
        Some(error) => Err(RpcCallError::rpc(&error.code, &error.message)),
        None => Ok(response),
    }
}

/// The result value; Swift's `RPCResponse.unwrapResult()`.
///
/// # Errors
///
/// [`RpcCallError::Rpc`] for an error object, [`RpcCallError::MissingResult`] without one.
pub fn unwrap_result(response: RpcResponse) -> Result<Value, RpcCallError> {
    if let Some(error) = &response.error {
        return Err(RpcCallError::rpc(&error.code, &error.message));
    }
    response
        .result
        .ok_or(RpcCallError::MissingResult { id: response.id })
}

/// Sends a [`RemoteCall`] and decodes its typed result.
///
/// # Errors
///
/// Any [`RpcCallError`]; a result of the wrong shape is [`RpcCallError::Decode`].
pub async fn call_remote<C: RemoteCall>(
    dispatch: &dyn RpcDispatch,
    request: &C,
) -> Result<C::Output, RpcCallError> {
    let params = serde_json::to_value(request).map_err(|_| RpcCallError::Encoding)?;
    let response = dispatch.call(C::METHOD.as_str(), params).await?;
    let result = unwrap_result(response)?;
    C::Output::from_wire(result).map_err(|e| RpcCallError::Decode(e.to_string()))
}

/// The socket under an [`RpcClient`]: Swift's `RPCTransport`, implemented by the WebSocket
/// client.
pub trait RpcTransport: Send + Sync {
    /// Sends one text frame, or queues it until the socket is open.
    fn send(&self, text: String) -> BoxFuture<'_, ()>;
    /// Sends a request, tagged with its id so it can be withdrawn while still queued.
    fn send_request<'a>(&'a self, _id: &'a str, text: String) -> BoxFuture<'a, ()> {
        self.send(text)
    }
    /// Drops a request that has not gone out yet. Called whenever a call ends.
    fn withdraw(&self, _id: &str) {}
    /// Closes the socket for good.
    fn close(&self) -> BoxFuture<'_, ()>;
}

/// A push the session must route to the stores.
#[derive(Debug, Clone, PartialEq)]
pub enum Push {
    /// A decoded push frame.
    Frame(PushFrame),
    /// A `screen.*` frame that failed to decode; the surface needs a fresh full screen.
    MalformedScreen {
        /// The frame's surface, when readable.
        surface_id: Option<String>,
    },
}

type PushHandler = Arc<dyn Fn(Push) + Send + Sync>;
type Reply = oneshot::Receiver<Result<RpcResponse, RpcCallError>>;
type Pending = HashMap<String, oneshot::Sender<Result<RpcResponse, RpcCallError>>>;

/// Matches responses to calls by id and hands push frames to one handler.
pub struct RpcClient {
    transport: Arc<dyn RpcTransport>,
    pending: Mutex<Pending>,
    /// Requests whose calls have started but that the transport does not have yet, as
    /// `(id, text)` in start order.
    outgoing: Mutex<VecDeque<(String, String)>>,
    /// Held while queued requests go to the transport, so they go in queue order.
    writer: tokio::sync::Mutex<()>,
    push_handler: Mutex<Option<PushHandler>>,
    timeout: Duration,
    closed: AtomicBool,
}

impl fmt::Debug for RpcClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RpcClient")
            .field("pending", &lock(&self.pending).len())
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

/// Removes the pending entry when a call ends for any reason, including being dropped, and
/// withdraws the request if it has not gone out yet: from the client's queue, or from the
/// transport's queue behind a closed socket.
struct PendingGuard<C: Deref<Target = RpcClient>> {
    client: C,
    id: String,
}

impl<C: Deref<Target = RpcClient>> Drop for PendingGuard<C> {
    fn drop(&mut self) {
        lock(&self.client.pending).remove(&self.id);
        lock(&self.client.outgoing).retain(|(id, _)| *id != self.id);
        self.client.transport.withdraw(&self.id);
    }
}

impl RpcClient {
    /// A client over `transport` with the default 10 s deadline.
    pub fn new(transport: Arc<dyn RpcTransport>) -> Self {
        Self::with_timeout(transport, DEFAULT_RPC_TIMEOUT)
    }

    /// A client with a custom deadline.
    pub fn with_timeout(transport: Arc<dyn RpcTransport>, timeout: Duration) -> Self {
        Self {
            transport,
            pending: Mutex::new(HashMap::new()),
            outgoing: Mutex::new(VecDeque::new()),
            writer: tokio::sync::Mutex::new(()),
            push_handler: Mutex::new(None),
            timeout,
            closed: AtomicBool::new(false),
        }
    }

    /// Sets the push handler.
    pub fn on_push(&self, handler: impl Fn(Push) + Send + Sync + 'static) {
        *lock(&self.push_handler) = Some(Arc::new(handler));
    }

    /// The number of calls waiting for a response.
    pub fn pending_count(&self) -> usize {
        lock(&self.pending).len()
    }

    /// Routes one inbound text message.
    pub(crate) fn handle_incoming(&self, text: &str) {
        match inbound::decode(text) {
            Inbound::Response(response) => {
                if let Some(sender) = lock(&self.pending).remove(&response.id) {
                    let _ = sender.send(Ok(response));
                }
            }
            Inbound::MalformedResponse { id, reason } => {
                self.fail_pending(&id, RpcCallError::MalformedResponse { reason });
            }
            Inbound::Push(frame) => self.dispatch_push(Push::Frame(frame)),
            Inbound::MalformedScreen { surface_id, .. } => {
                self.dispatch_push(Push::MalformedScreen { surface_id });
            }
            Inbound::Unknown { .. } | Inbound::Invalid => {}
        }
    }

    fn dispatch_push(&self, push: Push) {
        let handler = lock(&self.push_handler).clone();
        if let Some(handler) = handler {
            handler(push);
        }
    }

    /// Fails one pending call.
    pub(crate) fn fail_pending(&self, id: &str, error: RpcCallError) {
        if let Some(sender) = lock(&self.pending).remove(id) {
            let _ = sender.send(Err(error));
        }
    }

    /// Fails every pending call.
    pub fn fail_all_pending(&self, error: &RpcCallError) {
        let drained: Vec<_> = lock(&self.pending).drain().collect();
        for (_, sender) in drained {
            let _ = sender.send(Err(error.clone()));
        }
    }

    /// Sends a raw text frame, used for the hello.
    pub(crate) async fn send_raw(&self, text: String) {
        self.transport.send(text).await;
    }

    /// Fails pending calls with [`RpcCallError::Closed`] and closes the transport. Later calls
    /// fail with [`RpcCallError::Closed`] at once instead of waiting out the deadline (Linux
    /// addition).
    pub async fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        lock(&self.outgoing).clear();
        self.fail_all_pending(&RpcCallError::Closed);
        self.transport.close().await;
    }

    /// Whether [`close`](Self::close) has run.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Registers a call and queues its request, without waiting for anything.
    fn begin(&self, method: &str, params: Value) -> Result<(String, Reply), RpcCallError> {
        if self.is_closed() {
            return Err(RpcCallError::Closed);
        }
        let id = random_uuid_upper();
        let request = RpcRequest::new(id.clone(), method, params);
        let text = serde_json::to_string(&request).map_err(|_| RpcCallError::Encoding)?;
        let (sender, reply) = oneshot::channel();
        lock(&self.pending).insert(id.clone(), sender);
        lock(&self.outgoing).push_back((id.clone(), text));
        Ok((id, reply))
    }

    /// Hands the queued requests to the transport, oldest first, then waits for `reply`,
    /// all within the deadline.
    async fn finish(&self, reply: Reply) -> Result<RpcResponse, RpcCallError> {
        let exchange = async {
            self.flush().await;
            reply.await.unwrap_or(Err(RpcCallError::Closed))
        };
        tokio::time::timeout(self.timeout, exchange)
            .await
            .unwrap_or(Err(RpcCallError::Timeout))
    }

    /// Sends every queued request, in order. Whichever call gets the writer first sends the
    /// requests queued before its own too.
    async fn flush(&self) {
        let _writer = self.writer.lock().await;
        loop {
            let next = lock(&self.outgoing).pop_front();
            let Some((id, text)) = next else { return };
            self.transport.send_request(&id, text).await;
        }
    }

    async fn call_inner(&self, method: &str, params: Value) -> Result<RpcResponse, RpcCallError> {
        let (id, reply) = self.begin(method, params)?;
        let _guard = PendingGuard { client: self, id };
        self.finish(reply).await
    }
}

impl RpcDispatch for RpcClient {
    fn call<'a>(
        &'a self,
        method: &'a str,
        params: Value,
    ) -> BoxFuture<'a, Result<RpcResponse, RpcCallError>> {
        Box::pin(self.call_inner(method, params))
    }

    fn start(
        self: Arc<Self>,
        method: &str,
        params: Value,
    ) -> BoxFuture<'static, Result<RpcResponse, RpcCallError>> {
        match self.begin(method, params) {
            Ok((id, reply)) => {
                let guard = PendingGuard { client: self, id };
                Box::pin(async move { guard.client.finish(reply).await })
            }
            Err(error) => Box::pin(async move { Err(error) }),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;
    use tokio::sync::mpsc;

    /// `RecordingRPCTransport`: every sent frame lands on a channel.
    pub(crate) struct RecordingTransport {
        tx: mpsc::UnboundedSender<String>,
        pub(crate) closed: Mutex<bool>,
    }

    impl RecordingTransport {
        pub(crate) fn new() -> (Arc<Self>, mpsc::UnboundedReceiver<String>) {
            let (tx, rx) = mpsc::unbounded_channel();
            (
                Arc::new(Self {
                    tx,
                    closed: Mutex::new(false),
                }),
                rx,
            )
        }
    }

    impl RpcTransport for RecordingTransport {
        fn send(&self, text: String) -> BoxFuture<'_, ()> {
            let _ = self.tx.send(text);
            Box::pin(async {})
        }

        fn close(&self) -> BoxFuture<'_, ()> {
            *lock(&self.closed) = true;
            Box::pin(async {})
        }
    }

    fn request_of(text: &str) -> RpcRequest {
        serde_json::from_str(text).unwrap()
    }

    #[tokio::test]
    async fn call_returns_on_matching_id() {
        let (transport, mut sent) = RecordingTransport::new();
        let rpc = Arc::new(RpcClient::new(transport));
        let call = tokio::spawn({
            let rpc = rpc.clone();
            async move { rpc.call("workspace.list", json!({})).await }
        });
        let request = request_of(&sent.recv().await.unwrap());
        assert_eq!(request.method, "workspace.list");
        rpc.handle_incoming(&format!(
            r#"{{"id":"{}","result":{{"workspaces":[]}}}}"#,
            request.id
        ));
        let response = call.await.unwrap().unwrap();
        assert!(response.is_ok());
        assert_eq!(rpc.pending_count(), 0);
    }

    /// Swift's main actor starts each call's `Task` in order, and each reaches the RPC actor
    /// in that order. Here `start` queues the request at once, so the requests go out in the
    /// order the calls started, whichever future runs first.
    #[tokio::test]
    async fn started_calls_go_out_in_start_order_whichever_runs_first() {
        let (transport, mut sent) = RecordingTransport::new();
        let rpc = Arc::new(RpcClient::new(transport));
        let first = rpc.clone().start("surface.focus", json!({}));
        let second = rpc.clone().start("surface.send_key", json!({}));
        let second = tokio::spawn(second);
        let methods = [
            request_of(&sent.recv().await.unwrap()).method,
            request_of(&sent.recv().await.unwrap()).method,
        ];
        assert_eq!(methods, ["surface.focus", "surface.send_key"]);
        assert_eq!(rpc.pending_count(), 2);
        drop(first);
        second.abort();
        let _ = second.await;
        assert_eq!(rpc.pending_count(), 0);
    }

    /// A started call that ends before its request went out never sends it.
    #[tokio::test]
    async fn a_started_call_dropped_before_it_went_out_is_withdrawn() {
        let (transport, mut sent) = RecordingTransport::new();
        let rpc = Arc::new(RpcClient::new(transport));
        let dropped = rpc.clone().start("surface.focus", json!({}));
        let kept = rpc.clone().start("surface.send_key", json!({}));
        drop(dropped);
        assert_eq!(rpc.pending_count(), 1);
        let kept = tokio::spawn(kept);
        let request = request_of(&sent.recv().await.unwrap());
        assert_eq!(request.method, "surface.send_key");
        rpc.handle_incoming(&format!(r#"{{"id":"{}","ok":true}}"#, request.id));
        assert!(kept.await.unwrap().unwrap().is_ok());
        assert!(sent.try_recv().is_err());
    }

    #[tokio::test]
    async fn starting_a_call_after_close_fails_at_once() {
        let (transport, _sent) = RecordingTransport::new();
        let rpc = Arc::new(RpcClient::new(transport));
        rpc.close().await;
        let call = rpc.clone().start("workspace.list", json!({}));
        assert_eq!(rpc.pending_count(), 0);
        assert_eq!(call.await, Err(RpcCallError::Closed));
    }

    #[tokio::test]
    async fn push_frame_dispatched_to_handler() {
        let (transport, _sent) = RecordingTransport::new();
        let rpc = RpcClient::new(transport);
        let pushes = Arc::new(Mutex::new(Vec::new()));
        rpc.on_push({
            let pushes = pushes.clone();
            move |push| lock(&pushes).push(push)
        });
        rpc.handle_incoming(r#"{"type":"event","category":"system","name":"x","payload":{}}"#);
        assert_eq!(lock(&pushes).len(), 1);
    }

    #[tokio::test]
    async fn malformed_screen_frames_reach_the_handler_with_their_surface() {
        let (transport, _sent) = RecordingTransport::new();
        let rpc = RpcClient::new(transport);
        let pushes = Arc::new(Mutex::new(Vec::new()));
        rpc.on_push({
            let pushes = pushes.clone();
            move |push| lock(&pushes).push(push)
        });
        rpc.handle_incoming(
            r#"{"type":"screen.diff","surface_id":"s1","rev":1,"ops":[{"op":"?"}]}"#,
        );
        assert_eq!(
            *lock(&pushes),
            vec![Push::MalformedScreen {
                surface_id: Some("s1".into())
            }]
        );
    }

    #[tokio::test]
    async fn call_times_out_without_response() {
        let (transport, _sent) = RecordingTransport::new();
        let rpc = RpcClient::with_timeout(transport, Duration::from_millis(1));
        let result = rpc.call("workspace.list", json!({})).await;
        assert_eq!(result, Err(RpcCallError::Timeout));
        assert_eq!(rpc.pending_count(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn the_default_deadline_is_ten_seconds_and_a_late_response_is_ignored() {
        assert_eq!(DEFAULT_RPC_TIMEOUT, Duration::from_secs(10));
        let (transport, mut sent) = RecordingTransport::new();
        let rpc = Arc::new(RpcClient::new(transport));
        let started = tokio::time::Instant::now();
        let call = tokio::spawn({
            let rpc = rpc.clone();
            async move { rpc.call("workspace.list", json!({})).await }
        });
        let request = request_of(&sent.recv().await.unwrap());

        assert_eq!(call.await.unwrap(), Err(RpcCallError::Timeout));
        let waited = started.elapsed();
        assert!(
            waited >= Duration::from_secs(10) && waited < Duration::from_secs(11),
            "{waited:?}"
        );
        rpc.handle_incoming(&format!(r#"{{"id":"{}","result":{{}}}}"#, request.id));
        assert_eq!(
            rpc.pending_count(),
            0,
            "the late response finds nothing to answer"
        );
    }

    #[test]
    fn error_kinds_carry_no_message_text() {
        assert_eq!(
            RpcCallError::rpc("not_found", "no /secret").kind(),
            "rpc error"
        );
        assert_eq!(RpcCallError::Timeout.kind(), "timeout");
        assert_eq!(
            RpcCallError::Decode("secret".into()).kind(),
            "unexpected result"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn calls_after_close_fail_at_once() {
        let (transport, _sent) = RecordingTransport::new();
        let rpc = RpcClient::new(transport);
        rpc.close().await;
        let started = tokio::time::Instant::now();
        assert_eq!(
            rpc.call("workspace.list", json!({})).await,
            Err(RpcCallError::Closed)
        );
        assert_eq!(started.elapsed(), Duration::ZERO);
        assert!(rpc.is_closed());
    }

    #[tokio::test]
    async fn malformed_response_fails_its_call_at_once() {
        let (transport, mut sent) = RecordingTransport::new();
        let rpc = Arc::new(RpcClient::new(transport));
        let call = tokio::spawn({
            let rpc = rpc.clone();
            async move { rpc.call("workspace.list", json!({})).await }
        });
        let request = request_of(&sent.recv().await.unwrap());
        rpc.handle_incoming(&format!(
            r#"{{"id":"{}","error":{{"message":"no code"}}}}"#,
            request.id
        ));
        assert!(matches!(
            call.await.unwrap(),
            Err(RpcCallError::MalformedResponse { .. })
        ));
    }

    async fn assert_cancelled_call_removes_pending_and_ignores_late_response(method: &str) {
        let (transport, mut sent) = RecordingTransport::new();
        let rpc = Arc::new(RpcClient::new(transport));
        let cancelled = tokio::spawn({
            let rpc = rpc.clone();
            let method = method.to_owned();
            async move { rpc.call(&method, json!({})).await }
        });
        let cancelled_request = request_of(&sent.recv().await.unwrap());
        cancelled.abort();
        assert!(cancelled.await.unwrap_err().is_cancelled());
        assert_eq!(rpc.pending_count(), 0);

        let live = tokio::spawn({
            let rpc = rpc.clone();
            async move { rpc.call("host.capabilities", json!({})).await }
        });
        let live_request = request_of(&sent.recv().await.unwrap());
        rpc.handle_incoming(&format!(
            r#"{{"id":"{}","result":{{"ignored":true}}}}"#,
            cancelled_request.id
        ));
        rpc.handle_incoming(&format!(
            r#"{{"id":"{}","result":{{"capabilities":[]}}}}"#,
            live_request.id
        ));
        assert_eq!(live.await.unwrap().unwrap().id, live_request.id);
    }

    #[tokio::test]
    async fn cancelled_upload_chunk_call_removes_pending_and_ignores_late_response() {
        assert_cancelled_call_removes_pending_and_ignores_late_response("file.upload.chunk").await;
    }

    #[tokio::test]
    async fn cancelled_artifact_fetch_call_removes_pending_and_ignores_late_response() {
        assert_cancelled_call_removes_pending_and_ignores_late_response("terminal.artifact.fetch")
            .await;
    }

    #[tokio::test]
    async fn close_fails_pending_calls_as_closed() {
        let (transport, mut sent) = RecordingTransport::new();
        let rpc = Arc::new(RpcClient::new(transport.clone()));
        let call = tokio::spawn({
            let rpc = rpc.clone();
            async move { rpc.call("workspace.list", json!({})).await }
        });
        sent.recv().await.unwrap();
        rpc.close().await;
        let error = call.await.unwrap().unwrap_err();
        assert_eq!(error, RpcCallError::Closed);
        assert!(error.to_string().contains("closed"));
        assert!(*lock(&transport.closed));
    }

    #[tokio::test]
    async fn typed_remote_calls_decode_their_result() {
        struct Answer;
        impl RpcDispatch for Answer {
            fn call<'a>(
                &'a self,
                method: &'a str,
                _params: Value,
            ) -> BoxFuture<'a, Result<RpcResponse, RpcCallError>> {
                assert_eq!(method, "host.capabilities");
                Box::pin(async {
                    Ok(RpcResponse {
                        id: "1".into(),
                        ok: Some(true),
                        result: Some(json!({"capabilities": ["file.upload.v2"]})),
                        error: None,
                    })
                })
            }
        }
        let result = call_remote(&Answer, &cmux_proto::remote::HostCapabilitiesRequest {})
            .await
            .unwrap();
        assert!(result.supports_chunk_upload_v2());
    }

    #[test]
    fn require_ok_and_unwrap_result_follow_swift() {
        let error = RpcResponse {
            id: "1".into(),
            ok: Some(false),
            result: None,
            error: Some(cmux_proto::RpcError {
                code: "rate_limited".into(),
                message: "slow down".into(),
                data: None,
            }),
        };
        assert_eq!(
            require_ok(error.clone()).unwrap_err(),
            RpcCallError::rpc("rate_limited", "slow down")
        );
        assert_eq!(
            unwrap_result(error).unwrap_err().rpc_code(),
            Some("rate_limited")
        );
        let empty = RpcResponse {
            id: "2".into(),
            ok: Some(true),
            result: None,
            error: None,
        };
        assert!(require_ok(empty.clone()).is_ok());
        assert_eq!(
            unwrap_result(empty).unwrap_err(),
            RpcCallError::MissingResult { id: "2".into() }
        );
    }
}
