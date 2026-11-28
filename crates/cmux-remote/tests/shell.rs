//! Headless UI tests for the app shell. They drive the real `eframe::App` without a window
//! or GPU.

use cmux_remote::app::{ActionMode, CmuxApp};
use cmux_remote::cli::{self, Command, Options};
use cmux_remote::view_model::{Tab, UiAction};
use cmux_remote::views::splash;
use cmux_remote::{sample, theme};
use eframe::egui::{Key, Modifiers, accesskit::Role};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

const NARROW: f32 = 400.0;
const WIDE: f32 = 1200.0;

fn skip_splash() -> Options {
    Options {
        demo: false,
        skip_splash: true,
    }
}

fn harness_with(app: CmuxApp, width: f32) -> Harness<'static, CmuxApp> {
    Harness::builder()
        .with_size([width, 860.0])
        .with_context_setup(theme::install)
        .build_eframe(move |_| app)
}

/// The demo sample, applying actions locally, with the splash skipped.
fn local(width: f32) -> Harness<'static, CmuxApp> {
    let mut harness = harness_with(CmuxApp::sample(&skip_splash()), width);
    harness.run();
    harness
}

/// The demo sample with actions queued for the test to inspect.
fn queued(width: f32) -> Harness<'static, CmuxApp> {
    let app = CmuxApp::new(sample::demo(), &skip_splash(), ActionMode::Queue);
    let mut harness = harness_with(app, width);
    harness.run();
    // The list asks for a refresh when it first appears.
    assert_eq!(
        harness.state_mut().drain_actions(),
        [UiAction::RefreshWorkspaces]
    );
    harness
}

#[test]
fn skipping_the_splash_shows_workspaces_on_the_first_frame() {
    let options = match cli::parse(["--cmux-skip-splash"], None) {
        Ok(Command::Run(options)) => options,
        other => panic!("unexpected parse result {other:?}"),
    };
    let mut harness = harness_with(CmuxApp::sample(&options), WIDE);
    harness.step();
    assert!(!harness.state().splash_visible());
    harness.get_by_label("cmux");
    harness.get_by_label("remote");
}

#[test]
fn the_environment_variable_also_skips_the_splash() {
    let parsed = cli::parse(Vec::<String>::new(), Some("1"));
    assert_eq!(parsed, Ok(Command::Run(skip_splash())));
}

#[test]
fn the_splash_runs_then_hands_over_to_workspaces() {
    let app = CmuxApp::sample(&Options::default());
    let mut harness = harness_with(app, WIDE);
    harness.step();
    assert!(harness.state().splash_visible());
    assert!(harness.query_by_label("cmux").is_none());
    harness.get_by_label_contains("CMUX REMOTE");

    // The boot sequence lasts `total_duration()` (1.48 s); the harness steps 0.25 s a frame.
    let started = harness.ctx.input(|i| i.time);
    while harness.state().splash_visible() {
        harness.step();
        let elapsed = harness.ctx.input(|i| i.time) - started;
        assert!(
            elapsed <= splash::total_duration() + 0.5,
            "splash still up at {elapsed}s"
        );
    }
    harness.run();
    harness.get_by_label("cmux");
}

#[test]
fn tabs_switch_screens() {
    let mut harness = local(WIDE);
    assert_eq!(harness.state().tab(), Tab::Workspaces);

    harness.get_by_label("Settings").click();
    harness.run();
    assert_eq!(harness.state().tab(), Tab::Settings);
    harness.get_by_label("settings");
    harness.get_by_label("[ SAVE AND RECONNECT ]");

    harness.get_by_label("Inbox").click();
    harness.run();
    assert_eq!(harness.state().tab(), Tab::Inbox);
    harness.get_by_label("inbox");

    harness.get_by_label("Workspaces").click();
    harness.run();
    assert_eq!(harness.state().tab(), Tab::Workspaces);
    harness.get_by_label("agent-lab");
}

#[test]
fn the_tab_bar_hides_on_active_and_back_returns() {
    let mut harness = local(WIDE);
    harness.get_by_label("agent-lab").click();
    harness.run();
    assert_eq!(harness.state().tab(), Tab::Active);
    assert!(harness.query_by_label("Settings").is_none());
    assert!(harness.query_by_label_contains("unread inbox").is_none());
    // Selecting marks the workspace seen in the local reducer.
    assert_eq!(harness.state().vm.inbox.unread_count, 2);

    harness.get_by_label("Back").click();
    harness.run();
    assert_eq!(harness.state().tab(), Tab::Workspaces);
    harness.get_by_label("Settings");
}

#[test]
fn the_active_tab_can_be_picked_from_the_bar() {
    let mut harness = local(WIDE);
    harness.get_by_label("Active").click();
    harness.run();
    assert_eq!(harness.state().tab(), Tab::Active);
    harness.get_by_label("no workspace");
}

