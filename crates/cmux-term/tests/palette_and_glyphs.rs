//! The ANSI-to-theme mapping, the 256-color palette, and `TerminalGlyph`, read from
//! `ios/CmuxRemote/Terminal/TerminalView.swift` (the Swift tests check them only through
//! rendered pixels).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cmux_term::{
    AnsiColor, FontMetrics, NamedColor, PaletteColor, Rgb, TerminalLayoutPolicy, ThemeColor,
    indexed_color, text_style_string,
};

#[test]
fn named_colors_resolve_to_tokyo_night_theme_tokens() {
    for (color, token) in [
        (AnsiColor::Default, ThemeColor::TerminalText),
        (AnsiColor::Named(NamedColor::Black), ThemeColor::MutedDim),
        (AnsiColor::Named(NamedColor::Red), ThemeColor::AccentRed),
        (AnsiColor::Named(NamedColor::Green), ThemeColor::AccentGreen),
        (
            AnsiColor::Named(NamedColor::Yellow),
            ThemeColor::AccentYellow,
        ),
        (AnsiColor::Named(NamedColor::Blue), ThemeColor::AccentBlue),
        (
            AnsiColor::Named(NamedColor::Magenta),
            ThemeColor::AccentMagenta,
        ),
        (AnsiColor::Named(NamedColor::Cyan), ThemeColor::AccentCyan),
        (
            AnsiColor::Named(NamedColor::White),
            ThemeColor::TerminalText,
        ),
        (AnsiColor::Bright(NamedColor::Red), ThemeColor::AccentRed),
        (AnsiColor::Bright(NamedColor::Black), ThemeColor::MutedDim),
    ] {
        assert_eq!(color.resolve(), PaletteColor::Theme(token), "{color:?}");
    }
    assert_eq!(
        AnsiColor::Rgb(Rgb::new(1, 2, 3)).resolve(),
        PaletteColor::Rgb(Rgb::new(1, 2, 3))
    );
}

#[test]
fn system_indexed_colors_follow_the_swift_table() {
    let expected = [
        PaletteColor::Theme(ThemeColor::MutedDim),
        PaletteColor::Theme(ThemeColor::AccentRed),
        PaletteColor::Theme(ThemeColor::AccentGreen),
        PaletteColor::Theme(ThemeColor::AccentYellow),
        PaletteColor::Theme(ThemeColor::AccentBlue),
        PaletteColor::Theme(ThemeColor::AccentMagenta),
        PaletteColor::Theme(ThemeColor::AccentCyan),
        PaletteColor::Theme(ThemeColor::TerminalText),
        PaletteColor::Theme(ThemeColor::Muted),
        PaletteColor::Theme(ThemeColor::AccentRed),
        PaletteColor::Theme(ThemeColor::AccentGreen),
        PaletteColor::Theme(ThemeColor::AccentYellow),
        PaletteColor::Theme(ThemeColor::AccentBlue),
        PaletteColor::Theme(ThemeColor::AccentMagenta),
        PaletteColor::Theme(ThemeColor::AccentCyan),
        PaletteColor::Rgb(Rgb::new(255, 255, 255)),
    ];
    for (index, color) in expected.iter().enumerate() {
        assert_eq!(
            indexed_color(u8::try_from(index).unwrap()),
            *color,
            "{index}"
        );
    }
}

#[test]
fn color_cube_and_gray_ramp_match_xterm() {
    assert_eq!(indexed_color(16), PaletteColor::Rgb(Rgb::new(0, 0, 0)));
    assert_eq!(indexed_color(17), PaletteColor::Rgb(Rgb::new(0, 0, 95)));
    assert_eq!(indexed_color(202), PaletteColor::Rgb(Rgb::new(255, 95, 0)));
    assert_eq!(
        indexed_color(231),
        PaletteColor::Rgb(Rgb::new(255, 255, 255))
    );
    assert_eq!(indexed_color(232), PaletteColor::Rgb(Rgb::new(8, 8, 8)));
    assert_eq!(
        indexed_color(255),
        PaletteColor::Rgb(Rgb::new(238, 238, 238))
    );
    assert_eq!(
        AnsiColor::Indexed(202).resolve(),
        PaletteColor::Rgb(Rgb::new(255, 95, 0))
    );
}

#[test]
fn symbol_glyphs_get_text_presentation_and_media_controls_are_substituted() {
    assert_eq!(text_style_string('A'), "A");
    assert_eq!(text_style_string('한'), "한");
    assert_eq!(text_style_string('☀'), "☀\u{FE0E}");
    assert_eq!(text_style_string('→'), "→\u{FE0E}");
    assert_eq!(text_style_string('✔'), "✔\u{FE0E}");
    assert_eq!(text_style_string('😀'), "😀\u{FE0E}");
    assert_eq!(text_style_string('\u{1F900}'), "\u{1F900}");
    assert_eq!(text_style_string('\u{23FA}'), "\u{25CF}\u{FE0E}");
    assert_eq!(text_style_string('\u{23F8}'), "\u{2016}");
    assert_eq!(text_style_string('\u{23F9}'), "\u{25A0}\u{FE0E}");
    assert_eq!(text_style_string('\u{23EB}'), "\u{2191}");
    assert_eq!(text_style_string('\u{23EC}'), "\u{2193}");
    assert_eq!(text_style_string('\u{23ED}'), "\u{226B}");
    assert_eq!(text_style_string('\u{23EE}'), "\u{226A}");
    assert_eq!(text_style_string('\u{23EF}'), "\u{25B6}\u{FE0E}");
}

#[test]
fn font_metrics_follow_the_ios_cell_and_line_rules() {
    let metrics = FontMetrics::from_measurements(11.0, 6.6, 6.75, 13.2, 13.9);
    assert_eq!(metrics.font_size, 11.0);
    assert_eq!(metrics.cell_width, 6.75);
    assert_eq!(metrics.line_height, 16.0);
}

#[test]
fn content_size_follows_the_terminal_view_arithmetic() {
    // viewport columns: Int((width - 16) / cell) + 1
    assert_eq!(TerminalLayoutPolicy::viewport_columns(100.0, 8.0), 11);
    assert_eq!(TerminalLayoutPolicy::viewport_columns(0.0, 8.0), 0);
    assert_eq!(TerminalLayoutPolicy::viewport_columns(100.0, 0.0), 0);

    assert_eq!(TerminalLayoutPolicy::content_columns(11, 80, 3, 90), 90);
    assert_eq!(TerminalLayoutPolicy::content_columns(11, 80, 120, 90), 121);
    assert_eq!(TerminalLayoutPolicy::content_columns(200, 80, -1, 0), 200);

    // width: max(viewport, 16 + columns * cell + 24); height: max(viewport + 1, rows * line + 24)
    assert_eq!(TerminalLayoutPolicy::content_width(300.0, 90, 8.0), 760.0);
    assert_eq!(TerminalLayoutPolicy::content_width(900.0, 90, 8.0), 900.0);
    assert_eq!(TerminalLayoutPolicy::content_height(100.0, 40, 10.0), 424.0);
    assert_eq!(
        TerminalLayoutPolicy::content_height(1_000.0, 40, 10.0),
        1_001.0
    );
}

#[test]
fn content_columns_saturate_at_the_column_cap() {
    assert_eq!(
        TerminalLayoutPolicy::content_columns(10, 80, i64::MAX, 0),
        cmux_term::MAX_COLUMNS
    );
    assert_eq!(
        TerminalLayoutPolicy::content_columns(usize::MAX, usize::MAX, 0, usize::MAX),
        cmux_term::MAX_COLUMNS
    );
}
