//! Co-editing in the document server (PLAN phase 9, WP4 and WP5): rooms keyed by (provider, `document.key`), the live channel, and the
//! ONLYOFFICE callback sequence of a room. `room` is the sequencer and its log, `live` the WebSocket and long-poll routes, `headless`
//! the engine subprocess for the final copy.
//!
//! Who closes what. A session joins a room with its first `hello`. Its connection may come and go (`leave`: status 1 with the editors that
//! remain); the session itself ends with the close request or the idle close (`coedit_close`): a session that is not the last editing one
//! closes quietly, the last one makes the final copy (its own, when it holds the whole log, else the snapshot with the log applied
//! headless), sends status 2 (or 4), and the room is set aside.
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
use std::sync::{Arc, Mutex};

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
    create: Mutex<()>,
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
            policy: Mutex::new(Arc::new(room::EditOnly)),
            create: Mutex::new(()),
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
}

/// The room id of a provider's key: 32 hex characters, so the key's text never names a folder.
pub fn room_id(provider: &str, key: &str) -> String {
    sha256_hex(format!("{provider}\0{key}").as_bytes())[..32].to_string()
}

/// `w:documentProtection` with enforcement on (Restrict Editing): the document guards itself, so only one editor may type (PLAN 10.3).
fn protected(bytes: &[u8]) -> bool {
    use std::io::Read;
    let Ok(mut z) = zip::ZipArchive::new(std::io::Cursor::new(bytes)) else {
        return false;
    };
    let Ok(f) = z.by_name("word/settings.xml") else {
        return false;
    };
    let mut s = String::new();
    let _ = f.take(1 << 20).read_to_string(&mut s);
    s.find("<w:documentProtection").is_some_and(|i| {
        let tag = &s[i..s[i..].find('>').map_or(s.len(), |e| i + e)];
        [
            "w:enforcement=\"1\"",
            "w:enforcement=\"true\"",
            "w:enforcement=\"on\"",
        ]
        .iter()
        .any(|p| tag.contains(p))
    })
}

pub struct CloseOut {
    pub status: Option<u8>,
    pub callback: Option<Cb>,
    pub deferred: bool,
}

impl Docserver {
    /// Co-editing is on and this session's file type takes part.
    pub fn coedit_for(&self, rec: &SessionRecord) -> bool {
        self.coedit.cfg.on && self.coedit.cfg.types.contains(&rec.file_type)
    }

