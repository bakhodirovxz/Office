//! Candidate B's protocol (PLAN 6.2 message set, reduced): the server sequences groups of steps in arrival order and accepts
//! a submission only when it was based on the current head (the ProseMirror-collab rule: the server never transforms; a
//! stale client rebases and resends). Messages are JSON (D9: JSON in the spike, postcard measured beside it).
use serde::{Deserialize, Serialize};
use wordcraft_doc::{Document, Path};

use crate::apply::{self, settle};
use crate::rebase::{Dropped, rebase};
use crate::step::Step;

/// One user action (one undo unit).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub g: u64,
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Msg {
    /// Client -> server: "I hold the log up to `seq`".
    Hello { seq: u64 },
    /// Client -> server: groups based on log position `base`.
    Submit { base: u64, groups: Vec<Group> },
    /// Server -> clients: groups `from..` of the log, all by `client` (its own = the ack).
    Remote { from: u64, client: u32, groups: Vec<Group> },
    /// Server -> the submitter: its `n` groups are now log positions `from..from + n`.
    Ack { from: u64, n: u64 },
    /// Server -> client: the submission was stale; the missing groups were (or will be) sent before this.
    Reject { head: u64 },
}

pub fn enc(m: &Msg) -> Vec<u8> {
    serde_json::to_vec(m).unwrap_or_default()
}

pub fn dec(b: &[u8]) -> Option<Msg> {
    serde_json::from_slice(b).ok()
}

pub enum Dest {
    One(u32),
    All,
    AllBut(u32),
}

/// The sequencer: an append-only log of (client, group). No document model (PLAN 6.4).
#[derive(Default)]
pub struct Server {
    pub log: Vec<(u32, Group)>,
    pub accepted: usize,
    pub rejected: usize,
}

impl Server {
    pub fn on_msg(&mut self, from: u32, bytes: &[u8]) -> Vec<(Dest, Vec<u8>)> {
        match dec(bytes) {
            Some(Msg::Hello { seq }) => self.tail(from, seq),
            Some(Msg::Submit { base, groups }) => {
                if base as usize == self.log.len() {
                    self.accepted += 1;
                    let from_seq = self.log.len() as u64;
                    let n = groups.len() as u64;
                    self.log.extend(groups.iter().cloned().map(|g| (from, g)));
                    vec![
                        (Dest::One(from), enc(&Msg::Ack { from: from_seq, n })),
                        (Dest::AllBut(from), enc(&Msg::Remote { from: from_seq, client: from, groups })),
                    ]
                } else {
                    self.rejected += 1;
                    vec![(Dest::One(from), enc(&Msg::Reject { head: self.log.len() as u64 }))]
                }
            }
            _ => Vec::new(),
        }
    }

    /// The log from `seq`, one message per run of one client's groups.
    pub fn tail(&self, to: u32, seq: u64) -> Vec<(Dest, Vec<u8>)> {
        let mut out = Vec::new();
        let mut i = seq as usize;
        while i < self.log.len() {
            let c = self.log[i].0;
            let mut j = i;
            while j < self.log.len() && self.log[j].0 == c {
                j += 1;
            }
            let groups = self.log[i..j].iter().map(|(_, g)| g.clone()).collect();
            out.push((Dest::One(to), enc(&Msg::Remote { from: i as u64, client: c, groups })));
            i = j;
        }
        out
    }

    /// The document the log describes (M1: the server's view, as the headless apply would build it).
    pub fn replay(&self, base: &Document) -> Document {
        let mut d = base.clone();
        for (_, g) in &self.log {
            apply_group(&mut d, &g.steps);
        }
        d
    }
}

/// Apply one sequenced group: each step (a step that does not fit is skipped, identically everywhere), then the
/// engine invariant. Returns the steps as applied (a join's `at` set to the real length) for mapping.
pub fn apply_group(d: &mut Document, steps: &[Step]) -> (Vec<Step>, usize) {
    let mut out = Vec::with_capacity(steps.len());
    let mut failed = 0;
    for st in steps {
        let mut st = st.clone();
        if let Step::Join { s, p, at } = &mut st
            && let Some(x) = d.para(*s, &Path(p.clone()))
        {
            *at = x.text.len();
        }
        match apply::apply(d, &st) {
            Ok(()) => out.push(st),
            Err(e) => {
                failed += 1;
                if crate::debug("P9_DEBUG_FAIL") {
                    eprintln!("APPLY FAIL {}: {e}: {}", st.kind(), serde_json::to_string(&st).unwrap_or_default().chars().take(300).collect::<String>());
                }
            }
        }
    }
    settle(d);
    (out, failed)
}

