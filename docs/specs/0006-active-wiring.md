# 0006 Wiring ACTIVE to the stores

- **Goal**: the ACTIVE tab runs on the `cmux-client` stores. The terminal paints what
  `SurfaceStore` holds, the battery badge reads `HostStatusStore`, and every ACTIVE action
  reaches its store call through the wiring, on the live relay, the fake relay and `--demo`
  alike. The ACTIVE view model stops keeping copies of store types and store logic.
- **Swift source** (upstream commit `87bf21f`):
  - `ios/CmuxRemote/Workspace/WorkspaceView.swift`: `.task`, the `selectedId` and
    `preferredSurfaceId` `onChange`s, `selectSurface`, `createSurface`, `closeSurface`,
    `switchWorkspace`, `subscribeFirstSurfaceIfNeeded`, `consumePreferredSurfaceIfNeeded`,
    `subscribeAndPinToBottom`, the send functions, and the drawer's `onPick`
  - `ios/CmuxRemote/Workspace/WorkspaceDrawer.swift`: `onPick`
  - `ios/CmuxRemote/Stores/SurfaceStore.swift`, `HostStatusStore.swift`,
    `WorkspaceStore.swift`: the calls the view awaits (already ported in `cmux-client`)
  - `ios/CmuxRemote/Demo/DemoRPCDispatch.swift`: what `--demo` answers
- **Behavior**:
  - Each frame `Wiring::sync` copies the surface store into `ActiveState.surface`: the
    subscribed surface and its workspace, `rev`, `subscription_error` and `input_status`
    (cmux-client's `InputStatus`). The battery is cmux-client's `HostBatteryState`, copied
    from `HostStatusStore`. The battery glyph stays a free function in the app crate.
  - The parsed `CellGrid` is rebuilt only when the store's screen epoch changes, when its
    column count changes, when it has fewer rows than the grid, when the store itself is
    replaced (reconnect, demo), or on the first sync. A rebuilt grid has a fresh selection
    epoch, so the terminal drops its selection, as a new Swift grid does; a `clear` epoch
    keeps its `Clear` reason. When only the revision, the cursor or a longer row list moves,
    the changed rows and the cursor are applied as a diff, so the epoch and the selection
    stay. Nothing is parsed on a frame where the store did not change. A screen the grid
    refuses is not marked shown, so the next frame tries again, and the refusal is logged
    once.
  - `SurfaceStore::same_store` (new, with a test) tells a replaced store from the old one,
    since a new store's epochs start over.
  - The ACTIVE `UiAction`s map to the calls Swift awaits:
    - `SubscribeSurface`: `SurfaceStore::subscribe`, then `subscribe_finished`
      (`subscribeAndPinToBottom`'s scroll request);
    - `UnsubscribeSurface`: `unsubscribe`, then `unsubscribe_finished`;
    - `RefreshSurfaces`: `WorkspaceStore::refresh_surfaces`, then `surfaces_refreshed`;
    - `SendText`, `SendKey`, `SendOk`: `send_text`, `send_key`, or `send_ok` (new: the text
      `OK`, then Enter with its focus once the text is accepted, as one send), then
      `input_finished`;
    - `SubmitCommand`: `submit_command`, then `submit_finished`;
    - `CreateSurface`: `create_surface`, then `surface_created`, which selects the workspace
      in the store (`workspaceStore.selectedId = workspace.id`, no mark-seen) through the
      new `UiAction::SetSelectedWorkspace`;
    - `CloseSurface`: `close_surface`, then `surface_closed`, which reads the store's
      `subscribed` and the refreshed surface list (the chips) to pick the fallback;
    - `RefreshBattery`: `refresh_battery`; the badge reads the store.
  - The input status line, the subscription error, the `read_text` identity check, the
    checksum resync and the resync after a frame the store cannot apply all come from the
    store. The app crate's `SurfaceState`, `TerminalInputStatus`, `HostBatteryState`, the
    status texts and the `read_text` parsing are deleted.
  - The ACTIVE calls follow Swift's concurrency. In Swift each call is its own main-actor
    task: the part before its first `await` runs in the order the view made the calls, and
    the replies are awaited side by side. The surface store's `subscribe`, `unsubscribe`,
    `send_text`, `send_key`, `send_ok` and `submit_command` do that part when the wiring calls them, on
    the UI thread: `subscribe` switches the selection and blanks the old rows
    (`SurfaceStore.swift:30-33`), a send says Sending, and each starts its first request.
    They return the rest as a future, which runs on its own task, watched with
    `Faults::watch`. A key's `surface.focus` and `surface.send_key` are queued together:
    the relay runs one connection's actions in strict FIFO order, each to completion
    (`Sources/RelayServer/WSActionQueue.swift:3`), so focus lands first as Swift's `await`
    has it, and Swift ignores the focus result. Only a submit's or OK's Enter waits for a
    reply, its own text's, and it holds later sends until it has started.
  - Requests reach the relay in the order they were started: `RpcClient::start` (new, with
    tests) queues a request when the call is made, and the queue is written in order.
    Racing subscribes are settled by the store, where the newest selection wins. The workspace
    store's calls and the battery refresh run on their own tasks too.
  - Linux fix: a send's input requests (`surface.send_text`, and `surface.send_key` with its
    `surface.focus`) start only after the previous send's last one has. Swift bug fixed: OK
    is one send, so a key typed while its text is out lands after its Enter, as for a
    submit. In Swift a text typed after a key can reach the
    relay while the key waits for its focus reply, and land first.
  - A call that panics raises the internal-error banner and ends that call alone. Its
    result is the banner's message ("internal error: <what> stopped unexpectedly. Restart
    cmux-remote."); a subscribe that panicked shows it where the surface errors go. A send
    that stops before it ends leaves the status line on a failure, not Sending….
  - Results come back through `oneshot`s polled each frame, into the finish seams above.
    Before a result is handled the stores are copied again, so the seams see the store as
    Swift's code after the `await` does. A result is dropped when ACTIVE has appeared again
    since its action was queued (the appearance gate, now with ACTIVE), as SwiftUI drops
    writes to replaced `@State`. What the store itself did (the subscription, the input
    status) stays, since the store outlives the view. A close is kept past the
    reappearance: the new view's first-surface pick skips the surface being closed, and a
    close that returns to a gone view moves a store still on the closed surface, and the new
    view, to the fallback.
  - Drawer: a pick runs `PickSurface` (select, mark seen) and ACTIVE's `pick_surface`
    (clear the surface error, set the active ids, subscribe and pin to the bottom), in
    `onPick`'s order. The `selectedId` change that follows keeps the picked surface (the
    Swift bug fix from 0004).
  - `--demo` runs ACTIVE on cmux-client's `DemoRpcDispatch` through the same wiring: the
    screen arrives through the subscribe hook, sends succeed with the store's `Sent …`
    line, and nothing echoes into the grid.
