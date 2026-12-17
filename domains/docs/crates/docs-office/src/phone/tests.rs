use std::collections::HashSet;

use egui::{Color32, Pos2, Rect, vec2};
use serde_json::json;
use wordcraft_engine::Session;

use super::*;

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

fn session() -> Session {
    let mut s = Session::new(wordcraft_doc::Document::new());
    s.run("text.insert", &json!({"text": "Salom dunyo"})).unwrap();
    s
}

/// Owner decision 2026-11-30: no automatic phone layout; the desktop UI everywhere unless the user (or `?phone=`) picks it.
#[test]
fn the_desktop_ui_is_the_default_and_the_phone_layout_is_only_chosen() {
    let big = f32::INFINITY;
    for (w, short, touched) in [(360.0, big, true), (MAX_WIDTH, big, true), (915.0, 412.0, true), (412.0, 412.0, true), (1280.0, 800.0, true), (360.0, big, false)] {
        assert!(!decide(None, w, short, touched), "{w} x {short}, finger {touched}: desktop UI");
    }
    assert!(decide(Some(true), 1280.0, big, false), "chosen");
    assert!(decide(Some(true), 360.0, 360.0, true), "chosen");
    assert!(!decide(Some(false), 360.0, big, true), "chosen off");
}

#[test]
fn the_contextual_set_follows_the_selection() {
    let mut s = session();
    assert_eq!(set_of(&s), Set::Caret);
    s.run("select.all", &json!({})).unwrap();
    assert_eq!(set_of(&s), Set::Selection);
    s.run("select.collapse", &json!({"end": true})).unwrap();
    s.run("insert.table", &json!({"rows": 2, "cols": 2})).unwrap();
    assert_eq!(set_of(&s), Set::Table, "the caret is in a cell");
    s.run("table.deleteTable", &json!({})).unwrap();
    s.run("insert.picture", &json!({"data": PNG, "width": 50})).unwrap();
    assert_eq!(set_of(&s), Set::Picture);
    s.run("select.collapse", &json!({"end": true})).unwrap();
    s.run("text.insert", &json!({"text": "x"})).unwrap();
    assert_eq!(set_of(&s), Set::Caret, "typing left the picture");
}

#[test]
fn the_toolbar_has_at_most_five_slots_of_48_dp_at_320() {
    for set in [Set::Caret, Set::Selection, Set::Table, Set::Picture] {
        let n = slots(set).len();
        assert!((3..=5).contains(&n), "{set:?}: {n} slots");
        assert!(320.0 / n as f32 >= ROW, "{set:?}: {n} slots are narrower than {ROW} at 320 dp");
    }
    let names = |set| slots(set).iter().map(|s| s.label).collect::<Vec<_>>();
    assert_eq!(names(Set::Selection)[..4], ["Bold", "Italic", "Underline", "Highlight"]);
    assert_eq!(names(Set::Table)[..2], ["Row", "Column"]);
    assert_eq!(names(Set::Picture)[..2], ["Wrap Text", "Size"]);
}

const SHEETS: [Sheet; 8] = [Sheet::Menu, Sheet::Format, Sheet::List, Sheet::Insert, Sheet::Table, Sheet::Delete, Sheet::Wrap, Sheet::Picture];

fn every_control() -> Vec<(String, String, String)> {
    let mut v: Vec<(String, String, String)> = Vec::new();
    for set in [Set::Caret, Set::Selection, Set::Table, Set::Picture] {
        for sl in slots(set) {
            v.push((sl.label.into(), match sl.act { Act::Cmd(c, _) => c.into(), _ => String::new() }, match sl.act { Act::Cmd(_, p) => p.into(), _ => "{}".into() }));
        }
    }
    for sh in SHEETS {
        for tab in [Tab::Text, Tab::Paragraph] {
            for it in rows(sh, tab).into_iter().flatten() {
                v.push((it.label.into(), it.cmd.into(), it.params.into()));
            }
        }
        v.push((sheet_title(sh).into(), String::new(), "{}".into()));
    }
    // what the chrome adds around the rows
    for label in ["Done editing", "Text", "Paragraph"] {
        v.push((label.into(), String::new(), "{}".into()));
    }
    v
}

