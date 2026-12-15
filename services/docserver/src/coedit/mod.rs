//! Co-editing in the document server (PLAN phase 9, WP4 and WP5): rooms keyed by (provider, `document.key`), the live channel, and the
//! DocsAPI host callback sequence of a room. `room` is the sequencer and its log, `live` the WebSocket and long-poll routes, `headless`
//! the engine subprocess for the final copy.
//!
//! Who closes what. A session joins a room with its first `hello`. Its connection may come and go (`leave`: status 1 with the editors that
//! remain); the session itself ends with the close request or the idle close (`coedit_close`): a session that is not the last editing one
//! closes quietly, the last one makes the final copy (its own, when it holds the whole log, else the snapshot with the log applied
//! headless), sends status 2 (or 4), and the room is set aside. The room is taken for that (`Room::try_finish`): from then on nobody
//! joins, so no step is acknowledged and then lost.
//!
//! Status 1 callbacks go through one ordered queue (`Coedit::enqueue`), and the final status 2 waits for it to drain: a 1 never lands
//! after the 2.
pub mod headless;
pub mod live;
pub mod room;

use crate::Docserver;
use crate::callback::Cb;
use crate::sessions::{SessErr, SessionRecord, sha256_hex, valid_sid};
use headless::HeadlessApply;
use room::{JoinReq, Joined, Limits, Outbox, Room, StepPolicy};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, mpsc};

type Job = Box<dyn FnOnce() + Send>;

/// The `coedit_*` settings, checked.
#[derive(Clone, Debug)]
pub struct CoeditCfg {
    pub on: bool,
    /// the file types that co-edit (Docs only for now)
    pub types: Vec<String>,
    /// how long a room waits after its last editor left before it finishes (a page reload rejoins within it)
    pub grace_s: u64,
    /// a long-poll request is held this long
    pub poll_s: u64,
    /// a long-poll member that did not ask for this long is gone
    pub poll_idle_s: u64,
    pub limits: Limits,
}

impl Default for CoeditCfg {
    fn default() -> Self {
        CoeditCfg {
            on: false,
            types: vec!["docx".into()],
            grace_s: 10,
            poll_s: 25,
            poll_idle_s: 45,
            limits: Limits {
                max_users: 20,
                max_step_bytes: 256 << 10,
                max_msgs_per_s: 50,
                max_log_bytes: 64 << 20,
                fsync_ms: 50,
                fsync_batch: 64,
            },
        }
    }
}

pub struct Coedit {
    pub cfg: CoeditCfg,
    rooms: Mutex<HashMap<String, Arc<Room>>>,
    headless: Mutex<Option<Arc<dyn HeadlessApply>>>,
    policy: Mutex<Arc<dyn StepPolicy>>,
    /// serialises opening and creating a room (disk work that must not hold the table)
    open: Mutex<()>,
    queue: Mutex<Option<mpsc::Sender<Job>>>,
}

impl Default for Coedit {
    fn default() -> Self {
        Coedit::new(CoeditCfg::default())
    }
}

