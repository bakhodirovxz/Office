//! The `postMessage` bridge to a parent page (`?host=parent`), for pages that embed WordCraft in
//! an `<iframe>` (a document server, a Nextcloud app). Messages are plain objects with a `type`:
//!
//! - `wordcraft:ready` (to the parent): `{ version }`, the app is listening; send a document now.
//! - `wordcraft:open` (from the parent): `{ name, bytes }`, bytes an `ArrayBuffer` or
//!   `Uint8Array`. It opens like a document picked with File › Open or dropped on the window.
//!   `readOnly: true` opens it read only: the document is held under Restrict Editing's read-only
//!   protection (typing, paste and every editing command are refused, and Stop Protection doesn't
//!   lift it), and Save, Save As and the exports are refused. Absent or false opens it editable.
//!   `canDownload: false` withholds Save As and the exports, `canPrint: false` Print (greyed out,
//!   and their keyboard shortcuts refused); both default to true. The browser's own print command
//!   can't be blocked from a page, so this only removes the editor's own entries.
//!   `dirty: true` (office overlay, wordcraft/0146) opens it with unsaved changes: the parent hands back a
//!   `wordcraft:autosave` it kept (the page died), so it stays marked unsaved and keeps being autosaved.
//! - `wordcraft:opened` (to the parent): `{ name }`, a document has replaced the one shown. Every `open` gets exactly one `opened` or
//!   `failed` (wordcraft/0192, 0196), also when the editor first asks about it (its password, or the unsaved changes it would replace):
//!   the answer then comes when the question ends. `readOnly`, `canDownload` and `canPrint` apply when the open takes effect.
//! - `wordcraft:asking` (to the parent): `{ name }`, the editor asks about the one the parent sent (wordcraft/0196). Not an answer: the
//!   question is on the page, so a host's "Opening" cover should lift; `opened`, or `failed` (`cancelled`), follows.
//! - `wordcraft:requestSave` (from the parent): save now, as File › Save does.
//! - `wordcraft:save` (to the parent): `{ name, bytes }` (a transferred `ArrayBuffer`) for every
//!   file WordCraft would otherwise download: Save, Save As and the exports. The parent stores it
//!   and reports failures itself with `wordcraft:saved`: the document stays marked as unsaved (no
//!   `dirty: false`) until every file sent has been acknowledged.
//! - `wordcraft:saved` (from the parent): `{ ok }`, the answer to one `wordcraft:save`, in order.
//!   `ok: true` lets the unsaved mark go (if nothing was edited since); `ok: false` keeps it, and
//!   marks a document that was clean after the save as unsaved again.
//! - `wordcraft:autosave` (to the parent): `{ name, bytes }`, the document with its unsaved changes,
//!   sent when the tab is hidden or the page goes away, 3 s after the last edit while the document
//!   has unsaved changes (at least every 30 s of continuous editing, never twice within 3 s), so
//!   the parent holds the work if the browser then kills the page. It is not a save: the document
//!   stays dirty, and nothing is sent for a clean or read-only document.
//! - `window.__hostFinalCopy()` (called by the parent, synchronously): the document as `wordcraft:autosave` would send it, a
//!   `Uint8Array`, when it has unsaved changes not handed over yet; `null` otherwise (clean, read only, already handed over).
//!   The parent calls it as it ends the session (its `pagehide` runs before this page's). It counts as a handover.
//! - `wordcraft:dirty` (to the parent): `{ dirty }` whenever unsaved changes appear or go away.
//! - `wordcraft:commands` (from the parent): list the commands. The answer, `wordcraft:commands` (to the
//!   parent), is `{ commands: [{ id, label, enabled, shortcut }] }`: the commands that need no required parameter,
//!   `label` in the editor's language, `shortcut` as the platform writes it (empty: none). A host page
//!   builds an accessible command palette from it (the canvas has no DOM for a screen reader).
//! - `wordcraft:run` (from the parent): `{ id }`, run that command as a button would. The answer,
//!   `wordcraft:ran` (to the parent), is `{ id, ok, error }`.
//! - `wordcraft:back` (to the parent): Home in the title bar was clicked, only when the page was opened with `back=1` (the Hoshiya shell).
//! - `wordcraft:focus` (from the parent): put keyboard focus back on the document.
//! - `wordcraft:focusOut` (to the parent): `{ palette }`, the user pressed F6 (leave the editor, `palette`
//!   false) or F1 (open the command palette, `palette` true); a canvas swallows Tab, so these are the
//!   keyboard way out.
//! - `wordcraft:plugins`, `wordcraft:pluginActions` (from the parent) and `wordcraft:pluginsSet`,
//!   `wordcraft:pluginCall`, `wordcraft:pluginResults`, `wordcraft:pluginEvent` (to the parent): the plugin
//!   bridge, handled by `docs_office::plugin_web` (docs/plugins.md, sections 9 and 9a). The page runs the
//!   plugin in a Worker; the editor runs its actions, locks input while a call is pending and restores on failure.
//! - `wordcraft:failed` (to the parent): `{ error }` when the app couldn't start, open the file the parent sent (wordcraft/0192)
//!   or save, or lost its WebGL context (`webglcontextlost`: the page can't be drawn again, reload it).
//!
//! Only the parent window is heard or answered, and only on its origin: the page's own unless
//! `&parent_origin=` names another. In host mode the page starts with an empty document and the
//! parent guards leaving the page.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use serde_json::json;
use wasm_bindgen::JsCast as _;
use wasm_bindgen::JsValue;
use wasm_bindgen::closure::Closure;
use wordcraft_ui_egui::{HostFlags, HostOpen, HostOpens, OpenAnswer, OpenOutcome, Services, WordApp};

