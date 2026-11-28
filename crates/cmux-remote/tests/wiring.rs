//! The wired app end to end: the real shell and `AppController`, on cmux-client's in-memory
//! fake relay or its demo dispatch, driven headless through egui_kittest. The controller
//! works on a tokio runtime, so these tests step frames until a condition holds instead of
//! running the harness to rest.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use cmux_client::config::{AppConfig, AppOptions};
use cmux_client::demo;
use cmux_client::stores::InputStatus;
use cmux_client::testing::{FakeRelay, Hold};
use cmux_proto::{PushFrame, ScreenChecksum};
use cmux_remote::cli::Options;
use cmux_remote::theme;
use cmux_remote::view_model::{ConnectionState, Tab};
use cmux_remote::wiring::{Launch, WiredApp};
use eframe::egui::accesskit::Role;
use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use tokio::runtime::Runtime;

/// A relay host the endpoint policy allows: loopback.
const HOST: &str = "127.0.0.1";
const CONFIGURED: &str = "host = \"127.0.0.1\"\nport = 4399\n";
const OFFLINE: &str = "offline: Configure Mac host in Settings";
const DENIED: &str = "This Tailscale account is not allowed by the Mac relay.";
const MISSING_HOST: &str = "Enter the Mac Tailscale address in Settings.";
/// The directory under the test's temporary directory that holds `config.toml`.
const CONFIG_DIR: &str = "settings";

/// A directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "cmux-remote-wiring-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The app under test. Fields drop in order: the window state, then the runtime.
struct Wired {
    harness: Harness<'static, WiredApp>,
    relay: FakeRelay,
    dir: TempDir,
    _runtime: Runtime,
}

/// What a test launches with.
#[derive(Default)]
struct Setup<'a> {
    config: Option<&'a str>,
    args: &'a [&'a str],
    relay: Option<FakeRelay>,
}

impl Wired {
    fn start(setup: Setup<'_>) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let dir = TempDir::new();
        let config_path = dir.0.join(CONFIG_DIR).join("config.toml");
        if let Some(text) = setup.config {
            std::fs::create_dir_all(dir.0.join(CONFIG_DIR)).unwrap();
            std::fs::write(&config_path, text).unwrap();
        }
        let relay = setup.relay.unwrap_or_default();
        let args: Vec<String> = setup.args.iter().map(|arg| (*arg).to_owned()).collect();
        let launch = Launch {
            runtime: runtime.handle().clone(),
            deps: relay.deps(),
            config_path: Some(config_path),
            resolve: Arc::new(move |config| AppOptions::resolve(config, |_| None, &args)),
        };
        let options = Options { skip_splash: true };
        let harness = Harness::builder()
            .with_size([1200.0, 860.0])
            .with_max_steps(64)
            // ACTIVE draws the battery's `↯` and the demo rows' box-drawing and Hangul text,
            // which the bundled fonts lack; the app draws those with system fonts.
            .allow_missing_glyphs()
            .with_context_setup(theme::install)
            .build_eframe(move |cc| WiredApp::new(&cc.egui_ctx, &options, launch));
        Self {
            harness,
            relay,
            dir,
            _runtime: runtime,
        }
    }

    fn app(&self) -> &WiredApp {
        self.harness.state()
    }

    fn config_path(&self) -> PathBuf {
        self.dir.0.join(CONFIG_DIR).join("config.toml")
    }

    /// The settings on disk, once the writer has caught up.
    fn saved(&mut self) -> AppConfig {
        self.wait_until("the settings writer", |w| w.app().settings_written());
        AppConfig::load(&self.config_path()).unwrap()
    }

    fn activity(&self) -> &cmux_remote::view_model::WorkspaceActivity {
        &self.app().shell().vm.workspace_activity
    }

    fn connection(&self) -> ConnectionState {
        self.app().shell().vm.workspaces.connection.clone()
    }

    /// Steps frames until `condition` holds, failing after ten seconds.
    fn wait_until(&mut self, what: &str, condition: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            self.harness.step();
            if condition(self) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn has_label(&self, label: &str) -> bool {
        self.harness.query_by_label(label).is_some()
    }

    fn has_label_containing(&self, text: &str) -> bool {
        self.harness.query_by_label_contains(text).is_some()
    }

    /// Runs frames until the UI is at rest. A busy card's spinner never rests, so running
    /// out of steps is not an error here.
    fn settle(&mut self) {
        let _ = self.harness.try_run();
    }

    fn click(&mut self, label: &str) {
        self.harness.get_by_label(label).click();
        self.settle();
    }

    fn click_scrolled(&mut self, label: &str) {
        self.harness.get_by_label(label).scroll_to_me();
        self.settle();
        self.click(label);
    }

    fn workspace_names(&self) -> Vec<String> {
        self.app()
            .shell()
            .vm
            .workspaces
            .workspaces
            .iter()
            .map(|w| w.name.clone())
            .collect()
    }

    fn wait_for_demo_workspaces(&mut self) {
        let names: Vec<String> = demo::workspaces().into_iter().map(|w| w.title).collect();
        self.wait_until("the demo workspaces", |w| {
            w.connection() == ConnectionState::Connected && w.workspace_names() == names
        });
    }

    /// Opens Rename for `name`, replaces the title, and confirms.
    fn rename(&mut self, name: &str, title: &str) {
        self.click(&format!("Rename workspace {name}"));
        self.harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
        self.harness.run_steps(1);
        self.harness
            .get_by_role_and_label(Role::TextInput, "Rename Workspace")
            .type_text(title);
        self.harness.run_steps(1);
        self.click("Rename");
    }

    fn open_settings(&mut self) {
        self.click("Settings");
        self.wait_until("Settings", |w| w.app().shell().tab() == Tab::Settings);
    }

    fn open_workspaces(&mut self) {
        self.click("Workspaces");
        self.wait_until("Workspaces", |w| w.app().shell().tab() == Tab::Workspaces);
    }

    fn type_host(&mut self, host: &str) {
        self.harness.get_by_label("Host").click();
        self.harness.run_steps(1);
        self.harness.get_by_label("Host").type_text(host);
        self.harness.run_steps(1);
    }

    fn unpair_line(&self) -> Option<String> {
        self.app().shell().vm.settings.unpair_error.clone()
    }
}

fn configured_relay() -> Setup<'static> {
    Setup {
        config: Some(CONFIGURED),
        ..Setup::default()
    }
}

