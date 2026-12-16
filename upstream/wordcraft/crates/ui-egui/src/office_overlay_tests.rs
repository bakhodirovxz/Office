// Added by the office overlay patch queue. MIT OR Apache-2.0.
//! Tests of the brand overlay. They assert the overlay's behaviour when it is active (`OFFICE_OVERLAY_DIR` set at
//! build time) and upstream's behaviour when it is not.

use crate::office_overlay as o;

#[test]
fn rebrand_follows_the_overlay() {
    if o::ACTIVE {
        assert_eq!(o::rebrand("About WordCraft"), format!("About {}", o::app_name()));
        assert_eq!(
            o::rebrand("A free, open-source word processor.\nPart of the Crafting Apps from the ArtCraft team."),
            "A free, open-source word processor."
        );
        assert_eq!(o::rebrand("Open"), "Open");
        assert!(!o::attribution().is_empty());
    } else {
        assert_eq!(o::rebrand("About WordCraft"), "About WordCraft");
        assert_eq!(o::attribution(), "");
    }
}

#[test]
fn the_about_blurb_loses_its_upstream_sentence_through_the_catalog_lookup() {
    let blurb = crate::i18n::tr(crate::i18n::Lang::EN, "WordCraft");
    assert_eq!(blurb, if o::ACTIVE { o::app_name() } else { "WordCraft" });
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
    let defs = crate::theme::font_definitions(false, false);
    for (key, bytes) in o::FALLBACK_FONTS {
        for ch in UZBEK_TEXT.chars().filter(|c| !c.is_whitespace()) {
            assert_eq!(cmap_has(bytes, ch), Some(true), "{key} has no glyph for {ch:?} (U+{:04X})", ch as u32);
        }
    }
    for (family, stack) in &defs.families {
        let last = stack.last().map(String::as_str);
        assert!(matches!(last, Some("office-fallback-sans" | "office-fallback-mono")), "{family:?} ends with {last:?}");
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
        assert_ne!(tr(latn, "Home"), "Home");
        assert_ne!(tr(cyrl, "Home"), "Home");
    } else {
        assert_eq!(code("uz-Latn-UZ"), None);
        assert!(Lang::from_code("uz-latn").is_none());
    }
}

#[test]
fn russian_gets_our_rows_and_keeps_upstreams() {
    use crate::i18n::{Lang, tr};
    let ru = Lang::from_code("ru").expect("ru");
    if o::CATALOG_RU.is_empty() {
        assert_eq!(tr(ru, "Transliterate"), "Transliterate");
        return;
    }
    assert_eq!(tr(ru, "Transliterate"), "Транслитерация");
    assert_eq!(tr(ru, "Latin to Cyrillic"), "С латиницы на кириллицу");
    // Upstream's own Russian wins: every plain, escape-free row of its file reads back unchanged.
    let mut checked = 0;
    for line in include_str!("i18n/ru.tsv").lines().filter(|l| !l.starts_with('#') && !l.contains("\\")) {
        if let [context, source, translation] = line.split('\t').collect::<Vec<_>>()[..]
            && context.is_empty()
        {
            assert_eq!(tr(ru, source), o::rebrand(translation), "{source}");
            checked += 1;
        }
    }
    assert!(checked > 1000, "{checked} upstream rows checked");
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

/// The shared `lang` setting reaches the app's catalog language (patches/wordcraft/0126): `auto` leaves the app's own choice, a fixed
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

/// The shared `theme` beats the saved interface theme at start, `system` included (patches/wordcraft/0132); tests and the web read none.
#[test]
fn shared_theme_wins_over_the_saved_theme_at_start() {
    use crate::theme::Appearance;
    use suite_core::settings::Theme;
    assert_eq!(o::shared_theme_code(), None, "tests never read the user's settings");
    for own in Appearance::ALL {
        assert_eq!(o::theme_at_start(own, None), own);
        for shared in [Theme::System, Theme::Light, Theme::Dark] {
            assert_eq!(o::theme_at_start(own, Some(shared.tag())).code(), shared.tag());
        }
    }
}

/// The web `?theme=` value: a known tag wins, anything else keeps the app's own (patches/wordcraft/0138).
#[test]
fn web_theme_param_keeps_own_on_garbage() {
    use crate::theme::Appearance;
    for own in Appearance::ALL {
        assert_eq!(o::theme_at_start(own, Some("bogus")), own);
        assert_eq!(o::theme_at_start(own, Some("")), own);
        assert_eq!(o::theme_at_start(own, Some("dark")).code(), "dark");
    }
}

/// The media parts of a docx package: name -> bytes.
fn media_parts(docx: &[u8]) -> std::collections::BTreeMap<String, Vec<u8>> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(docx)).expect("a zip package");
    let mut out = std::collections::BTreeMap::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).unwrap();
        if f.name().unwrap().starts_with("word/media/") {
            let mut b = Vec::new();
            std::io::Read::read_to_end(&mut f, &mut b).unwrap();
            out.insert(f.name().unwrap().to_string(), b);
        }
    }
    out
}