/// Room kept beside a page (screen points) before a page at 100 % counts as wider than the view.
const FIT_MARGIN: f32 = 48.0;

/// The name a document gets when the parent opened none.
const DEFAULT_NAME: &str = "document.docx";

#[derive(Clone)]
pub struct Bridge {
    window: web_sys::Window,
    parent: web_sys::Window,
    origin: String,
    /// The parent asked for a save since the last frame.
    save_requested: Rc<Cell<bool>>,
    /// The page was hidden or is going away since the last frame: hand over the unsaved document.
    autosave: Rc<Cell<bool>>,
    /// The parent opened the document read only (`wordcraft:open { readOnly }`).
    read_only: Rc<Cell<bool>>,
    /// `wordcraft:open { canDownload }` and `{ canPrint }`: false withholds Save As and the exports, or Print.
    can_download: Rc<Cell<bool>>,
    can_print: Rc<Cell<bool>>,
    /// The parent asked for the command list since the last frame.
    list_requested: Rc<Cell<bool>>,
    /// Command ids the parent asked to run since the last frame.
    runs: Rc<RefCell<Vec<String>>>,
    /// Files sent as `wordcraft:save` that the parent hasn't answered with `wordcraft:saved` yet.
    pending: Rc<Cell<u32>>,
    /// Answers (`ok`) received since the last frame.
    acks: Rc<RefCell<Vec<bool>>>,
    /// When the unsaved document is next handed over by the periodic autosave (see `autosave`).
    debounce: Rc<RefCell<crate::autosave::Debounce>>,
    /// The unsaved-changes state last reported to the parent.
    reported: Rc<Cell<Option<bool>>>,
    /// The document shown when the parent was last told (`wordcraft:opened`).
    document: Rc<Cell<Option<u64>>>,
    /// The name of the document the parent opened last.
    name: Rc<RefCell<String>>,
    /// Frames left before the zoom of a document just opened is judged (see `sync`).
    zoom_check: Rc<Cell<u8>>,
    /// Answers to the opens the parent sent, not posted yet: held while a document is being shaped (wordcraft/0192, 0196).
    answers: Rc<RefCell<Vec<OpenAnswer>>>,
    /// The test seam of `sync` (wordcraft/0193): panic in the next frame.
    test_panic: Rc<Cell<bool>>,
}

impl Bridge {
    /// `None` when the page isn't framed (there is no parent to talk to).
    pub fn new(parent_origin: Option<String>) -> Option<Self> {
        let window = web_sys::window()?;
        let parent = window.parent().ok().flatten()?;
        if js_sys::Object::is(&parent, &window) {
            return None;
        }
        let origin = match parent_origin.filter(|o| !o.is_empty()) {
            Some(origin) => origin,
            None => window.location().origin().ok()?,
        };
        Some(Self {
            window,
            parent,
            origin,
            save_requested: Rc::default(),
            autosave: Rc::default(),
            read_only: Rc::default(),
            can_download: Rc::new(Cell::new(true)),
            can_print: Rc::new(Cell::new(true)),
            list_requested: Rc::default(),
            runs: Rc::default(),
            pending: Rc::default(),
            acks: Rc::default(),
            debounce: Rc::default(),
            reported: Rc::default(),
            document: Rc::default(),
            name: Rc::new(RefCell::new(DEFAULT_NAME.to_string())),
            zoom_check: Rc::default(),
            answers: Rc::default(),
            test_panic: Rc::default(),
        })
    }

