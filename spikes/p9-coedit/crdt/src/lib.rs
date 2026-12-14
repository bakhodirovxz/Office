//! Candidate A (spike, throwaway): the Docs model mirrored into a yrs document (PLAN 1.2, S2), both directions.
//!
//! Layout of the Y document:
//! - `body`: array of block maps. A paragraph map: `k = "p"`, `t` = text (UTF-8 byte offsets, as the engine), `pp` = map of
//!   `ParaProps` fields (JSON strings), `mark`, `sect` (JSON strings). Run formatting = one text attribute per `CharProps`
//!   field (JSON string); an inline object = its U+FFFC character carrying the attribute `obj` (the object as JSON).
//!   A table map: `k = "t"`, `meta` (props, grid, controls as JSON), `rows` = array of row maps (`meta`, `cells` = array of
//!   cell maps: `meta`, `blocks` = array of block maps).
//! - `parts`: map part id -> part map (`meta` = kind and body as JSON, `blocks`); `comments`, `doc`, `media`: maps of JSON.
//!
//! Local direction: the S0 steps of a command, replayed as Y edits (each step also applied to a scratch copy of the engine
//! model, to read the paragraphs a split or a join leaves). Remote direction: an update is applied, the deep observers name
//! the top-level blocks it touched, and those blocks are rebuilt from the Y state (body splices from the array delta).
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use p9_core::Step;
use p9_core::apply::{self as ap, DOC_KEYS};
use serde_json::Value;
use wordcraft_doc::para::OBJ;
use wordcraft_doc::{Block, Blocks, Cell, CharProps, Document, InlineObject, Paragraph, Part, Row, Run, StoryRef, Table};
use yrs::types::text::Diff;
use yrs::types::{Change, Event, PathSegment};
use yrs::updates::decoder::Decode;
use yrs::updates::encoder::Encode;
use yrs::{
    Any, Array, ArrayPrelim, ArrayRef, DeepObservable, Doc, GetString, Map, MapPrelim, MapRef, OffsetKind, Options, Out, ReadTxn, StateVector, Text,
    TextPrelim, TextRef, Transact, TransactionMut, Update,
};

pub type Attrs = std::collections::HashMap<Arc<str>, Any>;

fn js<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".into())
}

fn s_any(s: String) -> Any {
    Any::String(s.into())
}

fn out_str<T: ReadTxn>(m: &MapRef, txn: &T, k: &str) -> Option<String> {
    match m.get(txn, k) {
        Some(Out::Any(Any::String(s))) => Some(s.to_string()),
        _ => None,
    }
}

fn props_attrs(p: &CharProps) -> Attrs {
    let mut a = Attrs::new();
    if let Ok(Value::Object(m)) = serde_json::to_value(p) {
        for (k, v) in m {
            a.insert(k.into(), s_any(v.to_string()));
        }
    }
    a
}

fn attrs_props(a: Option<&Attrs>) -> (CharProps, Option<String>) {
    let mut m = serde_json::Map::new();
    let mut obj = None;
    if let Some(a) = a {
        for (k, v) in a {
            if let Any::String(s) = v {
                if &**k == "obj" {
                    obj = Some(s.to_string());
                } else if let Ok(x) = serde_json::from_slice::<Value>(s.as_bytes()) {
                    m.insert(k.to_string(), x);
                }
            }
        }
    }
    (serde_json::from_value(Value::Object(m)).unwrap_or_default(), obj)
}

// ---------------------------------------------------------------- engine -> Y

fn fill_text(txn: &mut TransactionMut, t: &TextRef, at: u32, text: &str, runs: &[Run], objs: &[InlineObject]) {
    let (mut i, mut start, mut k) = (at, 0usize, 0usize);
    for r in runs {
        let seg = &text[start..start + r.len];
        start += r.len;
        let attrs = props_attrs(&r.props);
        for piece in seg.split_inclusive(OBJ) {
            let (plain, has) = match piece.strip_suffix(OBJ) {
                Some(x) => (x, true),
                None => (piece, false),
            };
            if !plain.is_empty() {
                t.insert_with_attributes(txn, i, plain, attrs.clone());
                i += plain.len() as u32;
            }
            if has {
                let mut a = attrs.clone();
                a.insert("obj".into(), s_any(objs.get(k).map(js).unwrap_or_default()));
                k += 1;
                t.insert_with_attributes(txn, i, "\u{FFFC}", a);
                i += OBJ.len_utf8() as u32;
            }
        }
    }
}

