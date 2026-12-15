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
    /// The wrapper's socket is up and the last `welcome` was applied.
    pub online: bool,
    /// The server's limit on one group's payload (`welcome.max_step`, 0 = unknown).
    pub max_step: usize,
    /// Server message text not applied yet.
    pub queue: Vec<String>,
    /// Messages to send (steps, presence), in order.
    pub out: Vec<String>,
    /// Events to show: (kind, text) with kind `dropped | notice | badGroup | retry | resync`.
    pub events: Vec<(&'static str, String)>,
    pub peers: BTreeMap<u64, Peer>,
    resume_at: Option<f64>,
    presence_sent: Option<(Pos, Pos)>,
    presence_at: f64,
    /// The selection moved within the presence interval: it goes out at `presence_at + PRESENCE_MS`.
    presence_due: bool,
    /// The document revision at the last capture: a change made outside a command is sent at once (`coedit_sync`).
    seen: u64,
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
        if !hold {
            let mut entries: Vec<Entry> = Vec::new();
            let mut carets = Vec::new();
            for text in std::mem::take(&mut self.queue) {
                match proto::parse(&text, self.slot) {
                    Server::Welcome {
                        client,
                        last,
                        max_step,
                        records,
                    } => {
                        self.max_step = max_step;
                        self.receive(s, &mut entries, now);
                        // the batch in flight is gone with the old connection: pending groups go again (the server acks a resend)
                        room::reconnect(s);
                        room::welcomed(s, last);
                        if client != 0 {
                            self.slot = client;
                        }
                        entries.extend(records);
                        self.online = true;
                    }
                    Server::Entries(e) => entries.extend(e),
                    Server::Reject { cseq, head } => {
                        self.receive(s, &mut entries, now);
                        room::reject(s, cseq, head);
                    }
                    Server::Refused { cseq, reason } => {
                        self.receive(s, &mut entries, now);
                        let ev = room::refused(s, cseq, &reason);
                        told(ev, &mut self.events, &mut self.resume_at, now);
                    }
                    // set after this batch's groups are applied, not mapped through them: the server relays a caret at once and the
                    // groups after their sync, so a caret is already in terms of the groups that came with it (mapping it through them
                    // moved a caret typed into a new table back into the paragraph before it)
                    Server::Presence { client, a, f } => carets.push((client, a, f)),
                    Server::Other => {}
                }
            }
            self.receive(s, &mut entries, now);
            for (client, a, f) in carets {
                let p = self.peers.entry(client).or_default();
                p.a = Some(a);
                p.f = Some(f);
            }
        }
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
                self.out.push(proto::steps_msg(&g));
            }
        }
        let sel = (s.sel.anchor.clone(), s.sel.focus.clone());
        self.presence_due = self.presence_sent.as_ref() != Some(&sel);
        if self.presence_due && now - self.presence_at >= PRESENCE_MS {
            self.out.push(proto::presence_msg(&sel.0, &sel.1));
            self.presence_sent = Some(sel);
            self.presence_at = now;
            self.presence_due = false;
        }
    }

    /// When the next `pump` has something to do by itself (a retry, a throttled caret), in ms from `now`.
    pub fn wake_in(&self, now: f64) -> Option<f64> {
        let presence = self
            .presence_due
            .then_some(self.presence_at + PRESENCE_MS - now);
        [self.resume_at.map(|t| t - now), presence]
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
}
