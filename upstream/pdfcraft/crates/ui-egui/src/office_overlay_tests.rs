// Added by the office overlay patch queue. MIT OR Apache-2.0.
//! Tests of the brand overlay. They assert the overlay's behaviour when it is active (`OFFICE_OVERLAY_DIR` set at
//! build time) and upstream's behaviour when it is not.

use crate::office_overlay as o;

#[test]
fn rebrand_follows_the_overlay() {
    if o::ACTIVE {
        assert_eq!(o::rebrand("About PdfCraft"), format!("About {}", o::app_name()));
        assert!(!o::rebrand("PdfCraft is drawing without a graphics processor").contains("Craft"));
        assert_eq!(o::rebrand("Open"), "Open");
        assert!(!o::attribution().is_empty());
    } else {
        assert_eq!(o::rebrand("About PdfCraft"), "About PdfCraft");
        assert_eq!(o::attribution(), "");
    }
}

#[test]
fn hidden_commands_follow_the_flags() {
    assert_eq!(o::hidden_command("help.discord"), !o::COMMUNITY);
    assert_eq!(o::hidden_command("help.github"), !o::UPSTREAM_LINKS);
    assert_eq!(o::hidden_command("help.check_updates"), !o::UPDATE_CHECK);
    assert!(!o::hidden_command("help.about"));
}

/// The WP8 test text: Uzbek Latin with U+02BB and U+02BC, Uzbek Cyrillic (ўқғҳ), and the ruble and numero signs.
const UZBEK_TEXT: &str = "Oʻzbekiston gʻoya maʼno Ўзбекистон қўғирчоқ ғоя ҳа ₽ №";

/// Every character of the test text is in the cmap of some face of every interface family, and the overlay's
/// fallback faces come last, so upstream's metrics are unchanged.
#[test]
fn fallback_font_covers_uzbek() {
    use skrifa::MetadataProvider as _;
    if !o::ACTIVE {
        return;
    }
    let defs = crate::theme::font_definitions();
    for (family, stack) in &defs.families {
        let last = stack.last().map(String::as_str);
        assert!(matches!(last, Some("office-fallback-sans" | "office-fallback-mono")), "{family:?} ends with {last:?}");
        for ch in UZBEK_TEXT.chars().filter(|c| !c.is_whitespace()) {
            let found = stack
                .iter()
                .filter_map(|name| defs.font_data.get(name))
                .any(|data| skrifa::FontRef::from_index(&data.font, data.index).is_ok_and(|font| font.charmap().map(ch).is_some()));
            assert!(found, "{family:?} has no glyph for {ch:?} (U+{:04X})", ch as u32);
        }
    }
}

#[test]
fn uzbek_is_offered_only_with_the_overlay_catalogs() {
    use crate::i18n::{Lang, lang_from_tag, tr};
    let code = |tag: &str| lang_from_tag(tag).map(Lang::code);
    if cfg!(office_uz) {
        // Windows script tags, scriptless tags, and the Linux `@cyrillic` modifier.
        assert_eq!(code("uz-Latn-UZ"), Some("uz-latn"));
        assert_eq!(code("uz-Cyrl-UZ"), Some("uz-cyrl"));
        assert_eq!((code("uz"), code("uz-UZ"), code("uz_UZ.UTF-8")), (Some("uz-latn"), Some("uz-latn"), Some("uz-latn")));
        assert_eq!(code("uz_UZ@cyrillic"), Some("uz-cyrl"));
        let (latn, cyrl) = (Lang::from_code("uz-latn").expect("uz-latn"), Lang::from_code("uz-cyrl").expect("uz-cyrl"));
        assert!(latn.name().starts_with("O\u{2bb}zbekcha") && cyrl.name().starts_with("Ўзбекча"));
        assert_ne!(tr(latn, "Save"), "Save");
        assert_ne!(tr(cyrl, "Save"), "Save");
        // The date names follow (Preferences > Date format > Language).
        assert!(pdfcraft_engine::dates::date_language("uz-latn").is_some() && pdfcraft_engine::dates::date_language("uz-cyrl").is_some());
    } else {
        assert_eq!(code("uz-Latn-UZ"), None);
        assert!(pdfcraft_engine::dates::date_language("uz-latn").is_none());
    }
}

