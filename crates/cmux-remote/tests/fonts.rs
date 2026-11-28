//! Characters the bundled fonts lack, such as Korean, CJK, and emoji, come from the system
//! font fallback. eframe installs `egui_system_font_provider::SystemFontProvider` when its
//! `system_fonts` feature is on and `NativeOptions::system_font_fallback` is true (the
//! default); this test installs the same provider on a headless context.

use std::sync::{Arc, Mutex, PoisonError};

use cmux_remote::fonts;
use eframe::egui::epaint::text::{FallbackRequest, FontInsert, FontProvider};
use eframe::egui::{self, Color32, FontFamily, FontId, RawInput};
use egui_system_font_provider::SystemFontProvider;

/// Records which system font answered each fallback request.
struct Recording {
    inner: SystemFontProvider,
    found: Arc<Mutex<Vec<(String, String)>>>,
}

impl FontProvider for Recording {
    fn font_for(&self, request: &FallbackRequest<'_>) -> Option<FontInsert> {
        let font = self.inner.font_for(request);
        let name = font
            .as_ref()
            .map_or_else(|| "none".to_owned(), |f| f.name.clone());
        self.found
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((request.cluster.to_owned(), name));
        font
    }
}

#[test]
#[ignore = "needs system fonts with Hangul, Han, and emoji; run with --ignored"]
fn missing_glyphs_come_from_system_fonts() {
    let found = Arc::new(Mutex::new(Vec::new()));
    let ctx = egui::Context::default();
    ctx.set_fonts(fonts::definitions());
    ctx.add_font_provider(Arc::new(Recording {
        inner: SystemFontProvider::new(),
        found: Arc::clone(&found),
    }));
    // One pass loads the fonts. Nothing renders here, so the texture upload is discarded.
    let mut output = ctx.run_ui(RawInput::default(), |_| {});
    output.textures_delta.clear();

    let family = FontFamily::Name(fonts::MONO.into());
    // In the order a Korean window title might show them.
    for text in ["한", "漢", "😀"] {
        let galley = ctx.fonts_mut(|f| {
            f.layout_no_wrap(
                text.to_owned(),
                FontId::new(15.0, family.clone()),
                Color32::WHITE,
            )
        });
        assert!(
            galley.rows[0].glyphs[0].uv_rect.size.x > 0.0,
            "{text}: empty glyph"
        );
    }

    let found = found.lock().unwrap_or_else(PoisonError::into_inner).clone();
    for (text, font) in &found {
        // Shown with `--nocapture`, as evidence of which installed font answered.
        println!("{text} -> {font}");
    }
    // The bundled fonts have none of these, so each needed the provider, or a system font
    // the provider already added to the family.
    for text in ["한", "😀"] {
        assert!(
            found
                .iter()
                .any(|(cluster, font)| cluster == text && font.starts_with("system:")),
            "{text} was not served by a system font: {found:?}"
        );
    }
    // 漢 needs no lookup of its own: the CJK font found for 한 covers it.
    assert!(
        found.iter().all(|(cluster, _)| cluster != "漢"),
        "{found:?}"
    );
}
