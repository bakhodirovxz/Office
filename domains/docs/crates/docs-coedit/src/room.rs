//! The engine seam (patch wordcraft/0170, `Session::coedit`): a [`Room`] installed in a `Session` is told about every change a
//! command makes (it captures the steps and queues them), answers Undo and Redo with selective undo of the user's own
//! groups, and the bridge feeds it the server's entries through [`receive`]. Outside a room the session is untouched.
use wordcraft_doc::{Document, Pos};
use wordcraft_engine::{Coedit, Session};

use crate::capture::capture_checked;
use crate::client::{Client, Entry, Event, Submit};
use crate::policy::{self, Level};

/// A view of the session's model without a purely local state (the plugin bridge's temporary input lock, WP9): `Some` when the model
/// carries one. The room captures and keeps `last` from the view, so the lock never becomes a step; set once by the host.
pub type LocalView = fn(&Document) -> Option<Document>;
static LOCAL_VIEW: std::sync::RwLock<Option<LocalView>> = std::sync::RwLock::new(None);

pub fn set_local_view(f: Option<LocalView>) {
    *LOCAL_VIEW.write().unwrap_or_else(|e| e.into_inner()) = f;
}

pub struct Room {
    pub client: Client,
    /// The editor's model as this room last saw it (shares blocks with the session's, so a capture walks pointers).
    last: Document,
    /// Events the editor has not shown yet ([`take_events`]).
    pub events: Vec<Event>,
    /// Captures that even the coarse form did not reproduce (a bug: counted, and the editor's model is put to what every
    /// replica will hold).
    pub capture_misses: u64,
    /// Blocks sent whole because no finer form reproduced them.
    pub coarse: u64,
    /// The session's level (`welcome.level`, docs/phase9/wp8.md 2.1). Below edit (a comment or review session) the editor's model
    /// carries a Restrict Editing mode and tracking of its own (set by the host), kept out of the steps; a group the level may not
    /// send is taken back here before it is queued (the server would refuse it and end the socket); Undo and Redo are off (their
    /// inverse is a delete, which no level below edit may send).
    pub level: Level,
}

impl Room {
    /// A room whose state at `seq` is `doc` (the editor's model must equal it when the room is installed).
    pub fn new(doc: &Document, seq: u64, ns: u32) -> Room {
        Room { client: Client::new(doc.clone(), seq, ns), last: doc.clone(), events: Vec::new(), capture_misses: 0, coarse: 0, level: Level::Edit }
    }
}

impl Coedit for Room {
    fn changed(&mut self, doc: &mut Document, new_unit: bool) {
        let mut view = (*LOCAL_VIEW.read().unwrap_or_else(|e| e.into_inner())).and_then(|f| f(doc));
        if self.level < Level::Edit {
            // a restricted session's Restrict Editing mode and tracking are this editor's, never the room's
            let mut d = view.unwrap_or_else(|| doc.clone());
            d.settings.protection = self.last.settings.protection.clone();
            d.settings.track_changes = self.last.settings.track_changes;
            view = Some(d);
        }
        // a model that is put to `d` keeps its local lock and tracking
        let put = |doc: &mut Document, mut d: Document| {
            if view.is_some() {
                d.settings.protection = doc.settings.protection.clone();
                d.settings.track_changes = doc.settings.track_changes;
            }
            *doc = d;
        };
        let (cap, exact) = capture_checked(&self.last, view.as_ref().unwrap_or(doc));
        if cap.steps.is_empty() {
            return;
        }
        if crate::step::decode(&crate::step::encode(&cap.steps)).is_err() {
            // no replica could read it (a value JSON cannot carry, such as a NaN size from a damaged file): the change is
            // taken back here and its text shown, rather than kept by this editor alone
            let text: String = cap.steps.iter().map(crate::step::Step::told).collect();
            self.events.push(Event::Dropped(text));
            put(doc, self.last.clone());
            return;
        }
        if !policy::permits(self.level, self.client.ns, &cap.steps) {
            // what the level may not send (a reviewer deleting its own tracked text, a comment session's typing past the editor's
            // mode): taken back here, rather than sent and refused, which ends the socket (wp8.md limits 1 and 2)
            let text: String = cap.steps.iter().map(crate::step::Step::told).collect();
            self.events.push(Event::Restricted(text));
            put(doc, self.last.clone());
            return;
        }
        if !exact {
            // Every replica will hold `last` + this group, applied as they apply it: so must this editor.
            self.capture_misses += 1;
            let mut d = self.last.clone();
            crate::apply::apply_group(&mut d, &cap.steps);
            put(doc, d);
        }
        self.coarse += cap.coarse as u64;
        self.client.local(cap.steps, new_unit);
        self.last = view.unwrap_or_else(|| doc.clone());
    }

    fn undo(&mut self, doc: &mut Document, redo: bool) -> bool {
        self.changed(doc, true);
        if self.level < Level::Edit {
            return false;
        }
        let ok = self.client.undo(doc, redo, &mut self.events);
        if ok {
            self.last = doc.clone();
        }
        ok
    }

    fn can_undo(&self, redo: bool) -> bool {
        self.level == Level::Edit && self.client.can_undo(redo)
    }