/// A fixed shared `lang` beats the saved language (also a fixed one); `auto` and a language the app does not register keep it.
#[test]
fn shared_lang_wins_over_the_saved_language_at_start() {
    assert_eq!(o::language_at_start("auto", Some("en")), "en");
    assert_eq!(o::language_at_start("de", Some("en")), "en");
    assert_eq!(o::language_at_start("de", None), "de");
    assert_eq!(o::language_at_start("auto", None), "auto");
    assert_eq!(o::language_at_start("de", Some("xx")), "de");
}

/// The shared `lang` setting reaches the app's catalog language (patches/pdfcraft/0112): `auto` leaves the app's own choice, a fixed
/// language maps to the code the app registers.
#[test]
fn shared_lang_picks_the_catalog_language() {
    use suite_core::lang::{
        Lang as S,
        LangChoice::{Auto, Fixed},
    };
    assert_eq!(o::code_of(Auto), None);
    assert_eq!(o::shared_lang_code(), None, "tests never read the user's settings");
    for (choice, code) in
        [(Fixed(S::En), "en"), (Fixed(S::Ru), "ru"), (Fixed(S::UzLatn), "uz-latn"), (Fixed(S::UzLatn2026), "uz-latn"), (Fixed(S::UzCyrl), "uz-cyrl")]
    {
        assert_eq!(o::code_of(choice), Some(code));
        if let Some(l) = crate::i18n::Lang::from_code(code) {
            assert_eq!(l.code(), code);
        } else {
            assert!(code.starts_with("uz") && !cfg!(office_uz), "{code} must be registered");
        }
    }
}

/// The shared `theme` beats the saved theme preference at start, `system` included (patches/pdfcraft/0115); tests and the web read none.
#[test]
fn shared_theme_wins_over_the_saved_theme_at_start() {
    use crate::theme::ThemePreference::{Dark, Light, System};
    use suite_core::settings::Theme;
    assert_eq!(o::shared_theme_code(), None, "tests never read the user's settings");
    for own in [System, Light, Dark] {
        assert_eq!(o::theme_at_start(own, None), own);
        for (shared, want) in [(Theme::System, System), (Theme::Light, Light), (Theme::Dark, Dark)] {
            assert_eq!(o::theme_at_start(own, Some(shared.tag())), want);
        }
    }
}

/// The web `?theme=` value: a known tag wins, anything else keeps the app's own (patches/pdfcraft/0120).
#[test]
fn web_theme_param_keeps_own_on_garbage() {
    use crate::theme::ThemePreference::{Dark, Light};
    assert_eq!(o::theme_at_start(Light, Some("bogus")), Light);
    assert_eq!(o::theme_at_start(Light, Some("dark")), Dark);
}

#[test]
fn a_small_window_closes_the_panels_for_the_session_only() {
    let mut app = crate::PdfCraftApp::default();
    app.left_open = true;
    app.right = Some(crate::RightPanel::Comments);
    app.close_panels_for_small_window();
    assert!(!app.left_open && app.right.is_none() && app.right_panel_closed);
    let mut restored = crate::PdfCraftApp::default();
    restored.restore(&app.persist());
    assert!(restored.left_open, "the saved layout keeps the Tools panel");
    assert_eq!(restored.right, Some(crate::RightPanel::Comments));
    assert_eq!(restored.right_panel_closed, false);
    // A panel the user opened afterwards is saved as it is.
    app.right = Some(crate::RightPanel::Bookmarks);
    let mut again = crate::PdfCraftApp::default();
    again.restore(&app.persist());
    assert_eq!(again.right, Some(crate::RightPanel::Bookmarks));
}
