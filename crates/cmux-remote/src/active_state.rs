//! What the ACTIVE view reads, and the flows that move it between surfaces.
//!
//! Ported from `Workspace/WorkspaceView.swift` (its `@State` and the functions that drive the
//! stores), `Stores/SurfaceStore.swift` (the state the terminal reads and the status texts),
//! and `Stores/HostStatusStore.swift` (the battery). Swift awaits each store call inside the
//! view; here a flow returns the [`UiAction`]s to run, and the caller reports each result back
//! through the matching method, which returns the next actions.

use std::fmt;

use cmux_proto::{CursorPos, DiffOp, Key, Screen};
use cmux_term::CellGrid;
use unicode_segmentation::UnicodeSegmentation;

use crate::composer::{self, CommandComposer, LiveInputAction, TerminalInputMode};
use crate::view_model::{SurfaceRow, TypedText, UiAction, WorkspacesState};

/// The error a send gets with no surface on screen (`TerminalInputError.noActiveSurface`).
const NO_ACTIVE_SURFACE: &str = "Select a workspace surface before sending input.";

/// The error a close of the only surface gets.
const LAST_SURFACE: &str = "Cannot close the last surface.";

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

/// The Mac's battery (`HostBatteryState`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostBatteryState {
    /// The relay could read a battery.
    pub available: bool,
    /// Charge, 0 to 100.
    pub percent: Option<i64>,
    /// The power state text, such as `charged`.
    pub state: Option<String>,
    /// Charging, charged, or finishing charge.
    pub is_charging: Option<bool>,
    /// The power source, such as `AC Power`.
    pub power_source: Option<String>,
}

impl Default for HostBatteryState {
    fn default() -> Self {
        Self::unknown()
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

impl HostBatteryState {
    /// Before the first `host.battery` reply.
    pub fn unknown() -> Self {
        Self {
            available: false,
            percent: None,
            state: None,
            is_charging: None,
            power_source: None,
        }
    }

    /// When the relay reports no battery.
    pub fn unavailable() -> Self {
        Self {
            is_charging: Some(false),
            ..Self::unknown()
        }
    }

    /// From a `host.battery` reply. The percent is clamped to 0..=100.
    pub fn from_payload(
        available: bool,
        percent: Option<i64>,
        state: Option<&str>,
        is_charging: Option<bool>,
        power_source: Option<&str>,
    ) -> Self {
        Self {
            available,
            percent: percent.map(|p| p.clamp(0, 100)),
            state: state.map(str::to_owned),
            is_charging,
            power_source: power_source.map(str::to_owned),
        }
    }

    /// The badge text: `88%`, `88% ↯` while charging, `AC` with no battery on AC power, or
    /// `--`.
    pub fn display_text(&self) -> String {
        match self.percent.filter(|_| self.available) {
            None if self.power_source.as_deref() == Some("AC Power") => "AC".to_owned(),
            None => "--".to_owned(),
            Some(percent) if self.is_charging == Some(true) => format!("{percent}% ↯"),
            Some(percent) => format!("{percent}%"),
        }
    }

    /// The badge's accessibility label.
    pub fn accessibility_text(&self) -> String {
        match self.percent.filter(|_| self.available) {
            None => "MacBook battery unavailable".to_owned(),
            Some(percent) if self.is_charging == Some(true) => {
                format!("MacBook battery {percent} percent, charging")
            }
            Some(percent) => format!("MacBook battery {percent} percent"),
        }
    }

    /// The badge glyph (`batteryIcon`).
    pub fn icon(&self) -> BatteryIcon {
        if self.is_charging == Some(true) {
            return BatteryIcon::Bolt;
        }
        match self.percent {
            None => BatteryIcon::Empty,
            Some(75..=100) => BatteryIcon::Full,
            Some(35..=74) => BatteryIcon::Half,
            Some(_) => BatteryIcon::Quarter,
        }
    }
}

/// The input status line (`TerminalInputStatus`). The texts can quote what was typed, so
/// `Debug` prints their length only.
#[derive(Clone, PartialEq, Eq, Default)]
pub enum TerminalInputStatus {
    /// Nothing sent yet.
    #[default]
    Idle,
    /// A send is in flight.
    Sending,
    /// The last send succeeded, with its message.
    Sent(String),
    /// The last send failed (`String(describing: error)`).
    Failed(String),
}

impl fmt::Debug for TerminalInputStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Idle => f.write_str("Idle"),
            Self::Sending => f.write_str("Sending"),
            Self::Sent(text) => write!(f, "Sent(<{} bytes>)", text.len()),
            Self::Failed(text) => write!(f, "Failed(<{} bytes>)", text.len()),
        }
    }
}