    fn id_space(&self) -> u32 {
        self.client.ns
    }

    fn as_any(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

/// Put `room` into the session (the session's model must be the room's state). The snapshot undo history is dropped (in a
/// room Undo is selective); while the room is in, commands allocate ids in its namespace (wordcraft/0171).
pub fn install(s: &mut Session, room: Room) {
    s.reset_history();
    s.coedit = Some(Box::new(room));
}

/// Leave the room: the session is single-user again (its undo history starts empty).
pub fn uninstall(s: &mut Session) -> Option<Room> {
    let c = s.coedit.take()?;
    s.reset_history();
    let any: Box<dyn std::any::Any> = c;
    any.downcast::<Room>().ok().map(|b| *b)
}

/// The installed room.
pub fn room(s: &mut Session) -> Option<&mut Room> {
    s.coedit.as_mut().and_then(|c| c.as_any().downcast_mut::<Room>())
}

fn with_room<T>(s: &mut Session, f: impl FnOnce(&mut Room, &mut Session) -> T) -> Option<T> {
    let mut c = s.coedit.take()?;
    let out = c.as_any().downcast_mut::<Room>().map(|r| f(r, s));
    s.coedit = Some(c);
    out
}

/// Entries from the server (acks and remote groups, in seq order): the model is updated, the selection mapped, and the
/// events to show returned (dropped text, notices, a resync request).
pub fn receive(s: &mut Session, entries: &[Entry]) -> Vec<Event> {
    receive_mapping(s, entries, &mut [])
}

/// [`receive`], also mapping `extra` positions through the remote steps (other users' carets, PLAN 7).
pub fn receive_mapping(s: &mut Session, entries: &[Entry], extra: &mut [Pos]) -> Vec<Event> {
    with_room(s, |r, s| {
        r.changed(&mut s.doc, true);
        let mut sel: Vec<Pos> = [s.sel.anchor.clone(), s.sel.focus.clone()].into_iter().chain(extra.iter().cloned()).collect();
        let ev = r.client.on_entries_mapping(entries, &mut s.doc, &mut sel);
        r.last = s.doc.clone();
        let mut sel = sel.into_iter();
        s.sel.anchor = sel.next().unwrap_or_default();
        s.sel.focus = sel.next().unwrap_or_default();
        for (x, p) in extra.iter_mut().zip(sel) {
            *x = p;
        }
        s.touch();
        s.clamp_selection();
        let mut all = std::mem::take(&mut r.events);
        all.extend(ev);
        all
    })
    .unwrap_or_default()
}

/// The server did not take group `cseq` (`refused` with `reason`): the events say what the editor must show or do.
pub fn refused(s: &mut Session, cseq: u64, reason: &str) -> Vec<Event> {
    with_room(s, |r, s| {
        r.changed(&mut s.doc, true);
        let ev = r.client.on_refused(cseq, reason, &mut s.doc);
        r.last = s.doc.clone();
        s.touch();
        s.clamp_selection();
        ev
    })
    .unwrap_or_default()
}

/// Sending may go on after an [`Event::Retry`] (call it about a second later).
pub fn resume(s: &mut Session) {
    with_room(s, |r, _| r.client.resume());
}

/// A save stamps the copy it writes (`Session::stamp_save`: modified time, last author, revision, created when empty, the zoom shown):
/// per-copy metadata, not an edit of the room. Put back to what the room holds, so a save sends no group: sent, it moved the room's
/// head between the saved copy and its `?seq=`, and every save in a room was answered `catch_up` (docs/phase9/wp6-wp7.md, F-W2).
pub fn unstamp(s: &mut Session) {
    with_room(s, |r, s| {
        let (a, b) = (&r.last.core, &mut s.doc.core);
        // only a stamp (it always moves the revision): an edit of the other fields in File > Properties stays an edit of the room
        if a.revision != b.revision {
            b.modified = a.modified.clone();
            b.revision = a.revision;
            b.last_modified_by = a.last_modified_by.clone();
            b.created = a.created.clone();
        }
        if s.doc.settings.zoom != r.last.settings.zoom {
            s.doc.settings.zoom = r.last.settings.zoom;
        }
    });
}

/// The groups to send now.
pub fn outgoing(s: &mut Session) -> Vec<Submit> {
    with_room(s, |r, s| {
        r.changed(&mut s.doc, true);
        r.client.outgoing()
    })
    .unwrap_or_default()
}

/// The server refused group `cseq` at `head` (stale).
pub fn reject(s: &mut Session, cseq: u64, head: u64) {
    with_room(s, |r, _| r.client.on_reject(cseq, head));
}

/// The server's `welcome` for this session named `last` as its last group in the log ([`Client::welcomed`]).
pub fn welcomed(s: &mut Session, last: u64) {
    with_room(s, |r, _| r.client.welcomed(last));
}

/// The connection is back: the seq for `hello` (pending groups go again with [`outgoing`]).
pub fn reconnect(s: &mut Session) -> Option<u64> {
    with_room(s, |r, _| r.client.reconnect())
}

/// Events not shown yet (dropped text from Undo, for example).
pub fn take_events(s: &mut Session) -> Vec<Event> {
    room(s).map(|r| std::mem::take(&mut r.events)).unwrap_or_default()
}
