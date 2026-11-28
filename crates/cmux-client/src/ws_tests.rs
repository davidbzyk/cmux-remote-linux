//! Ports of `WSClientTests` and `WSClientPreflightTests`, with the fake connection, factory,
//! receive probe and gates from the Swift test target.

use std::sync::atomic::AtomicUsize;

use tokio::sync::Semaphore;

use super::*;
use crate::rpc::RpcDispatch as _;
use crate::test_support::{SleepGate, eventually};

/// `WSClientReceiveProbe`: counts receives in flight.
#[derive(Default)]
pub(crate) struct ReceiveProbe {
    counts: Mutex<(i64, i64)>,
    activity: Mutex<Option<mpsc::UnboundedSender<i64>>>,
}

impl ReceiveProbe {
    fn started(&self) {
        let active = {
            let mut counts = lock(&self.counts);
            counts.0 += 1;
            counts.1 = counts.1.max(counts.0);
            counts.0
        };
        if let Some(tx) = lock(&self.activity).as_ref() {
            let _ = tx.send(active);
        }
    }

    fn ended(&self) {
        let active = {
            let mut counts = lock(&self.counts);
            counts.0 -= 1;
            counts.0
        };
        if let Some(tx) = lock(&self.activity).as_ref() {
            let _ = tx.send(active);
        }
    }

    pub(crate) fn activities(&self) -> mpsc::UnboundedReceiver<i64> {
        let (tx, rx) = mpsc::unbounded_channel();
        *lock(&self.activity) = Some(tx);
        rx
    }

    pub(crate) fn maximum(&self) -> i64 {
        lock(&self.counts).1
    }
}

/// `FakeWSClientConnection`, plus an inbound queue so session tests can play the relay.
pub(crate) struct FakeConnection {
    on_open: OpenCallback,
    on_close: CloseCallback,
    probe: Arc<ReceiveProbe>,
    cancel: CancelToken,
    resume_count: AtomicUsize,
    send_errors_remaining: AtomicUsize,
    fail_text: Mutex<Option<String>>,
    blocked: Mutex<Option<(String, Arc<Semaphore>)>>,
    sent: Mutex<Vec<String>>,
    sent_tx: Mutex<Option<mpsc::UnboundedSender<String>>>,
    incoming_tx: mpsc::UnboundedSender<Result<String, WsError>>,
    incoming_rx: tokio::sync::Mutex<mpsc::UnboundedReceiver<Result<String, WsError>>>,
}

impl FakeConnection {
    pub(crate) async fn emit_open(&self) {
        (self.on_open)().await;
    }

    pub(crate) async fn emit_close(&self, code: i32) {
        (self.on_close)(code).await;
    }

    pub(crate) fn fail_next_send(&self) {
        self.send_errors_remaining.fetch_add(1, Ordering::SeqCst);
    }

    /// Fails the first send of `text`.
    pub(crate) fn fail_when_sending(&self, text: &str) {
        *lock(&self.fail_text) = Some(text.to_owned());
    }

    /// Holds the first send of a text containing `needle` until the returned gate gets a
    /// permit, then fails it, like a write stuck on a full socket that later breaks.
    pub(crate) fn block_then_fail(&self, needle: &str) -> Arc<Semaphore> {
        let gate = Arc::new(Semaphore::new(0));
        *lock(&self.blocked) = Some((needle.to_owned(), gate.clone()));
        gate
    }

    /// Ends the receive with the error the real connection gives when its stream stops
    /// without a close frame or a transport error.
    pub(crate) fn drop_peer(&self) {
        let _ = self.incoming_tx.send(Err(WsError::Closed(CLOSE_ABNORMAL)));
    }

    pub(crate) fn resume_count(&self) -> usize {
        self.resume_count.load(Ordering::SeqCst)
    }

    pub(crate) fn sent(&self) -> Vec<String> {
        lock(&self.sent).clone()
    }

    /// A channel that sees every later successful send.
    pub(crate) fn sends(&self) -> mpsc::UnboundedReceiver<String> {
        let (tx, rx) = mpsc::unbounded_channel();
        for text in lock(&self.sent).iter() {
            let _ = tx.send(text.clone());
        }
        *lock(&self.sent_tx) = Some(tx);
        rx
    }

    /// Queues an inbound text frame.
    pub(crate) fn deliver(&self, text: impl Into<String>) {
        let _ = self.incoming_tx.send(Ok(text.into()));
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }
}

