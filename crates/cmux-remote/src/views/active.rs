//! The ACTIVE tab, ported from `Workspace/WorkspaceView.swift`: the terminal under a header
//! (back, the workspace pill with the battery badge, the drawer button, the artifact slot,
//! and the surface chips) and the command deck.
//!
//! Heights are computed before painting, so the terminal insets follow the header and the
//! deck in the same frame. Swift measures them with `readHeight` one layout pass later.

use std::sync::Arc;

use cmux_client::stores::HostBatteryState;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, Galley, Id, Key, Modifiers, Rect, Role, Sense,
    Spinner, Ui, UiBuilder, Vec2, pos2, text::LayoutJob, vec2,
};

use crate::active_state::{BatteryIcon, WorkspaceAccessoryLayout, battery_icon};
use crate::icons::{self, Icon};
use crate::layout::SizeClass;
use crate::theme::{self, Weight};
use crate::view_model::{SurfaceRow, UiAction, ViewModel};
use crate::views::accessory::{self, AccessoryUi};
use crate::views::dialogs::{self, DialogOutcome};
use crate::views::tab_bar;
use crate::views::terminal::{self, HistoryGesture, Insets, TerminalUi};
use crate::widgets;

/// The spacing of the header row and of the pill: `HStack(spacing: 8)`.
const SPACING: f32 = 8.0;
/// `terminalHeader`'s `VStack(spacing: 10)`.
const HEADER_STACK_SPACING: f32 = 10.0;
/// `.padding(.horizontal, 18)` and `.padding(.top, 12)` around the header.
const HEADER_SIDE: f32 = 18.0;
const HEADER_TOP: f32 = 12.0;
/// The artifact control's side (`filesButton`, 44 pt), the tallest item of the header row.
const ARTIFACT_SIDE: f32 = 44.0;
/// Height of a surface chip.
const CHIP_HEIGHT: f32 = 28.0;
/// The deck is 16 pt from each side of the window (`.frame(width: width - 32)`).
const DECK_SIDE: f32 = 16.0;

/// What the header asks the shell to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveEvent {
    /// Go back to Workspaces (`onBack`).
    Back,
    /// Open the surface drawer (`showDrawer = true`).
    OpenDrawer,
}

/// A surface waiting for the close confirmation (`pendingCloseSurface`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingClose {
    surface_id: String,
    title: String,
}

/// The view state egui keeps for ACTIVE: the terminal's zoom and selection, the deck's focus,
/// and the close confirmation. It starts fresh each time ACTIVE appears.
#[derive(Default)]
pub struct ActiveUi {
    terminal: Option<TerminalUi>,
    accessory: AccessoryUi,
    pending_close: Option<PendingClose>,
}

impl ActiveUi {
    /// The terminal's state, once the terminal has been drawn.
    pub fn terminal(&self) -> Option<&TerminalUi> {
        self.terminal.as_ref()
    }
}

/// The id and name of [`crate::view_model::current_workspace`], if the selection is listed.
fn current_workspace(vm: &ViewModel) -> Option<(&str, &str)> {
    crate::view_model::current_workspace(&vm.workspaces).map(|w| (w.id.as_str(), w.name.as_str()))
}

/// The bottom safe area the deck sits above. A desktop window has none, so the deck is
/// placed as on the device the size class stands for, like the tab bar.
fn bottom_safe_area(size_class: SizeClass) -> f32 {
    tab_bar::device_bottom_inset(size_class)
}

