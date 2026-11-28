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

## Behavior

- **Endpoint policy**: dial only `localhost`, `127.0.0.1`, `*.ts.net` and `100.64.0.0/10`.
- **Pairing** (`AuthClient`): a stored bearer for the same host is checked with
  `GET /v1/devices/me` (200 keeps it, 401 is `pairing_removed`, 404 keeps it for old relays).
  Otherwise `POST /v1/devices/me/register`. A host change wipes the stored pairing. 403 is a
  terminal denial; 503 carries `Retry-After`, clamped to 1–60 s (5 s when missing or not
  finite). New for Linux: `DELETE /v1/devices/me` on unpair.
- **Credential retry**: only relay-unavailable and transport failures retry, with
  `Retry-After` or a doubling delay capped at 30 s.
- **WebSocket** (`WSClient`): generations guard every callback; sends queue until the
  delegate-open hook finishes, then flush in order; the queue survives reconnects but not a
  public reconnect or close; backoff 1, 2, 4, 8, 16, 30 s resets only after an open; each
  reconnect runs the credential preflight first, and a terminal preflight failure stops the
  loop with 4401 (pairing removed), 4403 (denied) or 4500 (anything else).
- **RPC**: string ids, a 10 s deadline per call, a dropped call frees its slot, late
  responses are ignored, push frames go to one handler.
- **Open sequence**: hello, remote-file init (M6 seam), resubscribe the active surface,
  `workspace.list` plus `surface.list` per workspace, `host.battery`.
- **Stores**: the Swift rules, including the focus gate before every key, newest selection
  wins, frames for a released or rejected surface are dropped, and a checksum mismatch asks
  for `surface.read_text`. The notification inbox keeps 200 records, de-duplicates banners
  by id and only raises banners for needs-input and the user's test.

## Divergences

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

`AuthClientTests`, `RPCClientTests`, `RelayCredentialRetrierTests`, `WSClientTests`,
`WSClientPreflightTests`, `LiveConnectionOpenSequenceTests`, `StoresTests`,
`ChecksumReconcileTests`, `KeychainTests`, plus an in-process fake relay that enforces bearer,
subprotocol, the 100 ms hello and the envelope rules, and an opt-in live smoke
(`examples/smoke.rs`).

## Out of scope

Attachments, terminal artifacts and `RemoteFileFeatureCoordinator` (M6); desktop banners
(M5); every view (M3, M4).
