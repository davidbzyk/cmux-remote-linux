//! The Workspaces list, ported from `ios/CmuxRemote/Workspace/WorkspaceListView.swift`.

use eframe::egui::{
    self, CursorIcon, Frame, Margin, Rect, Role, Sense, StrokeKind, Ui, UiBuilder, Vec2,
    WidgetInfo, vec2,
};

use crate::anim::Spring;
use crate::icons::Icon;
use crate::theme::{self, Weight};
use crate::view_model::{ConnectionState, UiAction, ViewModel, WorkspaceRow};
use crate::views::dialogs::{self, DialogOutcome};
use crate::widgets::{self, FieldStyle};

/// The list's own `@State`: filter text and the open dialogs.
#[derive(Debug, Clone, Default)]
pub struct WorkspacesUi {
    /// The `/ filter…` text.
    pub search_text: String,
    /// The New Workspace dialog is open.
    pub creating: bool,
    /// Text of the New Workspace field.
    pub new_name: String,
    /// The workspace being renamed, while the Rename dialog is open.
    pub pending_rename: Option<WorkspaceRow>,
    /// Text of the Rename field.
    pub rename_name: String,
    /// The workspace waiting for close confirmation.
    pub pending_close: Option<WorkspaceRow>,
    /// Pull to refresh.
    pub pull: Pull,
}

/// How far the list must be pulled before it refreshes. UIKit does not publish its
/// threshold; this is an estimate.
pub const PULL_TRIGGER: f32 = 80.0;
/// How far the list stays pulled down while the refresh runs.
pub const PULL_REST: f32 = 60.0;
/// The list settling back after a pull, like a scroll view's bounce.
const PULL_SPRING: Spring = Spring {
    response: 0.4,
    damping_fraction: 1.0,
};

/// Pull to refresh (`.refreshable { await store.refresh() }`): drag the list down past its
/// top with the mouse or a touch screen.
#[derive(Debug, Clone, Default)]
pub struct Pull {
    /// Pointer y where the pull began, while the button is held.
    anchor: Option<f32>,
    /// How far the pointer has moved past the anchor.
    distance: f32,
    /// When this pull asked for a refresh.
    refresh_started: Option<f64>,
    /// The offset when the list was let go or the refresh ended, and when.
    release: Option<(f32, f64)>,
    /// Whether the last frame held the list at the rest height for a running refresh.
    holding: bool,
}

impl Pull {
    /// Notes whether this pull's refresh is still running. When that changes after the list
    /// was let go, the list moves on from where it is.
    fn sync(&mut self, refreshing: bool, viewport_height: f32, now: f64) {
        if self.anchor.is_none() {
            if refreshing != self.holding {
                let from = self.offset(viewport_height, self.holding, now);
                self.release = Some((from, now));
            }
            if !refreshing {
                self.refresh_started = None;
            }
        }
        self.holding = refreshing;
    }

    /// The list's visible offset: rubber-banded while dragging, then easing to the rest
    /// height while the refresh runs, or back to zero.
    fn offset(&self, viewport_height: f32, refreshing: bool, now: f64) -> f32 {
        if self.anchor.is_some() {
            return rubber_band(self.distance, viewport_height);
        }
        let target = if refreshing { PULL_REST } else { 0.0 };
        match self.release {
            None => target,
            Some((from, at)) => {
                // Spring progress, narrowed for layout.
                #[allow(clippy::cast_possible_truncation)]
                let p = PULL_SPRING.value(now - at) as f32;
                from + (target - from) * p
            }
        }
    }
}

/// `UIScrollView`'s rubber band: `(1 - 1 / (x * 0.55 / d + 1)) * d`.
pub fn rubber_band(distance: f32, dimension: f32) -> f32 {
    let d = dimension.max(1.0);
    (1.0 - 1.0 / (distance.max(0.0) * 0.55 / d + 1.0)) * d
}

impl WorkspacesUi {
    /// Whether any dialog is open.
    pub fn dialog_open(&self) -> bool {
        self.creating || self.pending_rename.is_some() || self.pending_close.is_some()
    }
}

