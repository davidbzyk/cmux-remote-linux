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
| `Terminal/TerminalSelection*.swift`, `TerminalTextRange.swift` | `crates/cmux-term` (`selection`, `reducer`, `controller`, `geometry`) | done for the model, reducer, controller, gesture policy, and overlay geometry; tests from `TerminalSelectionTests`, `TerminalSelectionGeometryTests`, `TerminalSelectionReducerTests`, and the logic parts of `TerminalViewTests`. Not ported: the clipboard and haptics seams (`TerminalClipboardWriting`, `SystemTerminalClipboard`, `TerminalSelectionFeedbackProviding`); the app puts copied text on the clipboard through egui. `TerminalSelectionActionControls` is in `views::terminal` (M4) |
| `Terminal/TerminalFontMetrics.swift` (cell and line arithmetic), and from `Terminal/TerminalView.swift`: `TerminalGlyph`, the color mapping and 256-color palette, `TerminalLayoutPolicy`, the cursor bounds, the font-size range, and the content-size arithmetic | `crates/cmux-term` (`policy`, `glyph`, `color`) | done; the drawing and gestures stay with the view (M4) |
| `Network/EndpointPolicy.swift` | `crates/cmux-client` | planned (M2) |
| `Network/AuthClient.swift`, `RelayCredentialRetrier.swift` | `crates/cmux-client` | planned (M2) |
| `Network/WSClient*.swift`, `URLSessionWebSocket*.swift`, `LiveRelaySession.swift`, `RPCClient.swift` | `crates/cmux-client` (tokio-tungstenite) | planned (M2) |
| `Storage/Keychain.swift` | `crates/cmux-client` (Secret Service through `keyring`, `0600` file fallback) | planned (M2) |
| `Stores/WorkspaceStore.swift`, `SurfaceStore.swift`, `HostStatusStore.swift`, `RPCDecoding.swift` | `crates/cmux-client` | planned (M2) |
| `UI/CmuxTheme.swift`, `UI/SplashView.swift` | `crates/cmux-remote` (`theme`, `fonts`, `anim`, `views::splash`) | done (M3): every token and text style, splash timing, text, and dissolve curve; tests in `theme`, `anim`, `views::splash`, `tests/shell.rs` |
| `CmuxRemoteApp.swift`, `ContentView.swift` | `crates/cmux-remote` (`app`, `cli`, `views::tab_bar`, `layout`) | partial (M3): window, splash gate with the content building underneath, tab routing, floating tab bar with its spring, sliding highlight, crossfade and slide-out, badge cap, size classes; tests in `tests/shell.rs` (from `testTabsExistAfterConnect`) and `views::tab_bar`. Store creation and notification routing (M5) are left |
| `Settings/SettingsView.swift`, `Workspace/WorkspaceListView.swift`, `Workspace/WorkspaceDrawer.swift` | `crates/cmux-remote` (`views::settings`, `views::workspaces`, `views::dialogs`, `views::drawer`, `view_model`) | partial (M3): views render from `view_model` and emit `UiAction`, including pull to refresh, the alerts, the action sheet, and the sheet with its detents; tests in `tests/shell.rs`. Wiring to the `cmux-client` stores and persisting settings are left |
| `Workspace/WorkspaceView.swift` | `crates/cmux-remote` (`active_state` for the store-owned state, the `@State` that store results update, and the flows; `views::active` for the header, chips, battery badge, close dialog, and layout; `views::accessory` for `terminalAccessory`, the composer, the controls, the feedback line, and the shortcut keys) | done (M4): tests in `active_state`, `views::accessory`, and `tests/active.rs` (from `WorkspaceAccessoryLayoutUITests` and `SmokeUITests`). The artifact control and the attachment buttons are drawn as disabled placeholders with Swift's icons (M6); the preferred surface set by an inbox open is M5 |
| `Demo/DemoContent.swift` | `crates/cmux-remote` (`sample`, `sample::screens`) | partial (M4): demo workspaces, surfaces, the terminal screens, and the selection fixture, with a local reducer standing in for the stores |
| `Demo/DemoRPCDispatch.swift`, `OfflineRPCDispatch.swift`, `FakeRPCDispatch.swift` | `crates/cmux-remote` (`--demo`, `sample`) | partial (M3): a plain launch starts offline with demo mode off (`cmux.demoMode` defaults to false); `--demo` starts the demo sample. Until the stores are wired in, Reconnect in the local reducer stands in for `bootstrap()`: it reloads the demo sample while demo mode is on and goes offline otherwise. The local reducer answers ACTIVE's sends and surface calls as `DemoRPCDispatch` does: each send succeeds with its `Sent …` line and the grid does not echo it |
| `Terminal/TerminalView.swift` (the canvas, scrolling, zoom, gestures, epoch bridges), `Terminal/TerminalSelectionActionControls.swift` | `crates/cmux-remote` (`views::terminal`) | done (M4): tests in `views::terminal` and `tests/active.rs` (from `TerminalSelectionUITests`) |
| `Keyboard/CommandComposer.swift` | `crates/cmux-remote` (`composer`, plus `views::passthrough` for the physical keyboard in LIVE mode) | done (M4): tests from `CommandComposerTests` in `composer` |
| `Stores/NotificationStore.swift`, `Notifications/NotificationCenterView.swift`, `Notifications/LocalNotificationPresenter.swift` | `crates/cmux-client` + `crates/cmux-remote` (D-Bus via `notify-rust`) | planned (M5) |
| `Stores/Attachment*.swift`, `Workspace/Attachment*.swift`, `Workspace/ShellPathQuoter.swift`, `Stores/RemoteFileFeatureCoordinator.swift` | `crates/cmux-client` + `crates/cmux-remote` | planned (M6) |
| `Stores/TerminalArtifact*.swift`, `Terminal/TerminalArtifact*.swift` | `crates/cmux-client` + `crates/cmux-remote` | planned (M6) |
| `Notifications/RemoteNotificationRegistrar.swift` | not ported | APNs is iOS only |
| `Security/HardeningCheck.swift` | not ported | iOS jailbreak and debugger checks |
| `Terminal/SystemTerminalSelectionFeedback.swift` | not ported | It plays a haptic and posts a VoiceOver announcement ("Terminal selection started", "Terminal selection copied") and draws nothing. A desktop has no haptics, and egui 0.37 has no call to post an announcement, so neither is ported. See the Copy row below |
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
| 6 | **The canvas is clipped at `MAX_COLUMNS`.** `content_columns` caps its result at `MAX_COLUMNS` (2,048), where Swift's `contentColumns` is uncapped. Columns past the cap are not drawn, nor is a cursor past them, but selection and copy still cover the whole row. The ACTIVE canvas takes its column count from `content_columns` (`views::terminal::show`; `tests/terminal.rs`: `the_canvas_is_capped_at_max_columns`). | safety guard |
| 7 | **Overlay frames skip a missing row.** `OverlayGeometry::frames_with_origin` skips a row index the snapshot does not have, where Swift indexes `rows[rowIndex]` and traps (`TerminalSelectionOverlayGeometry.swift:14`). | safety guard |
| 8 | **`SelectionRow::clamped_canonical_column` saturates** its distance arithmetic, where Swift traps on overflow. Only hand-built spans near `i64::MIN` or `i64::MAX` reach it. | safety guard |
| 9 | **`Debug` output leaves terminal text out.** Every type that holds row text reports only its size, so a stray `{:?}` in a log or an error cannot leak terminal contents. | safety guard |
| 10 | **Parsed cells are not stored.** iOS keeps the cells, the raw row, and the render row for every row. The port keeps the raw and render rows, and `CellGrid::cells` re-parses on demand. | efficiency |
| 11 | **The widest row comes from a width map.** Swift rescans every row, but only when the widest one shrinks. The port counts rows per width in a `BTreeMap`, so each row write costs O(log n). `max_rendered_columns` returns the same value. | efficiency |
| 12 | **Repeated clears in one diff batch blank only the rows written since the last clear.** Every other row is already blank, so the grid ends exactly as after Swift's full clears, and a batch costs time linear in its length plus one pass over the rows. | efficiency |
| 13 | **No clipboard or haptics seams.** `SelectionController::copy_selection` returns a `CopyOutcome`: the text for the app to put on the clipboard and `SelectionFeedback::CopyCompleted`, which iOS plays on every copy. The accessibility copy action returns `AccessibilityOutcome::Copied` with the same `CopyOutcome`. The other haptic moments come back as `SelectionFeedback`. The app puts the text on egui's clipboard and drops the feedback (see the Copy row below). | platform |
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