#[test]
fn a_plain_launch_ends_in_the_offline_error() {
    // `bootstrapOnce` sets the missing-host error (CmuxRemoteApp.swift:153-155), then the
    // list's first refresh fails on the offline dispatch and overwrites it
    // (WorkspaceStore.swift:40-41). Swift prints that error as `rpc(code: "offline", …)`;
    // Linux prints `offline: …` (cmux-client divergence 9).
    let mut wired = Wired::start(Setup::default());
    wired.wait_until("the offline error", |w| {
        w.connection() == ConnectionState::Error(OFFLINE.to_owned())
    });
    wired.harness.run_steps(4);
    assert_eq!(
        wired.connection(),
        ConnectionState::Error(OFFLINE.to_owned())
    );
    let vm = &wired.app().shell().vm;
    assert!(!vm.settings.demo_mode);
    assert!(vm.workspaces.workspaces.is_empty());
    assert!(!wired.app().controller().options().demo);
    assert!(wired.relay.requests().is_empty());
    assert!(wired.has_label("needs attention"));

    wired.open_settings();
    assert!(wired.has_label(&format!("error: {OFFLINE}")));
}

#[test]
fn demo_shows_the_demo_dispatch_workspaces() {
    let mut wired = Wired::start(Setup {
        args: &["--demo"],
        ..Setup::default()
    });
    wired.wait_for_demo_workspaces();
    assert!(wired.has_label("agent-lab"));
    assert!(wired.has_label("relay connected"));
    // Demo mode never dials the relay.
    assert!(wired.relay.requests().is_empty());
}

#[test]
fn the_saved_demo_flag_starts_demo_too() {
    let mut wired = Wired::start(Setup {
        config: Some("demo_mode = true\n"),
        ..Setup::default()
    });
    wired.wait_for_demo_workspaces();
    assert!(wired.app().shell().vm.settings.demo_mode);
}

/// `WorkspaceView.swift:209-214` shows `DEMO` for the saved `demoMode` flag only. The fake-relay
/// launch runs demo without it (`CmuxRemoteApp.swift:123`), and so does `--demo`.
#[test]
fn only_the_saved_demo_flag_shows_the_demo_badge() {
    for (setup, badge) in [
        (
            Setup {
                args: &["--demo"],
                ..Setup::default()
            },
            false,
        ),
        (
            Setup {
                config: Some("demo_mode = true\n"),
                ..Setup::default()
            },
            true,
        ),
    ] {
        let mut wired = Wired::start(setup);
        wired.wait_for_demo_workspaces();
        wired.click("agent-lab");
        wired.wait_until("claude-code on screen", |w| w.shows("SF-DEMO-1A"));
        assert_eq!(wired.has_label("Demo mode active"), badge);
    }
}

#[test]
fn selecting_a_workspace_marks_it_seen_in_the_store() {
    let mut wired = Wired::start(Setup {
        args: &["--demo"],
        ..Setup::default()
    });
    wired.wait_for_demo_workspaces();
    // The demo inbox fills after 1.5 s (`bootstrapDemo`).
    wired.wait_until("the demo inbox", |w| {
        let unread = &w.app().shell().vm.inbox.unread_by_workspace;
        ["WS-DEMO-1", "WS-DEMO-3", "WS-DEMO-5"]
            .iter()
            .all(|id| unread.contains_key(*id))
    });
    wired.click("agent-lab");
    wired.wait_until("agent-lab seen", |w| {
        let vm = &w.app().shell().vm;
        !vm.inbox.unread_by_workspace.contains_key("WS-DEMO-1")
            && vm.workspaces.selected_id.as_deref() == Some("WS-DEMO-1")
    });
    assert_eq!(wired.app().shell().tab(), Tab::Active);
    let stores = wired.app().controller().stores();
    assert_eq!(
        stores.workspace.read(|w| w.selected_id.clone()).as_deref(),
        Some("WS-DEMO-1")
    );
}

#[test]
fn a_rename_failure_shows_the_banner_and_clears_the_id() {
    let mut wired = Wired::start(configured_relay());
    wired.wait_for_demo_workspaces();
    wired
        .relay
        .fail("workspace.rename", "denied", "not allowed");
    wired.rename("agent-lab", "agents");
    wired.wait_until("the rename to fail", |w| {
        w.app().shell().vm.workspace_activity.action_error.is_some()
    });
    let activity = &wired.app().shell().vm.workspace_activity;
    assert_eq!(activity.renaming_workspace_id, None);
    assert_eq!(
        activity.action_error.as_deref(),
        Some("denied: not allowed")
    );
    assert!(wired.has_label("denied: not allowed"));
    assert!(wired.has_label("agent-lab"));
}

#[test]
fn a_rename_that_succeeds_shows_the_new_name() {
    let mut wired = Wired::start(configured_relay());
    wired.wait_for_demo_workspaces();
    wired.rename("agent-lab", "agents");
    wired.wait_until("the new name", |w| {
        w.has_label("agents")
            && w.app()
                .shell()
                .vm
                .workspace_activity
                .renaming_workspace_id
                .is_none()
    });
    assert_eq!(wired.app().shell().vm.workspace_activity.action_error, None);
}

#[test]
fn a_late_rename_result_is_dropped_after_the_list_reappears() {
    let mut wired = Wired::start(configured_relay());
    wired.wait_for_demo_workspaces();
    let hold = wired.relay.hold("workspace.rename");
    wired
        .relay
        .fail("workspace.rename", "denied", "not allowed");
    wired.rename("agent-lab", "agents");
    wired.wait_until("the held rename", |_| hold.started());
    assert_eq!(
        wired
            .app()
            .shell()
            .vm
            .workspace_activity
            .renaming_workspace_id
            .as_deref(),
        Some("WS-DEMO-1")
    );

    wired.open_settings();
    wired.open_workspaces();
    hold.release();
    wired.wait_until("every action to report", |w| w.app().pending_actions() == 0);
    wired.harness.run_steps(2);
    let activity = &wired.app().shell().vm.workspace_activity;
    assert_eq!(activity.action_error, None);
    assert_eq!(activity.renaming_workspace_id, None);
    assert!(!wired.has_label("denied: not allowed"));
}

#[test]
fn save_and_reconnect_persists_and_reconnects() {
    let mut wired = Wired::start(Setup::default());
    wired.wait_until("the offline error", |w| {
        w.connection() == ConnectionState::Error(OFFLINE.to_owned())
    });
    wired.open_settings();
    wired.type_host(HOST);
    wired.click_scrolled("[ SAVE AND RECONNECT ]");

    assert_eq!(wired.saved().host, HOST);
    assert_eq!(wired.app().controller().options().host, HOST);
    wired.wait_for_demo_workspaces();
    // Pairing comes first, then the socket's first call lists the workspaces.
    let requests = wired.relay.requests();
    assert_eq!(
        requests.first().map(String::as_str),
        Some("POST /v1/devices/me/register")
    );
    assert_eq!(
        requests
            .iter()
            .filter(|r| r.as_str() == "POST /v1/devices/me/register")
            .count(),
        1
    );
    assert_eq!(
        wired.relay.methods().first().map(String::as_str),
        Some("workspace.list")
    );
}