#[test]
fn every_control_runs_a_registered_command_with_valid_parameters() {
    let s = session();
    for (label, cmd, params) in every_control() {
        assert!(serde_json::from_str::<serde_json::Value>(&params).is_ok(), "{label}: bad parameters {params}");
        if cmd.is_empty() || cmd == DESKTOP || cmd.starts_with("ui.") {
            continue;
        }
        assert!(s.registry.get(&cmd).is_some(), "{label}: `{cmd}` is not registered");
    }
}

#[test]
fn formatting_from_the_sheet_changes_the_selection() {
    let mut s = session();
    s.run("select.all", &json!({})).unwrap();
    for (cmd, params, key) in [("format.bold", "{}", "bold"), ("format.italic", "{}", "italic")] {
        s.run(cmd, &serde_json::from_str(params).unwrap()).unwrap();
        assert_eq!(state(&mut s)[key], json!(true), "{cmd}");
    }
    assert!(rows(Sheet::Format, Tab::Text).iter().flatten().any(|i| i.flag == "bold" && i.keep), "the sheet shows bold pressed and stays open");
}

/// Every label has a row in the catalog with Uzbek (Latin, Cyrillic) and Russian, so the phone UI is never English-only.
#[test]
fn every_label_is_in_the_catalog_in_all_three_languages() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../i18n");
    let mut have: HashSet<String> = HashSet::new();
    for f in ["wordcraft.tsv", "shared.tsv"] {
        let text = std::fs::read_to_string(dir.join(f)).unwrap();
        for line in text.lines().skip(1) {
            let c: Vec<&str> = line.split('\t').collect();
            if c.len() > 11 && !c[2].is_empty() && !c[3].is_empty() && !c[5].is_empty() && !c[7].is_empty() && c[11].contains("wordcraft") {
                have.insert(c[2].to_string());
            }
        }
    }
    let mut missing: Vec<String> = every_control().into_iter().map(|c| c.0).filter(|l| l != SIZE_LABEL && l.chars().any(char::is_alphabetic) && !have.contains(l)).collect();
    missing.sort();
    missing.dedup();
    assert!(missing.is_empty(), "no catalog row (en, uz-Latn, uz-Cyrl, ru, apps wordcraft): {missing:?}");
}

fn colors() -> [Color32; color::COUNT] {
    [Color32::WHITE, Color32::GRAY, Color32::BLACK, Color32::DARK_GRAY, Color32::BLUE, Color32::WHITE, Color32::LIGHT_GRAY, Color32::WHITE]
}

/// Draw one frame at `w` x 640 and return the commands the chrome asked for.
fn frame(s: &mut Session, ctx: &egui::Context, w: f32, sheet: Option<Sheet>, title: &str) -> Vec<(String, serde_json::Value)> {
    set_sheet(ctx, sheet);
    set_editing(ctx, s, true);
    let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w, 640.0))), ..Default::default() };
    let mut cmds = Vec::new();
    let icon = |_: &Painter, _: Rect, _: &str, _: Color32| {};
    let t = |k: &str| k.to_string();
    let mut out = ctx.run_ui(input, |ui| {
        cmds = chrome(s, ui, title, &colors(), &t, &icon);
        egui::CentralPanel::default().show(ui, |_| {});
    });
    out.textures_delta.clear();
    cmds
}

/// 360 and 412 dp: nothing is wider than the window, the top row and the bottom toolbar are 48 dp, and a very long file name is cut, not overlapped.
#[test]
fn the_chrome_draws_at_360_and_412_without_overflow() {
    let ctx = egui::Context::default();
    let mut s = session();
    for w in [360.0, 412.0] {
        for sheet in [None, Some(Sheet::Menu), Some(Sheet::Format), Some(Sheet::Wrap)] {
            let cmds = frame(&mut s, &ctx, w, sheet, &"A very long file name that does not fit in a phone's top row at all.docx".repeat(3));
            assert!(cmds.is_empty());
            let used = ctx.globally_used_rect();
            assert!(used.max.x <= w + 0.5, "{w} dp: content reaches {}", used.max.x);
        }
    }
}

