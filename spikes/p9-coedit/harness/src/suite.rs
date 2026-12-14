//! The conflict suite C1-C14 (PLAN 4.3). Each scenario: two editors make their edits on the same state without seeing each
//! other; their messages reach the server in the order A-first, then again B-first; everything is delivered; every replica
//! must converge and the expectation must hold in both orders. A is scored against the same expectations (where an
//! expectation names "server order", A's is the order the relay received them; the report also gives a lenient reading).
use std::collections::VecDeque;

use serde_json::json;
use wordcraft_doc::para::OBJ;
use wordcraft_doc::{Document, InlineObject, Path, Pos, StoryRef};
use wordcraft_engine::{Selection, Session};

use crate::cands;
use crate::fixtures;
use crate::sim::{Hub, Peer};

pub struct Room<P: Peer, H: Hub> {
    pub base: Document,
    pub peers: Vec<P>,
    pub sess: Vec<Session>,
    pub hub: H,
    inbox: Vec<VecDeque<Vec<u8>>>,
    /// outgoing messages held per client until `send`
    held: Vec<Vec<Vec<u8>>>,
}

impl<P: Peer, H: Hub> Room<P, H> {
    pub fn new(base: &Document, peers: Vec<P>, hub: H) -> Self {
        let n = peers.len();
        Room { base: base.clone(), sess: (0..n).map(|_| Session::new(base.clone())).collect(), peers, hub, inbox: vec![VecDeque::new(); n], held: vec![Vec::new(); n] }
    }

    /// Run `f` on client `c`'s editor and capture it; messages are held until `send(c)`.
    pub fn edit(&mut self, c: usize, f: impl FnOnce(&mut Session)) {
        let before = self.sess[c].doc.clone();
        f(&mut self.sess[c]);
        let cap = p9_core::capture(&before, &self.sess[c].doc);
        if !cap.steps.is_empty() {
            self.peers[c].local(&before, cap.steps);
        }
        let out = self.peers[c].outgoing();
        self.held[c].extend(out);
    }

    fn to_hub(&mut self, c: usize, m: Vec<u8>) {
        let n = self.peers.len();
        for (dest, me_too, out) in self.hub.on_msg(c as u32, &m) {
            match dest {
                Some(x) => self.inbox[x as usize].push_back(out),
                None => {
                    for x in 0..n {
                        if x != c || me_too {
                            self.inbox[x].push_back(out.clone());
                        }
                    }
                }
            }
        }
    }

    /// Client `c`'s held messages reach the server now.
    pub fn send(&mut self, c: usize) {
        for m in std::mem::take(&mut self.held[c]) {
            self.to_hub(c, m);
        }
    }

    /// Deliver everything until nothing moves.
    pub fn settle(&mut self) {
        loop {
            let mut moved = false;
            for c in 0..self.peers.len() {
                for m in std::mem::take(&mut self.held[c]) {
                    self.to_hub(c, m);
                    moved = true;
                }
                while let Some(m) = self.inbox[c].pop_front() {
                    let s = &mut self.sess[c];
                    self.peers[c].on_msg(&m, &mut s.doc);
                    s.clamp_selection();
                    let out = self.peers[c].outgoing();
                    self.held[c].extend(out);
                    moved = true;
                }
            }
            if !moved {
                break;
            }
        }
    }

    pub fn converged(&self) -> bool {
        let mut docs: Vec<Document> = self.sess.iter().map(|s| s.doc.clone()).collect();
        for p in &self.peers {
            docs.extend(p.extra_docs());
        }
        docs.push(self.hub.doc(&self.base));
        docs.iter().all(|d| *d == docs[0]) && self.peers.iter().all(|p| p.idle())
    }

    pub fn doc(&self) -> &Document {
        &self.sess[0].doc
    }
}

fn sel(s: &mut Session, p: &[u32], a: usize, b: usize) {
    s.sel = Selection { anchor: Pos::new(StoryRef::Body, Path(p.to_vec()), a), focus: Pos::new(StoryRef::Body, Path(p.to_vec()), b) };
}

fn typ(s: &mut Session, p: &[u32], off: usize, text: &str) {
    sel(s, p, off, off);
    for c in text.chars() {
        s.run("text.insert", &json!({"text": c.to_string()})).expect("type");
    }
}

