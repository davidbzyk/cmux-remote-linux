//! The Workspaces list, ported from `ios/CmuxRemote/Workspace/WorkspaceListView.swift`.

use eframe::egui::{
    self, CursorIcon, Frame, Margin, Rect, Role, Sense, StrokeKind, Ui, UiBuilder, Vec2,
    WidgetInfo, vec2,
};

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
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            Frame::new()
                .inner_margin(Margin {
                    left: 18,
                    right: 18,
                    top: 16,
                    // Content padding plus the floating tab bar.
                    bottom: clamp_i8(40.0 + bottom_inset),
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 18.0;
                    header(ui, vm, state);
                    search_bar(ui, state);
                    list(ui, vm, state, actions);
                    if let Some(error) = vm.workspace_activity.action_error.clone() {
                        error_banner(ui, &error);
                    }
                    if filtered(&vm.workspaces.workspaces, &state.search_text).is_empty() {
                        empty_state(ui);
                    }
                });
        });
    dialogs_ui(ui, vm, state, actions);
}

fn clamp_i8(v: f32) -> i8 {
    // Margins are small; anything larger saturates.
    #[allow(clippy::cast_possible_truncation)]
    let v = v.round().clamp(0.0, f32::from(i8::MAX)) as i8;
    v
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
        &FieldStyle {
            hint: "filter…".to_owned(),
            size: 14.0,
            height: 44.0,
            corner: theme::ROW_RADIUS,
            padding_x: 14,
            label: "Filter workspaces".to_owned(),
        },
        Some(("/", theme::ACCENT_GREEN)),
    );
}

fn list(ui: &mut Ui, vm: &mut ViewModel, state: &mut WorkspacesUi, actions: &mut Vec<UiAction>) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        widgets::rule(ui, Some("workspaces"));
        let rows: Vec<WorkspaceRow> = filtered(&vm.workspaces.workspaces, &state.search_text)
            .into_iter()
            .cloned()
            .collect();
        for workspace in rows {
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
            match workspace_card(ui, &workspace, &card) {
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
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::hover());
    let painter = ui.painter().clone();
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
    let main = Rect::from_min_max(
        egui::pos2(rect.left(), rect.top()),
        egui::pos2(rename_rect.left() - GAP, rect.bottom()),
    );

    let mut event = None;
    let main_response = ui
        .interact(
            main,
            ui.scope_id().with(("WorkspaceCard", &workspace.id)),
            Sense::click(),
        )
        .on_hover_cursor(CursorIcon::PointingHand);
    let name = workspace.name.clone();
    let selected = card.is_selected;
    main_response
        .widget_info(move || WidgetInfo::selected(Role::Button, true, selected, name.clone()));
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
    painter.rect_stroke(
        index_rect,
        theme::radius(theme::KEYCAP_RADIUS),
        theme::hairline(if card.is_selected {
            theme::ACCENT_GREEN
        } else {
            theme::DIVIDER
        }),
        StrokeKind::Inside,
    );
    widgets::display_mark(
        ui,
        index_rect.center(),
        &format!("{:02}", workspace.index + 1),
        13.0,
        accent,
    );

    // Trailing marks inside the row button: the arrow, then the badge, 14 pt apart.
    let mut trailing = main.right() - 0.0;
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
        trailing -= 14.0;
    }
    if card.unread_count > 0 {
        let size = widgets::badge_size(ui, card.unread_count);
        let badge = Rect::from_min_size(
            egui::pos2(trailing - size.x, inner.center().y - size.y / 2.0),
            size,
        );
        widgets::paint_badge(ui, badge, card.unread_count);
        let label = format!("{} unread notifications", card.unread_count);
        let shown = widgets::badge_text(card.unread_count);
        ui.interact(
            badge,
            ui.scope_id().with(("WorkspaceBadge", &workspace.id)),
            Sense::hover(),
        )
        .widget_info(move || {
            let mut info = WidgetInfo::labeled(Role::Label, true, label.clone());
            info.current_text_value = Some(shown.clone());
            info
        });
        trailing -= size.x + 14.0;
    }

    // Name and surface count.
    let text_left = index_rect.right() + 14.0;
    let text_width = (trailing - text_left).max(0.0);
    let name_galley = ui.fonts_mut(|f| {
        let mut job = egui::text::LayoutJob::simple_singleline(
            workspace.name.clone(),
            theme::mono_font(15.0, Weight::Medium),
            theme::INK,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(text_width);
        f.layout_job(job)
    });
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
    let block = name_galley.size().y + 4.0 + count_galley.size().y.max(surfaces_galley.size().y);
    let top = inner.center().y - block / 2.0;
    painter.galley(egui::pos2(text_left, top), name_galley.clone(), theme::INK);
    let second = top + name_galley.size().y + 4.0;
    painter.galley(
        egui::pos2(text_left, second),
        count_galley.clone(),
        theme::ACCENT_BLUE,
    );
    painter.galley(
        egui::pos2(text_left + count_galley.size().x + 6.0, second),
        surfaces_galley,
        theme::MUTED,
    );

    // Rename and close.
    let busy = card.is_renaming || card.is_closing;
    let rename = ui
        .scope_builder(UiBuilder::new().max_rect(rename_rect), |ui| {
            widgets::card_icon_button(
                ui,
                Icon::Pencil,
                &format!("Rename workspace {}", workspace.name),
                card.is_renaming,
                !busy,
            )
        })
        .inner;
    if rename.clicked() {
        event = Some(CardEvent::Rename);
    }
    let close = ui
        .scope_builder(UiBuilder::new().max_rect(close_rect), |ui| {
            widgets::card_icon_button(
                ui,
                Icon::Xmark,
                &format!("Close workspace {}", workspace.name),
                card.is_closing,
                !busy,
            )
        })
        .inner;
    if close.clicked() {
        event = Some(CardEvent::Close);
    }
    event
}

fn error_banner(ui: &mut Ui, error: &str) {
    Frame::new()
        .fill(theme::SURFACE)
        .stroke(theme::hairline(theme::ERROR_BORDER))
        .corner_radius(theme::radius(theme::ROW_RADIUS))
        .inner_margin(Margin::symmetric(12, 10))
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
                job.wrap.max_rows = 3;
                ui.label(job);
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
                "press F5 to refresh; check relay connection",
                11.0,
                Weight::Regular,
            )
            .color(theme::MUTED),
        );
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
