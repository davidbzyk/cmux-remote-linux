//! Shared controls, ported from the styles in `CmuxTheme.swift` and the private helpers of
//! the iOS views (`CmuxRule`, the bracketed action buttons, the icon buttons, and the unread
//! badge).

use eframe::egui::{
    self, Align2, Color32, CursorIcon, Frame, Margin, Rect, Response, RichText, Role, Sense,
    Spinner, Stroke, StrokeKind, TextEdit, Ui, Vec2, WidgetInfo, text::LayoutJob, vec2,
};

use crate::icons::{self, Icon};
use crate::theme::{self, Weight};

/// The default minimum length of a `Spacer()`: the default spacing, 8 pt.
pub const SPACER_MIN: f32 = 8.0;

/// Padding of the Workspaces and Settings screens: 18 pt at the sides, 16 pt at the top, and
/// 40 pt at the bottom.
pub const PAGE_MARGIN: Margin = Margin {
    left: 18,
    right: 18,
    top: 16,
    bottom: 40,
};

/// Gives a custom-painted control an accessible role and label. egui reads the label only when
/// accessibility or a debug view asks for it, or on a click or focus event.
pub fn describe(response: &Response, kind: Role, label: &str, enabled: bool) {
    response.widget_info(|| WidgetInfo::labeled(kind, enabled, label));
}

/// Gives a widget the identifier the iOS view sets with `.accessibilityIdentifier`, so UI
/// tests can find it by the same name. AccessKit carries it as the node's author id.
pub fn accessibility_identifier(response: &Response, identifier: &'static str) {
    response
        .ctx
        .accesskit_node_builder(response.id, |node| node.set_author_id(identifier));
}

/// Gives a widget the value the iOS view sets with `.accessibilityValue`. `value` runs only
/// while an accessibility client is connected, so a costly value is not built every frame.
pub fn accessibility_value(response: &Response, value: impl FnOnce() -> String) {
    response
        .ctx
        .accesskit_node_builder(response.id, |node| node.set_value(value()));
}

/// Lays out one line of text that is cut with `…` when it is wider than `max_width`, the way
/// SwiftUI's `lineLimit(1)` truncates.
fn one_line(
    ui: &Ui,
    text: RichText,
    color: Color32,
    max_width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = LayoutJob::default();
    text.color(color).append_to(
        &mut job,
        ui.style(),
        egui::FontSelection::Default,
        egui::Align::LEFT,
    );
    job.wrap = egui::text::TextWrapping {
        max_width: max_width.max(0.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    ui.fonts_mut(|f| f.layout_job(job))
}

/// `CmuxRule`: a horizontal rule of `═` glyphs, with an optional upper-case title between
/// two segments, e.g. `══ WORKSPACES ══`.
///
/// Each segment holds `max(1, width / 7)` glyphs and is cut with `…` when they overflow, as
/// in the iOS app.
pub fn rule(ui: &mut Ui, title: Option<&str>) {
    const HEIGHT: f32 = 14.0;
    const GAP: f32 = 8.0;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let title_galley = title.map(|t| {
        one_line(
            ui,
            theme::display(t.to_uppercase(), 11.0),
            theme::MUTED,
            width,
        )
    });
    let title_width = title_galley.as_ref().map_or(0.0, |g| g.size().x);
    let gaps = if title_galley.is_some() {
        2.0 * GAP
    } else {
        0.0
    };
    let segment_width = if title_galley.is_some() {
        ((width - title_width - gaps) / 2.0).max(0.0)
    } else {
        width
    };

    let painter = ui.painter_at(rect);
    let segment = |x: f32| {
        // Truncation to whole glyphs is the point here.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let count = ((segment_width / 7.0) as usize).max(1);
        let galley = one_line(
            ui,
            theme::display("═".repeat(count), 11.0),
            theme::DIVIDER,
            segment_width,
        );
        let y = rect.center().y - galley.size().y / 2.0;
        painter.galley(egui::pos2(x, y), galley, theme::DIVIDER);
    };
    segment(rect.left());
    if let Some(galley) = title_galley {
        let x = rect.left() + segment_width + GAP;
        let y = rect.center().y - galley.size().y / 2.0;
        painter.galley(egui::pos2(x, y), galley, theme::MUTED);
        segment(x + title_width + GAP);
    }
}

/// A Settings section: a rule with `title` over the content, on a hairline-bordered panel.
pub fn section<R>(ui: &mut Ui, title: &str, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
    panel_frame(theme::SECTION_RADIUS)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 12.0;
            rule(ui, Some(title));
            add_contents(ui)
        })
        .inner
}

