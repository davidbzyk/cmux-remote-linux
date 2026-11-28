# 0002: `cmux-client`, the relay connection and stores

- **Goal**: let the Linux app pair with the relay, hold a WebSocket session open across drops,
  and keep workspace, surface, host and notification state the egui layer can draw, with a
  `--demo` mode that needs no relay.
- **Swift source** (upstream `87bf21f`, `ios/CmuxRemote/`):
  - `Network/EndpointPolicy.swift`, `AuthClient.swift`, `RelayCredentialRetrier.swift`,
    `WSClient.swift`, `WSClientConnection*.swift`, `URLSessionWebSocket*.swift`,
    `RPCClient.swift`, `LiveRelaySession.swift`
  - `Storage/Keychain.swift`
  - `Stores/WorkspaceStore.swift`, `SurfaceStore.swift`, `HostStatusStore.swift`,
    `NotificationStore.swift`, `RPCDecoding.swift`
  - `OfflineRPCDispatch.swift`, `FakeRPCDispatch.swift`, `Demo/DemoRPCDispatch.swift`,
    `Demo/DemoContent.swift`
  - `CmuxRemoteApp.swift`, `CmuxRemoteApp+ConnectionMessage.swift`, `TestNotificationResult.swift`

## Modules

| Module | Ports |
|---|---|
| `endpoint` | `EndpointPolicy.swift` |
| `http` | the URLSession data tasks `AuthClient` uses (a minimal HTTP/1.1 client) |
| `credentials` | `Keychain.swift` (Secret Service, with a `0600` file fallback) |
| `auth`, `retrier` | `AuthClient.swift`, `RelayCredentialRetrier.swift` |
| `ws` | `WSClient*.swift`, `URLSessionWebSocket*.swift` (tokio-tungstenite) |
| `rpc` | `RPCClient.swift`, the `RPCDispatch` protocol |
| `session` | `LiveRelaySession.swift` |
| `decoding`, `stores` | `RPCDecoding.swift` and the four stores |
| `dispatch`, `demo` | the offline, fake and demo dispatches and the demo content |
| `app`, `config` | the orchestration in `CmuxRemoteApp.swift`, and its `@AppStorage` settings |

## Behavior

- **Endpoint policy**: dial only `localhost`, `127.0.0.1`, `*.ts.net` and `100.64.0.0/10`.
- **Pairing** (`AuthClient`): a stored bearer for the same host is checked with
  `GET /v1/devices/me` (200 keeps it, 401 is `pairing_removed`, 404 keeps it for old relays).
  Otherwise `POST /v1/devices/me/register`. A host change wipes the stored pairing. 403 is a
  terminal denial; 503 carries `Retry-After`, clamped to 1–60 s (5 s when missing or not
  finite). New for Linux: `DELETE /v1/devices/me` on unpair.
- **Credential retry**: only relay-unavailable and transport failures retry, with
  `Retry-After` or a doubling delay capped at 30 s.