impl WsConnection for FakeConnection {
    fn resume(&self) -> BoxFuture<'_, ()> {
        self.resume_count.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {})
    }

    fn send(&self, text: String) -> BoxFuture<'_, Result<(), WsError>> {
        let gate = {
            let mut blocked = lock(&self.blocked);
            match blocked.as_ref() {
                Some((needle, _)) if text.contains(needle.as_str()) => blocked.take(),
                _ => None,
            }
        };
        if let Some((_, gate)) = gate {
            return Box::pin(async move {
                let _permit = gate.acquire().await;
                Err(WsError::Cancelled)
            });
        }
        let fail_text = {
            let mut target = lock(&self.fail_text);
            let hit = target.as_deref() == Some(text.as_str());
            if hit {
                *target = None;
            }
            hit
        };
        let fail = self.cancel.is_cancelled()
            || fail_text
            || self
                .send_errors_remaining
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok();
        let result = if fail {
            Err(WsError::Cancelled)
        } else {
            lock(&self.sent).push(text.clone());
            if let Some(tx) = lock(&self.sent_tx).as_ref() {
                let _ = tx.send(text);
            }
            Ok(())
        };
        Box::pin(async move { result })
    }

    fn receive_text(&self) -> BoxFuture<'_, Result<Option<String>, WsError>> {
        Box::pin(async move {
            if self.cancel.is_cancelled() {
                return Err(WsError::Cancelled);
            }
            self.probe.started();
            if self.cancel.is_cancelled() {
                self.probe.ended();
                return Err(WsError::Cancelled);
            }
            let mut incoming = self.incoming_rx.lock().await;
            let result = tokio::select! {
                text = incoming.recv() => match text {
                    Some(Ok(text)) => Ok(Some(text)),
                    Some(Err(error)) => Err(error),
                    None => Err(WsError::Closed(1000)),
                },
                () = self.cancel.cancelled() => Err(WsError::Cancelled),
            };
            self.probe.ended();
            result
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

/// `FakeWSClientConnectionFactory`.
#[derive(Default)]
pub(crate) struct FakeFactory {
    probe: Arc<ReceiveProbe>,
    connections: Mutex<Vec<Arc<FakeConnection>>>,
    headers: Mutex<Vec<Vec<(String, String)>>>,
    protocols: Mutex<Vec<Vec<String>>>,
    creations: Mutex<Option<mpsc::UnboundedSender<usize>>>,
}

impl FakeFactory {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub(crate) fn creations(&self) -> mpsc::UnboundedReceiver<usize> {
        let (tx, rx) = mpsc::unbounded_channel();
        *lock(&self.creations) = Some(tx);
        rx
    }

    pub(crate) fn connection(&self, index: usize) -> Arc<FakeConnection> {
        lock(&self.connections)[index].clone()
    }

    pub(crate) fn connection_count(&self) -> usize {
        lock(&self.connections).len()
    }

    pub(crate) fn headers(&self, index: usize) -> Vec<(String, String)> {
        lock(&self.headers)[index].clone()
    }

    pub(crate) fn protocols(&self, index: usize) -> Vec<String> {
        lock(&self.protocols)[index].clone()
    }

    pub(crate) fn probe(&self) -> &ReceiveProbe {
        &self.probe
    }
}

impl WsConnectionFactory for FakeFactory {
    fn make_connection(
        &self,
        _url: &str,
        headers: &[(String, String)],
        protocols: &[String],
        on_open: OpenCallback,
        on_close: CloseCallback,
    ) -> BoxFuture<'_, Arc<dyn WsConnection>> {
        let (incoming_tx, incoming_rx) = mpsc::unbounded_channel();
        let connection = Arc::new(FakeConnection {
            on_open,
            on_close,
            probe: self.probe.clone(),
            cancel: CancelToken::new(),
            resume_count: AtomicUsize::new(0),
            send_errors_remaining: AtomicUsize::new(0),
            fail_text: Mutex::new(None),
            blocked: Mutex::new(None),
            sent: Mutex::new(Vec::new()),
            sent_tx: Mutex::new(None),
            incoming_tx,
            incoming_rx: tokio::sync::Mutex::new(incoming_rx),
        });
        let index = {
            let mut connections = lock(&self.connections);
            connections.push(connection.clone());
            connections.len() - 1
        };
        lock(&self.headers).push(headers.to_vec());
        lock(&self.protocols).push(protocols.to_vec());
        if let Some(tx) = lock(&self.creations).as_ref() {
            let _ = tx.send(index);
        }
        Box::pin(async move { connection as Arc<dyn WsConnection> })
    }
}

/// `WSClientOpenHookGate`.
#[derive(Clone, Default)]
struct OpenHookGate {
    starts: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}

impl OpenHookGate {
    async fn wait(&self) {
        let released = self.release.notified();
        tokio::pin!(released);
        released.as_mut().enable();
        self.starts.notify_one();
        released.await;
    }
}

pub(crate) fn test_headers() -> Vec<(String, String)> {
    vec![
        ("Authorization".into(), "Bearer test-token".into()),
        ("Sec-WebSocket-Protocol".into(), "cmuxremote.v1".into()),
    ]
}

fn make_client(factory: &Arc<FakeFactory>, gate: Option<&SleepGate>) -> WsClient {
    make_client_with_preflight(factory, gate, Arc::new(|| Box::pin(async { Ok(()) })))
}

fn make_client_with_preflight(
    factory: &Arc<FakeFactory>,
    gate: Option<&SleepGate>,
    preflight: PreflightFn,
) -> WsClient {
    let delay: SleepFn = match gate {
        Some(gate) => gate.sleep_fn(),
        None => Arc::new(|_| Box::pin(async {})),
    };
    WsClient::new(
        "ws://relay.example/v1/ws",
        test_headers(),
        factory.clone(),
        delay,
        preflight,
    )
}

fn recorder() -> (Arc<Mutex<Vec<i32>>>, impl Fn(i32) + Send + Sync + 'static) {
    let codes = Arc::new(Mutex::new(Vec::new()));
    let sink = codes.clone();
    (codes, move |code| lock(&sink).push(code))
}

fn counting_hook(
    count: &Arc<AtomicUsize>,
    then_send: Option<(WsClient, &'static str)>,
) -> OpenHook {
    let count = count.clone();
    Arc::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
        let then_send = then_send.clone();
        Box::pin(async move {
            if let Some((client, text)) = then_send {
                client.send(text.into()).await;
            }
        })
    })
}