#[test]
fn a_typed_host_reaches_disk_before_reconnect() {
    let mut wired = Wired::start(Setup::default());
    wired.open_settings();
    wired.type_host("my-mac");
    assert_eq!(wired.saved().host, "my-mac");
    assert!(wired.relay.requests().is_empty(), "nothing dialed yet");
}

#[test]
fn try_demo_mode_writes_the_flag() {
    let mut wired = Wired::start(Setup::default());
    wired.open_settings();
    wired.click_scrolled("[ TRY DEMO MODE ]");
    assert!(wired.saved().demo_mode);
    wired.wait_for_demo_workspaces();
}

#[test]
fn leaving_demo_with_no_host_shows_no_workspaces() {
    // The demo stores used to stay behind (a Swift bug, CmuxRemoteApp.swift:284-297), so the
    // next refresh listed the demo workspaces as a connected Mac.
    let mut wired = Wired::start(Setup {
        config: Some("demo_mode = true\n"),
        ..Setup::default()
    });
    wired.wait_for_demo_workspaces();
    wired.open_settings();
    wired.click_scrolled("[ EXIT DEMO MODE ]");
    wired.wait_until("the missing-host error", |w| {
        w.connection() == ConnectionState::Error(MISSING_HOST.to_owned())
    });
    wired.open_workspaces();
    wired.wait_until("the offline error", |w| {
        w.connection() == ConnectionState::Error(OFFLINE.to_owned())
    });
    wired.wait_until("every action to report", |w| w.app().pending_actions() == 0);
    assert!(wired.workspace_names().is_empty());
    assert!(!wired.has_label("relay connected"));
}

#[test]
fn a_failed_save_shows_the_banner_and_reconnect_still_dials() {
    let mut wired = Wired::start(Setup::default());
    // A file where the config directory should be makes every save fail.
    std::fs::write(wired.dir.0.join(CONFIG_DIR), "").unwrap();
    wired.open_settings();
    wired.type_host(HOST);
    wired.wait_until("the save banner", |w| {
        w.app().settings_written() && w.has_label_containing("could not save the settings")
    });
    wired.click_scrolled("[ SAVE AND RECONNECT ]");
    wired.wait_for_demo_workspaces();
    assert!(
        wired
            .relay
            .requests()
            .contains(&"POST /v1/devices/me/register".to_owned())
    );
    wired.open_settings();
    assert!(wired.has_label_containing("could not save the settings"));
}

#[test]
fn settings_are_stored_as_they_change() {
    // `@AppStorage` writes every change, before any reconnect.
    let mut wired = Wired::start(Setup::default());
    wired.open_settings();
    wired.click_scrolled("Increment port");
    wired.click_scrolled("Local desktop notifications");
    let saved = wired.saved();
    assert_eq!(saved.port, 4400);
    assert!(!saved.local_notifications_enabled);
    assert!(
        !wired
            .app()
            .controller()
            .stores()
            .notifications
            .read(|n| n.local_notifications_enabled)
    );
}

#[test]
fn a_bad_config_shows_a_banner_until_a_save_moves_it_aside() {
    let bad = "port = \"not a number\"\n";
    let mut wired = Wired::start(Setup {
        config: Some(bad),
        ..Setup::default()
    });
    wired.open_settings();
    assert!(wired.has_label_containing("the settings file is not valid"));
    assert_eq!(std::fs::read_to_string(wired.config_path()).unwrap(), bad);

    wired.click_scrolled("Local desktop notifications");
    assert!(!wired.saved().local_notifications_enabled);
    let kept = wired.config_path().with_extension("toml.bad");
    assert_eq!(std::fs::read_to_string(kept).unwrap(), bad);
    // The banner now says where the file went, and no longer that defaults are in use.
    wired.wait_until("the reworded banner", |w| {
        w.has_label(
            "the unreadable settings file was kept as config.toml.bad; settings are saved again",
        )
    });
    assert!(!wired.has_label_containing("defaults are in use"));
}

#[test]
fn unpair_resets_the_ui() {
    let mut wired = Wired::start(configured_relay());
    wired.wait_for_demo_workspaces();
    wired.open_settings();
    wired.click_scrolled("[ UNPAIR THIS DEVICE ]");
    wired.wait_until("the reset", |w| {
        w.app().shell().vm.workspaces.workspaces.is_empty()
            && w.connection() == ConnectionState::Disconnected
    });
    wired.wait_until("the unpair to report", |w| w.app().pending_actions() == 0);
    assert!(wired.has_label("disconnected"));
    assert!(
        wired
            .relay
            .requests()
            .contains(&"DELETE /v1/devices/me".to_owned())
    );
    assert!(wired.relay.credentials().keys().is_empty());
    assert_eq!(wired.app().shell().vm.settings.unpair_error, None);
}

#[test]
fn a_failed_unpair_step_is_shown() {
    let relay = FakeRelay::new();
    relay.refuse_revoke();
    let mut wired = Wired::start(Setup {
        relay: Some(relay),
        ..configured_relay()
    });
    wired.wait_for_demo_workspaces();
    wired.open_settings();
    wired.click_scrolled("[ UNPAIR THIS DEVICE ]");
    let line = "unpair: revoking the pairing on the Mac failed: the relay is unavailable \
                (HTTP 500). The pairing on this computer is already gone.";
    wired.wait_until("the unpair error", |w| w.has_label(line));
    // The local pairing is gone and the UI reset anyway.
    assert!(wired.relay.credentials().keys().is_empty());
    assert!(wired.app().shell().vm.workspaces.workspaces.is_empty());
}

#[test]
fn a_failed_unpair_survives_leaving_settings_until_a_live_connection() {
    let relay = FakeRelay::new();
    relay.refuse_revoke();
    let revoke = relay.hold_revoke();
    let mut wired = Wired::start(Setup {
        relay: Some(relay),
        ..configured_relay()
    });
    wired.wait_for_demo_workspaces();
    wired.open_settings();
    wired.click_scrolled("[ UNPAIR THIS DEVICE ]");
    wired.wait_until("the held revoke", |_| revoke.started());

    // The result lands while Settings has been left and reopened: it is kept.
    wired.open_workspaces();
    wired.open_settings();
    revoke.release();
    wired.wait_until("the unpair error", |w| w.unpair_line().is_some());
    wired.open_workspaces();
    wired.open_settings();
    assert!(wired.has_label_containing("unpair: revoking the pairing on the Mac failed"));

    // Pairing again and connecting clears it.
    wired.click_scrolled("[ SAVE AND RECONNECT ]");
    wired.wait_until("the line to clear", |w| {
        w.connection() == ConnectionState::Connected && w.unpair_line().is_none()
    });
}

