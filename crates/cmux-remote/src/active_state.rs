//! What the ACTIVE view reads, and the flows that move it between surfaces.
//!
//! Ported from `Workspace/WorkspaceView.swift`: its `@State` and the functions that drive the
//! stores. What the stores own (the subscribed screen, the input status, the subscription
//! error, the battery) is cmux-client's state, copied in each frame by [`crate::wiring`];
//! [`TerminalSurface`] adds the parsed grid. Swift awaits each store call inside the view;
//! here a flow returns the [`UiAction`]s to run, and the wiring reports each result back
//! through the matching method, which returns the next actions.

use std::fmt;
use std::time::Duration;

use cmux_client::stores::{
    EpochReason, HistoryError, HistorySupport, HostBatteryState, InputStatus, SurfaceState,
    TerminalScreen,
};
use cmux_proto::diff::DiffApplyError;
use cmux_proto::history::TerminalHistoryResult;
use cmux_proto::{CursorPos, DiffOp, Key, Screen};
use cmux_term::CellGrid;

use crate::composer::{self, CommandComposer, LiveInputAction, TerminalInputMode};
use crate::view_model::{SurfaceRow, TypedText, UiAction, WorkspacesState};

/// The error a send gets with no surface on screen (`TerminalInputError.noActiveSurface`).
const NO_ACTIVE_SURFACE: &str = "Select a workspace surface before sending input.";

/// The error a close of the only surface gets.
const LAST_SURFACE: &str = "Cannot close the last surface.";

/// The status line after a history read found no scrollback: a full-screen app on the
/// alternate screen, or a terminal with nothing scrolled off yet.
pub const NO_SCROLLBACK: &str = "No scrollback for this terminal";

/// How long after a history read that showed nothing, because it found no scrollback or
/// failed, the same surface is not read again. Each wheel tick at the top of the live terminal
/// asks for history, and a full-screen app redraws often, so without it every tick would read
/// again.
pub const HISTORY_RETRY_COOLDOWN: Duration = Duration::from_secs(5);

/// An egui time (seconds since the app started) as a duration; a time that is not finite
/// and positive counts as zero.
fn egui_instant(seconds: f64) -> Duration {
    Duration::try_from_secs_f64(seconds).unwrap_or_default()
}

/// How the command deck is laid out (`WorkspaceAccessoryLayout`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceAccessoryLayout {
    /// The composer, the controls, the feedback, and two rows of keys, stacked.
    Stacked,
    /// One row with the composer and the controls, and one row with all fourteen keys.
    PadLandscape,
}

impl WorkspaceAccessoryLayout {
    /// The deck for a `width` by `height` container. Only an iPad (here, the regular size
    /// class) at least 700 pt wide and wider than tall gets the landscape deck.
    pub fn resolve(width: f32, height: f32, is_pad: bool) -> Self {
        if is_pad && width >= 700.0 && width > height {
            Self::PadLandscape
        } else {
            Self::Stacked
        }
    }
}

/// The battery badge's glyph, named after its SF Symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryIcon {
    /// `battery.100.bolt`: charging.
    Bolt,
    /// `battery.0`: no percent.
    Empty,
    /// `battery.100`: 75 to 100.
    Full,
    /// `battery.50`: 35 to 74.
    Half,
    /// `battery.25`: below 35.
    Quarter,
}

/// The badge glyph for `battery` (`batteryIcon`, `WorkspaceView.swift:1091`).
pub fn battery_icon(battery: &HostBatteryState) -> BatteryIcon {
    if battery.is_charging == Some(true) {
        return BatteryIcon::Bolt;
    }
    match battery.percent {
        None => BatteryIcon::Empty,
        Some(75..=100) => BatteryIcon::Full,
        Some(35..=74) => BatteryIcon::Half,
        Some(_) => BatteryIcon::Quarter,
    }
}

/// What the terminal reads from `SurfaceStore`: the store's state, with its raw rows parsed
/// into a [`CellGrid`]. The wiring calls [`TerminalSurface::sync`] each frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalSurface {
    /// `subscribed`.
    pub subscribed: Option<String>,
    /// `subscribedWorkspaceId`.
    pub subscribed_workspace_id: Option<String>,
    /// `grid`, parsed from the store's rows.
    pub grid: CellGrid,
    /// `rev`.
    pub rev: i64,
    /// `subscriptionError`: the relay refused the subscription; the grid stays blank.
    pub subscription_error: Option<String>,
    /// `inputStatus`.
    pub input_status: InputStatus,
    /// The store screen the grid shows. `None` before the first sync and after
    /// [`TerminalSurface::invalidate`].
    synced: Option<SyncedScreen>,
    /// The last store screen the grid refused, so the refusal is logged once.
    refused: Option<SyncedScreen>,
}

/// What [`TerminalSurface::sync`] compares to decide whether the grid needs work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SyncedScreen {
    epoch: u64,
    rev: i64,
    cursor: CursorPos,
    cols: i64,
    rows: usize,
}

impl SyncedScreen {
    fn of(state: &SurfaceState) -> Self {
        Self {
            epoch: state.screen.epoch,
            rev: state.rev,
            cursor: state.screen.cursor,
            cols: state.screen.cols,
            rows: state.screen.rows.len(),
        }
    }
}

impl Default for TerminalSurface {
    fn default() -> Self {
        Self {
            subscribed: None,
            subscribed_workspace_id: None,
            grid: CellGrid::new(80, 24),
            rev: 0,
            subscription_error: None,
            input_status: InputStatus::Idle,
            synced: None,
            refused: None,
        }
    }
}

impl TerminalSurface {
    /// A surface showing `state`.
    pub fn from_store(state: &SurfaceState) -> Self {
        let mut surface = Self::default();
        surface.sync(state);
        surface
    }

    /// Copies `state`. The grid is rebuilt, with a fresh selection epoch, when the store's
    /// screen epoch or column count differs from the one it shows, or its rows shrank. When
    /// only the revision or the cursor moved, the rows that differ and the cursor are applied
    /// as one diff, so the epoch and the selection stay. Otherwise nothing is parsed. A
    /// screen the grid refuses is not marked shown, so the next sync tries again against what
    /// the grid holds.
    pub fn sync(&mut self, state: &SurfaceState) {
        self.subscribed.clone_from(&state.subscribed);
        self.subscribed_workspace_id
            .clone_from(&state.subscribed_workspace_id);
        self.rev = state.rev;
        self.subscription_error
            .clone_from(&state.subscription_error);
        // Copied only when it changed: a derived `clone_from` would allocate the status text on
        // every frame.
        if self.input_status != state.input_status {
            self.input_status = state.input_status.clone();
        }
        let source = SyncedScreen::of(state);
        let applied = match self.synced {
            Some(shown) if shown == source => return,
            Some(shown)
                if shown.epoch == source.epoch
                    && shown.cols == source.cols
                    && shown.rows <= source.rows =>
            {
                self.apply_changes(&state.screen)
            }
            _ => self.rebuild(&state.screen),
        };
        match applied {
            Ok(()) => {
                self.synced = Some(source);
                self.refused = None;
            }
            // Logged once per screen, since every frame tries it again.
            Err(error) if self.refused != Some(source) => {
                log::warn!("the terminal grid refused the store's screen: {error}");
                self.refused = Some(source);
            }
            Err(_) => {}
        }
    }

    /// Makes the next [`TerminalSurface::sync`] rebuild the grid. Call it when the store was
    /// replaced: a new store's epochs start over.
    pub fn invalidate(&mut self) {
        self.synced = None;
    }

    /// A new grid for `screen`, as Swift builds one for a new epoch. A `clear` epoch keeps its
    /// reason.
    fn rebuild(&mut self, screen: &TerminalScreen) -> Result<(), DiffApplyError> {
        let rows = i64::try_from(screen.rows.len()).unwrap_or(i64::MAX);
        self.grid = CellGrid::new(screen.cols, rows);
        if screen.epoch_reason == EpochReason::Clear {
            self.grid.clear();
        }
        self.apply_changes(screen)
    }

    /// Writes the rows that differ from the grid's, and the cursor, as one diff. A refused
    /// diff leaves the grid as it was.
    fn apply_changes(&mut self, screen: &TerminalScreen) -> Result<(), DiffApplyError> {
        let shown = self.grid.raw_rows();
        let mut ops: Vec<DiffOp> = (0_i64..)
            .zip(&screen.rows)
            .zip(shown.iter().map(Some).chain(std::iter::repeat(None)))
            .filter(|((_, row), old)| *old != Some(*row))
            .map(|((y, row), _)| DiffOp::Row {
                y,
                text: row.clone(),
            })
            .collect();
        ops.push(DiffOp::Cursor {
            x: screen.cursor.x,
            y: screen.cursor.y,
        });
        // The store keeps at most `MAX_ROWS` rows, so the grid takes every diff it builds.
        self.grid.apply_diff(&ops)
    }
}

/// `fallbackSurface(afterClosing:in:)`: the surface to show after closing `surface_id`, the
/// next one, or the previous one when it was last.
fn fallback_surface<'a>(surface_id: &str, surfaces: &'a [SurfaceRow]) -> Option<&'a SurfaceRow> {
    let first_other = || surfaces.iter().find(|s| s.id != surface_id);
    let Some(index) = surfaces.iter().position(|s| s.id == surface_id) else {
        return first_other();
    };
    let fallback = if index + 1 < surfaces.len() {
        index + 1
    } else {
        index.checked_sub(1)?
    };
    let candidate = surfaces.get(fallback)?;
    if candidate.id == surface_id {
        first_other()
    } else {
        Some(candidate)
    }
}

/// The surface a close shows once the list is refreshed (`nextSurface`): the fallback the
/// close worked out, if the list still has it, else the first surface.
fn surface_after_close<'a>(
    workspaces: &'a WorkspacesState,
    workspace_id: &str,
    fallback_id: Option<&str>,
) -> Option<&'a SurfaceRow> {
    let refreshed = workspaces.surfaces(workspace_id);
    fallback_id
        .and_then(|id| refreshed.iter().find(|s| s.id == id))
        .or_else(|| refreshed.first())
}

/// Where a flow waiting on `refreshSurfaces` picks up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AfterRefresh {
    /// The rest of `.task`: consume the preferred surface, then refresh the battery.
    Appear,
    /// The rest of the `selectedId` change: consume the preferred surface.
    Switch,
}

/// A close in flight, with what `closeSurface` worked out before awaiting.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingClose {
    workspace_id: String,
    surface_id: String,
    closing_active_surface: bool,
    fallback_id: Option<String>,
}

/// The terminal's history view: a desktop addition that needs the relay fork
/// (`docs/specs/0008-terminal-history.md`). `Debug` prints the row count, never the rows.
#[derive(Clone, PartialEq, Eq, Default)]
pub enum HistoryView {
    /// The live terminal.
    #[default]
    Live,
    /// The live terminal, with a `surface.read_history` out for `surface_id`.
    Loading {
        /// The read's id; only its answer is shown.
        read_id: u64,
        /// The surface being read.
        surface_id: String,
        /// When the read was asked for, as egui time.
        asked_at: Duration,
    },
    /// `surface_id`'s history, parsed, in place of the live terminal.
    Showing {
        /// The surface the history is of.
        surface_id: String,
        /// The history rows, oldest first, with no cursor.
        grid: CellGrid,
        /// Rows were cut from the oldest end, by the relay or the client's row cap.
        truncated: bool,
    },
}

impl fmt::Debug for HistoryView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HistoryView::Live => f.write_str("Live"),
            HistoryView::Loading {
                read_id,
                surface_id,
                asked_at,
            } => f
                .debug_struct("Loading")
                .field("read_id", read_id)
                .field("surface_id", surface_id)
                .field("asked_at", asked_at)
                .finish(),
            HistoryView::Showing {
                surface_id,
                grid,
                truncated,
            } => f
                .debug_struct("Showing")
                .field("surface_id", surface_id)
                .field("grid", &format_args!("<{} rows>", grid.row_count()))
                .field("truncated", truncated)
                .finish(),
        }
    }
}

