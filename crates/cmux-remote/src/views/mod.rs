//! The screens. Each one reads the view model and pushes [`crate::view_model::UiAction`]s.

pub mod accessory;
pub mod active;
pub mod dialogs;
pub mod drawer;
pub mod inbox;
pub mod passthrough;
pub mod settings;
pub mod splash;
pub mod tab_bar;
pub mod terminal;
pub mod workspaces;

use eframe::egui::Color32;

use crate::theme;
use crate::view_model::ConnectionState;

/// The color of the connection dot. Settings and the Workspaces header use the same mapping.
pub fn connection_color(state: &ConnectionState) -> Color32 {
    match state {
        ConnectionState::Connected => theme::ACCENT_GREEN,
        ConnectionState::Connecting | ConnectionState::Recovering => theme::ACCENT_YELLOW,
        ConnectionState::Disconnected => theme::MUTED,
        ConnectionState::Error(_) => theme::ACCENT_RED,
    }
}
