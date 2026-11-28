//! Fakes shared by the unit tests: the Rust ports of the Swift test-support types.

use std::collections::VecDeque;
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
    validate_calls: Mutex<usize>,
}

impl ScriptedPreparer {
    pub(crate) fn new(steps: Vec<Result<AuthCredentials, AuthError>>) -> Self {
        Self {
            steps: Mutex::new(steps.into()),
            validate_steps: Mutex::new(VecDeque::new()),
            calls: Mutex::new(0),
            validate_calls: Mutex::new(0),
        }
    }

    pub(crate) fn with_validate(self, steps: Vec<Result<AuthCredentials, AuthError>>) -> Self {
        *lock(&self.validate_steps) = steps.into();
        self
    }

    pub(crate) fn calls(&self) -> usize {
        *lock(&self.calls)
    }

    pub(crate) fn validate_calls(&self) -> usize {
        *lock(&self.validate_calls)
    }
}

impl CredentialPreparer for ScriptedPreparer {
    fn prepare_credentials(&self) -> BoxFuture<'_, Result<AuthCredentials, AuthError>> {
        *lock(&self.calls) += 1;
        let step = lock(&self.steps)
            .pop_front()
            .unwrap_or(Err(AuthError::InvalidRelayResponse));
        Box::pin(async move { step })
    }

    fn validate_stored_credentials(&self) -> BoxFuture<'_, Result<AuthCredentials, AuthError>> {
        *lock(&self.validate_calls) += 1;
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
