//! An in-process relay over a real loopback socket: a tokio listener plus a tungstenite
//! accept that enforces what `Sources/RelayServer/HTTPServer.swift` and
//! `WebSocketHandler.swift` enforce, so the client is tested against the wire instead of a fake
//! socket.
//!
//! - the upgrade needs `/v1/ws`, `Authorization: Bearer <token>`, and the offered
//!   `cmuxremote.v1` subprotocol, which is echoed back;
//! - the first frame must be the hello, within 100 ms, or the relay closes;
//! - after the hello, every frame must be a JSON-RPC envelope (`id`, `method`, `params`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmux_proto::{WS_SUBPROTOCOL, hasher};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::{HeaderValue, StatusCode};
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::{Bytes, Message};

use crate::auth::AuthCredentials;
use crate::retrier::RelayCredentialRetrier;
use crate::session::{LiveRelaySession, SessionCallbacks, SessionConfig, SessionStores};
use crate::stores::{ConnectionState, NotificationStore};
use crate::test_support::{ScriptedPreparer, eventually};
use crate::ws::{
    CLOSE_INVALID, CLOSE_NO_STATUS, CloseCallback, OpenCallback, TungsteniteFactory, WsConnection,
    WsConnectionFactory, WsError,
};
use crate::{BoxFuture, ChangeNotifier};

const DEVICE: &str = "d1";
const TOKEN: &str = "tok-1";
const HELLO_DEADLINE: Duration = Duration::from_millis(100);
const ROWS: [&str; 2] = ["$ ls", "Cargo.toml"];

/// What the relay does right after a good hello.
#[derive(Debug, Clone, Copy)]
enum Ending {
    /// Answer requests until the client leaves.
    Serve,
    /// Send a close frame with this code.
    CloseWith(u16),
    /// Send a close frame without a code.
    CloseWithoutCode,
    /// Drop the TCP connection without a close frame.
    Drop,
}

struct FakeRelay {
    port: u16,
    log: Arc<Mutex<Vec<String>>>,
}

impl FakeRelay {
    async fn start(ending: Ending) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = Arc::new(Mutex::new(Vec::new()));
        let shared = log.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(stream, ending, shared.clone()));
            }
        });
        Self { port, log }
    }

    fn url(&self) -> String {
        format!("ws://127.0.0.1:{}/v1/ws", self.port)
    }

    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    fn logged(&self, line: &str) -> bool {
        self.log().iter().any(|entry| entry == line)
    }
}

fn refuse(why: &str) -> ErrorResponse {
    let mut response = ErrorResponse::new(Some(why.to_owned()));
    *response.status_mut() = StatusCode::UNAUTHORIZED;
    response
}

/// The relay's upgrade checks. Returns the refusal reason, or `None` to accept.
fn check_upgrade(request: &Request) -> Option<&'static str> {
    let header = |name: &str| request.headers().get(name).and_then(|v| v.to_str().ok());
    if request.uri().path() != "/v1/ws" {
        return Some("path");
    }
    if header("authorization") != Some(&format!("Bearer {TOKEN}")) {
        return Some("bearer");
    }
    let offered = header("sec-websocket-protocol").unwrap_or("");
    if !offered
        .split(',')
        .map(str::trim)
        .any(|p| p == WS_SUBPROTOCOL)
    {
        return Some("subprotocol");
    }
    None
}

fn is_hello(text: &str) -> bool {
    let Ok(Value::Object(hello)) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    hello.len() == 3
        && hello.get("deviceId").and_then(Value::as_str) == Some(DEVICE)
        && hello.get("appVersion").and_then(Value::as_str).is_some()
        && hello.get("protocolVersion").and_then(Value::as_i64) == Some(1)
}

/// `(id, method, params)` when `text` is a well-formed request envelope.
fn envelope(text: &str) -> Option<(String, String, Value)> {
    let Ok(Value::Object(request)) = serde_json::from_str::<Value>(text) else {
        return None;
    };
    let id = request.get("id")?.as_str().filter(|id| !id.is_empty())?;
    let method = request.get("method")?.as_str()?;
    let params = request.get("params").filter(|p| p.is_object())?;
    (request.len() == 3).then(|| (id.to_owned(), method.to_owned(), params.clone()))
}

fn result_for(method: &str) -> Value {
    match method {
        "workspace.list" => json!({"workspaces": [{"id": "w1", "title": "one", "index": 0}]}),
        "surface.list" => json!({"surfaces": [{"id": "s1", "title": "sh", "index": 0}]}),
        "host.battery" => json!({"available": true, "percent": 88, "is_charging": false}),
        "host.capabilities" => json!({"capabilities": []}),
        // `surface.read_text` gets `{}`, which the client cannot decode and ignores, so the
        // screen the test reads can only have come from `screen.full`.
        _ => json!({}),
    }
}

