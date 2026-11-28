//! Retries credential preparation while the relay is temporarily unreachable: the port of
//! `Network/RelayCredentialRetrier.swift`.
//!
//! Only failures that can recover without user input retry. Authorization, configuration
//! and protocol errors stay terminal and visible.

use std::sync::Arc;
use std::time::Duration;

use crate::auth::{AuthCredentials, AuthError, CredentialPreparer};
use crate::util::{BoxFuture, CancelToken};

/// An injectable sleep, so tests can observe and release each wait.
pub type SleepFn = Arc<dyn Fn(Duration) -> BoxFuture<'static, ()> + Send + Sync>;

/// The real sleep.
pub fn tokio_sleep() -> SleepFn {
    Arc::new(|delay| Box::pin(tokio::time::sleep(delay)))
}

/// Why [`RelayCredentialRetrier::prepare`] stopped without credentials.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum PrepareError {
    /// The caller stopped the attempt.
    #[error("cancelled")]
    Cancelled,
    /// A terminal auth failure.
    #[error(transparent)]
    Auth(#[from] AuthError),
}

/// Retries [`CredentialPreparer::prepare_credentials`] with `Retry-After` or a doubling delay.
#[derive(Clone)]
pub struct RelayCredentialRetrier {
    sleep: SleepFn,
    maximum_delay: Duration,
}

impl std::fmt::Debug for RelayCredentialRetrier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayCredentialRetrier")
            .field("maximum_delay", &self.maximum_delay)
            .finish_non_exhaustive()
    }
}

impl Default for RelayCredentialRetrier {
    fn default() -> Self {
        Self::new(tokio_sleep())
    }
}

impl RelayCredentialRetrier {
    /// A retrier with the default 30 s cap.
    pub fn new(sleep: SleepFn) -> Self {
        Self {
            sleep,
            maximum_delay: Duration::from_secs(30),
        }
    }

    /// Prepares credentials, retrying recoverable failures while `should_continue` holds and
    /// `cancel` has not fired. `on_waiting` hears each delay before the sleep.
    ///
    /// # Errors
    ///
    /// [`PrepareError::Cancelled`] when stopped; [`PrepareError::Auth`] for a terminal error.
    pub async fn prepare(
        &self,
        auth: &dyn CredentialPreparer,
        cancel: &CancelToken,
        should_continue: &(dyn Fn() -> bool + Send + Sync),
        on_waiting: &(dyn Fn(Duration) + Send + Sync),
    ) -> Result<AuthCredentials, PrepareError> {
        let alive = || !cancel.is_cancelled() && should_continue();
        let mut transport_delay = Duration::from_secs(1);
        while alive() {
            // Linux: a cancelled preparation drops the request in flight, as Swift's task
            // cancellation does to URLSession, so a late registration is never stored.
            // Biased so a cancellation wins even when the response is ready in the same poll.
            let attempt = tokio::select! {
                biased;
                () = cancel.cancelled() => return Err(PrepareError::Cancelled),
                result = auth.prepare_credentials() => result,
            };
            let error = match attempt {
                Ok(credentials) if alive() => return Ok(credentials),
                Ok(_) => return Err(PrepareError::Cancelled),
                Err(error) => error,
            };
            if !alive() {
                return Err(PrepareError::Auth(error));
            }
            let Some(delay) = self.retry_delay(&error, transport_delay) else {
                return Err(PrepareError::Auth(error));
            };
            on_waiting(delay);
            tokio::select! {
                () = (self.sleep)(delay) => {}
                () = cancel.cancelled() => return Err(PrepareError::Cancelled),
            }
            transport_delay = (transport_delay * 2).min(self.maximum_delay);
        }
        Err(PrepareError::Cancelled)
    }

