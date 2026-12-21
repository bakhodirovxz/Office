//! A room: one document being co-edited (PLAN phase 9, 6.1-6.3). The room is the sequencer of approach B: it puts every accepted group
//! of steps in one order (`seq`), stores the order in an append-only log, and tells every member. It never looks inside `steps`: the
//! payload is the engine layer's (`docs/phase9/steps.md`), opaque bytes here, kept and relayed exactly as sent.
//!
//! Acceptance rule (the ProseMirror-collab rule, as in the spike): a submission is taken only when its `base` is the current head. A
//! client that is behind has already been sent what it misses; it rebases its unsent steps on it and sends again. The server never
//! transforms.
//!
//! Disk (`<data_dir>/rooms/<id>/`): `room.json` (meta), `snapshot.bin` (the document at `snap_seq`), `steps.log` (frames: a u32 LE length,
//! then the record as JSON; sealed per record when encryption at rest is on), `steps.archive` (the frames a snapshot made unneeded, kept
//! for attribution, PLAN 6.3). A record is acknowledged and relayed only after its frame is synced; syncs are batched (`fsync_ms` or
//! `fsync_batch` records, whichever first). A torn tail (a crash) is moved to `steps.log.bad-*` at recovery, never deleted.
//!
//! Locks: `st` guards the state and is never held across disk I/O; the log writer thread owns the log file.
use crate::atrest::AtRest;
use crate::sessions::Perms;
use docs_coedit::policy::{Kind, Level, slot_of};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

pub const PROTOCOL: u32 = 1;
const MAX_QUEUE: usize = 4096;
/// steps.md 3.1: client slots are 1 to 1023 (the high bits of the ids a client allocates)
const MAX_SLOT: u32 = 1023;
/// the last slots are kept for editors: comment and review sessions stop taking slots below them, so a flood of them cannot lock editors out
const EDITOR_RESERVE: u32 = 64;
/// the most stamped records (comments, revisions) one slot may have in a room
const MAX_STAMPS_PER_SLOT: usize = 1024;
/// the largest presence payload relayed and kept
const MAX_PRESENCE: usize = 2048;
/// A member's carets are relayed at most once per this many ms (20 a second; a client sends about 10).
const PRESENCE_WINDOW_MS: u64 = 50;
const LOG_AAD: &str = "steps.log";

/// The envelope of one accepted group: who, when, where in the order. `steps` is the engine's payload, untouched.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Record {
    pub seq: u64,
    /// the sender's slot in this room (stable per editing session, never reused: the high bits of the ids it allocates, D8)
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
    /// the server rewrote the payload (author, date): the sender's ack carries the logged form (WP8)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stamped: bool,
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

impl Limits {
    /// The most bytes one member's queue holds (WP12 security review S4): `MAX_QUEUE` groups near the step limit (an ack carries the
    /// stamped steps) were a gigabyte per slow reader, and a long-poll client that never moves its cursor keeps all of it. Twice the
    /// log, so a joiner's `welcome` (at most the log since the snapshot) and what follows it always fit; past it the member is cut
    /// off and resyncs, as at `MAX_QUEUE`.
    pub fn queue_bytes(&self) -> usize {
        usize::try_from(self.max_log_bytes)
            .unwrap_or(usize::MAX / 2)
            .saturating_mul(2)
            .max(16 << 20)
    }
}

/// Decides, from the session's permissions, whether a payload may be sequenced (PLAN 10.2). The server holds no engine, so it cannot read
/// step kinds itself: the engine layer supplies this check (comment and review sessions need it); the default admits edit sessions only.
pub trait StepPolicy: Send + Sync {
    /// `known`: the (author, date) the room stamped on a comment or revision record when it was made. Ok = may be sequenced, with the
    /// payload rewritten when stamping changed it.
    fn admit(&self, who: &Who, known: Known, steps: &RawValue) -> Result<Stamped, &'static str>;
}

/// The sender of a payload, as the room knows it (never as the client says).
pub struct Who {
    pub perms: Perms,
    pub user: String,
    pub name: String,
    pub slot: u32,
    /// server time, milliseconds
    pub now_ms: u64,
}

pub type Known<'a> = &'a dyn Fn(Kind, u32) -> Option<(String, String)>;

/// The server's stamps on one accepted payload: the rewritten payload (when stamping changed it) and the records to remember.
#[derive(Default)]
pub struct Stamped {
    pub payload: Option<Box<RawValue>>,
    pub records: Vec<(Kind, u32, String, String)>,
    /// own-range records the sender deleted (their stamps are forgotten)
    pub removed: Vec<(Kind, u32)>,
}

pub struct EditOnly;

impl StepPolicy for EditOnly {
    fn admit(&self, who: &Who, _known: Known, _steps: &RawValue) -> Result<Stamped, &'static str> {
        if who.perms.edit {
            Ok(Stamped::default())
        } else {
            Err("read_only")
        }
    }
}

/// A queue of server-to-client messages with a cursor, shared by the WebSocket task and the long-poll route. It is bounded: a consumer
/// that falls `MAX_QUEUE` messages behind is cut off (the queue is closed, nothing more is kept) and resyncs from its own `seq`.
#[derive(Default)]
pub struct Outbox {
    /// (the cursor of the first message kept, the messages, their bytes)
    q: Mutex<(u64, VecDeque<String>, usize)>,
    pub notify: Notify,
    closed: AtomicBool,
    /// the most bytes it holds (0 = no byte cap; the room sets it at the join, `Limits::queue_bytes`)
    cap: AtomicUsize,
}

impl Outbox {
    fn lock(&self) -> MutexGuard<'_, (u64, VecDeque<String>, usize)> {
        self.q.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn push(&self, m: String) {
        let mut g = self.lock();
        let cap = self.cap.load(Ordering::Relaxed);
        if self.is_closed() || g.1.len() >= MAX_QUEUE || (cap > 0 && g.2 + m.len() > cap) {
            self.closed.store(true, Ordering::SeqCst);
        } else {
            g.2 += m.len();
            g.1.push_back(m);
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
        while g.0 < since
            && let Some(m) = g.1.pop_front()
        {
            g.0 += 1;
            g.2 -= m.len();
        }
        let next = g.0 + g.1.len() as u64;
        (g.1.iter().cloned().collect(), next)
    }
}

pub struct Member {
    pub sid: String,
    /// 0 for a session that may not edit (it needs no id space)
    pub slot: u32,
    pub user: String,
    pub name: String,
    pub perms: Perms,
    /// a full editor: an edit session with a slot, and not a later joiner of a protected document
    pub edit: bool,
    /// may send steps (what, is the policy's call): an edit, review or comment session with a slot, not a later joiner of a protected
    /// document
    pub send: bool,
    pub out: Arc<Outbox>,
    pub poll: bool,
    pub token_exp: u64,
    pub last_seen: u64,
    presence: Option<Box<RawValue>>,
    pres_ms: u64,
    /// a caret came within the window after the last one relayed: the newest is relayed when the window ends (`flush_presence`)
    pres_due: bool,
    win: (u64, u32),
    sent_upto: u64,
    order: u64,
    /// rejects waiting for the records that made them (cseq, head): a reject never overtakes them (steps.md 3)
    rejects: Vec<(u64, u64)>,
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
    pub send: bool,
    /// the user ids of the connected editors, this one included
    pub users: Vec<String>,
    /// the set of connected editors is not what it was: the host is told (status 1)
    pub changed: bool,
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
    pub changed: bool,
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
    /// per slot, the cseq and seq of its last group as of the last compaction (the records kept rebuild the rest at a restart): a
    /// slot whose groups all went to the archive still has its order checked (`prev`) and its resends recognised
    #[serde(default)]
    last: BTreeMap<u32, (u64, u64)>,
    /// the snapshot is a model snapshot (`docs_coedit::snapshot`, steps.md 4), not the provider's file
    #[serde(default)]
    snap_model: bool,
    /// the newest save (forcesave) of an editor of the room: (the seq its file holds, the session, its version number); a candidate for
    /// the room's final file (review M1)
    #[serde(default)]
    saved: Option<(u64, String, u64)>,
    /// the stamps (WP8) as of the last compaction: (0 comment, 1 revision; id, author, date). The records kept rebuild the later ones, and
    /// an id of a member's range that is in neither is a forged author for an edit session (security review M2)
    #[serde(default)]
    stamps: Vec<(u8, u32, String, String)>,
}

struct State {
    meta: Meta,
    /// the seq before the first record kept in `recs` (the records before it went to the archive)
    base: u64,
    recs: Vec<Arc<Record>>,
    /// the size of each record's frame in the log
    sizes: Vec<u32>,
    synced: u64,
    log_bytes: u64,
    quota: HashMap<u32, u64>,
    last: HashMap<u32, (u64, u64)>,
    members: HashMap<String, Member>,
    sessions: BTreeSet<String>,
    /// sessions that closed (or are closing): they never join again
    closed_sids: BTreeSet<String>,
    keeper: Option<String>,
    order: u64,
    epoch: u64,
    empty_since: Option<u64>,
    meta_ver: u64,
    /// the final copy is being made: no join, no step
    finishing: bool,
    retired: bool,
    failed: bool,
    /// who made which comment and revision record, as stamped (WP8); rebuilt from the records kept at a restart
    stamps: HashMap<(Kind, u32), (String, String)>,
    /// the stamps per slot (the cap)
    stamp_n: HashMap<u32, usize>,
    /// last-leave graces begun whose finish has not run yet
    graces: usize,
}

impl State {
    /// Remembers a stamp; false (nothing stored) when it is a new one and its slot is at `MAX_STAMPS_PER_SLOT`.
    fn put_stamp(&mut self, k: Kind, id: u32, v: (String, String)) -> bool {
        let slot = slot_of(id);
        if !self.stamps.contains_key(&(k, id)) {
            let n = self.stamp_n.entry(slot).or_insert(0);
            if *n >= MAX_STAMPS_PER_SLOT {
                return false;
            }
            *n += 1;
        }
        self.stamps.insert((k, id), v);
        true
    }

    fn del_stamp(&mut self, k: Kind, id: u32) {
        if self.stamps.remove(&(k, id)).is_some()
            && let Some(n) = self.stamp_n.get_mut(&slot_of(id))
        {
            *n = n.saturating_sub(1);
        }
    }
}

enum Job {
    Rec(Arc<Record>, Vec<u8>),
    /// move the frames up to this seq to the archive
    Compact(u64),
    Close(mpsc::Sender<()>),
    /// answered once everything queued before it (a compaction included) is done
    #[cfg_attr(not(test), allow(dead_code))]
    Barrier(mpsc::Sender<()>),
}

pub struct Room {
    pub id: String,
    dir: PathBuf,
    lim: Limits,
    at_rest: Option<Arc<AtRest>>,
    policy: Arc<dyn StepPolicy>,
    st: Mutex<State>,
    /// serialises `room.json` writes and keeps the newest version written
    meta_written: Mutex<u64>,
    /// serialises snapshot writes (a disk write that must not hold `st`)
    snap_lock: Mutex<()>,
    /// a snapshot is being built for this room (one at a time)
    compacting: std::sync::atomic::AtomicBool,
    /// single-flight for the engine in this room (review A1): held across a run; holds the last file built and the head it is at
    pub(crate) built: Mutex<Option<(u64, Vec<u8>)>>,
    tx: mpsc::Sender<Job>,
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn sync_dir(dir: &Path) {
    // a rename or a new file is durable only once its folder is synced; Windows cannot open a folder this way, so it is skipped there
    #[cfg(unix)]
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

fn put(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)?;
    if let Some(d) = path.parent() {
        sync_dir(d);
    }
    Ok(())
}

fn level_name(l: Level) -> &'static str {
    match l {
        Level::View => "view",
        Level::Comment => "comment",
        Level::Review => "review",
        Level::Edit => "edit",
    }
}

/// The ack of a record to its sender; a stamped one carries the logged payload (the sender takes it, `Client::on_entries`).
fn ack_msg(r: &Record) -> String {
    let steps = if r.stamped {
        format!(",\"steps\":{}", r.steps.get())
    } else {
        String::new()
    };
    msg(
        "ack",
        &format!("\"seq\":{},\"cseq\":{}{steps}", r.seq, r.cseq),
    )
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

    /// The sealed `room.json` for the state as it is now, with its version; written by `write_meta` after the state lock is released.
    fn meta_bytes(&self, s: &mut State) -> (u64, Vec<u8>) {
        s.meta_ver += 1;
        let b = serde_json::to_vec_pretty(&s.meta).unwrap_or_default();
        (s.meta_ver, self.seal("room.json", &b).unwrap_or_default())
    }

    fn write_meta(&self, m: (u64, Vec<u8>)) {
        let mut w = self.meta_written.lock().unwrap_or_else(|e| e.into_inner());
        if m.0 <= *w || m.1.is_empty() {
            return;
        }
        match put(&self.dir.join("room.json"), &m.1) {
            Ok(()) => *w = m.0,
            Err(e) => eprintln!("docserver: coedit: room.json could not be written: {e}"),
        }
    }

    /// A new room holding `snapshot` as the document at seq 0. A folder already there (a room that did not open, or one still being set
    /// aside) is moved aside, never appended to.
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
        let rooms = data_dir.join("rooms");
        let dir = rooms.join(id);
        if dir.exists() {
            let mut n = 0;
            loop {
                let tag = if n == 0 {
                    String::new()
                } else {
                    format!("-{n}")
                };
                let to = rooms.join(format!("{id}.closed-{now}{tag}"));
                if !to.exists() && std::fs::rename(&dir, &to).is_ok() {
                    break;
                }
                n += 1;
                if n > 50 {
                    return Err(std::io::Error::other(
                        "the old room folder cannot be moved aside",
                    ));
                }
            }
        }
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
        let st = State::new(meta, vec![], vec![], 0);
        Room::start(dir, id, lim, at_rest, policy, st, Some(snapshot))
    }

