//! The test harness shared by the conflict suite, the capture coverage test and the fuzz: synthetic fixtures (no corpus), a
//! seeded random editor that runs real engine commands, and a discrete-event network simulation of N editors and the
//! reference sequencer. Each editor is a real `Session` with a `Room` installed through the engine seam (wordcraft/0170):
//! the capture runs inside `Session::run`, exactly as in the product.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};

use docs_coedit::client::{Entry, Event, Submit};
use docs_coedit::room::{self, Room};
use docs_coedit::sequencer::{Reply, Sequencer};
use serde_json::json;
use wordcraft_doc::{Block, Document, Path, Pos, StoryRef};
use wordcraft_engine::{Selection, Session};

// ---------------------------------------------------------------- rng

/// SplitMix64: seeded and dependency-free (every session is reproducible from its seed).
#[derive(Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    pub fn range(&mut self, a: u64, b: u64) -> u64 {
        a + self.next() % (b - a).max(1)
    }
    pub fn chance(&mut self, p: f64) -> bool {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64 <= p
    }
    pub fn pick<'a, T>(&mut self, v: &'a [T]) -> &'a T {
        &v[self.below(v.len())]
    }
}

// ---------------------------------------------------------------- fixtures

const WORDS: &[&str] = &[
    "hujjat",
    "bo'lim",
    "kitob",
    "maktab",
    "o'quvchi",
    "shahar",
    "yangi",
    "katta",
    "kichik",
    "daryo",
    "tog'",
    "bahor",
    "kuz",
    "ish",
    "reja",
    "hisobot",
    "jadval",
    "ma'lumot",
    "tahrir",
    "xodim",
    "bosqich",
    "natija",
    "loyiha",
    "muddat",
    "tashkilot",
    "qaror",
    "buyruq",
    "ariza",
];

fn sentence(i: usize, n: usize) -> String {
    let words: Vec<&str> = (0..n).map(|k| WORDS[(i * 7 + k * 5) % WORDS.len()]).collect();
    let mut s = words.join(" ");
    if let Some(f) = s.get(0..1) {
        s = f.to_uppercase() + &s[1..];
    }
    s + "."
}

pub fn run(s: &mut Session, id: &str, v: serde_json::Value) {
    if let Err(e) = s.run(id, &v) {
        panic!("fixture {id}: {e}");
    }
}

fn select(s: &mut Session, p: usize, a: usize, b: usize) {
    s.sel = Selection { anchor: Pos::body(p, a), focus: Pos::body(p, b) };
}

pub fn finish(mut d: Document) -> Document {
    d.normalize_runs();
    d.ensure_nonempty();
    d
}

/// Eight paragraphs, a heading, some bold and italic words.
pub fn text_doc() -> Document {
    let mut d = Document::from_text(&(0..8).map(|i| sentence(i, 9)).collect::<Vec<_>>().join("\n"));
    d.normalize_runs();
    let mut s = Session::new(d);
    select(&mut s, 0, 0, 0);
    run(&mut s, "para.heading1", json!({}));
    for p in [1, 3, 5] {
        select(&mut s, p, 0, 6);
        run(&mut s, "format.bold", json!({}));
        select(&mut s, p, 10, 18);
        run(&mut s, "format.italic", json!({}));
    }
    finish(s.doc)
}

/// Three paragraphs, a 3 x 3 table with text, two paragraphs.
pub fn table_doc() -> Document {
    let d = Document::from_text(&(0..5).map(|i| sentence(i + 3, 7)).collect::<Vec<_>>().join("\n"));
    let mut s = Session::new(d);
    let end = s.doc.para(StoryRef::Body, &Path::top(2)).map(|p| p.len()).unwrap_or(0);
    s.sel = Selection::caret(Pos::body(2, end));
    run(&mut s, "insert.table", json!({"rows": 3, "cols": 3}));
    let paths = s.doc.para_paths(StoryRef::Body);
    for (k, p) in paths.iter().filter(|p| p.0.len() > 1).enumerate() {
        s.sel = Selection::caret(Pos::new(StoryRef::Body, p.clone(), 0));
        run(&mut s, "text.insert", json!({"text": format!("{} {}", WORDS[k % WORDS.len()], k)}));
    }
    finish(s.doc)
}

