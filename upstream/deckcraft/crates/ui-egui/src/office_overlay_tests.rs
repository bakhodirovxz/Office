// Added by the office overlay patch queue. MIT OR Apache-2.0.
//! Tests of the brand overlay. They assert the overlay's behaviour when it is active (`OFFICE_OVERLAY_DIR` set at
//! build time) and upstream's behaviour when it is not.

use crate::office_overlay as o;

#[test]
fn rebrand_follows_the_overlay() {
    if o::ACTIVE {
        assert_eq!(o::rebrand("About DeckCraft"), format!("About {}", o::app_name()));
        assert_eq!(o::rebrand("Slides. Part of ArtCraft."), "Slides.");
        assert_eq!(o::rebrand("Open"), "Open");
        assert!(!o::attribution().is_empty());
    } else {
        assert_eq!(o::rebrand("About DeckCraft"), "About DeckCraft");
        assert_eq!(o::attribution(), "");
    }
}

#[test]
fn the_about_dialog_shows_the_product_version() {
    assert!(crate::dialogs::version_line().starts_with(&format!("Version {}", o::VERSION)));
}

/// The WP8 test text: Uzbek Latin with U+02BB and U+02BC, Uzbek Cyrillic (ўқғҳ), and the ruble and numero signs.
const UZBEK_TEXT: &str = "Oʻzbekiston gʻoya maʼno Ўзбекистон қўғирчоқ ғоя ҳа ₽ №";

