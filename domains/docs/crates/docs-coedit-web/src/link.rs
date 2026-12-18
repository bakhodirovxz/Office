//! The room side of the bridge on a `Session` (no browser, no UI): the queued server messages go to `docs_coedit::room` in the
//! contract's order, the groups and presence to send come back as message text, and the events to show as `(kind, text)`.
//! `docs/phase9/wp6-wp7.md` section 1.3/1.4.
use std::collections::BTreeMap;

use docs_coedit::room;
use docs_coedit::{Entry, Event};
use wordcraft_doc::Pos;
use wordcraft_engine::Session;

use crate::proto::{self, Server};

/// Presence at most this often (PLAN 7: 10 a second).
pub const PRESENCE_MS: f64 = 100.0;
/// An IME composition holds remote groups at most this long (then they are applied under it).
pub const HOLD_MAX_MS: f64 = 10_000.0;
/// A caret waits at most this long for the sender's groups it counts.
pub const CARET_WAIT_MS: f64 = 3000.0;
/// After a `rate`/`quota`/`log_full`/`storage` refusal sending resumes this much later (`Event::Retry`).
pub const RETRY_MS: f64 = 1000.0;

/// Another member's caret, in this editor's model (mapped through every remote group applied since it came).
#[derive(Debug, Clone, Default)]
pub struct Peer {
    pub name: String,
    pub a: Option<Pos>,
    pub f: Option<Pos>,
}

