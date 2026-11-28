# 0005 Wiring the shell to the stores

- **Goal**: a plain launch runs on the real relay client. The screens draw from the
  `cmux-client` stores, and every Workspaces and Settings action reaches `AppController` or a
  store. The view model stops keeping a copy of store logic.
- **Swift source** (upstream commit `87bf21f`):
  - `ios/CmuxRemote/CmuxRemoteApp.swift`: `bootstrapOnce`, `reconnect`, `disconnect`,
    `triggerTestNotification`, the `localNotificationsEnabled` `onChange`
  - `ios/CmuxRemote/ContentView.swift`: `onSelect`
  - `ios/CmuxRemote/Workspace/WorkspaceListView.swift`: `.task` and `.refreshable` refresh,
    create, `renameWorkspace`, `closeWorkspace`
  - `ios/CmuxRemote/Workspace/WorkspaceView.swift`: the drawer's `onPick`
  - `ios/CmuxRemote/Settings/SettingsView.swift`: the demo toggle, SAVE AND RECONNECT,
    `triggerTestNotification`, UNPAIR THIS DEVICE
- **Behavior**:
  - `main` builds a multi-thread tokio runtime and an `AppController` from
    `AppDeps::production()`, `AppOptions::from_process(&AppConfig::load(..))` and a
    `ChangeNotifier` that calls `request_repaint`. The window calls `bootstrap()` once at
    launch, under the splash, as ContentView's `.task` does.
  - Demo mode runs only with `--demo`, the saved flag, or the fake relay, on cmux-client's
    `DemoRpcDispatch`. `CMUX_FAKE_RELAY`, `CMUX_REAL_RELAY` and their flags follow
    `AppOptions::resolve`. The shell no longer has its own reducer.
  - A plain launch with no host ends where Swift ends. `bootstrapOnce` sets the missing-host
    error. Then the list's first refresh fails on the offline dispatch, and its error is the
    one shown. Swift always lands the refresh last because it awaits an actor hop. Here the
    launch refresh waits for the startup bootstrap task, so the order is fixed.
  - One `ConnectionState`, cmux-client's. Settings and the Workspaces header map it to text
    as Swift does.
  - Once per frame the store snapshots are copied into the view model: workspaces, surfaces
    (sorted by the store), selection, connection, and the inbox's unread counts.
    Shell-owned state is never overwritten: `WorkspaceActivity`, the Settings fields and
    status lines, filters, and dialogs.
  - Each `UiAction` maps to its controller or store call, in Swift's order:
    - select or pick a surface: `select`, then `mark_workspace_seen`;
    - create: `create`, with errors dropped (`try?`);
    - rename and close: the store call;
    - refresh: `refresh`, with `refreshing` set while it runs;
    - the demo toggle, host, port and notifications: stored at once, like `@AppStorage`;
    - SAVE AND RECONNECT: save, `set_options`, then `reconnect`;
    - test notification: `trigger_test_notification`, then the round trip;
    - unpair: `disconnect`.
  - Async actions run on the runtime and report through a `oneshot` that each frame polls
    with `try_recv`. A single finish path handles them. Rename and close always clear their
    own id, and set `action_error` to the error's text on failure. A result is dropped when
    the screen it belongs to (Workspaces or Settings) has appeared again since the action
    began, as SwiftUI drops writes to replaced `@State`.
  - Settings are saved to `config.toml` with `AppConfig::save`. A config that fails to load
    shows a banner in Settings for the rest of the run. The app runs on defaults, and the
    first save moves the bad file aside instead of overwriting it. A failed save shows in
    the same banner.
  - Linux additions in Settings, each listed in the porting map:
    - a pairing-storage status line under Mac Connection, from `credential_status()`;
    - a failed-unpair line naming the step that failed.
  - The local banner presenter is M5. Until then, the `local:` line shows what Swift shows,
    which depends only on the notifications setting.
- **Tests**: egui_kittest drives the wired app on cmux-client's in-memory fake relay. The fake
  is behind the new `test-support` feature, which only dev-dependencies enable. Cases:
  - a plain launch reaches Swift's no-host error state, with no demo and no workspaces;
  - `--demo` shows the demo workspaces from the demo dispatch;
  - a rename failure shows the banner and clears the id;
  - a rename result that arrives after Workspaces reappears is dropped;
  - Save and Reconnect writes `config.toml` and reconnects;
  - a bad config shows a banner and is left on disk until a save moves it aside;
  - unpair resets the UI, and a failed step is shown;
  - a configured host that the relay refuses with 403 shows Swift's denial message.
- **Out of scope**: ACTIVE and INBOX stay as M3 left them. M4's ACTIVE actions are wired in a
  follow-up. The local banner presenter is M5.