/// Does a TrueType font's cmap (format 4 or 12) map `c`? A small reader, enough for the fallback subsets.
fn cmap_has(font: &[u8], c: char) -> Option<bool> {
    let u16at = |o: usize| font.get(o..o + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize);
    let u32at = |o: usize| font.get(o..o + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let record = (0..u16at(4)?).map(|i| 12 + i * 16).find(|&r| font.get(r..r + 4) == Some(b"cmap".as_slice()))?;
    let cmap = u32at(record + 8)?;
    let code = c as usize;
    for i in 0..u16at(cmap + 2)? {
        let sub = cmap + u32at(cmap + 4 + i * 8 + 4)?;
        match u16at(sub)? {
            4 => {
                let segs = u16at(sub + 6)? / 2;
                let (ends, starts, deltas, offsets) = (sub + 14, sub + 16 + 2 * segs, sub + 16 + 4 * segs, sub + 16 + 6 * segs);
                for s in 0..segs {
                    if code > u16at(ends + 2 * s)? {
                        continue;
                    }
                    let start = u16at(starts + 2 * s)?;
                    if code < start {
                        break;
                    }
                    let (delta, range) = (u16at(deltas + 2 * s)?, u16at(offsets + 2 * s)?);
                    let glyph = if range == 0 { (code + delta) & 0xFFFF } else { u16at(offsets + 2 * s + range + 2 * (code - start))? };
                    if glyph != 0 {
                        return Some(true);
                    }
                    break;
                }
            }
            12 => {
                for g in 0..u32at(sub + 12)? {
                    let at = sub + 16 + g * 12;
                    if (u32at(at)?..=u32at(at + 4)?).contains(&code) {
                        return Some(true);
                    }
                }
            }
            _ => {}
        }
    }
    Some(false)
}

/// The fallback faces cover every character of the test text, and they come last in every interface family,
/// so upstream's metrics are unchanged.
#[test]
fn fallback_font_covers_uzbek() {
    if !o::ACTIVE {
        return;
    }
    let defs = crate::theme::font_definitions(&[]);
    for (key, bytes) in o::FALLBACK_FONTS {
        for ch in UZBEK_TEXT.chars().filter(|c| !c.is_whitespace()) {
            assert_eq!(cmap_has(bytes, ch), Some(true), "{key} has no glyph for {ch:?} (U+{:04X})", ch as u32);
        }
    }
    for (family, stack) in &defs.families {
        // Last in every family, except that the sans subset precedes the CJK interface face (Latin and Cyrillic must not
        // be drawn with its full-width advances).
        let at = stack.iter().position(|n| n == "office-fallback-sans" || n == "office-fallback-mono").expect("fallback present");
        match stack.iter().position(|n| n.contains("BIZ UDPGothic")) {
            Some(cjk) if stack[at] == "office-fallback-sans" => assert!(at < cjk, "{family:?}: {stack:?}"),
            _ => assert_eq!(at, stack.len() - 1, "{family:?}: {stack:?}"),
        }
    }
}

/// Slides drawn from the font database find a face for U+02BB, U+02BC and Uzbek Cyrillic.
#[test]
fn slide_fonts_cover_okina() {
    if !o::ACTIVE {
        return;
    }
    o::register_document_fonts();
    for c in ['\u{02BB}', '\u{02BC}', 'ў', 'қ', 'ғ', 'ҳ', '₽'] {
        assert!(deckcraft_fonts::FontDb::global().fallback_for(c, 0).is_some(), "no face for {c:?}");
    }
}

/// A deck in Times New Roman (or Times, Liberation Serif, Cambria) is drawn with a serif face when no system font is there (the web).
#[test]
fn times_new_roman_slides_get_the_bundled_serif() {
    let Some((_, serif)) = o::FALLBACK_FONTS.iter().find(|(k, _)| *k == "office-fallback-serif") else { return };
    let db = deckcraft_fonts::FontDb::with_font_dirs(Vec::new());
    assert!(db.add_font(serif.to_vec()) > 0);
    for name in ["Times New Roman", "Times", "Liberation Serif", "Cambria"] {
        let face = db.document_face(name, "Regular");
        assert!(["Tinos", "Liberation Serif", "Caladea"].contains(&face.family.as_str()), "{name} drew with {}", face.family);
    }
}

#[test]
fn uzbek_is_offered_only_with_the_overlay_catalogs() {
    use crate::i18n::{Lang, from_pref, has, normalize_pref, tr};
    if cfg!(office_uz) {
        let code = |tag: &str| Lang::from_tag(tag).map(Lang::code);
        assert_eq!(code("uz-Latn-UZ"), Some("uz-latn"));
        assert_eq!(code("uz-Cyrl-UZ"), Some("uz-cyrl"));
        assert_eq!((code("uz"), code("uz-UZ"), code("uz_UZ.UTF-8")), (Some("uz-latn"), Some("uz-latn"), Some("uz-latn")));
        assert_eq!(code("uz_UZ@cyrillic"), Some("uz-cyrl"));
        assert_eq!(normalize_pref("uz"), Some("uz-latn"));
        let (latn, cyrl) = (from_pref("uz-latn"), from_pref("uz-cyrl"));
        assert!(latn.name().starts_with("O\u{2bb}zbekcha") && cyrl.name().starts_with("Ўзбекча"));
        assert!(has(latn, "Slide Show") && has(cyrl, "Slide Show"));
        assert_ne!(tr(latn, "Slide Show"), "Slide Show");
        assert_eq!(tr(latn, "A string no catalog has"), "A string no catalog has");
    } else {
        assert!(Lang::from_tag("uz-Latn-UZ").is_none());
        assert_eq!(from_pref("uz-latn"), Lang::EN);
    }
    assert_eq!(from_pref("auto"), Lang::EN);
}

#[test]
fn the_language_command_sets_and_rejects() {
    let mut app = crate::SlideApp::new(deckcraft_engine::Session::with_new(), Default::default());
    assert_eq!(app.ui.language, "auto");
    assert!(app.run("app.language.set", serde_json::json!({"language": "klingon"})).is_err());
    assert!(app.run("app.language.set", serde_json::json!({})).is_err());
    assert_eq!(app.ui.language, "auto", "a refused value keeps the setting");
    app.run("app.language.set", serde_json::json!({"language": "en"})).expect("en");
    assert_eq!(app.ui.language, "en");
    let restored: crate::UiState = serde_json::from_str(&serde_json::to_string(&app.ui).expect("ser")).expect("de");
    assert_eq!(restored.language, "en");
    let old: crate::UiState = serde_json::from_str("{\"tab\":\"View\"}").expect("an old ui.json without `language`");
    assert_eq!(old.language, "auto");
}

/// Latin and Cyrillic interface text takes its advances from the sans subset, not from the CJK face (the uz-Cyrl letter
/// spacing bug): `Ў` and `a` are as wide as the subset says, well under a CJK full width.
#[test]
fn cyrillic_is_not_laid_out_in_the_cjk_face() {
    if !o::ACTIVE {
        return;
    }
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::theme::font_definitions(&[]));
    let mut o = ctx.run_ui(Default::default(), |_| {});
    o.textures_delta.clear();
    ctx.fonts_mut(|f| {
        let mut w = |s: &str| f.layout_no_wrap(s.to_string(), egui::FontId::proportional(13.0), egui::Color32::WHITE).size().x;
        let (cyr, lat) = (w("Ўзбекистон"), w("Uzbekistan"));
        assert!(cyr < 10.0 * 13.0 * 0.8, "Cyrillic advance too wide: {cyr}");
        assert!(lat < 10.0 * 13.0 * 0.8, "Latin advance too wide: {lat}");
    });
    let mut o = ctx.run_ui(Default::default(), |_| {});
    o.textures_delta.clear();
}

