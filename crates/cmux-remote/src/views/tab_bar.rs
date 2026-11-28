//! The floating tab bar, ported from `FloatingTabBar` in `ios/CmuxRemote/ContentView.swift`.

use eframe::egui::{self, CursorIcon, Rect, Role, Sense, StrokeKind, Ui, Vec2, WidgetInfo};

use crate::icons::{self, Icon};
use crate::theme;
use crate::view_model::Tab;
use crate::widgets;

/// Height of one tab button.
pub const TAB_HEIGHT: f32 = 58.0;
/// Padding inside the bar.
pub const BAR_PADDING: f32 = 6.0;
/// Total bar height.
pub const BAR_HEIGHT: f32 = TAB_HEIGHT + 2.0 * BAR_PADDING;
/// Horizontal margin between the bar and the window edges.
pub const SIDE_MARGIN: f32 = 20.0;
/// Margin between the bar and the bottom of the window. iOS pushes the bar 14 pt into the
/// home-indicator inset; a desktop window has no inset, so it keeps a small margin instead.
pub const BOTTOM_MARGIN: f32 = 12.0;
/// The space content must leave free at the bottom so the bar does not cover it.
pub const RESERVED_HEIGHT: f32 = BAR_HEIGHT + BOTTOM_MARGIN + 8.0;

fn icon(tab: Tab) -> Icon {
    match tab {
        Tab::Workspaces => Icon::RectangleStackFill,
        Tab::Active => Icon::TerminalFill,
        Tab::Inbox => Icon::BellFill,
        Tab::Settings => Icon::GearshapeFill,
    }
}

/// Draws the bar along the bottom of `screen`. Returns the tab the user picked, if any.
pub fn show(ui: &mut Ui, screen: Rect, selected: Tab, inbox_count: usize) -> Option<Tab> {
    let bar = Rect::from_min_max(
        egui::pos2(
            screen.left() + SIDE_MARGIN,
            screen.bottom() - BOTTOM_MARGIN - BAR_HEIGHT,
        ),
        egui::pos2(
            screen.right() - SIDE_MARGIN,
            screen.bottom() - BOTTOM_MARGIN,
        ),
    );
    let painter = ui.painter().clone();
    painter.add(theme::floating_shadow().as_shape(bar, theme::radius(theme::PANEL_RADIUS)));
    painter.rect_filled(bar, theme::radius(theme::PANEL_RADIUS), theme::SURFACE);
    painter.rect_stroke(
        bar,
        theme::radius(theme::PANEL_RADIUS),
        theme::hairline(theme::DIVIDER),
        StrokeKind::Inside,
    );

    let inner = bar.shrink(BAR_PADDING);
    let spacing = 8.0;
    let count = Tab::ALL.len();
    // At most four tabs, so the conversion is exact.
    #[allow(clippy::cast_precision_loss)]
    let tab_width = (inner.width() - spacing * (count as f32 - 1.0)) / count as f32;
    let mut picked = None;
    for (i, tab) in Tab::ALL.into_iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let x = inner.left() + (tab_width + spacing) * i as f32;
        let rect = Rect::from_min_size(
            egui::pos2(x, inner.top()),
            egui::vec2(tab_width, TAB_HEIGHT),
        );
        let response = ui
            .interact(
                rect,
                ui.scope_id().with(("tab", tab.title())),
                Sense::click(),
            )
            .on_hover_cursor(CursorIcon::PointingHand);
        let is_selected = tab == selected;
        response.widget_info(move || {
            WidgetInfo::selected(Role::Button, true, is_selected, tab.title())
        });
        if response.clicked() {
            picked = Some(tab);
        }

        let bg = if is_selected {
            theme::SURFACE_RAISED
        } else {
            theme::SURFACE
        };
        if is_selected {
            painter.rect_filled(rect, theme::radius(theme::ROW_RADIUS), bg);
        }
        let color = if is_selected {
            theme::ACCENT_GREEN
        } else {
            theme::MUTED
        };
        let label = ui.fonts_mut(|f| {
            f.layout_no_wrap(tab.title().to_uppercase(), theme::display_font(9.0), color)
        });
        // Icon (18 pt) over the label, 4 pt apart, centered as a group.
        let group_height = 18.0 + 4.0 + label.size().y;
        let top = rect.center().y - group_height / 2.0;
        let icon_rect =
            Rect::from_center_size(egui::pos2(rect.center().x, top + 9.0), Vec2::splat(18.0));
        icons::paint(&painter, icon_rect, icon(tab), color, bg);
        let label_pos = egui::pos2(rect.center().x - label.size().x / 2.0, top + 22.0);
        painter.galley(label_pos, label, color);

        if tab == Tab::Inbox && inbox_count > 0 {
            let size = widgets::badge_size(ui, inbox_count);
            let badge = Rect::from_min_size(
                egui::pos2(rect.right() - 10.0 - size.x, rect.top() + 4.0),
                size,
            );
            widgets::paint_badge(ui, badge, inbox_count);
            // The label is the iOS accessibility label; the value is the text on the badge.
            let label = format!("{inbox_count} unread inbox notifications");
            let shown = widgets::badge_text(inbox_count);
            let badge_response = ui.interact(
                badge,
                ui.scope_id().with("InboxUnreadBadge"),
                Sense::hover(),
            );
            badge_response.widget_info(move || {
                let mut info = WidgetInfo::labeled(Role::Label, true, label.clone());
                info.current_text_value = Some(shown.clone());
                info
            });
        }
    }
    picked
}
