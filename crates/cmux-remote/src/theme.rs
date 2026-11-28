//! Design tokens, ported from `ios/CmuxRemote/UI/CmuxTheme.swift`.
//!
//! View code takes every color, font, radius, and shadow from here. If a view needs a value
//! that has no token, add the token first (see `DESIGN.md`).

use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, RichText, Shadow, Stroke, Visuals,
};

use crate::fonts;

// Tokyo Night Storm, with the canvas and terminal taken from the darker Night variant.

/// App background.
pub const CANVAS: Color32 = Color32::from_rgb(0x1A, 0x1B, 0x26);
/// Primary card and panel.
pub const SURFACE: Color32 = Color32::from_rgb(0x24, 0x28, 0x3B);
/// Hover and selected.
pub const SURFACE_RAISED: Color32 = Color32::from_rgb(0x29, 0x2E, 0x42);
/// Inset panels and inputs.
pub const SURFACE_SUNKEN: Color32 = Color32::from_rgb(0x1F, 0x23, 0x35);
/// The deepest panel, behind the terminal.
pub const TERMINAL: Color32 = Color32::from_rgb(0x16, 0x16, 0x1E);
/// Fill behind the terminal canvas.
pub const TERMINAL_VIEWPORT_BG: Color32 = Color32::from_rgb(0x00, 0x00, 0x00);

/// Primary foreground.
pub const INK: Color32 = Color32::from_rgb(0xC0, 0xCA, 0xF5);
/// Secondary foreground.
pub const INK_DIM: Color32 = Color32::from_rgb(0xA9, 0xB1, 0xD6);
/// Comment grey, secondary labels.
pub const MUTED: Color32 = Color32::from_rgb(0x56, 0x5F, 0x89);
/// Separators.
pub const MUTED_DIM: Color32 = Color32::from_rgb(0x41, 0x48, 0x68);

/// Hairline borders.
pub const DIVIDER: Color32 = Color32::from_rgb(0x3B, 0x42, 0x61);
/// Stronger borders.
pub const BORDER: Color32 = Color32::from_rgb(0x54, 0x5C, 0x7E);

/// Primary action.
pub const ACCENT_BLUE: Color32 = Color32::from_rgb(0x7A, 0xA2, 0xF7);
/// Informational accent.
pub const ACCENT_CYAN: Color32 = Color32::from_rgb(0x7D, 0xCF, 0xFF);
/// Informational accent.
pub const ACCENT_TEAL: Color32 = Color32::from_rgb(0x1A, 0xBC, 0x9C);
/// Focus, submit, success, online.
pub const ACCENT_GREEN: Color32 = Color32::from_rgb(0x9E, 0xCE, 0x6A);
/// Demo and warning states.
pub const ACCENT_YELLOW: Color32 = Color32::from_rgb(0xE0, 0xAF, 0x68);
/// Accent.
pub const ACCENT_ORANGE: Color32 = Color32::from_rgb(0xFF, 0x9E, 0x64);
/// Errors and destructive states.
pub const ACCENT_RED: Color32 = Color32::from_rgb(0xF7, 0x76, 0x8E);
/// Accent.
pub const ACCENT_MAGENTA: Color32 = Color32::from_rgb(0xBB, 0x9A, 0xF7);
/// Accent.
pub const ACCENT_PURPLE: Color32 = Color32::from_rgb(0x9D, 0x7C, 0xD8);

/// Unstyled terminal output: near white, so it reads as body text.
pub const TERMINAL_TEXT: Color32 = Color32::from_rgb(0xF1, 0xF2, 0xF8);
/// Terminal selection fill: accent blue at 38%.
pub const TERMINAL_SELECTION_FILL: Color32 =
    Color32::from_rgba_unmultiplied_const(0x7A, 0xA2, 0xF7, 97);
/// Terminal selection outline: terminal text at 92%, a cue that does not rely on color.
pub const TERMINAL_SELECTION_OUTLINE: Color32 =
    Color32::from_rgba_unmultiplied_const(0xF1, 0xF2, 0xF8, 235);
/// Selection handles and controls.
pub const TERMINAL_SELECTION_CONTROL: Color32 = ACCENT_BLUE;
/// The terminal cursor block: accent green at 85% (`TerminalView.swift:334`).
pub const TERMINAL_CURSOR: Color32 = Color32::from_rgba_unmultiplied_const(0x9E, 0xCE, 0x6A, 217);
/// The CRT scanline band over the terminal canvas: black at 11.46% (alpha 29), the mean
/// darkness of `cmuxScanlines` over the darkened half of each 5 pt cycle, 0.18 × 2/π
/// (`UI/CmuxShaders.metal:13-30`, with the defaults of `UI/CmuxTheme.swift:202`: line height
/// 2.5, intensity 0.18, shift 0.4).
pub const TERMINAL_SCANLINE: Color32 = Color32::from_black_alpha(29);
/// The command field placeholder: ink at 65% (`WorkspaceView.swift:385`).
pub const INK_PLACEHOLDER: Color32 = Color32::from_rgba_unmultiplied_const(0xC0, 0xCA, 0xF5, 166);
/// The new-surface chip border: accent green at 75% (`WorkspaceView.swift:1032`).
pub const ACCENT_GREEN_BORDER: Color32 =
    Color32::from_rgba_unmultiplied_const(0x9E, 0xCE, 0x6A, 191);