impl TerminalInputStatus {
    /// The line's text.
    pub fn message(&self) -> Option<&str> {
        match self {
            Self::Idle => None,
            Self::Sending => Some("Sending…"),
            Self::Sent(text) | Self::Failed(text) => Some(text),
        }
    }

    /// Whether the last send failed.
    pub fn is_error(&self) -> bool {
        matches!(self, Self::Failed(_))
    }
}

/// `SurfaceStore.sendText`'s success message.
pub fn sent_text_message(text: &str) -> String {
    match composer::trimmed(text) {
        "" => "Sent text".to_owned(),
        trimmed => format!("Sent {trimmed}"),
    }
}

/// `SurfaceStore.sendKey`'s success message.
pub fn sent_key_message(key: &Key) -> String {
    format!("Sent {}", key.encode())
}

/// The line `SurfaceStore.submitCommand` sends: trimmed, with each newline Character
/// replaced by a space.
pub fn single_line(command: &str) -> String {
    composer::trimmed(command)
        .graphemes(true)
        .map(|g| if is_newline(g) { " " } else { g })
        .collect()
}

/// Swift's `Character.isNewline`.
fn is_newline(grapheme: &str) -> bool {
    grapheme == "\r\n"
        || matches!(
            grapheme,
            "\n" | "\u{0B}" | "\u{0C}" | "\r" | "\u{85}" | "\u{2028}" | "\u{2029}"
        )
}

/// What the terminal view reads from `SurfaceStore`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceState {
    /// `subscribed`.
    pub subscribed: Option<String>,
    /// `subscribedWorkspaceId`.
    pub subscribed_workspace_id: Option<String>,
    /// `grid`.
    pub grid: CellGrid,
    /// `rev`.
    pub rev: i64,
    /// `subscriptionError`: the relay refused the subscription; the grid stays blank.
    pub subscription_error: Option<String>,
    /// `inputStatus`.
    pub input_status: TerminalInputStatus,
    /// `releasedSurfaceId`: left by the last unsubscribe; its late frames are dropped.
    released_surface_id: Option<String>,
}

impl Default for SurfaceState {
    fn default() -> Self {
        Self {
            subscribed: None,
            subscribed_workspace_id: None,
            grid: CellGrid::new(80, 24),
            rev: 0,
            subscription_error: None,
            input_status: TerminalInputStatus::Idle,
            released_surface_id: None,
        }
    }
}

impl SurfaceState {
    /// The part of `subscribe` before its first await: switch to the surface with a blank grid
    /// of the same size. Returns the previous surface, which the store then unsubscribes.
    pub fn begin_subscribe(&mut self, workspace_id: &str, surface_id: &str) -> Option<String> {
        self.subscribed_workspace_id = Some(workspace_id.to_owned());
        if self.subscribed.as_deref() == Some(surface_id) {
            return None;
        }
        let previous = self.subscribed.replace(surface_id.to_owned());
        self.subscription_error = None;
        self.blank_grid();
        previous
    }

    /// The local part of `unsubscribe`: leaving the shown surface blanks the grid.
    pub fn release(&mut self, surface_id: &str) {
        if self.subscribed.as_deref() == Some(surface_id) {
            self.subscribed = None;
            self.subscribed_workspace_id = None;
            self.released_surface_id = Some(surface_id.to_owned());
            self.blank_grid();
        }
    }

    /// A `screen.full` push (`ingest(.screenFull)`). A frame the grid cannot hold is dropped,
    /// as is any frame for another surface.
    pub fn apply_screen_full(
        &mut self,
        surface_id: &str,
        rev: i64,
        cols: i64,
        rows_count: i64,
        rows: &[String],
        cursor: CursorPos,
    ) {
        if self.accepts_frame(surface_id)
            && self.grid.apply_full(cols, rows_count, rows, cursor).is_ok()
        {
            self.rev = rev;
        }
    }

