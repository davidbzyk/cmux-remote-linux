//! The surface drawer, ported from `ios/CmuxRemote/Workspace/WorkspaceDrawer.swift` and the
//! `.sheet(isPresented: $showDrawer)` that presents it in `WorkspaceView.swift`.
//!
//! iOS presents it as a sheet with `.presentationDetents([.medium, .large])` and the inline
//! navigation title "surfaces". In a compact window the sheet rises from the bottom to half
//! the height and can be dragged by its title bar to full height or away. In a regular
//! window it is a centered form sheet, as on iPad, where detents do not apply.

use eframe::egui::{
    self, Align2, CornerRadius, CursorIcon, Frame, Id, Margin, Order, Rect, Role, Sense,
    StrokeKind, Ui, WidgetInfo, vec2,
};

use crate::anim::Spring;
use crate::layout::SizeClass;
use crate::theme::{self, SystemWeight, Weight};
use crate::view_model::{UiAction, WorkspacesState};
use crate::widgets;

/// Presentation and detent changes. UIKit does not publish its sheet curve; this is a
/// critically damped spring of about the same length.
pub const SHEET_SPRING: Spring = Spring {
    response: 0.42,
    damping_fraction: 1.0,
};
/// Height of a navigation bar in a sheet.
pub const NAV_BAR_HEIGHT: f32 = 56.0;
/// Gap above a sheet at the large detent.
pub const LARGE_TOP_GAP: f32 = 10.0;
/// Corner radius of a sheet.
pub const CORNER_RADIUS: u8 = 10;
/// Size of an iPad form sheet.
pub const FORM_SHEET_SIZE: egui::Vec2 = vec2(540.0, 620.0);
/// The sheet's grabber: a 36 by 5 pt capsule, 5 pt below the top edge.
const GRABBER_SIZE: egui::Vec2 = vec2(36.0, 5.0);
const GRABBER_TOP: f32 = 5.0;
/// How far below the medium detent a drag must end to dismiss the sheet.
const DISMISS_DRAG: f32 = 80.0;

/// The detents of `.presentationDetents([.medium, .large])`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detent {
    /// Half the window height. The sheet opens here.
    Medium,
    /// The full window height, less a small gap.
    Large,
}

/// A running move of the sheet's top edge.
#[derive(Debug, Clone, Copy)]
struct Motion {
    from: f32,
    started: f64,
}

/// The sheet's state between frames.
#[derive(Debug, Clone)]
pub struct Sheet {
    detent: Detent,
    /// The top edge the sheet is moving to or resting at; `None` until the first frame.
    top: Option<f32>,
    motion: Option<Motion>,
    /// Pointer y and sheet top when a title bar drag began.
    drag: Option<(f32, f32)>,
    closing: bool,
}

impl Default for Sheet {
    fn default() -> Self {
        Self {
            detent: Detent::Medium,
            top: None,
            motion: None,
            drag: None,
            closing: false,
        }
    }
}

impl Sheet {
    /// The current detent.
    pub fn detent(&self) -> Detent {
        self.detent
    }

    /// Whether the sheet is sliding away.
    pub fn is_closing(&self) -> bool {
        self.closing
    }
}

/// What happened in the drawer this frame.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DrawerOutput {
    /// A surface was picked (`onPick`). The sheet starts to slide away.
    pub picked: Option<UiAction>,
    /// The sheet has slid away; stop drawing it.
    pub finished: bool,
}

/// Where the sheet sits in `screen` at rest.
fn resting_rect(screen: Rect, size_class: SizeClass, detent: Detent) -> Rect {
    match size_class {
        SizeClass::Compact => {
            let top = match detent {
                Detent::Medium => screen.top() + screen.height() / 2.0,
                Detent::Large => screen.top() + LARGE_TOP_GAP,
            };
            Rect::from_min_max(egui::pos2(screen.left(), top), screen.max)
        }
        SizeClass::Regular => {
            let size = FORM_SHEET_SIZE.min(screen.size() - vec2(40.0, 40.0));
            Rect::from_center_size(screen.center(), size)
        }
    }
}