/// The battery badge: raised surface at 72% (`WorkspaceView.swift:1079`).
pub const BATTERY_BADGE_FILL: Color32 =
    Color32::from_rgba_unmultiplied_const(0x29, 0x2E, 0x42, 184);

/// The terminal history pill: raised surface at 92% (a desktop addition).
pub const HISTORY_PILL_FILL: Color32 = Color32::from_rgba_unmultiplied_const(0x29, 0x2E, 0x42, 235);
/// The terminal history pill's border: accent yellow at 45% (a desktop addition).
pub const HISTORY_PILL_BORDER: Color32 =
    Color32::from_rgba_unmultiplied_const(0xE0, 0xAF, 0x68, 115);
/// The terminal history pill's HISTORY label (a desktop addition).
pub const HISTORY_LABEL: Color32 = ACCENT_YELLOW;
/// The terminal history pill's Back to live control (a desktop addition).
pub const HISTORY_ACTION: Color32 = ACCENT_BLUE;

/// Border of destructive buttons: accent red at 45% (`UNPAIR THIS DEVICE`).
pub const DANGER_BORDER: Color32 = Color32::from_rgba_unmultiplied_const(0xF7, 0x76, 0x8E, 115);
/// Border of the inline error banner: accent red at 50%.
pub const ERROR_BORDER: Color32 = Color32::from_rgba_unmultiplied_const(0xF7, 0x76, 0x8E, 128);
/// Knob of a toggle switch.
pub const TOGGLE_KNOB: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);
/// The dimming UIKit puts behind alerts, action sheets, and sheets: black at about 40%.
pub const BACKDROP: Color32 = Color32::from_black_alpha(102);

// iOS system colors in the dark appearance. The Swift app reaches
// them through system controls: alerts, action sheets, sheets, Stepper, Toggle, and the
// refresh control. The port always uses the dark appearance; `docs/porting-map.md` explains
// why (a Swift bug).

/// `UIColor.label`.
pub const SYSTEM_LABEL: Color32 = Color32::WHITE;
/// `UIColor.secondaryLabel`: #EBEBF5 at 60%.
pub const SYSTEM_SECONDARY_LABEL: Color32 =
    Color32::from_rgba_unmultiplied_const(0xEB, 0xEB, 0xF5, 153);
/// `UIColor.tertiaryLabel`: #EBEBF5 at 30%. Disabled stepper glyphs and the sheet grabber.
pub const SYSTEM_TERTIARY_LABEL: Color32 =
    Color32::from_rgba_unmultiplied_const(0xEB, 0xEB, 0xF5, 77);
/// `UIColor.placeholderText`: the same #EBEBF5 at 30% as the tertiary label. Text field
/// placeholders; the iPhone screenshot `docs/screenshots/workspaces-empty.png` measures #5C5F6E
/// on the sunken fill.
pub const SYSTEM_PLACEHOLDER: Color32 = SYSTEM_TERTIARY_LABEL;
/// `UIColor.systemBlue`: alert and action sheet buttons. The app sets no accent color.
pub const SYSTEM_BLUE: Color32 = Color32::from_rgb(0x0A, 0x84, 0xFF);
/// `UIColor.systemRed`: destructive action sheet buttons.
pub const SYSTEM_RED: Color32 = Color32::from_rgb(0xFF, 0x45, 0x3A);
/// `UIColor.systemGray`: the refresh control's spinner.
pub const SYSTEM_GRAY: Color32 = Color32::from_rgb(0x8E, 0x8E, 0x93);
/// `UIColor.separator` in the dark appearance: #545458 at 60%. Apple publishes no numbers for
/// it; this is the value Flutter's `CupertinoColors.separator` uses. Not measured from a
/// capture.
pub const SYSTEM_SEPARATOR: Color32 = Color32::from_rgba_unmultiplied_const(0x54, 0x54, 0x58, 153);
/// `UIColor.systemFill`: #787880 at 36%. The off track of a switch.
pub const SYSTEM_FILL: Color32 = Color32::from_rgba_unmultiplied_const(0x78, 0x78, 0x80, 92);
/// `UIColor.quaternarySystemFill`: #767680 at 18%. The stepper background.
pub const SYSTEM_QUATERNARY_FILL: Color32 =
    Color32::from_rgba_unmultiplied_const(0x76, 0x76, 0x80, 46);