/// Five paragraphs with two comments.
pub fn comments_doc() -> Document {
    let d = Document::from_text(&(0..5).map(|i| sentence(i + 11, 10)).collect::<Vec<_>>().join("\n"));
    let mut s = Session::new(d);
    select(&mut s, 1, 5, 25);
    run(&mut s, "review.newComment", json!({"text": "Birinchi izoh"}));
    select(&mut s, 3, 0, 15);
    run(&mut s, "review.newComment", json!({"text": "Ikkinchi izoh"}));
    finish(s.doc)
}

/// Tracked insertions and deletions by another author (review.accept/reject have something to do).
pub fn tracked_doc() -> Document {
    let mut s = Session::new(text_doc());
    s.author = "Carol".into();
    run(&mut s, "review.trackChanges", json!({"value": true}));
    for p in [1usize, 3, 5] {
        s.sel = Selection::caret(Pos::body(p, 4));
        run(&mut s, "text.insert", json!({"text": "tracked "}));
        s.sel = Selection { anchor: Pos::body(p, 20), focus: Pos::body(p, 30) };
        run(&mut s, "text.delete", json!({}));
    }
    finish(s.doc)
}

/// A bulleted and a numbered list, a footnote, a header (parts and numbering in play).
pub fn parts_doc() -> Document {
    let mut s = Session::new(text_doc());
    select(&mut s, 2, 0, 0);
    run(&mut s, "para.bullets", json!({}));
    select(&mut s, 4, 0, 0);
    run(&mut s, "para.numbering", json!({}));
    select(&mut s, 6, 5, 5);
    let _ = s.run("references.footnote", &json!({}));
    s.sel = Selection::caret(Pos::body(0, 0));
    let _ = s.run("insert.createHeader", &json!({}));
    finish(s.doc)
}

/// A 1 x 1 PNG (synthetic).
pub const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

/// Inline objects of every kind the Insert tab makes without a file: a picture, a shape, a chart, SmartArt, WordArt, a text
/// box, a canvas, an equation (the object commands have something to select).
pub fn objects_doc() -> Document {
    let mut s = Session::new(text_doc());
    let ins: [(&str, serde_json::Value); 8] = [
        ("insert.picture", json!({ "data": PNG, "width": 40 })),
        ("insert.shape", json!({"kind": "ellipse", "width": 60, "height": 40})),
        ("insert.chart", json!({})),
        ("insert.smartArt", json!({})),
        ("insert.wordArt", json!({})),
        ("insert.textBox", json!({})),
        ("insert.canvas", json!({})),
        ("insert.equation", json!({})),
    ];
    for (k, (id, v)) in ins.iter().enumerate() {
        s.sel = Selection::caret(Pos::body(k % 8, 3));
        let _ = s.run(id, v);
        s.math = None;
    }
    finish(s.doc)
}

pub fn small() -> Vec<(&'static str, Document)> {
    vec![
        ("text", text_doc()),
        ("table", table_doc()),
        ("comments", comments_doc()),
        ("tracked", tracked_doc()),
        ("parts", parts_doc()),
        ("objects", objects_doc()),
    ]
}

/// Every inline object in the body: (paragraph path, offset).
pub fn objects(d: &Document) -> Vec<(Path, usize)> {
    d.para_paths(StoryRef::Body)
        .into_iter()
        .filter_map(|p| d.para(StoryRef::Body, &p).map(|x| (p, x.object_offsets())))
        .flat_map(|(p, offs)| offs.into_iter().map(move |o| (p.clone(), o)))
        .collect()
}

// ---------------------------------------------------------------- text accounting

/// Typed characters are unique code points (CJK block, one range per editor), so every one can be traced to the end.
pub const TRACK0: u32 = 0x4E00;
pub const TRACK_SPAN: u32 = 0x1800;

pub fn tracked(c: char) -> bool {
    (TRACK0..TRACK0 + 4 * TRACK_SPAN).contains(&(c as u32))
}

fn block_chars(b: &Block, out: &mut BTreeSet<char>) {
    match b {
        Block::Para(p) => out.extend(p.text.chars().filter(|c| tracked(*c))),
        Block::Table(t) => {
            for r in &t.rows {
                for c in &r.cells {
                    for b in &c.blocks {
                        block_chars(b, out);
                    }
                }
            }
        }
    }
}

