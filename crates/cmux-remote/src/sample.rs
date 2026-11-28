//! A static view model built from the demo workspaces in `Demo/DemoContent.swift`, and a
//! small local reducer so the shell can be clicked through before the stores are wired in.
//!
//! This stands in for `cmux_client`'s demo dispatch until the app is connected to it.

use std::collections::BTreeMap;

use crate::view_model::{
    ConnectionState, InboxSummary, SettingsState, SurfaceRow, TestNotificationResult, UiAction,
    ViewModel, WorkspaceActivity, WorkspaceRow, WorkspacesState,
};

/// A demo workspace: id, name, and its surfaces as (id, title).
type DemoWorkspace = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

/// Workspaces and surface titles from `DemoContent.workspaces`, in order.
const DEMO_WORKSPACES: &[DemoWorkspace] = &[
    (
        "WS-DEMO-SELECTION",
        "Selection Lab",
        &[("SF-DEMO-SELECTION", "Truecolor Copy")],
    ),
    (
        "WS-DEMO-1",
        "agent-lab",
        &[
            ("SF-DEMO-1A", "claude-code"),
            ("SF-DEMO-1B", "codex"),
            ("SF-DEMO-1C", "omx"),
        ],
    ),
    (
        "WS-DEMO-2",
        "study-bot",
        &[
            ("SF-DEMO-2A", "claude-code"),
            ("SF-DEMO-2B", "shell"),
            ("SF-DEMO-2C", "lazygit"),
        ],
    ),
    (
        "WS-DEMO-3",
        "cmux-remote",
        &[
            ("SF-DEMO-3A", "swift test"),
            ("SF-DEMO-3B", "relay log"),
            ("SF-DEMO-3C", "vim"),
        ],
    ),
    (
        "WS-DEMO-4",
        "next-app",
        &[("SF-DEMO-4A", "codex"), ("SF-DEMO-4B", "shell")],
    ),
    (
        "WS-DEMO-5",
        "infra-ops",
        &[("SF-DEMO-5A", "claude-code"), ("SF-DEMO-5B", "k9s")],
    ),
    (
        "WS-DEMO-6",
        "inbox-zero",
        &[("SF-DEMO-6A", "omx"), ("SF-DEMO-6B", "tmux")],
    ),
];

/// The workspaces of `DemoContent.notifications()`, one unread notification each.
const DEMO_UNREAD: &[&str] = &["WS-DEMO-3", "WS-DEMO-1", "WS-DEMO-5"];

/// The demo view model: connected, the demo workspaces, and the demo inbox unread.
pub fn demo() -> ViewModel {
    let mut workspaces = Vec::new();
    let mut surfaces = BTreeMap::new();
    for (index, (id, name, rows)) in DEMO_WORKSPACES.iter().enumerate() {
        workspaces.push(WorkspaceRow {
            id: (*id).to_owned(),
            name: (*name).to_owned(),
            index: i64::try_from(index).unwrap_or(i64::MAX),
        });
        surfaces.insert(
            (*id).to_owned(),
            rows.iter()
                .enumerate()
                .map(|(index, (sid, title))| SurfaceRow {
                    id: (*sid).to_owned(),
                    title: (*title).to_owned(),
                    index: i64::try_from(index).unwrap_or(i64::MAX),
                })
                .collect(),
        );
    }
    let mut unread_by_workspace = BTreeMap::new();
    for id in DEMO_UNREAD {
        *unread_by_workspace.entry((*id).to_owned()).or_insert(0) += 1;
    }
    ViewModel {
        workspaces: WorkspacesState {
            workspaces,
            selected_id: None,
            surfaces_by_workspace_id: surfaces,
            connection: ConnectionState::Connected,
            refreshing: false,
        },
        workspace_activity: WorkspaceActivity::default(),
        inbox: InboxSummary {
            unread_by_workspace,
        },
        settings: SettingsState {
            demo_mode: true,
            ..SettingsState::default()
        },
    }
}

