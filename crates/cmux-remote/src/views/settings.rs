//! Settings, ported from `ios/CmuxRemote/Settings/SettingsView.swift`.
//!
//! Copy that names iOS reads "desktop" here; see `docs/specs/0003-app-shell.md`.

use eframe::egui::{self, Frame, Margin, Ui};

use crate::icons::Icon;
use crate::theme::{self, Weight};
use crate::view_model::{ConnectionState, MIN_PORT, TestNotificationStatus, UiAction, ViewModel};
use crate::widgets::{self, ButtonColors, FieldStyle};

/// Demo mode description. The App Review sentence of the iOS copy is dropped.
pub const DEMO_DESCRIPTION: &str = "Explore the app without a Mac or Tailscale. Demo workspaces, terminals, and notifications are preloaded.";
/// Notifications toggle description.
pub const NOTIFICATIONS_DESCRIPTION: &str = "Only events that require your input appear as desktop banners. Inbox history and badges remain available.";
/// Test notification description.
pub const TEST_DESCRIPTION: &str = "Local injection appears in Inbox immediately without waiting for cmux. A desktop banner is requested only when the setting above is enabled. The round-trip status separately verifies the relay → cmux → events.stream path.";

/// The connection tutorial: title and detail of each step.
pub const GUIDE_STEPS: [(&str, &str); 5] = [
    (
        "Start cmux and Tailscale on your Mac.",
        "This computer and your Mac must be on the same tailnet.",
    ),
    (
        "Start the relay in Terminal on your Mac.",
        "swift run cmux-relay serve --config ~/.cmuxremote/relay.json",
    ),
    (
        "Make the listen address in relay.json reachable.",
        "This computer needs the relay bound to 0.0.0.0:4399 or your Tailscale IP.",
    ),
    (
        "Enter the host and port under Mac Connection.",
        "Use a 100.x Tailscale IP or tailnet DNS name. The default port is 4399.",
    ),
    (
        "Select Save and Reconnect.",
        "When Workspaces appear, you are connected. If not, check the relay and Tailscale on your Mac.",
    ),
];

/// The status line next to the connection dot.
pub fn connection_label(state: &ConnectionState) -> String {
    match state {
        ConnectionState::Connected => "connected".to_owned(),
        ConnectionState::Connecting => "connecting…".to_owned(),
        ConnectionState::Recovering => "waiting for relay; retrying automatically".to_owned(),
        ConnectionState::Error(message) => format!("error: {message}"),
        ConnectionState::Disconnected => "disconnected".to_owned(),
    }
}

fn status_color(status: &TestNotificationStatus) -> egui::Color32 {
    match status {
        TestNotificationStatus::Failed(_) => theme::ACCENT_RED,
        TestNotificationStatus::Sent => theme::ACCENT_GREEN,
        _ => theme::MUTED,
    }
}

/// Draws Settings. Emits actions into `actions`.
pub fn show(ui: &mut Ui, vm: &mut ViewModel, bottom_inset: f32, actions: &mut Vec<UiAction>) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            #[allow(clippy::cast_possible_truncation)]
            let bottom = (40.0 + bottom_inset).round().clamp(0.0, 127.0) as i8;
            Frame::new()
                .inner_margin(Margin {
                    left: 18,
                    right: 18,
                    top: 16,
                    bottom,
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 18.0;
                    ui.label(theme::display("settings", 28.0).color(theme::INK));
                    guide(ui);
                    demo_section(ui, vm, actions);
                    connection_section(ui, vm, actions);
                    notifications_section(ui, vm, actions);
                    device_section(ui, actions);
                });
        });
}

fn wrapped(ui: &mut Ui, text: &str, size: f32, color: egui::Color32) {
    ui.add(egui::Label::new(theme::mono(text, size, Weight::Regular).color(color)).wrap());
}

fn guide(ui: &mut Ui) {
    widgets::panel_frame(theme::SECTION_RADIUS).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 10.0;
        widgets::rule(ui, Some("tutorial"));
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 12.0;
            for (i, (title, detail)) in GUIDE_STEPS.iter().enumerate() {
                guide_step(ui, i + 1, title, detail);
            }
        });
    });
}

fn guide_step(ui: &mut Ui, number: usize, title: &str, detail: &str) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        Frame::new()
            .fill(theme::SURFACE_SUNKEN)
            .stroke(theme::hairline(theme::DIVIDER))
            .corner_radius(theme::radius(theme::STEP_RADIUS))
            .show(ui, |ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(22.0), egui::Sense::hover());
                widgets::display_mark(
                    ui,
                    rect.center(),
                    &format!("{number:02}"),
                    11.0,
                    theme::ACCENT_GREEN,
                );
            });
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.add(
                egui::Label::new(theme::mono(title, 13.0, Weight::Medium).color(theme::INK)).wrap(),
            );
            wrapped(ui, detail, 11.0, theme::MUTED);
        });
    });
}

