//! Runs the shell on the relay client: the part of `CmuxRemoteApp.swift` that hands the
//! stores to the views and their callbacks to `bootstrapOnce`, `reconnect`, `disconnect` and
//! `triggerTestNotification`, plus the store calls the Swift views make themselves.
//!
//! Each frame, [`WiredApp`] polls the actions still running, copies the store snapshots into
//! the shell's view model, draws the shell, then runs the actions the shell queued. Async
//! actions run on the tokio runtime and report through a `oneshot` that the next frames poll
//! with `try_recv`. ACTIVE's calls start on the UI thread in the order the view made them,
//! and each runs on its own task (`active`). Settings are saved by a background writer. A task
//! that panics raises the internal-error banner. See `docs/specs/0005-wiring.md` and
//! `docs/specs/0006-active-wiring.md`.

mod active;
mod faults;
mod writer;

use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

use cmux_client::ChangeNotifier;
use cmux_client::app::{AppController, AppDeps};
use cmux_client::config::{AppConfig, AppOptions, ConfigError, DEFAULT_PORT};
use cmux_client::credentials::{CredentialBackend, CredentialError, CredentialStatus};
use cmux_client::stores::{ConnectionState, SurfaceStore};
use eframe::egui::{self, Ui};
use tokio::runtime::Handle;
use tokio::sync::oneshot;

use active::{ActiveJob, ActivePending, CallResult, HistoryPending, HistoryResult};
use faults::{Faults, StartupGate, take_outcome};
use writer::{ConfigWriter, SaveReport};

use crate::active_state::TerminalSurface;
use crate::app::CmuxApp;
use crate::cli::Options;
use crate::view_model::{
    CredentialLine, SettingsState, TestNotificationResult, UiAction, ViewModel,
};

/// Turns the saved settings into the options a bootstrap uses.
pub type ResolveOptions = Arc<dyn Fn(&AppConfig) -> AppOptions + Send + Sync>;

/// What a launch runs on.
pub struct Launch {
    /// The runtime the controller and the actions run on. The caller keeps it alive.
    pub runtime: Handle,
    /// The controller's services.
    pub deps: AppDeps,
    /// The settings file, or `None` when there is nowhere to keep one.
    pub config_path: Option<PathBuf>,
    /// How the settings become options, each time the app bootstraps.
    pub resolve: ResolveOptions,
}

impl std::fmt::Debug for Launch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Launch")
            .field("config_path", &self.config_path)
            .finish_non_exhaustive()
    }
}

impl Launch {
    /// The real services: the desktop keyring (or its file fallback), the relay over TCP,
    /// `$XDG_CONFIG_HOME/cmux-remote/config.toml`, and the environment and arguments of this
    /// process.
    ///
    /// # Errors
    ///
    /// Fails when there is no state directory for the pairing file fallback.
    pub fn production(runtime: Handle) -> Result<Self, CredentialError> {
        Ok(Self {
            runtime,
            deps: AppDeps::production()?,
            config_path: AppConfig::default_path(),
            resolve: Arc::new(AppOptions::from_process),
        })
    }
}

/// The banner when no settings file can be kept.
const NO_CONFIG_DIR: &str = "settings cannot be saved: neither XDG_CONFIG_HOME nor HOME is set";

/// Added to a load error: what a save does with the file that failed.
const KEPT_ASIDE: &str = "Saving a setting moves that file aside instead of overwriting it.";

/// The window's app: the shell, wired to an [`AppController`].
pub struct WiredApp {
    shell: CmuxApp,
    wiring: Wiring,
}

impl std::fmt::Debug for WiredApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WiredApp")
            .field("pending", &self.wiring.pending.len())
            .finish_non_exhaustive()
    }
}