/// wordcraft/0146 (phase 6 WP12): the payload of `wordcraft:autosave` and an explicit Save of an opened, edited document both keep its
/// picture, byte for byte, because both are the same writer over the same document. The WP12 runs' 5,752 B payloads without the picture
/// were faithful: the picture was no longer in the document (taps on the emulator had moved it and the typing then replaced it, as a
/// typed key replaces a selected picture); this test also pins that both outputs drop it alike then.
#[test]
fn autosave_and_save_keep_the_picture_of_an_opened_document() {
    use serde_json::json;
    // A docx like the WP12 fixture (scripts/mobile/fixtures/phone-ux.docx): a heading, text, a picture of about 50 kB, text.
    let png = {
        let img = image::RgbaImage::from_fn(160, 100, |x, y| image::Rgba([((x * 7) ^ (y * 13)) as u8, (x * y) as u8, (x + y * 3) as u8, 255]));
        let mut b = Vec::new();
        image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut b), image::ImageFormat::Png).unwrap();
        b
    };
    let mut src = crate::WordApp::new(wordcraft_engine::Session::new(wordcraft_doc::Document::new()), Default::default());
    src.run("text.insert", json!({"text": "Phone reading test\nSalom dunyo.\n"})).unwrap();
    src.run("insert.picture", json!({"data": wordcraft_engine::cmd::insert::base64_encode(&png), "width": 160})).unwrap();
    let file = wordcraft_engine::io::save_bytes("phone-ux.docx", &src.session.doc).unwrap();
    assert_eq!(media_parts(&file).into_values().collect::<Vec<_>>(), vec![png.clone()], "the source file has the picture");

    // Opened as the web host opens `wordcraft:open` (the inbox), edited at the start of the heading.
    let mut a = crate::WordApp::new(wordcraft_engine::Session::new(wordcraft_doc::Document::new()), Default::default());
    a.services.inbox = Some(std::sync::Arc::new(std::sync::Mutex::new(vec![("phone-ux.docx".to_string(), file)])));
    a.drain_inbox();
    a.session.sel = wordcraft_engine::Selection::caret(wordcraft_doc::Pos::body(0, 0));
    a.run("text.insert", json!({"text": "Lifecycle тест "})).unwrap();
    assert!(a.session.dirty);

    let auto = o::autosave_bytes(&a, "phone-ux.docx").unwrap();
    let saved = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = saved.clone();
    a.services.download = Some(Box::new(move |_: &str, b: &[u8]| {
        *sink.lock().unwrap() = b.to_vec();
        Ok(())
    }));
    a.execute("file.save", json!({})).unwrap();
    let saved = saved.lock().unwrap().clone();
    for (what, bytes) in [("autosave", &auto), ("save", &saved)] {
        assert_eq!(media_parts(bytes).into_values().collect::<Vec<_>>(), vec![png.clone()], "{what} keeps the picture");
        let back = wordcraft_engine::io::open_bytes("phone-ux.docx", bytes).unwrap();
        assert!(back.plain_text(wordcraft_doc::StoryRef::Body).starts_with("Lifecycle тест Phone reading test"), "{what} has the edit");
    }

    // A typed key over the selected picture replaces it (Word does the same): then neither output has it, alike.
    let mut b = crate::WordApp::new(wordcraft_engine::Session::new(wordcraft_doc::Document::new()), Default::default());
    b.services.inbox = Some(std::sync::Arc::new(std::sync::Mutex::new(vec![("phone-ux.docx".to_string(), saved.clone())])));
    b.drain_inbox();
    let mut at = None;
    for (i, block) in b.session.doc.body.iter().enumerate() {
        if let wordcraft_doc::Block::Para(p) = block.as_ref()
            && let Some(&off) = p.object_offsets().first()
        {
            at = Some(wordcraft_doc::Pos::body(i, off));
        }
    }
    let pos = at.expect("the picture's paragraph");
    let end = wordcraft_doc::Pos { off: pos.off + wordcraft_doc::para::OBJ.len_utf8(), ..pos.clone() };
    b.run("select.range", json!({"anchor": pos, "focus": end})).unwrap();
    b.run("text.insert", json!({"text": "E"})).unwrap();
    assert!(media_parts(&o::autosave_bytes(&b, "phone-ux.docx").unwrap()).is_empty(), "the picture was replaced");
}

