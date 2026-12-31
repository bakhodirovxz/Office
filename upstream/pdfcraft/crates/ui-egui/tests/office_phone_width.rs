// Added by the office overlay patch queue. MIT OR Apache-2.0.
//! QA 2026-12-16 (pdfcraft/0138): at 360 points the find bar, the command palette and the side panels stay inside the window and
//! leave the page most of the width; a fresh document fits the width.

mod support;

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use pdfcraft_ui_egui::{PdfCraftApp, RightPanel};

const FIXTURE: &[u8] = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >> endobj
trailer << /Root 1 0 R >>
%%EOF";

fn phone() -> Harness<'static, PdfCraftApp> {
    let mut h = Harness::builder().with_size(egui::vec2(360.0, 640.0)).build_eframe(move |_cc| {
        let mut app = PdfCraftApp::new();
        app.set_option("language", "en").unwrap();
        app.open_bytes("phone.pdf", None, FIXTURE.to_vec()).expect("fixture opens");
        app
    });
    h.run_steps(6);
    h
}

fn screen() -> egui::Rect {
    egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(360.0, 640.0))
}

fn zoom_and_viewport(h: &mut Harness<'_, PdfCraftApp>) -> (f32, f32) {
    let app = h.state();
    let v = &app.views[app.active.unwrap()];
    (v.zoom, v.viewport_rect().width())
}

#[test]
fn a_fresh_document_fits_the_width_of_a_phone() {
    let mut h = phone();
    let (zoom, vw) = zoom_and_viewport(&mut h);
    // A4 at fit width: the zoom is the viewport less the page margins over the page width in pixels.
    assert!(zoom * 595.0 * 4.0 / 3.0 > vw * 0.65, "page is {} px wide in a {vw} px viewport (zoom {zoom})", zoom * 595.0 * 4.0 / 3.0);
}

fn field_with(h: &Harness<'_, PdfCraftApp>, text: &str) -> egui::Rect {
    h.query_all_by_role(egui::accesskit::Role::TextInput)
        .find(|n| n.accesskit_node().value().as_deref() == Some(text))
        .unwrap_or_else(|| panic!("no text field holding {text:?}"))
        .rect()
}

#[test]
fn the_find_bar_and_the_palette_stay_inside_the_window() {
    let mut h = phone();
    h.state_mut().set_option("find", "needle").unwrap();
    h.run_steps(4);
    let bar = field_with(&h, "needle");
    assert!(screen().contains_rect(bar), "find field {bar:?} is outside {:?}", screen());
    h.state_mut().set_option("palette", "cmd").unwrap();
    h.run_steps(4);
    let hint = field_with(&h, "cmd");
    assert!(screen().contains_rect(hint), "palette field {hint:?} is outside {:?}", screen());
}

#[test]
fn a_side_panel_leaves_the_page_most_of_the_width() {
    let mut h = phone();
    let (_, before) = zoom_and_viewport(&mut h);
    for panel in [RightPanel::Comments, RightPanel::Fields] {
        h.state_mut().choose_right_panel(Some(panel));
        h.run_steps(6);
        let (zoom, vw) = zoom_and_viewport(&mut h);
        assert!(vw >= before * 0.9, "{panel:?}: the viewport shrank from {before} to {vw}");
        assert!(zoom > 0.25, "{panel:?}: zoom {zoom}");
    }
}

#[test]
fn in_landscape_the_quick_tool_bar_stays_clear_of_the_menu_button() {
    let mut h = Harness::builder().with_size(egui::vec2(640.0, 300.0)).build_eframe(move |_cc| {
        let mut app = PdfCraftApp::new();
        app.set_option("language", "en").unwrap();
        app.open_bytes("phone.pdf", None, FIXTURE.to_vec()).expect("fixture opens");
        app
    });
    h.run_steps(6);
    let rect = |label: &str| {
        h.query_all_by_role(egui::accesskit::Role::Button)
            .find(|n| n.accesskit_node().label().is_some_and(|l| l.starts_with(label)))
            .unwrap_or_else(|| panic!("no button {label}"))
            .rect()
    };
    let (menu, select) = (rect("Menu"), rect("Select"));
    assert!(!menu.intersects(select), "Menu {menu:?} is under the tool bar's Select {select:?}");
}

// office overlay (pdfcraft/0141): QA 2026-12-16 R3, the page clears the quick tool bar on a phone and keeps its slim right gutter.
#[test]
fn the_page_clears_the_quick_tool_bar_on_a_phone() {
    let h = phone();
    let select = h
        .query_all_by_role(egui::accesskit::Role::Button)
        .find(|n| n.accesskit_node().label().is_some_and(|l| l.starts_with("Select")))
        .expect("Select button")
        .rect();
    let app = h.state();
    let v = &app.views[app.active.unwrap()];
    let (page, view) = (v.page_screen_rect(0).expect("page 0 is on screen"), v.viewport_rect());
    // The bar's frame margin is 6 points.
    assert!(page.left() >= select.right() + 6.0, "page {page:?} starts under the quick bar (Select {select:?})");
    assert!(view.right() - page.right() <= 30.0, "the right gutter grew: page {page:?} in {view:?}");
}