/// Draws ACTIVE into `ui`, which covers the window. `keyboard` is false while the drawer is
/// open, so the LIVE field leaves key presses alone.
pub fn show(
    ui: &mut Ui,
    vm: &mut ViewModel,
    state: &mut ActiveUi,
    keyboard: bool,
    actions: &mut Vec<UiAction>,
) -> Option<ActiveEvent> {
    let interactive = ui.is_enabled();
    if interactive {
        actions.extend(vm.active.observe(&vm.workspaces));
    }
    let screen = ui.max_rect();
    let size_class = SizeClass::from_width(screen.width());
    let is_pad = size_class == SizeClass::Regular;
    let layout = WorkspaceAccessoryLayout::resolve(screen.width(), screen.height(), is_pad);
    let safe_bottom = bottom_safe_area(size_class);

    // `WorkspaceSurroundStyle.physicalBlack` behind everything.
    ui.painter()
        .rect_filled(screen, 0.0, theme::TERMINAL_VIEWPORT_BG);

    let header_height = header_height(ui, vm, screen.width());
    let deck_width = (screen.width() - 2.0 * DECK_SIDE).max(0.0);
    let deck_height = accessory::panel_height(ui, &vm.active, layout, deck_width);
    let deck = Rect::from_min_size(
        pos2(
            screen.left() + DECK_SIDE,
            screen.bottom() - safe_bottom - deck_height,
        ),
        vec2(deck_width, deck_height),
    );

    let insets = Insets {
        // `proxy.safeAreaInsets.top + headerHeight + 10`; a window has no top safe area.
        top: header_height + 10.0,
        bottom: (deck_height + 10.0).max(0.0),
        safe_bottom,
    };
    let scroll_request = vm.active.view.scroll_to_bottom_request;
    let terminal_state = state
        .terminal
        .get_or_insert_with(|| TerminalUi::new(&vm.active.surface, is_pad, scroll_request));
    let terminal = match vm.active.history_grid() {
        Some(history) => terminal::show_history(
            ui,
            screen,
            history,
            vm.active.history_truncated(),
            insets,
            terminal_state,
            interactive,
        ),
        None => terminal::show(
            ui,
            screen,
            &vm.active.surface,
            insets,
            scroll_request,
            terminal_state,
            interactive,
        ),
    };
    if vm.active.history_loading() {
        terminal::show_history_loading(ui, screen, insets);
    }
    match terminal.history {
        Some(HistoryGesture::Enter) => {
            let now = ui.input(|i| i.time);
            actions.extend(vm.active.request_history(now));
        }
        Some(HistoryGesture::Leave) => vm.active.leave_history(),
        None => {}
    }
    if terminal.clicked {
        accessory::terminal_clicked(&mut state.accessory);
    }

    surround_markers(ui, screen);

    ui.painter().rect_filled(
        Rect::from_min_size(screen.min, vec2(screen.width(), header_height)),
        0.0,
        theme::TERMINAL_VIEWPORT_BG,
    );
    let event = header(ui, vm, state, screen, actions);

    let keyboard = keyboard && state.pending_close.is_none();
    // A desktop addition: Esc, or End, returns from history to the live terminal and is not
    // sent on, so an Esc meant for the history view never reaches a Mac app. End is left to
    // the CMD field while it has focus, where it moves the caret.
    if keyboard && interactive && vm.active.history_grid().is_some() {
        let escape = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        let end = !accessory::command_field_focused(ui.ctx())
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::End));
        if escape || end {
            vm.active.leave_history();
        }
    }
    accessory::show(
        ui,
        deck,
        layout,
        &mut vm.active,
        &mut state.accessory,
        keyboard,
        interactive,
        actions,
    );

    if let Some(pending) = state.pending_close.clone() {
        match dialogs::confirm(
            ui,
            "CloseSurface",
            "Close surface?",
            "This closes the terminal surface in cmux.",
            &format!("Close {}", pending.title),
        ) {
            DialogOutcome::Open => {}
            DialogOutcome::Confirmed => {
                state.pending_close = None;
                let follow_ups = vm.active.close_surface(&vm.workspaces, &pending.surface_id);
                actions.extend(follow_ups);
            }
            DialogOutcome::Cancelled => state.pending_close = None,
        }
    }
    event
}