impl WiredApp {
    /// Loads the settings, builds the controller and starts its bootstrap, as ContentView's
    /// `.task { await bootstrapOnce() }` does at launch. Store changes repaint `ctx`.
    pub fn new(ctx: &egui::Context, options: &Options, launch: Launch) -> Self {
        let notifier = {
            let ctx = ctx.clone();
            ChangeNotifier::new(move || ctx.request_repaint())
        };
        let mut wiring = Wiring::start(launch, notifier);
        let vm = ViewModel {
            settings: settings_from(&wiring.config),
            ..ViewModel::default()
        };
        let mut shell = CmuxApp::new(vm, options);
        wiring.sync(&mut shell.vm);
        Self { shell, wiring }
    }

    /// The shell.
    pub fn shell(&self) -> &CmuxApp {
        &self.shell
    }

    /// The controller.
    pub fn controller(&self) -> &AppController {
        &self.wiring.controller
    }

    /// How many async actions have not reported yet, ACTIVE's included.
    pub fn pending_actions(&self) -> usize {
        self.wiring.pending.len()
            + self.wiring.active_pending.len()
            + self.wiring.history_pending.len()
    }

    /// Whether the settings writer has written, or failed to write, every change.
    pub fn settings_written(&self) -> bool {
        self.wiring.writer.is_idle()
    }

    /// One frame: poll finished actions, copy the stores, draw, run the new actions.
    pub fn show(&mut self, ui: &mut Ui) {
        self.wiring.poll(&mut self.shell);
        self.wiring.sync(&mut self.shell.vm);
        self.shell.show(ui);
        let actions = self.shell.drain_actions();
        self.wiring.run(&mut self.shell, actions);
    }
}

impl eframe::App for WiredApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}

/// The screen whose `@State` an action's result lands in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Workspaces,
    Settings,
}

/// An async action whose result the shell shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Rename,
    Close,
    /// A refresh, numbered so only the latest one ends the spinner.
    Refresh(u64),
    RoundTrip,
    Unpair,
}

impl Kind {
    /// The screen whose reappearance drops the result, or `None` when the result outlives
    /// the screen: an unpair that left a pairing behind must stay reported.
    fn screen(self) -> Option<Screen> {
        match self {
            Kind::Rename | Kind::Close | Kind::Refresh(_) => Some(Screen::Workspaces),
            Kind::RoundTrip => Some(Screen::Settings),
            Kind::Unpair => None,
        }
    }

    /// What the action is, for the internal-error banner.
    fn what(self) -> &'static str {
        match self {
            Kind::Rename => "a workspace rename",
            Kind::Close => "a workspace close",
            Kind::Refresh(_) => "a workspace refresh",
            Kind::RoundTrip => "the test notification",
            Kind::Unpair => "an unpair",
        }
    }
}

struct Pending {
    kind: Kind,
    /// How many times the action's screen had appeared when it began.
    appearance: u64,
    result: oneshot::Receiver<Result<(), String>>,
}

/// Why the settings could not be loaded at launch.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LoadProblem {
    /// There is no config directory, so nothing is saved.
    NoDirectory,
    /// The file exists but could not be read or parsed.
    Unreadable(String),
}

struct Wiring {
    runtime: Handle,
    controller: AppController,
    notifier: ChangeNotifier,
    faults: Faults,
    config: AppConfig,
    writer: ConfigWriter,
    load_problem: Option<LoadProblem>,
    resolve: ResolveOptions,
    startup: StartupGate,
    pending: Vec<Pending>,
    refreshes: u64,
    active_pending: Vec<ActivePending>,
    history_pending: Vec<HistoryPending>,
    /// The surface store ACTIVE's grid was last copied from. A reconnect or the demo installs
    /// a new one, whose epochs start over.
    synced_surface: Option<SurfaceStore>,
}