/// The whole editor in a window of `w` x `h` points, a blank document open (wordcraft/0195 tests).
fn editor(w: f32, h: f32) -> egui_kittest::Harness<'static, crate::WordApp> {
    let a = crate::WordApp::new(wordcraft_engine::Session::new(wordcraft_doc::Document::new()), crate::Services::default());
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(w, h)).build_ui_state(
        |ui, app: &mut crate::WordApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        a,
    );
    h.run_steps(4);
    h
}

fn count(h: &egui_kittest::Harness<'static, crate::WordApp>, label: &str) -> usize {
    use egui_kittest::kittest::Queryable;
    h.query_all_by_label(label).count()
}

fn tap_tab(h: &mut egui_kittest::Harness<'static, crate::WordApp>, tab: &str) {
    use egui_kittest::kittest::Queryable;
    // The tab row is drawn first: its button comes before any of the ribbon's with the same name.
    h.query_all_by_role_and_label(egui::accesskit::Role::Button, tab).next().expect("the tab").click();
    h.run_steps(3);
}

/// F13: a phone in landscape (915 x 412, 800 x 360 points) shows the ribbon's tab row only; a tap on a tab drops that tab's ribbon over the
/// page, and a command in it, the same tab again, Esc or a tap on the page put it away. The page keeps its place under the dropped ribbon.
#[test]
fn a_short_window_shows_the_ribbon_tabs_and_drops_a_tab_down_on_a_tap() {
    for (w, hgt) in [(915.0, 412.0), (800.0, 360.0)] {
        let mut h = editor(w, hgt);
        assert!(count(&h, "Insert") > 0, "{w}x{hgt}: the tab row is shown");
        assert_eq!(count(&h, "Paste (⌘V)"), 0, "{w}x{hgt}: the ribbon body is not");
        let page = h.state().canvas.viewport.expect("the page is drawn");
        // A phone opens a document without the keyboard (wordcraft/0145, 0190): the page has no focus until the user taps it.
        h.ctx.memory_mut(|m| m.stop_text_input());
        (h.state_mut().canvas.focused, h.state_mut().canvas.want_focus) = (false, false);
        if let Some((id, _)) = h.state().canvas.widget_id {
            h.ctx.memory_mut(|m| m.surrender_focus(id));
        }
        h.run_steps(2);
        assert!(!h.state().canvas.focused, "{w}x{hgt}: the page has no keyboard focus");
        tap_tab(&mut h, "Home");
        assert!(count(&h, "Paste (⌘V)") > 0, "{w}x{hgt}: a tap on Home drops its ribbon down");
        assert!(
            !h.state().canvas.focused && !h.state().canvas.want_focus,
            "{w}x{hgt}: and does not raise the soft keyboard (the page stays unfocused)"
        );
        assert_eq!(h.state().canvas.viewport, Some(page), "{w}x{hgt}: over the page, which does not move");
        {
            use egui_kittest::kittest::Queryable;
            h.get_by_label("Format Painter").click();
        }
        h.run_steps(3);
        assert_eq!(count(&h, "Paste (⌘V)"), 0, "{w}x{hgt}: a command puts it away");
        assert!(h.state().session.painter.is_some(), "{w}x{hgt}: and ran (Format Painter armed)");
        tap_tab(&mut h, "Insert");
        assert!(count(&h, "Paste (⌘V)") == 0 && count(&h, "Blank Page") > 0, "{w}x{hgt}: the Insert tab drops down");
        tap_tab(&mut h, "Insert");
        assert_eq!(count(&h, "Blank Page"), 0, "{w}x{hgt}: the same tab again puts it away");
        tap_tab(&mut h, "Insert");
        h.key_press(egui::Key::Escape);
        h.run_steps(2);
        assert_eq!(count(&h, "Blank Page"), 0, "{w}x{hgt}: Esc puts it away");
        tap_tab(&mut h, "Insert");
        let on_page = egui::pos2(page.center().x, page.max.y - 20.0);
        h.event(egui::Event::PointerMoved(on_page));
        h.event(egui::Event::PointerButton { pos: on_page, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() });
        h.event(egui::Event::PointerButton { pos: on_page, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() });
        h.run_steps(3);
        assert_eq!(count(&h, "Blank Page"), 0, "{w}x{hgt}: a tap on the page puts it away");
    }
}

