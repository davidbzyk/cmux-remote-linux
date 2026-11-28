//! A static view model built from the demo workspaces in `Demo/DemoContent.swift`, and a
//! small local reducer so the shell can be clicked through before the stores are wired in.
//!
//! This stands in for `cmux_client`'s demo dispatch until the app is connected to it. The
//! terminal side answers as `Demo/DemoRPCDispatch.swift` does: a subscribe pushes the surface's
//! `screen.full` and then reads its text, sends succeed without echoing, and the battery reads
//! 88% and charging. The screens duplicate `cmux_client::demo` until that crate is merged.

mod screens;

use std::collections::BTreeMap;

use cmux_proto::{CursorPos, Key};

use crate::active_state::HostBatteryState;
use crate::view_model::{
    ConnectionState, InboxSummary, SettingsState, SurfaceRow, TestNotificationResult, UiAction,
    ViewModel, WorkspaceActivity, WorkspaceRow, WorkspacesState,
};

/// A store result the shell reports back runs at most this many follow-ups (a safety guard
/// against a flow that never settles).
pub const MAX_FOLLOW_UPS: usize = 64;

/// The id prefix of a surface the demo created.
const NEW_SURFACE_PREFIX: &str = "SF-DEMO-NEW-";

/// The screen of a surface the demo created (`surface.create`).
const NEW_SURFACE_SCREEN: &[&str] = &["$", "", "new demo surface"];

/// Each demo surface's screen, from `DemoContent.workspaces`.
const DEMO_SCREENS: &[(&str, &[&str])] = &[
    ("SF-DEMO-1A", screens::CLAUDE_CODE_AGENT_LAB),
    ("SF-DEMO-1B", screens::CODEX_AGENT_LAB),
    ("SF-DEMO-1C", screens::OMX_AGENT_LAB),
    ("SF-DEMO-2A", screens::CLAUDE_CODE_STUDY_BOT),
    ("SF-DEMO-2B", screens::SHELL_STUDY_BOT),
    ("SF-DEMO-2C", screens::LAZYGIT_STUDY_BOT),
    ("SF-DEMO-3A", screens::SWIFT_TEST_SESSION),
    ("SF-DEMO-3B", screens::RELAY_LOG_SESSION),
    ("SF-DEMO-3C", screens::VIM_SESSION),
    ("SF-DEMO-4A", screens::CODEX_NEXT_APP),
    ("SF-DEMO-4B", screens::PNPM_SHELL),
    ("SF-DEMO-5A", screens::CLAUDE_CODE_INCIDENT),
    ("SF-DEMO-5B", screens::K9S_SCREEN),
    ("SF-DEMO-6A", screens::OMX_INBOX),
    ("SF-DEMO-6B", screens::TMUX_SESSION),
];

/// The rows of one of the built-in demo surfaces (`DemoContent.surface(for:)`).
pub fn demo_screen(surface_id: &str) -> Option<Vec<String>> {
    if surface_id == "SF-DEMO-SELECTION" {
        return Some(selection_fixture());
    }
    DEMO_SCREENS
        .iter()
        .find(|(id, _)| *id == surface_id)
        .map(|(_, rows)| rows.iter().map(|row| (*row).to_owned()).collect())
}

/// `DemoContent.terminalSelectionFixture`, with the English source strings: the three-line copy
/// target is visible first, and the lower rows exist to scroll.
fn selection_fixture() -> Vec<String> {
    const RESET: &str = "\u{1B}[0m";
    const GREEN_BACKGROUND: &str = "48;2;40;50;40";
    let background_bar = format!("\u{1B}[48;2;40;50;40m{}{RESET}", " ".repeat(16));
    let unicode = "e\u{301} · 한글界";
    let columns = "left  middle  right   ";

    let mut rows: Vec<String> = (0..72)
        .map(|index| format!("render pass {index:02} · scroll lane"))
        .collect();
    let mut set = |index: usize, text: String| {
        if let Some(row) = rows.get_mut(index) {
            *row = text;
        }
    };
    set(0, "$ cmux palette --selection".to_owned());
    set(1, "Truecolor, Unicode, and copy".to_owned());
    set(2, String::new());
    set(
        3,
        format!("\u{1B}[1;38;2;241;242;248;{GREEN_BACKGROUND}mBOLD TRUECOLOR{RESET}"),
    );
    set(
        4,
        format!("\u{1B}[4;38;2;158;206;106;48;2;53;47;68mUNDERLINE OLIVE{RESET}"),
    );
    set(5, background_bar.clone());
    set(6, unicode.to_owned());
    set(7, columns.to_owned());
    set(8, String::new());
    set(9, "Scroll lanes continue below".to_owned());
    set(10, String::new());
    set(11, String::new());
    let wide_rule = "0123456789".repeat(15);
    for index in 36..=56 {
        set(index, format!("wide canvas {index:02} · {wide_rule}"));
    }
    set(57, "Palette inspection complete".to_owned());
    for start in [60, 64] {
        set(start, unicode.to_owned());
        set(start + 1, background_bar.clone());
        set(start + 2, columns.to_owned());
        set(start + 3, String::new());
    }
    set(
        68,
        format!("\u{1B}[1;38;2;125;207;255;{GREEN_BACKGROUND}m ┌ TRUECOLOR COPY FIXTURE ┐ {RESET}"),
    );
    set(
        69,
        format!("\u{1B}[38;2;125;207;255;{GREEN_BACKGROUND}mCOPY A  {RESET}"),
    );
    set(
        70,
        format!("\u{1B}[38;2;255;158;100;{GREEN_BACKGROUND}m한글界{RESET}"),
    );
    set(
        71,
        format!("\u{1B}[38;2;26;188;156;{GREEN_BACKGROUND}mCOPY B  {RESET}"),
    );
    rows
}

