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
  - The theme ports every color token and both type styles. Display text is Departure Mono
    with 0.4 pt letter spacing; body text is Geist Mono in Regular, Medium, and Bold. Sizes map
    one to one from iOS points to egui points.
  - Fonts are bundled with `include_bytes!`. Characters they lack (Korean, CJK, emoji) come
    from the system font fallback at run time. egui's own bundled fonts are not used.
  - SF Symbols have no Linux equivalent. Each icon the ported views use is drawn as a small
    vector shape in the theme colors.
  - The splash reveals one line every 110 ms, waits 420 ms after READY, fades for 180 ms, and
    blinks its caret every 380 ms. `--cmux-skip-splash` or `CMUX_SKIP_SPLASH=1` skips it.
  - The tab bar has four tabs (WORKSPACES, ACTIVE, INBOX, SETTINGS), shows the inbox unread
    count capped at `99+`, and is hidden while ACTIVE is shown.
  - Workspaces: title, connection subtitle and dot, `/ filter…` (case-insensitive substring),
    one card per workspace with index, surface count, unread badge, selection arrow, rename and
    close buttons with a spinner while busy, the action error banner, the empty state, and the
    New, Rename, and Close dialogs.
  - Settings: tutorial, demo mode, Mac connection (host, port stepper 1024-65535, status,
    SAVE AND RECONNECT), notifications (toggle, test notification with local and round-trip
    status), and UNPAIR THIS DEVICE.
  - Layout by width: below 700 points the window is "compact" (phone), at or above it
    "regular" (iPad). The two lists keep the iOS single-column layout at both widths. The
    command deck for wide windows belongs to the ACTIVE view (M4).
  - Views never call the network. They push `UiAction` values; the caller drains them.
- **Changed on purpose**:
  - Copy that names iOS says desktop instead: "DESKTOP NOTIFICATIONS", "desktop banners",
    "This computer and your Mac must be on the same tailnet." The App Review sentence in the
    demo description is dropped.
  - The splash steps read `rust runtime` and `secret service` instead of `swift runtime` and
    `keychain`, and the version line is `v<version>  linux`.
  - Desktop has no pull to refresh. F5 or Ctrl+R refreshes the list, and the empty state says
    so.
  - Host and port are a draft until SAVE AND RECONNECT, which carries both values in its
    action. iOS writes each keystroke to user defaults.
  - Painted vector icons stand in for SF Symbols, and themed egui modals stand in for SwiftUI
    alerts and confirmation dialogs.
  - The surface drawer is a right-side panel in regular windows and covers compact windows,
    instead of a sheet. The tab bar keeps a 12 pt bottom margin in place of the home indicator
    inset.
  - Text field placeholders use `MUTED_DIM`; the iOS system placeholder color is nearly the
    field fill. Unread badges are accessibility status nodes so their iOS label survives.
- **Tests**: egui_kittest tests for tab switching, the badge text and its `99+` cap, the
  splash skip, the filter, the dialogs, and both size classes. PNG snapshots of each screen
  render through wgpu where a GPU or a software Vulkan driver exists; those tests are ignored by
  default.
- **Out of scope**: wiring the `cmux-client` stores (after M2 merges), the ACTIVE view (M4),
  the INBOX list and notifications (M5), and persistence of settings to the config file.
