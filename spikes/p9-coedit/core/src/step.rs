//! The step set (PLAN 5.1, as built in the spike).
//!
//! Paths are `wordcraft_doc::Path` index vectors: `[block]` in a story, `[block, row, cell, block]` in a table cell. A text
//! step's `p` is a paragraph path, a block step's `p` is the block's path (for an insert: the index it gets), a table step's
//! `p` is the table's path. Offsets are UTF-8 byte offsets in the paragraph text (objects are U+FFFC, 3 bytes).
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use wordcraft_doc::props::{CellProps, RowProps, TableProps};
use wordcraft_doc::{Block, Cell, CharProps, Comment, ControlWrap, InlineObject, Row, Run, SectionProps, StoryRef};

pub type P = Vec<u32>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum Step {
    /// Insert `text` at `off`; `runs` cover `text` exactly; `objs` are the objects of its U+FFFC, in order.
    TextIns { s: StoryRef, p: P, off: usize, text: String, runs: Vec<Run>, #[serde(default, skip_serializing_if = "Vec::is_empty")] objs: Vec<InlineObject> },
    TextDel { s: StoryRef, p: P, from: usize, to: usize },
    /// Formatting delta over `from..to`: serde fields of `CharProps` to set and to clear (never a closure, F5).
    TextFmt { s: StoryRef, p: P, from: usize, to: usize, set: Map<String, Value>, clear: Vec<String> },
    /// Whole formatting over `from..to` (fallback when no delta reproduces the target).
    TextProps { s: StoryRef, p: P, from: usize, to: usize, props: CharProps },
    /// Replace the object at `off` (an object edited in place: picture size, field result...).
    ObjSet { s: StoryRef, p: P, off: usize, obj: InlineObject },
    Split { s: StoryRef, p: P, off: usize },
    /// Join paragraph `p` with the next one; `at` = the length of `p` before the join (used only to map positions).
    Join { s: StoryRef, p: P, at: usize },
    ParaFmt { s: StoryRef, p: P, set: Map<String, Value>, clear: Vec<String> },
    ParaMark { s: StoryRef, p: P, mark: CharProps },
    ParaSect { s: StoryRef, p: P, sect: Option<Box<SectionProps>> },
    BlockIns { s: StoryRef, p: P, block: Arc<Block> },
    BlockDel { s: StoryRef, p: P },
    /// Replace a whole block: the coarse fallback (counted in the S0 coverage table).
    BlockSet { s: StoryRef, p: P, block: Arc<Block> },
    TableMeta { s: StoryRef, p: P, props: TableProps, grid: Vec<f32>, controls: ControlWrap },
    RowIns { s: StoryRef, p: P, row: usize, data: Row },
    RowDel { s: StoryRef, p: P, row: usize },
    RowMeta { s: StoryRef, p: P, row: usize, props: RowProps, controls: ControlWrap },
    /// Insert a column: `cells` has one cell per row at apply time (padded or cut if rows changed, deterministically).
    ColIns { s: StoryRef, p: P, col: usize, cells: Vec<Cell> },
    ColDel { s: StoryRef, p: P, col: usize },
    CellMeta { s: StoryRef, p: P, row: usize, col: usize, props: CellProps, controls: ControlWrap },
    /// Whole part (header, footer, note, comment text, text box): `None` removes it.
    PartSet { id: u32, part: Option<Box<wordcraft_doc::Part>> },
    CommentSet { id: u32, c: Option<Comment> },
    /// A whole document-level field (styles, numbering, settings, revisions...), by its serde name.
    DocSet { key: String, value: Value },
    /// Media / passthrough bytes by key (`pass` = passthrough map).
    MediaSet { pass: bool, key: String, bytes: Option<Arc<Vec<u8>>> },
    /// No effect on the model: this group's structural delete removes text its author had not seen (added by another
    /// user meanwhile); every editor that receives it shows the text (O6), so the typist is told.
    Notice { text: String },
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
            PartSet { .. } | CommentSet { .. } | DocSet { .. } | MediaSet { .. } | Notice { .. } => None,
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
            PartSet { .. } | CommentSet { .. } | DocSet { .. } | MediaSet { .. } | Notice { .. } => None,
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
            DocSet { .. } => "docSet",
            MediaSet { .. } => "mediaSet",
            Notice { .. } => "notice",
        }
    }

    /// The user text a step would add (for the "dropped, here is your text" notice, O6).
    pub fn text_carried(&self) -> String {
        match self {
            Step::TextIns { text, .. } => text.chars().filter(|c| *c != wordcraft_doc::para::OBJ).collect(),
            Step::BlockIns { block, .. } | Step::BlockSet { block, .. } => block_text(block),
            Step::RowIns { data, .. } => data.cells.iter().flat_map(|c| c.blocks.iter().map(|b| block_text(b))).collect::<Vec<_>>().join(" "),
            Step::ColIns { cells, .. } => cells.iter().flat_map(|c| c.blocks.iter().map(|b| block_text(b))).collect::<Vec<_>>().join(" "),
            _ => String::new(),
        }
    }
}

pub fn block_text(b: &Block) -> String {
    match b {
        Block::Para(p) => p.plain_text(),
        Block::Table(t) => t.rows.iter().flat_map(|r| r.cells.iter().flat_map(|c| c.blocks.iter().map(|b| block_text(b)))).collect::<Vec<_>>().join(" "),
    }
}