fn para_fields(txn: &mut TransactionMut, m: &MapRef, p: &Paragraph) {
    let pp: MapRef = m.insert(txn, "pp", MapPrelim::default());
    if let Ok(Value::Object(o)) = serde_json::to_value(&p.props) {
        for (k, v) in o {
            pp.insert(txn, k, s_any(v.to_string()));
        }
    }
    m.insert(txn, "mark", s_any(js(&p.mark)));
    m.insert(txn, "sect", s_any(js(&p.section)));
}

fn write_block(txn: &mut TransactionMut, arr: &ArrayRef, idx: u32, b: &Block) {
    let m: MapRef = arr.insert(txn, idx, MapPrelim::default());
    match b {
        Block::Para(p) => {
            m.insert(txn, "k", "p");
            let t: TextRef = m.insert(txn, "t", TextPrelim::new(""));
            fill_text(txn, &t, 0, &p.text, &p.runs, &p.objects);
            para_fields(txn, &m, p);
        }
        Block::Table(tb) => {
            m.insert(txn, "k", "t");
            m.insert(txn, "meta", s_any(js(&(&tb.props, &tb.grid, &tb.controls))));
            let rows: ArrayRef = m.insert(txn, "rows", ArrayPrelim::default());
            for (r, row) in tb.rows.iter().enumerate() {
                write_row(txn, &rows, r as u32, row);
            }
        }
    }
}

fn write_row(txn: &mut TransactionMut, rows: &ArrayRef, idx: u32, row: &Row) {
    let rm: MapRef = rows.insert(txn, idx, MapPrelim::default());
    rm.insert(txn, "meta", s_any(js(&(&row.props, &row.controls))));
    let cells: ArrayRef = rm.insert(txn, "cells", ArrayPrelim::default());
    for (c, cell) in row.cells.iter().enumerate() {
        write_cell(txn, &cells, c as u32, cell);
    }
}

fn write_cell(txn: &mut TransactionMut, cells: &ArrayRef, idx: u32, cell: &Cell) {
    let cm: MapRef = cells.insert(txn, idx, MapPrelim::default());
    cm.insert(txn, "meta", s_any(js(&(&cell.props, &cell.controls))));
    let bl: ArrayRef = cm.insert(txn, "blocks", ArrayPrelim::default());
    for (i, b) in cell.blocks.iter().enumerate() {
        write_block(txn, &bl, i as u32, b);
    }
}

fn write_part(txn: &mut TransactionMut, parts: &MapRef, id: u32, p: &Part) {
    let pm: MapRef = parts.insert(txn, id.to_string(), MapPrelim::default());
    pm.insert(txn, "meta", s_any(js(&(&p.kind, &p.body))));
    let bl: ArrayRef = pm.insert(txn, "blocks", ArrayPrelim::default());
    for (i, b) in p.blocks.iter().enumerate() {
        write_block(txn, &bl, i as u32, b);
    }
}

// ---------------------------------------------------------------- Y -> engine

fn read_para<T: ReadTxn>(txn: &T, m: &MapRef) -> Paragraph {
    let mut p = Paragraph::new();
    if let Some(Out::YText(t)) = m.get(txn, "t") {
        let chunks: Vec<Diff<()>> = t.diff(txn, |_| ());
        for ch in chunks {
            let Out::Any(Any::String(s)) = &ch.insert else { continue };
            let (props, obj) = attrs_props(ch.attributes.as_deref());
            if let Some(o) = &obj {
                let o: Option<InlineObject> = serde_json::from_slice(o.as_bytes()).ok();
                for c in s.chars() {
                    if c == OBJ
                        && let Some(o) = &o
                    {
                        p.objects.push(o.clone());
                    }
                }
            }
            p.text.push_str(s);
            match p.runs.last_mut() {
                Some(l) if l.props == props => l.len += s.len(),
                _ => p.runs.push(Run { len: s.len(), props }),
            }
        }
    }
    if let Some(Out::YMap(pp)) = m.get(txn, "pp") {
        let mut o = serde_json::Map::new();
        for (k, v) in pp.iter(txn) {
            if let Out::Any(Any::String(s)) = v
                && let Ok(x) = serde_json::from_slice::<Value>(s.as_bytes())
            {
                o.insert(k.to_string(), x);
            }
        }
        p.props = serde_json::from_value(Value::Object(o)).unwrap_or_default();
    }
    p.mark = out_str(m, txn, "mark").and_then(|s| serde_json::from_slice(s.as_bytes()).ok()).unwrap_or_default();
    p.section = out_str(m, txn, "sect").and_then(|s| serde_json::from_slice(s.as_bytes()).ok()).unwrap_or_default();
    p
}