/// The hairline width as a margin, in whole points.
const HAIRLINE_MARGIN: i8 = 1;

/// A frame with a hairline border drawn inside its `padding`, as SwiftUI draws
/// `.padding(p).overlay(RoundedRectangle(…).strokeBorder(…, lineWidth: 1))`: the content sits
/// `padding` from the outer edge. egui adds the stroke outside the inner margin, so the margin
/// is the padding less the hairline. A zero padding gives a negative margin, which draws the
/// border over the content's outer point, like `.frame(…).overlay(strokeBorder)`.
pub fn bordered_frame(fill: Color32, border: Color32, corner: u8, padding: Margin) -> Frame {
    Frame::new()
        .fill(fill)
        .stroke(theme::hairline(border))
        .corner_radius(theme::radius(corner))
        .inner_margin(Margin {
            left: padding.left - HAIRLINE_MARGIN,
            right: padding.right - HAIRLINE_MARGIN,
            top: padding.top - HAIRLINE_MARGIN,
            bottom: padding.bottom - HAIRLINE_MARGIN,
        })
}

/// A surface panel with a hairline border, 14 pt padding, and the given corner radius.
pub fn panel_frame(corner: u8) -> Frame {
    bordered_frame(theme::SURFACE, theme::DIVIDER, corner, Margin::same(14))
}

/// Paints a filled box with its hairline border drawn inside the rectangle, as the keycaps,
/// chips, and panels of the ACTIVE view are drawn.
pub fn paint_bordered(
    painter: &egui::Painter,
    rect: Rect,
    corner: egui::CornerRadius,
    fill: Color32,
    border: Color32,
) {
    painter.rect_filled(rect, corner, fill);
    painter.rect_stroke(rect, corner, theme::hairline(border), StrokeKind::Inside);
}

/// Colors of a full-width bracketed action button.
#[derive(Debug, Clone, Copy)]
pub struct ButtonColors {
    /// Background.
    pub fill: Color32,
    /// Icon and label.
    pub foreground: Color32,
    /// Border, if any.
    pub border: Option<Color32>,
}

impl ButtonColors {
    /// A filled button: canvas-colored text on `fill`.
    pub fn filled(fill: Color32) -> Self {
        Self {
            fill,
            foreground: theme::CANVAS,
            border: None,
        }
    }
}

/// A full-width action button such as `[ SAVE AND RECONNECT ]`: icon and display label,
/// centered, at least 36 pt tall, with 6 pt corners.
pub fn action_button(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    colors: ButtonColors,
    enabled: bool,
) -> Response {
    let width = ui.available_width();
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(width, 36.0), sense);
    describe(&response, Role::Button, label, enabled);
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let opacity = if !enabled {
            0.5
        } else if response.is_pointer_button_down_on() {
            0.75
        } else {
            1.0
        };
        let fill = colors.fill.gamma_multiply(opacity);
        let fg = colors.foreground.gamma_multiply(opacity);
        painter.rect_filled(rect, theme::radius(theme::KEYCAP_RADIUS), fill);
        if let Some(border) = colors.border {
            painter.rect_stroke(
                rect,
                theme::radius(theme::KEYCAP_RADIUS),
                theme::hairline(border.gamma_multiply(opacity)),
                StrokeKind::Inside,
            );
        }
        let galley = one_line(ui, theme::display(label, 12.0), fg, width);
        let icon_size = 12.0;
        let total = icon_size + 8.0 + galley.size().x;
        let left = rect.center().x - total / 2.0;
        let icon_rect = Rect::from_center_size(
            egui::pos2(left + icon_size / 2.0, rect.center().y),
            Vec2::splat(icon_size),
        );
        icons::paint(painter, icon_rect, icon, fg, fill);
        let text_pos = egui::pos2(
            left + icon_size + 8.0,
            rect.center().y - galley.size().y / 2.0,
        );
        painter.galley(text_pos, galley, fg);
    }
    if enabled {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    }
}

/// The side of the square icon button in the ACTIVE header.
pub const HEADER_SQUARE_SIDE: f32 = 40.0;

/// The square icon button in a screen header (`IconButton`): 36 pt, raised, hairline border.
pub fn header_icon_button(ui: &mut Ui, icon: Icon, label: &str) -> Response {
    square_button(
        ui,
        icon,
        label,
        36.0,
        16.0,
        theme::SURFACE_RAISED,
        theme::INK,
        false,
        true,
    )
}

