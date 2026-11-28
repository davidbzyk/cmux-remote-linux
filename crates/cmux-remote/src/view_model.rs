//! Plain view state and the intents the views emit.
//!
//! The store-owned parts are the `cmux-client` types themselves, copied in once per frame by
//! [`crate::wiring`]: [`WorkspacesState`] is the workspace store's state and
//! [`InboxSummary`] holds the notification store's unread counts. The rest belongs to the
//! shell: [`WorkspaceActivity`] and [`SettingsState`] stand in for the Swift views' `@State`
//! and `@AppStorage`. Views read these structs and never call the network. Every user intent
//! becomes a [`UiAction`]; the caller drains them each frame with
//! [`crate::app::CmuxApp::drain_actions`] and runs them against the stores.

use std::collections::HashMap;
use std::fmt;

use cmux_client::stores::NotificationState;
use cmux_proto::Key;

use crate::active_state::ActiveState;

/// The relay connection, as `WorkspaceStore.connection` reports it: cmux-client's type.
pub use cmux_client::stores::ConnectionState;

/// One workspace row (`SharedKit.Workspace`). Cards show `index + 1`.
pub type WorkspaceRow = cmux_proto::Workspace;

/// One terminal surface in a workspace (`SharedKit.Surface`).
pub type SurfaceRow = cmux_proto::Surface;

/// What the Workspaces list and the drawer read from `WorkspaceStore`: the store's own
/// state, with workspaces and each workspace's surfaces sorted by `index`, the selection,
/// and the connection.
pub type WorkspacesState = cmux_client::stores::WorkspaceState;

/// `WorkspaceView.currentWorkspace`: the selected workspace, if it is in the list.
pub fn current_workspace(workspaces: &WorkspacesState) -> Option<&WorkspaceRow> {
    let id = workspaces.selected_id.as_deref()?;
    workspaces.workspaces.iter().find(|w| w.id == id)
}

/// Workspace actions in flight, and the last failure.
///
/// In Swift these are `@State` on `WorkspaceListView`, cleared when the awaited store call
/// returns. Here the view sets the id when it emits the action; the caller clears it and sets
/// `action_error` to the error's `Display` text when the call finishes, where Swift shows
/// `String(describing: error)` (see `docs/porting-map.md`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkspaceActivity {
    /// The workspace whose rename is running.
    pub renaming_workspace_id: Option<String>,
    /// The workspace whose close is running.
    pub closing_workspace_id: Option<String>,
    /// The error banner text, if the last rename or close failed.
    pub action_error: Option<String>,
    /// A refresh started by [`UiAction::RefreshWorkspaces`] is running. While it is, a
    /// pull-to-refresh spinner stays up (`.refreshable` awaits `store.refresh()`).
    pub refreshing: bool,
}

/// What the views read from `NotificationStore`: its unread counts, copied each frame.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InboxSummary {
    /// `unreadByWorkspace`: the badge on each workspace card.
    pub unread_by_workspace: HashMap<String, usize>,
    /// `unreadCount`: the tab bar badge.
    pub unread_count: usize,
}

impl InboxSummary {
    /// Copies the counts from the store's state, reusing this summary's allocation.
    pub fn copy_from(&mut self, state: &NotificationState) {
        self.unread_by_workspace
            .clone_from(&state.unread_by_workspace);
        self.unread_count = state.unread_count;
    }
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
    /// A line that is neither sent nor failed, shown as it is.
    Note(String),
}

/// The `local:` line while no desktop banner presenter exists. M5 brings the presenter back
/// and with it Swift's "sent, arriving in Inbox shortly".
const NO_DESKTOP_BANNER: &str = "no desktop banner yet (M5)";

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
            Self::Note(message) => Some(message.clone()),
        }
    }
}

/// Settings values (`@AppStorage` on iOS) and the test-notification results.
///
/// The view edits `host` and `port` in place, as the Swift `TextField` and `Stepper` bind to
/// user defaults, and emits [`UiAction::SetHost`] and [`UiAction::SetPort`] on every change so
/// the caller can persist them at once, as `@AppStorage` does.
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
    /// Where the pairing is kept, as one status line under Mac Connection. Linux only, from
    /// `AppController::credential_status`; refreshed every frame.
    pub credential_status: Option<CredentialLine>,
    /// Why the settings file could not be read or saved, shown as a banner. Linux only: iOS
    /// `UserDefaults` cannot fail this way. A load error stays for the whole run.
    pub config_error: Option<String>,
    /// Which unpair step failed. Linux only: Swift ignores a failed Keychain wipe and does
    /// not revoke the pairing on the Mac.
    pub unpair_error: Option<String>,
}

