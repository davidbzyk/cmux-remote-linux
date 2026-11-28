//! Plain view state and the intents the views emit.
//!
//! The structs mirror what the Swift views read from the stores (`WorkspaceStore`,
//! `NotificationStore`) and from `@AppStorage`. Views read them and never call the network.
//! Every user intent becomes a [`UiAction`]; the caller drains them each frame with
//! [`crate::app::CmuxApp::drain_actions`] and runs them against the stores.

use std::collections::BTreeMap;

/// The relay connection, as `WorkspaceStore.connection` reports it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ConnectionState {
    /// No session.
    #[default]
    Disconnected,
    /// The first connection attempt is running.
    Connecting,
    /// The session dropped and the client is retrying.
    Recovering,
    /// The session is open.
    Connected,
    /// The session failed with a message for the user.
    Error(String),
}

/// One workspace row (`SharedKit.Workspace`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRow {
    /// cmux workspace id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Zero-based position in cmux; cards show `index + 1`.
    pub index: i64,
}

/// One terminal surface in a workspace (`SharedKit.Surface`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceRow {
    /// cmux surface id.
    pub id: String,
    /// Display title.
    pub title: String,
}

/// What the Workspaces list and the drawer read from `WorkspaceStore`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkspacesState {
    /// `workspaces`, in cmux order.
    pub workspaces: Vec<WorkspaceRow>,
    /// `selectedId`.
    pub selected_id: Option<String>,
    /// `surfacesByWorkspaceId`. Cards show the count; the drawer lists them.
    pub surfaces_by_workspace_id: BTreeMap<String, Vec<SurfaceRow>>,
    /// `connection`.
    pub connection: ConnectionState,
}

impl WorkspacesState {
    /// `surfaces(for:)`: the surfaces of one workspace, empty when unknown.
    pub fn surfaces(&self, workspace_id: &str) -> &[SurfaceRow] {
        self.surfaces_by_workspace_id
            .get(workspace_id)
            .map_or(&[], Vec::as_slice)
    }

    /// `surfaceCount(for:)`.
    pub fn surface_count(&self, workspace_id: &str) -> usize {
        self.surfaces(workspace_id).len()
    }
}

/// Workspace actions in flight, and the last failure.
///
/// In Swift these are `@State` on `WorkspaceListView`, cleared when the awaited store call
/// returns. Here the view sets the id when it emits the action; the caller clears it and sets
/// `action_error` (`String(describing: error)`) when the call finishes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkspaceActivity {
    /// The workspace whose rename is running.
    pub renaming_workspace_id: Option<String>,
    /// The workspace whose close is running.
    pub closing_workspace_id: Option<String>,
    /// The error banner text, if the last rename or close failed.
    pub action_error: Option<String>,
}

/// What the views read from `NotificationStore`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InboxSummary {
    /// `unreadCount`: the tab bar badge.
    pub unread_count: usize,
    /// `unreadByWorkspace`: the badge on each workspace card.
    pub unread_by_workspace: BTreeMap<String, usize>,
}

/// The state of one test-notification line in Settings.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum TestNotificationStatus {
    /// Nothing sent yet; no line is shown.
    #[default]
    Idle,
    /// Waiting for the round trip.
    Sending,
    /// Delivered.
    Sent,
    /// Failed with a reason.
    Failed(String),
}

impl TestNotificationStatus {
    /// Whether the send button should be disabled.
    pub fn is_sending(&self) -> bool {
        matches!(self, Self::Sending)
    }

    /// The status line, without its `local:` or `round-trip:` prefix.
    pub fn label(&self) -> Option<String> {
        match self {
            Self::Idle => None,
            Self::Sending => Some("sending…".to_owned()),
            Self::Sent => Some("sent, arriving in Inbox shortly".to_owned()),
            Self::Failed(message) => Some(format!("failed: {message}")),
        }
    }
}

/// Settings values (`@AppStorage` on iOS) and the test-notification results.
///
/// The view edits `host` and `port` in place, as the Swift `TextField` and `Stepper` bind to
/// user defaults. The caller persists them when it handles [`UiAction::SaveAndReconnect`],
/// and writes them itself only when it loads the saved config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsState {
    /// `cmux.host`: a Tailscale IP or MagicDNS name.
    pub host: String,
    /// `cmux.port`, 1024 to 65535. Default 4399.
    pub port: u16,
    /// `cmux.demoMode`.
    pub demo_mode: bool,
    /// `cmux.localNotificationsEnabled`. Default on.
    pub local_notifications_enabled: bool,
    /// The `local:` line under SEND TEST NOTIFICATION.
    pub local_test_status: TestNotificationStatus,
    /// The `round-trip:` line under SEND TEST NOTIFICATION.
    pub round_trip_status: TestNotificationStatus,
}