/// The workspaces whose name contains the filter, ignoring case (Swift's
/// `localizedCaseInsensitiveContains`). An empty or blank filter keeps them all.
pub fn filtered<'a>(workspaces: &'a [WorkspaceRow], query: &str) -> Vec<&'a WorkspaceRow> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return workspaces.iter().collect();
    }
    workspaces
        .iter()
        .filter(|w| w.name.to_lowercase().contains(&query))
        .collect()
}

/// The subtitle under the title.
pub fn connection_subtitle(state: &ConnectionState) -> &'static str {
    match state {
        ConnectionState::Connected => "relay connected",
        ConnectionState::Connecting => "connecting…",
        ConnectionState::Recovering => "retrying relay…",
        ConnectionState::Disconnected => "offline",
        ConnectionState::Error(_) => "needs attention",
    }
}

/// Draws the list. Emits actions into `actions`.
pub fn show(
    ui: &mut Ui,
    vm: &mut ViewModel,
    state: &mut WorkspacesUi,
    bottom_inset: f32,
    actions: &mut Vec<UiAction>,
) {
    let now = ui.input(|i| i.time);
    let viewport_height = ui.available_height();
    let refreshing = state.pull.refresh_started.is_some() && vm.workspace_activity.refreshing;
    state.pull.sync(refreshing, viewport_height, now);
    let pull_offset = state.pull.offset(viewport_height, refreshing, now);

    let output = egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(pull_offset);
            Frame::new()
                .inner_margin(widgets::PAGE_MARGIN)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 18.0;
                    header(ui, vm, state);
                    search_bar(ui, state);
                    list(ui, vm, state, actions);
                    // Linux: a background task panicked.
                    if let Some(error) = &vm.internal_error {
                        error_banner(ui, error);
                    }
                    if let Some(error) = &vm.workspace_activity.action_error {
                        error_banner(ui, error);
                    }
                    if filtered(&vm.workspaces.workspaces, &state.search_text).is_empty() {
                        empty_state(ui);
                    }
                });
            // `.safeAreaInset(edge: .bottom)` for the floating tab bar.
            ui.add_space(bottom_inset);
        });

    let viewport = output.inner_rect;
    track_pull(
        ui,
        state,
        viewport,
        output.state.clamped_offset().y,
        now,
        actions,
    );
    if pull_offset > 0.5 {
        let spinning_for = state.pull.refresh_started.map(|t| now - t);
        let center = egui::pos2(
            viewport.center().x,
            viewport.top() + pull_offset.min(PULL_REST) / 2.0,
        );
        widgets::refresh_spinner(
            &ui.painter_at(viewport),
            center,
            pull_offset / PULL_TRIGGER,
            spinning_for,
        );
        ui.ctx().request_repaint();
    }
    dialogs_ui(ui, vm, state, actions);
}

/// Follows a drag past the top of the list and asks for a refresh once it is pulled far
/// enough. Like `UIRefreshControl`, the refresh starts during the drag.
fn track_pull(
    ui: &Ui,
    state: &mut WorkspacesUi,
    viewport: Rect,
    scroll_offset: f32,
    now: f64,
    actions: &mut Vec<UiAction>,
) {
    let (down, origin, pos) = ui.input(|i| {
        (
            i.pointer.primary_down(),
            i.pointer.press_origin(),
            i.pointer.interact_pos(),
        )
    });
    let dialog_open = state.dialog_open();
    let pull = &mut state.pull;
    let pressed_in_list = down && origin.is_some_and(|o| viewport.contains(o));
    if pressed_in_list && !dialog_open {
        if let Some(pos) = pos {
            if pull.anchor.is_none() && scroll_offset <= 0.5 {
                pull.anchor = Some(pos.y);
                pull.release = None;
            }
            if let Some(anchor) = pull.anchor {
                pull.distance = (pos.y - anchor).max(0.0);
                let shown = rubber_band(pull.distance, viewport.height());
                if pull.refresh_started.is_none() && shown >= PULL_TRIGGER {
                    pull.refresh_started = Some(now);
                    actions.push(UiAction::RefreshWorkspaces);
                }
            }
        }
    } else if pull.anchor.is_some() {
        let shown = rubber_band(pull.distance, viewport.height());
        pull.anchor = None;
        pull.distance = 0.0;
        pull.release = Some((shown, now));
    }
}