/// A history read that showed nothing. Its surface is not read again until
/// [`HISTORY_RETRY_COOLDOWN`] has passed since the read was asked for and, after a read that
/// found no scrollback, until the surface has new output too.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RetryHold {
    surface_id: String,
    /// When the read was asked for, as egui time.
    asked_at: Duration,
    /// The surface's revision when a no-scrollback answer came; `None` after a failure.
    rev: Option<i64>,
}

/// What the status line says about the last history read (a desktop addition).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryMessage {
    /// The read failed; the full status text, which never quotes rows.
    Failed(String),
    /// The read found no scrollback ([`NO_SCROLLBACK`]).
    NoScrollback,
}

impl HistoryMessage {
    /// The status line text.
    pub fn text(&self) -> &str {
        match self {
            HistoryMessage::Failed(text) => text,
            HistoryMessage::NoScrollback => NO_SCROLLBACK,
        }
    }

    /// Whether the status line shows it as an error.
    pub fn is_error(&self) -> bool {
        matches!(self, HistoryMessage::Failed(_))
    }
}

/// `WorkspaceView`'s `@State` that store results update. It starts fresh each time ACTIVE
/// appears ([`ActiveState::appear`]), as SwiftUI rebuilds the view.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct ActiveViewState {
    /// `activeWorkspaceId`.
    pub active_workspace_id: Option<String>,
    /// `activeSurfaceId`.
    pub active_surface_id: Option<String>,
    /// `composer`.
    pub composer: CommandComposer,
    /// `inputMode`.
    pub input_mode: TerminalInputMode,
    /// `liveInputEcho`.
    pub live_input_echo: String,
    /// `scrollToBottomRequest`: the terminal scrolls to the bottom when it changes.
    pub scroll_to_bottom_request: u64,
    /// `surfaceActionInFlight`: a create or close is running.
    pub surface_action_in_flight: bool,
    /// `surfaceActionError`.
    pub surface_action_error: Option<String>,
    /// The history view (a desktop addition).
    pub history: HistoryView,
    /// What the status line says about the last history read (a desktop addition).
    pub history_message: Option<HistoryMessage>,
    /// The last history read that showed nothing (a desktop addition).
    retry_hold: Option<RetryHold>,
    /// The `selectedId` the last frame saw, for its `onChange`.
    observed_selected_id: Option<String>,
    /// The `preferredSurfaceId` the last frame saw, for its `onChange`.
    observed_preferred_id: Option<String>,
    /// A first-surface subscription waiting for its workspace's surface list.
    awaiting_surfaces: Option<(String, AfterRefresh)>,
    /// A close waiting for its result.
    pending_close: Option<PendingClose>,
    /// The create or close clears `surface_action_in_flight` when its subscription returns.
    release_on_subscribe: bool,
    /// The close clears `surface_action_in_flight` when its unsubscribe returns too.
    release_on_unsubscribe: bool,
}

impl fmt::Debug for ActiveViewState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ActiveViewState")
            .field("active_workspace_id", &self.active_workspace_id)
            .field("active_surface_id", &self.active_surface_id)
            .field("composer", &self.composer)
            .field("input_mode", &self.input_mode)
            .field(
                "live_input_echo",
                &format_args!("<{} bytes>", self.live_input_echo.len()),
            )
            .field("scroll_to_bottom_request", &self.scroll_to_bottom_request)
            .field("surface_action_in_flight", &self.surface_action_in_flight)
            .field("surface_action_error", &self.surface_action_error)
            .field("history", &self.history)
            .field("history_message", &self.history_message)
            .finish_non_exhaustive()
    }
}

/// Everything the ACTIVE view reads.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ActiveState {
    /// The view's own state.
    pub view: ActiveViewState,
    /// From `SurfaceStore`, copied each frame.
    pub surface: TerminalSurface,
    /// From `HostStatusStore`, copied each frame.
    pub battery: HostBatteryState,
    /// From `SurfaceStore`, copied each frame: whether the relay serves terminal history.
    pub history_support: HistorySupport,
    /// The id of the last history read asked for. It lives outside `view`, which starts
    /// fresh each time ACTIVE appears, so an answer from an earlier appearance never matches.
    history_read_id: u64,
    /// `ContentView.requestedSurfaceId`: a surface to show once ACTIVE has the workspace, set
    /// when a notification is opened (M5).
    pub preferred_surface_id: Option<String>,
    /// Closes out, kept when ACTIVE appears again (Linux fix): a new view does not pick a
    /// surface being closed, and a close that returns to a gone view still moves the store
    /// off the closed surface.
    closes_in_flight: Vec<CloseInFlight>,
}

/// A close the view started, with the fallback it worked out before awaiting.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CloseInFlight {
    workspace_id: String,
    surface_id: String,
    fallback_id: Option<String>,
}

impl ActiveState {
    // MARK: lifecycle

    /// ACTIVE appeared: fresh `@State`, then `.task` (subscribe the first surface, consume the
    /// preferred surface, refresh the battery).
    pub fn appear(&mut self, workspaces: &WorkspacesState) -> Vec<UiAction> {
        self.view = ActiveViewState {
            observed_selected_id: workspaces.selected_id.clone(),
            observed_preferred_id: self.preferred_surface_id.clone(),
            ..ActiveViewState::default()
        };
        let mut actions = Vec::new();
        if self.subscribe_first_surface_if_needed(workspaces, AfterRefresh::Appear, &mut actions) {
            self.after_refresh(workspaces, AfterRefresh::Appear, &mut actions);
        }
        actions
    }

    /// Runs the `onChange` handlers for `selectedId` and `preferredSurfaceId`. Call it each
    /// frame ACTIVE is shown.
    pub fn observe(&mut self, workspaces: &WorkspacesState) -> Vec<UiAction> {
        let mut actions = Vec::new();
        if workspaces.selected_id != self.view.observed_selected_id {
            self.view
                .observed_selected_id
                .clone_from(&workspaces.selected_id);
            if self.switch_workspace(workspaces, &mut actions) {
                self.consume_preferred_surface_if_needed(workspaces, &mut actions);
            }
        }
        if self.preferred_surface_id != self.view.observed_preferred_id {
            self.consume_preferred_surface_if_needed(workspaces, &mut actions);
        }
        self.view
            .observed_preferred_id
            .clone_from(&self.preferred_surface_id);
        actions
    }

    /// A `RefreshSurfaces` returned.
    pub fn surfaces_refreshed(
        &mut self,
        workspaces: &WorkspacesState,
        workspace_id: &str,
    ) -> Vec<UiAction> {
        let mut actions = Vec::new();
        let Some((waiting, then)) = self.view.awaiting_surfaces.take() else {
            return actions;
        };
        if waiting != workspace_id {
            self.view.awaiting_surfaces = Some((waiting, then));
            return actions;
        }
        if workspaces.selected_id.as_deref() == Some(workspace_id)
            && let Some(first) = workspaces.surfaces(workspace_id).first()
        {
            self.show(workspace_id, &first.id, &mut actions);
        }
        self.after_refresh(workspaces, then, &mut actions);
        actions
    }

    /// A `SubscribeSurface` returned: pin the terminal to the bottom. Linux: a history view
    /// the user scrolled into stays; the live terminal is at the bottom when they return.
    pub fn subscribe_finished(&mut self) {
        self.pin_to_bottom();
        if std::mem::take(&mut self.view.release_on_subscribe) {
            self.release_when_done();
        }
    }

    /// An `UnsubscribeSurface` returned.
    pub fn unsubscribe_finished(&mut self) {
        if std::mem::take(&mut self.view.release_on_unsubscribe) {
            self.release_when_done();
        }
    }

    /// Clears `surface_action_in_flight` once no round trip of the create or close is out,
    /// as Swift's `defer` does after the last `await`.
    fn release_when_done(&mut self) {
        if !self.view.release_on_subscribe && !self.view.release_on_unsubscribe {
            self.view.surface_action_in_flight = false;
        }
    }

    /// The scroll-to-bottom button (`scrollToBottomRequest &+= 1`). Linux: it also leaves the
    /// history view, since the bottom it scrolls to is the live terminal's.
    pub fn request_scroll_to_bottom(&mut self) {
        self.view.history = HistoryView::Live;
        self.pin_to_bottom();
    }

    /// `scrollToBottomRequest &+= 1`: the live terminal scrolls to its bottom.
    fn pin_to_bottom(&mut self) {
        self.view.scroll_to_bottom_request = self.view.scroll_to_bottom_request.wrapping_add(1);
    }

    // MARK: history (a desktop addition, docs/specs/0008-terminal-history.md)

    /// The user scrolled up past the top of the live terminal at `now` (egui seconds): read
    /// the shown surface's history, unless the relay is known not to serve it, a read is out,
    /// history is showing, or a [`RetryHold`] keeps the surface back.
    pub fn request_history(&mut self, now: f64) -> Vec<UiAction> {
        let now = egui_instant(now);
        if self.history_support == HistorySupport::Unsupported
            || self.view.history != HistoryView::Live
        {
            return Vec::new();
        }
        let (Some(workspace_id), Some(surface_id)) = (
            self.view.active_workspace_id.clone(),
            self.view.active_surface_id.clone(),
        ) else {
            return Vec::new();
        };
        if self.view.retry_hold.as_ref().is_some_and(|hold| {
            hold.surface_id == surface_id
                && (now.saturating_sub(hold.asked_at) < HISTORY_RETRY_COOLDOWN
                    || hold.rev == Some(self.surface.rev))
        }) {
            return Vec::new();
        }
        self.history_read_id = self.history_read_id.wrapping_add(1);
        self.view.history_message = None;
        self.view.history = HistoryView::Loading {
            read_id: self.history_read_id,
            surface_id: surface_id.clone(),
            asked_at: now,
        };
        vec![UiAction::ReadHistory {
            workspace_id,
            surface_id,
            read_id: self.history_read_id,
        }]
    }

    /// The `ReadHistory` with `read_id` returned. It counts only while that read is still the
    /// one waited for. History shows when it holds rows beyond the live terminal's (see
    /// [`ActiveState::has_scrollback`]); a read that found none leaves the terminal live with
    /// [`NO_SCROLLBACK`], and a failed one with the reason, both behind a [`RetryHold`]. A
    /// relay without history leaves the terminal live with no message.
    pub fn history_finished(
        &mut self,
        read_id: u64,
        result: Result<TerminalHistoryResult, HistoryError>,
    ) {
        let (surface_id, asked_at) = match &self.view.history {
            HistoryView::Loading {
                read_id: waiting,
                surface_id,
                asked_at,
            } if *waiting == read_id => (surface_id.clone(), *asked_at),
            _ => return,
        };
        self.view.history = HistoryView::Live;
        let history = match result {
            Ok(history) => history,
            Err(HistoryError::Unsupported) => return,
            Err(HistoryError::Failed(reason)) => {
                self.history_failed(
                    format!("Couldn't load history ({reason})"),
                    surface_id,
                    asked_at,
                );
                return;
            }
        };
        match self.has_scrollback(&surface_id, &history) {
            Some(true) => {}
            Some(false) => {
                self.view.history_message = Some(HistoryMessage::NoScrollback);
                self.view.retry_hold = Some(RetryHold {
                    surface_id,
                    asked_at,
                    rev: Some(self.surface.rev),
                });
                return;
            }
            None => return,
        }
        let screen = Screen {
            rev: 0,
            rows: history.rows,
            cols: history.cols,
            // A snapshot has no live cursor; `-1, -1` hides it.
            cursor: CursorPos::new(-1, -1),
        };
        match CellGrid::from_screen(&screen) {
            Ok(grid) => {
                self.view.history = HistoryView::Showing {
                    surface_id,
                    grid,
                    truncated: history.truncated,
                };
            }
            Err(error) => {
                log::warn!("the history grid refused the read: {error}");
                self.history_failed(
                    "Couldn't load history (unexpected result)".to_owned(),
                    surface_id,
                    asked_at,
                );
            }
        }
    }