impl Coedit {
    pub fn new(cfg: CoeditCfg) -> Coedit {
        Coedit {
            cfg,
            rooms: Mutex::new(HashMap::new()),
            headless: Mutex::new(None),
            policy: Mutex::new(Arc::new(DocsPolicy)),
            open: Mutex::new(()),
            queue: Mutex::new(None),
        }
    }
    pub fn set_headless(&self, h: Option<Arc<dyn HeadlessApply>>) {
        *self.headless.lock().unwrap_or_else(|e| e.into_inner()) = h;
    }
    pub fn set_policy(&self, p: Arc<dyn StepPolicy>) {
        *self.policy.lock().unwrap_or_else(|e| e.into_inner()) = p;
    }
    fn headless(&self) -> Option<Arc<dyn HeadlessApply>> {
        self.headless
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    fn policy(&self) -> Arc<dyn StepPolicy> {
        self.policy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    fn rooms(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Room>>> {
        self.rooms.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Runs `f` on the callback thread, after everything queued before it.
    fn enqueue(&self, f: Job) {
        let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        let tx = q.get_or_insert_with(|| {
            let (tx, rx) = mpsc::channel::<Job>();
            std::thread::spawn(move || {
                for j in rx {
                    j();
                }
            });
            tx
        });
        let _ = tx.send(f);
    }

    /// Waits until everything queued so far has run (a slow host holds it up to its callback timeout).
    pub(crate) fn drain(&self) {
        let (tx, rx) = mpsc::channel();
        self.enqueue(Box::new(move || {
            let _ = tx.send(());
        }));
        let _ = rx.recv_timeout(std::time::Duration::from_secs(90));
    }
}

/// The room id of a provider's key: 32 hex characters, so the key's text never names a folder.
pub fn room_id(provider: &str, key: &str) -> String {
    sha256_hex(format!("{provider}\0{key}").as_bytes())[..32].to_string()
}

/// `documentProtection` with enforcement on (Restrict Editing, any namespace prefix, either quote): the document guards itself, so only
/// one editor may type (PLAN 10.3). A settings part too large to read whole counts as protected: not knowing is not a reason to open it.
fn protected(bytes: &[u8]) -> bool {
    use std::io::Read;
    const CAP: u64 = 1 << 20;
    let Ok(mut z) = zip::ZipArchive::new(std::io::Cursor::new(bytes)) else {
        return false;
    };
    let Ok(f) = z.by_name("word/settings.xml") else {
        return false;
    };
    let mut s = String::new();
    let _ = f.take(CAP + 1).read_to_string(&mut s);
    if s.len() as u64 > CAP {
        return true;
    }
    let Some(i) = s.find("documentProtection") else {
        return false;
    };
    let tag = &s[i..s[i..].find('>').map_or(s.len(), |e| i + e)];
    let Some(j) = tag.find("enforcement") else {
        return false;
    };
    let v = tag[j + "enforcement".len()..].trim_start_matches([' ', '=']);
    let v = v.trim_start_matches(['"', '\'']);
    ["1", "true", "on"]
        .iter()
        .any(|p| v.starts_with(p) && v[p.len()..].starts_with(['"', '\'', ' ', '/']))
}

pub struct CloseOut {
    pub status: Option<u8>,
    pub callback: Option<Cb>,
    pub deferred: bool,
}

impl CloseOut {
    fn quiet() -> CloseOut {
        CloseOut {
            status: None,
            callback: None,
            deferred: false,
        }
    }
}

impl Docserver {
    /// Co-editing is on and this session's file type takes part.
    pub fn coedit_for(&self, rec: &SessionRecord) -> bool {
        self.coedit.cfg.on && self.coedit.cfg.types.contains(&rec.file_type)
    }

    /// The room `id`: in memory, else rebuilt from disk (a restart). A room that has been set aside is gone. The disk work runs outside
    /// the table's lock.
    pub(crate) fn coedit_find(&self, id: &str) -> Option<Arc<Room>> {
        if !valid_sid(id) {
            return None;
        }
        let known = |s: &Self| {
            s.coedit
                .rooms()
                .get(id)
                .map(|r| (!r.retired()).then(|| r.clone()))
        };
        if let Some(r) = known(self) {
            return r;
        }
        let _g = self.coedit.open.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(r) = known(self) {
            return r;
        }
        let r = Room::open(
            &self.data_dir,
            id,
            self.coedit.cfg.limits.clone(),
            self.at_rest.clone(),
            self.coedit.policy(),
        )?;
        let (prov, key) = (r.provider(), r.key());
        let sids: Vec<String> = std::fs::read_dir(self.data_dir.join("sessions"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let rec = self.load_session(&e.file_name().to_string_lossy())?;
                (rec.room.as_deref() == Some(id)
                    && rec.closed.is_none()
                    && rec.perms.edit
                    && rec.provider == prov
                    && rec.key == key)
                    .then_some(rec.sid)
            })
            .collect();
        r.add_sessions(sids);
        self.coedit.rooms().insert(id.into(), r.clone());
        Some(r)
    }

    /// The room of `rec`'s key; with `create` a new one seeded from the session's first version when there is none.
    pub(crate) fn coedit_room(
        &self,
        rec: &SessionRecord,
        create: bool,
    ) -> Result<Option<Arc<Room>>, SessErr> {
        let id = room_id(&rec.provider, &rec.key);
        if let Some(r) = self.coedit_find(&id) {
            return Ok(Some(r));
        }
        if !create {
            return Ok(None);
        }
        let _g = self.coedit.open.lock().unwrap_or_else(|e| e.into_inner());
        match self.coedit.rooms().get(&id) {
            Some(r) if !r.retired() => return Ok(Some(r.clone())), // lost a race with another first joiner
            Some(_) => {
                return Err(SessErr::Conflict(
                    "the document is being saved; open it again in a moment".into(),
                ));
            }
            None => {}
        }
        let seed = self.read_version(&rec.sid, 1).ok_or(SessErr::NotFound)?;
        let owner = protected(&seed).then(|| {
            if rec.perms.edit {
                rec.sid.clone()
            } else {
                String::new()
            }
        });
        let r = Room::create(
            &self.data_dir,
            &id,
            &rec.provider,
            &rec.key,
            &rec.file_type,
            &seed,
            owner,
            self.coedit.cfg.limits.clone(),
            self.at_rest.clone(),
            self.coedit.policy(),
            convert_api::jwt::now(),
        )
        .map_err(|e| SessErr::Io(e.to_string()))?;
        self.coedit.rooms().insert(id, r.clone());
        Ok(Some(r))
    }

    /// For the document route: the live room's snapshot, the seq it holds and whether it is a model snapshot (steps.md 4; the server
    /// builds them, `coedit_compact`), with the provider's original file when it is (a session's first version must be a file).
    #[allow(clippy::type_complexity)]
    pub(crate) fn coedit_document(
        &self,
        rec: &SessionRecord,
    ) -> Result<Option<(Vec<u8>, u64, bool, Option<Vec<u8>>)>, SessErr> {
        if !self.coedit_for(rec) {
            return Ok(None);
        }
        let Some(r) = self.coedit_room(rec, false)? else {
            return Ok(None);
        };
        if r.finishing() {
            return Err(SessErr::Conflict(
                "the document is being saved; open it again in a moment".into(),
            ));
        }
        Ok(r.snapshot_at().map(|(b, seq, model)| {
            let orig = if model { r.original() } else { None };
            (b, seq, model, orig)
        }))
    }

    /// The room a save, an autosave or a close copy of `rec` goes to (PLAN 6.4). While a room exists for the key, only a session that
    /// is one of its editors may send a copy, and it must say which seq the copy holds: anything else would overwrite the room's file
    /// or be overwritten by it. Ok(None): no room, the ordinary rules apply.
    pub(crate) fn coedit_gate(
        &self,
        rec: &SessionRecord,
        seq: Option<u64>,
    ) -> Result<Option<Arc<Room>>, SessErr> {
        if !self.coedit_for(rec) {
            return Ok(None);
        }
        let Some(room) = self.coedit_find(&room_id(&rec.provider, &rec.key)) else {
            return Ok(None);
        };
        if room.finishing() {
            return Err(SessErr::Conflict(
                "the document is being saved; open it again in a moment".into(),
            ));
        }
        if !room.has_session(&rec.sid) {
            // a viewer, a later joiner of a protected document, or a page that never opened the live channel
            return Err(if rec.room.is_some() {
                SessErr::Forbidden
            } else {
                SessErr::Conflict(
                    "this document is being co-edited: reopen it to join, a private copy cannot be saved".into(),
                )
            });
        }
        if seq.is_none() {
            return Err(SessErr::Conflict(
                "a copy sent to a co-editing room must name its seq (?seq=)".into(),
            ));
        }
        Ok(Some(room))
    }

    /// Joins the room (creating it for the first session); the caller announces it (`coedit_announce`).
    pub(crate) fn coedit_join(
        &self,
        rec: &SessionRecord,
        seq: u64,
        out: Arc<Outbox>,
        poll: bool,
        token_exp: u64,
    ) -> Result<(Arc<Room>, Joined), &'static str> {
        if !self.coedit_for(rec) {
            return Err("unsupported");
        }
        if rec.versions.is_empty() {
            return Err("not_loaded");
        }
        let room = self
            .coedit_room(rec, true)
            .map_err(|e| match e {
                SessErr::Conflict(_) => "room_closed",
                _ => "storage",
            })?
            .ok_or("storage")?;
        let now = convert_api::jwt::now();
        let j = room.join(JoinReq {
            sid: rec.sid.clone(),
            user: rec.user_id.clone(),
            name: rec.user_name.clone(),
            perms: rec.perms.clone(),
            seq,
            out,
            poll,
            token_exp,
            now,
        })?;
        let id = room.id.clone();
        self.update_session(&rec.sid, |r| {
            r.room = Some(id);
            r.dirty_sent |= j.edit; // the join announced it: the editor's first-dirty call has nothing left to say
        });
        self.audit(
            "coedit.join",
            json!({"session": crate::audit::sid_ref(&rec.sid), "room": room.id, "edit": j.edit, "client": j.slot}),
        );
        Ok((room, j))
    }

    /// Status 1 for a join, when the set of connected editors changed. A separate step on the ordered callback queue: the host may
    /// answer slowly, and the editor must not wait for it.
    pub(crate) fn coedit_announce(self: &Arc<Self>, rec: &SessionRecord, j: &Joined) {
        if j.edit && j.changed {
            let (ds, rec, users) = (self.clone(), rec.clone(), j.users.clone());
            self.coedit.enqueue(Box::new(move || {
                ds.callback_room(
                    &rec,
                    1,
                    &users,
                    vec![json!({"type": 1, "userid": rec.user_id})],
                );
            }));
        }
    }

    /// The connection of `sid` ended. Status 1 tells the provider who is left, when somebody is and the set changed.
    pub(crate) fn coedit_left(self: &Arc<Self>, rec: &SessionRecord, room: &Room, now: u64) {
        let l = room.leave(&rec.sid, now);
        self.coedit_announce_left(rec, &l);
    }

    fn coedit_announce_left(self: &Arc<Self>, rec: &SessionRecord, l: &room::Left) {
        if l.was_member && l.was_editor && l.changed && !l.users.is_empty() {
            let (ds, rec, users, user) =
                (self.clone(), rec.clone(), l.users.clone(), l.user.clone());
            self.coedit.enqueue(Box::new(move || {
                ds.callback_room(&rec, 1, &users, vec![json!({"type": 0, "userid": user})]);
            }));
        }
    }

    /// Ends a session that has nothing to report: its edits live in the room.
    fn coedit_quiet_close(&self, sid: &str, now: u64) {
        let _ = self.close_with(sid, None, now);
        self.update_session(sid, |r| {
            if let Some(c) = &mut r.closed {
                c.notified = true;
                c.acked = true;
            }
        });
    }

    /// The close of a session that joined a room (the close request, or the idle close with `defer` false). None when the session is not
    /// in a live room: the ordinary close then applies. `copy` is the editor's final copy with the seq it holds.
    pub(crate) fn coedit_close(
        self: &Arc<Self>,
        sid: &str,
        copy: Option<(Vec<u8>, Option<u64>)>,
        now: u64,
        defer: bool,
    ) -> Option<CloseOut> {
        let rec = self.load_session(sid).filter(|r| r.closed.is_none())?;
        let room = match rec.room.as_deref() {
            Some(id) => self.coedit_find(id)?,
            None => {
                // an edit session that never opened the live channel, while a room exists for its key: its private copy must not
                // overwrite the room's file (PLAN 6.4)
                if self.coedit_for(&rec)
                    && rec.perms.edit
                    && self
                        .coedit_find(&room_id(&rec.provider, &rec.key))
                        .is_some()
                {
                    self.coedit_quiet_close(sid, now);
                    return Some(CloseOut::quiet());
                }
                return None;
            }
        };
        if room.is_closing(sid) {
            // a second close request, or the idle sweep, during the grace: the first one is still going to finish
            return Some(CloseOut {
                deferred: true,
                ..CloseOut::quiet()
            });
        }
        let (was_editing, remaining) = room.close_session(sid);
        let left = room.leave(sid, now);
        if !was_editing {
            self.coedit_quiet_close(sid, now);
            return Some(CloseOut::quiet());
        }
        if remaining > 0 {
            self.coedit_quiet_close(sid, now);
            self.coedit_announce_left(&rec, &left);
            return Some(CloseOut::quiet());
        }
        if defer && self.coedit.cfg.grace_s > 0 {
            let epoch = room.begin_closing(sid);
            if let Some((b, _)) = &copy {
                // a restart in the grace must not lose it: the close then promotes this recovery copy
                let _ = self.put_autosave(sid, b, now);
            }
            let (ds, room, sid) = (self.clone(), room.clone(), sid.to_string());
            let grace = self.coedit.cfg.grace_s;
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(grace));
                ds.coedit_finish(&sid, &room, Some(epoch), copy, convert_api::jwt::now());
            });
            return Some(CloseOut {
                deferred: true,
                ..CloseOut::quiet()
            });
        }
        Some(self.coedit_finish(sid, &room, None, copy, now))
    }