impl Default for SettingsState {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: DEFAULT_PORT,
            demo_mode: false,
            local_notifications_enabled: true,
            local_test_status: TestNotificationStatus::Idle,
            round_trip_status: TestNotificationStatus::Idle,
        }
    }
}

/// The relay's default port.
pub const DEFAULT_PORT: u16 = 4399;
/// The smallest port the Settings stepper allows.
pub const MIN_PORT: u16 = 1024;

/// Everything the shell renders.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ViewModel {
    /// From `WorkspaceStore`.
    pub workspaces: WorkspacesState,
    /// Rename and close progress for the Workspaces list.
    pub workspace_activity: WorkspaceActivity,
    /// From `NotificationStore`.
    pub inbox: InboxSummary,
    /// Settings values.
    pub settings: SettingsState,
}

/// The four tabs (`AppTab`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    /// WORKSPACES.
    #[default]
    Workspaces,
    /// ACTIVE: the terminal view.
    Active,
    /// INBOX.
    Inbox,
    /// SETTINGS.
    Settings,
}

impl Tab {
    /// All tabs in tab bar order.
    pub const ALL: [Tab; 4] = [Tab::Workspaces, Tab::Active, Tab::Inbox, Tab::Settings];

    /// The tab's name (`AppTab.rawValue`); the tab bar shows it in upper case.
    pub fn title(self) -> &'static str {
        match self {
            Tab::Workspaces => "Workspaces",
            Tab::Active => "Active",
            Tab::Inbox => "Inbox",
            Tab::Settings => "Settings",
        }
    }
}

/// A user intent. The views push these; the caller runs them against the stores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiAction {
    /// The Workspaces list appeared, or the user asked to refresh (`store.refresh()`).
    RefreshWorkspaces,
    /// A workspace card was tapped: set `selectedId`, then `markWorkspaceSeen`. The shell
    /// switches to ACTIVE itself.
    SelectWorkspace {
        /// The workspace.
        workspace_id: String,
    },
    /// New Workspace dialog: `store.create(name:)`. The name is trimmed and not empty.
    CreateWorkspace {
        /// The new name.
        name: String,
    },
    /// Rename dialog: `store.rename(workspaceId:title:)`. The title is trimmed and not
    /// empty. Clear `renaming_workspace_id` when it finishes.
    RenameWorkspace {
        /// The workspace.
        workspace_id: String,
        /// The new title.
        title: String,
    },
    /// Close confirmation: `store.close(workspaceId:)`. Clear `closing_workspace_id` when it
    /// finishes.
    CloseWorkspace {
        /// The workspace.
        workspace_id: String,
    },
    /// A surface picked in the drawer (`WorkspaceDrawer.onPick`).
    PickSurface {
        /// The surface's workspace.
        workspace_id: String,
        /// The surface.
        surface_id: String,
    },
    /// TRY or EXIT DEMO MODE: store the flag, then reconnect (`demoMode.toggle();
    /// onReconnect()`).
    SetDemoMode(bool),
    /// SAVE AND RECONNECT: persist host and port, then reconnect (`onReconnect`).
    SaveAndReconnect {
        /// The host field.
        host: String,
        /// The port stepper.
        port: u16,
    },
    /// The notifications toggle (`cmux.localNotificationsEnabled`).
    SetLocalNotificationsEnabled(bool),
    /// SEND TEST NOTIFICATION (`onTriggerTestNotification`). Report back through
    /// `local_test_status` and `round_trip_status`.
    TriggerTestNotification,
    /// UNPAIR THIS DEVICE (`onDisconnect`).
    Unpair,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_status_labels_match_swift() {
        assert_eq!(TestNotificationStatus::Idle.label(), None);
        assert_eq!(
            TestNotificationStatus::Sending.label().as_deref(),
            Some("sending…")
        );
        assert_eq!(
            TestNotificationStatus::Failed("relay disconnected".into())
                .label()
                .as_deref(),
            Some("failed: relay disconnected")
        );
        assert!(TestNotificationStatus::Sending.is_sending());
        assert!(!TestNotificationStatus::Sent.is_sending());
    }

    #[test]
    fn surface_count_is_zero_for_unknown_workspaces() {
        let state = WorkspacesState::default();
        assert_eq!(state.surface_count("nope"), 0);
    }
}
