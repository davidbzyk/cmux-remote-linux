//! Demo mode: the ports of `Demo/DemoRPCDispatch.swift` and `Demo/DemoContent.swift`.
//!
//! Demo mode fills the app with fixed workspaces, terminal screens and notifications so it
//! can be used with no Mac. Only the workspace, surface, battery, screen and notification
//! parts are ported here, with Swift's `host.capabilities` answer; the file-feature fixtures
//! arrive with M6, and until then their methods get the same benign `ok` every other unknown
//! method gets. Linux addition: the demo lists the relay fork's `terminal.history.v1` and
//! answers `surface.read_history` with [`history`].

mod screens;

use std::sync::{Arc, Mutex};

use cmux_proto::history::TerminalHistoryResult;
use cmux_proto::inbox::workspace_thread_id;
use cmux_proto::remote::{
    CAPABILITY_CHUNK_UPLOAD_V2, CAPABILITY_TERMINAL_ARTIFACTS_V1, CAPABILITY_TERMINAL_HISTORY_V1,
};
use cmux_proto::{CursorPos, NotificationRecord, RpcError, RpcResponse, ScreenFull};
use serde_json::{Value, json};
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};

use crate::rpc::{RpcCallError, RpcDispatch};
use crate::util::{BoxFuture, lock, random_uuid_upper};

/// One demo terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DemoSurface {
    /// Surface id.
    pub id: String,
    /// Tab title.
    pub title: String,
    /// The screen rows, with ANSI escapes.
    pub screen: Vec<String>,
}

/// One demo workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DemoWorkspace {
    /// Workspace id.
    pub id: String,
    /// Workspace title.
    pub title: String,
    /// Its terminals, in order.
    pub surfaces: Vec<DemoSurface>,
}

fn surface(id: &str, title: &str, screen: Vec<String>) -> DemoSurface {
    DemoSurface {
        id: id.to_owned(),
        title: title.to_owned(),
        screen,
    }
}

fn rows(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|line| (*line).to_owned()).collect()
}

fn workspace(id: &str, title: &str, surfaces: Vec<DemoSurface>) -> DemoWorkspace {
    DemoWorkspace {
        id: id.to_owned(),
        title: title.to_owned(),
        surfaces,
    }
}

/// The demo workspaces, Swift's `DemoContent.workspaces`. Titles use the English source
/// strings, since the Linux app is not localized.
pub fn workspaces() -> Vec<DemoWorkspace> {
    use screens::*;
    vec![
        workspace(
            "WS-DEMO-SELECTION",
            "Selection Lab",
            vec![surface(
                "SF-DEMO-SELECTION",
                "Truecolor Copy",
                selection_fixture(),
            )],
        ),
        workspace(
            "WS-DEMO-1",
            "agent-lab",
            vec![
                surface("SF-DEMO-1A", "claude-code", rows(CLAUDE_CODE_AGENT_LAB)),
                surface("SF-DEMO-1B", "codex", rows(CODEX_AGENT_LAB)),
                surface("SF-DEMO-1C", "omx", rows(OMX_AGENT_LAB)),
            ],
        ),
        workspace(
            "WS-DEMO-2",
            "study-bot",
            vec![
                surface("SF-DEMO-2A", "claude-code", rows(CLAUDE_CODE_STUDY_BOT)),
                surface("SF-DEMO-2B", "shell", rows(SHELL_STUDY_BOT)),
                surface("SF-DEMO-2C", "lazygit", rows(LAZYGIT_STUDY_BOT)),
            ],
        ),
        workspace(
            "WS-DEMO-3",
            "cmux-remote",
            vec![
                surface("SF-DEMO-3A", "swift test", rows(SWIFT_TEST_SESSION)),
                surface("SF-DEMO-3B", "relay log", rows(RELAY_LOG_SESSION)),
                surface("SF-DEMO-3C", "vim", rows(VIM_SESSION)),
            ],
        ),
        workspace(
            "WS-DEMO-4",
            "next-app",
            vec![
                surface("SF-DEMO-4A", "codex", rows(CODEX_NEXT_APP)),
                surface("SF-DEMO-4B", "shell", rows(PNPM_SHELL)),
            ],
        ),
        workspace(
            "WS-DEMO-5",
            "infra-ops",
            vec![
                surface("SF-DEMO-5A", "claude-code", rows(CLAUDE_CODE_INCIDENT)),
                surface("SF-DEMO-5B", "k9s", rows(K9S_SCREEN)),
            ],
        ),
        workspace(
            "WS-DEMO-6",
            "inbox-zero",
            vec![
                surface("SF-DEMO-6A", "omx", rows(OMX_INBOX)),
                surface("SF-DEMO-6B", "tmux", rows(TMUX_SESSION)),
            ],
        ),
    ]
}

