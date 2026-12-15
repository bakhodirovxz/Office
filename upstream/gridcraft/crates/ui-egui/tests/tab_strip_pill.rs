// Added by the office overlay patch queue. MIT OR Apache-2.0.
//! gridcraft/0197: in the full ribbon the "Simple ribbon" pill floats over the right end of the tab row. The tab strip gives it its space:
//! the tabs, a contextual "Table Design" included, scroll in the room left of it and never run under it. The toolbar mode is
//! process-wide, so the tests take a lock.

use std::sync::{Mutex, MutexGuard};

use egui::os::OperatingSystem;
use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::Session;
use gridcraft_ui_egui::{SheetApp, office_toolbar};

type Harness = egui_kittest::Harness<'static, SheetApp>;

static LOCK: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// The full ribbon with the cursor in a table, which adds the contextual "Table Design" tab.
fn editor(w: f32, h: f32) -> Harness {
    office_toolbar::set_simple(false);
    let mut s = Session::new();
    s.new_workbook();
    let mut h = egui_kittest::Harness::builder().with_os(OperatingSystem::Nix).with_size(egui::vec2(w, h)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        SheetApp::new(s, Default::default()),
    );
    h.state_mut().run("cell.set", serde_json::json!({"cell": "A1", "input": "x"})).expect("cell");
    h.state_mut().run("home.formatAsTable", serde_json::json!({"range": "A1:B3"})).expect("table");
    h.run_steps(5);
    h
}

fn rect_of(h: &Harness, label: &str) -> egui::Rect {
    h.query_all_by_role_and_label(egui::accesskit::Role::Button, label).next().unwrap_or_else(|| panic!("no button {label}")).rect()
}

/// `OFFICE_TOOLBAR_PNG_DIR` set: also writes the frame as `<name>.png` there (the follow-up evidence).
fn shot(h: &mut Harness, name: &str) {
    if let (Ok(dir), Ok(img)) = (std::env::var("OFFICE_TOOLBAR_PNG_DIR"), h.render()) {
        let _ = std::fs::create_dir_all(&dir);
        let _ = img.save(std::path::Path::new(&dir).join(format!("{name}.png")));
    }
}

#[test]
fn the_tabs_never_run_under_the_simple_ribbon_pill() {
    let _g = lock();
    for (w, hgt) in [(600.0, 700.0), (800.0, 360.0), (915.0, 412.0), (915.0, 200.0), (1024.0, 700.0), (1280.0, 800.0)] {
        let mut h = editor(w, hgt);
        shot(&mut h, &format!("sheets-l{w}x{hgt}-editor"));
        let pill = rect_of(&h, "Simple ribbon");
        assert!(pill.max.x <= w, "{w}x{hgt}: the pill is inside the window");
        // Drag the strip as far as it goes (a touch drag or the wheel): the last tab then ends before the pill.
        let at = egui::pos2(pill.min.x - 40.0, pill.center().y);
        h.input_mut().events.push(egui::Event::PointerMoved(at));
        h.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(-3000.0, 0.0),
            phase: egui::TouchPhase::Move,
            modifiers: Default::default(),
        });
        h.run_steps(4);
        shot(&mut h, &format!("sheets-l{w}x{hgt}-tabs-scrolled"));
        let last = rect_of(&h, "Table Design");
        assert!(last.max.x <= pill.min.x, "{w}x{hgt}: 'Table Design' ends at {} under the pill that starts at {}", last.max.x, pill.min.x);
    }
}

/// A wide window needs no scrolling: the tabs are where they were.
#[test]
fn a_wide_window_does_not_scroll_its_tabs() {
    let _g = lock();
    let mut h = editor(1280.0, 800.0);
    let home = rect_of(&h, "Home");
    let pill = rect_of(&h, "Simple ribbon");
    h.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(pill.min.x - 40.0, pill.center().y)));
    h.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(-3000.0, 0.0),
        phase: egui::TouchPhase::Move,
        modifiers: Default::default(),
    });
    h.run_steps(3);
    assert_eq!(rect_of(&h, "Home"), home);
}
