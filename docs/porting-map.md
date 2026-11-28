# Porting map

This app is a port of the iOS app in [cmux Remote](https://github.com/NewTurn2017/cmux-remote).
The port source is pinned to commit `87bf21f` (version 1.1.4) of the maintainer's fork, which is
also the relay version this client is tested against. Behavior comes from that Swift source. If
the Swift code and this table disagree, the Swift code wins, and the table gets fixed.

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
   `DiffApplyError` without touching the screen, and it caps growth at `diff::MAX_ROWS` (10,000).
   The client answers an error by asking the relay for a fresh `screen.full`.
2. **camelCase key aliases are dropped for remote-file types.** Swift decodes results with
   `convertFromSnakeCase`, which also happens to accept camelCase keys. The relay only emits
   snake_case, so the port accepts snake_case only. `NotificationRecord` keeps both spellings,
   because event payloads come from cmux hooks with mixed conventions.
3. **`sha256` must be ASCII hex.** Swift's `Character.isHexDigit` also accepts fullwidth digits.
   The relay validates begin requests itself, so this stricter check only affects the client.
4. **The synthetic needs-input id is local only.** It uses Rust's `char::is_alphanumeric` and
   truncates by characters. Swift uses `CharacterSet.alphanumerics`, which includes combining
   marks, and truncates by grapheme clusters. The two can differ for text with combining marks.
   The id only de-duplicates inside one client's inbox, so the clients never compare them.
5. **Out-of-range `ts` values saturate.** Swift's `Int64(Double)` traps on a float outside the
   `i64` range. The port saturates.
6. **`requiresFullReset` is not ported.** Only the relay decides when to send `screen.full`.
   The client treats every `screen.full` as a reset.
7. **The `RenderGridANSITests` hash (`dd1f8d3b36031621`) is not reproduced.** That test runs the
   relay's render-grid-to-ANSI conversion (`CMUXClient`, relay side), which this client never
   performs. The checksum algorithm is instead pinned by vectors computed independently with
   Python's `hashlib`.
8. **The `docs/specs/cmux-payload-samples/` fixtures were not copied.** They contain the upstream
   author's local paths. Sanitized copies arrive with M2, which is the first milestone to parse
   those payloads.

## iOS app → Linux crates

| Swift (`ios/CmuxRemote/`) | Rust | Status |
|---|---|---|
| `Terminal/ANSIParser.swift`, `CellGrid.swift`, `TerminalCellWidth.swift`, `TerminalColumnSpan.swift`, `TerminalGrid*.swift` | `crates/cmux-term` | planned (M1) |
| `Terminal/TerminalSelection*.swift`, `TerminalTextRange.swift` | `crates/cmux-term` (selection snapshot, copy text) | planned (M1) |
| `Network/EndpointPolicy.swift` | `crates/cmux-client` | planned (M2) |
| `Network/AuthClient.swift`, `RelayCredentialRetrier.swift` | `crates/cmux-client` | planned (M2) |
| `Network/WSClient*.swift`, `URLSessionWebSocket*.swift`, `LiveRelaySession.swift`, `RPCClient.swift` | `crates/cmux-client` (tokio-tungstenite) | planned (M2) |
| `Storage/Keychain.swift` | `crates/cmux-client` (Secret Service through `keyring`, `0600` file fallback) | planned (M2) |
| `Stores/WorkspaceStore.swift`, `SurfaceStore.swift`, `HostStatusStore.swift`, `RPCDecoding.swift` | `crates/cmux-client` | planned (M2) |
| `CmuxRemoteApp.swift`, `ContentView.swift`, `UI/CmuxTheme.swift`, `UI/SplashView.swift` | `crates/cmux-remote` | planned (M3) |
| `Settings/SettingsView.swift`, `Workspace/WorkspaceListView.swift`, `Workspace/WorkspaceDrawer.swift` | `crates/cmux-remote` | planned (M3) |
| `Demo/DemoContent.swift`, `Demo/DemoRPCDispatch.swift`, `OfflineRPCDispatch.swift`, `FakeRPCDispatch.swift` | `crates/cmux-remote` (`--demo`) | planned (M3) |
| `Workspace/WorkspaceView.swift`, `Terminal/TerminalView.swift`, `Keyboard/CommandComposer.swift` | `crates/cmux-remote` | planned (M4) |
| `Stores/NotificationStore.swift`, `Notifications/NotificationCenterView.swift`, `Notifications/LocalNotificationPresenter.swift` | `crates/cmux-client` + `crates/cmux-remote` (D-Bus via `notify-rust`) | planned (M5) |
| `Stores/Attachment*.swift`, `Workspace/Attachment*.swift`, `Workspace/ShellPathQuoter.swift`, `Stores/RemoteFileFeatureCoordinator.swift` | `crates/cmux-client` + `crates/cmux-remote` | planned (M6) |
| `Stores/TerminalArtifact*.swift`, `Terminal/TerminalArtifact*.swift` | `crates/cmux-client` + `crates/cmux-remote` | planned (M6) |
| `Notifications/RemoteNotificationRegistrar.swift` | not ported | APNs is iOS only |
| `Security/HardeningCheck.swift` | not ported | iOS jailbreak and debugger checks |
| `Terminal/SystemTerminalSelectionFeedback.swift` | not ported | haptics |
| `Workspace/PhotoAttachButton.swift`, `AttachmentPhotoStaging.swift`, `FoundationAttachmentPhotoStager.swift` | replaced | desktop uses the file picker, drag and drop, and clipboard images |

## Relay side

Nothing on the Mac changes. The Linux client registers as one more device on the existing relay
(`Sources/RelayServer`, `Sources/RelayCore`), on the same port. `docs/protocol.md` describes the
contract this client relies on.
