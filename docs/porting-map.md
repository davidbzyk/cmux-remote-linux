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
| M1 | Cap columns and cursor values before the grid allocates from them. Done: see "Divergences in `cmux-term`", items 1, 3, 5, and 6. |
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
| `Terminal/TerminalSelection*.swift`, `TerminalTextRange.swift` | `crates/cmux-term` (`selection`, `reducer`, `controller`, `geometry`) | done for the model, reducer, controller, gesture policy, and overlay geometry; tests from `TerminalSelectionTests`, `TerminalSelectionGeometryTests`, `TerminalSelectionReducerTests`, and the logic parts of `TerminalViewTests`. Not ported: the clipboard and haptics seams (`TerminalClipboardWriting`, `SystemTerminalClipboard`, `TerminalSelectionFeedbackProviding`); `TerminalSelectionActionControls` is planned (M4) |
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

Every function computes what its Swift original computes. Each difference below has one of
four reasons: a **safety guard** against hostile or broken input, a **platform** difference, an
**efficiency** change whose output is identical, or a **Swift bug fixed** (see the next table).

| # | Difference | Reason |
|---|---|---|
| 1 | **Sizes are capped before anything allocates.** `CellGrid::new` caps columns at `MAX_COLUMNS` (2,048) and rows at `cmux_proto::diff::MAX_ROWS` (10,000). Swift traps on a negative row count and stores a negative column count as is; the port makes both 0. A column count of 0 and a negative one reject every width marker alike, so rendering is the same. | safety guard |
| 2 | **A row parses at most `MAX_ROW_SCALARS` (8,192) scalars.** Every scalar outside an escape sequence counts, control characters included. The rest are dropped from the render row and kept in the raw row, so the checksum still matches the relay. | safety guard |
| 3 | **A full frame above the row cap is rejected.** `CellGrid::apply_full` returns `FullFrameError` for a negative or over-`MAX_ROWS` `rowsCount` or more than `MAX_ROWS` rows; `CellGrid::from_screen` returns it for more than `MAX_ROWS` rows. Either way the grid is left as it was. Swift traps on a negative count and allocates for any other. | safety guard |
| 4 | **A diff batch is checked before it touches the grid.** `SurfaceStore` applies ops one at a time: it skips a negative row and grows the grid for any large one. `CellGrid::apply_diff` uses the rules of `cmux_proto::diff::apply`: a negative row, or a row at or past `MAX_ROWS` that would grow the grid, rejects the whole batch and leaves the grid untouched, and the caller asks the relay for a fresh `screen.full`. | safety guard |
| 5 | **Layout arithmetic is bounded.** `viewport_columns` returns 0 for a non-finite quotient, where Swift's `Int(_:)` traps, and caps at `MAX_COLUMNS`. `content_columns` saturates `cursor_x + 1`, where Swift traps on overflow. `content_width` caps its columns at `MAX_COLUMNS` and `content_height` caps its rows at `MAX_ROWS`; inputs that come from a `CellGrid` are already within both caps, so those two never change a result for a grid. | safety guard |
| 6 | **The canvas is clipped at `MAX_COLUMNS`.** `content_columns` caps its result at `MAX_COLUMNS` (2,048), where Swift's `contentColumns` is uncapped. Columns past the cap are not drawn, but selection and copy still cover the whole row. | safety guard |
| 7 | **Overlay frames skip a missing row.** `OverlayGeometry::frames_with_origin` skips a row index the snapshot does not have, where Swift indexes `rows[rowIndex]` and traps (`TerminalSelectionOverlayGeometry.swift:14`). | safety guard |
| 8 | **`SelectionRow::clamped_canonical_column` saturates** its distance arithmetic, where Swift traps on overflow. Only hand-built spans near `i64::MIN` or `i64::MAX` reach it. | safety guard |
| 9 | **`Debug` output leaves terminal text out.** Every type that holds row text reports only its size, so a stray `{:?}` in a log or an error cannot leak terminal contents. | safety guard |
| 10 | **Parsed cells are not stored.** iOS keeps the cells, the raw row, and the render row for every row. The port keeps the raw and render rows, and `CellGrid::cells` re-parses on demand. | efficiency |
| 11 | **The widest row comes from a width map.** Swift rescans every row, but only when the widest one shrinks. The port counts rows per width in a `BTreeMap`, so each row write costs O(log n). `max_rendered_columns` returns the same value. | efficiency |
| 12 | **Repeated clears in one diff batch blank only the rows written since the last clear.** Every other row is already blank, so the grid ends exactly as after Swift's full clears, and a batch costs time linear in its length plus one pass over the rows. | efficiency |
| 13 | **No clipboard or haptics seams.** `SelectionController::copy_selection` returns a `CopyOutcome`: the text for the app to put on the clipboard and `SelectionFeedback::CopyCompleted`, which iOS plays on every copy. The accessibility copy action returns `AccessibilityOutcome::Copied` with the same `CopyOutcome`. The other haptic moments come back as `SelectionFeedback`. The seams themselves are planned for M4. | platform |
| 14 | **The grid epoch id is a process-wide counter**, where Swift uses a `UUID`. Only equality matters. | platform |
| 15 | **General categories come from `unicode-properties`**, where the Swift app uses Swift's Unicode data. The two can disagree on scalars from different Unicode versions; how far they differ is not verified. | platform |
| 16 | **Grapheme clusters come from `unicode-segmentation`**, where `String.count` uses Swift's standard library. The selected character count can differ on scalars from newer Unicode versions, as in row 15; not verified. | platform |

