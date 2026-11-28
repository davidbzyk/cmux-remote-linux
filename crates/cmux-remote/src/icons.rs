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
    /// `square.grid.2x2`: opens the surface drawer from ACTIVE.
    SquareGrid2x2,
    /// `keyboard.chevron.compact.down`: leaves the input fields.
    KeyboardChevronCompactDown,
    /// `delete.left`: sends backspace.
    DeleteLeft,
    /// `doc.on.clipboard`: pastes into the command field.
    DocOnClipboard,
    /// `return`: sends the command.
    Return,
    /// `arrow.down.to.line`: scrolls the terminal to the bottom.
    ArrowDownToLine,
    /// `doc.on.doc`: copies the terminal selection.
    DocOnDoc,
    /// `battery.100.bolt`: the Mac is charging.
    Battery100Bolt,
    /// `battery.100`.
    Battery100,
    /// `battery.50`.
    Battery50,
    /// `battery.25`.
    Battery25,
    /// `battery.0`: no reading.
    Battery0,
}

/// Paints `icon` centered in `rect`.
///
/// `cutout` is the color behind the icon. Filled icons draw their inner detail (the `>_` of
/// the terminal, the hole of the gear) in it.
pub fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32, cutout: Color32) {
    let side = rect.width().min(rect.height());
    let square = Rect::from_center_size(rect.center(), vec2(side, side));
    let at = |x: f32, y: f32| pos2(square.left() + x * side, square.top() + y * side);
    let stroke = Stroke::new((side * 0.13).max(1.5), color);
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
            let center = square.center();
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
            let center = square.center();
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
            let center = square.center();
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
        Icon::SquareGrid2x2 => {
            for (x, y) in [(0.08, 0.08), (0.56, 0.08), (0.08, 0.56), (0.56, 0.56)] {
                let cell = Rect::from_min_max(at(x, y), at(x + 0.36, y + 0.36));
                painter.rect_stroke(cell, side * 0.08, thin, StrokeKind::Inside);
            }
        }
        Icon::KeyboardChevronCompactDown => {
            let body = Rect::from_min_max(at(0.06, 0.14), at(0.94, 0.62));
            painter.rect_stroke(body, side * 0.08, thin, StrokeKind::Inside);
            for (x, y) in [(0.24, 0.30), (0.42, 0.30), (0.60, 0.30), (0.78, 0.30)] {
                painter.circle_filled(at(x, y), side * 0.035, color);
            }
            painter.line_segment([at(0.30, 0.47), at(0.70, 0.47)], thin);
            painter.add(Shape::line(
                vec![at(0.36, 0.74), at(0.5, 0.86), at(0.64, 0.74)],
                thin,
            ));
        }
        Icon::DeleteLeft => {
            let outline = vec![
                at(0.04, 0.5),
                at(0.30, 0.20),
                at(0.94, 0.20),
                at(0.94, 0.80),
                at(0.30, 0.80),
            ];
            painter.add(Shape::closed_line(outline, thin));
            painter.line_segment([at(0.48, 0.36), at(0.76, 0.64)], thin);
            painter.line_segment([at(0.76, 0.36), at(0.48, 0.64)], thin);
        }
        Icon::DocOnClipboard => {
            let board = Rect::from_min_max(at(0.18, 0.14), at(0.82, 0.94));
            painter.rect_stroke(board, side * 0.08, thin, StrokeKind::Inside);
            painter.rect_filled(
                Rect::from_min_max(at(0.36, 0.06), at(0.64, 0.22)),
                side * 0.04,
                color,
            );
            for y in [0.44, 0.60, 0.76] {
                painter.line_segment([at(0.32, y), at(0.68, y)], thin);
            }
        }
        Icon::Return => {
            painter.add(Shape::line(
                vec![at(0.84, 0.16), at(0.84, 0.62), at(0.22, 0.62)],
                stroke,
            ));
            painter.add(Shape::line(
                vec![at(0.40, 0.44), at(0.20, 0.62), at(0.40, 0.80)],
                stroke,
            ));
        }
        Icon::ArrowDownToLine => {
            painter.line_segment([at(0.5, 0.10), at(0.5, 0.66)], stroke);
            painter.add(Shape::line(
                vec![at(0.26, 0.44), at(0.5, 0.68), at(0.74, 0.44)],
                stroke,
            ));
            painter.line_segment([at(0.16, 0.88), at(0.84, 0.88)], stroke);
        }
        Icon::DocOnDoc => {
            let back = Rect::from_min_max(at(0.12, 0.08), at(0.62, 0.66));
            painter.rect_stroke(back, side * 0.08, thin, StrokeKind::Inside);
            let front = Rect::from_min_max(at(0.38, 0.34), at(0.88, 0.92));
            painter.rect_filled(front, side * 0.08, cutout);
            painter.rect_stroke(front, side * 0.08, thin, StrokeKind::Inside);
        }
        Icon::Battery100Bolt
        | Icon::Battery100
        | Icon::Battery50
        | Icon::Battery25
        | Icon::Battery0 => {
            let body = Rect::from_min_max(at(0.02, 0.26), at(0.86, 0.74));
            painter.rect_stroke(body, side * 0.10, thin, StrokeKind::Inside);
            painter.rect_filled(
                Rect::from_min_max(at(0.89, 0.40), at(0.98, 0.60)),
                side * 0.03,
                color,
            );
            let level = match icon {
                Icon::Battery100Bolt | Icon::Battery100 => 1.0,
                Icon::Battery50 => 0.5,
                Icon::Battery25 => 0.25,
                _ => 0.0,
            };
            if level > 0.0 {
                let inner = body.shrink(side * 0.12);
                let fill =
                    Rect::from_min_size(inner.min, vec2(inner.width() * level, inner.height()));
                painter.rect_filled(fill, side * 0.04, color);
            }
            if icon == Icon::Battery100Bolt {
                painter.add(Shape::convex_polygon(
                    vec![at(0.50, 0.30), at(0.30, 0.54), at(0.46, 0.54)],
                    cutout,
                    Stroke::NONE,
                ));
                painter.add(Shape::convex_polygon(
                    vec![at(0.40, 0.70), at(0.58, 0.46), at(0.42, 0.46)],
                    cutout,
                    Stroke::NONE,
                ));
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
