//! Word opens, saves and reopens a document made in a co-editing room (PLAN D8, WP2 done-check): comments, a footnote, a list
//! and tracked changes whose ids come from three members' ranges (2^21 and up). Run by `scripts/coedit/word-roundtrip.ps1`:
//!   COEDIT_WORD_DIR=<dir> cargo test -p docs-coedit --test word -- --ignored make      writes <dir>/room.docx
//!   (Word opens room.docx and saves it as <dir>/word.docx)
//!   COEDIT_WORD_DIR=<dir> cargo test -p docs-coedit --test word -- --ignored check     reads word.docx back
mod common;

use docs_coedit::room;
use serde_json::json;
use wordcraft_doc::{Document, InlineObject, Pos, StoryRef};
use wordcraft_engine::Selection;

fn dir() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var("COEDIT_WORD_DIR").expect("COEDIT_WORD_DIR"))
}

fn comment_texts(d: &Document) -> Vec<String> {
    d.comments
        .values()
        .filter_map(|c| d.parts.get(&c.part))
        .map(|p| p.blocks.iter().map(|b| docs_coedit::step::block_text(b)).collect::<String>())
        .collect()
}

#[test]
#[ignore]
fn make() {
    let base = common::text_doc();
    let mut eds: Vec<_> = (0..3).map(|c| common::editor_session(&base, c)).collect();
    for (c, s) in eds.iter_mut().enumerate() {
        let p = 1 + 2 * c;
        s.sel = Selection { anchor: Pos::body(p, 0), focus: Pos::body(p, 6) };
        s.run("review.newComment", &json!({"text": format!("Izoh {}", c + 1)})).expect("comment");
        s.sel = Selection::caret(Pos::body(p, 8));
        s.run("references.footnote", &json!({})).expect("footnote");
        s.run("text.insert", &json!({"text": format!("Izoh osti {}", c + 1)})).expect("note text");
        s.run("review.trackChanges", &json!({"value": true})).expect("track");
        s.sel = Selection::caret(Pos::body(p, 3));
        s.run("text.insert", &json!({"text": format!("TRK{}", c + 1)})).expect("tracked typing");
        s.run("review.trackChanges", &json!({"value": false})).expect("track off");
        s.sel = Selection::caret(Pos::body(p + 1, 0));
        s.run("para.numbering", &json!({})).expect("list");
    }
    // everything goes through one server, as in a room
    let mut seq = docs_coedit::sequencer::Sequencer::default();
    for (c, s) in eds.iter_mut().enumerate() {
        for g in room::outgoing(s) {
            seq.submit(c as u32, g.cseq, seq.head(), g.prev, g.payload);
        }
    }
    let mut d = base.clone();
    for e in &seq.log {
        docs_coedit::apply_group(&mut d, &docs_coedit::decode(&e.payload).expect("payload"));
    }
    let big = |id: &u32| *id >= 1 << wordcraft_doc::ids::SPACE_BITS;
    assert_eq!(d.comments.keys().filter(|k| big(k)).count(), 3, "three comments with namespaced ids");
    assert!(d.revisions.ids().filter(|(k, _)| big(k)).count() >= 3, "tracked changes with namespaced ids");
    assert!(d.numbering.nums.iter().filter(|n| big(&n.id)).count() >= 3, "lists with namespaced ids");
    std::fs::create_dir_all(dir()).expect("dir");
    let bytes = wordcraft_engine::io::save_bytes("room.docx", &d).expect("save");
    std::fs::write(dir().join("room.docx"), bytes).expect("write");
    println!("comments {:?}", d.comments.keys().collect::<Vec<_>>());
    println!("revisions {:?}", d.revisions.ids().map(|(k, r)| (k, r.author.clone())).collect::<Vec<_>>());
}

#[test]
#[ignore]
fn check() {
    let bytes = std::fs::read(dir().join("word.docx")).expect("word.docx (saved by Word)");
    let d = docs_coedit::base_from_bytes("word.docx", &bytes).expect("read");
    let texts = comment_texts(&d);
    for c in 1..=3 {
        assert!(texts.iter().any(|t| t.contains(&format!("Izoh {c}"))), "comment {c} after Word: {texts:?}");
    }
    let body = d.plain_text(StoryRef::Body);
    for c in 1..=3 {
        assert!(body.contains(&format!("TRK{c}")), "tracked text {c}");
    }
    let authors: Vec<String> = d.revisions.iter().map(|r| r.author.clone()).collect();
    for c in 1..=3 {
        assert!(authors.iter().any(|a| *a == format!("User{c}")), "revision author User{c} after Word: {authors:?}");
    }
    let notes = d
        .para_paths(StoryRef::Body)
        .iter()
        .filter_map(|p| d.para(StoryRef::Body, p))
        .flat_map(|p| p.objects.iter())
        .filter(|o| matches!(o, InlineObject::NoteRef { .. }))
        .count();
    println!("after Word: {} comments, {} revisions, {} notes, {} lists", d.comments.len(), d.revisions.len(), notes, d.numbering.nums.len());
}
