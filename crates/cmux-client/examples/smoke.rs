//! Live smoke test against a real `cmux-relay`.
//!
//! ```text
//! CMUX_HOST=100.x.y.z cargo run -p cmux-client --example smoke            # read-only
//! CMUX_HOST=100.x.y.z cargo run -p cmux-client --example smoke -- --write # also writes
//! ```
//!
//! Read-only by default: health, pairing (register only when no credential is stored),
//! `GET /v1/devices/me`, the WebSocket hello, `host.capabilities`, `workspace.list`,
//! `surface.list`, then subscribe to one surface, check its `screen.full` against the next
//! `screen.checksum`, and unsubscribe. `--write` adds one `notification.create`.
//!
//! The credential is kept under the same service the app uses. Output is counts, ids, hashes
//! and status only: never terminal rows, titles or tokens.

#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmux_client::auth::AuthClient;
use cmux_client::credentials::AutoStore;
use cmux_client::decoding::{decode_surface_list, decode_workspace_list};
use cmux_client::endpoint::is_allowed_relay_host;
use cmux_client::http::{HttpClient, HttpRequest, Method, TcpHttpClient};
use cmux_client::rpc::{Push, RpcClient, RpcDispatch, require_ok, unwrap_result};
use cmux_client::session::hello_text;
use cmux_client::ws::{TungsteniteFactory, WsClient};
use cmux_proto::{PushFrame, WS_SUBPROTOCOL, hasher};
use serde_json::json;
use tokio::sync::mpsc;

type Result<T> = std::result::Result<T, String>;

const FRAME_WAIT: Duration = Duration::from_secs(10);

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("FAIL: {error}");
        std::process::exit(1);
    }
    println!("OK");
}

fn short(hash: &str) -> &str {
    hash.get(..16).unwrap_or(hash)
}

async fn run() -> Result<()> {
    let write = std::env::args().any(|arg| arg == "--write");
    let host = std::env::var("CMUX_HOST").map_err(|_| "set CMUX_HOST".to_owned())?;
    let port = match std::env::var("CMUX_PORT") {
        Ok(value) => value
            .parse::<u16>()
            .map_err(|_| "bad CMUX_PORT".to_owned())?,
        Err(_) => cmux_proto::DEFAULT_PORT,
    };
    if !is_allowed_relay_host(&host) {
        return Err("CMUX_HOST is not a Tailscale address".into());
    }
    println!("mode: {}", if write { "write" } else { "read-only" });

    let http = Arc::new(TcpHttpClient);
    let health = http
        .send(HttpRequest {
            method: Method::Get,
            host: host.clone(),
            port,
            path: "/v1/health".into(),
            bearer: None,
        })
        .await
        .map_err(|e| format!("health: {e}"))?;
    println!("health: HTTP {}", health.status);

    let store = Arc::new(AutoStore::for_app().map_err(|e| e.to_string())?);
    let backend = store.resolve_backend().await;
    let auth = AuthClient::new(host.clone(), port, store, http);
    let stored = auth.stored_credentials().await.map_err(|e| e.to_string())?;
    println!(
        "credential: {} ({backend:?})",
        if stored.is_some() {
            "stored"
        } else {
            "none, registering"
        }
    );
    let prepared = auth
        .prepare_credentials()
        .await
        .map_err(|e| format!("pairing: {e}"))?;
    let me = auth
        .validate_stored_credentials()
        .await
        .map_err(|e| format!("me: {e}"))?;
    println!(
        "me: ok, device {} (matches pairing: {})",
        me.device_id,
        me.device_id == prepared.device_id
    );

    let (open_tx, mut open_rx) = mpsc::unbounded_channel();
    let ws = WsClient::new(
        format!("ws://{host}:{port}/v1/ws"),
        vec![
            ("Sec-WebSocket-Protocol".into(), WS_SUBPROTOCOL.into()),
            ("Authorization".into(), format!("Bearer {}", me.bearer)),
        ],
        Arc::new(TungsteniteFactory),
        cmux_client::ws::default_reconnect_delay(),
        Arc::new(|| Box::pin(async { Ok(()) })),
    );
    let rpc = Arc::new(RpcClient::new(Arc::new(ws.clone())));
    let (push_tx, mut push_rx) = mpsc::unbounded_channel();
    rpc.on_push(move |push| {
        let _ = push_tx.send(push);
    });
    {
        let weak = Arc::downgrade(&rpc);
        ws.set_on_text(move |text| {
            if let Some(rpc) = weak.upgrade() {
                rpc.handle_incoming(&text);
            }
        });
    }
    let closes = Arc::new(Mutex::new(Vec::new()));
    {
        let closes = closes.clone();
        ws.set_on_close(move |code| closes.lock().map(|mut c| c.push(code)).unwrap_or(()));
    }
    {
        let rpc = Arc::downgrade(&rpc);
        let hello = hello_text(&me.device_id, env!("CARGO_PKG_VERSION"))
            .ok_or_else(|| "hello encoding".to_owned())?;
        ws.set_on_open(Arc::new(move || {
            let rpc = rpc.clone();
            let hello = hello.clone();
            let open_tx = open_tx.clone();
            Box::pin(async move {
                if let Some(rpc) = rpc.upgrade() {
                    rpc.send_raw(hello).await;
                }
                let _ = open_tx.send(());
            })
        }));
    }
    ws.connect().await;
    tokio::time::timeout(FRAME_WAIT, open_rx.recv())
        .await
        .map_err(|_| format!("ws: no open within {FRAME_WAIT:?}"))?;
    println!("ws: open, hello sent");

    let result = smoke_calls(&rpc, &mut push_rx, write).await;
    rpc.close().await;
    let closes = closes.lock().map(|c| c.clone()).unwrap_or_default();
    println!("ws: closed by client (unexpected closes before that: {closes:?})");
    result
}