### Notes from M3, resolved in M4

- `TerminalGlyph` appends VARIATION SELECTOR-15 to symbol-range scalars in the run text. The
  M4 canvas drops it at draw time, since egui's fonts have no presentation selectors.
- The default background is not painted, as on iOS.
- The three `onChange` bridges in `TerminalView.swift:174-183` run in `TerminalUi::bridge_epochs`,
  in Swift's order: epoch, surface, revision.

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
| Software keyboard | Focus raises the keyboard. While a field has focus (`keyboardControlsActive`, `WorkspaceView.swift:45`) the terminal's top inset drops the header height (`WorkspaceView.swift:50-52`) and its bottom inset shrinks by 112 pt (`:46`, `:49`), so the terminal runs under the header, which stays put with the chips; the iPad keeps a deck clearance | No software keyboard: the insets and the header stay put whatever has focus | A desktop has a physical keyboard, and focus in a field is the normal state |
| Focus after a send | `submitCommand` and its key paths call `dismissKeyboard()` (`WorkspaceView.swift:648-673`) | The CMD field keeps focus after Enter or the submit button. A click on any deck control hands focus back to the field that had it; only the dismiss key drops it | "Sending a shortcut must preserve keyboard focus" (`WorkspaceAccessoryLayoutUITests`). On iOS deck buttons never take first responder; in egui a click elsewhere takes focus, so the deck gives it back. Dropping focus after each command would make the user click the field again |
| `isPad` | `UIDevice.current.userInterfaceIdiom == .pad`, for the 14-key deck and the terminal's default font size (11 pt on an iPad, 8 pt otherwise, `TerminalView.swift:7-8`, `:21`) | The regular size class. The font size follows the size class when the terminal is first drawn; a later resize keeps it, as the `@State` does on iOS | A window has no device idiom. The 14-key deck still needs a window at least 700 pt wide and wider than tall (`WorkspaceAccessoryLayout::resolve`) |
| Shortcut rows with attachments | The two shortcut rows hide while attachments are queued (`if attachmentStore.items.isEmpty`, `WorkspaceView.swift:329`) | Always shown | planned (M6): no attachments exist until M6 |
| Accessory and header heights | `.readHeight` reports each height one pass late, starting at 128 and 172 pt | Computed from the same layout before drawing | egui lays out in one pass; there is no first frame with a stale inset |
| Stacked control row | 336 pt of fixed controls | The row shrinks evenly below 336 pt of panel width (`views::accessory::control_scale`) | **Safety guard**: a window narrower than an iPhone would push the submit button out of the panel |
| Enter in CMD mode | The software keyboard's return key submits (`onSubmit`) | Enter submits; Shift+Enter starts a new line | **Linux improvement**: a multi-line draft needs a newline key on a desktop. The submitted line is the same `submitCommand` text |
| LIVE input | The software keyboard sends text, return, and backspace through the translator | **Linux improvement**: with the LIVE field focused, the physical keyboard passes through (`views::passthrough`): Enter, Tab, Escape, Backspace, Delete, Home, End, Page Up and Down, and the arrows, plain or with Ctrl, Alt, and Shift; a letter or a digit with Ctrl or Alt (`ctrl+1`). Ctrl+C and Ctrl+X send `ctrl+c` and `ctrl+x`, Ctrl+V and IME commits send their text, Hangul text is sent as the input method commits it (iOS never sends it; see Swift bugs fixed), and the text event an Alt+letter or Alt+digit press also makes is dropped. Plain Shift+Escape leaves the field; with Ctrl or Alt added it is sent. A key the relay has no name for is not sent, and the status line says "Not sent: " and the combination (`f5`, `ctrl++`): the relay's `KeyEncoder` (`Sources/SharedKit/KeyEncoder.swift`) has no function keys or Insert, and it joins modifiers with `+`, so Ctrl with `+` cannot be split back. Whether cmux accepts `ctrl+<digit>` is not verified against a live Mac (`views::passthrough` tests; `tests/active.rs`: `live_keys_are_each_sent_once`, `live_keys_the_relay_cannot_name_say_they_were_not_sent`) | A terminal needs Escape, arrows, and control keys, which iOS reaches through the shortcut keys only |
| LIVE deletions and redaction | `interpretDeletion(count:)` builds `count` Backspace keys (`CommandComposer.swift:145-148`) | **Safety guard**: at most `composer::MAX_DELETIONS` (200), the relay's per-second limit for `surface.` calls (`Sources/RelayCore/RateLimiter.swift:25`). Typed text travels in `TypedText`, whose field is private and whose `Debug` prints only its length; `ActiveState`'s `Debug` output carries no rows, draft, history or echo | A huge count could exhaust memory; the relay would refuse the keys past its limit anyway (`composer` and `active_state` tests: `debug_output_has_no_rows_or_typed_text`) |
| Paste key | `composer.paste(UIPasteboard.general.string)` (`WorkspaceView.swift:643-645`), synchronous | `ViewportCommand::RequestPaste`. eframe reads the clipboard synchronously after the frame and pushes the text as a paste event on the next frame, or pushes nothing when the clipboard is empty or holds no text, so the answer comes on the next frame or never. The text goes into the draft, as in Swift, in CMD and LIVE mode alike. **Safety guard**: while the request is open, every paste event goes into the draft and none reaches the LIVE field, including in the frame the input mode or surface changes: the paste is taken before that change ends the request. The 1 s wait is only a bound: when it runs out the request ends and the status line says "Clipboard did not return text", where Swift's `paste(nil)` shows nothing. A paste after that is the user's own Ctrl+V and is routed normally, so in LIVE it sends | egui reads the clipboard after the frame, not inside the button action. Without the guard, a paste arriving in the frame the surface changed reached the new surface's LIVE field, where its line breaks become Enter keys in the remote shell (`tests/active.rs`: `a_paste_in_the_frame_the_surface_changes_goes_to_the_draft`, `a_mode_change_ends_a_paste_request`, `after_the_paste_wait_a_live_paste_sends`) |
| Zoom | Pinch on the terminal, 8 to 32 pt (`TerminalView.swift:184-203`): the gesture's first change calls `pinchBegan()` and notes the font size; each change sets the size to that anchor times the gesture's magnification, clamped | **Linux improvement**: Ctrl+wheel and touchpad pinch, with the same anchored arithmetic and clamp (`TerminalUi::zoom`). egui reports neither event with an end, so a gesture ends after 0.3 s with no zoom event (`ZOOM_QUIET_SECS`), and the next event starts a new gesture at the size then. A factor that is not finite and positive is ignored (**safety guard**) | A mouse has no pinch. The quiet period stands in for `onEnded` |
| Copy | `UIPasteboard.general.string = text`, then the `.copyCompleted` haptic and announcement (`SystemTerminalSelectionFeedback.swift`), with no visual feedback | `ctx.copy_text`: egui's clipboard, so the app has one clipboard owner (`views::terminal`). Nothing is drawn, as in Swift. **Linux limit**: a clipboard write can fail on Linux (no clipboard manager, a lost Wayland or X11 connection) where a `UIPasteboard` write cannot; egui-winit logs the failure and the app shows nothing. The haptic and the announcement are not ported | Keeping egui's clipboard leaves one owner of the X11 or Wayland selection in the app. egui-winit's failure message lands in the app's logger (installed by the wiring branch; not on this branch) (`tests/active.rs`: `copy_puts_the_selection_on_the_clipboard_and_paste_reads_it_back`) |
| Scroll to bottom | `withAnimation(.spring(response: 0.25, dampingFraction: 0.9))` around `verticalScroll.scrollTo(.bottom)` (`TerminalView.swift:145-147`) | Animated with egui's scroll animation, an ease in and out over `SCROLL_TO_BOTTOM_SECS` (0.25 s); only the vertical offset moves, to the bottom anchor below the padding | egui has no spring animation. The timing matches the spring's response; the curve does not overshoot, and with 0.9 damping neither does Swift's by much (`tests/terminal.rs`: `scrolling_to_the_bottom_is_animated`) |
| Terminal scrolling | A touch drag scrolls; a long press selects | The wheel and the touchpad scroll; a mouse drag neither scrolls nor selects; on a touch-screen PC a finger drag scrolls (egui's `DragScroll::OnTouch`); a long press selects, as on iOS | egui scrolls by drag on touch screens only. Selection keeps the iOS long press |
| Scanlines | `cmuxScanlines` (`UI/CmuxShaders.metal:13-30`, defaults at `UI/CmuxTheme.swift:202`) darkens by 18% of a sine band, `max(0, sin(y·π/2.5))`, and shifts red and blue by 0.4 pt | Stripes in `TERMINAL_SCANLINE` (black at 11.46%, 0.18 × 2/π, the band's mean darkness over its darkened half), every 5 pt; no color shift | egui has no per-pixel shaders. Not measured against a capture |
| VS-15 | Drawn with the run text | Dropped at draw time | egui's fonts have no presentation selectors |
| M6 placeholders | `TerminalArtifactControlSlot` (`photo.stack`, muted while it cannot present, `TerminalArtifactControlSlot.swift:135-149`), `AttachmentPicker` (`paperclip` in ink, 0.55 opacity while disabled, `AttachmentPicker.swift:14-29`), `PhotoAttachButton` (`photo.badge.plus` in ink, enabled unless busy, `PhotoAttachButton.swift:11-31`); all on `surfaceRaised` with a `divider` border | The same icons, fill, and border, disabled, with "(planned)" in the accessibility label. The files button is muted, as Swift draws it for a relay without terminal artifacts. The paperclip is at 0.55 opacity (`ATTACHMENT_DISABLED_OPACITY`). **Temporary**: the photo button is dimmed to 0.55 too, until M6 gives it an action, and then shows as Swift shows it | The photo button works on iOS; here it does nothing yet, so it must not look enabled (`tests/active.rs`: `the_planned_attachment_controls_show_their_icons`) |
| Glyph placement | Each run is one `Text`, clipped to the run's frame (`TerminalView.swift:288-304`) | **Linux improvement**: a run is one galley while its laid-out width is within 0.1 pt of `columns × cell width`; otherwise each grapheme is placed inside the same clipped frame at the column where it starts, the sum of the columns before it (`views::terminal::grapheme_columns`). A grapheme takes the columns of its scalars as the run was laid out: none for a zero-width scalar, one for each other scalar, since a run of several columns merges only one-column cells. So the flag `🇺🇸` takes two columns, and a wide scalar a producer span narrowed to one column takes one. A wide glyph's run, or a run whose text does not add up to its columns, stays one galley | The bundled fonts lack `⎿` (U+23BF), `✓` (U+2713) and, in Geist Mono, `❯` (U+276F). egui draws them from a fallback font with another advance, which pushed the rest of the run off its columns and cut its last letter at the clip ("Read 218 line"). Text the fonts hold lays out within 0.02 pt of its columns, so it keeps the single galley. Placing by grapheme count put the `a` of `🇺🇸a` plus a zero-width space on the flag (`tests/terminal.rs`: `glyphs_the_fonts_lack_keep_their_columns`, `a_grapheme_of_several_columns_keeps_the_next_glyph_off_it`) |
| Not ported | UIKit gesture arbitration between scroll, long press, and pinch; the custom accessibility actions (select all, escape); the composer history UI | n/a | The arbitration is UIKit plumbing. The accessibility actions need AccessKit action handling, and the history UI has no Swift view at `87bf21f`; both are not built |
| Selection UI tests | `TerminalSelectionUITests.swift` | Ported in `tests/active.rs` on the demo's Selection Lab fixture: the long press (`a_long_press_drag_shows_the_copy_control`), the exact copy and paste-back (`copy_puts_the_selection_on_the_clipboard_and_paste_reads_it_back`, "COPY A  \n한글界\nCOPY B  "), the reverse drag ("COP"), cancel, zoom, the viewport edges, and the desktop part of the rotation test as a window resize (`a_resize_keeps_selection_and_copy_working`). The two short swipes became wheel and touchpad scrolls (`a_vertical_scroll_…`, `a_horizontal_scroll_…`), since egui drag-scrolls only on a touch screen. **Dropped**: the rotation itself and the extra-extra-extra-large content size (a desktop window has no orientation and egui no Dynamic Type), the accessibility select-all and copy actions in that test (see Not ported), `testScrollThenLongPressAfterDeceleration` (egui's wheel scroll has no momentum phase to wait out), the iPad landscape variant (the regular-width layout is covered by the resize test), and the pixel counts of `testStyledBlockColorAndCopy` (the GPU snapshots in `tests/snapshots.rs` cover the colors) | The parts with a desktop analogue are ported; the rest test UIKit behavior a desktop does not have |
| Demo terminal | `DemoRPCDispatch` creates surfaces with random UUIDs | Created surface ids count up (`SF-DEMO-NEW-1`, …) | Deterministic tests |
| Fonts in tests | n/a | The kittest harnesses draw glyphs the bundled fonts lack as tofu (`tests/shell.rs`, `tests/active.rs`) or with system fonts (`tests/snapshots.rs`); `tests/fonts.rs` checks that the ACTIVE chrome needs no system font except `↯` (battery charging) and `␠` (live echo) | The demo rows hold box-drawing and Hangul text. The app itself always has the system fallback |
| ACTIVE accessibility identifiers | `.accessibilityIdentifier` on the header, chips, terminal, deck, and keys | The same identifiers as AccessKit author ids, and the viewport's value (the first six rows with text, or the selection summary) | Lets the kittest ports find controls by the iOS names. The value is accessibility output, as on iOS, never a log |
| INBOX | `NotificationCenterView` | `[ inbox arrives in M5 ]` with the unread count | planned (M5) |
| `--` in Geist Mono | CoreText applies the font's ligature with its kerning | egui applies the pair kerning without the ligature, so in "serve --config" the dashes slide over the space | egui does no text shaping. Not fixed in M3 |

### Swift bugs fixed in `cmux-remote`

Each fix has a test. Design choices stay as Swift has them, even where the port would choose
differently.

| Swift | Bug | Fix | Test |
|---|---|---|---|
| `ContentView.swift:58` | `.offset(y: 14)` moves the tab bar 14 pt down whatever the bottom inset, so on a device without a home indicator (inset 0) the bottom 14 pt of the bar are off screen | The offset is clamped to the inset; no current size class yields 0, so this guards a future change | `views::tab_bar::tests::offset_is_clamped_to_the_inset` |
| `SettingsView.swift:55`, `:70`, and `:106` | The design is always dark, but the app never sets `preferredColorScheme`, so system controls follow the device. In the light appearance the stepper's `−` and `+` are black on the dark panel and the host placeholder is dark grey on the sunken field. The upstream iPad screenshot `docs/launch-assets/screenshots/app-store-ipad-13/03-ipad-settings.png` shows both | System controls take their dark appearance colors: stepper glyphs `SYSTEM_LABEL`, placeholders `SYSTEM_PLACEHOLDER`, the switch track `SYSTEM_FILL`, and the alert and action sheet fill `SYSTEM_ALERT_FILL` with `SYSTEM_LABEL` titles; the sheet title is `SYSTEM_LABEL` too. How Swift renders alerts and sheets in the light appearance is not verified from a capture | `widgets::tests::system_controls_are_readable_on_the_dark_surfaces`; `tests/shell.rs`: `system_controls_use_the_dark_tokens` |
| `WorkspaceView.swift:149-153` and `:866-871` | Picking a surface of another workspace in the drawer sets `selectedId`, whose `onChange` runs `switchWorkspace`, and that subscribes the new workspace's first surface: the picked surface is lost | `ActiveState::pick_surface` subscribes the picked surface and makes its workspace the shown one, so the `selectedId` change that follows finds nothing to switch | `active_state`: `a_drawer_pick_in_another_workspace_keeps_the_picked_surface`; `tests/active.rs`: `a_drawer_pick_in_another_workspace_shows_the_picked_surface` |
| `WorkspaceView.swift:1370-1386`, `Keyboard/CommandComposer.swift:150-152` | **For Dave to confirm.** In LIVE mode `shouldUseLocalEditing` returns true while the field or the typed text holds Hangul, so the text view keeps it, and nothing sends it later: Hangul typed in LIVE never reaches the terminal | LIVE sends Hangul as the desktop input method commits it, through `ActiveState::live_text` without the translator. This assumes iOS meant to hold Hangul only while it composes; if it meant never to send Hangul in LIVE, this row is a difference instead of a fix | `tests/active.rs`: `live_input_sends_committed_hangul` |
| `WorkspaceListView.swift:94` | `newName = ""` runs only after `store.create` returns. Reopening New Workspace during a slow create shows the old name, and the late clear wipes what was typed | The name is cleared on Create | `tests/shell.rs`: `the_new_workspace_field_is_empty_when_reopened_after_create` |

## Relay side

Nothing on the Mac changes. The Linux client registers as one more device on the existing relay
(`Sources/RelayServer`, `Sources/RelayCore`), on the same port. `docs/protocol.md` describes the
contract this client relies on.
