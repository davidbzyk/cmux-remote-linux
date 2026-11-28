//! cmux Remote for Linux: the egui app.
//!
//! The shell (theme, fonts, splash, tab bar, Settings, Workspaces) renders from the plain
//! structs in [`view_model`] and reports user intents as [`view_model::UiAction`]s. See
//! `docs/specs/0003-app-shell.md`. [`wiring`] runs it on the relay client; see
//! `docs/specs/0005-wiring.md`.

#![forbid(unsafe_code)]

pub mod active_state;
pub mod anim;
pub mod app;
pub mod cli;
pub mod composer;
pub mod fonts;
pub mod icons;
pub mod layout;
pub mod logging;
pub mod theme;
pub mod view_model;
pub mod views;
pub mod widgets;
pub mod wiring;
