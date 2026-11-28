//! Bundled fonts: Departure Mono for display text and Geist Mono for body text.
//!
//! Both are under the SIL Open Font License 1.1; the license files sit next to the fonts in
//! `assets/fonts/`. egui's own bundled fonts are not used. Characters these fonts lack, such
//! as Korean, other CJK scripts, and emoji, come from the system font fallback that eframe
//! installs at run time (its `system_fonts` feature). Verified on Ubuntu with Noto CJK and
//! DejaVu installed by the ignored test in `tests/fonts.rs`: Korean and Han came from Noto
//! Sans CJK, and emoji from DejaVu Sans, in monochrome. Other systems are not verified.

use std::sync::Arc;

use eframe::egui::{FontData, FontDefinitions, FontFamily};

/// Font family for display text (Departure Mono).
pub const DISPLAY: &str = "cmux-display";
/// Font family for body text (Geist Mono Regular).
pub const MONO: &str = "cmux-mono";
/// Font family for medium body text (Geist Mono Medium).
pub const MONO_MEDIUM: &str = "cmux-mono-medium";
/// Font family for bold body text (Geist Mono Bold).
pub const MONO_BOLD: &str = "cmux-mono-bold";

const DEPARTURE_MONO: &[u8] = include_bytes!("../../../assets/fonts/DepartureMono-Regular.otf");
const GEIST_MONO_REGULAR: &[u8] = include_bytes!("../../../assets/fonts/GeistMono-Regular.ttf");
const GEIST_MONO_MEDIUM: &[u8] = include_bytes!("../../../assets/fonts/GeistMono-Medium.ttf");
const GEIST_MONO_BOLD: &[u8] = include_bytes!("../../../assets/fonts/GeistMono-Bold.ttf");

/// Font definitions with the bundled fonts and the app's named families.
///
/// Each family falls back to the other bundled fonts before the system fallback, so a glyph
/// Departure Mono lacks is drawn in Geist Mono, and the reverse.
pub fn definitions() -> FontDefinitions {
    let mut defs = FontDefinitions::empty();
    let fonts = [
        ("departure-mono", DEPARTURE_MONO),
        ("geist-mono-regular", GEIST_MONO_REGULAR),
        ("geist-mono-medium", GEIST_MONO_MEDIUM),
        ("geist-mono-bold", GEIST_MONO_BOLD),
    ];
    for (name, bytes) in fonts {
        defs.font_data
            .insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
    }

    let chain = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
    let body = chain(&["geist-mono-regular", "departure-mono"]);
    defs.families.insert(
        FontFamily::Name(DISPLAY.into()),
        chain(&["departure-mono", "geist-mono-regular"]),
    );
    defs.families
        .insert(FontFamily::Name(MONO.into()), body.clone());
    defs.families.insert(
        FontFamily::Name(MONO_MEDIUM.into()),
        chain(&["geist-mono-medium", "geist-mono-regular", "departure-mono"]),
    );
    defs.families.insert(
        FontFamily::Name(MONO_BOLD.into()),
        chain(&["geist-mono-bold", "geist-mono-regular", "departure-mono"]),
    );
    defs.families.insert(FontFamily::Monospace, body.clone());
    defs.families.insert(FontFamily::Proportional, body);
    defs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_family_starts_with_a_bundled_font() {
        let defs = definitions();
        for family in [DISPLAY, MONO, MONO_MEDIUM, MONO_BOLD] {
            let chain = &defs.families[&FontFamily::Name(family.into())];
            assert!(defs.font_data.contains_key(&chain[0]), "{family}");
        }
        assert_eq!(
            defs.families[&FontFamily::Monospace][0],
            "geist-mono-regular"
        );
    }

    #[test]
    fn bundled_fonts_are_real_font_files() {
        // OpenType files start with "OTTO"; TrueType files with 0x00010000.
        assert_eq!(&DEPARTURE_MONO[..4], b"OTTO");
        for ttf in [GEIST_MONO_REGULAR, GEIST_MONO_MEDIUM, GEIST_MONO_BOLD] {
            assert_eq!(&ttf[..4], &[0, 1, 0, 0]);
        }
    }
}