    /// The room `id`: in memory, else rebuilt from disk (a restart). A set-aside room is gone.
    pub(crate) fn coedit_find(&self, id: &str) -> Option<Arc<Room>> {
        if !valid_sid(id) {
            return None;
        }
        let mut m = self.coedit.rooms();
        if let Some(r) = m.get(id) {
            if !r.retired() {
                return Some(r.clone());
            }
            m.remove(id);
        }
        let r = Room::open(
            &self.data_dir,
            id,
            self.coedit.cfg.limits.clone(),
            self.at_rest.clone(),
            self.coedit.policy(),
        )?;
        let (prov, key) = (r.provider(), r.key());
        let sids = std::fs::read_dir(self.data_dir.join("sessions"))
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
            });
        r.add_sessions(sids.collect::<Vec<_>>());
        m.insert(id.into(), r.clone());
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
        let _g = self.coedit.create.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(r) = self.coedit_find(&id) {
            return Ok(Some(r)); // lost a race with another first joiner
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

    /// For the document route: the live room's snapshot and the seq it holds, when this key has a room.
    pub(crate) fn coedit_document(
        &self,
        rec: &SessionRecord,
    ) -> Result<Option<(Vec<u8>, u64)>, SessErr> {
        if !self.coedit_for(rec) {
            return Ok(None);
        }
        let Some(r) = self.coedit_room(rec, false)? else {
            return Ok(None);
        };
        Ok(r.snapshot().map(|b| (b, r.snap_seq())))
    }

    /// The room `rec` is a member of right now, for a save or autosave tagged with a seq.
    pub(crate) fn coedit_room_of(&self, rec: &SessionRecord) -> Option<Arc<Room>> {
        let r = self.coedit_find(rec.room.as_deref()?)?;
        r.is_member(&rec.sid).then_some(r)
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
            .ok()
            .flatten()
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
        self.audit("coedit.join", json!({"session": crate::audit::sid_ref(&rec.sid), "room": room.id, "edit": j.edit, "client": j.slot}));
        Ok((room, j))
    }

    /// Status 1 for a join (an editor only). A separate step: the host may answer slowly, and the editor must not wait for it.
    pub(crate) fn coedit_announce(&self, rec: &SessionRecord, j: &Joined) {
        if j.edit {
            self.callback_room(rec, 1, &j.users, vec![json!({"type": 1, "userid": rec.user_id})]);
        }
    }

    /// The connection of `sid` ended. Status 1 tells the provider who is left, when somebody is.
    pub(crate) fn coedit_left(&self, rec: &SessionRecord, room: &Room, now: u64) {
        let l = room.leave(&rec.sid, now);
        if l.was_member && l.was_editor && !l.users.is_empty() {
            self.callback_room(rec, 1, &l.users, vec![json!({"type": 0, "userid": l.user})]);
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

    /// The close of a session that joined a room (the close request, or the idle close with `defer` None). None when the session is not
    /// in a live room: the ordinary close then applies. `copy` is the editor's final copy with the seq it holds.
    pub(crate) fn coedit_close(
        &self,
        sid: &str,
        copy: Option<(Vec<u8>, Option<u64>)>,
        now: u64,
        defer: Option<&Arc<Docserver>>,
    ) -> Option<CloseOut> {
        let rec = self.load_session(sid).filter(|r| r.closed.is_none())?;
        let room = self.coedit_find(rec.room.as_deref()?)?;
        let (was_editing, remaining) = room.close_session(sid);
        let left = room.leave(sid, now);
        let quiet = CloseOut {
            status: None,
            callback: None,
            deferred: false,
        };
        if !was_editing {
            self.coedit_quiet_close(sid, now);
            return Some(quiet);
        }
        if remaining > 0 {
            self.coedit_quiet_close(sid, now);
            let cb = (left.was_member && left.was_editor && !left.users.is_empty()).then(|| {
                self.callback_room(
                    &rec,
                    1,
                    &left.users,
                    vec![json!({"type": 0, "userid": left.user})],
                )
            });
            return Some(CloseOut {
                callback: cb,
                ..quiet
            });
        }
        match defer {
            Some(ds) if self.coedit.cfg.grace_s > 0 => {
                let (ds, room, sid, epoch) = (
                    ds.clone(),
                    room.clone(),
                    sid.to_string(),
                    room.begin_closing(),
                );
                let grace = self.coedit.cfg.grace_s;
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(grace));
                    ds.coedit_finish(&sid, &room, Some(epoch), copy, convert_api::jwt::now());
                });
                Some(CloseOut {
                    deferred: true,
                    ..quiet
                })
            }
            _ => Some(self.coedit_finish(sid, &room, None, copy, now)),
        }
    }

    /// The last editor is gone: the final copy, status 2 or 4, the room set aside. With `epoch` the finish is cancelled when somebody joined
    /// in the meantime (the reload that came back); the session then closes quietly.
    pub(crate) fn coedit_finish(
        &self,
        sid: &str,
        room: &Arc<Room>,
        epoch: Option<u64>,
        copy: Option<(Vec<u8>, Option<u64>)>,
        now: u64,
    ) -> CloseOut {
        if epoch.is_some_and(|g| room.epoch() != g)
            || room.members() > 0
            || !room.edit_sessions().is_empty()
        {
            self.coedit_quiet_close(sid, now);
            return CloseOut {
                status: None,
                callback: None,
                deferred: false,
            };
        }
        let (head, snap) = (room.head(), room.snap_seq());
        let (bytes, how) = match copy {
            Some((b, Some(s))) if s == head => (Some(b), "client"),
            c => self.coedit_final_bytes(room, c, head, snap),
        };
        let r = self.close_with(sid, bytes.as_deref(), now);
        let status = r.as_ref().ok().map(|c| c.status);
        self.audit("close", json!({"session": crate::audit::sid_ref(sid), "status": status, "room": room.id, "head": head, "final_copy": how}));
        let cb = self.callback_closed(sid);
        self.coedit.rooms().remove(&room.id);
        room.retire(now);
        CloseOut {
            status,
            callback: cb,
            deferred: false,
        }
    }

    /// The bytes the last close promotes: the room's snapshot when it holds the whole log, else the snapshot with the log applied by the
    /// engine tool, else the newest copy there is (said so in the audit log).
    fn coedit_final_bytes(
        &self,
        room: &Room,
        copy: Option<(Vec<u8>, Option<u64>)>,
        head: u64,
        snap: u64,
    ) -> (Option<Vec<u8>>, &'static str) {
        if head == 0 {
            return (None, "none"); // nobody typed
        }
        let base = room.snapshot();
        if snap == head {
            return (base, "snapshot");
        }
        if let (Some(h), Some(base)) = (self.coedit.headless(), &base) {
            match h.apply(&room.file_type(), base, &room.steps_after(snap)) {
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
            Some((b, Some(s))) if s > snap => (Some(b), "stale_copy"),
            _ => (base, "stale_snapshot"),
        }
    }

    /// The idle close of a session that joined a room: true when it was handled here.
    pub(crate) fn coedit_idle(&self, sid: &str, at: u64) -> bool {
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
        self.coedit_close(sid, None, at, None).is_some()
    }

    /// Long-poll members that stopped asking are gone; retired rooms leave the table.
    pub fn coedit_reap(&self, now: u64) {
        let rooms: Vec<Arc<Room>> = self.coedit.rooms().values().cloned().collect();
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
                .and_then(|(_, t)| t.parse::<u64>().ok())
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