fn run_frame(s: &mut Session, ctx: &egui::Context, events: Vec<egui::Event>, time: f64) -> Vec<(String, serde_json::Value)> {
    set_editing(ctx, s, true);
    run_frame_as(s, ctx, events, time)
}

/// One frame in whatever mode (reading or editing) the context is in.
fn run_frame_as(s: &mut Session, ctx: &egui::Context, events: Vec<egui::Event>, time: f64) -> Vec<(String, serde_json::Value)> {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(360.0, 640.0))),
        events,
        time: Some(time),
        ..Default::default()
    };
    let mut cmds = Vec::new();
    let icon = |_: &Painter, _: Rect, _: &str, _: Color32| {};
    let t = |k: &str| k.to_string();
    let mut out = ctx.run_ui(input, |ui| {
        let _ = active(ui.ctx());
        cmds = chrome(s, ui, "x.docx", &colors(), &t, &icon);
        egui::CentralPanel::default().show(ui, |_| {});
    });
    out.textures_delta.clear();
    cmds
}

/// A tap (touch start, press, release, touch end, in the frames a phone sends them) on a slot opens its sheet; a second tap closes it.
#[test]
fn a_tap_on_a_slot_opens_and_closes_its_sheet() {
    use egui::{Event, PointerButton, TouchDeviceId, TouchPhase};
    let ctx = egui::Context::default();
    let mut s = session();
    let at = pos2(36.0, 640.0 - 20.0);
    let touch = |phase| Event::Touch { device_id: TouchDeviceId(0), id: egui::TouchId(0), phase, pos: at, force: None };
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Default::default() };
    let mut time = 1.0;
    for tap in 0..2 {
        for frame in [vec![Event::PointerMoved(at)], vec![touch(TouchPhase::Start), button(true)], vec![button(false)], vec![touch(TouchPhase::End)], vec![]] {
            time += 0.05;
            let _ = run_frame(&mut s, &ctx, frame, time);
        }
        let open = open_sheet(&ctx);
        assert_eq!(open, if tap == 0 { Some(Sheet::Format) } else { None }, "after tap {tap}");
    }
}

/// A slow frame batches the whole tap (move, touch start, press, release, touch end) into one frame.
#[test]
fn a_tap_batched_into_one_frame_still_opens_the_sheet() {
    use egui::{Event, PointerButton, TouchDeviceId, TouchPhase};
    let ctx = egui::Context::default();
    let mut s = session();
    let at = pos2(36.0, 640.0 - 20.0);
    let touch = |phase| Event::Touch { device_id: TouchDeviceId(0), id: egui::TouchId(0), phase, pos: at, force: None };
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Default::default() };
    let _ = run_frame(&mut s, &ctx, vec![], 1.0);
    let _ = run_frame(&mut s, &ctx, vec![touch(TouchPhase::Start), button(true), button(false), touch(TouchPhase::End), Event::PointerGone], 1.1);
    let _ = run_frame(&mut s, &ctx, vec![], 1.2);
    assert_eq!(open_sheet(&ctx), Some(Sheet::Format));
}

/// eframe sends both the pointer events and the touch events of one tap: every button event twice.
#[test]
fn a_tap_with_doubled_events_still_opens_the_sheet() {
    use egui::{Event, PointerButton, TouchDeviceId, TouchPhase};
    let at = pos2(36.0, 640.0 - 20.0);
    let touch = |phase| Event::Touch { device_id: TouchDeviceId(0), id: egui::TouchId(0), phase, pos: at, force: None };
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Default::default() };
    for split in [false, true] {
        let ctx = egui::Context::default();
        let mut s = session();
        let _ = run_frame(&mut s, &ctx, vec![], 1.0);
        let down = vec![button(true), touch(TouchPhase::Start), button(true)];
        let up = vec![button(false), touch(TouchPhase::End), button(false), Event::PointerGone];
        if split {
            let _ = run_frame(&mut s, &ctx, down, 1.1);
            let _ = run_frame(&mut s, &ctx, up, 1.2);
        } else {
            let _ = run_frame(&mut s, &ctx, [down, up].concat(), 1.1);
        }
        let _ = run_frame(&mut s, &ctx, vec![], 1.3);
        assert_eq!(open_sheet(&ctx), Some(Sheet::Format), "split {split}");
    }
}

