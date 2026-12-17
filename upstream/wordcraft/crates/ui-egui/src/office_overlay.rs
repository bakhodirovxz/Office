// Added by the office overlay patch queue. MIT OR Apache-2.0.
//! The brand overlay: the product name, attribution, icon, chrome flags and fallback fonts that
//! `cargo xt overlay` renders from `brand/brand.toml`. Without `OFFICE_OVERLAY_DIR` at build time
//! every value is upstream's own, so a build without an overlay behaves like upstream.

include!(concat!(env!("OUT_DIR"), "/office_overlay_gen.rs"));

use std::collections::BTreeMap;
use std::sync::Mutex;

/// The interface language code, lowercase (`en`, `ru`, `uz-latn`, ...), as the overlay keys it.
fn lang_code() -> String {
    (crate::i18n::current().code()).to_ascii_lowercase()
}

fn by_lang(table: &'static [(&'static str, &'static str)], fallback: &'static str) -> &'static str {
    let code = lang_code();
    let find = |c: &str| table.iter().find(|(k, _)| *k == c).map(|(_, v)| *v);
    find(&code).or_else(|| find("en")).unwrap_or(fallback)
}

/// The app's display name in the current interface language.
pub fn app_name() -> &'static str {
    by_lang(APP_NAMES, APP_NAME)
}

/// The "based on" line in the current interface language (empty without an overlay).
pub fn attribution() -> &'static str {
    by_lang(ATTRIBUTION, "")
}

/// Upstream sentences that advertise upstream's community; `rebrand` removes them.
const REMOVED: &[&str] = &["Part of the Crafting Apps from the ArtCraft team.", "Part of ArtCraft."];

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Replace whole-token occurrences of `from` in `s`.
fn replace_token(s: &str, from: &str, to: &str) -> String {
    let mut out = String::with_capacity(s.len() + to.len());
    let mut rest = s;
    while let Some(i) = rest.find(from) {
        let (head, tail) = rest.split_at(i);
        let after = &tail[from.len()..];
        let before_ok = head.chars().next_back().is_none_or(|c| !is_word_char(c));
        let after_ok = after.chars().next().is_none_or(|c| !is_word_char(c));
        out.push_str(head);
        out.push_str(if before_ok && after_ok { to } else { from });
        rest = after;
    }
    out.push_str(rest);
    out
}

static INTERNED: Mutex<BTreeMap<String, &'static str>> = Mutex::new(BTreeMap::new());

/// Show `s` under the overlay's name: every upstream name token becomes `app_name()` and the upstream community
/// sentences are dropped. Returns `s` itself when there is no overlay or nothing matches. A changed string is
/// interned, so the cache holds one entry per distinct (language, source) pair.
pub fn rebrand(s: &str) -> &str {
    if !ACTIVE || UPSTREAM_NAMES.is_empty() || !(s.contains("Craft") || s.contains("Discord")) {
        return s;
    }
    let key = format!("{}\u{1f}{s}", lang_code());
    let mut cache = INTERNED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(done) = cache.get(&key) {
        return *done;
    }
    let mut out = s.to_string();
    for sentence in REMOVED {
        out = out.replace(sentence, "");
    }
    for name in UPSTREAM_NAMES {
        out = replace_token(&out, name, app_name());
    }
    if out.contains('\n') && out.contains("ArtCraft") {
        // A translation of an upstream "Part of ..." sentence: drop the lines that still name upstream's publisher.
        out = out.lines().filter(|l| !l.contains("ArtCraft")).collect::<Vec<_>>().join("\n");
    }
    let out = out.trim().to_string();
    debug_assert!(cache.len() < 4096, "rebrand cache is bounded by the catalog size");
    let leaked: &'static str = Box::leak(out.into_boxed_str());
    cache.insert(key, leaked);
    leaked
}

/// The window icon (PNG bytes) when an overlay is active; callers keep upstream's icon on `None`.
pub fn icon_png() -> Option<&'static [u8]> {
    ICON_PNG
}

