//! Vector stand-ins for the SF Symbols the iOS views use.
//!
//! SF Symbols are Apple's and do not exist on Linux, and no icon font is bundled. Each icon
//! is a few strokes and fills painted into a square, in the color the caller passes.

use std::f32::consts::{PI, TAU};

use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, pos2, vec2};

/// The icons the ported views use, named after their SF Symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    /// `rectangle.stack.fill`: the WORKSPACES tab.
    RectangleStackFill,
    /// `terminal.fill`: the ACTIVE tab.
    TerminalFill,
    /// `bell.fill`: the INBOX tab.
    BellFill,
    /// `gearshape.fill`: the SETTINGS tab.
    GearshapeFill,
    /// `plus`.
    Plus,
    /// `minus`.
    Minus,
    /// `pencil`.
    Pencil,
    /// `xmark`.
    Xmark,
    /// `arrow.clockwise`.
    ArrowClockwise,
    /// `bell.badge`.
    BellBadge,
    /// `play.rectangle`.
    PlayRectangle,
    /// `checkmark.seal.fill`.
    CheckmarkSealFill,
    /// `chevron.left`.
    ChevronLeft,
    /// `sidebar.right`: the workspace drawer.
    SidebarRight,
}

/// Paints `icon` centered in `rect`.
///
/// `cutout` is the color behind the icon. Filled icons draw their inner detail (the `>_` of
/// the terminal, the hole of the gear) in it.
pub fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32, cutout: Color32) {
    let side = rect.width().min(rect.height());
    let r = Rect::from_center_size(rect.center(), vec2(side, side));
    let at = |x: f32, y: f32| pos2(r.left() + x * side, r.top() + y * side);
    let w = (side * 0.13).max(1.5);
    let stroke = Stroke::new(w, color);
    let thin = Stroke::new((side * 0.09).max(1.2), color);

    match icon {
        Icon::RectangleStackFill => {
            let body = Rect::from_min_max(at(0.08, 0.36), at(0.92, 0.94));
            painter.rect_filled(body, side * 0.12, color);
            painter.rect_filled(
                Rect::from_min_max(at(0.16, 0.22), at(0.84, 0.29)),
                side * 0.04,
                color,
            );
            painter.rect_filled(
                Rect::from_min_max(at(0.24, 0.08), at(0.76, 0.15)),
                side * 0.04,
                color,
            );
        }
        Icon::TerminalFill => {
            let body = Rect::from_min_max(at(0.04, 0.14), at(0.96, 0.86));
            painter.rect_filled(body, side * 0.14, color);
            let detail = Stroke::new((side * 0.09).max(1.2), cutout);
            painter.add(Shape::line(
                vec![at(0.22, 0.34), at(0.36, 0.46), at(0.22, 0.58)],
                detail,
            ));
            painter.line_segment([at(0.44, 0.62), at(0.64, 0.62)], detail);
        }
        Icon::BellFill | Icon::BellBadge => {
            let body = bell_outline(&at);
            if icon == Icon::BellFill {
                painter.add(Shape::convex_polygon(body, color, Stroke::NONE));
                painter.circle_filled(at(0.5, 0.88), side * 0.09, color);
            } else {
                painter.add(Shape::closed_line(body, thin));
                painter.circle_filled(at(0.5, 0.88), side * 0.07, color);
                painter.circle_filled(at(0.80, 0.20), side * 0.14, color);
            }
        }
        Icon::GearshapeFill => {
            let center = r.center();
            let teeth = 8;
            let outer = side * 0.48;
            let inner = side * 0.36;
            let mut points = Vec::with_capacity(teeth * 4);
            for i in 0..teeth {
                let base = TAU * (i as f32) / (teeth as f32);
                let half = TAU / (teeth as f32) / 4.0;
                for (angle, radius) in [
                    (base - half * 1.4, inner),
                    (base - half * 0.7, outer),
                    (base + half * 0.7, outer),
                    (base + half * 1.4, inner),
                ] {
                    points.push(center + vec2(angle.cos(), angle.sin()) * radius);
                }
            }
            painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
            painter.circle_filled(center, inner, color);
            painter.circle_filled(center, side * 0.15, cutout);
        }
        Icon::Plus => {
            painter.line_segment([at(0.5, 0.14), at(0.5, 0.86)], stroke);
            painter.line_segment([at(0.14, 0.5), at(0.86, 0.5)], stroke);
        }
        Icon::Minus => {
            painter.line_segment([at(0.14, 0.5), at(0.86, 0.5)], stroke);
        }
        Icon::Pencil => {
            painter.line_segment([at(0.22, 0.78), at(0.80, 0.20)], stroke);
            painter.add(Shape::convex_polygon(
                vec![at(0.10, 0.90), at(0.16, 0.72), at(0.28, 0.84)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Xmark => {
            painter.line_segment([at(0.2, 0.2), at(0.8, 0.8)], stroke);
            painter.line_segment([at(0.8, 0.2), at(0.2, 0.8)], stroke);
        }
        Icon::ArrowClockwise => {
            let center = r.center();
            let radius = side * 0.34;
            let start = -PI / 2.0 + 0.5;
            let end = start + TAU * 0.82;
            let steps = 24;
            let arc: Vec<Pos2> = (0..=steps)
                .map(|i| {
                    let a = start + (end - start) * (i as f32) / (steps as f32);
                    center + vec2(a.cos(), a.sin()) * radius
                })
                .collect();
            painter.add(Shape::line(arc, stroke));
            // Arrow head at the top, pointing clockwise.
            let tip = center + vec2(start.cos(), start.sin()) * radius;
            painter.add(Shape::convex_polygon(
                vec![
                    tip + vec2(side * 0.16, 0.0),
                    tip + vec2(-side * 0.08, -side * 0.16),
                    tip + vec2(-side * 0.08, side * 0.16),
                ],
                color,
                Stroke::NONE,
            ));
        }
        Icon::PlayRectangle => {
            let body = Rect::from_min_max(at(0.06, 0.18), at(0.94, 0.82));
            painter.rect_stroke(body, side * 0.12, thin, StrokeKind::Inside);
            painter.add(Shape::convex_polygon(
                vec![at(0.40, 0.34), at(0.66, 0.5), at(0.40, 0.66)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::CheckmarkSealFill => {
            let center = r.center();
            let bumps = 12;
            let points: Vec<Pos2> = (0..bumps * 2)
                .map(|i| {
                    let a = TAU * (i as f32) / ((bumps * 2) as f32);
                    let radius = if i % 2 == 0 { side * 0.48 } else { side * 0.41 };
                    center + vec2(a.cos(), a.sin()) * radius
                })
                .collect();
            painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
            painter.circle_filled(center, side * 0.41, color);
            painter.add(Shape::line(
                vec![at(0.30, 0.52), at(0.44, 0.66), at(0.70, 0.38)],
                Stroke::new((side * 0.1).max(1.2), cutout),
            ));
        }
        Icon::ChevronLeft => {
            painter.add(Shape::line(
                vec![at(0.62, 0.18), at(0.30, 0.5), at(0.62, 0.82)],
                stroke,
            ));
        }
        Icon::SidebarRight => {
            let body = Rect::from_min_max(at(0.06, 0.16), at(0.94, 0.84));
            painter.rect_stroke(body, side * 0.12, thin, StrokeKind::Inside);
            painter.line_segment([at(0.62, 0.16), at(0.62, 0.84)], thin);
            for y in [0.32, 0.44, 0.56] {
                painter.line_segment([at(0.72, y), at(0.84, y)], thin);
            }
        }
    }
}

/// The bell silhouette, clockwise from the top of the dome.
fn bell_outline(at: &impl Fn(f32, f32) -> Pos2) -> Vec<Pos2> {
    let mut points = Vec::new();
    // Dome: a half ellipse from the left shoulder over to the right shoulder.
    let steps = 12;
    for i in 0..=steps {
        let a = PI + PI * (i as f32) / (steps as f32);
        points.push(at(0.5 + 0.28 * a.cos(), 0.42 + 0.30 * a.sin()));
    }
    // Straight flanks down to the rim, so the polygon stays convex.
    points.push(at(0.88, 0.78));
    points.push(at(0.12, 0.78));
    points
}
