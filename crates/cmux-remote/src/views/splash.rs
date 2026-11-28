//! The boot splash, ported from `ios/CmuxRemote/UI/SplashView.swift`.
//!
//! A fake boot log reveals one line every 110 ms. READY, the last line, is also followed by
//! the 110 ms line delay; then the splash waits 420 ms more, fades out for 180 ms, and reports
//! that it is done. The caret blinks every 380 ms.

use eframe::egui::{self, Color32, Ui};

use crate::anim;
use crate::theme::{self, Weight};

/// Delay between revealed lines, in seconds.
pub const PER_LINE_DELAY: f64 = 0.110;
/// Pause after the line delay that follows READY, in seconds.
pub const POST_READY_DELAY: f64 = 0.420;
/// Fade-out before the splash reports it is done, in seconds.
pub const CROSSFADE_DELAY: f64 = 0.180;
/// Caret blink interval, in seconds.
pub const CARET_INTERVAL: f64 = 0.380;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Style {
    Banner,
    Meta,
    Divider,
    StepOk,
    Ready,
}

struct Line {
    prefix: &'static str,
    body: String,
    suffix: &'static str,
    style: Style,
}

fn lines() -> Vec<Line> {
    let line = |prefix, body: &str, suffix, style| Line {
        prefix,
        body: body.to_owned(),
        suffix,
        style,
    };
    vec![
        line("▓▓▓▓▓▓", " CMUX REMOTE ", "▓▓▓▓▓▓", Style::Banner),
        line("", &version_text(), "", Style::Meta),
        line("", "─────────────────────────", "", Style::Divider),
        line("[", " ok ", "] rust runtime", Style::StepOk),
        line("[", " ok ", "] secret service", Style::StepOk),
        line("[", " ok ", "] tailscale resolver", Style::StepOk),
        line("[", " ok ", "] websocket", Style::StepOk),
        line("[", " READY ", "]", Style::Ready),
    ]
}

/// The meta line, `v<version>  build <build>`, as on iOS. The version is the crate version
/// (`CFBundleShortVersionString` on iOS). The build is `CMUX_REMOTE_BUILD` at compile time
/// (`CFBundleVersion`), or `dev` for a local build that release tooling did not number.
pub fn version_text() -> String {
    format!(
        "v{}  build {}",
        env!("CARGO_PKG_VERSION"),
        option_env!("CMUX_REMOTE_BUILD").unwrap_or("dev")
    )
}

/// The number of lines in the boot log.
pub fn line_count() -> usize {
    lines().len()
}

/// When the splash reports that it is done, in seconds after it started.
pub fn total_duration() -> f64 {
    // Each line is followed by one delay, including the last (the Swift loop sleeps after
    // every line), then the post-ready pause and the crossfade.
    let lines = u32::try_from(line_count()).unwrap_or(u32::MAX);
    f64::from(lines) * PER_LINE_DELAY + POST_READY_DELAY + CROSSFADE_DELAY
}

/// How many lines are visible `elapsed` seconds after the splash started.
pub fn revealed_lines(elapsed: f64) -> usize {
    if elapsed < 0.0 {
        return 1;
    }
    // Whole steps only; the count is small and positive.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let steps = (elapsed / PER_LINE_DELAY).floor() as usize;
    (steps + 1).min(line_count())
}

/// Splash progress, kept by the app between frames.
#[derive(Debug, Clone, Default)]
pub struct SplashState {
    started_at: Option<f64>,
}

impl SplashState {
    /// Draws the splash. Returns true once it has finished.
    pub fn show(&mut self, ui: &mut Ui) -> bool {
        let now = ui.input(|i| i.time);
        let started = *self.started_at.get_or_insert(now);
        let elapsed = now - started;
        let total = total_duration();
        if elapsed >= total {
            return true;
        }

        let all = lines();
        let count = revealed_lines(elapsed);
        let caret_on = (elapsed / CARET_INTERVAL).floor().rem_euclid(2.0) < 1.0;
        let dissolve_start = total - CROSSFADE_DELAY;
        let opacity = if elapsed >= dissolve_start {
            // `.animation(.easeOut(duration: 0.18), value: prepareDissolve)`. Narrowing to
            // f32 for an opacity in 0..=1 is intended.
            #[allow(clippy::cast_possible_truncation)]
            let t = anim::ease_out((elapsed - dissolve_start) / CROSSFADE_DELAY) as f32;
            1.0 - t
        } else {
            1.0
        };

        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0.0, theme::CANVAS);
        let content = egui::Rect::from_min_max(
            rect.min + egui::vec2(22.0, 80.0),
            rect.max - egui::vec2(22.0, 0.0),
        );
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(content));
        child.set_opacity(opacity);
        child.spacing_mut().item_spacing.y = 6.0;
        for line in all.iter().take(count) {
            show_line(&mut child, line, caret_on && line.style == Style::Ready);
        }
        if count < all.len() {
            child.label(
                theme::display(if caret_on { "█" } else { " " }, 13.0).color(theme::ACCENT_GREEN),
            );
        }

        // Wake up for the next line, caret flip, or fade frame.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(30));
        false
    }
}

fn show_line(ui: &mut Ui, line: &Line, caret_on: bool) {
    let segments = |ui: &mut Ui, parts: &[(&str, Color32)], size: f32| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (text, color) in parts {
                ui.label(theme::display(*text, size).color(*color));
            }
        });
    };
    match line.style {
        Style::Banner => segments(
            ui,
            &[
                (line.prefix, theme::MUTED),
                (&line.body, theme::ACCENT_GREEN),
                (line.suffix, theme::MUTED),
            ],
            14.0,
        ),
        Style::Meta => {
            ui.label(theme::mono(&line.body, 11.0, Weight::Regular).color(theme::MUTED));
        }
        Style::Divider => {
            ui.label(theme::display(&line.body, 12.0).color(theme::DIVIDER));
        }
        Style::StepOk => segments(
            ui,
            &[
                (line.prefix, theme::MUTED),
                (&line.body.to_uppercase(), theme::ACCENT_GREEN),
                (line.suffix, theme::INK),
            ],
            12.0,
        ),
        Style::Ready => {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let text = format!("{}{}{}", line.prefix, line.body, line.suffix);
                egui::Frame::new()
                    .fill(theme::ACCENT_GREEN)
                    .inner_margin(egui::Margin::symmetric(8, 3))
                    .show(ui, |ui| {
                        ui.label(theme::display(text, 13.0).color(theme::CANVAS));
                    });
                if caret_on {
                    ui.label(theme::display("█", 13.0).color(theme::ACCENT_GREEN));
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timing_matches_swift() {
        // Eight lines at 110 ms each, then 420 ms and 180 ms.
        assert_eq!(line_count(), 8);
        assert!((total_duration() - 1.48).abs() < 1e-9);
        assert_eq!(revealed_lines(0.0), 1);
        assert_eq!(revealed_lines(0.109), 1);
        assert_eq!(revealed_lines(0.111), 2);
        assert_eq!(revealed_lines(0.771), 8);
        assert_eq!(revealed_lines(5.0), 8);
    }

    #[test]
    fn version_line_follows_swift() {
        let text = version_text();
        let expected_build = option_env!("CMUX_REMOTE_BUILD").unwrap_or("dev");
        assert_eq!(
            text,
            format!("v{}  build {expected_build}", env!("CARGO_PKG_VERSION"))
        );
    }
}