/// Alert and action sheet background. iOS blurs what lies behind its alert material; egui
/// has no backdrop blur, and a translucent fill lets the list show through, so this is an
/// opaque stand-in: `UIColor.tertiarySystemBackground` in the dark appearance, #2C2C2E.
/// Not measured from a capture.
pub const SYSTEM_ALERT_FILL: Color32 = Color32::from_rgb(0x2C, 0x2C, 0x2E);
/// A text field inside an alert: `UIColor.systemGray6`, #1C1C1E.
pub const SYSTEM_FIELD_FILL: Color32 = Color32::from_rgb(0x1C, 0x1C, 0x1E);

/// Shadow color for cards: black at 45%.
pub const SOFT_SHADOW: Color32 = Color32::from_black_alpha(115);
/// Shadow color for floating overlays: black at 70%.
pub const HARD_SHADOW: Color32 = Color32::from_black_alpha(179);

/// Corner radius of keycaps, buttons, inputs, and icon buttons.
pub const KEYCAP_RADIUS: u8 = 6;

/// A disabled attachment button's opacity (`.opacity(isEnabled ? 1 : 0.55)`,
/// `AttachmentPicker.swift:29`).
pub const ATTACHMENT_DISABLED_OPACITY: f32 = 0.55;
/// Corner radius of workspace cards, the filter bar, the error banner, and the tab bar's
/// selected-tab highlight.
pub const ROW_RADIUS: u8 = 8;
/// Corner radius of Settings sections.
pub const SECTION_RADIUS: u8 = 10;
/// Default corner radius of hairline-bordered panels and the tab bar.
pub const PANEL_RADIUS: u8 = 12;
/// Corner radius of the numbered tutorial steps.
pub const STEP_RADIUS: u8 = 4;
/// Corner radius of the CMD and LIVE input mode toggle (`WorkspaceView.swift:366`).
pub const TOGGLE_RADIUS: u8 = 5;
/// Corner radius of unread badges.
pub const BADGE_RADIUS: u8 = 3;

/// Letter spacing of display text, in points.
pub const DISPLAY_TRACKING: f32 = 0.4;

/// Width of every hairline border.
pub const HAIRLINE_WIDTH: f32 = 1.0;

/// A 1 pt hairline in `color`.
pub fn hairline(color: Color32) -> Stroke {
    Stroke::new(HAIRLINE_WIDTH, color)
}

/// A uniform corner radius.
pub fn radius(r: u8) -> CornerRadius {
    CornerRadius::same(r)
}

/// Shadow under floating overlays such as the tab bar (radius 24, y 12).
pub fn floating_shadow() -> Shadow {
    Shadow {
        offset: [0, 12],
        blur: 48,
        spread: 0,
        color: HARD_SHADOW,
    }
}

/// Weights of the body font, Geist Mono.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    /// Geist Mono Regular.
    Regular,
    /// Geist Mono Medium.
    Medium,
    /// Geist Mono Bold.
    Bold,
}

/// The display font (Departure Mono) at `size` points.
pub fn display_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(fonts::DISPLAY.into()))
}

/// The body font (Geist Mono) at `size` points.
pub fn mono_font(size: f32, weight: Weight) -> FontId {
    let family = match weight {
        Weight::Regular => fonts::MONO,
        Weight::Medium => fonts::MONO_MEDIUM,
        Weight::Bold => fonts::MONO_BOLD,
    };
    FontId::new(size, FontFamily::Name(family.into()))
}

/// Weights of the system font stand-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemWeight {
    /// SF Pro Regular.
    Regular,
    /// SF Pro Semibold.
    Semibold,
}

/// The stand-in for SF Pro, the iOS system font in alerts, action sheets, and sheet titles.
/// Apple's license for SF Pro grants its use only for mock-ups of interfaces for Apple's own
/// operating systems, so the app cannot ship it; Geist Mono takes its place.
pub fn system_font(size: f32, weight: SystemWeight) -> FontId {
    match weight {
        SystemWeight::Regular => mono_font(size, Weight::Regular),
        SystemWeight::Semibold => mono_font(size, Weight::Bold),
    }
}

/// Display text: Departure Mono with 0.4 pt letter spacing (`cmuxDisplay`).
pub fn display(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text)
        .font(display_font(size))
        .extra_letter_spacing(DISPLAY_TRACKING)
}

/// Body text: Geist Mono (`cmuxMono`).
pub fn mono(text: impl Into<String>, size: f32, weight: Weight) -> RichText {
    RichText::new(text).font(mono_font(size, weight))
}

