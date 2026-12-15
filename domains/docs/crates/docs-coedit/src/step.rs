//! The step set (PLAN 5.1, `docs/phase9/steps.md` section 2) and its wire codec.
//!
//! Paths are `wordcraft_doc::Path` index vectors: `[block]` in a story, `[block, row, cell, block]` in a table cell. A text
//! step's `p` is a paragraph path, a block step's `p` is the block's path (for an insert: the index it gets), a table step's
//! `p` is the table's path. Offsets are UTF-8 byte offsets in the paragraph text (objects are U+FFFC, 3 bytes).
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use wordcraft_doc::numbering::{AbstractNum, Num};
use wordcraft_doc::props::{CellProps, RowProps, TableProps};
use wordcraft_doc::styles::Style;
use wordcraft_doc::{Block, Cell, CharProps, Comment, ControlWrap, InlineObject, Revision, Row, Run, SectionProps, StoryRef};

pub type P = Vec<u32>;

/// The payload format version (`steps.md` section 1).
pub const VERSION: u32 = 1;
/// The most steps (and text runs) one group may carry.
pub const MAX_STEPS: usize = 50_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Step {
    /// Insert `text` at `off`; `runs` cover `text` exactly; `objs` are the objects of its U+FFFC, in order.
    TextIns {
        s: StoryRef,
        p: P,
        off: usize,
        text: String,
        runs: Vec<Run>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        objs: Vec<InlineObject>,
    },
    TextDel {
        s: StoryRef,
        p: P,
        from: usize,
        to: usize,
    },
    /// Formatting delta over `from..to`: serde fields of `CharProps` to set and to clear (never a closure, F5).
    TextFmt {
        s: StoryRef,
        p: P,
        from: usize,
        to: usize,
        set: Map<String, Value>,
        clear: Vec<String>,
    },
    /// Whole formatting over `from..to` (fallback when no delta reproduces the target).
    TextProps {
        s: StoryRef,
        p: P,
        from: usize,
        to: usize,
        props: CharProps,
    },
    /// Replace the object at `off` (an object edited in place: picture size, field result...).
    ObjSet {
        s: StoryRef,
        p: P,
        off: usize,
        obj: InlineObject,
    },
    Split {
        s: StoryRef,
        p: P,
        off: usize,
    },
    /// Join paragraph `p` with the next one; `at` = the length of `p` before the join (used only to map positions).
    Join {
        s: StoryRef,
        p: P,
        at: usize,
    },
    ParaFmt {
        s: StoryRef,
        p: P,
        set: Map<String, Value>,
        clear: Vec<String>,
    },
    ParaMark {
        s: StoryRef,
        p: P,
        mark: CharProps,
    },
    ParaSect {
        s: StoryRef,
        p: P,
        sect: Option<Box<SectionProps>>,
    },
    BlockIns {
        s: StoryRef,
        p: P,
        block: Arc<Block>,
    },
    BlockDel {
        s: StoryRef,
        p: P,
    },
    /// Replace a whole block: the coarse fallback (counted).
    BlockSet {
        s: StoryRef,
        p: P,
        block: Arc<Block>,
    },
    TableMeta {
        s: StoryRef,
        p: P,
        props: TableProps,
        grid: Vec<f32>,
        controls: ControlWrap,
    },
    RowIns {
        s: StoryRef,
        p: P,
        row: usize,
        data: Row,
    },
    RowDel {
        s: StoryRef,
        p: P,
        row: usize,
    },
    RowMeta {
        s: StoryRef,
        p: P,
        row: usize,
        props: RowProps,
        controls: ControlWrap,
    },
    /// Insert a column: `cells` has one cell per row at apply time (padded or cut if rows changed, deterministically).
    ColIns {
        s: StoryRef,
        p: P,
        col: usize,
        cells: Vec<Cell>,
    },
    ColDel {
        s: StoryRef,
        p: P,
        col: usize,
    },
    CellMeta {
        s: StoryRef,
        p: P,
        row: usize,
        col: usize,
        props: CellProps,
        controls: ControlWrap,
    },
    /// Whole part (header, footer, note, comment text, text box): `None` removes it.
    PartSet {
        id: u32,
        part: Option<Box<wordcraft_doc::Part>>,
    },
    CommentSet {
        id: u32,
        c: Option<Comment>,
    },
    /// A tracked-change revision record by its stable id (wordcraft/0172): `None` removes it.
    RevSet {
        id: u32,
        rev: Option<Revision>,
    },
    /// One abstract list definition by id; `at` = its index for an insert.
    AbsSet {
        id: u32,
        at: usize,
        def: Option<AbstractNum>,
    },
    /// One list instance by id; `at` = its index for an insert.
    NumSet {
        id: u32,
        at: usize,
        num: Option<Num>,
    },
    /// One style by id; `at` = its index for an insert.
    StyleSet {
        id: String,
        at: usize,
        style: Option<Box<Style>>,
    },
    /// A whole document-level field by its serde name, as JSON text.
    DocSet {
        key: String,
        value: String,
    },
    /// Media / passthrough bytes by key (`pass` = the passthrough map), base64 on the wire; `None` removes it.
    MediaSet {
        pass: bool,
        key: String,
        #[serde(with = "b64")]
        b64: Option<Arc<Vec<u8>>>,
    },
    /// No effect on the model: this group's structural delete removes text its author had not seen (added by another
    /// user meanwhile); every editor that applies it shows the text (O6).
    Notice {
        text: String,
    },
}