/// The demo surface with `id`, Swift's `DemoContent.surface(for:)`.
pub fn surface_for(id: &str) -> Option<DemoSurface> {
    workspaces()
        .into_iter()
        .flat_map(|w| w.surfaces)
        .find(|s| s.id == id)
}

/// The `screen.full` frame for a demo surface: rev 1, as wide as its widest row (80 when it
/// has none), with the cursor on the last row. Swift's `DemoContent.screenFull(for:)`.
pub fn screen_full(surface_id: &str) -> Option<ScreenFull> {
    let surface = surface_for(surface_id)?;
    let rows = surface.screen;
    let cols = rows
        .iter()
        .map(|row| terminal_columns(row))
        .max()
        .unwrap_or(80);
    let rows_count = i64::try_from(rows.len()).unwrap_or(i64::MAX);
    Some(ScreenFull {
        surface_id: surface_id.to_owned(),
        rev: 1,
        rows,
        cols,
        rows_count,
        cursor: CursorPos::new(0, rows_count - 1),
    })
}

/// How many scrollback rows a demo surface's history has above its screen.
const DEMO_SCROLLBACK_ROWS: usize = 40;

/// A demo surface's `surface.read_history` result: numbered scrollback rows, then its screen,
/// as wide as its `screen.full`. Linux addition for the history view.
pub fn history(surface_id: &str) -> Option<TerminalHistoryResult> {
    let screen = screen_full(surface_id)?;
    let mut rows: Vec<String> = (1..=DEMO_SCROLLBACK_ROWS)
        .map(|n| format!("\u{1b}[90m{n:>3}\u{1b}[0m  earlier output"))
        .collect();
    rows.extend(screen.rows);
    Some(TerminalHistoryResult {
        surface_id: surface_id.to_owned(),
        rows,
        cols: screen.cols,
        scrollback_rows: Some(i64::try_from(DEMO_SCROLLBACK_ROWS).unwrap_or(i64::MAX)),
        truncated: false,
    })
}

/// The demo inbox, newest last, stamped relative to now. Swift's
/// `DemoContent.notifications()`.
pub fn notifications() -> Vec<NotificationRecord> {
    notifications_at(crate::stores::now_unix())
}

fn notifications_at(now: i64) -> Vec<NotificationRecord> {
    let record = |id: &str,
                  workspace: &str,
                  surface: &str,
                  title: &str,
                  subtitle: &str,
                  body: &str,
                  age: i64| {
        NotificationRecord {
            id: id.to_owned(),
            workspace_id: workspace.to_owned(),
            surface_id: Some(surface.to_owned()),
            title: title.to_owned(),
            subtitle: Some(subtitle.to_owned()),
            body: body.to_owned(),
            ts: now - age,
            thread_id: workspace_thread_id(workspace),
        }
    };
    vec![
        record(
            "demo-notif-1",
            "WS-DEMO-3",
            "SF-DEMO-3A",
            "swift test passed",
            "cmux-remote",
            "142 tests, 0 failures (0.481s)",
            30,
        ),
        record(
            "demo-notif-2",
            "WS-DEMO-1",
            "SF-DEMO-1A",
            "Claude needs your decision",
            "agent-lab · claude-code",
            "Apply RPCEnvelope refactor? (y/n)",
            12,
        ),
        record(
            "demo-notif-3",
            "WS-DEMO-5",
            "SF-DEMO-5A",
            "P1 incident: api latency",
            "infra-ops · claude-code",
            "Root cause found: gateway OOM, PR #2341",
            4,
        ),
    ]
}

/// The stable ANSI screen used to check selection, copy and scrolling. The three-line copy
/// target is visible first; the lower rows exist to scroll. Swift's
/// `terminalSelectionFixture`, with the English source strings.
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

/// The terminal columns a row takes: Swift's `ANSIParser.parse` (one cell per scalar, CSI
/// sequences dropped, other two-scalar escapes skipped) summed with
/// `TerminalCellWidth.columns`. The full parser lives in `cmux-term`, which this crate
/// does not depend on; demo rows need only this much.
pub(crate) fn terminal_columns(row: &str) -> i64 {
    let mut scalars = row.chars();
    let mut columns = 0_i64;
    while let Some(scalar) = scalars.next() {
        if scalar == '\u{1B}' {
            match scalars.next() {
                Some('[') => {
                    for c in scalars.by_ref() {
                        if ('\u{40}'..='\u{7E}').contains(&c) {
                            break;
                        }
                    }
                    continue;
                }
                Some(_) => continue,
                // A trailing ESC is a cell of its own, as in Swift.
                None => {}
            }
        }
        columns = columns.saturating_add(scalar_columns(scalar));
    }
    columns
}

