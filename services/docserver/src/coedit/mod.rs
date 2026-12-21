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
//! Status 1 callbacks are coalesced per room (`STATUS1_QUIET`) and go through one ordered queue (`Coedit::enqueue`); the final status 2
//! flushes the waiting 1 and waits for the queue to drain: a 1 never lands after the 2.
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

/// The tries at a room's final file (the last close, then each idle close) before the host is told it failed (status 3): with the
/// default `close_idle_minutes` (5; 15 with co-editing on in the image) about an hour or more of an engine tool that cannot make it.
const FINAL_TRIES: u32 = 12;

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
                fsync_ms: 10,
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
    /// per room: the status 1 waiting for a quiet moment, and the editor set the host was last told (WP12 security review S11)
    status1: Mutex<HashMap<String, Status1>>,
}

/// How long a room's membership must stay unchanged before the host gets its status 1: a reconnect (leave, join) sends one.
const STATUS1_QUIET: std::time::Duration = std::time::Duration::from_millis(1500);

#[derive(Default)]
struct Status1 {
    /// the latest editor set (sorted) and the callback that reports it
    pending: Option<(Vec<String>, Job)>,
    last_sent: Option<Vec<String>>,
    /// bumped by every change, so the waiting timer can tell whether the room stayed quiet
    stamp: u64,
    timer: bool,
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
            status1: Mutex::new(HashMap::new()),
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

    fn status1(&self) -> std::sync::MutexGuard<'_, HashMap<String, Status1>> {
        self.status1.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Queues the pending status 1 of a room unless the host already knows this editor set.
    fn flush_status1(&self, e: &mut Status1) {
        if let Some((users, job)) = e.pending.take()
            && e.last_sent.as_ref() != Some(&users)
        {
            e.last_sent = Some(users);
            self.enqueue(job);
        }
    }

    /// Keeps `job` (status 1 with `users`) as the room's pending one; true when the caller must start the room's timer.
    fn set_status1(&self, room: &str, mut users: Vec<String>, job: Job) -> bool {
        users.sort();
        let mut m = self.status1();
        let e = m.entry(room.to_string()).or_default();
        e.pending = Some((users, job));
        e.stamp += 1;
        !std::mem::replace(&mut e.timer, true)
    }

    /// Waits until the room's membership was quiet for `STATUS1_QUIET`, then sends its one status 1.
    fn status1_timer(&self, room: &str) {
        loop {
            let g = self.status1().get(room).map_or(0, |e| e.stamp);
            std::thread::sleep(STATUS1_QUIET);
            let mut m = self.status1();
            let Some(e) = m.get_mut(room) else { return };
            if e.stamp == g || e.pending.is_none() {
                e.timer = false;
                self.flush_status1(e);
                return;
            }
        }
    }

    /// Waits until everything queued so far has run (a slow host holds it up to its callback timeout). A waiting status 1 goes out
    /// first, so that none lands after the status that follows this call; the host is told the editor set afresh from then on.
    pub(crate) fn drain(&self) {
        for e in self.status1().values_mut() {
            self.flush_status1(e);
            e.last_sent = None;
        }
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

/// The start tags of `xml` as (local name, attributes with prefix-free names). Not a full XML parser: tags only, which is all the
/// package rels and `w:documentProtection` need. Entities in values are left as written.
fn tags(xml: &str) -> Vec<(String, Vec<(String, String)>)> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find('<') {
        rest = &rest[i + 1..];
        let Some(first) = rest.chars().next() else {
            break;
        };
        if matches!(first, '/' | '?' | '!') {
            continue;
        }
        let name_end = rest
            .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
            .unwrap_or(rest.len());
        let name = rest[..name_end]
            .rsplit(':')
            .next()
            .unwrap_or("")
            .to_string();
        let mut attrs = Vec::new();
        let mut t = &rest[name_end..];
        loop {
            t = t.trim_start();
            if t.is_empty() || t.starts_with(['>', '/']) {
                break;
            }
            let Some(eq) = t.find('=') else { break };
            let key = t[..eq].trim().rsplit(':').next().unwrap_or("").to_string();
            let v = t[eq + 1..].trim_start();
            let Some(q) = v.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
                break;
            };
            let Some(end) = v[1..].find(q) else { break };
            attrs.push((key, v[1..1 + end].to_string()));
            t = &v[end + 2..];
        }
        rest = t;
        out.push((name, attrs));
    }
    out
}

