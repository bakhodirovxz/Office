//! Phase 9 WP12 security review: groups a hostile member can get past the server's step check (`policy::admit` at its level)
//! must not crash a replica. Each case is admitted (or refused) exactly as the room would, applied as every replica and the
//! headless `docs-cli coedit-apply` apply it, then written as a .docx (the callback file and every editor's autosave), read back,
//! put through a model snapshot (compaction) and laid out (what every editor does after a remote group). A panic in any of these
//! would end every member's editor, or leave the room unable to make its final file. `docs/phase9/wp12-security.md`.
mod common;

use std::panic::{AssertUnwindSafe, catch_unwind};

use docs_coedit::policy::{Level, Who, admit};
use serde_json::{Value, json};
use wordcraft_doc::{Block, Document};
use wordcraft_engine::layout::{LayoutCache, LayoutOptions, layout};

const SLOT: u32 = 3;
fn id(n: u32) -> u32 {
    (SLOT << 21) | n
}

fn para(text: &str, len: usize) -> Value {
    json!({"kind": "para", "text": text, "runs": [{"len": len}]})
}

fn payload(steps: Vec<Value>) -> Vec<u8> {
    serde_json::to_vec(&json!({"v": 1, "steps": steps})).unwrap()
}

fn table_index(d: &Document) -> u32 {
    d.body.iter().position(|b| matches!(**b, Block::Table(_))).expect("a table") as u32
}

