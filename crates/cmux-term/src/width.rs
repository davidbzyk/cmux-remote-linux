//! How many terminal columns a scalar occupies.
//!
//! Ported from `TerminalCellWidth.swift`. The rules are deliberately the iOS ones, not the
//! East Asian Width tables: a scalar is zero columns when its general category is a
//! nonspacing mark, an enclosing mark, or a format character; two columns when it falls in
//! the Swift wide table; otherwise one. A valid `?2026` width marker from the relay overrides
//! these widths for the scalars it covers; an invalid one is ignored (see `RenderRow`).

use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};

use crate::parser::AnsiCell;

/// The column count of one scalar: 0, 1, or 2.
pub fn cell_columns(character: char) -> usize {
    if is_zero_width(character) {
        0
    } else if is_wide(character) {
        2
    } else {
        1
    }
}

/// The total column count of a parsed row.
pub fn row_columns(cells: &[AnsiCell]) -> usize {
    cells.iter().map(|cell| cell_columns(cell.character)).sum()
}

fn is_zero_width(character: char) -> bool {
    matches!(
        character.general_category(),
        GeneralCategory::NonspacingMark | GeneralCategory::EnclosingMark | GeneralCategory::Format
    )
}

fn is_wide(character: char) -> bool {
    matches!(
        u32::from(character),
        0x1100..=0x115F // Hangul Jamo initial consonants
            | 0x2329..=0x232A
            | 0x2E80..=0xA4CF // CJK radicals, kana, bopomofo, compatibility, Yi
            | 0xAC00..=0xD7A3 // Hangul syllables
            | 0xF900..=0xFAFF // CJK compatibility ideographs
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x2600..=0x27BF // miscellaneous symbols drawn wide with emoji presentation
            | 0x1F300..=0x1FAFF // emoji and symbols terminals draw double-width
            | 0x20000..=0x3FFFD
    )
}
