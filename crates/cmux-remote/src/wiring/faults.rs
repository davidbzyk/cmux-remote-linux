//! Background tasks that stop by panicking, and the startup gate.
//!
//! A panic in a task on the runtime would otherwise vanish into a dropped `JoinHandle`. Each
//! one the wiring starts is awaited here: a panic is logged and raises the internal-error
//! banner, which stays for the run. Its payload is never shown or logged, since it could hold
//! anything, terminal rows included.

use std::sync::Arc;

use cmux_client::ChangeNotifier;
use cmux_client::stores::{ConnectionState, WorkspaceStore};
use tokio::runtime::Handle;
use tokio::sync::oneshot;
use tokio::sync::oneshot::error::TryRecvError;
use tokio::sync::watch;
use tokio::task::JoinHandle;

/// The text that starts every internal-error message.
const INTERNAL_ERROR: &str = "internal error";

/// The internal-error message for `what`, which stopped by panicking or at shutdown: the
/// banner's words, which a screen also shows for its own call.
pub(crate) fn stopped(what: &str) -> String {
    format!("{INTERNAL_ERROR}: {what} stopped unexpectedly. Restart cmux-remote.")
}

/// Takes a call's result once it has been sent. A reporting task that ended without sending
/// one, because it panicked or the runtime is shutting down, reads as [`stopped`].
pub(crate) fn take_outcome<T>(
    result: &mut oneshot::Receiver<Result<T, String>>,
    what: &str,
) -> Option<Result<T, String>> {
    match result.try_recv() {
        Ok(outcome) => Some(outcome),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Closed) => Some(Err(stopped(what))),
    }
}

/// Records background tasks that panicked, for the internal-error banner. Cheap to clone.
#[derive(Clone)]
pub(crate) struct Faults {
    banner: Arc<watch::Sender<Option<String>>>,
    notifier: ChangeNotifier,
}

impl Faults {
    pub(crate) fn new(notifier: ChangeNotifier) -> Self {
        Self {
            banner: Arc::new(watch::Sender::new(None)),
            notifier,
        }
    }

    /// The banner text, once a task has panicked.
    pub(crate) fn banner(&self) -> Option<String> {
        self.banner.borrow().clone()
    }

    /// Logs that `what` panicked and raises the banner.
    fn report(&self, what: &str) {
        log::error!("{what} panicked");
        self.banner.send_replace(Some(stopped(what)));
        self.notifier.notify();
    }

    /// Waits for `task`. `None` when it panicked, which is reported, or was cancelled because
    /// the runtime is shutting down.
    pub(crate) async fn watch<T>(&self, what: &str, task: JoinHandle<T>) -> Option<T> {
        match task.await {
            Ok(value) => Some(value),
            Err(error) => {
                if error.is_panic() {
                    self.report(what);
                }
                None
            }
        }
    }

    /// Waits for an action's task and gives the text the shell shows for its result. A panic
    /// is reported and becomes the banner's message.
    pub(crate) async fn outcome<E: ToString>(
        &self,
        what: &str,
        task: JoinHandle<Result<(), E>>,
    ) -> Result<(), String> {
        match self.watch(what, task).await {
            Some(result) => result.map_err(|error| error.to_string()),
            None => Err(stopped(what)),
        }
    }

    /// Refreshes `workspace` on its own task. A panic leaves the store in `Connecting`, so it
    /// is set to an error instead, and reported.
    pub(crate) async fn refresh(
        &self,
        runtime: &Handle,
        workspace: WorkspaceStore,
    ) -> Result<(), String> {
        let task = runtime.spawn({
            let workspace = workspace.clone();
            async move { workspace.refresh().await }
        });
        match self.watch("a workspace refresh", task).await {
            Some(()) => Ok(()),
            None => {
                let message = stopped("a workspace refresh");
                workspace.set_connection(ConnectionState::Error(message.clone()));
                Err(message)
            }
        }
    }
}

/// Opens once the launch bootstrap has ended, however it ended. Refreshes wait on it, so the
/// list's first refresh always lands after the bootstrap, as it does in Swift, where the
/// no-host bootstrap never suspends. Cheap to clone.
#[derive(Clone)]
pub(crate) struct StartupGate(watch::Receiver<bool>);

