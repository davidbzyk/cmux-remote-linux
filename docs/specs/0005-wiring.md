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
  - `main` installs the stderr logger. `app::run` builds a multi-thread tokio runtime, and
    `Wiring::start` builds an `AppController` from `AppDeps::production()`,
    `AppOptions::from_process(&AppConfig::load(..))` and a `ChangeNotifier` that calls
    `request_repaint`. The window calls `bootstrap()` once at launch, under the splash, as
    ContentView's `.task` does.
  - Demo mode runs only with `--demo`, the saved flag, or the fake relay, on cmux-client's
    `DemoRpcDispatch`. `CMUX_FAKE_RELAY`, `CMUX_REAL_RELAY` and their flags follow
    `AppOptions::resolve`. The shell no longer has its own reducer.
  - A plain launch with no host ends in the offline error, as Swift's does. `bootstrapOnce`
    sets the missing-host error. Then the list's first refresh fails on the offline dispatch
    and overwrites it (`WorkspaceStore.swift:40-41`). Swift prints that error as
    `rpc(code: "offline", message: …)`; Linux prints `offline: …` (porting map, `cmux-client`
    row 9). Swift always lands the refresh last because it awaits an actor hop. Here the
    launch refresh waits for the startup bootstrap task, so the order is fixed. With a host
    set, the bootstrap task ends once pairing starts, so the launch refresh reads the offline
    store during the handshake, as Swift's does.
  - One `ConnectionState`, cmux-client's. Settings and the Workspaces header map it to text
    as Swift does.
  - Once per frame the store snapshots are copied into the view model: workspaces, surfaces
    (sorted by the store), selection, connection, and the inbox's unread counts. The
    pairing-storage line from `credential_status()`, the settings banner and the
    internal-error banner are copied too. Shell-owned state is never overwritten:
    `WorkspaceActivity`, the Settings fields and status lines, filters, and dialogs.
  - Each `UiAction` maps to its controller or store call, in Swift's order (unpair's own
    steps are not Swift's; see below):
    - select or pick a surface: `select`, then `mark_workspace_seen`;
    - create: `create`, with errors dropped (`try?`);
    - rename and close: the store call;
    - refresh: `refresh`, with `refreshing` set while it runs;
    - the demo toggle, host, port and notifications: stored at once, like `@AppStorage`;
    - SAVE AND RECONNECT: save, `set_options`, then `reconnect`;
    - test notification: `trigger_test_notification`, then the round trip;
    - unpair: `disconnect`, which reads the bearer, wipes the local pairing, then revokes it
      on the relay (`DELETE /v1/devices/me`). Swift only wipes; the revoke is a Linux
      addition (porting map, "Unpair revoke").
  - Async actions run on the runtime and report through a `oneshot` that each frame polls
    with `try_recv`. A single finish path handles them. Rename and close always clear their
    own id, and set `action_error` to the error's text on failure. A result is dropped when
    the screen it belongs to (Workspaces or Settings) has appeared again since the action
    began, as SwiftUI drops writes to replaced `@State`. The error text is the error's
    `Display` text where Swift shows `String(describing: error)` (porting map, "Error
    text"). A task that ends without a result reports `internal error`.
  - Every task the wiring starts is awaited for a panic: the launch bootstrap, reconnect,
    create, rename, close, refresh, the round trip and unpair. A panic logs the task's name
    and raises an internal-error banner in Workspaces and Settings for the rest of the run.
    A refresh that panics sets the connection to an error, so the header never stays at
    Connecting. Create keeps Swift's `try?` for errors.
  - Settings are saved to `config.toml` with `AppConfig::save` on one background writer.
    It saves in order and skips a change a newer one replaced, so the last write wins, and
    the UI thread never waits on the disk. SAVE AND RECONNECT dials with the settings in
    memory. Closing the window waits for a save in flight, then saves a change the writer
    has not reached. All saves share one lock that records the newest version on disk, so an
    older version never replaces a newer one, and each save writes its own temporary file.
  - A config that fails to load shows a banner in Settings naming the file and, for bad
    TOML, the line and column. The app runs on defaults, and the first save moves the bad
    file aside instead of overwriting it; the banner then says where it went. A failed save
    adds its own line to the banner until a save succeeds.
  - Linux additions in Settings, each listed in the porting map:
    - a pairing-storage status line under Mac Connection, from `credential_status()`;
    - a failed-unpair line naming every step that failed, and saying when the local pairing
      is already gone. It stays until the next unpair or a live connection, including
      across leaving Settings;
    - the internal-error banner.
  - The stderr logger prints `warn` and above from the app's own crates, or the level
    `RUST_LOG` names, and drops dependency records. The panic hook logs only a panic's
    location. Nothing logged carries the bearer, typed text or rows.
  - The local banner presenter is M5. Until then, a requested banner shows
    "local: no desktop banner yet (M5)" instead of Swift's "sent" line, and the setting
    being off shows Swift's failure line. Asking for notification permission is M5 too.
- **Tests**: egui_kittest drives the wired app on cmux-client's in-memory fake relay. The fake
  is behind the new `test-support` feature, which only dev-dependencies enable. Cases:
  - a plain launch ends in the offline error, with no demo and no workspaces;
  - `--demo` shows the demo workspaces from the demo dispatch;
  - rename and close: success, and a failure that shows the banner and clears the id;
  - a rename result that arrives after Workspaces reappears is dropped, and does not clear
    a newer rename's id;
  - create sends `workspace.create` and lists the typed name;
  - an older refresh does not end a newer refresh's indicator;
  - Save and Reconnect writes `config.toml`, pairs, then lists; a typed host reaches disk
    before any reconnect; TRY DEMO MODE writes `demo_mode = true`;
  - a failed save shows the banner and Reconnect still dials;
  - a bad config shows a banner and is left on disk until a save moves it aside;
  - leaving demo mode with no host shows no workspaces;
  - unpair resets the UI; a failed step is shown and outlives leaving Settings until a live
    connection;
  - the test notification's lines, with local banners on and off;
  - a configured host that the relay refuses with 403 shows Swift's denial message.
  - Unit tests cover the startup gate, a panicking bootstrap and refresh, the writer's
    ordering and failure reports, and the logger's level and filter.
- **Out of scope**: ACTIVE and INBOX stay as M3 left them. M4's ACTIVE actions are wired in a
  follow-up. The local banner presenter is M5.
