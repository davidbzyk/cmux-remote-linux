//! Text-presentation glyph substitution.
//!
//! Ported from `TerminalGlyph` in `TerminalView.swift`. iOS promotes symbols with a default
//! emoji presentation to the color emoji font when the monospace font lacks them, which draws
//! them oversized in the grid. Appending VARIATION SELECTOR-15 (U+FE0E) asks for the text
//! glyph instead, and eight media-control symbols that have no text glyph on iOS are swapped
//! for look-alikes.
//!
//! Only render-run text uses this; plain text and copied text keep the source scalars.
//! The M4 egui renderer drops U+FE0E at draw time, since egui's fonts have no presentation
//! selectors (`docs/porting-map.md`, the VS-15 row).

/// U+FE0E VARIATION SELECTOR-15, which requests text presentation.
pub const TEXT_PRESENTATION_SELECTOR: char = '\u{FE0E}';

/// The display text for one scalar.
pub fn text_style_string(character: char) -> String {
    if let Some(substitute) = substitution(character) {
        return substitute.to_owned();
    }
    let mut text = String::with_capacity(8);
    text.push(character);
    if may_promote_to_emoji(character) {
        text.push(TEXT_PRESENTATION_SELECTOR);
    }
    text
}

fn substitution(character: char) -> Option<&'static str> {
    Some(match character {
        '\u{23FA}' => "\u{25CF}\u{FE0E}", // ⏺ record → ●
        '\u{23F8}' => "\u{2016}",         // ⏸ pause → ‖
        '\u{23F9}' => "\u{25A0}\u{FE0E}", // ⏹ stop → ■
        '\u{23EB}' => "\u{2191}",         // ⏫ fast up → ↑
        '\u{23EC}' => "\u{2193}",         // ⏬ fast down → ↓
        '\u{23ED}' => "\u{226B}",         // ⏭ next → ≫
        '\u{23EE}' => "\u{226A}",         // ⏮ previous → ≪
        '\u{23EF}' => "\u{25B6}\u{FE0E}", // ⏯ play/pause → ▶
        _ => return None,
    })
}

/// The blocks iOS may color-promote: arrows, miscellaneous technical, enclosed alphanumerics,
/// geometric shapes, miscellaneous symbols, dingbats, miscellaneous symbols and arrows,
/// miscellaneous symbols and pictographs, emoticons, and transport and map symbols.
fn may_promote_to_emoji(character: char) -> bool {
    matches!(
        u32::from(character),
        0x2190..=0x21FF // arrows
            | 0x2300..=0x23FF // miscellaneous technical
            | 0x2460..=0x24FF // enclosed alphanumerics
            | 0x25A0..=0x25FF // geometric shapes
            | 0x2600..=0x26FF // miscellaneous symbols
            | 0x2700..=0x27BF // dingbats
            | 0x2B00..=0x2BFF // miscellaneous symbols and arrows
            | 0x1F300..=0x1F5FF // miscellaneous symbols and pictographs
            | 0x1F600..=0x1F64F // emoticons
            | 0x1F680..=0x1F6FF // transport and map
    )
}