/// Lets every runnable task finish. Under paused time the clock only advances once the
/// runtime is idle, so this returns after all spawned work has settled.
async fn settle() {
    tokio::time::sleep(Duration::from_secs(1)).await;
}

async fn recv<T>(rx: &mut mpsc::UnboundedReceiver<T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("timed out")
        .expect("channel closed")
}

#[tokio::test]
async fn resume_does_not_publish_open_or_send_hello_before_delegate_open() {
    let factory = FakeFactory::new();
    let client = make_client(&factory, None);
    let opens = Arc::new(AtomicUsize::new(0));
    client.set_on_open(counting_hook(&opens, Some((client.clone(), "hello"))));

    client.connect().await;
    let connection = factory.connection(0);
    tokio::task::yield_now().await;

    assert_eq!(connection.resume_count(), 1);
    assert_eq!(
        opens.load(Ordering::SeqCst),
        0,
        "resume must not publish open"
    );
    assert!(
        connection.sent().is_empty(),
        "hello must wait for the delegate open"
    );
    assert!(
        factory
            .headers(0)
            .contains(&("Authorization".into(), "Bearer test-token".into()))
    );
    assert_eq!(factory.protocols(0), vec!["cmuxremote.v1".to_owned()]);
    client.close().await;
}

#[tokio::test]
async fn direct_send_before_delegate_open_does_not_reach_transport() {
    let factory = FakeFactory::new();
    let client = make_client(&factory, None);
    client.connect().await;
    let connection = factory.connection(0);
    client.send("workspace.list".into()).await;
    assert!(
        connection.sent().is_empty(),
        "pre-open RPC must remain queued"
    );
    client.close().await;
}

#[tokio::test]
async fn queued_messages_preserve_fifo_order_and_duplicates() {
    let factory = FakeFactory::new();
    let client = make_client(&factory, None);
    client.connect().await;
    let connection = factory.connection(0);
    client.send("workspace.list".into()).await;
    client.send("workspace.list".into()).await;
    client.send("host.status".into()).await;
    assert!(connection.sent().is_empty());

    connection.emit_open().await;
    assert_eq!(
        connection.sent(),
        ["workspace.list", "workspace.list", "host.status"]
    );
    client.close().await;
}

#[tokio::test]
async fn async_open_hook_completes_before_queued_rpc_flush() {
    let factory = FakeFactory::new();
    let gate = OpenHookGate::default();
    let client = make_client(&factory, None);
    client.set_on_open({
        let client = client.clone();
        let gate = gate.clone();
        Arc::new(move || {
            let client = client.clone();
            let gate = gate.clone();
            Box::pin(async move {
                client.send("hello".into()).await;
                gate.wait().await;
            })
        })
    });
    client.connect().await;
    let connection = factory.connection(0);
    client.send("workspace.list".into()).await;

    let started = gate.starts.notified();
    let open_task = tokio::spawn({
        let connection = connection.clone();
        async move { connection.emit_open().await }
    });
    started.await;
    assert_eq!(connection.sent(), ["hello"]);

    gate.release.notify_one();
    open_task.await.unwrap();
    assert_eq!(connection.sent(), ["hello", "workspace.list"]);
    client.close().await;
}