    /// The last editor is gone: the final copy, status 2 or 4, the room set aside. With `epoch` the finish is cancelled when an editor
    /// joined in the meantime (the reload that came back); the session then closes quietly.
    pub(crate) fn coedit_finish(
        self: &Arc<Self>,
        sid: &str,
        room: &Arc<Room>,
        epoch: Option<u64>,
        copy: Option<(Vec<u8>, Option<u64>)>,
        now: u64,
    ) -> CloseOut {
        // from here nobody joins and nothing is sequenced: the head read now is the head of the final file
        let Some((head, snap)) = room.try_finish(epoch) else {
            self.coedit_quiet_close(sid, now);
            return CloseOut::quiet();
        };
        let (bytes, how) = match copy {
            Some((b, Some(s))) if s == head => (Some(b), "client"),
            c => self.coedit_final_bytes(sid, room, c, head, snap),
        };
        let r = self.close_with(sid, bytes.as_deref(), now);
        let mut status = r.as_ref().ok().map(|c| c.status);
        if head > snap && status == Some(4) {
            // steps were acknowledged that no copy holds: "no change" would be a lie; the host is told there is a save (the newest file
            // we have) and the audit log says what was missing
            self.update_session(sid, |r| {
                if let Some(c) = &mut r.closed {
                    c.status = 2;
                }
            });
            status = Some(2);
            self.audit(
                "coedit.final_unsaved",
                json!({"room": room.id, "head": head, "snapshot": snap}),
            );
        }
        self.audit(
            "close",
            json!({"session": crate::audit::sid_ref(sid), "status": status, "room": room.id, "head": head, "final_copy": how}),
        );
        self.coedit.drain(); // every status 1 goes out before the 2
        let cb = self.callback_closed(sid);
        room.retire(now);
        self.coedit.rooms().remove(&room.id);
        CloseOut {
            status,
            callback: cb,
            deferred: false,
        }
    }