impl Wiring {
    fn start(launch: Launch, notifier: ChangeNotifier) -> Self {
        let (config, load_problem) = match &launch.config_path {
            Some(path) => match AppConfig::load(path) {
                Ok(config) => (config, None),
                Err(error) => (
                    AppConfig::default(),
                    Some(LoadProblem::Unreadable(load_banner(&error))),
                ),
            },
            None => (AppConfig::default(), Some(LoadProblem::NoDirectory)),
        };
        let faults = Faults::new(notifier.clone());
        let controller = AppController::new(
            launch.runtime.clone(),
            (launch.resolve)(&config),
            launch.deps,
            notifier.clone(),
        );
        let startup = StartupGate::after(&launch.runtime, controller.bootstrap(), faults.clone());
        let writer = ConfigWriter::start(
            &launch.runtime,
            launch.config_path,
            &config,
            notifier.clone(),
        );
        Self {
            runtime: launch.runtime,
            controller,
            notifier,
            faults,
            config,
            writer,
            load_problem,
            resolve: launch.resolve,
            startup,
            pending: Vec::new(),
            refreshes: 0,
            active_pending: Vec::new(),
            history_pending: Vec::new(),
            synced_surface: None,
        }
    }

    /// Copies the store snapshots, the writer's report and the fault banner into `vm`.
    fn sync(&mut self, vm: &mut ViewModel) {
        let stores = self.controller.stores();
        // Copied only when it changed: a clone of every row would allocate on each frame.
        stores.workspace.read(|state| {
            if vm.workspaces != *state {
                vm.workspaces.clone_from(state);
            }
        });
        stores.notifications.read(|state| vm.inbox.copy_from(state));
        copy_surface(
            &mut self.synced_surface,
            &stores.surface,
            &mut vm.active.surface,
        );
        vm.active.battery = stores.host_status.battery();
        vm.active.history_support = stores.surface.history_support();
        vm.settings.credential_status = self
            .controller
            .credential_status()
            .map(|status| credential_line(&status));
        vm.settings.config_error = config_banner(self.load_problem.as_ref(), &self.writer.report());
        vm.internal_error = self.faults.banner();
        // A failed unpair stays until the next unpair or a live session connects again.
        if vm.settings.unpair_error.is_some()
            && vm.workspaces.connection == ConnectionState::Connected
            && !self.controller.options().demo
            && !self.pending.iter().any(|p| p.kind == Kind::Unpair)
        {
            vm.settings.unpair_error = None;
        }
    }

    /// Finishes every action whose result has arrived.
    fn poll(&mut self, shell: &mut CmuxApp) {
        for mut pending in std::mem::take(&mut self.pending) {
            match take_outcome(&mut pending.result, pending.kind.what()) {
                Some(outcome) => self.finish(shell, pending.kind, pending.appearance, outcome),
                None => self.pending.push(pending),
            }
        }
        for mut pending in std::mem::take(&mut self.active_pending) {
            match pending.take() {
                Some(outcome) => {
                    self.finish_active(shell, pending.job, pending.appearance, outcome);
                }
                None => self.active_pending.push(pending),
            }
        }
        for mut pending in std::mem::take(&mut self.history_pending) {
            match pending.take() {
                Some(outcome) => self.finish_history(shell, &pending, outcome),
                None => self.history_pending.push(pending),
            }
        }
    }

    /// A history read's result reaches the view, unless ACTIVE appeared again since.
    fn finish_history(
        &mut self,
        shell: &mut CmuxApp,
        pending: &HistoryPending,
        outcome: HistoryResult,
    ) {
        if shell.active_appearance() != pending.appearance {
            return;
        }
        // The rows are measured against the live grid as it is now.
        self.sync(&mut shell.vm);
        shell
            .vm
            .active
            .history_finished(&pending.surface_id, outcome);
    }