/// Append the fallback faces after every other face of every family, never first, so upstream's metrics stay.
pub fn append_fallback_fonts(defs: &mut egui::FontDefinitions) {
    for (key, bytes) in FALLBACK_FONTS {
        defs.font_data.insert((*key).into(), std::sync::Arc::new(egui::FontData::from_static(bytes)));
    }
    for (family, list) in defs.families.iter_mut() {
        let key = if *family == egui::FontFamily::Monospace { "office-fallback-mono" } else { "office-fallback-sans" };
        if FALLBACK_FONTS.iter().any(|(k, _)| *k == key) && !list.iter().any(|n| n == key) {
            list.push(key.into());
        }
    }
}

/// What the domain's extension crate (docs-office) hooks into the ribbon, set once at start-up by the apps behind `office-ext`:
/// a per-frame callback (interface language code, catalog lookup) and a painter for the icons upstream has none of.
type FrameHook = fn(&mut wordcraft_engine::Session, &str, &dyn Fn(&str) -> String);
type IconHook = fn(&egui::Painter, egui::Rect, &str, egui::Color32) -> bool;
static EXT: std::sync::OnceLock<(FrameHook, IconHook)> = std::sync::OnceLock::new();

pub fn set_ext(frame: FrameHook, icon: IconHook) {
    let _ = EXT.set((frame, icon));
}

/// Called by the ribbon every frame; a no-op without an extension.
pub fn ribbon_frame(s: &mut wordcraft_engine::Session) {
    if let Some((frame, _)) = EXT.get() {
        frame(s, &lang_code(), &|k| crate::i18n::t(k).to_string());
    }
}

/// Plugin UI (wordcraft/0147): the extension draws the side panels the plugins asked for and the plugin items of the text context
/// menu (it returns the command the user clicked, for the caller to run and close the menu). Both are no-ops without an extension.
type PluginPanel = fn(&mut wordcraft_engine::Session, &mut egui::Ui);
type PluginContext = fn(&wordcraft_engine::Session, &mut egui::Ui) -> Option<(String, serde_json::Value)>;
static PLUGIN_UI: std::sync::OnceLock<(PluginPanel, PluginContext)> = std::sync::OnceLock::new();

pub fn set_plugin_ui(panel: PluginPanel, context: PluginContext) {
    let _ = PLUGIN_UI.set((panel, context));
}

pub fn plugin_panel(s: &mut wordcraft_engine::Session, ui: &mut egui::Ui) {
    if let Some((panel, _)) = PLUGIN_UI.get() {
        panel(s, ui);
    }
}

pub fn plugin_context(s: &wordcraft_engine::Session, ui: &mut egui::Ui) -> Option<(String, serde_json::Value)> {
    PLUGIN_UI.get().and_then(|(_, context)| context(s, ui))
}

/// A print job's PDF: `(bytes, plan)` of `Session::print_pdf`.
pub type PrintJob = Result<(Vec<u8>, wordcraft_engine::print::PrintPlan), wordcraft_engine::CmdError>;
type PrintHook = fn(&mut wordcraft_engine::Session, &mut dyn FnMut(&mut wordcraft_engine::Session) -> PrintJob) -> PrintJob;
static PRINT: std::sync::OnceLock<PrintHook> = std::sync::OnceLock::new();

/// The extension sees every PDF that goes to a physical printer (XDFU watermark and audit line), like it sees an export.
pub fn set_print_hook(h: PrintHook) {
    let _ = PRINT.set(h);
}

/// `Session::print_pdf`, through the extension's print hook when there is one.
pub fn print_pdf(s: &mut wordcraft_engine::Session, params: &serde_json::Value) -> PrintJob {
    let mut run = |s: &mut wordcraft_engine::Session| s.print_pdf(params);
    match PRINT.get() {
        Some(h) => h(s, &mut run),
        None => run(s),
    }
}