#[tokio::test]
async fn replacement_during_async_open_hook_cannot_flush_old_queue() {
    let factory = FakeFactory::new();
    let gate = OpenHookGate::default();
    let client = make_client(&factory, None);
    client.set_on_open({
        let gate = gate.clone();
        Arc::new(move || {
            let gate = gate.clone();
            Box::pin(async move { gate.wait().await })
        })
    });
    client.connect().await;
    let stale = factory.connection(0);
    client.send("old-generation".into()).await;

    let started = gate.starts.notified();
    let stale_open = tokio::spawn({
        let stale = stale.clone();
        async move { stale.emit_open().await }
    });
    started.await;
    client.connect().await;
    let current = factory.connection(1);
    gate.release.notify_one();
    stale_open.await.unwrap();

    assert!(stale.sent().is_empty());
    assert!(current.sent().is_empty());
    client.close().await;
}

#[tokio::test]
async fn current_delegate_open_publishes_exactly_once_and_makes_hello_eligible() {
    let factory = FakeFactory::new();
    let client = make_client(&factory, None);
    let opens = Arc::new(AtomicUsize::new(0));
    client.set_on_open(counting_hook(&opens, Some((client.clone(), "hello"))));
    client.connect().await;
    let connection = factory.connection(0);

    connection.emit_open().await;
    connection.emit_open().await;

    assert_eq!(opens.load(Ordering::SeqCst), 1);
    assert_eq!(connection.sent(), ["hello"]);
    client.close().await;
}

#[tokio::test]
async fn public_replacement_drops_old_queue_and_stale_open_cannot_flush() {
    let factory = FakeFactory::new();
    let client = make_client(&factory, None);
    client.connect().await;
    let stale = factory.connection(0);
    client.send("old-generation".into()).await;
    client.connect().await;
    let current = factory.connection(1);
    client.send("current-generation".into()).await;

    stale.emit_open().await;
    assert!(stale.sent().is_empty());
    assert!(current.sent().is_empty());

    current.emit_open().await;
    assert_eq!(current.sent(), ["current-generation"]);
    client.close().await;
}

#[tokio::test]
async fn stale_generation_open_and_close_do_not_affect_replacement_connection() {
    let factory = FakeFactory::new();
    let client = make_client(&factory, None);
    let opens = Arc::new(AtomicUsize::new(0));
    client.set_on_open(counting_hook(&opens, None));
    let (codes, on_close) = recorder();
    client.set_on_close(on_close);

    client.connect().await;
    let stale = factory.connection(0);
    client.connect().await;
    let current = factory.connection(1);

    stale.emit_open().await;
    stale.emit_close(1006).await;
    current.emit_open().await;

    assert_eq!(opens.load(Ordering::SeqCst), 1);
    assert!(lock(&codes).is_empty());
    assert_eq!(factory.connection_count(), 2);
    client.close().await;
}

#[tokio::test]
async fn close_before_delegate_open_drops_queue_and_ignores_late_callbacks() {
    let factory = FakeFactory::new();
    let client = make_client(&factory, None);
    let opens = Arc::new(AtomicUsize::new(0));
    client.set_on_open(counting_hook(&opens, None));
    let (codes, on_close) = recorder();
    client.set_on_close(on_close);

    client.connect().await;
    let stale = factory.connection(0);
    client.send("must-drop".into()).await;
    client.close().await;
    stale.emit_open().await;
    stale.emit_close(1006).await;

    client.connect().await;
    let current = factory.connection(1);
    current.emit_open().await;

    assert_eq!(opens.load(Ordering::SeqCst), 1);
    assert!(lock(&codes).is_empty());
    assert!(stale.sent().is_empty());
    assert!(current.sent().is_empty());
    client.close().await;
}

#[tokio::test]
async fn reconnect_before_open_preserves_queue_without_duplicates() {
    let factory = FakeFactory::new();
    let gate = SleepGate::new();
    let client = make_client(&factory, Some(&gate));
    let mut creations = factory.creations();

    client.connect().await;
    assert_eq!(recv(&mut creations).await, 0);
    let first = factory.connection(0);
    client.send("workspace.list".into()).await;
    client.send("workspace.list".into()).await;
    first.emit_close(1006).await;
    assert_eq!(gate.next_wait().await, Duration::from_secs(1));

    gate.release();
    assert_eq!(recv(&mut creations).await, 1);
    let second = factory.connection(1);
    second.emit_open().await;
    second.emit_open().await;

    assert!(first.sent().is_empty());
    assert_eq!(second.sent(), ["workspace.list", "workspace.list"]);
    client.close().await;
}

