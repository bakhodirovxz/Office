//! The conflict suite C1-C14 (PLAN 4.3) through the real engine, the Session seam and the reference sequencer. Each scenario:
//! two editors edit the same state without seeing each other; their groups reach the server A-first, then (a fresh room)
//! B-first; everything is delivered; every replica must converge and the expectation hold in both orders.
mod common;

use std::collections::VecDeque;

use common::{Down, Hub, Up};
use docs_coedit::room;
use docs_coedit::sequencer::Sequencer;
use serde_json::json;
use wordcraft_doc::para::OBJ;
use wordcraft_doc::{Document, InlineObject, Path, Pos, StoryRef};
use wordcraft_engine::{Selection, Session};

struct Room {
    base: Document,
    sess: Vec<Session>,
    hub: Hub,
    inbox: Vec<VecDeque<Down>>,
    held: Vec<Vec<Up>>,
    told: Vec<String>,
}

impl Room {
    fn new(base: &Document, n: usize) -> Room {
        Room {
            base: base.clone(),
            sess: (0..n).map(|c| common::editor_session(base, c)).collect(),
            hub: Hub { seq: Sequencer::default(), ready: Vec::new() },
            inbox: vec![VecDeque::new(); n],
            held: vec![Vec::new(); n],
            told: Vec::new(),
        }
    }

    fn edit(&mut self, c: usize, f: impl FnOnce(&mut Session)) {
        f(&mut self.sess[c]);
        let out = room::outgoing(&mut self.sess[c]);
        self.held[c].extend(out.into_iter().map(Up::Submit));
    }

    #[allow(clippy::wrong_self_convention)] // "to the hub", not a conversion
    fn to_hub(&mut self, c: usize, m: Up) {
        let up = vec![true; self.sess.len()];
        for (x, d) in self.hub.on_up(c, m, &up) {
            self.inbox[x].push_back(d);
        }
    }

    fn send(&mut self, c: usize) {
        for m in std::mem::take(&mut self.held[c]) {
            self.to_hub(c, m);
        }
    }

    fn settle(&mut self) {
        loop {
            let mut moved = false;
            for c in 0..self.sess.len() {
                for m in std::mem::take(&mut self.held[c]) {
                    self.to_hub(c, m);
                    moved = true;
                }
                while let Some(d) = self.inbox[c].pop_front() {
                    let ev = match d {
                        Down::Entry(e) => room::receive(&mut self.sess[c], &[e]),
                        Down::Entries(v) => room::receive(&mut self.sess[c], &v),
                        Down::Reject { cseq, head } => {
                            room::reject(&mut self.sess[c], cseq, head);
                            Vec::new()
                        }
                        Down::Refused { cseq, reason } => room::refused(&mut self.sess[c], cseq, reason),
                    };
                    self.told.push(common::told(&ev));
                    let out = room::outgoing(&mut self.sess[c]);
                    self.held[c].extend(out.into_iter().map(Up::Submit));
                    moved = true;
                }
            }
            if !moved {
                break;
            }
        }
        for s in &mut self.sess {
            self.told.push(common::told(&room::take_events(s)));
        }
    }

