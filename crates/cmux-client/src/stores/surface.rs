//! The subscribed terminal: the port of `Stores/SurfaceStore.swift`.
//!
//! Swift keeps a parsed `CellGrid`. This store keeps the raw ANSI rows plus the grid's
//! selection epoch, and the view parses rows with `cmux-term`, so `cmux-client` does not
//! depend on the renderer. Every row rule of `CellGrid` that the store relies on is ported:
//! a new grid has blank rows, a negative row index is ignored, a row past the end grows
//! the grid with blank rows, and `clear` blanks rows in place and starts a new epoch.
//!
//! The calls a view starts (`subscribe`, `unsubscribe` and the sends) do what Swift does
//! before its first `await` at once: they switch the selection or set the input status and
//! start the first request, then return the rest as a future. So calls started in order
//! reach the relay in order, as Swift's main-actor tasks do, without waiting for each
//! other's replies.

use std::fmt;
use std::sync::{Arc, Mutex};

use cmux_proto::diff::MAX_ROWS;
use cmux_proto::history::{self, TerminalHistoryRequest, TerminalHistoryResult};
use cmux_proto::remote::HostCapabilitiesRequest;
use cmux_proto::{CursorPos, DiffOp, Key, PushFrame, RpcResponse, ScreenFull, hasher};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use tokio::sync::oneshot::error::TryRecvError;

use crate::decoding::{decode_read_text, read_text_screen};
use crate::rpc::{RpcCallError, RpcDispatch, call_remote, require_ok, unwrap_result};
use crate::util::{BoxFuture, ChangeNotifier, lock};

/// The status a send ends on when it stops before finishing: it panicked, or the runtime
/// is shutting down. The internal-error banner's words for a stopped terminal send, which
/// the app checks.
pub const SEND_STOPPED: &str =
    "internal error: a terminal send stopped unexpectedly. Restart cmux-remote.";

/// How many lines of history a subscription asks for.
pub const DEFAULT_SUBSCRIPTION_LINES: usize = 120;

/// How many lines [`SurfaceStore::read_history`] asks for: the relay fork's default and
/// largest count.
pub const HISTORY_LINES: i64 = history::MAX_LINES;

/// Whether the relay serves `surface.read_history`, as far as the store knows. A Linux addition
/// that needs the relay fork (`docs/specs/0008-terminal-history.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HistorySupport {
    /// Not asked yet on this socket, or the last ask failed without an answer.
    #[default]
    Unknown,
    /// `host.capabilities` lists `terminal.history.v1`.
    Supported,
    /// `host.capabilities` answered without `terminal.history.v1`, or the probe or the read
    /// got `method_not_found`.
    Unsupported,
}

/// Why [`SurfaceStore::read_history`] returned no history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryError {
    /// The relay does not serve `surface.read_history`.
    Unsupported,
    /// The read failed. The text is the relay's error code or the kind of failure, never
    /// payload text.
    Failed(String),
}

impl HistoryError {
    fn failed(error: &RpcCallError) -> Self {
        HistoryError::Failed(error.rpc_code().unwrap_or(error.kind()).to_owned())
    }
}

/// Why the current selection epoch began: Swift's `TerminalGridEpochChangeReason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpochReason {
    /// A new grid replaced the old one.
    FullSnapshot,
    /// A diff cleared the screen.
    Clear,
}

/// The raw screen of the subscribed surface.
#[derive(Clone, PartialEq, Eq)]
pub struct TerminalScreen {
    /// Raw ANSI rows.
    pub rows: Vec<String>,
    /// Render-grid column count from the relay.
    pub cols: i64,
    /// Cursor position.
    pub cursor: CursorPos,
    /// Changes whenever a text selection on the old content would be meaningless:
    /// Swift's `selectionEpochID`.
    pub epoch: u64,
    /// Why the epoch last changed.
    pub epoch_reason: EpochReason,
}

impl fmt::Debug for TerminalScreen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TerminalScreen")
            .field("rows", &format_args!("<{} rows>", self.rows.len()))
            .field("cols", &self.cols)
            .field("cursor", &self.cursor)
            .field("epoch", &self.epoch)
            .field("epoch_reason", &self.epoch_reason)
            .finish()
    }
}

impl TerminalScreen {
    /// Swift's `CellGrid(cols:rows:)`.
    fn blank(cols: i64, rows: usize, epoch: u64) -> Self {
        Self {
            rows: vec![String::new(); rows],
            cols,
            cursor: CursorPos::new(0, 0),
            epoch,
            epoch_reason: EpochReason::FullSnapshot,
        }
    }