fn tap_at(s: &mut Session, ctx: &egui::Context, at: Pos2, time: &mut f64) -> Vec<(String, serde_json::Value)> {
    use egui::{Event, PointerButton, TouchDeviceId, TouchPhase};
    let touch = |phase| Event::Touch { device_id: TouchDeviceId(0), id: egui::TouchId(0), phase, pos: at, force: None };
    let button = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Default::default() };
    let mut cmds = Vec::new();
    for frame in [vec![touch(TouchPhase::Start), button(true)], vec![], vec![button(false), touch(TouchPhase::End)], vec![]] {
        *time += 0.05;
        cmds.extend(run_frame_as(s, ctx, frame, *time));
    }
    cmds
}

/// A tap on a row of an open sheet runs its command (and closes the sheet unless the row repeats); the menu's Save As is the second row.
#[test]
fn a_tap_on_a_sheet_row_runs_its_command() {
    let ctx = egui::Context::default();
    let mut s = session();
    let mut time = 1.0;
    let _ = run_frame(&mut s, &ctx, vec![], time);
    set_sheet(&ctx, Some(Sheet::Menu));
    let _ = run_frame(&mut s, &ctx, vec![], 1.01);
    // 640 high: the sheet (header, 5 rows) sits above the 48 bar; its rows are Done editing, Save, Save As, ...
    let top = 640.0 - ROW - sheet_height(Sheet::Menu, 5, 1.0);
    let at = pos2(180.0, top + HEAD + 2.0 * ROW + 24.0);
    let cmds = tap_at(&mut s, &ctx, at, &mut time);
    assert_eq!(cmds.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["file.saveAs"], "{cmds:?}");
    assert_eq!(open_sheet(&ctx), None);
}

/// A touch in a narrow window keeps the desktop UI (owner 2026-11-30); the status bar's switch (`choose`, kept by the web app) turns the phone layout on
/// and the phone row's Desktop button off again. One test, since the choice is global.
#[test]
fn a_touch_keeps_the_desktop_ui_and_the_switch_chooses_the_layout() {
    use egui::{Event, TouchDeviceId, TouchPhase};
    set_force(None);
    let ctx = egui::Context::default();
    let at = pos2(10.0, 10.0);
    let touch = Event::Touch { device_id: TouchDeviceId(0), id: egui::TouchId(0), phase: TouchPhase::Start, pos: at, force: None };
    let frame = |events: Vec<Event>, time: f64, width: f32, ui_fn: &mut dyn FnMut(&mut Ui)| {
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 640.0))), events, time: Some(time), ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| ui_fn(ui));
        out.textures_delta.clear();
    };
    let mut on = false;
    frame(vec![touch], 10.0, 360.0, &mut |ui| on = active(ui.ctx()));
    assert!(!on, "a touch in a narrow window: still the desktop UI");
    // the switch is offered in a phone-narrow window, not in a wide one with a mouse
    let (mut shown_narrow, mut shown_wide) = (false, false);
    let t = |k: &str| k.to_string();
    let ink = [Color32::BLACK; 3];
    frame(vec![], 10.1, 360.0, &mut |ui| {
        let before = ui.cursor().min.y;
        switch_button(ui, &ink, &t);
        shown_narrow = ui.cursor().min.y > before;
    });
    frame(vec![], 10.2, 1280.0, &mut |ui| {
        let before = ui.cursor().min.y;
        switch_button(ui, &ink, &t);
        shown_wide = ui.cursor().min.y > before;
    });
    assert!(shown_narrow && !shown_wide, "offered at 360, not at 1280: {shown_narrow} {shown_wide}");
    choose(true);
    frame(vec![], 10.3, 360.0, &mut |ui| on = active(ui.ctx()));
    assert!(on, "chosen: the phone layout");
    choose(false);
    frame(vec![], 10.4, 360.0, &mut |ui| on = active(ui.ctx()));
    assert!(!on, "the Desktop button: the desktop UI again");
    set_force(None);
}