/// The phone layout (wordcraft/0140): the extension decides per frame whether the window is a phone (`active`) and then draws the top row,
/// the contextual bottom toolbar and its sheets (`chrome`), which return the commands to run. Only the web app sets it.
type PhoneActive = fn(&egui::Context) -> bool;
type PhoneIcon<'a> = &'a dyn Fn(&egui::Painter, egui::Rect, &str, egui::Color32);
type PhoneChrome = fn(
    &mut wordcraft_engine::Session,
    &mut egui::Ui,
    &str,
    &[egui::Color32; 8],
    &dyn Fn(&str) -> String,
    PhoneIcon,
) -> Vec<(String, serde_json::Value)>;
/// Whether the page is for reading this frame (wordcraft/0143): no tap reaches it, it takes no keyboard focus.
type PhoneReading = fn(&egui::Context) -> bool;
static PHONE: std::sync::OnceLock<(PhoneActive, PhoneChrome, PhoneReading)> = std::sync::OnceLock::new();
static PHONE_READING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static PHONE_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static CHROME_DOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static PHONE_H: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// The view before phone mode took the Web Layout: restored when the window is a desktop window again.
static PHONE_VIEW: Mutex<Option<(wordcraft_engine::layout::ViewMode, bool)>> = Mutex::new(None);
/// The zoom and fit mode before phone mode (wordcraft/0191): the phone's Web Layout is shown at 100 %, the desktop's Text Width comes back on leaving.
static PHONE_ZOOM: Mutex<Option<(f32, String)>> = Mutex::new(None);

pub fn set_phone(active: PhoneActive, chrome: PhoneChrome, reading: PhoneReading) {
    let _ = PHONE.set((active, chrome, reading));
}

/// The desktop UI on a phone (wordcraft/0190, owner 2026-11-30: no phone layout unless the user picks it): the extension draws the status bar's
/// switch to the phone layout (`phone_switch`) and says whether the device's main pointer is a finger (`touch_first`). Only the web app sets it.
type PhoneSwitch = fn(&mut egui::Ui, &[egui::Color32; 3], &dyn Fn(&str) -> String);
static SWITCH: std::sync::OnceLock<(PhoneSwitch, fn() -> bool)> = std::sync::OnceLock::new();

pub fn set_phone_switch(switch: PhoneSwitch, touch_first: fn() -> bool) {
    let _ = SWITCH.set((switch, touch_first));
}

/// The status bar's switch to the phone layout, where the extension offers it (a finger device or a phone-narrow window).
pub fn phone_switch(ui: &mut egui::Ui) {
    if let Some((switch, _)) = SWITCH.get() {
        let t = crate::theme::Tokens::get(ui.ctx());
        switch(ui, &[t.icon, t.text_dim, t.hover], &|k| crate::i18n::t(k).to_string());
    }
}

/// A window this narrow (points) gets the compact desktop UI (wordcraft/0190): the status bar drops its lower-priority items, the Backstage
/// rail shows icons only, dialogs fit the width and scroll.
pub const NARROW: f32 = 640.0;

pub fn narrow(ctx: &egui::Context) -> bool {
    ctx.content_rect().width() < NARROW
}

/// A window this short (points; a phone in landscape, wordcraft/0195, F13) shows the ribbon as its tab row only (Word's "Show Tabs"): a tap on
/// a tab drops that tab's ribbon over the page (`ribbon_drop_down`), and the rulers give their room to the page.
pub const SHORT: f32 = 500.0;
/// Shorter still (a phone in landscape with the soft keyboard up): the title bar and the status bar step aside too, so the caret's line has room.
pub const TINY: f32 = 220.0;

pub fn short(ctx: &egui::Context) -> bool {
    ctx.content_rect().height() < SHORT
}

pub fn tiny(ctx: &egui::Context) -> bool {
    ctx.content_rect().height() < TINY
}

thread_local! {
    static RUNS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Counts `WordApp::run` calls (per thread: one app per thread, the tests run in parallel): the dropped-down ribbon closes once a command ran in it.
pub fn ran() {
    RUNS.with(|r| r.set(r.get() + 1));
}

const PEEK: &str = "office-ribbon-peek";

/// Whether a short window's ribbon is dropped down over the page; a window that is no longer short puts it away (a turn to portrait).
pub fn ribbon_peek(ctx: &egui::Context) -> bool {
    let on = ctx.data(|d| d.get_temp::<bool>(egui::Id::new(PEEK))).unwrap_or(false);
    // wordcraft/0203: a tap on the ribbon takes the page's focus and the soft keyboard goes down, which makes the window tall in the middle
    // of that tap. The drop-down stays while a finger is down or a flyout is open, or the ribbon would switch to its inline layout under the
    // finger and the flyout would never open (QA 2026-12-16 M5).
    let keep = peek_kept(short(ctx), ctx.input(|i| i.pointer.any_down()) || egui::Popup::is_any_open(ctx));
    if on && !keep {
        set_ribbon_peek(ctx, false);
    }
    on && keep
}

/// Does the drop-down stay: the window is short, or a tap or flyout is under way.
pub(crate) fn peek_kept(short: bool, busy: bool) -> bool {
    short || busy
}

pub fn set_ribbon_peek(ctx: &egui::Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(PEEK), on));
}

