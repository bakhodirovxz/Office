//! The browser end (wasm32 only): the `wordcraft:coedit*` messages of the docserver wrapper in and out, and the remote carets
//! painted at the end of each pass. The listener checks the sender as the host bridge does (`wordcraft-web` `host.rs`): only the
//! parent window, only on its origin (the page's own unless `?parent_origin=` names another).
use std::cell::RefCell;
use std::sync::Arc;

use egui::{Color32, FontId, Stroke, vec2};
use js_sys::{Array, Object, Reflect, Uint8Array};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use wordcraft_ui_egui::{HostFlags, WordApp};

use crate::app::{Bridge, Caret, Incoming, OpenReq, Outgoing};

thread_local! {
    static INBOX: RefCell<Vec<Incoming>> = const { RefCell::new(Vec::new()) };
    static BRIDGE: RefCell<Option<Bridge>> = const { RefCell::new(None) };
    /// What the end of the pass paints: the remote carets and the document view they are clipped to.
    static PAINT: RefCell<(Vec<Caret>, Option<egui::Rect>)> = const { RefCell::new((Vec::new(), None)) };
    static PARENT: RefCell<Option<(web_sys::Window, String)>> = const { RefCell::new(None) };
    /// The test seam `window.__coeditProbe()`: asked for (filled by the next frame) and the last answer.
    static PROBE: RefCell<(bool, String)> = const { RefCell::new((false, String::new())) };
    /// Frames that answered the probe (a caller waits for a number above the one it saw: a fresh answer, review M8).
    static FRAMES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// `window.__coeditRun(id, params)`: commands to run in the next frame as the UI runs them, and the last result.
    static RUNS: RefCell<(Vec<(String, String)>, serde_json::Value)> = const { RefCell::new((Vec::new(), serde_json::Value::Null)) };
}

/// `window.__coeditProbe()` (the specs of `ci/web-smoke/coedit-docs.spec.ts`): the room state the last frame saw, as JSON (`{}` before
/// the first answer, `n` = the frame that made it); each call asks the next frame for a fresh one. Only when the page's own storage
/// says `wordcraft.coeditTest = 1` (a test sets it before the page loads), like the host bridge's `wordcraft.testPanic` seam.
fn expose_probe(ctx: &egui::Context) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let on = window
        .local_storage()
        .ok()
        .flatten()
        .and_then(|s| s.get_item("wordcraft.coeditTest").ok().flatten());
    if on.as_deref() != Some("1") {
        return;
    }
    let c = ctx.clone();
    let f = Closure::<dyn Fn() -> JsValue>::new(move || {
        let last = PROBE.with(|p| {
            let mut p = p.borrow_mut();
            p.0 = true;
            p.1.clone()
        });
        c.request_repaint();
        JsValue::from_str(if last.is_empty() { "{}" } else { &last })
    });
    if Reflect::set(&window, &JsValue::from_str("__coeditProbe"), f.as_ref()).is_ok() {
        f.forget();
    }
    // a command with parameters, as a ribbon button with its dialog filled in runs it (the specs' tables and comments); the host
    // bridge's `wordcraft:run` takes no parameters
    let ctx = ctx.clone();
    let run = Closure::<dyn Fn(String, String)>::new(move |id: String, params: String| {
        RUNS.with(|r| r.borrow_mut().0.push((id, params)));
        ctx.request_repaint();
    });
    if Reflect::set(&window, &JsValue::from_str("__coeditRun"), run.as_ref()).is_ok() {
        run.forget();
    }
}