/// `DemoContent.terminalColumns(in:)`: the columns a row's parsed cells take.
fn terminal_columns(row: &str) -> i64 {
    let cells = cmux_term::parse(row, cmux_term::AnsiAttr::default());
    i64::try_from(cmux_term::row_columns(&cells)).unwrap_or(i64::MAX)
}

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
    let mut state = WorkspacesState {
        connection: ConnectionState::Connected,
        ..WorkspacesState::default()
    };
    for (index, (id, name, rows)) in DEMO_WORKSPACES.iter().enumerate() {
        state.workspaces.push(WorkspaceRow {
            id: (*id).to_owned(),
            name: (*name).to_owned(),
            index: i64::try_from(index).unwrap_or(i64::MAX),
        });
        state.set_surfaces(
            id,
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
        workspaces: state,
        workspace_activity: WorkspaceActivity::default(),
        inbox: InboxSummary {
            unread_by_workspace,
        },
        settings: SettingsState {
            demo_mode: true,
            ..SettingsState::default()
        },
        active: crate::active_state::ActiveState::default(),
    }
}

/// Applies `action` to `vm` locally, with no relay. Store calls succeed at once. Returns the
/// actions the result leads to (a flow's next step), which the caller applies in turn.
pub fn apply(vm: &mut ViewModel, action: &UiAction) -> Vec<UiAction> {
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
        UiAction::SubscribeSurface {
            workspace_id,
            surface_id,
        } => {
            subscribe(vm, workspace_id, surface_id);
            vm.active.subscribe_finished();
        }
        UiAction::UnsubscribeSurface { surface_id } => {
            vm.active.surface.release(surface_id);
            vm.active.unsubscribe_finished();
        }
        // The surface lists are already current: the demo edits them in place.
        UiAction::RefreshSurfaces { workspace_id } => {
            return vm.active.surfaces_refreshed(&vm.workspaces, workspace_id);
        }
        UiAction::SendText { text, .. } => {
            sent(vm, crate::active_state::sent_text_message(text.as_str()));
            vm.active.input_finished(Ok(()));
        }
        UiAction::SendKey { key, .. } => {
            sent(vm, crate::active_state::sent_key_message(key));
            vm.active.input_finished(Ok(()));
        }
        UiAction::SendOk { .. } => {
            sent(vm, crate::active_state::sent_text_message("OK"));
            sent(vm, crate::active_state::sent_key_message(&Key::Enter));
            vm.active.input_finished(Ok(()));
        }
        UiAction::SubmitCommand { command, .. } => {
            let line = crate::active_state::single_line(command.as_str());
            let message = if line.is_empty() {
                crate::active_state::sent_key_message(&Key::Enter)
            } else {
                format!("Sent {line}")
            };
            sent(vm, message);
            vm.active.submit_finished(command.as_str(), Ok(()));
        }
        UiAction::CreateSurface { workspace_id } => {
            let created = create_surface(&mut vm.workspaces, workspace_id);
            return vm
                .active
                .surface_created(&mut vm.workspaces, workspace_id, Ok(created));
        }
        UiAction::CloseSurface {
            workspace_id,
            surface_id,
        } => {
            let mut surfaces = vm.workspaces.surfaces(workspace_id).to_vec();
            if surfaces.len() > 1 {
                surfaces.retain(|s| &s.id != surface_id);
                // `surface.list` numbers the surfaces from 0 in order.
                for (index, surface) in (0i64..).zip(surfaces.iter_mut()) {
                    surface.index = index;
                }
                vm.workspaces.set_surfaces(workspace_id, surfaces);
            }
            return vm.active.surface_closed(&vm.workspaces, Ok(()));
        }
        UiAction::RefreshBattery => {
            vm.active.battery = HostBatteryState::from_payload(
                true,
                Some(88),
                Some("charged"),
                Some(true),
                Some("AC Power"),
            );
        }
    }
    Vec::new()
}