#[test]
fn russian_is_offered_only_with_the_overlay_catalog() {
    use crate::i18n::{Lang, from_pref, tr};
    if cfg!(office_ru) {
        let ru = from_pref("ru");
        assert_eq!((ru.code(), ru.name()), ("ru", "Русский"));
        assert_eq!(tr(ru, "Transliterate"), "Транслитерация");
        assert_eq!(tr(ru, "Latin to Cyrillic"), "С латиницы на кириллицу");
        assert_eq!(tr(ru, "A string no catalog has"), "A string no catalog has");
    } else {
        assert!(Lang::from_tag("ru").is_none());
    }
}

#[test]
#[allow(clippy::unwrap_used)]
fn shared_dictionary_folders_come_in_order() {
    let root = std::env::temp_dir().join(format!("deckcraft-dictdirs-{}", std::process::id()));
    let (exe, setting) = (root.join("app"), root.join("chosen"));
    std::fs::create_dir_all(exe.join("dictionaries")).unwrap();
    std::fs::create_dir_all(&setting).unwrap();
    // The setting first, then the install folder; a folder that is not there is left out.
    assert_eq!(o::dictionary_dirs(setting.to_str().unwrap(), Some(&exe)), vec![setting.clone(), exe.join("dictionaries")]);
    assert_eq!(o::dictionary_dirs("", Some(&exe)), vec![exe.join("dictionaries")]);
    assert!(o::dictionary_dirs("  ", None).is_empty());
    let _ = std::fs::remove_dir_all(root);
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

/// The shared `lang` setting reaches the app's catalog language (patches/deckcraft/0145): `auto` leaves the app's own choice, a fixed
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
        let l = crate::i18n::from_pref(code);
        if l != crate::i18n::Lang::EN {
            assert_eq!(l.code(), code);
        } else {
            assert!(code == "en" || (code == "ru" && !cfg!(office_ru)) || (code.starts_with("uz") && !cfg!(office_uz)), "{code} must be registered");
        }
    }
}

/// The web `?theme=` value reaches the first-frame hook; anything else is ignored (patches/deckcraft/0154).
#[test]
fn web_theme_param_is_validated() {
    assert_eq!(o::start_theme_param(Some("dark")), Some("dark"));
    assert_eq!(o::start_theme_param(Some("bogus")), None);
    assert_eq!(o::start_theme_param(None), None);
}

/// The shared `theme` beats the saved appearance at start; `system` takes the OS answer and keeps the saved one when the OS gives
/// none (patches/deckcraft/0149). Tests and the web read no setting.
#[test]
fn shared_theme_wins_over_the_saved_appearance_at_start() {
    use crate::theme::Brightness::{Dark, Light};
    use egui::Theme;
    assert_eq!(o::shared_theme_code(), None, "tests never read the user's settings");
    for own in [Light, Dark] {
        for os in [None, Some(Theme::Light), Some(Theme::Dark)] {
            assert_eq!(o::brightness_at_start(own, None, os), own);
            assert_eq!(o::brightness_at_start(own, Some("light"), os), Light);
            assert_eq!(o::brightness_at_start(own, Some("dark"), os), Dark);
        }
        assert_eq!(o::brightness_at_start(own, Some("system"), Some(Theme::Dark)), Dark);
        assert_eq!(o::brightness_at_start(own, Some("system"), Some(Theme::Light)), Light);
        assert_eq!(o::brightness_at_start(own, Some("system"), None), own);
    }
    let tags = [suite_core::settings::Theme::System, suite_core::settings::Theme::Light, suite_core::settings::Theme::Dark].map(|t| t.tag());
    assert_eq!(tags, ["system", "light", "dark"], "the tags this hook matches");
}

/// The whole editor in a window of `w` x `h` points, in the full ribbon or the simple toolbar (deckcraft/0191 tests).
fn editor(w: f32, h: f32, simple: bool) -> egui_kittest::Harness<'static, crate::SlideApp> {
    let app = crate::SlideApp::new(deckcraft_engine::Session::with_new(), crate::Services::default());
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(w, h)).build_ui_state(
        |ui, app: &mut crate::SlideApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    crate::office_toolbar::set_simple(&h.ctx, simple);
    h.run_steps(4);
    h
}

fn count(h: &egui_kittest::Harness<'static, crate::SlideApp>, label: &str) -> usize {
    use egui_kittest::kittest::Queryable;
    h.query_all_by_label(label).count()
}

fn tap_tab(h: &mut egui_kittest::Harness<'static, crate::SlideApp>, tab: &str) {
    use egui_kittest::kittest::Queryable;
    // The tab row is drawn first: its button comes before any of the card's with the same name.
    // The title bar's Home button comes first, the tab's second.
    let skip = usize::from(tab == "Home");
    h.query_all_by_role_and_label(egui::accesskit::Role::Button, tab).nth(skip).expect("the tab").click();
    h.run_steps(3);
}

