# 0003 App shell

- **Goal**: open a native window that looks like the iOS app: the theme, fonts, boot splash,
  floating tab bar, Settings screen, and Workspaces list. Screens render from plain view-state
  structs, so the `cmux-client` stores can be wired in later by mapping their snapshots.
- **Swift source** (upstream commit `87bf21f`):
  - `ios/CmuxRemote/UI/CmuxTheme.swift`: color tokens, fonts, `cmuxDisplay` and `cmuxMono`,
    card and hairline styles, `CmuxRule`, `CmuxChip`
  - `ios/CmuxRemote/UI/SplashView.swift`: boot splash
  - `ios/CmuxRemote/ContentView.swift`: tab routing and `FloatingTabBar`
  - `ios/CmuxRemote/Settings/SettingsView.swift`
  - `ios/CmuxRemote/Workspace/WorkspaceListView.swift`
  - `ios/CmuxRemote/Workspace/WorkspaceDrawer.swift`
  - `ios/CmuxRemote/CmuxRemoteApp.swift`: `--cmux-skip-splash` and `CMUX_SKIP_SPLASH`
- **Behavior**:
  - View logic maps 1:1 to Swift: when things show or hide, badge rules, validation, the text
    of each state, the order of actions, and the layout and size calculations. The look
    follows iOS in the dark appearance.
  - The theme ports every color token and both type styles. Display text is Departure Mono
    with 0.4 pt letter spacing; body text is Geist Mono in Regular, Medium, and Bold. Sizes map
    one to one from iOS points to egui points. iOS system colors (labels, fills, separator,
    system blue and red) are tokens too, for the system controls.
  - Fonts are bundled with `include_bytes!`. Characters they lack (Korean, CJK, emoji) come
    from the system font fallback at run time. egui's own bundled fonts are not used.
  - SF Symbols have no Linux equivalent. Each icon the ported views use is drawn as a small
    vector shape in the theme colors.
  - The splash reveals one line every 110 ms, waits 420 ms after READY, fades for 180 ms with
    an ease-out curve, and blinks its caret every 380 ms. The screens build underneath it, so
    the list's first refresh runs at launch. The content then fades in over 0.22 s.
    `--cmux-skip-splash` or `CMUX_SKIP_SPLASH=1` skips it.
  - The tab bar has four tabs (WORKSPACES, ACTIVE, INBOX, SETTINGS), shows the inbox unread
    count capped at `99+`, and is hidden while ACTIVE is shown. It sits where iOS puts it: 20
    pt from the sides, pushed 14 pt into a 34 pt (compact) or 20 pt (regular) bottom inset. A
    tap on the bar animates with `spring(response: 0.32, dampingFraction: 0.86)`: the highlight
    slides, the screens crossfade, and picking ACTIVE slides the bar away. Opening a workspace
    and going back switch at once, as in Swift. A screen that appears again starts fresh.
  - Workspaces: title, connection subtitle and dot, `/ filter…` (case-insensitive substring),
    one card per workspace with index, surface count, unread badge, selection arrow, rename and
    close buttons with a spinner while busy, the action error banner, the empty state, pull to
    refresh, and the New and Rename alerts and the Close action sheet.
  - Settings: tutorial, demo mode (toggles and reconnects), Mac connection (host and port
    stored as they change, port stepper 1024-65535, status, SAVE AND RECONNECT), notifications
    (switch, test notification with local and round-trip status), and UNPAIR THIS DEVICE.
  - ACTIVE shows the first header row: back, the workspace pill, and the button that opens
    the surface sheet (medium and large detents in a compact window, a form sheet in a
    regular one).
  - Layout by width: below 700 points the window is "compact" (phone), at or above it
    "regular" (iPad). The two lists keep the iOS single-column layout at both widths. The
    command deck for wide windows belongs to the ACTIVE view (M4).
  - Views never call the network. They push `UiAction` values; the caller drains them.
- **Changed on purpose**: `docs/porting-map.md` lists every difference from Swift with its
  reason, and the Swift bugs the port fixes with their tests. In short:
  - Copy that names iOS, the iPhone, or App Review names the desktop instead, and the splash
    names the Linux runtime and Secret Service. The build number comes from
    `CMUX_REMOTE_BUILD`.
  - The device bottom inset is emulated by size class, since a desktop window has none.
  - Painted icons and Geist Mono stand in for SF Symbols and SF Pro. Alerts, the action sheet,
    and the sheet use iOS 17 metrics and an opaque fill; curves UIKit does not publish are
    approximated.
  - Pull to refresh works with a mouse drag. F5, Ctrl+R, Escape, Enter, and hover cursors are
    desktop additions.
  - Fixed Swift bugs: the tab bar offset can push it off screen, system controls follow the
    light appearance on the dark design, and the New Workspace name is cleared late.
- **Tests**: egui_kittest tests for tab switching and its animation, the badge text and its
  `99+` cap, the splash, the filter, pull to refresh, the alerts, the action sheet in both size
  classes, the sheet, and the Settings actions in Swift's order. PNG snapshots of each screen
  render through wgpu where a GPU or a software Vulkan driver exists; those tests are ignored by
  default.
- **Out of scope**: wiring the `cmux-client` stores (after M2 merges), the ACTIVE view (M4),
  the INBOX list and notifications (M5), and persistence of settings to the config file.