#[tokio::test]
async fn replacement_joins_old_receive_loop_before_starting_new_loop() {
    let factory = FakeFactory::new();
    let mut activities = factory.probe().activities();
    let client = make_client(&factory, None);

    client.connect().await;
    assert_eq!(recv(&mut activities).await, 1);
    client.connect().await;
    assert_eq!(recv(&mut activities).await, 0);
    assert_eq!(recv(&mut activities).await, 1);
    assert_eq!(factory.probe().maximum(), 1);

    client.close().await;
    assert_eq!(recv(&mut activities).await, 0);
}

#[tokio::test]
async fn send_failure_and_transport_close_notify_once_and_reconnect_once() {
    let factory = FakeFactory::new();
    let gate = SleepGate::new();
    let client = make_client(&factory, Some(&gate));
    let (codes, on_close) = recorder();
    client.set_on_close(on_close);
    let mut creations = factory.creations();

    client.connect().await;
    assert_eq!(recv(&mut creations).await, 0);
    let connection = factory.connection(0);
    connection.emit_open().await;
    connection.fail_next_send();
    client.send("workspace.list".into()).await;
    connection.emit_close(1006).await;
    connection.emit_close(1006).await;
    assert_eq!(gate.next_wait().await, Duration::from_secs(1));
    assert_eq!(*lock(&codes), vec![CLOSE_SEND_FAILED]);

    gate.release();
    assert_eq!(recv(&mut creations).await, 1);
    assert_eq!(factory.connection_count(), 2);
    client.close().await;
}

#[tokio::test(start_paused = true)]
async fn current_close_triggers_exactly_one_reconnect_after_gate_release() {
    let factory = FakeFactory::new();
    let gate = SleepGate::new();
    let client = make_client(&factory, Some(&gate));
    let (codes, on_close) = recorder();
    client.set_on_close(on_close);
    let mut creations = factory.creations();

    client.connect().await;
    assert_eq!(recv(&mut creations).await, 0);
    let connection = factory.connection(0);
    connection.emit_close(1006).await;
    connection.emit_close(1006).await;

    assert_eq!(gate.next_wait().await, Duration::from_secs(1));
    assert_eq!(factory.connection_count(), 1);
    assert_eq!(*lock(&codes), vec![1006]);

    gate.release();
    assert_eq!(recv(&mut creations).await, 1);
    assert_eq!(factory.connection_count(), 2);
    settle().await;
    assert_eq!(gate.try_next_wait(), None, "exactly one reconnect");
    client.close().await;
}

#[tokio::test]
async fn reconnect_backoff_resets_only_after_current_delegate_open() {
    let factory = FakeFactory::new();
    let gate = SleepGate::new();
    let client = make_client(&factory, Some(&gate));
    let mut creations = factory.creations();

    client.connect().await;
    assert_eq!(recv(&mut creations).await, 0);
    factory.connection(0).emit_close(1006).await;
    assert_eq!(gate.next_wait().await, Duration::from_secs(1));
    gate.release();
    assert_eq!(recv(&mut creations).await, 1);

    factory.connection(1).emit_close(1006).await;
    assert_eq!(gate.next_wait().await, Duration::from_secs(2));
    gate.release();
    assert_eq!(recv(&mut creations).await, 2);

    let third = factory.connection(2);
    third.emit_open().await;
    third.emit_close(1006).await;
    assert_eq!(gate.next_wait().await, Duration::from_secs(1));
    gate.release();
    assert_eq!(recv(&mut creations).await, 3);
    client.close().await;
}

#[tokio::test]
async fn backoff_doubles_to_the_thirty_second_cap() {
    let factory = FakeFactory::new();
    let gate = SleepGate::new();
    let client = make_client(&factory, Some(&gate));
    let mut creations = factory.creations();
    client.connect().await;
    let mut waits = Vec::new();
    for index in 0..7 {
        assert_eq!(recv(&mut creations).await, index);
        factory.connection(index).emit_close(1006).await;
        waits.push(gate.next_wait().await.as_secs());
        gate.release();
    }
    assert_eq!(waits, [1, 2, 4, 8, 16, 30, 30]);
    client.close().await;
}