    /// Swift's `CellGrid.replaceRow`, with a growth guard. Returns false when the row was
    /// past the guard and skipped.
    fn replace_row(&mut self, y: i64, raw: &str) -> bool {
        let Ok(y) = usize::try_from(y) else {
            return true;
        };
        if y >= self.rows.len() {
            // Safety guard: Swift grows the grid to any index the relay names.
            if y >= MAX_ROWS {
                return false;
            }
            self.rows.resize(y + 1, String::new());
        }
        raw.clone_into(&mut self.rows[y]);
        true
    }
}

/// The input bar's status line: Swift's `TerminalInputStatus`. `Debug` prints the length of
/// a status text, never the text, since it can quote what was typed.
#[derive(Clone, PartialEq, Eq, Default)]
pub enum InputStatus {
    /// Nothing sent yet.
    #[default]
    Idle,
    /// A send is in flight.
    Sending,
    /// The last send succeeded.
    Sent(String),
    /// The last send failed.
    Failed(String),
}

impl fmt::Debug for InputStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InputStatus::Idle => f.write_str("Idle"),
            InputStatus::Sending => f.write_str("Sending"),
            InputStatus::Sent(text) => write!(f, "Sent(<{} bytes>)", text.len()),
            InputStatus::Failed(text) => write!(f, "Failed(<{} bytes>)", text.len()),
        }
    }
}

impl InputStatus {
    /// The text to show, if any.
    pub fn message(&self) -> Option<&str> {
        match self {
            InputStatus::Idle => None,
            InputStatus::Sending => Some("Sending…"),
            InputStatus::Sent(text) | InputStatus::Failed(text) => Some(text),
        }
    }

    /// Whether the last send failed.
    pub fn is_error(&self) -> bool {
        matches!(self, InputStatus::Failed(_))
    }
}

/// What the terminal view shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceState {
    /// The screen.
    pub screen: TerminalScreen,
    /// The relay revision of the screen.
    pub rev: i64,
    /// The subscribed surface.
    pub subscribed: Option<String>,
    /// The subscribed surface's workspace.
    pub subscribed_workspace_id: Option<String>,
    /// The input bar's status.
    pub input_status: InputStatus,
    /// Set when the relay rejected the subscription; the screen stays blank until a later
    /// subscribe succeeds.
    pub subscription_error: Option<String>,
}

struct Internal {
    state: SurfaceState,
    /// The surface released by the last unsubscribe while nothing new is subscribed; its
    /// in-flight frames must not repaint the cleared screen.
    released_surface_id: Option<String>,
    next_epoch: u64,
    /// Closes when the newest send's last input request has started, or the send ended.
    last_input: Option<oneshot::Receiver<()>>,
    /// Whether the relay serves `surface.read_history`.
    history_support: HistorySupport,
    /// Counts resubscribes and resets: a history read records what it learned about the relay
    /// only while this is what it was when the read started.
    history_generation: u64,
}

impl Internal {
    /// Forgets whether the relay serves history, and ends the generation that reads in flight
    /// belong to.
    fn forget_history_support(&mut self) {
        self.history_support = HistorySupport::Unknown;
        self.history_generation = self.history_generation.wrapping_add(1);
    }

    fn initial() -> Self {
        Self {
            state: SurfaceState {
                screen: TerminalScreen::blank(80, 24, 0),
                rev: 0,
                subscribed: None,
                subscribed_workspace_id: None,
                input_status: InputStatus::Idle,
                subscription_error: None,
            },
            released_surface_id: None,
            next_epoch: 1,
            last_input: None,
            history_support: HistorySupport::Unknown,
            history_generation: 0,
        }
    }

    fn epoch(&mut self) -> u64 {
        let epoch = self.next_epoch;
        self.next_epoch = self.next_epoch.wrapping_add(1);
        epoch
    }

    /// A blank grid of the current size, as Swift does when switching surfaces.
    fn blank_current(&mut self) {
        let cols = self.state.screen.cols;
        let rows = self.state.screen.rows.len();
        let epoch = self.epoch();
        self.state.screen = TerminalScreen::blank(cols, rows, epoch);
    }

    /// Swift's `acceptsFrame`: a rejected subscription stays blank, and only the
    /// subscribed surface (or, with none, anything but the released one) may paint.
    fn accepts_frame(&self, surface_id: &str) -> bool {
        if self.state.subscription_error.is_some() {
            return false;
        }
        match &self.state.subscribed {
            Some(subscribed) => surface_id == subscribed,
            None => self.released_surface_id.as_deref() != Some(surface_id),
        }
    }
}

/// The subscribed terminal surface: its screen, selection and input status.
#[derive(Clone)]
pub struct SurfaceStore {
    inner: Arc<Inner>,
}