A relay width marker overrides the viewer's widths only when it passes the `RenderRow` checks;
otherwise the viewer's widths stand, so row 15 matters only where no valid marker is sent.

Open item, not verified: `Rect::intersects` treats rectangles that only touch as not
intersecting. Whether `CGRect.intersects` agrees on that edge case has not been checked. It
decides whether a selection handle exactly at the visible edge gets a hit frame.

### Swift bugs fixed in the port

Each fix has a test that pins the fixed behavior. The test for the leading zero-width scalar
fails on the code ported line for line from Swift, and this round fixed it. The port already
matched the other two fixes before this round, which only added their tests.

| Swift (`ios/CmuxRemote/`) | Bug | Fix | Test |
|---|---|---|---|
| `Terminal/CellGrid.swift:131` | A zero-width scalar before the row's first glyph has no span to join, so it is dropped from the selection spans and lost from copied text, though `plainText` keeps it. | The scalar is held and put in front of the next glyph's span text. | `selection.rs`: `a_leading_zero_width_scalar_is_kept_in_the_copy`; `properties.rs`: `a_row_without_escapes_copies_verbatim` (a row without escapes copies verbatim, except a row whose scalars are all zero-width, which selects nothing) |
| `Terminal/TerminalSelectionController.swift:44` | `selectedLineCount` splits on the `Character` `"\n"`. When a row ends with a carriage return, the CR and the joining LF form one `"\r\n"` character, so two rows count as one line. | Split on the `\n` scalar. The port already did this before this round; the round added the test. | `terminal_view.rs`: `a_row_ending_in_a_carriage_return_still_counts_as_its_own_line` |
| `Terminal/TerminalGridGeometry.swift:93-94` | `nearestSelectableRow` measures distance in `Double`. For a target row more than 2^53 rows away, about 1e17 points from the text, nearby rows round to the same distance and the tie picks the first selectable row. Touch input cannot reach such a target. | Measure the distance exactly in integers. The port already did this before this round; the round added the test. | `selection_geometry.rs`: `a_target_past_2_pow_53_rows_picks_the_nearest_row_exactly` |

### Notes for M4 (planned)

- `TerminalGlyph` appends VARIATION SELECTOR-15 to symbol-range scalars in the run text, on iOS
  and in `RenderRun::text`. Whether the egui renderer honors the selector with its fonts is not
  verified; it may need to drop it at draw time.
- The default background is not painted on iOS. The M4 canvas must skip it too.
- The three `onChange` bridges in `TerminalView.swift:174-183` move the grid epoch into the
  selection controller. See the "Epoch bridges" line in `docs/specs/0001-cmux-term.md`.

## Relay side

Nothing on the Mac changes. The Linux client registers as one more device on the existing relay
(`Sources/RelayServer`, `Sources/RelayCore`), on the same port. `docs/protocol.md` describes the
contract this client relies on.
