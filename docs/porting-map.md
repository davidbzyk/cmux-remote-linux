# Porting map

This app is a port of the iOS app in [cmux Remote](https://github.com/NewTurn2017/cmux-remote).
The port source is pinned to upstream commit [`87bf21f`](https://github.com/NewTurn2017/cmux-remote/tree/87bf21f) (version 1.1.4), which is also
the relay version this client targets. Relay 2.0.0 is not verified. Behavior comes from that
Swift source. If the Swift code and this table disagree, the Swift code wins, and the table gets
fixed.

Each row maps Swift files to the Rust module that ports them. "Divergences" lists every place
the port behaves differently on purpose.

## Status key

- **done**: ported, with the Swift tests ported too
- **planned (Mn)**: scheduled for milestone *n* (see the roadmap in `README.md`)
- **not ported**: deliberately left out, with the reason

## SharedKit → `crates/cmux-proto` (done)

| Swift (`Sources/SharedKit/`) | Rust | Tests ported from |
|---|---|---|
| `JSONRPC.swift` | `rpc.rs` (`RpcRequest`, `RpcResponse`, `RpcError`); `JSONValue` → `serde_json::Value` | `JSONRPCTests` |
| `JSONCoders.swift` | serde attributes on each type (`rename_all`, explicit `rename`) | `JSONCodersTests` (covered by exact-key tests) |
| `Models.swift` | `models.rs` | `ModelsTests` |
| `Screen.swift` | `screen.rs` | `WireProtocolTests` |
| `ScreenHasher.swift` | `hasher.rs` | `ScreenHasherTests`, plus Python-computed vectors |
| `DiffOp.swift` | `diff.rs` | `DiffOpTests`, `DiffEngineTests/Fixtures/01-07` |
| `KeyEncoder.swift` | `keys.rs` | `KeyEncoderTests` |
| `WireProtocol.swift` | `wire.rs` | `WireProtocolTests` |
| `InboxNotification.swift` | `inbox.rs` | `InboxNotificationTests` |
| `WorkspaceNotificationTally.swift` | `tally.rs` | `WorkspaceNotificationTallyTests` |
| `RemoteCapabilities.swift` | `remote.rs`, `error.rs`, `rpc.rs` (`with_payload`, `decode_result`) | `RemoteFileProtocolTests` |
| `ChunkUpload*.swift` | `upload.rs` | `RemoteFileProtocolTests` |
| `TerminalArtifact*.swift` | `artifact.rs` | `RemoteFileProtocolTests` |
| `ScreenSnapshotMetadata.swift` | not ported | relay-internal; never crosses the wire |

### Divergences in `cmux-proto`

1. **Diff ops are validated before they are applied.** Swift traps on a negative row index and
   grows a screen without limit on a huge one. `diff::apply` checks every op first and returns
   `DiffApplyError` without touching the screen. It caps growth at `diff::MAX_ROWS` (10,000)
   while always allowing edits to rows that exist. After the first `clear` in a batch, later
   clears only blank the rows written since, so a frame of many clears costs linear time. The
   client answers an error by asking the relay for a fresh `screen.full`.
2. **camelCase key aliases are dropped for remote-file types.** Swift decodes results with
   `convertFromSnakeCase`, which also happens to accept camelCase keys. The relay only emits
   snake_case, so the port accepts snake_case only. `NotificationRecord` keeps both spellings,
   because event payloads come from cmux hooks with mixed conventions.
3. **`sha256` must be ASCII hex.** Swift's `Character.isHexDigit` also accepts fullwidth digits.
   The relay validates begin requests itself, so this stricter check only affects the client.
4. **The synthetic needs-input id is local only, and carries a hash.** Swift cuts the slug at 96
   characters. With cmux's 36-character workspace and surface UUIDs, that cut lands before the
   prompt text, so two different approval prompts on one surface get the same id and the second
   raises no banner. The port keeps the 96-character slug and appends the 16-hex `row_hash` of
   the full input. It also uses Rust's `char::is_alphanumeric` and truncates by characters, where
   Swift uses `CharacterSet.alphanumerics` and grapheme clusters. The id only de-duplicates
   inside one client's inbox, so clients never compare them.
5. **An out-of-range `ts` falls back to the current time.** Swift's `Int64(Double)` traps on a
   float outside the `i64` range. The port treats it like an unparseable string.
6. **`requiresFullReset` is not ported.** Only the relay decides when to send `screen.full`.
   The client treats every `screen.full` as a reset.
7. **The `RenderGridANSITests` hash (`dd1f8d3b36031621`) is not reproduced.** That test runs the
   relay's render-grid-to-ANSI conversion (`CMUXClient`, relay side), which this client never
   performs. The checksum algorithm is instead pinned by vectors computed independently with
   Python's `hashlib`.
8. **The `docs/specs/cmux-payload-samples/` fixtures were not copied.** They contain
   machine-specific file paths. M2 did not port them either: its payload tests use small
   hand-written samples. Sanitized copies are still to come.
9. **`ok: false` without an error object is a failure.** Swift's `decodeResult` ignores `ok` and
   decodes the result anyway. `RpcResponse::decode_result` returns `ProtoError::NotOk`, so it
   agrees with `is_ok()`.
10. **`screen.full` geometry is checked.** `ScreenFull::into_screen` rejects a negative `cols`, a
    `rowsCount` outside `0..=MAX_ROWS`, and more than `MAX_ROWS` rows. Swift builds the screen
    without these checks. A `rowsCount` that differs
    from the rows sent is left to the M2 surface store, which pads the grid as iOS does.
11. **Plain serde integer fields reject integral floats.** Swift's `Int` decoding accepts `5.0`.
    The validated remote-file types accept it too (`validate::as_int`), but plain types such as
    `DiffOp`, `Screen`, and most results reject it. The relay only sends integers there.
12. **`Workspace` does not implement `WireDecode`.** iOS never decodes `Workspace` from the wire;
    it reads workspace lists through a lenient payload (title, then name, then id) that the M2
    store ports.

### Review follow-ups, scheduled

The baseline review found these gaps. They are not bugs in code that runs today, and each is
scheduled for the milestone that first needs it.

| Milestone | Follow-up |
|---|---|
| M1 | Cap columns and cursor values before the grid allocates from them. |
| M2 | One entry point for inbound messages that tells unknown frame types apart from malformed `screen.*` frames (which must trigger `surface.read_text`), and keeps the `surface_id`. **Done** in `fae815d` (`inbound::decode`); the session resyncs on `MalformedScreen`. |
| M2 | Decode the response `id` even when the error object is malformed, so the request is not left to time out. **Done** in `fae815d` (`Inbound::MalformedResponse`); `RpcClient` fails that call at once. |
| M2 | Tie each request type to its method and result type, and export the decode helpers for `cmux-client` payloads. **Done** in `fae815d` (`RemoteCall`, public `lenient` readers). |
| M2 | Hand-written `Debug` for row-bearing types (`Screen`, `ScreenFull`, `ScreenDiff`, `DiffOp`, `RpcRequest`) before any logging lands. **Done** in `fae815d` (`redact.rs`, which also covers `RpcResponse`). |
| M4 | Reject key names that encode ambiguously (`ctrl++`, `ctrl+`), and settle how cmux names the plus key. |
| M5 | Make `inbox::record_from_event` report why it fell back from the full-record decode. |
| M6 | Store decoded bytes instead of base64 text in the upload and artifact types, add fallible constructors for requests the client builds, and port the iOS chunk and fetch continuity checks. |
| later | The socket's inbound channel (`ws`, reader task to receive loop) is unbounded, as Swift's `AsyncStream` is. Each message is capped at 8 MiB, but a flood is not. Bound it, or apply backpressure on the reader, if a relay ever sends faster than the stores drain. |

## iOS app → Linux crates

| Swift (`ios/CmuxRemote/`) | Rust | Status |
|---|---|---|
| `Terminal/ANSIParser.swift`, `CellGrid.swift`, `TerminalCellWidth.swift`, `TerminalColumnSpan.swift`, `TerminalGrid*.swift` | `crates/cmux-term` | planned (M1) |
| `Terminal/TerminalSelection*.swift`, `TerminalTextRange.swift` | `crates/cmux-term` (selection snapshot, copy text) | planned (M1) |
| `Network/EndpointPolicy.swift` | `crates/cmux-client` (`endpoint`) | done (M2) |
| `Network/AuthClient.swift`, `RelayCredentialRetrier.swift` | `crates/cmux-client` (`auth`, `retrier`, `http`) | done (M2) |
| `Network/WSClient*.swift`, `URLSessionWebSocket*.swift`, `LiveRelaySession.swift`, `RPCClient.swift` | `crates/cmux-client` (`ws` on tokio-tungstenite, `session`, `rpc`) | done (M2) |
| `Storage/Keychain.swift` | `crates/cmux-client` (`credentials`: Secret Service through the `secret-service` crate, `0600` file fallback) | done (M2) |
| `Stores/WorkspaceStore.swift`, `SurfaceStore.swift`, `HostStatusStore.swift`, `RPCDecoding.swift` | `crates/cmux-client` (`stores`, `decoding`) | done (M2) |
| `CmuxRemoteApp.swift` (orchestration), `CmuxRemoteApp+ConnectionMessage.swift`, `TestNotificationResult.swift` | `crates/cmux-client` (`app`, `config`) | done (M2) |
| `Demo/DemoContent.swift`, `Demo/DemoRPCDispatch.swift`, `OfflineRPCDispatch.swift`, `FakeRPCDispatch.swift` | `crates/cmux-client` (`demo`, `dispatch`); `--demo` is parsed in `config` | done (M2) |
| `Stores/NotificationStore.swift` | `crates/cmux-client` (`stores::notification`, logic only) | done (M2) |
| `CmuxRemoteApp.swift` (scene and views), `ContentView.swift`, `UI/CmuxTheme.swift`, `UI/SplashView.swift` | `crates/cmux-remote` | planned (M3) |
| `Settings/SettingsView.swift`, `Workspace/WorkspaceListView.swift`, `Workspace/WorkspaceDrawer.swift` | `crates/cmux-remote` | planned (M3) |
| `Workspace/WorkspaceView.swift`, `Terminal/TerminalView.swift`, `Keyboard/CommandComposer.swift` | `crates/cmux-remote` | planned (M4) |
| `Notifications/NotificationCenterView.swift`, `Notifications/LocalNotificationPresenter.swift` | `crates/cmux-remote` (D-Bus via `notify-rust`) | planned (M5) |
| `Stores/Attachment*.swift`, `Workspace/Attachment*.swift`, `Workspace/ShellPathQuoter.swift`, `Stores/RemoteFileFeatureCoordinator.swift` | `crates/cmux-client` + `crates/cmux-remote` | planned (M6) |
| `Stores/TerminalArtifact*.swift`, `Terminal/TerminalArtifact*.swift` | `crates/cmux-client` + `crates/cmux-remote` | planned (M6) |
| `Notifications/RemoteNotificationRegistrar.swift` | not ported | APNs is iOS only |
| `Security/HardeningCheck.swift` | not ported | iOS jailbreak and debugger checks |
| `Terminal/SystemTerminalSelectionFeedback.swift` | not ported | haptics |
| `Workspace/PhotoAttachButton.swift`, `AttachmentPhotoStaging.swift`, `FoundationAttachmentPhotoStager.swift` | replaced | desktop uses the file picker, drag and drop, and clipboard images |

### Divergences in `cmux-client`

Every place the M2 port behaves differently from the Swift source, with its reason. The
reasons are: **Linux addition** (new behavior, or a better choice for a desktop client, with the
core algorithm unchanged), **safety guard** (bounded input stays bounded, nothing panics),
**platform substitution** (an iOS facility replaced by its Linux counterpart). Fixes for bugs in
the Swift source are listed in [Swift bugs fixed in the port](#swift-bugs-fixed-in-the-port),
with the Swift line and the test; a row here that touches one says so. Everything not listed
maps 1:1: the open sequence (except that its remote-files step does not call
`host.capabilities` until M6, row 44), the
backoff schedule (1, 2, 4, 8, 16, 30 s), the 10 s RPC deadline, the preflight and close-code
mapping, the focus gate, newest selection wins, the 200-record inbox, the needs-input rules,
lenient payload decoding and checksum reconcile.

| # | Difference | Reason | Where |
|---|---|---|---|
| 1 | Inbound messages up to 8 MiB (`cmux_proto::MAX_INBOUND_MESSAGE_BYTES`) are accepted. URLSession's WebSocket default is 1 MB, which a large legal response can exceed. | Linux addition | `ws` |
| 2 | Unpair also sends `DELETE /v1/devices/me` with the bearer read before the local wipe, so the relay forgets the device too. The result names the step that failed (read, wipe or revoke, `app::UnpairError`) and every failure is logged; the stores reset whatever fails. iOS only wipes the Keychain, and ignores a failed wipe (`try?`). | Linux addition | `auth::unregister`, `app::AppController::disconnect` |
| 3 | A `cmux.reset` event resubscribes the active surface. iOS ignores it and keeps a stale screen until the next selection. | Linux addition | `session` |
| 4 | A response whose error object is malformed fails its call at once with the id kept, instead of waiting out the 10 s deadline. | Linux addition | `rpc`, `cmux_proto::inbound` |
| 5 | A malformed `screen.*` frame for the active surface asks for `surface.read_text`. iOS drops the frame. | Linux addition | `session`, `stores::surface` |
| 6 | Liveness probe: every 30 s an open session calls `host.capabilities` (skipped while the socket is closed); a timeout while the socket is still open forces a reconnect (`WsClient::force_reconnect`, close code 1006). The relay never pings, and a laptop that sleeps leaves a half-open TCP connection that URLSession would notice on iOS but tungstenite does not. | Linux addition | `session::LIVENESS_INTERVAL`, `ws::WsClient::is_open` |
| 7 | The surface store keeps raw rows (`cmux_proto::Screen` plus an epoch) instead of a `CellGrid`; the view parses rows with `cmux-term`. Same frames accepted and rejected, same checksum. | Linux addition | `stores::surface` |
| 8 | The test notification body says "desktop notification" and the round-trip body says "relay → cmux → events.stream → Linux" where Swift says iOS. | Linux addition | `app::AppController::trigger_test_notification` |
| 9 | A failed `workspace.list` shows the Rust error's `Display` text where Swift shows `String(describing: error)`. | Platform substitution | `stores::workspace` |
| 10 | Inside one `workspace.list` refresh the port applies the list and the selection fix in one update, then publishes alerts; Swift sets the list, publishes alerts, then fixes the selection. Neither awaits in between, so no observer can see the difference. | Platform substitution | `stores::workspace` |
| 11 | The fake-relay switch (`CMUX_FAKE_RELAY=1`, `--cmux-fake-relay`) works in every build, not only DEBUG, and `--demo` is added. Both start demo mode, which is read-only and never dials out. `CMUX_REAL_RELAY=1` (or `--cmux-real-relay`) turns off only the fake-relay switch; `--demo` and the saved demo flag still start demo mode. | Linux addition | `config::AppOptions::resolve` |
| 12 | Settings live in `$XDG_CONFIG_HOME/cmux-remote/config.toml` instead of `UserDefaults`, with the same keys and precedence (environment beats saved values, port 0 means 4399). | Platform substitution | `config` |
| 13 | `AppController::set_options` and `set_local_notifications_enabled` replace SwiftUI's `@AppStorage` bindings. | Platform substitution | `app` |
| 14 | A diff that writes a row at or past `diff::MAX_ROWS` resyncs. Swift grows the grid to any index the relay names. | Safety guard | `stores::surface` |
| 15 | A `screen.full` with negative `cols`, a `rowsCount` outside `0..=MAX_ROWS`, or too many rows resyncs instead of building the grid. | Safety guard (and Swift bug fixed, see below) | `stores::surface` |
| 16 | HTTP response bodies are capped at 1 MiB, and chunked (any non-identity) transfer encoding is refused. The pairing routes answer with small, `Content-Length` bodies. These refusals, and a request head refused by row 17, are terminal `AuthError::InvalidRelayResponse` errors that name the cause, because a retry gets the same answer; timeouts, connection errors and malformed responses stay retryable, as `URLError` is in Swift. | Safety guard | `http`, `auth` |
| 17 | HTTP request heads refuse control bytes and spaces in the host, path and bearer, so no value can inject a header line. | Safety guard | `http` |
| 18 | Every Secret Service call times out after 10 s, so a locked or hung keyring cannot hang the app. If no provider answers the first connection, the file store is used for the rest of the run; the reason is logged and kept for Settings (`AutoStore::status`, `AppController::credential_status`). When the keyring answers but holds no pairing while the `0600` file does (left by an earlier fallback), the pairing moves into the keyring and the file copy is deleted. Once the bearer is in the keyring, the keyring stays the source; a file copy that then cannot be deleted becomes `CredentialStatus::warning` instead of a fallback. Reads and writes use the chosen backend, but `delete` and `wipe` reach both, so an unpair also clears a pairing an earlier run left in the other one; the error names each backend that failed, and a session with no Secret Service at all has no keyring to fail. A wipe also removes a credential file that no longer parses. | Safety guard | `credentials`, `app` |
| 19 | `CMUX_PORT` must be a valid port above 0; anything else falls back to the saved port. | Safety guard | `config` |
| 20 | `LiveRelaySession::open` re-checks its generation under the lock before publishing the RPC client, because tokio may run `close` on another thread. | Safety guard | `session` |
| 21 | `close` empties the session's store slot, and socket callbacks hold `Weak` references, so a closed session frees its stores. Swift relies on ARC with `[weak self]`. | Safety guard | `session` |
| 22 | Credentials are kept in Secret Service (the `secret-service` crate) under the service `cmux-remote`, falling back to a `0600` file in `$XDG_STATE_HOME/cmux-remote/` when no keyring answers. iOS uses the Keychain. | Platform substitution | `credentials` |
| 23 | tokio-tungstenite and a minimal HTTP/1.1 client replace URLSession. HTTP requests use URLSession's 60 s idle timeout; the WebSocket handshake has a 60 s total deadline instead (row 38). The close codes 0 (no close frame) and 1005 (close frame without a code) copy URLSession's behavior. | Platform substitution | `ws`, `http` |
| 24 | `appVersion` in the hello comes from the crate version instead of the bundle version. | Platform substitution | `session::SessionConfig` |
| 25 | When two keys convert to the same name (for example `updated_at` and `updatedAt`), a key already in Swift form wins, and between two renamed keys the one that sorts first wins. The payload's own order is not available, because `serde_json` is built without `preserve_order`. Swift's `convertFromSnakeCase` leaves the winner unspecified. | Platform substitution | `decoding::swift_keys` |
| 26 | The demo `on_subscribe` hook is synchronous; Swift awaits an async hook. Either way the demo screen is in the store before the subscribe call returns. | Platform substitution | `demo::DemoRpcDispatch` |
| 27 | Demo screens are scrubbed: user names and hosts read `you@my-mac`, addresses read `100.x.y.z`. | Platform substitution (no personal data in the repo) | `demo::screens` |
| 28 | The demo's column count is a local port of `ANSIParser` plus `TerminalCellWidth`, because `cmux-client` does not depend on `cmux-term`. | Platform substitution | `demo::terminal_columns` |
| 29 | `connect` drops the `localNotificationsEnabled` parameter, which only fed APNs registration. | Platform substitution | `session` |
| 30 | The APNs registrar, the hardening check, the splash screen and localization are not ported. | Platform substitution | — |
| 31 | The demo file-feature fixtures and `file.upload` wait for M6 with the other remote-file features; `RemoteFilesHook` is the seam. | Platform substitution (scheduled) | `session::RemoteFilesHook` |
| 32 | At most 256 texts wait in the send queue (`ws::MAX_QUEUED_SENDS`); a send past that is dropped and logged, and so is a text whose flush write failed after the queue refilled to the cap. Swift's queue is unbounded. Queued requests are also withdrawn when their call ends (see the stale-send fix below). | Safety guard | `ws` |
| 33 | After `RpcClient::close`, a call fails at once with `Closed` instead of being queued and waiting out the 10 s deadline. | Linux addition | `rpc` |
| 34 | `cancel` is never held up by a send stuck on a full socket: taking the writer and writing both race the cancel token. URLSession's `cancel` does not wait for sends; tokio-tungstenite's sink would. | Platform substitution | `ws::TungsteniteConnection` |
| 35 | The socket keeps the reason it last closed (`WsClient::last_close_reason`) for the UI. A frame over the inbound cap reads "message too large", and an error after the handshake reads as a stream error, never "handshake failed". | Linux addition | `ws` |
| 36 | On `cancel` the client writes a `1001` close frame and waits at most 1 s for the write before it drops the socket. URLSession's `cancel(with: .goingAway, reason:)` returns at once and closes in the background. | Platform substitution | `ws::CLOSE_FRAME_WAIT` |
| 37 | The bearer is a `BearerToken`: redacted `Debug`, no `Display`, and one accessor that builds the `Authorization` header. Swift keeps a plain `String`. | Safety guard | `auth::BearerToken`, `http` |
| 38 | The WebSocket handshake has a 60 s total deadline. URLSession's 60 s `timeoutIntervalForRequest` is an idle timeout, so a relay that trickles the handshake would hold it longer. | Safety guard | `ws::HANDSHAKE_TIMEOUT` |
| 39 | A settings file that exists but cannot be read or parsed is an error the UI can show (`config::ConfigError`), and the defaults are used. The next save first moves the file to the first free name of `config.toml.bad`, `config.toml.bad.1`, `config.toml.bad.2`…, so an earlier bad copy is kept too, instead of overwriting it. A missing file still gives the defaults, as a fresh `UserDefaults` does. | Linux addition | `config::AppConfig::load`, `save` |
| 40 | A credential store failure gets its own banner, naming the keyring or file problem. Swift maps it to "The relay returned an invalid response.", since the iOS Keychain rarely fails. | Linux addition | `app::connection_message` |
| 41 | Every unpair and reconnect starts a new controller generation. A bootstrap queued earlier does nothing, the old session stops preparing credentials at once (a registration in flight is dropped, never stored), and a later bootstrap waits until any running unpair wipe has finished. The bootstrap checks the generation again in the critical section that installs its new session, and a session whose preparation was cancelled ignores a later `connect`, so an unpair while a session is being built, or between its install and its `connect`, is not undone either. Swift's wipe is synchronous on the main actor, so it needs none of this; the generation check also fixes a Swift race (see below). | Linux addition (and Swift bug fixed) | `app`, `session::LiveRelaySession::cancel_preparation`, `session::LiveRelaySession::connect`, `retrier` |
| 42 | `on_stores_ready` installs a session's stores only while that session is still the active one, as `on_failure` already checks. Swift needs no check: the main actor runs it right after the session's own generation check. | Safety guard | `app` |
| 43 | `cmux-client` logs through the `log` facade: error kinds only (an `RpcCallError::kind`, an I/O error kind, a credential or close reason), never the bearer, typed text or rows. Swift uses `os_log`. | Platform substitution | `ws`, `credentials`, `app`, `stores::surface`, `config` |
| 44 | The open sequence's remote-files step does not call `host.capabilities` yet. iOS calls it there on every open (`LiveRelaySession.swift:172` and `:198` run `initializeRemoteFiles`; `RemoteFileFeatureCoordinator.swift:43-54` makes the call). Here that step runs `RemoteFilesHook`, which is `NoRemoteFiles` until M6, because nothing reads the capabilities before attachments and artifacts land. The order of the other steps is unchanged. | Platform substitution (scheduled) | `session::RemoteFilesHook` |
| 45 | `HttpResponse` has a hand-written `Debug` that gives the body's length only, because the registration response body carries the bearer. | Safety guard | `http` |

### Swift bugs fixed in the port

| Swift (`ios/CmuxRemote/`) | Bug | Fix and test |
|---|---|---|
| `Stores/RPCDecoding.swift:61` | The needs-input alert reads `ts`, then `updated_at`. The payload is decoded with `SharedKitJSON.snakeCaseDecoder` (line 25), which turns `updated_at` into `updatedAt`, so that lookup never matches and the alert falls back to the current time. Found by reading; not reproduced on a device. | The port reads `updatedAt`. Test: `decoding::tests::needs_input_alert_reads_updated_at`. |
| `Stores/NotificationStore.swift:25-31` | Evicting past 200 records removes each evicted id from `seenIds` and `readIds`, even when a newer record with the same id is still in the list. That newer copy then shows unread, and the next duplicate raises a second banner. | The port forgets an id only when no kept record carries it. Test: `stores::tests::evicting_an_old_duplicate_keeps_the_newer_copy_read_and_seen`. |
| `Stores/SurfaceStore.swift:298` | `requestFull` builds the screen at `rev + 1`, which traps when `rev` is `Int.max`. | Saturating add. Test: `stores::tests::read_text_at_max_rev_does_not_overflow`. |
| `Stores/SurfaceStore.swift:128` (with `Terminal/CellGrid.swift:16`) | A `screen.full` with a negative `rowsCount` builds `CellGrid(cols:rows:)` with a negative count, and `Array(repeating:count:)` traps. | The frame is rejected and the store asks for `surface.read_text`. Test: `stores::tests::full_frame_with_negative_row_count_resyncs_instead_of_trapping`. |
| `Network/WSClient.swift:79` with `Network/RPCClient.swift:41-45` | A send made while the socket is down is queued. The call's 10 s timeout only fails the call, and the text stays queued, so after the reconnect the Mac runs a command whose caller already gave up (a retry runs it twice). | Each queued request carries its RPC id and is withdrawn when its call times out, is dropped or fails. A request the flush is already writing when its call ends can still reach the relay; if that write fails, it is dropped instead of queued again. Tests: `ws::tests::a_timed_out_request_is_withdrawn_and_never_sent_after_the_reconnect`, `ws::tests::a_cancelled_or_failed_request_is_withdrawn_from_the_queue`, `ws::tests::a_request_that_times_out_mid_write_is_not_sent_again_after_the_reconnect`. |
| `Network/EndpointPolicy.swift:22` | `Int($0)` accepts leading zeros and a sign, so `100.064.0.1` and `+100.64.0.1` pass the `100.64.0.0/10` check. glibc's resolver reads `064` as octal, so on Linux the first dials `100.52.0.1`, outside the tailnet (verified with `getent ahostsv4`; Apple's resolver not checked). The second is not an address at all and would go to DNS. | Octets are parsed strictly with `Ipv4Addr::from_str`. Test: `endpoint::tests::rejects_leading_zeros_and_signs_that_resolvers_read_as_another_address`. |
| `CmuxRemoteApp.swift:284-296` with `:300-312` | `reconnect` starts a task that awaits `session.close()` and then calls `bootstrapOnce`. An unpair in between wipes the Keychain and clears `bootstrapped`, so the task bootstraps and registers a new pairing, undoing the unpair. | `reconnect` passes its generation to the bootstrap, and an unpair starts a new one (row 41). Test: `app::tests::an_unpair_right_after_a_reconnect_is_not_undone`. |

## Relay side

Nothing on the Mac changes. The Linux client registers as one more device on the existing relay
(`Sources/RelayServer`, `Sources/RelayCore`), on the same port. `docs/protocol.md` describes the
contract this client relies on.