pub fn read_block<T: ReadTxn>(txn: &T, m: &MapRef) -> Block {
    if out_str(m, txn, "k").as_deref() == Some("t") {
        let mut tb = Table::default();
        if let Some(s) = out_str(m, txn, "meta")
            && let Ok((props, grid, controls)) = serde_json::from_slice(s.as_bytes())
        {
            (tb.props, tb.grid, tb.controls) = (props, grid, controls);
        }
        if let Some(Out::YArray(rows)) = m.get(txn, "rows") {
            for r in rows.iter(txn) {
                let Out::YMap(rm) = r else { continue };
                let mut row = Row::default();
                if let Some(s) = out_str(&rm, txn, "meta")
                    && let Ok((props, controls)) = serde_json::from_slice(s.as_bytes())
                {
                    (row.props, row.controls) = (props, controls);
                }
                if let Some(Out::YArray(cells)) = rm.get(txn, "cells") {
                    for c in cells.iter(txn) {
                        let Out::YMap(cm) = c else { continue };
                        let mut cell = Cell::default();
                        if let Some(s) = out_str(&cm, txn, "meta")
                            && let Ok((props, controls)) = serde_json::from_slice(s.as_bytes())
                        {
                            (cell.props, cell.controls) = (props, controls);
                        }
                        if let Some(Out::YArray(bl)) = cm.get(txn, "blocks") {
                            cell.blocks = read_blocks(txn, &bl);
                        }
                        row.cells.push(cell);
                    }
                }
                tb.rows.push(row);
            }
        }
        Block::Table(tb)
    } else {
        Block::Para(read_para(txn, m))
    }
}

pub fn read_blocks<T: ReadTxn>(txn: &T, arr: &ArrayRef) -> Blocks {
    arr.iter(txn).filter_map(|v| if let Out::YMap(m) = v { Some(Arc::new(read_block(txn, &m))) } else { None }).collect()
}

fn read_parts<T: ReadTxn>(txn: &T, parts: &MapRef) -> BTreeMap<u32, Part> {
    let mut out = BTreeMap::new();
    for (k, v) in parts.iter(txn) {
        let (Ok(id), Out::YMap(pm)) = (k.parse::<u32>(), v) else { continue };
        let mut p = Part::default();
        if let Some(s) = out_str(&pm, txn, "meta")
            && let Ok((kind, body)) = serde_json::from_slice(s.as_bytes())
        {
            (p.kind, p.body) = (kind, body);
        }
        if let Some(Out::YArray(bl)) = pm.get(txn, "blocks") {
            p.blocks = read_blocks(txn, &bl);
        }
        out.insert(id, p);
    }
    out
}

// ---------------------------------------------------------------- the replica

pub struct Roots {
    pub body: ArrayRef,
    pub parts: MapRef,
    pub comments: MapRef,
    pub doc: MapRef,
    pub media: MapRef,
}

#[derive(Default)]
struct Touched {
    /// Body array deltas in order: (retain, remove, inserted blocks).
    body: Vec<(u32, u32, Vec<Arc<Block>>)>,
    nested: BTreeSet<u32>,
    parts: bool,
    comments: bool,
    doc: bool,
    media: bool,
}

pub struct Replica {
    pub ydoc: Doc,
    pub roots: Roots,
    pub(crate) touched: Rc<RefCell<Touched>>,
    /// Remote updates that needed the engine's invariant restored (a write-back, see [`Replica::apply_remote`]).
    pub normalizations: usize,
}

pub fn new_ydoc(client: u64) -> Doc {
    let mut o = Options::with_client_id(yrs::block::ClientID::new(client));
    o.offset_kind = OffsetKind::Bytes;
    o.cleanup_formatting = false;
    Doc::with_options(o)
}

