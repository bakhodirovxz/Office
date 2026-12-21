//! The editor's side of a room (PLAN 6.2, `steps.md` section 3): the confirmed model, the pending groups, acks, remote groups
//! and the rebase, and selective undo of the user's own groups (PLAN 5.5, D7). Transport-free: the caller moves the bytes.
//!
//! Invariant: the editor's model == `confirmed` + every pending group in order (each group settled), so at quiescence (no
//! pending) every editor holds the base + the server's log, applied by the same deterministic `apply_group`.
use std::collections::VecDeque;

use wordcraft_doc::{Document, Path, Pos};

use crate::apply::apply_group;
use crate::capture::capture_checked;
use crate::rebase::{Dropped, Failed, rebase_apply};
use crate::step::{Step, decode, encode};

/// Confirmed groups kept for selective undo (their steps as applied); older own groups can no longer be undone.
pub const UNDO_LOG: usize = 4096;
/// Undo units kept (Word keeps more, but every unit costs a mapping through everything after it).
pub const UNDO_DEPTH: usize = 200;
/// Groups sent in one batch (the server's rate limit counts each one; after a reconnect the rest follow batch by batch).
pub const MAX_BATCH: usize = 16;

/// One group to send: the envelope's client seq, base server seq, the client seq that must be the sender's last group in the
/// log before this one (0 = none: the server refuses the group otherwise, `steps.md` 3), and the payload bytes.
#[derive(Debug, Clone, PartialEq)]
pub struct Submit {
    pub cseq: u64,
    pub base: u64,
    pub prev: u64,
    pub payload: Vec<u8>,
}

/// One log entry from the server: `mine` = the client seq when this client submitted it (an ack).
#[derive(Debug, Clone)]
pub struct Entry {
    pub seq: u64,
    pub mine: Option<u64>,
    pub payload: Vec<u8>,
}

/// What the editor must show or do after a call.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// A pending edit of this user could not be merged (its place was deleted meanwhile): show the text (O6).
    Dropped(String),
    /// Another user's delete removed text this user had typed meanwhile: show it (O6).
    Notice(String),
    /// The log has a gap, or this session may not send any more (read-only, room closed): reload from a snapshot.
    Resync(String),
    /// A logged group could not be read (another client's bad payload): it is skipped like an empty group, as everywhere.
    BadGroup(u64),
    /// The server did not take a group for now (`rate`, `quota`, `log_full`, `storage`): nothing is sent until
    /// [`Client::resume`] (call it after about a second; the edits stay in the editor).
    Retry(String),
    /// A change this session's level may not send was taken back before it left (`Room::level`): its text, for the user.
    Restricted(String),
}

#[derive(Debug, Clone)]
struct Pending {
    cseq: u64,
    steps: Vec<Step>,
    /// the base the group was last sent with (diagnostics)
    sent: Option<u64>,
}

/// An own group in the undo history.
#[derive(Debug, Clone)]
enum Own {
    Pending(u64),
    /// confirmed at `seq`; `inv` turns the state after it back into the state before it
    Confirmed {
        seq: u64,
        inv: Vec<Step>,
    },
}

#[derive(Debug, Default, Clone)]
pub struct Stats {
    pub acks: u64,
    pub remote_groups: u64,
    pub rebases: u64,
    pub rebase_steps: u64,
    pub rejects: u64,
    pub duplicates: u64,
    pub refused: u64,
    pub bad_groups: u64,
}

