//! Deterministic apply: through the `Document` and `Paragraph` primitives (F5), never a command, never the layout (PLAN 5.4).
//! A step that does not fit the document (bad path or offset) is an error and changes nothing.
use std::sync::Arc;

use serde_json::Value;
use wordcraft_doc::para::OBJ;
use wordcraft_doc::{Block, Blocks, Cell, CharProps, Document, InlineObject, Paragraph, Path, Run, StoryRef, Table};

use crate::delta;
use crate::step::Step;

pub type R<T> = Result<T, String>;

/// The document-level fields a `DocSet` may carry, by serde name. `styles`, `numbering` and `revisions` normally travel as
/// keyed steps (`styleSet`, `absSet`/`numSet`, `revSet`); their whole value is the fallback.
pub const DOC_KEYS: &[&str] = &[
    "lastSection",
    "styles",
    "numbering",
    "revisions",
    "settings",
    "core",
    "sources",
    "customProps",
    "footnoteSeparators",
    "endnoteSeparators",
    "glossary",
];

/// A document-level field as JSON text.
pub fn doc_field(d: &Document, key: &str) -> String {
    let v = match key {
        "lastSection" => serde_json::to_string(&d.last_section),
        "styles" => serde_json::to_string(&d.styles),
        "numbering" => serde_json::to_string(&d.numbering),
        // with their stable ids: [[id, record], ...] (the model's own form is the list alone)
        "revisions" => serde_json::to_string(&d.revisions.ids().collect::<Vec<_>>()),
        "settings" => serde_json::to_string(&d.settings),
        "core" => serde_json::to_string(&d.core),
        "sources" => serde_json::to_string(&d.sources),
        "customProps" => serde_json::to_string(&d.custom_props),
        "footnoteSeparators" => serde_json::to_string(&d.footnote_separators),
        "endnoteSeparators" => serde_json::to_string(&d.endnote_separators),
        "glossary" => serde_json::to_string(&d.glossary),
        _ => Ok("null".to_string()),
    };
    v.unwrap_or_else(|_| "null".to_string())
}

/// Which plain document-level fields differ (cheap `PartialEq` checks; the keyed ones are diffed apart).
pub fn doc_fields_changed(a: &Document, b: &Document) -> Vec<&'static str> {
    let eq = [
        ("lastSection", a.last_section == b.last_section),
        ("settings", a.settings == b.settings),
        ("core", a.core == b.core),
        ("sources", a.sources == b.sources),
        ("customProps", a.custom_props == b.custom_props),
        ("footnoteSeparators", a.footnote_separators == b.footnote_separators),
        ("endnoteSeparators", a.endnote_separators == b.endnote_separators),
        ("glossary", a.glossary == b.glossary),
    ];
    eq.iter().filter(|(_, e)| !e).map(|(k, _)| *k).collect()
}

fn set_doc_field(d: &mut Document, key: &str, v: &str) -> R<()> {
    fn de<T: serde::de::DeserializeOwned>(v: &str) -> R<T> {
        serde_json::from_slice(v.as_bytes()).map_err(|e| e.to_string())
    }
    match key {
        "lastSection" => d.last_section = de(v)?,
        "styles" => d.styles = de(v)?,
        "numbering" => d.numbering = de(v)?,
        "revisions" => {
            let v: Vec<(u32, wordcraft_doc::Revision)> = de(v)?;
            d.revisions.clear();
            for (id, r) in v {
                d.revisions.insert(id, r);
            }
        }
        "settings" => d.settings = de(v)?,
        "core" => d.core = de(v)?,
        "sources" => d.sources = de(v)?,
        "customProps" => d.custom_props = de(v)?,
        "footnoteSeparators" => d.footnote_separators = de(v)?,
        "endnoteSeparators" => d.endnote_separators = de(v)?,
        "glossary" => d.glossary = de(v)?,
        _ => return Err(format!("unknown doc key {key}")),
    }
    Ok(())
}

/// Set, replace or remove one entry of a list keyed by id: an existing entry is replaced in place (or removed), a new one is
/// inserted at `at` (clamped).
pub fn keyed_set<T, K: PartialEq>(v: &mut Vec<T>, key: impl Fn(&T) -> K, id: &K, at: usize, val: Option<T>) {
    match (v.iter().position(|x| key(x) == *id), val) {
        (Some(i), Some(x)) => v[i] = x,
        (Some(i), None) => {
            v.remove(i);
        }
        (None, Some(x)) => v.insert(at.min(v.len()), x),
        (None, None) => {}
    }
}

// ---------- paragraph-level primitives (shared with the capture scratch) ----------