/// The traced characters in a document (body and every part).
pub fn chars(d: &Document) -> BTreeSet<char> {
    let mut out = BTreeSet::new();
    for b in d.body.iter().chain(d.parts.values().flat_map(|p| p.blocks.iter())) {
        block_chars(b, &mut out);
    }
    out
}

// ---------------------------------------------------------------- the random editor

const CHARS: &[&str] = &["a", "e", "o", "s", " ", " ", "o'", "sh", "ş", "ğ", "ʻ", "я", "ў"];

pub struct Editor {
    pub rng: Rng,
    pub client: u32,
    burst: usize,
    next_char: u32,
    pub kinds: BTreeMap<&'static str, u64>,
    /// typing only (C14's offline typist)
    pub typist: bool,
    pub undo: bool,
}

fn paras(d: &Document) -> Vec<Path> {
    d.para_paths(StoryRef::Body)
}

impl Editor {
    pub fn new(seed: u64, client: u32) -> Editor {
        Editor { rng: Rng::new(seed), client, burst: 0, next_char: 0, kinds: BTreeMap::new(), typist: false, undo: true }
    }

    fn tracked_char(&mut self) -> String {
        let c = char::from_u32(TRACK0 + self.client * TRACK_SPAN + self.next_char % TRACK_SPAN).unwrap_or('?');
        self.next_char += 1;
        c.to_string()
    }

    fn text(&mut self) -> String {
        if self.typist || self.rng.chance(0.7) { self.tracked_char() } else { (*self.rng.pick(CHARS)).to_string() }
    }

    fn pos(&mut self, d: &Document) -> Option<Pos> {
        let ps = paras(d);
        if ps.is_empty() {
            return None;
        }
        let p = ps[self.rng.below(ps.len())].clone();
        let para = d.para(StoryRef::Body, &p)?;
        let off = para.clamp(self.rng.below(para.len() + 1));
        Some(Pos::new(StoryRef::Body, p, off))
    }

    fn range_in_para(&mut self, d: &Document) -> Option<(Pos, Pos)> {
        let a = self.pos(d)?;
        let len = d.para_at(&a)?.len();
        let b = d.para_at(&a)?.clamp((a.off + 1 + self.rng.below(20)).min(len));
        Some((a.clone(), Pos { off: b, ..a }))
    }

    fn run(&mut self, s: &mut Session, kind: &'static str, id: &str, v: serde_json::Value) -> bool {
        *self.kinds.entry(kind).or_default() += 1;
        s.run(id, &v).is_ok()
    }

