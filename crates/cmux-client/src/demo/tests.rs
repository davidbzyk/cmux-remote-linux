use std::sync::{Arc, Mutex};

use cmux_proto::PushFrame;
use serde_json::json;

use super::*;
use crate::ChangeNotifier;
use crate::stores::{SurfaceStore, WorkspaceStore};

#[test]
fn columns_follow_the_swift_parser_and_width_rules() {
    assert_eq!(terminal_columns("abc"), 3);
    assert_eq!(terminal_columns("e\u{301} · 한글界"), 10);
    assert_eq!(terminal_columns("\u{1B}[1;38;2;1;2;3mBOLD\u{1B}[0m"), 4);
    assert_eq!(
        terminal_columns("\u{1B}(Bx"),
        2,
        "only ESC and the scalar after it are skipped"
    );
    assert_eq!(terminal_columns("x\u{1B}"), 2, "a trailing ESC is a cell");
    assert_eq!(
        terminal_columns("🙂\u{200D}"),
        2,
        "ZWJ is a format character"
    );
    assert_eq!(terminal_columns(""), 0);
}

#[test]
fn demo_has_the_swift_workspaces_and_surfaces() {
    let all = workspaces();
    let ids: Vec<&str> = all.iter().map(|w| w.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "WS-DEMO-SELECTION",
            "WS-DEMO-1",
            "WS-DEMO-2",
            "WS-DEMO-3",
            "WS-DEMO-4",
            "WS-DEMO-5",
            "WS-DEMO-6"
        ]
    );
    let surfaces: usize = all.iter().map(|w| w.surfaces.len()).sum();
    assert_eq!(surfaces, 16);
    assert_eq!(surface_for("SF-DEMO-3B").unwrap().title, "relay log");
    assert!(surface_for("nope").is_none());
}

#[test]
fn selection_fixture_matches_the_swift_layout() {
    let rows = surface_for("SF-DEMO-SELECTION").unwrap().screen;
    assert_eq!(rows.len(), 72);
    assert_eq!(rows[0], "$ cmux palette --selection");
    assert_eq!(rows[12], "render pass 12 · scroll lane");
    assert_eq!(rows[5], "\u{1B}[48;2;40;50;40m                \u{1B}[0m");
    assert_eq!(
        rows[36],
        format!("wide canvas 36 · {}", "0123456789".repeat(15))
    );
    assert_eq!(rows[59], "render pass 59 · scroll lane");
    assert_eq!(rows[64], "e\u{301} · 한글界");
    assert_eq!(rows[67], "");
    assert_eq!(
        rows[71],
        "\u{1B}[38;2;26;188;156;48;2;40;50;40mCOPY B  \u{1B}[0m"
    );
}

#[test]
fn screen_full_uses_the_widest_row_and_puts_the_cursor_last() {
    let frame = screen_full("SF-DEMO-SELECTION").unwrap();
    assert_eq!(frame.rev, 1);
    assert_eq!(frame.rows_count, 72);
    assert_eq!(
        frame.cols, 167,
        "\"wide canvas NN · \" is 17 columns plus 150"
    );
    assert_eq!(frame.cursor, CursorPos::new(0, 71));
    assert!(screen_full("nope").is_none());
}

#[test]
fn demo_notifications_are_stamped_relative_to_now() {
    let records = notifications_at(1_000);
    let ids: Vec<&str> = records.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["demo-notif-1", "demo-notif-2", "demo-notif-3"]);
    let stamps: Vec<i64> = records.iter().map(|r| r.ts).collect();
    assert_eq!(stamps, [970, 988, 996]);
    assert_eq!(records[1].thread_id, "workspace-WS-DEMO-1");
    assert_eq!(
        records[1].subtitle.as_deref(),
        Some("agent-lab · claude-code")
    );
}

#[tokio::test]
async fn demo_dispatch_drives_the_stores_and_raises_the_agent_alert() {
    let rpc = Arc::new(DemoRpcDispatch::new());
    let store = WorkspaceStore::new(rpc.clone(), ChangeNotifier::none());
    let alerts = Arc::new(Mutex::new(Vec::new()));
    let sink = alerts.clone();
    store.set_on_workspace_alert(move |record| sink.lock().unwrap().push(record));

    store.refresh().await;

    let state = store.snapshot();
    assert_eq!(state.workspaces.len(), 7);
    assert_eq!(state.selected_id.as_deref(), Some("WS-DEMO-SELECTION"));
    assert_eq!(state.surface_count("WS-DEMO-1"), 3);
    let alerts = alerts.lock().unwrap();
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].title, "Claude Code needs input");
    assert_eq!(alerts[0].surface_id.as_deref(), Some("SF-DEMO-1A"));
}