#[derive(Default, Debug, Clone)]
pub struct ClientStats {
    pub acks: u64,
    pub remote_groups: u64,
    pub rebases: u64,
    pub rebase_steps: u64,
    pub apply_failures: u64,
    pub rejects: u64,
}

pub struct Client {
    pub id: u32,
    pub confirmed: Document,
    pub seq: u64,
    /// (group id, step), oldest first.
    pub pending: Vec<(u64, Step)>,
    pub inflight: Option<usize>,
    pub next_g: u64,
    pub dropped: Vec<Dropped>,
    /// Texts other editors' deletes removed before this editor's user had seen them deleted (notices received).
    pub notices: Vec<String>,
    pub stats: ClientStats,
}

fn groups_of(p: &[(u64, Step)]) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    for (g, s) in p {
        match out.last_mut() {
            Some(l) if l.g == *g => l.steps.push(s.clone()),
            _ => out.push(Group { g: *g, steps: vec![s.clone()] }),
        }
    }
    out
}

impl Client {
    pub fn new(id: u32, base: &Document) -> Client {
        Client { id, confirmed: base.clone(), seq: 0, pending: Vec::new(), inflight: None, next_g: 1, dropped: Vec::new(), notices: Vec::new(), stats: ClientStats::default() }
    }

    /// A local command's steps (the editor's model already holds their effect).
    pub fn local(&mut self, steps: Vec<Step>) {
        if steps.is_empty() {
            return;
        }
        let g = ((self.id as u64) << 40) | self.next_g;
        self.next_g += 1;
        self.pending.extend(steps.into_iter().map(|s| (g, s)));
    }

    pub fn hello(&self) -> Vec<u8> {
        enc(&Msg::Hello { seq: self.seq })
    }

    pub fn disconnected(&mut self) {
        self.inflight = None;
    }

    pub fn idle(&self) -> bool {
        self.pending.is_empty() && self.inflight.is_none()
    }

    /// The next submission, if one may go now.
    pub fn outgoing(&mut self) -> Option<Vec<u8>> {
        if self.inflight.is_some() || self.pending.is_empty() {
            return None;
        }
        let groups = groups_of(&self.pending);
        self.inflight = Some(groups.len());
        Some(enc(&Msg::Submit { base: self.seq, groups }))
    }

