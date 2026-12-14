//! The two candidates behind the simulation's `Peer` / `Hub` traits.
use p9_core::Step;
use p9_core::collab::{self, Dest};
use wordcraft_doc::Document;
use yrs::{ReadTxn, Transact};

use crate::sim::{Hub, Out, Peer};

// ---------------------------------------------------------------- B

pub struct BPeer {
    pub c: collab::Client,
    out: Vec<Vec<u8>>,
}

impl BPeer {
    pub fn new(id: u32, base: &Document) -> BPeer {
        BPeer { c: collab::Client::new(id, base), out: Vec::new() }
    }
}

impl Peer for BPeer {
    fn local(&mut self, _before: &Document, steps: Vec<Step>) {
        self.c.local(steps);
    }
    fn on_msg(&mut self, m: &[u8], doc: &mut Document) {
        self.c.on_msg(m, doc);
    }
    fn outgoing(&mut self) -> Vec<Vec<u8>> {
        let mut v = std::mem::take(&mut self.out);
        v.extend(self.c.outgoing());
        v
    }
    fn connected(&mut self) {
        self.out.push(self.c.hello());
    }
    fn disconnected(&mut self) {
        self.c.disconnected();
    }
    fn idle(&self) -> bool {
        self.c.idle()
    }
    fn counters(&self) -> (u64, u64, u64, u64) {
        let dt = self.c.dropped.iter().filter(|d| !d.text.is_empty()).count() as u64;
        (self.c.dropped.len() as u64, dt, self.c.stats.apply_failures, 0)
    }
    fn extra_docs(&self) -> Vec<Document> {
        vec![self.c.confirmed.clone()]
    }
    fn told(&self) -> String {
        self.c.dropped.iter().map(|d| d.text.as_str()).chain(self.c.notices.iter().map(|s| s.as_str())).collect()
    }
}

pub struct BHub {
    pub s: collab::Server,
}

impl Hub for BHub {
    fn on_msg(&mut self, from: u32, m: &[u8]) -> Out {
        self.s
            .on_msg(from, m)
            .into_iter()
            .map(|(d, b)| match d {
                Dest::One(c) => (Some(c), true, b),
                Dest::All => (None, true, b),
                Dest::AllBut(_) => (None, false, b),
            })
            .collect()
    }
    fn doc(&self, base: &Document) -> Document {
        self.s.replay(base)
    }
    fn debug(&self) -> String {
        let mut z = 0;
        let mut zs = Vec::new();
        for (c, g) in &self.s.log {
            for st in &g.steps {
                if let Step::TextIns { text, p, off, .. } = st
                    && text.contains('Z')
                {
                    z += 1;
                    zs.push(format!("{c}:{p:?}@{off}"));
                }
            }
        }
        format!("Z inserts in log {z}")
    }
}

pub fn b_session(base: &Document, n: usize) -> (Vec<BPeer>, BHub) {
    ((0..n).map(|c| BPeer::new(c as u32, base)).collect(), BHub { s: collab::Server::default() })
}

// ---------------------------------------------------------------- A

pub struct APeer {
    pub c: p9_crdt::Client,
}

impl Peer for APeer {
    fn local(&mut self, before: &Document, steps: Vec<Step>) {
        self.c.local(before, &steps);
    }
    fn on_msg(&mut self, m: &[u8], doc: &mut Document) {
        self.c.on_msg(m, doc);
    }
    fn outgoing(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.c.out)
    }
    fn connected(&mut self) {
        self.c.connected();
    }
    fn disconnected(&mut self) {
        self.c.disconnected();
    }
    fn idle(&self) -> bool {
        self.c.out.is_empty()
    }
    fn counters(&self) -> (u64, u64, u64, u64) {
        (0, 0, 0, self.c.rep.normalizations as u64)
    }
    fn extra_docs(&self) -> Vec<Document> {
        vec![self.c.rep.to_doc()]
    }
}

pub struct AHub {
    pub s: p9_crdt::Server,
}

impl Hub for AHub {
    fn on_msg(&mut self, from: u32, m: &[u8]) -> Out {
        self.s
            .on_msg(from, m)
            .into_iter()
            .map(|(d, b)| match d {
                p9_crdt::Dest::One(c) => (Some(c), true, b),
                p9_crdt::Dest::AllBut(_) => (None, false, b),
            })
            .collect()
    }
    fn doc(&self, _base: &Document) -> Document {
        self.s.rep.to_doc()
    }
}

/// The room's Y state as one update (what a joiner's first sync brings).
pub fn a_base_update(s: &p9_crdt::Server) -> Vec<u8> {
    s.rep.ydoc.transact().encode_state_as_update_v1(&yrs::StateVector::default())
}

pub fn a_session(base: &Document, n: usize) -> (Vec<APeer>, AHub) {
    let s = p9_crdt::Server::new(base);
    let u = a_base_update(&s);
    ((0..n).map(|c| APeer { c: p9_crdt::Client::new(c as u32, &u) }).collect(), AHub { s })
}
