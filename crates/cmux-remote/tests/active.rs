//! Headless UI tests for ACTIVE, ported from `WorkspaceAccessoryLayoutUITests`,
//! `TerminalSelectionUITests`, and the ACTIVE parts of `SmokeUITests`, without a window or
//! GPU. Tests that need the sends answered run the wired app in demo mode, where
//! cmux-client's demo dispatch answers each send and the store reports the same `Sent …`
//! line, as Swift's UI tests run on its demo dispatch. Tests that only check the actions a
//! view queues run the plain shell, which runs nothing.

use cmux_client::stores::{
    EpochReason, HistoryError, HistorySupport, InputStatus, SurfaceState, TerminalScreen,
};
use cmux_proto::CursorPos;
use cmux_proto::history::TerminalHistoryResult;
use cmux_remote::active_state::TerminalSurface;
use cmux_remote::app::CmuxApp;
use cmux_remote::cli::Options;
use cmux_remote::composer::TerminalInputMode;
use cmux_remote::theme;
use cmux_remote::view_model::UiAction;
use cmux_remote::wiring::WiredApp;
use eframe::egui::{
    self, Color32, Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, OutputCommand,
    PointerButton, Pos2, Rect, Shape, TouchPhase, Vec2, ViewportCommand, pos2, vec2,
};
use eframe::epaint::ColorMode;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::{Harness, HarnessBuilder};

mod support;

/// An iPhone-sized compact window.
const COMPACT: [f32; 2] = [430.0, 932.0];
/// A desktop-sized regular window.
const REGULAR: [f32; 2] = [1100.0, 760.0];

fn options() -> Options {
    Options { skip_splash: true }
}

/// What a test drives: the plain shell, which only queues actions, or the wired demo app,
/// which runs them.
trait App: 'static {
    fn shell(&self) -> &CmuxApp;
    /// Whether every store call has reported. The plain shell makes none.
    fn idle(&self) -> bool;
}

impl App for CmuxApp {
    fn shell(&self) -> &CmuxApp {
        self
    }

    fn idle(&self) -> bool {
        true
    }
}

impl App for WiredApp {
    fn shell(&self) -> &CmuxApp {
        WiredApp::shell(self)
    }

    fn idle(&self) -> bool {
        self.pending_actions() == 0
    }
}

fn builder<S>(size: [f32; 2]) -> HarnessBuilder<S> {
    Harness::builder()
        .with_size(size)
        // A quarter second per frame: the long press, paste wait, and zoom tests count on it.
        .with_step_dt(0.25)
        .with_max_steps(12)
        // Demo rows hold box-drawing and Hangul text; the app draws those with system fonts.
        .allow_missing_glyphs()
        .with_context_setup(theme::install)
}

/// The plain shell on the fixed demo view model.
fn plain(size: [f32; 2]) -> Harness<'static, CmuxApp> {
    let app = CmuxApp::new(support::demo(), &options());
    builder(size).build_eframe(move |_| app)
}

/// Runs frames until the UI is at rest and every store call the frames queued has
/// reported. A surface create or close in flight keeps the busy spinner turning, so a run
/// that starts while a call is out may not come to rest; it is tried again once the calls
/// are done.
fn settle<S: App>(harness: &mut Harness<'_, S>) {
    for _ in 0..8 {
        if harness.try_run().is_ok() && harness.state().idle() {
            return;
        }
        support::wait_until(harness, "the store calls", |h| h.state().idle());
    }
    // Still not at rest: let `run` say why.
    harness.run();
    assert!(harness.state().idle(), "store calls still out");
}

/// The demo app showing ACTIVE for `workspace`, once its first surface is painted and the
/// battery is in.
fn open(workspace: &str, size: [f32; 2]) -> Harness<'static, WiredApp> {
    let launch = support::demo_launch();
    let mut harness =
        builder(size).build_eframe(move |cc| WiredApp::new(&cc.egui_ctx, &options(), launch));
    support::wait_until(&mut harness, "the demo workspaces", |h| {
        h.query_by_label(workspace).is_some()
    });
    harness.get_by_label(workspace).click();
    support::wait_until(&mut harness, "the first surface", |h| {
        let active = &h.state().shell().vm.active;
        active.surface.rev > 0 && active.battery.percent.is_some() && h.state().idle()
    });
    settle(&mut harness);
    harness
}

/// The node with an iOS accessibility identifier.
fn by_id<'h, S: App>(harness: &'h Harness<'_, S>, id: &'h str) -> egui_kittest::Node<'h> {
    harness.get_by(move |node| node.author_id() == Some(id))
}

fn has_id<S: App>(harness: &Harness<'_, S>, id: &str) -> bool {
    harness
        .query_all_by(|node| node.author_id() == Some(id))
        .next()
        .is_some()
}

fn count_id<S: App>(harness: &Harness<'_, S>, id: &str) -> usize {
    harness
        .query_all_by(|node| node.author_id() == Some(id))
        .count()
}

fn rect<S: App>(harness: &Harness<'_, S>, id: &str) -> Rect {
    by_id(harness, id).rect()
}

fn tap<S: App>(harness: &mut Harness<'_, S>, id: &str) {
    by_id(harness, id).click();
    settle(harness);
}

/// `app.staticTexts["InputStatusMessage"].label`. egui carries a label's text as the
/// AccessKit value.
fn status<S: App>(harness: &Harness<'_, S>) -> String {
    value(harness, "InputStatusMessage")
}

fn focused<S: App>(harness: &Harness<'_, S>, id: &str) -> bool {
    by_id(harness, id).accesskit_node().is_focused()
}

fn value<S: App>(harness: &Harness<'_, S>, id: &str) -> String {
    by_id(harness, id).value().unwrap_or_default()
}

fn type_command<S: App>(harness: &mut Harness<'_, S>, text: &str) {
    tap(harness, "CommandComposerField");
    harness.event(Event::Text(text.to_owned()));
    settle(harness);
}

// MARK: WorkspaceAccessoryLayoutUITests

/// `assertOptionUpRow`: one Option-Up key, on the space key's row and after it, inside the
/// panel, at least 44 by 34.
fn assert_option_up_row<S: App>(harness: &Harness<'_, S>) {
    assert_eq!(count_id(harness, "OptionUpShortcutButton"), 1);
    let shortcut = rect(harness, "OptionUpShortcutButton");
    assert!(shortcut.width() >= 44.0, "{shortcut:?}");
    assert!(shortcut.height() >= 34.0, "{shortcut:?}");
    let space = rect(harness, "send space for omx selection");
    assert!((shortcut.center().y - space.center().y).abs() <= 1.0);
    assert!(shortcut.left() >= space.right(), "{shortcut:?} {space:?}");
    let panel = rect(harness, "TerminalAccessoryPanel");
    assert!(
        shortcut.bottom() <= panel.bottom(),
        "{shortcut:?} {panel:?}"
    );
}

/// `assertOptionDownRow`.
fn assert_option_down_row<S: App>(harness: &Harness<'_, S>) {
    assert_eq!(count_id(harness, "OptionDownShortcutButton"), 1);
    let shortcut = rect(harness, "OptionDownShortcutButton");
    assert!(shortcut.width() >= 44.0, "{shortcut:?}");
    assert!(shortcut.height() >= 34.0, "{shortcut:?}");
    let option_up = rect(harness, "OptionUpShortcutButton");
    assert!((shortcut.center().y - option_up.center().y).abs() <= 1.0);
    assert!(shortcut.left() >= option_up.right());
    let panel = rect(harness, "TerminalAccessoryPanel");
    assert!(shortcut.right() <= panel.right(), "{shortcut:?} {panel:?}");
    assert!(
        shortcut.bottom() <= panel.bottom(),
        "{shortcut:?} {panel:?}"
    );
}

#[test]
fn option_up_sends_a_modified_key_from_the_bottom_row() {
    for size in [COMPACT, REGULAR] {
        let mut harness = open("agent-lab", size);
        assert_option_up_row(&harness);

        tap(&mut harness, "CommandComposerField");
        assert!(focused(&harness, "CommandComposerField"));
        assert_option_up_row(&harness);
        tap(&mut harness, "OptionUpShortcutButton");
        assert_eq!(status(&harness), "Sent alt+up");
        // "Sending a shortcut must preserve keyboard focus".
        assert!(focused(&harness, "CommandComposerField"));

        tap(&mut harness, "InputModeToggleButton");
        assert!(has_id(&harness, "LiveInputField"));
        tap(&mut harness, "esc");
        assert_eq!(status(&harness), "Sent esc");
        tap(&mut harness, "OptionUpShortcutButton");
        assert_eq!(status(&harness), "Sent alt+up");
    }
}

#[test]
fn option_down_sends_a_modified_key_beside_option_up() {
    for size in [COMPACT, REGULAR] {
        let mut harness = open("agent-lab", size);
        assert_option_down_row(&harness);
        tap(&mut harness, "OptionDownShortcutButton");
        assert_eq!(status(&harness), "Sent alt+down");
        tap(&mut harness, "CommandComposerField");
        assert_option_down_row(&harness);
    }
}

#[test]
fn scroll_to_bottom_stays_between_file_attachment_and_submit() {
    for size in [COMPACT, REGULAR] {
        let mut harness = open("agent-lab", size);
        for _ in 0..2 {
            assert_option_up_row(&harness);
            assert_eq!(count_id(&harness, "TerminalScrollToBottomButton"), 1);
            let panel = rect(&harness, "TerminalAccessoryPanel");
            let files = rect(&harness, "AttachmentFileButton");
            let scroll = rect(&harness, "TerminalScrollToBottomButton");
            let submit = rect(&harness, "CommandSubmitButton");
            assert!(files.right() <= scroll.left(), "{files:?} {scroll:?}");
            assert!(scroll.right() <= submit.left(), "{scroll:?} {submit:?}");
            assert!(scroll.top() >= panel.top() && scroll.bottom() <= panel.bottom());
            tap(&mut harness, "CommandComposerField");
        }
    }
}