/// The square icon button in the ACTIVE header (`HeaderSquare`): 40 pt, sunken, hairline
/// border, 16 pt bold glyph in ink.
pub fn header_square(ui: &mut Ui, icon: Icon, label: &str) -> Response {
    square_button(
        ui,
        icon,
        label,
        HEADER_SQUARE_SIDE,
        16.0,
        theme::SURFACE_SUNKEN,
        theme::INK,
        false,
        true,
    )
}

/// The square icon button on a workspace card (`WorkspaceCardIconButton`): 34 pt, sunken,
/// muted, with a spinner instead of the icon while `loading`.
pub fn card_icon_button(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    loading: bool,
    enabled: bool,
) -> Response {
    square_button(
        ui,
        icon,
        label,
        34.0,
        12.0,
        theme::SURFACE_SUNKEN,
        theme::MUTED,
        loading,
        enabled,
    )
}

#[allow(clippy::too_many_arguments)]
fn square_button(
    ui: &mut Ui,
    icon: Icon,
    label: &str,
    side: f32,
    icon_size: f32,
    fill: Color32,
    fg: Color32,
    loading: bool,
    enabled: bool,
) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), sense);
    describe(&response, Role::Button, label, enabled);
    if ui.is_rect_visible(rect) {
        let pressed = response.is_pointer_button_down_on();
        let opacity = if enabled { 1.0 } else { 0.5 };
        let bg = if pressed { theme::SURFACE_SUNKEN } else { fill };
        ui.painter()
            .rect_filled(rect, theme::radius(theme::KEYCAP_RADIUS), bg);
        ui.painter().rect_stroke(
            rect,
            theme::radius(theme::KEYCAP_RADIUS),
            theme::hairline(theme::DIVIDER),
            StrokeKind::Inside,
        );
        if loading {
            let spinner_rect = Rect::from_center_size(rect.center(), Vec2::splat(icon_size + 2.0));
            ui.put(
                spinner_rect,
                Spinner::new().size(icon_size + 2.0).color(theme::MUTED),
            );
        } else {
            let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(icon_size));
            icons::paint(
                ui.painter(),
                icon_rect,
                icon,
                fg.gamma_multiply(opacity),
                bg,
            );
        }
    }
    if enabled {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    }
}

/// The text of an unread badge: the count, capped at `99+`.
pub fn badge_text(count: usize) -> String {
    if count > 99 {
        "99+".to_owned()
    } else {
        count.to_string()
    }
}

/// The laid out text of an unread badge: canvas-colored display text at 9 pt.
fn badge_galley(ui: &Ui, shown: &str) -> std::sync::Arc<egui::Galley> {
    one_line(ui, theme::display(shown, 9.0), theme::CANVAS, f32::INFINITY)
}

/// The size an unread badge needs.
pub fn badge_size(ui: &Ui, count: usize) -> Vec2 {
    let galley = badge_galley(ui, &badge_text(count));
    vec2((galley.size().x + 10.0).max(18.0), 18.0)
}

/// Paints an unread badge (canvas-colored display text on accent red) into `rect`.
///
/// Its accessible name is `label`, as in the iOS `accessibilityLabel`, and its value is the
/// text shown on it. `id_salt` must be unique within `ui`.
pub fn paint_badge(ui: &Ui, rect: Rect, id_salt: impl egui::AsIdSalt, count: usize, label: &str) {
    let shown = badge_text(count);
    let galley = badge_galley(ui, &shown);
    let painter = ui.painter();
    painter.rect_filled(rect, theme::radius(theme::BADGE_RADIUS), theme::ACCENT_RED);
    painter.galley(rect.center() - galley.size() / 2.0, galley, theme::CANVAS);
    // `Role::Label` would replace the name with the value, so the badge is a status node.
    ui.interact(rect, ui.scope_id().with(id_salt), Sense::hover())
        .widget_info(|| {
            let mut info = WidgetInfo::labeled(Role::Status, true, label);
            info.current_text_value = Some(shown.clone());
            info
        });
}

/// A 6 pt status dot.
pub fn status_dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(6.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.0, color);
}

/// Options for [`text_field`].
#[derive(Debug, Clone)]
pub struct FieldStyle {
    /// Placeholder text.
    pub hint: String,
    /// Font of the input.
    pub font: egui::FontId,
    /// Field height.
    pub height: f32,
    /// Corner radius.
    pub corner: u8,
    /// Horizontal padding.
    pub padding_x: i8,
    /// Accessible label.
    pub label: String,
    /// Background.
    pub fill: Color32,
    /// Hairline border.
    pub border: Color32,
    /// Input text.
    pub text: Color32,
}