pub fn para_ins(p: &mut Paragraph, off: usize, text: &str, runs: &[Run], objs: &[InlineObject]) -> R<()> {
    if off > p.text.len() || !p.text.is_char_boundary(off) {
        return Err(format!("ins: bad offset {off}"));
    }
    // every run boundary checked before anything changes (a failed step changes nothing); lengths are untrusted
    let mut end = 0usize;
    for r in runs {
        end = end.checked_add(r.len).ok_or("ins: run lengths overflow")?;
        if !text.is_char_boundary(end.min(text.len())) || end > text.len() {
            return Err("ins: run not on a char boundary".into());
        }
    }
    if end != text.len() {
        return Err("ins: runs do not cover the text".into());
    }
    if text.matches(OBJ).count() != objs.len() {
        return Err("ins: object count".into());
    }
    if text.is_empty() {
        return Ok(());
    }
    // one splice and one normalisation (linear in the runs; inserting run by run was quadratic)
    let k = p.text[..off].matches(OBJ).count();
    p.text.insert_str(off, text);
    let mut out: Vec<Run> = Vec::with_capacity(p.runs.len() + runs.len() + 1);
    let (mut start, mut done) = (0usize, false);
    for r in p.runs.drain(..) {
        let end = start + r.len;
        if !done && off <= start {
            out.extend(runs.iter().cloned());
            done = true;
        }
        if !done && off < end {
            out.push(Run { len: off - start, props: r.props.clone() });
            out.extend(runs.iter().cloned());
            out.push(Run { len: end - off, props: r.props });
            done = true;
        } else {
            out.push(r);
        }
        start = end;
    }
    if !done {
        out.extend(runs.iter().cloned());
    }
    p.runs = out;
    let k = k.min(p.objects.len());
    p.objects.splice(k..k, objs.iter().cloned());
    p.normalize();
    p.touch();
    Ok(())
}

/// A paragraph a step carries whole is well formed: its runs cover its text exactly on character boundaries and its objects
/// match its U+FFFC (the model's readers guarantee this for files; a payload must too, or text would be lost on save).
pub fn para_valid(p: &Paragraph) -> bool {
    let mut end = 0usize;
    for r in &p.runs {
        match end.checked_add(r.len) {
            Some(e) if e <= p.text.len() && p.text.is_char_boundary(e) => end = e,
            _ => return false,
        }
    }
    end == p.text.len() && p.text.matches(OBJ).count() == p.objects.len()
}

pub fn block_valid(b: &Block) -> bool {
    match b {
        Block::Para(p) => para_valid(p),
        Block::Table(t) => t.rows.iter().all(row_valid),
    }
}

fn row_valid(r: &wordcraft_doc::Row) -> bool {
    r.cells.iter().all(cell_valid)
}

fn cell_valid(c: &Cell) -> bool {
    c.blocks.iter().all(|b| block_valid(b))
}

/// Every story of a document is well formed ([`para_valid`]).
pub fn doc_valid(d: &Document) -> bool {
    d.body.iter().chain(d.parts.values().flat_map(|p| p.blocks.iter())).all(|b| block_valid(b))
}

fn need(ok: bool, what: &str) -> R<()> {
    if ok { Ok(()) } else { Err(format!("{what}: malformed content")) }
}

fn range_ok(p: &Paragraph, a: usize, b: usize) -> R<()> {
    if a > b || b > p.text.len() || !p.text.is_char_boundary(a) || !p.text.is_char_boundary(b) {
        return Err(format!("bad range {a}..{b} of {}", p.text.len()));
    }
    Ok(())
}

pub fn para_del(p: &mut Paragraph, a: usize, b: usize) -> R<()> {
    range_ok(p, a, b)?;
    p.delete(a, b).map_err(|e| e.to_string())
}

pub fn para_fmt(p: &mut Paragraph, a: usize, b: usize, set: &serde_json::Map<String, Value>, clear: &[String]) -> R<()> {
    range_ok(p, a, b)?;
    p.format(a, b, &|c: &mut CharProps| delta::apply(c, set, clear)).map_err(|e| e.to_string())
}

pub fn para_props(p: &mut Paragraph, a: usize, b: usize, props: &CharProps) -> R<()> {
    range_ok(p, a, b)?;
    p.format(a, b, &|c: &mut CharProps| *c = props.clone()).map_err(|e| e.to_string())
}

pub fn para_obj(p: &mut Paragraph, off: usize, obj: &InlineObject) -> R<()> {
    let o = p.object_at_mut(off).ok_or_else(|| format!("objSet: no object at {off}"))?;
    *o = obj.clone();
    p.touch();
    Ok(())
}