fn scalar_columns(scalar: char) -> i64 {
    if matches!(
        scalar.general_category(),
        GeneralCategory::NonspacingMark | GeneralCategory::EnclosingMark | GeneralCategory::Format
    ) {
        return 0;
    }
    let wide = matches!(
        u32::from(scalar),
        0x1100..=0x115F
            | 0x2329..=0x232A
            | 0x2E80..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x2600..=0x27BF
            | 0x1F300..=0x1FAFF
            | 0x20000..=0x3FFFD
    );
    if wide { 2 } else { 1 }
}

/// Called with the surface id of each `surface.subscribe`, before the call returns.
pub type SubscribeHook = Arc<dyn Fn(&str) + Send + Sync>;

/// The dispatch behind demo mode: the slice of the protocol the app uses, over mutable copies
/// of the demo workspaces. Every other method answers `ok` so demo navigation never trips
/// error handling.
pub struct DemoRpcDispatch {
    workspaces: Mutex<Vec<DemoWorkspace>>,
    on_subscribe: Mutex<Option<SubscribeHook>>,
}

impl Default for DemoRpcDispatch {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for DemoRpcDispatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DemoRpcDispatch")
            .field("workspaces", &lock(&self.workspaces).len())
            .finish_non_exhaustive()
    }
}

fn ok(result: Value) -> RpcResponse {
    RpcResponse {
        id: "demo".into(),
        ok: Some(true),
        result: Some(result),
        error: None,
    }
}

fn failure(code: &str, message: &str) -> RpcResponse {
    RpcResponse {
        id: "demo".into(),
        ok: Some(false),
        result: None,
        error: Some(RpcError {
            code: code.into(),
            message: message.into(),
            data: None,
        }),
    }
}

fn param<'v>(params: &'v Value, key: &str) -> Option<&'v str> {
    params.get(key).and_then(Value::as_str)
}

fn short_id() -> String {
    random_uuid_upper().chars().take(8).collect()
}

fn index_value(index: usize) -> Value {
    json!(i64::try_from(index).unwrap_or(i64::MAX))
}

impl DemoRpcDispatch {
    /// A dispatch over fresh demo workspaces.
    pub fn new() -> Self {
        Self {
            workspaces: Mutex::new(workspaces()),
            on_subscribe: Mutex::new(None),
        }
    }

    /// Sets the hook that pushes a surface's screen when it is subscribed, Swift's
    /// `setOnSubscribe`. Without it the demo terminal would stay blank.
    pub fn set_on_subscribe(&self, hook: impl Fn(&str) + Send + Sync + 'static) {
        *lock(&self.on_subscribe) = Some(Arc::new(hook));
    }