fn probe(app: &mut WordApp, b: &Bridge) -> String {
    let doc = &app.session.doc;
    // FNV-1a over the model's JSON (no hash maps in it: the same model gives the same bytes on every replica)
    let hash = serde_json::to_vec(doc)
        .unwrap_or_default()
        .iter()
        .fold(0xcbf2_9ce4_8422_2325u64, |h, c| {
            (h ^ u64::from(*c)).wrapping_mul(0x100_0000_01b3)
        });
    let text = doc.plain_text(wordcraft_doc::StoryRef::Body);
    let comments = doc.comments.len();
    // WP8 specs: who wrote which comment and revision, when (the server's stamps), and where the comment is anchored
    let body = wordcraft_doc::StoryRef::Body;
    let comment_list: Vec<serde_json::Value> = doc
        .comments
        .iter()
        .map(|(id, c)| {
            let anchored = doc.para_paths(body).iter().any(|p| {
                doc.para(body, p).is_some_and(|p| {
                    p.object_offsets().into_iter().any(|o| {
                        matches!(p.object_at(o), Some(wordcraft_doc::InlineObject::CommentStart { id: x }) if x == id)
                    })
                })
            });
            serde_json::json!({"id": id, "author": c.author, "date": c.date, "parent": c.parent, "resolved": c.resolved,
                "text": doc.plain_text(wordcraft_doc::StoryRef::Part(c.part)), "anchored": anchored})
        })
        .collect();
    // paragraphs with a run that is a tracked insertion or deletion
    let tracked = doc
        .para_paths(body)
        .iter()
        .filter(|p| {
            doc.para(body, p).is_some_and(|p| {
                p.run_ranges()
                    .any(|(r, c)| !r.is_empty() && (c.ins.is_some() || c.del.is_some()))
            })
        })
        .count();
    let revisions: Vec<serde_json::Value> = doc
        .revisions
        .ids()
        .map(|(id, r)| serde_json::json!({"id": id, "kind": format!("{:?}", r.kind), "author": r.author, "date": r.date}))
        .collect();
    let tables = doc
        .body
        .iter()
        .filter(|b| matches!(***b, wordcraft_doc::Block::Table(_)))
        .count();
    let focus = serde_json::json!(app.session.sel.focus);
    let l = b.link.as_ref();
    let r = docs_coedit::room::room(&mut app.session);
    serde_json::json!({
        "room": r.is_some(),
        "seq": r.as_ref().map(|r| r.client.seq),
        "pending": r.as_ref().map(|r| r.client.pending_groups()),
        "stats": r.as_ref().map(|r| serde_json::json!({"acks": r.client.stats.acks, "remote": r.client.stats.remote_groups, "rebases": r.client.stats.rebases,
            "rejects": r.client.stats.rejects, "refused": r.client.stats.refused, "dropped": r.client.dropped.len(), "notices": r.client.notices.len(),
            "failed": r.client.failed.len(), "badGroups": r.client.stats.bad_groups, "coarse": r.coarse, "misses": r.capture_misses})),
        "online": l.is_some_and(|l| l.online),
        "slot": l.map(|l| l.slot),
        "carets": b.carets.iter().map(|c| serde_json::json!({"name": c.name, "line": c.line.map(|(a, z)| [a.x, a.y, z.x, z.y]), "rects": c.rects.len()})).collect::<Vec<_>>(),
        // where this editor holds each other member's caret, and its own focus (a spec compares them, review M4)
        "peers": l.map(|l| l.peers.iter().map(|(k, p)| (k.to_string(), serde_json::json!(p.f))).collect::<serde_json::Map<_, _>>()),
        "focus": focus,
        "sentGroups": l.map(|l| l.sent_groups),
        "caretState": l.map(|l| l.caret_state()),
        "n": FRAMES.with(|f| f.get()),
        "text": text,
        "comments": comments,
        "commentList": comment_list,
        "tracked": tracked,
        "revisions": revisions,
        "tables": tables,
        "lastRun": RUNS.with(|r| r.borrow().1.clone()),
        "hash": format!("{hash:016x}"),
    })
    .to_string()
}

fn get(data: &JsValue, key: &str) -> JsValue {
    Reflect::get(data, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
}
fn string(data: &JsValue, key: &str) -> String {
    get(data, key).as_string().unwrap_or_default()
}
fn num(data: &JsValue, key: &str) -> u64 {
    get(data, key)
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0.0)
        .unwrap_or(0.0) as u64
}
/// A flag that is `default` unless the wrapper sent a boolean.
fn flag(data: &JsValue, key: &str, default: bool) -> bool {
    get(data, key).as_bool().unwrap_or(default)
}
fn bytes(v: &JsValue) -> Option<Vec<u8>> {
    if let Some(a) = v.dyn_ref::<Uint8Array>() {
        Some(a.to_vec())
    } else if v.is_instance_of::<js_sys::ArrayBuffer>() {
        Some(Uint8Array::new(v).to_vec())
    } else {
        None
    }
}