    fn converged(&mut self) -> bool {
        let mut docs: Vec<Document> = self.sess.iter().map(|s| s.doc.clone()).collect();
        let mut idle = true;
        for s in &mut self.sess {
            let r = room::room(s).expect("room");
            idle &= r.client.idle();
            docs.push(r.client.confirmed.clone());
        }
        docs.push(self.hub.replay(&self.base));
        idle && docs.iter().all(|d| docs_coedit::capture::doc_eq(d, &docs[0]))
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
    common::finish(Document::from_text(&format!("{P0}\nsecond paragraph text here\nthird paragraph")))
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
        .map(|c| c.blocks.iter().map(|b| docs_coedit::step::block_text(b)).collect::<Vec<_>>().join("|"))
        .unwrap_or_default()
}

fn all_text(d: &Document) -> String {
    d.body.iter().map(|b| docs_coedit::step::block_text(b)).collect::<Vec<_>>().join("\n")
}

type Check = Box<dyn Fn(&Document, bool, &str) -> Result<(), String>>;

struct Scenario {
    id: &'static str,
    base: fn() -> Document,
    a: Box<dyn Fn(&mut Session)>,
    b: Box<dyn Fn(&mut Session)>,
    check: Check,
}

fn ok(cond: bool, note: String) -> Result<(), String> {
    if cond { Ok(()) } else { Err(note) }
}

fn scenarios() -> Vec<Scenario> {
    vec![
        Scenario {
            id: "C1 same-offset typing: both, contiguous, server order",
            base: base_text,
            a: Box::new(|s| typ(s, &[0], 10, "AAA")),
            b: Box::new(|s| typ(s, &[0], 10, "BBB")),
            check: Box::new(|d, a_first, _| {
                let t = text_of(d, 0);
                let want = if a_first { "AAABBB" } else { "BBBAAA" };
                ok(t.get(10..16) == Some(want), t)
            }),
        },
        Scenario {
            id: "C2 typing inside a range another deletes survives",
            base: base_text,
            a: Box::new(|s| typ(s, &[0], 15, "XYZ")),
            b: Box::new(|s| {
                sel(s, &[0], 10, 25);
                cmd(s, "text.delete");
            }),
            check: Box::new(|d, _, _| {
                let t = text_of(d, 0);
                ok(t.starts_with("0123456789XYZpqrst"), t)
            }),
        },
        Scenario {
            id: "C3 bold [5,15) + italic [10,20): [10,15) both",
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
                let p = d.body[0].as_para().expect("para");
                let at = |o: usize| (p.props_of_char(o).bold == Some(true), p.props_of_char(o).italic == Some(true));
                ok(
                    at(5) == (true, false) && at(12) == (true, true) && at(14) == (true, true) && at(16) == (false, true) && at(20) == (false, false),
                    format!("{:?} {:?} {:?}", at(5), at(12), at(16)),
                )
            }),
        },
        Scenario {
            id: "C4 typing right after a range another bolds inherits from the left in server order",
            base: base_text,
            a: Box::new(|s| {
                sel(s, &[0], 5, 15);
                cmd(s, "format.bold");
            }),
            b: Box::new(|s| typ(s, &[0], 15, "QQ")),
            check: Box::new(|d, a_first, _| {
                let p = d.body[0].as_para().expect("para");
                let i = p.text.find("QQ").unwrap_or(0);
                let bold = p.props_of_char(i).bold == Some(true) && p.props_of_char(i + 1).bold == Some(true);
                ok(bold == a_first && i == 15, format!("QQ at {i} bold={bold}"))
            }),
        },
        Scenario {
            id: "C5 Enter at 10, typing at 12: text in the second paragraph at 2",
            base: base_text,
            a: Box::new(|s| {
                sel(s, &[0], 10, 10);
                cmd(s, "text.newParagraph");
            }),
            b: Box::new(|s| typ(s, &[0], 12, "QQ")),
            check: Box::new(|d, _, _| {
                let (t0, t1) = (text_of(d, 0), text_of(d, 1));
                ok(t0 == "0123456789" && t1.get(2..4) == Some("QQ"), format!("{t0:?} / {t1:?}"))
            }),
        },
        Scenario {
            id: "C6 paragraph deleted while typed in: no fragment, typist told",
            base: base_text,
            a: Box::new(|s| {
                s.sel = Selection { anchor: Pos::body(1, 0), focus: Pos::body(2, 0) };
                cmd(s, "text.delete");
            }),
            b: Box::new(|s| typ(s, &[1], 7, "LOST")),
            check: Box::new(|d, _, told| {
                let all = all_text(d);
                let fragment = all.contains("LOST") || all.contains("second") || all.contains('L');
                ok(!fragment && told.contains("LOST"), format!("fragment={fragment} told={told:?}"))
            }),
        },
        Scenario {
            id: "C7 row inserted above, typing in the row below: same logical cell",
            base: common::table_doc,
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
                ok(cell_text(d, t, 2, 0).starts_with("QQ"), cell_text(d, t, 2, 0))
            }),
        },
        Scenario {
            id: "C8 column deleted while typed in: dropped, told",
            base: common::table_doc,
            a: Box::new(|s| {
                let t = table_path(&s.doc);
                sel(s, &[t, 0, 1, 0], 0, 0);
                cmd(s, "table.deleteColumn");
            }),
            b: Box::new(|s| {
                let t = table_path(&s.doc);
                typ(s, &[t, 0, 1, 0], 0, "QQ");
            }),
            check: Box::new(|d, _, told| ok(!all_text(d).contains('Q') && told.contains("QQ"), format!("told={told:?}"))),
        },
        Scenario {
            id: "C9 two rows inserted at one index: two rows, server order",
            base: common::table_doc,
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
                let rows = d.body[t as usize].as_table().map(|t| t.rows.len()).unwrap_or(0);
                let (r1, r2) = (cell_text(d, t, 1, 0), cell_text(d, t, 2, 0));
                let want = if a_first { ("AROW", "BROW") } else { ("BROW", "AROW") };
                ok(rows == 5 && r1 == want.0 && r2 == want.1, format!("rows={rows} {r1:?} {r2:?}"))
            }),
        },
        Scenario {
            id: "C10 centre vs right: one value, the later in server order",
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
                let al = d.body[0].as_para().and_then(|p| p.props.align);
                let want = if a_first { Some(wordcraft_doc::Align::Right) } else { Some(wordcraft_doc::Align::Center) };
                ok(al == want, format!("{al:?}"))
            }),
        },
        Scenario {
            id: "C11 comment [10,30) vs delete [20,40): comment anchored to [10,20)",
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
                let p = d.body[0].as_para().expect("para");
                let offs = p.object_offsets();
                let kinds: Vec<_> = offs.iter().map(|o| p.object_at(*o).cloned()).collect();
                let good = offs.len() == 2
                    && matches!(kinds[0], Some(InlineObject::CommentStart { .. }))
                    && matches!(kinds[1], Some(InlineObject::CommentEnd { .. }))
                    && p.text.get(offs[0] + OBJ.len_utf8()..offs[1]) == Some("abcdefghij")
                    && d.comments.len() == 1;
                ok(good, p.text.clone())
            }),
        },
        Scenario {
            id: "C12 list style vs typing: both",
            base: base_text,
            a: Box::new(|s| {
                sel(s, &[1], 2, 2);
                cmd(s, "para.bullets");
            }),
            b: Box::new(|s| typ(s, &[1], 6, "QQ")),
            check: Box::new(|d, _, _| {
                let p = d.body[1].as_para().expect("para");
                ok(p.props.numbering.is_some() && p.text.contains("QQ"), p.text.clone())
            }),
        },
        Scenario {
            id: "C13 track changes: A types, B rejects all: defined result, attribution kept",
            base: || {
                let mut s = Session::new(base_text());
                s.author = "Carol".into();
                cmd(&mut s, "review.trackChanges");
                typ(&mut s, &[2], 0, "CAROL ");
                common::finish(s.doc)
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
                let p0 = d.body[0].as_para().expect("para");
                let i = p0.text.find("TRK");
                let author = i.and_then(|i| p0.props_of_char(i).ins).and_then(|r| d.revisions.get(r as usize)).map(|r| r.author.clone());
                let carol_gone = !all_text(d).contains("CAROL");
                ok(
                    i.is_some() && author.as_deref() == Some("Alice") && carol_gone,
                    format!("TRK at {i:?} author={author:?} carol rejected={carol_gone}"),
                )
            }),
        },
    ]
}

