//! A placeholder for the INBOX tab. The notification list arrives in M5.

use eframe::egui::{Frame, Margin, Ui};

use crate::theme::{self, Weight};
use crate::view_model::ViewModel;
use crate::widgets;

/// Draws the placeholder.
pub fn show(ui: &mut Ui, vm: &ViewModel) {
    Frame::new()
        .inner_margin(Margin {
            left: 18,
            right: 18,
            top: 16,
            bottom: 16,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 18.0;
            ui.label(theme::display("inbox", 28.0).color(theme::INK));
            widgets::rule(ui, Some("notifications"));
            ui.vertical_centered(|ui| {
                ui.add_space(24.0);
                ui.label(theme::display("[ inbox arrives in M5 ]", 13.0).color(theme::MUTED));
                ui.label(
                    theme::mono(
                        format!("{} unread", vm.inbox.unread_count()),
                        11.0,
                        Weight::Regular,
                    )
                    .color(theme::MUTED),
                );
            });
        });
}
