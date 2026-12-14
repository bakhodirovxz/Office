//! S0: the capture property test over random command sequences of the editing families, and the per-command coverage table.
use std::collections::BTreeMap;

use p9_core::capture::capture_checked;
use wordcraft_doc::{Pos, StoryRef};
use wordcraft_engine::{Selection, Session};

use crate::fixtures;
use crate::rng::Rng;

/// The families the plan names (PLAN 4.1, the Phase 7 allowlist prefixes).
pub const FAMILIES: &[&str] = &["text.", "format.", "font.", "para.", "list.", "table.", "insert.", "review."];

/// Parameters for a command from its `params` description: every required `"name": type` gets a plain value.
fn params(desc: &str) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    let mut rest = desc;
    while let Some(i) = rest.find('"') {
        let after = &rest[i + 1..];
        let Some(j) = after.find('"') else { break };
        let name = &after[..j];
        let tail = &after[j + 1..];
        rest = tail;
        if tail.starts_with('?') || !tail.trim_start().starts_with(':') {
            continue;
        }
        let ty = tail.trim_start()[1..].trim_start();
        let v = if name == "color" {
            serde_json::json!("FF0000")
        } else if name == "props" {
            serde_json::json!({"bold": true, "size": 13})
        } else if ty.starts_with("string") {
            serde_json::json!(match name {
                "style" => "Heading1",
                "font" | "name" => "Arial",
                "color" => "FF0000",
                _ => "ab",
            })
        } else if ty.starts_with("number") || ty.starts_with('n') || ty.starts_with("int") {
            serde_json::json!(if name == "size" { 14 } else { 2 })
        } else if ty.starts_with("bool") {
            serde_json::json!(true)
        } else if ty.starts_with('"') {
            // an enum of strings: the first
            let q = &ty[1..];
            serde_json::json!(q.split(['"', '|']).next().unwrap_or("").trim())
        } else {
            continue;
        };
        m.insert(name.to_string(), v);
    }
    serde_json::Value::Object(m)
}

#[derive(Default, Clone, Copy, PartialEq, PartialOrd, Debug)]
enum Class {
    #[default]
    NoChange,
    Fine,
    Coarse,
    Miss,
}