/// Draws the sheet over `screen`.
pub fn show(ui: &mut Ui, screen: Rect, state: &WorkspacesState, sheet: &mut Sheet) -> DrawerOutput {
    let ctx = ui.ctx().clone();
    let now = ctx.input(|i| i.time);
    let size_class = SizeClass::from_width(screen.width());
    let mut output = DrawerOutput::default();

    let rest = resting_rect(screen, size_class, sheet.detent);
    let target = if sheet.closing {
        screen.bottom()
    } else {
        rest.top()
    };
    let previous = *sheet.top.get_or_insert_with(|| {
        // Presenting: rise from below the window.
        sheet.motion = Some(Motion {
            from: screen.bottom(),
            started: now,
        });
        target
    });
    if previous != target {
        let from = current_top(sheet, previous, now);
        sheet.motion = Some(Motion { from, started: now });
        sheet.top = Some(target);
    }
    let mut top = current_top(sheet, target, now);
    if let Some(motion) = sheet.motion
        && now - motion.started >= SHEET_SPRING.settle_time()
    {
        sheet.motion = None;
        top = target;
        if sheet.closing {
            output.finished = true;
            return output;
        }
    }
    if let Some((pointer_y, top_at_press)) = sheet.drag
        && let Some(pos) = ctx.input(|i| i.pointer.interact_pos())
    {
        let min_top = resting_rect(screen, size_class, Detent::Large).top();
        top = (top_at_press + pos.y - pointer_y).max(min_top);
    }
    if sheet.motion.is_some() || sheet.drag.is_some() {
        ctx.request_repaint();
    }

    // How far the sheet is up, for the dimming.
    let travel = (screen.bottom() - rest.top()).max(1.0);
    let shown = ((screen.bottom() - top) / travel).clamp(0.0, 1.0);
    let backdrop = egui::Area::new(Id::unique("SurfaceSheetBackdrop"))
        .order(Order::Middle)
        .fixed_pos(screen.min)
        .show(&ctx, |ui| {
            let (rect, response) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter()
                .rect_filled(rect, 0.0, theme::BACKDROP.gamma_multiply(shown));
            response
        });
    let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    if !sheet.closing && (backdrop.inner.clicked() || escape) {
        sheet.closing = true;
    }

    let panel = Rect::from_min_size(egui::pos2(rest.left(), top), rest.size());
    let corners = match size_class {
        SizeClass::Compact => CornerRadius {
            nw: CORNER_RADIUS,
            ne: CORNER_RADIUS,
            sw: 0,
            se: 0,
        },
        SizeClass::Regular => CornerRadius::same(CORNER_RADIUS),
    };
    egui::Area::new(Id::unique("SurfaceSheet"))
        .order(Order::Foreground)
        .fixed_pos(panel.min)
        .show(&ctx, |ui| {
            ui.set_min_size(panel.size());
            ui.set_max_size(panel.size());
            ui.painter().rect_filled(panel, corners, theme::CANVAS);

            // Inline navigation title; the bar is also the drag handle.
            let bar = Rect::from_min_size(panel.min, vec2(panel.width(), NAV_BAR_HEIGHT));
            if size_class == SizeClass::Compact {
                // A sheet with more than one detent shows the grabber
                // (`.presentationDragIndicator(.automatic)`).
                let grabber = Rect::from_center_size(
                    egui::pos2(
                        panel.center().x,
                        panel.top() + GRABBER_TOP + GRABBER_SIZE.y / 2.0,
                    ),
                    GRABBER_SIZE,
                );
                ui.painter().rect_filled(
                    grabber,
                    CornerRadius::same(3),
                    theme::SYSTEM_TERTIARY_LABEL,
                );
            }
            ui.painter().text(
                bar.center(),
                Align2::CENTER_CENTER,
                "surfaces",
                theme::system_font(17.0, SystemWeight::Semibold),
                theme::SYSTEM_LABEL,
            );
            if size_class == SizeClass::Compact && !sheet.closing {
                let handle = ui.interact(bar, Id::unique("SurfaceSheetHandle"), Sense::drag());
                if handle.drag_started()
                    && let Some(pos) = handle.interact_pointer_pos()
                {
                    sheet.drag = Some((pos.y, top));
                    sheet.motion = None;
                }
                if handle.drag_stopped() {
                    sheet.drag = None;
                    let medium = resting_rect(screen, size_class, Detent::Medium).top();
                    let large = resting_rect(screen, size_class, Detent::Large).top();
                    if top > medium + DISMISS_DRAG {
                        sheet.closing = true;
                    } else {
                        sheet.detent = if (top - large).abs() < (top - medium).abs() {
                            Detent::Large
                        } else {
                            Detent::Medium
                        };
                    }
                    // Move on from where the drag left the sheet.
                    sheet.motion = Some(Motion {
                        from: top,
                        started: now,
                    });
                    sheet.top = Some(if sheet.closing {
                        screen.bottom()
                    } else {
                        resting_rect(screen, size_class, sheet.detent).top()
                    });
                }
            }

            let body = Rect::from_min_max(egui::pos2(panel.left(), bar.bottom()), panel.max);
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body));
            child.set_clip_rect(body.intersect(screen));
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
                                    if surface_button(ui, &surface.title).clicked()
                                        && !sheet.closing
                                    {
                                        output.picked = Some(UiAction::PickSurface {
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
    if output.picked.is_some() {
        // `showDrawer = false`.
        sheet.closing = true;
    }
    output
}

/// The sheet's top edge at `now`, given where it is heading.
fn current_top(sheet: &Sheet, target: f32, now: f64) -> f32 {
    match sheet.motion {
        None => target,
        Some(motion) => {
            // Spring progress, narrowed to f32 for drawing.
            #[allow(clippy::cast_possible_truncation)]
            let p = SHEET_SPRING.value(now - motion.started) as f32;
            motion.from + (target - motion.from) * p
        }
    }
}

/// One surface row: `HStack(spacing: 10) { ▶; title; Spacer() }` on a surface panel with
/// 12 by 10 pt padding. The title has no line limit, so a long one wraps, as in Swift.
fn surface_button(ui: &mut Ui, title: &str) -> egui::Response {
    const PAD_X: f32 = 12.0;
    const PAD_Y: f32 = 10.0;
    const SPACING: f32 = 10.0;
    /// The default minimum length of a `Spacer()`.
    const SPACER_MIN: f32 = 8.0;
    let width = ui.available_width();
    let marker = ui.fonts_mut(|f| {
        f.layout_no_wrap(
            "▶".to_owned(),
            theme::display_font(11.0),
            theme::ACCENT_GREEN,
        )
    });
    let title_width =
        (width - 2.0 * PAD_X - marker.size().x - SPACING - SPACING - SPACER_MIN).max(0.0);
    let title_galley = ui.fonts_mut(|f| {
        f.layout(
            title.to_owned(),
            theme::mono_font(14.0, Weight::Medium),
            theme::INK,
            title_width,
        )
    });
    let height = title_galley.size().y.max(marker.size().y) + 2.0 * PAD_Y;
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let label = title.to_owned();
    response.widget_info(move || WidgetInfo::labeled(Role::Button, true, label.clone()));
    let painter = ui.painter();
    painter.rect_filled(rect, theme::radius(theme::KEYCAP_RADIUS), theme::SURFACE);
    painter.rect_stroke(
        rect,
        theme::radius(theme::KEYCAP_RADIUS),
        theme::hairline(theme::DIVIDER),
        StrokeKind::Inside,
    );
    let y = rect.center().y;
    painter.galley(
        egui::pos2(rect.left() + PAD_X, y - marker.size().y / 2.0),
        marker.clone(),
        theme::ACCENT_GREEN,
    );
    painter.galley(
        egui::pos2(
            rect.left() + PAD_X + marker.size().x + SPACING,
            y - title_galley.size().y / 2.0,
        ),
        title_galley,
        theme::INK,
    );
    response.on_hover_cursor(CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detents_follow_the_size_class() {
        let phone = Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 860.0));
        assert_eq!(
            resting_rect(phone, SizeClass::Compact, Detent::Medium).top(),
            430.0
        );
        assert_eq!(
            resting_rect(phone, SizeClass::Compact, Detent::Large).top(),
            10.0
        );
        let pad = Rect::from_min_size(egui::Pos2::ZERO, vec2(1200.0, 860.0));
        let form = resting_rect(pad, SizeClass::Regular, Detent::Medium);
        assert_eq!(form.size(), FORM_SHEET_SIZE);
        assert_eq!(form.center(), pad.center());
    }
}