struct Inner {
    rpc: Arc<dyn RpcDispatch>,
    notifier: ChangeNotifier,
    internal: Mutex<Internal>,
}

impl fmt::Debug for SurfaceStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let internal = lock(&self.inner.internal);
        f.debug_struct("SurfaceStore")
            .field("subscribed", &internal.state.subscribed)
            .field("rev", &internal.state.rev)
            .finish_non_exhaustive()
    }
}

impl SurfaceStore {
    /// A store that calls `rpc` and reports changes to `notifier`.
    pub fn new(rpc: Arc<dyn RpcDispatch>, notifier: ChangeNotifier) -> Self {
        Self {
            inner: Arc::new(Inner {
                rpc,
                notifier,
                internal: Mutex::new(Internal::initial()),
            }),
        }
    }

    /// A copy of the state.
    pub fn snapshot(&self) -> SurfaceState {
        lock(&self.inner.internal).state.clone()
    }

    /// Whether `other` is this store or one of its clones. A new store's epochs start over,
    /// so a reader that copies the screen tells a replaced store from the old one by this.
    /// Linux addition: Swift's views observe the one store they were given.
    pub fn same_store(&self, other: &SurfaceStore) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// Reads the state without copying it.
    pub fn read<R>(&self, f: impl FnOnce(&SurfaceState) -> R) -> R {
        f(&lock(&self.inner.internal).state)
    }

    fn update<R>(&self, f: impl FnOnce(&mut Internal) -> R) -> R {
        let result = f(&mut lock(&self.inner.internal));
        self.inner.notifier.notify();
        result
    }

    fn is_subscribed(&self, surface_id: &str) -> bool {
        self.read(|state| state.subscribed.as_deref() == Some(surface_id))
    }

    /// The selected workspace and surface, when both are set.
    fn selection(&self) -> Option<(String, String)> {
        self.read(|state| {
            Some((
                state.subscribed_workspace_id.clone()?,
                state.subscribed.clone()?,
            ))
        })
    }

    /// Sets the selection without calling the relay, as the Swift tests do by assigning
    /// `subscribed` and `subscribedWorkspaceId`.
    #[cfg(test)]
    pub(crate) fn set_selection(&self, workspace_id: Option<&str>, surface_id: Option<&str>) {
        self.update(|internal| {
            internal.state.subscribed_workspace_id = workspace_id.map(str::to_owned);
            internal.state.subscribed = surface_id.map(str::to_owned);
        });
    }

