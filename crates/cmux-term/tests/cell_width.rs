//! Ported from `ios/CmuxRemoteTests/TerminalCellWidthTests.swift`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use cmux_term::{AnsiAttr, cell_columns, parse, row_columns};

#[test]
fn ascii_uses_single_column() {
    assert_eq!(cell_columns('A'), 1);
}

#[test]
fn hangul_uses_two_columns() {
    assert_eq!(cell_columns('한'), 2);
    assert_eq!(cell_columns('글'), 2);
}

#[test]
fn cjk_and_emoji_use_two_columns() {
    assert_eq!(cell_columns('漢'), 2);
    assert_eq!(cell_columns('✅'), 2);
}

#[test]
fn combining_mark_uses_no_additional_column() {
    assert_eq!(cell_columns('\u{0301}'), 0);
}

#[test]
fn row_width_adds_wide_glyph_columns() {
    let row = parse("A한B", AnsiAttr::DEFAULT);
    assert_eq!(row_columns(&row), 4);
}

// Table edges read from `TerminalCellWidth.swift`.

#[test]
fn enclosing_marks_and_format_characters_are_zero_width() {
    assert_eq!(cell_columns('\u{20DD}'), 0); // enclosing circle (Me)
    assert_eq!(cell_columns('\u{200D}'), 0); // zero-width joiner (Cf)
    assert_eq!(cell_columns('\u{FEFF}'), 0); // byte-order mark (Cf)
}

#[test]
fn wide_table_edges_match_swift() {
    for (ch, columns) in [
        ('\u{10FF}', 1),
        ('\u{1100}', 2),
        ('\u{115F}', 2),
        ('\u{1160}', 1),
        ('\u{2E7F}', 1),
        ('\u{2E80}', 2),
        ('\u{A4CF}', 2),
        ('\u{A4D0}', 1),
        ('\u{AC00}', 2),
        ('\u{D7A3}', 2),
        ('\u{25FF}', 1),
        ('\u{2600}', 2),
        ('\u{27BF}', 2),
        ('\u{27C0}', 1),
        ('\u{FF01}', 2),
        ('\u{FF60}', 2),
        ('\u{FF61}', 1),
        ('\u{1F300}', 2),
        ('\u{1FAFF}', 2),
        ('\u{1FB00}', 1),
        ('\u{20000}', 2),
        ('\u{3FFFD}', 2),
        ('\u{3FFFE}', 1),
    ] {
        assert_eq!(cell_columns(ch), columns, "U+{:04X}", u32::from(ch));
    }
}

#[test]
fn control_characters_count_as_one_column_like_ios() {
    assert_eq!(cell_columns('\t'), 1);
    assert_eq!(cell_columns('\u{7}'), 1);
}