    /// Send saved and exported files to the parent instead of downloading them, tell it when
    /// unsaved changes appear, and hear documents and save requests from it.
    pub fn connect(&self, services: &mut Services, ctx: egui::Context) {
        self.listen_lifecycle(&ctx);
        self.listen_keys();
        let opens = HostOpens::default();
        services.host_opens = Some(opens.clone());
        self.listen(opens, ctx);
        let bridge = self.clone();
        services.download = Some(Box::new(move |name: &str, bytes: &[u8]| {
            if bridge.read_only.get() {
                return Err("the document is open read only".to_string());
            }
            bridge.post_file("wordcraft:save", name, bytes)?;
            bridge.pending.set(bridge.pending.get() + 1);
            Ok(())
        }));
        let bridge = self.clone();
        services.blocked = Some(Box::new(move |id: &str| {
            (id == "document.readOnly" && bridge.read_only.get())
                || (!bridge.can_download.get()
                    && matches!(id, "file.saveAs" | "file.exportPdf" | "file.exportPng" | "backstage.saveAs" | "backstage.export"))
                || (!bridge.can_print.get()
                    && matches!(id, "file.print" | "file.printPdf" | "file.printMarkup" | "ui.print" | "ui.printSubmit" | "backstage.print"))
        }));
        // Keep the hook the web shell installed (the leave-page guard reads it).
        let bridge = self.clone();
        let previous = services.on_dirty.take();
        services.on_dirty = Some(Box::new(move |dirty| {
            if let Some(previous) = &previous {
                previous(dirty);
            }
            // A saved document stays unsaved until the parent has stored the file.
            if !dirty && bridge.pending.get() > 0 {
                return;
            }
            if bridge.reported.get() != Some(dirty) && bridge.send(&[("type", "wordcraft:dirty".into()), ("dirty", dirty.into())]) {
                bridge.reported.set(Some(dirty));
            }
        }));
    }

    /// Home in the title bar goes back to the parent's home page (`?back=1`, the Hoshiya shell only).
    pub fn home_fn(&self) -> Box<dyn Fn()> {
        let bridge = self.clone();
        Box::new(move || {
            bridge.send(&[("type", "wordcraft:back".into())]);
        })
    }

    pub fn post_ready(&self) {
        self.send(&[("type", "wordcraft:ready".into()), ("version", env!("CARGO_PKG_VERSION").into())]);
    }

    pub fn post_failed(&self, error: &str) {
        self.send(&[("type", "wordcraft:failed".into()), ("error", error.into())]);
    }

