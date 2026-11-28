//! Runs the shell on the relay client: the part of `CmuxRemoteApp.swift` that hands the
//! stores to the views and their callbacks to `bootstrapOnce`, `reconnect`, `disconnect` and
//! `triggerTestNotification`, plus the store calls the Swift views make themselves.
//!
//! Each frame, [`WiredApp`] polls the actions still running, copies the store snapshots into
//! the shell's view model, draws the shell, then runs the actions the shell queued. Async
//! actions run on the tokio runtime and report through a `oneshot` that the next frames poll
//! with `try_recv`. See `docs/specs/0005-wiring.md`.

use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

use cmux_client::ChangeNotifier;
use cmux_client::app::{AppController, AppDeps};
use cmux_client::config::{AppConfig, AppOptions, ConfigError, DEFAULT_PORT};
use cmux_client::credentials::{CredentialBackend, CredentialError, CredentialStatus};
use eframe::egui::{self, Ui};
use tokio::runtime::Handle;
use tokio::sync::oneshot::error::TryRecvError;
use tokio::sync::{oneshot, watch};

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
pub const NO_CONFIG_DIR: &str = "settings cannot be saved: neither XDG_CONFIG_HOME nor HOME is set";

/// Added to a load error: what a save does with the file that failed.
const KEPT_ASIDE: &str = "Saving a setting keeps that file as config.toml.bad.";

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
        let (wiring, settings) = Wiring::start(launch, notifier);
        let vm = ViewModel {
            settings,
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

    /// The shell, to change its state in tests.
    pub fn shell_mut(&mut self) -> &mut CmuxApp {
        &mut self.shell
    }

    /// The controller.
    pub fn controller(&self) -> &AppController {
        &self.wiring.controller
    }

    /// The settings as last saved or loaded.
    pub fn config(&self) -> &AppConfig {
        &self.wiring.config
    }

    /// How many async actions have not reported yet.
    pub fn pending_actions(&self) -> usize {
        self.wiring.pending.len()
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
    fn screen(self) -> Screen {
        match self {
            Kind::Rename | Kind::Close | Kind::Refresh(_) => Screen::Workspaces,
            Kind::RoundTrip | Kind::Unpair => Screen::Settings,
        }
    }
}

struct Pending {
    kind: Kind,
    /// How many times the action's screen had appeared when it began.
    appearance: u64,
    result: oneshot::Receiver<Result<(), String>>,
}

struct Wiring {
    controller: AppController,
    notifier: ChangeNotifier,
    config: AppConfig,
    config_path: Option<PathBuf>,
    /// Why the settings could not be loaded; kept for the whole run.
    load_error: Option<String>,
    /// Why the last save failed, until one succeeds.
    save_error: Option<String>,
    resolve: ResolveOptions,
    /// Turns true when the launch bootstrap has run.
    startup: watch::Receiver<bool>,
    pending: Vec<Pending>,
    refreshes: u64,
}

impl Wiring {
    fn start(launch: Launch, notifier: ChangeNotifier) -> (Self, SettingsState) {
        let (config, load_error) = match &launch.config_path {
            Some(path) => match AppConfig::load(path) {
                Ok(config) => (config, None),
                Err(error) => (AppConfig::default(), Some(load_banner(&error))),
            },
            None => (AppConfig::default(), Some(NO_CONFIG_DIR.to_owned())),
        };
        let controller = AppController::new(
            launch.runtime,
            (launch.resolve)(&config),
            launch.deps,
            notifier.clone(),
        );
        let bootstrap = controller.bootstrap();
        let (started, startup) = watch::channel(false);
        // Linux: Swift's no-host bootstrap never suspends, so the list's first refresh always
        // lands after it. Refreshes wait for the launch bootstrap to give the same order.
        drop(controller.spawn(async move {
            let _ = bootstrap.await;
            let _ = started.send(true);
        }));
        let mut settings = settings_from(&config);
        settings.config_error.clone_from(&load_error);
        let wiring = Self {
            controller,
            notifier,
            config,
            config_path: launch.config_path,
            load_error,
            save_error: None,
            resolve: launch.resolve,
            startup,
            pending: Vec::new(),
            refreshes: 0,
        };
        (wiring, settings)
    }

    /// Copies the store snapshots into the store-owned parts of `vm`.
    fn sync(&self, vm: &mut ViewModel) {
        let stores = self.controller.stores();
        stores
            .workspace
            .read(|state| vm.workspaces.clone_from(state));
        stores.notifications.read(|state| vm.inbox.copy_from(state));
        vm.settings.credential_status = self
            .controller
            .credential_status()
            .map(|status| credential_line(&status));
    }

    /// Finishes every action whose result has arrived.
    fn poll(&mut self, shell: &mut CmuxApp) {
        for mut pending in std::mem::take(&mut self.pending) {
            let outcome = match pending.result.try_recv() {
                Ok(outcome) => outcome,
                Err(TryRecvError::Empty) => {
                    self.pending.push(pending);
                    continue;
                }
                // The task ended without a result: the runtime is shutting down.
                Err(TryRecvError::Closed) => Err("cancelled".to_owned()),
            };
            self.finish(shell, pending.kind, pending.appearance, outcome);
        }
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
        if appearance != Self::appearance(shell, kind) {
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

    fn appearance(shell: &CmuxApp, kind: Kind) -> u64 {
        match kind.screen() {
            Screen::Workspaces => shell.workspaces_appearance(),
            Screen::Settings => shell.settings_appearance(),
        }
    }

    /// Runs `future` on the runtime and hands back its result's receiver. The UI repaints
    /// when the result is sent, so the next frame polls it.
    fn spawn_action<T, F>(&self, future: F) -> oneshot::Receiver<T>
    where
        T: Send + 'static,
        F: Future<Output = T> + Send + 'static,
    {
        let (sender, receiver) = oneshot::channel();
        let notifier = self.notifier.clone();
        drop(self.controller.spawn(async move {
            let _ = sender.send(future.await);
            notifier.notify();
        }));
        receiver
    }

    fn track<F>(&mut self, shell: &CmuxApp, kind: Kind, future: F)
    where
        F: Future<Output = Result<(), String>> + Send + 'static,
    {
        let result = self.spawn_action(future);
        self.pending.push(Pending {
            kind,
            appearance: Self::appearance(shell, kind),
            result,
        });
    }

    fn run(&mut self, shell: &mut CmuxApp, actions: Vec<UiAction>) {
        for action in actions {
            self.dispatch(shell, action);
        }
    }

    fn dispatch(&mut self, shell: &mut CmuxApp, action: UiAction) {
        let stores = self.controller.stores();
        match action {
            // `.task` and `.refreshable { await store.refresh() }`.
            UiAction::RefreshWorkspaces => {
                let mut startup = self.startup.clone();
                let workspace = stores.workspace;
                self.refreshes += 1;
                shell.vm.workspace_activity.refreshing = true;
                self.track(shell, Kind::Refresh(self.refreshes), async move {
                    let _ = startup.wait_for(|started| *started).await;
                    workspace.refresh().await;
                    Ok(())
                });
            }
            // `store.selectedId = workspace.id`, then `onSelect`'s `markWorkspaceSeen`. The
            // drawer's `onPick` does the same two first; its subscribe is ACTIVE's (M4).
            UiAction::SelectWorkspace { workspace_id }
            | UiAction::PickSurface { workspace_id, .. } => {
                stores.workspace.select(Some(workspace_id.clone()));
                stores.notifications.mark_workspace_seen(&workspace_id);
            }
            // `try? await store.create(name:)`: Swift drops the error.
            UiAction::CreateWorkspace { name } => {
                let workspace = stores.workspace;
                drop(self.controller.spawn(async move {
                    let _ = workspace.create(&name).await;
                }));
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
                self.save(&mut shell.vm.settings);
            }
            UiAction::SetHost(host) => {
                self.config.host = host;
                self.save(&mut shell.vm.settings);
            }
            UiAction::SetPort(port) => {
                self.config.port = port;
                self.save(&mut shell.vm.settings);
            }
            // `onReconnect`: `bootstrapOnce` reads the stored settings again.
            UiAction::Reconnect => {
                self.save(&mut shell.vm.settings);
                self.controller.set_options((self.resolve)(&self.config));
                drop(self.controller.reconnect());
            }
            // The `onChange(of: localNotificationsEnabled)` in `CmuxRemoteApp`. Asking for
            // desktop notification permission belongs to the banner presenter (M5).
            UiAction::SetLocalNotificationsEnabled(on) => {
                self.config.local_notifications_enabled = on;
                self.save(&mut shell.vm.settings);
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
                    self.track(shell, Kind::RoundTrip, async move {
                        match round_trip.await {
                            Ok(outcome) => outcome.map_err(|error| error.to_string()),
                            Err(error) => Err(error.to_string()),
                        }
                    });
                }
            }
            // `onDisconnect`. The stores reset before `disconnect` returns, so the next frame
            // shows them empty; the result only reports a failed step.
            UiAction::Unpair => {
                shell.vm.settings.unpair_error = None;
                let unpair = self.controller.disconnect();
                self.track(shell, Kind::Unpair, async move {
                    match unpair.await {
                        Ok(outcome) => outcome.map_err(|error| error.to_string()),
                        Err(error) => Err(error.to_string()),
                    }
                });
            }
        }
    }

    /// Writes the settings file and updates the Settings banner.
    fn save(&mut self, settings: &mut SettingsState) {
        let Some(path) = &self.config_path else {
            return;
        };
        self.save_error = self.config.save(path).err().map(|error| error.to_string());
        settings.config_error = match (&self.load_error, &self.save_error) {
            (Some(load), Some(save)) => Some(format!("{load}\n{save}")),
            (Some(error), None) | (None, Some(error)) => Some(error.clone()),
            (None, None) => None,
        };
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
pub fn credential_line(status: &CredentialStatus) -> CredentialLine {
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

#[cfg(test)]
mod tests {
    use super::*;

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
             Saving a setting keeps that file as config.toml.bad."
        );
    }
}