#[tokio::test]
async fn subscribing_pushes_the_demo_screen() {
    let rpc = Arc::new(DemoRpcDispatch::new());
    let surface = SurfaceStore::new(rpc.clone(), ChangeNotifier::none());
    let pushed = Arc::new(Mutex::new(Vec::new()));
    {
        let surface = surface.clone();
        let pushed = pushed.clone();
        rpc.set_on_subscribe(move |id| {
            pushed.lock().unwrap().push(id.to_owned());
            if let Some(frame) = screen_full(id) {
                surface.ingest(&PushFrame::ScreenFull(frame));
            }
        });
    }

    surface.subscribe("WS-DEMO-1", "SF-DEMO-1A").await;

    assert_eq!(*pushed.lock().unwrap(), ["SF-DEMO-1A"]);
    let rows = surface.read(|state| state.screen.rows.clone());
    assert_eq!(rows[0], "$ claude code");
    assert_eq!(rows.last().map(String::as_str), Some("› "));
}

#[tokio::test]
async fn demo_mutations_follow_swift() {
    let rpc = DemoRpcDispatch::new();

    let created = rpc
        .call("workspace.create", json!({"title": "scratch"}))
        .await
        .unwrap()
        .result
        .unwrap();
    let workspace_id = created["workspace_id"].as_str().unwrap().to_owned();
    assert!(workspace_id.starts_with("WS-DEMO-NEW-"));
    assert_eq!(workspace_id.len(), "WS-DEMO-NEW-".len() + 8);
    assert_eq!(created["workspace"]["index"], json!(7));

    let surface_id = rpc
        .call("surface.create", json!({"workspace_id": workspace_id}))
        .await
        .unwrap()
        .result
        .unwrap()["surface_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let list = rpc
        .call("surface.list", json!({"workspace_id": workspace_id}))
        .await
        .unwrap()
        .result
        .unwrap();
    assert_eq!(list["surfaces"][1]["id"], json!(surface_id));
    assert_eq!(list["surfaces"][1]["title"], json!("shell 2"));
    let text = rpc
        .call("surface.read_text", json!({"surface_id": surface_id}))
        .await
        .unwrap()
        .result
        .unwrap();
    assert_eq!(text["text"], json!("$\n\nnew demo surface"));

    rpc.call("workspace.rename", json!({"title": "first"}))
        .await
        .unwrap();
    assert_eq!(
        lock(&rpc.workspaces)[0].title,
        "first",
        "no id renames the first"
    );

    rpc.call(
        "surface.close",
        json!({"workspace_id": "WS-DEMO-SELECTION", "surface_id": "SF-DEMO-SELECTION"}),
    )
    .await
    .unwrap();
    assert_eq!(
        lock(&rpc.workspaces)[0].surfaces.len(),
        1,
        "the last surface stays"
    );

    let unknown = rpc
        .call("surface.list", json!({"workspace_id": "nope"}))
        .await
        .unwrap();
    assert_eq!(unknown.result, Some(json!({"surfaces": []})));
    let unknown_text = rpc
        .call("surface.read_text", json!({"surface_id": "nope"}))
        .await
        .unwrap();
    assert_eq!(unknown_text.result, Some(json!({"text": ""})));
}

/// The Linux demo lists only the relay fork's `terminal.history.v1`, so demo mode shows the
/// history view. Swift's demo also lists the upload and artifact capabilities; those wait for
/// the file fixtures (M6), since listing them now would send demo paths to empty replies.
#[tokio::test]
async fn demo_capabilities_list_only_history() {
    let rpc = DemoRpcDispatch::new();
    let result = rpc
        .call("host.capabilities", json!({}))
        .await
        .unwrap()
        .result
        .unwrap();
    assert_eq!(result, json!({"capabilities": ["terminal.history.v1"]}));
}

/// A demo surface's history is its scrollback, then its screen, read through the store.
#[tokio::test]
async fn demo_history_is_scrollback_then_the_screen() {
    let store = SurfaceStore::new(Arc::new(DemoRpcDispatch::new()), ChangeNotifier::none());
    let history = store.read_history("WS-DEMO-1", "SF-DEMO-1A").await.unwrap();
    let screen = screen_full("SF-DEMO-1A").unwrap();
    let scrollback = history.rows.len() - screen.rows.len();
    assert!(scrollback > 0);
    assert_eq!(history.rows[scrollback..], screen.rows[..]);
    assert_eq!(
        history.scrollback_rows,
        Some(i64::try_from(scrollback).unwrap())
    );
    assert_eq!(history.cols, screen.cols);
    assert!(!history.truncated);

    let missing = store.read_history("WS-DEMO-1", "SF-NOPE").await;
    assert_eq!(
        missing,
        Err(crate::stores::HistoryError::Failed("not_found".to_owned()))
    );
}
