//! Discrete-event simulation of three editors and the server (fast-forward mode): virtual time, per-client one-way
//! latency, jitter, FIFO links, one long disconnect with typing continuing offline. Messages are the real wire bytes.
use std::collections::BTreeMap;
use std::time::Instant;

use p9_core::capture::capture_checked;
use p9_core::{Step, apply_all};
use wordcraft_doc::Document;
use wordcraft_engine::Session;

use crate::editor::Editor;
use crate::rng::Rng;

pub trait Peer {
    fn local(&mut self, before: &Document, steps: Vec<Step>);
    fn on_msg(&mut self, m: &[u8], doc: &mut Document);
    fn outgoing(&mut self) -> Vec<Vec<u8>>;
    fn connected(&mut self);
    fn disconnected(&mut self);
    fn idle(&self) -> bool;
    /// (dropped steps, dropped with text, apply failures, normalisation write-backs)
    fn counters(&self) -> (u64, u64, u64, u64);
    /// Documents this replica holds besides the editor's (A: its Y state as a model).
    fn extra_docs(&self) -> Vec<Document> {
        Vec::new()
    }
    /// The text of every step this replica dropped and told its user about (O6).
    fn told(&self) -> String {
        String::new()
    }
}

/// `None` = every connected client; `Some(c)` = one; the bool = also the sender.
pub type Out = Vec<(Option<u32>, bool, Vec<u8>)>;

pub trait Hub {
    fn on_msg(&mut self, from: u32, m: &[u8]) -> Out;
    fn doc(&self, base: &Document) -> Document;
    fn debug(&self) -> String {
        String::new()
    }
}

#[derive(Clone, Debug)]
pub struct Cfg {
    pub clients: usize,
    pub edits: usize,
    /// one-way latency range, ms (RTT is twice)
    pub lat_ms: (u64, u64),
    pub jitter: f64,
    /// (client, start ms, duration ms)
    pub offline: Option<(usize, u64, u64)>,
    pub seed: u64,
    /// C14: the offline client only types this character, `edits` times; the others edit `others` times
    pub typist: Option<char>,
    pub others: Option<usize>,
}

#[derive(Default, Debug, Clone)]
pub struct Res {
    pub converged: bool,
    pub detail: String,
    pub xml_equal: bool,
    pub bytes_up: u64,
    pub bytes_down: u64,
    pub msgs_up: u64,
    pub msgs_down: u64,
    pub edits: u64,
    pub local_changes: u64,
    pub steps: u64,
    pub dropped: u64,
    pub dropped_text: u64,
    pub apply_failures: u64,
    pub normalizations: u64,
    pub capture_misses: u64,
    pub coarse: u64,
    pub virtual_ms: u64,
    pub kinds: BTreeMap<&'static str, u64>,
    pub msg_sizes_up: Vec<u32>,
    pub typed_z: usize,
    pub told_text: String,
}

enum Ev {
    Act(usize),
    Up(usize),
    Down(usize),
    ToHub(usize, u64, Vec<u8>),
    ToPeer(usize, u64, Vec<u8>),
}

struct Q {
    q: BTreeMap<(u64, u64), Ev>,
    n: u64,
}

impl Q {
    fn push(&mut self, t: u64, e: Ev) {
        self.n += 1;
        self.q.insert((t, self.n), e);
    }
}