/// Applies `actions` and every follow-up they lead to, in order, up to [`MAX_FOLLOW_UPS`]
/// follow-ups.
pub fn apply_all(vm: &mut ViewModel, actions: Vec<UiAction>) {
    let mut queue = std::collections::VecDeque::from(actions);
    let mut follow_ups = 0usize;
    while let Some(action) = queue.pop_front() {
        let next = apply(vm, &action);
        follow_ups = follow_ups.saturating_add(next.len());
        if follow_ups > MAX_FOLLOW_UPS {
            break;
        }
        queue.extend(next);
    }
}

/// `SurfaceStore.subscribe` against the demo dispatch: switch, push the built-in screen's
/// `screen.full` (`onSubscribe`), then read the text back (`requestFull`).
fn subscribe(vm: &mut ViewModel, workspace_id: &str, surface_id: &str) {
    let surface = &mut vm.active.surface;
    // The previous surface's `surface.unsubscribe` has nothing to clear locally: the store
    // already shows the new surface.
    let _previous = surface.begin_subscribe(workspace_id, surface_id);
    surface.subscription_error = None;
    if let Some(rows) = demo_screen(surface_id) {
        let cols = rows
            .iter()
            .map(|row| terminal_columns(row))
            .max()
            .unwrap_or(80);
        let count = i64::try_from(rows.len()).unwrap_or(i64::MAX);
        surface.apply_screen_full(
            surface_id,
            1,
            cols,
            count,
            &rows,
            CursorPos::new(0, count - 1),
        );
    }
    let text = read_text(&vm.workspaces, surface_id);
    vm.active.surface.apply_read_text(&text);
}

/// `surface.read_text` in the demo dispatch: the surface's rows joined with `"\n"`, or empty
/// for an unknown surface.
fn read_text(workspaces: &WorkspacesState, surface_id: &str) -> String {
    let known = workspaces
        .surfaces_by_workspace_id
        .values()
        .flatten()
        .any(|s| s.id == surface_id);
    if !known {
        return String::new();
    }
    if surface_id.starts_with(NEW_SURFACE_PREFIX) {
        return NEW_SURFACE_SCREEN.join("\n");
    }
    demo_screen(surface_id)
        .map(|rows| rows.join("\n"))
        .unwrap_or_default()
}

/// `surface.create` in the demo dispatch: appends `shell N` and returns its id. The id counts
/// up where Swift uses a random suffix, so tests and snapshots stay stable.
fn create_surface(workspaces: &mut WorkspacesState, workspace_id: &str) -> String {
    let next_number = workspaces
        .surfaces_by_workspace_id
        .values()
        .flatten()
        .filter_map(|s| s.id.strip_prefix(NEW_SURFACE_PREFIX)?.parse::<u64>().ok())
        .max()
        .map_or(1, |n| n.saturating_add(1));
    let id = format!("{NEW_SURFACE_PREFIX}{next_number}");
    let mut surfaces = workspaces.surfaces(workspace_id).to_vec();
    if workspaces.workspaces.iter().any(|w| w.id == workspace_id) {
        surfaces.push(SurfaceRow {
            id: id.clone(),
            title: format!("shell {}", surfaces.len() + 1),
            index: i64::try_from(surfaces.len()).unwrap_or(i64::MAX),
        });
        workspaces.set_surfaces(workspace_id, surfaces);
    }
    id
}

