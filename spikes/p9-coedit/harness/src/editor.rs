//! The seeded random editor (PLAN 4.1 harness): real engine commands at random places. Typing comes in bursts at the caret;
//! the rest: deletes (in a paragraph, across two), formatting, splits and joins, paragraph properties, table rows and
//! columns, typing in cells (cells are paragraphs too), comments.
use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;
use wordcraft_doc::para::OBJ;
use wordcraft_doc::{Document, InlineObject, Path, Pos, StoryRef};
use wordcraft_engine::{Selection, Session};

use crate::rng::Rng;

const CHARS: &[&str] = &["a", "e", "i", "o", "u", "s", "t", "r", "n", "k", "l", "m", " ", " ", "o'", "sh", "ş", "ğ", "ʻ", "ç", "ö", "я", "ў"];

pub struct Editor {
    pub rng: Rng,
    /// Client slot for the namespaced ids (D8).
    pub ns: u32,
    next_id: u32,
    burst: usize,
    pub kinds: BTreeMap<&'static str, u64>,
    /// Typist mode (C14): only this character, at random places; `typed` counts the ones that went in.
    pub only: Option<char>,
    pub typed: usize,
}

fn paras(d: &Document) -> Vec<Path> {
    d.para_paths(StoryRef::Body)
}

impl Editor {
    pub fn new(seed: u64, ns: u32) -> Editor {
        Editor { rng: Rng::new(seed), ns, next_id: 1, burst: 0, kinds: BTreeMap::new(), only: None, typed: 0 }
    }

    fn pos(&mut self, d: &Document) -> Option<Pos> {
        let ps = paras(d);
        if ps.is_empty() {
            return None;
        }
        let p = ps[self.rng.below(ps.len())].clone();
        let para = d.para(StoryRef::Body, &p)?;
        let off = para.clamp(self.rng.below(para.len() + 1));
        Some(Pos::new(StoryRef::Body, p, off))
    }

    fn range_in_para(&mut self, d: &Document) -> Option<(Pos, Pos)> {
        let a = self.pos(d)?;
        let para = d.para_at(&a)?;
        let len = para.len();
        let b = para.clamp((a.off + 1 + self.rng.below(20)).min(len));
        Some((a.clone(), Pos { off: b, ..a }))
    }

    fn run(&mut self, s: &mut Session, kind: &'static str, id: &str, v: serde_json::Value) -> bool {
        *self.kinds.entry(kind).or_default() += 1;
        s.run(id, &v).is_ok()
    }

