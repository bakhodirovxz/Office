//! Capture/apply property test over every mutating command id in the registry (PLAN WP2 done-check): each id runs at random
//! selections on five synthetic documents; whenever it changed the model, the capture applied to the before-model must give
//! the after-model exactly (fine steps, or the coarse block fallback), never a miss. Prints the coverage table.
//!   COEDIT_S0_PASSES (default 5)
mod common;

use std::collections::BTreeMap;

use docs_coedit::capture::capture_checked;
use wordcraft_doc::{Pos, StoryRef};
use wordcraft_engine::{Selection, Session};

/// The families of the spike's S0 table (the Phase 7 allowlist prefixes), for the comparison with it.
const SPIKE_FAMILIES: &[&str] = &["text.", "format.", "font.", "para.", "list.", "table.", "insert.", "review."];
/// The spike's S0 table: 159 ids of those families changed the model, 0 misses (spike-report section 4).
const SPIKE_CHANGED: usize = 159;

/// Ids that touch files, the network or other processes, or wait on a person: not run here.
fn skipped(id: &str) -> bool {
    id.starts_with("file.")
        || id.starts_with("tools.recordMacro")
        || id.starts_with("tools.runMacro")
        || id.starts_with("mailings.")
        || id.contains("print")
        || id.contains("export")
        || id.to_ascii_lowercase().contains("zotero")
        || id.to_ascii_lowercase().contains("readaloud")
        || matches!(id, "references.researcher" | "tools.templates" | "tools.attachTemplate" | "tools.macros")
        || matches!(id, "edit.undo" | "edit.redo" | "edit.undoTo" | "edit.repeat")
}