/// The two 1 pt markers UI tests read the backgrounds from.
fn surround_markers(ui: &Ui, screen: Rect) {
    let marker = Rect::from_min_size(screen.min, Vec2::splat(1.0));
    for (identifier, value) in [
        ("TerminalViewportBackground", "tokyo-night-terminal-16161e"),
        ("WorkspaceSurroundBackground", "physical-black"),
    ] {
        let response = ui.interact(marker, Id::unique(identifier), Sense::hover());
        widgets::accessibility_identifier(&response, identifier);
        widgets::accessibility_value(&response, || value.to_owned());
    }
}

/// Whether the chip row shows: there is a current workspace. Swift also hides it while the
/// command field has focus or the software keyboard is up; a desktop has no software
/// keyboard, and the row stays.
fn shows_chips(vm: &ViewModel) -> bool {
    current_workspace(vm).is_some()
}

fn error_galleys(ui: &Ui, message: &str, width: f32) -> (Arc<Galley>, Arc<Galley>) {
    let marker = ui.fonts_mut(|f| {
        f.layout_no_wrap("!".to_owned(), theme::display_font(11.0), theme::ACCENT_RED)
    });
    let mut job = LayoutJob::simple(
        message.to_owned(),
        theme::mono_font(11.0, Weight::Regular),
        theme::ACCENT_RED,
        (width - marker.size().x - 6.0).max(1.0),
    );
    job.wrap.max_rows = 2;
    job.wrap.overflow_character = Some('…');
    let text = ui.fonts_mut(|f| f.layout_job(job));
    (marker, text)
}

/// The header's height, its top padding included (what `readHeight` measures).
fn header_height(ui: &Ui, vm: &ViewModel, width: f32) -> f32 {
    let mut height = HEADER_TOP + ARTIFACT_SIDE;
    let error_height = |error: &str| {
        let (marker, text) = error_galleys(ui, error, width - 2.0 * HEADER_SIDE);
        HEADER_STACK_SPACING + marker.size().y.max(text.size().y)
    };
    if shows_chips(vm) {
        height += HEADER_STACK_SPACING + CHIP_HEIGHT;
        if let Some(error) = &vm.active.view.surface_action_error {
            height += error_height(error);
        }
    }
    if let Some(error) = &vm.internal_error {
        height += error_height(error);
    }
    height
}

/// One red error line in the header, from `left` to `right` at `top`, with an iOS-style
/// identifier and the message as its label. Returns its bottom.
fn error_line(
    ui: &mut Ui,
    message: &str,
    (left, right): (f32, f32),
    top: f32,
    identifier: &'static str,
) -> f32 {
    let (marker, text) = error_galleys(ui, message, right - left);
    let height = marker.size().y.max(text.size().y);
    let rect = Rect::from_min_max(pos2(left, top), pos2(right, top + height));
    let marker_width = marker.size().x;
    ui.painter().galley(rect.min, marker, theme::ACCENT_RED);
    ui.painter().galley(
        rect.min + vec2(marker_width + 6.0, 0.0),
        text,
        theme::ACCENT_RED,
    );
    let response = ui.interact(rect, Id::unique(identifier), Sense::hover());
    widgets::accessibility_identifier(&response, identifier);
    widgets::describe(&response, Role::Label, message, true);
    rect.bottom()
}

