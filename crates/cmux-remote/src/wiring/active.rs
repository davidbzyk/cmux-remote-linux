//! ACTIVE's store calls: what `WorkspaceView.swift` awaits on the surface, workspace and host
//! status stores, and where each result goes back in. See `docs/specs/0006-active-wiring.md`.
//!
//! Swift runs each call as its own main-actor task: the part before its first `await` runs in
//! the order the view made the calls, and the replies are awaited side by side. The surface
//! store's calls do that part when the wiring makes them, on the UI thread, and return the
//! rest as a future. Each future runs on its own task here, and a panic raises the
//! internal-error banner and ends that call alone. Among sends, a key's focus and key are
//! queued together, and only a submit's or OK's Enter waits for a reply, its own text's,
//! holding later sends until it has started (`cmux_client::stores::surface`).

use std::future::Future;

use cmux_client::ChangeNotifier;
use tokio::runtime::Handle;
use tokio::sync::oneshot;
use tokio::sync::oneshot::error::TryRecvError;

use super::faults::{Faults, stopped};
use crate::view_model::{TypedText, UiAction, ViewModel};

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
    /// `surface_closed`, or `stale_close_finished` after ACTIVE appeared again.
    Close { surface_id: String },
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
            ActiveJob::Close { .. } => "a surface close",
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

/// Runs an ACTIVE call on its own task. The result arrives through the returned pending,
/// and the UI repaints when it does.
pub(super) fn spawn<F>(
    runtime: &Handle,
    faults: &Faults,
    notifier: &ChangeNotifier,
    job: ActiveJob,
    appearance: u64,
    call: F,
) -> ActivePending
where
    F: Future<Output = CallResult> + Send + 'static,
{
    let (sender, result) = oneshot::channel();
    let task = runtime.spawn(call);
    let faults = faults.clone();
    let notifier = notifier.clone();
    let what = job.what();
    drop(runtime.spawn(async move {
        // A call that panicked, or was cancelled at shutdown, drops the sender, and its
        // pending reads the banner's message.
        if let Some(outcome) = faults.watch(what, task).await {
            let _ = sender.send(outcome);
        }
        notifier.notify();
    }));
    ActivePending {
        job,
        appearance,
        result,
    }
}

/// Hands an ACTIVE call's result to its `ActiveState` method, and returns the calls the view
/// makes next. `vm` holds the stores as they are now, as Swift's code after the `await`
/// reads them.
pub(super) fn deliver(vm: &mut ViewModel, job: ActiveJob, outcome: CallResult) -> Vec<UiAction> {
    match job {
        ActiveJob::Subscribe => {
            // Linux: the store shows a refusal itself; a subscribe that panicked shows the
            // banner's message where the surface errors go.
            if let Err(error) = outcome {
                vm.active.view.surface_action_error = Some(error);
            }
            vm.active.subscribe_finished();
            Vec::new()
        }
        ActiveJob::Unsubscribe => {
            vm.active.unsubscribe_finished();
            Vec::new()
        }
        ActiveJob::RefreshSurfaces { workspace_id } => {
            vm.active.surfaces_refreshed(&vm.workspaces, &workspace_id)
        }
        ActiveJob::Input => {
            vm.active.input_finished(outcome.map(drop));
            Vec::new()
        }
        ActiveJob::Submit { command } => {
            vm.active
                .submit_finished(command.as_str(), outcome.map(drop));
            Vec::new()
        }
        ActiveJob::Create { workspace_id } => vm.active.surface_created(
            &workspace_id,
            outcome.and_then(|id| id.ok_or_else(|| stopped(ActiveJob::CREATE))),
        ),
        ActiveJob::Close { .. } => vm.active.surface_closed(&vm.workspaces, outcome.map(drop)),
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::wiring::test_runtime;

    /// Polls `pending` until its result arrives, failing after ten seconds.
    fn result_of(pending: &mut ActivePending) -> CallResult {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(result) = pending.take() {
                return result;
            }
            assert!(Instant::now() < deadline, "timed out waiting for a call");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// A send that stops reads the same on the status line (the store's) and the banner.
    #[test]
    fn a_stopped_send_reads_the_same_on_the_status_line_and_the_banner() {
        assert_eq!(
            cmux_client::stores::SEND_STOPPED,
            stopped(ActiveJob::Input.what())
        );
    }

    /// Each call runs alone: one whose reply is out holds up no other, and one that panics
    /// reports the banner's words and stops no other.
    #[test]
    fn a_call_neither_waits_for_nor_stops_the_others() {
        let runtime = test_runtime();
        let handle = runtime.handle().clone();
        let faults = Faults::new(ChangeNotifier::none());
        let notifier = ChangeNotifier::none();
        let (release, released) = oneshot::channel::<()>();
        let mut held = spawn(
            &handle,
            &faults,
            &notifier,
            ActiveJob::Input,
            1,
            async move {
                let _ = released.await;
                Ok(None)
            },
        );
        let close = ActiveJob::Close {
            surface_id: "A1".to_owned(),
        };
        let mut panics = spawn(&handle, &faults, &notifier, close, 1, async {
            panic!("secret row text")
        });
        let mut quick = spawn(
            &handle,
            &faults,
            &notifier,
            ActiveJob::Subscribe,
            1,
            async { Ok(None) },
        );

        assert_eq!(result_of(&mut quick), Ok(None));
        let message = "internal error: a surface close stopped unexpectedly. Restart cmux-remote.";
        assert_eq!(result_of(&mut panics), Err(message.to_owned()));
        assert_eq!(faults.banner().as_deref(), Some(message));
        assert_eq!(held.take(), None, "the held call is still out");
        release.send(()).unwrap();
        assert_eq!(result_of(&mut held), Ok(None));
    }

    /// The store shows a refused subscribe itself; one that panicked has only its result, so
    /// it is shown where the surface errors go, and the terminal still pins to the bottom.
    #[test]
    fn a_subscribe_that_panicked_shows_its_error_on_active() {
        let mut vm = ViewModel::default();
        let scroll = vm.active.view.scroll_to_bottom_request;
        let message = stopped("a surface subscribe");
        let follow_ups = deliver(&mut vm, ActiveJob::Subscribe, Err(message.clone()));
        assert!(follow_ups.is_empty());
        assert_eq!(vm.active.view.surface_action_error, Some(message));
        assert_ne!(vm.active.view.scroll_to_bottom_request, scroll);

        let mut vm = ViewModel::default();
        deliver(&mut vm, ActiveJob::Subscribe, Ok(None));
        assert_eq!(vm.active.view.surface_action_error, None);
    }
}
