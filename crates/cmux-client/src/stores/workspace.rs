//! Workspaces and their surfaces: the port of `Stores/WorkspaceStore.swift`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use cmux_proto::{NotificationRecord, Surface, Workspace};
use serde_json::json;

use crate::decoding::{
    WorkspacePayload, decode_surface_list, decode_surface_mutation, decode_workspace_list,
};
use crate::rpc::{RpcCallError, RpcDispatch, require_ok, unwrap_result};
use crate::util::{ChangeNotifier, lock};

/// The connection banner state: Swift's `ConnectionState`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ConnectionState {
    /// No session.
    #[default]
    Disconnected,
    /// Pairing or loading the first workspace list.
    Connecting,
    /// Waiting to retry while the relay is unavailable.
    Recovering,
    /// The workspace list loaded.
    Connected,
    /// A failure, with the message to show.
    Error(String),
}

/// What the workspace drawer shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkspaceState {
    /// Workspaces sorted by index.
    pub workspaces: Vec<Workspace>,
    /// The selected workspace.
    pub selected_id: Option<String>,
    /// Surfaces per workspace, sorted by index.
    pub surfaces_by_workspace_id: HashMap<String, Vec<Surface>>,
    /// The connection banner.
    pub connection: ConnectionState,
}

impl WorkspaceState {
    /// The surfaces of a workspace, empty when unknown.
    pub fn surfaces(&self, workspace_id: &str) -> &[Surface] {
        self.surfaces_by_workspace_id
            .get(workspace_id)
            .map_or(&[], Vec::as_slice)
    }

    /// How many surfaces a workspace has.
    pub fn surface_count(&self, workspace_id: &str) -> usize {
        self.surfaces(workspace_id).len()
    }
}

/// Called with a needs-input record built from the workspace list.
pub type WorkspaceAlertHandler = Arc<dyn Fn(NotificationRecord) + Send + Sync>;

#[derive(Default)]
struct Internal {
    state: WorkspaceState,
    seen_alert_ids: HashSet<String>,
}

/// Workspaces, their surfaces, the selection and the connection banner.
#[derive(Clone)]
pub struct WorkspaceStore {
    inner: Arc<Inner>,
}

struct Inner {
    rpc: Arc<dyn RpcDispatch>,
    notifier: ChangeNotifier,
    internal: Mutex<Internal>,
    on_alert: Mutex<Option<WorkspaceAlertHandler>>,
}

impl std::fmt::Debug for WorkspaceStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let internal = lock(&self.inner.internal);
        f.debug_struct("WorkspaceStore")
            .field("workspaces", &internal.state.workspaces.len())
            .field("connection", &internal.state.connection)
            .finish_non_exhaustive()
    }
}

impl WorkspaceStore {
    /// A store that calls `rpc` and reports changes to `notifier`.
    pub fn new(rpc: Arc<dyn RpcDispatch>, notifier: ChangeNotifier) -> Self {
        Self {
            inner: Arc::new(Inner {
                rpc,
                notifier,
                internal: Mutex::new(Internal::default()),
                on_alert: Mutex::new(None),
            }),
        }
    }

    /// A copy of the state.
    pub fn snapshot(&self) -> WorkspaceState {
        lock(&self.inner.internal).state.clone()
    }

    /// Reads the state without copying it.
    pub fn read<R>(&self, f: impl FnOnce(&WorkspaceState) -> R) -> R {
        f(&lock(&self.inner.internal).state)
    }

    fn update<R>(&self, f: impl FnOnce(&mut WorkspaceState) -> R) -> R {
        let result = f(&mut lock(&self.inner.internal).state);
        self.inner.notifier.notify();
        result
    }

    /// Sets the needs-input callback, Swift's `onWorkspaceAlert`. Without one, refreshes
    /// build no alerts and remember none.
    pub fn set_on_workspace_alert(
        &self,
        handler: impl Fn(NotificationRecord) + Send + Sync + 'static,
    ) {
        *lock(&self.inner.on_alert) = Some(Arc::new(handler));
    }

    /// Selects a workspace, as the UI does by assigning Swift's `selectedId`.
    pub fn select(&self, workspace_id: Option<String>) {
        self.update(|state| state.selected_id = workspace_id);
    }

    /// Sets the connection banner, as the app does.
    pub fn set_connection(&self, connection: ConnectionState) {
        self.update(|state| state.connection = connection);
    }

    /// The connection banner.
    pub fn connection(&self) -> ConnectionState {
        self.read(|state| state.connection.clone())
    }

    /// The surfaces of a workspace.
    pub fn surfaces(&self, workspace_id: &str) -> Vec<Surface> {
        self.read(|state| state.surfaces(workspace_id).to_vec())
    }

    /// How many surfaces a workspace has.
    pub fn surface_count(&self, workspace_id: &str) -> usize {
        self.read(|state| state.surface_count(workspace_id))
    }

