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
use cmux_client::testing::FakeRelay;
use cmux_remote::cli::Options;
use cmux_remote::theme;
use cmux_remote::view_model::{ConnectionState, Tab};
use cmux_remote::wiring::{Launch, WiredApp};
use eframe::egui::accesskit::Role;
use eframe::egui::{Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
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