    /// The bytes the last close promotes: the room's snapshot when it holds the whole log, else the snapshot with the log applied by the
    /// engine tool, else what the session's recovery copy holds, else the newest saved copy (said so in the audit log).
    fn coedit_final_bytes(
        &self,
        sid: &str,
        room: &Room,
        copy: Option<(Vec<u8>, Option<u64>)>,
        head: u64,
        snap: u64,
    ) -> (Option<Vec<u8>>, &'static str) {
        if head == 0 {
            return (None, "none"); // nobody typed
        }
        // the snapshot and the seq it holds, read together (a compaction may have stored a newer one since `snap` was read)
        let (base, snap, model) = match room.snapshot_at() {
            Some((b, s, m)) => (Some(b), s, m),
            None => (None, snap, false),
        };
        // a model snapshot (steps.md 4) is never a file for the host: only the engine tool turns it into one
        if snap == head && !model {
            return (base, "snapshot");
        }
        if let (Some(h), Some(base)) = (self.coedit.headless(), &base) {
            match h.apply(
                &room.file_type(),
                base,
                model,
                &room.steps_after(snap),
                false,
            ) {
                Ok(b)
                    if crate::ooxml::check(&b, &room.file_type(), self.max_document_mb << 20)
                        .is_ok() =>
                {
                    return (Some(b), "headless");
                }
                Ok(_) => {
                    eprintln!("docserver: coedit: the headless result is not a sound document")
                }
                Err(e) => eprintln!("docserver: coedit: headless apply failed: {e}"),
            }
        }
        self.audit(
            "coedit.final_stale",
            json!({"room": room.id, "head": head, "snapshot": snap}),
        );
        match copy {
            // a copy at the snapshot's seq is as new as it, and unlike a model snapshot it is a file (review N6)
            Some((b, Some(s))) if s > snap || (model && s == snap) => (Some(b), "stale_copy"),
            // the recovery copy the closing editor handed over (kept at the start of the grace) is newer than the snapshot
            _ if self.load_session(sid).is_some_and(|r| r.autosave.is_some()) => {
                (None, "recovery_copy")
            }
            _ if model => (None, "stale_snapshot"),
            _ => (base, "stale_snapshot"),
        }
    }