impl Step {
    /// The story and path a step addresses (`None` for document-level steps).
    pub fn loc(&self) -> Option<(StoryRef, &P)> {
        use Step::*;
        match self {
            TextIns { s, p, .. }
            | TextDel { s, p, .. }
            | TextFmt { s, p, .. }
            | TextProps { s, p, .. }
            | ObjSet { s, p, .. }
            | Split { s, p, .. }
            | Join { s, p, .. }
            | ParaFmt { s, p, .. }
            | ParaMark { s, p, .. }
            | ParaSect { s, p, .. }
            | BlockIns { s, p, .. }
            | BlockDel { s, p, .. }
            | BlockSet { s, p, .. }
            | TableMeta { s, p, .. }
            | RowIns { s, p, .. }
            | RowDel { s, p, .. }
            | RowMeta { s, p, .. }
            | ColIns { s, p, .. }
            | ColDel { s, p, .. }
            | CellMeta { s, p, .. } => Some((*s, p)),
            _ => None,
        }
    }

    pub fn path_mut(&mut self) -> Option<&mut P> {
        use Step::*;
        match self {
            TextIns { p, .. }
            | TextDel { p, .. }
            | TextFmt { p, .. }
            | TextProps { p, .. }
            | ObjSet { p, .. }
            | Split { p, .. }
            | Join { p, .. }
            | ParaFmt { p, .. }
            | ParaMark { p, .. }
            | ParaSect { p, .. }
            | BlockIns { p, .. }
            | BlockDel { p, .. }
            | BlockSet { p, .. }
            | TableMeta { p, .. }
            | RowIns { p, .. }
            | RowDel { p, .. }
            | RowMeta { p, .. }
            | ColIns { p, .. }
            | ColDel { p, .. }
            | CellMeta { p, .. } => Some(p),
            _ => None,
        }
    }

    pub fn kind(&self) -> &'static str {
        use Step::*;
        match self {
            TextIns { .. } => "textIns",
            TextDel { .. } => "textDel",
            TextFmt { .. } => "textFmt",
            TextProps { .. } => "textProps",
            ObjSet { .. } => "objSet",
            Split { .. } => "split",
            Join { .. } => "join",
            ParaFmt { .. } => "paraFmt",
            ParaMark { .. } => "paraMark",
            ParaSect { .. } => "paraSect",
            BlockIns { .. } => "blockIns",
            BlockDel { .. } => "blockDel",
            BlockSet { .. } => "blockSet",
            TableMeta { .. } => "tableMeta",
            RowIns { .. } => "rowIns",
            RowDel { .. } => "rowDel",
            RowMeta { .. } => "rowMeta",
            ColIns { .. } => "colIns",
            ColDel { .. } => "colDel",
            CellMeta { .. } => "cellMeta",
            PartSet { .. } => "partSet",
            CommentSet { .. } => "commentSet",
            RevSet { .. } => "revSet",
            AbsSet { .. } => "absSet",
            NumSet { .. } => "numSet",
            StyleSet { .. } => "styleSet",
            DocSet { .. } => "docSet",
            MediaSet { .. } => "mediaSet",
            Notice { .. } => "notice",
        }
    }

    /// What a step would add, for the "dropped, here is your text" notice (O6): its text, each inline object (picture,
    /// equation, note mark, comment anchor...) as `[object]`, so a dropped object is told too.
    pub fn told(&self) -> String {
        let obj = |t: &str| t.replace(wordcraft_doc::para::OBJ, "[object]");
        match self {
            Step::TextIns { text, .. } => obj(text),
            Step::BlockIns { block, .. } | Step::BlockSet { block, .. } => block_told(block),
            Step::RowIns { data, .. } => cells_told(&data.cells),
            Step::ColIns { cells, .. } => cells_told(cells),
            _ => String::new(),
        }
    }

    /// The user text a step would add (letters only).
    pub fn text_carried(&self) -> String {
        match self {
            Step::TextIns { text, .. } => text.chars().filter(|c| *c != wordcraft_doc::para::OBJ).collect(),
            Step::BlockIns { block, .. } | Step::BlockSet { block, .. } => block_text(block),
            Step::RowIns { data, .. } => cells_text(&data.cells),
            Step::ColIns { cells, .. } => cells_text(cells),
            _ => String::new(),
        }
    }
}

fn cells_text(cells: &[Cell]) -> String {
    let parts: Vec<String> = cells.iter().flat_map(|c| c.blocks.iter().map(|b| block_text(b))).filter(|t| !t.is_empty()).collect();
    parts.join(" ")
}