pub struct Client {
    /// Id namespace slot (`steps.md` 3.1).
    pub ns: u32,
    pub confirmed: Document,
    /// The last server seq applied to `confirmed`.
    pub seq: u64,
    pending: Vec<Pending>,
    /// The batch in flight: client seqs sent and not yet acked or refused.
    batch: Vec<u64>,
    /// The cseq of this client's last group in the log (the `prev` of the next batch's first group).
    last_logged: u64,
    /// A reject named this head: nothing is sent before the client holds it (the records come first on the ordered link).
    wait_head: u64,
    /// Held after a refusal that a retry may cure later ([`Event::Retry`]) or that ends editing ([`Event::Resync`]).
    hold: bool,
    next_cseq: u64,
    /// Steps of recent confirmed groups as applied, by seq (for mapping undo inverses).
    log: VecDeque<(u64, Vec<Step>)>,
    /// Undo units, oldest first: each the own groups of one undo step, in order.
    undo: Vec<Vec<Own>>,
    redo: Vec<Vec<Own>>,
    /// The next local group extends the last undo unit (typing coalesced into one undo step).
    /// The newest `KEEP_LAST` only (C3): a notice flood must not grow the client without limit.
    pub dropped: Vec<Dropped>,
    pub notices: Vec<String>,
    /// Rebased steps that did not apply (F26: classified; none may carry text).
    pub failed: Vec<Failed>,
    pub stats: Stats,
}

const KEEP_LAST: usize = 64;
fn keep_last<T>(v: &mut Vec<T>) {
    if v.len() > KEEP_LAST {
        v.drain(..v.len() - KEEP_LAST);
    }
}

impl Client {
    /// A client whose editor holds `base` = the room's state at `seq`.
    pub fn new(base: Document, seq: u64, ns: u32) -> Client {
        Client {
            ns,
            confirmed: base,
            seq,
            pending: Vec::new(),
            batch: Vec::new(),
            last_logged: 0,
            wait_head: 0,
            hold: false,
            next_cseq: 1,
            log: VecDeque::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            dropped: Vec::new(),
            notices: Vec::new(),
            failed: Vec::new(),
            stats: Stats::default(),
        }
    }

    /// No pending group: the editor holds exactly the confirmed state.
    pub fn idle(&self) -> bool {
        self.pending.is_empty()
    }

    pub fn pending_groups(&self) -> usize {
        self.pending.len()
    }

    /// The text the pending groups carry (what this user would lose if they were never sent: shown before a resync, O6).
    pub fn pending_text(&self) -> String {
        self.pending.iter().flat_map(|p| p.steps.iter().map(Step::told)).collect()
    }

    /// Diagnostics: each pending group's client seq and the base it was last sent with.
    pub fn pending_state(&self) -> Vec<(u64, Option<u64>)> {
        self.pending.iter().map(|p| (p.cseq, p.sent)).collect()
    }

    /// A local change, already in the editor's model (`new_unit`: it starts a new undo step; else it joins the last one).
    pub fn local(&mut self, steps: Vec<Step>, new_unit: bool) {
        if steps.is_empty() {
            return;
        }
        let cseq = self.push(steps);
        self.redo.clear();
        match self.undo.last_mut() {
            Some(u) if !new_unit => u.push(Own::Pending(cseq)),
            _ => {
                self.undo.push(vec![Own::Pending(cseq)]);
                if self.undo.len() > UNDO_DEPTH {
                    self.undo.remove(0);
                }
            }
        }
    }

    fn push(&mut self, steps: Vec<Step>) -> u64 {
        let cseq = self.next_cseq;
        self.next_cseq += 1;
        self.pending.push(Pending { cseq, steps, sent: None });
        cseq
    }

    /// The groups to send now: when no batch is in flight, up to [`MAX_BATCH`] pending groups, in order, on the same base,
    /// each naming the one before it (`prev`). While a batch waits for its answers nothing more is sent, nor after a reject
    /// before the head it named has arrived, nor while held after a refusal.
    pub fn outgoing(&mut self) -> Vec<Submit> {
        if !self.batch.is_empty() || self.hold || self.seq < self.wait_head {
            return Vec::new();
        }
        let base = self.seq;
        let mut prev = self.last_logged;
        let mut out = Vec::new();
        for p in self.pending.iter_mut().take(MAX_BATCH) {
            p.sent = Some(base);
            self.batch.push(p.cseq);
            out.push(Submit { cseq: p.cseq, base, prev, payload: encode(&p.steps) });
            prev = p.cseq;
        }
        out
    }