fn header(ui: &mut Ui, vm: &ViewModel, state: &mut WorkspacesUi) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(theme::display("cmux", 28.0).color(theme::INK));
            ui.label(theme::display("remote", 28.0).color(theme::ACCENT_GREEN));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::header_icon_button(ui, Icon::Plus, "New workspace").clicked() {
                    state.creating = true;
                }
            });
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            widgets::status_dot(ui, super::connection_color(&vm.workspaces.connection));
            ui.label(
                theme::mono(
                    connection_subtitle(&vm.workspaces.connection),
                    11.0,
                    Weight::Regular,
                )
                .color(theme::MUTED),
            );
        });
    });
}

fn search_bar(ui: &mut Ui, state: &mut WorkspacesUi) {
    widgets::text_field(
        ui,
        &mut state.search_text,
        &FieldStyle::cmux(
            "filter…",
            14.0,
            44.0,
            theme::ROW_RADIUS,
            14,
            "Filter workspaces",
        ),
        Some(("/", theme::ACCENT_GREEN)),
    );
}

fn list(ui: &mut Ui, vm: &mut ViewModel, state: &mut WorkspacesUi, actions: &mut Vec<UiAction>) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        widgets::rule(ui, Some("workspaces"));
        // The rows are borrowed, not copied: this runs every frame.
        for workspace in filtered(&vm.workspaces.workspaces, &state.search_text) {
            let card = CardModel {
                surface_count: vm.workspaces.surface_count(&workspace.id),
                unread_count: vm
                    .inbox
                    .unread_by_workspace
                    .get(&workspace.id)
                    .copied()
                    .unwrap_or(0),
                is_selected: vm.workspaces.selected_id.as_deref() == Some(workspace.id.as_str()),
                is_renaming: vm.workspace_activity.renaming_workspace_id.as_deref()
                    == Some(workspace.id.as_str()),
                is_closing: vm.workspace_activity.closing_workspace_id.as_deref()
                    == Some(workspace.id.as_str()),
            };
            match workspace_card(ui, workspace, &card) {
                Some(CardEvent::Select) => {
                    vm.workspaces.selected_id = Some(workspace.id.clone());
                    actions.push(UiAction::SelectWorkspace {
                        workspace_id: workspace.id.clone(),
                    });
                }
                Some(CardEvent::Rename) => {
                    state.rename_name.clone_from(&workspace.name);
                    state.pending_rename = Some(workspace.clone());
                }
                Some(CardEvent::Close) => state.pending_close = Some(workspace.clone()),
                None => {}
            }
        }
    });
}

struct CardModel {
    surface_count: usize,
    unread_count: usize,
    is_selected: bool,
    is_renaming: bool,
    is_closing: bool,
}

enum CardEvent {
    Select,
    Rename,
    Close,
}