/// `dispatchInput` with a send that succeeds.
fn sent(vm: &mut ViewModel, message: String) {
    vm.active.surface.input_status = crate::active_state::TerminalInputStatus::Sent(message);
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

    /// The demo with WS-DEMO-1 selected and ACTIVE shown.
    fn active_demo(workspace_id: &str) -> ViewModel {
        let mut vm = demo();
        vm.workspaces.selected_id = Some(workspace_id.to_owned());
        let actions = vm.active.appear(&vm.workspaces);
        apply_all(&mut vm, actions);
        vm
    }

    fn rows_of(vm: &ViewModel) -> Vec<String> {
        vm.active.surface.grid.raw_rows().to_vec()
    }

    #[test]
    fn a_demo_subscribe_ends_on_the_read_text_screen() {
        // DemoRPCDispatch: `surface.subscribe` pushes `screen.full` (rev 1, cursor on the last
        // row), then `requestFull` replaces it with `surface.read_text` (rev 2, cursor home).
        let vm = active_demo("WS-DEMO-1");
        let surface = &vm.active.surface;
        assert_eq!(surface.subscribed.as_deref(), Some("SF-DEMO-1A"));
        assert_eq!(
            surface.subscribed_workspace_id.as_deref(),
            Some("WS-DEMO-1")
        );
        assert_eq!(surface.rev, 2);
        assert_eq!(surface.grid.cursor, CursorPos::new(0, 0));
        assert_eq!(rows_of(&vm), screens::CLAUDE_CODE_AGENT_LAB);
        assert_eq!(vm.active.view.scroll_to_bottom_request, 1);
        assert_eq!(vm.active.battery.display_text(), "88% ↯");
    }

    #[test]
    fn the_selection_fixture_is_wide_and_tall() {
        let vm = active_demo("WS-DEMO-SELECTION");
        assert_eq!(vm.active.surface.grid.row_count(), 72);
        assert_eq!(vm.active.surface.grid.cols(), 167);
        let screen = demo_screen("SF-DEMO-SELECTION").unwrap_or_default();
        let widest = screen.iter().map(|row| terminal_columns(row)).max();
        assert_eq!(widest, Some(167));
        assert_eq!(terminal_columns("e\u{301} · 한글界"), 10);
    }

    #[test]
    fn demo_sends_succeed_with_the_store_messages() {
        let mut vm = active_demo("WS-DEMO-1");
        let run = |vm: &mut ViewModel, actions: Vec<UiAction>| {
            apply_all(vm, actions);
            vm.active.input_feedback().map(|(text, _)| text.to_owned())
        };
        let alt_up = Key::named("up", [cmux_proto::KeyModifier::Alt]);
        let actions = vm.active.send_key(alt_up);
        assert_eq!(run(&mut vm, actions).as_deref(), Some("Sent alt+up"));
        let actions = vm.active.send_ok();
        assert_eq!(run(&mut vm, actions).as_deref(), Some("Sent enter"));
        let actions = vm.active.send_symbol("/");
        assert_eq!(run(&mut vm, actions).as_deref(), Some("Sent /"));
        vm.active.view.composer.draft = "pwd".to_owned();
        let actions = vm.active.submit_command();
        assert_eq!(run(&mut vm, actions).as_deref(), Some("Sent pwd"));
        assert_eq!(vm.active.view.composer.history(), ["pwd"]);
        assert_eq!(vm.active.view.composer.draft, "");
        // The demo never echoes into the terminal.
        assert_eq!(rows_of(&vm), screens::CLAUDE_CODE_AGENT_LAB);
    }

    #[test]
    fn demo_surfaces_are_created_and_closed() {
        let mut vm = active_demo("WS-DEMO-SELECTION");
        let actions = vm.active.create_surface("WS-DEMO-SELECTION");
        apply_all(&mut vm, actions);
        let titles: Vec<_> = vm
            .workspaces
            .surfaces("WS-DEMO-SELECTION")
            .iter()
            .map(|s| (s.title.as_str(), s.index))
            .collect();
        assert_eq!(titles, [("Truecolor Copy", 0), ("shell 2", 1)]);
        assert_eq!(
            vm.active.view.active_surface_id.as_deref(),
            Some("SF-DEMO-NEW-1")
        );
        assert_eq!(rows_of(&vm), NEW_SURFACE_SCREEN);
        assert!(!vm.active.view.surface_action_in_flight);

        let ws = vm.workspaces.clone();
        let actions = vm.active.close_surface(&ws, "SF-DEMO-NEW-1");
        apply_all(&mut vm, actions);
        assert_eq!(vm.workspaces.surface_count("WS-DEMO-SELECTION"), 1);
        assert_eq!(
            vm.active.view.active_surface_id.as_deref(),
            Some("SF-DEMO-SELECTION")
        );
        assert_eq!(vm.active.surface.grid.row_count(), 72);
        assert!(!vm.active.view.surface_action_in_flight);

        // The next new surface gets a fresh number.
        let actions = vm.active.create_surface("WS-DEMO-SELECTION");
        apply_all(&mut vm, actions);
        assert_eq!(
            vm.active.view.active_surface_id.as_deref(),
            Some("SF-DEMO-NEW-1")
        );
    }

    #[test]
    fn a_runaway_flow_stops_after_the_follow_up_cap() {
        let mut vm = demo();
        let actions = vec![UiAction::RefreshBattery; MAX_FOLLOW_UPS + 10];
        apply_all(&mut vm, actions);
        assert_eq!(vm.active.battery.display_text(), "88% ↯");
    }
}