    /// The idle close of a session that joined a room: true when it was handled here.
    pub(crate) fn coedit_idle(self: &Arc<Self>, sid: &str, at: u64) -> bool {
        let Some(rec) = self.load_session(sid) else {
            return false;
        };
        if rec.room.is_none()
            || rec.closed.is_some()
            || !rec.perms.edit
            || at < rec.last_activity.saturating_add(self.close_idle_s)
        {
            return false;
        }
        self.coedit_close(sid, None, at, false).is_some()
    }

    /// Builds the room's snapshot at its synced head from the current snapshot and the log, with the engine tool (steps.md 4), and stores
    /// it: the log before it is compacted, joiners start from it. The server builds every snapshot itself, so no editor can make the
    /// room hold a document the log does not (review N2). `force`: even when not due. Ok(true) when one was stored; Ok(false) when none
    /// was due, one is already being built, or there is no engine tool (then the log is never compacted and a long session ends at
    /// `log_full`).
    pub fn coedit_compact(&self, room: &Room, force: bool) -> Result<bool, String> {
        let Some(h) = self.coedit.headless() else {
            return Ok(false);
        };
        let Some(upto) = room.compaction_due(force) else {
            return Ok(false);
        };
        let r = (|| {
            let (base, snap, model) = room
                .snapshot_at()
                .ok_or("the room's snapshot cannot be read")?;
            let bytes = h.apply(
                &room.file_type(),
                &base,
                model,
                &room.steps_between(snap, upto),
                true,
            )?;
            docs_coedit::from_snapshot(&bytes)
                .map_err(|_| "the engine tool's snapshot does not read back".to_string())?;
            Ok::<_, String>(room.set_snapshot(upto, &bytes, true))
        })();
        room.compacted();
        let stored = r.as_ref().is_ok_and(|x| *x);
        self.audit(
            "coedit.snapshot",
            json!({"room": room.id, "seq": upto, "stored": stored, "error": r.as_ref().err()}),
        );
        r
    }