impl Replica {
    /// An empty replica (joins by sync).
    pub fn empty(client: u64) -> Replica {
        let ydoc = new_ydoc(client);
        let roots = Roots {
            body: ydoc.get_or_insert_array("body"),
            parts: ydoc.get_or_insert_map("parts"),
            comments: ydoc.get_or_insert_map("comments"),
            doc: ydoc.get_or_insert_map("doc"),
            media: ydoc.get_or_insert_map("media"),
        };
        let touched: Rc<RefCell<Touched>> = Rc::default();
        let t = touched.clone();
        roots.body.observe_deep("p9", move |txn, events| {
            let mut t = t.borrow_mut();
            for e in events.iter() {
                let path = e.path();
                if path.is_empty() {
                    if let Event::Array(a) = e {
                        let mut ops = Vec::new();
                        let mut pend = (0u32, 0u32, Vec::new());
                        for ch in a.delta(txn) {
                            match ch {
                                Change::Retain(n) => {
                                    if pend.1 > 0 || !pend.2.is_empty() {
                                        ops.push(std::mem::take(&mut pend));
                                    }
                                    pend.0 += n;
                                }
                                Change::Removed(n) => pend.1 += n,
                                Change::Added(v) => {
                                    for x in v {
                                        if let Out::YMap(m) = x {
                                            pend.2.push(Arc::new(read_block(txn, m)));
                                        }
                                    }
                                }
                            }
                        }
                        ops.push(pend);
                        t.body.extend(ops);
                    }
                } else if let Some(PathSegment::Index(i)) = path.front() {
                    t.nested.insert(*i);
                }
            }
        });
        for (name, root) in [("parts", &roots.parts), ("comments", &roots.comments), ("doc", &roots.doc), ("media", &roots.media)] {
            let t = touched.clone();
            root.observe_deep("p9", move |_, _| {
                let mut t = t.borrow_mut();
                match name {
                    "parts" => t.parts = true,
                    "comments" => t.comments = true,
                    "doc" => t.doc = true,
                    _ => t.media = true,
                }
            });
        }
        Replica { ydoc, roots, touched, normalizations: 0 }
    }

    /// Build the Y state from an engine document (the first replica of a room, M6).
    pub fn from_doc(client: u64, d: &Document) -> Replica {
        let r = Replica::empty(client);
        {
            let mut txn = r.ydoc.transact_mut();
            for (i, b) in d.body.iter().enumerate() {
                write_block(&mut txn, &r.roots.body, i as u32, b);
            }
            for (id, p) in &d.parts {
                write_part(&mut txn, &r.roots.parts, *id, p);
            }
            for (id, c) in &d.comments {
                r.roots.comments.insert(&mut txn, id.to_string(), s_any(js(c)));
            }
            for k in DOC_KEYS {
                r.roots.doc.insert(&mut txn, *k, s_any(ap::doc_field(d, k)));
            }
            for (pass, m) in [(false, &d.media), (true, &d.passthrough)] {
                for (k, v) in m {
                    r.roots.media.insert(&mut txn, media_key(pass, k), Any::Buffer(v.as_slice().into()));
                }
            }
        }
        *r.touched.borrow_mut() = Touched::default();
        r
    }

    /// The whole engine document as the Y state says (joins, the server's copy, M1 checks).
    pub fn to_doc(&self) -> Document {
        let txn = self.ydoc.transact();
        let mut d = Document::new();
        d.body = read_blocks(&txn, &self.roots.body);
        d.parts = read_parts(&txn, &self.roots.parts);
        self.read_maps(&txn, &mut d, true, true, true);
        d
    }

    fn read_maps<T: ReadTxn>(&self, txn: &T, d: &mut Document, comments: bool, doc: bool, media: bool) {
        if comments {
            d.comments = self
                .roots
                .comments
                .iter(txn)
                .filter_map(|(k, v)| match (k.parse::<u32>(), v) {
                    (Ok(id), Out::Any(Any::String(s))) => serde_json::from_slice(s.as_bytes()).ok().map(|c| (id, c)),
                    _ => None,
                })
                .collect();
        }
        if doc {
            for k in DOC_KEYS {
                if let Some(s) = out_str(&self.roots.doc, txn, k) {
                    let _ = ap::apply(d, &Step::DocSet { key: k.to_string(), value: s });
                }
            }
        }
        if media {
            d.media.clear();
            d.passthrough.clear();
            for (k, v) in self.roots.media.iter(txn) {
                if let Out::Any(Any::Buffer(b)) = v {
                    let (pass, key) = (k.starts_with("p:"), k[2..].to_string());
                    let m = if pass { &mut d.passthrough } else { &mut d.media };
                    m.insert(key, Arc::new(b.to_vec()));
                }
            }
        }
    }

    pub fn state_vector(&self) -> Vec<u8> {
        self.ydoc.transact().state_vector().encode_v1()
    }

    pub fn diff_for(&self, sv: &[u8]) -> Vec<u8> {
        let sv = StateVector::decode_v1(sv).unwrap_or_default();
        self.ydoc.transact().encode_diff_v1(&sv)
    }