pub fn run(passes: usize) {
    let reg = wordcraft_engine::cmd::registry();
    let ids: Vec<(&'static str, &'static str)> =
        reg.all().iter().filter(|s| s.mutates && FAMILIES.iter().any(|f| s.id.starts_with(f))).map(|s| (s.id, s.params)).collect();
    let mut class: BTreeMap<&str, Class> = ids.iter().map(|(i, _)| (*i, Class::NoChange)).collect();
    let (mut trials, mut changed, mut exact_fine, mut exact_coarse, mut misses) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let mut steps_by_kind: BTreeMap<&'static str, u64> = BTreeMap::new();
    let mut rng = Rng::new(9);
    let mut docs = fixtures::small();
    docs.push(("tracked", tracked()));
    for (fname, base) in docs {
        let mut s = Session::new(base.clone());
        for pass in 0..passes {
            for (id, desc) in &ids {
                // a fresh document now and then, so destructive commands do not leave nothing to edit
                if s.doc.body.len() < 3 || s.doc.plain_text(StoryRef::Body).len() < 40 {
                    s = Session::new(base.clone());
                }
                let ps = s.doc.para_paths(StoryRef::Body);
                // table commands get the caret in a cell when there is a table
                let cells: Vec<_> = ps.iter().filter(|p| p.0.len() >= 4).cloned().collect();
                let p = if id.starts_with("table.") && !cells.is_empty() && !id.starts_with("table.insert") { cells[rng.below(cells.len())].clone() } else { ps[rng.below(ps.len())].clone() };
                let len = s.doc.para(StoryRef::Body, &p).map(|x| x.len()).unwrap_or(0);
                let para = s.doc.para(StoryRef::Body, &p).cloned().unwrap_or_default();
                let a = para.clamp(rng.below(len + 1));
                let b = if rng.chance(0.6) { para.clamp((a + 1 + rng.below(15)).min(len)) } else { a };
                s.sel = Selection { anchor: Pos::new(StoryRef::Body, p.clone(), a), focus: Pos::new(StoryRef::Body, p, b) };
                let before = s.doc.clone();
                trials += 1;
                let mut prm = params(desc);
                // commands that name a comment get the first one
                if let (Some(m), Some(cid)) = (prm.as_object_mut(), s.doc.comments.keys().next())
                    && desc.contains("\"id\"")
                {
                    m.insert("id".into(), serde_json::json!(cid));
                    if desc.contains("\"text\"") {
                        m.insert("text".into(), serde_json::json!("edited"));
                    }
                }
                if s.run(id, &prm).is_err() {
                    continue;
                }
                let (cap, exact) = capture_checked(&before, &s.doc);
                if cap.steps.is_empty() {
                    continue;
                }
                changed += 1;
                for st in &cap.steps {
                    *steps_by_kind.entry(st.kind()).or_default() += 1;
                }
                let c = if !exact {
                    misses += 1;
                    eprintln!("MISS {fname} pass {pass} {id}");
                    Class::Miss
                } else if cap.coarse > 0 {
                    exact_coarse += 1;
                    Class::Coarse
                } else {
                    exact_fine += 1;
                    Class::Fine
                };
                let e = class.get_mut(id).unwrap();
                if c > *e {
                    *e = c;
                }
                if !exact {
                    let mut d = before.clone();
                    let _ = p9_core::apply_all(&mut d, &cap.steps);
                    s.doc = d; // keep going from a state every replica would hold
                }
            }
        }
    }
    println!("S0 property test: {trials} command runs, {changed} changed the model; exact {} ({exact_fine} fine, {exact_coarse} with a coarse block); MISSES {misses}", exact_fine + exact_coarse);
    println!("steps by kind: {steps_by_kind:?}");
    println!("\n| family | ids | changed the model | all exact, fine steps | exact with a coarse block (worst run) | not exact |");
    println!("|---|---|---|---|---|---|");
    let (mut t_ids, mut t_ch, mut t_f, mut t_c, mut t_m) = (0, 0, 0, 0, 0);
    for f in FAMILIES {
        let v: Vec<Class> = class.iter().filter(|(k, _)| k.starts_with(f)).map(|(_, c)| *c).collect();
        let n = v.len();
        let ch = v.iter().filter(|c| **c != Class::NoChange).count();
        let fi = v.iter().filter(|c| **c == Class::Fine).count();
        let co = v.iter().filter(|c| **c == Class::Coarse).count();
        let mi = v.iter().filter(|c| **c == Class::Miss).count();
        println!("| `{f}` | {n} | {ch} | {fi} | {co} | {mi} |");
        (t_ids, t_ch, t_f, t_c, t_m) = (t_ids + n, t_ch + ch, t_f + fi, t_c + co, t_m + mi);
    }
    println!("| **all** | {t_ids} | {t_ch} | {t_f} | {t_c} | {t_m} |");
    let list = |want: Class| class.iter().filter(|(_, c)| **c == want).map(|(k, _)| *k).collect::<Vec<_>>().join(" ");
    println!("\ncoarse: {}", list(Class::Coarse));
    println!("\nmisses: {}", list(Class::Miss));
    println!("\nno change seen: {}", list(Class::NoChange));
}

/// A document with tracked insertions and deletions by another author (review.accept/reject have something to do).
fn tracked() -> wordcraft_doc::Document {
    let mut s = Session::new(fixtures::text_doc());
    s.author = "Carol".into();
    let _ = s.run("review.trackChanges", &serde_json::json!({"value": true}));
    for p in [1usize, 3, 5] {
        s.sel = Selection::caret(Pos::body(p, 4));
        let _ = s.run("text.insert", &serde_json::json!({"text": "tracked "}));
        s.sel = Selection { anchor: Pos::body(p, 20), focus: Pos::body(p, 30) };
        let _ = s.run("text.delete", &serde_json::json!({}));
    }
    fixtures::finish(s.doc)
}