/// Installs the fonts and the egui style. Safe to call more than once.
pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(fonts::definitions());
    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut_of(egui::Theme::Dark, apply_style);
}

fn apply_style(style: &mut egui::Style) {
    use egui::TextStyle;

    style.text_styles = [
        (TextStyle::Heading, display_font(28.0)),
        (TextStyle::Body, mono_font(13.0, Weight::Regular)),
        (TextStyle::Monospace, mono_font(13.0, Weight::Regular)),
        (TextStyle::Button, display_font(12.0)),
        (TextStyle::Small, mono_font(11.0, Weight::Regular)),
    ]
    .into();
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.visuals = visuals();
}

/// The egui visuals for the theme.
pub fn visuals() -> Visuals {
    let mut v = Visuals::dark();
    v.override_text_color = Some(INK);
    v.panel_fill = CANVAS;
    v.window_fill = SURFACE;
    v.window_stroke = hairline(DIVIDER);
    v.window_corner_radius = radius(PANEL_RADIUS);
    v.window_shadow = floating_shadow();
    v.popup_shadow = floating_shadow();
    v.extreme_bg_color = SURFACE_SUNKEN;
    v.faint_bg_color = SURFACE;
    v.code_bg_color = SURFACE_SUNKEN;
    v.hyperlink_color = ACCENT_BLUE;
    v.warn_fg_color = ACCENT_YELLOW;
    v.error_fg_color = ACCENT_RED;
    v.selection.bg_fill = TERMINAL_SELECTION_FILL;
    v.selection.stroke = hairline(TERMINAL_TEXT);
    v.text_cursor.stroke = Stroke::new(2.0, ACCENT_GREEN);
    // egui paints text field placeholders in the weak text color, whatever color the hint
    // itself carries. iOS uses `placeholderText`.
    v.weak_text_color = Some(SYSTEM_PLACEHOLDER);

    let widget = |fill: Color32, stroke: Color32, fg: Color32| egui::style::WidgetVisuals {
        bg_fill: fill,
        weak_bg_fill: fill,
        bg_stroke: hairline(stroke),
        corner_radius: radius(KEYCAP_RADIUS),
        fg_stroke: Stroke::new(1.0, fg),
        expansion: 0.0,
    };
    v.widgets.noninteractive = widget(SURFACE, DIVIDER, INK);
    v.widgets.inactive = widget(SURFACE_RAISED, DIVIDER, INK);
    v.widgets.hovered = widget(SURFACE_RAISED, BORDER, INK);
    v.widgets.active = widget(SURFACE_SUNKEN, BORDER, INK);
    v.widgets.open = widget(SURFACE_RAISED, BORDER, INK);
    v
}

/// The color of a resolved terminal color: a theme token, or the ANSI escape's own RGB value.
pub fn terminal_color(color: cmux_term::PaletteColor) -> Color32 {
    use cmux_term::{PaletteColor, ThemeColor};
    match color {
        PaletteColor::Rgb(rgb) => Color32::from_rgb(rgb.r, rgb.g, rgb.b),
        PaletteColor::Theme(theme) => match theme {
            ThemeColor::TerminalText => TERMINAL_TEXT,
            ThemeColor::MutedDim => MUTED_DIM,
            ThemeColor::Muted => MUTED,
            ThemeColor::AccentRed => ACCENT_RED,
            ThemeColor::AccentGreen => ACCENT_GREEN,
            ThemeColor::AccentYellow => ACCENT_YELLOW,
            ThemeColor::AccentBlue => ACCENT_BLUE,
            ThemeColor::AccentMagenta => ACCENT_MAGENTA,
            ThemeColor::AccentCyan => ACCENT_CYAN,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opacity_tokens_match_the_swift_alpha() {
        // Swift: accentBlue.opacity(0.38), terminalText.opacity(0.92), black 0.45 and 0.7.
        let alpha = |o: f32| (o * 255.0).round();
        assert_eq!(f32::from(TERMINAL_SELECTION_FILL.a()), alpha(0.38));
        assert_eq!(f32::from(TERMINAL_SELECTION_OUTLINE.a()), alpha(0.92));
        assert_eq!(f32::from(SOFT_SHADOW.a()), alpha(0.45));
        assert_eq!(f32::from(HARD_SHADOW.a()), alpha(0.70));
        assert_eq!(f32::from(DANGER_BORDER.a()), alpha(0.45));
        assert_eq!(f32::from(ERROR_BORDER.a()), alpha(0.50));
    }

    #[test]
    fn display_text_is_tracked() {
        let font = display_font(11.0);
        assert_eq!(font.size, 11.0);
        assert_eq!(font.family, FontFamily::Name(fonts::DISPLAY.into()));
    }
}