#[tokio::test]
async fn inbound_text_reaches_the_handler() {
    let factory = FakeFactory::new();
    let client = make_client(&factory, None);
    let received = Arc::new(Mutex::new(Vec::new()));
    client.set_on_text({
        let received = received.clone();
        move |text| lock(&received).push(text)
    });
    client.connect().await;
    factory.connection(0).deliver("frame-1");
    eventually("inbound text", || lock(&received).len() == 1).await;
    client.close().await;
}

#[tokio::test]
async fn reconnect_preflight_runs_before_creating_replacement_connection() {
    let factory = FakeFactory::new();
    let gate = SleepGate::new();
    let preflights = Arc::new(AtomicUsize::new(0));
    let client = make_client_with_preflight(&factory, Some(&gate), {
        let preflights = preflights.clone();
        Arc::new(move || {
            preflights.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(()) })
        })
    });
    let mut creations = factory.creations();

    client.connect().await;
    assert_eq!(recv(&mut creations).await, 0);
    factory.connection(0).emit_close(1006).await;
    assert_eq!(gate.next_wait().await, Duration::from_secs(1));
    assert_eq!(preflights.load(Ordering::SeqCst), 0);
    gate.release();
    assert_eq!(recv(&mut creations).await, 1);
    assert_eq!(preflights.load(Ordering::SeqCst), 1);
    client.close().await;
}

#[tokio::test]
async fn transient_preflight_failure_keeps_reconnect_loop_alive() {
    let factory = FakeFactory::new();
    let gate = SleepGate::new();
    let attempts = Arc::new(AtomicUsize::new(0));
    let client = make_client_with_preflight(&factory, Some(&gate), {
        let attempts = attempts.clone();
        Arc::new(move || {
            let attempt = attempts.fetch_add(1, Ordering::SeqCst) + 1;
            Box::pin(async move {
                if attempt == 1 {
                    Err(AuthError::Transport("timed out".into()))
                } else {
                    Ok(())
                }
            })
        })
    });
    let mut creations = factory.creations();

    client.connect().await;
    assert_eq!(recv(&mut creations).await, 0);
    factory.connection(0).emit_close(1006).await;
    assert_eq!(gate.next_wait().await, Duration::from_secs(1));
    gate.release();
    assert_eq!(gate.next_wait().await, Duration::from_secs(2));
    gate.release();
    assert_eq!(recv(&mut creations).await, 1);
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    client.close().await;
}

#[tokio::test]
async fn relay_unavailable_preflight_waits_for_retry_after() {
    let factory = FakeFactory::new();
    let gate = SleepGate::new();
    let attempts = Arc::new(AtomicUsize::new(0));
    let client = make_client_with_preflight(&factory, Some(&gate), {
        let attempts = attempts.clone();
        Arc::new(move || {
            let attempt = attempts.fetch_add(1, Ordering::SeqCst) + 1;
            Box::pin(async move {
                if attempt == 1 {
                    Err(AuthError::RelayUnavailable {
                        status: 503,
                        retry_after: Some(Duration::from_secs(7)),
                    })
                } else {
                    Ok(())
                }
            })
        })
    });
    client.connect().await;
    factory.connection(0).emit_close(1006).await;
    assert_eq!(gate.next_wait().await, Duration::from_secs(1));
    gate.release();
    assert_eq!(gate.next_wait().await, Duration::from_secs(7));
    gate.release();
    client.close().await;
}

#[tokio::test]
async fn rejected_bearer_preflight_stops_reconnect_loop() {
    for (error, code) in [
        (AuthError::PairingRemoved, CLOSE_PAIRING_REMOVED),
        (AuthError::RegistrationDenied, CLOSE_REGISTRATION_DENIED),
        (
            AuthError::InvalidRelayResponse("x".into()),
            CLOSE_PREFLIGHT_FAILED,
        ),
    ] {
        let factory = FakeFactory::new();
        let gate = SleepGate::new();
        let client = make_client_with_preflight(&factory, Some(&gate), {
            Arc::new(move || {
                let error = error.clone();
                Box::pin(async move { Err(error) })
            })
        });
        let (codes, on_close) = recorder();
        client.set_on_close(on_close);

        client.connect().await;
        factory.connection(0).emit_close(1006).await;
        assert_eq!(gate.next_wait().await, Duration::from_secs(1));
        assert_eq!(*lock(&codes), vec![1006]);
        gate.release();

        eventually("terminal close", || lock(&codes).len() == 2).await;
        assert_eq!(*lock(&codes), vec![1006, code]);
        assert_eq!(factory.connection_count(), 1);
        client.send("dropped".into()).await;
        assert_eq!(client.pending_count(), 0);
        client.close().await;
    }
}