/// Draw the ribbon (`show`) dropped down over the page under the tab row `strip`. It closes once a command ran in it, on Esc, or on a press
/// outside it and the tab row (not on a menu it opened). Returns true when a command closed it.
pub fn ribbon_drop_down(ctx: &egui::Context, strip: egui::Rect, show: impl FnOnce(&mut egui::Ui)) -> bool {
    let (runs, popup) = (RUNS.with(std::cell::Cell::get), egui::Popup::is_any_open(ctx));
    let rect = egui::Rect::from_min_size(strip.left_bottom(), egui::vec2(strip.width(), crate::widgets::CONTENT_H + crate::widgets::LABEL_H + 10.0));
    egui::Area::new(egui::Id::new(PEEK)).order(egui::Order::Middle).fixed_pos(rect.min).constrain(false).show(ctx, |ui| {
        show(&mut ui.new_child(egui::UiBuilder::new().max_rect(rect)));
        ui.allocate_rect(rect, egui::Sense::hover());
    });
    let ran = RUNS.with(std::cell::Cell::get) != runs;
    let esc = !popup && !egui::Popup::is_any_open(ctx) && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    let presses: Vec<egui::Pos2> = ctx.input(|i| {
        i.events.iter().filter_map(|e| if let egui::Event::PointerButton { pos, pressed: true, .. } = e { Some(*pos) } else { None }).collect()
    });
    let outside =
        presses.into_iter().any(|p| !rect.contains(p) && !strip.contains(p) && ctx.layer_id_at(p).is_none_or(|l| l.order == egui::Order::Background));
    // A press outside while a field in it has focus: draw it one more frame so the field sees `lost_focus` and applies its text.
    let pending = ctx.data(|d| d.get_temp::<bool>(egui::Id::new(PEEK_CLOSING))).unwrap_or(false);
    let (close, pending) = close_step(ran, esc, outside, ctx.memory(|m| m.focused().is_some()), pending);
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(PEEK_CLOSING), pending));
    if close {
        set_ribbon_peek(ctx, false);
    } else if pending {
        ctx.request_repaint();
    }
    ran
}

const PEEK_CLOSING: &str = "office-ribbon-peek-closing";

/// One frame of the drop-down's closing rule: returns (close now, close next frame). A press outside with a field focused waits one frame.
pub(crate) fn close_step(ran: bool, esc: bool, outside: bool, focused: bool, pending: bool) -> (bool, bool) {
    if ran || esc || pending {
        (true, false)
    } else if outside {
        (!focused, focused)
    } else {
        (false, false)
    }
}

