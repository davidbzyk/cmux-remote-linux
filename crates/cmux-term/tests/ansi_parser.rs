//! Ported from `ios/CmuxRemoteTests/ANSIParserTests.swift`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cmux_term::{AnsiAttr, AnsiColor, NamedColor, Rgb, SourceGeometry, parse};

#[test]
fn plain_text() {
    let cells = parse("hello", AnsiAttr::DEFAULT);
    assert_eq!(cells.len(), 5);
    assert_eq!(cells[0].character, 'h');
    assert_eq!(cells[0].attr, AnsiAttr::DEFAULT);
}

#[test]
fn color_then_reset() {
    let cells = parse("\u{1B}[31mred\u{1B}[0mok", AnsiAttr::DEFAULT);
    assert_eq!(cells.len(), 5);
    assert_eq!(cells[0].attr.fg, AnsiColor::Named(NamedColor::Red));
    assert_eq!(cells[3].attr, AnsiAttr::DEFAULT);
}

#[test]
fn bold() {
    let cells = parse("\u{1B}[1mbold\u{1B}[0m", AnsiAttr::DEFAULT);
    assert!(cells[0].attr.bold);
    assert!(cells[3].attr.bold);
}

#[test]
fn extended_foreground_and_background_colors() {
    let cells = parse("\u{1B}[38;5;202;48;2;10;20;30mX", AnsiAttr::DEFAULT);
    assert_eq!(cells[0].attr.fg, AnsiColor::Indexed(202));
    assert_eq!(cells[0].attr.bg, AnsiColor::Rgb(Rgb::new(10, 20, 30)));
}

#[test]
fn exact_rgb_foreground_and_background_colors() {
    let cells = parse(
        "\u{1B}[38;2;125;207;255;48;2;157;124;216mX",
        AnsiAttr::DEFAULT,
    );
    assert_eq!(cells[0].attr.fg, AnsiColor::Rgb(Rgb::new(125, 207, 255)));
    assert_eq!(cells[0].attr.bg, AnsiColor::Rgb(Rgb::new(157, 124, 216)));
}

#[test]
fn bright_background_color() {
    let cells = parse("\u{1B}[104mX", AnsiAttr::DEFAULT);
    assert_eq!(cells[0].attr.bg, AnsiColor::Bright(NamedColor::Blue));
}

#[test]
fn unknown_escape_is_dropped() {
    let cells = parse("\u{1B}[?25lhi", AnsiAttr::DEFAULT);
    assert_eq!(cells.len(), 2);
}

#[test]
fn unknown_sgr_code_does_not_hang_and_preserves_text() {
    let cells = parse("\u{1B}[999mX", AnsiAttr::DEFAULT);
    assert_eq!(cells.len(), 1);
    assert_eq!(cells[0].character, 'X');
    assert_eq!(cells[0].attr, AnsiAttr::DEFAULT);
}

#[test]
fn private_producer_geometry_annotates_only_its_declared_scalar_span() {
    let cells = parse("\u{1B}[?2026;3;1;1z☀\u{1B}[32mX", AnsiAttr::DEFAULT);

    assert_eq!(
        cells.iter().map(|c| c.character).collect::<Vec<_>>(),
        ['☀', 'X']
    );
    assert_eq!(
        cells[0].source,
        Some(SourceGeometry {
            column: 3,
            cell_width: 1,
            scalar_count: 1
        })
    );
    assert_eq!(cells[1].source, None);
    assert_eq!(cells[1].attr.fg, AnsiColor::Named(NamedColor::Green));
}

#[test]
fn malformed_private_producer_geometry_does_not_leak_to_following_text() {
    let cells = parse("\u{1B}[?2026;0;1;2z☀\u{1B}[31mX", AnsiAttr::DEFAULT);

    assert_eq!(
        cells.iter().map(|c| c.character).collect::<Vec<_>>(),
        ['☀', 'X']
    );
    assert!(cells.iter().all(|c| c.source.is_none()));
    assert_eq!(cells[1].attr.fg, AnsiColor::Named(NamedColor::Red));
}

// Behavior the Swift tests do not pin, read from `ANSIParser.swift`.