#[test]
fn offered_protocols_split_the_header() {
    let headers = vec![(
        "sec-websocket-protocol".to_owned(),
        " cmuxremote.v1 , bearer.x ,".to_owned(),
    )];
    assert_eq!(offered_protocols(&headers), ["cmuxremote.v1", "bearer.x"]);
    assert!(offered_protocols(&[]).is_empty());
}

#[tokio::test]
async fn is_open_tracks_the_current_delegate_open() {
    let factory = FakeFactory::new();
    let gate = SleepGate::new();
    let client = make_client(&factory, Some(&gate));
    let mut creations = factory.creations();
    assert!(!client.is_open());

    client.connect().await;
    recv(&mut creations).await;
    assert!(!client.is_open(), "resume alone is not open");
    factory.connection(0).emit_open().await;
    eventually("open", || client.is_open()).await;

    factory.connection(0).emit_close(1006).await;
    assert!(!client.is_open());
    client.close().await;
}

#[tokio::test(start_paused = true)]
async fn force_reconnect_drops_the_socket_and_runs_the_close_path_once() {
    let factory = FakeFactory::new();
    let gate = SleepGate::new();
    let client = make_client(&factory, Some(&gate));
    let (codes, on_close) = recorder();
    client.set_on_close(on_close);
    let mut creations = factory.creations();

    client.connect().await;
    recv(&mut creations).await;
    let connection = factory.connection(0);
    connection.emit_open().await;
    eventually("open", || client.is_open()).await;

    client.force_reconnect().await;

    assert!(connection.is_cancelled());
    assert_eq!(gate.next_wait().await, Duration::from_secs(1));
    assert_eq!(*lock(&codes), vec![CLOSE_ABNORMAL]);
    gate.release();
    assert_eq!(recv(&mut creations).await, 1);
    settle().await;
    assert_eq!(
        *lock(&codes),
        vec![CLOSE_ABNORMAL],
        "the stale receive loop adds nothing"
    );
    assert_eq!(gate.try_next_wait(), None, "exactly one reconnect");
    client.close().await;
}

#[tokio::test]
async fn force_reconnect_without_a_socket_does_nothing() {
    let factory = FakeFactory::new();
    let client = make_client(&factory, None);
    client.force_reconnect().await;
    assert_eq!(factory.connection_count(), 0);
}

#[tokio::test]
async fn a_failed_flush_requeues_the_failed_text_and_replays_the_rest_once() {
    let factory = FakeFactory::new();
    let client = make_client(&factory, None);
    let mut creations = factory.creations();
    client.connect().await;
    recv(&mut creations).await;
    let first = factory.connection(0);
    for text in ["a", "b", "c"] {
        client.send(text.into()).await;
    }
    first.fail_when_sending("b");

    first.emit_open().await;
    assert_eq!(first.sent(), ["a"]);
    assert_eq!(client.pending_count(), 2, "b goes back to the front");
    first.emit_close(1006).await;
    recv(&mut creations).await;
    let second = factory.connection(1);
    second.emit_open().await;

    assert_eq!(second.sent(), ["b", "c"]);
    assert_eq!(client.pending_count(), 0);
    client.close().await;
}