const TEXT_FIXTURE: &[u8] = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R 6 0 R 7 0 R] /Count 3 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj
6 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj
7 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >> endobj
4 0 obj << /Length 52 >> stream
BT /F1 18 Tf 80 500 Td (needle) Tj ET
endstream endobj
5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj
trailer << /Root 1 0 R >>
%%EOF";

// office overlay (pdfcraft/0141): QA 2026-12-16 R2, a found line is not left under the floating find bar.
#[test]
fn a_found_line_is_shown_below_the_find_bar_on_a_phone() {
    let mut h = Harness::builder().with_size(egui::vec2(360.0, 640.0)).build_eframe(move |_cc| {
        let mut app = PdfCraftApp::new();
        app.set_option("language", "en").unwrap();
        app.open_bytes("find.pdf", None, TEXT_FIXTURE.to_vec()).expect("fixture opens");
        app
    });
    h.run_steps(8);
    h.state_mut().set_option("find", "needle").unwrap();
    // The page text arrives from a worker thread; on a busy machine 12 frames pass before it does.
    support::wait_until(&mut h, "the match on screen", |app| app.views[app.active.unwrap()].glyph_screen_pos(0, 0).is_some());
    h.run_steps(12);
    let app = h.state();
    let v = &app.views[app.active.unwrap()];
    let top = v.viewport_rect().top();
    let y = v.glyph_screen_pos(0, 0).expect("the match is on screen").y;
    assert!(y - top >= 70.0, "the match is {} px below the top of the document area", y - top);
}

/// A finger tap as a phone's WebView delivers it: the touch's start and end arrive in one frame.
fn tap_button(h: &mut Harness<'_, PdfCraftApp>, label: &str) {
    let pos = h
        .query_all_by_role(egui::accesskit::Role::Button)
        .find(|n| n.accesskit_node().label().as_deref() == Some(label))
        .unwrap_or_else(|| panic!("no button {label}"))
        .rect()
        .center();
    let press = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    h.input_mut().events.extend([egui::Event::PointerMoved(pos), press(true), press(false), egui::Event::PointerGone]);
    h.run_steps(3);
}

fn run_in_palette(h: &mut Harness<'_, PdfCraftApp>, query: &str) {
    h.event(egui::Event::Text(query.into()));
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
}

// office overlay (pdfcraft/0142): QA 2026-12-17, a tap (press and release in one frame) on the toolbar's search icon opened the
// palette only once: the press counted as a click outside the rectangle the palette had when it was last open.
#[test]
fn the_search_icon_opens_the_palette_again_after_it_was_closed() {
    let mut h = phone();
    tap_button(&mut h, "Find tools and commands");
    assert!(h.state().palette_open, "the first tap opens the palette");
    run_in_palette(&mut h, "Find");
    assert!(!h.state().palette_open, "running a command closes the palette");
    tap_button(&mut h, "Close (Esc)");
    let app = h.state();
    assert!(app.views[app.active.unwrap()].find.is_none(), "the find bar's X closes it");
    tap_button(&mut h, "Find tools and commands");
    assert!(h.state().palette_open, "the icon opens the palette after a command ran from it");
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(!h.state().palette_open, "Escape closes the palette");
    tap_button(&mut h, "Find tools and commands");
    assert!(h.state().palette_open, "the icon opens the palette after Escape closed it");
}

// office overlay (pdfcraft/0142): QA 2026-12-17, Find run from the palette leaves the keyboard in the find bar's field. On the web a
// frame without a focused text field (no IME output) blurs eframe's text agent, which hides a phone's soft keyboard.
#[test]
fn find_run_from_the_palette_focuses_the_find_field() {
    let mut h = phone();
    tap_button(&mut h, "Find tools and commands");
    h.event(egui::Event::Text("Find".into()));
    h.run_steps(2);
    assert!(h.output().platform_output.ime.is_some(), "the palette field edits text");
    let key = |pressed| egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
    h.input_mut().events.push(key(true));
    h.step();
    assert!(h.output().platform_output.ime.is_some(), "the frame that ran Find kept a text field focused");
    h.input_mut().events.push(key(false));
    for frame in 0..3 {
        h.step();
        assert!(h.output().platform_output.ime.is_some(), "frame {frame} after Find has no focused text field");
    }
    let app = h.state();
    assert!(app.views[app.active.unwrap()].find.is_some(), "Find opened the find bar");
    assert!(h.ctx.memory(|m| m.has_focus(egui::Id::new("find-input"))), "focus is on {:?}", h.ctx.memory(|m| m.focused()));
    h.event(egui::Event::Text("abc".into()));
    h.run_steps(3);
    let app = h.state();
    assert_eq!(app.views[app.active.unwrap()].find.as_ref().map(|f| f.query.as_str()), Some("abc"), "typed text reaches the find field");
}