    /// One edit through real commands. Returns its kind.
    pub fn act(&mut self, s: &mut Session) -> &'static str {
        if self.typist {
            if let Some(p) = self.pos(&s.doc) {
                s.sel = Selection::caret(p);
                let t = self.tracked_char();
                self.run(s, "type", "text.insert", json!({ "text": t }));
            }
            return "type";
        }
        if self.burst > 0 {
            self.burst -= 1;
            s.clamp_selection();
            let t = self.text();
            self.run(s, "type", "text.insert", json!({ "text": t }));
            return "type";
        }
        let roll = self.rng.below(100);
        let Some(p) = self.pos(&s.doc) else {
            return "none";
        };
        match roll {
            0..33 => {
                s.sel = Selection::caret(p);
                self.burst = self.rng.below(8);
                let t = self.text();
                self.run(s, "type", "text.insert", json!({ "text": t }));
                "type"
            }
            33..42 => {
                if let Some((a, b)) = self.range_in_para(&s.doc) {
                    s.sel = Selection { anchor: a, focus: b };
                    self.run(s, "delete", "text.delete", json!({}));
                }
                "delete"
            }
            42..48 => {
                s.sel = Selection::caret(p);
                self.run(s, "backspace", "text.backspace", json!({}));
                "backspace"
            }
            48..51 => {
                s.sel = Selection::caret(p);
                self.run(s, "deleteKey", "text.delete", json!({}));
                "deleteKey"
            }
            51..54 => {
                let n = s.doc.body.len();
                let i = self.rng.below(n.saturating_sub(1).max(1));
                if let (Some(a), Some(b)) = (s.doc.body.get(i).and_then(|b| b.as_para()), s.doc.body.get(i + 1).and_then(|b| b.as_para())) {
                    let ao = a.clamp(self.rng.below(a.len() + 1));
                    let bo = b.clamp(self.rng.below(b.len() + 1));
                    s.sel = Selection { anchor: Pos::body(i, ao), focus: Pos::body(i + 1, bo) };
                    self.run(s, "deleteAcross", "text.delete", json!({}));
                }
                "deleteAcross"
            }
            54..65 => {
                if let Some((a, b)) = self.range_in_para(&s.doc) {
                    s.sel = Selection { anchor: a, focus: b };
                    let (id, v) = match self.rng.below(5) {
                        0 => ("format.bold", json!({})),
                        1 => ("format.italic", json!({})),
                        2 => ("format.underline", json!({})),
                        3 => ("format.size", json!({"size": 8 + self.rng.below(12)})),
                        _ => ("format.color", json!({"color": *self.rng.pick(&["FF0000", "0070C0", "00B050"])})),
                    };
                    self.run(s, "format", id, v);
                }
                "format"
            }
            65..71 => {
                s.sel = Selection::caret(p);
                self.run(s, "split", "text.newParagraph", json!({}));
                "split"
            }
            71..75 => {
                s.sel = Selection::caret(Pos { off: 0, ..p });
                self.run(s, "join", "text.backspace", json!({}));
                "join"
            }
            75..81 => {
                s.sel = Selection::caret(p);
                let (id, v) = match self.rng.below(7) {
                    0 => ("para.alignCenter", json!({})),
                    1 => ("para.alignRight", json!({})),
                    2 => ("para.alignLeft", json!({})),
                    3 => ("para.bullets", json!({})),
                    4 => ("para.numbering", json!({})),
                    5 => ("para.style", json!({"style": "Heading2"})),
                    _ => ("para.style", json!({"style": "Normal"})),
                };
                self.run(s, "para", id, v);
                "para"
            }
            81..89 => {
                let cells: Vec<Path> = paras(&s.doc).into_iter().filter(|p| p.0.len() >= 4).collect();
                if cells.is_empty() {
                    s.sel = Selection::caret(p);
                    let t = self.text();
                    self.run(s, "type", "text.insert", json!({ "text": t }));
                    return "type";
                }
                let c = cells[self.rng.below(cells.len())].clone();
                let (tp, _, _) = c.cell().unwrap_or_default();
                let (rows, cols) =
                    s.doc.table(StoryRef::Body, &tp).map(|t| (t.rows.len(), t.rows.first().map(|r| r.cells.len()).unwrap_or(0))).unwrap_or((0, 0));
                s.sel = Selection::caret(Pos::new(StoryRef::Body, c, 0));
                let id = match self.rng.below(6) {
                    0 => "table.insertRowAbove",
                    1 => "table.insertRowBelow",
                    2 if cols < 7 => "table.insertColumnLeft",
                    3 if cols < 7 => "table.insertColumnRight",
                    4 if rows > 2 => "table.deleteRow",
                    5 if cols > 2 => "table.deleteColumn",
                    _ => "table.insertRowBelow",
                };
                self.run(s, "table", id, json!({}));
                "table"
            }
            89..92 => {
                if let Some((a, b)) = self.range_in_para(&s.doc) {
                    s.sel = Selection { anchor: a, focus: b };
                    let n = self.rng.below(1000);
                    self.run(s, "comment", "review.newComment", json!({"text": format!("izoh {n}")}));
                }
                "comment"
            }
            92 if self.rng.chance(0.5) => {
                // a new footnote and typing on in it (the burst goes where the caret is: into the part this group has just made)
                s.sel = Selection::caret(p);
                self.run(s, "footnote", "references.footnote", json!({}));
                self.burst = 3 + self.rng.below(8);
                "footnote"
            }
            92 => {
                s.sel = Selection::caret(p);
                self.run(s, "lineBreak", "text.lineBreak", json!({}));
                "lineBreak"
            }
            93 => {
                let on = !s.doc.settings.track_changes;
                self.run(s, "track", "review.trackChanges", json!({ "value": on }));
                "track"
            }
            94 => {
                let id = if self.rng.chance(0.5) { "review.acceptAll" } else { "review.rejectAll" };
                self.run(s, "review", id, json!({}));
                "review"
            }
            95..98 if self.undo => {
                self.run(s, "undo", "edit.undo", json!({}));
                "undo"
            }
            98 if self.undo => {
                self.run(s, "redo", "edit.redo", json!({}));
                "redo"
            }
            _ => {
                let tables = s.doc.body.iter().filter(|b| b.as_table().is_some()).count();
                if tables < 2 && p.path.0.len() == 1 {
                    s.sel = Selection::caret(p);
                    self.run(s, "insertTable", "insert.table", json!({"rows": 2, "cols": 2}));
                }
                "insertTable"
            }
        }
    }
}