#[tokio::test(start_paused = true)]
async fn a_timed_out_request_is_withdrawn_and_never_sent_after_the_reconnect() {
    // Swift bug fixed: WSClient.swift queues the text and RPCClient.swift's timeout only
    // fails the call, so a command that already failed ran on the Mac after the reconnect.
    let factory = FakeFactory::new();
    let client = make_client(&factory, None);
    let rpc = RpcClient::new(Arc::new(client.clone()));
    let mut creations = factory.creations();
    client.connect().await;
    recv(&mut creations).await;

    let result = rpc
        .call(
            "surface.send_text",
            serde_json::json!({"text": "rm -rf build"}),
        )
        .await;

    assert_eq!(result, Err(crate::rpc::RpcCallError::Timeout));
    assert_eq!(client.pending_count(), 0);
    factory.connection(0).emit_close(1006).await;
    recv(&mut creations).await;
    let second = factory.connection(1);
    second.emit_open().await;
    settle().await;
    assert!(second.sent().is_empty());
    client.close().await;
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_or_failed_request_is_withdrawn_from_the_queue() {
    let factory = FakeFactory::new();
    let client = make_client(&factory, None);
    let rpc = Arc::new(RpcClient::new(Arc::new(client.clone())));
    client.connect().await;

    let call = tokio::spawn({
        let rpc = rpc.clone();
        async move { rpc.call("surface.send_key", serde_json::json!({})).await }
    });
    eventually("queued", || client.pending_count() == 1).await;
    call.abort();
    let _ = call.await;
    assert_eq!(client.pending_count(), 0, "a dropped call is withdrawn");

    let call = tokio::spawn({
        let rpc = rpc.clone();
        async move { rpc.call("surface.send_key", serde_json::json!({})).await }
    });
    eventually("queued", || client.pending_count() == 1).await;
    rpc.fail_all_pending(&crate::rpc::RpcCallError::Closed);
    assert_eq!(call.await.unwrap(), Err(crate::rpc::RpcCallError::Closed));
    assert_eq!(client.pending_count(), 0, "a failed call is withdrawn");
    client.close().await;
}

#[tokio::test]
async fn the_queue_is_bounded() {
    let factory = FakeFactory::new();
    let client = make_client(&factory, None);
    client.connect().await;
    for index in 0..MAX_QUEUED_SENDS + 10 {
        client.send(format!("text {index}")).await;
    }
    assert_eq!(client.pending_count(), MAX_QUEUED_SENDS);
    factory.connection(0).emit_open().await;
    let sent = factory.connection(0).sent();
    assert_eq!(
        sent.first().map(String::as_str),
        Some("text 0"),
        "the oldest are kept"
    );
    assert_eq!(sent.len(), MAX_QUEUED_SENDS);
    client.close().await;
}

#[tokio::test(start_paused = true)]
async fn the_close_reason_is_kept_for_the_ui() {
    let factory = FakeFactory::new();
    let client = make_client(&factory, None);
    let mut creations = factory.creations();
    client.connect().await;
    recv(&mut creations).await;
    assert_eq!(client.last_close_reason(), None);
    factory.connection(0).cancel().await;
    recv(&mut creations).await;
    assert_eq!(client.last_close_reason(), Some(WsError::Cancelled));

    factory.connection(1).drop_peer();
    recv(&mut creations).await;
    assert_eq!(
        client.last_close_reason(),
        Some(WsError::Closed(CLOSE_ABNORMAL))
    );
    client.close().await;
}

#[tokio::test(start_paused = true)]
async fn a_request_that_times_out_mid_write_is_not_sent_again_after_the_reconnect() {
    // The flush has already taken the text off the queue when the call times out, so the
    // withdrawal finds nothing queued; the failed write must not put it back.
    let factory = FakeFactory::new();
    let client = make_client(&factory, None);
    let rpc = Arc::new(RpcClient::new(Arc::new(client.clone())));
    let mut creations = factory.creations();
    client.connect().await;
    recv(&mut creations).await;
    let first = factory.connection(0);
    let release = first.block_then_fail("surface.send_text");
    let call = tokio::spawn({
        let rpc = rpc.clone();
        async move {
            rpc.call(
                "surface.send_text",
                serde_json::json!({"text": "make deploy"}),
            )
            .await
        }
    });
    eventually("queued", || client.pending_count() == 1).await;
    let opening = tokio::spawn({
        let first = first.clone();
        async move { first.emit_open().await }
    });
    eventually("in flight", || client.pending_count() == 0).await;

    assert_eq!(call.await.unwrap(), Err(crate::rpc::RpcCallError::Timeout));
    release.add_permits(1);
    opening.await.unwrap();
    assert_eq!(client.pending_count(), 0, "not queued again");
    first.emit_close(1006).await;
    recv(&mut creations).await;
    let second = factory.connection(1);
    second.emit_open().await;
    settle().await;
    assert!(second.sent().is_empty(), "{:?}", second.sent());
    client.close().await;
}

#[tokio::test(start_paused = true)]
async fn a_failed_flush_does_not_push_the_queue_past_its_cap() {
    let factory = FakeFactory::new();
    let client = make_client(&factory, None);
    let mut creations = factory.creations();
    client.connect().await;
    recv(&mut creations).await;
    let first = factory.connection(0);
    for index in 0..MAX_QUEUED_SENDS {
        client.send(format!("text {index}")).await;
    }
    let release = first.block_then_fail("text 0");
    let opening = tokio::spawn({
        let first = first.clone();
        async move { first.emit_open().await }
    });
    eventually("text 0 in flight", || {
        client.pending_count() == MAX_QUEUED_SENDS - 1
    })
    .await;
    client.send("late".into()).await;
    assert_eq!(
        client.pending_count(),
        MAX_QUEUED_SENDS,
        "the late text queues"
    );

    release.add_permits(1);
    opening.await.unwrap();
    assert_eq!(client.pending_count(), MAX_QUEUED_SENDS, "the cap holds");
    client.close().await;
}
