//! Settings, ported from `ios/CmuxRemote/Settings/SettingsView.swift`.
//!
//! The English text is the app's runtime text: the value in `Localizable.xcstrings` where a
//! key exists, else the Swift literal. Sentences that name iOS, the iPhone, or App Review
//! are adapted for Linux; `docs/porting-map.md` lists each one next to the Swift original.

use eframe::egui::{self, Frame, Margin, Ui};

use crate::icons::Icon;
use crate::theme::{self, Weight};
use crate::view_model::{ConnectionState, MIN_PORT, TestNotificationStatus, UiAction, ViewModel};
use crate::widgets::{self, ButtonColors, FieldStyle};

/// Demo mode description. Swift adds "This is also the App Review evaluation path."
pub const DEMO_DESCRIPTION: &str = "Explore the app without a Mac or Tailscale. Demo workspaces, terminals, and notifications are preloaded.";
/// The notifications toggle label. Swift: `LOCAL IOS NOTIFICATIONS`.
pub const NOTIFICATIONS_LABEL: &str = "LOCAL DESKTOP NOTIFICATIONS";
/// Notifications toggle description. Swift says "iOS banners".
pub const NOTIFICATIONS_DESCRIPTION: &str = "Only events that require your input appear as desktop banners. Inbox history and badges remain available.";
/// Test notification description. Swift says "An iOS banner".
pub const TEST_DESCRIPTION: &str = "Local injection appears in Inbox immediately without waiting for cmux. A desktop banner is requested only when the setting above is enabled. The round-trip status separately verifies the relay → cmux → events.stream path.";

/// The connection tutorial: title and detail of each step.
pub const GUIDE_STEPS: [(&str, &str); 5] = [
    (
        "Start cmux and Tailscale on your Mac.",
        // Swift: "Your iPhone and Mac must be on the same tailnet."
        "This computer and your Mac must be on the same tailnet.",
    ),
    (
        "Start the relay in Terminal on your Mac.",
        "swift run cmux-relay serve --config ~/.cmuxremote/relay.json",
    ),
    (
        "Make the listen address in relay.json reachable.",
        "A physical device requires binding to 0.0.0.0:4399 or your Tailscale IP.",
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
        // `connection.state.recovering`: the English catalog value wins over the Swift
        // `defaultValue`, which starts in lower case.
        ConnectionState::Recovering => "Waiting for relay; retrying automatically".to_owned(),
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
            ui.spacing_mut().item_spacing.y = 0.0;
            Frame::new()
                .inner_margin(widgets::PAGE_MARGIN)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 18.0;
                    ui.label(theme::display("settings", 28.0).color(theme::INK));
                    // Linux: a background task panicked, or the settings file could not be
                    // read or saved.
                    for error in [&vm.internal_error, &vm.settings.config_error]
                        .into_iter()
                        .flatten()
                    {
                        super::workspaces::error_banner(ui, error);
                    }
                    guide(ui);
                    demo_section(ui, vm, actions);
                    connection_section(ui, vm, actions);
                    notifications_section(ui, vm, actions);
                    device_section(ui, vm, actions);
                });
            // `.safeAreaInset(edge: .bottom)` for the floating tab bar.
            ui.add_space(bottom_inset);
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
        widgets::bordered_frame(
            theme::SURFACE_SUNKEN,
            theme::DIVIDER,
            theme::STEP_RADIUS,
            Margin::ZERO,
        )
        .show(ui, |ui| {
            let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(22.0), egui::Sense::hover());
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
        let button = widgets::action_button(ui, icon, label, ButtonColors::filled(fill), true);
        widgets::accessibility_identifier(&button, "DemoModeToggle");
        if button.clicked() {
            // `demoMode.toggle(); onReconnect()`.
            vm.settings.demo_mode = !on;
            actions.push(UiAction::SetDemoMode(!on));
            actions.push(UiAction::Reconnect);
        }
    });
}