/// The phone layout shows the document for reading (wordcraft/0143): a tap does not put a caret in it and the soft keyboard stays down.
pub fn phone_reading() -> bool {
    PHONE_READING.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether the phone layout was drawn this frame (the selection mini toolbar yields to the touch action bar there).
pub fn phone_on() -> bool {
    PHONE_ON.load(std::sync::atomic::Ordering::Relaxed)
}

/// Draw the phone chrome instead of the title bar and the ribbon; false (nothing drawn) for a desktop window. Entering the phone layout
/// shows the document in Web Layout (it reflows to the width); leaving restores the view the user had.
pub fn phone_chrome(app: &mut crate::WordApp, ui: &mut egui::Ui) -> bool {
    let Some((active, chrome, reading)) = PHONE.get() else { return false };
    let on = active(ui.ctx());
    if on != PHONE_ON.swap(on, std::sync::atomic::Ordering::Relaxed) {
        use wordcraft_engine::layout::ViewMode;
        let before = (app.session.view.mode, app.session.view.read_mode);
        let was = PHONE_VIEW.lock().unwrap_or_else(|e| e.into_inner()).take();
        let go = if on {
            *PHONE_VIEW.lock().unwrap_or_else(|e| e.into_inner()) = Some(before);
            "view.webLayout"
        } else {
            match was {
                Some((_, true)) => "view.readMode",
                Some((ViewMode::Web, _)) => "view.webLayout",
                Some((ViewMode::Draft, _)) => "view.draft",
                _ => "view.printLayout",
            }
        };
        let _ = app.session.run(go, &serde_json::json!({}));
        let mut zoom = PHONE_ZOOM.lock().unwrap_or_else(|e| e.into_inner());
        if on {
            *zoom = Some((app.session.view.zoom, app.session.view.fit.clone()));
            let _ = app.session.run("view.zoom", &serde_json::json!({ "value": 100 }));
        } else {
            // A narrow window gets Text Width back when there is no fit mode to restore (the phone layout was chosen before this page load).
            let saved = zoom.take();
            if narrow(ui.ctx()) && saved.as_ref().is_none_or(|(_, fit)| fit.is_empty()) {
                let _ = app.session.run("view.zoom", &serde_json::json!({ "value": "textWidth" }));
            } else if let Some((z, fit)) = saved {
                (app.session.view.zoom, app.session.view.fit) = (z, fit);
            }
        }
        // The finger that pressed the switch lifts on the other layout (wordcraft/0191): it must not land on the page there (a caret, the focus,
        // the soft keyboard), so the page stands aside until it is up.
        app.canvas.want_focus = false;
        app.canvas.focused = false;
        CHROME_DOWN.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    // The soft keyboard opening shrinks the window (`interactive-widget=resizes-content`, the app's `adjustResize`): keep the caret's line in view
    // (PLAN 5.3), in the desktop UI too (wordcraft/0190).
    let h = ui.ctx().content_rect().height();
    if f32::from_bits(PHONE_H.swap(h.to_bits(), std::sync::atomic::Ordering::Relaxed)) > h + 2.0 {
        app.canvas.scroll_to_caret = true;
    }
    // A document that has just opened (or replaced the open one) waits for the user's tap before it takes the keyboard (wordcraft/0145); in the
    // desktop UI too on a device whose main pointer is a finger (0190), where the focus would raise the soft keyboard over half the page.
    static PHONE_DOC: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
    let fresh = PHONE_DOC.swap(app.session.document_id(), std::sync::atomic::Ordering::Relaxed) != app.session.document_id();
    if !on {
        PHONE_READING.store(false, std::sync::atomic::Ordering::Relaxed);
        let down = ui.input(|i| i.pointer.any_down() || i.pointer.any_released());
        CHROME_DOWN.store(CHROME_DOWN.load(std::sync::atomic::Ordering::Relaxed) && down, std::sync::atomic::Ordering::Relaxed);
        if fresh && SWITCH.get().is_some_and(|(_, touch_first)| touch_first()) {
            app.canvas.want_focus = false;
            app.canvas.focused = false;
        }
        return false;
    }
    let t = crate::theme::Tokens::get(ui.ctx());
    let colors = [t.ribbon, t.border, t.text, t.text_dim, t.accent, t.on_accent, t.pressed, t.menu];
    let icon = |p: &egui::Painter, r: egui::Rect, name: &str, c: egui::Color32| crate::icons::paint(p, r, name, c, t.accent);
    let title = app.title_stem();
    for (id, params) in chrome(&mut app.session, ui, &title, &colors, &|k| crate::i18n::t(k).to_string(), &icon) {
        let _ = app.run(&id, params);
    }
    // Reading: the page has no keyboard focus (a tap on a bar also claims it for the canvas, `lib.rs`) and no caret.
    let ctx = ui.ctx().clone();
    let read = reading(&ctx);
    PHONE_READING.store(read, std::sync::atomic::Ordering::Relaxed);
    if read || fresh {
        app.canvas.want_focus = false;
        app.canvas.focused = false;
        if let Some((id, _)) = app.canvas.widget_id {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
    }
    // A finger that went down on a bar is the bar's until it lifts: egui hit-tests the page widget under it (the page would put the caret at the end of the
    // document), so `canvas::mouse` stands aside while this is set.
    let page = ui.available_rect_before_wrap();
    // The Edit button floats over the page: the extension leaves its rectangle in the context.
    let extra = ctx.data(|d| d.get_temp::<Option<egui::Rect>>(egui::Id::new("docs-office-phone-extra"))).flatten();
    let (pressed_on_bar, active) = ui.input(|i| {
        let on_bar = i.events.iter().any(
            |e| matches!(e, egui::Event::PointerButton { pos, pressed: true, .. } if !page.contains(*pos) || extra.is_some_and(|r| r.contains(*pos))),
        );
        (on_bar, i.pointer.any_down() || i.pointer.any_released())
    });
    let before = CHROME_DOWN.load(std::sync::atomic::Ordering::Relaxed);
    CHROME_DOWN.store(pressed_on_bar || (before && active), std::sync::atomic::Ordering::Relaxed);
    true
}

/// A finger is down on the phone chrome (see `phone_chrome`).
pub fn chrome_down() -> bool {
    CHROME_DOWN.load(std::sync::atomic::Ordering::Relaxed)
}

/// Draw icon `name` if the extension has one; false lets upstream draw it.
pub fn paint_icon(p: &egui::Painter, r: egui::Rect, name: &str, c: egui::Color32) -> bool {
    EXT.get().is_some_and(|(_, icon)| icon(p, r, name, c))
}

/// Upstream's placeholder user name (`Session::new`).
pub const PLACEHOLDER_AUTHOR: &str = "WordCraft User";

/// office overlay (wordcraft/0137, 0200): upstream's placeholder user name is never shown or written into files (comment author,
/// `lastModifiedBy`): the system account's name replaces it until Options sets one, as Word takes the Windows user's; with no account
/// name (the web, the APK) it becomes the neutral, translated "Author". Not in tests, which keep the placeholder.
pub fn replace_placeholder_author(author: &mut String) {
    #[cfg(not(test))]
    {
        #[cfg(not(target_arch = "wasm32"))]
        let os = std::env::var("USERNAME").or_else(|_| std::env::var("USER")).ok();
        #[cfg(target_arch = "wasm32")]
        let os: Option<String> = None;
        if let Some(n) = replaced_author(author, os.as_deref()) {
            *author = n;
            NEUTRAL_AUTHOR.with_borrow_mut(|k| *k = (*author == crate::tl!("Author")).then(|| author.clone()));
        }
    }
    #[cfg(test)]
    let _ = author;
}

thread_local! {
    /// The neutral name `replace_placeholder_author` wrote, while the session still holds it (wordcraft/0205).
    static NEUTRAL_AUTHOR: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// office overlay (wordcraft/0205, QA 2026-12-16 R5): the neutral "Author" is set when the app starts, before the interface language
/// applies, so an Uzbek interface kept the English word. Called when the language changes: that name, and only while the session still
/// holds it (not a name the user typed), is translated again.
pub fn retranslate_neutral_author(author: &mut String) {
    NEUTRAL_AUTHOR.with_borrow_mut(|k| {
        if k.as_deref() == Some(author.as_str()) {
            *author = crate::tl!("Author").to_string();
            *k = Some(author.clone());
        }
    });
}

/// The name that replaces `author`, or `None` to keep it: only the placeholder is replaced.
pub(crate) fn replaced_author(author: &str, os_name: Option<&str>) -> Option<String> {
    (author == PLACEHOLDER_AUTHOR)
        .then(|| os_name.map(str::trim).filter(|n| !n.is_empty()).map_or_else(|| crate::tl!("Author").to_string(), str::to_string))
}

/// The shared `lang` setting (`settings.toml`, PLAN 5.1) as this app's language code (`en`, `ru`, `uz-latn`, `uz-cyrl`), read once.
/// `None` for `auto`, with no file, in the web build and in tests: the app keeps its own detection there. `uz-Latn-2026` has no
/// catalog in the apps yet (STATUS, deferred) and shows the `uz-latn` one.
#[cfg(not(any(target_arch = "wasm32", test)))]
pub fn shared_lang_code() -> Option<&'static str> {
    static CODE: std::sync::OnceLock<Option<&'static str>> = std::sync::OnceLock::new();
    *CODE.get_or_init(|| code_of(suite_core::settings::load().lang))
}

#[cfg(any(target_arch = "wasm32", test))]
pub fn shared_lang_code() -> Option<&'static str> {
    None
}

/// The `language` setting at start: a fixed shared `lang` always wins over the app's saved one, `auto` (`None`) keeps it. A change
/// made in the app afterwards holds for the session only; the shell is the one writer of `settings.toml`.
pub fn start_language(own: &str) -> String {
    language_at_start(own, shared_lang_code())
}

pub(crate) fn language_at_start(own: &str, shared: Option<&str>) -> String {
    shared.and_then(crate::i18n::normalize_pref).map_or_else(|| own.to_string(), str::to_string)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn code_of(choice: suite_core::lang::LangChoice) -> Option<&'static str> {
    use suite_core::lang::{Lang, LangChoice};
    match choice {
        LangChoice::Auto => None,
        LangChoice::Fixed(Lang::En) => Some("en"),
        LangChoice::Fixed(Lang::Ru) => Some("ru"),
        LangChoice::Fixed(Lang::UzLatn | Lang::UzLatn2026) => Some("uz-latn"),
        LangChoice::Fixed(Lang::UzCyrl) => Some("uz-cyrl"),
    }
}

/// The shared `theme` setting (`settings.toml`: `system`, `light` or `dark`; owner 2026-10-29). `None` in the web build and in tests:
/// the app keeps its own choice there.
#[cfg(not(any(target_arch = "wasm32", test)))]
pub fn shared_theme_code() -> Option<&'static str> {
    Some(suite_core::settings::load().theme.tag())
}

#[cfg(any(target_arch = "wasm32", test))]
pub fn shared_theme_code() -> Option<&'static str> {
    None
}