fn cmd(s: &mut Session, id: &str) {
    s.run(id, &json!({})).unwrap_or_else(|e| panic!("{id}: {e}"));
}

const P0: &str = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJ";

fn base_text() -> Document {
    fixtures::finish(Document::from_text(&format!("{P0}\nsecond paragraph text here\nthird paragraph")))
}

fn text_of(d: &Document, i: usize) -> String {
    d.body.get(i).and_then(|b| b.as_para()).map(|p| p.text.clone()).unwrap_or_default()
}

fn table_path(d: &Document) -> u32 {
    d.body.iter().position(|b| b.as_table().is_some()).expect("table") as u32
}

fn cell_text(d: &Document, t: u32, r: usize, c: usize) -> String {
    d.body
        .get(t as usize)
        .and_then(|b| b.as_table())
        .and_then(|t| t.rows.get(r))
        .and_then(|r| r.cells.get(c))
        .map(|c| c.blocks.iter().map(|b| p9_core::step::block_text(b)).collect::<Vec<_>>().join("|"))
        .unwrap_or_default()
}

fn all_text(d: &Document) -> String {
    d.body.iter().map(|b| p9_core::step::block_text(b)).collect::<Vec<_>>().join("\n")
}

/// (final doc, a_first, texts told to the editors as dropped) -> (pass, lenient pass, note)
type Check = Box<dyn Fn(&Document, bool, &[String]) -> (bool, bool, String)>;

struct Scenario {
    id: &'static str,
    base: fn() -> Document,
    a: Box<dyn Fn(&mut Session)>,
    b: Box<dyn Fn(&mut Session)>,
    check: Check,
}

