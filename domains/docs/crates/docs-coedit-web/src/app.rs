//! The bridge on the editor (`WordApp`): opening a room's document through the host-open path, installing the room once it is
//! shown, refusing Open and New in a room, the per-frame pump and what the remote carets look like on screen. No browser API here
//! (`web.rs` moves the messages); `docs/phase9/wp6-wp7.md` section 1.
use std::cell::Cell;
use std::collections::BTreeMap;

use docs_coedit::policy::Level;
use docs_coedit::room::{self, Room};
use egui::{Pos2, Rect};
use wordcraft_doc::Document;
use wordcraft_ui_egui::{HostFlags, HostOpen, WordApp};

use crate::link::Link;

/// Commands that would replace the room's document: refused while a room is installed (wp2-wp3.md section 5). The mailings ones replace
/// it in some forms only (`discards_document` in ui-egui: labels always, envelopes without `add`, finish without a path); the blocked hook
/// sees no parameters, so they are refused whole in a room (review M7). Any other replacement ends the room (`Bridge::frame`).
pub const BLOCKED: [&str; 12] = [
    "file.new",
    "file.open",
    "file.newFromTemplate",
    "file.recover",
    "file.close",
    "file.versions",
    "backstage.new",
    "backstage.open",
    "backstage.recover",
    "mailings.labels",
    "mailings.envelopes",
    "mailings.finish",
];

