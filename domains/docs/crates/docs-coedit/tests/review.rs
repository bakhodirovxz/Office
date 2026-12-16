//! Regression tests for the adversarial review of p9-engine (C1, H1, H3, H4, M2, M3).
mod common;

use docs_coedit::client::{Client, Entry, Event};
use docs_coedit::room;
use docs_coedit::sequencer::{Reply, Sequencer};
use docs_coedit::{Step, apply_group, decode, encode};
use serde_json::json;
use wordcraft_doc::{Block, Document, Path, Pos, StoryRef};
use wordcraft_engine::{Selection, Session};

fn typ(s: &mut Session, p: &[u32], off: usize, text: &str) {
    s.sel = Selection::caret(Pos::new(StoryRef::Body, Path(p.to_vec()), off));
    for c in text.chars() {
        s.run("text.insert", &json!({"text": c.to_string()})).expect("type");
    }
}

/// Moves every client's outgoing groups through `seq` and hands every client the new entries (acks and remote groups).
fn round(seq: &mut Sequencer, sess: &mut [Session], told: &mut String) {
    for _ in 0..50 {
        let mut moved = false;
        for (c, s) in sess.iter_mut().enumerate() {
            for g in room::outgoing(s) {
                moved = true;
                match seq.submit(c as u32, g.cseq, g.base, g.prev, g.payload) {
                    Reply::Rejected { head } => room::reject(s, g.cseq, head),
                    Reply::OutOfOrder => told.push_str(&common::told(&room::refused(s, g.cseq, "out_of_order"))),
                    _ => {}
                }
            }
        }
        for (c, s) in sess.iter_mut().enumerate() {
            let have = room::room(s).map(|r| r.client.seq).unwrap_or(0);
            let entries: Vec<Entry> =
                seq.tail(have).map(|(n, e)| Entry { seq: n, mine: (e.client as usize == c).then_some(e.cseq), payload: e.payload.clone() }).collect();
            if !entries.is_empty() {
                moved = true;
                told.push_str(&common::told(&room::receive(s, &entries)));
            }
            told.push_str(&common::told(&room::take_events(s)));
        }
        if !moved {
            return;
        }
    }
}

fn replay(base: &Document, seq: &Sequencer) -> Document {
    let mut d = base.clone();
    for e in &seq.log {
        let steps = decode(&e.payload).unwrap_or_default();
        apply_group(&mut d, &steps);
    }
    d
}

/// H4: A inserts a row, B types in it, A undoes: the row goes, and B is told the text it held.
#[test]
fn an_undo_that_takes_another_users_text_tells_them() {
    let base = common::table_doc();
    let t = base.body.iter().position(|b| b.as_table().is_some()).expect("table") as u32;
    let mut sess: Vec<Session> = (0..2).map(|c| common::editor_session(&base, c)).collect();
    let (mut seq, mut told) = (Sequencer::default(), String::new());
    sess[0].sel = Selection::caret(Pos::new(StoryRef::Body, Path(vec![t, 1, 0, 0]), 0));
    sess[0].run("table.insertRowAbove", &json!({})).expect("row");
    round(&mut seq, &mut sess, &mut told);
    typ(&mut sess[1], &[t, 1, 0, 0], 0, "BTYPED");
    round(&mut seq, &mut sess, &mut told);
    sess[0].run("edit.undo", &json!({})).expect("undo");
    round(&mut seq, &mut sess, &mut told);
    let text = |d: &Document| d.body.iter().map(|b| docs_coedit::step::block_text(b)).collect::<String>();
    assert!(!text(&sess[1].doc).contains("BTYPED"), "the row went");
    assert!(told.contains("BTYPED"), "B was told: {told:?}");
    let r = replay(&base, &seq);
    for s in &sess {
        assert!(docs_coedit::capture::doc_eq(&s.doc, &r));
    }
}

