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
| `UI/CmuxTheme.swift`, `UI/SplashView.swift` | `crates/cmux-remote` (`theme`, `fonts`, `anim`, `views::splash`) | done (M3): every token and text style, splash timing, text, and dissolve curve; tests in `theme`, `anim`, `views::splash`, `tests/shell.rs` |
| `CmuxRemoteApp.swift`, `ContentView.swift` | `crates/cmux-remote` (`app`, `cli`, `views::tab_bar`, `layout`) | partial (M3): window, splash gate with the content building underneath, tab routing, floating tab bar with its spring, sliding highlight, crossfade and slide-out, badge cap, size classes; tests in `tests/shell.rs` (from `testTabsExistAfterConnect`) and `views::tab_bar`. Store creation and notification routing (M5) are left |
| `Settings/SettingsView.swift`, `Workspace/WorkspaceListView.swift`, `Workspace/WorkspaceDrawer.swift` | `crates/cmux-remote` (`views::settings`, `views::workspaces`, `views::dialogs`, `views::drawer`, `view_model`) | partial (M3): views render from `view_model` and emit `UiAction`, including pull to refresh, the alerts, the action sheet, and the sheet with its detents; tests in `tests/shell.rs`. Wiring to the `cmux-client` stores and persisting settings are left |
| `Workspace/WorkspaceView.swift` (`terminalHeader`, `HeaderSquare`, the drawer sheet) | `crates/cmux-remote` (`views::active`) | partial (M3): the first header row (back, workspace pill with `DEMO`, surfaces button) and the sheet that opens the drawer. The battery badge, the artifact control, the surface chips, and the terminal are planned (M4) |
| `Demo/DemoContent.swift` | `crates/cmux-remote` (`sample`) | partial (M3): demo workspace and surface names, with a local reducer standing in for the stores |
| `Demo/DemoRPCDispatch.swift`, `OfflineRPCDispatch.swift`, `FakeRPCDispatch.swift` | `crates/cmux-remote` (`--demo`, `sample`) | partial (M3): a plain launch starts offline with demo mode off (`cmux.demoMode` defaults to false); `--demo` starts the demo sample. Until the stores are wired in, Reconnect in the local reducer stands in for `bootstrap()`: it reloads the demo sample while demo mode is on and goes offline otherwise. The demo dispatch itself is planned |
| `Workspace/WorkspaceView.swift` (the rest), `Terminal/TerminalView.swift`, `Keyboard/CommandComposer.swift` | `crates/cmux-remote` | planned (M4) |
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
| Settings test status after reopening | `@State` starts over, and a round trip that finishes later is dropped with the old view | `appear()` clears both status lines; the caller compares `CmuxApp::settings_appearance()` before applying a late round-trip result | egui has no view identity to drop the result for us |
| Workspaces state after reopening | `@State` starts over: the filter, the dialogs, the rename and close in flight, and the error banner. A rename or close that finishes later updates the old view only | `appear()` resets `WorkspacesUi` and `WorkspaceActivity`; the caller compares `CmuxApp::workspaces_appearance()` before applying a late result | Same reason |
| F5 and Ctrl+R | none | **Linux improvement**: refresh the list, the same `RefreshWorkspaces` as pull to refresh. Ignored while a dialog or the drawer is open | Keyboard access on a desktop |
| Escape and Enter | none on iPhone | **Linux improvement**: Escape cancels an alert, the action sheet, or the sheet; Enter in an alert's field confirms it | Keyboard access on a desktop |
| Hover cursor | none | **Linux improvement**: a pointing hand over buttons, cards, tabs, and surface rows | Shows what is clickable on a desktop |
| Accessibility names | SF Symbols name the header buttons; badge text is the label | The header buttons are named "Back" and "Surfaces"; unread badges are status nodes with the iOS label ("3 unread inbox notifications") as name and the shown text ("3", "99+") as value | Painted icons carry no names. The badge keeps both the iOS label and the visible count |
| Accessibility identifiers | `.accessibilityIdentifier` on `DemoModeToggle`, `ReconnectButton`, `LocalNotificationsEnabledToggle` (`SettingsView.swift:48`, `:100`, `:121`), and on `CmuxBootSplash`, `InboxUnreadBadge`, `WorkspaceActionError`, `WorkspaceCard-<id>` | The three Settings identifiers are AccessKit author ids on the same controls. The other four are not carried over yet | AccessKit's author id is the desktop equivalent. The other four are planned with the views' UI tests |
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

## Relay side

Nothing on the Mac changes. The Linux client registers as one more device on the existing relay
(`Sources/RelayServer`, `Sources/RelayCore`), on the same port. `docs/protocol.md` describes the
contract this client relies on.