    /// Shows `surface_id`. The newest selection wins: the identity switches now, before the
    /// returned future runs, and a selection that a newer one replaced while it waited stops.
    /// The first request (the previous surface's unsubscribe, or else the subscription) is
    /// started now too.
    pub fn subscribe(&self, workspace_id: &str, surface_id: &str) -> BoxFuture<'static, ()> {
        // `Some(previous)` when the selection switched to `surface_id`.
        let switched = self.update(|internal| {
            let state = &mut internal.state;
            state.subscribed_workspace_id = Some(workspace_id.to_owned());
            if state.subscribed.as_deref() == Some(surface_id) {
                return None;
            }
            // Switch identity first, so neither the previous surface's screen nor its
            // error shows under the new selection.
            let previous = state.subscribed.replace(surface_id.to_owned());
            state.subscription_error = None;
            internal.blank_current();
            Some(previous)
        });
        let first = match switched {
            Some(Some(previous)) => First::Unsubscribe(self.unsubscribe(&previous)),
            _ => First::Subscription(self.request_subscription(workspace_id, surface_id)),
        };
        let store = self.clone();
        let workspace_id = workspace_id.to_owned();
        let surface_id = surface_id.to_owned();
        Box::pin(async move {
            let subscribed = match first {
                First::Unsubscribe(unsubscribe) => {
                    unsubscribe.await;
                    // A newer selection may have started while the unsubscribe was in flight.
                    if !store.is_subscribed(&surface_id) {
                        return;
                    }
                    store.request_subscription(&workspace_id, &surface_id).await
                }
                First::Subscription(subscription) => subscription.await,
            };
            if !subscribed {
                return;
            }
            store.focus_current_surface().await;
            store.request_full(&surface_id).await;
        })
    }

    /// Subscribes the current selection again, after a reconnect or a `cmux.reset`. Linux
    /// addition: it also forgets whether the relay serves `surface.read_history`, since the
    /// socket may now reach a relay restarted with another build.
    pub async fn resubscribe(&self) {
        self.update(Internal::forget_history_support);
        let Some((workspace_id, surface_id)) = self.selection() else {
            return;
        };
        if !self.request_subscription(&workspace_id, &surface_id).await {
            return;
        }
        self.focus_current_surface().await;
        self.request_full(&surface_id).await;
    }

    /// Starts `surface.subscribe`; the future records the answer when the selection is still
    /// `surface_id`, and says whether the subscription stands.
    fn request_subscription(
        &self,
        workspace_id: &str,
        surface_id: &str,
    ) -> BoxFuture<'static, bool> {
        let params = json!({
            "workspace_id": workspace_id,
            "surface_id": surface_id,
            "fps": 15,
            "lines": DEFAULT_SUBSCRIPTION_LINES,
        });
        let call = self.start("surface.subscribe", params);
        let store = self.clone();
        let surface_id = surface_id.to_owned();
        Box::pin(async move {
            let result = call.await.and_then(require_ok);
            store.subscription_answered(&surface_id, result)
        })
    }

    fn subscription_answered(
        &self,
        surface_id: &str,
        result: Result<RpcResponse, RpcCallError>,
    ) -> bool {
        self.update(|internal| {
            let state = &mut internal.state;
            if state.subscribed.as_deref() != Some(surface_id) {
                return false;
            }
            match result {
                Ok(_) => {
                    state.subscription_error = None;
                    true
                }
                Err(error) => {
                    let reason = error
                        .rpc_code()
                        .map_or_else(|| error.to_string(), str::to_owned);
                    state.subscription_error =
                        Some(format!("Couldn't open this terminal ({reason})"));
                    false
                }
            }
        })
    }

    /// Pins cmux's pane focus to the surface on screen, so key input lands there and not
    /// wherever the desktop window last focused. Errors are ignored.
    async fn focus_current_surface(&self) {
        let Some((workspace_id, surface_id)) = self.selection() else {
            return;
        };
        let _ = self
            .inner
            .rpc
            .call(
                "surface.focus",
                json!({"workspace_id": workspace_id, "surface_id": surface_id}),
            )
            .await;
    }

    /// Stops streaming `surface_id`. When it is the selection, the screen clears now and its
    /// late frames are dropped; the request starts now too. Errors are ignored.
    pub fn unsubscribe(&self, surface_id: &str) -> BoxFuture<'static, ()> {
        self.update(|internal| {
            if internal.state.subscribed.as_deref() == Some(surface_id) {
                internal.state.subscribed = None;
                internal.state.subscribed_workspace_id = None;
                internal.released_surface_id = Some(surface_id.to_owned());
                internal.blank_current();
            }
        });
        let call = self.start("surface.unsubscribe", json!({"surface_id": surface_id}));
        Box::pin(async move {
            let _ = call.await;
        })
    }

    /// Starts a call on the dispatch now, so it keeps its place among the calls after it.
    fn start(
        &self,
        method: &'static str,
        params: Value,
    ) -> BoxFuture<'static, Result<RpcResponse, RpcCallError>> {
        self.inner.rpc.clone().start(method, params)
    }

    /// Applies a push frame. A checksum mismatch, and (Linux additions) a frame that fails
    /// a safety guard, ask the relay for the screen again on the current tokio runtime.
    pub fn ingest(&self, frame: &PushFrame) {
        let resync = match frame {
            PushFrame::ScreenFull(frame) => self.ingest_full(frame),
            PushFrame::ScreenDiff(frame) => {
                self.ingest_diff(&frame.surface_id, frame.rev, &frame.ops)
            }
            PushFrame::ScreenChecksum(frame) => {
                let matches = self.read(|state| {
                    if state.subscribed.as_deref() != Some(frame.surface_id.as_str()) {
                        return true;
                    }
                    let screen = &state.screen;
                    hasher::hash_parts(&screen.rows, screen.cursor.x, screen.cursor.y) == frame.hash
                });
                (!matches).then(|| frame.surface_id.clone())
            }
            PushFrame::Event(_) | PushFrame::Ping(_) | PushFrame::Pong(_) => None,
        };
        if let Some(surface_id) = resync {
            self.spawn_request_full(surface_id);
        }
    }

    /// Linux addition: a `screen.*` frame that failed to decode means the screen may be
    /// stale, so the subscribed surface (or the frame's own, when readable) is read again.
    pub fn resync_after_malformed_frame(&self, surface_id: Option<&str>) {
        let target = self.read(|state| state.subscribed.clone());
        let Some(target) = target else { return };
        if surface_id.is_some_and(|id| id != target) {
            return;
        }
        let accepted = lock(&self.inner.internal).accepts_frame(&target);
        if accepted {
            self.spawn_request_full(target);
        }
    }

    fn ingest_full(&self, frame: &ScreenFull) -> Option<String> {
        let mut internal = lock(&self.inner.internal);
        if !internal.accepts_frame(&frame.surface_id) {
            return None;
        }
        // Swift traps on a negative `rowsCount` (a Swift bug fixed here); the other bounds
        // are safety guards. Each failure asks for the screen again.
        let rows_count = match usize::try_from(frame.rows_count) {
            Ok(n) if n <= MAX_ROWS && frame.cols >= 0 && frame.rows.len() <= MAX_ROWS => n,
            _ => return Some(frame.surface_id.clone()),
        };
        let screen = &internal.state.screen;
        if screen.cols != frame.cols
            || screen.rows.len() != rows_count
            || frame.rows.len() != rows_count
        {
            let epoch = internal.epoch();
            internal.state.screen = TerminalScreen::blank(frame.cols, rows_count, epoch);
        }
        for (index, row) in frame.rows.iter().enumerate() {
            internal
                .state
                .screen
                .replace_row(i64::try_from(index).unwrap_or(i64::MAX), row);
        }
        internal.state.screen.cursor = frame.cursor;
        internal.state.rev = frame.rev;
        drop(internal);
        self.inner.notifier.notify();
        None
    }

    fn ingest_diff(&self, surface_id: &str, rev: i64, ops: &[DiffOp]) -> Option<String> {
        let mut internal = lock(&self.inner.internal);
        if !internal.accepts_frame(surface_id) {
            return None;
        }
        let mut skipped = false;
        for op in ops {
            match op {
                DiffOp::Clear => {
                    internal
                        .state
                        .screen
                        .rows
                        .iter_mut()
                        .for_each(String::clear);
                    internal.state.screen.epoch = internal.epoch();
                    internal.state.screen.epoch_reason = EpochReason::Clear;
                }
                DiffOp::Row { y, text } => skipped |= !internal.state.screen.replace_row(*y, text),
                DiffOp::Cursor { x, y } => internal.state.screen.cursor = CursorPos::new(*x, *y),
            }
        }
        // Linux fix: a diff with a refused row is not the relay's screen at `rev`, so its
        // revision is not recorded; the resync this asks for brings the screen back.
        if !skipped {
            internal.state.rev = rev;
        }
        drop(internal);
        self.inner.notifier.notify();
        skipped.then(|| surface_id.to_owned())
    }

    fn spawn_request_full(&self, surface_id: String) {
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let store = self.clone();
            runtime.spawn(async move { store.request_full(&surface_id).await });
        }
    }

    /// Reads the surface's text and replaces the screen with it, unless the selection
    /// moved while the read was in flight. A failed read leaves the screen as it is, as in
    /// Swift; Linux also logs the error kind.
    ///
    /// Frames that land while the read is out are overwritten by it, as in Swift. The check,
    /// the build from the reply and the replacement run under one hold of the store lock,
    /// with no `await`, as Swift's main actor runs them without a break, so a frame that
    /// lands afterwards applies on top of the fresh screen.
    async fn request_full(&self, surface_id: &str) {
        let request = self.read(|state| {
            let workspace_id = state.subscribed_workspace_id.clone()?;
            let lines = state.screen.rows.len().max(DEFAULT_SUBSCRIPTION_LINES);
            Some((workspace_id, lines))
        });
        let Some((workspace_id, lines)) = request else {
            return;
        };
        let params = json!({
            "workspace_id": workspace_id,
            "surface_id": surface_id,
            "lines": lines,
        });
        let text = self
            .inner
            .rpc
            .call("surface.read_text", params)
            .await
            .and_then(unwrap_result)
            .and_then(|result| decode_read_text(&result));
        let text = match text {
            Ok(text) => text,
            Err(error) => {
                log::info!("surface.read_text resync failed: {}", error.kind());
                return;
            }
        };
        let mut internal = lock(&self.inner.internal);
        let state = &internal.state;
        if state.subscribed.as_deref() != Some(surface_id)
            || state.subscribed_workspace_id.as_deref() != Some(workspace_id.as_str())
        {
            return;
        }
        // Swift computes `rev + 1`, which traps at `Int.max`.
        let screen = read_text_screen(&text, state.rev.saturating_add(1));
        // Safety guard: no more rows than a `screen.full` may carry. Reading again would get
        // the same reply, so it is dropped like a failed read.
        if screen.rows.len() > MAX_ROWS {
            drop(internal);
            log::info!("surface.read_text resync dropped: more rows than a screen may hold");
            return;
        }
        let epoch = internal.epoch();
        internal.state.screen = TerminalScreen {
            rows: screen.rows,
            cols: screen.cols,
            cursor: screen.cursor,
            epoch,
            epoch_reason: EpochReason::FullSnapshot,
        };
        internal.state.rev = screen.rev;
        drop(internal);
        self.inner.notifier.notify();
    }

    /// Whether the relay serves `surface.read_history`, as far as the store knows.
    pub fn history_support(&self) -> HistorySupport {
        lock(&self.inner.internal).history_support
    }

    /// Reads up to [`HISTORY_LINES`] lines of `surface_id`'s scrollback with the relay fork's
    /// `surface.read_history`. Linux addition (`docs/specs/0008-terminal-history.md`).
    ///
    /// While support is unknown, the read first asks `host.capabilities` for
    /// `terminal.history.v1`. An answer without it, or `method_not_found` from the probe or the
    /// read, records the relay as unsupported, and later reads on the socket return
    /// [`HistoryError::Unsupported`] at once. Any other failure leaves support unknown, so the
    /// next read asks again. What a read learns is recorded only if no resubscribe or reset
    /// happened since it started. Safety guards: the result is validated on decode, at most
    /// `MAX_ROWS` rows are kept, the newest, and a reply for another surface is refused.
    ///
    /// # Errors
    ///
    /// [`HistoryError::Unsupported`] for a relay without the method, or
    /// [`HistoryError::Failed`] with the error code or kind.
    pub fn read_history(
        &self,
        workspace_id: &str,
        surface_id: &str,
    ) -> BoxFuture<'static, Result<TerminalHistoryResult, HistoryError>> {
        let store = self.clone();
        let generation = lock(&self.inner.internal).history_generation;
        let request = TerminalHistoryRequest {
            workspace_id: workspace_id.to_owned(),
            surface_id: surface_id.to_owned(),
            lines: Some(HISTORY_LINES),
        };
        Box::pin(async move {
            match store.history_support() {
                HistorySupport::Unsupported => return Err(HistoryError::Unsupported),
                HistorySupport::Unknown => store.ask_history_support(generation).await?,
                HistorySupport::Supported => {}
            }
            let result = call_remote(store.inner.rpc.as_ref(), &request).await;
            let mut history = match result {
                Ok(history) => history,
                Err(error) if error.rpc_code() == Some("method_not_found") => {
                    store.record_history_support(HistorySupport::Unsupported, generation);
                    return Err(HistoryError::Unsupported);
                }
                Err(error) => return Err(HistoryError::failed(&error)),
            };
            if history.surface_id != request.surface_id {
                return Err(HistoryError::failed(&RpcCallError::Decode(
                    "surface.read_history result names another surface".to_owned(),
                )));
            }
            cap_history_rows(&mut history);
            Ok(history)
        })
    }

    /// Asks `host.capabilities` whether the relay serves `surface.read_history`, and records
    /// the answer for `generation`. Only an answer without the capability, or
    /// `method_not_found`, counts as unsupported. Swift's `RemoteFileFeatureCoordinator`
    /// (`ios/CmuxRemote/Stores/RemoteFileFeatureCoordinator.swift:43-54`) reads any failure,
    /// a lost connection included, as no capabilities; here other failures are logged by kind
    /// and leave support unknown.
    async fn ask_history_support(&self, generation: u64) -> Result<(), HistoryError> {
        let support = match call_remote(self.inner.rpc.as_ref(), &HostCapabilitiesRequest {}).await
        {
            Ok(result) if result.supports_terminal_history_v1() => HistorySupport::Supported,
            Ok(_) => HistorySupport::Unsupported,
            Err(error) if error.rpc_code() == Some("method_not_found") => {
                HistorySupport::Unsupported
            }
            Err(error) => {
                log::info!("host.capabilities for history failed: {}", error.kind());
                return Err(HistoryError::failed(&error));
            }
        };
        self.record_history_support(support, generation);
        match support {
            HistorySupport::Supported => Ok(()),
            _ => Err(HistoryError::Unsupported),
        }
    }

    /// Records `support` unless a resubscribe or reset ended `generation`.
    fn record_history_support(&self, support: HistorySupport, generation: u64) {
        self.update(|internal| {
            if internal.history_generation == generation {
                internal.history_support = support;
            }
        });
    }

    /// Sets the support directly, for tests elsewhere in the crate.
    #[cfg(test)]
    pub(crate) fn set_history_support_for_test(&self, support: HistorySupport) {
        self.update(|internal| internal.history_support = support);
    }

    /// Sends text. The status reads `Sent <trimmed text>`, or `Sent text` when it is all
    /// whitespace. The status says Sending now, and the request starts now unless an
    /// earlier send's input has not gone out yet.
    ///
    /// # Errors
    ///
    /// The future returns the call's error, after setting the failed status.
    pub fn send_text(
        &self,
        workspace_id: &str,
        surface_id: &str,
        text: &str,
    ) -> BoxFuture<'static, Result<(), RpcCallError>> {
        let trimmed = text.trim();
        let message = if trimmed.is_empty() {
            "Sent text".to_owned()
        } else {
            format!("Sent {trimmed}")
        };
        let params = json!({"workspace_id": workspace_id, "surface_id": surface_id, "text": text});
        let mut turn = self.begin_input();
        let call = turn.request(None, "surface.send_text", params, true);
        Box::pin(async move {
            let result = call.await.and_then(require_ok).map(drop);
            turn.end(message, result)
        })
    }

    /// Sends a command as one line of text followed by Enter. Line breaks become spaces;
    /// an empty command sends Enter alone.
    ///
    /// # Errors
    ///
    /// The future returns the first failing call's error, after setting the failed status.
    pub fn submit_command(
        &self,
        workspace_id: &str,
        surface_id: &str,
        command: &str,
    ) -> BoxFuture<'static, Result<(), RpcCallError>> {
        let single_line = single_line(command.trim());
        if single_line.is_empty() {
            return self.send_key(workspace_id, surface_id, &Key::Enter);
        }
        let success = format!("Sent {single_line}");
        self.text_then_enter(workspace_id, surface_id, &single_line, false, success)
    }

    /// `sendOK` (`WorkspaceView.swift:743-754`): the text `OK`, then Enter once the text is
    /// accepted; a refused text sends no Enter. Swift bug fixed: Swift's two sends let a key
    /// typed while the text is out reach the relay between the text and its Enter. Here it is
    /// one send, so a later send waits until the Enter has started. The status ends as
    /// Swift's second send does: `Sent enter`, or the first failure.
    ///
    /// # Errors
    ///
    /// The future returns the first failing call's error, after setting the failed status.
    pub fn send_ok(
        &self,
        workspace_id: &str,
        surface_id: &str,
    ) -> BoxFuture<'static, Result<(), RpcCallError>> {
        let success = format!("Sent {}", Key::Enter.encode());
        self.text_then_enter(workspace_id, surface_id, "OK", true, success)
    }

    /// One send of `text`, then Enter once the text is accepted, with the key's
    /// `surface.focus` when `focus` (Swift's `sendKey`). Later sends wait until the Enter has
    /// started, or the send has ended.
    fn text_then_enter(
        &self,
        workspace_id: &str,
        surface_id: &str,
        text: &str,
        focus: bool,
        success: String,
    ) -> BoxFuture<'static, Result<(), RpcCallError>> {
        let text_params =
            json!({"workspace_id": workspace_id, "surface_id": surface_id, "text": text});
        let focus = focus.then(|| json!({"workspace_id": workspace_id, "surface_id": surface_id}));
        let key_params = json!({"workspace_id": workspace_id, "surface_id": surface_id, "key": Key::Enter.encode()});
        let mut turn = self.begin_input();
        let text = turn.request(None, "surface.send_text", text_params, false);
        Box::pin(async move {
            let result = match text.await.and_then(require_ok) {
                Ok(_) => turn
                    .request(focus, "surface.send_key", key_params, true)
                    .await
                    .and_then(require_ok)
                    .map(drop),
                Err(error) => Err(error),
            };
            turn.end(success, result)
        })
    }

    /// Sends one key. Focus is pinned first (errors ignored), because cmux only delivers
    /// the synthesized key event to the focused surface. The status says Sending, and the
    /// focus and key requests are queued back to back now, unless an earlier send's input
    /// has not gone out yet. Swift awaits the focus reply before it sends the key; the relay
    /// runs one connection's actions in strict FIFO order, each to completion
    /// (`Sources/RelayServer/WSActionQueue.swift:3`), so focus still lands first without the
    /// next key waiting a round trip for it.
    ///
    /// # Errors
    ///
    /// The future returns the `surface.send_key` error, after setting the failed status.
    pub fn send_key(
        &self,
        workspace_id: &str,
        surface_id: &str,
        key: &Key,
    ) -> BoxFuture<'static, Result<(), RpcCallError>> {
        let encoded = key.encode();
        let focus = json!({"workspace_id": workspace_id, "surface_id": surface_id});
        let params =
            json!({"workspace_id": workspace_id, "surface_id": surface_id, "key": encoded});
        let mut turn = self.begin_input();
        let key = turn.request(Some(focus), "surface.send_key", params, true);
        Box::pin(async move {
            let result = key.await.and_then(require_ok).map(drop);
            turn.end(format!("Sent {encoded}"), result)
        })
    }

    /// Swift's `dispatchInput` up to its first `await`: the status says Sending. The send
    /// also takes its turn behind the previous one.
    fn begin_input(&self) -> InputTurn {
        let (done, next) = oneshot::channel();
        let previous = self.update(|internal| {
            internal.state.input_status = InputStatus::Sending;
            internal.last_input.replace(next)
        });
        InputTurn {
            store: self.clone(),
            previous: still_waiting(previous),
            done: Some(done),
            ended: false,
        }
    }

    /// Forgets everything, on disconnect.
    pub fn reset(&self) {
        self.update(|internal| {
            let next_epoch = internal.next_epoch;
            let history_generation = internal.history_generation;
            *internal = Internal::initial();
            internal.next_epoch = next_epoch;
            internal.history_generation = history_generation;
            internal.forget_history_support();
            internal.blank_current();
        });
    }
}