thread_local! {
    /// A room is installed (read by the `Services::blocked` wrapper).
    static ROOM_ON: Cell<bool> = const { Cell::new(false) };
    /// The Restrict Editing mode this editor put on its model for a comment or review session (read by the save filter).
    static OURS: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// A comment or review session (docs/phase9/wp8.md limit 1) is editable with the commands its level may send, through the engine's
/// own Restrict Editing modes: `comments` (only the comment commands run), or `trackedChanges` (every change tracked; accept, reject
/// and the Track Changes switch refused). The mode is put on this editor's model only, while the room's document has no protection
/// of its own: the room keeps it and the tracking out of the steps (`Room::level`) and takes back whatever the level may not send.
pub(crate) fn restrict(doc: &mut Document, level: Level) {
    let mode = if level == Level::Review {
        "trackedChanges"
    } else {
        "comments"
    };
    if doc.settings.protection.is_none() {
        doc.settings.protection = Some(mode.into());
        OURS.with(|o| o.set(Some(mode)));
    }
    if level == Level::Review {
        doc.settings.track_changes = true;
    }
}

/// Saves and exports of a restricted session (a download) carry the room's document, not this editor's mode.
/// shortcut: a room document protected in this very mode by its own file loses it in such a download; and a reviewer's download
/// keeps Track Changes on. Upgrade when the room exposes its shared settings to the bridge.
fn without_restriction(d: &Document) -> Option<Document> {
    let m = OURS.with(Cell::get)?;
    (d.settings.protection.as_deref() == Some(m)).then(|| {
        let mut d = d.clone();
        d.settings.protection = None;
        d
    })
}

/// `wordcraft:coeditOpen`: the room's document and how this session is in it.
pub struct OpenReq {
    pub name: String,
    pub bytes: Vec<u8>,
    /// a model snapshot (`x-coedit-snapshot: model`), else the room's file at seq 0
    pub model: bool,
    pub seq: u64,
    pub slot: u64,
    pub edit: bool,
    /// `welcome.level`: `edit`, `review`, `comment` or `view`
    pub level: String,
    pub flags: HostFlags,
}

pub enum Incoming {
    Open(OpenReq),
    /// Server message text, in arrival order.
    Server(Vec<String>),
    /// Names of the members by slot (for the caret tags).
    Peers(Vec<(u64, String)>),
    Net(bool),
}

#[derive(Debug, PartialEq)]
pub enum Outgoing {
    Send(Vec<String>),
    State { seq: u64, pending: usize },
    Event(&'static str, String),
    Failed(String),
}

/// A remote caret as drawn this frame (screen points).
#[derive(Debug, Clone, PartialEq)]
pub struct Caret {
    pub color: [u8; 3],
    pub name: String,
    pub line: Option<(Pos2, Pos2)>,
    pub rects: Vec<Rect>,
}

struct Opening {
    before: u64,
    base: Document,
    seq: u64,
    slot: u64,
    edit: bool,
    level: Level,
}

#[derive(Default)]
pub struct Bridge {
    pub link: Option<Link>,
    opening: Option<Opening>,
    /// The document id the room was installed on.
    doc: u64,
    /// Server messages that came before the room was installed (the first `welcome` follows the open at once).
    backlog: Vec<String>,
    names: BTreeMap<u64, String>,
    reported: Option<(u64, usize)>,
    blocked: bool,
    /// A comment or review session's level (its model carries the matching Restrict Editing mode, [`restrict`]).
    restricted: Option<Level>,
    pub carets: Vec<Caret>,
}

impl Bridge {
    pub fn incoming(&mut self, app: &mut WordApp, m: Incoming, out: &mut Vec<Outgoing>) {
        match m {
            Incoming::Open(o) => self.open(app, o, out),
            Incoming::Server(msgs) => match &mut self.link {
                Some(l) => l.queue.extend(msgs),
                None => self.backlog.extend(msgs),
            },
            Incoming::Peers(p) => {
                if let Some(l) = &mut self.link {
                    l.keep_peers(&p.iter().map(|x| x.0).collect::<Vec<_>>());
                }
                self.names = p.into_iter().collect();
            }
            Incoming::Net(on) => {
                if !on && let Some(l) = &mut self.link {
                    l.offline();
                }
            }
        }
    }

    fn leave(&mut self, app: &mut WordApp, out: &mut Vec<Outgoing>) {
        if let Some(r) = room::room(&mut app.session) {
            // edits this user could not send any more: shown so they can be copied (O6)
            let t = r.client.pending_text();
            if !t.is_empty() {
                out.push(Outgoing::Event("dropped", t));
            }
        }
        room::uninstall(&mut app.session);
        self.link = None;
        self.carets.clear();
        self.reported = None;
        self.restricted = None;
        ROOM_ON.with(|r| r.set(false));
        OURS.with(|o| o.set(None));
    }

    fn open(&mut self, app: &mut WordApp, o: OpenReq, out: &mut Vec<Outgoing>) {
        self.leave(app, out);
        self.backlog.clear();
        // the room's base as every replica reads it (steps.md 4), never the editor's own open result
        let base = if o.model {
            docs_coedit::from_snapshot(&o.bytes)
        } else {
            docs_coedit::base_from_bytes(&o.name, &o.bytes)
        };
        let base = match base {
            Ok(d) => d,
            Err(e) => return out.push(Outgoing::Failed(e)),
        };
        // the host-open path gives the name, the read-only and download flags and the `opened` answer; a model snapshot goes
        // through it as a .docx of that base (only to be shown: the session's model is set to the base itself below)
        let file = if o.model {
            wordcraft_engine::io::save_bytes(&o.name, &base)
        } else {
            Ok(o.bytes)
        };
        let file = match file {
            Ok(b) => b,
            Err(e) => return out.push(Outgoing::Failed(e)),
        };
        let Some(opens) = app.services.host_opens.clone() else {
            return out.push(Outgoing::Failed("no host bridge".into()));
        };
        // the open replaces a document a resync left: no "save changes?" question about it
        app.session.dirty = false;
        self.opening = Some(Opening {
            before: app.session.document_id(),
            base,
            seq: o.seq,
            slot: o.slot,
            edit: o.edit,
            level: match o.level.as_str() {
                "comment" => Level::Comment,
                "review" => Level::Review,
                _ => Level::Edit,
            },
        });
        opens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(HostOpen {
                name: o.name,
                bytes: Ok(file),
                dirty: false,
                flags: o.flags,
            });
    }

    fn install(&mut self, app: &mut WordApp) {
        let Some(o) = self.opening.take() else { return };
        if !docs_coedit::capture::doc_eq(&app.session.doc, &o.base) {
            app.session.doc = o.base;
            app.session.touch();
            app.session.clamp_selection();
        }
        // just opened: `touch` above is this editor taking the room's base, not an edit (the host would hear "changed")
        app.session.dirty = false;
        let base = app.session.doc.clone();
        // a plugin invocation locks the model's input with a temporary protection: it is not part of the shared document
        room::set_local_view(Some(docs_plugins::bridge::without_lock));
        let mut r = Room::new(&base, o.seq, o.slot as u32);
        if o.edit && o.level < Level::Edit {
            r.level = o.level;
            self.restricted = Some(o.level);
            restrict(&mut app.session.doc, o.level);
            wordcraft_engine::io::set_save_filter(Some(without_restriction));
        }
        room::install(&mut app.session, r);
        let mut l = Link::new(o.slot, o.edit);
        l.queue = std::mem::take(&mut self.backlog);
        self.link = Some(l);
        self.doc = app.session.document_id();
        ROOM_ON.with(|r| r.set(true));
        if !self.blocked {
            self.blocked = true;
            let prev = app.services.blocked.take();
            app.services.blocked = Some(Box::new(move |id: &str| {
                (ROOM_ON.with(Cell::get) && BLOCKED.contains(&id))
                    // Stop Protection would lift a restricted session's mode
                    || (OURS.with(Cell::get).is_some() && id == "review.restrict")
                    || prev.as_ref().is_some_and(|p| p(id))
            }));
        }
    }

    /// Once per frame, after the host bridge's: install a room whose document is shown now, apply what came, collect what to
    /// send and show. Returns when to run again by itself (ms), if anything is waiting.
    pub fn frame(&mut self, app: &mut WordApp, now: f64, out: &mut Vec<Outgoing>) -> Option<f64> {
        if self
            .opening
            .as_ref()
            .is_some_and(|o| app.session.document_id() != o.before)
        {
            self.install(app);
        }
        let l = self.link.as_mut()?;
        if app.session.document_id() != self.doc {
            // a command that is not refused replaced the document: this editor is out of the room (the wrapper reloads it)
            self.leave(app, out);
            out.push(Outgoing::Event("resync", "replaced".into()));
            return None;
        }
        // an open input method composition: remote groups wait until it is committed (PLAN 11, R9)
        let composing = !app.canvas.ime_preedit.is_empty();
        l.plugin = docs_plugins::bridge::locked();
        l.pump(&mut app.session, composing, now);
        // a remote group or a reload put the model to the room's document: the session's mode goes back on
        if let Some(level) = self.restricted {
            restrict(&mut app.session.doc, level);
        }
        if !l.out.is_empty() {
            out.push(Outgoing::Send(std::mem::take(&mut l.out)));
        }
        let resync = l.events.iter().any(|e| e.0 == "resync");
        out.extend(
            std::mem::take(&mut l.events)
                .into_iter()
                .map(|(k, t)| Outgoing::Event(k, t)),
        );
        let wake = l.wake_in(now);
        if let Some((seq, pending)) = Link::state(&mut app.session)
            && self.reported != Some((seq, pending))
        {
            self.reported = Some((seq, pending));
            out.push(Outgoing::State { seq, pending });
        }
        self.carets = carets(app, self.link.as_ref()?, &self.names);
        if resync {
            // the wrapper reloads the room's document (a new `coeditOpen`); until then nothing more is sent
            if let Some(l) = &mut self.link {
                l.offline();
            }
        }
        wake
    }
}

/// The other members' carets and selections on screen (untrusted positions are clamped to the document first).
fn carets(app: &mut WordApp, l: &Link, names: &BTreeMap<u64, String>) -> Vec<Caret> {
    if app.canvas.canvas_rect.is_none() {
        return Vec::new();
    }
    let mut v = Vec::new();
    for (client, p) in &l.peers {
        if *client == l.slot {
            continue;
        }
        let (Some(a), Some(f)) = (&p.a, &p.f) else {
            continue;
        };
        let (a, f) = (app.session.doc.clamp(a), app.session.doc.clamp(f));
        let layout = app.session.layout();
        let hint = app.session.page_hint;
        let line = layout.caret_on(&f, hint);
        let rects = if a == f {
            Vec::new()
        } else {
            layout.selection_rects(&app.session.doc, &a, &f, hint)
        };
        drop(layout);
        let screen = |app: &mut WordApp, page: usize, x: f32, y: f32| {
            wordcraft_ui_egui::canvas::page_to_screen(app, page, x, y)
        };
        let line = line.and_then(|c| {
            Some((
                screen(app, c.page, c.x, c.top)?,
                screen(app, c.page, c.x, c.top + c.height)?,
            ))
        });
        let rects = rects
            .into_iter()
            .filter_map(|(page, r)| {
                Some(Rect::from_two_pos(
                    screen(app, page, r.x, r.y)?,
                    screen(app, page, r.x + r.w, r.y + r.h)?,
                ))
            })
            .collect();
        let name = names.get(client).cloned().unwrap_or_default();
        v.push(Caret {
            color: crate::proto::color(*client),
            name,
            line,
            rects,
        });
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The room's base differs from the editor's own open result: it is installed, and the document is still unchanged for the host.
    #[test]
    fn a_room_installed_on_open_leaves_the_document_unchanged() {
        let shown = wordcraft_engine::Session::new(Document::from_text("as opened"));
        let mut app = WordApp::new(shown, Default::default());
        let mut b = Bridge {
            opening: Some(Opening {
                before: 0,
                base: Document::from_text("the room's base"),
                seq: 0,
                slot: 1,
                edit: false,
                level: Level::Edit,
            }),
            ..Default::default()
        };
        b.install(&mut app);
        let text = app.session.doc.plain_text(wordcraft_doc::StoryRef::Body);
        assert_eq!(text.trim_end(), "the room's base");
        assert!(!app.session.dirty);
    }
}