    /// Whether `history` holds rows beyond the live terminal's, or `None` when that cannot be
    /// told yet. Rows cut from the oldest end mean yes. Otherwise the relay's scrollback count
    /// decides; a plain-text answer has none (spec 0008, Limits), so its row count is compared
    /// with the live terminal's, which needs the store's screen to be `surface_id`'s.
    fn has_scrollback(&self, surface_id: &str, history: &TerminalHistoryResult) -> Option<bool> {
        if history.truncated {
            return Some(true);
        }
        match history.scrollback_rows {
            Some(rows) => Some(rows > 0),
            None if self.screen_shows(surface_id) => {
                Some(history.rows.len() > self.surface.grid.row_count())
            }
            None => None,
        }
    }

    /// Whether the store's screen is `surface_id`'s content: subscribed to it, and not the
    /// blank grid a switch leaves until the first snapshot lands.
    fn screen_shows(&self, surface_id: &str) -> bool {
        self.surface.subscribed.as_deref() == Some(surface_id)
            && self
                .surface
                .grid
                .raw_rows()
                .iter()
                .any(|row| !row.is_empty())
    }

    /// A history read of `surface_id` asked for at `asked_at` failed with `message`.
    fn history_failed(&mut self, message: String, surface_id: String, asked_at: Duration) {
        self.view.history_message = Some(HistoryMessage::Failed(message));
        self.view.retry_hold = Some(RetryHold {
            surface_id,
            asked_at,
            rev: None,
        });
    }

    /// Back to the live terminal, scrolled to the bottom. Does nothing when it is live.
    pub fn leave_history(&mut self) {
        if self.view.history != HistoryView::Live {
            self.request_scroll_to_bottom();
        }
    }

    /// Whether the view shows that history is loading: only while a read is out on a relay
    /// known to serve history, so a relay without it shows nothing new.
    pub fn history_loading(&self) -> bool {
        matches!(self.view.history, HistoryView::Loading { .. })
            && self.history_support == HistorySupport::Supported
    }

    /// The history grid, while the history view shows the active surface's history.
    pub fn history_grid(&self) -> Option<&CellGrid> {
        match &self.view.history {
            HistoryView::Showing {
                surface_id, grid, ..
            } if self.view.active_surface_id.as_deref() == Some(surface_id.as_str()) => Some(grid),
            _ => None,
        }
    }

    /// Whether the shown history had rows cut from its oldest end.
    pub fn history_truncated(&self) -> bool {
        self.history_grid().is_some()
            && matches!(
                self.view.history,
                HistoryView::Showing {
                    truncated: true,
                    ..
                }
            )
    }

    /// No surface is shown any more: clears the active surface id and ends the history view
    /// and its message, which belong to the surface that went.
    fn clear_active_surface(&mut self) -> Option<String> {
        self.view.history = HistoryView::Live;
        self.view.history_message = None;
        self.view.active_surface_id.take()
    }

    // MARK: surfaces

    /// A surface chip was tapped (`selectSurface`).
    pub fn select_surface(&mut self, workspace_id: &str, surface_id: &str) -> Vec<UiAction> {
        self.view.surface_action_error = None;
        let mut actions = Vec::new();
        self.show(workspace_id, surface_id, &mut actions);
        actions
    }

    /// A surface was picked in the drawer. The caller also runs [`UiAction::PickSurface`],
    /// which selects the workspace and marks it seen.
    pub fn pick_surface(&mut self, workspace_id: &str, surface_id: &str) -> Vec<UiAction> {
        self.select_surface(workspace_id, surface_id)
    }

    /// The new-surface chip (`createSurface`).
    pub fn create_surface(&mut self, workspace_id: &str) -> Vec<UiAction> {
        if self.view.surface_action_in_flight {
            return Vec::new();
        }
        self.view.surface_action_error = None;
        self.view.surface_action_in_flight = true;
        vec![UiAction::CreateSurface {
            workspace_id: workspace_id.to_owned(),
        }]
    }

    /// A `CreateSurface` returned the new surface's id, or an error. On success the workspace
    /// is selected in the store, then the surface is shown.
    pub fn surface_created(
        &mut self,
        workspace_id: &str,
        result: Result<String, String>,
    ) -> Vec<UiAction> {
        let mut actions = Vec::new();
        match result {
            Ok(surface_id) => {
                actions.push(UiAction::SetSelectedWorkspace {
                    workspace_id: workspace_id.to_owned(),
                });
                self.preferred_surface_id = None;
                self.show(workspace_id, &surface_id, &mut actions);
                self.view.release_on_subscribe = true;
            }
            Err(error) => {
                self.view.surface_action_error = Some(error);
                self.view.surface_action_in_flight = false;
            }
        }
        actions
    }

    /// The close confirmation was accepted (`closeSurface`).
    pub fn close_surface(
        &mut self,
        workspaces: &WorkspacesState,
        surface_id: &str,
    ) -> Vec<UiAction> {
        if self.view.surface_action_in_flight {
            return Vec::new();
        }
        let Some(workspace_id) = current_workspace(workspaces) else {
            return Vec::new();
        };
        let surfaces = workspaces.surfaces(workspace_id);
        if surfaces.len() <= 1 {
            self.view.surface_action_error = Some(LAST_SURFACE.to_owned());
            return Vec::new();
        }
        let fallback_id = fallback_surface(surface_id, surfaces).map(|s| s.id.clone());
        self.closes_in_flight.push(CloseInFlight {
            workspace_id: workspace_id.to_owned(),
            surface_id: surface_id.to_owned(),
            fallback_id: fallback_id.clone(),
        });
        self.view.pending_close = Some(PendingClose {
            workspace_id: workspace_id.to_owned(),
            surface_id: surface_id.to_owned(),
            closing_active_surface: self.view.active_workspace_id.as_deref() == Some(workspace_id)
                && self.view.active_surface_id.as_deref() == Some(surface_id),
            fallback_id,
        });
        self.view.surface_action_error = None;
        self.view.surface_action_in_flight = true;
        vec![UiAction::CloseSurface {
            workspace_id: workspace_id.to_owned(),
            surface_id: surface_id.to_owned(),
        }]
    }

    /// A `CloseSurface` returned. `workspaces` holds the refreshed surface list.
    ///
    /// The in-flight flag clears once the unsubscribe of the closed surface and the
    /// subscription of the next one have both returned, or now when neither is sent, as
    /// Swift's `defer` runs after both `await`s (`WorkspaceView.swift:806-833`).
    pub fn surface_closed(
        &mut self,
        workspaces: &WorkspacesState,
        result: Result<(), String>,
    ) -> Vec<UiAction> {
        let mut actions = Vec::new();
        let Some(close) = self.view.pending_close.take() else {
            return actions;
        };
        self.end_close(&close.surface_id);
        if let Err(error) = result {
            self.view.surface_action_error = Some(error);
            self.view.surface_action_in_flight = false;
            return actions;
        }
        if self.surface.subscribed.as_deref() == Some(close.surface_id.as_str()) {
            actions.push(UiAction::UnsubscribeSurface {
                surface_id: close.surface_id.clone(),
            });
            self.view.release_on_unsubscribe = true;
        }
        if close.closing_active_surface {
            let next = surface_after_close(
                workspaces,
                &close.workspace_id,
                close.fallback_id.as_deref(),
            );
            if let Some(next) = next {
                self.preferred_surface_id = None;
                self.show(&close.workspace_id, &next.id, &mut actions);
                self.view.release_on_subscribe = true;
            } else {
                self.clear_active_surface();
            }
        }
        self.release_when_done();
        actions
    }

    /// Linux fix: a `CloseSurface` returned after ACTIVE appeared again. SwiftUI drops the old
    /// view's writes, but Swift's old task still unsubscribes the store from the closed
    /// surface and subscribes the fallback. Here that happens only while the store is still
    /// on the closed surface, and the new view moves to the fallback too, so the terminal and
    /// the chips agree. A failed close goes nowhere, as the old view's error would.
    pub fn stale_close_finished(
        &mut self,
        workspaces: &WorkspacesState,
        surface_id: &str,
        result: Result<(), String>,
    ) -> Vec<UiAction> {
        let mut actions = Vec::new();
        let Some(close) = self.end_close(surface_id) else {
            return actions;
        };
        if result.is_err() || self.surface.subscribed.as_deref() != Some(surface_id) {
            return actions;
        }
        actions.push(UiAction::UnsubscribeSurface {
            surface_id: surface_id.to_owned(),
        });
        match surface_after_close(
            workspaces,
            &close.workspace_id,
            close.fallback_id.as_deref(),
        ) {
            Some(next) => {
                self.preferred_surface_id = None;
                self.show(&close.workspace_id, &next.id, &mut actions);
            }
            None => {
                self.clear_active_surface();
            }
        }
        actions
    }

    /// Forgets the close of `surface_id`, and gives it back.
    fn end_close(&mut self, surface_id: &str) -> Option<CloseInFlight> {
        let index = self
            .closes_in_flight
            .iter()
            .position(|close| close.surface_id == surface_id)?;
        Some(self.closes_in_flight.remove(index))
    }

    // MARK: input

    /// `toggleInputMode`, the model half: returns the new mode. The view moves focus to the
    /// matching field.
    pub fn toggle_input_mode(&mut self) -> TerminalInputMode {
        // Linux: the switch is input, so it leaves the history view.
        self.leave_history();
        self.view.live_input_echo.clear();
        self.view.input_mode = match self.view.input_mode {
            TerminalInputMode::Command => {
                self.view.composer.draft.clear();
                TerminalInputMode::Live
            }
            TerminalInputMode::Live => TerminalInputMode::Command,
        };
        self.view.input_mode
    }

    /// `sendText`.
    pub fn send_text(&mut self, text: &str) -> Vec<UiAction> {
        self.with_target(|workspace_id, surface_id| UiAction::SendText {
            workspace_id,
            surface_id,
            text: TypedText::from(text),
        })
    }

    /// `sendKey`.
    pub fn send_key(&mut self, key: Key) -> Vec<UiAction> {
        self.with_target(|workspace_id, surface_id| UiAction::SendKey {
            workspace_id,
            surface_id,
            key,
        })
    }

    /// `sendSymbol`: text, unless a modifier is armed (which nothing does yet; see
    /// `CommandComposer::toggle`).
    pub fn send_symbol(&mut self, symbol: &str) -> Vec<UiAction> {
        if self.view.composer.active_modifiers.is_empty() {
            self.send_text(symbol)
        } else {
            let key = self.view.composer.key(symbol);
            self.send_key(key)
        }
    }

    /// `sendOK`.
    pub fn send_ok(&mut self) -> Vec<UiAction> {
        self.with_target(|workspace_id, surface_id| UiAction::SendOk {
            workspace_id,
            surface_id,
        })
    }

    /// `submitCommand`: an empty draft sends Enter; otherwise the trimmed draft is submitted.
    pub fn submit_command(&mut self) -> Vec<UiAction> {
        if composer::trimmed(&self.view.composer.draft).is_empty() {
            return self.send_key(Key::Enter);
        }
        let Some(command) = self.view.composer.begin_submit() else {
            return Vec::new();
        };
        self.with_target(|workspace_id, surface_id| UiAction::SubmitCommand {
            workspace_id,
            surface_id,
            command: TypedText::from(command),
        })
    }

    /// LIVE field text: echo it, then send it (`onText`).
    pub fn live_text(&mut self, text: &str) -> Vec<UiAction> {
        if self.view.input_mode == TerminalInputMode::Live {
            composer::remember_live_text(&mut self.view.live_input_echo, text);
        }
        self.send_text(text)
    }

