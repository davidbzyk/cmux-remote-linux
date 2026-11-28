//! Modal dialogs: the text prompt that stands in for a SwiftUI `.alert` with a `TextField`,
//! and the confirmation that stands in for `.confirmationDialog`.

use eframe::egui::{Frame, Id, Key, Margin, Modal, Ui};

use crate::icons::Icon;
use crate::theme::{self, Weight};
use crate::widgets::{self, ButtonColors, FieldStyle};

/// What the user did with a dialog this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogOutcome {
    /// Still open.
    Open,
    /// Confirmed (button or Enter).
    Confirmed,
    /// Cancelled (button, Escape, or a click outside).
    Cancelled,
}

fn dialog_frame() -> Frame {
    Frame::new()
        .fill(theme::SURFACE)
        .stroke(theme::hairline(theme::DIVIDER))
        .corner_radius(theme::radius(theme::PANEL_RADIUS))
        .shadow(theme::floating_shadow())
        .inner_margin(Margin::same(18))
}

/// A prompt with one text field, such as "New Workspace".
pub fn text_prompt(
    ui: &mut Ui,
    id: &str,
    title: &str,
    text: &mut String,
    confirm_label: &str,
) -> DialogOutcome {
    let mut outcome = DialogOutcome::Open;
    let modal = Modal::new(Id::unique(id))
        .frame(dialog_frame())
        .backdrop_color(theme::BACKDROP)
        .show(ui.ctx(), |ui| {
            ui.set_width(320.0);
            ui.spacing_mut().item_spacing.y = 14.0;
            ui.label(theme::display(title, 14.0).color(theme::INK));
            let field = widgets::text_field(
                ui,
                text,
                &FieldStyle {
                    hint: "name".to_owned(),
                    size: 13.0,
                    height: 36.0,
                    corner: theme::KEYCAP_RADIUS,
                    padding_x: 12,
                    label: title.to_owned(),
                },
                None,
            );
            if !field.has_focus() && !field.lost_focus() {
                field.request_focus();
            }
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            ui.columns(2, |cols| {
                if widgets::action_button(
                    &mut cols[0],
                    Icon::Xmark,
                    "Cancel",
                    ButtonColors {
                        fill: theme::SURFACE_SUNKEN,
                        foreground: theme::INK,
                        border: Some(theme::DIVIDER),
                    },
                    true,
                )
                .clicked()
                {
                    outcome = DialogOutcome::Cancelled;
                }
                if widgets::action_button(
                    &mut cols[1],
                    Icon::Plus,
                    confirm_label,
                    ButtonColors::filled(theme::ACCENT_GREEN),
                    true,
                )
                .clicked()
                    || enter
                {
                    outcome = DialogOutcome::Confirmed;
                }
            });
        });
    if outcome == DialogOutcome::Open && modal.should_close() {
        outcome = DialogOutcome::Cancelled;
    }
    outcome
}

/// A destructive confirmation, such as "Close workspace?".
pub fn confirm(
    ui: &mut Ui,
    id: &str,
    title: &str,
    message: &str,
    destructive_label: &str,
) -> DialogOutcome {
    let mut outcome = DialogOutcome::Open;
    let modal = Modal::new(Id::unique(id))
        .frame(dialog_frame())
        .backdrop_color(theme::BACKDROP)
        .show(ui.ctx(), |ui| {
            ui.set_width(320.0);
            ui.spacing_mut().item_spacing.y = 14.0;
            ui.label(theme::display(title, 14.0).color(theme::INK));
            ui.label(theme::mono(message, 11.0, Weight::Regular).color(theme::MUTED));
            if widgets::action_button(
                ui,
                Icon::Xmark,
                destructive_label,
                ButtonColors {
                    fill: theme::SURFACE_SUNKEN,
                    foreground: theme::ACCENT_RED,
                    border: Some(theme::DANGER_BORDER),
                },
                true,
            )
            .clicked()
                || ui.input(|i| i.key_pressed(Key::Enter))
            {
                outcome = DialogOutcome::Confirmed;
            }
            if widgets::action_button(
                ui,
                Icon::ChevronLeft,
                "Cancel",
                ButtonColors {
                    fill: theme::SURFACE_SUNKEN,
                    foreground: theme::INK,
                    border: Some(theme::DIVIDER),
                },
                true,
            )
            .clicked()
            {
                outcome = DialogOutcome::Cancelled;
            }
        });
    if outcome == DialogOutcome::Open && modal.should_close() {
        outcome = DialogOutcome::Cancelled;
    }
    outcome
}
