//! The live channel's messages as the editor reads and writes them (`docs/phase9/server-protocol.md`). The wrapper relays the
//! server's JSON text unchanged and sends what the editor builds here; step payloads are never parsed on the way (`RawValue`).
use docs_coedit::{Entry, Submit};
use serde::Deserialize;
use serde_json::value::RawValue;
use wordcraft_doc::Pos;

/// A server message the editor acts on. Everything else (joined, left, keeper, snapshot, closed...) is the wrapper's.
#[derive(Debug)]
pub enum Server {
    /// The answer to `hello` (first join or a reconnect): `client` = this session's slot, `last` = its last group in the log.
    /// `max_step`: the server's limit on one group's payload (`coedit_max_step_kb`; 0 = not said).
    /// `edit`: false when this session may not send (a viewer, or a member that lost the right meanwhile).
    Welcome {
        client: u64,
        last: u64,
        max_step: usize,
        edit: bool,
        /// the session's name as the server knows it: the author of this editor's comments and tracked changes (PLAN 10.2)
        name: String,
        records: Vec<Entry>,
        by: Vec<(u64, u64)>,
    },
    /// Log entries in order: other users' groups, and this session's own (acks) after a reconnect. `by`: (client, cseq) of each
    /// record (none for an ack).
    Entries(Vec<Entry>, Vec<(u64, u64)>),
    Reject {
        cseq: u64,
        head: u64,
    },
    /// A group the server did not take (`refused` with `cseq`; a refusal at join has no `cseq` and is the wrapper's).
    Refused {
        cseq: u64,
        reason: String,
    },
    /// `c`: the sender's last group in its own model when it sent the caret (the caret is in terms of its groups up to `c`).
    Presence {
        client: u64,
        a: Pos,
        f: Pos,
        c: u64,
    },
    /// A member left (its caret goes).
    Left {
        client: u64,
    },
    Other,
}

#[derive(Deserialize)]
struct Msg<'a> {
    t: &'a str,
    #[serde(default)]
    seq: u64,
    cseq: Option<u64>,
    #[serde(default)]
    head: u64,
    #[serde(default)]
    client: u64,
    #[serde(default)]
    last: u64,
    #[serde(default)]
    max_step: usize,
    #[serde(default)]
    reason: String,
    #[serde(default, borrow)]
    records: Vec<Rec<'a>>,
    #[serde(borrow)]
    data: Option<&'a RawValue>,
    edit: Option<bool>,
    #[serde(default)]
    name: String,
    /// an ack of a group the server stamped (author, date): the logged payload
    #[serde(default, borrow)]
    steps: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct Rec<'a> {
    seq: u64,
    client: u64,
    cseq: u64,
    #[serde(borrow)]
    steps: &'a RawValue,
}

#[derive(Deserialize)]
struct Caret {
    a: Pos,
    f: Pos,
    #[serde(default)]
    c: u64,
}

fn entries(records: &[Rec], slot: u64) -> Vec<Entry> {
    // own records (a reconnect's tail) count as acks: matched by (client, cseq)
    records
        .iter()
        .map(|r| Entry {
            seq: r.seq,
            mine: (slot != 0 && r.client == slot).then_some(r.cseq),
            payload: r.steps.get().as_bytes().to_vec(),
        })
        .collect()
}

fn authors(records: &[Rec]) -> Vec<(u64, u64)> {
    records.iter().map(|r| (r.client, r.cseq)).collect()
}

/// Read one server message (`slot`: this session's slot, 0 before the welcome). A message that does not parse is `Other`.
pub fn parse(text: &str, slot: u64) -> Server {
    let Ok(m) = serde_json::from_str::<Msg>(text) else {
        return Server::Other;
    };
    match m.t {
        "welcome" => Server::Welcome {
            client: m.client,
            last: m.last,
            max_step: m.max_step,
            edit: m.edit != Some(false),
            name: m.name,
            records: entries(&m.records, m.client),
            by: authors(&m.records),
        },
        "remote" => Server::Entries(entries(&m.records, slot), authors(&m.records)),
        // the ack's group is already in the editor: its payload is not needed (`Client::on_entries`), unless the server stamped it
        "ack" => match m.cseq {
            Some(c) => Server::Entries(
                vec![Entry {
                    seq: m.seq,
                    mine: Some(c),
                    payload: m
                        .steps
                        .map_or_else(Vec::new, |s| s.get().as_bytes().to_vec()),
                }],
                Vec::new(),
            ),
            None => Server::Other,
        },
        "reject" => m
            .cseq
            .map_or(Server::Other, |cseq| Server::Reject { cseq, head: m.head }),
        "refused" => m.cseq.map_or(Server::Other, |cseq| Server::Refused {
            cseq,
            reason: m.reason,
        }),
        "presence" => match m
            .data
            .and_then(|d| serde_json::from_str::<Caret>(d.get()).ok())
        {
            Some(c) if m.client != 0 => Server::Presence {
                client: m.client,
                a: c.a,
                f: c.f,
                c: c.c,
            },
            _ => Server::Other,
        },
        "left" => Server::Left { client: m.client },
        _ => Server::Other,
    }
}

/// `steps {base, cseq, prev, steps}`: `prev` always (steps.md 3); the payload is embedded as the JSON it is.
pub fn steps_msg(s: &Submit) -> String {
    format!(
        "{{\"t\":\"steps\",\"base\":{},\"cseq\":{},\"prev\":{},\"steps\":{}}}",
        s.base,
        s.cseq,
        s.prev,
        String::from_utf8_lossy(&s.payload)
    )
}