    /// [`Docserver::coedit_compact`] for every open room now, forced; the number of snapshots stored (tests and maintenance).
    pub fn coedit_compact_all(&self) -> usize {
        let rooms: Vec<Arc<Room>> = self.coedit.rooms().values().cloned().collect();
        rooms
            .iter()
            .filter(|r| self.coedit_compact(r, true) == Ok(true))
            .count()
    }

    /// Long-poll members that stopped asking are gone; retired rooms leave the table; a room whose log grew gets a snapshot (on its own
    /// thread: the engine tool takes a while).
    pub fn coedit_reap(self: &Arc<Self>, now: u64) {
        let rooms: Vec<Arc<Room>> = self.coedit.rooms().values().cloned().collect();
        for r in &rooms {
            if self.coedit.headless().is_some() && r.compaction_wanted(false) {
                let (ds, r) = (self.clone(), r.clone());
                std::thread::spawn(move || {
                    if let Err(e) = ds.coedit_compact(&r, false) {
                        eprintln!("docserver: coedit: snapshot failed: {e}");
                    }
                });
            }
        }
        for r in rooms {
            for sid in r.stale_pollers(now, self.coedit.cfg.poll_idle_s) {
                if let Some(rec) = self.load_session(&sid) {
                    self.coedit_left(&rec, &r, now);
                }
            }
        }
        self.coedit.rooms().retain(|_, r| !r.retired());
    }

    /// Deletes the rooms set aside longer ago than a closed session is kept.
    pub fn coedit_sweep(&self, now: u64) -> usize {
        let mut n = 0;
        for e in std::fs::read_dir(self.data_dir.join("rooms"))
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(at) = name
                .split_once(".closed-")
                .and_then(|(_, t)| t.split('-').next()?.parse::<u64>().ok())
                && now >= at.saturating_add(self.keep_closed_s)
                && std::fs::remove_dir_all(e.path()).is_ok()
            {
                n += 1;
            }
        }
        n
    }

    /// Status `status` of a room: `users` are the editors now connected, `actions` the join, leave or save that caused it.
    pub fn callback_room(
        &self,
        rec: &SessionRecord,
        status: u8,
        users: &[String],
        actions: Vec<Value>,
    ) -> Cb {
        self.send_callback_ex(rec, status, None, Some((users, actions)))
    }
}

/// The engine layer's step check (PLAN 10.2), the server's default: an edit session's payload must be a group every replica can
/// read (`docs_coedit::decode`: one unreadable group would leave the editors and the headless apply out of step, review H1), and
/// may not plant passthrough parts (a macro project in a .docm, for one) that the editor's UI never makes.
pub struct DocsPolicy;

impl StepPolicy for DocsPolicy {
    fn admit(
        &self,
        perms: &crate::sessions::Perms,
        _user: &str,
        steps: &serde_json::value::RawValue,
    ) -> Result<(), &'static str> {
        if !perms.edit {
            return Err("read_only");
        }
        let steps = docs_coedit::decode(steps.get().as_bytes()).map_err(|_| "bad_steps")?;
        if steps
            .iter()
            .any(|s| matches!(s, docs_coedit::Step::MediaSet { pass: true, .. }))
        {
            return Err("passthrough");
        }
        Ok(())
    }
}