fn screen_frames(surface_id: &str) -> [Value; 2] {
    let hash = hasher::hash_parts(&ROWS, 0, 1);
    [
        json!({
            "type": "screen.full", "surface_id": surface_id, "rev": 1, "rows": ROWS,
            "cols": 80, "rowsCount": ROWS.len(), "cursor": {"x": 0, "y": 1}
        }),
        json!({"type": "screen.checksum", "surface_id": surface_id, "rev": 1, "hash": hash}),
    ]
}

#[expect(
    clippy::result_large_err,
    reason = "tungstenite's accept callback fixes the error type"
)]
async fn serve(stream: TcpStream, ending: Ending, log: Arc<Mutex<Vec<String>>>) {
    let note = |line: String| log.lock().unwrap().push(line);
    let callback = |request: &Request, mut response: Response| {
        if let Some(why) = check_upgrade(request) {
            note(format!("refused: {why}"));
            return Err(refuse(why));
        }
        response.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_static(WS_SUBPROTOCOL),
        );
        Ok(response)
    };
    let Ok(mut socket) = tokio_tungstenite::accept_hdr_async(stream, callback).await else {
        return;
    };
    note("open".into());

    let hello = tokio::time::timeout(HELLO_DEADLINE, socket.next()).await;
    match hello {
        Ok(Some(Ok(Message::Text(text)))) if is_hello(&text) => note("hello".into()),
        Ok(_) => {
            note("closed: bad hello".into());
            let _ = socket.close(None).await;
            return;
        }
        Err(_) => {
            note("closed: no hello".into());
            let _ = socket.close(None).await;
            return;
        }
    }

    match ending {
        Ending::Serve => {}
        Ending::CloseWith(code) => {
            let frame = CloseFrame {
                code: CloseCode::from(code),
                reason: "".into(),
            };
            let _ = socket.send(Message::Close(Some(frame))).await;
            return;
        }
        Ending::CloseWithoutCode => {
            let _ = socket.send(Message::Close(None)).await;
            return;
        }
        Ending::Drop => return,
    }

    while let Some(Ok(message)) = socket.next().await {
        let text = match message {
            Message::Text(text) => text,
            Message::Close(_) => break,
            _ => continue,
        };
        let Some((id, method, params)) = envelope(&text) else {
            note("ignored: bad envelope".into());
            continue;
        };
        note(method.clone());
        let response = json!({"id": id, "ok": true, "result": result_for(&method)});
        if socket
            .send(Message::text(response.to_string()))
            .await
            .is_err()
        {
            break;
        }
        if method == "surface.subscribe" {
            let surface_id = params["surface_id"].as_str().unwrap_or_default().to_owned();
            for frame in screen_frames(&surface_id) {
                let _ = socket.send(Message::text(frame.to_string())).await;
            }
        }
    }
}

/// Opens one raw connection through the production factory.
async fn raw_connection(
    url: &str,
    headers: &[(String, String)],
    protocols: &[String],
    closes: Arc<Mutex<Vec<i32>>>,
) -> Arc<dyn WsConnection> {
    let on_open: OpenCallback = Arc::new(|| Box::pin(async {}));
    let on_close: CloseCallback = Arc::new(move |code| -> BoxFuture<'static, ()> {
        closes.lock().unwrap().push(code);
        Box::pin(async {})
    });
    let connection = TungsteniteFactory
        .make_connection(url, headers, protocols, on_open, on_close)
        .await;
    connection.resume().await;
    connection
}

fn bearer_header() -> Vec<(String, String)> {
    vec![("Authorization".into(), format!("Bearer {TOKEN}"))]
}

fn protocols() -> Vec<String> {
    vec![WS_SUBPROTOCOL.to_owned()]
}