    /// A LIVE field key: echo it, then send it (`onKey`).
    pub fn live_key(&mut self, key: Key) -> Vec<UiAction> {
        if self.view.input_mode == TerminalInputMode::Live {
            composer::remember_live_key(&mut self.view.live_input_echo, &key);
        }
        self.send_key(key)
    }

    /// Runs what the live translator produced.
    pub fn live_actions(&mut self, edits: Vec<LiveInputAction>) -> Vec<UiAction> {
        let mut actions = Vec::new();
        for edit in edits {
            actions.extend(match edit {
                LiveInputAction::Text(text) => self.live_text(&text),
                LiveInputAction::Key(key) => self.live_key(key),
            });
        }
        actions
    }

    /// Shows a problem the view found before anything was sent, such as a key LIVE cannot
    /// send. It shows where a failed send's error does and clears the same way.
    pub fn local_input_error(&mut self, message: &str) {
        self.view.composer.error_message = Some(message.to_owned());
    }

    /// A `SendText`, `SendKey`, or `SendOk` returned.
    pub fn input_finished(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) => self.view.composer.clear_error(),
            Err(error) => self.view.composer.fail_submit(error),
        }
    }

    /// A `SubmitCommand` for `command` returned.
    pub fn submit_finished(&mut self, command: &str, result: Result<(), String>) {
        match result {
            Ok(()) => self.view.composer.complete_submit(command),
            Err(error) => self.view.composer.fail_submit(error),
        }
    }

    /// The input status line: its text and whether it is an error (`inputFeedbackMessage`,
    /// `inputFeedbackIsError`). Linux: the history note ranks below the errors and above a
    /// plain input status; text and error flag always come from the same source.
    pub fn input_feedback(&self) -> Option<(&str, bool)> {
        let status = &self.surface.input_status;
        let error = self
            .surface
            .subscription_error
            .as_deref()
            .or(self.view.composer.error_message.as_deref())
            .or(status.message().filter(|_| status.is_error()));
        if let Some(text) = error {
            return Some((text, true));
        }
        if let Some(message) = &self.view.history_message {
            return Some((message.text(), message.is_error()));
        }
        status.message().map(|text| (text, false))
    }

    // MARK: private flows

    /// `activeSurface()`: the target of a send, or the Swift error when nothing is shown.
    fn with_target(&mut self, make: impl FnOnce(String, String) -> UiAction) -> Vec<UiAction> {
        // Linux: input returns to the live terminal (the history view's rule).
        self.leave_history();
        self.view.history_message = None;
        match (&self.view.active_workspace_id, &self.view.active_surface_id) {
            (Some(workspace_id), Some(surface_id)) => {
                vec![make(workspace_id.clone(), surface_id.clone())]
            }
            _ => {
                self.view.composer.fail_submit(NO_ACTIVE_SURFACE);
                Vec::new()
            }
        }
    }

    /// Sets the active ids and subscribes (`subscribeAndPinToBottom`).
    fn show(&mut self, workspace_id: &str, surface_id: &str, actions: &mut Vec<UiAction>) {
        // Linux: a new surface starts live; its subscription pins it to the bottom.
        self.view.history = HistoryView::Live;
        self.view.history_message = None;
        self.view.active_workspace_id = Some(workspace_id.to_owned());
        self.view.active_surface_id = Some(surface_id.to_owned());
        actions.push(UiAction::SubscribeSurface {
            workspace_id: workspace_id.to_owned(),
            surface_id: surface_id.to_owned(),
        });
    }

    /// `subscribeFirstSurfaceIfNeeded`. Returns false when it is waiting for a surface list
    /// and the flow continues in [`ActiveState::surfaces_refreshed`].
    fn subscribe_first_surface_if_needed(
        &mut self,
        workspaces: &WorkspacesState,
        then: AfterRefresh,
        actions: &mut Vec<UiAction>,
    ) -> bool {
        let Some(workspace_id) = current_workspace(workspaces) else {
            return true;
        };
        if self.view.active_workspace_id.as_deref() == Some(workspace_id)
            && self.view.active_surface_id.is_some()
        {
            return true;
        }
        // Linux fix: not a surface being closed, while another is left.
        let surfaces = workspaces.surfaces(workspace_id);
        let first = surfaces
            .iter()
            .find(|surface| {
                !self
                    .closes_in_flight
                    .iter()
                    .any(|close| close.surface_id == surface.id)
            })
            .or_else(|| surfaces.first());
        match first {
            Some(first) => {
                self.show(workspace_id, &first.id, actions);
                true
            }
            None => {
                self.view.awaiting_surfaces = Some((workspace_id.to_owned(), then));
                actions.push(UiAction::RefreshSurfaces {
                    workspace_id: workspace_id.to_owned(),
                });
                false
            }
        }
    }

    fn after_refresh(
        &mut self,
        workspaces: &WorkspacesState,
        then: AfterRefresh,
        actions: &mut Vec<UiAction>,
    ) {
        self.consume_preferred_surface_if_needed(workspaces, actions);
        if then == AfterRefresh::Appear {
            actions.push(UiAction::RefreshBattery);
        }
    }

    /// `switchWorkspace(to:)`. Returns false when it is waiting for a surface list.
    ///
    /// Fixes a Swift bug: when the view already shows a surface of the newly selected
    /// workspace (a drawer pick in another workspace), Swift drops it and subscribes the
    /// workspace's first surface. Here the picked surface stays.
    fn switch_workspace(
        &mut self,
        workspaces: &WorkspacesState,
        actions: &mut Vec<UiAction>,
    ) -> bool {
        if workspaces.selected_id.is_some()
            && self.view.active_workspace_id == workspaces.selected_id
            && self.view.active_surface_id.is_some()
        {
            return true;
        }
        self.unsubscribe_active_surface(actions);
        self.view
            .active_workspace_id
            .clone_from(&workspaces.selected_id);
        self.subscribe_first_surface_if_needed(workspaces, AfterRefresh::Switch, actions)
    }

    /// Unsubscribes the shown surface, if one is shown, and clears the active surface id.
    fn unsubscribe_active_surface(&mut self, actions: &mut Vec<UiAction>) {
        if let Some(current) = self.clear_active_surface() {
            actions.push(UiAction::UnsubscribeSurface {
                surface_id: current,
            });
        }
    }

    /// `consumePreferredSurfaceIfNeeded`.
    fn consume_preferred_surface_if_needed(
        &mut self,
        workspaces: &WorkspacesState,
        actions: &mut Vec<UiAction>,
    ) {
        let (Some(workspace_id), Some(surface_id)) = (
            current_workspace(workspaces),
            self.preferred_surface_id.clone(),
        ) else {
            return;
        };
        if !workspaces
            .surfaces(workspace_id)
            .iter()
            .any(|s| s.id == surface_id)
        {
            self.preferred_surface_id = None;
            return;
        }
        if self.view.active_workspace_id.as_deref() == Some(workspace_id)
            && self.view.active_surface_id.as_deref() == Some(surface_id.as_str())
        {
            self.preferred_surface_id = None;
            return;
        }
        self.unsubscribe_active_surface(actions);
        self.preferred_surface_id = None;
        self.show(workspace_id, &surface_id, actions);
    }
}

