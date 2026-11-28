//! The surface drawer, ported from `ios/CmuxRemote/Workspace/WorkspaceDrawer.swift`.
//!
//! iOS shows it as a sheet with the inline title "surfaces". Here it slides over the right
//! side of the window, above a dimmed backdrop.

use eframe::egui::{
    self, Align2, CursorIcon, Frame, Id, Margin, Order, Rect, Role, Sense, StrokeKind, Ui,
    WidgetInfo, vec2,
};

use crate::layout::SizeClass;
use crate::theme::{self, Weight};
use crate::view_model::{UiAction, WorkspacesState};
use crate::widgets;

/// Width of the drawer in a regular window. A compact window gives it the full width.
pub const WIDTH: f32 = 380.0;

/// What happened in the drawer this frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DrawerEvent {
    /// Still open.
    Open,
    /// Dismissed with Escape or a click on the backdrop.
    Dismissed,
    /// A surface was picked.
    Picked(UiAction),
}

/// Draws the drawer over `screen`.
pub fn show(ui: &mut Ui, screen: Rect, state: &WorkspacesState) -> DrawerEvent {
    let ctx = ui.ctx().clone();
    let mut event = DrawerEvent::Open;

    let backdrop = egui::Area::new(Id::unique("SurfaceDrawerBackdrop"))
        .order(Order::Middle)
        .fixed_pos(screen.min)
        .show(&ctx, |ui| {
            let (rect, response) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(rect, 0.0, theme::BACKDROP);
            response
        });
    if backdrop.inner.clicked() || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        event = DrawerEvent::Dismissed;
    }

    let width = match SizeClass::from_width(screen.width()) {
        SizeClass::Compact => screen.width(),
        SizeClass::Regular => WIDTH,
    };
    let panel = Rect::from_min_max(egui::pos2(screen.right() - width, screen.top()), screen.max);
    egui::Area::new(Id::unique("SurfaceDrawer"))
        .order(Order::Foreground)
        .fixed_pos(panel.min)
        .show(&ctx, |ui| {
            ui.set_min_size(panel.size());
            ui.set_max_size(panel.size());
            ui.painter().rect_filled(panel, 0.0, theme::CANVAS);
            ui.painter().line_segment(
                [panel.left_top(), panel.left_bottom()],
                theme::hairline(theme::DIVIDER),
            );
            // Inline navigation title.
            let title_rect = Rect::from_min_size(panel.min, vec2(width, 44.0));
            ui.painter().text(
                title_rect.center(),
                Align2::CENTER_CENTER,
                "surfaces",
                theme::mono_font(15.0, Weight::Bold),
                theme::INK,
            );
            let body = Rect::from_min_max(egui::pos2(panel.left(), title_rect.bottom()), panel.max);
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body));
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(&mut child, |ui| {
                    Frame::new().inner_margin(Margin::same(18)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 16.0;
                        for workspace in &state.workspaces {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 8.0;
                                widgets::rule(ui, Some(&workspace.name));
                                for surface in state.surfaces(&workspace.id) {
                                    if surface_button(ui, &surface.title, &surface.id).clicked() {
                                        event = DrawerEvent::Picked(UiAction::PickSurface {
                                            workspace_id: workspace.id.clone(),
                                            surface_id: surface.id.clone(),
                                        });
                                    }
                                }
                            });
                        }
                    });
                });
        });
    event
}

fn surface_button(ui: &mut Ui, title: &str, id: &str) -> egui::Response {
    let width = ui.available_width();
    let title_galley = ui.fonts_mut(|f| {
        let mut job = egui::text::LayoutJob::simple_singleline(
            title.to_owned(),
            theme::mono_font(14.0, Weight::Medium),
            theme::INK,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width((width - 48.0).max(0.0));
        f.layout_job(job)
    });
    let height = title_galley.size().y + 20.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let label = title.to_owned();
    response.widget_info(move || WidgetInfo::labeled(Role::Button, true, label.clone()));
    let painter = ui.painter();
    let fill = if response.is_pointer_button_down_on() {
        theme::SURFACE_RAISED
    } else {
        theme::SURFACE
    };
    painter.rect_filled(rect, theme::radius(theme::KEYCAP_RADIUS), fill);
    painter.rect_stroke(
        rect,
        theme::radius(theme::KEYCAP_RADIUS),
        theme::hairline(theme::DIVIDER),
        StrokeKind::Inside,
    );
    let marker = ui.fonts_mut(|f| {
        f.layout_no_wrap(
            "▶".to_owned(),
            theme::display_font(11.0),
            theme::ACCENT_GREEN,
        )
    });
    let y = rect.center().y;
    painter.galley(
        egui::pos2(rect.left() + 12.0, y - marker.size().y / 2.0),
        marker.clone(),
        theme::ACCENT_GREEN,
    );
    painter.galley(
        egui::pos2(
            rect.left() + 12.0 + marker.size().x + 10.0,
            y - title_galley.size().y / 2.0,
        ),
        title_galley,
        theme::INK,
    );
    let _ = id;
    response.on_hover_cursor(CursorIcon::PointingHand)
}