#[test]
fn the_inbox_badge_shows_the_unread_count() {
    let harness = local(WIDE);
    let badge = harness.get_by_label("3 unread inbox notifications");
    assert_eq!(badge.value().as_deref(), Some("3"));
}

#[test]
fn the_inbox_badge_caps_at_99_plus() {
    let mut vm = sample::demo();
    vm.inbox.unread_count = 150;
    let mut harness = harness_with(CmuxApp::new(vm, &skip_splash(), ActionMode::Queue), WIDE);
    harness.run();
    let badge = harness.get_by_label("150 unread inbox notifications");
    assert_eq!(badge.value().as_deref(), Some("99+"));

    harness.state_mut().vm.inbox.unread_count = 99;
    harness.run();
    let badge = harness.get_by_label("99 unread inbox notifications");
    assert_eq!(badge.value().as_deref(), Some("99"));
}

#[test]
fn the_inbox_badge_is_hidden_without_unread() {
    let mut vm = sample::demo();
    vm.inbox.unread_count = 0;
    let mut harness = harness_with(CmuxApp::new(vm, &skip_splash(), ActionMode::Queue), WIDE);
    harness.run();
    assert!(harness.query_by_label_contains("unread inbox").is_none());
}

#[test]
fn workspace_cards_show_unread_badges() {
    let harness = local(WIDE);
    // cmux-remote, agent-lab and infra-ops each have one unread notification.
    let badges: Vec<_> = harness.get_all_by_label("1 unread notifications").collect();
    assert_eq!(badges.len(), 3);
    assert!(badges.iter().all(|b| b.value().as_deref() == Some("1")));
}

#[test]
fn the_filter_narrows_the_list() {
    let mut harness = local(WIDE);
    harness.get_by_label("Filter workspaces").click();
    harness.run();
    harness.get_by_label("Filter workspaces").type_text("INFRA");
    harness.run();
    harness.get_by_label("infra-ops");
    assert!(harness.query_by_label("agent-lab").is_none());

    harness.get_by_label("Filter workspaces").type_text("zzz");
    harness.run();
    harness.get_by_label("[ no workspaces ]");
}

#[test]
fn creating_a_workspace_emits_a_trimmed_name() {
    let mut harness = queued(WIDE);
    harness.get_by_label("New workspace").click();
    harness.run();
    harness
        .get_by_role_and_label(Role::TextInput, "New Workspace")
        .type_text("  scratch  ");
    harness.run();
    harness.get_by_label("Create").click();
    harness.run();
    assert_eq!(
        harness.state_mut().drain_actions(),
        [UiAction::CreateWorkspace {
            name: "scratch".to_owned()
        }]
    );
    assert!(harness.query_by_label("Create").is_none());
}

#[test]
fn a_blank_name_creates_nothing() {
    let mut harness = queued(WIDE);
    harness.get_by_label("New workspace").click();
    harness.run();
    harness
        .get_by_role_and_label(Role::TextInput, "New Workspace")
        .type_text("   ");
    harness.run();
    harness.get_by_label("Create").click();
    harness.run();
    assert!(harness.state_mut().drain_actions().is_empty());
}

#[test]
fn escape_cancels_a_dialog() {
    let mut harness = queued(WIDE);
    harness.get_by_label("New workspace").click();
    harness.run();
    harness.key_press(Key::Escape);
    harness.run();
    assert!(harness.query_by_label("Create").is_none());
    assert!(harness.state_mut().drain_actions().is_empty());
}

#[test]
fn renaming_emits_the_new_title_and_disables_the_card() {
    let mut harness = queued(WIDE);
    harness.get_by_label("Rename workspace agent-lab").click();
    harness.run();
    let field = harness.get_by_role_and_label(Role::TextInput, "Rename Workspace");
    assert_eq!(field.value().as_deref(), Some("agent-lab"));
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.run();
    harness
        .get_by_role_and_label(Role::TextInput, "Rename Workspace")
        .type_text("agents");
    harness.run();
    harness.get_by_label("Rename").click();
    // The card shows a spinner while the rename runs, so the UI never settles.
    harness.run_steps(2);
    assert_eq!(
        harness.state_mut().drain_actions(),
        [UiAction::RenameWorkspace {
            workspace_id: "WS-DEMO-1".to_owned(),
            title: "agents".to_owned(),
        }]
    );
    let activity = &harness.state().vm.workspace_activity;
    assert_eq!(activity.renaming_workspace_id.as_deref(), Some("WS-DEMO-1"));
    // While a rename runs, the card's buttons are disabled.
    assert!(
        harness
            .get_by_label("Close workspace agent-lab")
            .accesskit_node()
            .is_disabled()
    );
}

