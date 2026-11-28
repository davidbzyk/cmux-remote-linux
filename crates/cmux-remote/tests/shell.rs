//! Headless UI tests for the app shell. They drive the real `eframe::App` without a window
//! or GPU.

use cmux_remote::app::CmuxApp;
use cmux_remote::cli::{self, Command, Options};
use cmux_remote::layout::SizeClass;
use cmux_remote::theme;
use cmux_remote::view_model::{
    Tab, TestNotificationStatus, UiAction, WorkspaceActivity, WorkspaceRow,
};
use cmux_remote::views::{splash, tab_bar};
use eframe::egui::{
    Color32, Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, Rect,
    Shape, TouchPhase, accesskit::Role, pos2, vec2,
};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

mod support;

const NARROW: f32 = 400.0;
const WIDE: f32 = 1200.0;

fn skip_splash() -> Options {
    Options { skip_splash: true }
}

fn harness_with(app: CmuxApp, width: f32) -> Harness<'static, CmuxApp> {
    harness_sized(app, width, 860.0)
}

fn harness_sized(app: CmuxApp, width: f32, height: f32) -> Harness<'static, CmuxApp> {
    Harness::builder()
        .with_size([width, height])
        // Two simulated seconds: sheet presentations take about 0.6 s each way.
        .with_max_steps(8)
        // Demo terminal rows hold box-drawing and Hangul text the bundled fonts lack; the
        // app draws them with system fonts. `fonts.rs` checks that the chrome needs none.
        .allow_missing_glyphs()
        .with_context_setup(theme::install)
        .build_eframe(move |_| app)
}

/// The demo view model with the splash skipped. Actions queue and nothing runs them.
fn local(width: f32) -> Harness<'static, CmuxApp> {
    let mut harness = harness_with(CmuxApp::new(support::demo(), &skip_splash()), width);
    harness.run();
    harness
}