    /// One edit. Returns the kind run (the model may or may not have changed).
    pub fn act(&mut self, s: &mut Session) -> &'static str {
        let before_ids = ids(&s.doc);
        let k = self.act_inner(s);
        remap_new_ids(&before_ids, &mut s.doc, self.ns, &mut self.next_id);
        k
    }

    fn act_inner(&mut self, s: &mut Session) -> &'static str {
        if let Some(ch) = self.only {
            if let Some(p) = self.pos(&s.doc) {
                s.sel = Selection::caret(p);
                // U+4E00 = a unique character per keystroke (U+4E00 + n), so each one can be traced
                let c = if ch == '\u{4E00}' { char::from_u32(0x4E00 + self.typed as u32).unwrap_or(ch) } else { ch };
                if self.run(s, "type", "text.insert", json!({"text": c.to_string()})) {
                    self.typed += 1;
                }
            }
            return "type";
        }
        if self.burst > 0 {
            self.burst -= 1;
            s.clamp_selection();
            let c = *self.rng.pick(CHARS);
            self.run(s, "type", "text.insert", json!({"text": c}));
            return "type";
        }
        let roll = self.rng.below(100);
        let Some(p) = self.pos(&s.doc) else { return "none" };
        match roll {
            0..35 => {
                s.sel = Selection::caret(p);
                self.burst = self.rng.below(8);
                let c = *self.rng.pick(CHARS);
                self.run(s, "type", "text.insert", json!({"text": c}));
                "type"
            }
            35..45 => {
                if let Some((a, b)) = self.range_in_para(&s.doc) {
                    s.sel = Selection { anchor: a, focus: b };
                    self.run(s, "delete", "text.delete", json!({}));
                }
                "delete"
            }
            45..51 => {
                s.sel = Selection::caret(p);
                self.run(s, "backspace", "text.backspace", json!({}));
                "backspace"
            }
            51..55 => {
                s.sel = Selection::caret(p);
                self.run(s, "deleteKey", "text.delete", json!({}));
                "deleteKey"
            }
            55..58 => {
                // across two top-level paragraphs
                let n = s.doc.body.len();
                let i = self.rng.below(n.saturating_sub(1).max(1));
                if let (Some(a), Some(b)) = (s.doc.body.get(i).and_then(|b| b.as_para()), s.doc.body.get(i + 1).and_then(|b| b.as_para())) {
                    let ao = a.clamp(self.rng.below(a.len() + 1));
                    let bo = b.clamp(self.rng.below(b.len() + 1));
                    s.sel = Selection { anchor: Pos::body(i, ao), focus: Pos::body(i + 1, bo) };
                    self.run(s, "deleteAcross", "text.delete", json!({}));
                }
                "deleteAcross"
            }
            58..70 => {
                if let Some((a, b)) = self.range_in_para(&s.doc) {
                    s.sel = Selection { anchor: a, focus: b };
                    let (id, v) = match self.rng.below(5) {
                        0 => ("format.bold", json!({})),
                        1 => ("format.italic", json!({})),
                        2 => ("format.underline", json!({})),
                        3 => ("format.size", json!({"size": 8 + self.rng.below(12)})),
                        _ => ("format.color", json!({"color": *self.rng.pick(&["FF0000", "0070C0", "00B050"])})),
                    };
                    self.run(s, "format", id, v);
                }
                "format"
            }
            70..76 => {
                s.sel = Selection::caret(p);
                self.run(s, "split", "text.newParagraph", json!({}));
                "split"
            }
            76..80 => {
                s.sel = Selection::caret(Pos { off: 0, ..p });
                self.run(s, "join", "text.backspace", json!({}));
                "join"
            }
            80..86 => {
                s.sel = Selection::caret(p);
                let (id, v) = match self.rng.below(6) {
                    0 => ("para.alignCenter", json!({})),
                    1 => ("para.alignRight", json!({})),
                    2 => ("para.alignLeft", json!({})),
                    3 => ("para.bullets", json!({})),
                    4 => ("para.style", json!({"style": "Heading2"})),
                    _ => ("para.style", json!({"style": "Normal"})),
                };
                self.run(s, "para", id, v);
                "para"
            }
            86..95 => {
                let cells: Vec<Path> = paras(&s.doc).into_iter().filter(|p| p.0.len() >= 4).collect();
                if cells.is_empty() {
                    s.sel = Selection::caret(p);
                    self.run(s, "type", "text.insert", json!({"text": "x"}));
                    return "type";
                }
                let c = cells[self.rng.below(cells.len())].clone();
                let (tp, _, _) = c.cell().unwrap_or_default();
                let (rows, cols) = s.doc.table(StoryRef::Body, &tp).map(|t| (t.rows.len(), t.rows.first().map(|r| r.cells.len()).unwrap_or(0))).unwrap_or((0, 0));
                s.sel = Selection::caret(Pos::new(StoryRef::Body, c, 0));
                let id = match self.rng.below(6) {
                    0 => "table.insertRowAbove",
                    1 => "table.insertRowBelow",
                    2 if cols < 7 => "table.insertColumnLeft",
                    3 if cols < 7 => "table.insertColumnRight",
                    4 if rows > 2 => "table.deleteRow",
                    5 if cols > 2 => "table.deleteColumn",
                    _ => "table.insertRowBelow",
                };
                self.run(s, "table", id, json!({}));
                "table"
            }
            95..98 => {
                if let Some((a, b)) = self.range_in_para(&s.doc) {
                    s.sel = Selection { anchor: a, focus: b };
                    let n = self.rng.below(1000);
                    self.run(s, "comment", "review.newComment", json!({"text": format!("izoh {n}")}));
                }
                "comment"
            }
            98 => {
                s.sel = Selection::caret(p);
                self.run(s, "lineBreak", "text.lineBreak", json!({}));
                "lineBreak"
            }
            _ => {
                let tables = s.doc.body.iter().filter(|b| b.as_table().is_some()).count();
                if tables < 2 && p.path.0.len() == 1 {
                    s.sel = Selection::caret(p);
                    self.run(s, "insertTable", "insert.table", json!({"rows": 2, "cols": 2}));
                }
                "insertTable"
            }
        }
    }
}

/// Comment and part ids in use.
pub fn ids(d: &Document) -> (BTreeSet<u32>, BTreeSet<u32>) {
    (d.comments.keys().copied().collect(), d.parts.keys().copied().collect())
}

/// D8 emulated in the harness (the planned carried patch makes the engine allocate these itself): ids a command allocated
/// with "largest + 1" move into this client's namespace (`ns` in the high bits), with every reference to them.
pub fn remap_new_ids(before: &(BTreeSet<u32>, BTreeSet<u32>), d: &mut Document, ns: u32, next: &mut u32) {
    let new_c: Vec<u32> = d.comments.keys().filter(|k| !before.0.contains(k)).copied().collect();
    let new_p: Vec<u32> = d.parts.keys().filter(|k| !before.1.contains(k)).copied().collect();
    if new_c.is_empty() && new_p.is_empty() {
        return;
    }
    let mut cm = BTreeMap::new();
    let mut pm = BTreeMap::new();
    for c in new_c {
        cm.insert(c, (ns << 22) | *next);
        *next += 1;
    }
    for p in new_p {
        pm.insert(p, (ns << 22) | *next);
        *next += 1;
    }
    for (o, n) in &pm {
        if let Some(part) = d.parts.remove(o) {
            d.parts.insert(*n, part);
        }
    }
    let olds: Vec<u32> = cm.keys().copied().collect();
    for o in olds {
        if let Some(mut c) = d.comments.remove(&o) {
            if let Some(np) = pm.get(&c.part) {
                c.part = *np;
            }
            d.comments.insert(cm[&o], c);
        }
    }
    for c in d.comments.values_mut() {
        if let Some(p) = c.parent
            && let Some(n) = cm.get(&p)
        {
            c.parent = Some(*n);
        }
    }
    let cm2 = cm.clone();
    d.objects_mut(
        &|o| matches!(o, InlineObject::CommentStart { id } | InlineObject::CommentEnd { id } if cm2.contains_key(id)),
        &mut |o| {
            if let InlineObject::CommentStart { id } | InlineObject::CommentEnd { id } = o
                && let Some(n) = cm.get(id)
            {
                *id = *n;
            }
        },
    );
    let _ = OBJ;
}
