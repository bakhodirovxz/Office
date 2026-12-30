//! Closing the window with unsaved workbooks asks about each of them (gridcraft/0953); it closed without a word before.

use std::sync::{Arc, Mutex};

use egui::{ViewportCommand, ViewportEvent, ViewportId, accesskit::Role};
use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::Session;
use gridcraft_ui_egui::{Services, SheetApp};
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn harness(services: Services) -> Harness {
    let mut session = Session::new();
    session.new_workbook();
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        SheetApp::new(session, services),
    );
    h.run_steps(4);
    h
}

fn sent(h: &Harness, what: ViewportCommand) -> bool {
    h.output().viewport_output.values().any(|v| v.commands.contains(&what))
}

/// The user closes the window; true when it closes.
fn close(h: &mut Harness) -> bool {
    h.input_mut().viewports.entry(ViewportId::ROOT).or_default().events.push(ViewportEvent::Close);
    h.step();
    let closes = !sent(h, ViewportCommand::CancelClose);
    h.input_mut().viewports.entry(ViewportId::ROOT).or_default().events.clear();
    h.step();
    closes
}

/// Clicks a button; true when that closes the window.
fn answer(h: &mut Harness, label: &str) -> bool {
    h.get_by_role_and_label(Role::Button, label).click();
    let mut closes = false;
    for _ in 0..3 {
        h.step();
        closes |= sent(h, ViewportCommand::Close);
    }
    closes
}

fn write(h: &mut Harness, text: &str) {
    h.state_mut().run("cell.set", json!({"cell": "A1", "input": text})).unwrap();
    h.run_steps(2);
}

fn asked(h: &Harness) -> bool {
    h.state().dialog.as_ref().is_some_and(|d| d.name() == "saveChanges")
}

#[test]
fn nothing_unsaved_closes_at_once() {
    let mut h = harness(Services::default());
    assert!(close(&mut h));
    assert!(!asked(&h));
}

#[test]
fn a_change_is_asked_about_and_cancel_keeps_it() {
    let mut h = harness(Services::default());
    write(&mut h, "7");
    for _ in 0..2 {
        assert!(!close(&mut h));
        assert!(asked(&h));
        assert!(!answer(&mut h, "Cancel"));
        assert!(!asked(&h) && h.state().session.documents()[0].is_dirty());
    }
    assert!(!close(&mut h));
    assert!(answer(&mut h, "Don't Save"));
    assert!(close(&mut h), "the close that follows goes ahead");
}

#[test]
fn text_still_in_the_cell_counts() {
    let mut h = harness(Services::default());
    h.input_mut().events.push(egui::Event::Text("123".into()));
    h.run_steps(2);
    assert!(h.state().editor.is_some());
    assert!(!close(&mut h));
    assert!(asked(&h));
}

#[test]
fn every_unsaved_workbook_is_asked_about_and_saved() {
    let dir = std::env::temp_dir().join(format!("gridcraft-quit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("one.xlsx").to_string_lossy().into_owned();
    let picks = Arc::new(Mutex::new(vec![Some(target.clone()), None]));
    let mut h = harness(Services { pick_save: Some(Box::new(move |_| picks.lock().unwrap().pop().unwrap())), ..Default::default() });
    write(&mut h, "1");
    h.state_mut().run("file.new", json!({})).unwrap();
    write(&mut h, "2");
    h.state_mut().run("file.new", json!({})).unwrap();
    h.run_steps(2);
    assert_eq!(h.state().session.documents().len(), 3);

    assert!(!close(&mut h));
    assert_eq!(h.state().session.active_index(), 0);
    assert!(!answer(&mut h, "Save"), "the file dialog was cancelled");
    assert!(h.state().session.documents()[0].is_dirty());

    assert!(!close(&mut h));
    assert!(!answer(&mut h, "Save"));
    assert!(std::path::Path::new(&target).exists());
    assert!(asked(&h), "the second one");
    assert_eq!(h.state().session.active_index(), 1);
    assert!(answer(&mut h, "Don't Save"), "the third has no change");
    assert!(close(&mut h));
    std::fs::remove_dir_all(&dir).unwrap();
}