pub fn run<P: Peer, H: Hub>(base: &Document, mut peers: Vec<P>, mut hub: H, cfg: &Cfg) -> (Res, Vec<Document>) {
    let n = cfg.clients;
    let mut rng = Rng::new(cfg.seed);
    let lat: Vec<u64> = (0..n).map(|_| rng.range(cfg.lat_ms.0 * 1000, cfg.lat_ms.1 * 1000 + 1)).collect();
    let mut sess: Vec<Session> = (0..n).map(|_| Session::new(base.clone())).collect();
    let mut eds: Vec<Editor> = (0..n).map(|c| Editor::new(cfg.seed.wrapping_mul(31).wrapping_add(c as u64), c as u32 + 1)).collect();
    if let (Some(ch), Some((c, _, _))) = (cfg.typist, cfg.offline) {
        eds[c].only = Some(ch);
    }
    let mut left: Vec<usize> = vec![cfg.edits; n];
    if let (Some(k), Some((c, _, _))) = (cfg.others, cfg.offline) {
        for (x, l) in left.iter_mut().enumerate() {
            if x != c {
                *l = k;
            }
        }
    }
    let mut up = vec![true; n];
    let mut epoch = vec![0u64; n];
    let mut last_up = vec![0u64; n];
    let mut last_down = vec![0u64; n];
    let mut res = Res::default();
    let mut q = Q { q: BTreeMap::new(), n: 0 };
    for c in 0..n {
        q.push(rng.range(0, 500_000), Ev::Act(c));
    }
    if let Some((c, start, dur)) = cfg.offline {
        q.push(start * 1000, Ev::Down(c));
        q.push((start + dur) * 1000, Ev::Up(c));
    }
    let delay = |rng: &mut Rng, c: usize| lat[c] + (lat[c] as f64 * cfg.jitter * (rng.below(1000) as f64 / 1000.0)) as u64;

    macro_rules! flush {
        ($c:expr, $now:expr) => {{
            let c = $c;
            // a peer that is offline is not asked: it would think its message left
            let msgs = if up[c] { peers[c].outgoing() } else { Vec::new() };
            for m in msgs {
                res.bytes_up += m.len() as u64;
                res.msgs_up += 1;
                res.msg_sizes_up.push(m.len() as u32);
                let t = ($now + delay(&mut rng, c)).max(last_up[c] + 1);
                last_up[c] = t;
                q.push(t, Ev::ToHub(c, epoch[c], m));
            }
        }};
    }

    let mut now = 0u64;
    while let Some(((t, _), ev)) = q.q.pop_first() {
        now = t;
        match ev {
            Ev::Act(c) => {
                if left[c] == 0 {
                    continue;
                }
                left[c] -= 1;
                res.edits += 1;
                let before = sess[c].doc.clone();
                let kind = eds[c].act(&mut sess[c]);
                *res.kinds.entry(kind).or_default() += 1;
                let (cap, exact) = capture_checked(&before, &sess[c].doc);
                if !exact {
                    res.capture_misses += 1;
                    let mut d = before.clone();
                    let _ = apply_all(&mut d, &cap.steps);
                    sess[c].doc = d;
                }
                res.coarse += cap.coarse as u64;
                if !cap.steps.is_empty() {
                    res.local_changes += 1;
                    res.steps += cap.steps.len() as u64;
                    peers[c].local(&before, cap.steps);
                    flush!(c, now);
                }
                if left[c] > 0 {
                    let think = if eds[c].only.is_some() { eds[c].rng.range(100_000, 1_000_000) } else if eds[c].rng.chance(0.7) { eds[c].rng.range(100_000, 300_000) } else { eds[c].rng.range(1_000_000, 10_000_000) };
                    q.push(now + think, Ev::Act(c));
                }
            }
            Ev::Down(c) => {
                up[c] = false;
                epoch[c] += 1;
                peers[c].disconnected();
            }
            Ev::Up(c) => {
                up[c] = true;
                epoch[c] += 1;
                peers[c].connected();
                flush!(c, now);
            }
            Ev::ToHub(c, ep, m) => {
                if !up[c] || ep != epoch[c] {
                    continue;
                }
                for (dest, me_too, out) in hub.on_msg(c as u32, &m) {
                    let targets: Vec<usize> = match dest {
                        Some(x) => vec![x as usize],
                        None => (0..n).filter(|x| *x != c || me_too).collect(),
                    };
                    for x in targets {
                        if !up[x] {
                            continue;
                        }
                        res.bytes_down += out.len() as u64;
                        res.msgs_down += 1;
                        let tt = (now + delay(&mut rng, x)).max(last_down[x] + 1);
                        last_down[x] = tt;
                        q.push(tt, Ev::ToPeer(x, epoch[x], out.clone()));
                    }
                }
            }
            Ev::ToPeer(c, ep, m) => {
                if !up[c] || ep != epoch[c] {
                    continue;
                }
                let s = &mut sess[c];
                peers[c].on_msg(&m, &mut s.doc);
                s.clamp_selection();
                flush!(c, now);
            }
        }
    }
    res.virtual_ms = now / 1000;
    for (k, v) in eds.iter().flat_map(|e| e.kinds.iter()) {
        let _ = (k, v);
    }
    res.typed_z = eds.iter().map(|e| e.typed).sum();
    res.told_text = peers.iter().map(|p| p.told()).collect();
    for p in &peers {
        let (d, dt, af, nz) = p.counters();
        res.dropped += d;
        res.dropped_text += dt;
        res.apply_failures += af;
        res.normalizations += nz;
    }
    // Convergence (M1): every editor model, every replica's own state, and the server's view.
    let mut docs: Vec<Document> = sess.into_iter().map(|s| s.doc).collect();
    for p in &peers {
        docs.extend(p.extra_docs());
    }
    docs.push(hub.doc(base));
    if std::env::var("P9_DEBUG_HUB").is_ok() {
        eprintln!("hub: {}", hub.debug());
    }
    let idle = peers.iter().all(|p| p.idle());
    let first = &docs[0];
    let mut detail = String::new();
    if !idle {
        detail.push_str("not idle at quiescence; ");
    }
    for (i, d) in docs.iter().enumerate().skip(1) {
        if d != first {
            detail.push_str(&format!("doc {i} differs: {}; ", first_diff(first, d)));
        }
    }
    res.converged = idle && detail.is_empty();
    let xml: Vec<Option<Vec<u8>>> = docs.iter().map(document_xml).collect();
    res.xml_equal = xml.iter().all(|x| x.is_some() && *x == xml[0]);
    if !res.xml_equal && res.converged {
        detail.push_str("document.xml differs; ");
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
        return format!("body {} vs {} blocks; texts {:?} | {:?}", a.body.len(), b.body.len(), short(a), short(b));
    }
    for (i, (x, y)) in a.body.iter().zip(b.body.iter()).enumerate() {
        if x != y {
            return format!("block {i}: {} | {}", serde_json::to_string(&**x).unwrap_or_default(), serde_json::to_string(&**y).unwrap_or_default());
        }
    }
    if a.parts != b.parts {
        return "parts".into();
    }
    if a.comments != b.comments {
        return "comments".into();
    }
    for k in p9_core::apply::DOC_KEYS {
        if p9_core::apply::doc_field(a, k) != p9_core::apply::doc_field(b, k) {
            return format!("doc field {k}");
        }
    }
    "other".into()
}

fn short(d: &Document) -> Vec<String> {
    d.body.iter().map(|b| p9_core::step::block_text(b).chars().take(30).collect()).collect()
}

pub fn now_us(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e6
}