#[test]
fn trailing_lone_escape_becomes_a_cell() {
    let cells = parse("a\u{1B}", AnsiAttr::DEFAULT);
    assert_eq!(
        cells.iter().map(|c| c.character).collect::<Vec<_>>(),
        ['a', '\u{1B}']
    );
}

#[test]
fn escape_followed_by_anything_but_bracket_drops_both_scalars() {
    // Only the ESC and the scalar after it are dropped; an OSC body is not consumed.
    let cells = parse("\u{1B}]x\u{1B}(B", AnsiAttr::DEFAULT);
    assert_eq!(
        cells.iter().map(|c| c.character).collect::<Vec<_>>(),
        ['x', 'B']
    );
}

#[test]
fn unterminated_csi_swallows_the_rest_of_the_row() {
    let cells = parse("ok\u{1B}[38;5", AnsiAttr::DEFAULT);
    assert_eq!(cells.len(), 2);
}

#[test]
fn empty_sgr_resets_and_empty_fields_are_skipped() {
    let cells = parse("\u{1B}[1;31m\u{1B}[mA\u{1B}[1;;4mB", AnsiAttr::DEFAULT);
    assert_eq!(cells[0].attr, AnsiAttr::DEFAULT);
    assert!(cells[1].attr.bold);
    assert!(cells[1].attr.underline);
}

#[test]
fn sgr_off_codes_and_defaults() {
    let cells = parse(
        "\u{1B}[1;4;33;44mA\u{1B}[22;24;39;49mB\u{1B}[95mC",
        AnsiAttr::DEFAULT,
    );
    assert_eq!(cells[0].attr.fg, AnsiColor::Named(NamedColor::Yellow));
    assert_eq!(cells[0].attr.bg, AnsiColor::Named(NamedColor::Blue));
    assert_eq!(cells[1].attr, AnsiAttr::DEFAULT);
    assert_eq!(cells[2].attr.fg, AnsiColor::Bright(NamedColor::Magenta));
}

#[test]
fn extended_color_components_are_clamped_and_truncated_forms_ignored() {
    let cells = parse("\u{1B}[38;5;999;48;2;-4;300;7mX", AnsiAttr::DEFAULT);
    assert_eq!(cells[0].attr.fg, AnsiColor::Indexed(255));
    assert_eq!(cells[0].attr.bg, AnsiColor::Rgb(Rgb::new(0, 255, 7)));

    let truncated = parse("\u{1B}[38;2;1;2mX", AnsiAttr::DEFAULT);
    assert_eq!(truncated[0].attr.fg, AnsiColor::Default);
}

#[test]
fn base_attributes_apply_until_changed() {
    let base = AnsiAttr {
        bold: true,
        ..AnsiAttr::DEFAULT
    };
    let cells = parse("a\u{1B}[0mb", base);
    assert!(cells[0].attr.bold);
    assert!(!cells[1].attr.bold);
}

#[test]
fn width_marker_spans_count_scalars_and_cancel_on_other_csi() {
    let cells = parse("\u{1B}[?2026;0;2;2zab", AnsiAttr::DEFAULT);
    assert_eq!(
        cells[0].source,
        Some(SourceGeometry {
            column: 0,
            cell_width: 2,
            scalar_count: 2
        })
    );
    assert_eq!(cells[1].source, None);

    // An SGR between the marker and its span cancels the marker.
    let cancelled = parse("\u{1B}[?2026;0;2;1z\u{1B}[31ma", AnsiAttr::DEFAULT);
    assert_eq!(cancelled[0].source, None);
}

#[test]
fn width_marker_rejects_bad_fields() {
    for marker in [
        "\u{1B}[?2026;-1;1;1z",
        "\u{1B}[?2026;0;0;1z",
        "\u{1B}[?2026;0;1;0z",
        "\u{1B}[?2026;0;1z",
        "\u{1B}[?2026;0;1;1;1z",
        "\u{1B}[?2025;0;1;1z",
        "\u{1B}[?2026;9223372036854775807;1;1z",
        "\u{1B}[?2026;0;1;1.5z",
        "\u{1B}[?2026;;1;1z",
    ] {
        let cells = parse(&format!("{marker}a"), AnsiAttr::DEFAULT);
        assert_eq!(cells.len(), 1, "{marker:?}");
        assert_eq!(cells[0].source, None, "{marker:?}");
    }
}