/// The target of the first `type_suffix` relationship in `rels`, resolved against `base_dir` ("" or "word/"; a leading `/` is the package root).
fn rel_target(rels: &str, type_suffix: &str, base_dir: &str) -> Option<String> {
    let attr =
        |a: &[(String, String)], k: &str| a.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let (_, a) = tags(rels).into_iter().find(|(n, a)| {
        n == "Relationship"
            && attr(a, "Type").is_some_and(|t| t.ends_with(type_suffix))
            && attr(a, "TargetMode").is_none_or(|m| m != "External")
    })?;
    let t = attr(&a, "Target")?;
    let joined = match t.strip_prefix('/') {
        Some(abs) => abs.to_string(),
        None => format!("{base_dir}{t}"),
    };
    let mut parts: Vec<&str> = Vec::new();
    for p in joined.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    Some(parts.join("/"))
}

/// `documentProtection` with enforcement on (Restrict Editing): the document guards itself, so only one editor may type (PLAN 10.3).
/// Found the engine's way: the main part from `_rels/.rels` (default `word/document.xml`), its settings part by relationship type,
/// and any `enforcement` value but 0/false/off is on (wordcraft `read_protection`, exact case). A part too large to read whole, or
/// a settings part that cannot be read, counts as protected when it exists: not knowing is not a reason to open it.
fn protected(bytes: &[u8]) -> bool {
    use std::io::Read;
    const CAP: u64 = 1 << 20;
    let Ok(mut z) = zip::ZipArchive::new(std::io::Cursor::new(bytes)) else {
        return false;
    };
    // `None`: no such part; `Some(None)`: too large.
    let mut read = |name: &str| -> Option<Option<String>> {
        let f = z.by_name(name).ok()?;
        let mut s = String::new();
        let _ = f.take(CAP + 1).read_to_string(&mut s);
        Some((s.len() as u64 <= CAP).then_some(s))
    };
    let main = match read("_rels/.rels") {
        Some(Some(r)) => rel_target(&r, "/officeDocument", ""),
        Some(None) => return true,
        None => None,
    }
    .unwrap_or_else(|| "word/document.xml".to_string());
    let (dir, file) = main
        .rsplit_once('/')
        .map_or(("", main.as_str()), |(d, f)| (d, f));
    let dir = if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    };
    let rels = match read(&format!("{dir}_rels/{file}.rels")) {
        Some(Some(r)) => r,
        Some(None) => return true,
        None => return false,
    };
    let Some(settings) = rel_target(&rels, "/settings", &dir) else {
        return false;
    };
    let s = match read(&settings) {
        Some(Some(s)) => s,
        Some(None) => return true,
        None => return false,
    };
    tags(&s).iter().any(|(n, a)| {
        n == "documentProtection"
            && a.iter()
                .any(|(k, v)| k == "enforcement" && !matches!(v.as_str(), "0" | "false" | "off"))
    })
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
        // a repeated hello (a long-poll client may send one per request) writes nothing: the session file is written under the
        // sessions' one lock with a disk sync (WP12 security review S6)
        if rec.room.as_deref() != Some(id.as_str()) || (j.edit && !rec.dirty_sent) {
            self.update_session(&rec.sid, |r| {
                r.room = Some(id);
                r.dirty_sent |= j.edit; // the join announced it: the editor's first-dirty call has nothing left to say
            });
        }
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
            let room = room_id(&rec.provider, &rec.key);
            self.coedit_status1(
                room,
                j.users.clone(),
                Box::new(move || {
                    ds.callback_room(
                        &rec,
                        1,
                        &users,
                        vec![json!({"type": 1, "userid": rec.user_id})],
                    );
                }),
            );
        }
    }

    /// The connection of `sid` ended. Status 1 tells the provider who is left, when somebody is and the set changed.
    pub(crate) fn coedit_left(self: &Arc<Self>, rec: &SessionRecord, room: &Room, now: u64) {
        let l = room.leave(&rec.sid, now);
        self.coedit_announce_left(rec, &l);
    }

    /// The socket `out` of `rec` ended: the session leaves unless it has joined again on another connection.
    pub(crate) fn coedit_left_conn(
        self: &Arc<Self>,
        rec: &SessionRecord,
        room: &Room,
        out: &Arc<Outbox>,
        now: u64,
    ) {
        let l = room.leave_conn(&rec.sid, Some(out), now);
        self.coedit_announce_left(rec, &l);
    }

    fn coedit_announce_left(self: &Arc<Self>, rec: &SessionRecord, l: &room::Left) {
        if l.was_member && l.was_editor && l.changed && !l.users.is_empty() {
            let (ds, rec, users, user) =
                (self.clone(), rec.clone(), l.users.clone(), l.user.clone());
            let (room, set) = (room_id(&rec.provider, &rec.key), l.users.clone());
            self.coedit_status1(
                room,
                set,
                Box::new(move || {
                    ds.callback_room(&rec, 1, &users, vec![json!({"type": 0, "userid": user})]);
                }),
            );
        }
    }

    /// Status 1 for a membership change, coalesced per room: sent once after `STATUS1_QUIET` without another change, and not at all
    /// when the host was already told this editor set (a reconnect leaves and joins).
    fn coedit_status1(self: &Arc<Self>, room: String, users: Vec<String>, job: Job) {
        if self.coedit.set_status1(&room, users, job) {
            let ds = self.clone();
            std::thread::spawn(move || ds.coedit.status1_timer(&room));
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
        // only an editing session's copy counts: a comment or review session leaves no file behind
        let copy = copy.filter(|_| rec.perms.edit);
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
        // the last comment or review session of a room nobody edits finishes it, or its comments would stay in the log (review L2)
        if !was_editing && !room.drained() {
            self.coedit_quiet_close(sid, now);
            return Some(CloseOut::quiet());
        }
        if remaining > 0 {
            // not the last editor: the room goes on and the final file is made later. A copy it sent is kept (the session's recovery
            // copy, which the quiet close makes a version of its own history) and audited, never dropped: it may hold groups the page
            // could not send before it went (review H1)
            if let Some((b, seq)) = &copy {
                let kept = self.put_autosave(sid, b, *seq, now).is_ok();
                self.audit(
                    "coedit.close_copy",
                    json!({"session": crate::audit::sid_ref(sid), "room": room.id, "seq": seq, "head": room.head(), "kept": kept}),
                );
            }
            self.coedit_quiet_close(sid, now);
            self.coedit_announce_left(&rec, &left);
            return Some(CloseOut::quiet());
        }
        if defer && self.coedit.cfg.grace_s > 0 {
            let epoch = room.begin_closing(sid);
            if let Some((b, seq)) = &copy {
                // a restart in the grace must not lose it: the close then promotes this recovery copy
                let _ = self.put_autosave(sid, b, *seq, now);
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
        let (bytes, how) = self.coedit_final_bytes(sid, room, copy.clone(), head, snap);
        let r = if how == "deferred" {
            // no file at the head (the engine tool failed or stayed busy): no status 2 with a stale file or a client's. The session stays
            // open and the room keeps its log, so the idle close tries again after `close_idle_s` (also after a restart); a copy it sent
            // is kept as its recovery copy, never promoted (S7)
            if let Some((b, seq)) = &copy {
                let _ = self.put_autosave(sid, b, *seq, now);
            }
            let mut tries = 0;
            self.update_session(sid, |r| {
                r.last_activity = now;
                r.final_tries += 1;
                tries = r.final_tries;
            });
            self.audit(
                "coedit.final_deferred",
                json!({"session": crate::audit::sid_ref(sid), "room": room.id, "head": head, "snapshot": snap, "tries": tries}),
            );
            if tries < FINAL_TRIES {
                room.unfinish(sid, self.load_session(sid).is_some_and(|r| r.perms.edit));
                eprintln!(
                    "docserver: coedit: the final copy could not be made at the head (try {tries} of {FINAL_TRIES}); tried again at the idle close"
                );
                return CloseOut {
                    deferred: true,
                    ..CloseOut::quiet()
                };
            }
            // given up (WP12 S7): the host hears status 3 (a save error) instead of waiting for ever, without a url (no file at the head
            // was made by the server; a host that stores a 3's file as a 2's would store a stale one). The room's log (`rooms/*.closed-*`)
            // and the sessions' copies stay on disk for the admin until the retention sweep (`keep_closed_hours`)
            eprintln!(
                "docserver: coedit: the final copy could not be made after {tries} tries; status 3 sent, the log and the copies are kept"
            );
            self.audit(
                "coedit.final_failed",
                json!({"session": crate::audit::sid_ref(sid), "room": room.id, "head": head, "snapshot": snap, "tries": tries}),
            );
            self.update_session(sid, |r| {
                r.closed.get_or_insert(crate::sessions::Closed {
                    at: now,
                    status: 3,
                    notified: false,
                    acked: false,
                });
            });
            self.load_session(sid)
                .and_then(|r| r.closed)
                .ok_or(SessErr::NotFound)
        } else {
            self.close_with_as(sid, bytes.as_deref(), now, how == "headless")
        };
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

    /// The bytes the last close promotes (review M1, M2): the room's snapshot when it is a file holding the whole log; else, with the
    /// engine tool, the snapshot with the log applied, and nothing else: no client's file is final then (WP12 S7), `(None, "deferred")`
    /// when it cannot be made now and the caller keeps the room and tries again later (WP11 4.3). Without the engine tool (an operator
    /// override, warned at start) the newest of the candidates by the seq they hold: the closing editor's copy, the newest save of any
    /// editor of the room, the closing session's recovery copy and the snapshot when it is a file (said so in the audit log when it is
    /// behind the head). `(None, "recovery_copy")`: the close promotes the recovery copy itself.
    fn coedit_final_bytes(
        &self,
        sid: &str,
        room: &Room,
        copy: Option<(Vec<u8>, Option<u64>)>,
        head: u64,
        snap: u64,
    ) -> (Option<Vec<u8>>, &'static str) {
        let engine = self.coedit.headless();
        if head == 0 && engine.is_none() {
            return (None, "none"); // nobody typed
        }
        // the snapshot and the seq it holds, read together (a compaction may have stored a newer one since `snap` was read)
        let (base, snap, model) = match room.snapshot_at() {
            Some((b, s, m)) => (Some(b), s, m),
            None => (None, snap, false),
        };
        // a model snapshot (steps.md 4) is never a file for the host: only the engine tool turns it into one. At head 0 (nobody typed)
        // this is the room's seed, so with the engine tool no recovery copy a client stored is promoted over it (S7)
        if snap == head && !model && base.is_some() {
            return (base, "snapshot");
        }
        if let Some(h) = engine {
            // with the engine tool only a file the server made is final (WP12 S7): a client's copy (the closing copy, a save, the
            // recovery copy, whose seq the client names) skips the step check and the stamping. Nothing at the head now: deferred
            return match base.and_then(|b| self.coedit_headless_file(room, &*h, &b, model, snap)) {
                Some(f) => (Some(f), "headless"),
                None => (None, "deferred"),
            };
        }
        // (seq, rank on a tie, bytes or None for the recovery copy, how)
        let mut best: Option<(u64, u8, Option<Vec<u8>>, &'static str)> = None;
        let mut offer = |c: (u64, u8, Option<Vec<u8>>, &'static str)| {
            if best.as_ref().is_none_or(|b| (c.0, c.1) > (b.0, b.1)) {
                best = Some(c);
            }
        };
        if let Some((b, Some(s))) = copy
            && s <= head
        {
            offer((
                s,
                3,
                Some(b),
                if s == head { "client" } else { "stale_copy" },
            ));
        }
        if let Some((s, by, n)) = room.saved()
            && s <= head
            && let Some(b) = self.read_version(&by, n)
        {
            offer((s, 2, Some(b), "saved"));
        }
        if let Some(a) = self.load_session(sid).and_then(|r| r.autosave) {
            // a copy from before this change has no seq: as old as the snapshot
            offer((
                a.seq.filter(|s| *s <= head).unwrap_or(snap),
                1,
                None,
                "recovery_copy",
            ));
        }
        if !model {
            offer((snap, 0, base, "stale_snapshot"));
        }
        let Some((s, _, bytes, how)) = best else {
            return (None, "stale_snapshot");
        };
        if s < head {
            self.audit(
                "coedit.final_stale",
                json!({"room": room.id, "head": head, "snapshot": snap, "used": how, "seq": s}),
            );
        }
        (bytes, how)
    }

    /// The room's file at its head from the snapshot and the log (the engine tool); None when it fails or is not a sound document.
    fn coedit_headless_file(
        &self,
        room: &Room,
        h: &dyn headless::HeadlessApply,
        base: &[u8],
        model: bool,
        snap: u64,
    ) -> Option<Vec<u8>> {
        // one engine run per room at a time, and a second request at the same head reuses the file (review A1): a flood of saves in
        // one room cannot hold the server's engine slots
        let mut built = room.built.lock().unwrap_or_else(|e| e.into_inner());
        let head = room.head();
        if let Some((at, f)) = built.as_ref()
            && *at == head
        {
            return Some(f.clone());
        }
        let r = self.coedit_headless_run(room, h, base, model, snap);
        *built = r.clone().map(|f| (head, f));
        r
    }

    fn coedit_headless_run(
        &self,
        room: &Room,
        h: &dyn headless::HeadlessApply,
        base: &[u8],
        model: bool,
        snap: u64,
    ) -> Option<Vec<u8>> {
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
                Some(b)
            }
            Ok(_) => {
                eprintln!("docserver: coedit: the headless result is not a sound document");
                None
            }
            Err(e) => {
                eprintln!("docserver: coedit: headless apply failed: {e}");
                None
            }
        }
    }

    /// The file a save in the room stores (review M2, M6): with the engine tool, the room's own file at its head (a client's copy is not
    /// trusted for it, and a copy a little behind the head in a busy room is no longer refused), or a 409 when it cannot be made now
    /// (WP12 S7); else the client's copy, which must not be ahead of the head. Returns the bytes and the seq they hold.
    pub(crate) fn coedit_save_bytes(
        &self,
        room: &Room,
        body: Vec<u8>,
        seq: u64,
    ) -> Result<(Vec<u8>, u64), crate::sessions::SessErr> {
        let head = room.head();
        if seq > head {
            return Err(crate::sessions::SessErr::Conflict(format!(
                "catch up: the room is at seq {head}, the copy at {seq}"
            )));
        }
        if let Some(h) = self.coedit.headless() {
            // with the engine tool only the server's file is stored (WP12 S7): a client's copy would reach the host in the status 6
            // and become a candidate for the room's final file. The editor retries a 409 a few times, then shows the error
            return room
                .snapshot_at()
                .and_then(|(base, snap, model)| {
                    Some((
                        self.coedit_headless_file(room, &*h, &base, model, snap)?,
                        head.max(snap),
                    ))
                })
                .ok_or_else(|| {
                    crate::sessions::SessErr::Conflict(
                        "the server cannot build the document now; save again in a moment".into(),
                    )
                });
        }
        Ok((body, seq))
    }

    /// The idle close of a session that joined a room: true when it was handled here. An editing session, or any other once the room is
    /// drained.
    pub(crate) fn coedit_idle(self: &Arc<Self>, sid: &str, at: u64) -> bool {
        let Some(rec) = self.load_session(sid) else {
            return false;
        };
        if rec.room.is_none()
            || rec.closed.is_some()
            || at < rec.last_activity.saturating_add(self.close_idle_s)
        {
            return false;
        }
        // a comment or review session only when its room has nobody left to finish it (review L2): a tab that died, or a final file
        // deferred at its close (WP12 S7), would otherwise never reach the host
        if !rec.perms.edit
            && !rec
                .room
                .as_deref()
                .and_then(|id| self.coedit_find(id))
                .is_some_and(|r| r.drained())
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
        let _one = room.built.lock().unwrap_or_else(|e| e.into_inner()); // one engine run per room (review A1)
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

/// The engine layer's step check and stamping (PLAN 10.2, WP8), the server's default: a payload must be a group every replica can
/// read (`docs_coedit::decode`: one unreadable group would leave the editors and the headless apply out of step, review H1), may not
/// plant passthrough parts (a macro project in a .docm, for one), must fit the session's level (`docs_coedit::policy`), and has its
/// comment and revision authors and dates stamped from the session and the server's clock.
pub struct DocsPolicy;

impl StepPolicy for DocsPolicy {
    fn admit(
        &self,
        who: &room::Who,
        known: room::Known,
        steps: &serde_json::value::RawValue,
    ) -> Result<room::Stamped, &'static str> {
        let w = docs_coedit::policy::Who {
            level: who.perms.level(),
            slot: who.slot,
            name: &who.name,
            now_ms: who.now_ms,
        };
        let a = docs_coedit::policy::admit(&w, known, steps.get().as_bytes())?;
        let payload = match a.payload {
            Some(b) => Some(
                serde_json::value::RawValue::from_string(
                    String::from_utf8(b).map_err(|_| "bad_steps")?,
                )
                .map_err(|_| "bad_steps")?,
            ),
            None => None,
        };
        Ok(room::Stamped {
            payload,
            records: a.records,
            removed: a.removed,
        })
    }
}