    fn answer(&self, method: &str, params: &Value) -> RpcResponse {
        match method {
            "workspace.list" => {
                let workspaces = lock(&self.workspaces);
                let list: Vec<Value> = workspaces
                    .iter()
                    .enumerate()
                    .map(|(index, ws)| {
                        let mut payload =
                            json!({"id": ws.id, "title": ws.title, "index": index_value(index)});
                        if ws.id == "WS-DEMO-1"
                            && let Some(object) = payload.as_object_mut()
                        {
                            object.insert("agent".into(), json!("Claude Code"));
                            object
                                .insert("status".into(), json!("Claude is waiting for your input"));
                            object.insert("summary".into(), json!("Claude needs your permission"));
                            object.insert("active_surface_id".into(), json!("SF-DEMO-1A"));
                        }
                        payload
                    })
                    .collect();
                ok(json!({"workspaces": list}))
            }
            "surface.list" => {
                let workspaces = lock(&self.workspaces);
                let surfaces: Vec<Value> = param(params, "workspace_id")
                    .and_then(|id| workspaces.iter().find(|w| w.id == id))
                    .map(|w| {
                        w.surfaces
                            .iter()
                            .enumerate()
                            .map(|(index, s)| {
                                json!({"id": s.id, "title": s.title, "index": index_value(index)})
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                ok(json!({"surfaces": surfaces}))
            }
            "surface.subscribe" => {
                if let Some(surface_id) = param(params, "surface_id") {
                    let hook = lock(&self.on_subscribe).clone();
                    if let Some(hook) = hook {
                        hook(surface_id);
                    }
                }
                ok(json!({}))
            }
            "surface.read_text" => {
                let text = param(params, "surface_id")
                    .and_then(|id| self.surface(id))
                    .map(|s| s.screen.join("\n"))
                    .unwrap_or_default();
                ok(json!({"text": text}))
            }
            "workspace.create" => self.create_workspace(params),
            "workspace.rename" => {
                if let Some(title) = param(params, "title") {
                    let mut workspaces = lock(&self.workspaces);
                    let id = param(params, "workspace_id")
                        .map(str::to_owned)
                        .or_else(|| workspaces.first().map(|w| w.id.clone()));
                    if let Some(entry) =
                        id.and_then(|id| workspaces.iter_mut().find(|w| w.id == id))
                    {
                        entry.title = title.to_owned();
                    }
                }
                ok(json!({}))
            }
            "workspace.close" => {
                let mut workspaces = lock(&self.workspaces);
                if let Some(id) = param(params, "workspace_id")
                    && workspaces.len() > 1
                {
                    workspaces.retain(|w| w.id != id);
                }
                ok(json!({}))
            }
            "surface.create" => self.create_surface(params),
            "surface.close" => {
                let mut workspaces = lock(&self.workspaces);
                if let (Some(workspace_id), Some(surface_id)) =
                    (param(params, "workspace_id"), param(params, "surface_id"))
                    && let Some(workspace) = workspaces.iter_mut().find(|w| w.id == workspace_id)
                    && workspace.surfaces.len() > 1
                {
                    workspace.surfaces.retain(|s| s.id != surface_id);
                }
                ok(json!({}))
            }
            // Swift's `fileFeatureResponse(.hostCapabilities)`, plus the relay fork's history.
            "host.capabilities" => ok(json!({"capabilities": [
                CAPABILITY_CHUNK_UPLOAD_V2,
                CAPABILITY_TERMINAL_ARTIFACTS_V1,
                CAPABILITY_TERMINAL_HISTORY_V1,
            ]})),
            "surface.read_history" => match param(params, "surface_id").and_then(history) {
                Some(result) => serde_json::to_value(result)
                    .map_or_else(|_| failure("internal_error", "encoding"), ok),
                None => failure("not_found", "Surface not found"),
            },
            "host.battery" => ok(json!({
                "available": true,
                "percent": 88,
                "state": "charged",
                "is_charging": true,
                "power_source": "AC Power",
            })),
            // surface.unsubscribe, send_text, send_key, focus, notification.create, and the
            // file-feature methods until M6.
            _ => ok(json!({})),
        }
    }

    fn create_workspace(&self, params: &Value) -> RpcResponse {
        let mut workspaces = lock(&self.workspaces);
        let title = param(params, "title")
            .or_else(|| param(params, "name"))
            .map_or_else(
                || format!("Terminal {}", workspaces.len() + 1),
                str::to_owned,
            );
        let workspace_id = format!("WS-DEMO-NEW-{}", short_id());
        let surface_id = format!("SF-DEMO-NEW-{}", short_id());
        workspaces.push(workspace(
            &workspace_id,
            &title,
            vec![surface(
                &surface_id,
                "shell",
                rows(&["$", "", "new demo workspace"]),
            )],
        ));
        ok(json!({
            "workspace_id": workspace_id,
            "workspace": {
                "id": workspace_id,
                "title": title,
                "index": index_value(workspaces.len() - 1),
            },
        }))
    }

    fn create_surface(&self, params: &Value) -> RpcResponse {
        let surface_id = format!("SF-DEMO-NEW-{}", short_id());
        let mut workspaces = lock(&self.workspaces);
        if let Some(workspace) =
            param(params, "workspace_id").and_then(|id| workspaces.iter_mut().find(|w| w.id == id))
        {
            let title = format!("shell {}", workspace.surfaces.len() + 1);
            workspace.surfaces.push(surface(
                &surface_id,
                &title,
                rows(&["$", "", "new demo surface"]),
            ));
        }
        ok(json!({"surface_id": surface_id}))
    }

    fn surface(&self, id: &str) -> Option<DemoSurface> {
        lock(&self.workspaces)
            .iter()
            .flat_map(|w| w.surfaces.iter())
            .find(|s| s.id == id)
            .cloned()
    }
}

impl RpcDispatch for DemoRpcDispatch {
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
mod tests;