/// The demo view model, with the actions the views queue left for the test to inspect.
fn queued(width: f32) -> Harness<'static, CmuxApp> {
    let app = CmuxApp::new(support::demo(), &skip_splash());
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
    let mut harness = harness_with(CmuxApp::new(support::demo(), &options), WIDE);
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
    let app = CmuxApp::new(support::demo(), &Options::default());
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
fn the_list_refreshes_under_the_splash() {
    // ContentView builds the list under the splash, so its `.task` refresh runs at launch.
    let app = CmuxApp::new(support::demo(), &Options::default());
    let mut harness = harness_with(app, WIDE);
    harness.step();
    assert!(harness.state().splash_visible());
    assert_eq!(
        harness.state_mut().drain_actions(),
        [UiAction::RefreshWorkspaces]
    );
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
fn picking_active_from_the_bar_slides_the_bar_away() {
    let mut harness = local(WIDE);
    harness.get_by_label("Active").click();
    harness.step();
    harness.step();
    assert_eq!(harness.state().tab(), Tab::Active);
    // Mid-transition the bar is still on screen, and no longer takes clicks.
    harness.get_by_label("Settings").click();
    harness.step();
    assert_eq!(harness.state().tab(), Tab::Active);
    harness.run();
    assert!(harness.query_by_label("Settings").is_none());
}

#[test]
fn reopening_settings_clears_the_test_status_but_keeps_the_unpair_line() {
    let mut harness = local(WIDE);
    harness.get_by_label("Settings").click();
    harness.run();
    let settings = &mut harness.state_mut().vm.settings;
    settings.local_test_status = TestNotificationStatus::Sent;
    settings.round_trip_status = TestNotificationStatus::Failed("relay disconnected".into());
    settings.unpair_error = Some("unpair: deleting the saved pairing failed: x".into());
    harness.run();
    harness.get_by_label("local: sent, arriving in Inbox shortly");
    harness.get_by_label("round-trip: failed: relay disconnected");
    let first = harness.state().settings_appearance();

    harness.get_by_label("Inbox").click();
    harness.run();
    harness.get_by_label("Settings").click();
    harness.run();
    // `@State` starts over when the view appears again. The unpair line is not view state:
    // a pairing may still be stored, so it stays.
    assert!(harness.query_by_label_contains("local:").is_none());
    assert!(harness.query_by_label_contains("round-trip:").is_none());
    harness.get_by_label("unpair: deleting the saved pairing failed: x");
    assert_eq!(harness.state().settings_appearance(), first + 1);
}

#[test]
fn the_inbox_badge_shows_the_unread_count() {
    let harness = local(WIDE);
    let badge = harness.get_by_label("3 unread inbox notifications");
    assert_eq!(badge.value().as_deref(), Some("3"));
}

#[test]
fn the_inbox_badge_caps_at_99_plus() {
    let mut vm = support::demo();
    vm.inbox.unread_count = 150;
    let mut harness = harness_with(CmuxApp::new(vm, &skip_splash()), WIDE);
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
    let mut vm = support::demo();
    vm.inbox = Default::default();
    let mut harness = harness_with(CmuxApp::new(vm, &skip_splash()), WIDE);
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
fn the_new_workspace_field_is_empty_when_reopened_after_create() {
    // Swift clears the name only once `store.create` returns (WorkspaceListView.swift:94),
    // so reopening the alert during a slow create shows the old name and then wipes what
    // is typed. The port clears it on Create.
    let mut harness = queued(WIDE);
    harness.get_by_label("New workspace").click();
    harness.run();
    harness
        .get_by_role_and_label(Role::TextInput, "New Workspace")
        .type_text("scratch");
    harness.run();
    harness.get_by_label("Create").click();
    harness.run();
    harness.get_by_label("New workspace").click();
    harness.run();
    let field = harness.get_by_role_and_label(Role::TextInput, "New Workspace");
    assert_eq!(field.value().unwrap_or_default(), "");
}

#[test]
fn cancelling_new_workspace_keeps_the_typed_name() {
    // `Button("Cancel", role: .cancel) {}` leaves `newName` alone.
    let mut harness = queued(WIDE);
    harness.get_by_label("New workspace").click();
    harness.run();
    harness
        .get_by_role_and_label(Role::TextInput, "New Workspace")
        .type_text("scratch");
    harness.run();
    harness.get_by_label("Cancel").click();
    harness.run();
    harness.get_by_label("New workspace").click();
    harness.run();
    let field = harness.get_by_role_and_label(Role::TextInput, "New Workspace");
    assert_eq!(field.value().as_deref(), Some("scratch"));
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
fn a_click_outside_an_alert_does_nothing() {
    let mut harness = queued(WIDE);
    harness.get_by_label("New workspace").click();
    harness.run();
    click_at(&mut harness, pos2(10.0, 10.0));
    assert!(harness.query_by_label("Create").is_some());
    assert!(harness.state_mut().drain_actions().is_empty());
}

#[test]
fn enter_confirms_an_alert() {
    let mut harness = queued(WIDE);
    harness.get_by_label("New workspace").click();
    harness.run();
    harness
        .get_by_role_and_label(Role::TextInput, "New Workspace")
        .type_text("scratch");
    harness.run();
    harness.key_press(Key::Enter);
    harness.run();
    assert_eq!(
        harness.state_mut().drain_actions(),
        [UiAction::CreateWorkspace {
            name: "scratch".to_owned()
        }]
    );
}

#[test]
fn a_click_outside_the_close_sheet_cancels_it() {
    for width in [NARROW, WIDE] {
        let mut harness = queued(width);
        harness.get_by_label("Close workspace study-bot").click();
        harness.run();
        click_at(&mut harness, pos2(10.0, 10.0));
        assert!(harness.query_by_label("Close study-bot").is_none());
        assert!(harness.state_mut().drain_actions().is_empty());
    }
}

#[test]
fn the_close_sheet_has_cancel_only_in_a_compact_window() {
    // An iPad shows a confirmation dialog as a popover without its Cancel button.
    for (width, has_cancel) in [(NARROW, true), (699.0, true), (700.0, false), (WIDE, false)] {
        let mut harness = queued(width);
        harness.get_by_label("Close workspace study-bot").click();
        harness.run();
        harness.get_by_label("Close study-bot");
        assert_eq!(
            harness.query_by_label("Cancel").is_some(),
            has_cancel,
            "width {width}"
        );
    }
}

#[test]
fn pulling_the_list_down_refreshes_once() {
    let mut harness = queued(WIDE);
    // Drag from empty header space well past the trigger, then let go.
    drag(&mut harness, pos2(600.0, 30.0), pos2(600.0, 430.0));
    assert_eq!(
        harness.state_mut().drain_actions(),
        [UiAction::RefreshWorkspaces]
    );
    // The list settles back once the refresh has finished.
    harness.run();
    harness.get_by_label("agent-lab");
}

#[test]
fn a_short_pull_does_not_refresh() {
    let mut harness = queued(WIDE);
    drag(&mut harness, pos2(600.0, 30.0), pos2(600.0, 110.0));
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
fn a_long_error_wraps_inside_the_window() {
    // `Text(workspaceActionError).lineLimit(3)` (WorkspaceListView.swift:52-54) wraps.
    let mut harness = local(NARROW);
    let error = "denied: ".to_owned() + &"the relay refused this request ".repeat(4);
    harness.state_mut().vm.workspace_activity.action_error = Some(error.clone());
    harness.run();
    let banner = harness.get_by_label(&error).rect();
    assert!(
        banner.max.x <= NARROW,
        "the banner runs to x = {}",
        banner.max.x
    );
    assert!(banner.height() > 20.0, "the banner did not wrap");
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
    drawer_row(&harness, "lazygit").click();
    harness.run();
    // `onPick` selects the workspace, then ACTIVE subscribes the picked surface.
    assert_eq!(
        harness.state_mut().drain_actions(),
        [
            UiAction::PickSurface {
                workspace_id: "WS-DEMO-2".to_owned(),
                surface_id: "SF-DEMO-2C".to_owned(),
            },
            UiAction::SubscribeSurface {
                workspace_id: "WS-DEMO-2".to_owned(),
                surface_id: "SF-DEMO-2C".to_owned(),
            }
        ]
    );
    assert!(!harness.state().drawer_open());
}

/// The drawer's row for `label`. The ACTIVE header has a chip with the same title above it.
#[allow(clippy::panic)] // A test helper: a missing row fails the test.
fn drawer_row<'h>(harness: &'h Harness<'_, CmuxApp>, label: &'h str) -> egui_kittest::Node<'h> {
    let mut rows: Vec<_> = harness.query_all_by_label(label).collect();
    rows.sort_by(|a, b| a.rect().top().total_cmp(&b.rect().top()));
    match rows.pop() {
        Some(row) => row,
        None => panic!("no drawer row {label}"),
    }
}

#[test]
fn the_drawer_opens_at_half_height_in_a_compact_window() {
    let mut harness = queued(NARROW);
    harness.get_by_label("study-bot").click();
    harness.run();
    harness.get_by_label("Surfaces").click();
    harness.run();
    assert!(harness.state().drawer_open());
    // `.presentationDetents([.medium, .large])` opens at the medium detent.
    let top = drawer_row(&harness, "lazygit").rect().top();
    assert!(top > 430.0, "{top}");
}

#[test]
fn a_click_outside_the_drawer_dismisses_it() {
    let mut harness = queued(WIDE);
    harness.get_by_label("study-bot").click();
    harness.run();
    harness.get_by_label("Surfaces").click();
    harness.run();
    click_at(&mut harness, pos2(10.0, 10.0));
    harness.run();
    assert!(!harness.state().drawer_open());
    let actions = harness.state_mut().drain_actions();
    assert!(
        !actions
            .iter()
            .any(|a| matches!(a, UiAction::PickSurface { .. }))
    );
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
    click_scrolled(&mut harness, "Local desktop notifications");
    click_scrolled(&mut harness, "[ EXIT DEMO MODE ]");
    harness.get_by_label("[ TRY DEMO MODE ]");
    click_scrolled(&mut harness, "[ UNPAIR THIS DEVICE ]");

    // Host and port are stored as they change (`@AppStorage`); the button only reconnects.
    // The demo button toggles demo mode and reconnects.
    assert_eq!(
        harness.state_mut().drain_actions(),
        [
            UiAction::SetHost("my-mac".to_owned()),
            UiAction::SetPort(4400),
            UiAction::Reconnect,
            UiAction::SetLocalNotificationsEnabled(false),
            UiAction::SetDemoMode(false),
            UiAction::Reconnect,
            UiAction::Unpair,
        ]
    );
}

#[test]
fn the_test_notification_button_queues_its_action() {
    // What the trigger reports is `tests/wiring.rs`'s concern.
    let mut harness = queued(WIDE);
    harness.get_by_label("Settings").click();
    harness.run();
    click_scrolled(&mut harness, "[ SEND TEST NOTIFICATION ]");
    assert_eq!(
        harness.state_mut().drain_actions(),
        [UiAction::TriggerTestNotification]
    );
}

#[test]
fn settings_show_the_linux_status_lines() {
    let mut harness = queued(WIDE);
    harness.get_by_label("Settings").click();
    harness.run();
    let settings = &mut harness.state_mut().vm.settings;
    settings.config_error = Some("the settings file is not valid (defaults are in use): x".into());
    settings.credential_status = Some(cmux_remote::view_model::CredentialLine {
        text: "pairing: desktop keyring".into(),
        warning: false,
    });
    settings.unpair_error = Some("unpair: revoking the pairing on the Mac failed: x".into());
    harness.run();
    harness.get_by_label("the settings file is not valid (defaults are in use): x");
    harness.get_by_label("pairing: desktop keyring");
    harness.get_by_label("unpair: revoking the pairing on the Mac failed: x");
}

#[test]
fn an_empty_list_shows_the_empty_state() {
    let mut vm = support::demo();
    vm.workspaces.workspaces.clear();
    let mut harness = harness_with(CmuxApp::new(vm, &skip_splash()), NARROW);
    harness.run();
    harness.get_by_label("[ no workspaces ]");
    harness.get_by_label("pull to refresh; check relay connection");
}

/// Scrolls whatever is under `at` to its end with the mouse wheel.
fn scroll_to_end(harness: &mut Harness<'_, CmuxApp>, at: Pos2) {
    harness.event(Event::PointerMoved(at));
    harness.event(Event::MouseWheel {
        unit: MouseWheelUnit::Point,
        delta: vec2(0.0, -100_000.0),
        phase: TouchPhase::Move,
        source: MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    });
    harness.run();
}

#[test]
fn the_lists_end_40_pt_above_the_tab_bar_inset() {
    // Both lists pad their content 40 pt at the bottom (WorkspaceListView.swift:84,
    // SettingsView.swift:185), and ContentView insets them for the floating bar: the device
    // inset, 8 pt, and the 70 pt bar (ContentView.swift:52-61). That is 152 pt in a compact
    // window and 138 pt in a regular one, more than an egui margin can hold.
    const HEIGHT: f32 = 400.0;
    for (width, size_class) in [(NARROW, SizeClass::Compact), (WIDE, SizeClass::Regular)] {
        let reserved = tab_bar::reserved_height(size_class);
        let mut vm = support::demo();
        vm.workspaces.workspaces.clear();
        let app = CmuxApp::new(vm, &skip_splash());
        let mut harness = harness_sized(app, width, HEIGHT);
        harness.run();
        scroll_to_end(&mut harness, pos2(width / 2.0, 120.0));
        // The empty state's own 40 pt of vertical padding (WorkspaceListView.swift:79) comes
        // first.
        let text = harness.get_by_label("pull to refresh; check relay connection");
        let gap = HEIGHT - text.rect().bottom();
        assert!(
            (gap - (40.0 + 40.0 + reserved)).abs() < 1.0,
            "workspaces, width {width}: {gap}"
        );

        harness.get_by_label("Settings").click();
        harness.run();
        scroll_to_end(&mut harness, pos2(width / 2.0, 120.0));
        // The device section's 14 pt padding comes first.
        let button = harness.get_by_label("[ UNPAIR THIS DEVICE ]");
        let gap = HEIGHT - button.rect().bottom();
        assert!(
            (gap - (14.0 + 40.0 + reserved)).abs() < 1.0,
            "settings, width {width}: {gap}"
        );
    }
}

#[test]
fn returning_to_workspaces_starts_the_list_fresh() {
    // ContentView rebuilds WorkspaceListView on every tab switch, so its `@State` (the filter,
    // the rename and close ids, and the error) starts over, and its `.task` refreshes once.
    let mut harness = queued(WIDE);
    harness.get_by_label("Filter workspaces").click();
    harness.run();
    harness.get_by_label("Filter workspaces").type_text("agent");
    harness.run();
    harness.state_mut().vm.workspace_activity = WorkspaceActivity {
        renaming_workspace_id: Some("WS-DEMO-1".to_owned()),
        closing_workspace_id: Some("WS-DEMO-2".to_owned()),
        action_error: Some("rename failed".to_owned()),
        refreshing: true,
    };
    let before = harness.state().workspaces_appearance();
    harness.get_by_label("Settings").click();
    // The busy card spins until the crossfade has shown Settings.
    harness.run_steps(8);
    harness.run();
    assert!(harness.state_mut().drain_actions().is_empty());

    harness.get_by_label("Workspaces").click();
    harness.run();
    assert_eq!(
        harness.state_mut().drain_actions(),
        [UiAction::RefreshWorkspaces]
    );
    assert_eq!(harness.state().workspaces_appearance(), before + 1);
    assert_eq!(
        harness.state().vm.workspace_activity,
        WorkspaceActivity::default()
    );
    let filter = harness.get_by_label("Filter workspaces");
    assert_eq!(filter.value().unwrap_or_default(), "");
    harness.get_by_label("study-bot");
    assert!(harness.query_by_label("rename failed").is_none());
}

#[test]
fn cancelling_the_close_sheet_emits_nothing() {
    // Cancel exists only in a compact window; Escape works in both.
    for (width, how) in [(NARROW, "Cancel"), (NARROW, "Escape"), (WIDE, "Escape")] {
        let mut harness = queued(width);
        harness.get_by_label("Close workspace study-bot").click();
        harness.run();
        if how == "Cancel" {
            harness.get_by_label("Cancel").click();
        } else {
            harness.key_press(Key::Escape);
        }
        harness.run();
        assert!(
            harness.query_by_label("Close study-bot").is_none(),
            "{how} at {width}"
        );
        assert!(
            harness.state_mut().drain_actions().is_empty(),
            "{how} at {width}"
        );
        assert_eq!(
            harness.state().vm.workspace_activity.closing_workspace_id,
            None,
            "{how} at {width}"
        );
    }
}

/// Opens Rename for `name`, replaces the field with `title`, and taps Rename.
fn rename(harness: &mut Harness<'_, CmuxApp>, name: &str, title: &str) {
    harness
        .get_by_label(&format!("Rename workspace {name}"))
        .click();
    harness.run_steps(4);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.run_steps(1);
    if title.is_empty() {
        harness.key_press(Key::Backspace);
    } else {
        harness
            .get_by_role_and_label(Role::TextInput, "Rename Workspace")
            .type_text(title);
    }
    harness.run_steps(1);
    harness.get_by_label("Rename").click();
    harness.run_steps(2);
}

#[test]
fn a_blank_rename_emits_nothing() {
    for title in ["", "   "] {
        let mut harness = queued(WIDE);
        rename(&mut harness, "agent-lab", title);
        harness.run();
        assert!(harness.query_by_label("Rename").is_none(), "{title:?}");
        assert!(harness.state_mut().drain_actions().is_empty(), "{title:?}");
        assert_eq!(
            harness.state().vm.workspace_activity.renaming_workspace_id,
            None
        );
    }
}

#[test]
fn a_padded_rename_is_trimmed() {
    let mut harness = queued(WIDE);
    rename(&mut harness, "agent-lab", "  agents  ");
    assert_eq!(
        harness.state_mut().drain_actions(),
        [UiAction::RenameWorkspace {
            workspace_id: "WS-DEMO-1".to_owned(),
            title: "agents".to_owned(),
        }]
    );
}

#[test]
fn a_second_rename_while_one_runs_is_dropped() {
    // `guard renamingWorkspaceId == nil else { return }` (WorkspaceListView.swift:224).
    let mut harness = queued(WIDE);
    rename(&mut harness, "agent-lab", "agents");
    assert_eq!(harness.state_mut().drain_actions().len(), 1);
    rename(&mut harness, "study-bot", "bots");
    assert!(harness.state_mut().drain_actions().is_empty());
    assert_eq!(
        harness
            .state()
            .vm
            .workspace_activity
            .renaming_workspace_id
            .as_deref(),
        Some("WS-DEMO-1")
    );
}

#[test]
fn a_new_rename_clears_the_action_error() {
    // `workspaceActionError = nil` before the rename starts (WorkspaceListView.swift:225).
    let mut harness = queued(WIDE);
    harness.state_mut().vm.workspace_activity.action_error =
        Some("rename failed: timed out".to_owned());
    harness.run();
    harness.get_by_label("rename failed: timed out");
    rename(&mut harness, "agent-lab", "agents");
    assert_eq!(harness.state().vm.workspace_activity.action_error, None);
    assert!(harness.query_by_label("rename failed: timed out").is_none());
}

#[test]
fn the_port_stepper_stops_at_its_bounds() {
    // `Stepper(value: $port, in: 1024...65535)` (SettingsView.swift:70).
    for (port, minus, plus) in [
        (1024, true, false),
        (65535, false, true),
        (4399, false, false),
    ] {
        let mut vm = support::demo();
        vm.settings.port = port;
        let mut harness = harness_with(CmuxApp::new(vm, &skip_splash()), WIDE);
        harness.run();
        harness.get_by_label("Settings").click();
        harness.run();
        harness.get_by_label("Increment port").scroll_to_me();
        harness.run();
        let disabled = |label: &str| harness.get_by_label(label).accesskit_node().is_disabled();
        assert_eq!(disabled("Decrement port"), minus, "port {port}");
        assert_eq!(disabled("Increment port"), plus, "port {port}");
    }
}

#[test]
fn a_60_character_name_stays_inside_its_card() {
    let long = "release-candidate-build-pipeline-for-the-linux-desktop-port-";
    assert_eq!(long.chars().count(), 60);
    let mut vm = support::demo();
    vm.workspaces.workspaces.insert(
        0,
        WorkspaceRow {
            id: "WS-LONG".to_owned(),
            name: long.to_owned(),
            index: 0,
        },
    );
    let mut harness = harness_with(CmuxApp::new(vm, &skip_splash()), NARROW);
    harness.run();
    let row = harness.get_by_label(long).rect();
    let rename = harness
        .get_by_label(&format!("Rename workspace {long}"))
        .rect();
    assert!((row.width() - card_width(&harness)).abs() < 1.0, "{row:?}");
    assert!(
        row.right() + 10.0 <= rename.left() + 0.5,
        "{row:?} {rename:?}"
    );
}

#[test]
fn settings_carry_the_ios_accessibility_identifiers() {
    let mut harness = local(WIDE);
    harness.get_by_label("Settings").click();
    harness.run();
    for (id, label) in [
        ("DemoModeToggle", "[ EXIT DEMO MODE ]"),
        ("ReconnectButton", "[ SAVE AND RECONNECT ]"),
        (
            "LocalNotificationsEnabledToggle",
            "Local desktop notifications",
        ),
    ] {
        let node = harness.get_by(move |node| node.author_id() == Some(id));
        assert_eq!(
            node.accesskit_node().label().as_deref(),
            Some(label),
            "{id}"
        );
    }
}

/// Every shape painted in the last frame, with nested lists flattened.
fn painted(harness: &Harness<'_, CmuxApp>) -> Vec<Shape> {
    fn flatten(shape: &Shape, out: &mut Vec<Shape>) {
        if let Shape::Vec(shapes) = shape {
            for s in shapes {
                flatten(s, out);
            }
        } else {
            out.push(shape.clone());
        }
    }
    let mut out = Vec::new();
    for clipped in &harness.output().shapes {
        flatten(&clipped.shape, &mut out);
    }
    out
}

fn has_fill(shapes: &[Shape], rect: Rect, fill: Color32) -> bool {
    shapes.iter().any(|s| match s {
        Shape::Rect(r) => r.fill == fill && r.rect.distance_to_pos(rect.center()) == 0.0,
        _ => false,
    })
}

fn text_color(shapes: &[Shape], text: &str) -> Option<Color32> {
    shapes.iter().find_map(|s| match s {
        Shape::Text(t) if t.galley.text() == text => t
            .galley
            .job
            .sections
            .first()
            .map(|section| section.format.color),
        _ => None,
    })
}

#[test]
fn system_controls_use_the_dark_tokens() {
    // The port's fix for the Swift bug at SettingsView.swift:55, :70, :106: the app has no
    // light theme, so this pins that system controls are painted with the dark tokens.
    let mut harness = local(WIDE);
    harness.get_by_label("Settings").click();
    harness.run();
    harness
        .get_by_label("Local desktop notifications")
        .scroll_to_me();
    harness.run();
    let switch = harness.get_by_label("Local desktop notifications").rect();
    assert!(has_fill(&painted(&harness), switch, theme::SYSTEM_FILL));

    let mut harness = queued(WIDE);
    harness.get_by_label("New workspace").click();
    harness.run();
    let field = harness
        .get_by_role_and_label(Role::TextInput, "New Workspace")
        .rect();
    let shapes = painted(&harness);
    assert!(has_fill(&shapes, field, theme::SYSTEM_ALERT_FILL));
    assert_eq!(
        text_color(&shapes, "New Workspace"),
        Some(theme::SYSTEM_LABEL)
    );
    harness.key_press(Key::Escape);
    harness.run();

    harness.get_by_label("Close workspace study-bot").click();
    harness.run();
    let destructive = harness.get_by_label("Close study-bot").rect();
    assert!(has_fill(
        &painted(&harness),
        destructive,
        theme::SYSTEM_ALERT_FILL
    ));
    harness.key_press(Key::Escape);
    harness.run();

    harness.get_by_label("study-bot").click();
    harness.run();
    harness.get_by_label("Surfaces").click();
    harness.run();
    assert_eq!(
        text_color(&painted(&harness), "surfaces"),
        Some(theme::SYSTEM_LABEL)
    );
}

/// Scrolls the node with `label` into view, then clicks it.
fn click_scrolled(harness: &mut Harness<'_, CmuxApp>, label: &str) {
    harness.get_by_label(label).scroll_to_me();
    harness.run();
    harness.get_by_label(label).click();
    harness.run();
}

/// Presses and releases the primary button at `pos`.
fn click_at(harness: &mut Harness<'_, CmuxApp>, pos: Pos2) {
    for pressed in [true, false] {
        harness.event(Event::PointerMoved(pos));
        harness.event(Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        harness.step();
    }
    harness.run();
}

/// Drags with the primary button from `from` to `to` over several frames, then releases.
fn drag(harness: &mut Harness<'_, CmuxApp>, from: Pos2, to: Pos2) {
    harness.event(Event::PointerMoved(from));
    harness.event(Event::PointerButton {
        pos: from,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    harness.step();
    const STEPS: u8 = 8;
    for i in 1..=STEPS {
        let t = f32::from(i) / f32::from(STEPS);
        harness.event(Event::PointerMoved(from + (to - from) * t));
        harness.step();
    }
    harness.event(Event::PointerButton {
        pos: to,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    harness.step();
}

fn card_width(harness: &Harness<'_, CmuxApp>) -> f32 {
    harness.get_by_label("agent-lab").rect().width()
}

#[test]
fn narrow_and_wide_windows_lay_out_the_list() {
    let narrow = local(NARROW);
    let wide = local(WIDE);
    // The row button spans the card (window minus 18 pt each side) inside its 14 pt
    // padding, less the two 34 pt icon buttons with their 10 pt gaps.
    let taken = 2.0 * 14.0 + 2.0 * (34.0 + 10.0);
    assert!((card_width(&narrow) - (NARROW - 36.0 - taken)).abs() < 1.0);
    assert!((card_width(&wide) - (WIDE - 36.0 - taken)).abs() < 1.0);
    // The tab bar spans the window minus its 20 pt margins in both.
    for (harness, width) in [(&narrow, NARROW), (&wide, WIDE)] {
        let left = harness.get_by_label("Workspaces").rect().left();
        let right = harness.get_by_label("Settings").rect().right();
        assert!((left - 26.0).abs() < 1.0, "{left}");
        assert!((right - (width - 26.0)).abs() < 1.0, "{right}");
    }
}
