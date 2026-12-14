//! A room: one document being co-edited (PLAN phase 9, 6.1-6.3). The room is the sequencer of approach B: it puts every accepted group
//! of steps in one order (`seq`), stores the order in an append-only log, and tells every member. It never looks inside `steps`: the
//! payload is the engine layer's (`docs/phase9/steps.md`), opaque bytes here, kept and relayed exactly as sent.
//!
//! Acceptance rule (the ProseMirror-collab rule, as in the spike): a submission is taken only when its `base` is the current head. A
//! client that is behind has already been sent what it misses; it rebases its unsent steps on it and sends again. The server never
//! transforms.
//!
//! Disk (`<data_dir>/rooms/<id>/`): `room.json` (meta), `snapshot.bin` (the document at `snap_seq`), `steps.log` (frames: a u32 LE length,
//! then the record as JSON; sealed per record when encryption at rest is on). A record is acknowledged and relayed only after its frame
//! is synced; syncs are batched (`fsync_ms` or `fsync_batch` records, whichever first). A torn last frame (a crash) is cut at recovery.
use crate::atrest::AtRest;
use crate::sessions::Perms;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

pub const PROTOCOL: u32 = 1;
const MAX_QUEUE: usize = 20_000;

/// The envelope of one accepted group: who, when, where in the order. `steps` is the engine's payload, untouched.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Record {
    pub seq: u64,
    /// the sender's slot in this room (stable per session, never reused: the high bits of the ids it allocates, D8)
    pub client: u32,
    /// the sender's own counter, for a resend after a reconnect
    pub cseq: u64,
    /// the head the sender based the group on
    pub base: u64,
    /// stamped by the server from the session, never from the client (PLAN 10.2)
    pub user: String,
    pub name: String,
    /// server time, milliseconds
    pub ts: u64,
    pub steps: Box<RawValue>,
}

/// The limits of one room (config keys `coedit_*`).
#[derive(Clone, Debug)]
pub struct Limits {
    pub max_users: usize,
    pub max_step_bytes: usize,
    pub max_msgs_per_s: u32,
    pub max_log_bytes: u64,
    pub fsync_ms: u64,
    pub fsync_batch: usize,
}

/// Decides, from the session's permissions, whether a payload may be sequenced (PLAN 10.2). The server holds no engine, so it cannot read
/// step kinds itself: the engine layer supplies this check (comment and review sessions need it); the default admits edit sessions only.
pub trait StepPolicy: Send + Sync {
    fn admit(&self, perms: &Perms, user: &str, steps: &RawValue) -> Result<(), &'static str>;
}

pub struct EditOnly;

impl StepPolicy for EditOnly {
    fn admit(&self, perms: &Perms, _user: &str, _steps: &RawValue) -> Result<(), &'static str> {
        if perms.edit { Ok(()) } else { Err("read_only") }
    }
}

/// A queue of server-to-client messages with a cursor, shared by the WebSocket task and the long-poll route.
#[derive(Default)]
pub struct Outbox {
    q: Mutex<(u64, VecDeque<String>)>,
    pub notify: Notify,
    closed: AtomicBool,
}

impl Outbox {
    fn lock(&self) -> MutexGuard<'_, (u64, VecDeque<String>)> {
        self.q.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn push(&self, m: String) {
        let mut g = self.lock();
        g.1.push_back(m);
        // a consumer that stopped reading is cut off; it resyncs from its own `seq` when it comes back
        if g.1.len() > MAX_QUEUE {
            self.closed.store(true, Ordering::SeqCst);
        }
        drop(g);
        self.notify.notify_one();
    }
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.notify.notify_one();
    }
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
    /// Drops what the consumer has (messages before `since`), returns the rest and the cursor to pass next time.
    pub fn take(&self, since: u64) -> (Vec<String>, u64) {
        let mut g = self.lock();
        while g.0 < since && g.1.pop_front().is_some() {
            g.0 += 1;
        }
        let next = g.0 + g.1.len() as u64;
        (g.1.iter().cloned().collect(), next)
    }
}

pub struct Member {
    pub sid: String,
    pub slot: u32,
    pub user: String,
    pub name: String,
    pub perms: Perms,
    /// may send steps: an edit session, and not a later joiner of a protected document
    pub edit: bool,
    pub out: Arc<Outbox>,
    pub poll: bool,
    pub token_exp: u64,
    pub last_seen: u64,
    presence: Option<Box<RawValue>>,
    pres_ms: u64,
    win: (u64, u32),
    sent_upto: u64,
    order: u64,
}

pub struct JoinReq {
    pub sid: String,
    pub user: String,
    pub name: String,
    pub perms: Perms,
    /// the client holds the document with the log applied up to this seq
    pub seq: u64,
    pub out: Arc<Outbox>,
    pub poll: bool,
    pub token_exp: u64,
    pub now: u64,
}

pub struct Joined {
    pub slot: u32,
    pub edit: bool,
    /// the user ids of the connected editors, this one included
    pub users: Vec<String>,
}