impl FieldStyle {
    /// A cmux field: Geist Mono on the sunken surface with a divider border and ink text.
    pub fn cmux(
        hint: &str,
        size: f32,
        height: f32,
        corner: u8,
        padding_x: i8,
        label: &str,
    ) -> Self {
        Self {
            hint: hint.to_owned(),
            font: theme::mono_font(size, Weight::Regular),
            height,
            corner,
            padding_x,
            label: label.to_owned(),
            fill: theme::SURFACE_SUNKEN,
            border: theme::DIVIDER,
            text: theme::INK,
        }
    }
}

/// A single-line input with a hairline border. `leading` is an optional display-font prefix,
/// such as the green `/` of the filter bar. The placeholder takes the `placeholderText`
/// color from the egui style.
pub fn text_field(
    ui: &mut Ui,
    text: &mut String,
    style: &FieldStyle,
    leading: Option<(&str, Color32)>,
) -> Response {
    bordered_frame(
        style.fill,
        style.border,
        style.corner,
        Margin::symmetric(style.padding_x, 0),
    )
    .show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.set_height(style.height);
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if let Some((prefix, color)) = leading {
                ui.label(theme::display(prefix, 14.0).color(color));
            }
            let edit = TextEdit::singleline(text)
                .hint_text(RichText::new(style.hint.clone()).font(style.font.clone()))
                .font(style.font.clone())
                .text_color(style.text)
                .frame(Frame::NONE)
                .desired_width(f32::INFINITY);
            let response = ui.add(edit);
            describe(&response, Role::TextInput, &style.label, true);
            response
        })
        .inner
    })
    .inner
}

/// Size of a switch, measured from the iOS 26 switch in
/// `docs/launch-assets/screenshots/app-store-ipad-13/03-ipad-settings.png`.
pub const SWITCH_SIZE: Vec2 = vec2(63.0, 28.0);
/// Size of the switch's pill-shaped knob, from the same screenshot.
const SWITCH_KNOB: Vec2 = vec2(37.0, 24.0);
/// How long the knob takes to slide.
const SWITCH_SLIDE: f32 = 0.25;

