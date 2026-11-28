//! Dispatches that are not a relay: the ports of `OfflineRPCDispatch.swift` and
//! `FakeRPCDispatch.swift`.

use std::sync::{Arc, Mutex};

use cmux_proto::RpcResponse;
use serde_json::{Value, json};

use crate::rpc::{RpcCallError, RpcDispatch};
use crate::util::{BoxFuture, lock};

/// Routes calls to an installed dispatch, and fails them with `offline` when none is
/// installed. The app's stores start on one before a host is configured.
#[derive(Default)]
pub struct OfflineRpcDispatch {
    target: Mutex<Option<Arc<dyn RpcDispatch>>>,
}

impl std::fmt::Debug for OfflineRpcDispatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OfflineRpcDispatch")
            .field("installed", &lock(&self.target).is_some())
            .finish()
    }
}

impl OfflineRpcDispatch {
    /// A dispatch with no target.
    pub fn new() -> Self {
        Self::default()
    }

    /// Routes later calls to `target`.
    pub fn install(&self, target: Arc<dyn RpcDispatch>) {
        *lock(&self.target) = Some(target);
    }

    /// Goes back to failing every call.
    pub fn remove_target(&self) {
        *lock(&self.target) = None;
    }
}

impl RpcDispatch for OfflineRpcDispatch {
    fn call<'a>(
        &'a self,
        method: &'a str,
        params: Value,
    ) -> BoxFuture<'a, Result<RpcResponse, RpcCallError>> {
        let target = lock(&self.target).clone();
        Box::pin(async move {
            match target {
                Some(target) => target.call(method, params).await,
                None => Err(offline()),
            }
        })
    }

    /// Starts the call on the installed dispatch at once, so a live client queues its
    /// request in start order.
    fn start(
        self: Arc<Self>,
        method: &str,
        params: Value,
    ) -> BoxFuture<'static, Result<RpcResponse, RpcCallError>> {
        let target = lock(&self.target).clone();
        match target {
            Some(target) => target.start(method, params),
            None => Box::pin(async { Err(offline()) }),
        }
    }
}

/// The error every call gets while no dispatch is installed.
fn offline() -> RpcCallError {
    RpcCallError::rpc("offline", "Configure Mac host in Settings")
}

/// A tiny in-memory relay with one workspace and one shell, for UI work without a Mac.
/// The `file.upload` fixture is left for M6, so that method gets the default `ok`.
pub struct FakeRpcDispatch {
    state: Mutex<FakeState>,
}

struct FakeState {
    workspaces: Vec<(String, String)>,
    surfaces: Vec<(String, String)>,
}

impl Default for FakeRpcDispatch {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for FakeRpcDispatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = lock(&self.state);
        f.debug_struct("FakeRpcDispatch")
            .field("workspaces", &state.workspaces.len())
            .field("surfaces", &state.surfaces.len())
            .finish()
    }
}

fn fake_shell() -> (String, String) {
    ("SF-FAKE".to_owned(), "shell".to_owned())
}

fn result(result: Value) -> RpcResponse {
    RpcResponse {
        id: "fake".into(),
        ok: Some(true),
        result: Some(result),
        error: None,
    }
}

fn param<'v>(params: &'v Value, key: &str) -> Option<&'v str> {
    params.get(key).and_then(Value::as_str)
}

fn listed(items: &[(String, String)]) -> Vec<Value> {
    items
        .iter()
        .enumerate()
        .map(|(index, (id, title))| {
            json!({"id": id, "title": title, "index": i64::try_from(index).unwrap_or(i64::MAX)})
        })
        .collect()
}

impl FakeRpcDispatch {
    /// `WS-FAKE` ("Demo Workspace") with one surface, `SF-FAKE` ("shell").
    pub fn new() -> Self {
        Self {
            state: Mutex::new(FakeState {
                workspaces: vec![("WS-FAKE".to_owned(), "Demo Workspace".to_owned())],
                surfaces: vec![fake_shell()],
            }),
        }
    }

    fn answer(&self, method: &str, params: &Value) -> RpcResponse {
        let mut state = lock(&self.state);
        match method {
            "workspace.list" => result(json!({"workspaces": listed(&state.workspaces)})),
            "workspace.create" => {
                let title = param(params, "title")
                    .or_else(|| param(params, "name"))
                    .map_or_else(
                        || format!("Terminal {}", state.workspaces.len() + 1),
                        str::to_owned,
                    );
                let workspace_id = format!("WS-FAKE-{}", state.workspaces.len() + 1);
                state.workspaces.push((workspace_id.clone(), title.clone()));
                if state.surfaces.is_empty() {
                    state.surfaces.push(fake_shell());
                }
                let index = i64::try_from(state.workspaces.len() - 1).unwrap_or(i64::MAX);
                result(json!({
                    "workspace_id": workspace_id,
                    "workspace": {"id": workspace_id, "title": title, "index": index},
                }))
            }
            "workspace.rename" => {
                if let (Some(id), Some(title)) =
                    (param(params, "workspace_id"), param(params, "title"))
                    && let Some(entry) = state.workspaces.iter_mut().find(|w| w.0 == id)
                {
                    entry.1 = title.to_owned();
                }
                result(json!({}))
            }
            "workspace.close" => {
                if let Some(id) = param(params, "workspace_id")
                    && state.workspaces.len() > 1
                {
                    state.workspaces.retain(|w| w.0 != id);
                }
                result(json!({}))
            }
            "surface.list" => result(json!({"surfaces": listed(&state.surfaces)})),
            "surface.create" => {
                let next = state.surfaces.len() + 1;
                let id = format!("SF-FAKE-{next}");
                state.surfaces.push((id.clone(), format!("shell {next}")));
                result(json!({"surface_id": id}))
            }
            "surface.close" => {
                if let Some(id) = param(params, "surface_id")
                    && state.surfaces.len() > 1
                {
                    state.surfaces.retain(|s| s.0 != id);
                }
                result(json!({}))
            }
            "host.battery" => result(json!({
                "available": true,
                "percent": 88,
                "state": "charged",
                "is_charging": true,
                "power_source": "AC Power",
            })),
            "surface.read_text" => result(json!({"text": "hello from fake relay"})),
            _ => result(json!({})),
        }
    }
}