/// Parameters from a command's `params` description: every required `"name": type` gets a plain value.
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
                _ => "ab",
            })
        } else if ty.starts_with("number") || ty.starts_with("int") {
            serde_json::json!(if name == "size" { 14 } else { 2 })
        } else if ty.starts_with("bool") {
            serde_json::json!(true)
        } else if let Some(q) = ty.strip_prefix('"') {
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

#[test]
fn every_mutating_command_round_trips_through_capture() {
    let passes: usize = std::env::var("COEDIT_S0_PASSES").ok().and_then(|v| v.parse().ok()).unwrap_or(5);
    let reg = wordcraft_engine::cmd::registry();
    let ids: Vec<(&'static str, &'static str)> = reg.all().iter().filter(|s| s.mutates && !skipped(s.id)).map(|s| (s.id, s.params)).collect();
    let skipped_n = reg.all().iter().filter(|s| s.mutates && skipped(s.id)).count();
    let mut class: BTreeMap<&str, Class> = ids.iter().map(|(i, _)| (*i, Class::NoChange)).collect();
    let (mut trials, mut changed, mut fine, mut coarse) = (0u64, 0u64, 0u64, 0u64);
    let mut misses: Vec<String> = Vec::new();
    let mut by_kind: BTreeMap<&'static str, u64> = BTreeMap::new();
    let mut rng = common::Rng::new(9);
    for (fname, base) in common::small() {
        let mut s = Session::new(base.clone());
        for pass in 0..passes {
            for (id, desc) in &ids {
                if s.doc.body.len() < 3 || s.doc.plain_text(StoryRef::Body).len() < 40 {
                    s = Session::new(base.clone());
                }
                let ps = s.doc.para_paths(StoryRef::Body);
                let cells: Vec<_> = ps.iter().filter(|p| p.0.len() >= 4).cloned().collect();
                // object commands get an object selected, when the document has one
                let objs = common::objects(&s.doc);
                let object_cmd = ["arrange.", "picture.", "shape.", "chart.", "smartArt.", "canvas.", "draw.", "object.", "wordArt."]
                    .iter()
                    .any(|f| id.starts_with(f));
                if object_cmd && !objs.is_empty() && rng.chance(0.8) {
                    let (p, o) = objs[rng.below(objs.len())].clone();
                    s.sel = Selection { anchor: Pos::new(StoryRef::Body, p.clone(), o), focus: Pos::new(StoryRef::Body, p, o + 3) };
                    let before = s.doc.clone();
                    trials += 1;
                    if s.run(id, &params(desc)).is_ok() {
                        s.ui_requests.clear();
                        let (cap, exact) = capture_checked(&before, &s.doc);
                        if !cap.steps.is_empty() {
                            changed += 1;
                            let c = if !exact {
                                misses.push(format!("{fname} pass {pass} {id} (object)"));
                                Class::Miss
                            } else if cap.coarse > 0 {
                                coarse += 1;
                                Class::Coarse
                            } else {
                                fine += 1;
                                Class::Fine
                            };
                            if let Some(e) = class.get_mut(id)
                                && c > *e
                            {
                                *e = c;
                            }
                            assert_eq!(docs_coedit::decode(&docs_coedit::encode(&cap.steps)).expect("decode"), cap.steps, "{id}: codec");
                        }
                    }
                    continue;
                }
                let p = if id.starts_with("table.") && !cells.is_empty() && !id.starts_with("table.insert") {
                    cells[rng.below(cells.len())].clone()
                } else {
                    ps[rng.below(ps.len())].clone()
                };
                let para = s.doc.para(StoryRef::Body, &p).cloned().unwrap_or_default();
                let a = para.clamp(rng.below(para.len() + 1));
                let b = if rng.chance(0.6) { para.clamp((a + 1 + rng.below(15)).min(para.len())) } else { a };
                s.sel = Selection { anchor: Pos::new(StoryRef::Body, p.clone(), a), focus: Pos::new(StoryRef::Body, p, b) };
                let before = s.doc.clone();
                trials += 1;
                let mut prm = params(desc);
                if let (Some(m), Some(cid)) = (prm.as_object_mut(), s.doc.comments.keys().next())
                    && desc.contains("\"id\"")
                {
                    m.insert("id".into(), serde_json::json!(cid));
                }
                if s.run(id, &prm).is_err() {
                    continue;
                }
                s.ui_requests.clear();
                let (cap, exact) = capture_checked(&before, &s.doc);
                if cap.steps.is_empty() {
                    continue;
                }
                changed += 1;
                for st in &cap.steps {
                    *by_kind.entry(st.kind()).or_default() += 1;
                }
                let c = if !exact {
                    misses.push(format!("{fname} pass {pass} {id}"));
                    Class::Miss
                } else if cap.coarse > 0 {
                    coarse += 1;
                    Class::Coarse
                } else {
                    fine += 1;
                    Class::Fine
                };
                if let Some(e) = class.get_mut(id)
                    && c > *e
                {
                    *e = c;
                }
                // the payload round-trips through the codec exactly
                let back = docs_coedit::decode(&docs_coedit::encode(&cap.steps)).expect("decode");
                assert_eq!(back, cap.steps, "{id}: codec round trip");
            }
        }
    }
    println!(
        "S0: {} mutating ids run ({skipped_n} skipped: files, printing, macros, mail merge, undo), {trials} runs, {changed} changed the model: {fine} fine, {coarse} with a coarse block, {} misses",
        ids.len(),
        misses.len()
    );
    println!("steps by kind: {by_kind:?}");
    println!("| family | ids | changed the model | all exact, fine | exact, a block replaced in the worst run | not exact |");
    println!("|---|---|---|---|---|---|");
    let mut fams: Vec<String> = ids.iter().map(|(i, _)| format!("{}.", i.split('.').next().unwrap_or(""))).collect();
    fams.sort();
    fams.dedup();
    let (mut t, mut spike_changed) = ([0usize; 5], 0usize);
    for f in &fams {
        let v: Vec<Class> = class.iter().filter(|(k, _)| k.starts_with(f.as_str())).map(|(_, c)| *c).collect();
        let row = [
            v.len(),
            v.iter().filter(|c| **c != Class::NoChange).count(),
            v.iter().filter(|c| **c == Class::Fine).count(),
            v.iter().filter(|c| **c == Class::Coarse).count(),
            v.iter().filter(|c| **c == Class::Miss).count(),
        ];
        if SPIKE_FAMILIES.contains(&f.as_str()) {
            spike_changed += row[1];
        }
        println!("| `{f}` | {} | {} | {} | {} | {} |", row[0], row[1], row[2], row[3], row[4]);
        for k in 0..5 {
            t[k] += row[k];
        }
    }
    println!("| **all** | {} | {} | {} | {} | {} |", t[0], t[1], t[2], t[3], t[4]);
    let list = |want: Class| class.iter().filter(|(_, c)| **c == want).map(|(k, _)| *k).collect::<Vec<_>>().join(" ");
    println!("coarse: {}", list(Class::Coarse));
    println!("never changed the model here: {}", list(Class::NoChange));
    println!("spike families: {spike_changed} ids changed the model (spike S0: {SPIKE_CHANGED})");
    assert!(misses.is_empty(), "capture misses: {misses:?}");
    assert!(spike_changed >= SPIKE_CHANGED, "coverage below the spike's S0 table: {spike_changed} < {SPIKE_CHANGED}");
}