#[test]
fn a_denied_registration_shows_swifts_message() {
    let relay = FakeRelay::new();
    relay.deny_registration();
    let registration = relay.hold_registration();
    let mut wired = Wired::start(Setup {
        relay: Some(relay),
        ..configured_relay()
    });
    // The offline store's refresh lands first, as it does on iOS while pairing runs.
    wired.wait_until("the offline error", |w| {
        w.connection() == ConnectionState::Error(OFFLINE.to_owned())
    });
    registration.release();
    wired.wait_until("the denial", |w| {
        w.connection() == ConnectionState::Error(DENIED.to_owned())
    });
    wired.open_settings();
    assert!(wired.has_label(&format!("error: {DENIED}")));
}

#[test]
fn the_test_notification_reports_both_paths_in_demo() {
    // Demo mode has no RPC client (`bootstrapDemo` sets none), so the round trip cannot
    // start; the local line follows the setting.
    let mut wired = Wired::start(Setup {
        args: &["--demo"],
        ..Setup::default()
    });
    wired.wait_for_demo_workspaces();
    wired.open_settings();
    let banners = Arc::new(AtomicUsize::new(0));
    {
        let banners = banners.clone();
        wired
            .app()
            .controller()
            .stores()
            .notifications
            .set_on_new(move |_| {
                banners.fetch_add(1, Ordering::SeqCst);
            });
    }
    wired.click_scrolled("[ SEND TEST NOTIFICATION ]");
    // No presenter until M5, so the line does not claim a banner was shown.
    assert!(wired.has_label("local: no desktop banner yet (M5)"));
    assert!(wired.has_label("round-trip: failed: relay disconnected"));
    assert_eq!(banners.load(Ordering::SeqCst), 1, "a banner was requested");
    assert!(
        wired
            .app()
            .controller()
            .stores()
            .notifications
            .read(|n| n.items.iter().any(|r| r.title == "cmux test notification"))
    );
}

#[test]
fn a_live_test_notification_completes_its_round_trip() {
    let mut wired = Wired::start(configured_relay());
    wired.wait_for_demo_workspaces();
    wired.open_settings();
    wired.click_scrolled("[ SEND TEST NOTIFICATION ]");
    wired.wait_until("the round trip", |w| {
        w.has_label("round-trip: sent, arriving in Inbox shortly")
    });
    assert!(
        wired
            .relay
            .methods()
            .contains(&"notification.create".to_owned())
    );
}

#[test]
fn reopening_settings_drops_a_late_round_trip() {
    let mut wired = Wired::start(configured_relay());
    wired.wait_for_demo_workspaces();
    let hold = wired.relay.hold("notification.create");
    wired.open_settings();
    wired.click_scrolled("[ SEND TEST NOTIFICATION ]");
    assert!(wired.has_label("round-trip: sending…"));
    wired.wait_until("the held round trip", |_| hold.started());

    wired.open_workspaces();
    wired.open_settings();
    hold.release();
    wired.wait_until("every action to report", |w| w.app().pending_actions() == 0);
    wired.harness.run_steps(2);
    assert!(!wired.has_label_containing("round-trip:"));
}

#[test]
fn with_local_banners_off_the_test_requests_none() {
    let mut wired = Wired::start(Setup {
        args: &["--demo"],
        ..Setup::default()
    });
    wired.wait_for_demo_workspaces();
    let banners = Arc::new(AtomicUsize::new(0));
    {
        let banners = banners.clone();
        wired
            .app()
            .controller()
            .stores()
            .notifications
            .set_on_new(move |_| {
                banners.fetch_add(1, Ordering::SeqCst);
            });
    }
    wired.open_settings();
    wired.click_scrolled("Local desktop notifications");
    wired.click_scrolled("[ SEND TEST NOTIFICATION ]");
    assert!(wired.has_label("local: failed: local notifications disabled; Inbox only"));
    assert_eq!(banners.load(Ordering::SeqCst), 0);
    assert!(
        wired
            .app()
            .controller()
            .stores()
            .notifications
            .read(|n| n.items.iter().any(|r| r.title == "cmux test notification"))
    );
}

#[test]
fn a_close_removes_the_workspace() {
    let mut wired = Wired::start(configured_relay());
    wired.wait_for_demo_workspaces();
    wired.click("Close workspace study-bot");
    wired.click("Close study-bot");
    wired.wait_until("study-bot gone", |w| {
        !w.workspace_names().contains(&"study-bot".to_owned())
            && w.activity().closing_workspace_id.is_none()
    });
    assert_eq!(wired.activity().action_error, None);
    assert!(
        wired
            .relay
            .methods()
            .contains(&"workspace.close".to_owned())
    );
}

#[test]
fn a_close_failure_shows_the_banner_and_clears_the_id() {
    let mut wired = Wired::start(configured_relay());
    wired.wait_for_demo_workspaces();
    wired.relay.fail("workspace.close", "busy", "try later");
    wired.click("Close workspace study-bot");
    wired.click("Close study-bot");
    wired.wait_until("the close to fail", |w| w.activity().action_error.is_some());
    assert_eq!(wired.activity().closing_workspace_id, None);
    assert_eq!(
        wired.activity().action_error.as_deref(),
        Some("busy: try later")
    );
    assert!(wired.has_label("busy: try later"));
    assert!(wired.workspace_names().contains(&"study-bot".to_owned()));
}

#[test]
fn an_older_refresh_does_not_end_the_spinner_of_a_newer_one() {
    let mut wired = Wired::start(configured_relay());
    wired.wait_for_demo_workspaces();
    wired.wait_until("every action to report", |w| w.app().pending_actions() == 0);
    let first = wired.relay.hold_next("workspace.list");
    let second = wired.relay.hold_next("workspace.list");
    wired.harness.key_press(Key::F5);
    wired.wait_until("the first held refresh", |_| first.started());
    wired.harness.key_press(Key::F5);
    wired.wait_until("the second held refresh", |_| second.started());
    assert!(wired.activity().refreshing);

    first.release();
    wired.wait_until("the first refresh to report", |w| {
        w.app().pending_actions() == 1
    });
    assert!(wired.activity().refreshing, "the newer refresh still runs");

    second.release();
    wired.wait_until("the second refresh to report", |w| {
        w.app().pending_actions() == 0
    });
    assert!(!wired.activity().refreshing);
}

