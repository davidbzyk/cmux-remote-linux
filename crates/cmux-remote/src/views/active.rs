//! A placeholder for the ACTIVE tab. The terminal view arrives in M4.
//!
//! It keeps the iOS header controls that matter for navigation: back to Workspaces (the tab
//! bar is hidden on ACTIVE, as on iOS) and the surface drawer.

use eframe::egui::{self, Frame, Margin, Ui};

use crate::icons::Icon;
use crate::layout::SizeClass;
use crate::theme::{self, Weight};
use crate::view_model::ViewModel;
use crate::widgets;

/// What the placeholder asks the shell to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveEvent {
    /// Go back to Workspaces (`onBack`).
    Back,
    /// Open the surface drawer.
    OpenDrawer,
}

/// Draws the placeholder.
pub fn show(ui: &mut Ui, vm: &ViewModel, size_class: SizeClass) -> Option<ActiveEvent> {
    let mut event = None;
    Frame::new()
        .inner_margin(Margin {
            left: 18,
            right: 18,
            top: 16,
            bottom: 16,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if widgets::header_icon_button(ui, Icon::ChevronLeft, "Back").clicked() {
                    event = Some(ActiveEvent::Back);
                }
                let title = vm
                    .workspaces
                    .selected_id
                    .as_ref()
                    .and_then(|id| vm.workspaces.workspaces.iter().find(|w| &w.id == id))
                    .map_or_else(|| "no workspace".to_owned(), |w| w.name.clone());
                ui.label(theme::mono(title, 15.0, Weight::Medium).color(theme::INK));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::header_icon_button(ui, Icon::SidebarRight, "Surfaces").clicked() {
                        event = Some(ActiveEvent::OpenDrawer);
                    }
                });
            });
            ui.add_space(24.0);
            widgets::rule(ui, Some("active"));
            ui.vertical_centered(|ui| {
                ui.add_space(48.0);
                ui.label(
                    theme::display("[ terminal view arrives in M4 ]", 13.0).color(theme::MUTED),
                );
                let layout = match size_class {
                    SizeClass::Compact => "compact window: phone stack",
                    SizeClass::Regular => "regular window: command deck",
                };
                ui.label(theme::mono(layout, 11.0, Weight::Regular).color(theme::MUTED));
            });
        });
    event
}
