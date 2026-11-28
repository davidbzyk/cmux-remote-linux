//! Shared controls, ported from the styles in `CmuxTheme.swift` and the private helpers of
//! the iOS views (`CmuxRule`, `CmuxChip`, `cmuxCard`, the bracketed action buttons, the icon
//! buttons, and the unread badge).

use eframe::egui::{
    self, Align2, Color32, CursorIcon, Frame, Margin, Rect, Response, RichText, Role, Sense,
    Spinner, Stroke, StrokeKind, TextEdit, Ui, Vec2, WidgetInfo, text::LayoutJob, vec2,
};

use crate::icons::{self, Icon};
use crate::theme::{self, Weight};

/// Gives a custom-painted control an accessible role and label.
fn describe(response: &Response, kind: Role, label: &str, enabled: bool) {
    let label = label.to_owned();
    response.widget_info(move || WidgetInfo::labeled(kind, enabled, label.clone()));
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

/// A surface panel with a hairline border, 14 pt padding, and the given corner radius.
pub fn panel_frame(corner: u8) -> Frame {
    Frame::new()
        .fill(theme::SURFACE)
        .stroke(theme::hairline(theme::DIVIDER))
        .corner_radius(theme::radius(corner))
        .inner_margin(Margin::same(14))
}

/// `cmuxCard`: a surface card with a hairline border and a soft shadow.
pub fn card_frame() -> Frame {
    Frame::new()
        .fill(theme::SURFACE)
        .stroke(theme::hairline(theme::DIVIDER))
        .corner_radius(theme::radius(theme::CARD_RADIUS))
        .shadow(theme::card_shadow())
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

/// The size an unread badge needs.
pub fn badge_size(ui: &Ui, count: usize) -> Vec2 {
    let galley = one_line(
        ui,
        theme::display(badge_text(count), 9.0),
        theme::CANVAS,
        f32::INFINITY,
    );
    vec2((galley.size().x + 10.0).max(18.0), 18.0)
}

/// Paints an unread badge (canvas-colored display text on accent red) into `rect`.
///
/// Its accessible name is `label`, as in the iOS `accessibilityLabel`, and its value is the
/// text shown on it. `id_salt` must be unique within `ui`.
pub fn paint_badge(ui: &Ui, rect: Rect, id_salt: impl egui::AsIdSalt, count: usize, label: String) {
    let shown = badge_text(count);
    let galley = one_line(
        ui,
        theme::display(&shown, 9.0),
        theme::CANVAS,
        f32::INFINITY,
    );
    let painter = ui.painter();
    painter.rect_filled(rect, theme::radius(theme::BADGE_RADIUS), theme::ACCENT_RED);
    painter.galley(rect.center() - galley.size() / 2.0, galley, theme::CANVAS);
    // `Role::Label` would replace the name with the value, so the badge is a status node.
    ui.interact(rect, ui.scope_id().with(id_salt), Sense::hover())
        .widget_info(move || {
            let mut info = WidgetInfo::labeled(Role::Status, true, label.clone());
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
    /// Font size of the input, in Geist Mono.
    pub size: f32,
    /// Field height.
    pub height: f32,
    /// Corner radius.
    pub corner: u8,
    /// Horizontal padding.
    pub padding_x: i8,
    /// Accessible label.
    pub label: String,
}

/// A single-line input on a sunken surface with a hairline border. `leading` is an optional
/// display-font prefix, such as the green `/` of the filter bar.
pub fn text_field(
    ui: &mut Ui,
    text: &mut String,
    style: &FieldStyle,
    leading: Option<(&str, Color32)>,
) -> Response {
    Frame::new()
        .fill(theme::SURFACE_SUNKEN)
        .stroke(theme::hairline(theme::DIVIDER))
        .corner_radius(theme::radius(style.corner))
        .inner_margin(Margin::symmetric(style.padding_x, 0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(style.height);
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                if let Some((prefix, color)) = leading {
                    ui.label(theme::display(prefix, 14.0).color(color));
                }
                let edit = TextEdit::singleline(text)
                    // egui colors the hint with the theme's weak text color (MUTED_DIM).
                    .hint_text(theme::mono(style.hint.clone(), style.size, Weight::Regular))
                    .font(theme::mono_font(style.size, Weight::Regular))
                    .text_color(theme::INK)
                    .frame(Frame::NONE)
                    .desired_width(f32::INFINITY);
                let response = ui.add(edit);
                let label = style.label.clone();
                response
                    .widget_info(move || WidgetInfo::labeled(Role::TextInput, true, label.clone()));
                response
            })
            .inner
        })
        .inner
}

/// An iOS-style switch, green when on.
pub fn toggle(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let size = vec2(51.0, 31.0);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let value = *on;
    let label = label.to_owned();
    response.widget_info(move || WidgetInfo::selected(Role::CheckBox, true, value, label.clone()));
    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool_responsive(response.id, *on);
        let track = lerp_color(theme::MUTED_DIM, theme::ACCENT_GREEN, t);
        let painter = ui.painter();
        painter.rect_filled(rect, theme::radius(16), track);
        let knob_radius = 13.5;
        let x = egui::lerp((rect.left() + 15.5)..=(rect.right() - 15.5), t);
        painter.circle_filled(
            egui::pos2(x, rect.center().y + 1.0),
            knob_radius,
            theme::SOFT_SHADOW,
        );
        painter.circle_filled(
            egui::pos2(x, rect.center().y),
            knob_radius,
            theme::TOGGLE_KNOB,
        );
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let mix = |x: u8, y: u8| {
        let v = f32::from(x) + (f32::from(y) - f32::from(x)) * t.clamp(0.0, 1.0);
        // The value stays within 0..=255 because t is clamped.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let v = v.round() as u8;
        v
    };
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

/// An iOS-style stepper: `−` and `+` segments that move `value` by one within `range`.
/// Returns true when the value changed.
pub fn stepper(
    ui: &mut Ui,
    value: &mut u16,
    range: std::ops::RangeInclusive<u16>,
    label: &str,
) -> bool {
    let size = vec2(94.0, 32.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let half = vec2(size.x / 2.0, size.y);
    let minus_rect = Rect::from_min_size(rect.min, half);
    let plus_rect = Rect::from_min_size(rect.min + vec2(size.x / 2.0, 0.0), half);
    let painter = ui.painter().clone();
    painter.rect_filled(
        rect,
        theme::radius(theme::ROW_RADIUS),
        theme::SURFACE_RAISED,
    );
    painter.line_segment(
        [
            egui::pos2(rect.center().x, rect.top() + 8.0),
            egui::pos2(rect.center().x, rect.bottom() - 8.0),
        ],
        theme::hairline(theme::DIVIDER),
    );

    let mut changed = false;
    for (segment, icon, can_move, delta) in [
        (minus_rect, Icon::Minus, *value > *range.start(), -1_i32),
        (plus_rect, Icon::Plus, *value < *range.end(), 1_i32),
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
        let color = if can_move { theme::INK } else { theme::MUTED };
        let icon_rect = Rect::from_center_size(segment.center(), Vec2::splat(14.0));
        icons::paint(&painter, icon_rect, icon, color, theme::SURFACE_RAISED);
    }
    changed
}

/// `CmuxChip`: a keycap-style label with 10 by 6 pt padding and 6 pt corners.
pub fn chip(
    ui: &mut Ui,
    text: &str,
    tint: Color32,
    foreground: Color32,
    pressed: bool,
) -> Response {
    let galley = one_line(ui, theme::display(text, 11.0), foreground, f32::INFINITY);
    let size = galley.size() + vec2(20.0, 12.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    describe(&response, Role::Button, text, true);
    let fill = if pressed { theme::SURFACE_SUNKEN } else { tint };
    let painter = ui.painter();
    painter.rect_filled(rect, theme::radius(theme::KEYCAP_RADIUS), fill);
    painter.rect_stroke(
        rect,
        theme::radius(theme::KEYCAP_RADIUS),
        theme::hairline(theme::DIVIDER),
        StrokeKind::Inside,
    );
    painter.galley(rect.center() - galley.size() / 2.0, galley, foreground);
    response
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

/// A hairline stroke in the divider color.
pub fn divider_stroke() -> Stroke {
    theme::hairline(theme::DIVIDER)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badge_caps_at_99_plus() {
        assert_eq!(badge_text(1), "1");
        assert_eq!(badge_text(99), "99");
        assert_eq!(badge_text(100), "99+");
        assert_eq!(badge_text(4_000), "99+");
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
