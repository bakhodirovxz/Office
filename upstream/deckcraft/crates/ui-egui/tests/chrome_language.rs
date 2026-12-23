//! The title bar's "Edited" mark follows the interface language (it was an English literal).

use deckcraft_engine::Session;
use deckcraft_ui_egui::{Services, SlideApp, i18n};
use serde_json::json;

#[test]
fn the_edited_mark_in_the_title_bar_is_translated() {
    let mut session = Session::with_new();
    session.execute("insert.textBox", &json!({"rect": [40.0, 300.0, 300.0, 40.0], "text": "x"})).unwrap();
    let mut app = SlideApp::new(session, Services::default());
    app.ui.language = "ru".into();
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SlideApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    );
    h.run_steps(3);
    let edited = i18n::tr(i18n::from_pref("ru"), " — Edited");
    let titles: Vec<String> = h
        .output()
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::Text(t) => Some(t.galley.job.text.clone()),
            _ => None,
        })
        .collect();
    assert!(titles.iter().any(|t| t.ends_with(edited)), "{edited:?} not in {titles:?}");
}