    /// Apply a local command's steps (`before` = the engine model before the command). Returns the Y update to send.
    pub fn apply_local(&mut self, before: &Document, steps: &[Step]) -> Vec<u8> {
        let mut scratch = before.clone();
        let upd = {
            let mut txn = self.ydoc.transact_mut();
            for st in steps {
                self.step_to_y(&mut txn, &mut scratch, st);
            }
            txn.encode_update_v1()
        };
        *self.touched.borrow_mut() = Touched::default(); // our own edits are already in the engine model
        upd
    }

    /// Apply a remote update and bring the engine model `d` up to date with what it touched. Returns an update to send
    /// back when the result broke the engine's invariants and they were restored (empty otherwise).
    pub fn apply_remote(&mut self, d: &mut Document, update: &[u8]) -> Vec<u8> {
        {
            let mut txn = self.ydoc.transact_mut();
            if let Ok(u) = Update::decode_v1(update) {
                let _ = txn.apply_update(u);
            }
        }
        let t = std::mem::take(&mut *self.touched.borrow_mut());
        let mut idx = 0usize;
        let mut fresh = BTreeSet::new();
        for (retain, remove, ins) in t.body {
            idx += retain as usize;
            let end = (idx + remove as usize).min(d.body.len());
            d.body.drain(idx..end);
            let n = ins.len();
            for (k, b) in ins.into_iter().enumerate() {
                d.body.insert(idx + k, b);
                fresh.insert((idx + k) as u32);
            }
            idx += n;
        }
        let txn = self.ydoc.transact();
        for i in t.nested.difference(&fresh) {
            if let (Some(Out::YMap(m)), Some(slot)) = (self.roots.body.get(&txn, *i), d.body.get_mut(*i as usize)) {
                *slot = Arc::new(read_block(&txn, &m));
            }
        }
        if t.parts {
            d.parts = read_parts(&txn, &self.roots.parts);
        }
        self.read_maps(&txn, d, t.comments, t.doc, t.media);
        drop(txn);
        // The engine needs a paragraph in every story and cell; a merge can leave one empty. Restore it and write the
        // fix back (every replica that sees it does the same: duplicates are possible and counted).
        let before = d.clone();
        d.ensure_nonempty();
        if *d != before {
            self.normalizations += 1;
            let steps = p9_core::capture(&before, d).steps;
            return self.apply_local(&before, &steps);
        }
        Vec::new()
    }

    fn container(&self, txn: &TransactionMut, s: StoryRef, p: &[u32]) -> Option<ArrayRef> {
        let mut arr = match s {
            StoryRef::Body => self.roots.body.clone(),
            StoryRef::Part(id) => match self.roots.parts.get(txn, &id.to_string()) {
                Some(Out::YMap(pm)) => match pm.get(txn, "blocks") {
                    Some(Out::YArray(a)) => a,
                    _ => return None,
                },
                _ => return None,
            },
        };
        let parent = &p[..p.len().saturating_sub(1)];
        for ch in parent.chunks(3) {
            let [b, r, c] = ch else { return None };
            let Some(Out::YMap(tm)) = arr.get(txn, *b) else { return None };
            let Some(Out::YArray(rows)) = tm.get(txn, "rows") else { return None };
            let Some(Out::YMap(rm)) = rows.get(txn, *r) else { return None };
            let Some(Out::YArray(cells)) = rm.get(txn, "cells") else { return None };
            let Some(Out::YMap(cm)) = cells.get(txn, *c) else { return None };
            let Some(Out::YArray(bl)) = cm.get(txn, "blocks") else { return None };
            arr = bl;
        }
        Some(arr)
    }

    fn block(&self, txn: &TransactionMut, s: StoryRef, p: &[u32]) -> Option<MapRef> {
        let arr = self.container(txn, s, p)?;
        match arr.get(txn, *p.last()?) {
            Some(Out::YMap(m)) => Some(m),
            _ => None,
        }
    }

    fn text(&self, txn: &TransactionMut, s: StoryRef, p: &[u32]) -> Option<TextRef> {
        match self.block(txn, s, p)?.get(txn, "t") {
            Some(Out::YText(t)) => Some(t),
            _ => None,
        }
    }

    /// Set a paragraph's map fields (pp, mark, sect) to the engine paragraph's where they differ.
    fn sync_para_fields(&self, txn: &mut TransactionMut, m: &MapRef, old: Option<&Paragraph>, new: &Paragraph) {
        if old.is_none_or(|o| o.props != new.props) {
            let (set, clear) = p9_core::delta::diff(&old.map(|o| o.props.clone()).unwrap_or_default(), &new.props);
            if let Some(Out::YMap(pp)) = m.get(txn, "pp") {
                for k in clear {
                    pp.remove(txn, &k);
                }
                for (k, v) in set {
                    pp.insert(txn, k, s_any(v.to_string()));
                }
            }
        }
        if old.is_none_or(|o| o.mark != new.mark) {
            m.insert(txn, "mark", s_any(js(&new.mark)));
        }
        if old.is_none_or(|o| o.section != new.section) {
            m.insert(txn, "sect", s_any(js(&new.section)));
        }
    }

