//! The ACTIVE tab until M4 ports `WorkspaceView.swift`.
//!
//! It draws the first row of `terminalHeader`: back, the workspace pill, and the button that
//! opens the surface drawer. The battery badge, the artifact control, the surface chips, and
//! the terminal itself arrive in M4.

use eframe::egui::{
    self, Align2, CursorIcon, Frame, Margin, Rect, Role, Sense, StrokeKind, Ui, WidgetInfo, vec2,
};

use crate::icons::Icon;
use crate::theme::{self, Weight};
use crate::view_model::ViewModel;
use crate::widgets;

/// What the header asks the shell to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveEvent {
    /// Go back to Workspaces (`onBack`).
    Back,
    /// Open the surface drawer (`showDrawer = true`).
    OpenDrawer,
}

/// `currentWorkspace`: the selected workspace, if it still exists.
fn current_name(vm: &ViewModel) -> Option<&str> {
    let id = vm.workspaces.selected_id.as_deref()?;
    vm.workspaces
        .workspaces
        .iter()
        .find(|w| w.id == id)
        .map(|w| w.name.as_str())
}

/// Draws the header and the M4 placeholder.
pub fn show(ui: &mut Ui, vm: &ViewModel) -> Option<ActiveEvent> {
    // `WorkspaceSurroundStyle.physicalBlack`.
    ui.painter()
        .rect_filled(ui.max_rect(), 0.0, theme::TERMINAL_VIEWPORT_BG);
    let mut event = None;
    Frame::new()
        .inner_margin(Margin {
            left: 18,
            right: 18,
            top: 12,
            bottom: 0,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if widgets::header_square(ui, Icon::ChevronLeft, "Back").clicked() {
                    event = Some(ActiveEvent::Back);
                }
                let pill_width = ui.available_width() - 40.0 - 8.0;
                if workspace_pill(ui, vm, pill_width) {
                    event = Some(ActiveEvent::Back);
                }
                if widgets::header_square(ui, Icon::SquareGrid2x2, "Surfaces").clicked() {
                    event = Some(ActiveEvent::OpenDrawer);
                }
            });
            ui.add_space(48.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    theme::display("[ terminal view arrives in M4 ]", 13.0).color(theme::MUTED),
                );
            });
        });
    event
}

/// The pill between the header squares: `●`, the workspace name, `DEMO` in demo mode, and
/// a `×` that also goes back. Returns true when the `×` was clicked.
fn workspace_pill(ui: &mut Ui, vm: &ViewModel, width: f32) -> bool {
    let (rect, _) = ui.allocate_exact_size(vec2(width.max(0.0), 40.0), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect_filled(
        rect,
        theme::radius(theme::KEYCAP_RADIUS),
        theme::SURFACE_SUNKEN,
    );
    painter.rect_stroke(
        rect,
        theme::radius(theme::KEYCAP_RADIUS),
        theme::hairline(theme::DIVIDER),
        StrokeKind::Inside,
    );
    let demo = vm.settings.demo_mode;
    let inner = rect.shrink2(vec2(12.0, 0.0));
    let y = inner.center().y;

    let close =
        ui.fonts_mut(|f| f.layout_no_wrap("×".to_owned(), theme::display_font(16.0), theme::MUTED));
    let close_rect = Rect::from_min_size(
        egui::pos2(inner.right() - close.size().x, y - close.size().y / 2.0),
        close.size(),
    );
    painter.galley(close_rect.min, close, theme::MUTED);
    let close_response = ui
        .interact(close_rect, ui.scope_id().with("pill-close"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    close_response.widget_info(|| WidgetInfo::labeled(Role::Label, true, "×"));

    let dot_color = if demo {
        theme::ACCENT_YELLOW
    } else {
        theme::ACCENT_GREEN
    };
    let dot =
        ui.fonts_mut(|f| f.layout_no_wrap("●".to_owned(), theme::display_font(11.0), dot_color));
    let mut x = inner.left();
    painter.galley(
        egui::pos2(x, y - dot.size().y / 2.0),
        dot.clone(),
        dot_color,
    );
    x += dot.size().x + 8.0;

    // `DEMO`: display 9 on yellow, 5 by 2 pt padding, 3 pt corners.
    let badge = demo.then(|| {
        ui.fonts_mut(|f| {
            f.layout_no_wrap("DEMO".to_owned(), theme::display_font(9.0), theme::CANVAS)
        })
    });
    let badge_width = badge.as_ref().map_or(0.0, |g| g.size().x + 10.0 + 8.0);
    // `Spacer()` keeps its 8 pt minimum, with the 8 pt spacing on each side.
    let name_max = (close_rect.left() - 8.0 - 8.0 - 8.0 - badge_width - x).max(0.0);
    let name = current_name(vm).unwrap_or("no workspace").to_owned();
    let name_galley = ui.fonts_mut(|f| {
        let mut job = egui::text::LayoutJob::simple_singleline(
            name.clone(),
            theme::mono_font(13.0, Weight::Medium),
            theme::INK,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(name_max);
        f.layout_job(job)
    });
    let name_rect = Rect::from_min_size(
        egui::pos2(x, y - name_galley.size().y / 2.0),
        name_galley.size(),
    );
    painter.galley(name_rect.min, name_galley.clone(), theme::INK);
    ui.interact(name_rect, ui.scope_id().with("pill-name"), Sense::hover())
        .widget_info(move || WidgetInfo::labeled(Role::Label, true, name.clone()));
    x += name_galley.size().x + 8.0;

    if let Some(galley) = badge {
        let badge_rect = Rect::from_min_size(
            egui::pos2(x, y - (galley.size().y + 4.0) / 2.0),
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
        ui.interact(badge_rect, ui.scope_id().with("pill-demo"), Sense::hover())
            .widget_info(|| WidgetInfo::labeled(Role::Label, true, "Demo mode active"));
    }
    close_response.clicked()
}