fn read(data: &JsValue) -> Option<Incoming> {
    Some(match string(data, "type").as_str() {
        "wordcraft:coeditOpen" => Incoming::Open(OpenReq {
            name: string(data, "name"),
            bytes: bytes(&get(data, "bytes"))?,
            model: string(data, "kind") == "model",
            seq: num(data, "seq"),
            slot: num(data, "client"),
            edit: flag(data, "edit", false),
            level: string(data, "level"),
            flags: HostFlags {
                read_only: flag(data, "readOnly", true),
                can_download: flag(data, "canDownload", true),
                can_print: flag(data, "canPrint", true),
            },
        }),
        "wordcraft:coedit" => {
            let list = get(data, "msgs");
            if !Array::is_array(&list) {
                return None;
            }
            Incoming::Server(
                Array::from(&list)
                    .iter()
                    .filter_map(|m| m.as_string())
                    .collect(),
            )
        }
        "wordcraft:coeditPeers" => {
            let list = get(data, "peers");
            if !Array::is_array(&list) {
                return None;
            }
            Incoming::Peers(
                Array::from(&list)
                    .iter()
                    .map(|p| (num(&p, "client"), string(&p, "name")))
                    .collect(),
            )
        }
        "wordcraft:coeditNet" => Incoming::Net(flag(data, "online", false)),
        _ => return None,
    })
}

fn listen(ctx: &egui::Context) -> Option<()> {
    let window = web_sys::window()?;
    let parent = window.parent().ok().flatten()?;
    let query = window.location().search().unwrap_or_default();
    let named = web_sys::UrlSearchParams::new_with_str(&query)
        .ok()
        .and_then(|q| q.get("parent_origin"))
        .filter(|o| !o.is_empty());
    let origin = match named {
        Some(o) => o,
        None => window.location().origin().ok()?,
    };
    PARENT.with(|p| *p.borrow_mut() = Some((parent.clone(), origin.clone())));
    let ctx = ctx.clone();
    let on = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |e: web_sys::MessageEvent| {
        if e.origin() != origin || !e.source().is_some_and(|s| Object::is(&s, &parent)) {
            return;
        }
        if let Some(m) = read(&e.data()) {
            INBOX.with(|i| i.borrow_mut().push(m));
            ctx.request_repaint();
        }
    });
    window
        .add_event_listener_with_callback("message", on.as_ref().unchecked_ref())
        .ok()?;
    // the listener lives as long as the page
    on.forget();
    Some(())
}

fn post(m: &Outgoing) {
    let fields: Vec<(&str, JsValue)> = match m {
        Outgoing::Send(msgs) => {
            vec![
                ("type", "wordcraft:coeditSend".into()),
                (
                    "msgs",
                    msgs.iter()
                        .map(|s| JsValue::from_str(s))
                        .collect::<Array>()
                        .into(),
                ),
            ]
        }
        Outgoing::State { seq, pending } => {
            vec![
                ("type", "wordcraft:coeditState".into()),
                ("seq", (*seq as f64).into()),
                ("pending", (*pending as f64).into()),
            ]
        }
        Outgoing::Event(kind, text) => vec![
            ("type", "wordcraft:coeditEvent".into()),
            ("kind", (*kind).into()),
            ("text", text.as_str().into()),
        ],
        Outgoing::Failed(e) => vec![
            ("type", "wordcraft:failed".into()),
            ("error", e.as_str().into()),
        ],
    };
    let o = Object::new();
    for (k, v) in fields {
        let _ = Reflect::set(&o, &JsValue::from_str(k), &v);
    }
    PARENT.with(|p| {
        if let Some((w, origin)) = &*p.borrow() {
            let _ = w.post_message(&o, origin);
        }
    });
}