/// `terminalHeader`.
fn header(
    ui: &mut Ui,
    vm: &mut ViewModel,
    state: &mut ActiveUi,
    screen: Rect,
    actions: &mut Vec<UiAction>,
) -> Option<ActiveEvent> {
    let mut event = None;
    let left = screen.left() + HEADER_SIDE;
    let right = screen.right() - HEADER_SIDE;
    let row_top = screen.top() + HEADER_TOP;
    let center_y = row_top + ARTIFACT_SIDE / 2.0;
    let side = widgets::HEADER_SQUARE_SIDE;
    let square = |x: f32| Rect::from_min_size(pos2(x, center_y - side / 2.0), Vec2::splat(side));

    let back = ui
        .scope_builder(UiBuilder::new().max_rect(square(left)), |ui| {
            widgets::header_square(ui, Icon::ChevronLeft, "Back")
        })
        .inner;
    widgets::accessibility_identifier(&back, "WorkspaceBackButton");
    if back.clicked() {
        event = Some(ActiveEvent::Back);
    }

    let artifact = Rect::from_min_size(
        pos2(right - ARTIFACT_SIDE, row_top),
        Vec2::splat(ARTIFACT_SIDE),
    );
    let grid_x = artifact.left() - SPACING - side;
    let pill_left = left + side + SPACING;
    let pill = Rect::from_min_max(
        pos2(pill_left, center_y - 20.0),
        pos2((grid_x - SPACING).max(pill_left), center_y + 20.0),
    );
    match workspace_pill(ui, vm, pill) {
        Some(PillEvent::Close) => event = Some(ActiveEvent::Back),
        Some(PillEvent::Battery) => actions.push(UiAction::RefreshBattery),
        None => {}
    }
    let grid = ui
        .scope_builder(UiBuilder::new().max_rect(square(grid_x)), |ui| {
            widgets::header_square(ui, Icon::SquareGrid2x2, "Surfaces")
        })
        .inner;
    if grid.clicked() {
        event = Some(ActiveEvent::OpenDrawer);
    }
    artifact_placeholder(ui, artifact);

    let mut bottom = row_top + ARTIFACT_SIDE;
    if let Some((workspace_id, _)) = current_workspace(vm) {
        let workspace_id = workspace_id.to_owned();
        let chips_top = bottom + HEADER_STACK_SPACING;
        let chips = Rect::from_min_max(pos2(left, chips_top), pos2(right, chips_top + CHIP_HEIGHT));
        bottom = surface_rows(ui, vm, state, &workspace_id, chips, actions);
    }
    // Linux: a background task panicked.
    if let Some(error) = &vm.internal_error {
        error_line(
            ui,
            error,
            (left, right),
            bottom + HEADER_STACK_SPACING,
            "InternalErrorBanner",
        );
    }
    event
}

/// The chip row in `chips`, and the surface error under it. Returns the bottom of the last
/// one drawn.
fn surface_rows(
    ui: &mut Ui,
    vm: &mut ViewModel,
    state: &mut ActiveUi,
    workspace_id: &str,
    chips: Rect,
    actions: &mut Vec<UiAction>,
) -> f32 {
    match chip_row(ui, vm, workspace_id, chips) {
        Some(ChipEvent::Select(surface_id)) => {
            let follow_ups = vm.active.select_surface(workspace_id, &surface_id);
            actions.extend(follow_ups);
        }
        Some(ChipEvent::Close(surface)) => {
            state.pending_close = Some(PendingClose {
                surface_id: surface.id,
                title: surface.title,
            });
        }
        Some(ChipEvent::New) => {
            let follow_ups = vm.active.create_surface(workspace_id);
            actions.extend(follow_ups);
        }
        None => {}
    }

    match &vm.active.view.surface_action_error {
        Some(error) => error_line(
            ui,
            error,
            (chips.left(), chips.right()),
            chips.bottom() + HEADER_STACK_SPACING,
            "SurfaceActionError",
        ),
        None => chips.bottom(),
    }
}

/// What was clicked in the workspace pill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PillEvent {
    /// The `×`, which goes back.
    Close,
    /// The battery badge, which refreshes the battery.
    Battery,
}

