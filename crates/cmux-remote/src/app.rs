//! The app shell: splash, tab routing, and the floating tab bar, ported from
//! `ios/CmuxRemote/ContentView.swift` and the window setup of `CmuxRemoteApp.swift`.

use std::collections::BTreeMap;

use eframe::egui::{self, Key, Modifiers, Ui, UiBuilder};

use crate::anim::{self, TAB_SPRING};
use crate::cli::Options;
use crate::layout::SizeClass;
use crate::sample;
use crate::theme;
use crate::view_model::{Tab, TestNotificationStatus, UiAction, ViewModel, WorkspaceActivity};
use crate::views::active::{self, ActiveEvent, ActiveUi};
use crate::views::drawer::{self, Sheet};
use crate::views::splash::SplashState;
use crate::views::tab_bar::{self, Switch};
use crate::views::workspaces::WorkspacesUi;
use crate::views::{inbox, settings, workspaces};

/// How long the content fades in after the splash (`withAnimation(.easeOut(duration: 0.22))`).
const CONTENT_FADE: f64 = 0.22;

/// Who runs the actions the views emit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionMode {
    /// The caller drains them with [`CmuxApp::drain_actions`] and runs them on the stores.
    Queue,
    /// The shell applies them to its own view model with [`sample::apply`]. Used until the
    /// stores are wired in.
    Local,
}

/// A tab change made from the tab bar, which animates (`withAnimation(.spring(…))`). Other
/// tab changes, such as opening a workspace or going back, happen at once, as in Swift.
#[derive(Debug, Clone, Copy)]
struct TabTransition {
    from: Tab,
    started: f64,
}

/// The app.
pub struct CmuxApp {
    /// What the screens render. The caller keeps it in sync with the stores.
    pub vm: ViewModel,
    tab: Tab,
    splash: Option<SplashState>,
    content_shown_at: Option<f64>,
    workspaces_ui: WorkspacesUi,
    drawer: Option<Sheet>,
    active_ui: ActiveUi,
    /// The tab the last frame showed, to notice when a screen appears.
    last_tab: Option<Tab>,
    /// How many times each tab has appeared. A screen that appears again starts fresh, as
    /// SwiftUI rebuilds the view and its `@State`, including its scroll position.
    appearances: BTreeMap<&'static str, u64>,
    transition: Option<TabTransition>,
    actions: Vec<UiAction>,
    mode: ActionMode,
}

impl CmuxApp {
    /// A shell over `vm`. The splash runs unless `options.skip_splash`.
    pub fn new(vm: ViewModel, options: &Options, mode: ActionMode) -> Self {
        Self {
            vm,
            tab: Tab::Workspaces,
            splash: (!options.skip_splash).then(SplashState::default),
            content_shown_at: None,
            workspaces_ui: WorkspacesUi::default(),
            drawer: None,
            active_ui: ActiveUi::default(),
            last_tab: None,
            appearances: BTreeMap::new(),
            transition: None,
            actions: Vec::new(),
            mode,
        }
    }

    /// The shell over the static demo sample, applying actions locally.
    pub fn sample(options: &Options) -> Self {
        Self::new(sample::demo(), options, ActionMode::Local)
    }

    /// The shell a launch opens. `cmux.demoMode` defaults to off (`CmuxRemoteApp.swift:18`),
    /// so a plain launch starts offline with no workspaces; `--demo` starts the demo sample.
    /// Both apply actions locally until the stores are wired in.
    pub fn launch(options: &Options) -> Self {
        if options.demo {
            Self::sample(options)
        } else {
            Self::new(ViewModel::default(), options, ActionMode::Local)
        }
    }

    /// The selected tab.
    pub fn tab(&self) -> Tab {
        self.tab
    }

    /// Whether the splash is still showing.
    pub fn splash_visible(&self) -> bool {
        self.splash.is_some()
    }

    /// Whether the surface drawer is on screen.
    pub fn drawer_open(&self) -> bool {
        self.drawer.is_some()
    }

    /// ACTIVE's egui view state: the terminal's zoom and selection, and the close dialog.
    pub fn active_ui(&self) -> &ActiveUi {
        &self.active_ui
    }

    /// ACTIVE's egui view state, for tests that drive the selection.
    pub fn active_ui_mut(&mut self) -> &mut ActiveUi {
        &mut self.active_ui
    }

    /// How many times Settings has appeared. Swift keeps the test notification status in
    /// the view's `@State`, so a round trip that finishes after Settings was left and
    /// reopened changes nothing. Note this number when the round trip starts, and drop its
    /// result if it has changed.
    pub fn settings_appearance(&self) -> u64 {
        self.appearance(Tab::Settings)
    }