/// A window of normal height keeps upstream's ribbon: shown without a tap, and a tap on the tab showing leaves it shown.
#[test]
fn a_tall_window_keeps_its_ribbon() {
    for (w, hgt) in [(1440.0, 900.0), (412.0, 915.0), (915.0, 520.0)] {
        let mut h = editor(w, hgt);
        // The page starts under the title bar (38), the tab row (30) and the ribbon (94), as upstream lays them out.
        let top = |h: &egui_kittest::Harness<'static, crate::WordApp>| h.state().canvas.viewport.expect("the page is drawn").min.y;
        assert!(top(&h) >= 162.0, "{w}x{hgt}: the ribbon is shown");
        tap_tab(&mut h, "Home");
        assert!(top(&h) >= 162.0, "{w}x{hgt}: a tap on its tab leaves it");
    }
}

/// The soft keyboard up in landscape leaves about 170 points: the title bar and the status bar step aside so the caret's line has room.
#[test]
fn a_tiny_window_keeps_its_height_for_the_page() {
    let h = editor(915.0, 200.0);
    assert!(count(&h, "Insert") > 0, "the tab row stays");
    let page = h.state().canvas.viewport.expect("the page is drawn");
    assert!(page.height() >= 150.0, "the page gets all but the tab row: {page:?}");
}

/// The soft keyboard up at 360 dp in landscape leaves about 100 points of page: the caret's line is scrolled fully into it (emulator, 2026-12-03:
/// the caret line stayed just under the keyboard, because the caret rectangle with its margins was taller than the page).
#[test]
fn the_caret_line_is_scrolled_into_a_tiny_page() {
    // 110 points: the 30-point tab row and a page of about 64 points, as at 360 dp with Gboard up.
    let mut h = editor(800.0, 110.0);
    for n in 0..40 {
        h.state_mut().run("text.insert", serde_json::json!({"text": format!("Line {n}")})).unwrap();
        h.state_mut().execute("text.newParagraph", serde_json::json!({})).unwrap();
        h.run_steps(2);
    }
    h.state_mut().canvas.scroll_to_caret = true;
    h.run_steps(3);
    let page = h.state().canvas.viewport.expect("the page is drawn");
    let caret = h.output().platform_output.ime.expect("the page has the caret").cursor_rect;
    assert!(page.height() < 70.0, "a tiny page: {page:?}");
    assert!(page.contains_rect(caret), "the caret {caret:?} is inside the page {page:?}");
}

#[test]
fn the_ribbon_drop_down_waits_a_frame_for_a_focused_field() {
    use o::close_step;
    assert_eq!(close_step(false, false, true, false, false), (true, false), "a press outside closes it");
    assert_eq!(close_step(false, false, true, true, false), (false, true), "a focused field gets one more frame");
    assert_eq!(close_step(false, false, false, true, true), (true, false), "then it closes");
    assert_eq!(close_step(true, false, false, true, false), (true, false), "a command closes it at once");
    assert_eq!(close_step(false, false, false, true, false), (false, false));
}

#[test]
fn the_ribbon_drop_down_survives_the_keyboard_hiding_during_a_tap() {
    use o::peek_kept;
    assert!(peek_kept(true, false), "a short window keeps it");
    assert!(peek_kept(false, true), "the window grew (keyboard hidden) while a finger is down or a flyout is open: it stays");
    assert!(!peek_kept(false, false), "a tall window with nothing under way puts it away (a turn to portrait)");
}