// ---------------------------------------------------------------- the room: editors + the reference sequencer

/// Client -> server.
#[derive(Clone, Debug)]
pub enum Up {
    Hello(u64),
    Submit(Submit),
}

/// Server -> client.
#[derive(Clone, Debug)]
pub enum Down {
    Entry(Entry),
    /// The tail after a `hello`, as one message (one rebase on the client, not one per entry).
    Entries(Vec<Entry>),
    Reject {
        cseq: u64,
        head: u64,
    },
    Refused {
        cseq: u64,
        reason: &'static str,
    },
}

pub struct Hub {
    pub seq: Sequencer,
    /// Connections that said `hello` (or never left): only they get relayed entries, so a reconnecting client receives the
    /// tail before anything newer (the server rule of `steps.md` section 3).
    pub ready: Vec<bool>,
}

impl Hub {
    /// One message from client `c`; `connected[x]` = x may receive a relay now. Returns (recipient, message).
    pub fn on_up(&mut self, c: usize, m: Up, connected: &[bool]) -> Vec<(usize, Down)> {
        match m {
            Up::Hello(seq) => {
                if let Some(r) = self.ready.get_mut(c) {
                    *r = true;
                }
                self.tail_of(c, seq)
            }
            Up::Submit(sub) => self.submit(c, sub, connected),
        }
    }

    fn tail_of(&self, c: usize, seq: u64) -> Vec<(usize, Down)> {
        let entries: Vec<Entry> =
            self.seq.tail(seq).map(|(s, e)| Entry { seq: s, mine: (e.client as usize == c).then_some(e.cseq), payload: e.payload.clone() }).collect();
        vec![(c, Down::Entries(entries))]
    }

    fn submit(&mut self, c: usize, sub: Submit, connected: &[bool]) -> Vec<(usize, Down)> {
        match self.seq.submit(c as u32, sub.cseq, sub.base, sub.prev, sub.payload.clone()) {
            Reply::Accepted { seq } => {
                let mut out = vec![(c, Down::Entry(Entry { seq, mine: Some(sub.cseq), payload: sub.payload.clone() }))];
                for (x, up) in connected.iter().enumerate() {
                    if x != c && *up && self.ready.get(x).copied().unwrap_or(true) {
                        out.push((x, Down::Entry(Entry { seq, mine: None, payload: sub.payload.clone() })));
                    }
                }
                out
            }
            Reply::Duplicate { seq } => {
                vec![(c, Down::Entry(Entry { seq, mine: Some(sub.cseq), payload: self.seq.log[seq as usize - 1].payload.clone() }))]
            }
            Reply::Rejected { head } => vec![(c, Down::Reject { cseq: sub.cseq, head })],
            Reply::OutOfOrder => vec![(c, Down::Refused { cseq: sub.cseq, reason: "out_of_order" })],
        }
    }

    /// The document the log describes (the server's view, as the headless apply builds it).
    pub fn replay(&self, base: &Document) -> Document {
        let mut d = base.clone();
        for e in &self.seq.log {
            let steps = docs_coedit::decode(&e.payload).expect("logged payload");
            docs_coedit::apply_group(&mut d, &steps);
        }
        d
    }
}

/// A new editor session in the room: client `c` (0-based), namespace slot `c + 1`.
pub fn editor_session(base: &Document, c: usize) -> Session {
    let mut s = Session::new(base.clone());
    s.author = format!("User{}", c + 1);
    let r = Room::new(&s.doc, 0, c as u32 + 1);
    room::install(&mut s, r);
    s
}

pub fn told(ev: &[Event]) -> String {
    ev.iter()
        .filter_map(|e| match e {
            Event::Dropped(t) | Event::Notice(t) => Some(t.as_str()),
            Event::Resync(_) | Event::BadGroup(_) | Event::Retry(_) | Event::Restricted(_) => None,
        })
        .collect()
}

// ---------------------------------------------------------------- the network simulation