#[test]
fn a_stale_rename_does_not_clobber_a_newer_one() {
    let mut wired = Wired::start(configured_relay());
    wired.wait_for_demo_workspaces();
    let first = wired.relay.hold_next("workspace.rename");
    let second = wired.relay.hold_next("workspace.rename");
    wired.rename("agent-lab", "agents");
    wired.wait_until("the first held rename", |_| first.started());

    wired.open_settings();
    wired.open_workspaces();
    wired.rename("study-bot", "bots");
    wired.wait_until("the second held rename", |_| second.started());
    first.release();
    wired.wait_until("the first rename to report", |w| {
        w.app().pending_actions() <= 1
    });
    wired.harness.run_steps(2);
    assert_eq!(
        wired.activity().renaming_workspace_id.as_deref(),
        Some("WS-DEMO-2")
    );
    second.release();
    wired.wait_until("the second rename to finish", |w| {
        w.activity().renaming_workspace_id.is_none() && w.has_label("bots")
    });
}

#[test]
fn a_create_adds_the_typed_workspace() {
    let mut wired = Wired::start(configured_relay());
    wired.wait_for_demo_workspaces();
    wired.click("New workspace");
    wired
        .harness
        .get_by_role_and_label(Role::TextInput, "New Workspace")
        .type_text("scratch");
    wired.harness.run_steps(1);
    wired.click("Create");
    wired.wait_until("scratch listed", |w| {
        w.workspace_names().contains(&"scratch".to_owned())
    });
    assert!(
        wired
            .relay
            .methods()
            .contains(&"workspace.create".to_owned())
    );
}

// MARK: ACTIVE

/// The first rows `screen.full` shows for a demo surface.
fn demo_rows(surface_id: &str) -> Vec<String> {
    demo::screen_full(surface_id).unwrap().rows
}

impl Wired {
    fn active(&self) -> &cmux_remote::active_state::ActiveState {
        &self.app().shell().vm.active
    }

    /// Clicks the node with an iOS accessibility identifier.
    fn tap_id(&mut self, id: &str) {
        self.harness
            .get_by(|node| node.author_id() == Some(id))
            .click();
        self.settle();
    }

    /// The input status line (`InputStatusMessage`).
    fn status(&self) -> String {
        self.harness
            .query_by(|node| node.author_id() == Some("InputStatusMessage"))
            .and_then(|node| node.value())
            .unwrap_or_default()
    }

    /// Whether the node with an iOS identifier is disabled and whether it has focus.
    fn disabled_and_focused(&self, id: &str) -> (bool, bool) {
        let node = self.harness.get_by(|node| node.author_id() == Some(id));
        let node = node.accesskit_node();
        (node.is_disabled(), node.is_focused())
    }

    /// Whether ACTIVE shows `surface_id` with the rows of its demo screen.
    fn shows(&self, surface_id: &str) -> bool {
        let surface = &self.active().surface;
        surface.subscribed.as_deref() == Some(surface_id)
            && surface.grid.raw_rows() == demo_rows(surface_id)
    }

    /// Opens ACTIVE on agent-lab and waits until it shows claude-code and the battery, the
    /// last of `.task`'s calls.
    fn open_agent_lab(&mut self) {
        self.wait_for_demo_workspaces();
        self.click("agent-lab");
        self.wait_until("claude-code on screen", |w| {
            w.shows("SF-DEMO-1A") && w.active().battery.percent == Some(88)
        });
        self.wait_until("ACTIVE's calls to report", |w| {
            w.app().pending_actions() == 0
        });
    }

    fn count(&self, method: &str) -> usize {
        self.relay.methods().iter().filter(|m| *m == method).count()
    }
}

/// A pointer move with the primary button pressed or released at `pos`.
fn pointer(wired: &mut Wired, pos: Pos2, pressed: bool) {
    wired.harness.event(Event::PointerMoved(pos));
    wired.harness.event(Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    });
    wired.harness.step();
}

/// A screen push that changes nothing on screen keeps the selection: the grid keeps its
/// epoch, so the terminal does not dismiss what was selected.
#[test]
fn a_selection_survives_a_screen_push_that_changes_nothing() {
    let mut wired = Wired::start(configured_relay());
    wired.wait_for_demo_workspaces();
    wired.click("Selection Lab");
    wired.wait_until("the selection lab on screen", |w| {
        w.shows("SF-DEMO-SELECTION") && w.app().pending_actions() == 0
    });
    let viewport = wired
        .harness
        .get_by(|node| node.author_id() == Some("TerminalViewport"))
        .rect();
    let at = |dx: f32| {
        pos2(
            viewport.left() + viewport.width() * dx,
            viewport.top() + viewport.height() * 0.2,
        )
    };
    let (from, to) = (at(0.1), at(0.5));
    pointer(&mut wired, from, true);
    let pressed = wired.harness.ctx.input(|input| input.time);
    while wired.harness.ctx.input(|input| input.time) - pressed < 0.6 {
        wired.harness.step();
    }
    for step in 1..=4u8 {
        let t = f32::from(step) / 4.0;
        wired.harness.event(Event::PointerMoved(from.lerp(to, t)));
        wired.harness.step();
    }
    pointer(&mut wired, to, false);
    wired.settle();
    let selected = |w: &Wired| {
        w.harness
            .get_by(|node| node.author_id() == Some("TerminalViewport"))
            .value()
            .unwrap_or_default()
            .contains("characters selected")
    };
    assert!(selected(&wired), "the drag selects");

    let mut frame = demo::screen_full("SF-DEMO-SELECTION").unwrap();
    frame.rev = wired.active().surface.rev + 1;
    let rev = frame.rev;
    wired.relay.push(&PushFrame::ScreenFull(frame));
    wired.wait_until("the push", |w| w.active().surface.rev == rev);
    wired.harness.run_steps(2);
    assert!(wired.shows("SF-DEMO-SELECTION"));
    assert!(selected(&wired), "the selection survives the push");
    assert!(wired.has_label("Copy terminal selection"));
}