/// Split the paragraph at `i` of `bl` (container-level, as `Document::split_paragraph`).
pub fn blocks_split(bl: &mut Blocks, i: usize, off: usize) -> R<()> {
    let b = bl.get_mut(i).ok_or("split: bad index")?;
    let Block::Para(p) = Arc::make_mut(b) else {
        return Err("split: not a paragraph".into());
    };
    if off > p.text.len() || !p.text.is_char_boundary(off) {
        return Err("split: bad offset".into());
    }
    let tail = p.split_off(off).map_err(|e| e.to_string())?;
    bl.insert(i + 1, Arc::new(Block::Para(tail)));
    Ok(())
}

pub fn blocks_join(bl: &mut Blocks, i: usize) -> R<()> {
    let two = matches!(bl.get(i).map(|b| &**b), Some(Block::Para(_))) && matches!(bl.get(i + 1).map(|b| &**b), Some(Block::Para(_)));
    if !two {
        return Err("join: not two paragraphs".into());
    }
    let next = bl.remove(i + 1);
    let Block::Para(next) = Arc::unwrap_or_clone(next) else {
        return Err("join: not a paragraph".into());
    };
    let Some(Block::Para(p)) = bl.get_mut(i).map(Arc::make_mut) else {
        return Err("join: not a paragraph".into());
    };
    p.append(next);
    Ok(())
}

// ---------- document-level apply ----------

fn container<'a>(d: &'a mut Document, s: StoryRef, p: &[u32]) -> R<&'a mut Blocks> {
    if p.is_empty() {
        return Err("empty path".into());
    }
    d.container_mut(s, &Path(p.to_vec())).map_err(|e| e.to_string())
}

fn para<'a>(d: &'a mut Document, s: StoryRef, p: &[u32]) -> R<&'a mut Paragraph> {
    d.para_mut(s, &Path(p.to_vec())).map_err(|e| e.to_string())
}

fn table<'a>(d: &'a mut Document, s: StoryRef, p: &[u32]) -> R<&'a mut Table> {
    d.table_mut(s, &Path(p.to_vec())).map_err(|e| e.to_string())
}

fn last(p: &[u32]) -> usize {
    p.last().copied().unwrap_or(0) as usize
}