pub struct Left {
    pub was_member: bool,
    pub was_editor: bool,
    pub user: String,
    pub users: Vec<String>,
    /// edit sessions still open in the room (connected or not)
    pub sessions_left: usize,
    /// no member is connected any more
    pub emptied: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refuse {
    Reason(&'static str),
    /// stale base: the member is told the head and resends after rebasing
    Stale(u64),
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
struct Meta {
    v: u32,
    provider: String,
    key: String,
    file_type: String,
    snap_seq: u64,
    next_slot: u32,
    slots: BTreeMap<String, u32>,
    protected_owner: Option<String>,
    created: u64,
}

struct State {
    meta: Meta,
    recs: Vec<Arc<Record>>,
    synced: u64,
    log_bytes: u64,
    last: HashMap<u32, (u64, u64)>,
    members: HashMap<String, Member>,
    sessions: BTreeSet<String>,
    keeper: Option<String>,
    order: u64,
    epoch: u64,
    empty_since: Option<u64>,
    retired: bool,
    failed: bool,
}

enum Job {
    Rec(Arc<Record>, Vec<u8>),
    Close(mpsc::Sender<()>),
}

pub struct Room {
    pub id: String,
    dir: PathBuf,
    lim: Limits,
    at_rest: Option<Arc<AtRest>>,
    policy: Arc<dyn StepPolicy>,
    st: Mutex<State>,
    tx: mpsc::Sender<Job>,
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn put(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)
}

fn rec_json(r: &Record) -> String {
    serde_json::to_string(r).unwrap_or_default()
}

/// A message `{"t": t, ...fields}`; `fields` is a JSON object body without braces, or empty.
fn msg(t: &str, fields: &str) -> String {
    if fields.is_empty() {
        format!("{{\"t\":\"{t}\"}}")
    } else {
        format!("{{\"t\":\"{t}\",{fields}}}")
    }
}

impl Room {
    fn st(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn seal_name(&self, what: &str) -> String {
        format!("rooms/{}/{what}", self.id)
    }

    fn seal(&self, what: &str, b: &[u8]) -> std::io::Result<Vec<u8>> {
        match &self.at_rest {
            None => Ok(b.to_vec()),
            Some(k) => k.seal(&self.seal_name(what), b),
        }
    }

    fn open_sealed(&self, what: &str, b: &[u8]) -> std::io::Result<Vec<u8>> {
        match &self.at_rest {
            None => Ok(b.to_vec()),
            Some(k) => k.open(&self.seal_name(what), b),
        }
    }

    fn persist(&self, s: &State) {
        let b = serde_json::to_vec_pretty(&s.meta).unwrap_or_default();
        match self
            .seal("room.json", &b)
            .and_then(|b| put(&self.dir.join("room.json"), &b))
        {
            Ok(()) => {}
            Err(e) => eprintln!("docserver: coedit: room.json could not be written: {e}"),
        }
    }

    /// A new room holding `snapshot` as the document at seq 0.
    #[allow(clippy::too_many_arguments)]
    pub fn create(
        data_dir: &Path,
        id: &str,
        provider: &str,
        key: &str,
        file_type: &str,
        snapshot: &[u8],
        protected_owner: Option<String>,
        lim: Limits,
        at_rest: Option<Arc<AtRest>>,
        policy: Arc<dyn StepPolicy>,
        now: u64,
    ) -> std::io::Result<Arc<Room>> {
        let dir = data_dir.join("rooms").join(id);
        std::fs::create_dir_all(&dir)?;
        let meta = Meta {
            v: 1,
            provider: provider.into(),
            key: key.into(),
            file_type: file_type.into(),
            next_slot: 1,
            protected_owner,
            created: now,
            ..Meta::default()
        };
        let st = State::new(meta, vec![]);
        Room::start(dir, id, lim, at_rest, policy, st, Some(snapshot))
    }

    /// Rebuilds a room from disk: the meta, the snapshot is read on demand, the log is read to its last whole frame (a torn tail from a
    /// crash is cut off). None when there is no room under `id`, or it does not open.
    pub fn open(
        data_dir: &Path,
        id: &str,
        lim: Limits,
        at_rest: Option<Arc<AtRest>>,
        policy: Arc<dyn StepPolicy>,
    ) -> Option<Arc<Room>> {
        let dir = data_dir.join("rooms").join(id);
        let probe = Room::shell(
            dir.clone(),
            id,
            lim.clone(),
            at_rest.clone(),
            policy.clone(),
        );
        let meta: Meta = serde_json::from_slice(
            &probe
                .open_sealed("room.json", &std::fs::read(dir.join("room.json")).ok()?)
                .ok()?,
        )
        .ok()?;
        let (recs, valid) = probe.read_log(&dir.join("steps.log"));
        if let Ok(f) = std::fs::OpenOptions::new()
            .write(true)
            .open(dir.join("steps.log"))
        {
            let _ = f.set_len(valid); // cut a torn tail so appends stay aligned
        }
        let st = State::new(meta, recs);
        Room::start(dir, id, lim, at_rest, policy, st, None).ok()
    }

    fn shell(
        dir: PathBuf,
        id: &str,
        lim: Limits,
        at_rest: Option<Arc<AtRest>>,
        policy: Arc<dyn StepPolicy>,
    ) -> Room {
        let (tx, _rx) = mpsc::channel();
        Room {
            id: id.into(),
            dir,
            lim,
            at_rest,
            policy,
            st: Mutex::new(State::new(Meta::default(), vec![])),
            tx,
        }
    }

    fn read_log(&self, path: &Path) -> (Vec<Arc<Record>>, u64) {
        let Ok(b) = std::fs::read(path) else {
            return (vec![], 0);
        };
        let (mut recs, mut at) = (Vec::<Arc<Record>>::new(), 0usize);
        while at + 4 <= b.len() {
            let n = u32::from_le_bytes(b[at..at + 4].try_into().expect("4 bytes")) as usize;
            if at + 4 + n > b.len() {
                break;
            }
            let seq = recs.len() as u64 + 1;
            let Some(r) = self
                .open_sealed(&format!("steps.log#{seq}"), &b[at + 4..at + 4 + n])
                .ok()
                .and_then(|p| serde_json::from_slice::<Record>(&p).ok())
                .filter(|r| r.seq == seq)
            else {
                break;
            };
            recs.push(Arc::new(r));
            at += 4 + n;
        }
        (recs, at as u64)
    }

    fn start(
        dir: PathBuf,
        id: &str,
        lim: Limits,
        at_rest: Option<Arc<AtRest>>,
        policy: Arc<dyn StepPolicy>,
        st: State,
        snapshot: Option<&[u8]>,
    ) -> std::io::Result<Arc<Room>> {
        let (tx, rx) = mpsc::channel();
        let room = Arc::new(Room {
            id: id.into(),
            dir: dir.clone(),
            lim,
            at_rest,
            policy,
            st: Mutex::new(st),
            tx,
        });
        if let Some(s) = snapshot {
            put(&dir.join("snapshot.bin"), &room.seal("snapshot.bin", s)?)?;
            room.persist(&room.st());
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("steps.log"))?;
        let weak = Arc::downgrade(&room);
        std::thread::Builder::new()
            .name("coedit-log".into())
            .spawn(move || writer(rx, weak, file))?;
        Ok(room)
    }

    pub fn provider(&self) -> String {
        self.st().meta.provider.clone()
    }
    pub fn key(&self) -> String {
        self.st().meta.key.clone()
    }
    pub fn file_type(&self) -> String {
        self.st().meta.file_type.clone()
    }
    pub fn head(&self) -> u64 {
        self.st().recs.len() as u64
    }
    pub fn snap_seq(&self) -> u64 {
        self.st().meta.snap_seq
    }
    pub fn protected(&self) -> bool {
        self.st().meta.protected_owner.is_some()
    }
    pub fn retired(&self) -> bool {
        self.st().retired
    }
    pub fn members(&self) -> usize {
        self.st().members.len()
    }
    pub fn epoch(&self) -> u64 {
        self.st().epoch
    }
    pub fn edit_sessions(&self) -> Vec<String> {
        self.st().sessions.iter().cloned().collect()
    }
    pub fn add_sessions(&self, sids: impl IntoIterator<Item = String>) {
        self.st().sessions.extend(sids);
    }
    pub fn has_session(&self, sid: &str) -> bool {
        self.st().sessions.contains(sid)
    }
    pub fn is_member(&self, sid: &str) -> bool {
        self.st().members.contains_key(sid)
    }
    pub fn empty_since(&self) -> Option<u64> {
        self.st().empty_since
    }

    pub fn snapshot(&self) -> Option<Vec<u8>> {
        self.open_sealed(
            "snapshot.bin",
            &std::fs::read(self.dir.join("snapshot.bin")).ok()?,
        )
        .ok()
    }

    /// The `steps` payloads of seq `from + 1` to the head, in order (for the headless apply).
    pub fn steps_after(&self, from: u64) -> Vec<Box<RawValue>> {
        self.st()
            .recs
            .iter()
            .filter(|r| r.seq > from)
            .map(|r| r.steps.clone())
            .collect()
    }

    /// The groups of the log after `from`, as stored.
    pub fn records_after(&self, from: u64) -> Vec<Arc<Record>> {
        self.st()
            .recs
            .iter()
            .filter(|r| r.seq > from)
            .cloned()
            .collect()
    }

    fn editors(s: &State) -> Vec<String> {
        let mut v: Vec<String> = s
            .members
            .values()
            .filter(|m| m.edit)
            .map(|m| m.user.clone())
            .collect();
        v.sort();
        v.dedup();
        v
    }

    fn peer_json(m: &Member) -> String {
        let p = m.presence.as_ref().map_or("null", |p| p.get());
        format!(
            "{{\"client\":{},\"user\":{},\"name\":{},\"edit\":{},\"presence\":{p}}}",
            m.slot,
            serde_json::to_string(&m.user).unwrap_or_default(),
            serde_json::to_string(&m.name).unwrap_or_default(),
            m.edit
        )
    }

    fn broadcast(s: &State, except: Option<&str>, m: &str) {
        for (sid, mem) in &s.members {
            if Some(sid.as_str()) != except {
                mem.out.push(m.to_string());
            }
        }
    }

    fn elect(s: &mut State) {
        if s.keeper
            .as_ref()
            .is_some_and(|k| s.members.get(k).is_some_and(|m| m.edit))
        {
            return;
        }
        let next = s
            .members
            .values()
            .filter(|m| m.edit)
            .min_by_key(|m| m.order)
            .map(|m| (m.sid.clone(), m.slot));
        s.keeper = next.as_ref().map(|n| n.0.clone());
        if let Some((_, slot)) = next {
            Self::broadcast(s, None, &msg("keeper", &format!("\"client\":{slot}")));
        }
    }

    /// Adds a member (or replaces the same session's earlier connection) and queues its `welcome`: the room's state, the peers, and the
    /// log after `seq` (what is synced; the rest follows as it syncs).
    pub fn join(&self, r: JoinReq) -> Result<Joined, &'static str> {
        let mut s = self.st();
        if s.retired || s.failed {
            return Err("room_closed");
        }
        let head = s.recs.len() as u64;
        if r.seq > head {
            return Err("bad_seq");
        }
        if !s.members.contains_key(&r.sid) && s.members.len() >= self.lim.max_users {
            return Err("room_full");
        }
        let slot = match s.meta.slots.get(&r.sid) {
            Some(n) => *n,
            None => {
                let n = s.meta.next_slot;
                s.meta.next_slot += 1;
                s.meta.slots.insert(r.sid.clone(), n);
                self.persist(&s);
                n
            }
        };
        if s.meta.protected_owner.as_deref() == Some("") && r.perms.edit {
            // a protected document was opened first by a viewer: the first editor to come holds the edit
            s.meta.protected_owner = Some(r.sid.clone());
            self.persist(&s);
        }
        let owner_ok = s.meta.protected_owner.as_ref().is_none_or(|o| *o == r.sid);
        let edit = r.perms.edit && owner_ok;
        if let Some(old) = s.members.remove(&r.sid) {
            old.out.push(msg("replaced", ""));
            old.out.close();
        }
        if edit {
            s.sessions.insert(r.sid.clone());
        }
        s.order += 1;
        let synced = s.synced;
        let m = Member {
            sid: r.sid.clone(),
            slot,
            user: r.user.clone(),
            name: r.name.clone(),
            perms: r.perms.clone(),
            edit,
            out: r.out.clone(),
            poll: r.poll,
            token_exp: r.token_exp,
            last_seen: r.now,
            presence: None,
            pres_ms: 0,
            win: (0, 0),
            sent_upto: synced,
            order: s.order,
        };
        let peers: Vec<String> = s.members.values().map(Self::peer_json).collect();
        let tail: Vec<String> = s
            .recs
            .iter()
            .skip(r.seq as usize)
            .take((synced.saturating_sub(r.seq)) as usize)
            .map(|x| rec_json(x))
            .collect();
        let reason = if r.perms.edit && !edit {
            "protected"
        } else {
            ""
        };
        let w = format!(
            "\"protocol\":{PROTOCOL},\"room\":\"{}\",\"client\":{slot},\"head\":{synced},\"snapshot\":{},\"edit\":{edit},\"reason\":\"{reason}\",\"peers\":[{}],\"records\":[{}]",
            self.id,
            s.meta.snap_seq,
            peers.join(","),
            tail.join(",")
        );
        m.out.push(msg("welcome", &w));
        let joined = msg("joined", &format!("\"peer\":{}", Self::peer_json(&m)));
        s.members.insert(r.sid.clone(), m);
        Self::broadcast(&s, Some(&r.sid), &joined);
        Self::elect(&mut s);
        if let Some(k) = s
            .keeper
            .as_ref()
            .and_then(|k| s.members.get(k))
            .map(|k| k.slot)
            && k == slot
        {
            s.members[&r.sid]
                .out
                .push(msg("keeper", &format!("\"client\":{slot}")));
        }
        s.empty_since = None;
        s.epoch += 1;
        let users = Self::editors(&s);
        Ok(Joined { slot, edit, users })
    }

    /// The connection of `sid` is gone (the session stays in the room until it is closed).
    pub fn leave(&self, sid: &str, now: u64) -> Left {
        let mut s = self.st();
        let Some(m) = s.members.remove(sid) else {
            return Left {
                was_member: false,
                was_editor: false,
                user: String::new(),
                users: Self::editors(&s),
                sessions_left: s.sessions.len(),
                emptied: s.members.is_empty(),
            };
        };
        m.out.close();
        Self::broadcast(&s, None, &msg("left", &format!("\"client\":{}", m.slot)));
        Self::elect(&mut s);
        let emptied = s.members.is_empty();
        if emptied {
            s.empty_since = Some(now);
        }
        Left {
            was_member: true,
            was_editor: m.edit,
            user: m.user,
            users: Self::editors(&s),
            sessions_left: s.sessions.len(),
            emptied,
        }
    }

    /// The session is closed: it is no longer an editing session of the room. Returns how many remain.
    pub fn close_session(&self, sid: &str) -> (bool, usize) {
        let mut s = self.st();
        let was = s.sessions.remove(sid);
        (was, s.sessions.len())
    }

    /// Starts the last-leave grace; the returned token is valid while nobody joins.
    pub fn begin_closing(&self) -> u64 {
        let mut s = self.st();
        s.epoch += 1;
        s.epoch
    }

    pub fn presence(&self, sid: &str, data: Box<RawValue>, now: u64) {
        let mut s = self.st();
        let Some(m) = s.members.get_mut(sid) else {
            return;
        };
        if now.saturating_sub(m.pres_ms) < 50 {
            return; // 20 per second at most; a client sends about 10
        }
        m.pres_ms = now;
        let slot = m.slot;
        m.presence = Some(data.clone());
        let line = format!(
            "{{\"t\":\"presence\",\"client\":{slot},\"data\":{}}}",
            data.get()
        );
        Self::broadcast(&s, Some(sid), &line);
    }

    /// One group of steps from `sid`. Ok means taken in (its ack follows after the sync) or dropped as a repeat; a `Refuse` is answered to
    /// the member by the caller.
    pub fn submit(
        &self,
        sid: &str,
        base: u64,
        cseq: u64,
        steps: Box<RawValue>,
        now: u64,
    ) -> Result<(), Refuse> {
        let mut s = self.st();
        if s.retired || s.failed {
            return Err(Refuse::Reason("room_closed"));
        }
        let head = s.recs.len() as u64;
        let protected = s.meta.protected_owner.is_some();
        let Some(m) = s.members.get_mut(sid) else {
            return Err(Refuse::Reason("not_joined"));
        };
        if !m.edit {
            return Err(Refuse::Reason(if protected && m.perms.edit {
                "protected"
            } else {
                "read_only"
            }));
        }
        let win = now / 1000;
        if m.win.0 != win {
            m.win = (win, 0);
        }
        m.win.1 += 1;
        if m.win.1 > self.lim.max_msgs_per_s {
            return Err(Refuse::Reason("rate"));
        }
        if steps.get().len() > self.lim.max_step_bytes {
            return Err(Refuse::Reason("too_large"));
        }
        if let Err(why) = self.policy.admit(&m.perms, &m.user, &steps) {
            return Err(Refuse::Reason(why));
        }
        let (slot, user, name) = (m.slot, m.user.clone(), m.name.clone());
        if let Some(&(c, q)) = s.last.get(&slot)
            && cseq <= c
        {
            // a resend after a reconnect: the group is already in the log
            if cseq == c {
                let m = &s.members[sid];
                m.out
                    .push(msg("ack", &format!("\"seq\":{q},\"cseq\":{cseq}")));
            }
            return Ok(());
        }
        if base != head {
            let m = &s.members[sid];
            m.out
                .push(msg("reject", &format!("\"head\":{head},\"cseq\":{cseq}")));
            return Ok(());
        }
        let rec = Record {
            seq: head + 1,
            client: slot,
            cseq,
            base,
            user,
            name,
            ts: now,
            steps,
        };
        let json = serde_json::to_vec(&rec).map_err(|_| Refuse::Reason("bad_steps"))?;
        let framed = self
            .seal(&format!("steps.log#{}", rec.seq), &json)
            .map_err(|_| Refuse::Reason("storage"))?;
        if s.log_bytes + framed.len() as u64 + 4 > self.lim.max_log_bytes {
            return Err(Refuse::Reason("log_full"));
        }
        let mut frame = (framed.len() as u32).to_le_bytes().to_vec();
        frame.extend_from_slice(&framed);
        s.log_bytes += frame.len() as u64;
        s.last.insert(slot, (cseq, rec.seq));
        let rec = Arc::new(rec);
        s.recs.push(rec.clone());
        let _ = self.tx.send(Job::Rec(rec, frame));
        Ok(())
    }

    /// Called by the log writer once `batch` is on disk: acks the senders and relays to the others.
    fn delivered(&self, batch: &[Arc<Record>]) {
        let mut s = self.st();
        let Some(last) = batch.last() else { return };
        s.synced = last.seq;
        let lines: Vec<(u64, u32, u64, String)> = batch
            .iter()
            .map(|r| (r.seq, r.client, r.cseq, rec_json(r)))
            .collect();
        for m in s.members.values_mut() {
            let mut remote = vec![];
            for (seq, client, cseq, json) in &lines {
                if *seq <= m.sent_upto {
                    continue;
                }
                if *client == m.slot {
                    m.out
                        .push(msg("ack", &format!("\"seq\":{seq},\"cseq\":{cseq}")));
                } else {
                    remote.push(json.as_str());
                }
            }
            m.sent_upto = last.seq;
            if !remote.is_empty() {
                m.out.push(msg(
                    "remote",
                    &format!("\"records\":[{}]", remote.join(",")),
                ));
            }
        }
    }

    fn storage_failed(&self) {
        let mut s = self.st();
        s.failed = true;
        for m in s.members.values() {
            m.out.push(msg("refused", "\"reason\":\"storage\""));
            m.out.close();
        }
    }

    /// Stores `bytes` as the room's snapshot at `seq` (a client's copy, checked by the caller). False when it is not newer than the stored
    /// one or names a seq the log has not reached.
    pub fn set_snapshot(&self, seq: u64, bytes: &[u8]) -> bool {
        let mut s = self.st();
        if seq <= s.meta.snap_seq || seq > s.recs.len() as u64 || s.retired {
            return false;
        }
        let ok = self
            .seal("snapshot.bin", bytes)
            .and_then(|b| put(&self.dir.join("snapshot.bin"), &b))
            .is_ok();
        if ok {
            s.meta.snap_seq = seq;
            self.persist(&s);
            Self::broadcast(&s, None, &msg("snapshot", &format!("\"seq\":{seq}")));
        }
        ok
    }

    /// Ends the room: the log writer closes its file, every member is told, and the folder is renamed `<id>.closed-<now>` (the retention
    /// sweep deletes it later).
    pub fn retire(&self, now: u64) {
        {
            let mut s = self.st();
            if s.retired {
                return;
            }
            s.retired = true;
            for m in s.members.values() {
                m.out.push(msg("closed", ""));
                m.out.close();
            }
            s.members.clear();
        }
        let (tx, rx) = mpsc::channel();
        if self.tx.send(Job::Close(tx)).is_ok() {
            let _ = rx.recv_timeout(Duration::from_secs(30));
        }
        let to = self.dir.with_file_name(format!("{}.closed-{now}", self.id));
        if let Err(e) = std::fs::rename(&self.dir, &to) {
            eprintln!("docserver: coedit: a finished room could not be set aside: {e}");
        }
    }

    /// Poll members that stopped polling for `idle_s` seconds are gone.
    pub fn stale_pollers(&self, now: u64, idle_s: u64) -> Vec<String> {
        self.st()
            .members
            .values()
            .filter(|m| m.poll && now > m.last_seen + idle_s)
            .map(|m| m.sid.clone())
            .collect()
    }

    pub fn touch(&self, sid: &str, now: u64) -> Option<Arc<Outbox>> {
        let mut s = self.st();
        let m = s.members.get_mut(sid)?;
        m.last_seen = now;
        Some(m.out.clone())
    }

    pub fn renew(&self, sid: &str, exp: u64) {
        if let Some(m) = self.st().members.get_mut(sid) {
            m.token_exp = exp;
        }
    }

    /// Tells `sid` that something it sent was not taken.
    pub fn refuse(&self, sid: &str, reason: &str, cseq: Option<u64>) {
        if let Some(m) = self.st().members.get(sid) {
            let c = cseq.map_or(String::new(), |c| format!(",\"cseq\":{c}"));
            m.out
                .push(msg("refused", &format!("\"reason\":\"{reason}\"{c}")));
        }
    }

    /// A member whose last answer to `joined`: its slot and whether it may edit.
    pub fn member_info(&self, sid: &str) -> Option<(u32, bool)> {
        self.st().members.get(sid).map(|m| (m.slot, m.edit))
    }
}

impl State {
    fn new(meta: Meta, recs: Vec<Arc<Record>>) -> State {
        let mut last = HashMap::new();
        for r in &recs {
            last.insert(r.client, (r.cseq, r.seq));
        }
        State {
            synced: recs.len() as u64,
            log_bytes: recs.iter().map(|r| rec_json(r).len() as u64 + 4).sum(),
            recs,
            meta,
            last,
            members: HashMap::new(),
            sessions: BTreeSet::new(),
            keeper: None,
            order: 0,
            epoch: 0,
            empty_since: None,
            retired: false,
            failed: false,
        }
    }
}

/// The log writer of one room: takes frames, waits up to `fsync_ms` (or `fsync_batch` frames) to share one sync, writes, syncs, then
/// lets the room acknowledge and relay. Ends when the room is dropped or asks it to close.
fn writer(rx: mpsc::Receiver<Job>, room: std::sync::Weak<Room>, mut file: std::fs::File) {
    loop {
        let Ok(first) = rx.recv() else { return };
        let Some(r) = room.upgrade() else { return };
        let (ms, n) = (r.lim.fsync_ms, r.lim.fsync_batch.max(1));
        drop(r);
        let mut batch: Vec<(Arc<Record>, Vec<u8>)> = vec![];
        let mut close = None;
        match first {
            Job::Rec(r, b) => batch.push((r, b)),
            Job::Close(c) => close = Some(c),
        }
        let end = Instant::now() + Duration::from_millis(ms);
        while close.is_none() && batch.len() < n {
            match rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(Job::Rec(r, b)) => batch.push((r, b)),
                Ok(Job::Close(c)) => close = Some(c),
                Err(_) => break,
            }
        }
        if !batch.is_empty() {
            let ok = batch
                .iter()
                .try_for_each(|(_, b)| file.write_all(b))
                .and_then(|()| file.sync_data());
            let Some(r) = room.upgrade() else { return };
            match ok {
                Ok(()) => r.delivered(&batch.iter().map(|(x, _)| x.clone()).collect::<Vec<_>>()),
                Err(e) => {
                    eprintln!("docserver: coedit: the step log could not be written: {e}");
                    r.storage_failed();
                    return;
                }
            }
        }
        if let Some(c) = close {
            drop(file);
            let _ = c.send(());
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn lim() -> Limits {
        Limits {
            max_users: 3,
            max_step_bytes: 1000,
            max_msgs_per_s: 1000,
            max_log_bytes: 1 << 20,
            fsync_ms: 1,
            fsync_batch: 64,
        }
    }

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("coedit-room-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn perms(edit: bool) -> Perms {
        Perms {
            edit,
            download: true,
            print: true,
            review: false,
            comment: false,
        }
    }

    fn make(d: &Path, l: Limits) -> Arc<Room> {
        Room::create(
            d,
            "r1",
            "p",
            "k",
            "docx",
            b"base",
            None,
            l,
            None,
            Arc::new(EditOnly),
            1,
        )
        .unwrap()
    }

    struct Peer {
        out: Arc<Outbox>,
        cur: u64,
        seen: Vec<Value>,
    }

    impl Peer {
        fn join(room: &Room, sid: &str, edit: bool, seq: u64) -> Result<Peer, &'static str> {
            let out = Arc::new(Outbox::default());
            room.join(JoinReq {
                sid: sid.into(),
                user: format!("user-{sid}"),
                name: sid.into(),
                perms: perms(edit),
                seq,
                out: out.clone(),
                poll: false,
                token_exp: u64::MAX,
                now: 100,
            })?;
            Ok(Peer {
                out,
                cur: 0,
                seen: vec![],
            })
        }

        /// The next message of type `t` (earlier ones of other types are kept in `seen`), or a panic after 5 s.
        fn wait(&mut self, t: &str) -> Value {
            let end = Instant::now() + Duration::from_secs(5);
            loop {
                let (msgs, next) = self.out.take(self.cur);
                self.cur = next;
                self.seen.extend(
                    msgs.iter()
                        .map(|m| serde_json::from_str::<Value>(m).unwrap()),
                );
                if let Some(i) = self.seen.iter().position(|m| m["t"] == t) {
                    return self.seen.remove(i);
                }
                assert!(Instant::now() < end, "no {t} in {:?}", self.seen);
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn quiet(&mut self) -> Vec<Value> {
            std::thread::sleep(Duration::from_millis(60));
            let (msgs, next) = self.out.take(self.cur);
            self.cur = next;
            self.seen.extend(
                msgs.iter()
                    .map(|m| serde_json::from_str::<Value>(m).unwrap()),
            );
            std::mem::take(&mut self.seen)
        }
    }

    fn raw(s: &str) -> Box<RawValue> {
        RawValue::from_string(s.into()).unwrap()
    }

    #[test]
    fn join_sequence_and_relay_in_one_order() {
        let d = dir("seq");
        let room = make(&d, lim());
        let mut a = Peer::join(&room, "a", true, 0).unwrap();
        let w = a.wait("welcome");
        assert_eq!(
            (
                w["client"].as_u64(),
                w["head"].as_u64(),
                w["snapshot"].as_u64()
            ),
            (Some(1), Some(0), Some(0))
        );
        let mut b = Peer::join(&room, "b", true, 0).unwrap();
        assert_eq!(
            b.wait("welcome")["peers"].as_array().unwrap().len(),
            1,
            "b sees a"
        );
        assert_eq!(a.wait("joined")["peer"]["user"], "user-b");
        // both based on head 0: the first is taken, the second is stale and told the head
        room.submit("a", 0, 1, raw(r#"{"x":"A"}"#), 5).unwrap();
        room.submit("b", 0, 1, raw(r#"{"x":"B"}"#), 6).unwrap();
        let ack = a.wait("ack");
        assert_eq!(
            (ack["seq"].as_u64(), ack["cseq"].as_u64()),
            (Some(1), Some(1))
        );
        let rem = b.wait("remote");
        assert_eq!(
            rem["records"][0]["steps"],
            json!({"x": "A"}),
            "the payload travels untouched"
        );
        assert_eq!(
            (
                rem["records"][0]["user"].as_str(),
                rem["records"][0]["client"].as_u64()
            ),
            (Some("user-a"), Some(1))
        );
        assert_eq!(b.wait("reject")["head"], 1);
        // b rebases and resends on head 1: seq 2, relayed to a
        room.submit("b", 1, 2, raw(r#"{"x":"B"}"#), 7).unwrap();
        assert_eq!(b.wait("ack")["seq"], 2);
        assert_eq!(a.wait("remote")["records"][0]["seq"], 2);
        assert_eq!(room.head(), 2);
        // a resend of an already taken group is answered with its seq, not logged twice
        room.submit("a", 0, 1, raw(r#"{"x":"A"}"#), 8).unwrap();
        assert_eq!(a.wait("ack")["seq"], 1);
        assert_eq!(room.head(), 2);
        // a late joiner gets the tail after its seq
        let mut c = Peer::join(&room, "c", true, 1).unwrap();
        let w = c.wait("welcome");
        assert_eq!(
            (w["head"].as_u64(), w["records"].as_array().unwrap().len()),
            (Some(2), 1)
        );
        assert_eq!(w["records"][0]["seq"], 2);
        assert!(
            Peer::join(&room, "d", true, 9).is_err(),
            "a seq past the head is refused"
        );
        // leaving is told; the keeper moves
        assert_eq!(a.wait("keeper")["client"], 1);
        let l = room.leave("a", 9);
        assert!(l.was_member && l.was_editor && !l.emptied);
        assert_eq!(b.wait("left")["client"], 1);
        assert_eq!(b.wait("keeper")["client"], 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_restart_rebuilds_the_room_from_its_log_and_cuts_a_torn_tail() {
        let d = dir("restart");
        let room = make(&d, lim());
        let mut a = Peer::join(&room, "a", true, 0).unwrap();
        a.wait("welcome");
        for i in 1..=5u64 {
            room.submit("a", i - 1, i, raw(&format!(r#"{{"n":{i}}}"#)), 10 + i)
                .unwrap();
            a.wait("ack");
        }
        assert!(room.set_snapshot(3, b"snap-3"));
        drop(a);
        drop(room); // the writer thread ends with the room
        std::thread::sleep(Duration::from_millis(50));
        // a crash in the middle of a frame
        let log = d.join("rooms/r1/steps.log");
        let mut f = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        f.write_all(&[200, 0, 0, 0, b'{', b'"']).unwrap();
        drop(f);
        let room = Room::open(&d, "r1", lim(), None, Arc::new(EditOnly)).unwrap();
        assert_eq!(
            (room.head(), room.snap_seq(), room.snapshot().as_deref()),
            (5, 3, Some(&b"snap-3"[..]))
        );
        assert_eq!(
            room.steps_after(3)
                .iter()
                .map(|s| s.get().to_string())
                .collect::<Vec<_>>(),
            [r#"{"n":4}"#, r#"{"n":5}"#]
        );
        // the slot of a session survives, its last cseq too (no double log on a resend), and appends go on after the cut
        let mut a = Peer::join(&room, "a", true, 5).unwrap();
        assert_eq!(a.wait("welcome")["client"], 1);
        room.submit("a", 5, 5, raw("{}"), 20).unwrap();
        assert_eq!(a.wait("ack")["seq"], 5);
        assert_eq!(room.head(), 5);
        room.submit("a", 5, 6, raw(r#"{"n":6}"#), 21).unwrap();
        assert_eq!(a.wait("ack")["seq"], 6);
        drop(a);
        drop(room);
        std::thread::sleep(Duration::from_millis(50));
        let room = Room::open(&d, "r1", lim(), None, Arc::new(EditOnly)).unwrap();
        assert_eq!(room.head(), 6, "the append after the cut is whole");
        let mut b = Peer::join(&room, "b", true, 0).unwrap();
        assert_eq!(b.wait("welcome")["client"], 2, "slots are never reused");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_log_is_sealed_per_record_when_encryption_is_on() {
        let d = dir("sealed");
        let at = Some(Arc::new(AtRest::new(&[7u8; 40])));
        let room = Room::create(
            &d,
            "r1",
            "p",
            "k",
            "docx",
            b"base",
            None,
            lim(),
            at.clone(),
            Arc::new(EditOnly),
            1,
        )
        .unwrap();
        let mut a = Peer::join(&room, "a", true, 0).unwrap();
        a.wait("welcome");
        room.submit("a", 0, 1, raw(r#"{"secret":"words"}"#), 5)
            .unwrap();
        a.wait("ack");
        drop(a);
        drop(room);
        std::thread::sleep(Duration::from_millis(50));
        let on_disk = std::fs::read(d.join("rooms/r1/steps.log")).unwrap();
        assert!(!String::from_utf8_lossy(&on_disk).contains("words"));
        assert!(
            Room::open(&d, "r1", lim(), None, Arc::new(EditOnly)).is_none_or(|r| r.head() == 0),
            "no plaintext fallback"
        );
        assert_eq!(
            Room::open(&d, "r1", lim(), at, Arc::new(EditOnly))
                .unwrap()
                .head(),
            1
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn permissions_and_limits_refuse_before_anything_is_logged() {
        let d = dir("limits");
        let room = make(
            &d,
            Limits {
                max_msgs_per_s: 3,
                max_log_bytes: 400,
                ..lim()
            },
        );
        let mut v = Peer::join(&room, "v", false, 0).unwrap();
        v.wait("welcome");
        let mut a = Peer::join(&room, "a", true, 0).unwrap();
        a.wait("welcome");
        assert_eq!(
            room.submit("v", 0, 1, raw("{}"), 5),
            Err(Refuse::Reason("read_only")),
            "a view session cannot write"
        );
        assert_eq!(
            room.submit("zz", 0, 1, raw("{}"), 5),
            Err(Refuse::Reason("not_joined"))
        );
        assert_eq!(
            room.submit("a", 0, 1, raw(&format!("\"{}\"", "x".repeat(1100))), 5),
            Err(Refuse::Reason("too_large"))
        );
        // comment and review sessions need the engine's step kinds: the default policy admits nobody but editors
        let mut cm = Peer::join(&room, "cm", false, 0).unwrap();
        cm.wait("welcome");
        assert_eq!(
            room.submit("cm", 0, 1, raw("{}"), 5),
            Err(Refuse::Reason("read_only"))
        );
        assert_eq!(room.head(), 0);
        let mut s = 1000;
        room.submit("a", 0, 1, raw("{}"), s).unwrap();
        a.wait("ack");
        room.submit("a", 1, 2, raw("{}"), s).unwrap();
        room.submit("a", 2, 3, raw("{}"), s).unwrap();
        assert_eq!(
            room.submit("a", 3, 4, raw("{}"), s),
            Err(Refuse::Reason("rate")),
            "3 groups a second"
        );
        s += 1000;
        let big = raw(&format!("\"{}\"", "y".repeat(300)));
        assert_eq!(
            room.submit("a", room.head(), 5, big, s),
            Err(Refuse::Reason("log_full"))
        );
        // the viewer sees what the editor did, and the room is full for a fourth
        v.wait("remote");
        assert_eq!(
            Peer::join(&room, "d", true, 0).err(),
            Some("room_full"),
            "v, a and cm fill a room of three"
        );
        assert!(
            Peer::join(&room, "a", true, 0).is_ok(),
            "a member may reconnect"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_protected_document_has_one_editor_and_presence_is_relayed_not_logged() {
        let d = dir("prot");
        let room = Room::create(
            &d,
            "r1",
            "p",
            "k",
            "docx",
            b"base",
            Some(String::new()),
            Limits {
                max_users: 5,
                ..lim()
            },
            None,
            Arc::new(EditOnly),
            1,
        )
        .unwrap();
        // opened first by a viewer: the first editor to come holds the edit
        let mut v = Peer::join(&room, "v", false, 0).unwrap();
        v.wait("welcome");
        let mut a = Peer::join(&room, "a", true, 0).unwrap();
        assert_eq!(
            (a.wait("welcome")["edit"].clone(), room.protected()),
            (json!(true), true)
        );
        let mut b = Peer::join(&room, "b", true, 0).unwrap();
        let w = b.wait("welcome");
        assert_eq!(
            (w["edit"].clone(), w["reason"].as_str()),
            (json!(false), Some("protected"))
        );
        assert_eq!(
            room.submit("b", 0, 1, raw("{}"), 5),
            Err(Refuse::Reason("protected"))
        );
        room.submit("a", 0, 1, raw("{}"), 5).unwrap();
        a.wait("ack");
        // presence: relayed to the others, kept for the next joiner, never in the log
        room.presence("a", raw(r#"{"sel":[1,2]}"#), 1000);
        let p = b.wait("presence");
        assert_eq!(
            (p["client"].as_u64(), p["data"].clone()),
            (Some(2), json!({"sel": [1, 2]})),
            "a joined second: slot 2"
        );
        room.presence("a", raw(r#"{"sel":[3]}"#), 1010); // faster than 20 a second: dropped
        assert!(b.quiet().iter().all(|m| m["t"] != "presence"));
        let mut c = Peer::join(&room, "c", false, 1).unwrap();
        let w = c.wait("welcome");
        assert_eq!(
            w["peers"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["user"] == "user-a")
                .unwrap()["presence"],
            json!({"sel": [1, 2]})
        );
        assert_eq!(room.head(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// `cargo test -p docserver --lib coedit_measure -- --ignored --nocapture`: ack latency and throughput of one room on this disk (PLAN 16.4 O10).
    #[test]
    #[ignore]
    fn coedit_measure_ack_latency_and_throughput() {
        for fsync_ms in [1u64, 50] {
            let d = dir(&format!("measure{fsync_ms}"));
            let room = make(&d, Limits { max_users: 10, max_msgs_per_s: 1_000_000, max_log_bytes: 1 << 30, fsync_ms, ..lim() });
            let mut peers: Vec<Peer> = ["a", "b", "c"].iter().map(|s| Peer::join(&room, s, true, 0).unwrap()).collect();
            for p in &mut peers {
                p.wait("welcome");
            }
            let step = raw(&format!("{{\"t\":\"{}\"}}", "x".repeat(80)));
            let mut lat = vec![];
            let t0 = Instant::now();
            for i in 0..300u64 {
                let who = ["a", "b", "c"][(i % 3) as usize];
                let t = Instant::now();
                // the user types on the head they hold: one group at a time, as the client does
                room.submit(who, i, i / 3 + 1, step.clone(), 1000 + i).unwrap();
                peers[(i % 3) as usize].wait("ack");
                lat.push(t.elapsed().as_secs_f64() * 1000.0);
                for (j, p) in peers.iter_mut().enumerate() {
                    if j != (i % 3) as usize {
                        p.wait("remote");
                    }
                }
            }
            let total = t0.elapsed().as_secs_f64();
            lat.sort_by(|a, b| a.partial_cmp(b).unwrap());
            println!(
                "fsync_ms {fsync_ms}: 300 groups in {total:.2} s ({:.0}/s), ack latency p50 {:.1} ms p95 {:.1} ms max {:.1} ms",
                300.0 / total,
                lat[150],
                lat[285],
                lat[299]
            );
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}