    fn table_map(&self, txn: &TransactionMut, s: StoryRef, p: &[u32]) -> Option<(MapRef, ArrayRef)> {
        let m = self.block(txn, s, p)?;
        let Some(Out::YArray(rows)) = m.get(txn, "rows") else { return None };
        Some((m, rows))
    }

    fn row_map(txn: &TransactionMut, rows: &ArrayRef, r: usize) -> Option<(MapRef, ArrayRef)> {
        let Some(Out::YMap(rm)) = rows.get(txn, r as u32) else { return None };
        let Some(Out::YArray(cells)) = rm.get(txn, "cells") else { return None };
        Some((rm, cells))
    }

    fn step_to_y(&self, txn: &mut TransactionMut, scratch: &mut Document, st: &Step) {
        let old_para = st.loc().and_then(|(s, p)| scratch.para(s, &wordcraft_doc::Path(p.clone())).cloned());
        let _ = ap::apply(scratch, st);
        match st {
            Step::TextIns { s, p, off, text, runs, objs } => {
                if let Some(t) = self.text(txn, *s, p) {
                    fill_text(txn, &t, *off as u32, text, runs, objs);
                }
                self.sync_after_text(txn, scratch, *s, p, old_para.as_ref());
            }
            Step::TextDel { s, p, from, to } => {
                if let Some(t) = self.text(txn, *s, p) {
                    t.remove_range(txn, *from as u32, (*to - *from) as u32);
                }
                self.sync_after_text(txn, scratch, *s, p, old_para.as_ref());
            }
            Step::TextFmt { s, p, from, to, set, clear } => {
                if let Some(t) = self.text(txn, *s, p) {
                    let mut a = Attrs::new();
                    for k in clear {
                        a.insert(k.as_str().into(), Any::Null);
                    }
                    for (k, v) in set {
                        a.insert(k.as_str().into(), s_any(v.to_string()));
                    }
                    t.format(txn, *from as u32, (*to - *from) as u32, a);
                }
            }
            Step::TextProps { s, p, from, to, props } => {
                if let Some(t) = self.text(txn, *s, p) {
                    let mut a = Attrs::new();
                    if let Some(op) = &old_para {
                        for (r, pr) in op.run_ranges() {
                            if r.end > *from && r.start < *to {
                                for k in props_attrs(pr).keys() {
                                    a.insert(k.clone(), Any::Null);
                                }
                            }
                        }
                    }
                    a.extend(props_attrs(props));
                    t.format(txn, *from as u32, (*to - *from) as u32, a);
                }
            }
            Step::ObjSet { s, p, off, obj } => {
                if let Some(t) = self.text(txn, *s, p) {
                    let mut a = Attrs::new();
                    a.insert("obj".into(), s_any(js(obj)));
                    t.format(txn, *off as u32, OBJ.len_utf8() as u32, a);
                }
            }
            Step::Split { s, p, off } => {
                let (Some(arr), Some(t), Some(m)) = (self.container(txn, *s, p), self.text(txn, *s, p), self.block(txn, *s, p)) else { return };
                let len = t.len(txn);
                t.remove_range(txn, *off as u32, len - *off as u32);
                let i = *p.last().unwrap_or(&0);
                let mut np = p.clone();
                *np.last_mut().unwrap() += 1;
                if let Some(b) = scratch.block(*s, &wordcraft_doc::Path(np)) {
                    write_block(txn, &arr, i + 1, b);
                }
                if let Some(sp) = scratch.para(*s, &wordcraft_doc::Path(p.clone())).cloned() {
                    self.sync_para_fields(txn, &m, old_para.as_ref(), &sp);
                }
            }
            Step::Join { s, p, .. } => {
                let (Some(arr), Some(t), Some(m)) = (self.container(txn, *s, p), self.text(txn, *s, p), self.block(txn, *s, p)) else { return };
                let i = *p.last().unwrap_or(&0);
                let mut np = p.clone();
                *np.last_mut().unwrap() += 1;
                if let Some(next) = self.text(txn, *s, &np) {
                    let chunks: Vec<Diff<()>> = next.diff(txn, |_| ());
                    let mut at = t.len(txn);
                    for ch in chunks {
                        if let Out::Any(Any::String(x)) = &ch.insert {
                            let a = ch.attributes.as_deref().cloned().unwrap_or_default();
                            t.insert_with_attributes(txn, at, x, a);
                            at += x.len() as u32;
                        }
                    }
                }
                arr.remove(txn, i + 1);
                if let Some(sp) = scratch.para(*s, &wordcraft_doc::Path(p.clone())).cloned() {
                    self.sync_para_fields(txn, &m, old_para.as_ref(), &sp);
                }
            }
            Step::ParaFmt { s, p, .. } | Step::ParaMark { s, p, .. } | Step::ParaSect { s, p, .. } => {
                if let (Some(m), Some(np)) = (self.block(txn, *s, p), scratch.para(*s, &wordcraft_doc::Path(p.clone())).cloned()) {
                    self.sync_para_fields(txn, &m, old_para.as_ref(), &np);
                }
            }
            Step::BlockIns { s, p, block } => {
                if let Some(arr) = self.container(txn, *s, p) {
                    write_block(txn, &arr, *p.last().unwrap_or(&0), block);
                }
            }
            Step::BlockDel { s, p } => {
                if let Some(arr) = self.container(txn, *s, p) {
                    arr.remove(txn, *p.last().unwrap_or(&0));
                }
            }
            Step::BlockSet { s, p, block } => {
                if let Some(arr) = self.container(txn, *s, p) {
                    let i = *p.last().unwrap_or(&0);
                    arr.remove(txn, i);
                    write_block(txn, &arr, i, block);
                }
            }
            Step::TableMeta { s, p, props, grid, controls } => {
                if let Some((m, _)) = self.table_map(txn, *s, p) {
                    m.insert(txn, "meta", s_any(js(&(props, grid, controls))));
                }
            }
            Step::RowIns { s, p, row, data } => {
                if let Some((_, rows)) = self.table_map(txn, *s, p) {
                    write_row(txn, &rows, *row as u32, data);
                }
            }
            Step::RowDel { s, p, row } => {
                if let Some((_, rows)) = self.table_map(txn, *s, p) {
                    rows.remove(txn, *row as u32);
                }
            }
            Step::RowMeta { s, p, row, props, controls } => {
                if let Some((_, rows)) = self.table_map(txn, *s, p)
                    && let Some((rm, _)) = Self::row_map(txn, &rows, *row)
                {
                    rm.insert(txn, "meta", s_any(js(&(props, controls))));
                }
            }
            Step::ColIns { s, p, col, cells } => {
                if let Some((_, rows)) = self.table_map(txn, *s, p) {
                    for r in 0..rows.len(txn) as usize {
                        if let Some((_, cs)) = Self::row_map(txn, &rows, r) {
                            let at = (*col as u32).min(cs.len(txn));
                            write_cell(txn, &cs, at, &cells.get(r).cloned().unwrap_or_else(Cell::empty));
                        }
                    }
                }
            }
            Step::ColDel { s, p, col } => {
                if let Some((_, rows)) = self.table_map(txn, *s, p) {
                    for r in 0..rows.len(txn) as usize {
                        if let Some((_, cs)) = Self::row_map(txn, &rows, r)
                            && (*col as u32) < cs.len(txn)
                        {
                            cs.remove(txn, *col as u32);
                        }
                    }
                }
            }
            Step::CellMeta { s, p, row, col, props, controls } => {
                if let Some((_, rows)) = self.table_map(txn, *s, p)
                    && let Some((_, cs)) = Self::row_map(txn, &rows, *row)
                    && let Some(Out::YMap(cm)) = cs.get(txn, *col as u32)
                {
                    cm.insert(txn, "meta", s_any(js(&(props, controls))));
                }
            }
            Step::PartSet { id, part } => match part {
                Some(x) => write_part(txn, &self.roots.parts, *id, x),
                None => {
                    self.roots.parts.remove(txn, &id.to_string());
                }
            },
            Step::CommentSet { id, c } => match c {
                Some(x) => {
                    self.roots.comments.insert(txn, id.to_string(), s_any(js(x)));
                }
                None => {
                    self.roots.comments.remove(txn, &id.to_string());
                }
            },
            Step::Notice { .. } => {}
            Step::DocSet { key, value } => {
                self.roots.doc.insert(txn, key.as_str(), s_any(value.clone()));
            }
            Step::MediaSet { pass, key, bytes } => match bytes {
                Some(b) => {
                    self.roots.media.insert(txn, media_key(*pass, key), Any::Buffer(b.as_slice().into()));
                }
                None => {
                    self.roots.media.remove(txn, &media_key(*pass, key));
                }
            },
        }
    }