/// What happened to one case: refused by the policy, or the stages that panicked after it was admitted.
/// `Ok((steps that did not fit and were skipped, stages that panicked))`; a case meant to land must report 0 skipped.
fn run_case(base: &Document, level: Level, steps: Vec<Value>) -> Result<(usize, Vec<&'static str>), &'static str> {
    let who = Who { level, slot: SLOT, name: "Ana", now_ms: 1_800_000_000_000 };
    let none = |_: docs_coedit::policy::Kind, _: u32| None;
    let a = admit(&who, &none, &payload(steps.clone()))?;
    let line = String::from_utf8(a.payload.unwrap_or_else(|| payload(steps))).unwrap();
    let mut bad = vec![];
    let mut d = base.clone();
    let Ok(Ok(sum)) = catch_unwind(AssertUnwindSafe(|| docs_coedit::cli::apply_lines(&mut d, &line))) else {
        bad.push("apply");
        return Ok((0, bad));
    };
    match catch_unwind(AssertUnwindSafe(|| wordcraft_engine::io::save_bytes("x.docx", &d))) {
        Err(_) => bad.push("write"),
        Ok(Ok(b)) => {
            if catch_unwind(AssertUnwindSafe(|| wordcraft_engine::io::open_bytes("x.docx", &b))).is_err() {
                bad.push("reopen");
            }
        }
        Ok(Err(_)) => {}
    }
    if catch_unwind(AssertUnwindSafe(|| docs_coedit::from_snapshot(&docs_coedit::snapshot(&d)))).is_err() {
        bad.push("snapshot");
    }
    if catch_unwind(AssertUnwindSafe(|| layout(&d, &mut LayoutCache::default(), &LayoutOptions::default()))).is_err() {
        bad.push("layout");
    }
    Ok((sum.failed, bad))
}

#[test]
fn admitted_hostile_groups_do_not_crash_a_replica() {
    let text = common::text_doc();
    let table = common::table_doc();
    let t = table_index(&table);
    let cpart = id(900);
    let comment = |n: u32, parent: Option<u32>, part: u32| json!({"commentSet": {"id": id(n), "c": {"author": "Ana", "date": "x", "parent": parent, "part": part}}});
    let part = json!({"partSet": {"id": cpart, "part": {"kind": "comment", "blocks": [para("hi", 2)]}}});
    let anchor = |kind: &str, n: u32| json!({"textIns": {"s": "body", "p": [0], "off": 0, "text": "\u{FFFC}", "runs": [{"len": 3}], "objs": [{"type": kind, "id": id(n)}]}});
    let bad_blocks = serde_json::to_string(&json!([para("abc", 10)])).unwrap();
    let cases: Vec<(&str, &Document, Level, Vec<Value>)> = vec![
        // a commenter (the lowest level that sends anything)
        ("comment: reply to itself", &text, Level::Comment, vec![part.clone(), comment(1, Some(id(1)), cpart)]),
        (
            "comment: two replies in a cycle",
            &text,
            Level::Comment,
            vec![part.clone(), comment(1, Some(id(2)), cpart), comment(2, Some(id(1)), cpart)],
        ),
        ("comment: text part that does not exist", &text, Level::Comment, vec![comment(1, None, id(901))]),
        ("comment: a start anchor with no record", &text, Level::Comment, vec![anchor("commentStart", 7)]),
        (
            "comment: an end anchor before its start",
            &text,
            Level::Comment,
            vec![part.clone(), comment(1, None, cpart), anchor("commentStart", 1), anchor("commentEnd", 1)],
        ),
        (
            "comment: a part of kind comment with a table",
            &text,
            Level::Comment,
            vec![json!({"partSet": {"id": cpart, "part": {"kind": "comment", "blocks": [{"kind": "table", "grid": [], "rows": []}]}}})],
        ),
        // a reviewer
        (
            "review: tracked text naming a revision that does not exist",
            &text,
            Level::Review,
            vec![json!({"textIns": {"s": "body", "p": [0], "off": 0, "text": "x", "runs": [{"len": 1, "props": {"ins": id(5)}}]}})],
        ),
        // an editor
        (
            "edit: glossary with malformed paragraphs",
            &text,
            Level::Edit,
            vec![
                json!({"docSet": {"key": "glossary", "value": serde_json::to_string(&json!([{"name": "a", "gallery": "docParts", "category": "General", "blocks": [para("abc", 10)]}])).unwrap()}}),
            ],
        ),
        (
            "edit: footnote separator with malformed paragraphs",
            &text,
            Level::Edit,
            vec![
                json!({"docSet": {"key": "footnoteSeparators", "value": serde_json::to_string(&json!({"separator": serde_json::from_str::<Value>(&bad_blocks).unwrap()})).unwrap()}}),
            ],
        ),
        (
            "edit: every row of a table deleted",
            &table,
            Level::Edit,
            vec![
                json!({"rowDel": {"s": "body", "p": [t], "row": 0}}),
                json!({"rowDel": {"s": "body", "p": [t], "row": 0}}),
                json!({"rowDel": {"s": "body", "p": [t], "row": 0}}),
            ],
        ),
        (
            "edit: every column of a table deleted",
            &table,
            Level::Edit,
            vec![
                json!({"colDel": {"s": "body", "p": [t], "col": 0}}),
                json!({"colDel": {"s": "body", "p": [t], "col": 0}}),
                json!({"colDel": {"s": "body", "p": [t], "col": 0}}),
            ],
        ),
        (
            "edit: an empty table inserted",
            &text,
            Level::Edit,
            vec![json!({"blockIns": {"s": "body", "p": [1], "block": {"kind": "table", "grid": [], "rows": []}}})],
        ),
        (
            "edit: a table with rows of no cells",
            &text,
            Level::Edit,
            vec![json!({"blockIns": {"s": "body", "p": [1], "block": {"kind": "table", "grid": [10.0], "rows": [{"cells": []}, {"cells": []}]}}})],
        ),
        (
            "edit: absurd table grid",
            &table,
            Level::Edit,
            vec![json!({"tableMeta": {"s": "body", "p": [t], "props": {}, "grid": [1e30, -5.0, 0.0], "controls": {}}})],
        ),
        (
            "edit: styles based on each other",
            &text,
            Level::Edit,
            vec![
                json!({"styleSet": {"id": "A", "at": 0, "style": {"id": "A", "name": "A", "basedOn": "B"}}}),
                json!({"styleSet": {"id": "B", "at": 0, "style": {"id": "B", "name": "B", "basedOn": "A"}}}),
                json!({"paraFmt": {"s": "body", "p": [0], "set": {"style": "A"}, "clear": []}}),
            ],
        ),
        (
            "edit: a revision list with one id twice",
            &text,
            Level::Edit,
            vec![json!({"docSet": {"key": "revisions", "value": "[[5,{\"author\":\"a\"}],[5,{\"author\":\"b\"}]]"}})],
        ),
        (
            "edit: a paragraph mark naming a revision that does not exist",
            &text,
            Level::Edit,
            vec![json!({"paraMark": {"s": "body", "p": [0], "mark": {"del": 77}}})],
        ),
        (
            "edit: a text box object naming a part that does not exist",
            &text,
            Level::Edit,
            vec![
                json!({"textIns": {"s": "body", "p": [0], "off": 0, "text": "\u{FFFC}", "runs": [{"len": 3}], "objs": [{"type": "shape", "kind": "rectangle", "w": 100.0, "h": 50.0, "fill": null, "stroke": null, "story": 4242}]}}),
            ],
        ),
    ];
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let mut crashed = vec![];
    for (name, base, level, steps) in cases {
        let r = run_case(base, level, steps);
        println!("{name}: {r:?}");
        match r {
            Ok((_, bad)) if !bad.is_empty() => crashed.push(format!("{name}: {bad:?}")),
            // every case is built to pass the step check and to land: one that is refused or skipped proves nothing
            Err(why) => crashed.push(format!("{name}: refused {why}, the case is wrong")),
            Ok((skipped, _)) if skipped > 0 => crashed.push(format!("{name}: {skipped} steps skipped, the case is wrong")),
            Ok(_) => {}
        }
    }
    std::panic::set_hook(hook);
    assert!(crashed.is_empty(), "admitted groups that crash a replica:\n{}", crashed.join("\n"));
}
