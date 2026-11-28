# Porting map

This app is a port of the iOS app in [cmux Remote](https://github.com/NewTurn2017/cmux-remote).
The port source is pinned to upstream commit [`87bf21f`](https://github.com/NewTurn2017/cmux-remote/tree/87bf21f) (version 1.1.4), which is also
the relay version this client targets. Relay 2.0.0 is not verified. Behavior comes from that
Swift source. If the Swift code and this table disagree, the Swift code wins, and the table gets
fixed.

Each row maps Swift files to the Rust module that ports them. The "Divergences" and
"Differences from Swift" sections list every place the port behaves differently on purpose, and
"Swift bugs fixed in the port" lists the Swift bugs it does not copy.

## Status key

- **done**: ported, with the Swift tests ported too
- **partial (Mn)**: part of the file is ported in milestone *n*; the row names what is left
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
| M1 | Cap columns and cursor values before the grid allocates from them. Done: see "Divergences in `cmux-term`", items 1, 3, 5, and 6. |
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
| `Terminal/ANSIParser.swift`, `CellGrid.swift`, `TerminalCellWidth.swift`, `TerminalColumnSpan.swift`, `TerminalGrid*.swift`, and the grid rules from `Stores/SurfaceStore.swift` | `crates/cmux-term` (`parser`, `render`, `width`, `grid`, `epoch`, `geometry`) | done; tests from `ANSIParserTests`, `CellGridTests`, `TerminalCellWidthTests`, `TerminalGridLayoutTests` |
| `Terminal/TerminalSelection*.swift`, `TerminalTextRange.swift` | `crates/cmux-term` (`selection`, `reducer`, `controller`, `geometry`) | done for the model, reducer, controller, gesture policy, and overlay geometry; tests from `TerminalSelectionTests`, `TerminalSelectionGeometryTests`, `TerminalSelectionReducerTests`, and the logic parts of `TerminalViewTests`. Not ported: the clipboard and haptics seams (`TerminalClipboardWriting`, `SystemTerminalClipboard`, `TerminalSelectionFeedbackProviding`); `TerminalSelectionActionControls` is planned (M4) |
| `Terminal/TerminalFontMetrics.swift` (cell and line arithmetic), and from `Terminal/TerminalView.swift`: `TerminalGlyph`, the color mapping and 256-color palette, `TerminalLayoutPolicy`, the cursor bounds, the font-size range, and the content-size arithmetic | `crates/cmux-term` (`policy`, `glyph`, `color`) | done; the drawing and gestures stay with the view (M4) |
| `Network/EndpointPolicy.swift` | `crates/cmux-client` (`endpoint`) | done (M2) |
| `Network/AuthClient.swift`, `RelayCredentialRetrier.swift` | `crates/cmux-client` (`auth`, `retrier`, `http`) | done (M2) |
| `Network/WSClient*.swift`, `URLSessionWebSocket*.swift`, `LiveRelaySession.swift`, `RPCClient.swift` | `crates/cmux-client` (`ws` on tokio-tungstenite, `session`, `rpc`) | done (M2) |
| `Storage/Keychain.swift` | `crates/cmux-client` (`credentials`: Secret Service through the `secret-service` crate, `0600` file fallback) | done (M2) |
| `Stores/WorkspaceStore.swift`, `SurfaceStore.swift`, `HostStatusStore.swift`, `RPCDecoding.swift` | `crates/cmux-client` (`stores`, `decoding`) | done (M2) |
| `CmuxRemoteApp.swift` (orchestration), `CmuxRemoteApp+ConnectionMessage.swift`, `TestNotificationResult.swift` | `crates/cmux-client` (`app`, `config`) | done (M2) |
| `Demo/DemoContent.swift`, `Demo/DemoRPCDispatch.swift`, `OfflineRPCDispatch.swift`, `FakeRPCDispatch.swift` | `crates/cmux-client` (`demo`, `dispatch`); `--demo` is parsed in `config` | done (M2) |
| `Stores/NotificationStore.swift` | `crates/cmux-client` (`stores::notification`, logic only) | done (M2) |
| `UI/CmuxTheme.swift`, `UI/SplashView.swift` | `crates/cmux-remote` (`theme`, `fonts`, `anim`, `views::splash`) | done (M3): every token and text style, splash timing, text, and dissolve curve; tests in `theme`, `anim`, `views::splash`, `tests/shell.rs` |
| `CmuxRemoteApp.swift`, `ContentView.swift` | `crates/cmux-remote` (`app`, `wiring`, `cli`, `views::tab_bar`, `layout`) | partial: window, splash gate with the content building underneath, tab routing, floating tab bar with its spring, sliding highlight, crossfade and slide-out, badge cap, size classes (M3); the tokio runtime, `AppController`, launch bootstrap, per-frame store snapshots and `onSelect` (wiring, `docs/specs/0005-wiring.md`). A plain launch with no host ends in the offline error, as Swift's does: `bootstrapOnce` sets the missing-host error (`CmuxRemoteApp.swift:153-155`), then the list's `.task` refresh (`WorkspaceListView.swift:146`) fails on the offline dispatch and overwrites it (`WorkspaceStore.swift:40-41`). Swift prints that error as `rpc(code: "offline", message: …)` and Linux as `offline: …` (`cmux-client` row 9). The launch refresh waits for the bootstrap task, so the order is the same every run. With a host set, the bootstrap task ends once the session starts pairing, so the launch refresh still reads the offline store and shows the offline error until the live stores arrive after the handshake; Swift's refresh reads its offline `routingRPC` store at that point too (`CmuxRemoteApp.swift:22`); tests in `tests/shell.rs` (from `testTabsExistAfterConnect`), `tests/wiring.rs` and `views::tab_bar`. Notification routing (M5) is left |
| `Settings/SettingsView.swift`, `Workspace/WorkspaceListView.swift`, `Workspace/WorkspaceDrawer.swift` | `crates/cmux-remote` (`views::settings`, `views::workspaces`, `views::dialogs`, `views::drawer`, `view_model`, `wiring`) | done: views render from `view_model` and emit `UiAction`, including pull to refresh, the alerts, the action sheet, and the sheet with its detents (M3); every action reaches its store or controller call and settings are saved as they change (wiring); tests in `tests/shell.rs` and `tests/wiring.rs`. The drawer's subscribe is ACTIVE's (M4) |
| `Workspace/WorkspaceView.swift` (`terminalHeader`, `HeaderSquare`, the drawer sheet) | `crates/cmux-remote` (`views::active`) | partial (M3): the first header row (back, workspace pill with `DEMO`, surfaces button) and the sheet that opens the drawer. The battery badge, the artifact control, the surface chips, and the terminal are planned (M4) |
| `Workspace/WorkspaceView.swift` (the rest), `Terminal/TerminalView.swift`, `Keyboard/CommandComposer.swift` | `crates/cmux-remote` | planned (M4) |
| `Notifications/NotificationCenterView.swift`, `Notifications/LocalNotificationPresenter.swift` | `crates/cmux-remote` (D-Bus via `notify-rust`) | planned (M5) |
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

### Swift bugs fixed in `cmux-term`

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
### Differences from Swift in `cmux-remote`

View logic maps 1:1 to the Swift source at `87bf21f`: when things show or hide, badge rules,
validation, the text of each state, the order of actions, and the layout and size
calculations. The look follows iOS. Each row below is a place where the Linux app differs, with
the reason. Rows marked **Linux improvement** change how something is done on a desktop and
keep the logic. Anything not listed here is meant to match Swift; a mismatch is a port bug.
Swift bugs the port fixes have their own table after this one.

| Area | Swift | Linux | Why |
|---|---|---|---|
| Notifications label | `LOCAL IOS NOTIFICATIONS` (`SettingsView.swift:108`) | `LOCAL DESKTOP NOTIFICATIONS`; the switch's accessible name is "Local desktop notifications" | The copy names the platform |
| Notifications description | "…appear as iOS banners…" (`SettingsView.swift:113`) | "…appear as desktop banners…" | Names the platform |
| Test notification description | "An iOS banner is requested…" (`SettingsView.swift:126`) | "A desktop banner is requested…" | Names the platform |
| Tutorial step 1 | "Your iPhone and Mac must be on the same tailnet." (`SettingsView.swift:221`) | "This computer and your Mac must be on the same tailnet." | Names the device |
| Demo mode description | ends with "This is also the App Review evaluation path." (`SettingsView.swift:28`) | the sentence is dropped | There is no App Review on Linux |
| Splash steps | `swift runtime`, `keychain` (`SplashView.swift:18-19`) | `rust runtime`, `secret service` | Names what the Linux app runs on |
| Splash build number | `CFBundleVersion` (`SplashView.swift:29`) | `dev` unless the build sets `CMUX_REMOTE_BUILD`; nothing in this branch does | Linux has no bundle build number. The line keeps the `v<version>  build <build>` format |
| Bottom safe area | The device's inset (34 pt on an iPhone with a home indicator, 20 pt on an iPad) | The same values, chosen by size class: 34 pt compact, 20 pt regular | A desktop window has no safe area, and the tab bar placement and the content inset are computed from one (`views::tab_bar::device_bottom_inset`) |
| Top safe area | Content starts below the status bar | Content starts at the window top | A desktop window has no status bar |
| Size classes | UIKit's horizontal size class, set by the device and its orientation | Compact below 700 pt of window width, regular at or above it (`layout::REGULAR_MIN_WIDTH`, from `DESIGN.md`) | A window has no size class. 700 pt sits between the widest iPhone in portrait and the narrowest iPad |
| Localized strings | `String(localized:defaultValue:)` with an English `defaultValue` literal | The English value from `Localizable.xcstrings`, where it differs from the literal: for example "Waiting for relay; retrying automatically", whose literal starts in lower case | On iOS the catalog value wins at run time, so it is what users see |
| Filter matching | `localizedCaseInsensitiveContains` | `to_lowercase().contains` on the trimmed filter | Same result for ASCII names. Rust lowercasing is not locale aware, does not fold `ß` to `ss`, and does not treat a precomposed `é` as equal to `e` plus a combining accent, so some non-ASCII filters match differently |
| Shadows | `.shadow(radius: 24, y: 12)` on the tab bar (`ContentView.swift:167`); `cmuxCard`'s radius 18 shadow is defined but never applied | egui `Shadow` with blur 48 and the same offset | A SwiftUI shadow radius is about half of a CSS or Figma blur value, and egui's `blur` is the full width of the soft edge, like the CSS value, so the radius is doubled. Not measured against a capture |
| Emoji | Apple Color Emoji | The first system font with the character. On Ubuntu that is DejaVu Sans, so emoji draw in monochrome (verified by the ignored test in `tests/fonts.rs`) | egui's system font provider asks for a sans-serif font before an emoji font. Not changed in M3 |
| System font | SF Pro in alerts, the action sheet, and the sheet title | Geist Mono, with Bold for Semibold | SF Pro is not licensed for Linux. Mono text is wider, so long titles wrap sooner |
| Icons | SF Symbols | Painted vector icons in `icons`, sized to the measured symbol boxes | SF Symbols are Apple only |
| Switch and stepper metrics | iOS 26 system controls | 63 by 28 pt switch and 94 by 32 pt stepper, measured from the upstream iPad screenshot `docs/launch-assets/screenshots/app-store-ipad-13/03-ipad-settings.png` | Drawn by hand to match |
| Alert, action sheet, and sheet metrics | iOS system presentation | Classic iOS 17 metrics: 270 pt alert, 14 pt corners, 44 pt alert buttons, 57 pt action sheet buttons, 10 pt sheet corners | No iOS 26 capture of these exists to measure. Approximate |
| Alert material | A translucent material that blurs what is behind it | Opaque #2C2C2E (`SYSTEM_ALERT_FILL`) | egui has no backdrop blur, and a translucent fill lets the list show through. Not measured |
| Close dialog in a regular window | A popover with an arrow, anchored to the close button, without Cancel | A centered panel without an arrow, without Cancel | Anchoring a popover to a card button needs geometry the shell does not keep. The buttons and their order match |
| Surface sheet, compact | Bottom sheet at the medium detent, with a grabber, dragged from anywhere; scrolling its content up expands it to large | The same detents and grabber; it is dragged by its title bar, and scrolling the content never resizes it | A mouse drag over the list should scroll it. Drag the title bar to reach the large detent |
| Surface sheet, regular | iPad form sheet | Centered 540 by 620 pt panel | Approximate size of an iPad form sheet |
| Animation curves UIKit does not publish | Sheet presentation, action sheet rise, alert fade, the pull to refresh bounce | Critically damped springs (response 0.42 s, 0.4 s for the bounce) and a 0.25 s ease-out fade | Approximations. Curves the Swift source names are exact: the tab spring (0.32, 0.86), the 0.22 s ease-out content fade, and the 0.18 s ease-out splash dissolve |
| Pull to refresh | `.refreshable` on a touch scroll view | A mouse or touch-screen drag down from the top of the list, with the `UIScrollView` rubber band. It refreshes once the visible pull reaches 80 pt and holds at 60 pt while the refresh runs. Touchpad overscroll does not pull | UIKit does not publish its threshold or rest height; both are estimates. egui stops wheel and touchpad scrolling at the top |
| Card name shrinking | `.minimumScaleFactor(0.82)` scales the rendered text | The name is laid out again at a smaller font size, down to 82%, then cut with `…` | Same rule, done the egui way |
| Settings test status after reopening | `@State` starts over, and a round trip that finishes later is dropped with the old view | `appear()` clears both status lines; `wiring` drops a round-trip result when `CmuxApp::settings_appearance()` changed since it began. The unpair line is not view state and stays (see "Unpair result") | egui has no view identity to drop the result for us |
| Workspaces state after reopening | `@State` starts over: the filter, the dialogs, the rename and close in flight, and the error banner. A rename or close that finishes later updates the old view only | `appear()` resets `WorkspacesUi` and `WorkspaceActivity`; `wiring` drops a rename, close or refresh result when `CmuxApp::workspaces_appearance()` changed since it began | Same reason |
| F5 and Ctrl+R | none | **Linux improvement**: refresh the list, the same `RefreshWorkspaces` as pull to refresh. Ignored while a dialog or the drawer is open | Keyboard access on a desktop |
| Escape and Enter | none on iPhone | **Linux improvement**: Escape cancels an alert, the action sheet, or the sheet; Enter in an alert's field confirms it | Keyboard access on a desktop |
| Hover cursor | none | **Linux improvement**: a pointing hand over buttons, cards, tabs, and surface rows | Shows what is clickable on a desktop |
| Accessibility names | SF Symbols name the header buttons; badge text is the label | The header buttons are named "Back" and "Surfaces"; unread badges are status nodes with the iOS label ("3 unread inbox notifications") as name and the shown text ("3", "99+") as value | Painted icons carry no names. The badge keeps both the iOS label and the visible count |
| Accessibility identifiers | `.accessibilityIdentifier` on `DemoModeToggle`, `ReconnectButton`, `LocalNotificationsEnabledToggle` (`SettingsView.swift:48`, `:100`, `:121`), and on `CmuxBootSplash`, `InboxUnreadBadge`, `WorkspaceActionError`, `WorkspaceCard-<id>` | The three Settings identifiers are AccessKit author ids on the same controls. The other four are not carried over yet | AccessKit's author id is the desktop equivalent. The other four are planned with the views' UI tests |
| Async results | A `Task { @MainActor in }` writes the view's `@State` when it finishes | Each async action runs on the tokio runtime and sends its result on a `oneshot`; the frame polls it with `try_recv` and one finish path applies it. A task that ends without a result reports `internal error`, and one that panics also raises the internal-error banner (see that row) | egui has no main-actor tasks. Both cases are guards |
| Refresh indicator with overlapping refreshes | Refreshes can overlap: `.task` and `.refreshable` both call `store.refresh()` (`WorkspaceListView.swift:146-147`), which has no guard against a second call (`WorkspaceStore.swift:21`). The system refresh control spins until the refresh it started returns | Pull to refresh, F5 and Ctrl+R can start a refresh while one runs. One `refreshing` flag drives the indicator, and only the most recently started refresh clears it: an older one that finishes first leaves it on, and an older one still running when the newest finishes no longer shows. Test: `tests/wiring.rs`: `an_older_refresh_does_not_end_the_spinner_of_a_newer_one` | The shell has one indicator, not one per refresh control |
| Settings storage errors | `UserDefaults` cannot fail | **Linux improvement**: a settings file that cannot be read shows a red banner under the Settings title, naming the file and, for bad TOML, the line and column, and ending "Saving a setting moves that file aside instead of overwriting it."; the app runs on the defaults. After the first save succeeds, the banner says where the file went ("the unreadable settings file was kept as config.toml.bad; settings are saved again"). A failed save adds its own line until a save succeeds. With no config directory the banner says so and nothing is saved | The file is never replaced silently (`cmux-client` row 39) |
| Settings storage | `@AppStorage` writes each change to `UserDefaults` at once | **Linux improvement**: each change goes to one background writer, which saves in order and skips a change that a newer one replaced before it was written, so the last write wins. SAVE AND RECONNECT dials with the settings in memory and never waits for the disk. Closing the window waits for a save in flight, then saves a change the writer had not reached. Every save takes one lock that records the newest version on disk, so an older version never replaces a newer one | A file write can be slow or fail, and must not stall a frame |
| Pairing storage line | none: the Keychain has no fallback | **Linux improvement**: a line under the Mac Connection status, from `AppController::credential_status()`: "pairing: desktop keyring" (muted), "pairing: desktop keyring (<warning>)", "pairing: 0600 file (<reason>)" or "pairing: 0600 file" (yellow). Hidden until the controller has picked a store | The file fallback is weaker storage, and the user should know when it is in use (`cmux-client` row 18) |
| Unpair revoke | `disconnect()` only wipes the Keychain (`CmuxRemoteApp.swift:300-313`) | **Linux addition**: unpair reads the bearer, wipes the local pairing, then sends `DELETE /v1/devices/me` so the relay forgets the device too. These steps are not Swift's: Swift has only the wipe | `cmux-client` row 2 |
| Unpair result | `disconnect()` wipes with `try?` and shows nothing | **Linux improvement**: a red line under UNPAIR THIS DEVICE names every step that failed, in order ("unpair: revoking the pairing on the Mac failed: …"), and adds "The pairing on this computer is already gone." when the wipe worked. The line stays when Settings is left and reopened, until the next unpair or a live connection; a result that arrives while Settings is closed is kept too. The UI resets either way | Unpair also revokes on the relay here, which can fail. Clearing the line on reopen would make Settings look unpaired while a pairing may still be stored |
| Demo toggle after `--demo` | `bootstrapOnce` runs demo when `demoMode` or the fake relay is on (`CmuxRemoteApp.swift:123`); with `CMUX_FAKE_RELAY=1` the toggle shows the stored value and turning it off still reconnects into demo | The same for `--demo`, which is a launch switch like the fake relay: Settings shows the saved flag, and the run stays in demo until it is started without `--demo` | `--demo` is the Linux addition in `cmux-client` row 11 |
| Local test banner | `LocalNotificationPresenter` shows an iOS banner, and the `local:` line says "sent, arriving in Inbox shortly" | No desktop banner appears yet, so when a banner is requested the `local:` line says "local: no desktop banner yet (M5)". With local notifications off it shows Swift's failure line. M5 brings the presenter and Swift's "sent" text back | planned (M5) |
| Notification permission | `bootstrapOnce` asks for notification authorization when local notifications are on (`CmuxRemoteApp.swift:119-121`), and turning the setting on asks again and registers for remote notifications (`:60-68`) | Nothing is asked yet. The setting reaches the notification store only | planned (M5), with the banner presenter |
| Internal errors | none: a Swift task that traps ends the app | **Linux addition**: a background task that panics raises a red banner in Workspaces and Settings for the rest of the run ("internal error: <what> stopped unexpectedly. Restart cmux-remote."). A refresh that panics sets the connection to an error instead of leaving it at Connecting. Create still drops its error, as Swift's `try?` does, but a panic in it is reported. The panic's message is never shown or logged | A panic in a tokio task would otherwise vanish with its dropped `JoinHandle` |
| Logging | `os_log` | **Linux addition**: a stderr logger, installed before the window opens, prints records at `warn` and above from the app's own crates; `RUST_LOG` set to a level name changes the level. Records from dependencies are dropped, since their debug logs can carry frames and headers. The panic hook logs only where a panic happened. The logger and the hook are the only writers to stderr while the app runs, and never print the bearer, typed text or rows | Platform substitution, with a filter as a safety guard |
| Error text | `String(describing: error)` (`WorkspaceListView.swift:232`, `:246`; `SettingsView.swift:303`) | The error's `Display` text: an RPC error reads `denied: not allowed` where Swift prints `rpc(code: "denied", message: "not allowed")` | Rust errors have no Swift debug description; the same substitution as `cmux-client` row 9 |
| Drawer pick | `onPick` selects, marks seen, sets the active ids, then subscribes (`WorkspaceView.swift:112-121`) | Select and mark seen run; the active ids and the subscribe are ACTIVE's | planned (M4) |
| ACTIVE body | `WorkspaceView` | The header row, then `[ terminal view arrives in M4 ]` | planned (M4) |
| INBOX | `NotificationCenterView` | `[ inbox arrives in M5 ]` with the unread count | planned (M5) |
| `--` in Geist Mono | CoreText applies the font's ligature with its kerning | egui applies the pair kerning without the ligature, so in "serve --config" the dashes slide over the space | egui does no text shaping. Not fixed in M3 |

### Swift bugs fixed in `cmux-remote`

Each fix has a test. Design choices stay as Swift has them, even where the port would choose
differently.

| Swift | Bug | Fix | Test |
|---|---|---|---|
| `ContentView.swift:58` | `.offset(y: 14)` moves the tab bar 14 pt down whatever the bottom inset, so on a device without a home indicator (inset 0) the bottom 14 pt of the bar are off screen | The offset is clamped to the inset; no current size class yields 0, so this guards a future change | `views::tab_bar::tests::offset_is_clamped_to_the_inset` |
| `SettingsView.swift:55`, `:70`, and `:106` | The design is always dark, but the app never sets `preferredColorScheme`, so system controls follow the device. In the light appearance the stepper's `−` and `+` are black on the dark panel and the host placeholder is dark grey on the sunken field. The upstream iPad screenshot `docs/launch-assets/screenshots/app-store-ipad-13/03-ipad-settings.png` shows both | System controls take their dark appearance colors: stepper glyphs `SYSTEM_LABEL`, placeholders `SYSTEM_PLACEHOLDER`, the switch track `SYSTEM_FILL`, and the alert and action sheet fill `SYSTEM_ALERT_FILL` with `SYSTEM_LABEL` titles; the sheet title is `SYSTEM_LABEL` too. How Swift renders alerts and sheets in the light appearance is not verified from a capture | `widgets::tests::system_controls_are_readable_on_the_dark_surfaces`; `tests/shell.rs`: `system_controls_use_the_dark_tokens` |
| `WorkspaceListView.swift:94` | `newName = ""` runs only after `store.create` returns. Reopening New Workspace during a slow create shows the old name, and the late clear wipes what was typed | The name is cleared on Create | `tests/shell.rs`: `the_new_workspace_field_is_empty_when_reopened_after_create` |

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
| 2 | Unpair also sends `DELETE /v1/devices/me` with the bearer read before the local wipe, so the relay forgets the device too. The result names every step that failed, in order (read, wipe or revoke, `app::UnpairError`), and adds "The pairing on this computer is already gone." when the wipe worked; every failure is logged, and the stores reset whatever fails. iOS only wipes the Keychain, and ignores a failed wipe (`try?`). | Linux addition | `auth::unregister`, `app::AppController::disconnect` |
| 3 | A `cmux.reset` event resubscribes the active surface. iOS ignores it and keeps a stale screen until the next selection. | Linux addition | `session` |
| 4 | A response whose error object is malformed fails its call at once with the id kept, instead of waiting out the 10 s deadline. | Linux addition | `rpc`, `cmux_proto::inbound` |
| 5 | A malformed `screen.*` frame for the active surface asks for `surface.read_text`. iOS drops the frame. | Linux addition | `session`, `stores::surface` |
| 6 | Liveness probe: every 30 s an open session calls `host.capabilities` (skipped while the socket is closed); a timeout while the socket is still open forces a reconnect (`WsClient::force_reconnect`, close code 1006). The relay never pings, and a laptop that sleeps leaves a half-open TCP connection that URLSession would notice on iOS but tungstenite does not. | Linux addition | `session::LIVENESS_INTERVAL`, `ws::WsClient::is_open` |
| 7 | The surface store keeps raw rows (`cmux_proto::Screen` plus an epoch) instead of a `CellGrid`; the view parses rows with `cmux-term`. Same frames accepted and rejected, same checksum. | Linux addition | `stores::surface` |
| 8 | The test notification body says "desktop notification" and the round-trip body says "relay → cmux → events.stream → Linux" where Swift says iOS. | Linux addition | `app::AppController::trigger_test_notification` |
| 9 | A failed `workspace.list` shows the Rust error's `Display` text where Swift shows `String(describing: error)`. | Platform substitution | `stores::workspace` |
| 10 | Inside one `workspace.list` refresh the port applies the list and the selection fix in one update, then publishes alerts; Swift sets the list, publishes alerts, then fixes the selection. Neither awaits in between, so no observer can see the difference. | Platform substitution | `stores::workspace` |
| 11 | The fake-relay switch (`CMUX_FAKE_RELAY=1`, `--cmux-fake-relay`) works in every build, not only DEBUG, and `--demo` is added. Swift's simulator build also turns the fake relay on by default (`CmuxRemoteApp.swift:102-103`); no Linux build does. Both start demo mode, which is read-only and never dials out. `CMUX_REAL_RELAY=1` (or `--cmux-real-relay`) turns off only the fake-relay switch; `--demo` and the saved demo flag still start demo mode. | Linux addition | `config::AppOptions::resolve` |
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
| 39 | A settings file that exists but cannot be read or parsed is an error the UI can show (`config::ConfigError`), and the defaults are used. The next save first moves the file to the first free name of `config.toml.bad`, `config.toml.bad.1`, `config.toml.bad.2`…, so an earlier bad copy is kept too, instead of overwriting it. Each save writes its own temporary file (`config.toml.tmp.<pid>.<n>`) and renames it into place, so two saves never share one. A missing file still gives the defaults, as a fresh `UserDefaults` does. | Linux addition | `config::AppConfig::load`, `save` |
| 40 | A credential store failure gets its own banner, naming the keyring or file problem. Swift maps it to "The relay returned an invalid response.", since the iOS Keychain rarely fails. | Linux addition | `app::connection_message` |
| 41 | Every unpair and reconnect starts a new controller generation. A bootstrap queued earlier does nothing, the old session stops preparing credentials at once (a registration in flight is dropped, never stored), and a later bootstrap waits until any running unpair wipe has finished. The bootstrap checks the generation again in the critical section that installs its new session, and a session whose preparation was cancelled ignores a later `connect`, so an unpair while a session is being built, or between its install and its `connect`, is not undone either. Swift's wipe is synchronous on the main actor, so it needs none of this; the generation check also fixes a Swift race (see below). | Linux addition (and Swift bug fixed) | `app`, `session::LiveRelaySession::cancel_preparation`, `session::LiveRelaySession::connect`, `retrier` |
| 42 | `on_stores_ready` installs a session's stores only while that session is still the active one, as `on_failure` already checks. Swift needs no check: the main actor runs it right after the session's own generation check. | Safety guard | `app` |
| 43 | `cmux-client` logs through the `log` facade: error kinds only (an `RpcCallError::kind`, an I/O error kind, a credential or close reason), never the bearer, typed text or rows. Swift uses `os_log`. | Platform substitution | `ws`, `credentials`, `app`, `stores::surface`, `config` |
| 44 | The open sequence's remote-files step does not call `host.capabilities` yet. iOS calls it there on every open (`LiveRelaySession.swift:172` and `:198` run `initializeRemoteFiles`; `RemoteFileFeatureCoordinator.swift:43-54` makes the call). Here that step runs `RemoteFilesHook`, which is `NoRemoteFiles` until M6, because nothing reads the capabilities before attachments and artifacts land. The order of the other steps is unchanged. | Platform substitution (scheduled) | `session::RemoteFilesHook` |
| 45 | `HttpResponse` has a hand-written `Debug` that gives the body's length only, because the registration response body carries the bearer. | Safety guard | `http` |

### Swift bugs fixed in `cmux-client`

| Swift (`ios/CmuxRemote/`) | Bug | Fix and test |
|---|---|---|
| `Stores/RPCDecoding.swift:61` | The needs-input alert reads `ts`, then `updated_at`. The payload is decoded with `SharedKitJSON.snakeCaseDecoder` (line 25), which turns `updated_at` into `updatedAt`, so that lookup never matches and the alert falls back to the current time. Found by reading; not reproduced on a device. | The port reads `updatedAt`. Test: `decoding::tests::needs_input_alert_reads_updated_at`. |
| `Stores/NotificationStore.swift:25-31` | Evicting past 200 records removes each evicted id from `seenIds` and `readIds`, even when a newer record with the same id is still in the list. That newer copy then shows unread, and the next duplicate raises a second banner. | The port forgets an id only when no kept record carries it. Test: `stores::tests::evicting_an_old_duplicate_keeps_the_newer_copy_read_and_seen`. |
| `Stores/SurfaceStore.swift:298` | `requestFull` builds the screen at `rev + 1`, which traps when `rev` is `Int.max`. | Saturating add. Test: `stores::tests::read_text_at_max_rev_does_not_overflow`. |
| `Stores/SurfaceStore.swift:128` (with `Terminal/CellGrid.swift:16`) | A `screen.full` with a negative `rowsCount` builds `CellGrid(cols:rows:)` with a negative count, and `Array(repeating:count:)` traps. | The frame is rejected and the store asks for `surface.read_text`. Test: `stores::tests::full_frame_with_negative_row_count_resyncs_instead_of_trapping`. |
| `Network/WSClient.swift:79` with `Network/RPCClient.swift:41-45` | A send made while the socket is down is queued. The call's 10 s timeout only fails the call, and the text stays queued, so after the reconnect the Mac runs a command whose caller already gave up (a retry runs it twice). | Each queued request carries its RPC id and is withdrawn when its call times out, is dropped or fails. A request the flush is already writing when its call ends can still reach the relay; if that write fails, it is dropped instead of queued again. Tests: `ws::tests::a_timed_out_request_is_withdrawn_and_never_sent_after_the_reconnect`, `ws::tests::a_cancelled_or_failed_request_is_withdrawn_from_the_queue`, `ws::tests::a_request_that_times_out_mid_write_is_not_sent_again_after_the_reconnect`. |
| `Network/EndpointPolicy.swift:22` | `Int($0)` accepts leading zeros and a sign, so `100.064.0.1` and `+100.64.0.1` pass the `100.64.0.0/10` check. glibc's resolver reads `064` as octal, so on Linux the first dials `100.52.0.1`, outside the tailnet (verified with `getent ahostsv4`; Apple's resolver not checked). The second is not an address at all and would go to DNS. | Octets are parsed strictly with `Ipv4Addr::from_str`. Test: `endpoint::tests::rejects_leading_zeros_and_signs_that_resolvers_read_as_another_address`. |
| `CmuxRemoteApp.swift:284-297` with `:153-156` and `:231-233` | `bootstrapDemo` installs stores on the demo dispatch. `reconnect` resets the stores but keeps them, and a bootstrap that installs none, such as one with no host, returns early, so after turning demo mode off the list's next refresh lists the demo workspaces as a connected Mac. | `forget_session` installs fresh offline stores on every reconnect and unpair, so the list shows the offline error, and a call still running on the old stores writes only to them. Tests: `app::tests::leaving_demo_with_no_host_stops_routing_to_the_demo`; `tests/wiring.rs`: `leaving_demo_with_no_host_shows_no_workspaces`. |
| `CmuxRemoteApp.swift:198-200` | `onRetryWaiting` sets `.recovering` on whatever store is current, with no session check, while `onClosed` and `onFailure` check theirs. A reconnect's credential check that is already running when an unpair or reconnect replaces the session can fail afterwards and mark the new stores Recovering. Found by reading; on Linux the check cannot be cancelled once it runs (`ws::WsClient::perform_reconnect` drops its cancel token first), and the test reproduces the race. | `on_retry_waiting` checks the session id, as `on_failure` does. Tests: `app::tests::a_stale_reconnect_check_does_not_mark_the_stores_that_replaced_it`, `app::tests::a_failed_reconnect_check_shows_recovering`. |
| `CmuxRemoteApp.swift:284-296` with `:300-312` | `reconnect` starts a task that awaits `session.close()` and then calls `bootstrapOnce`. An unpair in between wipes the Keychain and clears `bootstrapped`, so the task bootstraps and registers a new pairing, undoing the unpair. | `reconnect` passes its generation to the bootstrap, and an unpair starts a new one (row 41). Test: `app::tests::an_unpair_right_after_a_reconnect_is_not_undone`. |

## Relay side

Nothing on the Mac changes. The Linux client registers as one more device on the existing relay
(`Sources/RelayServer`, `Sources/RelayCore`), on the same port. `docs/protocol.md` describes the
contract this client relies on.