    /// The single place an ACTIVE call's result reaches the view.
    fn finish_active(
        &mut self,
        shell: &mut CmuxApp,
        job: ActiveJob,
        appearance: u64,
        outcome: CallResult,
    ) {
        // SwiftUI rebuilt `WorkspaceView`'s `@State` when ACTIVE appeared again: the old
        // task's writes, and the calls it would make next, go nowhere. Linux fix: a close
        // still moves the store off the surface it closed, and the new view with it.
        if shell.active_appearance() != appearance {
            if let ActiveJob::Close { surface_id } = job {
                self.sync(&mut shell.vm);
                let vm = &mut shell.vm;
                let follow_ups =
                    vm.active
                        .stale_close_finished(&vm.workspaces, &surface_id, outcome.map(drop));
                self.run(shell, follow_ups);
            }
            return;
        }
        // Swift's code after the `await` reads the stores as they are now.
        self.sync(&mut shell.vm);
        let follow_ups = active::deliver(&mut shell.vm, job, outcome);
        self.run(shell, follow_ups);
    }

    /// Runs the rest of an ACTIVE call on its own task; its result goes to `job`'s
    /// `ActiveState` method.
    fn active_call<F>(&mut self, shell: &CmuxApp, job: ActiveJob, call: F)
    where
        F: Future<Output = CallResult> + Send + 'static,
    {
        let pending = active::spawn(
            &self.runtime,
            &self.faults,
            &self.notifier,
            job,
            shell.active_appearance(),
            call,
        );
        self.active_pending.push(pending);
    }

    /// The single place an async action's result reaches the shell.
    fn finish(
        &self,
        shell: &mut CmuxApp,
        kind: Kind,
        appearance: u64,
        outcome: Result<(), String>,
    ) {
        // SwiftUI rebuilt the screen's `@State` when it appeared again; the old task writes
        // to state that is gone.
        if Self::appearance(shell, kind).is_some_and(|now| now != appearance) {
            return;
        }
        let vm = &mut shell.vm;
        match kind {
            // `defer { renamingWorkspaceId = nil }`, then the `catch`.
            Kind::Rename => {
                vm.workspace_activity.renaming_workspace_id = None;
                if let Err(error) = outcome {
                    vm.workspace_activity.action_error = Some(error);
                }
            }
            Kind::Close => {
                vm.workspace_activity.closing_workspace_id = None;
                if let Err(error) = outcome {
                    vm.workspace_activity.action_error = Some(error);
                }
            }
            Kind::Refresh(number) => {
                if number == self.refreshes {
                    vm.workspace_activity.refreshing = false;
                }
            }
            Kind::RoundTrip => vm.settings.finish_round_trip(outcome),
            Kind::Unpair => {
                if let Err(error) = outcome {
                    vm.settings.unpair_error = Some(error);
                }
            }
        }
    }

    fn appearance(shell: &CmuxApp, kind: Kind) -> Option<u64> {
        kind.screen().map(|screen| match screen {
            Screen::Workspaces => shell.workspaces_appearance(),
            Screen::Settings => shell.settings_appearance(),
        })
    }

    /// Runs `future` on the runtime and hands back its result's receiver. A panic becomes an
    /// internal error and raises the banner. The UI repaints when the result is sent, so the
    /// next frame polls it.
    fn spawn_action<F>(&self, kind: Kind, future: F) -> oneshot::Receiver<Result<(), String>>
    where
        F: Future<Output = Result<(), String>> + Send + 'static,
    {
        let (sender, receiver) = oneshot::channel();
        let task = self.controller.spawn(future);
        let faults = self.faults.clone();
        let notifier = self.notifier.clone();
        drop(self.controller.spawn(async move {
            let outcome = faults.outcome(kind.what(), task).await;
            let _ = sender.send(outcome);
            notifier.notify();
        }));
        receiver
    }

    fn track<F>(&mut self, shell: &CmuxApp, kind: Kind, future: F)
    where
        F: Future<Output = Result<(), String>> + Send + 'static,
    {
        let result = self.spawn_action(kind, future);
        self.pending.push(Pending {
            kind,
            appearance: Self::appearance(shell, kind).unwrap_or(0),
            result,
        });
    }