#[test]
fn closing_asks_first_then_emits() {
    let mut harness = queued(WIDE);
    harness.get_by_label("Close workspace study-bot").click();
    harness.run();
    harness.get_by_label("This closes the workspace in cmux.");
    harness.get_by_label("Close study-bot").click();
    harness.run_steps(2);
    assert_eq!(
        harness.state_mut().drain_actions(),
        [UiAction::CloseWorkspace {
            workspace_id: "WS-DEMO-2".to_owned()
        }]
    );
    assert_eq!(
        harness
            .state()
            .vm
            .workspace_activity
            .closing_workspace_id
            .as_deref(),
        Some("WS-DEMO-2")
    );
}

#[test]
fn f5_and_ctrl_r_refresh_workspaces() {
    let mut harness = queued(WIDE);
    harness.key_press(Key::F5);
    harness.run();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::R);
    harness.run();
    assert_eq!(
        harness.state_mut().drain_actions(),
        [UiAction::RefreshWorkspaces, UiAction::RefreshWorkspaces]
    );
}

#[test]
fn the_drawer_picks_a_surface() {
    let mut harness = queued(WIDE);
    harness.get_by_label("study-bot").click();
    harness.run();
    let _ = harness.state_mut().drain_actions();
    harness.get_by_label("Surfaces").click();
    harness.run();
    harness.get_by_label("lazygit").click();
    harness.run();
    assert_eq!(
        harness.state_mut().drain_actions(),
        [UiAction::PickSurface {
            workspace_id: "WS-DEMO-2".to_owned(),
            surface_id: "SF-DEMO-2C".to_owned(),
        }]
    );
    assert!(harness.query_by_label("lazygit").is_none());
}

#[test]
fn settings_emit_their_actions() {
    let mut harness = queued(WIDE);
    harness.get_by_label("Settings").click();
    harness.run();

    harness.get_by_label("Host").click();
    harness.run();
    harness.get_by_label("Host").type_text("my-mac");
    click_scrolled(&mut harness, "Increment port");
    click_scrolled(&mut harness, "[ SAVE AND RECONNECT ]");
    click_scrolled(&mut harness, "Desktop notifications");
    click_scrolled(&mut harness, "[ EXIT DEMO MODE ]");
    harness.get_by_label("[ TRY DEMO MODE ]");
    click_scrolled(&mut harness, "[ UNPAIR THIS DEVICE ]");

    assert_eq!(
        harness.state_mut().drain_actions(),
        [
            UiAction::SaveAndReconnect {
                host: "my-mac".to_owned(),
                port: 4400,
            },
            UiAction::SetLocalNotificationsEnabled(false),
            UiAction::SetDemoMode(false),
            UiAction::Unpair,
        ]
    );
}

#[test]
fn the_test_notification_reports_both_paths() {
    let mut harness = local(WIDE);
    harness.get_by_label("Settings").click();
    harness.run();
    click_scrolled(&mut harness, "[ SEND TEST NOTIFICATION ]");
    harness.get_by_label("local: sent, arriving in Inbox shortly");
    harness.get_by_label("round-trip: failed: relay disconnected");
}

/// Scrolls the node with `label` into view, then clicks it.
fn click_scrolled(harness: &mut Harness<'_, CmuxApp>, label: &str) {
    harness.get_by_label(label).scroll_to_me();
    harness.run();
    harness.get_by_label(label).click();
    harness.run();
}

fn card_width(harness: &Harness<'_, CmuxApp>) -> f32 {
    harness.get_by_label("agent-lab").rect().width()
}

#[test]
fn narrow_and_wide_windows_lay_out_the_list() {
    let narrow = local(NARROW);
    let wide = local(WIDE);
    // The row button spans the card (window minus 18 pt each side) minus the card's 14 pt
    // trailing padding and the two 34 pt icon buttons with their 10 pt gaps.
    let trailing = 14.0 + 2.0 * (34.0 + 10.0);
    assert!((card_width(&narrow) - (NARROW - 36.0 - trailing)).abs() < 1.0);
    assert!((card_width(&wide) - (WIDE - 36.0 - trailing)).abs() < 1.0);
    // The tab bar spans the window minus its 20 pt margins in both.
    for (harness, width) in [(&narrow, NARROW), (&wide, WIDE)] {
        let left = harness.get_by_label("Workspaces").rect().left();
        let right = harness.get_by_label("Settings").rect().right();
        assert!((left - 26.0).abs() < 1.0, "{left}");
        assert!((right - (width - 26.0)).abs() < 1.0, "{right}");
    }
}

#[test]
fn the_size_class_follows_the_window_width() {
    for (width, text) in [
        (NARROW, "compact window: phone stack"),
        (699.0, "compact window: phone stack"),
        (700.0, "regular window: command deck"),
        (WIDE, "regular window: command deck"),
    ] {
        let mut harness = local(width);
        harness.get_by_label("Active").click();
        harness.run();
        harness.get_by_label(text);
    }
}