fn scenarios() -> Vec<Scenario> {
    let mut v: Vec<Scenario> = Vec::new();
    v.push(Scenario {
        id: "C1",
        base: base_text,
        a: Box::new(|s| typ(s, &[0], 10, "AAA")),
        b: Box::new(|s| typ(s, &[0], 10, "BBB")),
        check: Box::new(|d, a_first, _| {
            let t = text_of(d, 0);
            let want = if a_first { "AAABBB" } else { "BBBAAA" };
            let contiguous = t.get(10..16).is_some_and(|x| x == "AAABBB" || x == "BBBAAA");
            (t.get(10..16) == Some(want), contiguous, format!("{}", &t[..20.min(t.len())]))
        }),
    });
    v.push(Scenario {
        id: "C2",
        base: base_text,
        a: Box::new(|s| typ(s, &[0], 15, "XYZ")),
        b: Box::new(|s| {
            sel(s, &[0], 10, 25);
            cmd(s, "text.delete");
        }),
        check: Box::new(|d, _, _| {
            let t = text_of(d, 0);
            let ok = t.starts_with("0123456789XYZpqrst");
            (ok, ok, t[..20.min(t.len())].to_string())
        }),
    });
    v.push(Scenario {
        id: "C3",
        base: base_text,
        a: Box::new(|s| {
            sel(s, &[0], 5, 15);
            cmd(s, "format.bold");
        }),
        b: Box::new(|s| {
            sel(s, &[0], 10, 20);
            cmd(s, "format.italic");
        }),
        check: Box::new(|d, _, _| {
            let p = d.body[0].as_para().unwrap();
            let at = |o: usize| (p.props_of_char(o).bold == Some(true), p.props_of_char(o).italic == Some(true));
            let ok = at(5) == (true, false) && at(12) == (true, true) && at(14) == (true, true) && at(16) == (false, true) && at(20) == (false, false);
            (ok, ok, format!("5:{:?} 12:{:?} 16:{:?}", at(5), at(12), at(16)))
        }),
    });
    v.push(Scenario {
        id: "C4",
        base: base_text,
        a: Box::new(|s| {
            sel(s, &[0], 5, 15);
            cmd(s, "format.bold");
        }),
        b: Box::new(|s| typ(s, &[0], 15, "QQ")),
        check: Box::new(|d, a_first, _| {
            let p = d.body[0].as_para().unwrap();
            let i = p.text.find("QQ").unwrap_or(0);
            let bold = p.props_of_char(i).bold == Some(true) && p.props_of_char(i + 1).bold == Some(true);
            // typing continues the formatting on its left, in server order
            let ok = bold == a_first && i == 15;
            (ok, ok, format!("QQ at {i} bold={bold}"))
        }),
    });
    v.push(Scenario {
        id: "C5",
        base: base_text,
        a: Box::new(|s| {
            sel(s, &[0], 10, 10);
            cmd(s, "text.newParagraph");
        }),
        b: Box::new(|s| typ(s, &[0], 12, "QQ")),
        check: Box::new(|d, _, _| {
            let (t0, t1) = (text_of(d, 0), text_of(d, 1));
            let ok = t0 == "0123456789" && t1.get(2..4) == Some("QQ");
            (ok, ok, format!("{t0:?} / {:?}", &t1[..8.min(t1.len())]))
        }),
    });
    v.push(Scenario {
        id: "C6",
        base: base_text,
        a: Box::new(|s| {
            s.sel = Selection { anchor: Pos::body(1, 0), focus: Pos::body(2, 0) };
            cmd(s, "text.delete");
        }),
        b: Box::new(|s| typ(s, &[1], 7, "LOST")),
        check: Box::new(|d, _, told| {
            let all = all_text(d);
            let fragment = all.contains("LOST") || all.contains("second") || all.contains("paragraph text") || all.contains('L');
            let was_told = told.concat().contains("LOST");
            (!fragment && was_told, !fragment && was_told, format!("fragment={fragment} told={was_told} text={:?}", all.replace('\n', "/")))
        }),
    });
    v.push(Scenario {
        id: "C7",
        base: fixtures::table_doc,
        a: Box::new(|s| {
            let t = table_path(&s.doc);
            sel(s, &[t, 1, 0, 0], 0, 0);
            cmd(s, "table.insertRowAbove");
        }),
        b: Box::new(|s| {
            let t = table_path(&s.doc);
            typ(s, &[t, 1, 0, 0], 0, "QQ");
        }),
        check: Box::new(|d, _, _| {
            let t = table_path(d);
            let c = cell_text(d, t, 2, 0);
            let ok = c.starts_with("QQ");
            (ok, ok, format!("row 2 cell 0 = {c:?}, row 1 cell 0 = {:?}", cell_text(d, t, 1, 0)))
        }),
    });
    v.push(Scenario {
        id: "C8",
        base: fixtures::table_doc,
        a: Box::new(|s| {
            let t = table_path(&s.doc);
            sel(s, &[t, 0, 1, 0], 0, 0);
            cmd(s, "table.deleteColumn");
        }),
        b: Box::new(|s| {
            let t = table_path(&s.doc);
            typ(s, &[t, 0, 1, 0], 0, "QQ");
        }),
        check: Box::new(|d, _, told| {
            let all = all_text(d);
            let was_told = told.concat().contains("QQ");
            let ok = !all.contains('Q') && was_told;
            (ok, ok, format!("Q in doc={} told={was_told}", all.contains('Q')))
        }),
    });
    v.push(Scenario {
        id: "C9",
        base: fixtures::table_doc,
        a: Box::new(|s| {
            let t = table_path(&s.doc);
            sel(s, &[t, 1, 0, 0], 0, 0);
            cmd(s, "table.insertRowAbove");
            typ(s, &[t, 1, 0, 0], 0, "AROW");
        }),
        b: Box::new(|s| {
            let t = table_path(&s.doc);
            sel(s, &[t, 1, 0, 0], 0, 0);
            cmd(s, "table.insertRowAbove");
            typ(s, &[t, 1, 0, 0], 0, "BROW");
        }),
        check: Box::new(|d, a_first, _| {
            let t = table_path(d);
            let rows = d.body[t as usize].as_table().unwrap().rows.len();
            let (r1, r2) = (cell_text(d, t, 1, 0), cell_text(d, t, 2, 0));
            let want = if a_first { ("AROW", "BROW") } else { ("BROW", "AROW") };
            let both = rows == 5 && ((r1 == "AROW" && r2 == "BROW") || (r1 == "BROW" && r2 == "AROW"));
            (rows == 5 && r1 == want.0 && r2 == want.1, both, format!("rows={rows} r1={r1:?} r2={r2:?}"))
        }),
    });
    v.push(Scenario {
        id: "C10",
        base: base_text,
        a: Box::new(|s| {
            sel(s, &[0], 3, 3);
            cmd(s, "para.alignCenter");
        }),
        b: Box::new(|s| {
            sel(s, &[0], 3, 3);
            cmd(s, "para.alignRight");
        }),
        check: Box::new(|d, a_first, _| {
            let al = d.body[0].as_para().unwrap().props.align;
            let want = if a_first { Some(wordcraft_doc::Align::Right) } else { Some(wordcraft_doc::Align::Center) };
            let one = al == Some(wordcraft_doc::Align::Right) || al == Some(wordcraft_doc::Align::Center);
            (al == want, one, format!("{al:?}"))
        }),
    });
    v.push(Scenario {
        id: "C11",
        base: base_text,
        a: Box::new(|s| {
            sel(s, &[0], 10, 30);
            s.run("review.newComment", &json!({"text": "note"})).expect("comment");
        }),
        b: Box::new(|s| {
            sel(s, &[0], 20, 40);
            cmd(s, "text.delete");
        }),
        check: Box::new(|d, _, _| {
            let p = d.body[0].as_para().unwrap();
            let offs = p.object_offsets();
            let kinds: Vec<_> = offs.iter().map(|o| p.object_at(*o).cloned()).collect();
            let ok = offs.len() == 2
                && matches!(kinds[0], Some(InlineObject::CommentStart { .. }))
                && matches!(kinds[1], Some(InlineObject::CommentEnd { .. }))
                && p.text.get(offs[0] + OBJ.len_utf8()..offs[1]) == Some("abcdefghij")
                && d.comments.len() == 1;
            (ok, ok, format!("anchored {:?}", offs.first().zip(offs.get(1)).map(|(a, b)| p.text.get(a + 3..*b).unwrap_or("?").to_string())))
        }),
    });
    v.push(Scenario {
        id: "C12",
        base: base_text,
        a: Box::new(|s| {
            sel(s, &[1], 2, 2);
            cmd(s, "para.bullets");
        }),
        b: Box::new(|s| typ(s, &[1], 6, "QQ")),
        check: Box::new(|d, _, _| {
            let p = d.body[1].as_para().unwrap();
            let ok = p.props.numbering.is_some() && p.text.contains("QQ");
            (ok, ok, format!("list={} text={:?}", p.props.numbering.is_some(), p.text))
        }),
    });
    v.push(Scenario {
        id: "C13",
        base: || {
            // a tracked insertion by a third author, track changes on for everyone
            let mut s = Session::new(base_text());
            s.author = "Carol".into();
            cmd(&mut s, "review.trackChanges");
            typ(&mut s, &[2], 0, "CAROL ");
            fixtures::finish(s.doc)
        },
        a: Box::new(|s| {
            s.author = "Alice".into();
            typ(s, &[0], 5, "TRK");
        }),
        b: Box::new(|s| {
            s.author = "Bob".into();
            cmd(s, "review.rejectAll");
        }),
        check: Box::new(|d, _, _| {
            let p0 = d.body[0].as_para().unwrap();
            let i = p0.text.find("TRK");
            let author = i.and_then(|i| p0.props_of_char(i).ins).and_then(|r| d.revisions.get(r as usize)).map(|r| r.author.clone());
            let carol_gone = !all_text(d).contains("CAROL");
            let ok = i.is_some() && author.as_deref() == Some("Alice") && carol_gone;
            (ok, ok, format!("TRK at {i:?} author={author:?} carol rejected={carol_gone}"))
        }),
    });
    v
}