    /// Text edits can change a paragraph's mark (deleting all its text keeps the deleted formatting as the mark).
    fn sync_after_text(&self, txn: &mut TransactionMut, scratch: &Document, s: StoryRef, p: &[u32], old: Option<&Paragraph>) {
        if let (Some(m), Some(np), Some(op)) = (self.block(txn, s, p), scratch.para(s, &wordcraft_doc::Path(p.to_vec())), old)
            && (op.mark != np.mark || op.props != np.props || op.section != np.section)
        {
            let np = np.clone();
            self.sync_para_fields(txn, &m, Some(op), &np);
        }
    }

    /// Plain text of the Y body (debug).
    pub fn body_text(&self) -> String {
        let txn = self.ydoc.transact();
        let mut s = String::new();
        for v in self.roots.body.iter(&txn) {
            if let Out::YMap(m) = v
                && let Some(Out::YText(t)) = m.get(&txn, "t")
            {
                s.push_str(&t.get_string(&txn));
                s.push('\n');
            }
        }
        s
    }
}

fn media_key(pass: bool, k: &str) -> String {
    format!("{}:{k}", if pass { "p" } else { "m" })
}

// ---------------------------------------------------------------- y-sync style protocol (A)

/// Message tags: 0 = sync step 1 (a state vector), 1 = sync step 2 (the missing updates), 2 = an update.
pub const SYNC1: u8 = 0;
pub const SYNC2: u8 = 1;
pub const UPDATE: u8 = 2;