/// F13: a phone in landscape (915 x 412, 800 x 360 points) shows the ribbon's tab row only; a tap on a tab drops that tab's ribbon over the
/// slide, and a command in it, the same tab again or Esc put it away.
#[test]
fn a_short_window_shows_the_ribbon_tabs_and_drops_a_tab_down_on_a_tap() {
    use egui_kittest::kittest::Queryable;
    for (w, hgt) in [(915.0, 412.0), (800.0, 360.0)] {
        let mut h = editor(w, hgt, false);
        assert!(count(&h, "Insert") > 0, "{w}x{hgt}: the tab row is shown");
        assert_eq!(count(&h, "Paste"), 0, "{w}x{hgt}: the card is not");
        tap_tab(&mut h, "Home");
        assert!(count(&h, "Paste") > 0, "{w}x{hgt}: a tap on Home drops its card down");
        h.query_all_by_role_and_label(egui::accesskit::Role::Button, "Paste").next().expect("Paste").click();
        h.run_steps(3);
        assert_eq!(count(&h, "Paste"), 0, "{w}x{hgt}: a command puts it away");
        tap_tab(&mut h, "Insert");
        assert!(count(&h, "Paste") == 0 && count(&h, "Table") > 0, "{w}x{hgt}: the Insert tab drops down");
        tap_tab(&mut h, "Insert");
        assert_eq!(count(&h, "Table"), 0, "{w}x{hgt}: the same tab again puts it away");
        tap_tab(&mut h, "Insert");
        h.key_press(egui::Key::Escape);
        h.run_steps(2);
        assert_eq!(count(&h, "Table"), 0, "{w}x{hgt}: Esc puts it away");
    }
}

/// A window of normal height keeps upstream's ribbon: shown without a tap.
#[test]
fn a_tall_window_keeps_its_ribbon() {
    for (w, hgt) in [(1440.0, 900.0), (412.0, 915.0), (915.0, 520.0)] {
        let h = editor(w, hgt, false);
        assert!(count(&h, "Paste") > 0, "{w}x{hgt}: the ribbon is shown");
    }
}

/// The soft keyboard up in landscape leaves about 170 points: the title bar, the status bar (drawn without accessible nodes: measured in the
/// browser) and the simple toolbar step aside.
#[test]
fn a_tiny_window_keeps_its_height_for_the_slide() {
    let short = editor(915.0, 412.0, true);
    assert!(count(&short, "Comments") > 0 && count(&short, "Bold") > 0, "a short window keeps its title bar and toolbar");
    let tiny = editor(915.0, 200.0, true);
    assert_eq!(count(&tiny, "Comments"), 0, "the title bar is put away");
    assert_eq!(count(&tiny, "Bold"), 0, "the toolbar is put away");
    let full = editor(915.0, 200.0, false);
    assert!(count(&full, "Insert") > 0, "the full ribbon keeps its tab row");
}

/// deckcraft/0195: a narrow window (a phone) plays the plain full-screen show; its rows do not fit Presenter View.
#[test]
#[allow(clippy::unwrap_used)]
fn a_narrow_window_skips_presenter_view() {
    use egui_kittest::kittest::Queryable as _;
    for (width, presenter) in [(360.0, false), (1100.0, true)] {
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(width, 700.0)).build_ui_state(
            |ui, app: &mut crate::SlideApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            crate::SlideApp::new(deckcraft_engine::Session::with_new(), crate::Services::default()),
        );
        h.state_mut().run("show.presenter", serde_json::json!({"on": true})).unwrap();
        h.state_mut().run("show.start", serde_json::json!({"from": 0})).unwrap();
        h.run_steps(4);
        assert!(h.state().show.is_some(), "{width}: the show runs");
        assert_eq!(h.query_all_by_label("End Show").count() > 0, presenter, "{width}: presenter view shown = {presenter}");
    }
}

#[test]
fn placeholder_prompts_follow_the_interface_language() {
    use crate::i18n::{Lang, set_current, tr};
    use deckcraft_model::PhType;
    deckcraft_render::set_prompt_translator(crate::canvas::translate_prompt);
    let kinds = [PhType::Title, PhType::SubTitle, PhType::Body, PhType::Chart, PhType::Table, PhType::Diagram, PhType::Media, PhType::Picture];
    for kind in kinds {
        let en = kind.prompt();
        set_current(Lang::EN);
        assert_eq!(deckcraft_render::prompt_text(kind), en);
        for lang in ["uz-latn", "uz-cyrl", "ru"].into_iter().filter_map(Lang::from_tag).filter(|l| *l != Lang::EN) {
            set_current(lang);
            let shown = deckcraft_render::prompt_text(kind);
            assert_eq!(shown, tr(lang, en), "{kind:?} in {}", lang.code());
            assert_ne!(shown, en, "{kind:?} has no {} translation", lang.code());
        }
    }
    set_current(Lang::EN);
}