impl RpcDispatch for FakeRpcDispatch {
    fn call<'a>(
        &'a self,
        method: &'a str,
        params: Value,
    ) -> BoxFuture<'a, Result<RpcResponse, RpcCallError>> {
        let response = self.answer(method, &params);
        Box::pin(async move { Ok(response) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ChangeNotifier;
    use crate::rpc::RpcClient;
    use crate::rpc::tests::RecordingTransport;
    use crate::stores::{HostStatusStore, WorkspaceStore};

    /// The router starts a call on the live client at once, so its request keeps its place.
    #[tokio::test]
    async fn the_router_starts_calls_on_the_installed_client_in_order() {
        let (transport, mut sent) = RecordingTransport::new();
        let offline = Arc::new(OfflineRpcDispatch::new());
        offline.install(Arc::new(RpcClient::new(transport)));
        let first = offline.clone().start("surface.focus", json!({}));
        let second = tokio::spawn(offline.clone().start("surface.send_key", json!({})));
        let method = |text: String| serde_json::from_str::<Value>(&text).unwrap()["method"].clone();
        assert_eq!(method(sent.recv().await.unwrap()), "surface.focus");
        assert_eq!(method(sent.recv().await.unwrap()), "surface.send_key");
        drop(first);
        second.abort();
    }

    #[tokio::test]
    async fn the_router_without_a_client_fails_a_started_call_as_offline() {
        let offline = Arc::new(OfflineRpcDispatch::new());
        let error = offline
            .start("workspace.list", json!({}))
            .await
            .unwrap_err();
        assert_eq!(error.rpc_code(), Some("offline"));
    }

    #[tokio::test]
    async fn offline_dispatch_fails_until_a_target_is_installed() {
        let offline = OfflineRpcDispatch::new();
        let error = offline.call("workspace.list", json!({})).await.unwrap_err();
        assert_eq!(
            error,
            RpcCallError::rpc("offline", "Configure Mac host in Settings")
        );

        offline.install(Arc::new(FakeRpcDispatch::new()));
        let response = offline.call("surface.read_text", json!({})).await.unwrap();
        assert_eq!(
            response.result,
            Some(json!({"text": "hello from fake relay"}))
        );

        offline.remove_target();
        assert!(offline.call("workspace.list", json!({})).await.is_err());
    }

    #[tokio::test]
    async fn fake_dispatch_drives_the_stores() {
        let rpc = Arc::new(FakeRpcDispatch::new());
        let workspaces = WorkspaceStore::new(rpc.clone(), ChangeNotifier::none());
        workspaces.refresh().await;
        let state = workspaces.snapshot();
        assert_eq!(state.workspaces[0].id, "WS-FAKE");
        assert_eq!(state.workspaces[0].name, "Demo Workspace");
        assert_eq!(state.surfaces("WS-FAKE")[0].id, "SF-FAKE");

        workspaces.create("second").await.unwrap();
        let ids: Vec<String> = workspaces
            .snapshot()
            .workspaces
            .into_iter()
            .map(|w| w.id)
            .collect();
        assert_eq!(ids, ["WS-FAKE", "WS-FAKE-2"]);

        let created = workspaces.create_surface("WS-FAKE").await.unwrap();
        assert_eq!(created.id, "SF-FAKE-2");
        assert_eq!(created.title, "shell 2");

        let host = HostStatusStore::new(rpc, ChangeNotifier::none());
        host.refresh_battery().await;
        assert_eq!(host.battery().display_text(), "88% ↯");
    }

    #[tokio::test]
    async fn fake_dispatch_keeps_the_last_workspace_and_surface() {
        let rpc = FakeRpcDispatch::new();
        rpc.call("workspace.close", json!({"workspace_id": "WS-FAKE"}))
            .await
            .unwrap();
        rpc.call("surface.close", json!({"surface_id": "SF-FAKE"}))
            .await
            .unwrap();
        let state = lock(&rpc.state);
        assert_eq!(state.workspaces.len(), 1);
        assert_eq!(state.surfaces.len(), 1);
    }

    #[tokio::test]
    async fn fake_workspace_create_without_title_numbers_it() {
        let rpc = FakeRpcDispatch::new();
        let response = rpc.call("workspace.create", json!({})).await.unwrap();
        assert_eq!(
            response.result,
            Some(json!({
                "workspace_id": "WS-FAKE-2",
                "workspace": {"id": "WS-FAKE-2", "title": "Terminal 2", "index": 1},
            }))
        );
    }
}
