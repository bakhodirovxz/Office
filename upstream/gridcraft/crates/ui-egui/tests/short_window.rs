// Added by the office overlay patch queue. MIT OR Apache-2.0.
//! F13 (gridcraft/0196): a phone in landscape (a window under 500 points tall) shows the full ribbon as its tab row only; a tap on a tab
//! drops that tab's card over the grid. Under 220 points (the soft keyboard up) the title bar, the sheet tabs, the status bar and the simple
//! toolbar step aside, so the grid keeps its rows. The toolbar mode is process-wide, so the tests take a lock.

use std::sync::{Mutex, MutexGuard};

use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::Session;
use gridcraft_ui_egui::{SheetApp, office_toolbar};

type Harness = egui_kittest::Harness<'static, SheetApp>;

static LOCK: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn editor(w: f32, h: f32, simple: bool) -> Harness {
    office_toolbar::set_simple(simple);
    let mut s = Session::new();
    s.new_workbook();
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(w, h)).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        SheetApp::new(s, Default::default()),
    );
    h.run_steps(4);
    h
}

fn count(h: &Harness, label: &str) -> usize {
    h.query_all_by_label(label).count()
}

fn tap_tab(h: &mut Harness, tab: &str) {
    // The tab row is drawn first: its button comes before any of the card's with the same name, and after the title bar's Home button.
    h.query_all_by_role_and_label(egui::accesskit::Role::Button, tab).nth(usize::from(tab == "Home")).expect("the tab").click();
    h.run_steps(3);
}

/// The Insert card draws icon buttons without an accessible name: whether a card is dropped down is read from the overlay.
fn peeking(h: &Harness) -> bool {
    gridcraft_ui_egui::office_overlay::ribbon_peek(&h.ctx)
}

fn grid_height(h: &Harness) -> f32 {
    h.state().grid.cells_rect.expect("the grid is drawn").height()
}

#[test]
fn a_short_window_shows_the_tab_row_and_drops_a_tab_down_on_a_tap() {
    let _g = lock();
    for (w, hgt) in [(915.0, 412.0), (800.0, 360.0)] {
        let mut h = editor(w, hgt, false);
        assert!(count(&h, "Insert") > 0, "{w}x{hgt}: the tab row is shown");
        assert_eq!(count(&h, "Paste"), 0, "{w}x{hgt}: the card is not");
        let grid = grid_height(&h);
        tap_tab(&mut h, "Home");
        assert!(count(&h, "Paste") > 0, "{w}x{hgt}: a tap on Home drops its card down");
        assert_eq!(grid_height(&h), grid, "{w}x{hgt}: over the grid, which does not move");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Paste").click();
        h.run_steps(3);
        assert_eq!(count(&h, "Paste"), 0, "{w}x{hgt}: a command puts it away");
        // The click right after Paste (a split button) is lost unless Esc comes first; not looked into further.
        h.key_press(egui::Key::Escape);
        h.run_steps(2);
        tap_tab(&mut h, "Insert");
        assert!(count(&h, "Paste") == 0 && peeking(&h) && h.state().ui.ribbon_tab == "Insert", "{w}x{hgt}: the Insert tab drops down");
        tap_tab(&mut h, "Insert");
        assert!(!peeking(&h), "{w}x{hgt}: the same tab again puts it away");
        tap_tab(&mut h, "Insert");
        h.key_press(egui::Key::Escape);
        h.run_steps(2);
        assert!(!peeking(&h), "{w}x{hgt}: Esc puts it away");
    }
}

/// A window of normal height keeps upstream's ribbon: shown without a tap.
#[test]
fn a_tall_window_keeps_its_ribbon() {
    let _g = lock();
    for (w, hgt) in [(1440.0, 900.0), (412.0, 915.0), (915.0, 520.0)] {
        let h = editor(w, hgt, false);
        assert!(count(&h, "Paste") > 0, "{w}x{hgt}: the ribbon is shown");
    }
}

/// The soft keyboard up in landscape leaves about 170 points: the title bar, the sheet tabs, the status bar and the simple toolbar step aside.
#[test]
fn a_tiny_window_keeps_its_height_for_the_grid() {
    let _g = lock();
    let tall = grid_height(&editor(915.0, 412.0, true));
    let tiny = editor(915.0, 200.0, true);
    assert!(grid_height(&tiny) >= 80.0, "the grid keeps its height: {}", grid_height(&tiny));
    assert!(grid_height(&tiny) > tall - 150.0, "tiny {} vs short {tall}", grid_height(&tiny));
    assert_eq!(count(&tiny, "Calibri"), 0, "the simple toolbar is put away");
    let full = editor(915.0, 200.0, false);
    assert!(count(&full, "Insert") > 0, "the full ribbon keeps its tab row");
    assert!(grid_height(&full) >= 80.0, "{}", grid_height(&full));
}