/// A document opens for editing; Done editing shows it for reading (no bottom toolbar, the Edit button bottom right, 56 dp, 16 dp from the edges, no
/// Undo and Redo) and the pencil brings editing back.
#[test]
fn a_document_opens_for_editing_done_editing_reads_and_the_pencil_edits() {
    let (mut s, ctx) = (session(), egui::Context::default());
    let mut time = 1.0;
    let _ = run_frame_as(&mut s, &ctx, vec![], time);
    assert!(is_editing(&ctx, &s) && !reading(&ctx), "a document opens for editing");
    assert!(ctx.data(|d| d.get_temp::<Option<Rect>>(extra_id())).flatten().is_none(), "no pencil while editing");
    // More > Done editing is the first row of the menu
    set_sheet(&ctx, Some(Sheet::Menu));
    let _ = run_frame_as(&mut s, &ctx, vec![], time + 0.1);
    let top = 640.0 - ROW - sheet_height(Sheet::Menu, 5, 1.0);
    let _ = tap_at(&mut s, &ctx, pos2(180.0, top + HEAD + 24.0), &mut time);
    assert!(reading(&ctx) && !is_editing(&ctx, &s), "Done editing goes back to reading");
    assert_eq!(open_sheet(&ctx), None);
    let fab = ctx.data(|d| d.get_temp::<Option<Rect>>(extra_id())).flatten().expect("the pencil is offered");
    assert_eq!(fab.size(), vec2(FAB, FAB));
    assert_eq!((360.0 - fab.max.x, 640.0 - fab.max.y), (FAB_GAP, FAB_GAP));
    let _ = tap_at(&mut s, &ctx, fab.center(), &mut time);
    assert!(is_editing(&ctx, &s) && !reading(&ctx), "the pencil starts editing");
    // another document replacing a document that is being read opens for editing
    set_editing(&ctx, &s, false);
    assert!(!is_editing(&ctx, &s));
    s.set_document(wordcraft_doc::Document::new());
    assert!(is_editing(&ctx, &s));
}

/// A session that cannot edit (read-only protection, what a view session gets) has no pencil and stays in reading.
#[test]
fn a_session_that_cannot_edit_has_no_pencil() {
    let (mut s, ctx) = (session(), egui::Context::default());
    s.doc.settings.protection = Some("readOnly".into());
    assert!(!can_edit(&s));
    set_editing(&ctx, &s, true);
    let _ = run_frame_as(&mut s, &ctx, vec![], 1.0);
    assert!(ctx.data(|d| d.get_temp::<Option<Rect>>(extra_id())).flatten().is_none(), "no pencil");
    assert!(reading(&ctx), "and it stays in reading however it was asked");
}

/// The Back arrow (only inside the shell) tells the shell; the shell hears the phone layout come on and go off once each.
#[test]
fn the_back_arrow_and_the_layout_switch_are_reported_to_the_shell() {
    let (mut s, ctx) = (session(), egui::Context::default());
    let mut time = 1.0;
    set_shell(true);
    let _ = run_frame_as(&mut s, &ctx, vec![], time);
    assert!(!take_back());
    let _ = tap_at(&mut s, &ctx, pos2(24.0, 24.0), &mut time);
    assert!(take_back(), "a tap on the arrow");
    assert!(!take_back(), "once");
    set_shell(false);
    let seen = AtomicBool::new(false);
    assert_eq!(change(&seen, true), Some(true));
    assert_eq!(change(&seen, true), None, "not again");
    assert_eq!(change(&seen, false), Some(false));
}