/// The id of [`crate::view_model::current_workspace`].
fn current_workspace(workspaces: &WorkspacesState) -> Option<&str> {
    crate::view_model::current_workspace(workspaces).map(|w| w.id.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmux_client::stores::HistoryError;
    use cmux_proto::history::TerminalHistoryResult;
    use cmux_term::EpochChangeReason;

    /// Stores one workspace's surfaces sorted by index, as `refreshSurfaces` does.
    fn set_surfaces(state: &mut WorkspacesState, workspace_id: &str, mut rows: Vec<SurfaceRow>) {
        rows.sort_by_key(|s| s.index);
        state
            .surfaces_by_workspace_id
            .insert(workspace_id.to_owned(), rows);
    }

    fn row(id: &str, index: i64) -> SurfaceRow {
        SurfaceRow {
            id: id.to_owned(),
            title: id.to_lowercase(),
            index,
        }
    }

    fn rows(ids: &[&str]) -> Vec<SurfaceRow> {
        (0i64..).zip(ids).map(|(i, id)| row(id, i)).collect()
    }

    /// Two workspaces: WS-A with A1, A2, A3 and WS-B with B1, B2. WS-A is selected.
    fn workspaces() -> WorkspacesState {
        let mut state = WorkspacesState {
            selected_id: Some("WS-A".to_owned()),
            ..WorkspacesState::default()
        };
        set_surfaces(&mut state, "WS-A", rows(&["A1", "A2", "A3"]));
        set_surfaces(&mut state, "WS-B", rows(&["B1", "B2"]));
        state.workspaces = ["WS-A", "WS-B"]
            .iter()
            .zip(0..)
            .map(|(id, index)| crate::view_model::WorkspaceRow {
                id: (*id).to_owned(),
                name: id.to_lowercase(),
                index,
            })
            .collect();
        state
    }

    fn subscribe(ws: &str, sf: &str) -> UiAction {
        UiAction::SubscribeSurface {
            workspace_id: ws.to_owned(),
            surface_id: sf.to_owned(),
        }
    }

    fn unsubscribe(sf: &str) -> UiAction {
        UiAction::UnsubscribeSurface {
            surface_id: sf.to_owned(),
        }
    }

    /// The surface store's state with `surface` subscribed in WS-A, ten columns wide, the
    /// cursor at (1, 0).
    fn store_state(surface: &str, epoch: u64, rev: i64, rows: &[&str]) -> SurfaceState {
        SurfaceState {
            screen: TerminalScreen {
                rows: rows.iter().map(|row| (*row).to_owned()).collect(),
                cols: 10,
                cursor: CursorPos::new(1, 0),
                epoch,
                epoch_reason: EpochReason::FullSnapshot,
            },
            rev,
            subscribed: Some(surface.to_owned()),
            subscribed_workspace_id: Some("WS-A".to_owned()),
            input_status: InputStatus::Idle,
            subscription_error: None,
        }
    }

    /// An ACTIVE state that appeared on WS-A and shows A1.
    fn showing_a1(ws: &WorkspacesState) -> ActiveState {
        let mut active = ActiveState::default();
        active.appear(ws);
        active.surface.sync(&store_state("A1", 1, 0, &[]));
        active
    }

    // MARK: accessory layout

    #[test]
    fn the_compact_deck_is_only_for_a_landscape_ipad() {
        // CommandComposerTests.testWorkspaceAccessoryLayoutUsesCompactDeckOnlyOnLandscapeIPad.
        use WorkspaceAccessoryLayout::{PadLandscape, Stacked};
        assert_eq!(
            WorkspaceAccessoryLayout::resolve(1194.0, 834.0, true),
            PadLandscape
        );
        assert_eq!(
            WorkspaceAccessoryLayout::resolve(834.0, 1194.0, true),
            Stacked
        );
        assert_eq!(
            WorkspaceAccessoryLayout::resolve(852.0, 393.0, false),
            Stacked
        );
        assert_eq!(
            WorkspaceAccessoryLayout::resolve(699.0, 600.0, true),
            Stacked
        );
        assert_eq!(
            WorkspaceAccessoryLayout::resolve(700.0, 699.0, true),
            PadLandscape
        );
    }

    // MARK: battery

    fn battery(percent: Option<i64>, is_charging: Option<bool>) -> HostBatteryState {
        HostBatteryState {
            available: percent.is_some(),
            percent,
            is_charging,
            ..HostBatteryState::UNKNOWN
        }
    }

    #[test]
    fn battery_icons_follow_the_swift_ranges() {
        assert_eq!(battery_icon(&HostBatteryState::UNKNOWN), BatteryIcon::Empty);
        assert_eq!(
            battery_icon(&HostBatteryState::UNAVAILABLE),
            BatteryIcon::Empty
        );
        assert_eq!(
            battery_icon(&battery(Some(88), Some(true))),
            BatteryIcon::Bolt
        );
        assert_eq!(battery_icon(&battery(None, Some(true))), BatteryIcon::Bolt);
        assert_eq!(
            battery_icon(&battery(Some(100), Some(false))),
            BatteryIcon::Full
        );
        assert_eq!(battery_icon(&battery(Some(75), None)), BatteryIcon::Full);
        assert_eq!(battery_icon(&battery(Some(74), None)), BatteryIcon::Half);
        assert_eq!(battery_icon(&battery(Some(35), None)), BatteryIcon::Half);
        assert_eq!(battery_icon(&battery(Some(34), None)), BatteryIcon::Quarter);
        assert_eq!(battery_icon(&battery(Some(0), None)), BatteryIcon::Quarter);
        assert_eq!(battery_icon(&battery(None, None)), BatteryIcon::Empty);
    }

    #[test]
    fn the_fallback_after_a_close_is_the_next_then_the_previous_surface() {
        let surfaces = rows(&["a", "b", "c"]);
        let id = |s: Option<&SurfaceRow>| s.map(|s| s.id.clone());
        assert_eq!(id(fallback_surface("b", &surfaces)).as_deref(), Some("c"));
        assert_eq!(id(fallback_surface("c", &surfaces)).as_deref(), Some("b"));
        assert_eq!(id(fallback_surface("a", &surfaces)).as_deref(), Some("b"));
        assert_eq!(id(fallback_surface("x", &surfaces)).as_deref(), Some("a"));
        assert_eq!(fallback_surface("a", &rows(&["a"])), None);
        assert_eq!(fallback_surface("a", &[]), None);
        // A neighbour with the same id falls back to the first other surface.
        let repeated = rows(&["b", "a", "a"]);
        assert_eq!(id(fallback_surface("a", &repeated)).as_deref(), Some("b"));
    }

    // MARK: appear

    #[test]
    fn appearing_subscribes_the_first_surface_and_refreshes_the_battery() {
        let ws = workspaces();
        let mut active = ActiveState::default();
        active.view.composer.draft = "left over".to_owned();
        active.view.input_mode = TerminalInputMode::Live;
        let actions = active.appear(&ws);
        assert_eq!(actions, [subscribe("WS-A", "A1"), UiAction::RefreshBattery]);
        assert_eq!(active.view.active_workspace_id.as_deref(), Some("WS-A"));
        assert_eq!(active.view.active_surface_id.as_deref(), Some("A1"));
        // `@State` starts over.
        assert_eq!(active.view.composer.draft, "");
        assert_eq!(active.view.input_mode, TerminalInputMode::Command);
    }

    #[test]
    fn appearing_with_no_selected_workspace_only_refreshes_the_battery() {
        let mut ws = workspaces();
        ws.selected_id = None;
        let mut active = ActiveState::default();
        assert_eq!(active.appear(&ws), [UiAction::RefreshBattery]);
        assert_eq!(active.view.active_surface_id, None);
    }

    #[test]
    fn appearing_consumes_the_preferred_surface() {
        let ws = workspaces();
        let mut active = ActiveState {
            preferred_surface_id: Some("A3".to_owned()),
            ..ActiveState::default()
        };
        let actions = active.appear(&ws);
        assert_eq!(
            actions,
            [
                subscribe("WS-A", "A1"),
                unsubscribe("A1"),
                subscribe("WS-A", "A3"),
                UiAction::RefreshBattery
            ]
        );
        assert_eq!(active.view.active_surface_id.as_deref(), Some("A3"));
        assert_eq!(active.preferred_surface_id, None);
    }

    #[test]
    fn a_preferred_surface_outside_the_workspace_is_dropped() {
        let ws = workspaces();
        let mut active = ActiveState {
            preferred_surface_id: Some("B1".to_owned()),
            ..ActiveState::default()
        };
        let actions = active.appear(&ws);
        assert_eq!(actions, [subscribe("WS-A", "A1"), UiAction::RefreshBattery]);
        assert_eq!(active.preferred_surface_id, None);
    }

    #[test]
    fn a_workspace_with_no_surfaces_is_refreshed_before_subscribing() {
        let mut ws = workspaces();
        set_surfaces(&mut ws, "WS-A", Vec::new());
        let mut active = ActiveState::default();
        assert_eq!(
            active.appear(&ws),
            [UiAction::RefreshSurfaces {
                workspace_id: "WS-A".to_owned()
            }]
        );
        // The rest of `.task` waits for the refresh.
        set_surfaces(&mut ws, "WS-A", rows(&["A9"]));
        assert_eq!(
            active.surfaces_refreshed(&ws, "WS-A"),
            [subscribe("WS-A", "A9"), UiAction::RefreshBattery]
        );
        assert_eq!(active.surfaces_refreshed(&ws, "WS-A"), []);
    }

    #[test]
    fn a_refresh_that_returns_after_a_switch_subscribes_nothing() {
        let mut ws = workspaces();
        set_surfaces(&mut ws, "WS-A", Vec::new());
        let mut active = ActiveState::default();
        active.appear(&ws);
        ws.selected_id = Some("WS-B".to_owned());
        set_surfaces(&mut ws, "WS-A", rows(&["A9"]));
        assert_eq!(
            active.surfaces_refreshed(&ws, "WS-A"),
            [UiAction::RefreshBattery]
        );
        assert_eq!(active.view.active_surface_id, None);
    }

    // MARK: chips

    #[test]
    fn selecting_a_chip_subscribes_it_and_clears_the_error() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        active.view.surface_action_error = Some("boom".to_owned());
        assert_eq!(
            active.select_surface("WS-A", "A2"),
            [subscribe("WS-A", "A2")]
        );
        assert_eq!(active.view.surface_action_error, None);
        assert_eq!(active.view.active_surface_id.as_deref(), Some("A2"));
    }

    #[test]
    fn a_finished_subscription_pins_to_the_bottom() {
        let mut active = ActiveState::default();
        active.view.scroll_to_bottom_request = u64::MAX;
        active.subscribe_finished();
        assert_eq!(active.view.scroll_to_bottom_request, 0, "wraps like &+=");
        active.request_scroll_to_bottom();
        assert_eq!(active.view.scroll_to_bottom_request, 1);
    }

    #[test]
    fn creating_a_surface_selects_and_subscribes_it() {
        let mut ws = workspaces();
        let mut active = showing_a1(&ws);
        active.preferred_surface_id = Some("A3".to_owned());
        assert_eq!(
            active.create_surface("WS-A"),
            [UiAction::CreateSurface {
                workspace_id: "WS-A".to_owned()
            }]
        );
        assert!(active.view.surface_action_in_flight);
        assert_eq!(active.create_surface("WS-A"), [], "one action at a time");

        set_surfaces(&mut ws, "WS-A", rows(&["A1", "A2", "A3", "A4"]));
        let actions = active.surface_created("WS-A", Ok("A4".to_owned()));
        assert_eq!(
            actions,
            [
                UiAction::SetSelectedWorkspace {
                    workspace_id: "WS-A".to_owned()
                },
                subscribe("WS-A", "A4")
            ]
        );
        assert_eq!(active.view.active_surface_id.as_deref(), Some("A4"));
        assert_eq!(active.preferred_surface_id, None);
        assert!(
            active.view.surface_action_in_flight,
            "Swift's defer runs after the subscription"
        );
        active.subscribe_finished();
        assert!(!active.view.surface_action_in_flight);
    }

    #[test]
    fn a_failed_create_shows_the_error() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        active.create_surface("WS-A");
        let actions = active.surface_created("WS-A", Err("rpc(denied)".to_owned()));
        assert_eq!(actions, []);
        assert_eq!(
            active.view.surface_action_error.as_deref(),
            Some("rpc(denied)")
        );
        assert!(!active.view.surface_action_in_flight);
    }

    #[test]
    fn the_last_surface_cannot_be_closed() {
        let mut ws = workspaces();
        set_surfaces(&mut ws, "WS-A", rows(&["A1"]));
        let mut active = showing_a1(&ws);
        assert_eq!(active.close_surface(&ws, "A1"), []);
        assert_eq!(
            active.view.surface_action_error.as_deref(),
            Some("Cannot close the last surface.")
        );
        assert!(!active.view.surface_action_in_flight);
    }

    #[test]
    fn closing_the_shown_surface_moves_to_the_next_one() {
        let mut ws = workspaces();
        let mut active = showing_a1(&ws);
        assert_eq!(
            active.close_surface(&ws, "A1"),
            [UiAction::CloseSurface {
                workspace_id: "WS-A".to_owned(),
                surface_id: "A1".to_owned()
            }]
        );
        set_surfaces(&mut ws, "WS-A", rows(&["A2", "A3"]));
        let actions = active.surface_closed(&ws, Ok(()));
        assert_eq!(actions, [unsubscribe("A1"), subscribe("WS-A", "A2")]);
        assert_eq!(active.view.active_surface_id.as_deref(), Some("A2"));
        active.unsubscribe_finished();
        assert!(active.view.surface_action_in_flight);
        active.subscribe_finished();
        assert!(!active.view.surface_action_in_flight);
    }

    /// Swift clears the flag in a `defer` that runs after the unsubscribe and the fallback
    /// subscribe have both finished (`WorkspaceView.swift:806-833`), in either order here.
    #[test]
    fn a_close_stays_in_flight_until_its_unsubscribe_and_subscribe_finish() {
        let mut ws = workspaces();
        let mut active = showing_a1(&ws);
        active.close_surface(&ws, "A1");
        set_surfaces(&mut ws, "WS-A", rows(&["A2", "A3"]));
        active.surface_closed(&ws, Ok(()));
        assert!(active.view.surface_action_in_flight);
        active.subscribe_finished();
        assert!(
            active.view.surface_action_in_flight,
            "the unsubscribe is out"
        );
        active.unsubscribe_finished();
        assert!(!active.view.surface_action_in_flight);

        // With nothing left to show, only the unsubscribe holds it.
        let mut ws = workspaces();
        let mut active = showing_a1(&ws);
        active.close_surface(&ws, "A1");
        set_surfaces(&mut ws, "WS-A", Vec::new());
        active.surface_closed(&ws, Ok(()));
        assert!(active.view.surface_action_in_flight);
        active.unsubscribe_finished();
        assert!(!active.view.surface_action_in_flight);
    }

    #[test]
    fn a_vanished_fallback_falls_back_to_the_first_surface() {
        let mut ws = workspaces();
        let mut active = showing_a1(&ws);
        active.close_surface(&ws, "A1");
        set_surfaces(&mut ws, "WS-A", rows(&["A3"]));
        let actions = active.surface_closed(&ws, Ok(()));
        assert_eq!(actions, [unsubscribe("A1"), subscribe("WS-A", "A3")]);
    }

    #[test]
    fn closing_the_shown_surface_with_nothing_left_clears_it() {
        let mut ws = workspaces();
        let mut active = showing_a1(&ws);
        active.close_surface(&ws, "A1");
        set_surfaces(&mut ws, "WS-A", Vec::new());
        assert_eq!(active.surface_closed(&ws, Ok(())), [unsubscribe("A1")]);
        assert_eq!(active.view.active_surface_id, None);
        active.unsubscribe_finished();
        assert!(!active.view.surface_action_in_flight);
    }

    #[test]
    fn closing_another_surface_keeps_the_shown_one() {
        let mut ws = workspaces();
        let mut active = showing_a1(&ws);
        active.close_surface(&ws, "A3");
        set_surfaces(&mut ws, "WS-A", rows(&["A1", "A2"]));
        assert_eq!(active.surface_closed(&ws, Ok(())), []);
        assert_eq!(active.view.active_surface_id.as_deref(), Some("A1"));
        assert!(!active.view.surface_action_in_flight);
    }

    /// Linux fix: ACTIVE that appears again while a close is out does not pick the surface
    /// being closed. Swift's `.task` shows the first surface, the closing one included.
    #[test]
    fn appearing_again_skips_a_surface_being_closed() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        active.close_surface(&ws, "A1");
        let actions = active.appear(&ws);
        assert_eq!(actions.first(), Some(&subscribe("WS-A", "A2")));
        assert_eq!(active.view.active_surface_id.as_deref(), Some("A2"));
    }

    /// Linux fix: a close that returns after ACTIVE appeared again, with the store still on
    /// the closed surface, releases it and shows the fallback the close worked out, as
    /// Swift's old task does to the store, and the new view moves there too.
    #[test]
    fn a_stale_close_moves_the_store_and_the_view_off_the_closed_surface() {
        let mut ws = workspaces();
        let mut active = showing_a1(&ws);
        active.close_surface(&ws, "A1");
        active.appear(&ws);
        set_surfaces(&mut ws, "WS-A", rows(&["A2", "A3"]));
        let actions = active.stale_close_finished(&ws, "A1", Ok(()));
        assert_eq!(actions, [unsubscribe("A1"), subscribe("WS-A", "A2")]);
        assert_eq!(active.view.active_surface_id.as_deref(), Some("A2"));
        assert!(!active.view.surface_action_in_flight);

        // The close is over: a surface of that id may be picked again.
        let ws = workspaces();
        active.surface.sync(&store_state("A2", 1, 1, &[]));
        active.appear(&ws);
        assert_eq!(active.view.active_surface_id.as_deref(), Some("A1"));
    }

    /// With the store already elsewhere, or a failed close, a stale close changes nothing.
    #[test]
    fn a_stale_close_off_screen_or_failed_changes_nothing() {
        let mut ws = workspaces();
        let mut active = showing_a1(&ws);
        active.close_surface(&ws, "A1");
        active.appear(&ws);
        active.surface.sync(&store_state("A2", 1, 1, &[]));
        set_surfaces(&mut ws, "WS-A", rows(&["A2", "A3"]));
        assert_eq!(active.stale_close_finished(&ws, "A1", Ok(())), []);
        assert_eq!(active.view.active_surface_id.as_deref(), Some("A2"));

        let ws = workspaces();
        let mut active = showing_a1(&ws);
        active.close_surface(&ws, "A1");
        active.appear(&ws);
        active.surface.sync(&store_state("A1", 1, 1, &[]));
        let failed = active.stale_close_finished(&ws, "A1", Err("gone".to_owned()));
        assert_eq!(failed, []);
        assert_eq!(active.view.surface_action_error, None);
    }

    /// A close that returns to its own view ends too: the surface may be picked again.
    #[test]
    fn a_finished_close_is_no_longer_in_flight() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        active.close_surface(&ws, "A1");
        active.surface_closed(&ws, Err("gone".to_owned()));
        active.surface.sync(&store_state("A2", 1, 1, &[]));
        active.appear(&ws);
        assert_eq!(active.view.active_surface_id.as_deref(), Some("A1"));
    }

    #[test]
    fn a_failed_close_shows_the_error() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        active.close_surface(&ws, "A1");
        assert_eq!(active.surface_closed(&ws, Err("gone".to_owned())), []);
        assert_eq!(active.view.surface_action_error.as_deref(), Some("gone"));
        assert_eq!(active.view.active_surface_id.as_deref(), Some("A1"));
        assert!(!active.view.surface_action_in_flight);
    }

    // MARK: workspace switches

    #[test]
    fn a_new_selected_workspace_switches_to_its_first_surface() {
        let mut ws = workspaces();
        let mut active = showing_a1(&ws);
        assert_eq!(active.observe(&ws), [], "nothing changed since appear");
        ws.selected_id = Some("WS-B".to_owned());
        assert_eq!(
            active.observe(&ws),
            [unsubscribe("A1"), subscribe("WS-B", "B1")]
        );
        assert_eq!(active.view.active_workspace_id.as_deref(), Some("WS-B"));
        assert_eq!(active.observe(&ws), []);
    }

    #[test]
    fn clearing_the_selection_unsubscribes() {
        let mut ws = workspaces();
        let mut active = showing_a1(&ws);
        ws.selected_id = None;
        assert_eq!(active.observe(&ws), [unsubscribe("A1")]);
        assert_eq!(active.view.active_workspace_id, None);
        assert_eq!(active.view.active_surface_id, None);
    }

    #[test]
    fn a_drawer_pick_in_another_workspace_keeps_the_picked_surface() {
        // Swift bug (WorkspaceView.swift:149-153 and 866-871): the pick sets `selectedId`, and
        // the `onChange` that follows runs `switchWorkspace`, which drops the picked surface
        // and subscribes the workspace's first one.
        let mut ws = workspaces();
        let mut active = showing_a1(&ws);
        active.view.surface_action_error = Some("old".to_owned());
        assert_eq!(active.pick_surface("WS-B", "B2"), [subscribe("WS-B", "B2")]);
        assert_eq!(active.view.surface_action_error, None);
        // The caller applies `UiAction::PickSurface`, which selects WS-B.
        ws.selected_id = Some("WS-B".to_owned());
        assert_eq!(active.observe(&ws), []);
        assert_eq!(active.view.active_surface_id.as_deref(), Some("B2"));
    }

    #[test]
    fn a_new_preferred_surface_is_consumed_while_shown() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        active.preferred_surface_id = Some("A2".to_owned());
        assert_eq!(
            active.observe(&ws),
            [unsubscribe("A1"), subscribe("WS-A", "A2")]
        );
        assert_eq!(active.preferred_surface_id, None);
        assert_eq!(active.observe(&ws), []);
    }

    // MARK: input

    #[test]
    fn input_without_a_surface_reports_the_swift_error() {
        let mut active = ActiveState::default();
        assert_eq!(active.send_text("ls"), []);
        assert_eq!(
            active.view.composer.error_message.as_deref(),
            Some("Select a workspace surface before sending input.")
        );
        active.view.composer.draft = "pwd".to_owned();
        assert_eq!(active.submit_command(), []);
        assert!(!active.view.composer.is_sending);
        assert_eq!(active.view.composer.draft, "pwd");
    }

    #[test]
    fn sends_target_the_shown_surface() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        assert_eq!(
            active.send_key(Key::Esc),
            [UiAction::SendKey {
                workspace_id: "WS-A".to_owned(),
                surface_id: "A1".to_owned(),
                key: Key::Esc
            }]
        );
        assert_eq!(
            active.send_symbol("/"),
            [UiAction::SendText {
                workspace_id: "WS-A".to_owned(),
                surface_id: "A1".to_owned(),
                text: TypedText::from("/")
            }]
        );
        assert_eq!(
            active.send_ok(),
            [UiAction::SendOk {
                workspace_id: "WS-A".to_owned(),
                surface_id: "A1".to_owned()
            }]
        );
    }

    #[test]
    fn a_failed_send_shows_the_error_and_a_success_clears_it() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        active.input_finished(Err("offline".to_owned()));
        assert_eq!(
            active.view.composer.error_message.as_deref(),
            Some("offline")
        );
        active.input_finished(Ok(()));
        assert_eq!(active.view.composer.error_message, None);
    }

    #[test]
    fn an_empty_submit_sends_enter() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        active.view.composer.draft = "  ".to_owned();
        assert_eq!(
            active.submit_command(),
            [UiAction::SendKey {
                workspace_id: "WS-A".to_owned(),
                surface_id: "A1".to_owned(),
                key: Key::Enter
            }]
        );
        assert!(!active.view.composer.is_sending);
    }

    #[test]
    fn a_submit_sends_the_trimmed_command_and_records_it() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        active.view.composer.draft = " git status \n".to_owned();
        assert_eq!(
            active.submit_command(),
            [UiAction::SubmitCommand {
                workspace_id: "WS-A".to_owned(),
                surface_id: "A1".to_owned(),
                command: TypedText::from("git status")
            }]
        );
        assert!(active.view.composer.is_sending);
        assert_eq!(active.submit_command(), [], "a submit is in flight");
        active.submit_finished("git status", Ok(()));
        assert_eq!(active.view.composer.history(), ["git status"]);
        assert_eq!(active.view.composer.draft, "");
    }

    #[test]
    fn a_failed_submit_keeps_the_draft() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        active.view.composer.draft = "date".to_owned();
        active.submit_command();
        active.submit_finished("date", Err("offline".to_owned()));
        assert_eq!(active.view.composer.draft, "date");
        assert!(!active.view.composer.is_sending);
        assert!(active.view.composer.history().is_empty());
    }

    #[test]
    fn live_input_is_echoed_only_in_live_mode() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        active.live_text("a b");
        assert_eq!(active.view.live_input_echo, "", "CMD mode keeps no echo");
        active.toggle_input_mode();
        assert_eq!(active.live_text("a b").len(), 1);
        assert_eq!(active.view.live_input_echo, "a␠b");
        assert_eq!(active.live_key(Key::Enter).len(), 1);
        assert_eq!(active.view.live_input_echo, "↵");
    }

    #[test]
    fn toggling_the_mode_clears_the_draft_and_echo() {
        let mut active = ActiveState::default();
        active.view.composer.draft = "half".to_owned();
        assert_eq!(active.toggle_input_mode(), TerminalInputMode::Live);
        assert_eq!(active.view.composer.draft, "");
        active.view.live_input_echo = "abc".to_owned();
        active.view.composer.draft = "kept".to_owned();
        assert_eq!(active.toggle_input_mode(), TerminalInputMode::Command);
        assert_eq!(active.view.live_input_echo, "");
        assert_eq!(active.view.composer.draft, "kept");
    }

    #[test]
    fn input_feedback_prefers_the_subscription_error_then_the_composer_error() {
        let mut active = ActiveState::default();
        assert_eq!(active.input_feedback(), None);
        active.surface.input_status = InputStatus::Sent("Sent ls".to_owned());
        assert_eq!(active.input_feedback(), Some(("Sent ls", false)));
        active.view.composer.error_message = Some("offline".to_owned());
        assert_eq!(active.input_feedback(), Some(("offline", true)));
        active.surface.subscription_error = Some("Couldn't open this terminal (x)".to_owned());
        assert_eq!(
            active.input_feedback(),
            Some(("Couldn't open this terminal (x)", true))
        );
        active.view.composer.error_message = None;
        active.surface.subscription_error = None;
        active.surface.input_status = InputStatus::Failed("bad".to_owned());
        assert_eq!(active.input_feedback(), Some(("bad", true)));
    }

    /// The Debug output never carries terminal rows or typed text (AGENTS.md), whichever
    /// field holds them: the grid, the draft, the history, the echo, or the status line.
    #[test]
    fn debug_output_has_no_rows_or_typed_text() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        active
            .surface
            .sync(&store_state("A1", 1, 1, &["row-secret"]));
        active.view.composer.draft = "history-secret".to_owned();
        let mut actions = active.submit_command();
        active.toggle_input_mode();
        active.live_text("hunter2");
        active.view.composer.draft = "draft-secret".to_owned();
        active.surface.input_status = InputStatus::Sent("Sent hunter2".to_owned());
        actions.extend(active.send_text("hunter2"));
        let debug = format!("{active:?} {actions:?}");
        for secret in ["row-secret", "history-secret", "draft-secret", "hunter2"] {
            assert!(!debug.contains(secret), "{secret} in {debug}");
        }
    }

    // MARK: history (Linux addition, docs/specs/0008-terminal-history.md)

    /// The read id of the one `ReadHistory` of `sf` in WS-A that `actions` holds.
    fn reads(actions: Vec<UiAction>, sf: &str) -> u64 {
        match actions.as_slice() {
            [
                UiAction::ReadHistory {
                    workspace_id,
                    surface_id,
                    read_id,
                },
            ] if workspace_id == "WS-A" && surface_id == sf => *read_id,
            other => panic!("expected one history read of {sf}, got {other:?}"),
        }
    }

    /// A history answer that says one row came before the viewport.
    fn history_of(sf: &str, rows: &[&str]) -> TerminalHistoryResult {
        TerminalHistoryResult {
            surface_id: sf.to_owned(),
            rows: rows.iter().map(|row| (*row).to_owned()).collect(),
            cols: 10,
            scrollback_rows: Some(1),
            truncated: false,
        }
    }

    /// A plain-text history answer with no scrollback count, as cmux 0.65.2 gives (spec 0008,
    /// Limits).
    fn plain_history(sf: &str, rows: &[&str]) -> TerminalHistoryResult {
        TerminalHistoryResult {
            scrollback_rows: None,
            ..history_of(sf, rows)
        }
    }

    /// An ACTIVE state on A1 showing its history.
    fn in_history(ws: &WorkspacesState) -> ActiveState {
        let mut active = showing_a1(ws);
        let read = reads(active.request_history(0.0), "A1");
        active.history_finished(read, Ok(history_of("A1", &["old", "\u{1b}[31mnow"])));
        active
    }

    /// WS-A and WS-B, plus WS-C with no surfaces.
    fn workspaces_with_an_empty_one() -> WorkspacesState {
        let mut ws = workspaces();
        set_surfaces(&mut ws, "WS-C", Vec::new());
        ws.workspaces.push(crate::view_model::WorkspaceRow {
            id: "WS-C".to_owned(),
            name: "ws-c".to_owned(),
            index: 2,
        });
        ws
    }

    #[test]
    fn a_history_read_once_answered_shows_its_rows_without_a_cursor() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        let read = reads(active.request_history(0.0), "A1");
        assert!(active.history_grid().is_none(), "still live while loading");
        assert_eq!(active.request_history(0.0), [], "one read at a time");

        active.history_finished(read, Ok(history_of("A1", &["old", "\u{1b}[31mnow"])));
        let grid = active.history_grid().unwrap();
        assert_eq!(grid.raw_rows(), ["old", "\u{1b}[31mnow"]);
        assert_eq!(grid.render_rows()[1].plain_text, "now");
        assert_eq!(grid.cursor, CursorPos::new(-1, -1));
        assert!(!active.history_truncated());
        assert_eq!(active.request_history(0.0), [], "already showing");
    }

    #[test]
    fn an_unsupported_relay_or_no_surface_reads_no_history() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        active.history_support = HistorySupport::Unsupported;
        assert_eq!(active.request_history(0.0), []);
        assert_eq!(ActiveState::default().request_history(0.0), []);
    }

    #[test]
    fn an_unsupported_answer_stays_live_quietly_and_a_failure_says_why() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        let read = reads(active.request_history(0.0), "A1");
        active.history_finished(read, Err(HistoryError::Unsupported));
        assert!(active.history_grid().is_none());
        assert_eq!(active.input_feedback(), None);

        let read = reads(active.request_history(0.0), "A1");
        active.history_finished(read, Err(HistoryError::Failed("not_found".to_owned())));
        assert!(active.history_grid().is_none());
        assert_eq!(
            active.input_feedback(),
            Some(("Couldn't load history (not_found)", true))
        );
        // A new read, once the cooldown has passed, clears the message.
        reads(active.request_history(5.0), "A1");
        assert_eq!(active.input_feedback(), None);
    }

    /// A failed read holds the surface back for the cooldown, with or without new output.
    #[test]
    fn a_failed_read_is_not_retried_within_the_cooldown() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        let read = reads(active.request_history(10.0), "A1");
        active.history_finished(read, Err(HistoryError::Failed("timeout".to_owned())));
        assert_eq!(active.request_history(11.0), []);
        active
            .surface
            .sync(&store_state("A1", 1, 9, &["new output"]));
        assert_eq!(
            active.request_history(14.9),
            [],
            "new output does not lift it"
        );
        // Another surface is not held back.
        active.select_surface("WS-A", "A2");
        reads(active.request_history(12.0), "A2");
        active.select_surface("WS-A", "A1");
        reads(active.request_history(15.0), "A1");
    }

    /// A plain-text answer (no scrollback count) is compared with the live rows: a full-screen
    /// app on the alternate screen gives back only what the live terminal shows (spec 0008,
    /// Limits). The surface is read again only once it has new output and the cooldown has
    /// passed.
    #[test]
    fn a_plain_read_with_no_more_rows_than_the_live_terminal_stays_live() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        active
            .surface
            .sync(&store_state("A1", 1, 5, &["tui top", "tui bottom"]));
        let read = reads(active.request_history(0.0), "A1");
        active.history_finished(read, Ok(plain_history("A1", &["tui top", "tui bottom"])));
        assert!(active.history_grid().is_none());
        assert_eq!(active.input_feedback(), Some((NO_SCROLLBACK, false)));

        assert_eq!(
            active.request_history(1.0),
            [],
            "no new output, within the cooldown"
        );
        active
            .surface
            .sync(&store_state("A1", 1, 6, &["tui top", "tui changed"]));
        assert_eq!(
            active.request_history(4.9),
            [],
            "new output, within the cooldown"
        );
        let read = reads(active.request_history(5.0), "A1");
        active.history_finished(
            read,
            Ok(plain_history(
                "A1",
                &["scrolled off", "tui top", "tui changed"],
            )),
        );
        assert!(active.history_grid().is_some());
        assert_eq!(active.input_feedback(), None);
    }

    /// The cooldown alone does not allow a read after no scrollback: the surface needs new
    /// output too.
    #[test]
    fn a_surface_with_no_new_output_is_not_read_again_after_the_cooldown() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        active.surface.sync(&store_state("A1", 1, 5, &["only row"]));
        let read = reads(active.request_history(0.0), "A1");
        active.history_finished(read, Ok(plain_history("A1", &["only row"])));
        assert_eq!(active.request_history(60.0), []);
        // Another surface is not held back.
        active.select_surface("WS-A", "A2");
        reads(active.request_history(0.5), "A2");
    }

    /// A scrollback count from the relay decides on its own: 0 is no scrollback whatever the
    /// row counts, and more than 0 shows the history.
    #[test]
    fn a_scrollback_count_decides_without_comparing_rows() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        active
            .surface
            .sync(&store_state("A1", 1, 5, &["a", "b", "c"]));
        let read = reads(active.request_history(0.0), "A1");
        let none = TerminalHistoryResult {
            scrollback_rows: Some(0),
            ..history_of("A1", &["1", "2", "3", "4", "5"])
        };
        active.history_finished(read, Ok(none));
        assert!(active.history_grid().is_none());
        assert_eq!(active.input_feedback(), Some((NO_SCROLLBACK, false)));

        active
            .surface
            .sync(&store_state("A1", 1, 6, &["a", "b", "c"]));
        let read = reads(active.request_history(5.0), "A1");
        active.history_finished(read, Ok(history_of("A1", &["x", "c"])));
        assert_eq!(active.history_grid().unwrap().raw_rows(), ["x", "c"]);
    }

    /// Until the store's screen is the read surface's, a plain answer cannot be compared:
    /// the terminal stays live with no message and no cooldown.
    #[test]
    fn a_plain_answer_before_the_surface_screen_arrives_stays_live_quietly() {
        let ws = workspaces();
        // The store is still on A1 while the view shows A2.
        let mut active = showing_a1(&ws);
        active
            .surface
            .sync(&store_state("A1", 1, 5, &["a1 row", "a1 row"]));
        active.select_surface("WS-A", "A2");
        let read = reads(active.request_history(0.0), "A2");
        active.history_finished(read, Ok(plain_history("A2", &["a2 row"])));
        assert!(active.history_grid().is_none());
        assert_eq!(active.input_feedback(), None);
        // The blank grid a switch leaves until the first snapshot.
        active.surface.sync(&store_state("A2", 2, 5, &["", ""]));
        let read = reads(active.request_history(0.1), "A2");
        active.history_finished(read, Ok(plain_history("A2", &["a2 row"])));
        assert!(active.history_grid().is_none());
        assert_eq!(active.input_feedback(), None);
        reads(active.request_history(0.2), "A2");
    }

    /// Rows cut from the oldest end mean there was more history: it shows, flagged.
    #[test]
    fn a_truncated_answer_shows_even_with_few_rows() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        active
            .surface
            .sync(&store_state("A1", 1, 5, &["a", "b", "c"]));
        let read = reads(active.request_history(0.0), "A1");
        let cut = TerminalHistoryResult {
            truncated: true,
            ..plain_history("A1", &["b", "c"])
        };
        active.history_finished(read, Ok(cut));
        assert_eq!(active.history_grid().unwrap().raw_rows(), ["b", "c"]);
        assert!(active.history_truncated());
    }

    #[test]
    fn history_loading_shows_only_on_a_relay_known_to_serve_it() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        let read = reads(active.request_history(0.0), "A1");
        assert!(!active.history_loading(), "support unknown");
        active.history_support = HistorySupport::Supported;
        assert!(active.history_loading());
        active.history_finished(read, Err(HistoryError::Unsupported));
        assert!(!active.history_loading());
    }

    #[test]
    fn an_answer_that_comes_after_input_left_its_read_is_dropped() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        let read = reads(active.request_history(0.0), "A1");
        active.send_text("ls");
        active.history_finished(read, Ok(history_of("A1", &["old"])));
        assert!(active.history_grid().is_none());
        assert_eq!(active.view.history, HistoryView::Live);
    }

    /// Each read has its own id: leaving and asking again on the same surface drops the
    /// first answer.
    #[test]
    fn a_second_read_of_the_same_surface_drops_the_first_answer() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        let first = reads(active.request_history(0.0), "A1");
        active.send_text("ls");
        let second = reads(active.request_history(0.0), "A1");
        assert_ne!(first, second);

        active.history_finished(first, Ok(history_of("A1", &["stale", "x"])));
        assert!(active.history_grid().is_none());
        assert!(matches!(active.view.history, HistoryView::Loading { .. }));
        active.history_finished(second, Ok(history_of("A1", &["fresh", "x"])));
        assert_eq!(active.history_grid().unwrap().raw_rows(), ["fresh", "x"]);
    }

    #[test]
    fn switching_surfaces_while_loading_drops_the_first_read() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        let first = reads(active.request_history(0.0), "A1");
        active.select_surface("WS-A", "A2");
        let second = reads(active.request_history(0.0), "A2");
        active.history_finished(first, Ok(history_of("A1", &["a1", "x"])));
        assert!(active.history_grid().is_none());
        active.history_finished(second, Ok(history_of("A2", &["a2", "x"])));
        assert_eq!(active.history_grid().unwrap().raw_rows(), ["a2", "x"]);
    }

    /// Read ids outlive the view's state, which starts fresh each time ACTIVE appears.
    #[test]
    fn a_read_from_an_earlier_appearance_is_dropped() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        let first = reads(active.request_history(0.0), "A1");
        active.appear(&ws);
        let second = reads(active.request_history(0.0), "A1");
        assert!(second > first);
        active.history_finished(first, Ok(history_of("A1", &["old", "x"])));
        assert!(active.history_grid().is_none());
    }

    /// History never outlives its surface: a switch to a workspace with no surfaces, while
    /// showing or loading, goes back to live, and a late answer is dropped.
    #[test]
    fn leaving_the_surface_for_none_ends_history() {
        let mut ws = workspaces_with_an_empty_one();
        let mut active = in_history(&ws);
        ws.selected_id = Some("WS-C".to_owned());
        active.observe(&ws);
        assert_eq!(active.view.active_surface_id, None);
        assert_eq!(active.view.history, HistoryView::Live);
        assert!(active.history_grid().is_none());

        let mut ws = workspaces_with_an_empty_one();
        let mut active = showing_a1(&ws);
        let read = reads(active.request_history(0.0), "A1");
        ws.selected_id = Some("WS-C".to_owned());
        active.observe(&ws);
        assert_eq!(active.view.history, HistoryView::Live);
        active.history_finished(read, Ok(history_of("A1", &["old", "x"])));
        assert_eq!(active.view.history, HistoryView::Live, "the late answer");

        // The message about the old surface goes too.
        let mut ws = workspaces_with_an_empty_one();
        let mut active = showing_a1(&ws);
        let read = reads(active.request_history(0.0), "A1");
        active.history_finished(read, Err(HistoryError::Failed("x".to_owned())));
        assert!(active.input_feedback().is_some());
        ws.selected_id = Some("WS-C".to_owned());
        active.observe(&ws);
        assert_eq!(active.input_feedback(), None);
    }

    #[test]
    fn closing_the_shown_surface_with_no_fallback_ends_history() {
        let mut ws = workspaces();
        let mut active = in_history(&ws);
        active.close_surface(&ws, "A1");
        set_surfaces(&mut ws, "WS-A", Vec::new());
        active.surface_closed(&ws, Ok(()));
        assert_eq!(active.view.active_surface_id, None);
        assert_eq!(active.view.history, HistoryView::Live);

        // The same for a close that returns after ACTIVE appeared again.
        let mut ws = workspaces();
        let mut active = showing_a1(&ws);
        active.close_surface(&ws, "A1");
        active.appear(&ws);
        assert_eq!(active.view.active_surface_id.as_deref(), Some("A2"));
        let read = reads(active.request_history(0.0), "A2");
        active.history_finished(read, Ok(history_of("A2", &["old", "x"])));
        assert!(active.history_grid().is_some());
        set_surfaces(&mut ws, "WS-A", Vec::new());
        active.stale_close_finished(&ws, "A1", Ok(()));
        assert_eq!(active.view.active_surface_id, None);
        assert_eq!(active.view.history, HistoryView::Live);
    }

    /// A safety guard: a history grid shows only for the active surface.
    #[test]
    fn a_history_grid_shows_only_for_the_active_surface() {
        let ws = workspaces();
        let mut active = in_history(&ws);
        active.view.active_surface_id = Some("A2".to_owned());
        assert!(active.history_grid().is_none());
    }

    /// A subscription returning pins the live terminal to the bottom but does not end the
    /// history view the user scrolled into.
    #[test]
    fn a_finished_subscription_keeps_history() {
        let ws = workspaces();
        let mut active = in_history(&ws);
        let request = active.view.scroll_to_bottom_request;
        active.subscribe_finished();
        assert!(active.history_grid().is_some());
        assert_eq!(
            active.view.scroll_to_bottom_request,
            request.wrapping_add(1)
        );
    }

    /// The status line shows errors first, then the history note, then a plain input status.
    #[test]
    fn the_history_note_ranks_below_errors_and_above_input_status() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        active.surface.sync(&store_state("A1", 1, 5, &["only row"]));
        let read = reads(active.request_history(0.0), "A1");
        active.history_finished(read, Ok(plain_history("A1", &["only row"])));

        active.surface.input_status = InputStatus::Sent("Sent ls".to_owned());
        assert_eq!(active.input_feedback(), Some((NO_SCROLLBACK, false)));
        active.surface.input_status = InputStatus::Failed("Send failed".to_owned());
        assert_eq!(active.input_feedback(), Some(("Send failed", true)));
        active.view.composer.error_message = Some("Composer".to_owned());
        assert_eq!(active.input_feedback(), Some(("Composer", true)));
        active.surface.subscription_error = Some("Subscription".to_owned());
        assert_eq!(active.input_feedback(), Some(("Subscription", true)));

        // A failed read is an error, still below the others.
        let mut active = showing_a1(&ws);
        let read = reads(active.request_history(0.0), "A1");
        active.history_finished(read, Err(HistoryError::Failed("timeout".to_owned())));
        active.surface.input_status = InputStatus::Sent("Sent ls".to_owned());
        assert_eq!(
            active.input_feedback(),
            Some(("Couldn't load history (timeout)", true))
        );
        active.surface.input_status = InputStatus::Failed("Send failed".to_owned());
        assert_eq!(active.input_feedback(), Some(("Send failed", true)));
    }

    #[test]
    fn leaving_history_returns_to_live_at_the_bottom() {
        let ws = workspaces();
        let mut active = in_history(&ws);
        let request = active.view.scroll_to_bottom_request;
        active.leave_history();
        assert!(active.history_grid().is_none());
        assert_eq!(
            active.view.scroll_to_bottom_request,
            request.wrapping_add(1)
        );
        active.leave_history();
        assert_eq!(
            active.view.scroll_to_bottom_request,
            request.wrapping_add(1),
            "leaving the live view changes nothing"
        );
    }

    /// Any input returns to live: a send, a submit, the mode switch, a new surface, and the
    /// scroll-to-bottom button.
    #[test]
    fn input_and_surface_changes_leave_history() {
        let ws = workspaces();
        let leaves: [fn(&mut ActiveState) -> Vec<UiAction>; 6] = [
            |a| a.send_text("x"),
            |a| a.send_key(Key::Tab),
            |a| a.submit_command(),
            |a| {
                a.toggle_input_mode();
                Vec::new()
            },
            |a| a.select_surface("WS-A", "A2"),
            |a| {
                a.request_scroll_to_bottom();
                Vec::new()
            },
        ];
        for (index, leave) in leaves.iter().enumerate() {
            let mut active = in_history(&ws);
            leave(&mut active);
            assert!(active.history_grid().is_none(), "case {index}");
        }
    }

    #[test]
    fn the_history_debug_output_has_no_rows() {
        let ws = workspaces();
        let active = in_history(&ws);
        let debug = format!("{active:?}");
        assert!(!debug.contains("old"), "{debug}");
        assert!(debug.contains("<2 rows>"), "{debug}");
    }

    // MARK: surface store copy

    #[test]
    fn the_first_sync_parses_the_store_screen() {
        let mut state = store_state("A1", 3, 4, &["mine", "two"]);
        state.input_status = InputStatus::Sent("Sent ls".to_owned());
        state.subscription_error = Some("Couldn't open this terminal (x)".to_owned());
        let surface = TerminalSurface::from_store(&state);
        assert_eq!(surface.subscribed.as_deref(), Some("A1"));
        assert_eq!(surface.subscribed_workspace_id.as_deref(), Some("WS-A"));
        assert_eq!(surface.rev, 4);
        assert_eq!(surface.grid.raw_rows(), ["mine", "two"]);
        assert_eq!(surface.grid.cols(), 10);
        assert_eq!(surface.grid.cursor, CursorPos::new(1, 0));
        assert_eq!(surface.input_status, state.input_status);
        assert_eq!(surface.subscription_error, state.subscription_error);
    }

    /// Nothing is compared or parsed while the store's epoch, revision and cursor stay put.
    #[test]
    fn an_unchanged_store_screen_is_not_parsed_again() {
        let mut surface = TerminalSurface::from_store(&store_state("A1", 3, 4, &["mine"]));
        let epoch = surface.grid.selection_epoch_id();
        surface.sync(&store_state("A1", 3, 4, &["changed in place"]));
        assert_eq!(surface.grid.raw_rows(), ["mine"]);
        assert_eq!(surface.grid.selection_epoch_id(), epoch);
    }

    #[test]
    fn a_new_revision_applies_the_changed_rows_and_keeps_the_epoch() {
        let mut surface = TerminalSurface::from_store(&store_state("A1", 3, 4, &["one", "two"]));
        let epoch = surface.grid.selection_epoch_id();
        surface.sync(&store_state("A1", 3, 5, &["one", "2", "three"]));
        assert_eq!(surface.grid.raw_rows(), ["one", "2", "three"]);
        assert_eq!(surface.grid.selection_epoch_id(), epoch);
        assert_eq!(surface.rev, 5);

        let mut moved = store_state("A1", 3, 5, &["one", "2", "three"]);
        moved.screen.cursor = CursorPos::new(4, 2);
        surface.sync(&moved);
        assert_eq!(surface.grid.cursor, CursorPos::new(4, 2));
        assert_eq!(surface.grid.selection_epoch_id(), epoch);
    }

    #[test]
    fn a_new_store_epoch_rebuilds_the_grid() {
        let mut surface = TerminalSurface::from_store(&store_state("A1", 3, 4, &["one", "two"]));
        let epoch = surface.grid.selection_epoch_id();
        surface.sync(&store_state("A2", 4, 4, &["", ""]));
        assert_ne!(surface.grid.selection_epoch_id(), epoch);
        assert_eq!(
            surface.grid.selection_epoch_change_reason(),
            EpochChangeReason::FullSnapshot
        );
        assert!(surface.grid.raw_rows().iter().all(String::is_empty));

        let mut cleared = store_state("A2", 5, 5, &["", "after"]);
        cleared.screen.epoch_reason = EpochReason::Clear;
        surface.sync(&cleared);
        assert_eq!(
            surface.grid.selection_epoch_change_reason(),
            EpochChangeReason::Clear
        );
        assert_eq!(surface.grid.raw_rows(), ["", "after"]);
    }

    #[test]
    fn a_geometry_change_inside_an_epoch_rebuilds_the_grid() {
        let mut surface = TerminalSurface::from_store(&store_state("A1", 3, 4, &["one", "two"]));
        let epoch = surface.grid.selection_epoch_id();
        let mut wider = store_state("A1", 3, 5, &["one", "two"]);
        wider.screen.cols = 20;
        surface.sync(&wider);
        assert_eq!(surface.grid.cols(), 20);
        assert_ne!(surface.grid.selection_epoch_id(), epoch);
    }

    /// Rows the store dropped leave the grid: it is rebuilt at the new row count.
    #[test]
    fn fewer_rows_rebuild_the_grid_at_the_new_count() {
        let mut surface =
            TerminalSurface::from_store(&store_state("A1", 3, 4, &["one", "two", "three"]));
        let epoch = surface.grid.selection_epoch_id();
        surface.sync(&store_state("A1", 3, 5, &["one"]));
        assert_eq!(surface.grid.raw_rows(), ["one"]);
        assert_ne!(surface.grid.selection_epoch_id(), epoch);
    }

    /// A screen the grid refuses is not marked shown, so the next sync diffs against what
    /// the grid really holds: once the store is back within bounds, its rows are applied as a
    /// diff and the selection stays.
    #[test]
    fn a_refused_screen_is_not_marked_shown() {
        let mut surface = TerminalSurface::from_store(&store_state("A1", 3, 4, &["one", "two"]));
        let epoch = surface.grid.selection_epoch_id();
        let too_tall: Vec<&str> = vec!["x"; cmux_proto::diff::MAX_ROWS + 1];
        surface.sync(&store_state("A1", 3, 5, &too_tall));
        assert_eq!(
            surface.grid.raw_rows(),
            ["one", "two"],
            "the grid refused it"
        );
        surface.sync(&store_state("A1", 3, 5, &too_tall));
        assert_eq!(surface.grid.raw_rows(), ["one", "two"]);

        let within: Vec<&str> = vec!["y"; cmux_proto::diff::MAX_ROWS];
        surface.sync(&store_state("A1", 3, 5, &within));
        assert_eq!(surface.grid.raw_rows().len(), cmux_proto::diff::MAX_ROWS);
        assert_eq!(surface.grid.selection_epoch_id(), epoch);
    }

    /// A replaced store's epochs start over, so the wiring invalidates the copy.
    #[test]
    fn an_invalidated_copy_rebuilds_from_the_same_looking_screen() {
        let mut surface = TerminalSurface::from_store(&store_state("A1", 1, 1, &["old store"]));
        let epoch = surface.grid.selection_epoch_id();
        surface.invalidate();
        surface.sync(&store_state("A1", 1, 1, &["new store"]));
        assert_eq!(surface.grid.raw_rows(), ["new store"]);
        assert_ne!(surface.grid.selection_epoch_id(), epoch);
    }
}