/// The end of a pass: the other members' carets over the document (after every panel drew, so the page does not cover them).
fn paint(ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    PAINT.with(|p| {
        let p = p.borrow();
        let Some(clip) = p.1 else { return };
        let painter = ctx
            .layer_painter(egui::LayerId::background())
            .with_clip_rect(clip);
        for c in &p.0 {
            let col = Color32::from_rgb(c.color[0], c.color[1], c.color[2]);
            for r in &c.rects {
                painter.rect_filled(*r, 0.0, col.gamma_multiply(0.22));
            }
            let Some((top, bottom)) = c.line else {
                continue;
            };
            painter.line_segment([top, bottom], Stroke::new(2.0, col));
            if c.name.is_empty() {
                continue;
            }
            let g =
                painter.layout_no_wrap(c.name.clone(), FontId::proportional(11.0), Color32::WHITE);
            let size = g.size() + vec2(6.0, 2.0);
            let tag = egui::Rect::from_min_size(egui::pos2(top.x - 1.0, top.y - size.y), size);
            painter.rect_filled(tag, 2.0, col);
            painter.galley(tag.min + vec2(3.0, 1.0), g, Color32::WHITE);
        }
    });
}

/// Each frame of the co-edit build, after the host bridge (`wordcraft-web` `web.rs` `sync`, patch wordcraft/0175).
pub fn frame(ctx: &egui::Context, app: &mut WordApp, _warming: bool) {
    let first = BRIDGE.with(|b| b.borrow().is_none());
    if first {
        if listen(ctx).is_none() {
            log::error!("co-editing: no parent page to talk to");
        }
        ctx.on_end_pass("docs-coedit carets", Arc::new(paint));
        expose_probe(ctx);
        BRIDGE.with(|b| *b.borrow_mut() = Some(Bridge::default()));
    }
    let inbox = INBOX.with(|i| std::mem::take(&mut *i.borrow_mut()));
    let had = !inbox.is_empty();
    let mut out = Vec::new();
    let wake = BRIDGE.with(|b| {
        let mut b = b.borrow_mut();
        let b = b.as_mut()?;
        for m in inbox {
            b.incoming(app, m, &mut out);
        }
        for (id, params) in RUNS.with(|r| std::mem::take(&mut r.borrow_mut().0)) {
            let p = serde_json::from_str(&params).unwrap_or(serde_json::json!({}));
            let r = app.run(&id, p);
            let last = serde_json::json!({"id": id, "ok": r.is_ok(), "error": r.err()});
            RUNS.with(|x| {
                let mut x = x.borrow_mut();
                // a run counter: a caller tells this run's answer from an earlier one of the same id (review M8)
                let n =
                    x.1.get("n")
                        .and_then(serde_json::Value::as_u64)
                        .unwrap_or(0)
                        + 1;
                x.1 = last;
                x.1["n"] = n.into();
            });
        }
        let wake = b.frame(app, js_sys::Date::now(), &mut out);
        if PROBE.with(|p| p.borrow().0) {
            FRAMES.with(|f| f.set(f.get() + 1));
            let answer = probe(app, b);
            PROBE.with(|p| *p.borrow_mut() = (false, answer));
        }
        let clip = app.canvas.canvas_rect;
        let changed = PAINT.with(|p| {
            let mut p = p.borrow_mut();
            let new = (b.carets.clone(), clip);
            let changed = p.0 != new.0 || p.1 != new.1;
            *p = new;
            changed
        });
        if changed {
            ctx.request_repaint();
        }
        // entries held during a composition: look again shortly (the commit itself also repaints)
        let held = b
            .link
            .as_ref()
            .is_some_and(|l| !l.queue.is_empty())
            .then_some(50.0);
        [wake, held].into_iter().flatten().reduce(f64::min)
    });
    for m in &out {
        post(m);
    }
    if had || !out.is_empty() {
        // an open is drained by the next frame; an answer may unblock more to send
        ctx.request_repaint();
    }
    if let Some(ms) = wake {
        ctx.request_repaint_after(std::time::Duration::from_millis(ms as u64 + 1));
    }
}
