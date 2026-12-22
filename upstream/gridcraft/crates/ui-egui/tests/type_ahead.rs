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

fn text(h: &mut Harness, s: &str) {
    for c in s.chars() {
        h.input_mut().events.push(Event::Text(c.to_string()));
    }
}

fn col_a(h: &Harness, rows: u32) -> Vec<Value> {
    let s = h.state().session.active().and_then(|d| d.wb.active()).unwrap();
    (0..rows).map(|r| s.value(CellRef::new(r, 0))).collect()
}

#[test]
fn text_after_enter_in_one_frame_goes_to_the_next_cell() {
    let mut h = harness();
    for v in ["one", "two", "three"] {
        text(&mut h, v);
        h.input_mut().events.extend(key(Key::Enter));
    }
    h.run_steps(8);
    assert_eq!(col_a(&h, 3), ["one", "two", "three"].map(|v| Value::Text(v.into())));
}

#[test]
fn text_after_enter_while_an_editor_is_open_goes_to_the_next_cell() {
    let mut h = harness();
    text(&mut h, "one");
    h.run_steps(3);
    text(&mut h, "x");
    h.input_mut().events.extend(key(Key::Enter));
    text(&mut h, "two");
    h.run_steps(4);
    h.input_mut().events.extend(key(Key::Enter));
    h.run_steps(3);
    assert_eq!(col_a(&h, 2), ["onex", "two"].map(|v| Value::Text(v.into())));
}

#[test]
fn escape_in_a_burst_cancels_only_what_came_before_it() {
    let mut h = harness();
    text(&mut h, "no");
    h.input_mut().events.extend(key(Key::Escape));
    text(&mut h, "yes");
    h.input_mut().events.extend(key(Key::Enter));
    h.run_steps(8);
    assert_eq!(a1(&h), Value::Text("yes".into()));
}

#[test]
fn alt_enter_in_a_burst_breaks_the_line_where_it_was_typed() {
    let mut h = harness();
    text(&mut h, "ab");
    h.input_mut().events.push(Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::ALT });
    text(&mut h, "cd");
    h.input_mut().events.extend(key(Key::Enter));
    h.run_steps(8);
    assert_eq!(a1(&h), Value::Text("ab\ncd".into()));
}