/// Applies `action` to `vm` locally, with no relay. Store calls succeed at once.
pub fn apply(vm: &mut ViewModel, action: &UiAction) {
    match action {
        UiAction::RefreshWorkspaces => {}
        UiAction::SelectWorkspace { workspace_id } | UiAction::PickSurface { workspace_id, .. } => {
            vm.workspaces.selected_id = Some(workspace_id.clone());
            mark_workspace_seen(&mut vm.inbox, workspace_id);
        }
        UiAction::CreateWorkspace { name } => {
            let index = vm
                .workspaces
                .workspaces
                .iter()
                .map(|w| w.index + 1)
                .max()
                .unwrap_or(0);
            let id = format!("WS-LOCAL-{index}");
            vm.workspaces.workspaces.push(WorkspaceRow {
                id: id.clone(),
                name: name.clone(),
                index,
            });
            vm.workspaces
                .surfaces_by_workspace_id
                .insert(id, Vec::new());
        }
        UiAction::RenameWorkspace {
            workspace_id,
            title,
        } => {
            if let Some(w) = vm
                .workspaces
                .workspaces
                .iter_mut()
                .find(|w| &w.id == workspace_id)
            {
                w.name.clone_from(title);
            }
            vm.workspace_activity.renaming_workspace_id = None;
        }
        UiAction::CloseWorkspace { workspace_id } => {
            vm.workspaces.workspaces.retain(|w| &w.id != workspace_id);
            vm.workspaces.surfaces_by_workspace_id.remove(workspace_id);
            if vm.workspaces.selected_id.as_ref() == Some(workspace_id) {
                vm.workspaces.selected_id = None;
            }
            vm.workspace_activity.closing_workspace_id = None;
        }
        UiAction::SetDemoMode(on) => vm.settings.demo_mode = *on,
        UiAction::SetHost(host) => vm.settings.host.clone_from(host),
        UiAction::SetPort(port) => vm.settings.port = *port,
        // There is no session to tear down; the sample stays as it is.
        UiAction::Reconnect => {
            // `bootstrap()`: demo mode loads the demo; otherwise the relay would be dialed,
            // and until the stores are wired in there is none.
            let fresh = if vm.settings.demo_mode {
                demo()
            } else {
                ViewModel::default()
            };
            vm.workspaces = fresh.workspaces;
            vm.workspace_activity = fresh.workspace_activity;
            vm.inbox = fresh.inbox;
        }
        UiAction::SetLocalNotificationsEnabled(on) => {
            vm.settings.local_notifications_enabled = *on;
        }
        UiAction::TriggerTestNotification => {
            // `triggerTestNotification` with no RPC client: the banner follows the setting
            // and the round trip cannot start.
            vm.settings.begin_test_notification(TestNotificationResult {
                local_banner_requested: vm.settings.local_notifications_enabled,
                round_trip_started: false,
            });
        }
        UiAction::Unpair => {
            vm.workspaces = WorkspacesState::default();
            vm.inbox = InboxSummary::default();
        }
    }
}

/// `NotificationStore.markWorkspaceSeen`: clears one workspace's unread count.
fn mark_workspace_seen(inbox: &mut InboxSummary, workspace_id: &str) {
    inbox.unread_by_workspace.remove(workspace_id);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_matches_demo_content() {
        let vm = demo();
        let names: Vec<_> = vm
            .workspaces
            .workspaces
            .iter()
            .map(|w| w.name.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "Selection Lab",
                "agent-lab",
                "study-bot",
                "cmux-remote",
                "next-app",
                "infra-ops",
                "inbox-zero"
            ]
        );
        assert_eq!(vm.workspaces.surface_count("WS-DEMO-1"), 3);
        assert_eq!(vm.inbox.unread_count(), 3);
        assert_eq!(vm.workspaces.connection, ConnectionState::Connected);
    }

    #[test]
    fn selecting_marks_the_workspace_seen() {
        let mut vm = demo();
        apply(
            &mut vm,
            &UiAction::SelectWorkspace {
                workspace_id: "WS-DEMO-1".into(),
            },
        );
        assert_eq!(vm.workspaces.selected_id.as_deref(), Some("WS-DEMO-1"));
        assert_eq!(vm.inbox.unread_count(), 2);
        assert!(!vm.inbox.unread_by_workspace.contains_key("WS-DEMO-1"));
    }

    #[test]
    fn create_rename_close() {
        let mut vm = demo();
        apply(
            &mut vm,
            &UiAction::CreateWorkspace {
                name: "scratch".into(),
            },
        );
        let created = vm.workspaces.workspaces.last().cloned();
        let Some(created) = created else {
            unreachable!("create appends a workspace");
        };
        assert_eq!(created.index, 7);
        apply(
            &mut vm,
            &UiAction::RenameWorkspace {
                workspace_id: created.id.clone(),
                title: "renamed".into(),
            },
        );
        assert!(vm.workspaces.workspaces.iter().any(|w| w.name == "renamed"));
        apply(
            &mut vm,
            &UiAction::CloseWorkspace {
                workspace_id: created.id,
            },
        );
        assert_eq!(vm.workspaces.workspaces.len(), 7);
    }

    #[test]
    fn reconnect_bootstraps_demo_mode_or_goes_offline() {
        // `bootstrap()` loads the demo when `cmux.demoMode` is on (CmuxRemoteApp.swift:123).
        // With it off there is no relay to reach until the stores are wired in.
        let mut vm = ViewModel::default();
        vm.settings.host = "my-mac".to_owned();
        apply(&mut vm, &UiAction::SetDemoMode(true));
        apply(&mut vm, &UiAction::Reconnect);
        assert_eq!(vm.workspaces, demo().workspaces);
        assert_eq!(vm.inbox, demo().inbox);
        assert_eq!(vm.settings.host, "my-mac");
        assert!(vm.settings.demo_mode);

        apply(&mut vm, &UiAction::SetDemoMode(false));
        apply(&mut vm, &UiAction::Reconnect);
        assert_eq!(vm.workspaces, WorkspacesState::default());
        assert_eq!(vm.inbox, InboxSummary::default());
        assert_eq!(vm.settings.host, "my-mac");
    }

    #[test]
    fn demo_surfaces_carry_their_cmux_index() {
        let vm = demo();
        let indexes: Vec<_> = vm
            .workspaces
            .surfaces("WS-DEMO-1")
            .iter()
            .map(|s| s.index)
            .collect();
        assert_eq!(indexes, [0, 1, 2]);
    }
}