fn run_one(sc: &Scenario, a_first: bool) -> Result<(), String> {
    let base = (sc.base)();
    let mut room = Room::new(&base, 3);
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
    if !room.converged() {
        return Err("did not converge".into());
    }
    let told = room.told.concat();
    (sc.check)(&room.sess[0].doc, a_first, &told)
}

#[test]
fn c1_to_c13_in_both_orders() {
    let mut fails = Vec::new();
    for sc in scenarios() {
        for a_first in [true, false] {
            if let Err(e) = run_one(&sc, a_first) {
                fails.push(format!("{} ({}): {e}", sc.id, if a_first { "A first" } else { "B first" }));
            }
        }
    }
    assert!(fails.is_empty(), "{}", fails.join("\n"));
}

/// C14: one editor offline 5 minutes typing 300 traced characters while two others edit: converges, and every traced character
/// is in the document, deleted by a user who saw it, or told.
#[test]
fn c14_offline_typist() {
    for seed in 0..5u64 {
        let base = common::text_doc();
        let cfg = common::Cfg {
            clients: 3,
            edits: 300,
            lat_ms: (10, 200),
            jitter: 0.3,
            offline: Some((2, 0, 300_000)),
            seed: 700 + seed,
            typist: true,
            others: Some(80),
            base: 0,
        };
        let (r, docs) = common::simulate(&base, &cfg, true);
        assert!(r.converged && r.xml_equal, "seed {seed}: {}", r.detail);
        assert!(r.lost_silently.is_empty(), "seed {seed}: lost {:?}", r.lost_silently);
        let present = common::chars(&docs[0]).iter().filter(|c| (**c as u32) >= common::TRACK0 + 2 * common::TRACK_SPAN).count();
        assert!(present > 250, "seed {seed}: only {present} of the offline typist's characters kept");
    }
}