async fn send_hello(connection: &Arc<dyn WsConnection>) {
    let hello = crate::session::hello_text(DEVICE, "9.9.9").unwrap();
    // The handshake runs in the background; sends fail until it completes.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while connection.send(hello.clone()).await.is_err() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the socket never opened"
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

#[tokio::test]
async fn session_pairs_hellos_and_streams_a_screen_over_a_real_socket() {
    let relay = FakeRelay::start(Ending::Serve).await;
    let mut config = SessionConfig::new(
        "127.0.0.1",
        relay.port,
        Arc::new(ScriptedPreparer::new(vec![Ok(AuthCredentials::new(
            DEVICE, TOKEN,
        ))])),
        NotificationStore::new(ChangeNotifier::none()),
        ChangeNotifier::none(),
    );
    config.retrier = RelayCredentialRetrier::new(Arc::new(|_| Box::pin(async {})));
    config.liveness_interval = None;
    let session = LiveRelaySession::new(config);
    let slot: Arc<Mutex<Option<SessionStores>>> = Arc::default();
    let ready = slot.clone();
    session.connect(SessionCallbacks {
        on_stores_ready: Box::new(move |stores, _| *ready.lock().unwrap() = Some(stores)),
        on_closed: Box::new(|_, _| {}),
        on_retry_waiting: Box::new(|_| {}),
        on_failure: Box::new(|_| {}),
    });

    eventually("stores", || slot.lock().unwrap().is_some()).await;
    let stores = slot.lock().unwrap().clone().unwrap();
    eventually("connected", || {
        stores.workspace.connection() == ConnectionState::Connected
            && stores.host_status.battery().percent == Some(88)
    })
    .await;
    stores.surface.subscribe("w1", "s1").await;
    eventually("the screen", || {
        stores.surface.read(|s| s.screen.rows.len()) == ROWS.len()
    })
    .await;
    assert_eq!(stores.surface.read(|s| s.screen.rows[1].clone()), ROWS[1]);
    // Give a mismatch time to show up as a `surface.read_text`.
    tokio::time::sleep(Duration::from_millis(50)).await;
    session.close().await;

    assert_eq!(
        relay.log(),
        [
            "open",
            "hello",
            "workspace.list",
            "surface.list",
            "host.battery",
            "surface.subscribe",
            "surface.focus",
            "surface.read_text",
        ],
        "hello first, envelopes only, and only subscribe's own surface.read_text: a matching \
         checksum asks for no second one"
    );
}

#[tokio::test]
async fn relay_refuses_an_upgrade_without_the_bearer_or_the_subprotocol() {
    let relay = FakeRelay::start(Ending::Serve).await;
    let closes = Arc::new(Mutex::new(Vec::new()));

    let no_bearer = raw_connection(&relay.url(), &[], &protocols(), closes.clone()).await;
    let error = no_bearer.receive_text().await.unwrap_err();
    assert!(
        matches!(&error, WsError::Transport(reason) if reason == "HTTP 401"),
        "{error:?}"
    );

    let no_protocol = raw_connection(&relay.url(), &bearer_header(), &[], closes.clone()).await;
    assert!(no_protocol.receive_text().await.is_err());

    assert!(relay.logged("refused: bearer"));
    assert!(relay.logged("refused: subprotocol"));
    assert!(!relay.logged("open"));
    assert_eq!(no_bearer.close_code().await, CLOSE_INVALID);
    assert!(closes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn relay_closes_a_client_that_does_not_hello_within_100_ms() {
    let relay = FakeRelay::start(Ending::Serve).await;
    let closes = Arc::new(Mutex::new(Vec::new()));
    let connection =
        raw_connection(&relay.url(), &bearer_header(), &protocols(), closes.clone()).await;

    let error = connection.receive_text().await.unwrap_err();

    assert!(matches!(error, WsError::Closed(_)), "{error:?}");
    assert!(relay.logged("closed: no hello"));
}

#[tokio::test]
async fn close_codes_match_urlsession() {
    for (ending, expected, reported) in [
        (Ending::CloseWith(4401), 4401, true),
        (Ending::CloseWith(1000), 1000, true),
        (Ending::CloseWithoutCode, CLOSE_NO_STATUS, true),
        (Ending::Drop, CLOSE_INVALID, false),
    ] {
        let relay = FakeRelay::start(ending).await;
        let closes = Arc::new(Mutex::new(Vec::new()));
        let connection =
            raw_connection(&relay.url(), &bearer_header(), &protocols(), closes.clone()).await;
        send_hello(&connection).await;

        assert!(connection.receive_text().await.is_err(), "{ending:?}");

        assert_eq!(connection.close_code().await, expected, "{ending:?}");
        if reported {
            eventually("the close callback", || !closes.lock().unwrap().is_empty()).await;
            assert_eq!(*closes.lock().unwrap(), [expected], "{ending:?}");
        } else {
            tokio::time::sleep(Duration::from_millis(20)).await;
            assert!(closes.lock().unwrap().is_empty(), "{ending:?}");
        }
        assert!(relay.logged("hello"), "{ending:?}");
    }
}

#[tokio::test]
async fn inbound_frames_up_to_8_mib_are_accepted() {
    let big = "x".repeat(2 * 1024 * 1024);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let payload = big.clone();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        socket
            .send(Message::Binary(Bytes::from(payload.into_bytes())))
            .await
            .unwrap();
        let _ = socket.next().await;
    });
    let connection = raw_connection(
        &format!("ws://127.0.0.1:{port}/v1/ws"),
        &[],
        &[],
        Arc::default(),
    )
    .await;

    let text = connection.receive_text().await.unwrap().unwrap();

    assert_eq!(text.len(), big.len(), "a 2 MiB frame passes the 8 MiB cap");
}