#[derive(Default)]
pub struct Link {
    /// This session's slot (0 = may not edit: sends nothing, no presence).
    pub slot: u64,
    /// The session may send steps (an editing member, `welcome.edit`).
    pub may_send: bool,
    /// The name the server stamps on this member's comments and tracked changes (`welcome.name`); empty before the first welcome.
    pub author: String,
    /// The wrapper's socket is up and the last `welcome` was applied.
    pub online: bool,
    /// The server's limit on one group's payload (`welcome.max_step`, 0 = unknown).
    pub max_step: usize,
    /// Server message text not applied yet.
    pub queue: Vec<String>,
    /// Messages to send (steps, presence), in order.
    pub out: Vec<String>,
    /// Events to show: (kind, text) with kind `dropped | notice | badGroup | retry | resync | restricted`.
    pub events: Vec<(&'static str, String)>,
    pub peers: BTreeMap<u64, Peer>,
    resume_at: Option<f64>,
    presence_sent: Option<(Pos, Pos)>,
    presence_at: f64,
    /// The selection moved within the presence interval: it goes out at `presence_at + PRESENCE_MS`.
    presence_due: bool,
    /// The document revision at the last capture: a change made outside a command is sent at once (`coedit_sync`).
    seen: u64,
    /// Since when remote groups wait for an IME composition to end.
    hold_since: Option<f64>,
    /// A plugin invocation is open (`docs_plugins::bridge::locked()`, set by the bridge each frame): remote groups wait for it, so
    /// its text-map apply is not refused as stale (F17). Not capped here: the bridge ends an invocation at its own deadline.
    pub plugin: bool,
    /// Carets that came before the sender's groups they count: (c, anchor, focus, when).
    waiting: BTreeMap<u64, (u64, Pos, Pos, f64)>,
    /// The newest cseq of each member's groups applied here.
    held_cseq: BTreeMap<u64, u64>,
    /// Groups handed to the wrapper to send (a view-only member's stays 0).
    pub sent_groups: u64,
    /// Carets handed to the wrapper to send.
    carets_sent: u64,
}

/// A queued message that does not change the model (an ack, a reject, a caret, anything the editor ignores).
fn quiet(text: &str, slot: u64) -> bool {
    match proto::parse(text, slot) {
        Server::Entries(e, _) => e.iter().all(|x| x.mine.is_some() && x.payload.is_empty()),
        Server::Reject { .. } | Server::Presence { .. } | Server::Left { .. } | Server::Other => {
            true
        }
        Server::Welcome { .. } | Server::Refused { .. } => false,
    }
}

fn told(
    events: Vec<Event>,
    out: &mut Vec<(&'static str, String)>,
    resume_at: &mut Option<f64>,
    now: f64,
) {
    for e in events {
        match e {
            Event::Dropped(t) => out.push(("dropped", t)),
            Event::Notice(t) => out.push(("notice", t)),
            Event::BadGroup(seq) => out.push(("badGroup", seq.to_string())),
            Event::Retry(r) => {
                *resume_at = Some(now + RETRY_MS);
                out.push(("retry", r));
            }
            Event::Resync(r) => out.push(("resync", r)),
            Event::Restricted(t) => out.push(("restricted", t)),
        }
    }
}

impl Link {
    /// A room installed for `slot`: nothing is sent before the first `welcome` is applied.
    pub fn new(slot: u64, may_send: bool) -> Link {
        Link {
            slot,
            may_send: may_send && slot != 0,
            ..Link::default()
        }
    }

    fn receive(&mut self, s: &mut Session, entries: &mut Vec<Entry>, now: f64) {
        if entries.is_empty() {
            return;
        }
        // the other members' carets travel through the same rebase as the local selection (untrusted: clamped first)
        let mut keys = Vec::new();
        let mut pos = Vec::new();
        for (k, p) in &self.peers {
            for x in [&p.a, &p.f].into_iter().flatten() {
                keys.push(*k);
                pos.push(s.doc.clamp(x));
            }
        }
        let ev = room::receive_mapping(s, entries, &mut pos);
        entries.clear();
        let mut it = keys.into_iter().zip(pos);
        for p in self.peers.values_mut() {
            if p.a.is_some() {
                p.a = it.next().map(|x| x.1);
            }
            if p.f.is_some() {
                p.f = it.next().map(|x| x.1);
            }
        }
        told(ev, &mut self.events, &mut self.resume_at, now);
    }

    /// Apply the queued messages (unless `hold`: an IME composition is open), then collect what to send. `now` in ms.
    pub fn pump(&mut self, s: &mut Session, hold: bool, now: f64) {
        if room::room(s).is_none() {
            return;
        }
        // a save's stamp stays in the saved copy, never in the room (`room::unstamp`)
        room::unstamp(s);
        // the author of a comment or a tracked change is the session's user, whatever the editor's own setting says (the server
        // refuses any other, PLAN 10.2)
        if !self.author.is_empty() && s.author != self.author {
            s.author = self.author.clone();
        }
        // a composition holds only what would change the model under it (acks and rejects do not), and not for ever (review Low)
        let hold = hold && !self.queue.iter().all(|t| quiet(t, self.slot));
        self.hold_since = if hold {
            self.hold_since.or(Some(now))
        } else {
            None
        };
        let plugin = self.plugin && !self.queue.iter().all(|t| quiet(t, self.slot));
        if !plugin && (!hold || self.hold_since.is_some_and(|t| now - t >= HOLD_MAX_MS)) {
            self.hold_since = None;
            self.apply_queue(s, now);
        }
        self.release_carets(now);
        let ev = room::take_events(s);
        told(ev, &mut self.events, &mut self.resume_at, now);
        if !(self.may_send && self.online) {
            return;
        }
        if self.resume_at.is_some_and(|t| now >= t) {
            self.resume_at = None;
            room::resume(s);
        }
        if s.rev() != self.seen {
            // a host edit outside a command that touches the document (the plugin text-map apply) goes out now, not with the next
            // command. Not the save stamp (`stamp_save`, which does not touch): sent at once it moved the room's head between the
            // saved copy and its `?seq=`, and every save was answered `catch_up` (wp6-wp7.md, F-W2); it travels with the next group.
            s.coedit_sync();
            self.seen = s.rev();
        }
        for g in room::outgoing(s) {
            if self.max_step > 0 && g.payload.len() > self.max_step {
                // over the server's limit: a message that large would close the socket (the server's frame limit) instead of being
                // answered, so it is refused here as the server would refuse it (`too_large`: taken back out, its text shown); the
                // rest of the batch, sent with this group as `prev`, comes back `out_of_order` and goes again
                let ev = room::refused(s, g.cseq, "too_large");
                told(ev, &mut self.events, &mut self.resume_at, now);
            } else {
                self.sent_groups += 1;
                self.out.push(proto::steps_msg(&g));
            }
        }
        let sel = (s.sel.anchor.clone(), s.sel.focus.clone());
        self.presence_due = self.presence_sent.as_ref() != Some(&sel);
        // the last caret of a burst is never lost: the server keeps the newest one of its window (p9-web review round 3)
        if self.presence_due && now - self.presence_at >= PRESENCE_MS {
            let c = room::room(s).map_or(0, |r| r.client.last_cseq());
            self.out.push(proto::presence_msg(&sel.0, &sel.1, c));
            self.carets_sent += 1;
            self.presence_sent = Some(sel);
            self.presence_at = now;
            self.presence_due = false;
        }
    }

    fn apply_queue(&mut self, s: &mut Session, now: f64) {
        let mut entries: Vec<Entry> = Vec::new();
        for text in std::mem::take(&mut self.queue) {
            match proto::parse(&text, self.slot) {
                Server::Welcome {
                    client,
                    last,
                    max_step,
                    edit,
                    name,
                    records,
                    by,
                } => {
                    self.max_step = max_step;
                    if !name.is_empty() {
                        self.author = name;
                    }
                    self.receive(s, &mut entries, now);
                    // the batch in flight is gone with the old connection: pending groups go again (the server acks a resend)
                    room::reconnect(s);
                    room::welcomed(s, last);
                    if client != 0 {
                        self.slot = client;
                    }
                    // a member that may not send any more (a reconnect into a read-only seat) stops sending (the wrapper reopens it)
                    self.may_send &= edit && self.slot != 0;
                    entries.extend(records);
                    self.saw(&by);
                    self.online = true;
                }
                Server::Entries(e, by) => {
                    entries.extend(e);
                    self.saw(&by);
                }
                Server::Reject { cseq, head } => {
                    self.receive(s, &mut entries, now);
                    room::reject(s, cseq, head);
                }
                Server::Refused { cseq, reason } => {
                    self.receive(s, &mut entries, now);
                    let ev = room::refused(s, cseq, &reason);
                    told(ev, &mut self.events, &mut self.resume_at, now);
                }
                // never mapped through the groups of the batch it came with (review M4): it waits until this editor holds the
                // sender's groups it counts (`c`), then is set as it is (`release_carets`)
                Server::Presence { client, a, f, c } => {
                    self.waiting.insert(client, (c, a, f, now));
                }
                Server::Left { client } => {
                    self.peers.remove(&client);
                    self.waiting.remove(&client);
                }
                Server::Other => {}
            }
        }
        self.receive(s, &mut entries, now);
    }

    /// The newest cseq of each member's groups this editor holds (after this batch).
    fn saw(&mut self, by: &[(u64, u64)]) {
        for (client, cseq) in by {
            let x = self.held_cseq.entry(*client).or_default();
            *x = (*x).max(*cseq);
        }
    }

    /// Carets whose groups are here (or that waited too long: a group of theirs may have been refused) are set.
    fn release_carets(&mut self, now: f64) {
        let ready: Vec<u64> = self
            .waiting
            .iter()
            .filter(|(k, (c, _, _, at))| {
                self.held_cseq.get(k).copied().unwrap_or(0) >= *c || now - at >= CARET_WAIT_MS
            })
            .map(|(k, _)| *k)
            .collect();
        for k in ready {
            if let Some((_, a, f, _)) = self.waiting.remove(&k) {
                let p = self.peers.entry(k).or_default();
                p.a = Some(a);
                p.f = Some(f);
            }
        }
    }

    /// For the test seam: carets waiting (member, the cseq they wait for), the newest cseq held per member, carets sent.
    pub fn caret_state(&self) -> serde_json::Value {
        serde_json::json!({
            "waiting": self.waiting.iter().map(|(k, w)| (k.to_string(), serde_json::json!(w.0))).collect::<serde_json::Map<_, _>>(),
            "held": self.held_cseq.iter().map(|(k, c)| (k.to_string(), serde_json::json!(c))).collect::<serde_json::Map<_, _>>(),
            "sent": self.carets_sent,
        })
    }

    /// Keep only the members the wrapper lists (a member gone while this tab was away leaves no ghost caret).
    pub fn keep_peers(&mut self, clients: &[u64]) {
        self.peers.retain(|k, _| clients.contains(k));
        self.waiting.retain(|k, _| clients.contains(k));
    }

    /// When the next `pump` has something to do by itself (a retry, a throttled caret), in ms from `now`.
    pub fn wake_in(&self, now: f64) -> Option<f64> {
        let presence = self
            .presence_due
            .then_some(self.presence_at + PRESENCE_MS - now);
        let caret = self
            .waiting
            .values()
            .map(|w| w.3 + CARET_WAIT_MS - now)
            .reduce(f64::min);
        let hold = self.hold_since.map(|t| t + HOLD_MAX_MS - now);
        [self.resume_at.map(|t| t - now), presence, caret, hold]
            .into_iter()
            .flatten()
            .map(|d| d.max(0.0))
            .reduce(f64::min)
    }

    /// The socket went down: nothing is sent until the next `welcome`.
    pub fn offline(&mut self) {
        self.online = false;
    }

    /// (seq applied, pending groups) for the wrapper (`coeditState`).
    pub fn state(s: &mut Session) -> Option<(u64, usize)> {
        room::room(s).map(|r| (r.client.seq, r.client.pending_groups()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use docs_coedit::room::Room;
    use docs_coedit::sequencer::{Reply, Sequencer};
    use serde_json::{Value, json};

    fn session(text: &str) -> Session {
        let mut s = Session::new(wordcraft_doc::Document::from_text(text));
        let room = Room::new(&s.doc, 0, 0);
        room::install(&mut s, room);
        s
    }

    /// One member: its session and bridge, joined at seq 0 with `slot`.
    struct M {
        s: Session,
        l: Link,
    }

    impl M {
        fn new(text: &str, slot: u64) -> M {
            let mut s = Session::new(wordcraft_doc::Document::from_text(text));
            let room = Room::new(&s.doc, 0, slot as u32);
            room::install(&mut s, room);
            let mut l = Link::new(slot, true);
            l.queue
                .push(json!({"t":"welcome","client":slot,"last":0,"records":[]}).to_string());
            l.pump(&mut s, false, 0.0);
            M { s, l }
        }
        fn text(&self) -> String {
            self.s.doc.plain_text(wordcraft_doc::StoryRef::Body)
        }
    }

    /// The server's side for the test: the reference sequencer; acks, rejects and relays as the docserver sends them.
    fn serve(seq: &mut Sequencer, ms: &mut [M], now: f64) {
        for i in 0..ms.len() {
            let out = std::mem::take(&mut ms[i].l.out);
            for m in out {
                let v: Value = serde_json::from_str(&m).unwrap();
                if v["t"] != "steps" {
                    continue;
                }
                let slot = ms[i].l.slot;
                let payload = v["steps"].to_string();
                let cseq = v["cseq"].as_u64().unwrap();
                match seq.submit(
                    slot as u32,
                    cseq,
                    v["base"].as_u64().unwrap(),
                    v["prev"].as_u64().unwrap(),
                    payload.clone().into_bytes(),
                ) {
                    Reply::Accepted { seq: n } => {
                        for (j, o) in ms.iter_mut().enumerate() {
                            let msg = if j == i {
                                json!({"t":"ack","seq":n,"cseq":cseq}).to_string()
                            } else {
                                format!(
                                    r#"{{"t":"remote","records":[{{"seq":{n},"client":{slot},"cseq":{cseq},"base":0,"user":"u","name":"n","ts":0,"steps":{payload}}}]}}"#
                                )
                            };
                            o.l.queue.push(msg);
                        }
                    }
                    Reply::Duplicate { seq: n } => ms[i]
                        .l
                        .queue
                        .push(json!({"t":"ack","seq":n,"cseq":cseq}).to_string()),
                    Reply::Rejected { head } => ms[i]
                        .l
                        .queue
                        .push(json!({"t":"reject","cseq":cseq,"head":head}).to_string()),
                    Reply::OutOfOrder => ms[i].l.queue.push(
                        json!({"t":"refused","cseq":cseq,"reason":"out_of_order"}).to_string(),
                    ),
                }
            }
        }
        for m in ms.iter_mut() {
            m.l.pump(&mut m.s, false, now);
        }
    }

    #[test]
    fn two_members_type_at_once_and_converge() {
        let mut seq = Sequencer::default();
        let mut ms = [M::new("Hello world", 1), M::new("Hello world", 2)];
        ms[0].s.run("caret.docStart", &json!({})).unwrap();
        ms[0].s.run("text.insert", &json!({"text": "A1 "})).unwrap();
        ms[1].s.run("caret.docEnd", &json!({})).unwrap();
        ms[1].s.run("text.insert", &json!({"text": " B2"})).unwrap();
        let mut now = 0.0;
        for _ in 0..8 {
            for m in ms.iter_mut() {
                m.l.pump(&mut m.s, false, now);
            }
            serve(&mut seq, &mut ms, now);
            now += 50.0;
        }
        assert_eq!(ms[0].text(), ms[1].text());
        assert!(
            ms[0].text().contains("A1 Hello world B2"),
            "{}",
            ms[0].text()
        );
        assert_eq!(Link::state(&mut ms[0].s), Some((2, 0)));
    }

    #[test]
    fn nothing_is_applied_during_a_composition_and_nothing_sent_offline() {
        let mut s = session("abc");
        let mut l = Link::new(1, true);
        l.queue
            .push(json!({"t":"welcome","client":1,"last":0,"records":[]}).to_string());
        l.pump(&mut s, false, 0.0);
        let rec = r#"{"t":"remote","records":[{"seq":1,"client":2,"cseq":1,"base":0,"user":"u","name":"n","ts":0,"steps":{"v":1,"steps":[{"textIns":{"s":"body","p":[0],"off":0,"text":"X","runs":[{"len":1,"props":{}}]}}]}}]}"#;
        l.queue.push(rec.to_string());
        l.pump(&mut s, true, 10.0);
        assert_eq!(
            s.doc.plain_text(wordcraft_doc::StoryRef::Body),
            "abc",
            "held while composing"
        );
        l.pump(&mut s, false, 20.0);
        assert_eq!(s.doc.plain_text(wordcraft_doc::StoryRef::Body), "Xabc");
        l.offline();
        s.run("text.insert", &json!({"text": "y"})).unwrap();
        l.out.clear();
        l.pump(&mut s, false, 500.0);
        assert!(l.out.is_empty(), "offline: {:?}", l.out);
        // back: the welcome after the reconnect resumes sending, with prev always
        l.queue
            .push(json!({"t":"welcome","client":1,"last":0,"records":[]}).to_string());
        l.pump(&mut s, false, 600.0);
        let steps: Vec<Value> = l
            .out
            .iter()
            .map(|m| serde_json::from_str(m).unwrap())
            .filter(|v: &Value| v["t"] == "steps")
            .collect();
        assert_eq!(steps.len(), 1);
        assert_eq!(
            (steps[0]["base"].as_u64(), steps[0]["prev"].as_u64()),
            (Some(1), Some(0))
        );
    }

    #[test]
    fn a_too_large_refusal_is_told_and_a_rate_refusal_retries() {
        let mut s = session("abc");
        let mut l = Link::new(1, true);
        l.queue
            .push(json!({"t":"welcome","client":1,"last":0,"records":[]}).to_string());
        l.pump(&mut s, false, 0.0);
        s.run("text.insert", &json!({"text": "BIG"})).unwrap();
        l.pump(&mut s, false, 1.0);
        l.queue
            .push(json!({"t":"refused","reason":"too_large","cseq":1}).to_string());
        l.pump(&mut s, false, 2.0);
        assert_eq!(l.events, [("dropped", "BIG".to_string())]);
        assert_eq!(
            s.doc.plain_text(wordcraft_doc::StoryRef::Body),
            "abc",
            "taken back out of the editor"
        );
        l.events.clear();
        s.run("text.insert", &json!({"text": "z"})).unwrap();
        l.out.clear();
        l.pump(&mut s, false, 3.0);
        assert!(l.out.iter().any(|m| m.contains("\"cseq\":2")));
        l.queue
            .push(json!({"t":"refused","reason":"rate","cseq":2}).to_string());
        l.out.clear();
        l.pump(&mut s, false, 4.0);
        assert_eq!(l.events[0].0, "retry");
        assert!(!l.out.iter().any(|m| m.contains("\"t\":\"steps\"")), "held");
        l.pump(&mut s, false, 4.0 + RETRY_MS);
        assert!(
            l.out.iter().any(|m| m.contains("\"cseq\":2")),
            "sent again after the retry wait"
        );
    }

    #[test]
    fn a_save_stamp_stays_out_of_the_room() {
        let mut s = session("abc");
        let mut l = Link::new(1, true);
        l.queue
            .push(json!({"t":"welcome","client":1,"last":0,"records":[]}).to_string());
        l.pump(&mut s, false, 0.0);
        l.out.clear();
        s.stamp_save();
        let stamped = s.doc.core.revision;
        l.pump(&mut s, false, 500.0);
        assert!(
            !l.out.iter().any(|m| m.contains("\"t\":\"steps\"")),
            "{:?}",
            l.out
        );
        assert_eq!(Link::state(&mut s), Some((0, 0)));
        assert_ne!(
            s.doc.core.revision, stamped,
            "the live model is back to the room's"
        );
    }

    #[test]
    fn a_group_over_the_servers_limit_is_refused_here_and_never_sent() {
        let mut s = session("abc");
        let mut l = Link::new(1, true);
        l.queue.push(
            json!({"t":"welcome","client":1,"last":0,"max_step":200,"records":[]}).to_string(),
        );
        l.pump(&mut s, false, 0.0);
        s.run("text.insert", &json!({"text": "x".repeat(300)}))
            .unwrap();
        l.out.clear();
        l.pump(&mut s, false, 1.0);
        assert!(
            !l.out.iter().any(|m| m.contains("\"t\":\"steps\"")),
            "{:?}",
            l.out
        );
        assert_eq!(l.events, [("dropped", "x".repeat(300))]);
        assert_eq!(s.doc.plain_text(wordcraft_doc::StoryRef::Body), "abc");
    }

    #[test]
    fn a_remote_caret_moves_with_remote_text_and_a_viewer_sends_nothing() {
        let mut s = session("Hello");
        let mut l = Link::new(0, true);
        assert!(!l.may_send, "slot 0 never sends");
        l.queue
            .push(json!({"t":"welcome","client":0,"last":0,"records":[]}).to_string());
        l.queue.push(
            json!({"t":"presence","client":2,"data":{"a":{"story":"body","path":[0],"off":3},"f":{"story":"body","path":[0],"off":3}}}).to_string(),
        );
        l.pump(&mut s, false, 0.0);
        // a later batch's groups move the caret
        l.queue.push(r#"{"t":"remote","records":[{"seq":1,"client":3,"cseq":1,"base":0,"user":"u","name":"n","ts":0,"steps":{"v":1,"steps":[{"textIns":{"s":"body","p":[0],"off":0,"text":"ab","runs":[{"len":2,"props":{}}]}}]}}]}"#.to_string());
        l.pump(&mut s, false, 1.0);
        assert_eq!(l.peers[&2].f.as_ref().map(|p| p.off), Some(5));
        // a caret that came with groups is already in their terms: set as it is
        l.queue.push(r#"{"t":"remote","records":[{"seq":2,"client":3,"cseq":2,"base":1,"user":"u","name":"n","ts":0,"steps":{"v":1,"steps":[{"textIns":{"s":"body","p":[0],"off":0,"text":"cd","runs":[{"len":2,"props":{}}]}}]}}]}"#.to_string());
        l.queue.push(json!({"t":"presence","client":2,"data":{"a":{"story":"body","path":[0],"off":8},"f":{"story":"body","path":[0],"off":8}}}).to_string());
        l.pump(&mut s, false, 2.0);
        assert_eq!(l.peers[&2].f.as_ref().map(|p| p.off), Some(8));
        assert!(l.out.is_empty());
    }

    #[test]
    fn a_caret_waits_for_the_senders_groups_it_counts_then_is_set_as_it_is() {
        let mut s = session("Hello");
        let mut l = Link::new(1, true);
        l.queue
            .push(json!({"t":"welcome","client":1,"last":0,"records":[]}).to_string());
        l.pump(&mut s, false, 0.0);
        // member 3 typed "ab" at the start (its cseq 1) and sent its caret after it (off 2) before the group was relayed
        l.queue.push(json!({"t":"presence","client":3,"data":{"a":{"story":"body","path":[0],"off":2},"f":{"story":"body","path":[0],"off":2},"c":1}}).to_string());
        l.pump(&mut s, false, 10.0);
        assert!(
            l.peers.get(&3).is_none_or(|p| p.f.is_none()),
            "held until its group is here"
        );
        l.queue.push(r#"{"t":"remote","records":[{"seq":1,"client":3,"cseq":1,"base":0,"user":"u","name":"n","ts":0,"steps":{"v":1,"steps":[{"textIns":{"s":"body","p":[0],"off":0,"text":"ab","runs":[{"len":2,"props":{}}]}}]}}]}"#.to_string());
        l.pump(&mut s, false, 20.0);
        assert_eq!(
            l.peers[&3].f.as_ref().map(|p| p.off),
            Some(2),
            "not moved through its own group a second time"
        );
        // the member leaves: no ghost caret
        l.queue.push(json!({"t":"left","client":3}).to_string());
        l.pump(&mut s, false, 30.0);
        assert!(!l.peers.contains_key(&3));
    }

    #[test]
    fn a_composition_holds_remote_groups_but_not_acks_and_not_for_ever() {
        let mut s = session("abc");
        let mut l = Link::new(1, true);
        l.queue
            .push(json!({"t":"welcome","client":1,"last":0,"records":[]}).to_string());
        l.pump(&mut s, false, 0.0);
        s.run("text.insert", &json!({"text": "z"})).unwrap();
        l.pump(&mut s, false, 1.0);
        l.queue
            .push(json!({"t":"ack","seq":1,"cseq":1}).to_string());
        l.pump(&mut s, true, 2.0);
        assert_eq!(
            Link::state(&mut s),
            Some((1, 0)),
            "an ack is applied under a composition"
        );
        let rec = r#"{"t":"remote","records":[{"seq":2,"client":2,"cseq":1,"base":1,"user":"u","name":"n","ts":0,"steps":{"v":1,"steps":[{"textIns":{"s":"body","p":[0],"off":0,"text":"X","runs":[{"len":1,"props":{}}]}}]}}]}"#;
        l.queue.push(rec.to_string());
        l.pump(&mut s, true, 10.0);
        assert_eq!(Link::state(&mut s), Some((1, 0)), "held");
        l.pump(&mut s, true, 10.0 + HOLD_MAX_MS);
        assert_eq!(
            Link::state(&mut s),
            Some((2, 0)),
            "applied after the longest hold"
        );
    }

    #[test]
    fn a_reconnect_into_a_read_only_seat_stops_sending() {
        let mut s = session("abc");
        let mut l = Link::new(1, true);
        l.queue
            .push(json!({"t":"welcome","client":1,"last":0,"records":[]}).to_string());
        l.pump(&mut s, false, 0.0);
        l.offline();
        l.queue
            .push(json!({"t":"welcome","client":1,"last":0,"edit":false,"records":[]}).to_string());
        s.run("text.insert", &json!({"text": "q"})).unwrap();
        l.out.clear();
        l.pump(&mut s, false, 500.0);
        assert!(!l.may_send);
        assert_eq!(l.sent_groups, 0);
        assert!(l.out.is_empty(), "{:?}", l.out);
    }
    /// WP9 (PLAN 10.4): a plugin invocation is open (the editor is locked, the page works): remote groups wait, the bridge's input
    /// lock never reaches the room, and the plugin's own steps go out as the user's and are rebased over the remote ones.
    #[test]
    fn a_plugin_invocation_holds_remote_groups_and_its_lock_stays_out_of_the_room() {
        use docs_plugins::bridge::{self, Answer, Out, Registration};
        const JSON: &str = r#"{"id":"test-plugin","version":"1.0.0","api":1,"apps":["docs"],"publisher":"Test",
            "name":{"en":"Test plugin"},"permissions":{"document":"write"},"command":[{"id":"go","label":{"en":"Go"},"reads":["textmap"]}]}"#;
        docs_plugins::clear();
        bridge::reset();
        bridge::set_plugins(
            vec![Registration {
                manifest: serde_json::from_str(JSON).unwrap(),
                settings: None,
                enabled: true,
            }],
            None,
        );
        room::set_local_view(Some(bridge::without_lock));
        let mut m = M::new("abc", 1);
        docs_plugins::register(&mut m.s, "en");
        let go = m.s.run("plugin.test-plugin.go", &json!({})).unwrap();
        let call = go["pending"].clone();
        assert!(bridge::tick(&mut m.s));
        assert!(matches!(bridge::take_out().remove(0), Out::Call { .. }));
        m.l.plugin = bridge::locked();
        assert!(m.l.plugin);
        // the remote group arrives while the page works
        let rec = r#"{"t":"remote","records":[{"seq":1,"client":2,"cseq":1,"base":0,"user":"u","name":"n","ts":0,"steps":{"v":1,"steps":[{"textIns":{"s":"body","p":[0],"off":0,"text":"X","runs":[{"len":1,"props":{}}]}}]}}]}"#;
        m.l.queue.push(rec.to_string());
        m.l.pump(&mut m.s, false, 10.0);
        assert_eq!(m.text(), "abc", "the remote group waits for the invocation");
        assert!(
            m.l.out
                .iter()
                .all(|o| !o.contains("rotection") && !o.contains("settings")),
            "the input lock is not a step: {:?}",
            m.l.out
        );
        // the answer: one insert at the end, as the user's own command
        bridge::answer(
            &mut m.s,
            Answer {
                call,
                plugin: None,
                actions: json!([{"type": "run", "id": "text.insert", "params": {"text": "Z"}}]),
                blobs: vec![],
                reads: serde_json::Value::Null,
                more: false,
                abort: false,
                event: false,
            },
        );
        assert!(!bridge::locked());
        m.l.plugin = bridge::locked();
        m.l.pump(&mut m.s, false, 20.0);
        assert!(
            m.text().contains('X') && m.text().contains('Z'),
            "{}",
            m.text()
        );
        assert_eq!(m.s.doc.settings.protection, None);
        assert_eq!(
            m.l.sent_groups, 1,
            "the plugin's change is one group of the user's"
        );
        assert!(
            m.l.out.iter().all(|o| !o.contains("rotection")),
            "{:?}",
            m.l.out
        );
    }

    /// Security review L1: a plugin that keeps answering `more`, or a page `timeoutMs` of days, cannot hold the editor and the remote
    /// groups longer than `TOTAL_MAX_MS`.
    #[test]
    fn a_plugin_invocation_ends_at_the_total_cap() {
        use docs_plugins::bridge::{self, Registration};
        const JSON: &str = r#"{"id":"test-plugin","version":"1.0.0","api":1,"apps":["docs"],"publisher":"Test",
            "name":{"en":"Test plugin"},"permissions":{"document":"write"},"command":[{"id":"go","label":{"en":"Go"},"reads":["textmap"]}]}"#;
        docs_plugins::clear();
        bridge::reset();
        bridge::set_plugins(
            vec![Registration {
                manifest: serde_json::from_str(JSON).unwrap(),
                settings: None,
                enabled: true,
            }],
            Some(1e12),
        );
        room::set_local_view(Some(bridge::without_lock));
        let mut m = M::new("abc", 1);
        docs_plugins::register(&mut m.s, "en");
        m.s.run("plugin.test-plugin.go", &json!({})).unwrap();
        let t0 = 0.0;
        assert!(bridge::tick_at(&mut m.s, t0));
        assert!(
            bridge::tick_at(&mut m.s, t0 + bridge::TOTAL_MAX_MS - 1000.0),
            "still open before the cap"
        );
        assert!(
            !bridge::tick_at(&mut m.s, t0 + bridge::TOTAL_MAX_MS + 1000.0),
            "ended at the cap"
        );
        assert!(!bridge::locked());
    }

    /// A restricted member (docs/phase9/wp8.md limit 1): `level`, its model in the editor's mode (`app::restrict`), the name the
    /// server stamps as its author.
    fn restricted(text: &str, level: docs_coedit::policy::Level) -> M {
        let mut s = Session::new(wordcraft_doc::Document::from_text(text));
        let mut room = Room::new(&s.doc, 0, 1);
        room.level = level;
        room::install(&mut s, room);
        crate::app::restrict(&mut s.doc, level);
        let mut l = Link::new(1, true);
        l.queue.push(
            json!({"t":"welcome","client":1,"last":0,"records":[],"name":"Carol","level":"x"})
                .to_string(),
        );
        l.pump(&mut s, false, 0.0);
        // the next frame names the session's user as the author (`Link::pump`)
        l.pump(&mut s, false, 0.0);
        M { s, l }
    }

    /// What the member put on the wire, each group checked as the server checks it (`policy::admit` at `level`).
    fn sent(
        m: &mut M,
        level: docs_coedit::policy::Level,
        now: f64,
    ) -> Vec<Result<(), &'static str>> {
        use docs_coedit::policy::{Who, admit};
        m.l.pump(&mut m.s, false, now);
        let who = Who {
            level,
            slot: 1,
            name: "Carol",
            now_ms: 0,
        };
        let mut seq = room::room(&mut m.s).unwrap().client.seq;
        let r: Vec<_> = std::mem::take(&mut m.l.out)
            .iter()
            .filter_map(|o| serde_json::from_str::<Value>(o).ok())
            .filter(|v| v["t"] == "steps")
            .map(|v| {
                let p = v["steps"].to_string();
                assert!(
                    !p.contains("rotection") && !p.contains("track"),
                    "the local mode is not a step: {p}"
                );
                // the server's ack, so the next group goes out
                seq += 1;
                m.l.queue
                    .push(json!({"t":"ack","seq":seq,"cseq":v["cseq"]}).to_string());
                admit(&who, &|_, _| None, p.as_bytes()).map(|_| ())
            })
            .collect();
        m.l.pump(&mut m.s, false, now);
        crate::app::restrict(&mut m.s.doc, level);
        r
    }

    /// A comment session: the editor's `comments` mode refuses typing, a comment goes out in a form the server accepts, Undo is off,
    /// and a change past the mode is taken back with a `restricted` event instead of being sent.
    #[test]
    fn a_comment_session_comments_and_sends_nothing_else() {
        use docs_coedit::policy::Level;
        let mut m = restricted("hello world", Level::Comment);
        assert!(
            m.s.run("text.insert", &json!({"text": "x"})).is_err(),
            "typing is refused"
        );
        m.s.run("select.word", &json!({})).unwrap();
        let id =
            m.s.run("review.newComment", &json!({"text": "a note"}))
                .unwrap()["id"]
                .as_u64()
                .unwrap() as u32;
        assert_eq!(id >> 21, 1, "the comment's id is from the member's range");
        assert_eq!(sent(&mut m, Level::Comment, 1.0), vec![Ok(())]);
        m.s.run("review.reply", &json!({"id": id, "text": "more"}))
            .unwrap();
        m.s.run("review.resolveComment", &json!({"id": id}))
            .unwrap();
        assert_eq!(sent(&mut m, Level::Comment, 2.0), vec![Ok(()), Ok(())]);
        assert!(!m.s.can_undo(), "no Undo below edit");
        assert_eq!(m.s.doc.settings.protection.as_deref(), Some("comments"));
        // deleting its own thread removes the anchors too (a `textDel`, not in the comment row of wp8.md 2.3): taken back, told
        m.s.run("review.deleteComment", &json!({"id": id})).unwrap();
        assert_eq!(sent(&mut m, Level::Comment, 2.5), vec![]);
        assert_eq!(m.s.doc.comments.len(), 2);
        assert!(
            m.l.events.iter().any(|e| e.0 == "restricted"),
            "{:?}",
            m.l.events
        );
        m.l.events.clear();
        // past the mode (as a path the mode does not cover would): taken back, told, nothing sent
        m.s.doc.settings.protection = None;
        m.s.run("text.insert", &json!({"text": "x"})).unwrap();
        assert_eq!(m.text(), "hello world");
        assert_eq!(sent(&mut m, Level::Comment, 3.0), vec![]);
        assert!(
            m.l.events.iter().any(|e| e.0 == "restricted"),
            "{:?}",
            m.l.events
        );
        assert_eq!(m.s.doc.comments.len(), 2);
    }

    /// A review session: typing is tracked and sent, a tracked delete of text it did not write is sent, Backspace over its own
    /// tracked text (a real delete the server refuses, wp8.md limit 2) is taken back, accept/reject and the switch are refused.
    #[test]
    fn a_review_session_sends_tracked_changes_and_takes_back_its_own_deletes() {
        use docs_coedit::policy::Level;
        let mut m = restricted("hello world", Level::Review);
        m.s.run("caret.docEnd", &json!({})).unwrap();
        m.s.run("text.insert", &json!({"text": "XY"})).unwrap();
        assert_eq!(m.text(), "hello worldXY");
        assert!(m.s.doc.settings.track_changes);
        assert_eq!(sent(&mut m, Level::Review, 1.0), vec![Ok(())]);
        assert_eq!(m.s.doc.revisions.ids().count(), 1);
        m.s.run("text.backspace", &json!({})).unwrap();
        assert_eq!(m.text(), "hello worldXY", "its own tracked text stays");
        assert_eq!(sent(&mut m, Level::Review, 2.0), vec![]);
        assert!(
            m.l.events.iter().any(|e| e.0 == "restricted"),
            "{:?}",
            m.l.events
        );
        // a tracked delete of the original text
        m.s.run("caret.docStart", &json!({})).unwrap();
        m.s.run("text.delete", &json!({})).unwrap();
        assert_eq!(sent(&mut m, Level::Review, 3.0), vec![Ok(())]);
        assert_eq!(
            m.text(),
            "hello worldXY",
            "a tracked delete keeps the text, marked"
        );
        for id in [
            "review.acceptAll",
            "review.rejectAll",
            "review.accept",
            "review.reject",
        ] {
            assert!(m.s.run(id, &json!({})).is_err(), "{id}");
        }
        assert!(
            m.s.run("review.trackChanges", &json!({"value": false}))
                .is_err()
        );
        assert!(!m.s.can_undo(), "no Undo below edit");
    }
}