/// Safety guard: keeps the newest `MAX_ROWS` rows of a history read, and recounts the
/// scrollback rows left as the relay does when it drops rows for its byte budget.
fn cap_history_rows(history: &mut TerminalHistoryResult) {
    let Some(dropped) = history.rows.len().checked_sub(MAX_ROWS).filter(|n| *n > 0) else {
        return;
    };
    history.rows.drain(..dropped);
    history.truncated = true;
    let dropped = i64::try_from(dropped).unwrap_or(i64::MAX);
    history.scrollback_rows = history
        .scrollback_rows
        .map(|rows| rows.saturating_sub(dropped).max(0));
}

/// The request a subscribe starts at once.
enum First {
    /// The previous surface's `surface.unsubscribe`.
    Unsubscribe(BoxFuture<'static, ()>),
    /// The new surface's `surface.subscribe`.
    Subscription(BoxFuture<'static, bool>),
}

/// One send's place in line (Linux fix). Swift starts each send's requests as its task
/// reaches them, so a text typed after a key can reach the relay while the key waits for its
/// focus reply, and lands first. A send's input requests (`surface.send_text`, and
/// `surface.send_key` with its `surface.focus`) start only after the previous send's last
/// one has, so input reaches the relay in the order it was typed. Only a submit's or OK's
/// Enter waits for a reply, its own text's, and later sends wait until that Enter has
/// started.
///
/// It also ends the status (Linux addition): Swift's `catch` always ends on `.failed`, and a
/// send that stops before it ends, by panicking or at shutdown, says [`SEND_STOPPED`]
/// instead of Sending forever.
struct InputTurn {
    store: SurfaceStore,
    /// Closes once the previous send's last input request has started.
    previous: Option<oneshot::Receiver<()>>,
    /// Dropped once this send's last input request has started, or the send stops.
    done: Option<oneshot::Sender<()>>,
    ended: bool,
}

impl InputTurn {
    /// Starts an input request in turn: now when the previous send's input has gone out,
    /// else once it has. A `focus` (its params) is queued just before it, and its reply is
    /// awaited and ignored, as Swift's `try?` does. After the `last` one, the next send may
    /// go.
    fn request(
        &mut self,
        focus: Option<Value>,
        method: &'static str,
        params: Value,
        last: bool,
    ) -> BoxFuture<'static, Result<RpcResponse, RpcCallError>> {
        let done = if last { self.done.take() } else { None };
        let store = self.store.clone();
        let start = move || {
            let focus = focus.map(|focus| store.start("surface.focus", focus));
            let call = store.start(method, params);
            drop(done);
            async move {
                if let Some(focus) = focus {
                    let _ = focus.await;
                }
                call.await
            }
        };
        match still_waiting(self.previous.take()) {
            None => Box::pin(start()),
            Some(previous) => Box::pin(async move {
                let _ = previous.await;
                start().await
            }),
        }
    }

    /// Records how the send ended, as Swift's `dispatchInput` does after its `await`.
    fn end(
        mut self,
        success: String,
        result: Result<(), RpcCallError>,
    ) -> Result<(), RpcCallError> {
        self.ended = true;
        self.store.update(|internal| {
            internal.state.input_status = match &result {
                Ok(()) => InputStatus::Sent(success),
                Err(error) => InputStatus::Failed(error.to_string()),
            };
        });
        result
    }
}

impl Drop for InputTurn {
    fn drop(&mut self) {
        if self.ended {
            return;
        }
        self.store.update(|internal| {
            if internal.state.input_status == InputStatus::Sending {
                internal.state.input_status = InputStatus::Failed(SEND_STOPPED.to_owned());
            }
        });
    }
}

/// The previous send's signal, while its last input request has yet to start.
fn still_waiting(previous: Option<oneshot::Receiver<()>>) -> Option<oneshot::Receiver<()>> {
    previous.and_then(|mut previous| match previous.try_recv() {
        Err(TryRecvError::Empty) => Some(previous),
        _ => None,
    })
}

/// Swift's `trimmed.map { $0.isNewline ? " " : String($0) }.joined()`. `Character` is a
/// grapheme cluster, so `\r\n` is one newline and becomes one space.
fn single_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push(' ');
            }
            '\n' | '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}