#[test]
fn opening_active_subscribes_and_the_pushed_screen_paints() {
    let mut wired = Wired::start(configured_relay());
    wired.wait_for_demo_workspaces();
    // Only the relay's push can paint while the store's own read is held.
    let read = wired.relay.hold("surface.read_text");
    wired.click("agent-lab");
    wired.wait_until("the pushed screen", |w| w.shows("SF-DEMO-1A"));
    assert_eq!(wired.active().surface.rev, 1);
    assert_eq!(
        wired.active().view.active_surface_id.as_deref(),
        Some("SF-DEMO-1A")
    );
    let scroll = wired.active().view.scroll_to_bottom_request;
    let methods = wired.relay.methods();
    assert!(
        methods.contains(&"surface.subscribe".to_owned()),
        "{methods:?}"
    );

    // `subscribeAndPinToBottom` pins the terminal once the subscribe has returned.
    read.release();
    wired.wait_until("the subscribe to return", |w| {
        w.active().view.scroll_to_bottom_request != scroll
    });
}

#[test]
fn a_command_submit_sends_the_text_then_enter() {
    let mut wired = Wired::start(configured_relay());
    wired.open_agent_lab();
    wired.tap_id("CommandComposerField");
    wired.harness.event(Event::Text("ls -la".to_owned()));
    wired.harness.run_steps(1);
    wired.harness.key_press(Key::Enter);
    // The store's status changes when the call returns; the draft clears when the view
    // hears of it (`completeSubmit`), a frame or more later.
    wired.wait_until("the submit", |w| {
        w.status() == "Sent ls -la" && w.active().view.composer.draft.is_empty()
    });
    let sends: Vec<String> = wired
        .relay
        .methods()
        .into_iter()
        .filter(|m| m.starts_with("surface.send"))
        .collect();
    assert_eq!(sends, ["surface.send_text", "surface.send_key"]);
    // Nothing echoes into the terminal: the relay's frames are its only writer.
    assert!(wired.shows("SF-DEMO-1A"));
}

/// Types `command` into the CMD field and holds its `surface.send_text` at the relay.
fn hold_a_submit(wired: &mut Wired, command: &str) -> Hold {
    wired.tap_id("CommandComposerField");
    wired.harness.event(Event::Text(command.to_owned()));
    wired.harness.run_steps(1);
    wired.relay.hold("surface.send_text")
}

/// The field stays disabled while the submit is out, as Swift's is, and has focus again once
/// it returns: a desktop keeps typing in the field after a send.
fn focus_comes_back_after(wired: &mut Wired, send: &Hold, command: &str) {
    wired.wait_until("the held submit", |_| send.started());
    wired.wait_until("the CMD field disabled while the submit is out", |w| {
        w.disabled_and_focused("CommandComposerField").0
    });
    assert!(!send.finished());
    send.release();
    let sent = format!("Sent {command}");
    wired.wait_until(
        "the CMD field enabled and focused after the slow submit",
        |w| {
            w.status() == sent
                && w.active().view.composer.draft.is_empty()
                && w.disabled_and_focused("CommandComposerField") == (false, true)
        },
    );
}

#[test]
fn enter_keeps_the_command_field_focused_through_a_slow_submit() {
    let mut wired = Wired::start(configured_relay());
    wired.open_agent_lab();
    let send = hold_a_submit(&mut wired, "ls");
    wired.harness.key_press(Key::Enter);
    focus_comes_back_after(&mut wired, &send, "ls");
}

#[test]
fn the_submit_button_keeps_the_command_field_focused_through_a_slow_submit() {
    let mut wired = Wired::start(configured_relay());
    wired.open_agent_lab();
    let send = hold_a_submit(&mut wired, "pwd");
    wired
        .harness
        .get_by(|node| node.author_id() == Some("CommandSubmitButton"))
        .click();
    focus_comes_back_after(&mut wired, &send, "pwd");
}

#[test]
fn a_live_key_sends_a_key_after_focusing_the_surface() {
    let mut wired = Wired::start(configured_relay());
    wired.open_agent_lab();
    wired.tap_id("InputModeToggleButton");
    let before = wired.relay.methods().len();
    wired.harness.key_press(Key::Tab);
    wired.wait_until("the key", |w| w.status() == "Sent tab");
    assert_eq!(
        wired.relay.methods()[before..],
        ["surface.focus", "surface.send_key"]
    );
}

/// `sendOK`: the text `OK`, then Enter, stopping at the first failure.
#[test]
fn the_ok_key_sends_ok_then_enter_and_stops_at_a_failure() {
    let mut wired = Wired::start(configured_relay());
    wired.open_agent_lab();
    let before = wired.relay.methods().len();
    wired.tap_id("send OK and enter");
    wired.wait_until("OK and Enter", |w| {
        w.status() == "Sent enter" && w.app().pending_actions() == 0
    });
    assert_eq!(
        wired.relay.methods()[before..],
        ["surface.send_text", "surface.focus", "surface.send_key"]
    );
    assert_eq!(
        wired.relay.params_of("surface.send_text").last().unwrap()["text"],
        "OK"
    );
    assert_eq!(
        wired.relay.params_of("surface.send_key").last().unwrap()["key"],
        "enter"
    );

    wired
        .relay
        .fail("surface.send_text", "denied", "not allowed");
    let before = wired.relay.methods().len();
    wired.tap_id("send OK and enter");
    wired.wait_until("the failed OK", |w| {
        w.status() == "denied: not allowed" && w.app().pending_actions() == 0
    });
    assert_eq!(wired.relay.methods()[before..], ["surface.send_text"]);
}

/// Swift bug fixed: a key typed while OK's text is out lands after OK's Enter, not between
/// the text and the Enter. After a refused text, no Enter goes out and the key still does.
#[test]
fn a_key_typed_during_ok_lands_after_its_enter() {
    let mut wired = Wired::start(configured_relay());
    wired.open_agent_lab();
    let text = wired.relay.hold_next("surface.send_text");
    let before = wired.relay.methods().len();
    wired.tap_id("send OK and enter");
    wired.wait_until("the held OK text", |_| text.started());
    wired.tap_id("tab");
    text.release();
    // The fake relay answers each request on its own task, so which send reports last, and
    // so the status line, is not fixed; the order the requests arrived in is.
    wired.wait_until("OK and the key to report", |w| {
        text.finished() && w.app().pending_actions() == 0 && w.relay.methods().len() >= before + 5
    });
    assert_eq!(
        wired.relay.methods()[before..],
        [
            "surface.send_text",
            "surface.focus",
            "surface.send_key",
            "surface.focus",
            "surface.send_key"
        ]
    );
    let keys = wired.relay.params_of("surface.send_key");
    assert_eq!(keys[keys.len() - 2]["key"], "enter");
    assert_eq!(keys[keys.len() - 1]["key"], "tab");

    wired
        .relay
        .fail("surface.send_text", "denied", "not allowed");
    let before = wired.relay.methods().len();
    wired.tap_id("send OK and enter");
    wired.tap_id("tab");
    wired.wait_until("the refused OK and the key", |w| {
        w.app().pending_actions() == 0 && w.status() == "Sent tab"
    });
    assert_eq!(
        wired.relay.methods()[before..],
        ["surface.send_text", "surface.focus", "surface.send_key"]
    );
    assert_eq!(
        wired.relay.params_of("surface.send_key").last().unwrap()["key"],
        "tab"
    );
}