    /// Rebuilds a room from disk: the meta, the snapshot is read on demand, the log is read to its last whole record (a torn or damaged
    /// tail from a crash is moved to a side file). None when there is no room under `id`, or it does not open.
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
        let log = dir.join("steps.log");
        let (recs, sizes, valid, total) = probe.read_log(&log);
        if total > valid {
            // keep what could not be read: a damaged byte may hide good records, and they are never ours to delete
            if let Ok(b) = std::fs::read(&log) {
                let _ = std::fs::write(
                    dir.join(format!("steps.log.bad-{}", now_ms())),
                    &b[valid as usize..],
                );
            }
            if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&log) {
                let _ = f.set_len(valid);
            }
        }
        let st = State::new(meta, recs, sizes, valid);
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
            st: Mutex::new(State::new(Meta::default(), vec![], vec![], 0)),
            meta_written: Mutex::new(0),
            snap_lock: Mutex::new(()),
            compacting: std::sync::atomic::AtomicBool::new(false),
            built: Mutex::new(None),
            tx,
        }
    }

    /// The records of the log file, their frame sizes, the length of the valid part, and the file's length. The first record may have
    /// any seq (the earlier ones are in the archive); the rest must follow it one by one.
    fn read_log(&self, path: &Path) -> (Vec<Arc<Record>>, Vec<u32>, u64, u64) {
        let Ok(b) = std::fs::read(path) else {
            return (vec![], vec![], 0, 0);
        };
        let (mut recs, mut sizes, mut at) = (Vec::<Arc<Record>>::new(), Vec::<u32>::new(), 0usize);
        while at + 4 <= b.len() {
            let n = u32::from_le_bytes(b[at..at + 4].try_into().expect("4 bytes")) as usize;
            if at + 4 + n > b.len() {
                break;
            }
            let Some(r) = self
                .open_sealed(LOG_AAD, &b[at + 4..at + 4 + n])
                .ok()
                .and_then(|p| serde_json::from_slice::<Record>(&p).ok())
                .filter(|r| recs.last().is_none_or(|l| r.seq == l.seq + 1))
            else {
                break;
            };
            recs.push(Arc::new(r));
            sizes.push(4 + n as u32);
            at += 4 + n;
        }
        (recs, sizes, at as u64, b.len() as u64)
    }

    fn start(
        dir: PathBuf,
        id: &str,
        lim: Limits,
        at_rest: Option<Arc<AtRest>>,
        policy: Arc<dyn StepPolicy>,
        mut st: State,
        snapshot: Option<&[u8]>,
    ) -> std::io::Result<Arc<Room>> {
        let (tx, rx) = mpsc::channel();
        let first_seq = st.base + 1;
        if snapshot.is_some() {
            st.meta_ver = 1;
        }
        let meta_json = serde_json::to_vec_pretty(&st.meta).unwrap_or_default();
        let room = Arc::new(Room {
            id: id.into(),
            dir: dir.clone(),
            lim,
            at_rest,
            policy,
            st: Mutex::new(st),
            meta_written: Mutex::new(0),
            snap_lock: Mutex::new(()),
            compacting: std::sync::atomic::AtomicBool::new(false),
            built: Mutex::new(None),
            tx,
        });
        if let Some(s) = snapshot {
            put(&dir.join("snapshot.bin"), &room.seal("snapshot.bin", s)?)?;
            put(&dir.join("original.bin"), &room.seal("original.bin", s)?)?;
            room.write_meta((1, room.seal("room.json", &meta_json)?));
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("steps.log"))?;
        if let Some(p) = dir.parent() {
            sync_dir(p);
        }
        sync_dir(&dir);
        let weak = Arc::downgrade(&room);
        std::thread::Builder::new()
            .name("coedit-log".into())
            .spawn(move || writer(rx, weak, file, dir, first_seq))?;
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
    /// A save of the room's document holding `seq` was stored as version `n` of session `sid` (kept when it is the newest).
    pub fn set_saved(&self, seq: u64, sid: &str, n: u64) {
        let m = {
            let mut s = self.st();
            if s.meta.saved.as_ref().is_some_and(|x| x.0 > seq) {
                return;
            }
            s.meta.saved = Some((seq, sid.to_string(), n));
            self.meta_bytes(&mut s)
        };
        self.write_meta(m);
    }
    /// The newest save: (seq, session, version).
    pub fn saved(&self) -> Option<(u64, String, u64)> {
        self.st().meta.saved.clone()
    }
    /// The seq of the newest record (synced or not).
    pub fn head(&self) -> u64 {
        let s = self.st();
        s.base + s.recs.len() as u64
    }
    /// The newest seq that is on disk: what a client can hold.
    pub fn synced(&self) -> u64 {
        self.st().synced
    }
    /// The snapshot is a model snapshot (steps.md 4) rather than the provider's file.
    pub fn snapshot_is_model(&self) -> bool {
        self.st().meta.snap_model
    }

    /// A snapshot is due (`force`: whenever the log holds a synced record past it) and none is being built.
    pub fn compaction_wanted(&self, force: bool) -> bool {
        let s = self.st();
        let n = s.synced.saturating_sub(s.meta.snap_seq);
        // every 2,000 groups, or when an eighth of the log is used (one typist reaches its quota at a quarter)
        n > 0
            && (force || n >= 2000 || s.log_bytes >= self.lim.max_log_bytes / 8)
            && !s.retired
            && !s.finishing
            && !self.compacting.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Claims the room's one snapshot build when one is wanted: the seq it will hold. Released with [`Room::compacted`].
    pub fn compaction_due(&self, force: bool) -> Option<u64> {
        if !self.compaction_wanted(force) {
            return None;
        }
        self.compacting
            .compare_exchange(
                false,
                true,
                std::sync::atomic::Ordering::SeqCst,
                std::sync::atomic::Ordering::SeqCst,
            )
            .ok()?;
        Some(self.synced())
    }

    /// The snapshot build that [`Room::compaction_due`] started has ended.
    pub fn compacted(&self) {
        self.compacting
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }

    /// The steps of the records after `from` up to `upto`, in log order.
    pub fn steps_between(&self, from: u64, upto: u64) -> Vec<Box<RawValue>> {
        let s = self.st();
        s.recs
            .iter()
            .filter(|r| r.seq > from && r.seq <= upto)
            .map(|r| r.steps.clone())
            .collect()
    }

    pub fn snap_seq(&self) -> u64 {
        self.st().meta.snap_seq
    }
    pub fn protected(&self) -> bool {
        self.st().meta.protected_owner.is_some()
    }
    pub fn protected_owner(&self) -> Option<String> {
        self.st().meta.protected_owner.clone()
    }
    pub fn retired(&self) -> bool {
        self.st().retired
    }
    pub fn finishing(&self) -> bool {
        self.st().finishing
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
    /// Re-adds the open editing sessions after a restart (a protected document: only the owner counts as an editor).
    pub fn add_sessions(&self, sids: impl IntoIterator<Item = String>) {
        let mut s = self.st();
        let owner = s.meta.protected_owner.clone();
        s.sessions.extend(
            sids.into_iter()
                .filter(|x| owner.as_ref().is_none_or(|o| o.is_empty() || o == x)),
        );
    }
    pub fn has_session(&self, sid: &str) -> bool {
        self.st().sessions.contains(sid)
    }
    pub fn is_member(&self, sid: &str) -> bool {
        self.st().members.contains_key(sid)
    }
    pub fn is_closing(&self, sid: &str) -> bool {
        self.st().closed_sids.contains(sid)
    }
    pub fn empty_since(&self) -> Option<u64> {
        self.st().empty_since
    }

    pub fn snapshot(&self) -> Option<Vec<u8>> {
        self.read_sealed("snapshot.bin")
    }

    fn read_sealed(&self, what: &str) -> Option<Vec<u8>> {
        self.open_sealed(what, &std::fs::read(self.dir.join(what)).ok()?)
            .ok()
    }

    /// The snapshot, the seq it holds and whether it is a model snapshot, read together (a snapshot being stored waits).
    pub fn snapshot_at(&self) -> Option<(Vec<u8>, u64, bool)> {
        let _g = self.snap_lock.lock().unwrap_or_else(|e| e.into_inner());
        let b = self.snapshot()?;
        let s = self.st();
        Some((b, s.meta.snap_seq, s.meta.snap_model))
    }

    /// The provider's file the room started from (seq 0): what a session records as its first version, never a model snapshot.
    pub fn original(&self) -> Option<Vec<u8>> {
        self.read_sealed("original.bin").or_else(|| {
            // a room made before `original.bin` was kept: its snapshot is the original while no model snapshot replaced it
            self.snapshot_at().filter(|x| !x.2).map(|x| x.0)
        })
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
        let (res, meta) = {
            let mut s = self.st();
            let res = self.join_locked(&mut s, r);
            let meta = match &res {
                Ok((_, true)) => Some(self.meta_bytes(&mut s)),
                _ => None,
            };
            (res.map(|x| x.0), meta)
        };
        if let Some(m) = meta {
            self.write_meta(m);
        }
        res
    }

    fn join_locked(&self, s: &mut State, r: JoinReq) -> Result<(Joined, bool), &'static str> {
        if s.retired || s.failed || s.finishing || s.closed_sids.contains(&r.sid) {
            return Err("room_closed");
        }
        let head = s.base + s.recs.len() as u64;
        if r.seq > head {
            return Err("bad_seq");
        }
        if r.seq < s.base {
            return Err("resync"); // the records it lacks went to the archive: it reloads the document
        }
        // the last quarter of the places is kept for edit sessions: view, comment and review sessions (one signed config opens as many
        // as the create limit allows) cannot fill a room and lock its editors out (WP12 security review S5)
        let places = if r.perms.edit {
            self.lim.max_users
        } else {
            self.lim.max_users - self.lim.max_users / 4
        };
        if !s.members.contains_key(&r.sid) && s.members.len() >= places {
            return Err("room_full");
        }
        let mut dirty = false;
        if s.meta.protected_owner.as_deref() == Some("") && r.perms.edit {
            // a protected document was opened first by a viewer: the first editor to come holds the edit
            s.meta.protected_owner = Some(r.sid.clone());
            dirty = true;
        }
        let owner_ok = s.meta.protected_owner.as_ref().is_none_or(|o| *o == r.sid);
        // only editors take a slot; past 1023 a further one joins as a viewer
        let can_send = r.perms.level() != Level::View;
        let slot = match s.meta.slots.get(&r.sid) {
            Some(n) => *n,
            None if can_send
                && owner_ok
                && s.meta.next_slot <= MAX_SLOT - if r.perms.edit { 0 } else { EDITOR_RESERVE } =>
            {
                let n = s.meta.next_slot;
                s.meta.next_slot += 1;
                s.meta.slots.insert(r.sid.clone(), n);
                dirty = true;
                n
            }
            None => 0,
        };
        let edit = r.perms.edit && owner_ok && slot != 0;
        let send = can_send && owner_ok && slot != 0;
        let before = Self::editors(s);
        if let Some(old) = s.members.remove(&r.sid) {
            old.out.push(msg("replaced", ""));
            old.out.close();
        }
        if edit {
            s.sessions.insert(r.sid.clone());
        }
        if send {
            s.epoch += 1; // a viewer joining must not cancel a finish; a member that may send does
        }
        s.order += 1;
        let synced = s.synced;
        r.out.cap.store(self.lim.queue_bytes(), Ordering::Relaxed);
        let m = Member {
            sid: r.sid.clone(),
            slot,
            user: r.user.clone(),
            name: r.name.clone(),
            perms: r.perms.clone(),
            edit,
            send,
            out: r.out.clone(),
            poll: r.poll,
            token_exp: r.token_exp,
            last_seen: r.now,
            presence: None,
            pres_ms: 0,
            pres_due: false,
            win: (0, 0),
            sent_upto: synced,
            order: s.order,
            rejects: Vec::new(),
        };
        let peers: Vec<String> = s.members.values().map(Self::peer_json).collect();
        let tail: Vec<String> = s
            .recs
            .iter()
            .filter(|x| x.seq > r.seq && x.seq <= synced)
            .map(|x| rec_json(x))
            .collect();
        let reason = if can_send && !send {
            if owner_ok { "slots_full" } else { "protected" }
        } else {
            ""
        };
        // this session's last group in the log: a client made fresh for a reload continues after it (steps.md 3, review N3)
        let last = s.last.get(&slot).map_or(0, |l| l.0);
        let w = format!(
            "\"protocol\":{PROTOCOL},\"room\":\"{}\",\"client\":{slot},\"last\":{last},\"max_step\":{},\"head\":{synced},\"snapshot\":{},\"edit\":{send},\"level\":\"{}\",\"name\":{},\"reason\":\"{reason}\",\"peers\":[{}],\"records\":[{}]",
            self.id,
            self.lim.max_step_bytes,
            s.meta.snap_seq,
            level_name(r.perms.level()),
            serde_json::to_string(&r.name).unwrap_or_else(|_| "\"\"".into()),
            peers.join(","),
            tail.join(",")
        );
        m.out.push(msg("welcome", &w));
        let joined = msg("joined", &format!("\"peer\":{}", Self::peer_json(&m)));
        s.members.insert(r.sid.clone(), m);
        Self::broadcast(s, Some(&r.sid), &joined);
        Self::elect(s);
        s.empty_since = None;
        let users = Self::editors(s);
        let changed = users != before;
        Ok((
            Joined {
                slot,
                edit,
                send,
                users,
                changed,
            },
            dirty,
        ))
    }

    /// The connection of `sid` is gone (the session stays in the room until it is closed).
    pub fn leave(&self, sid: &str, now: u64) -> Left {
        self.leave_conn(sid, None, now)
    }

    /// [`Room::leave`] for the end of one connection: when `out` is given and the session has joined again meanwhile (a client that
    /// reconnects before the old socket's cleanup ran, as after a refusal that ends the socket), the new connection stays.
    pub fn leave_conn(&self, sid: &str, out: Option<&Arc<Outbox>>, now: u64) -> Left {
        let mut s = self.st();
        let before = Self::editors(&s);
        let replaced =
            out.is_some_and(|o| s.members.get(sid).is_some_and(|m| !Arc::ptr_eq(&m.out, o)));
        let Some(m) = (!replaced).then(|| s.members.remove(sid)).flatten() else {
            return Left {
                was_member: false,
                was_editor: false,
                user: String::new(),
                users: before,
                sessions_left: s.sessions.len(),
                emptied: s.members.is_empty(),
                changed: false,
            };
        };
        m.out.close();
        Self::broadcast(&s, None, &msg("left", &format!("\"client\":{}", m.slot)));
        Self::elect(&mut s);
        let emptied = s.members.is_empty();
        if emptied {
            s.empty_since = Some(now);
        }
        let users = Self::editors(&s);
        Left {
            was_member: true,
            was_editor: m.edit,
            user: m.user,
            changed: users != before,
            users,
            sessions_left: s.sessions.len(),
            emptied,
        }
    }

    /// The session is closed: it is no longer an editing session of the room and never joins again. Returns whether it was one, and how
    /// many remain.
    pub fn close_session(&self, sid: &str) -> (bool, usize) {
        let mut s = self.st();
        s.closed_sids.insert(sid.to_string());
        let was = s.sessions.remove(sid);
        (was, s.sessions.len())
    }

    /// No editing session is left, no member that may send is connected, and the room holds groups: the last commenter or reviewer has
    /// gone and its comments are in a log nobody will finish (security review L2).
    pub fn drained(&self) -> bool {
        let s = self.st();
        s.sessions.is_empty()
            && s.graces == 0
            && !s.finishing
            && !s.retired
            && s.base + s.recs.len() as u64 > 0
            && !s.members.values().any(|m| m.send)
    }

    /// Starts the last-leave grace for `sid`; the returned token stays valid until an editor joins.
    pub fn begin_closing(&self, sid: &str) -> u64 {
        let mut s = self.st();
        s.closed_sids.insert(sid.to_string());
        s.epoch += 1;
        s.graces += 1;
        s.epoch
    }

    /// Takes the room for its last save: only when no editing session is left and no editor is connected (viewers do not count), and,
    /// with `epoch`, nobody joined as an editor since the grace began. From then on nobody joins and nothing is sequenced. Returns the
    /// head and the snapshot seq to finish with.
    pub fn try_finish(&self, epoch: Option<u64>) -> Option<(u64, u64)> {
        let mut s = self.st();
        if epoch.is_some() {
            s.graces = s.graces.saturating_sub(1);
        }
        if s.finishing
            || s.retired
            || epoch.is_some_and(|e| e != s.epoch)
            || !s.sessions.is_empty()
            || s.members.values().any(|m| m.edit)
        {
            return None;
        }
        s.finishing = true;
        Some((s.base + s.recs.len() as u64, s.meta.snap_seq))
    }

    /// Gives the room back after a finish that could not make a file at its head (WP11 4.3): `sid` is an open session of the room
    /// again (an editing one when `edit`), so its idle close (or the restart's) tries the final copy again; anyone may join meanwhile.
    pub fn unfinish(&self, sid: &str, edit: bool) {
        let mut s = self.st();
        if s.retired {
            return;
        }
        s.finishing = false;
        s.closed_sids.remove(sid);
        if edit {
            s.sessions.insert(sid.to_string());
        }
    }

    /// A member's caret: relayed to the others at most once per `PRESENCE_WINDOW_MS`; one that comes sooner is not dropped but kept
    /// (the newest wins) and relayed when the window ends, so the last caret of a burst always arrives (p9-web review: a dropped last
    /// caret left the others with a stale one until the next move). Never logged; kept for the next joiner's `peers`.
    pub fn presence(self: &Arc<Self>, sid: &str, data: Box<RawValue>, now: u64) {
        if data.get().len() > MAX_PRESENCE {
            return;
        }
        let mut s = self.st();
        let Some(m) = s.members.get_mut(sid) else {
            return;
        };
        if !m.send {
            return; // viewers have no id of their own
        }
        m.presence = Some(data.clone());
        let since = now.saturating_sub(m.pres_ms);
        if since < PRESENCE_WINDOW_MS {
            if !m.pres_due {
                m.pres_due = true;
                let (room, sid, wait) = (self.clone(), sid.to_string(), PRESENCE_WINDOW_MS - since);
                let flush = move || room.flush_presence(&sid);
                match tokio::runtime::Handle::try_current() {
                    Ok(h) => {
                        h.spawn(async move {
                            tokio::time::sleep(Duration::from_millis(wait)).await;
                            flush();
                        });
                    }
                    Err(_) => {
                        std::thread::spawn(move || {
                            std::thread::sleep(Duration::from_millis(wait));
                            flush();
                        });
                    }
                }
            }
            return;
        }
        m.pres_ms = now;
        m.pres_due = false;
        let line = format!(
            "{{\"t\":\"presence\",\"client\":{},\"data\":{}}}",
            m.slot,
            data.get()
        );
        Self::broadcast(&s, Some(sid), &line);
    }

    /// The end of a member's presence window: its newest caret, if one waited, goes to the others now.
    fn flush_presence(&self, sid: &str) {
        let mut s = self.st();
        let Some(m) = s.members.get_mut(sid) else {
            return;
        };
        if !m.pres_due {
            return; // a later caret after the window went out by itself
        }
        m.pres_due = false;
        // the window is counted on the callers' clock (`now`), never mixed with this one
        m.pres_ms = m.pres_ms.saturating_add(PRESENCE_WINDOW_MS);
        let Some(data) = m.presence.clone() else {
            return;
        };
        let line = format!(
            "{{\"t\":\"presence\",\"client\":{},\"data\":{}}}",
            m.slot,
            data.get()
        );
        Self::broadcast(&s, Some(sid), &line);
    }

    /// [`Room::submit_ordered`] with `prev` = the sender's last group in the log (tests that do not exercise the order).
    #[cfg(test)]
    pub fn submit(
        &self,
        sid: &str,
        base: u64,
        cseq: u64,
        steps: Box<RawValue>,
        now: u64,
    ) -> Result<(), Refuse> {
        let prev = {
            let s = self.st();
            let slot = s.members.get(sid).map_or(0, |m| m.slot);
            s.last.get(&slot).map_or(0, |l| l.0)
        };
        self.submit_ordered(sid, base, cseq, prev, steps, now)
    }

    /// One group of steps from `sid` (steps.md 3). Taken when `prev` is the sender's last group in the log (0 = none; a group whose
    /// predecessor was not taken is refused `out_of_order`, so one client's groups never enter the log out of their order) and every
    /// record after `base` is the sender's own (a client may send a batch of groups on one base). A stale one is answered `reject`
    /// once the records after its base have reached the sender. Ok means taken in (its ack follows after the sync), dropped as a
    /// repeat, or rejected; a `Refuse` is answered to the member by the caller. The step policy (a decode of the payload) runs outside
    /// the room's lock.
    pub fn submit_ordered(
        &self,
        sid: &str,
        base: u64,
        cseq: u64,
        prev: u64,
        steps: Box<RawValue>,
        now: u64,
    ) -> Result<(), Refuse> {
        let who = {
            let mut s = self.st();
            if s.retired || s.failed || s.finishing {
                return Err(Refuse::Reason("room_closed"));
            }
            let protected = s.meta.protected_owner.is_some();
            let Some(m) = s.members.get_mut(sid) else {
                return Err(Refuse::Reason("not_joined"));
            };
            if !m.send {
                return Err(Refuse::Reason(
                    if protected && m.perms.level() != Level::View {
                        "protected"
                    } else {
                        "read_only"
                    },
                ));
            }
            let win = now / 1000;
            if m.win.0 != win {
                m.win = (win, 0);
            }
            m.win.1 += 1;
            if m.win.1 > self.lim.max_msgs_per_s {
                return Err(Refuse::Reason("rate"));
            }
            let text = steps.get();
            if text.len() > self.lim.max_step_bytes {
                return Err(Refuse::Reason("too_large"));
            }
            // the headless tool reads one group per line
            if text.contains(['\n', '\r']) {
                return Err(Refuse::Reason("bad_steps"));
            }
            Who {
                perms: m.perms.clone(),
                user: m.user.clone(),
                name: m.name.clone(),
                slot: m.slot,
                now_ms: now,
            }
        };
        let known = |k: Kind, id: u32| self.st().stamps.get(&(k, id)).cloned();
        let stamped = self
            .policy
            .admit(&who, &known, &steps)
            .map_err(Refuse::Reason)?;
        let mut s = self.st();
        if s.retired || s.failed || s.finishing {
            return Err(Refuse::Reason("room_closed"));
        }
        let head = s.base + s.recs.len() as u64;
        let Some(m) = s.members.get(sid).filter(|m| m.send) else {
            return Err(Refuse::Reason("not_joined")); // it left (or was replaced) while its payload was checked
        };
        let (slot, user, name) = (m.slot, m.user.clone(), m.name.clone());
        let last = s.last.get(&slot).copied();
        if let Some((c, q)) = last
            && cseq <= c
        {
            // a resend after a reconnect: the group is already in the log. Its ack goes out once it is synced (the first send's
            // delivery does it, to the member as it is then); an unsynced one is not acknowledged here.
            if cseq == c && q <= s.synced {
                let rec = q
                    .checked_sub(s.base + 1)
                    .and_then(|i| s.recs.get(i as usize));
                m.out.push(rec.filter(|r| r.seq == q).map_or_else(
                    || msg("ack", &format!("\"seq\":{q},\"cseq\":{cseq}")),
                    |r| ack_msg(r),
                ));
            }
            return Ok(());
        }
        let own_after = base <= head
            && base >= s.base
            && s.recs[(base - s.base) as usize..]
                .iter()
                .all(|r| r.client == slot);
        // a stale group is rejected whatever came before it: the rest of a batch whose first group was stale is stale too, and is
        // answered as such, not `out_of_order` (WP11 4.4); the order is checked for the groups that could be taken
        if own_after && prev != last.map_or(0, |l| l.0) {
            return Err(Refuse::Reason("out_of_order"));
        }
        if !own_after {
            let Some(m) = s.members.get_mut(sid) else {
                return Err(Refuse::Reason("not_joined"));
            };
            if head <= m.sent_upto {
                m.out
                    .push(msg("reject", &format!("\"head\":{head},\"cseq\":{cseq}")));
            } else {
                m.rejects.push((cseq, head));
            }
            return Ok(());
        }
        // the limit holds for the form that is logged and relayed, which stamping can make larger than the one sent
        if stamped
            .payload
            .as_ref()
            .is_some_and(|p| p.get().len() > self.lim.max_step_bytes)
        {
            return Err(Refuse::Reason("too_large"));
        }
        let mut add: HashMap<u32, usize> = HashMap::new();
        for (k, id, ..) in &stamped.records {
            if !s.stamps.contains_key(&(*k, *id)) {
                *add.entry(slot_of(*id)).or_insert(0) += 1;
            }
        }
        if add
            .iter()
            .any(|(sl, n)| s.stamp_n.get(sl).copied().unwrap_or(0) + n > MAX_STAMPS_PER_SLOT)
        {
            return Err(Refuse::Reason("quota"));
        }
        let stamped_now = stamped.payload.is_some();
        let rec = Record {
            seq: head + 1,
            client: slot,
            cseq,
            base,
            user,
            name,
            ts: now,
            steps: stamped.payload.unwrap_or(steps),
            stamped: stamped_now,
        };
        let json = serde_json::to_vec(&rec).map_err(|_| Refuse::Reason("bad_steps"))?;
        let framed = self
            .seal(LOG_AAD, &json)
            .map_err(|_| Refuse::Reason("storage"))?;
        let flen = framed.len() as u64 + 4;
        if s.log_bytes + flen > self.lim.max_log_bytes {
            return Err(Refuse::Reason("log_full"));
        }
        // one editor may not fill the whole log: a snapshot compacts it, and the rest of the room must keep room to type
        if s.quota.get(&slot).copied().unwrap_or(0) + flen
            > (self.lim.max_log_bytes / 4).max(1 << 20)
        {
            return Err(Refuse::Reason("quota"));
        }
        let mut frame = (framed.len() as u32).to_le_bytes().to_vec();
        frame.extend_from_slice(&framed);
        s.log_bytes += flen;
        *s.quota.entry(slot).or_insert(0) += flen;
        s.last.insert(slot, (cseq, rec.seq));
        for (k, id) in stamped.removed {
            s.del_stamp(k, id);
        }
        for (k, id, author, date) in stamped.records {
            s.put_stamp(k, id, (author, date));
        }
        let rec = Arc::new(rec);
        s.recs.push(rec.clone());
        s.sizes.push(flen as u32);
        let _ = self.tx.send(Job::Rec(rec, frame));
        Ok(())
    }

    /// Called by the log writer once `batch` is on disk: acks the senders and relays to the others.
    fn delivered(&self, batch: &[Arc<Record>]) {
        let mut s = self.st();
        let Some(last) = batch.last() else { return };
        s.synced = last.seq;
        let lines: Vec<(u64, u32, String, String)> = batch
            .iter()
            .map(|r| (r.seq, r.client, ack_msg(r), rec_json(r)))
            .collect();
        for m in s.members.values_mut() {
            // in log order: a run of other members' records is one `remote`, flushed before each own `ack` (an ack overtaking an
            // earlier record would leave the client with a gap, review H2)
            let mut remote: Vec<&str> = vec![];
            let flush = |remote: &mut Vec<&str>, out: &Outbox| {
                if !remote.is_empty() {
                    out.push(msg(
                        "remote",
                        &format!("\"records\":[{}]", remote.join(",")),
                    ));
                    remote.clear();
                }
            };
            for (seq, client, ack, json) in &lines {
                if *seq <= m.sent_upto {
                    continue;
                }
                if *client == m.slot && m.slot != 0 {
                    flush(&mut remote, &m.out);
                    m.out.push(ack.clone());
                } else {
                    remote.push(json.as_str());
                }
            }
            m.sent_upto = last.seq;
            flush(&mut remote, &m.out);
            let upto = m.sent_upto;
            let due: Vec<(u64, u64)> = m
                .rejects
                .iter()
                .copied()
                .filter(|&(_, h)| h <= upto)
                .collect();
            m.rejects.retain(|&(_, h)| h > upto);
            for (cseq, head) in due {
                m.out
                    .push(msg("reject", &format!("\"head\":{head},\"cseq\":{cseq}")));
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

    /// Stores `bytes` as the room's snapshot at `seq` (`model`: a model snapshot the server built, else a file) and moves the log before
    /// it to the archive. False when it is not newer than the stored one or names a seq that is not on disk yet. The disk writes happen
    /// outside the state lock.
    pub fn set_snapshot(&self, seq: u64, bytes: &[u8], model: bool) -> bool {
        let _g = self.snap_lock.lock().unwrap_or_else(|e| e.into_inner());
        {
            let s = self.st();
            if seq <= s.meta.snap_seq || seq > s.synced || s.retired || s.finishing {
                return false;
            }
        }
        let wrote = self
            .seal("snapshot.bin", bytes)
            .and_then(|b| put(&self.dir.join("snapshot.bin"), &b))
            .is_ok();
        if !wrote {
            return false;
        }
        let meta = {
            let mut s = self.st();
            s.meta.snap_seq = seq;
            s.meta.snap_model = model;
            // the order of every slot survives the records leaving (only groups on disk: a torn tail must not leave a cseq behind)
            let kept: Vec<(u32, (u64, u64))> = s
                .last
                .iter()
                .filter(|(_, l)| l.1 <= seq)
                .map(|(k, l)| (*k, *l))
                .collect();
            s.meta.last.extend(kept);
            // a restart after this compaction still knows who made what (the records leaving the log took their stamps with them)
            s.meta.stamps = s
                .stamps
                .iter()
                .map(|((k, id), (a, d))| {
                    (u8::from(*k == Kind::Revision), *id, a.clone(), d.clone())
                })
                .collect();
            Self::broadcast(&s, None, &msg("snapshot", &format!("\"seq\":{seq}")));
            // the records the snapshot contains leave memory and the log (they stay in the archive)
            let n = s.recs.iter().take_while(|r| r.seq <= seq).count();
            if n > 0 {
                let dropped: u64 = s.sizes.drain(..n).map(u64::from).sum();
                s.recs.drain(..n);
                s.base += n as u64;
                s.log_bytes = s.log_bytes.saturating_sub(dropped);
                let mut q: HashMap<u32, u64> = HashMap::new();
                for (r, z) in s.recs.iter().zip(&s.sizes) {
                    *q.entry(r.client).or_insert(0) += u64::from(*z);
                }
                s.quota = q;
                let _ = self.tx.send(Job::Compact(seq));
            }
            self.meta_bytes(&mut s)
        };
        self.write_meta(meta);
        true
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
            s.finishing = true;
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
        } else if let Some(p) = to.parent() {
            sync_dir(p);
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

    /// Returns when the log writer has done everything queued so far (tests that restart a room need the files settled).
    #[cfg(test)]
    fn barrier(&self) {
        let (tx, rx) = mpsc::channel();
        if self.tx.send(Job::Barrier(tx)).is_ok() {
            let _ = rx.recv_timeout(Duration::from_secs(30));
        }
    }

    /// A member's slot and whether it may edit.
    pub fn member_info(&self, sid: &str) -> Option<(u32, bool)> {
        self.st().members.get(sid).map(|m| (m.slot, m.edit))
    }
}

impl State {
    fn new(meta: Meta, recs: Vec<Arc<Record>>, sizes: Vec<u32>, log_bytes: u64) -> State {
        let mut last: HashMap<u32, (u64, u64)> = meta.last.iter().map(|(k, v)| (*k, *v)).collect();
        let mut quota: HashMap<u32, u64> = HashMap::new();
        for (r, z) in recs.iter().zip(&sizes) {
            last.insert(r.client, (r.cseq, r.seq));
            *quota.entry(r.client).or_insert(0) += u64::from(*z);
        }
        let base = recs.first().map_or(meta.snap_seq, |r| r.seq - 1);
        let mut stamps: HashMap<(Kind, u32), (String, String)> = meta
            .stamps
            .iter()
            .map(|(k, id, a, d)| {
                (
                    (
                        if *k == 0 {
                            Kind::Comment
                        } else {
                            Kind::Revision
                        },
                        *id,
                    ),
                    (a.clone(), d.clone()),
                )
            })
            .collect();
        stamps.extend(stamps_of(&recs));
        let mut stamp_n: HashMap<u32, usize> = HashMap::new();
        for (_, id) in stamps.keys() {
            *stamp_n.entry(slot_of(*id)).or_insert(0) += 1;
        }
        State {
            synced: base + recs.len() as u64,
            log_bytes,
            quota,
            base,
            recs,
            sizes,
            meta,
            last,
            members: HashMap::new(),
            sessions: BTreeSet::new(),
            closed_sids: BTreeSet::new(),
            keeper: None,
            order: 0,
            epoch: 0,
            empty_since: None,
            meta_ver: 0,
            finishing: false,
            retired: false,
            failed: false,
            stamps,
            stamp_n,
            graces: 0,
        }
    }
}

/// The stamps in the records kept: a record of a member's own id range names its author and date (a restart forgets none that is
/// still in the log; one already compacted away is not known, and a later edit of it keeps what the editor sent).
fn stamps_of(recs: &[Arc<Record>]) -> HashMap<(Kind, u32), (String, String)> {
    let mut out = HashMap::new();
    for r in recs {
        let t = r.steps.get();
        if !(t.contains("\"commentSet\"") || t.contains("\"revSet\"")) {
            continue;
        }
        for st in docs_coedit::decode(t.as_bytes()).unwrap_or_default() {
            match st {
                docs_coedit::Step::CommentSet { id, c: Some(c) } if id >> 21 == r.client => {
                    out.insert((Kind::Comment, id), (c.author, c.date));
                }
                docs_coedit::Step::RevSet { id, rev: Some(v) } if slot_of(id) == r.client => {
                    out.insert((Kind::Revision, id), (v.author, v.date));
                }
                _ => {}
            }
        }
    }
    out
}

/// Moves the frames of seq `first..=upto` out of `steps.log` into `steps.archive` (the log keeps the rest). Returns the new first seq.
fn compact(dir: &Path, file: &mut std::fs::File, first: u64, upto: u64) -> std::io::Result<u64> {
    if upto < first {
        return Ok(first);
    }
    let log = dir.join("steps.log");
    let b = std::fs::read(&log)?;
    let (mut at, mut n) = (0usize, upto - first + 1);
    while n > 0 && at + 4 <= b.len() {
        at += 4 + u32::from_le_bytes(b[at..at + 4].try_into().expect("4 bytes")) as usize;
        n -= 1;
    }
    let at = at.min(b.len());
    let mut a = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("steps.archive"))?;
    a.write_all(&b[..at])?;
    a.sync_data()?;
    // the open handle must go before the file under it is replaced (Windows)
    *file = std::fs::File::open(dir.join("room.json"))?;
    put(&log, &b[at..])?;
    *file = std::fs::OpenOptions::new().append(true).open(&log)?;
    Ok(upto + 1)
}

/// The log writer of one room: takes frames, waits up to `fsync_ms` (or `fsync_batch` frames) to share one sync, writes, syncs, then
/// lets the room acknowledge and relay. Ends when the room is dropped or asks it to close.
fn writer(
    rx: mpsc::Receiver<Job>,
    room: std::sync::Weak<Room>,
    mut file: std::fs::File,
    dir: PathBuf,
    mut first_seq: u64,
) {
    loop {
        let Ok(first) = rx.recv() else { return };
        let Some(r) = room.upgrade() else { return };
        let (ms, n) = (r.lim.fsync_ms, r.lim.fsync_batch.max(1));
        drop(r);
        let mut batch: Vec<(Arc<Record>, Vec<u8>)> = vec![];
        let (mut close, mut compact_to, mut barrier) = (None, None, None);
        fn take(
            j: Job,
            batch: &mut Vec<(Arc<Record>, Vec<u8>)>,
            close: &mut Option<mpsc::Sender<()>>,
            compact_to: &mut Option<u64>,
            barrier: &mut Option<mpsc::Sender<()>>,
        ) {
            match j {
                Job::Rec(r, b) => batch.push((r, b)),
                Job::Compact(u) => *compact_to = Some(u),
                Job::Close(c) => *close = Some(c),
                Job::Barrier(c) => *barrier = Some(c),
            }
        }
        take(first, &mut batch, &mut close, &mut compact_to, &mut barrier);
        let end = Instant::now() + Duration::from_millis(ms);
        while close.is_none() && compact_to.is_none() && barrier.is_none() && batch.len() < n {
            match rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(j) => take(j, &mut batch, &mut close, &mut compact_to, &mut barrier),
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
        if let Some(u) = compact_to {
            if room.upgrade().is_none() {
                return; // the room is gone: nothing may rewrite the files under whoever opens them next
            }
            match compact(&dir, &mut file, first_seq, u) {
                Ok(f) => first_seq = f,
                Err(e) => eprintln!("docserver: coedit: the step log could not be compacted: {e}"),
            }
        }
        if let Some(b) = barrier {
            let _ = b.send(());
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
            let end = Instant::now() + Duration::from_secs(30); // the disk here stalls for seconds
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

    /// Review H2: the steps.md rule on the real room, with the log's sync held 40 ms: three engine clients (`docs_coedit::Client`)
    /// send whole batches on one base. A batch of a client's own groups is taken without rejects, a reject never reaches a client
    /// before the records that caused it, and every client ends with the server's log.
    #[test]
    fn three_clients_with_batches_converge_on_the_real_room() {
        use docs_coedit::client::{Client, Entry};
        use docs_coedit::{Step, apply_group, decode};
        use wordcraft_doc::{Document, Run, StoryRef};
        let d = dir("batches");
        let mut l = lim();
        l.max_step_bytes = 64 << 10;
        l.fsync_ms = 40;
        let room = make(&d, l);
        let base = Document::from_text("hello world\nsecond line\nthird");
        let names = ["a", "b", "c"];
        let mut peers: Vec<Peer> = names
            .iter()
            .map(|n| Peer::join(&room, n, true, 0).unwrap())
            .collect();
        for p in &mut peers {
            p.wait("welcome");
        }
        let mut cl: Vec<(Client, Document)> = (0..3)
            .map(|i| (Client::new(base.clone(), 0, i as u32 + 1), base.clone()))
            .collect();
        let (mut rejects, mut groups) = (0u64, 0u64);
        let mut seed = 11u64;
        let mut rnd = |n: usize| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n.max(1)
        };
        let (mut solo_rejects, mut solo_batch) = (None, 0);
        for round in 0..50 {
            if round == 10 {
                solo_rejects = Some(rejects);
            }
            for (i, (c, local)) in cl.iter_mut().enumerate() {
                // a few keystrokes (groups) per client per round; the first 10 rounds only client 0 types
                for _ in 0..if round < 10 && i > 0 { 0 } else { 1 + rnd(4) } {
                    let p = rnd(3) as u32;
                    let len = local.body[p as usize].as_para().map_or(0, |x| x.text.len());
                    let off = rnd(len + 1);
                    let t = ["x", "y", "z"][i].to_string();
                    let st = Step::TextIns {
                        s: StoryRef::Body,
                        p: vec![p],
                        off,
                        text: t,
                        runs: vec![Run {
                            len: 1,
                            props: Default::default(),
                        }],
                        objs: vec![],
                    };
                    apply_group(local, std::slice::from_ref(&st));
                    c.local(vec![st], true);
                    groups += 1;
                }
                let out = c.outgoing();
                if round < 10 {
                    solo_batch = solo_batch.max(out.len());
                }
                for g in out {
                    let payload = String::from_utf8(g.payload).unwrap();
                    if let Err(Refuse::Reason(r)) = room.submit_ordered(
                        names[i],
                        g.base,
                        g.cseq,
                        g.prev,
                        raw(&payload),
                        1000 + round,
                    ) {
                        c.on_refused(g.cseq, r, local);
                    }
                }
            }
            // what reached each client so far
            for (i, p) in peers.iter_mut().enumerate() {
                let (c, local) = &mut cl[i];
                for m in p.quiet() {
                    match m["t"].as_str() {
                        Some("ack") => {
                            let e = Entry {
                                seq: m["seq"].as_u64().unwrap(),
                                mine: m["cseq"].as_u64(),
                                payload: vec![],
                            };
                            c.on_entries(&[e], local);
                        }
                        Some("remote") => {
                            let es: Vec<Entry> = m["records"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .map(|r| Entry {
                                    seq: r["seq"].as_u64().unwrap(),
                                    mine: None,
                                    payload: r["steps"].to_string().into_bytes(),
                                })
                                .collect();
                            c.on_entries(&es, local);
                        }
                        Some("reject") => {
                            rejects += 1;
                            let head = m["head"].as_u64().unwrap();
                            assert!(
                                c.seq >= head,
                                "a reject for head {head} overtook its records (client at {})",
                                c.seq
                            );
                            c.on_reject(m["cseq"].as_u64().unwrap(), head);
                        }
                        _ => {}
                    }
                }
            }
        }
        // settle: no new typing, deliver until every client is idle
        for _ in 0..200 {
            if cl.iter().all(|(c, _)| c.idle() && c.seq == room.head()) {
                break;
            }
            for (i, (c, local)) in cl.iter_mut().enumerate() {
                for g in c.outgoing() {
                    let payload = String::from_utf8(g.payload).unwrap();
                    if let Err(Refuse::Reason(r)) =
                        room.submit_ordered(names[i], g.base, g.cseq, g.prev, raw(&payload), 5000)
                    {
                        c.on_refused(g.cseq, r, local);
                    }
                }
                for m in peers[i].quiet() {
                    match m["t"].as_str() {
                        Some("ack") => {
                            c.on_entries(
                                &[Entry {
                                    seq: m["seq"].as_u64().unwrap(),
                                    mine: m["cseq"].as_u64(),
                                    payload: vec![],
                                }],
                                local,
                            );
                        }
                        Some("remote") => {
                            let es: Vec<Entry> = m["records"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .map(|r| Entry {
                                    seq: r["seq"].as_u64().unwrap(),
                                    mine: None,
                                    payload: r["steps"].to_string().into_bytes(),
                                })
                                .collect();
                            c.on_entries(&es, local);
                        }
                        Some("reject") => {
                            rejects += 1;
                            let head = m["head"].as_u64().unwrap();
                            assert!(c.seq >= head);
                            c.on_reject(m["cseq"].as_u64().unwrap(), head);
                        }
                        _ => {}
                    }
                }
            }
        }
        assert!(
            cl.iter().all(|(c, _)| c.idle() && c.seq == room.head()),
            "every client idle and at the head"
        );
        let mut want = base.clone();
        for p in room.steps_after(0) {
            apply_group(&mut want, &decode(p.get().as_bytes()).unwrap());
        }
        let txt = |d: &Document| {
            d.body
                .iter()
                .filter_map(|b| b.as_para().map(|p| p.text.clone()))
                .collect::<Vec<_>>()
        };
        for (i, (c, local)) in cl.iter().enumerate() {
            assert!(
                c.confirmed == want,
                "client {i} confirmed at {}: {:?} vs log {:?} ({} groups logged, stats {:?})",
                c.seq,
                txt(&c.confirmed),
                txt(&want),
                room.head(),
                c.stats
            );
            assert!(*local == want, "client {i} editor: {:?}", txt(local));
        }
        assert_eq!(room.head(), groups, "every keystroke in the log once");
        // alone, a client's batches on one base are taken whole (the old base == head rule rejected all but the first of each)
        assert!(solo_batch > 1, "the solo part sent batches");
        assert_eq!(
            solo_rejects,
            Some(0),
            "rejects while one client typed alone"
        );
        assert!(rejects > 0, "the concurrent part had real conflicts");
        room.retire(9);
    }

    /// Feeds what reached `p` to the engine client `c` (welcome tail, acks, remote records, rejects) after sending what it has; the
    /// refusals it got, in order.
    fn pump(
        room: &Room,
        sid: &str,
        slot: u64,
        p: &mut Peer,
        c: &mut docs_coedit::client::Client,
        local: &mut wordcraft_doc::Document,
        now: u64,
    ) -> Vec<&'static str> {
        use docs_coedit::client::Entry;
        let mut refused = vec![];
        for g in c.outgoing() {
            let payload = String::from_utf8(g.payload).unwrap();
            if let Err(Refuse::Reason(r)) =
                room.submit_ordered(sid, g.base, g.cseq, g.prev, raw(&payload), now)
            {
                refused.push(r);
                c.on_refused(g.cseq, r, local);
            }
        }
        let recs = |v: &Value| -> Vec<Entry> {
            v.as_array()
                .unwrap()
                .iter()
                .map(|r| Entry {
                    seq: r["seq"].as_u64().unwrap(),
                    mine: (r["client"].as_u64() == Some(slot)).then(|| r["cseq"].as_u64().unwrap()),
                    payload: r["steps"].to_string().into_bytes(),
                })
                .collect()
        };
        for m in p.quiet() {
            match m["t"].as_str() {
                Some("welcome") | Some("remote") => {
                    c.on_entries(&recs(&m["records"]), local);
                }
                Some("ack") => {
                    let e = Entry {
                        seq: m["seq"].as_u64().unwrap(),
                        mine: m["cseq"].as_u64(),
                        payload: vec![],
                    };
                    c.on_entries(&[e], local);
                }
                Some("reject") => {
                    c.on_reject(m["cseq"].as_u64().unwrap(), m["head"].as_u64().unwrap())
                }
                _ => {}
            }
        }
        refused
    }

    fn ins(
        local: &mut wordcraft_doc::Document,
        c: &mut docs_coedit::client::Client,
        p: u32,
        off: usize,
        t: &str,
    ) {
        use docs_coedit::{Step, apply_group};
        use wordcraft_doc::{Run, StoryRef};
        let st = Step::TextIns {
            s: StoryRef::Body,
            p: vec![p],
            off,
            text: t.into(),
            runs: vec![Run {
                len: t.chars().count(),
                props: Default::default(),
            }],
            objs: vec![],
        };
        apply_group(local, std::slice::from_ref(&st));
        c.local(vec![st], true);
    }

    /// Second review N1 and H1 on the real room: a batch whose first group the server refuses (too large) has its later groups refused
    /// `out_of_order` (they were typed after it), never logged as written; the client takes the first back, sends the rest rebased,
    /// and everyone converges. A payload no replica can read is refused by the server's `DocsPolicy` before it is logged. Then the
    /// other client goes offline, types, reconnects with the tail in its welcome, and converges too.
    #[test]
    fn a_refused_group_holds_back_the_rest_of_its_batch_and_a_reconnect_converges() {
        use docs_coedit::client::Client;
        use docs_coedit::{apply_group, decode};
        use wordcraft_doc::Document;
        let d = dir("refusal");
        let mut l = lim();
        l.max_step_bytes = 4096;
        let room = Room::create(
            &d,
            "r1",
            "p",
            "k",
            "docx",
            b"base",
            None,
            l,
            None,
            Arc::new(super::super::DocsPolicy),
            1,
        )
        .unwrap();
        let base = Document::from_text("hello world\nsecond line");
        let (mut pa, mut pb) = (
            Peer::join(&room, "a", true, 0).unwrap(),
            Peer::join(&room, "b", true, 0).unwrap(),
        );
        let (mut a, mut b) = (
            Client::new(base.clone(), 0, 1),
            Client::new(base.clone(), 0, 2),
        );
        let (mut la, mut lb) = (base.clone(), base.clone());
        pump(&room, "a", 1, &mut pa, &mut a, &mut la, 10);
        pump(&room, "b", 2, &mut pb, &mut b, &mut lb, 10);
        // H1: the server reads every payload: one nobody can read never enters the log
        assert_eq!(
            room.submit_ordered("a", 0, 99, 0, raw(r#"{"v":1,"steps":[{"nope":1}]}"#), 11),
            Err(Refuse::Reason("bad_steps"))
        );
        // N1: a paste too large for the server, then a keystroke typed after it, in one batch
        ins(&mut la, &mut a, 0, 5, &"P".repeat(5000));
        ins(&mut la, &mut a, 0, 0, "k");
        let r = pump(&room, "a", 1, &mut pa, &mut a, &mut la, 12);
        assert_eq!(
            r,
            ["too_large", "out_of_order"],
            "the keystroke after the refused paste is not logged as written"
        );
        assert_eq!(room.head(), 0);
        for t in 0..100 {
            pump(&room, "a", 1, &mut pa, &mut a, &mut la, 20 + t);
            pump(&room, "b", 2, &mut pb, &mut b, &mut lb, 20 + t);
            if a.idle()
                && b.idle()
                && a.seq == room.head()
                && b.seq == room.head()
                && room.head() > 0
            {
                break;
            }
        }
        assert_eq!(room.head(), 1, "the keystroke, rebased");
        // N3-style reconnect: b drops off, types, comes back with the seq it holds; a types meanwhile
        drop(pb);
        room.leave("b", 30);
        ins(&mut lb, &mut b, 1, 0, "B");
        ins(&mut la, &mut a, 1, 3, "A");
        for t in 0..20 {
            pump(&room, "a", 1, &mut pa, &mut a, &mut la, 40 + t);
        }
        let mut pb = Peer::join(&room, "b", true, b.reconnect()).unwrap();
        for t in 0..100 {
            pump(&room, "a", 1, &mut pa, &mut a, &mut la, 70 + t);
            pump(&room, "b", 2, &mut pb, &mut b, &mut lb, 70 + t);
            if a.idle()
                && b.idle()
                && a.seq == room.head()
                && b.seq == room.head()
                && room.head() == 3
            {
                break;
            }
        }
        let mut want = base.clone();
        for p in room.steps_after(0) {
            apply_group(&mut want, &decode(p.get().as_bytes()).unwrap());
        }
        let txt = |d: &Document| {
            d.body
                .iter()
                .filter_map(|b| b.as_para().map(|p| p.text.clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(room.head(), 3, "{:?} {:?}", txt(&la), txt(&lb));
        for (n, c, l) in [("a", &a, &la), ("b", &b, &lb)] {
            assert!(
                c.confirmed == want && *l == want,
                "{n}: {:?} vs log {:?}",
                txt(l),
                txt(&want)
            );
        }
        assert!(
            !txt(&want)[0].contains('P'),
            "the refused paste left every replica"
        );
        room.retire(99);
    }

    /// Second review N1 (restart, compaction) and N3 (a resync of the same session): a slot whose groups all went to the archive keeps
    /// its order across a restart; `welcome` names its last group, and a client made fresh for the session continues after it.
    #[test]
    fn a_slots_order_survives_compaction_and_restart_and_a_fresh_client_continues_after_it() {
        use docs_coedit::client::Client;
        use wordcraft_doc::Document;
        let d = dir("order");
        let room = make(&d, lim());
        let (mut pa, mut pb) = (
            Peer::join(&room, "a", true, 0).unwrap(),
            Peer::join(&room, "b", true, 0).unwrap(),
        );
        pa.wait("welcome");
        pb.wait("welcome");
        room.submit_ordered("a", 0, 1, 0, raw("{}"), 10).unwrap();
        pa.wait("ack");
        room.submit_ordered("a", 1, 2, 1, raw("{}"), 11).unwrap();
        pa.wait("ack");
        room.submit_ordered("b", 2, 1, 0, raw("{}"), 12).unwrap();
        pb.wait("ack");
        assert!(room.set_snapshot(3, b"snap-3", false));
        room.barrier();
        drop((pa, pb));
        drop(room);
        std::thread::sleep(Duration::from_millis(50));
        let room = Room::open(&d, "r1", lim(), None, Arc::new(EditOnly)).unwrap();
        assert_eq!(
            (room.head(), room.records_after(0).len()),
            (3, 0),
            "every record went to the archive"
        );
        let mut pa = Peer::join(&room, "a", true, 3).unwrap();
        let w = pa.wait("welcome");
        assert_eq!(w["last"], 2);
        // the web client refuses a group over this itself (a larger message would close the socket, WP6)
        assert_eq!(w["max_step"], lim().max_step_bytes);
        // a resend of an archived group is still known (no second copy), and the order still checked
        room.submit_ordered("a", 3, 2, 1, raw("{}"), 20).unwrap();
        assert_eq!(pa.wait("ack")["seq"], 2);
        assert_eq!(
            room.submit_ordered("a", 3, 3, 0, raw("{}"), 21),
            Err(Refuse::Reason("out_of_order"))
        );
        room.submit_ordered("a", 3, 3, 2, raw(r#"{"n":3}"#), 22)
            .unwrap();
        assert_eq!(pa.wait("ack")["seq"], 4);
        // the session reloads (a resync): a new connection, a client made fresh from the document at seq 4
        let mut pa = Peer::join(&room, "a", true, 4).unwrap();
        let last = pa.wait("welcome")["last"].as_u64().unwrap();
        assert_eq!(last, 3);
        let doc = Document::from_text("x");
        let (mut stale, mut fresh) = (
            Client::new(doc.clone(), 4, 1),
            Client::new(doc.clone(), 4, 1),
        );
        let (mut ls, mut lf) = (doc.clone(), doc.clone());
        // without the welcome's `last` its first group reuses cseq 1: taken as a resend, never logged, never answered
        ins(&mut ls, &mut stale, 0, 0, "s");
        pump(&room, "a", 1, &mut pa, &mut stale, &mut ls, 30);
        pump(&room, "a", 1, &mut pa, &mut stale, &mut ls, 31);
        assert_eq!(
            (room.head(), stale.idle()),
            (4, false),
            "the edit is swallowed"
        );
        fresh.welcomed(last);
        ins(&mut lf, &mut fresh, 0, 0, "f");
        for t in 0..20 {
            pump(&room, "a", 1, &mut pa, &mut fresh, &mut lf, 40 + t);
            if fresh.idle() {
                break;
            }
        }
        assert_eq!((room.head(), fresh.idle(), fresh.seq), (5, true, 5));
        room.retire(99);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// WP11 4.4: a batch of three groups on a stale base is rejected group by group, each told the head; none is refused
    /// `out_of_order` because the one before it was stale. The resent batch on the new head is taken whole, in order.
    #[test]
    fn the_rest_of_a_stale_batch_is_rejected_not_refused_out_of_order() {
        let d = dir("stalebatch");
        let room = make(&d, lim());
        let mut a = Peer::join(&room, "a", true, 0).unwrap();
        let mut b = Peer::join(&room, "b", true, 0).unwrap();
        a.wait("welcome");
        b.wait("welcome");
        room.submit_ordered("a", 0, 1, 0, raw("{}"), 5).unwrap();
        a.wait("ack");
        for c in 1..=3 {
            assert_eq!(
                room.submit_ordered("b", 0, c, c - 1, raw("{}"), 6),
                Ok(()),
                "group {c} of the stale batch"
            );
        }
        let rejects: Vec<(u64, u64)> = (0..3)
            .map(|_| {
                let r = b.wait("reject");
                (r["cseq"].as_u64().unwrap(), r["head"].as_u64().unwrap())
            })
            .collect();
        assert_eq!(rejects, [(1, 1), (2, 1), (3, 1)]);
        assert!(!b.seen.iter().any(|m| m["t"] == "refused"), "{:?}", b.seen);
        for c in 1..=3 {
            room.submit_ordered("b", 1, c, c - 1, raw("{}"), 7).unwrap();
        }
        let seqs: Vec<u64> = (0..3)
            .map(|_| b.wait("ack")["seq"].as_u64().unwrap())
            .collect();
        assert_eq!(seqs, [2, 3, 4]);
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
        assert!(room.set_snapshot(3, b"snap-3", false));
        room.barrier();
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
        let mut b = Peer::join(&room, "b", true, 3).unwrap();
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
            (Some(1), json!({"sel": [1, 2]})),
            "the viewer before it took no slot"
        );
        // faster than 20 a second: kept, the newest relayed when the window ends (not dropped)
        room.presence("a", raw(r#"{"sel":[3]}"#), 1010);
        std::thread::sleep(Duration::from_millis(200));
        let q: Vec<Value> = b
            .quiet()
            .into_iter()
            .filter(|m| m["t"] == "presence")
            .collect();
        assert_eq!(
            q.iter().map(|m| m["data"].clone()).collect::<Vec<_>>(),
            [json!({"sel": [3]})]
        );
        let mut c = Peer::join(&room, "c", false, 1).unwrap();
        let w = c.wait("welcome");
        assert_eq!(
            w["peers"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["user"] == "user-a")
                .unwrap()["presence"],
            json!({"sel": [3]})
        );
        assert_eq!(room.head(), 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_finish_ignores_viewers_and_a_closing_session_never_comes_back() {
        let d = dir("finish");
        let room = make(&d, lim());
        let mut a = Peer::join(&room, "a", true, 0).unwrap();
        a.wait("welcome");
        let mut v = Peer::join(&room, "v", false, 0).unwrap();
        v.wait("welcome");
        // the last editor closes while a viewer is connected: a viewer joining in the grace changes nothing
        assert_eq!(room.close_session("a"), (true, 0));
        room.leave("a", 5);
        let e = room.begin_closing("a");
        let _w = Peer::join(&room, "w", false, 0).unwrap();
        assert_eq!(room.epoch(), e, "a viewer does not bump the epoch");
        assert_eq!(
            Peer::join(&room, "a", true, 0).err(),
            Some("room_closed"),
            "the closing session is not let back in"
        );
        // an editor who joins in the grace cancels the finish
        let _b = Peer::join(&room, "b", true, 0).unwrap();
        assert!(room.try_finish(Some(e)).is_none());
        room.leave("b", 6);
        room.close_session("b");
        let e = room.begin_closing("b");
        assert!(
            room.try_finish(Some(e)).is_some(),
            "viewers are still connected, the finish goes on"
        );
        assert!(room.try_finish(None).is_none(), "taken once");
        assert_eq!(
            Peer::join(&room, "x", true, 0).err(),
            Some("room_closed"),
            "nobody joins a room that is finishing"
        );
        assert_eq!(
            room.submit("v", 0, 1, raw("{}"), 5),
            Err(Refuse::Reason("room_closed"))
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_snapshot_compacts_the_log_and_an_old_client_must_reload() {
        let d = dir("compact");
        let room = make(
            &d,
            Limits {
                max_users: 5,
                ..lim()
            },
        );
        let mut a = Peer::join(&room, "a", true, 0).unwrap();
        a.wait("welcome");
        for i in 1..=4u64 {
            room.submit("a", i - 1, i, raw(&format!(r#"{{"n":{i}}}"#)), 10 + i)
                .unwrap();
            a.wait("ack");
        }
        assert!(
            !room.set_snapshot(9, b"future", false),
            "not a seq that exists"
        );
        assert!(room.set_snapshot(3, b"snap-3", false));
        assert_eq!(
            (room.head(), room.synced(), room.steps_after(0).len()),
            (4, 4, 1),
            "memory keeps only the tail"
        );
        assert_eq!(Peer::join(&room, "b", true, 1).err(), Some("resync"));
        let mut c = Peer::join(&room, "c", true, 3).unwrap();
        assert_eq!(c.wait("welcome")["records"].as_array().unwrap().len(), 1);
        room.submit("a", 4, 5, raw(r#"{"n":5}"#), 20).unwrap();
        a.wait("ack");
        room.barrier();
        drop((a, c));
        drop(room);
        std::thread::sleep(Duration::from_millis(100));
        assert!(
            d.join("rooms/r1/steps.archive").exists(),
            "the older frames are kept, not deleted"
        );
        let room = Room::open(&d, "r1", lim(), None, Arc::new(EditOnly)).unwrap();
        assert_eq!(
            (room.head(), room.snap_seq(), room.steps_after(3).len()),
            (5, 3, 2)
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn small_refusals_a_newline_a_slot_limit_a_cap_on_the_queue() {
        let d = dir("small");
        let room = make(
            &d,
            Limits {
                max_users: 2000,
                ..lim()
            },
        );
        let mut a = Peer::join(&room, "a", true, 0).unwrap();
        a.wait("welcome");
        assert_eq!(
            room.submit("a", 0, 1, raw("{\"x\":\n1}"), 5),
            Err(Refuse::Reason("bad_steps")),
            "one group per line"
        );
        room.presence("a", raw(&format!("\"{}\"", "p".repeat(3000))), 1000);
        assert!(a.quiet().iter().all(|m| m["t"] != "presence"));
        // the slots run out at 1023: the next editor joins as a viewer
        room.st().meta.next_slot = MAX_SLOT;
        Peer::join(&room, "last", true, 0).unwrap();
        let mut late = Peer::join(&room, "late", true, 0).unwrap();
        let w = late.wait("welcome");
        assert_eq!(
            (
                w["edit"].clone(),
                w["client"].as_u64(),
                w["reason"].as_str()
            ),
            (json!(false), Some(0), Some("slots_full"))
        );
        // a consumer that never reads is cut off, the queue stops growing
        let o = Outbox::default();
        for i in 0..(MAX_QUEUE + 10) {
            o.push(i.to_string());
        }
        assert!(o.is_closed() && o.take(0).0.len() == MAX_QUEUE);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// WP12 security review S4, S5: a member's queue is bounded in bytes too (a reader that never moves its cursor kept 4096 large
    /// messages, a gigabyte), and sessions that may not edit cannot take the last quarter of the places.
    #[test]
    fn a_queue_is_bounded_in_bytes_and_viewers_leave_places_for_editors() {
        let d = dir("wp12-sec");
        let room = make(
            &d,
            Limits {
                max_users: 4,
                ..lim()
            },
        );
        let v1 = Peer::join(&room, "v1", false, 0).unwrap();
        Peer::join(&room, "v2", false, 0).unwrap();
        Peer::join(&room, "v3", false, 0).unwrap();
        assert_eq!(Peer::join(&room, "v4", false, 0).err(), Some("room_full"));
        Peer::join(&room, "e1", true, 0).unwrap();
        assert_eq!(Peer::join(&room, "e2", true, 0).err(), Some("room_full"));
        // the welcome is in; a reader that never takes anything is cut off at the room's byte cap, not after 4096 messages
        let cap = lim().queue_bytes();
        assert!(
            cap >= 2 * (lim().max_log_bytes as usize),
            "a welcome (at most the log) always fits"
        );
        let big = "x".repeat(1 << 20);
        for _ in 0..(cap >> 20) + 1 {
            v1.out.push(big.clone());
        }
        assert!(v1.out.is_closed());
        assert!(v1.out.take(0).0.iter().map(String::len).sum::<usize>() <= cap);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_resend_of_an_unsynced_group_is_not_acknowledged_before_the_sync() {
        let d = dir("unsynced");
        let room = make(
            &d,
            Limits {
                fsync_ms: 400,
                ..lim()
            },
        );
        let mut a = Peer::join(&room, "a", true, 0).unwrap();
        a.wait("welcome");
        room.submit("a", 0, 1, raw("{}"), 5).unwrap();
        room.submit("a", 0, 1, raw("{}"), 6).unwrap(); // the resend, still inside the sync window
        assert!(
            std::iter::once(()).all(|()| a.out.take(0).0.iter().all(|m| !m.contains("\"ack\""))),
            "no ack before the record is on disk"
        );
        assert_eq!(a.wait("ack")["seq"], 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_new_room_over_an_old_folder_moves_it_aside_and_a_bad_tail_is_kept() {
        let d = dir("m10");
        let room = make(&d, lim());
        let mut a = Peer::join(&room, "a", true, 0).unwrap();
        a.wait("welcome");
        room.submit("a", 0, 1, raw("{}"), 5).unwrap();
        a.wait("ack");
        drop((a, room));
        std::thread::sleep(Duration::from_millis(50));
        // a room that was not opened (its meta unreadable) and is created again: the old log is not appended to
        std::fs::write(d.join("rooms/r1/room.json"), b"garbage").unwrap();
        assert!(Room::open(&d, "r1", lim(), None, Arc::new(EditOnly)).is_none());
        let room = make(&d, lim());
        assert_eq!(room.head(), 0);
        let aside = std::fs::read_dir(d.join("rooms"))
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with("r1.closed-")
            })
            .count();
        assert_eq!(
            aside, 1,
            "the old folder with its acknowledged record is still there"
        );
        // a record in the middle that cannot be read: what follows is moved to a side file, not truncated away
        let mut a = Peer::join(&room, "a", true, 0).unwrap();
        a.wait("welcome");
        room.submit("a", 0, 1, raw("{}"), 5).unwrap();
        a.wait("ack");
        drop((a, room));
        std::thread::sleep(Duration::from_millis(50));
        let log = d.join("rooms/r1/steps.log");
        let mut b = std::fs::read(&log).unwrap();
        b.extend_from_slice(&[3, 0, 0, 0, b'x', b'y', b'z']);
        std::fs::write(&log, &b).unwrap();
        let room = Room::open(&d, "r1", lim(), None, Arc::new(EditOnly)).unwrap();
        assert_eq!(room.head(), 1);
        assert!(std::fs::read_dir(d.join("rooms/r1")).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("steps.log.bad-")
        }));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// `cargo test -p docserver --lib coedit_measure -- --ignored --nocapture`: ack latency and throughput of one room on this disk (PLAN 16.4 O10).
    #[test]
    #[ignore]
    fn coedit_measure_ack_latency_and_throughput() {
        for fsync_ms in [1u64, 50] {
            let d = dir(&format!("measure{fsync_ms}"));
            let room = make(
                &d,
                Limits {
                    max_users: 10,
                    max_msgs_per_s: 1_000_000,
                    max_log_bytes: 1 << 30,
                    fsync_ms,
                    ..lim()
                },
            );
            let mut peers: Vec<Peer> = ["a", "b", "c"]
                .iter()
                .map(|s| Peer::join(&room, s, true, 0).unwrap())
                .collect();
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
                room.submit(who, i, i / 3 + 1, step.clone(), 1000 + i)
                    .unwrap();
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

    /// p9-web review: a burst of carets faster than the window reaches the others as its first and its last one; the last one is never
    /// dropped (it was, and the others kept a stale caret until the next move).
    #[test]
    fn the_last_caret_of_a_burst_reaches_the_others() {
        let d =
            std::env::temp_dir().join(format!("docserver-presence-burst-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let room = make(&d, lim());
        let mut a = Peer::join(&room, "a", true, 0).unwrap();
        let mut b = Peer::join(&room, "b", true, 0).unwrap();
        a.wait("welcome");
        b.wait("welcome");
        for i in 0..10u64 {
            room.presence("a", raw(&format!("{{\"n\":{i}}}")), 5000 + i * 4);
        }
        std::thread::sleep(Duration::from_millis(200)); // the window's end, with room for a loaded machine
        let got: Vec<Value> = b
            .quiet()
            .into_iter()
            .filter(|m| m["t"] == "presence")
            .map(|m| m["data"]["n"].clone())
            .collect();
        assert_eq!(
            got,
            [json!(0), json!(9)],
            "the first at once, the newest at the end of the window, none between"
        );
        // the window is counted from the last relayed one: a caret after it goes at once
        room.presence("a", raw(r#"{"n":10}"#), 5100);
        let got: Vec<Value> = b
            .quiet()
            .into_iter()
            .filter(|m| m["t"] == "presence")
            .map(|m| m["data"]["n"].clone())
            .collect();
        assert_eq!(got, [json!(10)]);
        room.retire(9);
        let _ = std::fs::remove_dir_all(&d);
    }

    // ---- WP8: levels, stamping and the registry (PLAN 10.2)

    fn lperms(level: &str) -> Perms {
        Perms {
            edit: level == "edit",
            download: true,
            print: true,
            review: level == "review",
            comment: level == "comment",
        }
    }

    fn join_as(room: &Room, sid: &str, level: &str, seq: u64) -> Peer {
        let out = Arc::new(Outbox::default());
        room.join(JoinReq {
            sid: sid.into(),
            user: format!("user-{sid}"),
            name: format!("Name {sid}"),
            perms: lperms(level),
            seq,
            out: out.clone(),
            poll: false,
            token_exp: u64::MAX,
            now: 100,
        })
        .unwrap();
        Peer {
            out,
            cur: 0,
            seen: vec![],
        }
    }

    fn policy_room(tag: &str) -> (PathBuf, Arc<Room>) {
        policy_room_with(tag, 64 << 10)
    }

    fn policy_room_with(tag: &str, max_step_bytes: usize) -> (PathBuf, Arc<Room>) {
        let d = dir(tag);
        let mut l = lim();
        l.max_step_bytes = max_step_bytes;
        l.max_users = 8;
        let room = Room::create(
            &d,
            "r1",
            "p",
            "k",
            "docx",
            b"base",
            None,
            l,
            None,
            Arc::new(super::super::DocsPolicy),
            1,
        )
        .unwrap();
        (d, room)
    }

    fn payload(steps: Vec<Value>) -> Box<RawValue> {
        raw(&serde_json::json!({"v": 1, "steps": steps}).to_string())
    }
    fn comment_step(id: u64, author: &str, date: &str) -> Value {
        serde_json::json!({"commentSet": {"id": id, "c": {"author": author, "initials": "", "date": date, "parent": null, "resolved": false, "part": (id >> 21 << 21) + 900}}})
    }
    fn anchor_step(id: u64) -> Value {
        serde_json::json!({"textIns": {"s": "body", "p": [0], "off": 0, "text": "\u{FFFC}", "runs": [{"len": 3}], "objs": [{"type": "commentStart", "id": id}]}})
    }
    fn typed(txt: &str, rev: u64) -> Value {
        serde_json::json!({"textIns": {"s": "body", "p": [0], "off": 0, "text": txt, "runs": [{"len": txt.len(), "props": {"ins": rev}}]}})
    }

    #[test]
    fn a_session_sends_what_its_level_allows_and_a_refusal_names_the_row() {
        let (d, room) = policy_room("levels");
        let mut v = join_as(&room, "v", "view", 0);
        let w = v.wait("welcome");
        assert_eq!(
            (w["edit"].clone(), w["level"].clone()),
            (false.into(), "view".into())
        );
        let mut c = join_as(&room, "c", "comment", 0);
        let w = c.wait("welcome");
        assert_eq!(
            (
                w["edit"].clone(),
                w["level"].clone(),
                w["name"].clone(),
                w["client"].clone()
            ),
            (true.into(), "comment".into(), "Name c".into(), 1.into())
        );
        let mut r = join_as(&room, "r", "review", 0);
        assert_eq!(r.wait("welcome")["level"], "review");
        let mut e = join_as(&room, "e", "edit", 0);
        assert_eq!(e.wait("welcome")["client"], 3);
        let (cs, rs) = (1u64 << 21, 2u64 << 21);
        // view: nothing
        assert_eq!(
            room.submit("v", 0, 1, payload(vec![typed("a", 1)]), 5),
            Err(Refuse::Reason("read_only"))
        );
        // comment: its own comment and anchor in; text, someone else's comment, a revision, structure out
        assert_eq!(
            room.submit(
                "c",
                0,
                1,
                payload(vec![
                    comment_step(cs + 1, "Name c", "x"),
                    anchor_step(cs + 1)
                ]),
                5
            ),
            Ok(())
        );
        for bad in [
            vec![typed("hi", cs + 5)],
            vec![comment_step(rs + 1, "Name c", "x")],
            vec![
                serde_json::json!({"revSet": {"id": cs + 2, "rev": {"kind": "insert", "author": "Name c", "date": "x"}}}),
            ],
            vec![serde_json::json!({"textDel": {"s": "body", "p": [0], "from": 0, "to": 1}})],
            vec![serde_json::json!({"blockDel": {"s": "body", "p": [0]}})],
        ] {
            assert_eq!(
                room.submit("c", room.head(), 100, payload(bad.clone()), 5),
                Err(Refuse::Reason("forbidden")),
                "{bad:?}"
            );
        }
        // review: tracked text in, untracked out, accept (clear the mark) out
        let rev = serde_json::json!({"revSet": {"id": rs + 1, "rev": {"kind": "insert", "author": "Name r", "date": "x"}}});
        assert_eq!(
            room.submit(
                "r",
                room.head(),
                1,
                payload(vec![rev, typed("hi", rs + 1)]),
                5
            ),
            Ok(())
        );
        assert_eq!(
            room.submit("r", room.head(), 2, payload(vec![typed("hi", 0)]), 5),
            Err(Refuse::Reason("forbidden"))
        );
        let accept = serde_json::json!({"textFmt": {"s": "body", "p": [0], "from": 0, "to": 2, "set": {}, "clear": ["ins"]}});
        assert_eq!(
            room.submit("r", room.head(), 2, payload(vec![accept]), 5),
            Err(Refuse::Reason("forbidden"))
        );
        // edit: all, and accept/reject of the review session's change
        let reject = vec![
            serde_json::json!({"textDel": {"s": "body", "p": [0], "from": 0, "to": 2}}),
            serde_json::json!({"revSet": {"id": rs + 1}}),
        ];
        assert_eq!(room.submit("e", room.head(), 1, payload(reject), 5), Ok(()));
        // a payload that does not parse, and a passthrough part, are refused to every level
        assert_eq!(
            room.submit("e", room.head(), 2, raw("{}"), 5),
            Err(Refuse::Reason("bad_steps"))
        );
        let pass =
            serde_json::json!({"mediaSet": {"pass": true, "key": "vbaProject.bin", "b64": "AA=="}});
        assert_eq!(
            room.submit("e", room.head(), 2, payload(vec![pass]), 5),
            Err(Refuse::Reason("passthrough"))
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_server_stamps_acks_the_logged_form_and_remembers_who_made_what() {
        let (d, room) = policy_room("stamp");
        let mut a = join_as(&room, "a", "edit", 0);
        a.wait("welcome");
        let mut b = join_as(&room, "b", "edit", 0);
        b.wait("welcome");
        let (a_id, now) = ((1u64 << 21) + 1, 1_800_000_000_000u64);
        // A's comment: the date is the server's, the author is A's name, and A's ack carries the logged payload
        room.submit(
            "a",
            0,
            1,
            payload(vec![comment_step(a_id, "Name a", "browser clock")]),
            now,
        )
        .unwrap();
        let ack = a.wait("ack");
        let logged = ack["steps"]["steps"][0]["commentSet"]["c"].clone();
        assert_eq!(
            (logged["author"].clone(), logged["date"].clone()),
            ("Name a".into(), "2027-01-15T08:00:00Z".into())
        );
        let rec = b.wait("remote");
        assert_eq!(
            rec["records"][0]["steps"]["steps"][0]["commentSet"]["c"]["date"],
            "2027-01-15T08:00:00Z"
        );
        assert_eq!(rec["records"][0]["name"], "Name a");
        // B resolves A's comment, claiming another author and date: the room's stamp wins
        let mut forged = comment_step(a_id, "Mallory", "1999-01-01T00:00:00Z");
        forged["commentSet"]["c"]["resolved"] = true.into();
        room.submit("b", 1, 1, payload(vec![forged]), now + 5000)
            .unwrap();
        let ack = b.wait("ack");
        let c = &ack["steps"]["steps"][0]["commentSet"]["c"];
        assert_eq!(
            (
                c["author"].clone(),
                c["date"].clone(),
                c["resolved"].clone()
            ),
            ("Name a".into(), "2027-01-15T08:00:00Z".into(), true.into())
        );
        // a payload that needs no stamp is acked plain
        room.submit("a", 2, 2, payload(vec![typed("x", 0)]), now)
            .unwrap();
        assert!(a.wait("ack").get("steps").is_none());
        // a forged author on the sender's own range is refused and nothing is logged
        let head = room.head();
        assert_eq!(
            room.submit(
                "a",
                head,
                3,
                payload(vec![comment_step(a_id + 1, "Boss", "x")]),
                now
            ),
            Err(Refuse::Reason("forged"))
        );
        assert_eq!(room.head(), head);
        // a restart rebuilds the registry from the records kept: B still cannot change who made A's comment
        room.barrier();
        drop((a, b));
        drop(room);
        std::thread::sleep(Duration::from_millis(50));
        let mut l = lim();
        l.max_step_bytes = 64 << 10;
        let room = Room::open(&d, "r1", l, None, Arc::new(super::super::DocsPolicy)).unwrap();
        let mut b = join_as(&room, "b", "edit", room.head());
        b.wait("welcome");
        room.submit(
            "b",
            room.head(),
            2,
            payload(vec![comment_step(a_id, "Mallory", "1999-01-01T00:00:00Z")]),
            now + 9000,
        )
        .unwrap();
        let c = &b.wait("ack")["steps"]["steps"][0]["commentSet"]["c"];
        assert_eq!(
            (c["author"].clone(), c["date"].clone()),
            ("Name a".into(), "2027-01-15T08:00:00Z".into())
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Security review M1, M2: the stamp registry is capped per slot, forgets what its maker deletes, survives a compaction and a
    /// restart, and an id of a member's range the room never stamped is a forged author; the size limit holds for the stamped form.
    #[test]
    fn the_stamp_registry_is_bounded_kept_across_compaction_and_vouches_for_foreign_ids() {
        let (d, room) = policy_room("stamps-sec");
        let mut a = join_as(&room, "a", "edit", 0);
        a.wait("welcome");
        let mut b = join_as(&room, "b", "edit", 0);
        b.wait("welcome");
        let (a_id, now) = ((1u64 << 21) + 1, 1_800_000_000_000u64);
        let mut cseq = 0;
        let mut send = |sid: &str, steps: Vec<Value>| {
            cseq += 1;
            room.submit(sid, room.head(), cseq, payload(steps), now + cseq * 1000)
        };
        // M2: member 3's range, never stamped, no such member: any author on it is a forgery, also from an editor
        assert_eq!(
            send("b", vec![comment_step((3 << 21) + 5, "Boss", "x")]),
            Err(Refuse::Reason("forged"))
        );
        // a deletion carries no author
        send(
            "b",
            vec![serde_json::json!({"commentSet": {"id": (3 << 21) + 5}})],
        )
        .unwrap();
        // M1: a delete of its own record makes the room forget it
        send("a", vec![comment_step(a_id, "Name a", "x")]).unwrap();
        assert!(room.st().stamps.contains_key(&(Kind::Comment, a_id as u32)));
        send("a", vec![serde_json::json!({"commentSet": {"id": a_id}})]).unwrap();
        assert!(room.st().stamps.is_empty() && room.st().stamp_n.values().all(|n| *n == 0));
        // M1: a cap per slot; a group that would pass it is refused whole (`quota`) and logs nothing
        for g in 0..4 {
            let steps = (0..250)
                .map(|i| comment_step(a_id + 1 + g * 250 + i, "Name a", "x"))
                .collect();
            send("a", steps).unwrap();
        }
        let head = room.head();
        let steps = (0..30)
            .map(|i| comment_step(a_id + 2000 + i, "Name a", "x"))
            .collect();
        assert_eq!(send("a", steps), Err(Refuse::Reason("quota")));
        assert_eq!(room.head(), head);
        // the other slot is not charged for it
        send("b", vec![comment_step((2 << 21) + 1, "Name b", "x")]).unwrap();
        // M2 across a compaction and a restart: the snapshot carries the registry, so B still resolves A's comment under A's name
        room.barrier();
        let seq = room.head();
        assert!(room.set_snapshot(seq, b"snap", false));
        room.barrier();
        drop((a, b));
        drop(room);
        std::thread::sleep(Duration::from_millis(50));
        let mut l = lim();
        l.max_step_bytes = 64 << 10;
        let room = Room::open(&d, "r1", l, None, Arc::new(super::super::DocsPolicy)).unwrap();
        let mut b = join_as(&room, "b", "edit", room.head());
        b.wait("welcome");
        room.submit(
            "b",
            room.head(),
            99,
            payload(vec![comment_step(a_id + 1, "Mallory", "1999")]),
            now,
        )
        .unwrap();
        let c = &b.wait("ack")["steps"]["steps"][0]["commentSet"]["c"];
        assert_eq!(c["author"], "Name a");
        assert_eq!(
            room.submit(
                "b",
                room.head(),
                100,
                payload(vec![comment_step((3 << 21) + 5, "Boss", "x")]),
                now
            ),
            Err(Refuse::Reason("forged"))
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Security review M1: the size limit is checked on the stamped form, which can be larger than the one sent.
    #[test]
    fn the_size_limit_holds_for_the_stamped_payload() {
        let step = comment_step((1 << 21) + 1, "Name a", "x");
        let sent = payload(vec![step.clone()]).get().len();
        let (d, room) = policy_room_with("stamp-size", sent + 5);
        let mut a = join_as(&room, "a", "edit", 0);
        a.wait("welcome");
        assert_eq!(
            room.submit("a", 0, 1, payload(vec![step]), 1_800_000_000_000),
            Err(Refuse::Reason("too_large"))
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Security review M4: comment and review sessions cannot take the slots kept for editors.
    #[test]
    fn comment_sessions_leave_slots_for_editors() {
        let (d, room) = policy_room("slots-sec");
        room.st().meta.next_slot = MAX_SLOT - EDITOR_RESERVE + 1;
        let mut c = join_as(&room, "c", "comment", 0);
        assert_eq!(
            (
                c.wait("welcome")["client"].as_u64(),
                room.member_info("c").map(|m| m.0)
            ),
            (Some(0), Some(0))
        );
        let mut r = join_as(&room, "r", "review", 0);
        assert_eq!(r.wait("welcome")["client"], 0);
        let mut e = join_as(&room, "e", "edit", 0);
        assert_eq!(
            e.wait("welcome")["client"].as_u64(),
            Some(u64::from(MAX_SLOT - EDITOR_RESERVE + 1))
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_protected_document_takes_no_steps_from_comment_or_review_sessions() {
        let d = dir("prot-wp8");
        let mut l = lim();
        l.max_step_bytes = 64 << 10;
        l.max_users = 8;
        let room = Room::create(
            &d,
            "r1",
            "p",
            "k",
            "docx",
            b"base",
            Some("e".into()),
            l,
            None,
            Arc::new(super::super::DocsPolicy),
            1,
        )
        .unwrap();
        let mut e = join_as(&room, "e", "edit", 0);
        e.wait("welcome");
        let mut c = join_as(&room, "c", "comment", 0);
        let w = c.wait("welcome");
        assert_eq!(
            (w["edit"].clone(), w["reason"].clone()),
            (false.into(), "protected".into())
        );
        assert_eq!(
            room.submit(
                "c",
                0,
                1,
                payload(vec![comment_step((2u64 << 21) + 1, "Name c", "x")]),
                5
            ),
            Err(Refuse::Reason("protected"))
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