impl StartupGate {
    /// A gate that opens when `bootstrap` ends. A panic is reported to `faults`.
    pub(crate) fn after(runtime: &Handle, bootstrap: JoinHandle<()>, faults: Faults) -> Self {
        let (open, gate) = watch::channel(false);
        drop(runtime.spawn(async move {
            faults.watch("the launch bootstrap", bootstrap).await;
            open.send_replace(true);
        }));
        Self(gate)
    }

    /// Waits until the gate is open.
    pub(crate) async fn wait(mut self) {
        let _ = self.0.wait_for(|open| *open).await;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use cmux_client::BoxFuture;
    use cmux_client::rpc::{RpcCallError, RpcDispatch};
    use cmux_proto::RpcResponse;
    use serde_json::Value;
    use tokio::sync::oneshot;

    use super::*;
    use crate::wiring::test_runtime;

    #[test]
    fn a_refresh_waits_for_the_launch_bootstrap() {
        let runtime = test_runtime();
        let handle = runtime.handle().clone();
        let faults = Faults::new(ChangeNotifier::none());
        let (finish, finished) = oneshot::channel::<()>();
        let bootstrap = handle.spawn(async move {
            let _ = finished.await;
        });
        let gate = StartupGate::after(&handle, bootstrap, faults.clone());
        let refreshed = Arc::new(AtomicBool::new(false));
        let refresh = handle.spawn({
            let refreshed = refreshed.clone();
            async move {
                gate.wait().await;
                refreshed.store(true, Ordering::SeqCst);
            }
        });

        std::thread::sleep(Duration::from_millis(50));
        assert!(
            !refreshed.load(Ordering::SeqCst),
            "the bootstrap is still running"
        );
        finish.send(()).unwrap();
        runtime.block_on(refresh).unwrap();
        assert!(refreshed.load(Ordering::SeqCst));
        assert_eq!(faults.banner(), None);
    }

    #[test]
    fn a_bootstrap_panic_opens_the_gate_and_raises_the_banner() {
        let runtime = test_runtime();
        let handle = runtime.handle().clone();
        let faults = Faults::new(ChangeNotifier::none());
        let bootstrap = handle.spawn(async { panic!("secret row text") });
        let gate = StartupGate::after(&handle, bootstrap, faults.clone());
        runtime.block_on(gate.wait());
        let banner = faults.banner().unwrap();
        assert!(
            banner.starts_with("internal error: the launch bootstrap"),
            "{banner}"
        );
        assert!(
            !banner.contains("secret"),
            "the payload is never shown: {banner}"
        );
    }

    /// A dispatch whose every call panics.
    struct Panics;

    impl RpcDispatch for Panics {
        fn call<'a>(
            &'a self,
            _method: &'a str,
            _params: Value,
        ) -> BoxFuture<'a, Result<RpcResponse, RpcCallError>> {
            Box::pin(async { panic!("dispatch blew up") })
        }
    }

    /// A call that panics reports the banner's words to its screen too.
    #[test]
    fn an_action_that_panics_reports_the_banners_words() {
        let runtime = test_runtime();
        let handle = runtime.handle().clone();
        let faults = Faults::new(ChangeNotifier::none());
        let task = handle.spawn(async { panic!("secret row text") });

        let outcome: Result<(), String> =
            runtime.block_on(faults.outcome::<String>("a workspace rename", task));

        let message =
            "internal error: a workspace rename stopped unexpectedly. Restart cmux-remote.";
        assert_eq!(outcome, Err(message.to_owned()));
        assert_eq!(faults.banner().as_deref(), Some(message));
    }

    #[test]
    fn a_refresh_that_panics_leaves_an_error_not_connecting() {
        let runtime = test_runtime();
        let handle = runtime.handle().clone();
        let faults = Faults::new(ChangeNotifier::none());
        let workspace = WorkspaceStore::new(Arc::new(Panics), ChangeNotifier::none());

        let outcome = runtime.block_on(faults.refresh(&handle, workspace.clone()));

        let message =
            "internal error: a workspace refresh stopped unexpectedly. Restart cmux-remote."
                .to_owned();
        assert_eq!(outcome, Err(message.clone()));
        assert_eq!(workspace.connection(), ConnectionState::Error(message));
        assert!(faults.banner().is_some());
    }
}
