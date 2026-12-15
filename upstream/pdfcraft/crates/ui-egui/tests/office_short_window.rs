// Added by the office overlay patch queue. MIT OR Apache-2.0.
//! F13 (pdfcraft/0135): a phone in landscape with the soft keyboard up (a window under 220 points tall) puts the document tab strip away,
//! so the page keeps its height; a short window above that keeps it.

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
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

/// pdfcraft/0136: the right rail's controls (tooltips are their accessible names), top to bottom as the rail lays them out.
const RAIL: [&str; 12] = [
    "Comments",
    "Bookmarks",
    "Page thumbnails",
    "Form fields",
    "Layers",
    "Attachments",
    "Signatures",
    "Tags",
    "Zoom out ({key})",
    "Zoom in ({key})",
    "Toggle fit page / fit width",
    "Next page",
];

fn rail_rects(h: &Harness<'_, PdfCraftApp>) -> Vec<(String, egui::Rect)> {
    let all: Vec<_> = h.query_all_by_role(egui::accesskit::Role::Button).collect();
    RAIL.iter()
        .filter_map(|want| {
            let key = want.split(" (").next().unwrap();
            all.iter().find(|n| n.accesskit_node().label().is_some_and(|l| l.starts_with(key))).map(|n| (key.to_string(), n.rect()))
        })
        .collect()
}

/// `OFFICE_TOOLBAR_PNG_DIR` set: also writes the frame as `<name>.png` there (the follow-up evidence).
fn shot(h: &mut Harness<'_, PdfCraftApp>, name: &str) {
    if let (Ok(dir), Ok(img)) = (std::env::var("OFFICE_TOOLBAR_PNG_DIR"), h.render()) {
        let _ = std::fs::create_dir_all(&dir);
        let _ = img.save(std::path::Path::new(&dir).join(format!("{name}.png")));
    }
}

fn wheel_over_rail(h: &mut Harness<'_, PdfCraftApp>, dy: f32) {
    let at = egui::pos2(h.ctx.content_rect().right() - 24.0, 100.0);
    h.input_mut().events.push(egui::Event::PointerMoved(at));
    h.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, dy),
        phase: egui::TouchPhase::Move,
        modifiers: Default::default(),
    });
    h.run_steps(3);
}

#[test]
fn a_short_windows_right_rail_scrolls_and_a_tall_one_does_not() {
    for (w, hgt) in [(915.0, 200.0), (800.0, 360.0), (915.0, 412.0)] {
        let mut h = window(w, hgt);
        shot(&mut h, &format!("pdf-l{w}x{hgt}-editor"));
        let rects = rail_rects(&h);
        assert!(rects.len() >= 10, "{w}x{hgt}: rail controls found: {}", rects.len());
        // Nothing is laid on top of anything else.
        for (i, (a, ra)) in rects.iter().enumerate() {
            for (b, rb) in &rects[i + 1..] {
                assert!(!ra.intersects(*rb), "{w}x{hgt}: rail control '{a}' {ra:?} overlaps '{b}' {rb:?}");
            }
        }
        // A drag or wheel on the rail moves it, so the lower controls come within reach.
        let before = rects[0].1.min.y;
        wheel_over_rail(&mut h, -400.0);
        shot(&mut h, &format!("pdf-l{w}x{hgt}-rail-scrolled"));
        let after = rail_rects(&h)[0].1.min.y;
        assert!(after < before, "{w}x{hgt}: the rail scrolled up ({before} -> {after})");
    }
    shot(&mut window(1280.0, 800.0), "pdf-l1280x800-editor");
    let mut tall = window(1280.0, 1000.0);
    let before = rail_rects(&tall);
    wheel_over_rail(&mut tall, -400.0);
    assert_eq!(rail_rects(&tall), before, "1280x1000: the rail does not move");
}
