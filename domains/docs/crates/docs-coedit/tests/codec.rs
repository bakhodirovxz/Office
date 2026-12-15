//! The payload codec, the snapshot (lossless model JSON) and the headless apply (`steps.md` sections 1, 4, 5).
mod common;

use docs_coedit::Step;
use serde_json::json;
use wordcraft_doc::{Pos, StoryRef};
use wordcraft_engine::{Selection, Session};

#[test]
fn a_snapshot_round_trips_every_fixture_exactly() {
    for (name, d) in common::small() {
        let back = docs_coedit::from_snapshot(&docs_coedit::snapshot(&d)).expect(name);
        assert!(docs_coedit::capture::doc_eq(&back, &d), "{name}: {}", common::first_diff(&d, &back));
    }
}

#[test]
fn a_payload_round_trips_and_unknown_versions_are_refused() {
    let steps = vec![
        Step::TextIns {
            s: StoryRef::Body,
            p: vec![1],
            off: 3,
            text: "o'zbek".into(),
            runs: vec![wordcraft_doc::Run { len: 7, props: Default::default() }],
            objs: vec![],
        },
        Step::MediaSet { pass: false, key: "media/image1.png".into(), b64: Some(std::sync::Arc::new(vec![0, 1, 2, 250, 251])) },
        Step::Notice { text: "matn".into() },
    ];
    let bytes = docs_coedit::encode(&steps);
    assert!(!bytes.contains(&b'\n'), "one line");
    assert!(std::str::from_utf8(&bytes).expect("utf-8").starts_with(r#"{"v":1,"steps":[{"textIns":{"s":"body","p":[1],"off":3"#));
    assert_eq!(docs_coedit::decode(&bytes).expect("decode"), steps);
    assert!(docs_coedit::decode(br#"{"v":2,"steps":[{"notice":{"text":"x"}}]}"#).is_err());
    assert!(docs_coedit::decode(br#"{"v":1,"steps":[]}"#).is_err());
    assert!(docs_coedit::decode(b"not json").is_err());
}

/// The headless apply gives what an editor holds: a session's captured groups replayed on the base.
#[test]
fn the_headless_apply_reproduces_the_editor() {
    let base = common::text_doc();
    let mut s = common::editor_session(&base, 0);
    s.sel = Selection::caret(Pos::body(2, 4));
    s.run("text.insert", &json!({"text": "salom "})).expect("type");
    s.sel = Selection { anchor: Pos::body(1, 0), focus: Pos::body(1, 8) };
    s.run("format.bold", &json!({})).expect("bold");
    s.run("text.newParagraph", &json!({})).expect("enter");
    s.run("review.newComment", &json!({"text": "izoh"})).expect("comment");
    let lines: Vec<String> = docs_coedit::room::outgoing(&mut s).into_iter().map(|g| String::from_utf8(g.payload).expect("utf-8")).collect();
    assert!(lines.len() >= 4);
    let mut d = base.clone();
    let sum = docs_coedit::cli::apply_lines(&mut d, &lines.join("\n")).expect("apply");
    assert_eq!((sum.groups, sum.failed), (lines.len(), 0));
    assert!(docs_coedit::capture::doc_eq(&d, &s.doc), "{}", common::first_diff(&s.doc, &d));
    // through files, as the server calls it
    let dir = std::env::temp_dir().join(format!("coedit-apply-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let (b, l, o) = (dir.join("base.json"), dir.join("steps.jsonl"), dir.join("out.json"));
    std::fs::write(&b, docs_coedit::snapshot(&base)).expect("write");
    std::fs::write(&l, lines.join("\n") + "\n").expect("write");
    let arg = |p: &std::path::Path| p.to_string_lossy().into_owned();
    let line = docs_coedit::cli::main(&[arg(&b), arg(&l), "-o".into(), arg(&o)]).expect("cli");
    assert!(line.starts_with(&format!(r#"{{"groups":{}"#, lines.len())), "{line}");
    let out = docs_coedit::from_snapshot(&std::fs::read(&o).expect("read")).expect("snapshot");
    assert!(docs_coedit::capture::doc_eq(&out, &s.doc));
    let docx = dir.join("out.docx");
    docs_coedit::cli::main(&[arg(&b), arg(&l), "-o".into(), arg(&docx)]).expect("cli docx");
    assert!(std::fs::metadata(&docx).expect("docx").len() > 1000);
    // for a run of the real `docs-cli coedit-apply` (patch 0173): the files the server would hand it
    if let Ok(keep) = std::env::var("COEDIT_CLI_DIR") {
        let k = std::path::Path::new(&keep);
        std::fs::create_dir_all(k).expect("dir");
        std::fs::write(k.join("base.docx"), wordcraft_engine::io::save_bytes("base.docx", &base).expect("docx")).expect("write");
        std::fs::write(k.join("steps.jsonl"), lines.join("\n") + "\n").expect("write");
        std::fs::write(k.join("expected.docx"), wordcraft_engine::io::save_bytes("expected.docx", &s.doc).expect("docx")).expect("write");
    }
    let _ = std::fs::remove_dir_all(&dir);
    let _ = Session::new(base);
}

/// None unexpressed: between any two of the fixtures (every field differs: body, tables, parts, comments, revisions, lists,
/// styles, media), the capture turns one into the other exactly; so does its coarse form alone, which has a step for every
/// field of the model (`capture::doc_eq` names them all, so a new upstream field fails to build there).
#[test]
fn any_document_becomes_any_other_exactly() {
    let docs = common::small();
    for (na, a) in &docs {
        for (nb, b) in &docs {
            let (c, exact) = docs_coedit::capture_checked(a, b);
            assert!(exact, "{na} -> {nb}");
            let coarse = docs_coedit::capture::capture_mode(a, b, true);
            let mut d = a.clone();
            docs_coedit::apply_all(&mut d, &coarse.steps).expect("coarse applies");
            assert!(docs_coedit::capture::doc_eq(&d, b), "{na} -> {nb} coarse: {}", common::first_diff(b, &d));
            assert_eq!(docs_coedit::decode(&docs_coedit::encode(&c.steps)).ok(), (!c.steps.is_empty()).then(|| c.steps.clone()));
        }
    }
}

/// A room's revisions keep their stable ids through a snapshot and through a whole-field `docSet` (the model's own JSON saves
/// them as a list).
#[test]
fn snapshots_and_doc_sets_keep_revision_ids() {
    let mut d = common::text_doc();
    let a = wordcraft_doc::ids::with_space(3, || d.revisions.push(wordcraft_doc::Revision::new(wordcraft_doc::RevisionKind::Insert, "Ana", "")));
    let b = wordcraft_doc::ids::with_space(5, || d.revisions.push(wordcraft_doc::Revision::new(wordcraft_doc::RevisionKind::Delete, "Ben", "")));
    let back = docs_coedit::from_snapshot(&docs_coedit::snapshot(&d)).expect("snapshot");
    assert!(docs_coedit::capture::doc_eq(&back, &d));
    assert_eq!(back.revisions.get(b as usize).map(|r| r.author.as_str()), Some("Ben"));
    let mut e = common::text_doc();
    let set = Step::DocSet { key: "revisions".into(), value: docs_coedit::apply::doc_field(&d, "revisions") };
    docs_coedit::apply(&mut e, &set).expect("docSet");
    assert_eq!(e.revisions.get(a as usize).map(|r| r.author.as_str()), Some("Ana"));
    assert_eq!(e.revisions, d.revisions);
}
