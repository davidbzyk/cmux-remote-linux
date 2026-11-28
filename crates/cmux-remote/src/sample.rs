//! A static view model built from the demo workspaces in `Demo/DemoContent.swift`, and a
//! small local reducer so the shell can be clicked through before the stores are wired in.
//!
//! This stands in for `cmux_client`'s demo dispatch until the app is connected to it.

use std::collections::BTreeMap;

use crate::view_model::{
    ConnectionState, InboxSummary, SettingsState, SurfaceRow, TestNotificationStatus, UiAction,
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
                .map(|(sid, title)| SurfaceRow {
                    id: (*sid).to_owned(),
                    title: (*title).to_owned(),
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
        },
        workspace_activity: WorkspaceActivity::default(),
        inbox: InboxSummary {
            unread_count: DEMO_UNREAD.len(),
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
        UiAction::SaveAndReconnect { .. } => {}
        UiAction::SetLocalNotificationsEnabled(on) => {
            vm.settings.local_notifications_enabled = *on;
        }
        UiAction::TriggerTestNotification => {
            // `triggerTestNotification` with no RPC: the local line reflects the setting and
            // the round trip fails because there is no relay.
            vm.settings.local_test_status = if vm.settings.local_notifications_enabled {
                TestNotificationStatus::Sent
            } else {
                TestNotificationStatus::Failed(
                    "local notifications disabled; Inbox only".to_owned(),
                )
            };
            vm.settings.round_trip_status =
                TestNotificationStatus::Failed("relay disconnected".to_owned());
        }
        UiAction::Unpair => {
            vm.workspaces = WorkspacesState::default();
            vm.inbox = InboxSummary::default();
        }
    }
}

/// `NotificationStore.markWorkspaceSeen`: clears one workspace's unread count.
fn mark_workspace_seen(inbox: &mut InboxSummary, workspace_id: &str) {
    if let Some(count) = inbox.unread_by_workspace.remove(workspace_id) {
        inbox.unread_count = inbox.unread_count.saturating_sub(count);
    }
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
        assert_eq!(vm.inbox.unread_count, 3);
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
        assert_eq!(vm.inbox.unread_count, 2);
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
}
