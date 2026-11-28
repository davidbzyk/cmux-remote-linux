//! What the shell tests run on. [`demo`] is a fixed view model: the demo workspaces from
//! cmux-client's demo content, connected, with the demo inbox unread, for tests that check
//! rendering and the actions the views queue, with nothing running them. [`demo_launch`]
//! runs the wired app on cmux-client's demo dispatch, as `cmux-remote --demo` does, for
//! tests that need the store calls answered: ACTIVE's terminal and status line.

// Each test binary uses its own part of this module.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use cmux_client::ChangeNotifier;
use cmux_client::config::AppOptions;
use cmux_client::demo;
use cmux_client::stores::{
    ConnectionState, NotificationDeliveryPolicy, NotificationStore, WorkspaceState,
};
use cmux_client::testing::FakeRelay;
use cmux_proto::{Surface, Workspace};
use cmux_remote::view_model::{InboxSummary, SettingsState, ViewModel};
use cmux_remote::wiring::Launch;
use egui_kittest::Harness;
use tokio::runtime::Runtime;

/// The runtime every wired test app runs on. It lives as long as the test binary.
#[allow(clippy::panic)] // A test helper: no runtime fails the test.
fn runtime() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap_or_else(|error| panic!("test runtime: {error}"))
    })
}

/// A `--demo` launch, as Swift's UI tests launch on the fake relay: the demo dispatch
/// answers, and the saved demo setting stays off, so ACTIVE shows no `DEMO` badge. Nothing
/// is dialled, and with no settings file nothing is written.
pub fn demo_launch() -> Launch {
    launch(None, vec!["--demo".to_owned()])
}

/// A launch with the demo setting saved in `dir`, as a user who turned demo mode on in
/// Settings sees it, `DEMO` badge included.
#[allow(clippy::panic)] // A test helper: an unwritable directory fails the test.
pub fn saved_demo_launch(dir: &TempDir) -> Launch {
    let path = dir.0.join("config.toml");
    std::fs::write(&path, "demo_mode = true\n")
        .unwrap_or_else(|error| panic!("writing {}: {error}", path.display()));
    launch(Some(path), Vec::new())
}

fn launch(config_path: Option<PathBuf>, args: Vec<String>) -> Launch {
    Launch {
        runtime: runtime().handle().clone(),
        deps: FakeRelay::default().deps(),
        config_path,
        resolve: Arc::new(move |config| AppOptions::resolve(config, |_| None, &args)),
    }
}

/// A directory under the system temp dir, removed on drop.
pub struct TempDir(PathBuf);

impl TempDir {
    #[allow(clippy::panic)] // A test helper: no directory fails the test.
    pub fn new(name: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "cmux-remote-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)
            .unwrap_or_else(|error| panic!("creating {}: {error}", path.display()));
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Steps `harness` until `done` holds, failing after ten seconds. The wired app answers on
/// the runtime, so a result can arrive several frames after the action.
pub fn wait_until<S>(
    harness: &mut Harness<'_, S>,
    what: &str,
    done: impl Fn(&Harness<'_, S>) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        harness.step();
        if done(harness) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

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