/// H3: a group the server can never take is taken back out of the editor (its text told), the later ones rebased and sent;
/// `rate` holds sending until `resume`.
#[test]
fn a_refused_group_is_taken_back_and_the_rest_goes_on() {
    let base = common::text_doc();
    let mut s = common::editor_session(&base, 0);
    typ(&mut s, &[1], 0, "AAA");
    s.run("text.newParagraph", &json!({})).expect("enter");
    typ(&mut s, &[3], 0, "CCC");
    let out = room::outgoing(&mut s);
    assert!(out.len() >= 3);
    assert!(out.windows(2).all(|w| w[1].prev == w[0].cseq), "each group names the one before it");
    // the first group is too large for the server; the ordering rule (the reference sequencer, the server's rule) then refuses
    // every later one of the batch as out of order: none of them enters the log before the client has taken the first back
    let mut seq = Sequencer::default();
    let ev = room::refused(&mut s, out[0].cseq, "too_large");
    assert!(matches!(&ev[..], [Event::Dropped(t)] if t.contains('A')), "{ev:?}");
    for g in &out[1..] {
        assert!(matches!(seq.submit(1, g.cseq, g.base, g.prev, g.payload.clone()), Reply::OutOfOrder), "group {} logged out of order", g.cseq);
        room::refused(&mut s, g.cseq, "out_of_order");
    }
    assert_eq!(seq.head(), 0);
    let para = |s: &Session, i: usize| s.doc.body[i].as_para().map(|p| p.text.clone()).unwrap_or_default();
    // each keystroke is a group: the first A is taken back, the other two stay
    assert!(para(&s, 1).starts_with("AA") && !para(&s, 1).starts_with("AAA"), "the refused keystroke left the editor: {:?}", para(&s, 1));
    // the rest goes again; a rate refusal holds it until resume
    let again = room::outgoing(&mut s);
    assert!(!again.is_empty() && again[0].prev == 0);
    let ev = room::refused(&mut s, again[0].cseq, "rate");
    assert_eq!(ev, vec![Event::Retry("rate".into())]);
    for g in &again[1..] {
        assert!(matches!(seq.submit(1, g.cseq, g.base, g.prev, g.payload.clone()), Reply::OutOfOrder));
        room::refused(&mut s, g.cseq, "out_of_order");
    }
    assert!(room::outgoing(&mut s).is_empty(), "held");
    room::resume(&mut s);
    let last = room::outgoing(&mut s);
    assert_eq!(last.len(), again.len());
    // the log takes the batch now, and what it holds is exactly what the editor holds
    for g in &last {
        assert!(matches!(seq.submit(1, g.cseq, g.base, g.prev, g.payload.clone()), Reply::Accepted { .. }));
    }
    let d = replay(&base, &seq);
    assert!(docs_coedit::capture::doc_eq(&d, &s.doc), "{}", common::first_diff(&s.doc, &d));
}