type Told<P> = dyn Fn(&[P]) -> Vec<String>;

fn run_one<P: Peer, H: Hub>(sc: &Scenario, a_first: bool, mk: &dyn Fn(&Document) -> (Vec<P>, H), told: &Told<P>) -> (bool, bool, bool, String) {
    let base = (sc.base)();
    let (peers, hub) = mk(&base);
    let mut room = Room::new(&base, peers, hub);
    room.edit(0, |s| (sc.a)(s));
    room.edit(1, |s| (sc.b)(s));
    if a_first {
        room.send(0);
        room.send(1);
    } else {
        room.send(1);
        room.send(0);
    }
    room.settle();
    let conv = room.converged();
    let t = told(&room.peers);
    let (ok, lenient, note) = (sc.check)(room.doc(), a_first, &t);
    (conv, ok, lenient, note)
}

pub fn run(cand: &str) {
    println!("| # | converged (A-first, B-first) | expectation (A-first, B-first) | lenient | notes (A-first / B-first) |");
    println!("|---|---|---|---|---|");
    let (mut pass, mut lenient) = (0, 0);
    for sc in scenarios() {
        let r: Vec<(bool, bool, bool, String)> = [true, false]
            .iter()
            .map(|&af| {
                if cand == "a" {
                    run_one(&sc, af, &|b| cands::a_session(b, 3), &|_: &[cands::APeer]| Vec::new())
                } else {
                    run_one(&sc, af, &|b| cands::b_session(b, 3), &|ps: &[cands::BPeer]| ps.iter().flat_map(|p| p.c.dropped.iter().map(|d| d.text.clone()).chain(p.c.notices.iter().cloned())).collect())
                }
            })
            .collect();
        let ok = r.iter().all(|(c, e, _, _)| *c && *e);
        let ok_l = r.iter().all(|(c, _, l, _)| *c && *l);
        pass += ok as usize;
        lenient += ok_l as usize;
        println!("| {} | {}, {} | {}, {} | {} | {} / {} |", sc.id, r[0].0, r[1].0, r[0].1, r[1].1, ok_l, r[0].3, r[1].3);
    }
    let c14 = c14(cand);
    pass += c14.0 as usize;
    lenient += c14.0 as usize;
    println!("| C14 | {} | {} | {} | {} |", c14.1, c14.0, c14.0, c14.2);
    println!("\n{cand}: {pass} of 14 pass (lenient reading: {lenient})");
}

