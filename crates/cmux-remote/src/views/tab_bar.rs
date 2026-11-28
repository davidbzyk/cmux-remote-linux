//! The floating tab bar, ported from `FloatingTabBar` and its placement in
//! `ios/CmuxRemote/ContentView.swift`.

use eframe::egui::{self, CursorIcon, Rect, Role, Sense, StrokeKind, Ui, Vec2, WidgetInfo, vec2};

use crate::icons::{self, Icon};
use crate::layout::SizeClass;
use crate::theme;
use crate::view_model::Tab;
use crate::widgets;

/// Height of one tab button.
pub const TAB_HEIGHT: f32 = 58.0;
/// Padding inside the bar.
pub const BAR_PADDING: f32 = 6.0;
/// Space between tab buttons (`HStack(spacing: 8)`).
pub const TAB_SPACING: f32 = 8.0;
/// Total bar height.
pub const BAR_HEIGHT: f32 = TAB_HEIGHT + 2.0 * BAR_PADDING;
/// Horizontal margin between the bar and the window edges (`.padding(.horizontal, 20)`).
pub const SIDE_MARGIN: f32 = 20.0;
/// Padding above the bar inside the safe-area inset (`.padding(.top, 8)`).
pub const TOP_PADDING: f32 = 8.0;
/// How far the bar is pushed down into the bottom safe area (`.offset(y: 14)`).
pub const OFFSET_Y: f32 = 14.0;

/// The bottom safe-area inset of the device a size class stands for: an iPhone with a home
/// indicator (34 pt) for compact, an iPad (20 pt) for regular. A desktop window has no safe
/// area, and the bar's placement is computed from one.
pub fn device_bottom_inset(size_class: SizeClass) -> f32 {
    match size_class {
        SizeClass::Compact => 34.0,
        SizeClass::Regular => 20.0,
    }
}

/// The bar's downward offset for a bottom inset. Swift always moves it 14 pt, which pushes
/// the bar off the screen on a device without a home indicator; the port never moves it
/// further than the inset.
pub fn offset_y(bottom_inset: f32) -> f32 {
    OFFSET_Y.min(bottom_inset.max(0.0))
}

/// The bar's rectangle in `screen`.
pub fn bar_rect(screen: Rect, size_class: SizeClass) -> Rect {
    let inset = device_bottom_inset(size_class);
    let bottom = screen.bottom() - inset + offset_y(inset);
    Rect::from_min_max(
        egui::pos2(screen.left() + SIDE_MARGIN, bottom - BAR_HEIGHT),
        egui::pos2(screen.right() - SIDE_MARGIN, bottom),
    )
}

/// The space content leaves free at the bottom: `safeAreaInset` adds the bar and its top
/// padding to the device inset (the offset does not change layout).
pub fn reserved_height(size_class: SizeClass) -> f32 {
    device_bottom_inset(size_class) + TOP_PADDING + BAR_HEIGHT
}

fn icon(tab: Tab) -> Icon {
    match tab {
        Tab::Workspaces => Icon::RectangleStackFill,
        Tab::Active => Icon::TerminalFill,
        Tab::Inbox => Icon::BellFill,
        Tab::Settings => Icon::GearshapeFill,
    }
}

/// Space between a tab's symbol and its label (`VStack(spacing: 4)`).
const ICON_LABEL_SPACING: f32 = 4.0;

/// The size of each tab's 18 pt semibold SF Symbol, and the side of the square its stand-in
/// is painted in so the shape covers that size. Measured from the tab bar in
/// `docs/screenshots/workspaces-empty.png`. The symbols differ in height, so the labels under
/// them sit at slightly different heights, as on iOS.
fn icon_metrics(tab: Tab) -> (Vec2, f32) {
    match tab {
        Tab::Workspaces => (vec2(18.7, 20.3), 22.3),
        Tab::Active => (vec2(20.7, 16.3), 22.5),
        Tab::Inbox => (vec2(17.0, 18.7), 22.4),
        Tab::Settings => (vec2(18.7, 18.7), 19.5),
    }
}

/// A tab switch in progress: the highlight slides from `from` toward the selected tab.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Switch {
    /// The tab selected before.
    pub from: Tab,
    /// Spring progress; it may overshoot 1 a little.
    pub progress: f32,
}