    /// The connection was lost: everything pending is sent again after `hello` (the server acks a group it already has).
    /// Returns the seq for `hello`.
    pub fn reconnect(&mut self) -> u64 {
        self.batch.clear();
        self.wait_head = 0;
        self.seq
    }

    /// The server's `welcome` named `last` as this session's last group in the log (`steps.md` 3): new groups continue after
    /// it. A client made fresh for a reload of the same session (a resync) must call it before its first group, or its groups
    /// would reuse cseqs the server already holds and be dropped as resends.
    /// The cseq of this client's newest group (0 = none yet): its own groups up to it are in the editor's model.
    pub fn last_cseq(&self) -> u64 {
        self.next_cseq - 1
    }

    pub fn welcomed(&mut self, last: u64) {
        self.last_logged = self.last_logged.max(last);
        self.next_cseq = self.next_cseq.max(last + 1);
    }

    /// Sending may go on after an [`Event::Retry`].
    pub fn resume(&mut self) {
        self.hold = false;
    }

    /// The server refused group `cseq` as stale at `head` (another user's group came first; the server sends it before the
    /// reject). Once the whole batch is answered and the head is here, the rest goes again, rebased.
    pub fn on_reject(&mut self, cseq: u64, head: u64) {
        self.stats.rejects += 1;
        self.batch.retain(|c| *c != cseq);
        self.wait_head = self.wait_head.max(head);
    }

    /// The server did not take group `cseq` for `reason` (`steps.md` 3): a group it can never take (`too_large`, `bad_steps`,
    /// a step policy's reason) is taken back out of the editor (the later groups rebased over its removal) and its text shown;
    /// a passing condition holds sending until [`Client::resume`]; a session that may not send any more is told to reload.
    /// `out_of_order` answers the groups after a refused one in the same batch: they go again with the next batch.
    pub fn on_refused(&mut self, cseq: u64, reason: &str, local: &mut Document) -> Vec<Event> {
        self.stats.refused += 1;
        self.batch.retain(|c| *c != cseq);
        match reason {
            "out_of_order" => Vec::new(),
            "rate" | "quota" | "log_full" | "storage" => {
                self.hold = true;
                vec![Event::Retry(reason.to_string())]
            }
            "read_only" | "protected" | "room_closed" | "not_joined" | "unauthorized" => {
                self.hold = true;
                vec![Event::Resync(reason.to_string())]
            }
            _ => self.revert(cseq, local),
        }
    }

    /// Takes pending group `cseq` out of the editor's model: the later pending groups are rebased over its inverse, and the
    /// text it carried is told (O6).
    fn revert(&mut self, cseq: u64, local: &mut Document) -> Vec<Event> {
        let Some(k) = self.pending.iter().position(|p| p.cseq == cseq) else { return Vec::new() };
        let mut before = self.confirmed.clone();
        for p in &self.pending[..k] {
            apply_group(&mut before, &p.steps);
        }
        let mut after = before.clone();
        apply_group(&mut after, &self.pending[k].steps);
        let (inv, _) = capture_checked(&after, &before);
        let gone = self.pending.remove(k);
        let mut events = Vec::new();
        let text: String = gone.steps.iter().map(Step::told).collect();
        if !text.is_empty() {
            events.push(Event::Dropped(text.clone()));
        }
        self.dropped.push(Dropped { step: gone.steps.first().cloned().unwrap_or(Step::Notice { text: String::new() }), text });
        keep_last(&mut self.dropped);
        let later: Vec<Pending> = self.pending.drain(k..).collect();
        let (tags, steps): (Vec<u64>, Vec<Step>) = later.iter().flat_map(|p| p.steps.iter().map(move |s| (p.cseq, s.clone()))).unzip();
        // `later` is defined after the reverted group; `inv` too; `before` = after + inv
        let mut d = before;
        let r = rebase_apply(&tags, &steps, &inv.steps, &mut d);
        for x in r.dropped.iter().filter(|x| !x.text.is_empty()) {
            events.push(Event::Dropped(x.text.clone()));
        }
        self.dropped.extend(r.dropped);
        keep_last(&mut self.dropped);
        self.failed.extend(r.failed);
        for p in later {
            let steps: Vec<Step> = r.kept.iter().filter(|(t, _)| *t == p.cseq).map(|(_, s)| s.clone()).collect();
            if steps.iter().any(|s| !matches!(s, Step::Notice { .. })) {
                self.pending.push(Pending { cseq: p.cseq, steps, sent: p.sent });
            }
        }
        self.forget_dead();
        *local = d;
        events
    }