/// C14: client 2 offline 5 minutes typing (only the letter Z, which nobody else types); clients 0 and 1 edit at random
/// meanwhile. Converges, and every Z that is not in the final document was told to its typist.
fn c14(cand: &str) -> (bool, String, String) {
    let mut conv_all = true;
    let mut ok_all = true;
    let mut notes = Vec::new();
    for seed in 0..5u64 {
        let base = fixtures::text_doc();
        let cfg = crate::sim::Cfg { clients: 3, edits: 300, lat_ms: (10, 200), jitter: 0.3, offline: Some((2, 0, 300_000)), seed: 700 + seed, typist: Some('\u{4E00}'), others: Some(std::env::var("P9_OTHERS").ok().and_then(|x| x.parse().ok()).unwrap_or(80)) };
        let (res, docs) = if cand == "a" {
            let (p, h) = cands::a_session(&base, 3);
            crate::sim::run(&base, p, h, &cfg)
        } else {
            let (p, h) = cands::b_session(&base, 3);
            crate::sim::run(&base, p, h, &cfg)
        };
        let mine = |c: &char| ('\u{4E00}'..'\u{5000}').contains(c);
        let told_z = res.told_text.chars().filter(mine).count();
        let kept: std::collections::BTreeSet<char> = all_text(&docs[0]).chars().filter(mine).collect();
        let present = kept.len();
        if std::env::var("P9_DEBUG").is_ok() {
            let told: std::collections::BTreeSet<char> = res.told_text.chars().filter(mine).collect();
            let missing: Vec<u32> = (0..res.typed_z as u32).filter(|i| { let c = char::from_u32(0x4E00 + i).unwrap(); !kept.contains(&c) && !told.contains(&c) }).collect();
            let dup = all_text(&docs[0]).chars().filter(mine).count() - present;
            eprintln!("seed {seed}: lost silently: {missing:?}, duplicated {dup}");
        }
        let lost = res.typed_z.saturating_sub(present);
        conv_all &= res.converged;
        ok_all &= res.converged && lost == told_z;
        notes.push(format!("seed {seed}: typed {}, kept {present}, lost {lost}, told {told_z} (drops {}, apply failures {})", res.typed_z, res.dropped, res.apply_failures));
    }
    (ok_all, conv_all.to_string(), notes.join("; "))
}