#[derive(Clone, Debug)]
pub struct Cfg {
    pub clients: usize,
    pub edits: usize,
    /// one-way latency range, ms
    pub lat_ms: (u64, u64),
    pub jitter: f64,
    /// (client, start ms, duration ms)
    pub offline: Option<(usize, u64, u64)>,
    pub seed: u64,
    /// the offline client only types (C14); the others make `others` edits
    pub typist: bool,
    pub others: Option<usize>,
    pub base: usize,
}

#[derive(Default, Debug, Clone)]
pub struct Res {
    pub converged: bool,
    pub xml_equal: bool,
    pub detail: String,
    pub edits: u64,
    pub groups: u64,
    pub steps: u64,
    pub dropped: u64,
    pub dropped_text: u64,
    pub notices: u64,
    pub failed: BTreeMap<String, u64>,
    pub failed_with_text: u64,
    pub capture_misses: u64,
    pub coarse: u64,
    pub resyncs: u64,
    pub bytes_up: u64,
    pub msgs_up: u64,
    pub typed: u64,
    pub lost_silently: Vec<char>,
    pub kinds: BTreeMap<&'static str, u64>,
}

enum Ev {
    Act(usize),
    Up(usize),
    Down(usize),
    ToHub(usize, u64, Up),
    ToPeer(usize, u64, Down),
}