/// Selective undo (PLAN 5.5): A types, B types elsewhere, A undoes: A's text goes, B's stays, on every replica.
#[test]
fn undo_reverts_only_own_steps() {
    let base = base_text();
    let mut room = Room::new(&base, 2);
    room.edit(0, |s| typ(s, &[0], 5, "AAA"));
    room.edit(1, |s| typ(s, &[1], 3, "BBB"));
    room.settle();
    room.edit(1, |s| typ(s, &[0], 0, "bb"));
    room.settle();
    room.edit(0, |s| cmd(s, "edit.undo"));
    room.settle();
    assert!(room.converged());
    let (t0, t1) = (text_of(&room.sess[0].doc, 0), text_of(&room.sess[0].doc, 1));
    assert_eq!(t0, format!("bb{P0}"), "A's typing undone, B's kept");
    assert!(t1.contains("BBB"));
    // redo brings A's text back at the same logical place
    room.edit(0, |s| cmd(s, "edit.redo"));
    room.settle();
    assert!(room.converged());
    assert_eq!(text_of(&room.sess[1].doc, 0), format!("bb01234AAA56789{}", &P0[10..]));
}

/// Undo while the own group is still pending (not yet acked), and undo of a delete that another user typed into meanwhile.
#[test]
fn undo_pending_and_undo_of_a_delete() {
    let base = base_text();
    let mut room = Room::new(&base, 2);
    room.edit(0, |s| {
        sel(s, &[0], 10, 20);
        cmd(s, "text.delete");
        cmd(s, "edit.undo");
    });
    room.settle();
    assert!(room.converged());
    assert_eq!(text_of(&room.sess[1].doc, 0), P0);
    // A deletes, B types just before the deleted range, A undoes the delete: both texts present
    room.edit(0, |s| {
        sel(s, &[0], 10, 20);
        cmd(s, "text.delete");
    });
    room.settle();
    room.edit(1, |s| typ(s, &[0], 10, "XY"));
    room.settle();
    room.edit(0, |s| cmd(s, "edit.undo"));
    room.settle();
    assert!(room.converged());
    let t = text_of(&room.sess[0].doc, 0);
    assert!(t.contains("XY") && t.contains("abcdefghij"), "{t}");
}

/// The remote caret follows the text it is in.
#[test]
fn selection_is_mapped_through_remote_steps() {
    let base = base_text();
    let mut room = Room::new(&base, 2);
    room.sess[0].sel = Selection::caret(Pos::body(0, 20));
    room.edit(1, |s| typ(s, &[0], 2, "INS"));
    room.settle();
    assert_eq!(room.sess[0].sel.focus.off, 23);
}

/// What an editor typed into a header or a footnote it had just made itself stays when another user's edit arrives before the server has
/// all of it (WP10 seed 2: 86 groups typed into a header made offline were dropped, though nobody had touched that place).
#[test]
fn typing_in_a_part_made_by_an_own_pending_group_survives() {
    for (id, what) in [("insert.createHeader", "header"), ("references.footnote", "footnote")] {
        let mut room = Room::new(&base_text(), 2);
        room.edit(0, |s| {
            sel(s, &[1], 3, 3);
            cmd(s, id);
        });
        for c in ["n", "e", "w", " ", "t", "x", "t"] {
            room.edit(0, |s| {
                s.run("text.insert", &json!({"text": c})).expect("type");
            });
        }
        room.edit(0, |s| cmd(s, "text.backspace"));
        assert!(matches!(room.sess[0].sel.focus.story, StoryRef::Part(_)), "{what}: the caret is in the new part");
        room.edit(1, |s| typ(s, &[0], 5, "BBB"));
        room.send(1);
        room.settle();
        assert!(room.converged(), "{what}");
        assert_eq!(room.told.concat(), "", "{what}: nothing dropped");
        let d = &room.sess[1].doc;
        assert!(
            d.parts.values().any(|p| p.blocks.iter().any(|b| docs_coedit::step::block_text(b).contains("ew tx"))),
            "{what}: the text is in the part"
        );
        assert!(text_of(d, 0).contains("BBB"));
    }
}