/// The fills of the rectangles that cover all of `rect`.
fn painted_under<S: App>(harness: &Harness<'_, S>, rect: Rect) -> Vec<Color32> {
    fn walk(shape: &Shape, rect: Rect, out: &mut Vec<Color32>) {
        match shape {
            Shape::Vec(shapes) => shapes.iter().for_each(|shape| walk(shape, rect, out)),
            Shape::Rect(r) if r.rect.contains_rect(rect) => out.push(r.fill),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for clipped in &harness.output().shapes {
        walk(&clipped.shape, rect, &mut out);
    }
    out
}

/// Every color painted by a shape that lies inside `rect`, from the shapes' fills and strokes.
fn colors_in<S: App>(harness: &Harness<'_, S>, rect: Rect) -> Vec<Color32> {
    fn walk(shape: &Shape, rect: Rect, out: &mut Vec<Color32>) {
        match shape {
            Shape::Vec(shapes) => {
                for shape in shapes {
                    walk(shape, rect, out);
                }
            }
            Shape::Rect(r) if rect.contains_rect(r.rect) => {
                out.push(r.fill);
                out.push(r.stroke.color);
            }
            Shape::Circle(c) if rect.contains(c.center) => {
                out.push(c.fill);
                out.push(c.stroke.color);
            }
            Shape::LineSegment { points, stroke } if points.iter().all(|p| rect.contains(*p)) => {
                out.push(stroke.color);
            }
            Shape::Path(path) if path.points.iter().all(|p| rect.contains(*p)) => {
                out.push(path.fill);
                if let ColorMode::Solid(color) = path.stroke.color {
                    out.push(color);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for clipped in &harness.output().shapes {
        walk(&clipped.shape, rect, &mut out);
    }
    out.retain(|color| *color != Color32::TRANSPARENT);
    out
}

/// The M6 controls are drawn as Swift draws them, on the raised surface with a divider
/// border and their icons: the files button in muted while it cannot present
/// (`TerminalArtifactControlSlot.swift:135-149`), the paperclip at 0.55 opacity while disabled
/// (`AttachmentPicker.swift:14-29`), and the photo button dimmed the same way until M6.
#[test]
fn the_planned_attachment_controls_show_their_icons() {
    let harness = open("agent-lab", COMPACT);
    let dim = |color: Color32| color.gamma_multiply(theme::ATTACHMENT_DISABLED_OPACITY);
    for (id, fill, border, icon) in [
        (
            "TerminalFilesButton",
            theme::SURFACE_RAISED,
            theme::DIVIDER,
            theme::MUTED,
        ),
        (
            "AttachmentFileButton",
            dim(theme::SURFACE_RAISED),
            dim(theme::DIVIDER),
            dim(theme::INK),
        ),
        (
            "CommandPhotoAttachButton",
            dim(theme::SURFACE_RAISED),
            dim(theme::DIVIDER),
            dim(theme::INK),
        ),
    ] {
        let button = rect(&harness, id);
        let colors = colors_in(&harness, button.expand(0.5));
        assert!(colors.contains(&fill), "{id} fill: {colors:?}");
        assert!(colors.contains(&border), "{id} border: {colors:?}");
        let glyph = Rect::from_center_size(button.center(), Vec2::splat(14.0));
        let icon_colors = colors_in(&harness, glyph);
        assert!(icon_colors.contains(&icon), "{id} icon: {icon_colors:?}");
        let node = by_id(&harness, id);
        assert!(node.accesskit_node().is_disabled(), "{id}");
        assert!(
            node.accesskit_node()
                .label()
                .is_some_and(|label| label.ends_with("(planned)")),
            "{id}"
        );
    }
}

// MARK: SmokeUITests

#[test]
fn the_ipad_landscape_deck_leaves_the_terminal_most_of_the_height() {
    let mut harness = open("agent-lab", REGULAR);
    let window = Rect::from_min_size(Pos2::ZERO, REGULAR.into());
    let accessory = rect(&harness, "TerminalAccessoryPanel");
    assert!(
        accessory.height() <= window.height() * 0.15 + 2.0,
        "{accessory:?}"
    );
    let viewport = rect(&harness, "TerminalViewport");
    assert!(viewport.width() > window.width() * 0.9, "{viewport:?}");
    let field = rect(&harness, "CommandComposerField");
    assert!(field.width() >= 44.0 && field.height() >= 44.0, "{field:?}");
    for id in [
        "InputModeToggleButton",
        "CommandKeyboardDismissButton",
        "CommandBackspaceButton",
        "CommandPasteButton",
        "CommandPhotoAttachButton",
        "CommandSubmitButton",
        "esc",
        "send ctrl c",
        "send slash new shortcut",
        "send space for omx selection",
        "OptionUpShortcutButton",
        "OptionDownShortcutButton",
    ] {
        let button = rect(&harness, id);
        assert!(button.width() >= 44.0, "{id} {button:?}");
        assert!(button.height() >= 44.0, "{id} {button:?}");
    }

    type_command(&mut harness, "pwd");
    harness.key_press(Key::Enter);
    settle(&mut harness);
    assert!(
        status(&harness).contains("Sent pwd"),
        "{}",
        status(&harness)
    );
    assert!(rect(&harness, "esc").width() >= 44.0);
}

#[test]
fn the_terminal_viewport_is_opaque_black() {
    for size in [COMPACT, REGULAR] {
        let harness = open("agent-lab", size);
        assert!(has_id(&harness, "TerminalViewport"));
        assert_eq!(value(&harness, "TerminalCanvasBackground"), "opaque-black");
        // The value is a constant, as in Swift; the paint behind it is checked too. The GPU
        // snapshots sample the rendered pixel (`the_terminal_viewport_paints_opaque_black`).
        assert_eq!(theme::TERMINAL_VIEWPORT_BG, Color32::BLACK);
        let viewport = rect(&harness, "TerminalViewport");
        assert!(
            painted_under(&harness, viewport).contains(&theme::TERMINAL_VIEWPORT_BG),
            "{size:?}"
        );
        let submit = rect(&harness, "CommandSubmitButton");
        assert!(
            submit.width() <= 46.0 && submit.height() <= 46.0,
            "{submit:?}"
        );
    }
}

#[test]
fn the_command_composer_dispatches_input() {
    let mut harness = open("agent-lab", COMPACT);
    assert!(has_id(&harness, "TerminalScrollToBottomButton"));
    type_command(&mut harness, "pwd");
    tap(&mut harness, "CommandSubmitButton");
    assert!(
        status(&harness).contains("Sent pwd"),
        "{}",
        status(&harness)
    );
    assert_eq!(value(&harness, "CommandComposerField"), "");

    for (id, sent) in [
        ("esc", "Sent esc"),
        ("send ctrl c", "Sent ctrl+c"),
        ("send up arrow", "Sent up"),
        ("send down arrow", "Sent down"),
        ("send slash new shortcut", "Sent /new"),
        ("send space for omx selection", "Sent text"),
    ] {
        tap(&mut harness, id);
        assert!(
            status(&harness).contains(sent),
            "{id}: {}",
            status(&harness)
        );
    }
}

/// The desktop's Enter key: it submits, and Shift+Enter starts a new line instead.
#[test]
fn enter_submits_and_shift_enter_adds_a_line() {
    let mut harness = open("agent-lab", COMPACT);
    type_command(&mut harness, "echo one");
    harness.key_press_modifiers(Modifiers::SHIFT, Key::Enter);
    settle(&mut harness);
    harness.event(Event::Text("echo two".to_owned()));
    settle(&mut harness);
    assert_eq!(
        value(&harness, "CommandComposerField"),
        "echo one\necho two"
    );

    harness.key_press(Key::Enter);
    settle(&mut harness);
    // `submitCommand` sends one line: newlines become spaces.
    assert_eq!(status(&harness), "Sent echo one echo two");
    assert_eq!(value(&harness, "CommandComposerField"), "");
    assert!(focused(&harness, "CommandComposerField"));
}

#[test]
fn the_surface_chip_bar_creates_and_closes_surfaces() {
    let mut harness = open("Selection Lab", COMPACT);
    assert!(has_id(&harness, "NewSurfaceButton"));
    assert!(harness.query_by_label("Truecolor Copy").is_some());
    assert!(
        harness
            .query_by_label("Close surface Truecolor Copy")
            .is_none(),
        "the last surface chip has no close button"
    );

    tap(&mut harness, "NewSurfaceButton");
    assert!(harness.query_by_label("shell 2").is_some());
    harness.get_by_label("Close surface Truecolor Copy").click();
    settle(&mut harness);
    harness.get_by_label("Close Truecolor Copy").click();
    settle(&mut harness);

    assert!(harness.query_by_label("Truecolor Copy").is_none());
    assert!(harness.query_by_label("shell 2").is_some());
    assert!(
        harness.query_by_label("Close surface shell 2").is_none(),
        "the close button hides again at one surface"
    );
}

#[test]
fn the_deck_keeps_the_terminal_and_controls_visible() {
    let mut harness = open("agent-lab", COMPACT);
    let window = Rect::from_min_size(Pos2::ZERO, COMPACT.into());
    assert!(!value(&harness, "TerminalViewport").is_empty());
    let accessory = rect(&harness, "TerminalAccessoryPanel");
    // The Swift test allows 4 pt below the panel. Swift's layout keeps the panel inside the
    // bottom safe area, which the port models as the device inset (34 pt compact), as the
    // tab bar does. Which of the two a device shows is not verified.
    assert!(
        window.bottom() - accessory.bottom() <= 34.0 + 4.0,
        "{accessory:?}"
    );
    let viewport = rect(&harness, "TerminalViewport");
    assert!(viewport.height() > window.height() * 0.32, "{viewport:?}");

    type_command(&mut harness, "x");
    for id in [
        "CommandComposerField",
        "CommandKeyboardDismissButton",
        "CommandBackspaceButton",
        "CommandPasteButton",
        "CommandPhotoAttachButton",
        "CommandSubmitButton",
        "esc",
        "send ctrl c",
        "send slash new shortcut",
        "send space for omx selection",
    ] {
        let control = rect(&harness, id);
        assert!(window.contains_rect(control), "{id} {control:?}");
    }
    assert!(rect(&harness, "CommandComposerField").top() > 140.0);

    // "Scroll-to-bottom must not steal focus".
    tap(&mut harness, "TerminalScrollToBottomButton");
    assert!(focused(&harness, "CommandComposerField"));
    // The dismiss key drops it.
    tap(&mut harness, "CommandKeyboardDismissButton");
    assert!(!focused(&harness, "CommandComposerField"));
}

#[test]
fn live_input_sends_characters_without_submit() {
    let mut harness = open("agent-lab", COMPACT);
    tap(&mut harness, "InputModeToggleButton");
    assert!(focused(&harness, "LiveInputField"));
    harness.event(Event::Text("a".to_owned()));
    settle(&mut harness);
    assert!(value(&harness, "LiveInputField").contains('a'));
    assert!(status(&harness).contains("Sent a"), "{}", status(&harness));
}

// MARK: LIVE passthrough (a desktop addition)

/// The keys among `actions`' sends, encoded, and the texts, in order.
fn sent(actions: &[UiAction]) -> Vec<String> {
    sends(actions)
        .into_iter()
        .filter_map(|action| match action {
            UiAction::SendKey { key, .. } => Some(key.encode()),
            UiAction::SendText { text, .. } => Some(format!("text {}", text.as_str())),
            _ => None,
        })
        .collect()
}

#[test]
fn live_input_passes_physical_keys_through() {
    let mut harness = open("agent-lab", COMPACT);
    tap(&mut harness, "InputModeToggleButton");

    harness.key_press_modifiers(Modifiers::ALT, Key::ArrowUp);
    settle(&mut harness);
    assert_eq!(status(&harness), "Sent alt+up");

    // egui-winit turns Ctrl+C into a copy event with no key event.
    harness.event(Event::Copy);
    settle(&mut harness);
    assert_eq!(status(&harness), "Sent ctrl+c");

    harness.key_press(Key::Tab);
    settle(&mut harness);
    assert_eq!(status(&harness), "Sent tab");
    assert!(
        focused(&harness, "LiveInputField"),
        "Tab stays in the field"
    );

    // Alt+D types "d" too, in the same frame; only the key is sent.
    harness.input_mut().events.extend([
        Event::ModifiersChanged(Modifiers::ALT),
        Event::Key {
            key: Key::D,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::ALT,
        },
        Event::Text("d".to_owned()),
    ]);
    harness.step();
    harness.event(Event::ModifiersChanged(Modifiers::NONE));
    settle(&mut harness);
    assert_eq!(status(&harness), "Sent alt+d");

    harness.event(Event::Paste("ls -la".to_owned()));
    settle(&mut harness);
    assert_eq!(status(&harness), "Sent ls -la");
}

/// Each press is sent once: Ctrl+C arrives as a copy event only, and Alt+D's typed "d" is
/// dropped.
#[test]
fn live_keys_are_each_sent_once() {
    let mut harness = open_queued("agent-lab", COMPACT);
    tap(&mut harness, "InputModeToggleButton");
    let _ = harness.state_mut().drain_actions();

    harness.input_mut().events.extend([
        Event::Copy,
        Event::ModifiersChanged(Modifiers::ALT),
        Event::Key {
            key: Key::D,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::ALT,
        },
        Event::Text("d".to_owned()),
    ]);
    harness.step();
    harness.event(Event::ModifiersChanged(Modifiers::NONE));
    settle(&mut harness);
    assert_eq!(
        sent(&harness.state_mut().drain_actions()),
        ["ctrl+c", "alt+d"]
    );
}

/// A Swift bug fixed, found by reading the source and not confirmed on a device: iOS keeps Hangul in the LIVE field and never
/// sends it (`shouldUseLocalEditing`, `WorkspaceView.swift:1370-1386`). Here the desktop input
/// method composes it, and LIVE sends what it commits.
#[test]
fn live_input_sends_committed_hangul() {
    let mut harness = open_queued("agent-lab", COMPACT);
    tap(&mut harness, "InputModeToggleButton");
    let _ = harness.state_mut().drain_actions();

    harness.input_mut().events.extend([
        Event::Ime(egui::ImeEvent::Preedit {
            text: "하".to_owned(),
            active_range_chars: None,
        }),
        Event::Ime(egui::ImeEvent::Commit("한글".to_owned())),
    ]);
    settle(&mut harness);
    assert_eq!(sent(&harness.state_mut().drain_actions()), ["text 한글"]);
}

/// Ctrl and Alt with a digit are sent; a key the relay has no name for is not, and the
/// status line says so (Swift always shows what a key sent, `WorkspaceView.swift:739`).
#[test]
fn live_keys_the_relay_cannot_name_say_they_were_not_sent() {
    let mut harness = open_queued("agent-lab", COMPACT);
    tap(&mut harness, "InputModeToggleButton");
    let _ = harness.state_mut().drain_actions();

    harness.input_mut().events.extend([
        Event::Key {
            key: Key::Num1,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL,
        },
        Event::ModifiersChanged(Modifiers::ALT),
        Event::Key {
            key: Key::Num2,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::ALT,
        },
        Event::Text("2".to_owned()),
    ]);
    harness.step();
    harness.event(Event::ModifiersChanged(Modifiers::NONE));
    settle(&mut harness);
    assert_eq!(
        sent(&harness.state_mut().drain_actions()),
        ["ctrl+1", "alt+2"]
    );

    harness.key_press(Key::F5);
    settle(&mut harness);
    assert!(sent(&harness.state_mut().drain_actions()).is_empty());
    assert_eq!(status(&harness), "Not sent: f5");
    assert!(focused(&harness, "LiveInputField"));

    harness.key_press_modifiers(Modifiers::CTRL | Modifiers::SHIFT, Key::Escape);
    settle(&mut harness);
    assert_eq!(
        sent(&harness.state_mut().drain_actions()),
        ["ctrl+shift+esc"]
    );
    assert!(
        focused(&harness, "LiveInputField"),
        "only Shift+Escape leaves"
    );
}

#[test]
fn shift_escape_leaves_the_live_field() {
    let mut harness = open("agent-lab", COMPACT);
    tap(&mut harness, "InputModeToggleButton");
    harness.key_press(Key::Escape);
    settle(&mut harness);
    assert_eq!(status(&harness), "Sent esc");

    harness.key_press_modifiers(Modifiers::SHIFT, Key::Escape);
    settle(&mut harness);
    assert!(!focused(&harness, "LiveInputField"));
    harness.event(Event::Text("q".to_owned()));
    settle(&mut harness);
    assert_eq!(status(&harness), "Sent esc", "nothing sent without focus");
}

// MARK: paste

#[test]
fn the_paste_key_puts_the_clipboard_in_the_draft() {
    let mut harness = open("agent-lab", COMPACT);
    by_id(&harness, "CommandPasteButton").click();
    harness.step();
    let asked = harness
        .output()
        .viewport_output
        .values()
        .any(|viewport| viewport.commands.contains(&ViewportCommand::RequestPaste));
    assert!(asked);
    harness.event(Event::Paste("git status".to_owned()));
    settle(&mut harness);
    assert_eq!(value(&harness, "CommandComposerField"), "git status");
    assert!(focused(&harness, "CommandComposerField"));
}

/// The sends in `actions`.
fn sends(actions: &[UiAction]) -> Vec<&UiAction> {
    actions
        .iter()
        .filter(|action| {
            matches!(
                action,
                UiAction::SendText { .. }
                    | UiAction::SendKey { .. }
                    | UiAction::SendOk { .. }
                    | UiAction::SubmitCommand { .. }
            )
        })
        .collect()
}

/// The demo showing ACTIVE for `workspace`, with actions queued instead of applied.
fn open_queued(workspace: &str, size: [f32; 2]) -> Harness<'static, CmuxApp> {
    let mut harness = plain(size);
    settle(&mut harness);
    harness.get_by_label(workspace).click();
    settle(&mut harness);
    let _ = harness.state_mut().drain_actions();
    harness
}

/// Taps the paste key and runs one frame, so the clipboard read is still open: eframe
/// answers `RequestPaste` on the next frame or never.
fn ask_for_paste<S: App>(harness: &mut Harness<'_, S>) {
    by_id(harness, "CommandPasteButton").click();
    harness.step();
}

/// Pushes a paste event into the next frame, after any events already queued.
fn paste_next_frame<S: App>(harness: &mut Harness<'_, S>, text: &str) {
    harness
        .input_mut()
        .events
        .push(Event::Paste(text.to_owned()));
    settle(harness);
}

/// A safety guard: a paste that arrives in the frame the surface changes still answers the
/// paste key, so it goes into the draft, never into the new surface's LIVE terminal, where
/// its line breaks would be Enter keys.
#[test]
fn a_paste_in_the_frame_the_surface_changes_goes_to_the_draft() {
    let mut harness = open_queued("agent-lab", COMPACT);
    tap(&mut harness, "InputModeToggleButton");
    ask_for_paste(&mut harness);

    let _ = harness
        .state_mut()
        .vm
        .active
        .select_surface("WS-DEMO-1", "SF-DEMO-1B");
    paste_next_frame(&mut harness, "rm -rf build\n");
    let actions = harness.state_mut().drain_actions();
    assert!(sends(&actions).is_empty(), "{actions:?}");
    assert_eq!(
        harness.state().vm.active.view.composer.draft,
        "rm -rf build\n"
    );

    // The request is over: the next paste is the user's own and LIVE sends it.
    paste_next_frame(&mut harness, "ls");
    assert_eq!(sent(&harness.state_mut().drain_actions()), ["text ls"]);
}

/// The same guard when the input mode changes in the frame the paste arrives. The mode
/// change also ends the request, so the next LIVE paste is the user's own.
#[test]
fn a_mode_change_ends_a_paste_request() {
    let mut harness = open_queued("agent-lab", COMPACT);
    tap(&mut harness, "InputModeToggleButton");
    ask_for_paste(&mut harness);

    harness.state_mut().vm.active.toggle_input_mode();
    paste_next_frame(&mut harness, "git status");
    assert!(sends(&harness.state_mut().drain_actions()).is_empty());
    assert_eq!(harness.state().vm.active.view.composer.draft, "git status");

    tap(&mut harness, "InputModeToggleButton");
    assert!(focused(&harness, "LiveInputField"));
    paste_next_frame(&mut harness, "ls");
    assert_eq!(sent(&harness.state_mut().drain_actions()), ["text ls"]);
    assert_eq!(harness.state().vm.active.view.composer.draft, "");
}

/// An empty clipboard sends no paste event, so after the wait the request ends with a
/// status line. A paste after that is the user's own Ctrl+V and follows normal routing: in
/// LIVE it sends.
#[test]
fn after_the_paste_wait_a_live_paste_sends() {
    let mut harness = open_queued("agent-lab", COMPACT);
    tap(&mut harness, "InputModeToggleButton");
    tap(&mut harness, "CommandPasteButton");
    for _ in 0..8 {
        harness.step();
    }
    assert_eq!(status(&harness), "Clipboard did not return text");
    assert!(focused(&harness, "LiveInputField"));

    paste_next_frame(&mut harness, "ls");
    assert_eq!(sent(&harness.state_mut().drain_actions()), ["text ls"]);
    assert_eq!(harness.state().vm.active.view.composer.draft, "");
}

// MARK: TerminalSelectionUITests

/// A point in the viewport at normalized offsets, like `coordinate(withNormalizedOffset:)`.
fn at<S: App>(harness: &Harness<'_, S>, dx: f32, dy: f32) -> Pos2 {
    let viewport = rect(harness, "TerminalViewport");
    pos2(
        viewport.left() + viewport.width() * dx,
        viewport.top() + viewport.height() * dy,
    )
}

fn pointer<S: App>(harness: &mut Harness<'_, S>, pos: Pos2, pressed: bool) {
    harness.event(Event::PointerMoved(pos));
    harness.event(Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    });
    harness.step();
}

/// `press(forDuration:thenDragTo:)`. The harness steps a quarter second per frame.
fn press_and_drag<S: App>(harness: &mut Harness<'_, S>, from: Pos2, held: f32, to: Pos2) {
    pointer(harness, from, true);
    let mut waited = 0.0;
    while waited < held {
        harness.step();
        waited += 0.25;
    }
    for step in 1..=4 {
        #[allow(clippy::cast_precision_loss)]
        let t = step as f32 / 4.0;
        harness.event(Event::PointerMoved(from.lerp(to, t)));
        harness.step();
    }
    pointer(harness, to, false);
    settle(harness);
}

#[test]
fn a_long_press_drag_shows_the_copy_control() {
    let mut harness = open("Selection Lab", COMPACT);
    let (start, end) = (at(&harness, 0.22, 0.35), at(&harness, 0.68, 0.35));
    press_and_drag(&mut harness, start, 0.5, end);
    let copy = rect(&harness, "TerminalCopySelectionButton");
    assert!(copy.width() >= 44.0 && copy.height() >= 44.0, "{copy:?}");
    assert!(value(&harness, "TerminalViewport").contains("characters selected"));
}

/// Scrolls the terminal with the wheel or a trackpad. egui scrolls by dragging only on a
/// touch screen, so the desktop form of Swift's short swipe is a scroll.
fn scroll<S: App>(harness: &mut Harness<'_, S>, at: Pos2, delta: Vec2) {
    harness.event(Event::PointerMoved(at));
    harness.event(Event::MouseWheel {
        unit: MouseWheelUnit::Point,
        delta,
        phase: TouchPhase::Move,
        source: MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    });
    settle(harness);
}

#[test]
fn a_vertical_scroll_moves_the_terminal_without_showing_copy() {
    let mut harness = open("Selection Lab", COMPACT);
    let before = rect(&harness, "TerminalCanvasBackground");
    let viewport = rect(&harness, "TerminalViewport");
    let at = at(&harness, 0.12, 0.5);
    scroll(&mut harness, at, vec2(0.0, 200.0));
    assert!(!has_id(&harness, "TerminalCopySelectionButton"));
    let after = rect(&harness, "TerminalCanvasBackground");
    assert!(after.top() > before.top(), "{before:?} -> {after:?}");
    assert_eq!(after.left(), before.left());
    assert_eq!(rect(&harness, "TerminalViewport"), viewport);
}

#[test]
fn a_horizontal_scroll_moves_the_terminal_without_showing_copy() {
    let mut harness = open("Selection Lab", COMPACT);
    let before = rect(&harness, "TerminalCanvasBackground");
    // Scrolling to the bottom keeps the first column in view.
    let viewport = rect(&harness, "TerminalViewport");
    assert_eq!(before.left(), viewport.left());
    let at = at(&harness, 0.35, 0.35);
    scroll(&mut harness, at, vec2(-120.0, 0.0));
    assert!(!has_id(&harness, "TerminalCopySelectionButton"));
    let after = rect(&harness, "TerminalCanvasBackground");
    assert!(after.left() < before.left(), "{before:?} -> {after:?}");
    assert_eq!(after.top(), before.top());
    assert_eq!(after.size(), before.size());
}

#[test]
fn a_short_diagonal_or_outside_press_never_shows_copy() {
    let mut harness = open("Selection Lab", COMPACT);
    let (start, end) = (at(&harness, 0.72, 0.65), at(&harness, 0.43, 0.38));
    let before = rect(&harness, "TerminalCanvasBackground");
    press_and_drag(&mut harness, start, 0.05, end);
    assert!(!has_id(&harness, "TerminalCopySelectionButton"));
    // A mouse drag does not scroll.
    assert_eq!(rect(&harness, "TerminalCanvasBackground"), before);

    // A long press in the left margin, outside the text, never selects.
    let (start, end) = (at(&harness, 0.01, 0.5), at(&harness, 0.01, 0.62));
    press_and_drag(&mut harness, start, 0.5, end);
    assert!(!has_id(&harness, "TerminalCopySelectionButton"));
}

/// The fixture's copy target (`Fixture` in `TerminalSelectionUITests.swift`): rows 69 to 71
/// of the Selection Lab surface, and the column the exact selection ends on.
const FIXTURE_FIRST_ROW: usize = 69;
const FIXTURE_LAST_ROW: usize = 71;
const FIXTURE_COPY_END_COLUMN: usize = 7;
const FIXTURE_COPY_TEXT: &str = "COPY A  \n한글界\nCOPY B  ";

/// The center of a cell, like `renderedFixtureGeometry(in:).coordinate(in:row:column:)`: the
/// canvas origin plus the left and top insets, at the terminal's font size.
fn cell<S: App>(harness: &Harness<'_, S>, row: usize, column: usize) -> Pos2 {
    let size = harness
        .state()
        .shell()
        .active_ui()
        .terminal()
        .map_or(8.0, |terminal| terminal.font_size());
    #[allow(clippy::cast_possible_truncation)]
    let points = size as f32;
    let metrics = harness.ctx.fonts_mut(|f| {
        let regular = theme::mono_font(points, theme::Weight::Regular);
        let bold = theme::mono_font(points, theme::Weight::Bold);
        cmux_term::FontMetrics::from_measurements(
            size,
            f64::from(f.glyph_width(&regular, '0')),
            f64::from(f.glyph_width(&bold, '0')),
            f64::from(f.row_height(&regular)),
            f64::from(f.row_height(&bold)),
        )
    });
    let canvas = rect(harness, "TerminalCanvasBackground");
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    let (x, y) = (
        cmux_term::LEFT_INSET + (column as f64 + 0.5) * metrics.cell_width,
        cmux_term::TOP_INSET + (row as f64 + 0.5) * metrics.line_height,
    );
    #[allow(clippy::cast_possible_truncation)]
    let offset = vec2(x as f32, y as f32);
    canvas.min + offset
}

/// Taps the copy button and returns what reached the clipboard.
fn copy_selection<S: App>(harness: &mut Harness<'_, S>) -> String {
    by_id(harness, "TerminalCopySelectionButton").click();
    harness.step();
    let copied =
        harness
            .output()
            .platform_output
            .commands
            .iter()
            .find_map(|command| match command {
                OutputCommand::CopyText(text) => Some(text.clone()),
                _ => None,
            });
    settle(harness);
    assert!(!has_id(harness, "TerminalCopySelectionButton"));
    copied.unwrap_or_default()
}

/// `assertCopy(_:expected:verifyExistingPasteSurface: true)`: the copy is exact, and the
/// paste key reads it back into the composer.
fn assert_copy<S: App>(harness: &mut Harness<'_, S>, expected: &str) {
    assert_eq!(copy_selection(harness), expected);
    tap(harness, "CommandPasteButton");
    harness.event(Event::Paste(expected.to_owned()));
    settle(harness);
    assert_eq!(value(harness, "CommandComposerField"), expected);
}

/// `testStyledBlockColorAndCopy`, the copy half (`selectExactFixtureText`): a long press on
/// the first fixture row dragged to the last copies the three rows exactly.
#[test]
fn copy_puts_the_selection_on_the_clipboard_and_paste_reads_it_back() {
    let mut harness = open("Selection Lab", COMPACT);
    let start = cell(&harness, FIXTURE_FIRST_ROW, 0);
    let end = cell(&harness, FIXTURE_LAST_ROW, FIXTURE_COPY_END_COLUMN);
    press_and_drag(&mut harness, start, 0.5, end);
    assert!(value(&harness, "TerminalViewport").contains("characters selected"));
    assert_copy(&mut harness, FIXTURE_COPY_TEXT);
}

/// `testSelectionAcrossViewportEdges`: a drag from the first fixture row to the top right
/// corner of the viewport selects, and both controls stay inside the window.
#[test]
fn a_selection_across_the_viewport_edges_keeps_its_controls_reachable() {
    let mut harness = open("Selection Lab", COMPACT);
    let start = cell(&harness, FIXTURE_FIRST_ROW, 0);
    let end = at(&harness, 0.97, 0.08);
    press_and_drag(&mut harness, start, 0.5, end);
    let window = Rect::from_min_size(Pos2::ZERO, COMPACT.into());
    for id in [
        "TerminalCopySelectionButton",
        "TerminalCancelSelectionButton",
    ] {
        let control = rect(&harness, id);
        assert!(window.contains_rect(control), "{id} at {control:?}");
        assert!(control.width() >= 44.0 && control.height() >= 44.0, "{id}");
    }
}

/// The desktop part of `testRotationZoomAndAccessibilitySelectionLifecycle`: a window resize
/// (the analogue of a rotation) moves the viewport, a selection after it copies exactly, and
/// the terminal still reports its rows after resizing back.
#[test]
fn a_resize_keeps_selection_and_copy_working() {
    let mut harness = open("Selection Lab", COMPACT);
    let compact = rect(&harness, "TerminalViewport");
    harness.set_size(REGULAR.into());
    settle(&mut harness);
    let regular = rect(&harness, "TerminalViewport");
    assert_ne!(regular, compact);

    let start = cell(&harness, FIXTURE_FIRST_ROW, 0);
    let end = cell(&harness, FIXTURE_LAST_ROW, FIXTURE_COPY_END_COLUMN);
    press_and_drag(&mut harness, start, 0.5, end);
    let copy = rect(&harness, "TerminalCopySelectionButton");
    assert!(copy.width() >= 44.0 && copy.height() >= 44.0, "{copy:?}");
    assert_eq!(copy_selection(&mut harness), FIXTURE_COPY_TEXT);

    harness.set_size(COMPACT.into());
    settle(&mut harness);
    assert_ne!(rect(&harness, "TerminalViewport"), regular);
    assert!(!value(&harness, "TerminalViewport").is_empty());
}

/// `testReverseDragCopiesExactFixtureText`: a drag from column 2 back to column 0 copies
/// "COP".
#[test]
fn a_reverse_drag_copies_the_exact_fixture_text() {
    let mut harness = open("Selection Lab", COMPACT);
    let right = cell(&harness, FIXTURE_FIRST_ROW, 2);
    let left = cell(&harness, FIXTURE_FIRST_ROW, 0);
    press_and_drag(&mut harness, right, 0.5, left);
    assert_copy(&mut harness, "COP");
}

#[test]
fn cancel_clears_the_selection_without_copying() {
    let mut harness = open("Selection Lab", COMPACT);
    let (start, end) = (at(&harness, 0.22, 0.35), at(&harness, 0.68, 0.35));
    press_and_drag(&mut harness, start, 0.5, end);

    let cancel = rect(&harness, "TerminalCancelSelectionButton");
    assert!(
        cancel.width() >= 44.0 && cancel.height() >= 44.0,
        "{cancel:?}"
    );
    by_id(&harness, "TerminalCancelSelectionButton").click();
    harness.step();
    let copied = harness
        .output()
        .platform_output
        .commands
        .iter()
        .any(|command| matches!(command, OutputCommand::CopyText(_)));
    assert!(!copied);
    settle(&mut harness);
    assert!(!has_id(&harness, "TerminalCopySelectionButton"));
    assert!(!value(&harness, "TerminalViewport").is_empty());
}

#[test]
fn zoom_clears_the_selection() {
    let mut harness = open("Selection Lab", COMPACT);
    let (start, end) = (at(&harness, 0.22, 0.35), at(&harness, 0.68, 0.35));
    press_and_drag(&mut harness, start, 0.5, end);
    assert!(has_id(&harness, "TerminalCopySelectionButton"));
    let before = harness
        .state()
        .shell()
        .active_ui()
        .terminal()
        .map(|t| t.font_size());

    harness.event(Event::PointerMoved(at(&harness, 0.5, 0.5)));
    harness.event(Event::Zoom(1.35));
    settle(&mut harness);
    assert!(!has_id(&harness, "TerminalCopySelectionButton"));
    let after = harness
        .state()
        .shell()
        .active_ui()
        .terminal()
        .map(|t| t.font_size());
    assert!(after > before, "{before:?} -> {after:?}");
}

// MARK: header

#[test]
fn the_battery_badge_refreshes_the_battery() {
    let mut harness = plain(COMPACT);
    settle(&mut harness);
    harness.get_by_label("agent-lab").click();
    settle(&mut harness);
    let _ = harness.state_mut().drain_actions();
    tap(&mut harness, "HostBatteryBadge");
    assert_eq!(
        harness.state_mut().drain_actions(),
        [UiAction::RefreshBattery]
    );
}

/// The Swift bug fixed in this port: a drawer pick in another workspace landed on that
/// workspace's first surface instead of the one picked.
#[test]
fn a_drawer_pick_in_another_workspace_shows_the_picked_surface() {
    let mut harness = open("agent-lab", REGULAR);
    harness.get_by_label("Surfaces").click();
    settle(&mut harness);
    harness.get_by_label("lazygit").click();
    settle(&mut harness);
    let vm = &harness.state().shell().vm;
    assert_eq!(
        vm.active.view.active_workspace_id.as_deref(),
        Some("WS-DEMO-2")
    );
    assert_eq!(
        vm.active.view.active_surface_id.as_deref(),
        Some("SF-DEMO-2C")
    );
    // `onPick` selected the workspace in the store, and the store streams the pick.
    assert_eq!(vm.workspaces.selected_id.as_deref(), Some("WS-DEMO-2"));
    assert_eq!(vm.active.surface.subscribed.as_deref(), Some("SF-DEMO-2C"));
    // The chip row now shows study-bot's surfaces with lazygit selected.
    assert!(harness.query_by_label("lazygit").is_some());
    assert!(harness.query_by_label("codex").is_none());
}

#[test]
fn back_returns_to_the_workspaces() {
    let mut harness = open("agent-lab", COMPACT);
    tap(&mut harness, "WorkspaceBackButton");
    assert!(!has_id(&harness, "TerminalAccessoryPanel"));
}

/// Linux: a background task panicked. ACTIVE shows the banner too, under the header row,
/// and the terminal starts below it.
#[test]
fn the_internal_error_banner_shows_on_active() {
    let message = "internal error: a surface subscribe stopped unexpectedly. Restart cmux-remote.";
    for size in [COMPACT, REGULAR] {
        let mut harness = open_queued("agent-lab", size);
        assert!(!has_id(&harness, "InternalErrorBanner"));
        let terminal_top = rect(&harness, "TerminalViewport").top();
        harness.state_mut().vm.internal_error = Some(message.to_owned());
        settle(&mut harness);
        let banner = by_id(&harness, "InternalErrorBanner");
        // AccessKit carries a label's text as its value.
        assert_eq!(banner.accesskit_node().value().as_deref(), Some(message));
        let banner = rect(&harness, "InternalErrorBanner");
        let terminal = rect(&harness, "TerminalViewport");
        assert!(
            terminal.top() > terminal_top,
            "the header grew for the banner"
        );
        assert!(
            banner.bottom() <= terminal.top(),
            "{banner:?} over {terminal:?}"
        );
    }
}

// MARK: Click to type (a desktop addition, docs/specs/0007-click-to-type.md)

/// A primary click at `pos`: press, one frame, release. A quarter second is well under the
/// long press.
fn click<S: App>(harness: &mut Harness<'_, S>, pos: Pos2) {
    pointer(harness, pos, true);
    pointer(harness, pos, false);
    settle(harness);
}

/// Puts `events` in the next frame together. `Harness::event` runs one frame, a quarter
/// second, per queued event, so events that must share a frame go in through the raw input.
fn one_frame<S: App>(harness: &mut Harness<'_, S>, events: impl IntoIterator<Item = Event>) {
    harness.input_mut().events.extend(events);
    harness.step();
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

/// A click whose press and release land in one frame. Two in a row are a double click: a
/// quarter second apart, inside egui's 0.3 s.
fn quick_click<S: App>(harness: &mut Harness<'_, S>, pos: Pos2) {
    one_frame(
        harness,
        [
            Event::PointerMoved(pos),
            button(pos, true),
            button(pos, false),
        ],
    );
}

/// Presses at `pos`, holds still until the long press is recognized, and releases: 0.75 s
/// from press to release. That is past the 0.4 s long press and under egui's 0.8 s and
/// 6-point click limits, so egui reports the release as a click too. `before_release` runs
/// after the long press is recognized, while the button is still down.
fn long_press_held_still<S: App>(
    harness: &mut Harness<'_, S>,
    pos: Pos2,
    before_release: impl FnOnce(&mut Harness<'_, S>),
) {
    one_frame(harness, [Event::PointerMoved(pos), button(pos, true)]);
    harness.step();
    harness.step();
    assert_eq!(
        selection_phase(harness),
        Some(cmux_term::SelectionPhase::Selecting),
        "the long press was recognized"
    );
    before_release(harness);
    one_frame(harness, [button(pos, false)]);
    settle(harness);
}

fn mode<S: App>(harness: &Harness<'_, S>) -> TerminalInputMode {
    harness.state().shell().vm.active.view.input_mode
}

fn draft<S: App>(harness: &Harness<'_, S>) -> String {
    harness
        .state()
        .shell()
        .vm
        .active
        .view
        .composer
        .draft
        .clone()
}

/// Whether the field with `id` has focus, or `None` when it is not drawn (the CMD field in
/// LIVE mode, the LIVE field in CMD mode).
fn focus_of<S: App>(harness: &Harness<'_, S>, id: &str) -> Option<bool> {
    harness
        .query_all_by(|node| node.author_id() == Some(id))
        .next()
        .map(|node| node.accesskit_node().is_focused())
}

/// The input mode and the focus of the LIVE and CMD fields. A click to type changes at least
/// one of them: the mode in CMD with an empty draft, a field's focus otherwise.
fn input_state<S: App>(
    harness: &Harness<'_, S>,
) -> (TerminalInputMode, Option<bool>, Option<bool>) {
    (
        mode(harness),
        focus_of(harness, "LiveInputField"),
        focus_of(harness, "CommandComposerField"),
    )
}

fn selection_phase<S: App>(harness: &Harness<'_, S>) -> Option<cmux_term::SelectionPhase> {
    harness
        .state()
        .shell()
        .active_ui()
        .terminal()
        .map(|terminal| terminal.controller().phase())
}

/// Switches to LIVE with the chip and takes focus out of the LIVE field, so a click that
/// gives focus back shows.
fn live_without_focus<S: App>(harness: &mut Harness<'_, S>) {
    tap(harness, "InputModeToggleButton");
    tap(harness, "CommandKeyboardDismissButton");
    assert_eq!(mode(harness), TerminalInputMode::Live);
    assert_eq!(focus_of(harness, "LiveInputField"), Some(false));
}

/// Selects "COP" on the first fixture row of Selection Lab with a long-press drag.
fn select_cop<S: App>(harness: &mut Harness<'_, S>) {
    let right = cell(harness, FIXTURE_FIRST_ROW, 2);
    let left = cell(harness, FIXTURE_FIRST_ROW, 0);
    press_and_drag(harness, left, 0.5, right);
    assert!(has_id(harness, "TerminalCopySelectionButton"));
}

#[test]
fn a_click_on_the_terminal_in_cmd_mode_switches_to_live_and_types_into_it() {
    for size in [COMPACT, REGULAR] {
        let mut harness = open("agent-lab", size);
        assert_eq!(draft(&harness), "");
        assert_eq!(mode(&harness), TerminalInputMode::Command);

        let pos = at(&harness, 0.5, 0.3);
        click(&mut harness, pos);
        assert_eq!(mode(&harness), TerminalInputMode::Live, "{size:?}");
        assert!(focused(&harness, "LiveInputField"), "{size:?}");

        harness.event(Event::Text("a".to_owned()));
        settle(&mut harness);
        assert!(status(&harness).contains("Sent a"), "{}", status(&harness));
    }
}

/// A click never throws away typed text: with a draft in the CMD field, the click stays in
/// CMD and gives that field focus instead of switching.
#[test]
fn a_click_on_the_terminal_keeps_a_cmd_draft_and_focuses_the_cmd_field() {
    for size in [COMPACT, REGULAR] {
        let mut harness = open("agent-lab", size);
        type_command(&mut harness, "ls -la");
        tap(&mut harness, "CommandKeyboardDismissButton");
        assert!(!focused(&harness, "CommandComposerField"), "{size:?}");

        let pos = at(&harness, 0.5, 0.3);
        click(&mut harness, pos);
        assert_eq!(mode(&harness), TerminalInputMode::Command, "{size:?}");
        assert_eq!(draft(&harness), "ls -la", "{size:?}");
        assert!(focused(&harness, "CommandComposerField"), "{size:?}");
    }
}

#[test]
fn a_click_on_the_terminal_in_live_mode_gives_the_field_focus_back() {
    for size in [COMPACT, REGULAR] {
        let mut harness = open("agent-lab", size);
        tap(&mut harness, "InputModeToggleButton");
        harness.event(Event::Text("a".to_owned()));
        settle(&mut harness);
        let echo = value(&harness, "LiveInputField");
        assert!(echo.contains('a'), "{echo:?}");
        tap(&mut harness, "CommandKeyboardDismissButton");
        assert!(!focused(&harness, "LiveInputField"), "{size:?}");

        let pos = at(&harness, 0.5, 0.3);
        click(&mut harness, pos);
        assert_eq!(mode(&harness), TerminalInputMode::Live, "{size:?}");
        assert!(focused(&harness, "LiveInputField"), "{size:?}");
        assert_eq!(value(&harness, "LiveInputField"), echo, "the echo stays");
    }
}

/// A second click right after the click that switched to LIVE finds LIVE and only gives the
/// field focus: no switch back to CMD, and the echo stays.
#[test]
fn a_second_click_right_after_a_click_switch_stays_live() {
    for size in [COMPACT, REGULAR] {
        let mut harness = open("agent-lab", size);
        let pos = at(&harness, 0.5, 0.3);
        // A double click: the first click switches in its own frame, the second finds LIVE.
        quick_click(&mut harness, pos);
        assert_eq!(mode(&harness), TerminalInputMode::Live, "{size:?}");
        quick_click(&mut harness, pos);
        settle(&mut harness);
        assert_eq!(mode(&harness), TerminalInputMode::Live, "{size:?}");
        assert!(focused(&harness, "LiveInputField"), "{size:?}");

        harness.event(Event::Text("a".to_owned()));
        settle(&mut harness);
        let echo = value(&harness, "LiveInputField");
        assert!(echo.contains('a'), "{echo:?}");
        click(&mut harness, pos);
        assert_eq!(mode(&harness), TerminalInputMode::Live, "{size:?}");
        assert!(focused(&harness, "LiveInputField"), "{size:?}");
        assert_eq!(value(&harness, "LiveInputField"), echo, "{size:?}");
    }
}

/// The CMD/LIVE chip and the CMD field sit over the terminal canvas in the deck, which takes
/// their clicks: neither is a click to type.
#[test]
fn the_mode_chip_and_the_cmd_field_are_not_terminal_clicks() {
    for size in [COMPACT, REGULAR] {
        let mut harness = open("agent-lab", size);
        // From LIVE the chip goes to CMD, and nothing bounces it back to LIVE.
        tap(&mut harness, "InputModeToggleButton");
        assert_eq!(mode(&harness), TerminalInputMode::Live, "{size:?}");
        tap(&mut harness, "InputModeToggleButton");
        assert_eq!(mode(&harness), TerminalInputMode::Command, "{size:?}");
        assert!(focused(&harness, "CommandComposerField"), "{size:?}");

        // With an empty draft, a click on the CMD field stays in CMD with that field focused.
        tap(&mut harness, "CommandKeyboardDismissButton");
        assert!(!focused(&harness, "CommandComposerField"), "{size:?}");
        assert_eq!(draft(&harness), "");
        tap(&mut harness, "CommandComposerField");
        assert_eq!(mode(&harness), TerminalInputMode::Command, "{size:?}");
        assert!(focused(&harness, "CommandComposerField"), "{size:?}");
    }
}

#[test]
fn a_drag_on_the_terminal_leaves_the_mode_and_focus_alone() {
    for size in [COMPACT, REGULAR] {
        for start_live in [false, true] {
            let mut harness = open("Selection Lab", size);
            if start_live {
                live_without_focus(&mut harness);
            }
            let before = input_state(&harness);

            // A short mouse drag: no click and no selection.
            let (start, end) = (at(&harness, 0.72, 0.65), at(&harness, 0.43, 0.38));
            press_and_drag(&mut harness, start, 0.05, end);
            assert!(!has_id(&harness, "TerminalCopySelectionButton"));
            assert_eq!(input_state(&harness), before, "{size:?} live: {start_live}");

            // A long-press drag selects.
            select_cop(&mut harness);
            assert_eq!(input_state(&harness), before, "{size:?} live: {start_live}");
        }
    }
}

/// A long press held still: egui reports its release as a click too. The press was
/// swallowed when the long press was recognized, so the release neither switches to LIVE nor
/// dismisses the new selection.
///
/// This test cannot fail when the swallow is removed: the release lands on the pressed cell,
/// whose two selection handles are each within 22 points of it, so the click finds a handle
/// and does nothing. `a_long_press_held_still_keeps_its_selection_on_a_short_canvas` in
/// `tests/terminal.rs` and the test after this one are the swallow's guard tests.
#[test]
fn a_long_press_held_still_selects_without_switching() {
    for size in [COMPACT, REGULAR] {
        for start_live in [false, true] {
            let mut harness = open("Selection Lab", size);
            if start_live {
                live_without_focus(&mut harness);
            }
            let before = input_state(&harness);
            let pos = cell(&harness, FIXTURE_FIRST_ROW, 2);
            long_press_held_still(&mut harness, pos, |_| {});
            assert!(
                has_id(&harness, "TerminalCopySelectionButton"),
                "{size:?} live: {start_live}"
            );
            assert_eq!(input_state(&harness), before, "{size:?} live: {start_live}");
        }
    }
}

/// Shows `rows` on the plain shell's terminal as a new grid, as a full frame from the relay
/// with new geometry builds one. Each call starts a new selection epoch.
fn show_rows(harness: &mut Harness<'_, CmuxApp>, rows: &[&str]) {
    show_rows_at(harness, rows, 1);
}

/// [`show_rows`] at relay revision `rev`.
fn show_rows_at(harness: &mut Harness<'_, CmuxApp>, rows: &[&str], rev: i64) {
    harness.state_mut().vm.active.surface = TerminalSurface::from_store(&SurfaceState {
        screen: TerminalScreen {
            rows: rows.iter().map(|row| (*row).to_owned()).collect(),
            cols: 20,
            cursor: CursorPos::new(-1, -1),
            epoch: 1,
            epoch_reason: EpochReason::FullSnapshot,
        },
        rev,
        subscribed: Some("SF-DEMO-1A".to_owned()),
        subscribed_workspace_id: Some("WS-DEMO-1".to_owned()),
        input_status: InputStatus::Idle,
        subscription_error: None,
    });
}

/// A safety guard: a long press whose selection is dropped before the release is still no
/// click to type. A new grid from the relay drops the selection between the last held frame
/// and the release, so no selection is shown when egui reports the release as a click. The
/// press stays swallowed, and the mode and focus stay as they were.
#[test]
fn a_long_press_whose_selection_a_new_grid_dropped_does_not_switch() {
    let mut harness = open_queued("agent-lab", COMPACT);
    show_rows(&mut harness, &["$ echo hello", "hello"]);
    settle(&mut harness);
    let before = input_state(&harness);
    let pos = cell(&harness, 0, 2);
    long_press_held_still(&mut harness, pos, |harness| {
        show_rows(harness, &["$ echo hello", "hello"]);
    });
    assert_eq!(
        selection_phase(&harness),
        Some(cmux_term::SelectionPhase::Idle)
    );
    assert_eq!(input_state(&harness), before);
}

#[test]
fn a_click_that_dismisses_a_selection_changes_neither_the_mode_nor_focus() {
    for size in [COMPACT, REGULAR] {
        for start_live in [false, true] {
            let mut harness = open("Selection Lab", size);
            if start_live {
                live_without_focus(&mut harness);
            }
            select_cop(&mut harness);
            let before = input_state(&harness);

            // Far right of the viewport: off both handles, which sit by the first columns.
            let pos = at(&harness, 0.85, 0.25);
            click(&mut harness, pos);
            assert!(
                !has_id(&harness, "TerminalCopySelectionButton"),
                "the click dismissed the selection ({size:?} live: {start_live})"
            );
            assert_eq!(input_state(&harness), before, "{size:?} live: {start_live}");
        }
    }
}

/// A click on a selection handle keeps the selection (`TerminalCanvas.onTapGesture` leaves a
/// tap on a handle alone) and is no click to type.
#[test]
fn a_click_on_a_selection_handle_keeps_the_selection_and_the_mode() {
    for start_live in [false, true] {
        let mut harness = open("Selection Lab", COMPACT);
        if start_live {
            live_without_focus(&mut harness);
        }
        select_cop(&mut harness);
        let before = input_state(&harness);

        // The end handle: the right middle of the last selected cell, column 2.
        let handle =
            cell(&harness, FIXTURE_FIRST_ROW, 2).lerp(cell(&harness, FIXTURE_FIRST_ROW, 3), 0.5);
        click(&mut harness, handle);
        assert!(
            has_id(&harness, "TerminalCopySelectionButton"),
            "live: {start_live}"
        );
        assert_eq!(input_state(&harness), before, "live: {start_live}");
    }
}

/// The drawer's full-screen scrim sits over the terminal and takes a click aimed at it, so
/// the click never reaches the canvas. The deck's own gate, which drops a terminal click
/// while the drawer is open, is tested in `views/accessory.rs`.
#[test]
fn the_drawer_scrim_takes_a_click_aimed_at_the_terminal() {
    let mut harness = open("agent-lab", REGULAR);
    harness.get_by_label("Surfaces").click();
    settle(&mut harness);
    assert!(harness.state().shell().drawer_open());
    let before = input_state(&harness);
    let pos = at(&harness, 0.05, 0.5);
    click(&mut harness, pos);
    assert_eq!(input_state(&harness), before);
}

/// The close dialog is an egui modal: its backdrop takes a click aimed at the terminal, so
/// the click never reaches the canvas. The ACTIVE gate that drops a terminal click while the
/// dialog is open is tested in `views/active.rs`.
#[test]
fn the_close_dialog_backdrop_takes_a_click_aimed_at_the_terminal() {
    for size in [COMPACT, REGULAR] {
        let mut harness = open("agent-lab", size);
        harness.get_by_label("Close surface codex").click();
        settle(&mut harness);
        assert!(harness.query_by_label("Close codex").is_some(), "{size:?}");
        let before = input_state(&harness);
        let pos = at(&harness, 0.5, 0.3);
        click(&mut harness, pos);
        assert_eq!(input_state(&harness), before, "{size:?}");
    }
}

/// The paste guard holds for a click on the terminal as it does for the chip: the click is
/// applied after the deck takes a requested paste, so a paste that answers in the frame after
/// the switch still goes into the draft and never to the LIVE terminal.
#[test]
fn a_paste_in_the_frame_after_a_terminal_click_goes_to_the_draft() {
    let mut harness = open_queued("agent-lab", COMPACT);
    ask_for_paste(&mut harness);
    let pos = at(&harness, 0.5, 0.3);
    pointer(&mut harness, pos, true);
    // The click lands, and switches to LIVE, in the release frame.
    pointer(&mut harness, pos, false);
    assert_eq!(mode(&harness), TerminalInputMode::Live);

    paste_next_frame(&mut harness, "rm -rf build\n");
    let actions = harness.state_mut().drain_actions();
    assert!(sends(&actions).is_empty(), "{actions:?}");
    assert_eq!(draft(&harness), "rm -rf build\n");
}

/// A paste that answers in the release frame of a terminal click is taken first, so the
/// draft holds it when the click is applied: the click keeps CMD and the draft, and focuses
/// the CMD field.
#[test]
fn a_paste_in_the_frame_of_a_terminal_click_keeps_cmd_and_the_draft() {
    let mut harness = open_queued("agent-lab", COMPACT);
    ask_for_paste(&mut harness);
    let pos = at(&harness, 0.5, 0.3);
    pointer(&mut harness, pos, true);
    one_frame(
        &mut harness,
        [
            button(pos, false),
            Event::Paste("rm -rf build\n".to_owned()),
        ],
    );
    settle(&mut harness);

    let actions = harness.state_mut().drain_actions();
    assert!(sends(&actions).is_empty(), "{actions:?}");
    assert_eq!(mode(&harness), TerminalInputMode::Command);
    assert_eq!(draft(&harness), "rm -rf build\n");
    assert!(focused(&harness, "CommandComposerField"));
}

// MARK: terminal history (a desktop addition, docs/specs/0008-terminal-history.md)

/// The read ids of the history reads among `actions`.
fn history_reads(actions: &[UiAction]) -> Vec<u64> {
    actions
        .iter()
        .filter_map(|action| match action {
            UiAction::ReadHistory { read_id, .. } => Some(*read_id),
            _ => None,
        })
        .collect()
}

/// The read id of the one history read among `actions`.
fn one_read(actions: &[UiAction]) -> u64 {
    let reads = history_reads(actions);
    assert_eq!(reads.len(), 1, "expected one history read: {actions:?}");
    reads.first().copied().unwrap_or_default()
}

/// A plain-text history answer (no scrollback count) for agent-lab's first surface.
fn history_answer(rows: &[&str]) -> TerminalHistoryResult {
    TerminalHistoryResult {
        surface_id: "SF-DEMO-1A".to_owned(),
        rows: rows.iter().map(|row| (*row).to_owned()).collect(),
        cols: 20,
        scrollback_rows: None,
        truncated: false,
    }
}

/// A long history answer for agent-lab's first surface: 200 rows, all scrollback but the
/// last one.
fn long_history() -> TerminalHistoryResult {
    let rows: Vec<String> = (0..200).map(|n| format!("old row {n}")).collect();
    TerminalHistoryResult {
        surface_id: "SF-DEMO-1A".to_owned(),
        rows,
        cols: 20,
        scrollback_rows: Some(199),
        truncated: false,
    }
}

/// One wheel event over `at` with `modifiers`, then frames until the UI is at rest.
fn wheel<S: App>(harness: &mut Harness<'_, S>, at: Pos2, delta: Vec2, modifiers: Modifiers) {
    harness.event(Event::PointerMoved(at));
    harness.event(Event::MouseWheel {
        unit: MouseWheelUnit::Point,
        delta,
        phase: TouchPhase::Move,
        source: MouseWheelSource::Unknown,
        modifiers,
    });
    settle(harness);
}

/// On the queued shell, a wheel up at the top of the live terminal asks for history, and
/// the read is answered with [`long_history`]. Returns the point the wheel was over; the
/// live viewport is gone once history shows, so later wheels reuse it. No wheel sends
/// anything to the Mac.
fn enter_history_queued(harness: &mut Harness<'_, CmuxApp>) -> Pos2 {
    let pos = at(harness, 0.5, 0.5);
    scroll(harness, pos, vec2(0.0, 120.0));
    let actions = harness.state_mut().drain_actions();
    assert!(sends(&actions).is_empty(), "{actions:?}");
    let read_id = one_read(&actions);
    harness
        .state_mut()
        .vm
        .active
        .history_finished(read_id, Ok(long_history()));
    settle(harness);
    assert!(
        has_id(harness, "TerminalHistoryViewport"),
        "no history view"
    );
    pos
}

/// Scrolls the wheel up over the terminal until the history view shows, as a user keeps
/// scrolling up past the top of the live terminal.
fn scroll_into_history<S: App>(harness: &mut Harness<'_, S>) {
    let pos = at(harness, 0.5, 0.5);
    for _ in 0..12 {
        if has_id(harness, "TerminalHistoryViewport") {
            return;
        }
        scroll(harness, pos, vec2(0.0, 400.0));
    }
    assert!(
        has_id(harness, "TerminalHistoryViewport"),
        "no history view"
    );
}

fn shows_live<S: App>(harness: &Harness<'_, S>) -> bool {
    has_id(harness, "TerminalViewport") && !has_id(harness, "TerminalHistoryViewport")
}

/// A wheel up with the live terminal at its top asks for history once; a relay known to
/// lack it gets no read, and the wheel only scrolls.
#[test]
fn a_wheel_up_at_the_top_reads_history_unless_the_relay_lacks_it() {
    let mut harness = open_queued("agent-lab", COMPACT);
    let pos = at(&harness, 0.5, 0.5);
    scroll(&mut harness, pos, vec2(0.0, 120.0));
    let actions = harness.state_mut().drain_actions();
    let read_id = one_read(&actions);
    assert!(actions.contains(&UiAction::ReadHistory {
        workspace_id: "WS-DEMO-1".to_owned(),
        surface_id: "SF-DEMO-1A".to_owned(),
        read_id,
    }));
    // The read is still out: more wheel asks for nothing more.
    scroll(&mut harness, pos, vec2(0.0, 120.0));
    assert!(history_reads(&harness.state_mut().drain_actions()).is_empty());

    let mut harness = open_queued("agent-lab", COMPACT);
    harness.state_mut().vm.active.history_support = HistorySupport::Unsupported;
    scroll(&mut harness, pos, vec2(0.0, 120.0));
    assert!(history_reads(&harness.state_mut().drain_actions()).is_empty());
    assert!(shows_live(&harness));
}

/// A wheel down, a horizontal wheel, and a wheel with any modifier (zoom with Ctrl or Cmd,
/// horizontal with Shift, Alt) never read history; a plain wheel up in the same harness
/// does.
#[test]
fn only_a_plain_wheel_up_reads_history() {
    let mut harness = open_queued("agent-lab", COMPACT);
    let pos = at(&harness, 0.5, 0.5);
    scroll(&mut harness, pos, vec2(0.0, -120.0));
    scroll(&mut harness, pos, vec2(-120.0, 0.0));
    assert!(history_reads(&harness.state_mut().drain_actions()).is_empty());
    for modifiers in [
        Modifiers::CTRL,
        Modifiers::SHIFT,
        Modifiers::ALT,
        Modifiers::COMMAND,
        Modifiers::MAC_CMD,
    ] {
        let mut harness = open_queued("agent-lab", COMPACT);
        wheel(&mut harness, pos, vec2(0.0, 120.0), modifiers);
        let actions = harness.state_mut().drain_actions();
        assert!(history_reads(&actions).is_empty(), "{modifiers:?}");
        wheel(&mut harness, pos, vec2(0.0, 120.0), Modifiers::NONE);
        let actions = harness.state_mut().drain_actions();
        assert_eq!(history_reads(&actions).len(), 1, "after {modifiers:?}");
    }
}

/// The wheel is never sent to the Mac, in LIVE, whatever it does: entering history,
/// scrolling inside it, leaving it at its bottom, or zooming.
#[test]
fn the_wheel_is_never_sent_to_the_mac() {
    let mut harness = open_queued("agent-lab", COMPACT);
    tap(&mut harness, "InputModeToggleButton");
    let _ = harness.state_mut().drain_actions();
    let pos = enter_history_queued(&mut harness);

    wheel(&mut harness, pos, vec2(0.0, 120.0), Modifiers::NONE);
    let actions = harness.state_mut().drain_actions();
    assert!(sends(&actions).is_empty(), "inside history: {actions:?}");

    for _ in 0..12 {
        if shows_live(&harness) {
            break;
        }
        wheel(&mut harness, pos, vec2(0.0, -400.0), Modifiers::NONE);
        let actions = harness.state_mut().drain_actions();
        assert!(sends(&actions).is_empty(), "down: {actions:?}");
    }
    assert!(shows_live(&harness), "the wheel down left history");

    wheel(&mut harness, pos, vec2(0.0, 120.0), Modifiers::CTRL);
    let actions = harness.state_mut().drain_actions();
    assert!(sends(&actions).is_empty(), "ctrl: {actions:?}");
}

/// A wheel down that does not reach the bottom of the history stays in it.
#[test]
fn a_wheel_down_short_of_the_bottom_stays_in_history() {
    let mut harness = open_queued("agent-lab", COMPACT);
    let pos = enter_history_queued(&mut harness);
    wheel(&mut harness, pos, vec2(0.0, 120.0), Modifiers::NONE);
    wheel(&mut harness, pos, vec2(0.0, -40.0), Modifiers::NONE);
    assert!(has_id(&harness, "TerminalHistoryViewport"));
}

/// A failed read leaves the terminal live and says why on the status line.
#[test]
fn a_failed_history_read_stays_live_and_says_why() {
    let mut harness = open_queued("agent-lab", COMPACT);
    let pos = at(&harness, 0.5, 0.5);
    scroll(&mut harness, pos, vec2(0.0, 120.0));
    let read_id = one_read(&harness.state_mut().drain_actions());
    harness
        .state_mut()
        .vm
        .active
        .history_finished(read_id, Err(HistoryError::Failed("closed".to_owned())));
    settle(&mut harness);
    assert!(shows_live(&harness));
    assert_eq!(status(&harness), "Couldn't load history (closed)");
}

/// Runs frames until `seconds` of harness time have passed.
fn wait_seconds<S: App>(harness: &mut Harness<'_, S>, seconds: f32) {
    let mut waited = 0.0;
    while waited < seconds {
        harness.step();
        waited += 0.25;
    }
}

/// A full-screen app on the alternate screen has no scrollback, so a plain-text read returns
/// the rows the live terminal already shows (spec 0008, Limits). The terminal stays live with
/// a note. The wheel reads it again only once both the cooldown has passed and the surface
/// has new output.
#[test]
fn a_read_with_no_more_rows_than_the_live_terminal_stays_live() {
    let mut harness = open_queued("agent-lab", COMPACT);
    show_rows(&mut harness, &["tui top", "tui bottom"]);
    settle(&mut harness);
    let pos = at(&harness, 0.5, 0.5);
    scroll(&mut harness, pos, vec2(0.0, 120.0));
    let read_id = one_read(&harness.state_mut().drain_actions());
    harness
        .state_mut()
        .vm
        .active
        .history_finished(read_id, Ok(history_answer(&["tui top", "tui bottom"])));
    settle(&mut harness);
    assert!(shows_live(&harness));
    assert_eq!(status(&harness), "No scrollback for this terminal");

    // The cooldown has passed, but there is no new output.
    wait_seconds(&mut harness, 6.0);
    scroll(&mut harness, pos, vec2(0.0, 120.0));
    assert!(history_reads(&harness.state_mut().drain_actions()).is_empty());

    // From a fresh no-scrollback answer: new output alone is not enough either.
    let mut harness = open_queued("agent-lab", COMPACT);
    show_rows(&mut harness, &["tui top", "tui bottom"]);
    settle(&mut harness);
    let pos = at(&harness, 0.5, 0.5);
    scroll(&mut harness, pos, vec2(0.0, 120.0));
    let read_id = one_read(&harness.state_mut().drain_actions());
    harness
        .state_mut()
        .vm
        .active
        .history_finished(read_id, Ok(history_answer(&["tui top", "tui bottom"])));
    show_rows_at(&mut harness, &["tui top", "tui changed"], 2);
    settle(&mut harness);
    scroll(&mut harness, pos, vec2(0.0, 120.0));
    assert!(
        history_reads(&harness.state_mut().drain_actions()).is_empty(),
        "new output within the cooldown"
    );
    wait_seconds(&mut harness, 6.0);
    scroll(&mut harness, pos, vec2(0.0, 120.0));
    assert_eq!(
        history_reads(&harness.state_mut().drain_actions()).len(),
        1,
        "new output and the cooldown passed"
    );
}

/// Rows cut from the oldest end are flagged on the pill.
#[test]
fn a_truncated_history_says_so_on_the_pill() {
    let mut harness = open_queued("agent-lab", COMPACT);
    let pos = at(&harness, 0.5, 0.5);
    scroll(&mut harness, pos, vec2(0.0, 120.0));
    let read_id = one_read(&harness.state_mut().drain_actions());
    let cut = TerminalHistoryResult {
        truncated: true,
        ..long_history()
    };
    harness
        .state_mut()
        .vm
        .active
        .history_finished(read_id, Ok(cut));
    settle(&mut harness);
    assert_eq!(
        value(&harness, "TerminalHistoryIndicator"),
        "HISTORY: OLDEST ROWS CUT"
    );
}

/// On the demo relay, scrolling up past the top shows the history (rows the live terminal
/// does not have), with no cursor, and Back to live returns.
#[test]
fn scrolling_up_past_the_top_shows_history_until_back_to_live() {
    let mut harness = open("agent-lab", COMPACT);
    assert!(!value(&harness, "TerminalViewport").contains("earlier output"));
    let live_bottom = rect(&harness, "TerminalCanvasBackground");
    scroll_into_history(&mut harness);
    assert!(value(&harness, "TerminalHistoryViewport").contains("earlier output"));
    assert_eq!(value(&harness, "TerminalHistoryIndicator"), "HISTORY");
    let active = &harness.state().shell().vm.active;
    assert_eq!(active.history_support, HistorySupport::Supported);
    assert_eq!(
        active.history_grid().unwrap().cursor,
        CursorPos::new(-1, -1)
    );

    tap(&mut harness, "TerminalHistoryBackButton");
    assert!(shows_live(&harness));
    assert_eq!(rect(&harness, "TerminalCanvasBackground"), live_bottom);
}

/// The wheel scrolls within the history first, and only a wheel down at its bottom returns
/// to the live terminal. The live terminal is at its bottom in the very frame it comes
/// back, with no scroll animation from its top.
#[test]
fn scrolling_down_past_the_bottom_of_history_returns_to_live() {
    let mut harness = open("agent-lab", COMPACT);
    let pos = at(&harness, 0.5, 0.5);
    let live_bottom = rect(&harness, "TerminalCanvasBackground");
    scroll_into_history(&mut harness);
    scroll(&mut harness, pos, vec2(0.0, 400.0));
    scroll(&mut harness, pos, vec2(0.0, -120.0));
    assert!(
        has_id(&harness, "TerminalHistoryViewport"),
        "a wheel down short of the bottom scrolls within history"
    );
    let mut came_back = false;
    for _ in 0..60 {
        harness.event(Event::PointerMoved(pos));
        harness.event(Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(0.0, -400.0),
            phase: TouchPhase::Move,
            source: MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        });
        harness.step();
        if shows_live(&harness) {
            assert_eq!(
                rect(&harness, "TerminalCanvasBackground"),
                live_bottom,
                "at the bottom in the first live frame"
            );
            came_back = true;
            break;
        }
    }
    assert!(came_back, "never returned to live");
    settle(&mut harness);
    assert_eq!(rect(&harness, "TerminalCanvasBackground"), live_bottom);
}

/// Esc and End return to live from the LIVE field and are not sent to the Mac.
#[test]
fn escape_and_end_return_to_live_without_sending() {
    for key in [Key::Escape, Key::End] {
        let mut harness = open_queued("agent-lab", COMPACT);
        tap(&mut harness, "InputModeToggleButton");
        let _ = harness.state_mut().drain_actions();
        enter_history_queued(&mut harness);
        harness.key_press(key);
        settle(&mut harness);
        assert!(shows_live(&harness), "{key:?}");
        let actions = harness.state_mut().drain_actions();
        assert!(sends(&actions).is_empty(), "{key:?}: {actions:?}");
    }
}

/// With the CMD field focused, Esc still returns to live and is not sent, while End is
/// left to the field, where it moves the caret, and history stays.
#[test]
fn in_cmd_escape_leaves_history_and_end_moves_the_caret() {
    let mut harness = open_queued("agent-lab", COMPACT);
    enter_history_queued(&mut harness);
    tap(&mut harness, "CommandComposerField");
    harness.key_press(Key::Escape);
    settle(&mut harness);
    assert!(shows_live(&harness));
    assert!(sends(&harness.state_mut().drain_actions()).is_empty());

    let mut harness = open_queued("agent-lab", COMPACT);
    type_command(&mut harness, "abc");
    harness.key_press(Key::Home);
    settle(&mut harness);
    enter_history_queued(&mut harness);
    assert!(focused(&harness, "CommandComposerField"));
    harness.key_press(Key::End);
    settle(&mut harness);
    assert!(
        has_id(&harness, "TerminalHistoryViewport"),
        "End kept history"
    );
    harness.event(Event::Text("Z".to_owned()));
    settle(&mut harness);
    assert_eq!(draft(&harness), "abcZ", "End moved the caret to the end");
    assert!(sends(&harness.state_mut().drain_actions()).is_empty());
}

/// Typing into the CMD field keeps history: the text goes to the draft, and nothing is sent.
#[test]
fn typing_in_cmd_keeps_history() {
    let mut harness = open_queued("agent-lab", COMPACT);
    tap(&mut harness, "CommandComposerField");
    let _ = harness.state_mut().drain_actions();
    enter_history_queued(&mut harness);
    harness.event(Event::Text("x".to_owned()));
    settle(&mut harness);
    assert!(has_id(&harness, "TerminalHistoryViewport"));
    assert_eq!(draft(&harness), "x");
    let actions = harness.state_mut().drain_actions();
    assert!(sends(&actions).is_empty(), "{actions:?}");
}

/// Typing into the terminal returns to live, and the text is sent.
#[test]
fn typing_returns_from_history_to_live() {
    let mut harness = open("agent-lab", COMPACT);
    tap(&mut harness, "InputModeToggleButton");
    scroll_into_history(&mut harness);
    harness.event(Event::Text("x".to_owned()));
    settle(&mut harness);
    assert!(shows_live(&harness));
    assert_eq!(status(&harness), "Sent x");
}

/// A click on the history returns to live and starts typing into the terminal.
#[test]
fn a_click_on_the_history_returns_to_live_and_types() {
    let mut harness = open("agent-lab", COMPACT);
    let pos = at(&harness, 0.5, 0.6);
    scroll_into_history(&mut harness);
    pointer(&mut harness, pos, true);
    pointer(&mut harness, pos, false);
    settle(&mut harness);
    assert!(shows_live(&harness));
    assert_eq!(mode(&harness), TerminalInputMode::Live);
}