pub fn simulate(base: &Document, cfg: &Cfg, check_xml: bool) -> (Res, Vec<Document>) {
    let n = cfg.clients;
    let mut rng = Rng::new(cfg.seed);
    let lat: Vec<u64> = (0..n).map(|_| rng.range(cfg.lat_ms.0 * 1000, cfg.lat_ms.1 * 1000 + 1)).collect();
    let mut sess: Vec<Session> = (0..n).map(|c| editor_session(base, c)).collect();
    let mut eds: Vec<Editor> = (0..n).map(|c| Editor::new(cfg.seed.wrapping_mul(31).wrapping_add(c as u64), c as u32)).collect();
    if let (true, Some((c, _, _))) = (cfg.typist, cfg.offline) {
        eds[c].typist = true;
    }
    let mut left: Vec<usize> = vec![cfg.edits; n];
    if let (Some(k), Some((c, _, _))) = (cfg.others, cfg.offline) {
        for (x, l) in left.iter_mut().enumerate() {
            if x != c {
                *l = k;
            }
        }
    }
    let mut hub = Hub { seq: Sequencer::default(), ready: vec![true; n] };
    let mut up = vec![true; n];
    let mut epoch = vec![0u64; n];
    let (mut last_up, mut last_down) = (vec![0u64; n], vec![0u64; n]);
    let mut res = Res::default();
    let mut q: BTreeMap<(u64, u64), Ev> = BTreeMap::new();
    let mut qn = 0u64;
    let mut push = |q: &mut BTreeMap<(u64, u64), Ev>, t: u64, e: Ev| {
        qn += 1;
        q.insert((t, qn), e);
    };
    for c in 0..n {
        let t = rng.range(0, 500_000);
        push(&mut q, t, Ev::Act(c));
    }
    if let Some((c, start, dur)) = cfg.offline {
        push(&mut q, start * 1000, Ev::Down(c));
        push(&mut q, (start + dur) * 1000, Ev::Up(c));
    }
    let mut typed: BTreeSet<char> = BTreeSet::new();
    let mut seen_deleted: BTreeSet<char> = BTreeSet::new();
    let mut told_text = String::new();
    let delay = |rng: &mut Rng, c: usize| lat[c] + (lat[c] as f64 * cfg.jitter * (rng.below(1000) as f64 / 1000.0)) as u64;

    while let Some(((now, _), ev)) = q.pop_first() {
        let mut send: Vec<(usize, Up)> = Vec::new();
        match ev {
            Ev::Act(c) => {
                if left[c] == 0 {
                    continue;
                }
                left[c] -= 1;
                res.edits += 1;
                let before = chars(&sess[c].doc);
                let kind = eds[c].act(&mut sess[c]);
                *res.kinds.entry(kind).or_default() += 1;
                if std::env::var("COEDIT_TRACE_ACTS").is_ok() {
                    let st = room::room(&mut sess[c]).map(|r| r.client.pending_state().last().copied()).unwrap_or_default();
                    eprintln!("t={now} client {c} {kind} up={} last pending {st:?}", up[c]);
                }
                let after = chars(&sess[c].doc);
                typed.extend(after.difference(&before));
                // an undo or redo removes only this user's own text knowingly; another user's text it takes must be told
                let own = |ch: &char| (TRACK0 + c as u32 * TRACK_SPAN..TRACK0 + (c as u32 + 1) * TRACK_SPAN).contains(&(*ch as u32));
                let undoing = matches!(kind, "undo" | "redo");
                seen_deleted.extend(before.difference(&after).filter(|ch| !undoing || own(ch)));
                if up[c] {
                    send.extend(room::outgoing(&mut sess[c]).into_iter().map(|s| (c, Up::Submit(s))));
                }
                if left[c] > 0 {
                    let think = if eds[c].typist {
                        eds[c].rng.range(100_000, 1_000_000)
                    } else if eds[c].rng.chance(0.7) {
                        eds[c].rng.range(100_000, 300_000)
                    } else {
                        eds[c].rng.range(1_000_000, 10_000_000)
                    };
                    push(&mut q, now + think, Ev::Act(c));
                }
            }
            Ev::Down(c) => {
                up[c] = false;
                hub.ready[c] = false;
                epoch[c] += 1;
            }
            Ev::Up(c) => {
                up[c] = true;
                epoch[c] += 1;
                let seq = room::reconnect(&mut sess[c]).unwrap_or(0);
                send.push((c, Up::Hello(seq)));
                send.extend(room::outgoing(&mut sess[c]).into_iter().map(|s| (c, Up::Submit(s))));
            }
            Ev::ToHub(c, ep, m) => {
                if !up[c] || ep != epoch[c] {
                    continue;
                }
                for (x, d) in hub.on_up(c, m, &up) {
                    let t = (now + delay(&mut rng, x)).max(last_down[x] + 1);
                    last_down[x] = t;
                    push(&mut q, t, Ev::ToPeer(x, epoch[x], d));
                }
            }
            Ev::ToPeer(c, ep, d) => {
                if !up[c] || ep != epoch[c] {
                    continue;
                }
                let ev = match d {
                    Down::Entry(e) => room::receive(&mut sess[c], &[e]),
                    Down::Entries(v) => room::receive(&mut sess[c], &v),
                    Down::Reject { cseq, head } => {
                        room::reject(&mut sess[c], cseq, head);
                        Vec::new()
                    }
                    Down::Refused { cseq, reason } => room::refused(&mut sess[c], cseq, reason),
                };
                res.resyncs += ev.iter().filter(|e| matches!(e, Event::Resync(_))).count() as u64;
                told_text.push_str(&told(&ev));
                send.extend(room::outgoing(&mut sess[c]).into_iter().map(|s| (c, Up::Submit(s))));
            }
        }
        for (c, m) in send {
            if let Up::Submit(s) = &m {
                res.bytes_up += s.payload.len() as u64;
                res.msgs_up += 1;
            }
            let t = (now + delay(&mut rng, c)).max(last_up[c] + 1);
            last_up[c] = t;
            push(&mut q, t, Ev::ToHub(c, epoch[c], m));
        }
    }
    for s in sess.iter_mut() {
        told_text.push_str(&told(&room::take_events(s)));
    }
    // counters
    let mut idle = true;
    let mut docs: Vec<Document> = Vec::new();
    for s in sess.iter_mut() {
        docs.push(s.doc.clone());
        let r = room::room(s).expect("room");
        if std::env::var("COEDIT_DEBUG").is_ok() && !r.client.idle() {
            eprintln!("client ns {} seq {} head {} pending {:?}", r.client.ns, r.client.seq, hub.seq.head(), r.client.pending_state());
        }
        idle &= r.client.idle();
        res.capture_misses += r.capture_misses;
        res.coarse += r.coarse;
        res.dropped += r.client.dropped.len() as u64;
        res.dropped_text += r.client.dropped.iter().filter(|d| !d.text.is_empty()).count() as u64;
        res.notices += r.client.notices.len() as u64;
        for f in &r.client.failed {
            *res.failed.entry(format!("{} (from {})", f.kind, f.from)).or_default() += 1;
            res.failed_with_text += (!f.text.is_empty()) as u64;
        }
        docs.push(r.client.confirmed.clone());
    }
    res.groups = hub.seq.log.len() as u64;
    res.steps = hub.seq.log.iter().map(|e| docs_coedit::decode(&e.payload).map(|s| s.len()).unwrap_or(0) as u64).sum();
    docs.push(hub.replay(base));
    // convergence (M1): every editor's model, every client's confirmed model and the server's replay
    let mut detail = String::new();
    if !idle {
        detail.push_str("not idle at quiescence; ");
    }
    for (i, d) in docs.iter().enumerate().skip(1) {
        if !docs_coedit::capture::doc_eq(d, &docs[0]) {
            detail.push_str(&format!("doc {i} differs: {}; ", first_diff(&docs[0], d)));
        }
    }
    res.converged = detail.is_empty();
    res.xml_equal = true;
    if check_xml {
        let xml: Vec<Option<Vec<u8>>> = [&docs[0], docs.last().expect("docs")].iter().map(|d| document_xml(d)).collect();
        res.xml_equal = xml[0].is_some() && xml[0] == xml[1];
        if !res.xml_equal {
            detail.push_str("document.xml differs; ");
        }
    }
    // no silent text loss: every traced character typed is in the final document, or was deleted by a user who had it on
    // screen, or was told (dropped, notice)
    let present = chars(&docs[0]);
    let told_set: BTreeSet<char> = told_text.chars().filter(|c| tracked(*c)).collect();
    res.typed = typed.len() as u64;
    res.lost_silently = typed.iter().filter(|c| !present.contains(c) && !seen_deleted.contains(c) && !told_set.contains(c)).copied().collect();
    if std::env::var("COEDIT_TRACE").is_ok()
        && let Some(lost) = res.lost_silently.first()
    {
        // which logged group removed the first lost character, and what it was
        let mut d = base.clone();
        let mut had = false;
        for (k, e) in hub.seq.log.iter().enumerate() {
            let steps = docs_coedit::decode(&e.payload).expect("payload");
            docs_coedit::apply_group(&mut d, &steps);
            let has = chars(&d).contains(lost);
            if had && !has {
                eprintln!(
                    "{lost:?} removed by log entry {} (client {}, cseq {}): {}",
                    k + 1,
                    e.client,
                    e.cseq,
                    String::from_utf8_lossy(&e.payload).chars().take(1500).collect::<String>()
                );
                let prev = &hub.seq.log[k.saturating_sub(3)..k];
                for p in prev {
                    eprintln!("   before: client {} {}", p.client, String::from_utf8_lossy(&p.payload).chars().take(400).collect::<String>());
                }
                break;
            }
            had = has;
        }
    }
    res.detail = detail;
    (res, docs)
}