/// The pill between the header squares: `●`, the workspace name, `DEMO` in demo mode, the
/// battery badge, and a `×` that also goes back.
fn workspace_pill(ui: &mut Ui, vm: &ViewModel, rect: Rect) -> Option<PillEvent> {
    let painter = ui.painter();
    widgets::paint_bordered(
        painter,
        rect,
        theme::radius(theme::KEYCAP_RADIUS),
        theme::SURFACE_SUNKEN,
        theme::DIVIDER,
    );
    let demo = vm.settings.demo_mode;
    let inner = rect.shrink2(vec2(12.0, 0.0));
    let y = inner.center().y;
    let mut event = None;

    let close =
        ui.fonts_mut(|f| f.layout_no_wrap("×".to_owned(), theme::display_font(16.0), theme::MUTED));
    let close_rect = Rect::from_min_size(
        pos2(inner.right() - close.size().x, y - close.size().y / 2.0),
        close.size(),
    );
    painter.galley(close_rect.min, close, theme::MUTED);
    let close_response = ui
        .interact(close_rect, Id::unique("pill-close"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    widgets::describe(&close_response, Role::Label, "×", true);
    if close_response.clicked() {
        event = Some(PillEvent::Close);
    }

    let dot_color = if demo {
        theme::ACCENT_YELLOW
    } else {
        theme::ACCENT_GREEN
    };
    let dot =
        ui.fonts_mut(|f| f.layout_no_wrap("●".to_owned(), theme::display_font(11.0), dot_color));
    let dot_size = dot.size();
    let mut x = inner.left();
    painter.galley(pos2(x, y - dot_size.y / 2.0), dot, dot_color);
    x += dot_size.x + SPACING;

    // `DEMO`: display 9 on yellow, 5 by 2 pt padding, 3 pt corners.
    let badge = demo.then(|| {
        ui.fonts_mut(|f| {
            f.layout_no_wrap("DEMO".to_owned(), theme::display_font(9.0), theme::CANVAS)
        })
    });
    let badge_width = badge.as_ref().map_or(0.0, |g| g.size().x + 10.0 + SPACING);
    let battery = battery_badge_size(ui, &vm.active.battery);
    // `Spacer()` keeps its minimum, with the spacing on each side.
    let name_max = (close_rect.left()
        - SPACING
        - widgets::SPACER_MIN
        - SPACING
        - battery.x
        - SPACING
        - badge_width
        - x)
        .max(0.0);
    let name = current_workspace(vm).map_or("no workspace", |(_, name)| name);
    let name_galley = ui.fonts_mut(|f| {
        let mut job = LayoutJob::simple_singleline(
            name.to_owned(),
            theme::mono_font(13.0, Weight::Medium),
            theme::INK,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(name_max);
        f.layout_job(job)
    });
    let name_size = name_galley.size();
    let name_rect = Rect::from_min_size(pos2(x, y - name_size.y / 2.0), name_size);
    painter.galley(name_rect.min, name_galley, theme::INK);
    let name_response = ui.interact(name_rect, Id::unique("pill-name"), Sense::hover());
    widgets::describe(&name_response, Role::Label, name, true);
    x += name_size.x + SPACING;

    if let Some(galley) = badge {
        let badge_rect = Rect::from_min_size(
            pos2(x, y - (galley.size().y + 4.0) / 2.0),
            galley.size() + vec2(10.0, 4.0),
        );
        painter.rect_filled(
            badge_rect,
            theme::radius(theme::BADGE_RADIUS),
            theme::ACCENT_YELLOW,
        );
        painter.text(
            badge_rect.center(),
            Align2::CENTER_CENTER,
            "DEMO",
            theme::display_font(9.0),
            theme::CANVAS,
        );
        let badge_response = ui.interact(badge_rect, Id::unique("pill-demo"), Sense::hover());
        widgets::describe(&badge_response, Role::Label, "Demo mode active", true);
        x += badge_rect.width() + SPACING;
    }

    let battery_rect = Rect::from_min_size(pos2(x, y - battery.y / 2.0), battery);
    if battery_badge(ui, battery_rect, &vm.active.battery).clicked() {
        event = Some(PillEvent::Battery);
    }
    event
}

/// The battery glyph's box: an SF Symbols battery at 10 pt is about twice as wide as tall.
const BATTERY_GLYPH: Vec2 = vec2(20.0, 10.0);

fn battery_text(ui: &Ui, battery: &HostBatteryState, color: Color32) -> Arc<Galley> {
    ui.fonts_mut(|f| f.layout_no_wrap(battery.display_text(), theme::display_font(9.0), color))
}

fn battery_badge_size(ui: &Ui, battery: &HostBatteryState) -> Vec2 {
    let text = battery_text(ui, battery, theme::MUTED);
    vec2(6.0 + BATTERY_GLYPH.x + 4.0 + text.size().x + 6.0, 22.0)
}

/// `BatteryBadge`: the battery glyph and its text; a click refreshes it.
fn battery_badge(ui: &Ui, rect: Rect, battery: &HostBatteryState) -> egui::Response {
    let response = ui
        .interact(rect, Id::unique("HostBatteryBadge"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let color = if battery.available {
        theme::ACCENT_GREEN
    } else {
        theme::MUTED
    };
    let corner = CornerRadius::same(theme::STEP_RADIUS);
    let painter = ui.painter();
    widgets::paint_bordered(
        painter,
        rect,
        corner,
        theme::BATTERY_BADGE_FILL,
        theme::DIVIDER,
    );
    let icon = match battery_icon(battery) {
        BatteryIcon::Bolt => Icon::Battery100Bolt,
        BatteryIcon::Full => Icon::Battery100,
        BatteryIcon::Half => Icon::Battery50,
        BatteryIcon::Quarter => Icon::Battery25,
        BatteryIcon::Empty => Icon::Battery0,
    };
    let glyph = Rect::from_min_size(
        pos2(rect.left() + 6.0, rect.center().y - BATTERY_GLYPH.y / 2.0),
        BATTERY_GLYPH,
    );
    icons::paint(painter, glyph, icon, color, theme::SURFACE_RAISED);
    let text = battery_text(ui, battery, color);
    painter.galley(
        pos2(glyph.right() + 4.0, rect.center().y - text.size().y / 2.0),
        text,
        color,
    );
    widgets::accessibility_identifier(&response, "HostBatteryBadge");
    widgets::describe(&response, Role::Button, &battery.accessibility_text(), true);
    response
}

/// The M6 artifact control (`TerminalArtifactControlSlot`), drawn as Swift draws it for a
/// relay without terminal artifacts: `photo.stack` in muted on the raised surface with a
/// divider border, disabled.
fn artifact_placeholder(ui: &Ui, rect: Rect) {
    let response = ui.interact(rect, Id::unique("TerminalFilesButton"), Sense::hover());
    let corner = CornerRadius::same(theme::KEYCAP_RADIUS);
    let painter = ui.painter();
    widgets::paint_bordered(painter, rect, corner, theme::SURFACE_RAISED, theme::DIVIDER);
    icons::paint(
        painter,
        Rect::from_center_size(rect.center(), Vec2::splat(13.0)),
        Icon::PhotoStack,
        theme::MUTED,
        theme::SURFACE_RAISED,
    );
    widgets::accessibility_identifier(&response, "TerminalFilesButton");
    widgets::describe(
        &response,
        Role::Button,
        "Show terminal files (planned)",
        false,
    );
}

/// What was clicked in the chip row.
enum ChipEvent {
    Select(String),
    Close(SurfaceRow),
    New,
}

fn chip_title(ui: &Ui, title: &str, selected: bool) -> Arc<Galley> {
    let weight = if selected {
        Weight::Medium
    } else {
        Weight::Regular
    };
    let color = if selected {
        theme::ACCENT_GREEN
    } else {
        theme::MUTED
    };
    ui.fonts_mut(|f| f.layout_no_wrap(title.to_owned(), theme::mono_font(11.0, weight), color))
}

/// The surface chips and the new-surface chip, scrolling sideways.
fn chip_row(ui: &mut Ui, vm: &ViewModel, workspace_id: &str, rect: Rect) -> Option<ChipEvent> {
    let surfaces = vm.workspaces.surfaces(workspace_id);
    let can_close = surfaces.len() > 1;
    let busy = vm.active.view.surface_action_in_flight;
    let active_surface = vm.active.view.active_surface_id.as_deref();
    let mut event = None;
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect).id_salt("surface-chips"));
    egui::ScrollArea::horizontal()
        .id_salt("surface-chip-scroll")
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .auto_shrink([false, true])
        .show(&mut child, |ui| {
            ui.spacing_mut().item_spacing = vec2(SPACING, 0.0);
            ui.horizontal(|ui| {
                for surface in surfaces {
                    let selected = active_surface == Some(surface.id.as_str());
                    match surface_chip(ui, surface, selected, can_close, busy) {
                        Some(ChipClick::Select) => {
                            event = Some(ChipEvent::Select(surface.id.clone()))
                        }
                        Some(ChipClick::Close) => event = Some(ChipEvent::Close(surface.clone())),
                        None => {}
                    }
                }
                if new_surface_chip(ui, busy) {
                    event = Some(ChipEvent::New);
                }
            });
        });
    event
}

enum ChipClick {
    Select,
    Close,
}

/// `SurfaceChip`.
fn surface_chip(
    ui: &mut Ui,
    surface: &SurfaceRow,
    selected: bool,
    can_close: bool,
    busy: bool,
) -> Option<ChipClick> {
    let title = chip_title(ui, &surface.title, selected);
    let trailing = if can_close { 6.0 } else { 10.0 };
    let select_width = 10.0 + title.size().x + trailing;
    let close_width = if can_close { 24.0 } else { 0.0 };
    let (rect, _) = ui.allocate_exact_size(
        vec2(select_width + close_width, CHIP_HEIGHT),
        Sense::hover(),
    );
    let opacity = if busy && !selected { 0.72 } else { 1.0 };
    let fade = |c: Color32| c.gamma_multiply(opacity);
    let corner = CornerRadius::same(theme::STEP_RADIUS);
    let painter = ui.painter();
    let fill = if selected {
        theme::SURFACE_RAISED
    } else {
        theme::SURFACE_SUNKEN
    };
    let border = if selected {
        theme::ACCENT_GREEN
    } else {
        theme::DIVIDER
    };
    widgets::paint_bordered(painter, rect, corner, fade(fill), fade(border));
    let fg = if selected {
        theme::ACCENT_GREEN
    } else {
        theme::MUTED
    };
    painter.galley(
        pos2(rect.left() + 10.0, rect.center().y - title.size().y / 2.0),
        title,
        fade(fg),
    );

    let select_rect = Rect::from_min_size(rect.min, vec2(select_width, CHIP_HEIGHT));
    let select = ui
        .interact(
            select_rect,
            ui.scope_id().with(("chip", &surface.id)),
            Sense::click(),
        )
        .on_hover_cursor(CursorIcon::PointingHand);
    widgets::describe(&select, Role::Button, &surface.title, true);
    let mut click = select.clicked().then_some(ChipClick::Select);

    if can_close {
        let close_rect = Rect::from_min_size(
            pos2(select_rect.right(), rect.top()),
            vec2(close_width, CHIP_HEIGHT),
        );
        icons::paint(
            ui.painter(),
            Rect::from_center_size(close_rect.center(), Vec2::splat(9.0)),
            Icon::Xmark,
            fade(fg),
            theme::SURFACE_SUNKEN,
        );
        let sense = if busy { Sense::hover() } else { Sense::click() };
        let close = ui.interact(
            close_rect,
            ui.scope_id().with(("chip-close", &surface.id)),
            sense,
        );
        widgets::describe(
            &close,
            Role::Button,
            &format!("Close surface {}", surface.title),
            !busy,
        );
        if close.clicked() {
            click = Some(ChipClick::Close);
        }
    }
    click
}

/// `NewSurfaceChip`: `+ new`, or a spinner while a create or close runs.
fn new_surface_chip(ui: &mut Ui, busy: bool) -> bool {
    let label = ui.fonts_mut(|f| {
        f.layout_no_wrap(
            "new".to_owned(),
            theme::display_font(10.0),
            theme::ACCENT_GREEN,
        )
    });
    let glyph = 10.0;
    let size = vec2(10.0 + glyph + 6.0 + label.size().x + 10.0, CHIP_HEIGHT);
    let sense = if busy { Sense::hover() } else { Sense::click() };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let response = if busy {
        response
    } else {
        response.on_hover_cursor(CursorIcon::PointingHand)
    };
    let corner = CornerRadius::same(theme::STEP_RADIUS);
    let painter = ui.painter();
    widgets::paint_bordered(
        painter,
        rect,
        corner,
        theme::SURFACE_SUNKEN,
        theme::ACCENT_GREEN_BORDER,
    );
    let glyph_rect = Rect::from_min_size(
        pos2(rect.left() + 10.0, rect.center().y - glyph / 2.0),
        Vec2::splat(glyph),
    );
    if busy {
        Spinner::new()
            .color(theme::ACCENT_GREEN)
            .paint_at(ui, glyph_rect);
    } else {
        icons::paint(
            ui.painter(),
            glyph_rect,
            Icon::Plus,
            theme::ACCENT_GREEN,
            theme::SURFACE_SUNKEN,
        );
    }
    ui.painter().galley(
        pos2(
            glyph_rect.right() + 6.0,
            rect.center().y - label.size().y / 2.0,
        ),
        label,
        theme::ACCENT_GREEN,
    );
    widgets::accessibility_identifier(&response, "NewSurfaceButton");
    widgets::describe(&response, Role::Button, "New surface", !busy);
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composer::TerminalInputMode;

    /// One frame of ACTIVE in an iPhone-sized window.
    fn frame(ctx: &egui::Context, vm: &mut ViewModel, state: &mut ActiveUi) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(430.0, 932.0))),
            ..egui::RawInput::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let mut actions = Vec::new();
            let _ = show(ui, vm, state, true, &mut actions);
        });
        // No renderer takes the font atlas here.
        output.textures_delta.clear();
    }

    /// One frame of ACTIVE after a click on the terminal canvas.
    fn frame_after_terminal_click(ctx: &egui::Context, vm: &mut ViewModel, state: &mut ActiveUi) {
        accessory::terminal_clicked(&mut state.accessory);
        frame(ctx, vm, state);
    }

    /// A safety guard: while the close dialog is open, a click on the terminal is dropped, and
    /// not applied once the dialog closes. In the app the dialog's modal backdrop takes such a
    /// click first (`tests/active.rs`), so only a unit test reaches this gate.
    #[test]
    fn a_terminal_click_is_dropped_while_the_close_dialog_is_open() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut vm = ViewModel::default();
        let mut state = ActiveUi {
            pending_close: Some(PendingClose {
                surface_id: "SF".to_owned(),
                title: "codex".to_owned(),
            }),
            ..ActiveUi::default()
        };
        frame_after_terminal_click(&ctx, &mut vm, &mut state);
        assert_eq!(vm.active.view.input_mode, TerminalInputMode::Command);

        state.pending_close = None;
        frame(&ctx, &mut vm, &mut state);
        assert_eq!(vm.active.view.input_mode, TerminalInputMode::Command);

        // With no dialog, the same click switches to LIVE.
        frame_after_terminal_click(&ctx, &mut vm, &mut state);
        assert_eq!(vm.active.view.input_mode, TerminalInputMode::Live);
    }
}