/// `Toggle` with `.tint(CmuxTheme.accentGreen)`: an iOS switch, green when on.
pub fn toggle(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(SWITCH_SIZE, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let value = *on;
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, value, label));
    if ui.is_rect_visible(rect) {
        let t = ui
            .ctx()
            .animate_bool_with_time(response.id, *on, SWITCH_SLIDE);
        let painter = ui.painter();
        let capsule = theme::radius(u8::MAX);
        painter.rect_filled(rect, capsule, theme::SYSTEM_FILL);
        painter.rect_filled(rect, capsule, theme::ACCENT_GREEN.gamma_multiply(t));
        let inset = (SWITCH_SIZE.y - SWITCH_KNOB.y) / 2.0;
        let x = egui::lerp(
            (rect.left() + inset)..=(rect.right() - inset - SWITCH_KNOB.x),
            t,
        );
        let knob = Rect::from_min_size(egui::pos2(x, rect.top() + inset), SWITCH_KNOB);
        painter.rect_filled(knob, capsule, theme::TOGGLE_KNOB);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// Size of a stepper, measured from the iOS 26 stepper in the same screenshot.
pub const STEPPER_SIZE: Vec2 = vec2(94.0, 32.0);

/// The color of a stepper's `−` and `+`: the dark appearance's label colors, whatever the
/// desktop theme. Swift leaves them to the system appearance, which paints them black on the
/// dark panels in the light appearance.
pub fn stepper_glyph_color(enabled: bool) -> Color32 {
    if enabled {
        theme::SYSTEM_LABEL
    } else {
        theme::SYSTEM_TERTIARY_LABEL
    }
}

/// `Stepper(value:in:)`: `−` and `+` segments that move `value` by one within `range`.
/// Returns true when the value changed.
pub fn stepper(
    ui: &mut Ui,
    value: &mut u16,
    range: std::ops::RangeInclusive<u16>,
    label: &str,
) -> bool {
    const GLYPH: f32 = 13.0;
    const GLYPH_STROKE: f32 = 2.0;
    const SEPARATOR_INSET: f32 = 5.0;
    let size = STEPPER_SIZE;
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let half = vec2(size.x / 2.0, size.y);
    let minus_rect = Rect::from_min_size(rect.min, half);
    let plus_rect = Rect::from_min_size(rect.min + vec2(size.x / 2.0, 0.0), half);
    let painter = ui.painter();
    painter.rect_filled(rect, theme::radius(u8::MAX), theme::SYSTEM_QUATERNARY_FILL);
    painter.line_segment(
        [
            egui::pos2(rect.center().x, rect.top() + SEPARATOR_INSET),
            egui::pos2(rect.center().x, rect.bottom() - SEPARATOR_INSET),
        ],
        theme::hairline(theme::SYSTEM_SEPARATOR),
    );

    let mut changed = false;
    for (segment, can_move, delta) in [
        (minus_rect, *value > *range.start(), -1_i32),
        (plus_rect, *value < *range.end(), 1_i32),
    ] {
        let name = if delta < 0 { "Decrement" } else { "Increment" };
        let sense = if can_move {
            Sense::click()
        } else {
            Sense::hover()
        };
        let response = ui.interact(segment, ui.scope_id().with((label, name)), sense);
        describe(
            &response,
            Role::Button,
            &format!("{name} {label}"),
            can_move,
        );
        if response.clicked() {
            let next = i32::from(*value) + delta;
            if let Ok(next) = u16::try_from(next)
                && range.contains(&next)
            {
                *value = next;
                changed = true;
            }
        }
        let stroke = Stroke::new(GLYPH_STROKE, stepper_glyph_color(can_move));
        let center = segment.center();
        painter.line_segment(
            [
                center - vec2(GLYPH / 2.0, 0.0),
                center + vec2(GLYPH / 2.0, 0.0),
            ],
            stroke,
        );
        if delta > 0 {
            painter.line_segment(
                [
                    center - vec2(0.0, GLYPH / 2.0),
                    center + vec2(0.0, GLYPH / 2.0),
                ],
                stroke,
            );
        }
    }
    changed
}

/// Diameter of `UIActivityIndicatorView` in its medium style.
pub const SPINNER_DIAMETER: f32 = 20.0;
/// Spokes of the activity indicator.
const SPINNER_SPOKES: usize = 8;

/// The refresh control's spinner (`UIActivityIndicatorView`, medium).
///
/// While the user pulls, `progress` from 0 to 1 draws the spokes one by one. Once the refresh
/// runs, `spinning_for` is the time since it started, and the spokes turn in eight steps a
/// second with a fading tail.
pub fn refresh_spinner(
    painter: &egui::Painter,
    center: egui::Pos2,
    progress: f32,
    spinning_for: Option<f64>,
) {
    let outer = SPINNER_DIAMETER / 2.0;
    let inner = outer * 0.48;
    let width = 2.2;
    // The spoke count is a small constant, so these conversions are exact.
    #[allow(clippy::cast_precision_loss)]
    let spokes = SPINNER_SPOKES as f32;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let shown = match spinning_for {
        Some(_) => SPINNER_SPOKES,
        None => ((progress.clamp(0.0, 1.0) * spokes).floor() as usize).min(SPINNER_SPOKES),
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let head = spinning_for.map_or(0, |t| {
        ((t * spokes as f64).floor() as usize) % SPINNER_SPOKES
    });
    for i in 0..shown {
        #[allow(clippy::cast_precision_loss)]
        let angle = std::f32::consts::TAU * (i as f32) / spokes - std::f32::consts::FRAC_PI_2;
        let dir = vec2(angle.cos(), angle.sin());
        let alpha = match spinning_for {
            // The head spoke is solid; the ones behind it fade.
            Some(_) => {
                let behind = (head + SPINNER_SPOKES - i) % SPINNER_SPOKES;
                #[allow(clippy::cast_precision_loss)]
                let behind = behind as f32;
                1.0 - 0.7 * behind / (spokes - 1.0)
            }
            None => 1.0,
        };
        let color = theme::SYSTEM_GRAY.gamma_multiply(alpha);
        let a = center + dir * inner;
        let b = center + dir * outer;
        painter.line_segment([a, b], Stroke::new(width, color));
        painter.circle_filled(a, width / 2.0, color);
        painter.circle_filled(b, width / 2.0, color);
    }
}

/// Mixes two opaque colors; `t` is clamped to 0..=1. SwiftUI interpolates a color this way
/// when an animation changes `foregroundStyle`.
pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| {
        let blended = f32::from(x) + (f32::from(y) - f32::from(x)) * t;
        // The value stays within 0..=255 because t is clamped.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let byte = blended.round() as u8;
        byte
    };
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

/// Paints `text` in the display font centered on `pos`. Used for glyph-only marks such as
/// the `→` of the selected workspace.
pub fn display_mark(ui: &Ui, pos: egui::Pos2, text: &str, size: f32, color: Color32) {
    ui.painter().text(
        pos,
        Align2::CENTER_CENTER,
        text,
        theme::display_font(size),
        color,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bordered_frames_measure_the_padding_from_the_outer_edge() {
        // `.padding(14).overlay(strokeBorder(lineWidth: 1))` is 14 pt from edge to content.
        assert_eq!(f32::from(HAIRLINE_MARGIN), theme::HAIRLINE_WIDTH);
        let frame = bordered_frame(
            theme::SURFACE,
            theme::DIVIDER,
            theme::SECTION_RADIUS,
            Margin::symmetric(12, 10),
        );
        let total = frame.total_margin();
        assert_eq!((total.left, total.right), (12.0, 12.0));
        assert_eq!((total.top, total.bottom), (10.0, 10.0));
        let flush = bordered_frame(theme::SURFACE, theme::DIVIDER, 4, Margin::ZERO);
        assert_eq!(flush.total_margin().sum(), Vec2::ZERO);
    }

    #[test]
    fn badge_caps_at_99_plus() {
        assert_eq!(badge_text(1), "1");
        assert_eq!(badge_text(99), "99");
        assert_eq!(badge_text(100), "99+");
        assert_eq!(badge_text(4_000), "99+");
    }

    #[test]
    fn system_controls_are_readable_on_the_dark_surfaces() {
        // The Swift bug the port fixes: the app never picks the dark appearance, so in the
        // light appearance the stepper's glyphs are black and field placeholders are dark
        // grey on the dark panels (SettingsView.swift:69 and :55).
        let luminance = |c: Color32| {
            let lin = |v: u8| {
                let v = f32::from(v) / 255.0;
                if v <= 0.040_45 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
        };
        let contrast = |a: Color32, b: Color32| {
            let (hi, lo) = (
                luminance(a).max(luminance(b)),
                luminance(a).min(luminance(b)),
            );
            (hi + 0.05) / (lo + 0.05)
        };
        // A translucent color as it lands on an opaque background.
        let over = |c: Color32, bg: Color32| {
            let [r, g, b, a] = c.to_srgba_unmultiplied();
            let a = f32::from(a) / 255.0;
            let mix = |x: u8, y: u8| {
                // A blend of two bytes stays in 0..=255.
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let v = (f32::from(x) * a + f32::from(y) * (1.0 - a)).round() as u8;
                v
            };
            Color32::from_rgb(mix(r, bg.r()), mix(g, bg.g()), mix(b, bg.b()))
        };

        // Stepper glyphs on the stepper capsule over a panel. In the light appearance the
        // capsule is #747480 at 8% and the glyphs are black: under the 3:1 that WCAG 1.4.11
        // asks of controls.
        let capsule = over(theme::SYSTEM_QUATERNARY_FILL, theme::SURFACE);
        assert!(contrast(stepper_glyph_color(true), capsule) >= 4.5);
        let light_capsule = over(
            Color32::from_rgba_unmultiplied(0x74, 0x74, 0x80, 20),
            theme::SURFACE,
        );
        assert!(
            contrast(Color32::BLACK, light_capsule) < 3.0,
            "light appearance"
        );

        // Placeholders on a sunken field, where egui paints them in the weak text color.
        let placeholder = theme::visuals()
            .weak_text_color
            .map(|c| over(c, theme::SURFACE_SUNKEN));
        let light = over(
            Color32::from_rgba_unmultiplied(0x3C, 0x3C, 0x43, 77),
            theme::SURFACE_SUNKEN,
        );
        assert!(placeholder.is_some_and(|p| contrast(p, theme::SURFACE_SUNKEN) > 2.0));
        assert!(
            contrast(light, theme::SURFACE_SUNKEN) < 1.3,
            "light appearance"
        );
    }

    #[test]
    fn color_mix_hits_both_ends() {
        assert_eq!(
            lerp_color(theme::MUTED_DIM, theme::ACCENT_GREEN, 0.0),
            theme::MUTED_DIM
        );
        assert_eq!(
            lerp_color(theme::MUTED_DIM, theme::ACCENT_GREEN, 1.0),
            theme::ACCENT_GREEN
        );
        assert_eq!(
            lerp_color(theme::MUTED_DIM, theme::ACCENT_GREEN, 7.0),
            theme::ACCENT_GREEN
        );
    }
}