pub fn document_xml(d: &Document) -> Option<Vec<u8>> {
    let bytes = wordcraft_docx::write(d).ok()?;
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).ok()?;
    let mut f = z.by_name("word/document.xml").ok()?;
    let mut out = Vec::new();
    std::io::Read::read_to_end(&mut f, &mut out).ok()?;
    Some(out)
}

pub fn first_diff(a: &Document, b: &Document) -> String {
    if a.body.len() != b.body.len() {
        return format!("body {} vs {} blocks", a.body.len(), b.body.len());
    }
    for (i, (x, y)) in a.body.iter().zip(b.body.iter()).enumerate() {
        if x != y {
            let s = |b: &Block| serde_json::to_string(b).unwrap_or_default().chars().take(400).collect::<String>();
            return format!("block {i}: {} | {}", s(x), s(y));
        }
    }
    if a.parts != b.parts {
        return "parts".into();
    }
    if a.comments != b.comments {
        return "comments".into();
    }
    for k in docs_coedit::apply::DOC_KEYS {
        if docs_coedit::apply::doc_field(a, k) != docs_coedit::apply::doc_field(b, k) {
            return format!("doc field {k}");
        }
    }
    "other (media, passthrough)".into()
}

/// The fast-forward configuration of session `i` (PLAN 4.1: 3 editors x 200 edits, one 5-minute disconnect).
pub fn cfg(i: u64, seed: u64) -> Cfg {
    let s = seed.wrapping_mul(1_000_003).wrapping_add(i);
    let mut r = Rng::new(s ^ 0xABCD);
    let off = r.below(3);
    let start = r.range(20_000, 60_000);
    Cfg {
        clients: 3,
        edits: 200,
        lat_ms: (10, 200),
        jitter: 0.3,
        offline: Some((off, start, 300_000)),
        seed: s,
        typist: false,
        others: None,
        base: (i % 5) as usize,
    }
}