/// The interface theme at start (patches/wordcraft/0132): the shared `theme` always wins over the one saved in `ui.json`, `system`
/// included, so the shell is the one place to change it. A change made in the app afterwards holds for the session only.
pub fn start_theme(own: crate::theme::Appearance) -> crate::theme::Appearance {
    theme_at_start(own, shared_theme_code())
}

pub fn theme_at_start(own: crate::theme::Appearance, shared: Option<&str>) -> crate::theme::Appearance {
    shared.and_then(crate::theme::Appearance::from_code).unwrap_or(own)
}

/// The bytes a web host's `wordcraft:autosave` hands over (wordcraft/0146): the document with its unsaved changes, written as File › Save
/// writes it (same writer, the document's password, the same export options), so a recovery from it keeps what a Save would keep.
pub fn autosave_bytes(app: &crate::WordApp, name: &str) -> Result<Vec<u8>, String> {
    let password = app.session.password.as_ref().map(wordcraft_engine::Password::as_str);
    let options = wordcraft_engine::cmd::file::export_options(&app.session, &serde_json::json!({}));
    wordcraft_engine::io::save_bytes_with(name, &app.session.doc, password, &options)
}

#[cfg(test)]
mod author_tests {
    use super::*;

    #[test]
    fn placeholder_author_never_survives_into_a_file() {
        assert_eq!(replaced_author(PLACEHOLDER_AUTHOR, Some("ada")).as_deref(), Some("ada"));
        let neutral = replaced_author(PLACEHOLDER_AUTHOR, None).unwrap();
        assert_eq!(neutral, crate::tl!("Author"));
        assert!(!neutral.contains("WordCraft"));
        assert_eq!(replaced_author(PLACEHOLDER_AUTHOR, Some("  ")).as_deref(), Some(neutral.as_str()));
        assert_eq!(replaced_author("Ada Lovelace", None), None, "a name the user set is kept");
    }

    #[test]
    fn neutral_author_follows_the_interface_language_a_typed_name_stays() {
        crate::i18n::set_current(crate::i18n::Lang::EN);
        NEUTRAL_AUTHOR.with_borrow_mut(|k| *k = Some(crate::tl!("Author").to_string()));
        let mut a = crate::tl!("Author").to_string();
        crate::i18n::set_current(crate::i18n::Lang::from_pref("tr"));
        retranslate_neutral_author(&mut a);
        assert_eq!(a, crate::tl!("Author"));
        let mut typed = "Ada".to_string();
        retranslate_neutral_author(&mut typed);
        assert_eq!(typed, "Ada");
        crate::i18n::set_current(crate::i18n::Lang::EN);
        retranslate_neutral_author(&mut a);
        assert_eq!(a, "Author", "and back when the language changes again");
    }
}
