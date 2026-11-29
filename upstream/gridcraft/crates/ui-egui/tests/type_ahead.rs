//! Keys that arrive in the same frame as the one that starts a cell edit (a slow frame, IME commit, fast typing) must
//! reach the new editor, in order, not be dropped.

use egui::{Event, Key, Modifiers};
use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, Value};
use gridcraft_ui_egui::SheetApp;

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn harness() -> Harness {
    let mut s = Session::new();
    s.new_workbook();
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        SheetApp::new(s, Default::default()),
    );
    h.run_steps(4);
    h
}

fn key(k: Key) -> [Event; 2] {
    [
        Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE },
        Event::Key { key: k, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::NONE },
    ]
}

fn a1(h: &Harness) -> Value {
    h.state().session.active().and_then(|d| d.wb.active().map(|s| s.value(CellRef::new(0, 0)))).unwrap_or_default()
}

#[test]
fn several_text_events_in_one_frame_all_land_in_the_cell() {
    let mut h = harness();
    for c in "z373410".chars() {
        h.input_mut().events.push(Event::Text(c.to_string()));
    }
    h.run_steps(3);
    h.input_mut().events.extend(key(Key::Enter));
    h.run_steps(3);
    assert_eq!(a1(&h), Value::Text("z373410".into()));
}

#[test]
fn backspace_in_the_same_burst_applies_in_order() {
    let mut h = harness();
    for ev in [Event::Text("a".into()), Event::Text("b".into())] {
        h.input_mut().events.push(ev);
    }
    h.input_mut().events.extend(key(Key::Backspace));
    h.input_mut().events.push(Event::Text("c".into()));
    h.run_steps(3);
    h.input_mut().events.extend(key(Key::Enter));
    h.run_steps(3);
    assert_eq!(a1(&h), Value::Text("ac".into()));
}

#[test]
fn burst_spread_over_frames_keeps_order() {
    let mut h = harness();
    // The browser delivers the starting char + 1 more in the first frame, the rest in the next frames.
    let abc: Vec<char> = "abcdefghijklmnopqrst".chars().collect();
    for chunk in [&abc[..2], &abc[2..9], &abc[9..]] {
        for c in chunk {
            h.input_mut().events.push(Event::Text(c.to_string()));
        }
        h.run_steps(1);
    }
    h.run_steps(2);
    h.input_mut().events.extend(key(Key::Enter));
    h.run_steps(3);
    assert_eq!(a1(&h), Value::Text("abcdefghijklmnopqrst".into()));
}