fn demo_section(ui: &mut Ui, vm: &mut ViewModel, actions: &mut Vec<UiAction>) {
    widgets::section(ui, "demo mode", |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        wrapped(ui, DEMO_DESCRIPTION, 11.0, theme::MUTED);
        let on = vm.settings.demo_mode;
        let (icon, label, fill) = if on {
            (
                Icon::CheckmarkSealFill,
                "[ EXIT DEMO MODE ]",
                theme::ACCENT_YELLOW,
            )
        } else {
            (Icon::PlayRectangle, "[ TRY DEMO MODE ]", theme::ACCENT_BLUE)
        };
        if widgets::action_button(ui, icon, label, ButtonColors::filled(fill), true).clicked() {
            vm.settings.demo_mode = !on;
            actions.push(UiAction::SetDemoMode(!on));
        }
    });
}

fn connection_section(ui: &mut Ui, vm: &mut ViewModel, actions: &mut Vec<UiAction>) {
    widgets::section(ui, "mac connection", |ui| {
        ui.spacing_mut().item_spacing.y = 14.0;
        ui.label(theme::display("HOST", 10.0).color(theme::MUTED));
        widgets::text_field(
            ui,
            &mut vm.settings.host,
            &FieldStyle {
                hint: "100.x.x.x or mac.tailnet.ts.net".to_owned(),
                size: 13.0,
                height: 36.0,
                corner: theme::KEYCAP_RADIUS,
                padding_x: 12,
                label: "Host".to_owned(),
            },
            None,
        );
        ui.label(theme::display("PORT", 10.0).color(theme::MUTED));
        ui.horizontal(|ui| {
            ui.label(theme::display(vm.settings.port.to_string(), 14.0).color(theme::ACCENT_BLUE));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                widgets::stepper(ui, &mut vm.settings.port, MIN_PORT..=u16::MAX, "port");
            });
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let connection = &vm.workspaces.connection;
            widgets::status_dot(ui, super::connection_color(connection));
            ui.label(
                theme::mono(connection_label(connection), 11.0, Weight::Regular)
                    .color(theme::MUTED),
            );
        });
        if widgets::action_button(
            ui,
            Icon::ArrowClockwise,
            "[ SAVE AND RECONNECT ]",
            ButtonColors::filled(theme::ACCENT_GREEN),
            true,
        )
        .clicked()
        {
            actions.push(UiAction::SaveAndReconnect {
                host: vm.settings.host.clone(),
                port: vm.settings.port,
            });
        }
    });
}

fn notifications_section(ui: &mut Ui, vm: &mut ViewModel, actions: &mut Vec<UiAction>) {
    widgets::section(ui, "notifications", |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        ui.horizontal_top(|ui| {
            let toggle_width = 51.0 + 12.0;
            ui.allocate_ui(egui::vec2(ui.available_width() - toggle_width, 0.0), |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.label(theme::display("DESKTOP NOTIFICATIONS", 11.0).color(theme::INK));
                    wrapped(ui, NOTIFICATIONS_DESCRIPTION, 11.0, theme::MUTED);
                });
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                let mut on = vm.settings.local_notifications_enabled;
                if widgets::toggle(ui, &mut on, "Desktop notifications").changed() {
                    vm.settings.local_notifications_enabled = on;
                    actions.push(UiAction::SetLocalNotificationsEnabled(on));
                }
            });
        });

        wrapped(ui, TEST_DESCRIPTION, 11.0, theme::MUTED);
        let sending = vm.settings.local_test_status.is_sending()
            || vm.settings.round_trip_status.is_sending();
        if widgets::action_button(
            ui,
            Icon::BellBadge,
            "[ SEND TEST NOTIFICATION ]",
            ButtonColors::filled(theme::ACCENT_BLUE),
            !sending,
        )
        .clicked()
        {
            actions.push(UiAction::TriggerTestNotification);
        }
        for (prefix, status) in [
            ("local", &vm.settings.local_test_status),
            ("round-trip", &vm.settings.round_trip_status),
        ] {
            if let Some(line) = status.label() {
                ui.label(
                    theme::mono(format!("{prefix}: {line}"), 11.0, Weight::Regular)
                        .color(status_color(status)),
                );
            }
        }
    });
}

fn device_section(ui: &mut Ui, actions: &mut Vec<UiAction>) {
    widgets::section(ui, "device", |ui| {
        if widgets::action_button(
            ui,
            Icon::Xmark,
            "[ UNPAIR THIS DEVICE ]",
            ButtonColors {
                fill: theme::SURFACE_SUNKEN,
                foreground: theme::ACCENT_RED,
                border: Some(theme::DANGER_BORDER),
            },
            true,
        )
        .clicked()
        {
            actions.push(UiAction::Unpair);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_labels_match_swift() {
        assert_eq!(connection_label(&ConnectionState::Connected), "connected");
        assert_eq!(
            connection_label(&ConnectionState::Connecting),
            "connecting…"
        );
        assert_eq!(
            connection_label(&ConnectionState::Error("relay offline".into())),
            "error: relay offline"
        );
        assert_eq!(
            connection_label(&ConnectionState::Recovering),
            "waiting for relay; retrying automatically"
        );
    }

    #[test]
    fn copy_does_not_mention_ios() {
        let mut all = vec![
            DEMO_DESCRIPTION,
            NOTIFICATIONS_DESCRIPTION,
            TEST_DESCRIPTION,
        ];
        for (title, detail) in GUIDE_STEPS {
            all.push(title);
            all.push(detail);
        }
        for text in all {
            assert!(!text.contains("iOS") && !text.contains("iPhone"), "{text}");
        }
    }
}