    /// Runs `task` to its end, reporting a panic as `what`.
    fn watch(&self, what: &'static str, task: tokio::task::JoinHandle<()>) {
        let faults = self.faults.clone();
        drop(self.controller.spawn(async move {
            faults.watch(what, task).await;
        }));
    }

    fn run(&mut self, shell: &mut CmuxApp, actions: Vec<UiAction>) {
        for action in actions {
            self.dispatch(shell, action);
        }
    }

    fn dispatch(&mut self, shell: &mut CmuxApp, action: UiAction) {
        let stores = self.controller.stores();
        match action {
            // `.task` and `.refreshable { await store.refresh() }`, after the launch bootstrap.
            UiAction::RefreshWorkspaces => {
                let startup = self.startup.clone();
                let faults = self.faults.clone();
                let runtime = self.runtime.clone();
                let workspace = stores.workspace;
                self.refreshes += 1;
                shell.vm.workspace_activity.refreshing = true;
                self.track(shell, Kind::Refresh(self.refreshes), async move {
                    startup.wait().await;
                    faults.refresh(&runtime, workspace).await
                });
            }
            // `store.selectedId = workspace.id`, then `onSelect`'s `markWorkspaceSeen`. The
            // drawer's `onPick` does the same two first, then ACTIVE's `SubscribeSurface`.
            UiAction::SelectWorkspace { workspace_id }
            | UiAction::PickSurface { workspace_id, .. } => {
                stores.workspace.select(Some(workspace_id.clone()));
                stores.notifications.mark_workspace_seen(&workspace_id);
            }
            // `try? await store.create(name:)`: Swift drops the error. A panic still counts.
            UiAction::CreateWorkspace { name } => {
                let workspace = stores.workspace;
                let task = self.controller.spawn(async move {
                    let _ = workspace.create(&name).await;
                });
                self.watch("a workspace create", task);
            }
            UiAction::RenameWorkspace {
                workspace_id,
                title,
            } => {
                let workspace = stores.workspace;
                self.track(shell, Kind::Rename, async move {
                    workspace
                        .rename(&workspace_id, &title)
                        .await
                        .map_err(|error| error.to_string())
                });
            }
            UiAction::CloseWorkspace { workspace_id } => {
                let workspace = stores.workspace;
                self.track(shell, Kind::Close, async move {
                    workspace
                        .close(&workspace_id)
                        .await
                        .map_err(|error| error.to_string())
                });
            }
            // `@AppStorage` stores each change at once.
            UiAction::SetDemoMode(on) => {
                self.config.demo_mode = on;
                self.save();
            }
            UiAction::SetHost(host) => {
                self.config.host = host;
                self.save();
            }
            UiAction::SetPort(port) => {
                self.config.port = port;
                self.save();
            }
            // `onReconnect`: `bootstrapOnce` reads the stored settings again. The options come
            // from the settings in memory, so a slow or failed save never delays the dial.
            UiAction::Reconnect => {
                self.save();
                self.controller.set_options((self.resolve)(&self.config));
                let task = self.controller.reconnect();
                self.watch("a reconnect", task);
            }
            // The `onChange(of: localNotificationsEnabled)` in `CmuxRemoteApp`. Asking for
            // desktop notification permission belongs to the banner presenter (M5).
            UiAction::SetLocalNotificationsEnabled(on) => {
                self.config.local_notifications_enabled = on;
                self.save();
                self.controller.set_local_notifications_enabled(on);
            }
            UiAction::TriggerTestNotification => {
                let result = self.controller.trigger_test_notification();
                shell
                    .vm
                    .settings
                    .begin_test_notification(TestNotificationResult {
                        local_banner_requested: result.local_banner_requested,
                        round_trip_started: result.round_trip.is_some(),
                    });
                if let Some(round_trip) = result.round_trip {
                    let faults = self.faults.clone();
                    self.track(shell, Kind::RoundTrip, async move {
                        faults.outcome(Kind::RoundTrip.what(), round_trip).await
                    });
                }
            }
            // `onDisconnect`. The stores reset before `disconnect` returns, so the next frame
            // shows them empty; the result reports the steps that failed, and stays until the
            // next unpair or a live connection.
            UiAction::Unpair => {
                shell.vm.settings.unpair_error = None;
                let unpair = self.controller.disconnect();
                let faults = self.faults.clone();
                self.track(shell, Kind::Unpair, async move {
                    faults.outcome(Kind::Unpair.what(), unpair).await
                });
            }
            // ACTIVE: `subscribeAndPinToBottom`'s `await`. The surface store's calls do their
            // part before the first `await` here, in the order the view made them.
            UiAction::SubscribeSurface {
                workspace_id,
                surface_id,
            } => {
                let subscribe = stores.surface.subscribe(&workspace_id, &surface_id);
                self.active_call(shell, ActiveJob::Subscribe, async move {
                    subscribe.await;
                    Ok(None)
                });
            }
            // A desktop addition: the terminal's scrollback for the history view. No focus
            // call: reading history never moves focus on the Mac.
            UiAction::ReadHistory {
                workspace_id,
                surface_id,
            } => {
                let read = stores.surface.read_history(&workspace_id, &surface_id);
                let pending = active::spawn_history(
                    &self.runtime,
                    &self.faults,
                    &self.notifier,
                    surface_id,
                    shell.active_appearance(),
                    read,
                );
                self.history_pending.push(pending);
            }
            UiAction::UnsubscribeSurface { surface_id } => {
                let unsubscribe = stores.surface.unsubscribe(&surface_id);
                self.active_call(shell, ActiveJob::Unsubscribe, async move {
                    unsubscribe.await;
                    Ok(None)
                });
            }
            UiAction::RefreshSurfaces { workspace_id } => {
                let workspace = stores.workspace;
                let job = ActiveJob::RefreshSurfaces {
                    workspace_id: workspace_id.clone(),
                };
                self.active_call(shell, job, async move {
                    workspace.refresh_surfaces(&workspace_id).await;
                    Ok(None)
                });
            }
            UiAction::SendText {
                workspace_id,
                surface_id,
                text,
            } => {
                let send = stores
                    .surface
                    .send_text(&workspace_id, &surface_id, text.as_str());
                self.active_call(shell, ActiveJob::Input, input(send));
            }
            UiAction::SendKey {
                workspace_id,
                surface_id,
                key,
            } => {
                let send = stores.surface.send_key(&workspace_id, &surface_id, &key);
                self.active_call(shell, ActiveJob::Input, input(send));
            }
            // `sendOK`: the text, then Enter, stopping at the first failure, as one send.
            UiAction::SendOk {
                workspace_id,
                surface_id,
            } => {
                let send = stores.surface.send_ok(&workspace_id, &surface_id);
                self.active_call(shell, ActiveJob::Input, input(send));
            }
            UiAction::SubmitCommand {
                workspace_id,
                surface_id,
                command,
            } => {
                let send =
                    stores
                        .surface
                        .submit_command(&workspace_id, &surface_id, command.as_str());
                self.active_call(shell, ActiveJob::Submit { command }, input(send));
            }
            UiAction::CreateSurface { workspace_id } => {
                let workspace = stores.workspace;
                let job = ActiveJob::Create {
                    workspace_id: workspace_id.clone(),
                };
                self.active_call(shell, job, async move {
                    workspace
                        .create_surface(&workspace_id)
                        .await
                        .map(|surface| Some(surface.id))
                        .map_err(|error| error.to_string())
                });
            }
            UiAction::CloseSurface {
                workspace_id,
                surface_id,
            } => {
                let workspace = stores.workspace;
                let job = ActiveJob::Close {
                    surface_id: surface_id.clone(),
                };
                self.active_call(shell, job, async move {
                    workspace
                        .close_surface(&workspace_id, &surface_id)
                        .await
                        .map(|()| None)
                        .map_err(|error| error.to_string())
                });
            }
            // `.task`'s last call, and the badge. The badge reads the store.
            UiAction::RefreshBattery => {
                let host_status = stores.host_status;
                let task = self.controller.spawn(async move {
                    host_status.refresh_battery().await;
                });
                self.watch("a battery refresh", task);
            }
            // `createSurface`'s `workspaceStore.selectedId = workspace.id`.
            UiAction::SetSelectedWorkspace { workspace_id } => {
                stores.workspace.select(Some(workspace_id));
            }
        }
    }