pub fn apply(d: &mut Document, st: &Step) -> R<()> {
    use Step::*;
    match st {
        TextIns { s, p, off, text, runs, objs } => para_ins(para(d, *s, p)?, *off, text, runs, objs),
        TextDel { s, p, from, to } => para_del(para(d, *s, p)?, *from, *to),
        TextFmt { s, p, from, to, set, clear } => para_fmt(para(d, *s, p)?, *from, *to, set, clear),
        TextProps { s, p, from, to, props } => para_props(para(d, *s, p)?, *from, *to, props),
        ObjSet { s, p, off, obj } => para_obj(para(d, *s, p)?, *off, obj),
        Split { s, p, off } => blocks_split(container(d, *s, p)?, last(p), *off),
        Join { s, p, .. } => blocks_join(container(d, *s, p)?, last(p)),
        ParaFmt { s, p, set, clear } => {
            let x = para(d, *s, p)?;
            delta::apply(&mut x.props, set, clear);
            x.touch();
            Ok(())
        }
        ParaMark { s, p, mark } => {
            para(d, *s, p)?.mark = mark.clone();
            Ok(())
        }
        ParaSect { s, p, sect } => {
            para(d, *s, p)?.section = sect.clone();
            Ok(())
        }
        BlockIns { s, p, block } => {
            need(block_valid(block), "blockIns")?;
            let bl = container(d, *s, p)?;
            let i = last(p);
            if i > bl.len() {
                return Err("blockIns: bad index".into());
            }
            bl.insert(i, block.clone());
            Ok(())
        }
        BlockDel { s, p } => {
            let bl = container(d, *s, p)?;
            let i = last(p);
            if i >= bl.len() {
                return Err("blockDel: bad index".into());
            }
            bl.remove(i);
            Ok(())
        }
        BlockSet { s, p, block } => {
            need(block_valid(block), "blockSet")?;
            let bl = container(d, *s, p)?;
            let slot = bl.get_mut(last(p)).ok_or("blockSet: bad index")?;
            *slot = block.clone();
            Ok(())
        }
        TableMeta { s, p, props, grid, controls } => {
            let t = table(d, *s, p)?;
            t.props = props.clone();
            t.grid = grid.clone();
            t.controls = controls.clone();
            Ok(())
        }
        RowIns { s, p, row, data } => {
            need(row_valid(data), "rowIns")?;
            let t = table(d, *s, p)?;
            if *row > t.rows.len() {
                return Err("rowIns: bad index".into());
            }
            t.rows.insert(*row, data.clone());
            Ok(())
        }
        RowDel { s, p, row } => {
            let t = table(d, *s, p)?;
            if *row >= t.rows.len() {
                return Err("rowDel: bad index".into());
            }
            t.rows.remove(*row);
            Ok(())
        }
        RowMeta { s, p, row, props, controls } => {
            let r = table(d, *s, p)?.rows.get_mut(*row).ok_or("rowMeta: bad row")?;
            r.props = props.clone();
            r.controls = controls.clone();
            Ok(())
        }
        ColIns { s, p, col, cells } => {
            need(cells.iter().all(cell_valid), "colIns")?;
            let t = table(d, *s, p)?;
            for (i, r) in t.rows.iter_mut().enumerate() {
                let c = cells.get(i).cloned().unwrap_or_else(Cell::empty);
                let at = (*col).min(r.cells.len());
                r.cells.insert(at, c);
            }
            Ok(())
        }
        ColDel { s, p, col } => {
            let t = table(d, *s, p)?;
            for r in t.rows.iter_mut() {
                if *col < r.cells.len() {
                    r.cells.remove(*col);
                }
            }
            Ok(())
        }
        CellMeta { s, p, row, col, props, controls } => {
            let c = table(d, *s, p)?.rows.get_mut(*row).and_then(|r| r.cells.get_mut(*col)).ok_or("cellMeta: bad cell")?;
            c.props = props.clone();
            c.controls = controls.clone();
            Ok(())
        }
        PartSet { id, part } => {
            need(part.as_ref().is_none_or(|x| x.blocks.iter().all(|b| block_valid(b))), "partSet")?;
            match part {
                Some(x) => d.parts.insert(*id, (**x).clone()),
                None => d.parts.remove(id),
            };
            Ok(())
        }
        CommentSet { id, c } => {
            match c {
                Some(x) => d.comments.insert(*id, x.clone()),
                None => d.comments.remove(id),
            };
            Ok(())
        }
        RevSet { id, rev } => {
            match rev {
                Some(x) => d.revisions.insert(*id, x.clone()),
                None => d.revisions.remove(*id),
            };
            Ok(())
        }
        AbsSet { id, at, def } => {
            need(def.as_ref().is_none_or(|x| x.id == *id), "absSet")?;
            keyed_set(&mut d.numbering.abstracts, |a| a.id, id, *at, def.clone());
            Ok(())
        }
        NumSet { id, at, num } => {
            need(num.as_ref().is_none_or(|x| x.id == *id), "numSet")?;
            keyed_set(&mut d.numbering.nums, |n| n.id, id, *at, num.clone());
            Ok(())
        }
        StyleSet { id, at, style } => {
            need(style.as_ref().is_none_or(|x| x.id == *id), "styleSet")?;
            keyed_set(&mut d.styles.styles, |s| s.id.clone(), id, *at, style.as_ref().map(|s| (**s).clone()));
            Ok(())
        }
        DocSet { key, value } => set_doc_field(d, key, value),
        Notice { .. } => Ok(()),
        MediaSet { pass, key, b64 } => {
            let m = if *pass { &mut d.passthrough } else { &mut d.media };
            match b64 {
                Some(b) => m.insert(key.clone(), b.clone()),
                None => m.remove(key),
            };
            Ok(())
        }
    }
}

/// Apply a list in order; stops at the first error (the steps before it stay applied).
pub fn apply_all(d: &mut Document, steps: &[Step]) -> R<()> {
    for s in steps {
        apply(d, s)?;
    }
    Ok(())
}

/// Apply one group as every replica does: each step (one that does not fit is skipped, identically everywhere; a join's
/// `at` is set to the real length for mapping), then the engine invariant. Returns the steps as applied and the failures.
pub fn apply_group(d: &mut Document, steps: &[Step]) -> (Vec<Step>, usize) {
    let mut out = Vec::with_capacity(steps.len());
    let mut failed = 0;
    for st in steps {
        let mut st = st.clone();
        fix_join(d, &mut st);
        match apply(d, &st) {
            Ok(()) => out.push(st),
            Err(_) => failed += 1,
        }
    }
    settle(d);
    (out, failed)
}

/// A join's `at` is only used for mapping: set it from the document it is applied to.
pub fn fix_join(d: &Document, st: &mut Step) {
    if let Step::Join { s, p, at } = st
        && let Some(x) = d.para(*s, &Path(p.clone()))
    {
        *at = x.text.len();
    }
}

/// Every story and cell keeps a paragraph (the engine's own invariant, `Document::ensure_nonempty`): run after each applied
/// group on every replica, deterministic.
pub fn settle(d: &mut Document) {
    d.ensure_nonempty();
}