/// `presence {data: {a, f, c}}`: the selection's anchor and focus in the sender's model, and the sender's last group in it (review M4:
/// the server relays a caret at once and the groups after their sync, so a receiver holds a caret until it has the groups it counts).
pub fn presence_msg(a: &Pos, f: &Pos, c: u64) -> String {
    serde_json::json!({"t": "presence", "data": {"a": a, "f": f, "c": c}}).to_string()
}

/// The colour of a room member, by slot: the same list as the wrapper's users strip (`coedit.js` `COLORS`).
pub const COLORS: [[u8; 3]; 10] = [
    [0x1f, 0x77, 0xb4],
    [0xd6, 0x27, 0x28],
    [0x2c, 0xa0, 0x2c],
    [0x94, 0x67, 0xbd],
    [0xe3, 0x77, 0xc2],
    [0x8c, 0x56, 0x4b],
    [0xff, 0x7f, 0x0e],
    [0x17, 0xbe, 0xcf],
    [0xbc, 0xbd, 0x22],
    [0x7f, 0x7f, 0x7f],
];

pub fn color(slot: u64) -> [u8; 3] {
    // (slot - 1) mod 10 with slot 0 on the last colour, as `coedit.js` `color()` computes it
    COLORS[((slot % COLORS.len() as u64) as usize + COLORS.len() - 1) % COLORS.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use wordcraft_doc::{Path, StoryRef};

    #[test]
    fn records_keep_the_payload_bytes_and_own_ones_are_acks() {
        let text = r#"{"t":"welcome","protocol":1,"room":"r","client":2,"last":7,"head":9,"snapshot":0,"edit":true,"reason":"","peers":[],
            "records":[{"seq":8,"client":1,"cseq":3,"base":7,"user":"u","name":"n","ts":1,"steps":{"v":1,"steps":[{"textIns":{"s":"body","p":[0],"off":0,"text":"é","runs":[{"len":2,"props":{}}]}}]}},
                       {"seq":9,"client":2,"cseq":8,"base":8,"user":"v","name":"m","ts":2,"steps":{"v":1,"steps":[]}}]}"#;
        let Server::Welcome {
            client,
            last,
            records,
            ..
        } = parse(text, 0)
        else {
            panic!("not a welcome")
        };
        assert_eq!((client, last), (2, 7));
        assert_eq!(
            records.iter().map(|e| (e.seq, e.mine)).collect::<Vec<_>>(),
            [(8, None), (9, Some(8))]
        );
        assert!(
            String::from_utf8(records[0].payload.clone())
                .unwrap()
                .starts_with(r#"{"v":1,"steps":[{"textIns""#)
        );
        assert!(docs_coedit::decode(&records[0].payload).is_ok());
    }

    #[test]
    fn acks_rejects_refusals_and_presence() {
        assert!(
            matches!(parse(r#"{"t":"ack","seq":4,"cseq":2}"#, 1), Server::Entries(e, _) if e[0].seq == 4 && e[0].mine == Some(2))
        );
        assert!(matches!(
            parse(r#"{"t":"reject","head":9,"cseq":3}"#, 1),
            Server::Reject { cseq: 3, head: 9 }
        ));
        assert!(
            matches!(parse(r#"{"t":"refused","reason":"too_large","cseq":5}"#, 1), Server::Refused { cseq: 5, ref reason } if reason == "too_large")
        );
        // a refusal at join has no cseq: the wrapper handles it
        assert!(matches!(
            parse(r#"{"t":"refused","reason":"resync"}"#, 1),
            Server::Other
        ));
        let p = Pos {
            story: StoryRef::Part(3),
            path: Path(vec![1, 0, 0, 2]),
            off: 4,
        };
        // the server relays the sender's `data` with its slot
        let sent: serde_json::Value =
            serde_json::from_str(&presence_msg(&p, &Pos::default(), 4)).unwrap();
        let relayed = format!(r#"{{"t":"presence","client":4,"data":{}}}"#, sent["data"]);
        assert!(
            matches!(parse(&relayed, 1), Server::Presence { client: 4, a, c: 4, .. } if a == p)
        );
        assert!(matches!(parse("not json", 1), Server::Other));
        assert!(matches!(
            parse(r#"{"t":"presence","client":4,"data":{"x":1}}"#, 1),
            Server::Other
        ));
    }

    #[test]
    fn a_steps_message_embeds_the_payload() {
        let s = Submit {
            cseq: 3,
            base: 10,
            prev: 2,
            payload: br#"{"v":1,"steps":[{"notice":{"text":"a"}}]}"#.to_vec(),
        };
        let m: serde_json::Value = serde_json::from_str(&steps_msg(&s)).unwrap();
        assert_eq!(m["t"], "steps");
        assert_eq!(
            (m["base"].as_u64(), m["cseq"].as_u64(), m["prev"].as_u64()),
            (Some(10), Some(3), Some(2))
        );
        assert_eq!(m["steps"]["steps"][0]["notice"]["text"], "a");
    }

    #[test]
    fn colours_by_slot() {
        assert_eq!(color(1), COLORS[0]);
        assert_eq!(color(11), COLORS[0]);
        assert_eq!(color(0), COLORS[9]);
    }
}