    /// Hands the settings to the background writer.
    fn save(&self) {
        self.writer.save(&self.config);
    }
}

/// Copies `store` into ACTIVE's terminal, which parses the store's rows only when its screen
/// changed. A store other than `synced`, the one last copied, starts its epochs over, so the
/// grid is rebuilt from it.
fn copy_surface(
    synced: &mut Option<SurfaceStore>,
    store: &SurfaceStore,
    surface: &mut TerminalSurface,
) {
    if !synced
        .as_ref()
        .is_some_and(|synced| synced.same_store(store))
    {
        surface.invalidate();
        *synced = Some(store.clone());
    }
    store.read(|state| surface.sync(state));
}

/// An input send's result, as ACTIVE takes it.
async fn input(
    send: impl Future<Output = Result<(), cmux_client::rpc::RpcCallError>>,
) -> CallResult {
    send.await.map(|()| None).map_err(|error| error.to_string())
}

/// The Settings banner for the settings file: why it could not be loaded at launch, until a
/// save succeeds, and why the last save failed. After a save moved an unreadable file aside,
/// the banner says where it went.
fn config_banner(problem: Option<&LoadProblem>, report: &SaveReport) -> Option<String> {
    let load = match problem {
        None => None,
        Some(LoadProblem::NoDirectory) => Some(NO_CONFIG_DIR.to_owned()),
        Some(LoadProblem::Unreadable(banner)) if !report.saved => Some(banner.clone()),
        Some(LoadProblem::Unreadable(_)) => report.moved_aside.as_ref().map(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            format!("the unreadable settings file was kept as {name}; settings are saved again")
        }),
    };
    match (load, &report.error) {
        (Some(load), Some(save)) => Some(format!("{load}\n{save}")),
        (Some(text), None) => Some(text),
        (None, Some(save)) => Some(save.clone()),
        (None, None) => None,
    }
}