/// The pairing-storage line in Settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialLine {
    /// The line's text.
    pub text: String,
    /// Whether it reports a fallback or a problem, drawn as a warning.
    pub warning: bool,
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
            credential_status: None,
            config_error: None,
            unpair_error: None,
        }
    }
}

/// What `onTriggerTestNotification` reported (`TestNotificationResult` in Swift).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TestNotificationResult {
    /// A local banner was requested: local notifications are enabled.
    pub local_banner_requested: bool,
    /// The round trip through the relay started: there is a live RPC client.
    pub round_trip_started: bool,
}

impl SettingsState {
    /// The first half of `SettingsView.triggerTestNotification()`: sets both lines from what
    /// the trigger reported. Call [`Self::finish_round_trip`] when a started round trip ends.
    ///
    /// Until the banner presenter arrives (M5), a requested banner is never shown, so the
    /// `local:` line says that instead of Swift's "sent".
    pub fn begin_test_notification(&mut self, result: TestNotificationResult) {
        self.local_test_status = if result.local_banner_requested {
            TestNotificationStatus::Note(NO_DESKTOP_BANNER.to_owned())
        } else {
            TestNotificationStatus::Failed("local notifications disabled; Inbox only".to_owned())
        };
        self.round_trip_status = if result.round_trip_started {
            TestNotificationStatus::Sending
        } else {
            TestNotificationStatus::Failed("relay disconnected".to_owned())
        };
    }

