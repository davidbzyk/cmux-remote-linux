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
  - The parsed `CellGrid` is rebuilt only when the store's screen epoch changes, when the
    store itself is replaced (reconnect, demo), or on the first sync. A rebuilt grid has a
    fresh selection epoch, so the terminal drops its selection, as a new Swift grid does; a
    `clear` epoch keeps its `Clear` reason. When only the revision or the cursor moves, the
    changed rows and the cursor are applied as a diff, so the epoch and the selection stay.
    Nothing is parsed on a frame where the store did not change.
  - `SurfaceStore::same_store` (new, with a test) tells a replaced store from the old one,
    since a new store's epochs start over.
  - The ACTIVE `UiAction`s map to the calls Swift awaits:
    - `SubscribeSurface`: `SurfaceStore::subscribe`, then `subscribe_finished`
      (`subscribeAndPinToBottom`'s scroll request);
    - `UnsubscribeSurface`: `unsubscribe`, then `unsubscribe_finished`;
    - `RefreshSurfaces`: `WorkspaceStore::refresh_surfaces`, then `surfaces_refreshed`;
    - `SendText`, `SendKey`, `SendOk`: `send_text`, `send_key`, or `send_text("OK")` then
      `send_key(enter)`, then `input_finished`;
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
  - The ACTIVE calls run one at a time, in the order the view queued them, on one lane: a
    worker task that awaits each call before starting the next. Swift's main-actor tasks
    reach the relay in order; tokio tasks do not, and an unsubscribe must land before the
    next subscribe, a key before the next key. Each call runs on its own task, watched with
    `Faults::watch`, so a panic raises the internal-error banner and the lane goes on; the
    worker is watched too. A call that ends without a result reports `internal error`.
  - Results come back through `oneshot`s polled each frame, into the finish seams above.
    Before a result is handled the stores are copied again, so the seams see the store as
    Swift's code after the `await` does. A result is dropped when ACTIVE has appeared again
    since its action was queued (the appearance gate, now with ACTIVE), as SwiftUI drops
    writes to replaced `@State`. What the store itself did (the subscription, the input
    status) stays, since the store outlives the view.
  - Drawer: a pick runs `PickSurface` (select, mark seen) and ACTIVE's `pick_surface`
    (clear the surface error, set the active ids, subscribe and pin to the bottom), in
    `onPick`'s order. The `selectedId` change that follows keeps the picked surface (the
    Swift bug fix from 0004).
  - `--demo` runs ACTIVE on cmux-client's `DemoRpcDispatch` through the same lane: the
    screen arrives through the subscribe hook, sends succeed with the store's `Sent …`
    line, and nothing echoes into the grid.
- **Changed on purpose** (each in `docs/porting-map.md`): the one ACTIVE lane serializes
  calls that Swift lets overlap after they reach the relay in order; the grid is a parsed
  copy of the store's raw rows, kept current with row diffs. Swift bug fixed: a create or
  close that returns after ACTIVE appeared again no longer subscribes the store, which left
  the terminal showing one surface under another's chip.
- **Tests**: wired tests on `cmux_client::testing::FakeRelay`, which gains `push` (with a
  test) to send a frame to the app, and now follows only an accepted `surface.subscribe`
  with the demo screen:
  - opening ACTIVE subscribes and the `screen.full` push paints the rows;
  - a CMD submit records `surface.send_text` then `surface.send_key`;
  - a LIVE key records `surface.send_key`;
  - a `read_text` that returns after a surface switch does not paint;
  - closing the active surface falls back to the next one through the store;
  - the battery badge shows the store's battery;
  - the status line goes Sending…, then Sent, then the failure text;
  - a checksum mismatch asks for `surface.read_text`;
  - a refused subscribe shows the store's error over a blank terminal;
  - a create that returns after ACTIVE appeared again changes nothing.
  - `tests/active.rs` runs on the wired `--demo` app, or on the plain shell where a test
    only checks the queued actions. Unit tests cover the grid sync (rebuild on a new epoch
    or store, a diff that keeps the epoch, no work on an unchanged store) and the battery
    glyph.
- **Out of scope**: the preferred surface set by opening a notification (M5); the artifact
  control and attachments (M6).