/// Draws the bar along the bottom of `screen`. Returns the tab the user picked, if any.
///
/// `hide` from 0 to 1 slides the bar off the bottom edge and fades it out
/// (`.transition(.move(edge: .bottom).combined(with: .opacity))`).
pub fn show(
    ui: &mut Ui,
    screen: Rect,
    selected: Tab,
    inbox_count: usize,
    switch: Option<Switch>,
    hide: f32,
) -> Option<Tab> {
    let size_class = SizeClass::from_width(screen.width());
    let resting = bar_rect(screen, size_class);
    let bar = resting.translate(vec2(0.0, (screen.bottom() - resting.top()) * hide));
    ui.set_opacity(ui.opacity() * (1.0 - hide).clamp(0.0, 1.0));
    let interactive = hide == 0.0;

    let painter = ui.painter();
    painter.add(theme::floating_shadow().as_shape(bar, theme::radius(theme::PANEL_RADIUS)));
    painter.rect_filled(bar, theme::radius(theme::PANEL_RADIUS), theme::SURFACE);
    painter.rect_stroke(
        bar,
        theme::radius(theme::PANEL_RADIUS),
        theme::hairline(theme::DIVIDER),
        StrokeKind::Inside,
    );

    let inner = bar.shrink(BAR_PADDING);
    let count = Tab::ALL.len();
    // At most four tabs, so the conversions are exact.
    #[allow(clippy::cast_precision_loss)]
    let tab_width = (inner.width() - TAB_SPACING * (count as f32 - 1.0)) / count as f32;
    let tab_rect = |i: usize| {
        #[allow(clippy::cast_precision_loss)]
        let x = inner.left() + (tab_width + TAB_SPACING) * i as f32;
        Rect::from_min_size(egui::pos2(x, inner.top()), vec2(tab_width, TAB_HEIGHT))
    };
    let index = |tab: Tab| Tab::ALL.iter().position(|t| *t == tab).unwrap_or(0);

    // The selected background slides between tabs (`matchedGeometryEffect`).
    let (from, progress) = switch.map_or((selected, 1.0), |s| (s.from, s.progress));
    let from_rect = tab_rect(index(from));
    let to_rect = tab_rect(index(selected));
    let highlight = from_rect.translate(vec2((to_rect.left() - from_rect.left()) * progress, 0.0));
    painter.rect_filled(
        highlight,
        theme::radius(theme::ROW_RADIUS),
        theme::SURFACE_RAISED,
    );

    let mut picked = None;
    for (i, tab) in Tab::ALL.into_iter().enumerate() {
        let rect = tab_rect(i);
        let sense = if interactive {
            Sense::click()
        } else {
            Sense::hover()
        };
        let response = ui.interact(rect, ui.scope_id().with(("tab", tab.title())), sense);
        let is_selected = tab == selected;
        response.widget_info(move || {
            WidgetInfo::selected(Role::Button, true, is_selected, tab.title())
        });
        if response.clicked() {
            picked = Some(tab);
        }
        if interactive {
            response.on_hover_cursor(CursorIcon::PointingHand);
        }

        // Green fades in on the new tab and out on the old one.
        let weight = if tab == selected {
            progress
        } else if tab == from {
            1.0 - progress
        } else {
            0.0
        };
        let color = widgets::lerp_color(theme::MUTED, theme::ACCENT_GREEN, weight);
        let behind = if highlight.intersects(rect) {
            theme::SURFACE_RAISED
        } else {
            theme::SURFACE
        };
        let label = ui.fonts_mut(|f| {
            f.layout_no_wrap(tab.title().to_uppercase(), theme::display_font(9.0), color)
        });
        // The symbol over the label, centered as a group.
        let (icon_size, paint_side) = icon_metrics(tab);
        let group_height = icon_size.y + ICON_LABEL_SPACING + label.size().y;
        let top = rect.center().y - group_height / 2.0;
        let icon_center = egui::pos2(rect.center().x, top + icon_size.y / 2.0);
        icons::paint(
            painter,
            Rect::from_center_size(icon_center, Vec2::splat(paint_side)),
            icon(tab),
            color,
            behind,
        );
        let label_pos = egui::pos2(
            rect.center().x - label.size().x / 2.0,
            top + icon_size.y + ICON_LABEL_SPACING,
        );
        painter.galley(label_pos, label, color);

        if tab == Tab::Inbox && inbox_count > 0 {
            let size = widgets::badge_size(ui, inbox_count);
            let badge = Rect::from_min_size(
                egui::pos2(rect.right() - 10.0 - size.x, rect.top() + 4.0),
                size,
            );
            widgets::paint_badge(
                ui,
                badge,
                "InboxUnreadBadge",
                inbox_count,
                &format!("{inbox_count} unread inbox notifications"),
            );
        }
    }
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_sits_where_ios_puts_it() {
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(402.0, 874.0));
        // iPhone: 34 pt inset, pushed down 14 pt, so 20 pt above the bottom edge.
        let bar = bar_rect(screen, SizeClass::Compact);
        assert_eq!(bar.bottom(), 874.0 - 20.0);
        assert_eq!(bar.height(), 70.0);
        assert_eq!(bar.left(), 20.0);
        // iPad: 20 pt inset, so 6 pt above the bottom edge.
        let wide = Rect::from_min_size(egui::Pos2::ZERO, vec2(1376.0, 1032.0));
        assert_eq!(bar_rect(wide, SizeClass::Regular).bottom(), 1032.0 - 6.0);
        assert_eq!(reserved_height(SizeClass::Compact), 34.0 + 8.0 + 70.0);
    }

    #[test]
    fn offset_is_clamped_to_the_inset() {
        // Swift bug: ContentView.swift:58 offsets 14 pt even with no bottom inset.
        assert_eq!(offset_y(34.0), 14.0);
        assert_eq!(offset_y(20.0), 14.0);
        assert_eq!(offset_y(0.0), 0.0);
        assert_eq!(offset_y(6.0), 6.0);
    }
}