async fn smoke_calls(
    rpc: &Arc<RpcClient>,
    pushes: &mut mpsc::UnboundedReceiver<Push>,
    write: bool,
) -> Result<()> {
    let call = |method: &'static str, params: serde_json::Value| async move {
        let response = rpc
            .call(method, params)
            .await
            .map_err(|e| format!("{method}: {e}"))?;
        unwrap_result(response).map_err(|e| format!("{method}: {e}"))
    };

    match rpc.call("host.capabilities", json!({})).await {
        Ok(response) => match unwrap_result(response) {
            Ok(result) => {
                let count = result["capabilities"].as_array().map_or(0, Vec::len);
                println!("host.capabilities: ok, {count} capabilities");
            }
            Err(error) => println!("host.capabilities: error answer ({error})"),
        },
        Err(error) => return Err(format!("host.capabilities: {error}")),
    }

    let workspaces = decode_workspace_list(&call("workspace.list", json!({})).await?)
        .map_err(|e| format!("workspace.list decode: {e}"))?;
    println!("workspace.list: {} workspaces", workspaces.len());
    let workspace = workspaces
        .first()
        .ok_or_else(|| "no workspaces to subscribe to".to_owned())?;
    let surfaces =
        decode_surface_list(&call("surface.list", json!({"workspace_id": workspace.id})).await?)
            .map_err(|e| format!("surface.list decode: {e}"))?;
    println!(
        "surface.list: {} surfaces in workspace {}",
        surfaces.len(),
        workspace.id
    );
    let surface = surfaces
        .first()
        .ok_or_else(|| "no surfaces to subscribe to".to_owned())?;

    let ids = json!({"workspace_id": workspace.id, "surface_id": surface.id});
    let subscribe = rpc
        .call(
            "surface.subscribe",
            json!({"workspace_id": workspace.id, "surface_id": surface.id, "fps": 15, "lines": 120}),
        )
        .await
        .map_err(|e| format!("surface.subscribe: {e}"))?;
    require_ok(subscribe).map_err(|e| format!("surface.subscribe: {e}"))?;
    println!("surface.subscribe: ok, surface {}", surface.id);

    let checked = check_screen(pushes, &surface.id).await;

    let unsubscribe = rpc
        .call("surface.unsubscribe", ids.clone())
        .await
        .map_err(|e| format!("surface.unsubscribe: {e}"))?;
    require_ok(unsubscribe).map_err(|e| format!("surface.unsubscribe: {e}"))?;
    println!("surface.unsubscribe: ok");
    checked?;

    if write {
        let response = rpc
            .call(
                "notification.create",
                json!({"workspace_id": workspace.id, "title": "cmux-remote smoke", "body": "write path check"}),
            )
            .await
            .map_err(|e| format!("notification.create: {e}"))?;
        require_ok(response).map_err(|e| format!("notification.create: {e}"))?;
        println!("notification.create: ok");
    }
    Ok(())
}