    /// A panic ends the editor (wasm does not unwind): after the hooks before this one (eframe logs it and stops), the parent gets
    /// `wordcraft:failed { error, panic: true }` with the message and where it happened (wordcraft/0193), so a host's "Opening" cover
    /// does not wait for good and the user sees what to report. Call once, after `eframe::WebRunner::new` installed its handler.
    pub fn report_panics(&self) {
        // A panic hook must be `Send + Sync` (the bridge's `Rc`s are not): it finds the parent again and keeps only the origin.
        static ORIGIN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        if ORIGIN.set(self.origin.clone()).is_err() {
            return;
        }
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            previous(info);
            let parent = web_sys::window().and_then(|w| w.parent().ok().flatten());
            let report = message(&[("type", "wordcraft:failed".into()), ("error", info.to_string().into()), ("panic", true.into())]);
            if let (Some(parent), Some(report), Some(origin)) = (parent, report, ORIGIN.get()) {
                let _ = parent.post_message(&report, origin);
            }
        }));
    }

    /// After each frame: run a save the parent asked for, and tell it when another document is
    /// shown (office overlay, wordcraft/0142: not while it is still being shaped, `warming`).
    pub fn sync(&self, ctx: &egui::Context, app: &mut WordApp, warming: bool) {
        // Test seam (wordcraft/0193): `localStorage["wordcraft.testPanic"] = "open"` makes the next open the parent sends panic in this
        // frame, the way a fault in the editor would; only a page of this origin can set it.
        if self.test_panic.replace(false) {
            test_panic();
        }
        let id = app.session.document_id();
        // Each open's own outcome (wordcraft/0196). What the open asked for (name, read only, downloads, printing) applies when it takes
        // effect, so a refused open leaves the document shown as it was; the editor asking first is a notice, not an answer.
        for answer in std::mem::take(&mut app.open_answers) {
            match &answer.outcome {
                OpenOutcome::Opened(flags) => {
                    *self.name.borrow_mut() = answer.name.clone();
                    self.read_only.set(flags.read_only);
                    // wordcraft/0152: also the exceptions, Stop Protection and Undo are refused before they run
                    wordcraft_engine::cmd::protect::set_host_read_only(flags.read_only);
                    self.can_download.set(flags.can_download);
                    self.can_print.set(flags.can_print);
                }
                OpenOutcome::Asking => {
                    // Its password or unsaved-changes question is on the page: the shell must lift its cover (it has no answer yet).
                    self.send(&[("type", "wordcraft:asking".into()), ("name", answer.name.as_str().into())]);
                    continue;
                }
                OpenOutcome::Failed(_) => {}
            }
            self.answers.borrow_mut().push(answer);
        }
        // The first document of a phone-narrow window (the editor's own blank page, New) is judged too (wordcraft/0191): at 100 % its
        // lines ran past the right edge.
        if !warming && self.document.get().is_none() && wordcraft_ui_egui::office_overlay::narrow(ctx) {
            self.zoom_check.set(3);
        }
        let shown = (!warming).then(|| self.document.replace(Some(id)));
        let replaced = shown.is_some_and(|shown| shown.is_some_and(|shown| shown != id));
        // Every open the parent sends is answered once, in order (docs/phase5/r6.md, wordcraft/0192, 0196): `failed` with the reason when
        // the file was refused or the editor's question about it was cancelled, `opened` when its document is shown. Held while warming.
        let mut opened = false;
        if !warming {
            for answer in self.answers.take() {
                match &answer.outcome {
                    OpenOutcome::Failed(error) => self.post_failed(error),
                    _ => {
                        opened = true;
                        self.send(&[("type", "wordcraft:opened".into()), ("name", answer.name.as_str().into())]);
                    }
                }
            }
        }
        if replaced {
            // A document the user opened in the editor (no answer for it): the parent hears of it too.
            if !opened {
                self.send(&[("type", "wordcraft:opened".into()), ("name", self.name.borrow().as_str().into())]);
            }
            // A host-opened document starts at 100 %, whatever zoom or fit mode the file was saved with.
            let dirty = app.session.dirty;
            let _ = app.run("view.zoom", json!({"value": 100}));
            app.session.dirty = dirty;
            self.zoom_check.set(3);
        }
        // Once the page is laid out (a frame or two later): fit the width only when the page at
        // 100 % is wider than the view.
        if self.zoom_check.get() > 0 {
            self.zoom_check.set(self.zoom_check.get() - 1);
            if self.zoom_check.get() == 0
                && let (Some(view), Some(page)) = (app.canvas.canvas_rect, app.canvas.page_rects.first())
                && app.canvas.scale > 0.0
                && page.width() / app.canvas.scale * wordcraft_ui_egui::canvas::PX_PER_PT > view.width() - FIT_MARGIN
            {
                let dirty = app.session.dirty;
                // A phone-narrow window (wordcraft/0190): Text Width, so the text is as large as the width allows (Page Width shows 12 pt at about 5 px).
                let fit = if wordcraft_ui_egui::office_overlay::narrow(ctx) { "textWidth" } else { "pageWidth" };
                let _ = app.run("view.zoom", json!({ "value": fit }));
                app.session.dirty = dirty;
            }
            ctx.request_repaint();
        }
        // The phone layout's row is the only bar (wordcraft/0143): the shell hides its header while it is on, and Back is the shell's Home.
        #[cfg(feature = "office-ext")]
        {
            if let Some(on) = docs_office::phone::take_phone_change() {
                self.send(&[("type", "wordcraft:phone".into()), ("on", on.into())]);
            }
            if docs_office::phone::take_back() {
                self.send(&[("type", "wordcraft:back".into())]);
            }
        }
        // Read only is Restrict Editing's read-only protection, put back if the user lifts it or a
        // document replaced the one it was set on.
        if self.read_only.get() && app.session.doc.settings.protection.as_deref() != Some("readOnly") {
            app.session.doc.settings.protection = Some("readOnly".into());
            ctx.request_repaint();
        }
        if self.list_requested.replace(false) {
            let list = js_sys::Array::new();
            // A required parameter is written `"key":` in `params`, an optional one `"key"?:`: only the second kind runs from a bare id.
            for spec in app.session.registry.all().iter().filter(|s| !s.params.contains("\":")) {
                if let Some(item) = message(&[
                    ("id", spec.id.into()),
                    ("label", wordcraft_ui_egui::i18n::t(spec.label).into()),
                    ("enabled", wordcraft_ui_egui::widgets::enabled(app, spec.id).into()),
                    ("shortcut", wordcraft_ui_egui::widgets::shortcut_text(app, spec.id).as_str().into()),
                ]) {
                    list.push(&item);
                }
            }
            self.send(&[("type", "wordcraft:commands".into()), ("commands", list.into())]);
        }
        for id in self.runs.take() {
            let result = app.run(&id, json!({}));
            let error = result.as_ref().err().map(String::as_str).unwrap_or("");
            self.send(&[("type", "wordcraft:ran".into()), ("id", id.as_str().into()), ("ok", result.is_ok().into()), ("error", error.into())]);
            app.canvas.want_focus = true;
            ctx.request_repaint();
        }
        #[cfg(feature = "office-ext")]
        if docs_office::plugin_web::sync(&mut app.session, &|m, transfer| self.parent.post_message_with_transfer(m, &self.origin, transfer).is_ok()) {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        for ok in self.acks.take() {
            if self.pending.get() == 0 {
                break;
            }
            self.pending.set(self.pending.get() - 1);
            if !ok {
                app.session.dirty = true;
            }
            // `Services::on_dirty` reports the result in the next frame.
            ctx.request_repaint();
        }
        if self.save_requested.replace(false) && !self.read_only.get() {
            if let Err(e) = app.run("file.save", json!({})) {
                self.post_failed(&e);
            }
            // The saved document is clean now: a frame reports it (`Services::on_dirty`).
            ctx.request_repaint();
        }
        // The periodic autosave, only while there are unsaved changes: shortly after the last edit,
        // and at the latest every `autosave::MAX_MS` of continuous editing.
        if app.session.dirty && !self.read_only.get() {
            match self.debounce.borrow_mut().tick(app.session.rev(), js_sys::Date::now()) {
                crate::autosave::Tick::Send => self.autosave.set(true),
                // An idle page draws no frames: wake up when the time is up.
                crate::autosave::Tick::Wait(ms) => ctx.request_repaint_after(std::time::Duration::from_millis(ms as u64 + 1)),
                crate::autosave::Tick::Idle => {}
            }
        } else {
            self.debounce.borrow_mut().reset();
        }
        // Not through `file.save`: the document stays dirty and the browser downloads nothing.
        if self.autosave.replace(false) && app.session.dirty {
            self.debounce.borrow_mut().mark_sent(app.session.rev(), js_sys::Date::now());
            let name = self.name.borrow().clone();
            if let Err(e) = self.unsaved_bytes(app).and_then(|b| self.post_file("wordcraft:autosave", &name, &b)) {
                log::error!("couldn't hand {name} to the page for safekeeping: {e}");
            }
        }
    }

    /// The document with its unsaved changes, as `wordcraft:autosave` hands it over.
    fn unsaved_bytes(&self, app: &WordApp) -> Result<Vec<u8>, String> {
        wordcraft_ui_egui::office_overlay::autosave_bytes(app, &self.name.borrow())
    }

    /// The parent's synchronous pull as it ends the session (`window.__hostFinalCopy`, see `expose_final_copy`): the document
    /// when it has unsaved changes not handed over yet, else `None` (clean, read only, or the last autosave holds them). It
    /// counts as a handover, so the autosave doesn't send the same state again.
    pub fn final_copy(&self, app: &WordApp) -> Option<Vec<u8>> {
        let rev = app.session.rev();
        if !app.session.dirty || self.read_only.get() || self.debounce.borrow().was_sent(rev) {
            return None;
        }
        self.debounce.borrow_mut().mark_sent(rev, js_sys::Date::now());
        self.unsaved_bytes(app).map_err(|e| log::error!("couldn't hand the document to the page as it closed: {e}")).ok()
    }

    /// `window.__hostFinalCopy()` for the parent: `pull`'s bytes as a `Uint8Array`, or `null`. The parent calls it in its own
    /// `pagehide` or close, which runs before this page's: a `postMessage` from here would reach a parent already gone.
    pub fn expose_final_copy(&self, pull: impl Fn() -> Option<Vec<u8>> + 'static) {
        let f = Closure::<dyn Fn() -> JsValue>::new(move || pull().map_or(JsValue::NULL, |b| js_sys::Uint8Array::from(b.as_slice()).into()));
        if js_sys::Reflect::set(&self.window, &JsValue::from_str("__hostFinalCopy"), f.as_ref()).is_ok() {
            // It lives as long as the page.
            f.forget();
        }
    }

    /// Hidden tabs and vanishing pages (`visibilitychange`, `pagehide`) may be the last chance to
    /// get the work out, and a lost WebGL context leaves a page that can't be drawn again. eframe
    /// keeps running the app's logic in a hidden tab (on a timer), so the flag set here is seen.
    fn listen_lifecycle(&self, ctx: &egui::Context) {
        let Some(document) = self.window.document() else { return };
        let on_hide = {
            let (autosave, ctx, document) = (self.autosave.clone(), ctx.clone(), document.clone());
            Closure::<dyn FnMut()>::new(move || {
                if document.hidden() {
                    autosave.set(true);
                    ctx.request_repaint();
                }
            })
        };
        let on_pagehide = {
            let (autosave, ctx) = (self.autosave.clone(), ctx.clone());
            Closure::<dyn FnMut()>::new(move || {
                autosave.set(true);
                ctx.request_repaint();
            })
        };
        let on_lost = {
            let (bridge, ctx) = (self.clone(), ctx.clone());
            Closure::<dyn FnMut()>::new(move || {
                bridge.autosave.set(true);
                bridge.post_failed("webglcontextlost");
                ctx.request_repaint();
            })
        };
        let listen = |target: &web_sys::EventTarget, event: &str, closure: &Closure<dyn FnMut()>| {
            let _ = target.add_event_listener_with_callback(event, closure.as_ref().unchecked_ref());
        };
        listen(&document, "visibilitychange", &on_hide);
        listen(&self.window, "pagehide", &on_pagehide);
        if let Some(canvas) = document.get_element_by_id("wordcraft_canvas") {
            listen(&canvas, "webglcontextlost", &on_lost);
        }
        // The listeners live as long as the page.
        on_hide.forget();
        on_pagehide.forget();
        on_lost.forget();
    }

    /// F6 leaves the editor and F1 opens the host's command palette (neither key is a command here).
    fn listen_keys(&self) {
        let bridge = self.clone();
        let on_key = Closure::<dyn FnMut(web_sys::KeyboardEvent)>::new(move |event: web_sys::KeyboardEvent| {
            let key = event.key();
            if (key == "F6" || key == "F1") && !(event.ctrl_key() || event.alt_key() || event.shift_key() || event.meta_key()) {
                event.prevent_default();
                bridge.send(&[("type", "wordcraft:focusOut".into()), ("palette", (key == "F1").into())]);
            }
        });
        let _ = self.window.add_event_listener_with_callback_and_bool("keydown", on_key.as_ref().unchecked_ref(), true);
        on_key.forget();
    }

    fn post_file(&self, kind: &str, path: &str, bytes: &[u8]) -> Result<(), String> {
        let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.to_string());
        let buffer = js_sys::Uint8Array::from(bytes).buffer();
        let message = message(&[("type", kind.into()), ("name", name.as_str().into()), ("bytes", buffer.clone().into())])
            .ok_or_else(|| "couldn't build the message".to_string())?;
        self.parent
            .post_message_with_transfer(&message, &self.origin, &js_sys::Array::of1(&buffer))
            .map_err(|e| e.as_string().unwrap_or_else(|| format!("{e:?}")))
    }

    fn listen(&self, opens: HostOpens, ctx: egui::Context) {
        let bridge = self.clone();
        let on_message = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |event: web_sys::MessageEvent| {
            if event.origin() != bridge.origin || !event.source().is_some_and(|s| js_sys::Object::is(&s, &bridge.parent)) {
                return;
            }
            let data = event.data();
            match string(&data, "type").as_deref() {
                Some("wordcraft:open") => {
                    let name = string(&data, "name").filter(|n| !n.trim().is_empty()).unwrap_or_else(|| DEFAULT_NAME.to_string());
                    let bytes = bytes(&data).ok_or_else(|| "the document bytes are neither an ArrayBuffer nor a Uint8Array".to_string());
                    let flags = HostFlags {
                        read_only: bool_field(&data, "readOnly"),
                        can_download: flag(&data, "canDownload"),
                        can_print: flag(&data, "canPrint"),
                    };
                    let storage = bridge.window.local_storage().ok().flatten();
                    bridge.test_panic.set(storage.and_then(|s| s.get_item("wordcraft.testPanic").ok().flatten()).as_deref() == Some("open"));
                    opens.lock().unwrap_or_else(|e| e.into_inner()).push(HostOpen { name, bytes, dirty: bool_field(&data, "dirty"), flags });
                }
                Some("wordcraft:requestSave") => bridge.save_requested.set(true),
                Some("wordcraft:commands") => bridge.list_requested.set(true),
                Some("wordcraft:run") => bridge.runs.borrow_mut().extend(string(&data, "id")),
                Some("wordcraft:focus") => {
                    if let Some(canvas) = bridge
                        .window
                        .document()
                        .and_then(|d| d.get_element_by_id("wordcraft_canvas"))
                        .and_then(|c| c.dyn_into::<web_sys::HtmlElement>().ok())
                    {
                        let _ = canvas.focus();
                    }
                }
                Some("wordcraft:saved") => bridge.acks.borrow_mut().push(bool_field(&data, "ok")),
                #[cfg(feature = "office-ext")]
                Some(plugin) if plugin.starts_with("wordcraft:plugin") => docs_office::plugin_web::incoming(&data),
                _ => return,
            }
            ctx.request_repaint();
        });
        if self.window.add_event_listener_with_callback("message", on_message.as_ref().unchecked_ref()).is_ok() {
            // The listener lives as long as the page.
            on_message.forget();
        }
    }

    /// Post a message to the parent; false if it couldn't be sent.
    fn send(&self, fields: &[(&str, JsValue)]) -> bool {
        message(fields).is_some_and(|m| self.parent.post_message(&m, &self.origin).is_ok())
    }
}