- **Changed on purpose** (each in `docs/porting-map.md`): input requests keep the order
  they were typed in, across sends; the grid is a parsed copy of the store's raw rows, kept
  current with row diffs. Swift bug fixed: a create that returns after ACTIVE appeared
  again no longer subscribes the store, and a close that does leaves the store and the new
  view on the same live surface; Swift left the terminal showing one surface under
  another's chip.
- **Tests**: wired tests on `cmux_client::testing::FakeRelay`, which gains `push` (with a
  test) to send a frame to the app and `answer` (with a test) to set a method's result, and
  now follows only an accepted `surface.subscribe` with the demo screen:
  - opening ACTIVE subscribes and the `screen.full` push paints the rows;
  - a CMD submit records `surface.send_text` then `surface.send_key`;
  - a LIVE key records `surface.focus` then `surface.send_key`;
  - a second key reaches the relay, after the first, while the first one's reply is held;
  - a chip switch blanks the old rows at once, while another call is out;
  - a `read_text` that returns after a surface switch does not paint;
  - the OK key sends `OK`, then Enter, and stops after a failed send;
  - closing the active surface falls back to the next one through the store, and closing
    the middle one shows the next, not the first one left;
  - a screen push that changes nothing keeps the terminal's selection;
  - the battery badge shows the store's battery, and a tap shows a new level;
  - only the saved demo flag shows the `DEMO` badge, not `--demo`;
  - the status line goes Sending…, then Sent, then the failure text;
  - a checksum mismatch asks for `surface.read_text`;
  - a refused subscribe shows the store's error over a blank terminal;
  - a create that returns after ACTIVE appeared again changes nothing;
  - a close that returns after ACTIVE appeared again leaves a live surface with its chip.
  - `tests/active.rs` runs on the wired `--demo` app: the layout, composer, chips, LIVE
    field, paste key, selection, drawer and back. The tests that only check the actions a
    view queues run on the plain shell with nothing answering: the LIVE key sends, the
    paste timing, the battery tap and the internal error banner. Unit tests cover the grid
    sync (rebuild on a new epoch or store, a diff that keeps the epoch, no work on an
    unchanged store) and the battery glyph.
- **Out of scope**: the preferred surface set by opening a notification (M5); the artifact
  control and attachments (M6).
