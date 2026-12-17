// Added by the office overlay patch queue. MIT OR Apache-2.0.
//! QA 2026-12-16 (pdfcraft/0138): at 360 points the find bar, the command palette and the side panels stay inside the window and
//! leave the page most of the width; a fresh document fits the width.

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
    h.run_steps(12);
    let app = h.state();
    let v = &app.views[app.active.unwrap()];
    let top = v.viewport_rect().top();
    let y = v.glyph_screen_pos(0, 0).expect("the match is on screen").y;
    assert!(y - top >= 70.0, "the match is {} px below the top of the document area", y - top);
}