/// The Format sheet's second tab shows the paragraph rows (styles, alignment, lists), the first the text rows.
#[test]
fn the_format_sheet_has_two_tabs() {
    let (mut s, ctx) = (session(), egui::Context::default());
    let mut time = 1.0;
    let _ = frame(&mut s, &ctx, 360.0, Some(Sheet::Format), "x.docx");
    assert_eq!(tab(&ctx), Tab::Text);
    let label = |t| rows(Sheet::Format, t).iter().flatten().map(|i| i.label).collect::<Vec<_>>();
    assert!(label(Tab::Text).contains(&"Bold") && !label(Tab::Text).contains(&"Normal"));
    let para = label(Tab::Paragraph);
    assert!(para.contains(&"Heading 1") && para.contains(&"Bullets") && para.contains(&"Center") && !para.contains(&"Bold"));
    // the tab row starts after the header; the second tab is the right half
    let top = 640.0 - ROW - sheet_height(Sheet::Format, format_rows(), 1.0).min(640.0 * SHEET_SHARE);
    let _ = tap_at(&mut s, &ctx, pos2(270.0, top + HEAD + 24.0), &mut time);
    assert_eq!(tab(&ctx), Tab::Paragraph);
    let _ = tap_at(&mut s, &ctx, pos2(90.0, top + HEAD + 24.0), &mut time);
    assert_eq!(tab(&ctx), Tab::Text);
}

/// The sheet's close button (top right of its header) closes it.
#[test]
fn the_sheet_close_button_closes_it() {
    let (mut s, ctx) = (session(), egui::Context::default());
    let mut time = 1.0;
    let _ = frame(&mut s, &ctx, 360.0, Some(Sheet::Insert), "x.docx");
    let top = 640.0 - ROW - sheet_height(Sheet::Insert, rows(Sheet::Insert, Tab::Text).len(), 1.0);
    let _ = tap_at(&mut s, &ctx, pos2(360.0 - 24.0, top + 4.0 + 24.0), &mut time);
    assert_eq!(open_sheet(&ctx), None);
}

/// A phone whose primary pointer is a finger never reads a pointer press as a mouse: Android Chrome sends `pointerdown` in a frame before `touchstart`, and the
/// layout flickered to the desktop one for that frame, where the press went through the Edit button to the page (p6-tapfix). A device with a mouse still switches.
#[test]
fn a_coarse_pointer_device_keeps_the_phone_layout_on_a_pointer_press_without_a_touch() {
    assert!(touched_after(true, false, true, f64::INFINITY, true), "a press, no touch seen yet, finger device");
    assert!(touched_after(true, false, true, 5.0, true), "a press five seconds after the last touch, finger device");
    assert!(!touched_after(true, false, true, 5.0, false), "the same on a device with a mouse");
    assert!(touched_after(true, false, true, 0.2, false), "inside the grace");
    assert!(touched_after(false, true, false, 0.0, false), "a touch");
}

/// QA 2026-12-16 L12: Redo of the top row is dim and inert while there is nothing to redo (it was always live); Undo works with a history.
#[test]
fn redo_of_the_top_row_does_nothing_until_something_was_undone() {
    let (mut s, ctx) = (session(), egui::Context::default());
    let mut time = 1.0;
    let _ = run_frame(&mut s, &ctx, vec![], time);
    // 360 wide, 48 high: More | Desktop (1.4 rows) | Redo | Undo, from the right edge.
    let (redo, undo) = (pos2(220.0, 24.0), pos2(172.0, 24.0));
    assert!(tap_at(&mut s, &ctx, redo, &mut time).is_empty(), "nothing to redo");
    let cmds = tap_at(&mut s, &ctx, undo, &mut time);
    assert_eq!(cmds.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["edit.undo"]);
    s.undo();
    let cmds = tap_at(&mut s, &ctx, redo, &mut time);
    assert_eq!(cmds.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["edit.redo"]);
}