// office overlay (pdfcraft/0142): QA 2026-12-17, Find text and redact on a phone: the dialog card stays inside the window.
#[test]
fn find_and_redact_fits_a_phone() {
    let mut h = phone();
    h.state_mut().run_command("redact.search");
    h.run_steps(4);
    let card = h.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new("dialog").with("card"))).expect("the dialog is shown");
    assert!(card.left() >= 0.0 && card.right() <= 360.0, "dialog card {card:?} is wider than the 360-point window");
}

fn window(w: f32, hgt: f32) -> Harness<'static, PdfCraftApp> {
    let mut h = Harness::builder().with_size(egui::vec2(w, hgt)).build_eframe(move |_cc| {
        let mut app = PdfCraftApp::new();
        app.set_option("language", "en").unwrap();
        app.open_bytes("phone.pdf", None, FIXTURE.to_vec()).expect("fixture opens");
        app
    });
    h.run_steps(6);
    h
}

fn dialog_card(h: &Harness<'_, PdfCraftApp>) -> egui::Rect {
    h.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new("dialog").with("card"))).expect("the dialog is shown")
}

/// Shows a taller dialog first (the shared dialog area kept its size), then Find text and redact.
fn redact_search_after_a_taller_dialog(h: &mut Harness<'_, PdfCraftApp>) {
    h.state_mut().run_command("redact.properties");
    h.run_steps(6);
    h.state_mut().dialog = None;
    h.run_steps(3);
    h.state_mut().run_command("redact.search");
    h.run_steps(6);
}

fn assert_redact_search_fits(h: &Harness<'_, PdfCraftApp>, screen: egui::Rect) {
    let card = dialog_card(h);
    assert!(screen.contains_rect(card), "dialog card {card:?} is not inside the window {screen:?}");
    let rect = |label: &str| h.query_all_by_label_contains(label).next().unwrap_or_else(|| panic!("no {label}")).rect();
    let title = rect("Find text and redact");
    assert!(screen.contains_rect(title) && card.contains_rect(title), "title {title:?} is off screen (card {card:?})");
    let field = h
        .query_all_by_role(egui::accesskit::Role::TextInput)
        .map(|n| n.rect())
        .filter(|r| card.contains(r.center()))
        .min_by(|a, b| a.top().total_cmp(&b.top()))
        .expect("the search field");
    assert!(screen.contains_rect(field), "search field {field:?} is off screen");
    let (note, cancel) = (rect("Text in images"), rect("Cancel"));
    if screen.contains_rect(cancel) {
        assert!(cancel.top() - note.bottom() < 60.0, "a gap of {} points above the buttons", cancel.top() - note.bottom());
    }
}

// office overlay (pdfcraft/0143): QA 2026-12-17 R9 follow-up, Find text and redact was taller than a phone's window (the shared dialog
// area kept a taller dialog's size and the buttons were centred in the rest): the card stays inside the window, its top in view.
#[test]
fn find_and_redact_stays_inside_a_phone_window_with_its_top_in_view() {
    for height in [640.0, 770.0] {
        let mut h = window(360.0, height);
        redact_search_after_a_taller_dialog(&mut h);
        assert_redact_search_fits(&h, egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(360.0, height)));
    }
}

// office overlay (pdfcraft/0143): the dialog opens while the soft keyboard is up (a short window) and the window grows as it hides.
#[test]
fn find_and_redact_fits_when_the_keyboard_hides() {
    let mut h = window(360.0, 360.0);
    redact_search_after_a_taller_dialog(&mut h);
    assert_redact_search_fits(&h, egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(360.0, 360.0)));
    let mut y: f32 = 360.0;
    while y < 770.0 {
        y = (y + 30.0).min(770.0);
        h.set_size(egui::vec2(360.0, y));
        h.step();
    }
    h.run_steps(4);
    assert_redact_search_fits(&h, egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(360.0, 770.0)));
}

// office overlay (pdfcraft/0143): on the desktop Find text and redact keeps its size (measured before 0143), also after a taller dialog.
#[test]
fn find_and_redact_keeps_its_desktop_size() {
    for after_a_taller_one in [false, true] {
        let mut h = window(1280.0, 800.0);
        if after_a_taller_one {
            redact_search_after_a_taller_dialog(&mut h);
        } else {
            h.state_mut().run_command("redact.search");
            h.run_steps(6);
        }
        let card = dialog_card(&h);
        assert!((card.width() - 560.0).abs() < 1.0 && (card.height() - 505.9).abs() < 2.0, "card {card:?}");
    }
}