/// Swift starts each key as its own task, so a key does not wait for an earlier key's reply:
/// a second key reaches the relay while the first one's reply is still out, and after it.
#[test]
fn a_second_key_reaches_the_relay_while_the_first_waits_for_its_reply() {
    let mut wired = Wired::start(configured_relay());
    wired.open_agent_lab();
    wired.tap_id("InputModeToggleButton");
    let first = wired.relay.hold_next("surface.send_key");
    wired.harness.key_press(Key::Tab);
    wired.wait_until("the held key", |_| first.started());
    wired.harness.key_press(Key::ArrowUp);
    wired.wait_until("the second key at the relay", |w| {
        w.relay.params_of("surface.send_key").len() == 2
    });
    assert!(!first.finished(), "the first key's reply is still held");
    let keys: Vec<String> = wired
        .relay
        .params_of("surface.send_key")
        .iter()
        .map(|params| params["key"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(keys, ["tab", "up"]);
    first.release();
    wired.wait_until("both keys to report", |w| {
        first.finished() && w.app().pending_actions() == 0
    });
    // The first key answered last and did not time out waiting for its turn.
    assert_eq!(wired.status(), "Sent tab");
}

/// The relay runs one connection's actions in FIFO order, so a key's focus and key go out
/// together, and the next key does not wait for the focus reply.
#[test]
fn keys_reach_the_relay_while_their_focus_replies_are_held() {
    let mut wired = Wired::start(configured_relay());
    wired.open_agent_lab();
    wired.tap_id("InputModeToggleButton");
    let focus = wired.relay.hold("surface.focus");
    let before = wired.relay.methods().len();
    wired.harness.key_press(Key::Tab);
    wired.harness.key_press(Key::ArrowUp);
    wired.wait_until("both keys at the relay", |w| {
        w.relay.methods().len() >= before + 4
    });
    assert!(!focus.finished(), "no focus reply has gone out");
    assert_eq!(
        wired.relay.methods()[before..],
        [
            "surface.focus",
            "surface.send_key",
            "surface.focus",
            "surface.send_key"
        ]
    );
    let keys: Vec<String> = wired
        .relay
        .params_of("surface.send_key")
        .iter()
        .map(|params| params["key"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(keys[keys.len() - 2..], ["tab", "up"]);
    focus.release();
    wired.wait_until("both keys to report", |w| w.app().pending_actions() == 0);
    assert!(wired.status().starts_with("Sent "), "{}", wired.status());
}

/// Swift's subscribe switches the store before its first `await`, so the old surface's rows
/// never show under the new chip, even while another call is out.
#[test]
fn a_chip_switch_never_paints_the_old_rows_under_the_new_chip() {
    let mut wired = Wired::start(configured_relay());
    wired.open_agent_lab();
    let battery = wired.relay.hold("host.battery");
    wired.tap_id("HostBatteryBadge");
    wired.wait_until("the held battery refresh", |_| battery.started());
    let subscribe = wired.relay.hold_next("surface.subscribe");
    wired.harness.get_by_label("codex").click();
    wired.harness.run_steps(2);
    let surface = &wired.active().surface;
    assert_eq!(
        wired.active().view.active_surface_id.as_deref(),
        Some("SF-DEMO-1B")
    );
    assert_eq!(surface.subscribed.as_deref(), Some("SF-DEMO-1B"));
    assert!(
        surface.grid.raw_rows().iter().all(String::is_empty),
        "the terminal is blank until codex's screen arrives"
    );
    subscribe.release();
    battery.release();
    wired.wait_until("codex on screen", |w| {
        w.shows("SF-DEMO-1B") && battery.finished() && w.app().pending_actions() == 0
    });
}

#[test]
fn the_status_line_goes_sending_then_sent_then_failed() {
    let mut wired = Wired::start(configured_relay());
    wired.open_agent_lab();
    let key = wired.relay.hold("surface.send_key");
    wired.tap_id("esc");
    wired.wait_until("the held key", |w| w.status() == "Sending…");
    assert_eq!(wired.active().surface.input_status, InputStatus::Sending);
    key.release();
    wired.wait_until("the sent key", |w| w.status() == "Sent esc");

    wired
        .relay
        .fail("surface.send_key", "denied", "not allowed");
    wired.tap_id("esc");
    wired.wait_until("the failed key", |w| w.status() == "denied: not allowed");
    assert_eq!(
        wired.active().surface.input_status,
        InputStatus::Failed("denied: not allowed".to_owned())
    );
}

#[test]
fn a_checksum_mismatch_reads_the_screen_again() {
    let mut wired = Wired::start(configured_relay());
    wired.open_agent_lab();
    let reads = wired.count("surface.read_text");
    let rev = wired.active().surface.rev;
    wired.relay.push(&PushFrame::ScreenChecksum(ScreenChecksum {
        surface_id: "SF-DEMO-1A".to_owned(),
        rev,
        hash: "0000000000000000".to_owned(),
    }));
    wired.wait_until("the resync", |w| {
        w.count("surface.read_text") == reads + 1 && w.active().surface.rev == rev + 1
    });
    assert!(wired.shows("SF-DEMO-1A"));
}

#[test]
fn a_read_that_returns_after_a_surface_switch_does_not_paint() {
    let mut wired = Wired::start(configured_relay());
    wired.wait_for_demo_workspaces();
    // claude-code's subscribe ends with a read; it is held until codex is on screen.
    let late = wired.relay.hold_next("surface.read_text");
    wired.click("agent-lab");
    wired.wait_until("claude-code from its push", |w| {
        w.shows("SF-DEMO-1A") && late.started()
    });

    wired.click("codex");
    // Only claude-code's subscribe, held on its read, is still out.
    wired.wait_until("codex on screen, its subscribe done", |w| {
        w.shows("SF-DEMO-1B") && w.app().pending_actions() == 1
    });
    let shown = wired.active().surface.rev;
    late.release();
    // The late read answers with claude-code's text; the store drops it, and the subscribe
    // that made it reports.
    wired.wait_until("the late read to be answered", |w| {
        late.finished() && w.app().pending_actions() == 0
    });
    wired.harness.run_steps(2);
    assert!(wired.shows("SF-DEMO-1B"));
    assert_eq!(wired.active().surface.rev, shown);
}

#[test]
fn closing_the_shown_surface_falls_back_to_the_next_one() {
    let mut wired = Wired::start(configured_relay());
    wired.open_agent_lab();
    wired.click("Close surface claude-code");
    wired.click("Close claude-code");
    wired.wait_until("codex on screen", |w| {
        w.shows("SF-DEMO-1B") && !w.active().view.surface_action_in_flight
    });
    assert_eq!(
        wired.active().view.active_surface_id.as_deref(),
        Some("SF-DEMO-1B")
    );
    let ids: Vec<String> = wired
        .app()
        .shell()
        .vm
        .workspaces
        .surfaces("WS-DEMO-1")
        .iter()
        .map(|s| s.id.clone())
        .collect();
    assert_eq!(ids, ["SF-DEMO-1B", "SF-DEMO-1C"]);
    let methods = wired.relay.methods();
    let close = methods.iter().position(|m| m == "surface.close").unwrap();
    assert!(
        methods[close..].contains(&"surface.unsubscribe".to_owned()),
        "{methods:?}"
    );
    assert!(!wired.has_label("claude-code"));
}

/// Linux fix: a close that returns after ACTIVE appeared again. The new ACTIVE never shows
/// the surface being closed, so when the close lands the store is on a live surface and its
/// chip is the selected one. Swift's new view would show the closed surface's id with no
/// chip, while its old task moves the store to the fallback.
#[test]
fn a_close_that_returns_after_active_reappeared_leaves_a_live_surface_with_its_chip() {
    let mut wired = Wired::start(configured_relay());
    wired.open_agent_lab();
    let close = wired.relay.hold("surface.close");
    wired.click("Close surface claude-code");
    wired.click("Close claude-code");
    wired.wait_until("the held close", |_| close.started());

    wired.tap_id("WorkspaceBackButton");
    wired.click("agent-lab");
    wired.wait_until("ACTIVE again", |w| {
        w.app().shell().tab() == Tab::Active && w.app().pending_actions() == 1
    });
    close.release();
    wired.wait_until("the close to report", |w| {
        close.finished()
            && w.app().pending_actions() == 0
            && w.app().shell().vm.workspaces.surfaces("WS-DEMO-1").len() == 2
    });
    wired.harness.run_steps(2);
    let active = wired.active();
    let subscribed = active.surface.subscribed.clone().unwrap();
    assert_ne!(subscribed, "SF-DEMO-1A", "not the closed surface");
    assert_eq!(active.view.active_surface_id.as_ref(), Some(&subscribed));
    let chips = wired.app().shell().vm.workspaces.surfaces("WS-DEMO-1");
    assert!(chips.iter().any(|surface| surface.id == subscribed));
    assert!(wired.shows(&subscribed));
}

/// Closing the middle surface shows the next one, not the first one left.
#[test]
fn closing_the_shown_middle_surface_falls_back_to_the_next_one_not_the_first() {
    let mut wired = Wired::start(configured_relay());
    wired.open_agent_lab();
    wired.click("codex");
    wired.wait_until("codex on screen", |w| {
        w.shows("SF-DEMO-1B") && w.app().pending_actions() == 0
    });
    wired.click("Close surface codex");
    wired.click("Close codex");
    wired.wait_until("omx on screen", |w| {
        w.shows("SF-DEMO-1C") && !w.active().view.surface_action_in_flight
    });
    assert_eq!(
        wired.active().view.active_surface_id.as_deref(),
        Some("SF-DEMO-1C")
    );
    let ids: Vec<String> = wired
        .app()
        .shell()
        .vm
        .workspaces
        .surfaces("WS-DEMO-1")
        .iter()
        .map(|s| s.id.clone())
        .collect();
    assert_eq!(ids, ["SF-DEMO-1A", "SF-DEMO-1C"]);
}

/// The store keeps the refusal (`subscriptionError`), the terminal stays blank, and the
/// status line shows it.
#[test]
fn a_refused_subscribe_shows_the_store_error() {
    let mut wired = Wired::start(configured_relay());
    wired.wait_for_demo_workspaces();
    wired
        .relay
        .fail("surface.subscribe", "not_found", "no such surface");
    wired.click("agent-lab");
    wired.wait_until("the refusal", |w| {
        w.status() == "Couldn't open this terminal (not_found)"
    });
    let surface = &wired.active().surface;
    assert_eq!(surface.subscribed.as_deref(), Some("SF-DEMO-1A"));
    assert!(surface.grid.raw_rows().iter().all(String::is_empty));
    assert!(
        !wired
            .relay
            .methods()
            .contains(&"surface.read_text".to_owned())
    );
}

#[test]
fn the_battery_badge_shows_the_host_status_store() {
    let mut wired = Wired::start(configured_relay());
    wired.open_agent_lab();
    assert!(wired.has_label("MacBook battery 88 percent, charging"));
    wired.relay.answer(
        "host.battery",
        serde_json::json!({
            "available": true,
            "percent": 41,
            "state": "discharging",
            "is_charging": false,
            "power_source": "Battery Power",
        }),
    );
    let before = wired.count("host.battery");
    wired.tap_id("HostBatteryBadge");
    wired.wait_until("the new level on the badge", |w| {
        w.count("host.battery") == before + 1 && w.has_label("MacBook battery 41 percent")
    });
    assert_eq!(wired.active().battery.percent, Some(41));
    assert!(!wired.has_label("MacBook battery 88 percent, charging"));
}

/// SwiftUI drops the writes of a task whose view's `@State` was rebuilt. Swift's task would
/// still subscribe the store to the new surface behind the new view; here the follow-up is
/// dropped with the rest, so the terminal and the chips agree.
#[test]
fn a_create_that_returns_after_active_reappeared_changes_nothing() {
    let mut wired = Wired::start(configured_relay());
    wired.open_agent_lab();
    let create = wired.relay.hold("surface.create");
    wired.tap_id("NewSurfaceButton");
    wired.wait_until("the held create", |_| create.started());

    wired.tap_id("WorkspaceBackButton");
    wired.click("agent-lab");
    wired.wait_until("ACTIVE again", |w| {
        w.app().shell().tab() == Tab::Active && w.shows("SF-DEMO-1A")
    });
    create.release();
    wired.wait_until("the create to report", |w| {
        w.app().pending_actions() == 0
            && w.app().shell().vm.workspaces.surfaces("WS-DEMO-1").len() == 4
    });
    wired.harness.run_steps(4);
    assert_eq!(
        wired.active().view.active_surface_id.as_deref(),
        Some("SF-DEMO-1A")
    );
    assert!(wired.shows("SF-DEMO-1A"));
    assert!(!wired.active().view.surface_action_in_flight);
}
