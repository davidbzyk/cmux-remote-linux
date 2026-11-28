//! The app shell: splash, tab routing, and the floating tab bar, ported from
//! `ios/CmuxRemote/ContentView.swift` and the window setup of `CmuxRemoteApp.swift`.

use eframe::egui::{self, Key, Modifiers, Rect, Ui, UiBuilder};

use crate::cli::Options;
use crate::layout::SizeClass;
use crate::sample;
use crate::theme;
use crate::view_model::{Tab, UiAction, ViewModel};
use crate::views::active::{self, ActiveEvent};
use crate::views::drawer::{self, DrawerEvent};
use crate::views::splash::SplashState;
use crate::views::workspaces::WorkspacesUi;
use crate::views::{inbox, settings, tab_bar, workspaces};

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

/// The app.
pub struct CmuxApp {
    /// What the screens render. The caller keeps it in sync with the stores.
    pub vm: ViewModel,
    tab: Tab,
    splash: Option<SplashState>,
    content_shown_at: Option<f64>,
    workspaces_ui: WorkspacesUi,
    drawer_open: bool,
    /// The tab the last frame showed, to notice when the Workspaces list appears.
    last_tab: Option<Tab>,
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
            drawer_open: false,
            last_tab: None,
            actions: Vec::new(),
            mode,
        }
    }

    /// The shell over the static demo sample, applying actions locally.
    pub fn sample(options: &Options) -> Self {
        Self::new(sample::demo(), options, ActionMode::Local)
    }

    /// The selected tab.
    pub fn tab(&self) -> Tab {
        self.tab
    }

    /// Whether the splash is still showing.
    pub fn splash_visible(&self) -> bool {
        self.splash.is_some()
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

        if let Some(splash) = &mut self.splash {
            if !splash.show(ui) {
                return;
            }
            self.splash = None;
            self.content_shown_at = Some(now);
        }
        let opacity = self.content_opacity(now);
        if opacity < 1.0 {
            ui.ctx().request_repaint();
        }

        if self.last_tab != Some(self.tab) && self.tab == Tab::Workspaces {
            // `.task { await store.refresh() }` on the list.
            self.actions.push(UiAction::RefreshWorkspaces);
        }
        self.last_tab = Some(self.tab);

        let size_class = SizeClass::from_width(screen.width());
        let shows_tab_bar = self.tab != Tab::Active;
        let bottom_inset = if shows_tab_bar {
            tab_bar::RESERVED_HEIGHT
        } else {
            0.0
        };

        let mut content = ui.new_child(UiBuilder::new().max_rect(screen).id_salt("content"));
        content.set_opacity(opacity);
        self.show_tab(&mut content, screen, size_class, bottom_inset);

        if shows_tab_bar {
            let mut bar = ui.new_child(UiBuilder::new().max_rect(screen).id_salt("tab-bar"));
            bar.set_opacity(opacity);
            if let Some(tab) = tab_bar::show(&mut bar, screen, self.tab, self.vm.inbox.unread_count)
            {
                self.tab = tab;
            }
        }

        if self.drawer_open {
            match drawer::show(ui, screen, &self.vm.workspaces) {
                DrawerEvent::Open => {}
                DrawerEvent::Dismissed => self.drawer_open = false,
                DrawerEvent::Picked(action) => {
                    self.drawer_open = false;
                    self.actions.push(action);
                }
            }
        }

        self.handle_shortcuts(ui);

        if self.mode == ActionMode::Local {
            for action in std::mem::take(&mut self.actions) {
                sample::apply(&mut self.vm, &action);
            }
        }
    }

    fn content_opacity(&self, now: f64) -> f32 {
        match self.content_shown_at {
            None => 1.0,
            Some(start) => {
                // An opacity in 0..=1; narrowing to f32 is intended.
                #[allow(clippy::cast_possible_truncation)]
                let t = ((now - start) / CONTENT_FADE) as f32;
                let t = t.clamp(0.0, 1.0);
                // Ease out.
                1.0 - (1.0 - t) * (1.0 - t)
            }
        }
    }

    fn show_tab(&mut self, ui: &mut Ui, screen: Rect, size_class: SizeClass, bottom_inset: f32) {
        match self.tab {
            Tab::Workspaces => {
                let before = self.actions.len();
                workspaces::show(
                    ui,
                    &mut self.vm,
                    &mut self.workspaces_ui,
                    bottom_inset,
                    &mut self.actions,
                );
                // `onSelect`: mark the workspace seen (the store's job) and open ACTIVE.
                if self.actions[before..]
                    .iter()
                    .any(|a| matches!(a, UiAction::SelectWorkspace { .. }))
                {
                    self.tab = Tab::Active;
                }
            }
            Tab::Active => match active::show(ui, &self.vm, size_class) {
                Some(ActiveEvent::Back) => self.tab = Tab::Workspaces,
                Some(ActiveEvent::OpenDrawer) => self.drawer_open = true,
                None => {}
            },
            Tab::Inbox => inbox::show(ui, &self.vm),
            Tab::Settings => settings::show(ui, &mut self.vm, bottom_inset, &mut self.actions),
        }
        let _ = screen;
    }

    fn handle_shortcuts(&mut self, ui: &Ui) {
        if self.tab != Tab::Workspaces || self.workspaces_ui.dialog_open() || self.drawer_open {
            return;
        }
        // Desktop stand-in for pull to refresh.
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
            let mut app = CmuxApp::sample(&options);
            app.vm.settings.demo_mode = options.demo || app.vm.settings.demo_mode;
            Ok(Box::new(app))
        }),
    )
}
