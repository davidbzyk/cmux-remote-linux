//! The system dialogs of `WorkspaceListView.swift`, drawn to look like their iOS
//! counterparts in the dark appearance:
//!
//! - [`text_prompt`] is `.alert(title) { TextField; Button(confirm); Button("Cancel", role:
//!   .cancel) }`: a 270 pt alert with the buttons side by side, Cancel on the left in bold.
//! - [`confirm`] is `.confirmationDialog(title, titleVisibility: .visible) { destructive;
//!   Cancel } message: { … }`: an action sheet at the bottom of a compact window, and a
//!   popover-style panel without Cancel in a regular window, as on iPad.
//!
//! Alerts ignore clicks outside them, as on iOS; an action sheet is cancelled by one. Escape
//! cancels both, as with a hardware keyboard on iPad, and Enter confirms an alert.

use eframe::egui::{
    self, Align2, Color32, CursorIcon, Frame, Id, Key, Modal, Rect, Role, Sense, Ui, Vec2,
    WidgetInfo, vec2,
};

use crate::anim::{self, Spring};
use crate::layout::SizeClass;
use crate::theme::{self, SystemWeight};
use crate::views::tab_bar;
use crate::widgets::{self, FieldStyle};

/// Width of an alert.
pub const ALERT_WIDTH: f32 = 270.0;
/// Corner radius of alerts and action sheet groups.
pub const DIALOG_RADIUS: u8 = 14;
/// Height of an alert button row.
pub const ALERT_BUTTON_HEIGHT: f32 = 44.0;
/// Height of an action sheet button.
pub const SHEET_BUTTON_HEIGHT: f32 = 57.0;
/// Margin around an action sheet and between its two groups.
pub const SHEET_MARGIN: f32 = 8.0;
/// How long an alert takes to fade in.
const ALERT_FADE: f64 = 0.25;
/// The action sheet's rise; UIKit does not publish its curve.
const SHEET_RISE: Spring = Spring {
    response: 0.42,
    damping_fraction: 1.0,
};

/// What the user did with a dialog this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogOutcome {
    /// Still open.
    Open,
    /// Confirmed.
    Confirmed,
    /// Cancelled.
    Cancelled,
}

/// Seconds since the dialog `id` opened. The time is kept in egui memory and forgotten when
/// the dialog closes.
fn open_for(ctx: &egui::Context, id: Id) -> f64 {
    let now = ctx.input(|i| i.time);
    let opened = ctx.memory_mut(|m| *m.data.get_temp_mut_or_insert_with(id, || now));
    now - opened
}

fn forget(ctx: &egui::Context, id: Id, outcome: DialogOutcome) {
    if outcome != DialogOutcome::Open {
        ctx.memory_mut(|m| m.data.remove::<f64>(id));
    }
}

/// A full-width button of a system dialog. Returns true when clicked.
fn dialog_button(ui: &mut Ui, rect: Rect, label: &str, font: egui::FontId, color: Color32) -> bool {
    let response = ui
        .interact(
            rect,
            ui.scope_id().with(("dialog-button", label)),
            Sense::click(),
        )
        .on_hover_cursor(CursorIcon::PointingHand);
    let name = label.to_owned();
    response.widget_info(move || WidgetInfo::labeled(Role::Button, true, name.clone()));
    if response.is_pointer_button_down_on() {
        ui.painter()
            .rect_filled(rect, 0.0, theme::SYSTEM_QUATERNARY_FILL);
    }
    ui.painter()
        .text(rect.center(), Align2::CENTER_CENTER, label, font, color);
    response.clicked()
}

fn hairline(ui: &Ui, a: egui::Pos2, b: egui::Pos2) {
    ui.painter()
        .line_segment([a, b], theme::hairline(theme::SYSTEM_SEPARATOR));
}