fn connection_section(ui: &mut Ui, vm: &mut ViewModel, actions: &mut Vec<UiAction>) {
    widgets::section(ui, "mac connection", |ui| {
        ui.spacing_mut().item_spacing.y = 14.0;
        ui.label(theme::display("HOST", 10.0).color(theme::MUTED));
        let host = widgets::text_field(
            ui,
            &mut vm.settings.host,
            &FieldStyle::cmux(
                "100.x.x.x or mac.tailnet.ts.net",
                13.0,
                36.0,
                theme::KEYCAP_RADIUS,
                12,
                "Host",
            ),
            None,
        );
        // `@AppStorage` stores every edit.
        if host.changed() {
            actions.push(UiAction::SetHost(vm.settings.host.clone()));
        }
        ui.label(theme::display("PORT", 10.0).color(theme::MUTED));
        ui.horizontal(|ui| {
            ui.set_min_height(widgets::STEPPER_SIZE.y);
            ui.label(theme::display(vm.settings.port.to_string(), 14.0).color(theme::ACCENT_BLUE));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::stepper(ui, &mut vm.settings.port, MIN_PORT..=u16::MAX, "port") {
                    actions.push(UiAction::SetPort(vm.settings.port));
                }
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
        // Linux: where the pairing is kept.
        if let Some(line) = &vm.settings.credential_status {
            let color = if line.warning {
                theme::ACCENT_YELLOW
            } else {
                theme::MUTED
            };
            wrapped(ui, &line.text, 11.0, color);
        }
        let button = widgets::action_button(
            ui,
            Icon::ArrowClockwise,
            "[ SAVE AND RECONNECT ]",
            ButtonColors::filled(theme::ACCENT_GREEN),
            true,
        );
        widgets::accessibility_identifier(&button, "ReconnectButton");
        if button.clicked() {
            // `onReconnect`: host and port are already stored.
            actions.push(UiAction::Reconnect);
        }
    });
}

fn notifications_section(ui: &mut Ui, vm: &mut ViewModel, actions: &mut Vec<UiAction>) {
    widgets::section(ui, "notifications", |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        // `Toggle` centers the switch on its two-line label.
        let text_width = ui.available_width() - widgets::SWITCH_SIZE.x - 12.0;
        ui.horizontal(|ui| {
            ui.allocate_ui(egui::vec2(text_width, 0.0), |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.label(theme::display(NOTIFICATIONS_LABEL, 11.0).color(theme::INK));
                    wrapped(ui, NOTIFICATIONS_DESCRIPTION, 11.0, theme::MUTED);
                });
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut on = vm.settings.local_notifications_enabled;
                let toggle = widgets::toggle(ui, &mut on, "Local desktop notifications");
                widgets::accessibility_identifier(&toggle, "LocalNotificationsEnabledToggle");
                if toggle.changed() {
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

fn device_section(ui: &mut Ui, vm: &ViewModel, actions: &mut Vec<UiAction>) {
    widgets::section(ui, "device", |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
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
        // Linux: every unpair step that failed, in order, and whether the pairing on this
        // computer is already gone.
        if let Some(error) = &vm.settings.unpair_error {
            wrapped(ui, error, 11.0, theme::ACCENT_RED);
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
            "Waiting for relay; retrying automatically"
        );
        assert_eq!(
            connection_label(&ConnectionState::Disconnected),
            "disconnected"
        );
    }

    #[test]
    fn only_the_listed_sentences_differ_from_swift() {
        // The Linux copy must not name iOS, the iPhone, or App Review; everything else is
        // the Swift text (see the porting map).
        let mut all = vec![
            DEMO_DESCRIPTION,
            NOTIFICATIONS_LABEL,
            NOTIFICATIONS_DESCRIPTION,
            TEST_DESCRIPTION,
        ];
        for (title, detail) in GUIDE_STEPS {
            all.push(title);
            all.push(detail);
        }
        for text in all {
            let lower = text.to_lowercase();
            assert!(
                !lower.contains("ios")
                    && !lower.contains("iphone")
                    && !lower.contains("app review"),
                "{text}"
            );
        }
        assert_eq!(
            GUIDE_STEPS[2].1,
            "A physical device requires binding to 0.0.0.0:4399 or your Tailscale IP."
        );
    }
}