- **WebSocket** (`WSClient`): generations guard every callback; sends queue while the socket
  is not open, and the queue flushes in order once the delegate-open hook has finished. Sends
  made during the open hook (the hello, the resubscribe) go out at once, so they can precede
  older queued texts, as in Swift. The queue survives reconnects but not a public reconnect or
  close; backoff 1, 2, 4, 8, 16, 30 s resets only after an open; each reconnect runs the
  credential preflight first, and a terminal preflight failure stops the loop with 4401
  (pairing removed), 4403 (denied) or 4500 (anything else). HTTP requests use URLSession's
  60 s idle timeout; the WebSocket handshake has a 60 s total deadline (a Linux safety guard,
  since URLSession's is idle-based). A drop with no close frame reports close code 0, and a
  close frame without a code reports 1005, as URLSession does.
- **RPC**: string ids, a 10 s deadline per call, a dropped call frees its slot, late
  responses are ignored, push frames go to one handler.
- **Open sequence**: hello, remote-file init (M6 seam; iOS calls `host.capabilities` there,
  the port's `NoRemoteFiles` does not yet), resubscribe the active surface, `workspace.list`
  plus `surface.list` per workspace, `host.battery`.
- **Stores**: the Swift rules, including the focus gate before every key, newest selection
  wins, frames for a released or rejected surface are dropped, and a checksum mismatch asks
  for `surface.read_text`. The notification inbox keeps 200 records, de-duplicates banners
  by id and only raises banners for needs-input and the user's test.
- **App controller** (`app::AppController`): bootstrap once, refusing an empty or
  non-Tailscale host; swap in the stores a session or demo mode builds; map auth failures and
  close codes to the Swift banner texts; reconnect; unpair (wipe, then revoke on the relay,
  reporting every step that failed, in order, and saying when the pairing on this computer
  is already gone; the wipe clears both credential backends; a bootstrap
  queued before it, or a session built while it starts, never re-pairs);
  the test notification with its relay round trip; demo bootstrap with the inbox filled after
  1.5 s. Its methods return at once and run on the tokio runtime handle the app passes in.
- **Settings** (`config`): a TOML file under `$XDG_CONFIG_HOME/cmux-remote/` replaces
  `UserDefaults`. `CMUX_HOST` and `CMUX_PORT` beat saved values, port 0 means 4399.
  `--demo` or the saved demo flag start demo mode. `CMUX_FAKE_RELAY=1` or
  `--cmux-fake-relay` start it too, unless `CMUX_REAL_RELAY=1` or `--cmux-real-relay` opts
  out; that opt-out covers only the fake relay, not `--demo` or the saved flag. A settings
  file that cannot be parsed is reported and kept on the next save as `config.toml.bad`, or
  the first free `config.toml.bad.N` when an earlier bad copy exists.

## Divergences

Every difference from Swift, with its reason, is listed in
[`docs/porting-map.md`](../porting-map.md#divergences-in-cmux-client). The main ones:

- `cmux.reset` resubscribes the active surface (iOS ignores it).
- Liveness: every 30 s the session sends `host.capabilities`; a timed-out probe forces a
  reconnect, because the relay never pings and a half-open TCP connection would otherwise sit
  silent after the laptop sleeps.
- A malformed `screen.*` frame, a diff that fails validation, or a `screen.full` with
  impossible geometry asks for `surface.read_text` instead of being dropped or trapping.
- The surface store keeps raw rows (a `cmux_proto::Screen` plus an epoch), not a parsed
  grid; the view parses rows with `cmux-term`. This keeps `cmux-client` independent of the
  renderer.
- The legacy `file.upload` path in `SurfaceStore` waits for M6 with the other attachments.
- APNs registration and the hardening check are not ported.

## Tests

Ported suites: `AuthClientTests`, `RPCClientTests`, `RelayCredentialRetrierTests`,
`WSClientTests`, `WSClientPreflightTests`, `LiveConnectionOpenSequenceTests`, `StoresTests`,
`ChecksumReconcileTests`, `KeychainTests`, the demo content tests, and the app's
connection-message tests. They run against in-memory fakes of the socket, HTTP and credential
store.

- **Live smoke** (`examples/smoke.rs`): read-only by default; `--write` adds one
  `notification.create`. Built and run once against a real relay on 2026-11-28: health
  answered 200, and registration was refused with 403 because that relay's policy does not
  admit this machine's Tailscale login (an independent `curl` got the same 403). The client
  reported the denial correctly; the WebSocket, RPC and checksum steps are not verified live
  yet.
- **In-process fake relay** (`src/fake_relay_tests.rs`): a tokio listener with a tungstenite
  accept that enforces the bearer, the `cmuxremote.v1` subprotocol, the hello within 100 ms
  and the request envelope. A `LiveRelaySession` on the production socket pairs, sends the
  hello, runs the open sequence and streams a screen whose checksum matches; the socket
  reports close codes 4401, 1000, 1005 (no code) and 0 (no close frame) as URLSession does;
  a 2 MiB frame passes the 8 MiB cap.

## Out of scope

Attachments, terminal artifacts and `RemoteFileFeatureCoordinator` (M6); desktop banners
(M5); every view (M3, M4).
