//! The status bar's macro badge and circular-reference warning speak the interface language (they were English literals).

use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::Session;
use gridcraft_ui_egui::SheetApp;
use gridcraft_ui_egui::i18n::Language;
use serde_json::json;

#[test]
fn status_bar_warnings_follow_the_language() {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "A1", "input": "=A1+1"})).unwrap();
    let d = s.active_mut().unwrap();
    std::sync::Arc::make_mut(&mut d.wb).vba_project = Some(vec![0xd0, 0xcf, 0x11, 0xe0]);
    let mut app = SheetApp::new(s, Default::default());
    app.ui.language = Language::Ru;
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1200.0, 800.0)).build_ui_state(
        |ui, app: &mut SheetApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    h.run_steps(4);
    let ru = Language::Ru;
    // Rows that exist only with our catalogs stay English in a pristine-like build; the label is whatever `tr` answers.
    h.get_by_label(ru.tr("Macros preserved (not executed)"));
    h.get_by_label_contains(&format!("{}: ", ru.tr("Circular References")));
}