    fn retry_delay(&self, error: &AuthError, transport_delay: Duration) -> Option<Duration> {
        match error {
            AuthError::RelayUnavailable { retry_after, .. } => Some(
                retry_after
                    .unwrap_or(transport_delay)
                    .min(self.maximum_delay),
            ),
            error if error.is_retryable() => Some(transport_delay),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{ScriptedPreparer, SleepGate};

    fn creds() -> AuthCredentials {
        AuthCredentials::new("d1", "token")
    }

    #[tokio::test]
    async fn retries_server_unavailable_then_returns_credentials() {
        let auth = Arc::new(ScriptedPreparer::new(vec![
            Err(AuthError::RelayUnavailable {
                status: 503,
                retry_after: Some(Duration::from_secs(7)),
            }),
            Ok(creds()),
        ]));
        let gate = SleepGate::new();
        let retrier = RelayCredentialRetrier::new(gate.sleep_fn());
        let task = tokio::spawn({
            let auth = auth.clone();
            async move {
                retrier
                    .prepare(auth.as_ref(), &CancelToken::new(), &|| true, &|_| {})
                    .await
            }
        });
        assert_eq!(gate.next_wait().await, Duration::from_secs(7));
        gate.release();
        assert_eq!(task.await.unwrap(), Ok(creds()));
        assert_eq!(auth.calls(), 2);
    }

    #[tokio::test]
    async fn retries_transport_failure_with_exponential_backoff() {
        let auth = Arc::new(ScriptedPreparer::new(vec![
            Err(AuthError::Transport("offline".into())),
            Err(AuthError::Transport("timed out".into())),
            Ok(creds()),
        ]));
        let gate = SleepGate::new();
        let retrier = RelayCredentialRetrier::new(gate.sleep_fn());
        let waits = Arc::new(std::sync::Mutex::new(Vec::new()));
        let task = tokio::spawn({
            let auth = auth.clone();
            let waits = waits.clone();
            async move {
                retrier
                    .prepare(auth.as_ref(), &CancelToken::new(), &|| true, &move |d| {
                        crate::util::lock(&waits).push(d);
                    })
                    .await
            }
        });
        assert_eq!(gate.next_wait().await, Duration::from_secs(1));
        gate.release();
        assert_eq!(gate.next_wait().await, Duration::from_secs(2));
        gate.release();
        assert_eq!(task.await.unwrap(), Ok(creds()));
        assert_eq!(
            *crate::util::lock(&waits),
            vec![Duration::from_secs(1), Duration::from_secs(2)]
        );
    }

    #[tokio::test]
    async fn policy_denial_does_not_retry() {
        let auth = ScriptedPreparer::new(vec![Err(AuthError::RegistrationDenied)]);
        let retrier =
            RelayCredentialRetrier::new(Arc::new(|_| panic!("terminal failure must not sleep")));
        let result = retrier
            .prepare(&auth, &CancelToken::new(), &|| true, &|_| {})
            .await;
        assert_eq!(
            result,
            Err(PrepareError::Auth(AuthError::RegistrationDenied))
        );
        assert_eq!(auth.calls(), 1);
    }

    #[tokio::test]
    async fn cancellation_during_wait_stops_retry() {
        let auth = Arc::new(ScriptedPreparer::new(vec![
            Err(AuthError::Transport("timed out".into())),
            Ok(creds()),
        ]));
        let gate = SleepGate::new();
        let retrier = RelayCredentialRetrier::new(gate.sleep_fn());
        let cancel = CancelToken::new();
        let task = tokio::spawn({
            let auth = auth.clone();
            let cancel = cancel.clone();
            async move {
                retrier
                    .prepare(auth.as_ref(), &cancel, &|| true, &|_| {})
                    .await
            }
        });
        assert_eq!(gate.next_wait().await, Duration::from_secs(1));
        cancel.cancel();
        gate.release();
        assert_eq!(task.await.unwrap(), Err(PrepareError::Cancelled));
        assert_eq!(auth.calls(), 1);
    }

    #[tokio::test]
    async fn retry_after_is_capped_at_the_maximum() {
        let auth = Arc::new(ScriptedPreparer::new(vec![
            Err(AuthError::RelayUnavailable {
                status: 503,
                retry_after: Some(Duration::from_secs(60)),
            }),
            Ok(creds()),
        ]));
        let gate = SleepGate::new();
        let retrier = RelayCredentialRetrier::new(gate.sleep_fn());
        let task = tokio::spawn({
            let auth = auth.clone();
            async move {
                retrier
                    .prepare(auth.as_ref(), &CancelToken::new(), &|| true, &|_| {})
                    .await
            }
        });
        assert_eq!(gate.next_wait().await, Duration::from_secs(30));
        gate.release();
        assert_eq!(task.await.unwrap(), Ok(creds()));
    }
}
