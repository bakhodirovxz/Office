//! office overlay (gridcraft/0953): closing the window asks about each workbook with unsaved changes first.

use egui::ViewportCommand;
use serde_json::json;

use crate::SheetApp;

#[derive(Default)]
pub(crate) struct Quit {
    /// Workbooks (uid) the user chose not to save.
    discarded: Vec<u64>,
    /// Every question is answered: the next close goes ahead.
    pub(crate) confirmed: bool,
}

impl SheetApp {
    /// Every frame: the window's close button, Alt+F4 and the like.
    pub(crate) fn watch_close(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && !std::mem::take(&mut self.quit.confirmed) {
            self.quit.discarded.clear();
            if !self.nothing_unsaved() {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            }
        }
    }

    /// The question about the active workbook is answered (`discard`: without saving): ask about the next one, or close the window.
    pub(crate) fn quit_answered(&mut self, ctx: &egui::Context, discard: bool) {
        if discard {
            self.quit.discarded.extend(self.session.active().map(|d| d.uid));
        }
        if self.nothing_unsaved() {
            self.quit.confirmed = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    /// False: a cell that can't be entered stays open, or the question about an unsaved workbook is on the screen.
    fn nothing_unsaved(&mut self) -> bool {
        if !self.commit_edit(0, 0, false, false) {
            return false;
        }
        if let Err(e) = self.commit_text_box_edit() {
            self.message = Some(("Text Box".into(), crate::clean_error(&e)));
            return false;
        }
        let unsaved = |d: &gridcraft_engine::DocState| d.is_dirty() && !self.quit.discarded.contains(&d.uid);
        let Some(i) = self.session.documents().iter().position(unsaved) else { return true };
        self.session.set_active(i);
        self.backstage = None;
        let title = self.session.active().map(|d| d.display_title());
        self.open_dialog("saveChanges", json!({"title": title, "quit": true}));
        false
    }
}