    /// A `screen.diff` push (`ingest(.screenDiff)`). A diff the grid rejects is dropped.
    pub fn apply_screen_diff(&mut self, surface_id: &str, rev: i64, ops: &[DiffOp]) {
        if self.accepts_frame(surface_id) && self.grid.apply_diff(ops).is_ok() {
            self.rev = rev;
        }
    }

    /// `acceptsFrame(for:)`: a refused subscription stays blank, and a released surface's
    /// frames do not repaint the cleared screen.
    fn accepts_frame(&self, surface_id: &str) -> bool {
        if self.subscription_error.is_some() {
            return false;
        }
        match &self.subscribed {
            Some(subscribed) => subscribed == surface_id,
            None => self.released_surface_id.as_deref() != Some(surface_id),
        }
    }

    /// A `surface.read_text` reply (`requestFull`): the grid becomes the text's rows, the
    /// revision advances by one, and the cursor goes to the origin.
    ///
    /// Rows split on `"\n"` Characters, so `"\r\n"` stays inside a row, and the column count is
    /// the longest row's Character count, escapes included, as `ReadTextPayload` computes it.
    /// A reply with more rows than the grid allows is ignored (a safety guard).
    pub fn apply_read_text(&mut self, text: &str) {
        let mut rows = vec![String::new()];
        for grapheme in text.graphemes(true) {
            if grapheme == "\n" {
                rows.push(String::new());
            } else if let Some(row) = rows.last_mut() {
                row.push_str(grapheme);
            }
        }
        let cols = rows
            .iter()
            .map(|row| row.graphemes(true).count())
            .max()
            .unwrap_or(0);
        let rev = self.rev.saturating_add(1);
        let screen = Screen {
            rev,
            rows,
            cols: i64::try_from(cols).unwrap_or(i64::MAX),
            cursor: CursorPos::new(0, 0),
        };
        if let Ok(grid) = CellGrid::from_screen(&screen) {
            self.grid = grid;
            self.rev = rev;
        }
    }

    fn blank_grid(&mut self) {
        let cols = i64::try_from(self.grid.cols()).unwrap_or(i64::MAX);
        let rows = i64::try_from(self.grid.row_count()).unwrap_or(i64::MAX);
        self.grid = CellGrid::new(cols, rows);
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
            .finish_non_exhaustive()
    }
}