/// `WorkspaceCard`: the row button plus the rename and close buttons.
fn workspace_card(ui: &mut Ui, workspace: &WorkspaceRow, card: &CardModel) -> Option<CardEvent> {
    const HEIGHT: f32 = 70.0;
    const PAD_X: f32 = 14.0;
    const GAP: f32 = 10.0;
    const BUTTON: f32 = 34.0;
    /// The gap between the name and the count line.
    const LINE_GAP: f32 = 4.0;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::hover());
    let painter = ui.painter();
    let fill = if card.is_selected {
        theme::SURFACE_RAISED
    } else {
        theme::SURFACE
    };
    painter.rect_filled(rect, theme::radius(theme::ROW_RADIUS), fill);
    painter.rect_stroke(
        rect,
        theme::radius(theme::ROW_RADIUS),
        theme::hairline(theme::DIVIDER),
        StrokeKind::Inside,
    );

    let inner = rect.shrink2(vec2(PAD_X, 12.0));
    let close_rect = Rect::from_center_size(
        egui::pos2(inner.right() - BUTTON / 2.0, inner.center().y),
        Vec2::splat(BUTTON),
    );
    let rename_rect = close_rect.translate(vec2(-(BUTTON + GAP), 0.0));
    // The row button covers the card's content, not its padding (`.contentShape` sits
    // inside `.padding`).
    let main = Rect::from_min_max(
        inner.min,
        egui::pos2(rename_rect.left() - GAP, inner.bottom()),
    );

    let mut event = None;
    let main_response = ui
        .interact(
            main,
            ui.scope_id().with(("WorkspaceCard", &workspace.id)),
            Sense::click(),
        )
        .on_hover_cursor(CursorIcon::PointingHand);
    main_response.widget_info(|| {
        WidgetInfo::selected(Role::Button, true, card.is_selected, &workspace.name)
    });
    if main_response.clicked() {
        event = Some(CardEvent::Select);
    }

    // Index box.
    let accent = if card.is_selected {
        theme::ACCENT_GREEN
    } else {
        theme::MUTED
    };
    let index_rect = Rect::from_min_size(
        egui::pos2(inner.left(), inner.center().y - 22.0),
        Vec2::splat(44.0),
    );
    painter.rect_filled(
        index_rect,
        theme::radius(theme::KEYCAP_RADIUS),
        theme::SURFACE_SUNKEN,
    );
    let index_border = if card.is_selected {
        theme::ACCENT_GREEN
    } else {
        theme::DIVIDER
    };
    painter.rect_stroke(
        index_rect,
        theme::radius(theme::KEYCAP_RADIUS),
        theme::hairline(index_border),
        StrokeKind::Inside,
    );
    widgets::display_mark(
        ui,
        index_rect.center(),
        &format!("{:02}", workspace.index + 1),
        13.0,
        accent,
    );

    // Inside the row button: `HStack(spacing: 14) { index; name; Spacer(); badge; arrow }`.
    let mut trailing = main.right();
    let mut has_trailing_item = false;
    if card.is_selected {
        let arrow = ui.fonts_mut(|f| {
            f.layout_no_wrap(
                "→".to_owned(),
                theme::display_font(16.0),
                theme::ACCENT_GREEN,
            )
        });
        trailing -= arrow.size().x;
        painter.galley(
            egui::pos2(trailing, inner.center().y - arrow.size().y / 2.0),
            arrow,
            theme::ACCENT_GREEN,
        );
        has_trailing_item = true;
    }
    if card.unread_count > 0 {
        if has_trailing_item {
            trailing -= ROW_SPACING;
        }
        let size = widgets::badge_size(ui, card.unread_count);
        let badge = Rect::from_min_size(
            egui::pos2(trailing - size.x, inner.center().y - size.y / 2.0),
            size,
        );
        widgets::paint_badge(
            ui,
            badge,
            ("WorkspaceBadge", &workspace.id),
            card.unread_count,
            &format!("{} unread notifications", card.unread_count),
        );
        trailing -= size.x;
        has_trailing_item = true;
    }
    // The spacer keeps its default minimum length, with the row spacing on each side.
    let name_right = if has_trailing_item {
        trailing - ROW_SPACING - widgets::SPACER_MIN - ROW_SPACING
    } else {
        trailing - ROW_SPACING - widgets::SPACER_MIN
    };

    // Name and surface count.
    let text_left = index_rect.right() + ROW_SPACING;
    let name_galley = name_galley(ui, &workspace.name, (name_right - text_left).max(0.0));
    let count_galley = ui.fonts_mut(|f| {
        f.layout_no_wrap(
            card.surface_count.to_string(),
            theme::display_font(11.0),
            theme::ACCENT_BLUE,
        )
    });
    let surfaces_galley = ui.fonts_mut(|f| {
        f.layout_no_wrap(
            "surfaces".to_owned(),
            theme::mono_font(11.0, Weight::Regular),
            theme::MUTED,
        )
    });
    let name_height = name_galley.size().y;
    let count_size = count_galley.size();
    let block = name_height + LINE_GAP + count_size.y.max(surfaces_galley.size().y);
    let top = inner.center().y - block / 2.0;
    painter.galley(egui::pos2(text_left, top), name_galley, theme::INK);
    let second = top + name_height + LINE_GAP;
    painter.galley(
        egui::pos2(text_left, second),
        count_galley,
        theme::ACCENT_BLUE,
    );
    painter.galley(
        egui::pos2(text_left + count_size.x + 6.0, second),
        surfaces_galley,
        theme::MUTED,
    );

    // Rename and close.
    let busy = card.is_renaming || card.is_closing;
    // Children placed at fixed rects; unlike `scope_builder` they leave the list's cursor
    // where the card allocation put it.
    let mut button = |rect: Rect, icon: Icon, label: String, loading: bool| {
        let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
        widgets::card_icon_button(&mut child, icon, &label, loading, !busy)
    };
    let rename = button(
        rename_rect,
        Icon::Pencil,
        format!("Rename workspace {}", workspace.name),
        card.is_renaming,
    );
    if rename.clicked() {
        event = Some(CardEvent::Rename);
    }
    let close = button(
        close_rect,
        Icon::Xmark,
        format!("Close workspace {}", workspace.name),
        card.is_closing,
    );
    if close.clicked() {
        event = Some(CardEvent::Close);
    }
    event
}

