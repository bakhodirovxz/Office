// Added by the office overlay patch queue. MIT OR Apache-2.0.
//! F13 (pdfcraft/0135): a phone in landscape with the soft keyboard up (a window under 220 points tall) puts the document tab strip away,
//! so the page keeps its height; a short window above that keeps it.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use pdfcraft_ui_egui::PdfCraftApp;

const FIXTURE: &[u8] = b"%PDF-1.7
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 300 400] >> endobj
trailer << /Root 1 0 R >>
%%EOF";

fn window(w: f32, h: f32) -> Harness<'static, PdfCraftApp> {
    let mut h = Harness::builder().with_size(egui::vec2(w, h)).build_eframe(move |_cc| {
        let mut app = PdfCraftApp::new();
        app.set_option("language", "en").unwrap();
        app.open_bytes("short.pdf", None, FIXTURE.to_vec()).expect("fixture opens");
        app
    });
    h.run_steps(4);
    h
}

#[test]
fn the_tab_strip_steps_aside_only_when_the_window_is_tiny() {
    for (w, hgt) in [(915.0, 412.0), (800.0, 360.0), (915.0, 230.0)] {
        assert!(window(w, hgt).query_all_by_label("short.pdf").count() > 0, "{w}x{hgt}: the document tab is shown");
    }
    let tiny = window(915.0, 200.0);
    assert_eq!(tiny.query_all_by_label("short.pdf").count(), 0, "915x200: the tab strip is put away");
    assert!(tiny.query_all_by_label("All tools").count() > 0, "915x200: the mode bar stays");
}