    /// Reloads the workspace list and every workspace's surfaces. Shows "connecting" only
    /// when not already connected; any failure becomes the error banner.
    pub async fn refresh(&self) {
        self.update(|state| {
            if state.connection != ConnectionState::Connected {
                state.connection = ConnectionState::Connecting;
            }
        });
        let loaded = async {
            let response = self.inner.rpc.call("workspace.list", json!({})).await?;
            decode_workspace_list(&unwrap_result(response)?)
        }
        .await;
        let payloads = match loaded {
            Ok(payloads) => payloads,
            Err(error) => {
                self.set_connection(ConnectionState::Error(error.to_string()));
                return;
            }
        };
        let mut workspaces: Vec<Workspace> = payloads.iter().map(WorkspacePayload::model).collect();
        workspaces.sort_by_key(|w| w.index);
        let ids: Vec<String> = workspaces.iter().map(|w| w.id.clone()).collect();
        // Swift sets the list, publishes alerts and fixes the selection with no `await` in
        // between, so the order inside this step is not observable.
        self.update(|state| {
            state.workspaces = workspaces;
            let selection_known = state
                .selected_id
                .as_ref()
                .is_some_and(|id| ids.contains(id));
            if !selection_known {
                state.selected_id = ids.first().cloned();
            }
        });
        self.publish_workspace_alerts(&payloads);
        for id in &ids {
            self.refresh_surfaces(id).await;
        }
        self.set_connection(ConnectionState::Connected);
    }

    /// Reloads one workspace's surfaces. A failure keeps a known list, so a rate-limited
    /// refresh never leaves nothing to subscribe to.
    pub async fn refresh_surfaces(&self, workspace_id: &str) {
        let loaded = async {
            let response = self
                .inner
                .rpc
                .call("surface.list", json!({"workspace_id": workspace_id}))
                .await?;
            decode_surface_list(&unwrap_result(response)?)
        }
        .await;
        self.update(|state| match loaded {
            Ok(mut surfaces) => {
                surfaces.sort_by_key(|s| s.index);
                state
                    .surfaces_by_workspace_id
                    .insert(workspace_id.to_owned(), surfaces);
            }
            Err(_) => {
                state
                    .surfaces_by_workspace_id
                    .entry(workspace_id.to_owned())
                    .or_default();
            }
        });
    }

    /// Creates a workspace titled `name`, then refreshes.
    ///
    /// # Errors
    ///
    /// Returns the call's error; the list is not refreshed then.
    pub async fn create(&self, name: &str) -> Result<(), RpcCallError> {
        require_ok(
            self.inner
                .rpc
                .call("workspace.create", json!({"title": name}))
                .await?,
        )?;
        self.refresh().await;
        Ok(())
    }

    /// Renames a workspace, then refreshes.
    ///
    /// # Errors
    ///
    /// Returns the call's error.
    pub async fn rename(&self, workspace_id: &str, title: &str) -> Result<(), RpcCallError> {
        require_ok(
            self.inner
                .rpc
                .call(
                    "workspace.rename",
                    json!({"workspace_id": workspace_id, "title": title}),
                )
                .await?,
        )?;
        self.refresh().await;
        Ok(())
    }

    /// Closes a workspace, drops its surfaces and selection, then refreshes.
    ///
    /// # Errors
    ///
    /// Returns the call's error.
    pub async fn close(&self, workspace_id: &str) -> Result<(), RpcCallError> {
        require_ok(
            self.inner
                .rpc
                .call("workspace.close", json!({"workspace_id": workspace_id}))
                .await?,
        )?;
        self.update(|state| {
            state.surfaces_by_workspace_id.remove(workspace_id);
            if state.selected_id.as_deref() == Some(workspace_id) {
                state.selected_id = None;
            }
        });
        self.refresh().await;
        Ok(())
    }

    /// Creates a focused terminal surface and returns it from the refreshed list, or a
    /// placeholder titled `terminal` when the list does not have it yet.
    ///
    /// # Errors
    ///
    /// Returns the call's error or a result without a surface id.
    pub async fn create_surface(&self, workspace_id: &str) -> Result<Surface, RpcCallError> {
        let response = self
            .inner
            .rpc
            .call(
                "surface.create",
                json!({"workspace_id": workspace_id, "type": "terminal", "focus": true}),
            )
            .await?;
        let surface_id = decode_surface_mutation(&unwrap_result(response)?)?;
        self.refresh_surfaces(workspace_id).await;
        Ok(self.read(|state| {
            let surfaces = state.surfaces(workspace_id);
            surfaces
                .iter()
                .find(|s| s.id == surface_id)
                .cloned()
                .unwrap_or_else(|| Surface {
                    id: surface_id.clone(),
                    title: "terminal".to_owned(),
                    index: i64::try_from(surfaces.len()).unwrap_or(i64::MAX),
                })
        }))
    }

    /// Closes a surface, then refreshes the workspace's surfaces.
    ///
    /// # Errors
    ///
    /// Returns the call's error.
    pub async fn close_surface(
        &self,
        workspace_id: &str,
        surface_id: &str,
    ) -> Result<(), RpcCallError> {
        require_ok(
            self.inner
                .rpc
                .call(
                    "surface.close",
                    json!({"workspace_id": workspace_id, "surface_id": surface_id}),
                )
                .await?,
        )?;
        self.refresh_surfaces(workspace_id).await;
        Ok(())
    }

    /// Forgets everything, on disconnect.
    pub fn reset(&self) {
        {
            let mut internal = lock(&self.inner.internal);
            internal.state = WorkspaceState::default();
            internal.seen_alert_ids.clear();
        }
        self.inner.notifier.notify();
    }

    fn publish_workspace_alerts(&self, payloads: &[WorkspacePayload]) {
        let Some(handler) = lock(&self.inner.on_alert).clone() else {
            return;
        };
        let now = super::now_unix();
        for payload in payloads {
            let Some(record) = payload.needs_input_notification(now) else {
                continue;
            };
            if !lock(&self.inner.internal)
                .seen_alert_ids
                .insert(record.id.clone())
            {
                continue;
            }
            handler(record);
        }
    }
}
