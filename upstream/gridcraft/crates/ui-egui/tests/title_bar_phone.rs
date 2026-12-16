// Added by the office overlay patch queue. MIT OR Apache-2.0.
//! gridcraft/0199: at 360 points the title bar's left controls (Home, Save, Undo, Redo, More) and its right controls (Search, Share,
//! Comments, Dark Mode) do not overlap. The toolbar mode is process-wide, so the test takes no other state but runs alone in this file.

use egui::os::OperatingSystem;
use egui_kittest::kittest::NodeT as _;
use gridcraft_engine::Session;
use gridcraft_ui_egui::{SheetApp, office_toolbar};

#[test]
fn the_title_bar_controls_do_not_overlap_at_360_points() {
    office_toolbar::set_simple(true);
    let mut s = Session::new();
    s.new_workbook();
    let mut h = egui_kittest::Harness::builder().with_os(OperatingSystem::Nix).with_size(egui::vec2(360.0, 640.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        SheetApp::new(s, Default::default()),
    );
    h.run_steps(5);
    // The title bar's icon buttons carry no accessible name: take every button in the bar's row.
    let mut rects: Vec<egui::Rect> = h
        .root()
        .children_recursive()
        .filter(|n| n.accesskit_node().bounding_box().is_some())
        .map(|n| n.rect())
        .filter(|r| r.min.y < 38.0 && (20.0..=30.0).contains(&r.height()) && r.width() <= 90.0)
        .collect();
    rects.dedup();
    rects.sort_by(|a, b| a.min.x.total_cmp(&b.min.x));
    assert!(rects.len() >= 7, "title bar controls found: {rects:?}");
    for (i, ra) in rects.iter().enumerate() {
        assert!(ra.max.x <= 360.0, "{ra:?} is off the window");
        for rb in &rects[i + 1..] {
            assert!(!ra.intersects(*rb), "{ra:?} overlaps {rb:?}");
        }
    }
}