    /// How many times Workspaces has appeared. The rename and close ids and the error banner
    /// are `@State` on the Swift list, so a rename or close that finishes after the list was
    /// left and reopened changes nothing there. Note this number when the action starts, and
    /// drop its result if it has changed.
    pub fn workspaces_appearance(&self) -> u64 {
        self.appearance(Tab::Workspaces)
    }

    /// Takes the actions the views emitted since the last call.
    pub fn drain_actions(&mut self) -> Vec<UiAction> {
        std::mem::take(&mut self.actions)
    }

    /// Draws one frame into `ui`, which should cover the window.
    pub fn show(&mut self, ui: &mut Ui) {
        let screen = ui.max_rect();
        ui.painter().rect_filled(screen, 0.0, theme::CANVAS);
        let now = ui.input(|i| i.time);

        // ContentView sits under the splash from launch, so its screens appear (and the
        // list's `.task` refreshes) before the splash is gone.
        if self.last_tab != Some(self.tab) {
            self.appear(self.tab);
            self.last_tab = Some(self.tab);
        }

        if let Some(splash) = &mut self.splash {
            if splash.show(ui) {
                self.splash = None;
                self.content_shown_at = Some(now);
            } else {
                self.apply_local();
                return;
            }
        }
        let opacity = self.content_opacity(now);
        if opacity < 1.0 {
            ui.ctx().request_repaint();
        }

        let progress = match self.transition {
            Some(t) if now - t.started < TAB_SPRING.settle_time() => {
                ui.ctx().request_repaint();
                // Spring progress, narrowed for drawing.
                #[allow(clippy::cast_possible_truncation)]
                let p = TAB_SPRING.value(now - t.started) as f32;
                Some((t.from, p))
            }
            _ => {
                self.transition = None;
                None
            }
        };

        let size_class = SizeClass::from_width(screen.width());
        let bottom_inset = |tab: Tab| {
            if tab == Tab::Active {
                0.0
            } else {
                tab_bar::reserved_height(size_class)
            }
        };

        // The old screen fades out under the new one (the default `.opacity` transition).
        if let Some((from, p)) = progress {
            let mut old = ui.new_child(UiBuilder::new().max_rect(screen).id_salt((
                "content",
                from.title(),
                self.appearance(from),
            )));
            old.disable();
            old.set_opacity(opacity * (1.0 - p).clamp(0.0, 1.0));
            let mut discarded = Vec::new();
            self.show_tab(&mut old, from, bottom_inset(from), &mut discarded);
        }
        let mut content = ui.new_child(UiBuilder::new().max_rect(screen).id_salt((
            "content",
            self.tab.title(),
            self.appearance(self.tab),
        )));
        content.set_opacity(opacity * progress.map_or(1.0, |(_, p)| p.clamp(0.0, 1.0)));
        let mut actions = std::mem::take(&mut self.actions);
        self.show_tab(&mut content, self.tab, bottom_inset(self.tab), &mut actions);
        self.actions = actions;

        // The bar leaves ACTIVE hidden; going there from the bar slides it away.
        let hide = match progress {
            Some((from, p)) if self.tab == Tab::Active && from != Tab::Active => p.clamp(0.0, 1.0),
            _ if self.tab == Tab::Active => 1.0,
            _ => 0.0,
        };
        if hide < 1.0 {
            let mut bar = ui.new_child(UiBuilder::new().max_rect(screen).id_salt("tab-bar"));
            bar.set_opacity(opacity);
            let switch = progress.map(|(from, p)| Switch { from, progress: p });
            if let Some(tab) = tab_bar::show(
                &mut bar,
                screen,
                self.tab,
                self.vm.inbox.unread_count(),
                switch,
                hide,
            ) && tab != self.tab
            {
                self.transition = Some(TabTransition {
                    from: self.tab,
                    started: now,
                });
                self.tab = tab;
            }
        }

        if let Some(sheet) = &mut self.drawer {
            let output = drawer::show(ui, screen, &self.vm.workspaces, sheet);
            if let Some(action) = output.picked {
                // `onPick` selects the workspace (the action), then shows the surface.
                let follow_ups = match &action {
                    UiAction::PickSurface {
                        workspace_id,
                        surface_id,
                    } if self.tab == Tab::Active => {
                        self.vm.active.pick_surface(workspace_id, surface_id)
                    }
                    _ => Vec::new(),
                };
                self.actions.push(action);
                self.actions.extend(follow_ups);
            }
            if output.finished {
                self.drawer = None;
            }
        }

        self.handle_shortcuts(ui);
        self.apply_local();
    }

