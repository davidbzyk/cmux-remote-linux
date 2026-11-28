//! A fixed view model for the shell tests: the demo workspaces from cmux-client's demo
//! content, connected, with the demo inbox unread. The shell tests check rendering and the
//! actions the views queue, so nothing runs the actions; `tests/wiring.rs` covers that.

use cmux_client::ChangeNotifier;
use cmux_client::demo;
use cmux_client::stores::{
    ConnectionState, NotificationDeliveryPolicy, NotificationStore, WorkspaceState,
};
use cmux_proto::{Surface, Workspace};
use cmux_remote::view_model::{InboxSummary, SettingsState, ViewModel};

/// The demo view model: the demo workspaces in order with nothing selected, the three demo
/// notifications unread, and demo mode on.
pub fn demo() -> ViewModel {
    let mut workspaces = WorkspaceState {
        connection: ConnectionState::Connected,
        ..WorkspaceState::default()
    };
    for (index, workspace) in demo::workspaces().into_iter().enumerate() {
        let surfaces = workspace
            .surfaces
            .into_iter()
            .enumerate()
            .map(|(index, surface)| Surface {
                id: surface.id,
                title: surface.title,
                index: i64::try_from(index).unwrap_or(i64::MAX),
            })
            .collect();
        workspaces
            .surfaces_by_workspace_id
            .insert(workspace.id.clone(), surfaces);
        workspaces.workspaces.push(Workspace {
            id: workspace.id,
            name: workspace.title,
            index: i64::try_from(index).unwrap_or(i64::MAX),
        });
    }
    let store = NotificationStore::new(ChangeNotifier::none());
    for record in demo::notifications() {
        store.append(record, NotificationDeliveryPolicy::InboxOnly);
    }
    let mut inbox = InboxSummary::default();
    store.read(|state| inbox.copy_from(state));
    ViewModel {
        workspaces,
        inbox,
        settings: SettingsState {
            demo_mode: true,
            ..SettingsState::default()
        },
        ..ViewModel::default()
    }
}