/// Spacing of the row button's `HStack`.
const ROW_SPACING: f32 = 14.0;
/// The name's `.minimumScaleFactor(0.82)`.
const NAME_MIN_SCALE: f32 = 0.82;

/// `.minimumScaleFactor(0.82)`: the scale that fits text `natural_width` wide into
/// `max_width`, never below 82%. Text that fits keeps its size.
fn name_scale(natural_width: f32, max_width: f32) -> f32 {
    if natural_width <= max_width {
        1.0
    } else {
        (max_width / natural_width).max(NAME_MIN_SCALE)
    }
}

/// The workspace name: 15 pt Geist Mono Medium on one line. A name too wide for `max_width`
/// first shrinks by [`name_scale`] and is then cut with `…`.
fn name_galley(ui: &Ui, name: &str, max_width: f32) -> std::sync::Arc<egui::Galley> {
    let natural = ui.fonts_mut(|f| {
        f.layout_no_wrap(
            name.to_owned(),
            theme::mono_font(15.0, Weight::Medium),
            theme::INK,
        )
    });
    let scale = name_scale(natural.size().x, max_width);
    if scale >= 1.0 {
        return natural;
    }
    ui.fonts_mut(|f| {
        let mut job = egui::text::LayoutJob::simple_singleline(
            name.to_owned(),
            theme::mono_font(15.0 * scale, Weight::Medium),
            theme::INK,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(max_width);
        f.layout_job(job)
    })
}

/// The red `!` banner under the list, also used for the Settings file banner.
pub(crate) fn error_banner(ui: &mut Ui, error: &str) {
    widgets::bordered_frame(
        theme::SURFACE,
        theme::ERROR_BORDER,
        theme::ROW_RADIUS,
        Margin::symmetric(12, 10),
    )
    .show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(theme::display("!", 11.0).color(theme::ACCENT_RED));
            let mut job = egui::text::LayoutJob::simple(
                error.to_owned(),
                theme::mono_font(11.0, Weight::Regular),
                theme::ACCENT_RED,
                ui.available_width(),
            );
            // `.lineLimit(3)`. A label in a horizontal row extends by default, so ask for
            // wrapping or a long error widens the whole page.
            job.wrap.max_rows = 3;
            ui.add(egui::Label::new(job).wrap());
        });
    });
}

fn empty_state(ui: &mut Ui) {
    ui.vertical_centered(|ui| {
        ui.add_space(40.0);
        ui.spacing_mut().item_spacing.y = 10.0;
        ui.label(theme::display("[ no workspaces ]", 13.0).color(theme::MUTED));
        ui.label(
            theme::mono(
                "pull to refresh; check relay connection",
                11.0,
                Weight::Regular,
            )
            .color(theme::MUTED),
        );
        // `.padding(.vertical, 40)`: the 10 pt item spacing after the last line makes up the
        // rest of the 40.
        ui.add_space(30.0);
    });
}