    /// Undo entries of pending groups that are gone.
    fn forget_dead(&mut self) {
        let alive: Vec<u64> = self.pending.iter().map(|p| p.cseq).collect();
        for u in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            u.retain(|o| !matches!(o, Own::Pending(c) if !alive.contains(c)));
        }
        self.undo.retain(|u| !u.is_empty());
        self.redo.retain(|u| !u.is_empty());
    }

    /// Log entries from the server, in seq order (acks of own groups and remote groups). `local` is the editor's model; it is
    /// replaced by `confirmed` + the rebased pending groups when remote groups arrive.
    pub fn on_entries(&mut self, entries: &[Entry], local: &mut Document) -> Vec<Event> {
        self.on_entries_mapping(entries, local, &mut [])
    }

    /// [`Client::on_entries`], also mapping `positions` (the editor's selection ends, held in `local`) to the new model.
    /// A position whose paragraph went is left as it was: the caller clamps it.
    pub fn on_entries_mapping(&mut self, entries: &[Entry], local: &mut Document, positions: &mut [Pos]) -> Vec<Event> {
        let mut events = Vec::new();
        let mut remote: Vec<Step> = Vec::new();
        // the server stamped an own group (author, date: PLAN 10.2): the editor takes the logged form
        let mut stamped = false;
        for e in entries {
            // an answer to the batch in flight, even when this client already holds the entry (a resend acked again)
            if let Some(cseq) = e.mine {
                self.batch.retain(|c| *c != cseq);
            }
            if e.seq <= self.seq {
                self.stats.duplicates += 1;
                continue;
            }
            if e.seq != self.seq + 1 {
                events.push(Event::Resync(format!("gap: have {}, got {}", self.seq, e.seq)));
                break;
            }
            if let Some(cseq) = e.mine {
                // An own group: it must be the oldest pending one (the server keeps each client's order).
                if self.pending.first().is_some_and(|p| p.cseq == cseq) {
                    if !remote.is_empty() {
                        // remote groups came first: rebase onto them before this ack moves the base
                        self.rebase(std::mem::take(&mut remote), local, &mut events, positions);
                    }
                    let p = self.pending.remove(0);
                    let logged = decode(&e.payload).ok().filter(|l| !e.payload.is_empty() && *l != p.steps);
                    stamped |= logged.is_some();
                    self.confirm(e.seq, logged.as_deref().unwrap_or(&p.steps), Some(p.cseq));
                    self.last_logged = p.cseq;
                    self.stats.acks += 1;
                    continue;
                }
                // Not the oldest pending group (never expected: `prev` keeps the order): apply the logged form like a
                // remote one and forget the pending copy, so it is not applied twice.
                self.pending.retain(|p| p.cseq != cseq);
                self.last_logged = self.last_logged.max(cseq);
            }
            match decode(&e.payload) {
                Ok(steps) => {
                    for st in &steps {
                        if let Step::Notice { text } = st {
                            self.notices.push(text.clone());
                            keep_last(&mut self.notices);
                            events.push(Event::Notice(text.clone()));
                        }
                    }
                    let applied = self.confirm(e.seq, &steps, None);
                    remote.extend(applied);
                    self.stats.remote_groups += 1;
                }
                Err(_) => {
                    // a group no replica can read is an empty group everywhere (the headless apply skips it too)
                    self.stats.bad_groups += 1;
                    events.push(Event::BadGroup(e.seq));
                    let applied = self.confirm(e.seq, &[], None);
                    remote.extend(applied);
                }
            }
        }
        if !remote.is_empty() || stamped {
            self.rebase(remote, local, &mut events, positions);
        }
        // only acks: the editor already holds these changes; its model stays as it is
        events
    }

    /// Apply one log entry to `confirmed`; for an own group keep its inverse for undo. Returns the steps as applied.
    fn confirm(&mut self, seq: u64, steps: &[Step], own: Option<u64>) -> Vec<Step> {
        let pre = own.map(|_| self.confirmed.clone());
        let (applied, _) = apply_group(&mut self.confirmed, steps);
        self.seq = seq;
        if let (Some(cseq), Some(pre)) = (own, pre) {
            let (inv, _) = capture_checked(&self.confirmed, &pre);
            for u in self.undo.iter_mut().chain(self.redo.iter_mut()) {
                for o in u.iter_mut() {
                    if matches!(o, Own::Pending(c) if *c == cseq) {
                        *o = Own::Confirmed { seq, inv: inv.steps.clone() };
                    }
                }
            }
        }
        self.log.push_back((seq, applied.clone()));
        while self.log.len() > UNDO_LOG {
            self.log.pop_front();
        }
        applied
    }

    fn rebase(&mut self, remote: Vec<Step>, local: &mut Document, events: &mut Vec<Event>, positions: &mut [Pos]) {
        if self.pending.is_empty() && positions.is_empty() {
            *local = self.confirmed.clone();
            return;
        }
        self.stats.rebases += 1;
        let (mut tags, mut steps): (Vec<u64>, Vec<Step>) = self.pending.iter().flat_map(|p| p.steps.iter().map(move |s| (p.cseq, s.clone()))).unzip();
        self.stats.rebase_steps += steps.len() as u64;
        // the positions travel as empty insertions after every pending step (they map exactly like a caret would)
        for (i, pos) in positions.iter().enumerate() {
            tags.push(PROBE - i as u64);
            steps.push(probe(pos));
        }
        let mut d = self.confirmed.clone();
        let mut r = rebase_apply(&tags, &steps, &remote, &mut d);
        for (i, pos) in positions.iter_mut().enumerate() {
            if let Some((_, Step::TextIns { s, p, off, .. })) = r.kept.iter().find(|(t, _)| *t == PROBE - i as u64) {
                *pos = Pos { story: *s, path: Path(p.clone()), off: *off };
            }
        }
        r.kept.retain(|(t, _)| *t <= PROBE - positions.len() as u64);
        r.dropped.retain(|x| !is_probe(&x.step));
        for x in r.dropped.iter().filter(|x| !x.text.is_empty()) {
            events.push(Event::Dropped(x.text.clone()));
        }
        self.dropped.extend(r.dropped);
        keep_last(&mut self.dropped);
        self.failed.extend(r.failed);
        // regroup by tag; a group whose steps all went is dropped (it stays out of the undo history too)
        let mut next: Vec<Pending> = Vec::with_capacity(self.pending.len());
        for p in &self.pending {
            let steps: Vec<Step> = r.kept.iter().filter(|(t, _)| *t == p.cseq).map(|(_, s)| s.clone()).collect();
            if steps.iter().any(|s| !matches!(s, Step::Notice { .. })) {
                // A group in flight stays in flight: a remote group arriving before its ack means the server will refuse it
                // (it is answered on the same ordered link after that group), and the reject sends the rebased form again.
                next.push(Pending { cseq: p.cseq, steps, sent: p.sent });
            }
        }
        self.pending = next;
        self.forget_dead();
        *local = d;
    }

    pub fn can_undo(&self, redo: bool) -> bool {
        if redo { !self.redo.is_empty() } else { !self.undo.is_empty() }
    }

    /// Selective undo (PLAN 5.5): the user's last undo unit is inverted, each inverse mapped through every step applied after
    /// its group (other users' included), applied to `local` and queued as a new own group. Other users' steps are never
    /// undone. `false` = nothing to undo (or every inverse step lost its place: the events say which text).
    pub fn undo(&mut self, local: &mut Document, redo: bool, events: &mut Vec<Event>) -> bool {
        let Some(unit) = (if redo { self.redo.pop() } else { self.undo.pop() }) else {
            return false;
        };
        let mut extra: Vec<Step> = Vec::new();
        let mut d = local.clone();
        for own in unit.iter().rev() {
            let Some((inv, later)) = self.inverse_and_later(own, &extra) else {
                continue;
            };
            if inv.is_empty() {
                continue;
            }
            let tags = vec![0u64; inv.len()];
            let mut base = d.clone();
            let r = rebase_apply(&tags, &inv, &later_steps_since(&later), &mut base);
            // `rebase_apply` applied the mapped inverse to `base` = `d` here: keep it
            for x in r.dropped.iter().filter(|x| !x.text.is_empty()) {
                events.push(Event::Dropped(x.text.clone()));
            }
            self.failed.extend(r.failed);
            // the notices stay: an undo that removes another user's text tells that user (O6), as any delete does
            extra.extend(r.kept.into_iter().map(|(_, s)| s));
            d = base;
        }
        if !extra.iter().any(|s| !matches!(s, Step::Notice { .. })) {
            return false;
        }
        *local = d;
        let cseq = self.push(extra);
        let entry = vec![Own::Pending(cseq)];
        if redo {
            self.undo.push(entry);
        } else {
            self.redo.push(entry);
        }
        true
    }

    /// The inverse of an own group (defined on the state right after it) and every step applied after it, in order, up to
    /// the editor's current model (`extra` = the inverse steps already produced by this undo).
    fn inverse_and_later(&self, own: &Own, extra: &[Step]) -> Option<(Vec<Step>, Vec<Step>)> {
        match own {
            Own::Confirmed { seq, inv } => {
                if self.log.front().is_none_or(|(s, _)| *s > *seq) {
                    return None; // older than the kept log
                }
                let mut later: Vec<Step> = self.log.iter().filter(|(s, _)| s > seq).flat_map(|(_, v)| v.iter().cloned()).collect();
                later.extend(self.pending.iter().flat_map(|p| p.steps.iter().cloned()));
                later.extend(extra.iter().cloned());
                Some((inv.clone(), later))
            }
            Own::Pending(cseq) => {
                let k = self.pending.iter().position(|p| p.cseq == *cseq)?;
                let mut before = self.confirmed.clone();
                for p in &self.pending[..k] {
                    apply_group(&mut before, &p.steps);
                }
                let mut after = before.clone();
                let (applied, _) = apply_group(&mut after, &self.pending[k].steps);
                let _ = applied;
                let (inv, _) = capture_checked(&after, &before);
                let mut later: Vec<Step> = self.pending[k + 1..].iter().flat_map(|p| p.steps.iter().cloned()).collect();
                later.extend(extra.iter().cloned());
                Some((inv.steps, later))
            }
        }
    }
}

/// Tags of position probes (never a client seq).
const PROBE: u64 = u64::MAX;

fn probe(pos: &Pos) -> Step {
    Step::TextIns { s: pos.story, p: pos.path.0.clone(), off: pos.off, text: String::new(), runs: Vec::new(), objs: Vec::new() }
}

fn is_probe(s: &Step) -> bool {
    matches!(s, Step::TextIns { text, .. } if text.is_empty())
}

/// Notices carry no position: they are left out of the steps an inverse is mapped through.
fn later_steps_since(later: &[Step]) -> Vec<Step> {
    later.iter().filter(|s| !matches!(s, Step::Notice { .. })).cloned().collect()
}

#[cfg(test)]
mod keep_last_tests {
    use super::*;

    #[test]
    fn a_flood_stays_at_the_cap_and_keeps_the_newest() {
        let mut v: Vec<u32> = Vec::new();
        for i in 0..10_000 {
            v.push(i);
            keep_last(&mut v);
        }
        assert_eq!(v.len(), KEEP_LAST);
        assert_eq!(v[KEEP_LAST - 1], 9_999);
    }
}