fn cells_told(cells: &[Cell]) -> String {
    let parts: Vec<String> = cells.iter().flat_map(|c| c.blocks.iter().map(|b| block_told(b))).filter(|t| !t.is_empty()).collect();
    parts.join(" ")
}

/// A block's text with its objects as `[object]`.
pub fn block_told(b: &Block) -> String {
    match b {
        Block::Para(p) => p.text.replace(wordcraft_doc::para::OBJ, "[object]"),
        Block::Table(t) => {
            let parts: Vec<String> = t.rows.iter().map(|r| cells_told(&r.cells)).filter(|t| !t.is_empty()).collect();
            parts.join(" ")
        }
    }
}

/// The plain text of a block (tables: cell texts joined by spaces).
pub fn block_text(b: &Block) -> String {
    match b {
        Block::Para(p) => p.plain_text(),
        Block::Table(t) => {
            let parts: Vec<String> = t.rows.iter().map(|r| cells_text(&r.cells)).filter(|t| !t.is_empty()).collect();
            parts.join(" ")
        }
    }
}

// ---------------------------------------------------------------- codec

#[derive(Serialize)]
struct PayloadOut<'a> {
    v: u32,
    steps: &'a [Step],
}

#[derive(Deserialize)]
struct PayloadIn {
    v: u32,
    steps: Vec<Step>,
}

/// One group's payload (`steps.md` section 1): `{"v":1,"steps":[...]}`, one line of UTF-8 JSON.
pub fn encode(steps: &[Step]) -> Vec<u8> {
    // The model types serialise without failing (no maps with non-string keys at this level); an empty payload would be refused
    // by every reader, never applied wrongly.
    serde_json::to_vec(&PayloadOut { v: VERSION, steps }).unwrap_or_default()
}

/// Read a payload; a version this reader does not know, or malformed JSON, is an error.
pub fn decode(bytes: &[u8]) -> Result<Vec<Step>, String> {
    let p: PayloadIn = serde_json::from_slice(bytes).map_err(|e| format!("payload: {e}"))?;
    if p.v != VERSION {
        return Err(format!("payload: version {} (this reader knows {VERSION})", p.v));
    }
    if p.steps.is_empty() {
        return Err("payload: no steps".into());
    }
    // untrusted sizes: bounded work per group on every replica (a real group is far below these)
    if p.steps.len() > MAX_STEPS {
        return Err("payload: too many steps".into());
    }
    let runs: usize = p.steps.iter().map(|s| if let Step::TextIns { runs, .. } = s { runs.len() } else { 0 }).sum();
    if runs > MAX_STEPS {
        return Err("payload: too many runs".into());
    }
    Ok(p.steps)
}

/// Media bytes as standard base64 (RFC 4648, with padding), `null` for a removal.
mod b64 {
    use std::sync::Arc;

    use serde::{Deserialize, Deserializer, Serializer};

    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    pub fn enc(b: &[u8]) -> String {
        let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
        for c in b.chunks(3) {
            let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
            for k in 0..4 {
                if k <= c.len() {
                    s.push(A[((n >> (18 - 6 * k)) & 63) as usize] as char);
                } else {
                    s.push('=');
                }
            }
        }
        s
    }

    pub fn dec(s: &str) -> Option<Vec<u8>> {
        let s = s.as_bytes();
        if !s.len().is_multiple_of(4) {
            return None;
        }
        let val = |c: u8| A.iter().position(|x| *x == c).map(|v| v as u32);
        let mut out = Vec::with_capacity(s.len() / 4 * 3);
        for (i, q) in s.chunks(4).enumerate() {
            let last = i + 1 == s.len() / 4;
            let pad = q.iter().rev().take_while(|c| **c == b'=').count();
            if pad > 2 || (pad > 0 && !last) {
                return None;
            }
            let mut n = 0u32;
            for (k, c) in q.iter().enumerate() {
                let v = if k >= 4 - pad { 0 } else { val(*c)? };
                n |= v << (18 - 6 * k);
            }
            let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
            out.extend_from_slice(&bytes[..3 - pad]);
        }
        Some(out)
    }

    pub fn serialize<S: Serializer>(v: &Option<Arc<Vec<u8>>>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(b) => s.serialize_str(&enc(b)),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Arc<Vec<u8>>>, D::Error> {
        match Option::<String>::deserialize(d)? {
            Some(t) => dec(&t).map(|b| Some(Arc::new(b))).ok_or_else(|| serde::de::Error::custom("bad base64")),
            None => Ok(None),
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn round_trips_every_length() {
            for n in 0..70usize {
                let b: Vec<u8> = (0..n).map(|i| (i * 37 + 11) as u8).collect();
                assert_eq!(super::dec(&super::enc(&b)).as_deref(), Some(&b[..]), "{n}");
            }
            assert_eq!(super::enc(b"Man"), "TWFu");
            assert_eq!(super::enc(b"Ma"), "TWE=");
            assert!(super::dec("TW=u").is_none());
        }
    }
}
