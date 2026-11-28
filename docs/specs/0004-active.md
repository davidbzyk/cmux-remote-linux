# 0004 ACTIVE view

- **Goal**: the ACTIVE tab shows the subscribed cmux terminal and lets the user type into
  it: the header with the surface chips and the battery badge, the terminal canvas with
  selection and copy, and the command deck with CMD and LIVE input. `--demo` shows a working
  terminal. Views still never call the network: they push `UiAction` values.
- **Swift source** (upstream commit `87bf21f`):
  - `ios/CmuxRemote/Workspace/WorkspaceView.swift`: header, chips, battery badge, accessory
    layout and deck, focus and send logic, surface create, close and switch flows
  - `ios/CmuxRemote/Terminal/TerminalView.swift`: canvas, scrolling, zoom, selection
    gestures, epoch bridges
  - `ios/CmuxRemote/Terminal/TerminalSelectionActionControls.swift`
  - `ios/CmuxRemote/Keyboard/CommandComposer.swift`: composer, history, live translator
  - `ios/CmuxRemote/Stores/SurfaceStore.swift` and `HostStatusStore.swift`: the input status
    text and the battery state the view reads
  - `ios/CmuxRemote/Demo/DemoRPCDispatch.swift` and `DemoContent.swift`: the demo terminal
- **Behavior**:
  - View logic maps 1:1 to Swift: chip rules (close only with more than one surface, busy
    opacity), the fallback surface after a close, the input feedback precedence
    (subscription error, then composer error, then input status), the live echo (48
    characters, `␠ ⌫ ↵ ⇥ esc`), composer history (80 entries, skipping only a repeat of the last entry), the
    one-shot modifier (ported, though nothing arms it on either side at `87bf21f`, so it is
    unreachable in both apps), the battery icon and text, the inset arithmetic, and every label, identifier
    and accessibility text.
  - State is split as in Swift. `ActiveState` in the view model holds what the stores own
    (subscribed surface, `CellGrid`, revision, input status, subscription error, battery) and
    the view's `@State` that store results update (active workspace and surface, composer,
    input mode, live echo, scroll request, surface action in flight and its error). The
    `@State` part starts fresh each time ACTIVE appears, as SwiftUI rebuilds the view.
    Focus, zoom, scroll offset and the selection controller live in the egui view. Since
    0006 the store-owned part is a per-frame copy of the `cmux-client` stores.
  - Store calls are new `UiAction` variants appended to the enum. Methods on `ActiveState`
    take store results and return the follow-up actions, so the flows (subscribe the first
    surface, consume the preferred surface, create, close, switch workspace) stay testable.
  - Epoch bridges: a new grid epoch, a new subscribed surface, and a new revision reach the
    selection controller as in `TerminalView.swift:174-183`.
  - The canvas skips default backgrounds, drops VS-15 at draw time, draws selection frames,
    underline, the cursor at 85% green, and handles. The CRT scanline darkening is painted as
    stripes; the 0.4 pt colour shift is not reproduced.
  - The deck layout uses `WorkspaceAccessoryLayout.resolve` with `isPad` = regular size class:
    the 14-key deck needs a window at least 700 pt wide and wider than tall.
  - Demo mode answers as `DemoRPCDispatch` does: sends succeed and show `› Sent …`, and the
    grid does not echo typed text. Demo screens drop personal data (`you@my-mac`,
    `100.x.y.z`). Since 0006 the answers come from `cmux-client`'s `DemoRpcDispatch`
    through the stores.
- **Changed on purpose** (each row is in `docs/porting-map.md`):
  - No software keyboard: the keyboard height is 0, and focus no longer moves the terminal
    insets. On iOS focus moves only the terminal's insets; the header and the chips stay.
  - Desktop input: LIVE mode passes the physical keyboard through (text, Enter, Backspace,
    Tab, Esc, arrows, Home, End, Page Up and Down, Delete, and Ctrl, Alt or Shift with a
    letter or one of those keys). Shift+Esc leaves the field. Ctrl+C, Ctrl+X and Ctrl+V send
    `ctrl+c`, `ctrl+x` and the clipboard text. Combos whose name `KeyEncoder` cannot encode
    unambiguously, such as Ctrl with `+`, are not sent. Enter submits in CMD mode.
  - Ctrl+wheel and touchpad pinch zoom in place of the pinch gesture, with the same 8-32 pt
    clamp. The paste button reads the clipboard through egui.
  - Focus stays in the field after a send: Enter and the submit button keep it, and a click
    on a deck control hands it back (on iOS deck buttons never take first responder). Only
    the dismiss key drops it.
  - The wheel and the touchpad scroll the terminal; a mouse drag neither scrolls nor selects,
    a finger drag on a touch screen scrolls, and a long press selects as on iOS. Scroll to bottom moves only the vertical offset.
  - Swift bug fixed: picking a surface of another workspace in the drawer lands on that
    workspace's first surface, because the `selectedId` change runs `switchWorkspace`.
- **Tests**: `CommandComposerTests` (composer, translator, accessory layout vectors), the
  view parts of `TerminalViewTests` (control sizes, symbol clamp, opaque viewport, canvas
  pixels), and kittest versions of `WorkspaceAccessoryLayoutUITests`, the ACTIVE parts of
  `SmokeUITests`, and the selection lifecycle of `TerminalSelectionUITests`. New tests cover
  the battery, the fallback surface, the flows, the epoch bridges, keyboard passthrough, the
  drawer fix, and redacted `Debug` output. Snapshots of ACTIVE in both size classes, in CMD and
  LIVE mode, are ignored by default.
- **Out of scope**: the artifact control slot and attachments (M6; placeholders sit where
  Swift puts them), the inbox and notification opens that set the preferred surface (M5), the
  UIKit gesture arbitration, and wiring the M2 stores (done in
  [0006](0006-active-wiring.md)).
