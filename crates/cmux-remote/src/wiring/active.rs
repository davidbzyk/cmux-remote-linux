//! ACTIVE's store calls: what `WorkspaceView.swift` awaits on the surface, workspace and host
//! status stores, and where each result goes back in. See `docs/specs/0006-active-wiring.md`.
//!
//! The calls run one at a time, in the order the view queued them, on one lane. Swift's
//! main-actor tasks send their requests in the order they start; tokio tasks start in any
//! order, and a key must reach the relay before the next key, an unsubscribe before the next
//! subscribe. Each call runs on its own task, so a panic raises the internal-error banner and
//! the lane goes on with the next call.

use std::future::Future;

use cmux_client::{BoxFuture, ChangeNotifier};
use tokio::runtime::Handle;
use tokio::sync::oneshot::error::TryRecvError;
use tokio::sync::{mpsc, oneshot};

use super::faults::{Faults, stopped};
use crate::view_model::TypedText;

/// What an ACTIVE call returns: the new surface's id for a create, nothing for the others.
pub(super) type CallResult = Result<Option<String>, String>;

/// The `ActiveState` method an ACTIVE call's result goes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ActiveJob {
    /// `subscribe_finished`.
    Subscribe,
    /// `unsubscribe_finished`.
    Unsubscribe,
    /// `surfaces_refreshed`.
    RefreshSurfaces { workspace_id: String },
    /// `input_finished`, for a text, a key or `OK`.
    Input,
    /// `submit_finished`.
    Submit { command: TypedText },
    /// `surface_created`.
    Create { workspace_id: String },
    /// `surface_closed`.
    Close,
}

impl ActiveJob {
    /// What a create is, for the internal-error banner.
    pub(super) const CREATE: &'static str = "a surface create";

    /// What the call is, for the internal-error banner.
    fn what(&self) -> &'static str {
        match self {
            ActiveJob::Subscribe => "a surface subscribe",
            ActiveJob::Unsubscribe => "a surface unsubscribe",
            ActiveJob::RefreshSurfaces { .. } => "a surface list refresh",
            ActiveJob::Input => "a terminal send",
            ActiveJob::Submit { .. } => "a command submit",
            ActiveJob::Create { .. } => Self::CREATE,
            ActiveJob::Close => "a surface close",
        }
    }
}

/// An ACTIVE call whose result the view has not had yet.
pub(super) struct ActivePending {
    pub(super) job: ActiveJob,
    /// How many times ACTIVE had appeared when the call was queued.
    pub(super) appearance: u64,
    result: oneshot::Receiver<CallResult>,
}

impl ActivePending {
    /// The result, once the call has returned. A call that ended without one, because it
    /// panicked or the runtime is shutting down, reports the banner's message.
    pub(super) fn take(&mut self) -> Option<CallResult> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Closed) => Some(Err(stopped(self.job.what()))),
        }
    }
}

/// A queued call and what it is, for the banner.
struct LaneCall {
    what: &'static str,
    call: BoxFuture<'static, ()>,
}

/// Runs ACTIVE's calls one at a time, in the order they were queued.
pub(super) struct ActiveLane {
    calls: mpsc::UnboundedSender<LaneCall>,
    notifier: ChangeNotifier,
}

impl ActiveLane {
    /// Starts the lane's worker on `runtime`. A panic in the worker itself is reported too.
    pub(super) fn start(runtime: &Handle, faults: &Faults, notifier: ChangeNotifier) -> Self {
        let (calls, mut queue) = mpsc::unbounded_channel::<LaneCall>();
        let worker = runtime.spawn({
            let runtime = runtime.clone();
            let faults = faults.clone();
            async move {
                while let Some(LaneCall { what, call }) = queue.recv().await {
                    faults.watch(what, runtime.spawn(call)).await;
                }
            }
        });
        let faults = faults.clone();
        drop(runtime.spawn(async move {
            faults.watch("the ACTIVE call lane", worker).await;
        }));
        Self { calls, notifier }
    }

    /// Queues `call` for `job`. The result arrives through the returned pending, and the UI
    /// repaints when it does.
    pub(super) fn call<F>(&self, job: ActiveJob, appearance: u64, call: F) -> ActivePending
    where
        F: Future<Output = CallResult> + Send + 'static,
    {
        let (sender, result) = oneshot::channel();
        let notifier = self.notifier.clone();
        self.push(job.what(), async move {
            let _ = sender.send(call.await);
            notifier.notify();
        });
        ActivePending {
            job,
            appearance,
            result,
        }
    }

    /// Queues `call`, which reports through its store alone.
    pub(super) fn push(&self, what: &'static str, call: impl Future<Output = ()> + Send + 'static) {
        // The worker only stops with the runtime. A call queued after that is dropped, and
        // its result reads as an internal error.
        let _ = self.calls.send(LaneCall {
            what,
            call: Box::pin(call),
        });
    }
}