/// The test seam's panic (see `Bridge::sync`).
#[allow(clippy::panic)]
fn test_panic() -> ! {
    panic!("test panic (localStorage wordcraft.testPanic)")
}

fn message(fields: &[(&str, JsValue)]) -> Option<js_sys::Object> {
    let m = js_sys::Object::new();
    for (key, value) in fields {
        js_sys::Reflect::set(&m, &JsValue::from_str(key), value).ok()?;
    }
    Some(m)
}

fn string(data: &JsValue, key: &str) -> Option<String> {
    js_sys::Reflect::get(data, &JsValue::from_str(key)).ok()?.as_string()
}

fn bool_field(data: &JsValue, key: &str) -> bool {
    js_sys::Reflect::get(data, &JsValue::from_str(key)).ok().and_then(|v| v.as_bool()).unwrap_or(false)
}

/// A boolean field that is true unless the parent sent `false`.
fn flag(data: &JsValue, key: &str) -> bool {
    js_sys::Reflect::get(data, &JsValue::from_str(key)).ok().and_then(|v| v.as_bool()).unwrap_or(true)
}

/// `bytes` as an `ArrayBuffer` or `Uint8Array`.
fn bytes(data: &JsValue) -> Option<Vec<u8>> {
    let bytes = js_sys::Reflect::get(data, &JsValue::from_str("bytes")).ok()?;
    if let Some(array) = bytes.dyn_ref::<js_sys::Uint8Array>() {
        Some(array.to_vec())
    } else if bytes.is_instance_of::<js_sys::ArrayBuffer>() {
        Some(js_sys::Uint8Array::new(&bytes).to_vec())
    } else {
        None
    }
}