/// An alert with one text field, such as "New Workspace".
pub fn text_prompt(
    ui: &mut Ui,
    id: &str,
    title: &str,
    text: &mut String,
    confirm_label: &str,
) -> DialogOutcome {
    let ctx = ui.ctx().clone();
    let id = Id::unique(id);
    let elapsed = open_for(&ctx, id);
    // Opacity in 0..=1, narrowed for drawing.
    #[allow(clippy::cast_possible_truncation)]
    let fade = anim::ease_out(elapsed / ALERT_FADE) as f32;
    if fade < 1.0 {
        ctx.request_repaint();
    }

    let mut outcome = DialogOutcome::Open;
    Modal::new(id)
        .frame(
            Frame::new()
                .fill(theme::SYSTEM_ALERT_FILL.gamma_multiply(fade))
                .corner_radius(theme::radius(DIALOG_RADIUS)),
        )
        .backdrop_color(theme::BACKDROP.gamma_multiply(fade))
        .show(&ctx, |ui| {
            ui.set_opacity(fade);
            ui.set_width(ALERT_WIDTH);
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    egui::RichText::new(title)
                        .font(theme::system_font(17.0, SystemWeight::Semibold))
                        .color(theme::SYSTEM_LABEL),
                );
            });
            ui.add_space(16.0);
            let field = Frame::new()
                .inner_margin(egui::Margin::symmetric(16, 0))
                .show(ui, |ui| {
                    widgets::text_field(
                        ui,
                        text,
                        &FieldStyle {
                            hint: "name".to_owned(),
                            font: theme::system_font(13.0, SystemWeight::Regular),
                            height: 26.0,
                            corner: 7,
                            padding_x: 6,
                            label: title.to_owned(),
                            fill: theme::SYSTEM_FIELD_FILL,
                            border: theme::SYSTEM_SEPARATOR,
                            text: theme::SYSTEM_LABEL,
                        },
                        None,
                    )
                })
                .inner;
            if !field.has_focus() && !field.lost_focus() {
                field.request_focus();
            }
            ui.add_space(16.0);

            let (row, _) =
                ui.allocate_exact_size(vec2(ALERT_WIDTH, ALERT_BUTTON_HEIGHT), Sense::hover());
            hairline(ui, row.left_top(), row.right_top());
            hairline(ui, row.center_top(), row.center_bottom());
            let (left, right) = row.split_left_right_at_x(row.center().x);
            if dialog_button(
                ui,
                left,
                "Cancel",
                theme::system_font(17.0, SystemWeight::Semibold),
                theme::SYSTEM_BLUE,
            ) {
                outcome = DialogOutcome::Cancelled;
            }
            if dialog_button(
                ui,
                right,
                confirm_label,
                theme::system_font(17.0, SystemWeight::Regular),
                theme::SYSTEM_BLUE,
            ) {
                outcome = DialogOutcome::Confirmed;
            }
            if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                outcome = DialogOutcome::Confirmed;
            }
        });
    if outcome == DialogOutcome::Open && ctx.input(|i| i.key_pressed(Key::Escape)) {
        outcome = DialogOutcome::Cancelled;
    }
    forget(&ctx, id, outcome);
    outcome
}