    /// A screen appears: it starts with fresh `@State`.
    fn appear(&mut self, tab: Tab) {
        *self.appearances.entry(tab.title()).or_insert(0) += 1;
        match tab {
            Tab::Workspaces => {
                // The list's `@State` starts over: the filter, the pending dialogs, the
                // rename and close in flight, and the error banner.
                self.workspaces_ui = WorkspacesUi::default();
                self.vm.workspace_activity = WorkspaceActivity::default();
                // `.task { await store.refresh() }`.
                self.actions.push(UiAction::RefreshWorkspaces);
            }
            Tab::Settings => {
                // `localStatus` and `roundTripStatus` start `.idle`.
                self.vm.settings.local_test_status = TestNotificationStatus::Idle;
                self.vm.settings.round_trip_status = TestNotificationStatus::Idle;
            }
            Tab::Active => {
                // `WorkspaceView`'s `@State` starts over, then its `.task` runs.
                self.active_ui = ActiveUi::default();
                let actions = self.vm.active.appear(&self.vm.workspaces);
                self.actions.extend(actions);
            }
            Tab::Inbox => {}
        }
    }

    fn appearance(&self, tab: Tab) -> u64 {
        self.appearances.get(tab.title()).copied().unwrap_or(0)
    }

    fn apply_local(&mut self) {
        if self.mode == ActionMode::Local {
            sample::apply_all(&mut self.vm, std::mem::take(&mut self.actions));
        }
    }

    fn content_opacity(&self, now: f64) -> f32 {
        match self.content_shown_at {
            None => 1.0,
            Some(start) => {
                // An opacity in 0..=1; narrowing to f32 is intended.
                #[allow(clippy::cast_possible_truncation)]
                let opacity = anim::ease_out((now - start) / CONTENT_FADE) as f32;
                opacity
            }
        }
    }

    fn show_tab(&mut self, ui: &mut Ui, tab: Tab, bottom_inset: f32, actions: &mut Vec<UiAction>) {
        match tab {
            Tab::Workspaces => {
                let before = actions.len();
                workspaces::show(
                    ui,
                    &mut self.vm,
                    &mut self.workspaces_ui,
                    bottom_inset,
                    actions,
                );
                // `onSelect`: mark the workspace seen (the store's job) and open ACTIVE.
                if actions[before..]
                    .iter()
                    .any(|a| matches!(a, UiAction::SelectWorkspace { .. }))
                {
                    self.tab = Tab::Active;
                }
            }
            Tab::Active => match active::show(
                ui,
                &mut self.vm,
                &mut self.active_ui,
                self.drawer.is_none(),
                actions,
            ) {
                Some(ActiveEvent::Back) => self.tab = Tab::Workspaces,
                Some(ActiveEvent::OpenDrawer) => self.drawer = Some(Sheet::default()),
                None => {}
            },
            Tab::Inbox => inbox::show(ui, &self.vm),
            Tab::Settings => settings::show(ui, &mut self.vm, bottom_inset, actions),
        }
    }

    /// F5 and Ctrl+R refresh the list: a desktop addition next to pull to refresh.
    fn handle_shortcuts(&mut self, ui: &Ui) {
        if self.tab != Tab::Workspaces || self.workspaces_ui.dialog_open() || self.drawer.is_some()
        {
            return;
        }
        let refresh = ui.input_mut(|i| {
            i.consume_key(Modifiers::NONE, Key::F5) || i.consume_key(Modifiers::COMMAND, Key::R)
        });
        if refresh {
            self.actions.push(UiAction::RefreshWorkspaces);
        }
    }
}

impl eframe::App for CmuxApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}

/// Window options: title and app id `cmux-remote`, a phone-or-wider minimum size.
pub fn native_options() -> eframe::NativeOptions {
    eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("cmux-remote")
            .with_app_id("cmux-remote")
            .with_inner_size([1100.0, 760.0])
            .with_min_inner_size([360.0, 560.0]),
        ..Default::default()
    }
}

/// Opens the window and runs until it closes.
pub fn run(options: Options) -> eframe::Result {
    eframe::run_native(
        "cmux-remote",
        native_options(),
        Box::new(move |cc| {
            theme::install(&cc.egui_ctx);
            Ok(Box::new(CmuxApp::launch(&options)))
        }),
    )
}