async fn check_screen(pushes: &mut mpsc::UnboundedReceiver<Push>, surface_id: &str) -> Result<()> {
    let mut full_hash: Option<(i64, String)> = None;
    let deadline = tokio::time::Instant::now() + FRAME_WAIT;
    loop {
        let push = tokio::time::timeout_at(deadline, pushes.recv()).await;
        let push = match push {
            Ok(Some(push)) => push,
            Ok(None) => return Err("push channel closed".into()),
            Err(_) => {
                return match full_hash {
                    Some((rev, _)) => {
                        println!("screen.checksum: none within {FRAME_WAIT:?} after rev {rev}");
                        Ok(())
                    }
                    None => Err(format!("screen.full: none within {FRAME_WAIT:?}")),
                };
            }
        };
        match push {
            Push::Frame(PushFrame::ScreenFull(full)) if full.surface_id == surface_id => {
                let hash = hasher::hash_parts(&full.rows, full.cursor.x, full.cursor.y);
                println!(
                    "screen.full: rev {}, {} rows ({} declared), {} cols, hash {}",
                    full.rev,
                    full.rows.len(),
                    full.rows_count,
                    full.cols,
                    short(&hash)
                );
                full_hash = Some((full.rev, hash));
            }
            Push::Frame(PushFrame::ScreenDiff(diff)) if diff.surface_id == surface_id => {
                println!(
                    "screen.diff: rev {}, {} ops (checksum check restarts)",
                    diff.rev,
                    diff.ops.len()
                );
                full_hash = None;
            }
            Push::Frame(PushFrame::ScreenChecksum(sum)) if sum.surface_id == surface_id => {
                match &full_hash {
                    Some((rev, hash)) if *rev == sum.rev => {
                        let matched = hash.eq_ignore_ascii_case(&sum.hash);
                        println!(
                            "screen.checksum: rev {}, relay {} vs local {}: {}",
                            sum.rev,
                            short(&sum.hash),
                            short(hash),
                            if matched { "match" } else { "MISMATCH" }
                        );
                        return if matched {
                            Ok(())
                        } else {
                            Err("checksum mismatch".into())
                        };
                    }
                    _ => println!(
                        "screen.checksum: rev {} without a matching full frame",
                        sum.rev
                    ),
                }
            }
            Push::MalformedScreen { .. } => println!("push: malformed screen frame"),
            Push::Frame(other) => println!("push: {}", frame_kind(&other)),
        }
    }
}

fn frame_kind(frame: &PushFrame) -> &'static str {
    match frame {
        PushFrame::ScreenFull(_) => "screen.full (other surface)",
        PushFrame::ScreenDiff(_) => "screen.diff (other surface)",
        PushFrame::ScreenChecksum(_) => "screen.checksum (other surface)",
        PushFrame::Event(_) => "event",
        PushFrame::Ping(_) => "ping",
        PushFrame::Pong(_) => "pong",
    }
}