fn dialogs_ui(
    ui: &mut Ui,
    vm: &mut ViewModel,
    state: &mut WorkspacesUi,
    actions: &mut Vec<UiAction>,
) {
    if state.creating {
        match dialogs::text_prompt(
            ui,
            "NewWorkspace",
            "New Workspace",
            &mut state.new_name,
            "Create",
        ) {
            DialogOutcome::Open => {}
            DialogOutcome::Confirmed => {
                let name = state.new_name.trim().to_owned();
                if !name.is_empty() {
                    actions.push(UiAction::CreateWorkspace { name });
                }
                state.new_name.clear();
                state.creating = false;
            }
            DialogOutcome::Cancelled => state.creating = false,
        }
    }

    if let Some(workspace) = state.pending_rename.clone() {
        match dialogs::text_prompt(
            ui,
            "RenameWorkspace",
            "Rename Workspace",
            &mut state.rename_name,
            "Rename",
        ) {
            DialogOutcome::Open => {}
            DialogOutcome::Confirmed => {
                let title = state.rename_name.trim().to_owned();
                state.pending_rename = None;
                state.rename_name.clear();
                // `renameWorkspace` ignores a second rename while one is running.
                if !title.is_empty() && vm.workspace_activity.renaming_workspace_id.is_none() {
                    vm.workspace_activity.action_error = None;
                    vm.workspace_activity.renaming_workspace_id = Some(workspace.id.clone());
                    actions.push(UiAction::RenameWorkspace {
                        workspace_id: workspace.id,
                        title,
                    });
                }
            }
            DialogOutcome::Cancelled => {
                state.pending_rename = None;
                state.rename_name.clear();
            }
        }
    }

    if let Some(workspace) = state.pending_close.clone() {
        match dialogs::confirm(
            ui,
            "CloseWorkspace",
            "Close workspace?",
            "This closes the workspace in cmux.",
            &format!("Close {}", workspace.name),
        ) {
            DialogOutcome::Open => {}
            DialogOutcome::Confirmed => {
                state.pending_close = None;
                if vm.workspace_activity.closing_workspace_id.is_none() {
                    vm.workspace_activity.action_error = None;
                    vm.workspace_activity.closing_workspace_id = Some(workspace.id.clone());
                    actions.push(UiAction::CloseWorkspace {
                        workspace_id: workspace.id,
                    });
                }
            }
            DialogOutcome::Cancelled => state.pending_close = None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str) -> WorkspaceRow {
        WorkspaceRow {
            id: name.to_owned(),
            name: name.to_owned(),
            index: 0,
        }
    }

    #[test]
    fn filter_is_case_insensitive_and_trimmed() {
        let rows = [row("agent-lab"), row("Study-Bot"), row("infra-ops")];
        let names = |q: &str| -> Vec<String> {
            filtered(&rows, q)
                .into_iter()
                .map(|w| w.name.clone())
                .collect()
        };
        assert_eq!(names(""), ["agent-lab", "Study-Bot", "infra-ops"]);
        assert_eq!(names("   "), ["agent-lab", "Study-Bot", "infra-ops"]);
        assert_eq!(names(" study "), ["Study-Bot"]);
        assert_eq!(names("-O"), ["infra-ops"]);
        assert!(names("zzz").is_empty());
    }

    #[test]
    fn names_shrink_to_82_percent_at_most() {
        // `.minimumScaleFactor(0.82)`: a name that fits keeps its size, a wider one scales
        // down to fit, and one that would need less than 82% stops there.
        assert_eq!(name_scale(100.0, 120.0), 1.0);
        assert_eq!(name_scale(120.0, 120.0), 1.0);
        assert!((name_scale(100.0, 90.0) - 0.9).abs() < 1e-6);
        assert_eq!(name_scale(100.0, 82.0), NAME_MIN_SCALE);
        assert_eq!(name_scale(600.0, 200.0), NAME_MIN_SCALE);
        assert_eq!(name_scale(100.0, -5.0), NAME_MIN_SCALE);
    }

    #[test]
    fn subtitles_match_swift() {
        assert_eq!(
            connection_subtitle(&ConnectionState::Connected),
            "relay connected"
        );
        assert_eq!(
            connection_subtitle(&ConnectionState::Disconnected),
            "offline"
        );
        assert_eq!(
            connection_subtitle(&ConnectionState::Recovering),
            "retrying relay…"
        );
        assert_eq!(
            connection_subtitle(&ConnectionState::Error("x".into())),
            "needs attention"
        );
    }
}