/// Settings as `@AppStorage` reads them: an unset port is 4399.
fn settings_from(config: &AppConfig) -> SettingsState {
    SettingsState {
        host: config.host.clone(),
        port: if config.port == 0 {
            DEFAULT_PORT
        } else {
            config.port
        },
        demo_mode: config.demo_mode,
        local_notifications_enabled: config.local_notifications_enabled,
        ..SettingsState::default()
    }
}

/// The banner for a settings file that could not be loaded.
fn load_banner(error: &ConfigError) -> String {
    format!("{error}. {KEPT_ASIDE}")
}

/// The pairing-storage line: Linux only.
fn credential_line(status: &CredentialStatus) -> CredentialLine {
    match (status.backend, &status.fallback_reason, &status.warning) {
        (CredentialBackend::SecretService, _, None) => CredentialLine {
            text: "pairing: desktop keyring".to_owned(),
            warning: false,
        },
        (CredentialBackend::SecretService, _, Some(warning)) => CredentialLine {
            text: format!("pairing: desktop keyring ({warning})"),
            warning: true,
        },
        (CredentialBackend::File, Some(reason), _) => CredentialLine {
            text: format!("pairing: 0600 file ({reason})"),
            warning: true,
        },
        (CredentialBackend::File, None, _) => CredentialLine {
            text: "pairing: 0600 file".to_owned(),
            warning: true,
        },
    }
}