/// A confirmation dialog with a destructive action, such as "Close workspace?".
pub fn confirm(
    ui: &mut Ui,
    id: &str,
    title: &str,
    message: &str,
    destructive_label: &str,
) -> DialogOutcome {
    let ctx = ui.ctx().clone();
    let id = Id::unique(id);
    let screen = ctx.content_rect();
    let compact = SizeClass::from_width(screen.width()) == SizeClass::Compact;
    let elapsed = open_for(&ctx, id);
    // Progress in 0..=1, narrowed for drawing.
    #[allow(clippy::cast_possible_truncation)]
    let rise = SHEET_RISE.value(elapsed) as f32;
    if elapsed < SHEET_RISE.settle_time() {
        ctx.request_repaint();
    }

    let width = if compact {
        screen.width() - 2.0 * SHEET_MARGIN
    } else {
        ALERT_WIDTH
    };
    let header_font = theme::system_font(13.0, SystemWeight::Semibold);
    let message_font = theme::system_font(13.0, SystemWeight::Regular);
    let wrap = |text: &str, font: egui::FontId| {
        ctx.fonts_mut(|f| {
            f.layout(
                text.to_owned(),
                font,
                theme::SYSTEM_SECONDARY_LABEL,
                width - 32.0,
            )
        })
    };
    let title_galley = wrap(title, header_font);
    let message_galley = wrap(message, message_font);
    let header_height = 14.0 + title_galley.size().y + 4.0 + message_galley.size().y + 14.0;
    let group_height = header_height + SHEET_BUTTON_HEIGHT;
    let total = if compact {
        group_height + SHEET_MARGIN + SHEET_BUTTON_HEIGHT
    } else {
        group_height
    };
    let rest_top = if compact {
        screen.bottom() - tab_bar::device_bottom_inset(SizeClass::Compact) - total
    } else {
        screen.center().y - total / 2.0
    };
    let top = if compact {
        screen.bottom() + (rest_top - screen.bottom()) * rise
    } else {
        rest_top
    };
    let fade = if compact { 1.0 } else { rise.clamp(0.0, 1.0) };

    let mut outcome = DialogOutcome::Open;
    let modal = Modal::new(id)
        .frame(Frame::NONE)
        .backdrop_color(theme::BACKDROP.gamma_multiply(rise.clamp(0.0, 1.0)))
        .area(
            Modal::default_area(id)
                .anchor(Align2::LEFT_TOP, vec2(screen.center().x - width / 2.0, top)),
        )
        .show(&ctx, |ui| {
            ui.set_opacity(fade);
            let (area, _) = ui.allocate_exact_size(vec2(width, total), Sense::hover());
            let painter = ui.painter().clone();
            let group = Rect::from_min_size(area.min, vec2(width, group_height));
            painter.rect_filled(
                group,
                theme::radius(DIALOG_RADIUS),
                theme::SYSTEM_ALERT_FILL,
            );
            let mut y = group.top() + 14.0;
            for galley in [title_galley.clone(), message_galley.clone()] {
                painter.galley(
                    egui::pos2(group.center().x - galley.size().x / 2.0, y),
                    galley.clone(),
                    theme::SYSTEM_SECONDARY_LABEL,
                );
                y += galley.size().y + 4.0;
            }
            // The title and message are labels for screen readers.
            for text in [title, message] {
                let label = text.to_owned();
                ui.interact(
                    Rect::from_min_size(group.min, vec2(width, header_height)),
                    ui.scope_id().with(("dialog-text", text)),
                    Sense::hover(),
                )
                .widget_info(move || WidgetInfo::labeled(Role::Label, true, label.clone()));
            }
            let button = Rect::from_min_size(
                egui::pos2(group.left(), group.top() + header_height),
                vec2(width, SHEET_BUTTON_HEIGHT),
            );
            hairline(ui, button.left_top(), button.right_top());
            if dialog_button(
                ui,
                button,
                destructive_label,
                theme::system_font(20.0, SystemWeight::Regular),
                theme::SYSTEM_RED,
            ) {
                outcome = DialogOutcome::Confirmed;
            }
            if compact {
                let cancel = Rect::from_min_size(
                    egui::pos2(group.left(), group.bottom() + SHEET_MARGIN),
                    vec2(width, SHEET_BUTTON_HEIGHT),
                );
                painter.rect_filled(
                    cancel,
                    theme::radius(DIALOG_RADIUS),
                    theme::SYSTEM_ALERT_FILL,
                );
                if dialog_button(
                    ui,
                    cancel,
                    "Cancel",
                    theme::system_font(20.0, SystemWeight::Semibold),
                    theme::SYSTEM_BLUE,
                ) {
                    outcome = DialogOutcome::Cancelled;
                }
            }
        });
    // A click outside the sheet or popover, or Escape, cancels.
    if outcome == DialogOutcome::Open && modal.should_close() {
        outcome = DialogOutcome::Cancelled;
    }
    forget(&ctx, id, outcome);
    outcome
}
