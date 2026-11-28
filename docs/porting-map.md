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
   machine-specific file paths. Sanitized copies arrive with M2, which is the first milestone to
   parse those payloads.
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
| M1 | Cap columns and cursor values before the grid allocates from them. Done: see "Divergences in `cmux-term`", item 1. |
| M2 | One entry point for inbound messages that tells unknown frame types apart from malformed `screen.*` frames (which must trigger `surface.read_text`), and keeps the `surface_id`. |
| M2 | Decode the response `id` even when the error object is malformed, so the request is not left to time out. |
| M2 | Tie each request type to its method and result type, and export the decode helpers for `cmux-client` payloads. |
| M2 | Hand-written `Debug` for row-bearing types (`Screen`, `ScreenFull`, `ScreenDiff`, `DiffOp`, `RpcRequest`) before any logging lands. |
| M4 | Reject key names that encode ambiguously (`ctrl++`, `ctrl+`), and settle how cmux names the plus key. |
| M5 | Make `inbox::record_from_event` report why it fell back from the full-record decode. |
| M6 | Store decoded bytes instead of base64 text in the upload and artifact types, add fallible constructors for requests the client builds, and port the iOS chunk and fetch continuity checks. |

## iOS app → Linux crates

| Swift (`ios/CmuxRemote/`) | Rust | Status |
|---|---|---|
| `Terminal/ANSIParser.swift`, `CellGrid.swift`, `TerminalCellWidth.swift`, `TerminalColumnSpan.swift`, `TerminalGrid*.swift`, and the grid rules from `Stores/SurfaceStore.swift` | `crates/cmux-term` (`parser`, `render`, `width`, `grid`, `epoch`, `geometry`) | done; tests from `ANSIParserTests`, `CellGridTests`, `TerminalCellWidthTests`, `TerminalGridLayoutTests` |
| `Terminal/TerminalSelection*.swift`, `TerminalTextRange.swift` | `crates/cmux-term` (`selection`, `reducer`, `controller`, `geometry`) | done; tests from `TerminalSelectionTests`, `TerminalSelectionGeometryTests`, `TerminalSelectionReducerTests`, and the logic parts of `TerminalViewTests` |
| `Terminal/TerminalFontMetrics.swift` (cell and line arithmetic), and from `Terminal/TerminalView.swift`: `TerminalGlyph`, the color mapping and 256-color palette, `TerminalLayoutPolicy`, the cursor bounds, the font-size range, and the content-size arithmetic | `crates/cmux-term` (`policy`, `glyph`, `color`) | done; the drawing and gestures stay with the view (M4) |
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

### Divergences in `cmux-term`

1. **Sizes are capped before anything allocates.** Columns cap at `MAX_COLUMNS` (2,048) and rows
   at `cmux_proto::diff::MAX_ROWS` (10,000); a negative size becomes 0, where Swift traps. A row
   parses at most `MAX_ROW_SCALARS` (8,192) printable scalars. The rest are dropped from the
   render row but kept in the raw row, so the checksum still matches the relay. Content-size
   arithmetic saturates and caps at `MAX_COLUMNS`, so a hostile cursor cannot size the canvas.
   The cursor itself is stored as sent, because the checksum hashes it.
2. **A diff batch is checked before it touches the grid.** `SurfaceStore` applies ops one at a
   time: it skips a negative row and grows the grid for any large one. `CellGrid::apply_diff`
   uses the rules of `cmux_proto::diff::apply`. A negative row, or a row past `MAX_ROWS` that
   would grow the grid, rejects the whole batch and leaves the grid untouched. The caller asks
   the relay for a fresh `screen.full`.
3. **Parsed cells are not stored.** iOS keeps the cells, the raw row, and the render row for
   every row. The port keeps the raw and render rows, and `CellGrid::cells` re-parses on demand.
4. **Geometry uses `f32`**, egui's float type, where Swift uses `CGFloat` (`f64`).
5. **The grid epoch id is a process-wide counter**, where Swift uses a `UUID`. Only equality
   matters.
6. **The selected character count counts Unicode scalars**, where Swift counts grapheme
   clusters. It only feeds an accessibility summary.
7. **No clipboard or haptics seams.** `SelectionController::copy_selection` returns the text for
   the app to put on the clipboard. The moments iOS marks with a haptic come back as
   `SelectionFeedback`, and the accessibility copy action returns `AccessibilityOutcome::Copied`
   with the text.
8. **Run text keeps U+FE0E.** `TerminalGlyph` appends VARIATION SELECTOR-15 to symbol-range
   scalars, and the port does the same in `RenderRun::text`. Plain text and copied text keep the
   source scalars. The M4 renderer may need to drop the selector at draw time if its fonts do not
   support it. Not verified yet.
9. **`Debug` output leaves terminal text out.** Every type that holds row text reports only its
   size, so a stray `{:?}` in a log or an error cannot leak terminal contents.
10. **General categories come from `unicode-properties`**, where Swift asks the platform's ICU.
    The two can disagree on scalars from different Unicode versions. The relay's width marker
    overrides the viewer's widths wherever it is sent.

## Relay side

Nothing on the Mac changes. The Linux client registers as one more device on the existing relay
(`Sources/RelayServer`, `Sources/RelayCore`), on the same port. `docs/protocol.md` describes the
contract this client relies on.