/// Everything the ACTIVE view reads.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ActiveState {
    /// The view's own state.
    pub view: ActiveViewState,
    /// From `SurfaceStore`.
    pub surface: SurfaceState,
    /// From `HostStatusStore`.
    pub battery: HostBatteryState,
    /// `ContentView.requestedSurfaceId`: a surface to show once ACTIVE has the workspace, set
    /// when a notification is opened (M5).
    pub preferred_surface_id: Option<String>,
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

    /// A `SubscribeSurface` returned: pin the terminal to the bottom.
    pub fn subscribe_finished(&mut self) {
        self.request_scroll_to_bottom();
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

    /// The scroll-to-bottom button (`scrollToBottomRequest &+= 1`).
    pub fn request_scroll_to_bottom(&mut self) {
        self.view.scroll_to_bottom_request = self.view.scroll_to_bottom_request.wrapping_add(1);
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

    /// A `CreateSurface` returned the new surface's id, or an error.
    pub fn surface_created(
        &mut self,
        workspaces: &mut WorkspacesState,
        workspace_id: &str,
        result: Result<String, String>,
    ) -> Vec<UiAction> {
        let mut actions = Vec::new();
        match result {
            Ok(surface_id) => {
                workspaces.selected_id = Some(workspace_id.to_owned());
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
        self.view.pending_close = Some(PendingClose {
            workspace_id: workspace_id.to_owned(),
            surface_id: surface_id.to_owned(),
            closing_active_surface: self.view.active_workspace_id.as_deref() == Some(workspace_id)
                && self.view.active_surface_id.as_deref() == Some(surface_id),
            fallback_id: fallback_surface(surface_id, surfaces).map(|s| s.id.clone()),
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
            let refreshed = workspaces.surfaces(&close.workspace_id);
            let next = close
                .fallback_id
                .as_deref()
                .and_then(|id| refreshed.iter().find(|s| s.id == id))
                .or_else(|| refreshed.first());
            if let Some(next) = next {
                self.preferred_surface_id = None;
                self.show(&close.workspace_id, &next.id, &mut actions);
                self.view.release_on_subscribe = true;
            } else {
                self.view.active_surface_id = None;
            }
        }
        self.release_when_done();
        actions
    }

    // MARK: input

    /// `toggleInputMode`, the model half: returns the new mode. The view moves focus to the
    /// matching field.
    pub fn toggle_input_mode(&mut self) -> TerminalInputMode {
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
    /// `inputFeedbackIsError`).
    pub fn input_feedback(&self) -> Option<(&str, bool)> {
        let message = self
            .surface
            .subscription_error
            .as_deref()
            .or(self.view.composer.error_message.as_deref())
            .or(self.surface.input_status.message())?;
        let is_error = self.surface.subscription_error.is_some()
            || self.view.composer.error_message.is_some()
            || self.surface.input_status.is_error();
        Some((message, is_error))
    }

    // MARK: private flows

    /// `activeSurface()`: the target of a send, or the Swift error when nothing is shown.
    fn with_target(&mut self, make: impl FnOnce(String, String) -> UiAction) -> Vec<UiAction> {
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
        match workspaces.surfaces(workspace_id).first() {
            Some(first) => {
                let first = first.id.clone();
                self.show(workspace_id, &first, actions);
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
        if let Some(current) = self.view.active_surface_id.take() {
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
    use cmux_proto::KeyModifier;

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

    /// An ACTIVE state that appeared on WS-A and shows A1.
    fn showing_a1(ws: &WorkspacesState) -> ActiveState {
        let mut active = ActiveState::default();
        active.appear(ws);
        active.surface.begin_subscribe("WS-A", "A1");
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

    #[test]
    fn unknown_battery_reads_as_unavailable() {
        let battery = HostBatteryState::unknown();
        assert!(!battery.available);
        assert_eq!(battery.display_text(), "--");
        assert_eq!(battery.accessibility_text(), "MacBook battery unavailable");
        assert_eq!(battery.icon(), BatteryIcon::Empty);
        assert_eq!(HostBatteryState::default(), battery);
        assert_eq!(HostBatteryState::unavailable().is_charging, Some(false));
    }

    #[test]
    fn a_mac_on_ac_power_without_a_battery_shows_ac() {
        let battery = HostBatteryState::from_payload(false, None, None, None, Some("AC Power"));
        assert_eq!(battery.display_text(), "AC");
        assert_eq!(battery.accessibility_text(), "MacBook battery unavailable");
    }

    #[test]
    fn the_payload_percent_is_clamped() {
        assert_eq!(
            HostBatteryState::from_payload(true, Some(120), None, None, None).percent,
            Some(100)
        );
        assert_eq!(
            HostBatteryState::from_payload(true, Some(-5), None, None, None).percent,
            Some(0)
        );
    }

    #[test]
    fn the_demo_battery_reads_charging() {
        let battery = HostBatteryState::from_payload(
            true,
            Some(88),
            Some("charged"),
            Some(true),
            Some("AC Power"),
        );
        assert_eq!(battery.display_text(), "88% ↯");
        assert_eq!(
            battery.accessibility_text(),
            "MacBook battery 88 percent, charging"
        );
        assert_eq!(battery.icon(), BatteryIcon::Bolt);
    }

    #[test]
    fn battery_icons_follow_the_swift_ranges() {
        let at = |p| HostBatteryState::from_payload(true, Some(p), None, Some(false), None);
        assert_eq!(at(100).icon(), BatteryIcon::Full);
        assert_eq!(at(75).icon(), BatteryIcon::Full);
        assert_eq!(at(74).icon(), BatteryIcon::Half);
        assert_eq!(at(35).icon(), BatteryIcon::Half);
        assert_eq!(at(34).icon(), BatteryIcon::Quarter);
        assert_eq!(at(0).icon(), BatteryIcon::Quarter);
        assert_eq!(at(80).display_text(), "80%");
        assert_eq!(at(80).accessibility_text(), "MacBook battery 80 percent");
        // Available without a percent still shows `--`.
        let no_percent = HostBatteryState::from_payload(true, None, None, None, None);
        assert_eq!(no_percent.display_text(), "--");
        assert_eq!(no_percent.icon(), BatteryIcon::Empty);
    }

    // MARK: input status

    #[test]
    fn input_status_messages_match_swift() {
        assert_eq!(TerminalInputStatus::Idle.message(), None);
        assert_eq!(TerminalInputStatus::Sending.message(), Some("Sending…"));
        let sent = TerminalInputStatus::Sent("Sent ls".to_owned());
        assert_eq!(sent.message(), Some("Sent ls"));
        assert!(!sent.is_error());
        assert!(TerminalInputStatus::Failed("offline".to_owned()).is_error());
        let debug = format!("{sent:?}");
        assert!(!debug.contains("ls"), "{debug}");
    }

    #[test]
    fn store_success_messages_match_swift() {
        assert_eq!(sent_text_message("  \n"), "Sent text");
        assert_eq!(sent_text_message(" ls -la \n"), "Sent ls -la");
        assert_eq!(
            sent_key_message(&Key::named("c", [KeyModifier::Ctrl])),
            "Sent ctrl+c"
        );
        assert_eq!(single_line("  echo a\nb\r\nc\u{2028}d  "), "echo a b c d");
        assert_eq!(single_line(" \n "), "");
    }

    // MARK: fallback surface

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
        let actions = active.surface_created(&mut ws, "WS-A", Ok("A4".to_owned()));
        assert_eq!(actions, [subscribe("WS-A", "A4")]);
        assert_eq!(active.view.active_surface_id.as_deref(), Some("A4"));
        assert_eq!(active.preferred_surface_id, None);
        assert_eq!(ws.selected_id.as_deref(), Some("WS-A"));
        assert!(
            active.view.surface_action_in_flight,
            "Swift's defer runs after the subscription"
        );
        active.subscribe_finished();
        assert!(!active.view.surface_action_in_flight);
    }

    #[test]
    fn a_failed_create_shows_the_error() {
        let mut ws = workspaces();
        let mut active = showing_a1(&ws);
        active.create_surface("WS-A");
        let actions = active.surface_created(&mut ws, "WS-A", Err("rpc(denied)".to_owned()));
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
        active.surface.input_status = TerminalInputStatus::Sent("Sent ls".to_owned());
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
        active.surface.input_status = TerminalInputStatus::Failed("bad".to_owned());
        assert_eq!(active.input_feedback(), Some(("bad", true)));
    }

    /// The Debug output never carries terminal rows or typed text (AGENTS.md), whichever
    /// field holds them: the grid, the draft, the history, the echo, or the status line.
    #[test]
    fn debug_output_has_no_rows_or_typed_text() {
        let ws = workspaces();
        let mut active = showing_a1(&ws);
        let rows = vec!["row-secret".to_owned()];
        active
            .surface
            .apply_screen_full("A1", 1, 20, 1, &rows, CursorPos::new(0, 0));
        active.view.composer.draft = "history-secret".to_owned();
        let mut actions = active.submit_command();
        active.toggle_input_mode();
        active.live_text("hunter2");
        active.view.composer.draft = "draft-secret".to_owned();
        active.surface.input_status = TerminalInputStatus::Sent("Sent hunter2".to_owned());
        actions.extend(active.send_text("hunter2"));
        let debug = format!("{active:?} {actions:?}");
        for secret in ["row-secret", "history-secret", "draft-secret", "hunter2"] {
            assert!(!debug.contains(secret), "{secret} in {debug}");
        }
    }

    // MARK: surface store mirror

    #[test]
    fn subscribing_a_new_surface_blanks_the_grid_at_the_same_size() {
        let mut surface = SurfaceState::default();
        assert_eq!(surface.grid.cols(), 80);
        assert_eq!(surface.grid.row_count(), 24);
        assert_eq!(surface.begin_subscribe("WS-A", "A1"), None);
        surface.apply_read_text("one\ntwo");
        let epoch = surface.grid.selection_epoch_id();
        surface.subscription_error = Some("old".to_owned());
        assert_eq!(surface.begin_subscribe("WS-A", "A2"), Some("A1".to_owned()));
        assert_eq!(surface.subscribed.as_deref(), Some("A2"));
        assert_eq!(surface.subscription_error, None);
        assert_eq!(surface.grid.row_count(), 2);
        assert!(surface.grid.raw_rows().iter().all(String::is_empty));
        assert_ne!(surface.grid.selection_epoch_id(), epoch);
        // The same surface again keeps the grid.
        assert_eq!(surface.begin_subscribe("WS-A", "A2"), None);
    }

    #[test]
    fn unsubscribing_the_shown_surface_blanks_it() {
        let mut surface = SurfaceState::default();
        surface.begin_subscribe("WS-A", "A1");
        surface.apply_read_text("hello");
        surface.release("B9");
        assert_eq!(surface.subscribed.as_deref(), Some("A1"));
        surface.release("A1");
        assert_eq!(surface.subscribed, None);
        assert!(surface.grid.raw_rows().iter().all(String::is_empty));
    }

    fn full(surface: &mut SurfaceState, surface_id: &str, rev: i64, rows: &[&str]) {
        let rows: Vec<String> = rows.iter().map(|r| (*r).to_owned()).collect();
        let count = i64::try_from(rows.len()).unwrap_or(0);
        surface.apply_screen_full(surface_id, rev, 10, count, &rows, CursorPos::new(1, 0));
    }

    #[test]
    fn screen_frames_reach_only_the_subscribed_surface() {
        let mut surface = SurfaceState::default();
        surface.begin_subscribe("WS-A", "A1");
        full(&mut surface, "B9", 4, &["other"]);
        assert_eq!(surface.rev, 0);
        full(&mut surface, "A1", 4, &["mine", "two"]);
        assert_eq!(surface.rev, 4);
        assert_eq!(surface.grid.raw_rows(), ["mine", "two"]);
        assert_eq!(surface.grid.cols(), 10);
        assert_eq!(surface.grid.cursor, CursorPos::new(1, 0));
        surface.apply_screen_diff(
            "A1",
            5,
            &[DiffOp::Row {
                y: 1,
                text: "2".to_owned(),
            }],
        );
        assert_eq!(surface.rev, 5);
        assert_eq!(surface.grid.raw_rows(), ["mine", "2"]);
    }

    #[test]
    fn a_released_or_refused_surface_stays_blank() {
        let mut surface = SurfaceState::default();
        surface.begin_subscribe("WS-A", "A1");
        surface.release("A1");
        full(&mut surface, "A1", 3, &["late"]);
        assert_eq!(
            surface.rev, 0,
            "the released surface's late frame is dropped"
        );
        full(&mut surface, "B1", 3, &["unrelated"]);
        assert_eq!(
            surface.rev, 3,
            "with nothing subscribed other frames still land"
        );

        surface.begin_subscribe("WS-A", "A2");
        surface.subscription_error = Some("Couldn't open this terminal (denied)".to_owned());
        full(&mut surface, "A2", 9, &["x"]);
        surface.apply_screen_diff("A2", 10, &[DiffOp::Clear]);
        assert_eq!(surface.rev, 3);
    }

    #[test]
    fn read_text_replaces_the_grid_like_swift() {
        // `ReadTextPayload.screen(rev:)`: rows split on "\n" with empties kept, columns are
        // the longest row's Character count, the cursor goes to the origin.
        let mut surface = SurfaceState {
            rev: 1,
            ..SurfaceState::default()
        };
        surface.grid.cursor = CursorPos::new(3, 3);
        surface.apply_read_text("ab\n\ne\u{301}xyz\r\nq");
        assert_eq!(surface.rev, 2);
        assert_eq!(surface.grid.raw_rows(), ["ab", "", "e\u{301}xyz\r\nq"]);
        assert_eq!(surface.grid.cols(), 6);
        assert_eq!(surface.grid.cursor, CursorPos::new(0, 0));
        surface.apply_read_text("");
        assert_eq!(surface.grid.raw_rows(), [""]);
        assert_eq!(surface.grid.cols(), 0);
    }
}