pub fn msg(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(body.len() + 1);
    v.push(tag);
    v.extend_from_slice(body);
    v
}

/// The relay: one Y document per room, updates applied and forwarded to every other connected client.
pub struct Server {
    pub rep: Replica,
}

pub enum Dest {
    One(u32),
    AllBut(u32),
}

impl Server {
    pub fn new(base: &Document) -> Server {
        Server { rep: Replica::from_doc(u64::from(u32::MAX), base) }
    }

    fn apply(&mut self, upd: &[u8]) {
        let mut txn = self.rep.ydoc.transact_mut();
        if let Ok(u) = Update::decode_v1(upd) {
            let _ = txn.apply_update(u);
        }
    }

    pub fn on_msg(&mut self, from: u32, bytes: &[u8]) -> Vec<(Dest, Vec<u8>)> {
        let Some((&tag, body)) = bytes.split_first() else { return Vec::new() };
        match tag {
            SYNC1 => vec![(Dest::One(from), msg(SYNC2, &self.rep.diff_for(body))), (Dest::One(from), msg(SYNC1, &self.rep.state_vector()))],
            SYNC2 | UPDATE => {
                self.apply(body);
                *self.rep.touched.borrow_mut() = Touched::default();
                vec![(Dest::AllBut(from), msg(UPDATE, body))]
            }
            _ => Vec::new(),
        }
    }
}

pub struct Client {
    pub id: u32,
    pub rep: Replica,
    pub connected: bool,
    pub out: Vec<Vec<u8>>,
}

impl Client {
    /// Every client starts from the same Y state (the room's), as a joiner would after its first sync.
    pub fn new(id: u32, base_update: &[u8]) -> Client {
        let rep = Replica::empty(u64::from(id) + 1);
        {
            let mut txn = rep.ydoc.transact_mut();
            if let Ok(u) = Update::decode_v1(base_update) {
                let _ = txn.apply_update(u);
            }
        }
        *rep.touched.borrow_mut() = Touched::default();
        Client { id, rep, connected: true, out: Vec::new() }
    }

    pub fn local(&mut self, before: &Document, steps: &[Step]) {
        if steps.is_empty() {
            return;
        }
        let u = self.rep.apply_local(before, steps);
        if self.connected {
            self.out.push(msg(UPDATE, &u));
        }
    }

    pub fn connected(&mut self) {
        self.connected = true;
        self.out.push(msg(SYNC1, &self.rep.state_vector()));
    }

    pub fn disconnected(&mut self) {
        self.connected = false;
    }

    pub fn on_msg(&mut self, bytes: &[u8], d: &mut Document) {
        let Some((&tag, body)) = bytes.split_first() else { return };
        match tag {
            SYNC1 => {
                let diff = self.rep.diff_for(body);
                self.out.push(msg(SYNC2, &diff));
            }
            SYNC2 | UPDATE => {
                let back = self.rep.apply_remote(d, body);
                if !back.is_empty() && self.connected {
                    self.out.push(msg(UPDATE, &back));
                }
            }
            _ => {}
        }
    }
}