    /// The round trip's task finished: `Ok` when cmux accepted it, or the error's `Display`
    /// text, where Swift shows `String(describing: error)`.
    pub fn finish_round_trip(&mut self, outcome: Result<(), String>) {
        self.round_trip_status = match outcome {
            Ok(()) => TestNotificationStatus::Sent,
            Err(message) => TestNotificationStatus::Failed(message),
        };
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
    /// A background task panicked: shown in Workspaces and Settings for the rest of the run.
    /// Linux only.
    pub internal_error: Option<String>,
    /// The ACTIVE view: the subscribed terminal and the view state store results update.
    pub active: ActiveState,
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

/// Text the user typed. `Debug` prints its length, never the text.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct TypedText(String);

impl TypedText {
    /// The text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for TypedText {
    fn from(text: &str) -> Self {
        Self(text.to_owned())
    }
}

impl From<String> for TypedText {
    fn from(text: String) -> Self {
        Self(text)
    }
}

impl fmt::Debug for TypedText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TypedText(<{} bytes>)", self.0.len())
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
    /// TRY or EXIT DEMO MODE stores the flag (`demoMode.toggle()`). The view emits
    /// [`UiAction::Reconnect`] right after it, as the Swift button calls `onReconnect()`.
    SetDemoMode(bool),
    /// The host field changed: persist it (`@AppStorage("cmux.host")`).
    SetHost(String),
    /// The port stepper changed: persist it (`@AppStorage("cmux.port")`).
    SetPort(u16),
    /// SAVE AND RECONNECT, or the demo toggle: `onReconnect()`, which tears the session down
    /// and connects again with the stored host, port, and demo flag.
    Reconnect,
    /// The notifications toggle (`cmux.localNotificationsEnabled`).
    SetLocalNotificationsEnabled(bool),
    /// SEND TEST NOTIFICATION (`onTriggerTestNotification`). Report the result with
    /// [`SettingsState::begin_test_notification`], then the round trip's end with
    /// [`SettingsState::finish_round_trip`].
    TriggerTestNotification,
    /// UNPAIR THIS DEVICE (`onDisconnect`).
    Unpair,
    /// `surfaceStore.subscribe(workspaceId:surfaceId:)`: switch the store to the surface,
    /// subscribe, focus it, and read the full screen. Call
    /// [`ActiveState::subscribe_finished`] when it returns, as `subscribeAndPinToBottom` does.
    SubscribeSurface {
        /// The surface's workspace.
        workspace_id: String,
        /// The surface.
        surface_id: String,
    },
    /// `surfaceStore.unsubscribe(surfaceId:)`.
    UnsubscribeSurface {
        /// The surface.
        surface_id: String,
    },
    /// `workspaceStore.refreshSurfaces(workspaceId:)`. Call
    /// [`ActiveState::surfaces_refreshed`] when it returns.
    RefreshSurfaces {
        /// The workspace.
        workspace_id: String,
    },
    /// `surfaceStore.sendText`. Report the result with [`ActiveState::input_finished`].
    SendText {
        /// The surface's workspace.
        workspace_id: String,
        /// The surface.
        surface_id: String,
        /// The text, sent as is.
        text: TypedText,
    },
    /// `surfaceStore.sendKey`, which sends `surface.focus` first. Report the result with
    /// [`ActiveState::input_finished`].
    SendKey {
        /// The surface's workspace.
        workspace_id: String,
        /// The surface.
        surface_id: String,
        /// The key.
        key: Key,
    },
    /// `sendOK`: `sendText("OK")`, then `sendKey(.enter)`, stopping at the first failure.
    /// Report the result with [`ActiveState::input_finished`].
    SendOk {
        /// The surface's workspace.
        workspace_id: String,
        /// The surface.
        surface_id: String,
    },
    /// `surfaceStore.submitCommand`. Report the result with
    /// [`ActiveState::submit_finished`].
    SubmitCommand {
        /// The surface's workspace.
        workspace_id: String,
        /// The surface.
        surface_id: String,
        /// The trimmed command.
        command: TypedText,
    },
    /// `workspaceStore.createSurface(workspaceId:)`, which refreshes the surface list. Report
    /// the new surface's id, or the error, with [`ActiveState::surface_created`].
    CreateSurface {
        /// The workspace.
        workspace_id: String,
    },
    /// `workspaceStore.closeSurface(workspaceId:surfaceId:)`, which refreshes the surface
    /// list. Report the result with [`ActiveState::surface_closed`].
    CloseSurface {
        /// The workspace.
        workspace_id: String,
        /// The surface.
        surface_id: String,
    },
    /// `hostStatusStore.refreshBattery()`. The badge reads the store.
    RefreshBattery,
    /// A desktop addition that needs the relay fork: `surfaceStore.readHistory`, the
    /// surface's scrollback for the history view. Report the result with
    /// [`ActiveState::history_finished`] and the same `read_id`.
    ReadHistory {
        /// The surface's workspace.
        workspace_id: String,
        /// The surface.
        surface_id: String,
        /// Which read this is; the view shows only the answer it is waiting for.
        read_id: u64,
    },
    /// `workspaceStore.selectedId = workspaceId` alone, as `createSurface` does once the new
    /// surface exists. Unlike [`UiAction::SelectWorkspace`] it does not mark the workspace
    /// seen.
    SetSelectedWorkspace {
        /// The workspace.
        workspace_id: String,
    },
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
    fn test_notification_lines_follow_swift() {
        let mut settings = SettingsState::default();
        settings.begin_test_notification(TestNotificationResult {
            local_banner_requested: true,
            round_trip_started: true,
        });
        // No presenter until M5, so the local line says no banner was shown.
        assert_eq!(
            settings.local_test_status.label().as_deref(),
            Some("no desktop banner yet (M5)")
        );
        assert_eq!(settings.round_trip_status, TestNotificationStatus::Sending);
        settings.finish_round_trip(Err("timeout".to_owned()));
        assert_eq!(
            settings.round_trip_status.label().as_deref(),
            Some("failed: timeout")
        );
        settings.finish_round_trip(Ok(()));
        assert_eq!(settings.round_trip_status, TestNotificationStatus::Sent);

        settings.begin_test_notification(TestNotificationResult {
            local_banner_requested: false,
            round_trip_started: false,
        });
        assert_eq!(
            settings.local_test_status.label().as_deref(),
            Some("failed: local notifications disabled; Inbox only")
        );
        assert_eq!(
            settings.round_trip_status.label().as_deref(),
            Some("failed: relay disconnected")
        );
    }

    #[test]
    fn the_inbox_summary_copies_the_store_counts() {
        // The counts are the store's (`NotificationStore.swift:53`); the shell only copies.
        use cmux_client::ChangeNotifier;
        use cmux_client::stores::{NotificationDeliveryPolicy, NotificationStore};
        let store = NotificationStore::new(ChangeNotifier::none());
        for record in cmux_client::demo::notifications() {
            store.append(record, NotificationDeliveryPolicy::InboxOnly);
        }
        let mut inbox = InboxSummary::default();
        store.read(|state| inbox.copy_from(state));
        assert_eq!(inbox.unread_count, 3);
        assert_eq!(inbox.unread_by_workspace.get("WS-DEMO-1"), Some(&1));

        store.mark_workspace_seen("WS-DEMO-1");
        store.read(|state| inbox.copy_from(state));
        assert_eq!(inbox.unread_count, 2);
        assert_eq!(inbox.unread_by_workspace.get("WS-DEMO-1"), None);
    }
}