/// A runtime for the tests of this module and its children.
#[cfg(test)]
fn test_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reconnect or the demo installs a new surface store, whose epochs start over: even
    /// with the same screen showing, the grid is rebuilt and the selection dropped.
    #[test]
    fn a_new_surface_store_rebuilds_the_grid_even_with_the_same_screen() {
        let store = || {
            SurfaceStore::new(
                Arc::new(cmux_client::dispatch::OfflineRpcDispatch::new()),
                ChangeNotifier::none(),
            )
        };
        let (first, second) = (store(), store());
        assert_eq!(
            first.snapshot(),
            second.snapshot(),
            "the same-looking screen"
        );
        let mut synced = None;
        let mut vm = ViewModel::default();
        copy_surface(&mut synced, &first, &mut vm.active.surface);
        let epoch = vm.active.surface.grid.selection_epoch_id();
        copy_surface(&mut synced, &first, &mut vm.active.surface);
        assert_eq!(vm.active.surface.grid.selection_epoch_id(), epoch);

        copy_surface(&mut synced, &second, &mut vm.active.surface);
        assert_ne!(vm.active.surface.grid.selection_epoch_id(), epoch);
        assert!(synced.is_some_and(|synced| synced.same_store(&second)));
    }

    #[test]
    fn an_unset_port_shows_the_default() {
        assert_eq!(settings_from(&AppConfig::default()).port, DEFAULT_PORT);
        let config = AppConfig {
            port: 5000,
            ..AppConfig::default()
        };
        assert_eq!(settings_from(&config).port, 5000);
    }

    #[test]
    fn the_credential_line_names_the_backend_and_why() {
        let keyring = CredentialStatus {
            backend: CredentialBackend::SecretService,
            fallback_reason: None,
            warning: None,
        };
        assert_eq!(
            credential_line(&keyring),
            CredentialLine {
                text: "pairing: desktop keyring".to_owned(),
                warning: false
            }
        );
        let file = CredentialStatus {
            backend: CredentialBackend::File,
            fallback_reason: Some("no Secret Service".to_owned()),
            warning: None,
        };
        assert_eq!(
            credential_line(&file).text,
            "pairing: 0600 file (no Secret Service)"
        );
        assert!(credential_line(&file).warning);
    }

    #[test]
    fn a_load_error_says_what_saving_does() {
        let banner = load_banner(&ConfigError::Parse("expected a string".to_owned()));
        assert_eq!(
            banner,
            "the settings file is not valid (defaults are in use): expected a string. \
             Saving a setting moves that file aside instead of overwriting it."
        );
    }

    #[test]
    fn the_config_banner_follows_the_saves() {
        let unreadable = LoadProblem::Unreadable("the settings file is not valid".to_owned());
        let before = SaveReport::default();
        assert_eq!(
            config_banner(Some(&unreadable), &before).as_deref(),
            Some("the settings file is not valid")
        );

        let moved = SaveReport {
            written: 1,
            saved: true,
            moved_aside: Some(PathBuf::from("/x/config.toml.bad.1")),
            ..SaveReport::default()
        };
        assert_eq!(
            config_banner(Some(&unreadable), &moved).as_deref(),
            Some(
                "the unreadable settings file was kept as config.toml.bad.1; settings are saved again"
            )
        );

        let failed = SaveReport {
            written: 2,
            error: Some("could not save the settings: x".to_owned()),
            ..moved.clone()
        };
        assert_eq!(
            config_banner(Some(&unreadable), &failed).as_deref(),
            Some(
                "the unreadable settings file was kept as config.toml.bad.1; settings are saved \
                 again\ncould not save the settings: x"
            )
        );
        assert_eq!(config_banner(None, &moved), None);
        assert_eq!(
            config_banner(Some(&LoadProblem::NoDirectory), &before).as_deref(),
            Some(NO_CONFIG_DIR)
        );
    }
}