    /// A server message; `local` is the editor's model (confirmed + pending), replaced when remote steps arrive.
    pub fn on_msg(&mut self, bytes: &[u8], local: &mut Document) {
        match dec(bytes) {
            Some(Msg::Remote { from, client, groups }) => {
                if from + groups.len() as u64 <= self.seq || from > self.seq {
                    return; // already held (a resend after reconnect) or a gap (cannot happen on a FIFO link)
                }
                let groups = &groups[(self.seq - from) as usize..];
                if client == self.id {
                    for g in groups {
                        let n = self.pending.iter().take_while(|(x, _)| *x == g.g).count();
                        self.pending.drain(..n);
                        apply_group(&mut self.confirmed, &g.steps);
                        self.seq += 1;
                    }
                    self.inflight = None;
                    self.stats.acks += 1;
                } else {
                    let pre = crate::debug("P9_DUMP").then(|| self.confirmed.clone());
                    let raw_groups = groups.to_vec();
                    let mut remote = Vec::new();
                    for g in groups {
                        for st in &g.steps {
                            if let Step::Notice { text } = st {
                                self.notices.push(text.clone());
                            }
                        }
                        let (applied, _) = apply_group(&mut self.confirmed, &g.steps);
                        remote.extend(applied);
                        self.seq += 1;
                        self.stats.remote_groups += 1;
                    }
                    if self.pending.is_empty() {
                        *local = self.confirmed.clone();
                        return;
                    }
                    self.stats.rebases += 1;
                    self.stats.rebase_steps += self.pending.len() as u64;
                    let (tags, steps): (Vec<u64>, Vec<Step>) = std::mem::take(&mut self.pending).into_iter().unzip();
                    let steps_dbg = steps.clone();
                    // local = confirmed + the rebased pending steps, each group settled as the server-ordered replay will
                    let mut d = self.confirmed.clone();
                    let (kept, dropped, failed) = crate::rebase::rebase_apply(&tags, &steps, &remote, &mut d);
                    self.dropped.extend(dropped);
                    self.stats.apply_failures += failed as u64;
                    let any_fail = failed > 0;
                    let text_fail = crate::rebase::TEXT_FAIL.with(|f| f.replace(false));
                    #[cfg(not(target_arch = "wasm32"))]
                    if (text_fail || (any_fail && !crate::debug("P9_DUMP_TEXT"))) && let (Some(pre), Ok(dir)) = (&pre, std::env::var("P9_DUMP")) {
                        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
                        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if n < 5 {
                            let pend: Vec<Group> = groups_of(&tags.iter().copied().zip(steps_dbg.iter().cloned()).collect::<Vec<_>>());
                            let v = serde_json::json!({"base": pre, "remote": raw_groups, "pending": pend});
                            let _ = std::fs::write(format!("{dir}/case{n}.json"), serde_json::to_vec(&v).unwrap_or_default());
                        }
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    if any_fail && crate::debug("P9_DEBUG_FAIL2") {
                        eprintln!("FAIL CASE client {}:
  remote: {}
  pending: {}
  rebased: {}", self.id, serde_json::to_string(&remote).unwrap_or_default(), serde_json::to_string(&steps_dbg).unwrap_or_default(), serde_json::to_string(&kept.iter().map(|x| &x.1).collect::<Vec<_>>()).unwrap_or_default());
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    if crate::debug("P9_DEBUG") {
                        let z = |d: &Document| d.body.iter().map(|b| crate::step::block_text(b)).collect::<String>().matches('Z').count();
                        let zp: usize = tags.len();
                        eprintln!("client {} rebase: Z before {} after {} (pending {} -> {}, remote {})", self.id, z(local), z(&d), zp, kept.len(), remote.len());
                        if z(local) != z(&d) {
                            for (g, st) in &self.pending { if let Step::TextIns { text, .. } = st { if text.contains('Z') { let _ = g; } } }
                            let sz = |v: &[(u64, Step)]| v.iter().filter(|(_, s)| matches!(s, Step::TextIns { text, .. } if text.contains('Z'))).count();
                            eprintln!("  Z inserts pending after rebase {}", sz(&kept));
                            eprintln!("  remote: {}", serde_json::to_string(&remote).unwrap_or_default());
                            eprintln!("  pending before: {}", serde_json::to_string(&steps_dbg).unwrap_or_default());
                            eprintln!("  pending after: {}", serde_json::to_string(&kept.iter().map(|x| &x.1).collect::<Vec<_>>()).unwrap_or_default());
                        }
                    }
                    self.pending = kept;
                    *local = d;
                }
            }
            Some(Msg::Ack { from, n }) => {
                if from != self.seq {
                    return; // a duplicate after reconnect: the tail carried these groups already
                }
                let groups = groups_of(&self.pending);
                for g in groups.iter().take(n as usize) {
                    let k = self.pending.iter().take_while(|(x, _)| *x == g.g).count();
                    self.pending.drain(..k);
                    apply_group(&mut self.confirmed, &g.steps);
                    self.seq += 1;
                }
                self.inflight = None;
                self.stats.acks += 1;
            }
            Some(Msg::Reject { .. }) => {
                self.inflight = None;
                self.stats.rejects += 1;
            }
            _ => {}
        }
    }
}

/// Rebase keeping each step's group tag (a step mapped to two keeps the tag on both).
pub fn rebase_tagged(tags: &[u64], steps: Vec<Step>, remote: &[Step]) -> (Vec<(u64, Step)>, Vec<Dropped>) {
    // Rebase step by step through the full remote list, threading the remote list through the earlier pending steps.
    let mut rs: Vec<Step> = remote.to_vec();
    let mut out = Vec::with_capacity(steps.len());
    let mut dropped = Vec::new();
    for (t, p) in tags.iter().zip(steps) {
        let (mapped, d) = rebase(vec![p.clone()], &rs);
        dropped.extend(d);
        out.extend(mapped.into_iter().map(|s| (*t, s)));
        // the remote list in the coordinates after `p`
        rs = rs_through(&rs, &p);
    }
    (out, dropped)
}

/// Map a list of (earlier, ordered) remote steps through one pending step defined on the same state as the first of them.
fn rs_through(rs: &[Step], p: &Step) -> Vec<Step> {
    // p is defined on the state before rs; mapping the list through p must thread p through the list as well.
    let mut out = Vec::with_capacity(rs.len());
    let mut ps = vec![p.clone()];
    for r in rs {
        let mut rr = vec![r.clone()];
        for x in &ps {
            rr = rr.iter().flat_map(|y| crate::rebase::map(y, x, false)).collect();
        }
        ps = ps.iter().flat_map(|x| crate::rebase::map(x, r, true)).collect();
        out.extend(rr);
    }
    out
}