/// H1: a logged group nobody can read is an empty group everywhere: the client tells, moves on, and the headless apply agrees.
#[test]
fn an_unreadable_group_is_skipped_by_everyone() {
    let base = common::text_doc();
    let mut a = Client::new(base.clone(), 0, 1);
    let mut local = base.clone();
    let good = encode(&[Step::TextIns {
        s: StoryRef::Body,
        p: vec![0],
        off: 0,
        text: "X".into(),
        runs: vec![wordcraft_doc::Run { len: 1, props: Default::default() }],
        objs: vec![],
    }]);
    let entries = vec![
        Entry { seq: 1, mine: None, payload: br#"{"v":1,"steps":[{"textIns":{"nonsense":1}}]}"#.to_vec() },
        Entry { seq: 2, mine: None, payload: good.clone() },
    ];
    let ev = a.on_entries(&entries, &mut local);
    assert!(ev.contains(&Event::BadGroup(1)), "{ev:?}");
    assert_eq!(a.seq, 2);
    let lines = format!("{}\n{}\n", String::from_utf8_lossy(&entries[0].payload), String::from_utf8_lossy(&good));
    let mut d = base.clone();
    let sum = docs_coedit::cli::apply_lines(&mut d, &lines).expect("apply");
    assert_eq!((sum.groups, sum.failed), (2, 1));
    assert!(docs_coedit::capture::doc_eq(&d, &a.confirmed));
    assert!(docs_coedit::capture::doc_eq(&d, &local));
}

/// M3: an object (here a comment anchor pair) dropped by a concurrent delete is told too.
#[test]
fn a_dropped_object_is_told() {
    let ins = Step::TextIns {
        s: StoryRef::Body,
        p: vec![1],
        off: 2,
        text: "\u{FFFC}".into(),
        runs: vec![wordcraft_doc::Run { len: 3, props: Default::default() }],
        objs: vec![wordcraft_doc::InlineObject::CommentStart { id: 7 }],
    };
    assert_eq!(ins.told(), "[object]");
    let base = common::text_doc();
    let mut c = Client::new(base.clone(), 0, 1);
    let mut local = base.clone();
    apply_group(&mut local, std::slice::from_ref(&ins));
    c.local(vec![ins], true);
    let del = encode(&[Step::BlockDel { s: StoryRef::Body, p: vec![1] }]);
    let ev = c.on_entries(&[Entry { seq: 1, mine: None, payload: del }], &mut local);
    assert!(ev.iter().any(|e| matches!(e, Event::Dropped(t) if t.contains("[object]"))), "{ev:?}");
}

/// M2: a block that does not hold together (runs not covering its text) is refused by every replica alike.
#[test]
fn a_malformed_block_is_refused() {
    let mut p = wordcraft_doc::Paragraph::new();
    p.text = "hello".into();
    p.runs = vec![wordcraft_doc::Run { len: 2, props: Default::default() }];
    let st = Step::BlockIns { s: StoryRef::Body, p: vec![0], block: std::sync::Arc::new(Block::Para(p)) };
    let mut d = common::text_doc();
    assert!(docs_coedit::apply(&mut d, &st).is_err());
    let big = format!(r#"{{"v":1,"steps":[{}]}}"#, vec![r#"{"notice":{"text":""}}"#; docs_coedit::step::MAX_STEPS + 1].join(","));
    assert!(decode(big.as_bytes()).is_err());
}

/// M2: the one-splice insertion gives exactly what inserting run by run gave.
#[test]
fn the_spliced_insert_matches_run_by_run() {
    let mut rng = common::Rng::new(5);
    let bold = wordcraft_doc::CharProps { bold: Some(true), ..Default::default() };
    for _ in 0..3000 {
        let mut p = wordcraft_doc::Paragraph::new();
        let words = ["ab", "ş", "\u{FFFC}", "cd ", "я"];
        for _ in 0..rng.below(6) {
            let w = *rng.pick(&words);
            let props = if rng.chance(0.5) { bold.clone() } else { Default::default() };
            let at = p.text.len();
            if w == "\u{FFFC}" {
                p.insert_object(at, wordcraft_doc::InlineObject::CommentStart { id: 1 }, &props).expect("obj");
            } else {
                p.insert_text(at, w, &props).expect("text");
            }
        }
        let mut offs: Vec<usize> = (0..=p.text.len()).filter(|o| p.text.is_char_boundary(*o)).collect();
        let off = offs.swap_remove(rng.below(offs.len()));
        let (mut text, mut runs, mut objs) = (String::new(), vec![], vec![]);
        for _ in 0..rng.below(4) {
            let w = *rng.pick(&words);
            let props = if rng.chance(0.5) { bold.clone() } else { Default::default() };
            text.push_str(w);
            runs.push(wordcraft_doc::Run { len: w.len(), props });
            if w == "\u{FFFC}" {
                objs.push(wordcraft_doc::InlineObject::CommentEnd { id: 2 });
            }
        }
        let mut fast = p.clone();
        docs_coedit::apply::para_ins(&mut fast, off, &text, &runs, &objs).expect("ins");
        // the old way: run by run, object by object, through the paragraph's own primitives
        let (mut at, mut start, mut k) = (off, 0usize, 0usize);
        for r in &runs {
            let seg = &text[start..start + r.len];
            start += r.len;
            for piece in seg.split_inclusive('\u{FFFC}') {
                let (plain, obj) = match piece.strip_suffix('\u{FFFC}') {
                    Some(x) => (x, true),
                    None => (piece, false),
                };
                if !plain.is_empty() {
                    at += p.insert_text(at, plain, &r.props).expect("text");
                }
                if obj {
                    p.insert_object(at, objs[k].clone(), &r.props).expect("obj");
                    k += 1;
                    at += 3;
                }
            }
        }
        assert_eq!(fast, p, "{text:?} at {off}");
    }
}

/// C1: the room's snapshot is the model's JSON. A tracked change by member 2 (ids in its own range), a snapshot taken
/// mid-session, a joiner that starts from it, more edits, and the headless apply of snapshot + tail: every one of them holds
/// the same document, the revision ids included. Through a .docx the ids would be renumbered.
#[test]
fn a_mid_session_snapshot_keeps_revision_ids_for_joiners_and_the_final_file() {
    let base = common::text_doc();
    let mut sess: Vec<Session> = (0..2).map(|c| common::editor_session(&base, c)).collect();
    let (mut seq, mut told) = (Sequencer::default(), String::new());
    sess[1].author = "User2".into();
    sess[1].run("review.trackChanges", &json!({"value": true})).expect("track");
    typ(&mut sess[1], &[2], 4, "TRK");
    typ(&mut sess[0], &[0], 0, "aa");
    round(&mut seq, &mut sess, &mut told);
    let rid = sess[1].doc.revisions.ids().map(|(k, _)| k).max().expect("a revision");
    assert!(rid >= 2 << wordcraft_doc::ids::SPACE_BITS, "member 2's range: {rid}");
    // the keeper's snapshot at the head
    let at = seq.head();
    let snap = docs_coedit::snapshot(&room::room(&mut sess[0]).expect("room").client.confirmed);
    // a .docx of the same state loses the ids (why the snapshot is not a .docx)
    let docx = wordcraft_engine::io::save_bytes("x.docx", &sess[0].doc).expect("docx");
    let reread = docs_coedit::base_from_bytes("x.docx", &docx).expect("read");
    assert!(reread.revisions.get(rid as usize).is_none(), "the .docx reader renumbers revisions");
    // a joiner from the snapshot, then more edits by everyone
    let joined = docs_coedit::from_snapshot(&snap).expect("snapshot");
    let mut j = Session::new(joined.clone());
    j.author = "User3".into();
    let r = room::Room::new(&j.doc, at, 3);
    room::install(&mut j, r);
    sess.push(j);
    typ(&mut sess[2], &[2], 0, "JOIN");
    typ(&mut sess[1], &[2], 9, "MORE");
    round(&mut seq, &mut sess, &mut told);
    let lines: String = seq.tail(at).map(|(_, e)| String::from_utf8_lossy(&e.payload).into_owned() + "\n").collect();
    let mut fin = docs_coedit::from_snapshot(&snap).expect("snapshot");
    docs_coedit::cli::apply_lines(&mut fin, &lines).expect("apply");
    for s in &sess {
        assert!(docs_coedit::capture::doc_eq(&s.doc, &fin), "{}", common::first_diff(&fin, &s.doc));
    }
    let p = fin.body[2].as_para().expect("para");
    let i = p.text.find("TRK").expect("tracked text");
    let author = p.props_of_char(i).ins.and_then(|r| fin.revisions.get(r as usize)).map(|r| r.author.clone());
    assert_eq!(author.as_deref(), Some("User2"));
}

/// Second review N8: a snapshot naming one revision id twice is refused (one record would silently replace the other).
#[test]
fn a_snapshot_with_a_revision_id_twice_is_refused() {
    let d = common::tracked_doc();
    assert!(d.revisions.len() >= 2, "the fixture has revisions");
    let snap = docs_coedit::snapshot(&d);
    assert!(docs_coedit::from_snapshot(&snap).is_ok());
    let mut v: serde_json::Value = serde_json::from_slice(&snap).expect("json");
    let first = v["revIds"][0].clone();
    v["revIds"][1] = first;
    assert!(docs_coedit::from_snapshot(&serde_json::to_vec(&v).expect("json")).is_err());
}

/// Second review N3: a client made fresh for a reload of the same session continues after the server's last group of it.
#[test]
fn a_fresh_client_of_the_same_session_continues_after_its_last_group() {
    let mut c = Client::new(Document::new(), 3, 1);
    c.welcomed(7);
    c.local(vec![Step::Notice { text: "x".into() }], true);
    let out = c.outgoing();
    assert_eq!((out[0].cseq, out[0].prev), (8, 7));
}

/// WP8: the server stamps a comment's author and date; the sender takes the logged form and holds the same model as everyone.
#[test]
fn a_stamped_ack_replaces_the_senders_own_values() {
    use wordcraft_doc::Comment;
    let mut local = Document::new();
    let mut c = Client::new(local.clone(), 0, 2);
    let mk = |date: &str| Comment { author: "Ana".into(), date: date.into(), ..Default::default() };
    let mine = Step::CommentSet { id: 2 << 21, c: Some(mk("browser clock")) };
    // the editor already holds its own step
    apply_group(&mut local, std::slice::from_ref(&mine));
    c.local(vec![mine], true);
    let g = c.outgoing().remove(0);
    // the server stamped the date
    let logged = encode(&[Step::CommentSet { id: 2 << 21, c: Some(mk("server clock")) }]);
    assert_ne!(logged, g.payload);
    let ev = c.on_entries(&[Entry { seq: 1, mine: Some(g.cseq), payload: logged.clone() }], &mut local);
    assert!(ev.is_empty(), "{ev:?}");
    assert_eq!(local.comments.get(&(2 << 21)).map(|c| c.date.as_str()), Some("server clock"));
    assert_eq!(c.pending_groups(), 0);
    // an ack without a payload (nothing was stamped) leaves the editor's model as it is
    let mine = Step::CommentSet { id: (2 << 21) + 1, c: Some(mk("same")) };
    apply_group(&mut local, std::slice::from_ref(&mine));
    c.local(vec![mine], true);
    let g = c.outgoing().remove(0);
    let before = local.clone();
    c.on_entries(&[Entry { seq: 2, mine: Some(g.cseq), payload: Vec::new() }], &mut local);
    assert_eq!(local, before);
}
