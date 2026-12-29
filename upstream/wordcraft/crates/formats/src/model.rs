//! A small "flow" model every text format maps to and from: paragraphs with a kind (heading,
//! quote, code…), list membership, alignment and formatted inline spans; tables of cells holding
//! blocks. [`to_doc`] and [`from_doc`] convert between it and the full [`Document`].

use std::sync::Arc;

use wordcraft_doc::numbering::{AbstractNum, Level, ListKind, Num, Numbering, levels_for};
use wordcraft_doc::para::{Float, InlineObject, NoteKind, OBJ, PAGE_BREAK, Run, ShapeKind, Wrap};
use wordcraft_doc::props::{
    Border, BorderStyle, Borders, CellProps, CharProps, HeightRule, LineSpacing, NumRef, ParaProps, PropChange, RowProps, TabStop, TextColor,
    Underline, VAlign, VMerge, VertAlign,
};
use wordcraft_doc::resolve::{ResolvedChar, ResolvedPara};
use wordcraft_doc::section::NumFormat;
use wordcraft_doc::styles::{PartSet, Style, StyleKind, TablePart, TableStyleProps};
use wordcraft_doc::{Align, Block, Blocks, Document, Paragraph, PartKind, Revision, RevisionKind, Rgb, Table, TextBody, para_block};

/// Most header and footer text written for all sections together, bytes: many sections can share
/// one long header.
pub const MAX_STORY_TEXT: usize = 64 << 20;
/// Font used for code spans and code blocks.
pub const MONO_FONT: &str = "Courier New";
/// Style id of code-block paragraphs.
pub const CODE_STYLE: &str = "Code";
/// Nesting limit for tables in tables (hostile input).
pub const MAX_DEPTH: usize = 8;

/// Character formatting the text formats can express.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fmt {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub code: bool,
    pub sup: bool,
    pub sub: bool,
    pub link: Option<String>,
    pub color: Option<Rgb>,
    /// Points.
    pub size: Option<f32>,
    pub font: Option<String>,
    /// Background (highlight / shading).
    pub background: Option<Rgb>,
    pub metrics: Metrics,
    /// Tracked insertion of this text (formats that keep revisions: RTF).
    pub ins: Option<RevMark>,
    /// Tracked deletion of this text. Only [`from_doc_tracked`] keeps deleted text in a flow.
    pub del: Option<RevMark>,
    /// Tracked formatting change of this text: who made it and the formatting before it (only
    /// [`from_doc_tracked`] and formats that keep revisions set it).
    pub fmt_change: Option<Box<FmtChange<Fmt>>>,
}

/// The width and height of text, where it's set.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Metrics {
    /// Space added between characters, points.
    pub spacing: Option<f32>,
    /// Character width, percent.
    pub scale: Option<f32>,
    /// Raised (+) or lowered (-), points.
    pub position: Option<f32>,
    /// The smallest size that is kerned, points; 0 = none.
    pub kern: Option<f32>,
}

impl Metrics {
    /// Text with none of it.
    pub const OFF: Metrics = Metrics { spacing: Some(0.0), scale: Some(100.0), position: Some(0.0), kern: Some(0.0) };

    /// What is set, else `base`'s.
    pub fn or(self, base: Metrics) -> Metrics {
        Metrics {
            spacing: self.spacing.or(base.spacing),
            scale: self.scale.or(base.scale),
            position: self.position.or(base.position),
            kern: self.kern.or(base.kern),
        }
    }

    /// What is set and differs from `base`.
    pub fn over(self, base: Metrics) -> Metrics {
        Metrics {
            spacing: self.spacing.filter(|_| self.spacing != base.spacing),
            scale: self.scale.filter(|_| self.scale != base.scale),
            position: self.position.filter(|_| self.position != base.position),
            kern: self.kern.filter(|_| self.kern != base.kern),
        }
    }
}

/// A tracked formatting change in a flow: who made it, and the formatting before it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FmtChange<T> {
    pub mark: RevMark,
    pub old: T,
}

/// Who made a tracked change and when (ISO 8601; empty = unknown).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct RevMark {
    pub author: String,
    pub date: String,
    /// The source's identity of the change, when it has one (an ODT changed region; the
    /// revision index in [`from_doc_tracked`]): marks with different ids stay separate
    /// revisions. `None` (RTF) = one revision per kind, author and date.
    pub id: Option<u32>,
}

/// An embedded picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Img {
    pub data: Arc<Vec<u8>>,
    /// File extension (`png`, `jpeg`…).
    pub ext: String,
    /// Display size, points.
    pub w: f32,
    pub h: f32,
    pub alt: String,
    /// What is cut off at the left, top, right and bottom, as parts of the whole picture; below zero
    /// there is blank room.
    pub crop: [f32; 4],
}

impl Img {
    /// The size the whole picture has when what is left of it is `w` × `h`.
    pub fn whole(&self) -> (f32, f32) {
        let [l, t, r, b] = self.crop;
        (self.w / (1.0 - l - r), self.h / (1.0 - t - b))
    }

    /// The picture with what is cut off gone, for formats that can't hide it.
    // shortcut: blank room around it is left out and a metafile stays whole; both need a drawn picture.
    pub fn cut(&self) -> std::borrow::Cow<'_, Img> {
        let cut = || {
            let whole = decode_bounded(&self.data)?;
            let [l, t, r, b] = self.crop.map(|v| v.max(0.0));
            let (w, h) = (whole.width() as f32, whole.height() as f32);
            let px = |v: f32| v.round().max(0.0) as u32;
            let part = whole.crop_imm(px(l * w), px(t * h), px((1.0 - l - r) * w).max(1), px((1.0 - t - b) * h).max(1));
            let mut data = Vec::new();
            part.write_to(&mut std::io::Cursor::new(&mut data), image::ImageFormat::Png).ok()?;
            Some(Img { data: Arc::new(data), ext: "png".into(), crop: [0.0; 4], ..self.clone() })
        };
        match (self.crop != [0.0; 4]).then(cut).flatten() {
            Some(i) => std::borrow::Cow::Owned(i),
            None => std::borrow::Cow::Borrowed(self),
        }
    }
}

/// A crop that leaves some of the picture; any other is none.
pub fn sane_crop(c: [f32; 4]) -> [f32; 4] {
    let ok = c.iter().all(|v| v.is_finite() && v.abs() <= 100.0) && c[0] + c[2] < 0.999 && c[1] + c[3] < 0.999;
    if ok { c } else { [0.0; 4] }
}

/// Something drawn: a shape, a text box, a group, or a picture placed beside the text. Only formats
/// that can place it get one ([`from_doc_tracked`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Drawing {
    /// Points.
    pub w: f32,
    pub h: f32,
    pub float: Float,
    pub what: Drawn,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Drawn {
    Picture(Img),
    Shape(Shape),
    /// Its members and their places in a `w` × `h` space that is stretched over the group.
    Group {
        w: f32,
        h: f32,
        children: Vec<(f32, f32, Drawing)>,
    },
}

impl Drawing {
    /// Its size, and what is in it, times `sx` and `sy`.
    pub fn stretch(&mut self, sx: f32, sy: f32) {
        self.w *= sx;
        self.h *= sy;
        if let Drawn::Group { w, h, children } = &mut self.what {
            *w *= sx;
            *h *= sy;
            for (x, y, c) in children {
                *x *= sx;
                *y *= sy;
                c.stretch(sx, sy);
            }
        }
    }

    /// The text in it, a group's members' in order.
    fn texts<'a>(&'a self, out: &mut Vec<&'a [FBlock]>) {
        match &self.what {
            Drawn::Shape(s) => out.extend(s.text.as_deref()),
            Drawn::Group { children, .. } => children.iter().for_each(|(_, _, c)| c.texts(out)),
            Drawn::Picture(_) => {}
        }
    }
}

/// `blocks` for a text box, which has no text boxes in it: the text of those there follows the
/// paragraph they were in.
fn spill(blocks: &[FBlock]) -> Vec<FBlock> {
    let mut out = Vec::new();
    for b in blocks {
        out.push(b.clone());
        if let FBlock::Para(p) = b {
            let mut texts = Vec::new();
            for i in &p.inlines {
                if let Inline::Drawing(d) = i {
                    d.texts(&mut texts);
                }
            }
            for t in texts {
                out.extend(spill(t));
            }
        }
    }
    out
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shape {
    pub kind: ShapeKind,
    pub fill: Option<Rgb>,
    pub stroke: Option<Rgb>,
    /// Points.
    pub stroke_width: f32,
    /// See [`wordcraft_doc::connector::ShapeExtra::corner`].
    pub corner: Option<u32>,
    /// Arrowheads at a line's start and end.
    pub arrows: (bool, bool),
    pub body: TextBody,
    /// Its text, if it is one that has text.
    pub text: Option<Vec<FBlock>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Inline {
    Text(String, Fmt),
    Image(Img),
    /// A bookmark (link target).
    Anchor(String),
    Drawing(Box<Drawing>),
    /// A chart or diagram known here only by its alt text: written where alt text has a place
    /// (an HTML or Markdown image), left out of editable formats so it never turns into body text.
    Figure(String),
    /// An equation in the linear format WordCraft keeps them in (`x=(-b±√(b^2-4ac))/2a`). Formats
    /// without equations write `linear` as text.
    Equation {
        linear: String,
        display: bool,
    },
    /// A number worked out where it stands. This and what follows come only from
    /// [`from_doc_tracked`] and from the readers of formats that have them.
    Auto(Auto, Fmt),
    /// A footnote or endnote, at its reference.
    Note(Box<Note>, Fmt),
    /// Where the text of a comment (by its id in [`Flow::comments`]) starts and ends; one without
    /// the other is a comment on that point.
    CommentStart(u32),
    CommentEnd(u32),
}

impl Inline {
    /// The formatting of text and of what shows as text.
    pub fn fmt(&self) -> Option<&Fmt> {
        match self {
            Inline::Text(_, f) | Inline::Auto(_, f) | Inline::Note(_, f) => Some(f),
            _ => None,
        }
    }
    pub fn fmt_mut(&mut self) -> Option<&mut Fmt> {
        match self {
            Inline::Text(_, f) | Inline::Auto(_, f) | Inline::Note(_, f) => Some(f),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Auto {
    Page,
    Pages,
    /// The number of the note whose text it is in.
    Note,
}

impl Auto {
    /// The page number a field code gives, if it is one of these.
    pub fn of_field(instr: &str) -> Option<Auto> {
        let name = instr.split_whitespace().next()?;
        if name.eq_ignore_ascii_case("PAGE") { Some(Auto::Page) } else { name.eq_ignore_ascii_case("NUMPAGES").then_some(Auto::Pages) }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Note {
    pub endnote: bool,
    /// Its own mark; empty = numbered.
    pub mark: String,
    pub blocks: Vec<FBlock>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Comment {
    pub author: String,
    pub initials: String,
    pub date: String,
    pub blocks: Vec<FBlock>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Normal,
    /// 1..=6.
    Heading(u8),
    Title,
    Quote,
    /// One line of a code block.
    Code,
    /// A horizontal rule (empty paragraph with a bottom border).
    Rule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListInfo {
    pub ordered: bool,
    /// 0-based nesting level (0..=8).
    pub level: u8,
    /// Number of the first item of an ordered list (1 unless the source says otherwise).
    pub start: u32,
    /// The list in [`Flow::numbering`] this is an item of; 0 = none is known, and consecutive items
    /// make one list.
    pub num: u32,
}

/// Paragraph spacing and indents (points) that a source states on the paragraph itself (RTF, ODT);
/// left out, they come from the style. [`from_doc_tracked`] gives all of them, as resolved.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spacing {
    pub before: Option<f32>,
    pub after: Option<f32>,
    /// The space before and after is a web page's: none at the top of a page or cell.
    pub auto: [Option<bool>; 2],
    pub line: Option<LineSpacing>,
    pub left: Option<f32>,
    pub right: Option<f32>,
    /// First-line indent; negative = hanging.
    pub first: Option<f32>,
    /// No space between paragraphs of the same style.
    pub contextual: Option<bool>,
    /// No single first or last line on a page of its own.
    pub widow: Option<bool>,
    /// All lines on one page.
    pub keep_lines: Option<bool>,
}

impl Spacing {
    /// What `self` leaves out, from `base`.
    pub fn or(self, base: Spacing) -> Spacing {
        Spacing {
            before: self.before.or(base.before),
            after: self.after.or(base.after),
            auto: [self.auto[0].or(base.auto[0]), self.auto[1].or(base.auto[1])],
            line: self.line.or(base.line),
            left: self.left.or(base.left),
            right: self.right.or(base.right),
            first: self.first.or(base.first),
            contextual: self.contextual.or(base.contextual),
            widow: self.widow.or(base.widow),
            keep_lines: self.keep_lines.or(base.keep_lines),
        }
    }

    /// What `self` has that `base` doesn't.
    pub fn over(self, base: &Spacing) -> Spacing {
        Spacing {
            before: self.before.filter(|_| self.before != base.before),
            after: self.after.filter(|_| self.after != base.after),
            auto: [0, 1].map(|k| self.auto[k].filter(|_| self.auto[k] != base.auto[k])),
            line: self.line.filter(|_| self.line != base.line),
            left: self.left.filter(|_| self.left != base.left),
            right: self.right.filter(|_| self.right != base.right),
            first: self.first.filter(|_| self.first != base.first),
            contextual: self.contextual.filter(|_| self.contextual != base.contextual),
            widow: self.widow.filter(|_| self.widow != base.widow),
            keep_lines: self.keep_lines.filter(|_| self.keep_lines != base.keep_lines),
        }
    }
}

/// How a paragraph style looks: what a paragraph of its kind has without formatting of its own.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    pub fmt: Fmt,
    pub align: Option<Align>,
    pub spacing: Spacing,
    pub keep_next: bool,
}

/// The looks of the document's own styles, by paragraph kind ([`Kind::Normal`] too).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Looks(pub Vec<(Kind, Look)>);

impl Looks {
    /// The look of `kind`, else of normal text.
    pub fn of(&self, kind: Kind) -> Look {
        let get = |k: Kind| self.0.iter().find(|(x, _)| *x == k).map(|(_, l)| l.clone());
        get(kind).or_else(|| get(Kind::Normal)).unwrap_or_default()
    }
}

/// The paragraph kinds that have a style, with the style's id.
pub const STYLED: [(Kind, &str); 9] = [
    (Kind::Heading(1), "Heading1"),
    (Kind::Heading(2), "Heading2"),
    (Kind::Heading(3), "Heading3"),
    (Kind::Heading(4), "Heading4"),
    (Kind::Heading(5), "Heading5"),
    (Kind::Heading(6), "Heading6"),
    (Kind::Title, "Title"),
    (Kind::Quote, "Quote"),
    (Kind::Code, CODE_STYLE),
];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Para {
    pub kind: Kind,
    pub list: Option<ListInfo>,
    pub align: Option<Align>,
    pub page_break: bool,
    /// Keep the paragraph on the same page as the next one (ODT `fo:keep-with-next`).
    pub keep_next: bool,
    pub inlines: Vec<Inline>,
    pub spacing: Spacing,
    /// Tab stops, from the text column's left edge.
    pub tabs: Vec<TabStop>,
    /// Formatting of the paragraph mark, which gives an empty paragraph its height and a list
    /// label its look.
    pub mark: Option<Box<Fmt>>,
    /// Borders the source puts on the paragraph itself (RTF `\brdrb`…).
    pub borders: Option<wordcraft_doc::props::Borders>,
    /// The section this paragraph ends (RTF `\sect`), as the document's last paragraph of it.
    pub section: Option<Box<wordcraft_doc::SectionProps>>,
    /// Tracked insertion of the paragraph mark.
    pub mark_ins: Option<Box<RevMark>>,
    /// Tracked deletion of the paragraph mark (only [`from_doc_tracked`] and formats that keep
    /// revisions set it).
    pub mark_del: Option<Box<RevMark>>,
    /// Tracked formatting change of the paragraph: the paragraph's formatting before it (kind,
    /// list, alignment, page break, spacing and borders of `old`; its inlines are unused).
    pub fmt_change: Option<Box<FmtChange<Para>>>,
}

impl Para {
    pub fn new(kind: Kind) -> Para {
        Para { kind, ..Default::default() }
    }
    /// Append text, merging with the previous span when the formatting matches.
    pub fn push_text(&mut self, s: &str, f: &Fmt) {
        if s.is_empty() {
            return;
        }
        if let Some(Inline::Text(t, pf)) = self.inlines.last_mut()
            && pf == f
        {
            t.push_str(s);
            return;
        }
        self.inlines.push(Inline::Text(s.to_string(), f.clone()));
    }
    /// The plain text (images and anchors left out; equations as their linear text).
    pub fn text(&self) -> String {
        let mut s = String::new();
        for i in &self.inlines {
            match i {
                Inline::Text(t, _) | Inline::Equation { linear: t, .. } => s.push_str(t),
                _ => {}
            }
        }
        s
    }
    /// [`Self::text`] as it reads on screen: text set in a symbol font (Symbol, Wingdings…) as
    /// its Unicode equivalents ([`wordcraft_doc::symbol_fonts`]), for plain-text export.
    pub fn shown_text(&self) -> String {
        let mut s = String::new();
        for i in &self.inlines {
            match i {
                Inline::Text(t, f) => match f.font.as_deref() {
                    Some(font) if wordcraft_doc::symbol_fonts::is_symbol_font(font) => s.push_str(&wordcraft_doc::symbol_fonts::map_text(font, t)),
                    _ => s.push_str(t),
                },
                Inline::Equation { linear: t, .. } => s.push_str(t),
                _ => {}
            }
        }
        s
    }
    pub fn is_empty(&self) -> bool {
        self.inlines.iter().all(|i| matches!(i, Inline::Text(t, _) if t.is_empty()))
    }

    /// Remove whitespace at the very start and end of the paragraph's text.
    pub fn trim(&mut self) {
        const WS: &[char] = &[' ', '\t', '\r', '\n'];
        self.trim_with(WS, WS);
    }

    /// Remove the characters in `start` from the start of the paragraph's text and those in
    /// `end` from its end.
    pub fn trim_with(&mut self, start: &[char], end: &[char]) {
        while let Some(Inline::Text(t, _)) = self.inlines.first_mut() {
            let n = t.trim_start_matches(start).len();
            let cut = t.len() - n;
            t.replace_range(..cut, "");
            if t.is_empty() {
                self.inlines.remove(0);
            } else {
                break;
            }
        }
        while let Some(Inline::Text(t, _)) = self.inlines.last_mut() {
            let n = t.trim_end_matches(end).len();
            t.truncate(n);
            if t.is_empty() {
                self.inlines.pop();
            } else {
                break;
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub blocks: Vec<FBlock>,
    pub colspan: u32,
    /// Rows this cell spans (export information; `covered` cells below carry the merge).
    pub rowspan: u32,
    /// Continuation of a vertical merge from the cell above.
    pub covered: bool,
    pub header: bool,
    pub shading: Option<Rgb>,
    /// The cell's own borders (RTF `\clbrdr…`), drawn whatever the table's style.
    pub borders: Option<wordcraft_doc::props::Borders>,
    pub valign: Option<VAlign>,
    /// The cell's own margins (top, left, bottom, right), points; `None` = the table's.
    pub margins: Option<[f32; 4]>,
    /// The width the source gives the cell, for a table with [`FTable::fit`].
    pub width: Option<Width>,
}

/// A preferred width: points, or a percentage of the table (of a table: of the room it has).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Width {
    Points(f32),
    Percent(f32),
}

impl Width {
    /// As a document's properties have it: points and percentage.
    fn props(w: Option<Width>) -> (Option<f32>, Option<f32>) {
        match w {
            Some(Width::Points(v)) => (Some(v), None),
            Some(Width::Percent(v)) => (None, Some(v)),
            None => (None, None),
        }
    }
}

impl Default for Cell {
    fn default() -> Self {
        Cell {
            blocks: Vec::new(),
            colspan: 1,
            rowspan: 1,
            covered: false,
            header: false,
            shading: None,
            borders: None,
            valign: None,
            margins: None,
            width: None,
        }
    }
}

impl Cell {
    /// Text of the cell: paragraphs joined by `\n`.
    pub fn text(&self) -> String {
        let mut v = Vec::new();
        for b in &self.blocks {
            match b {
                FBlock::Para(p) => v.push(p.text()),
                FBlock::Table(t) => v.push(t.rows.iter().flat_map(|r| r.iter().map(Cell::text)).collect::<Vec<_>>().join(" ")),
            }
        }
        v.join("\n")
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FTable {
    pub rows: Vec<Vec<Cell>>,
    /// Grid column widths in points (empty = equal widths).
    pub widths: Vec<f32>,
    /// The source table had no borders (HTML default); the document table gets no grid style.
    pub borderless: bool,
    /// The table's own borders.
    pub borders: Option<wordcraft_doc::props::Borders>,
    /// Half the space between its cells, points; `None` for cells that share their borders.
    pub cell_spacing: Option<f32>,
    /// The table's left edge from the margin, points.
    pub indent: Option<f32>,
    pub align: Option<Align>,
    /// Default cell margins (top, left, bottom, right), points.
    pub margins: Option<[f32; 4]>,
    /// Each row's height, points (`true` = exactly, else at least).
    pub heights: Vec<Option<(f32, bool)>>,
    /// Where a floating table sits.
    pub float: Option<wordcraft_doc::props::TableFloat>,
    /// Whether the columns grow with their content; `None` when the source doesn't say.
    pub autofit: Option<bool>,
    /// The table's own width.
    pub width: Option<Width>,
    /// The columns are for the layout to size: cells have the widths they give, if any.
    pub fit: bool,
}

impl FTable {
    pub fn cols(&self) -> usize {
        self.rows.iter().map(|r| r.iter().map(|c| c.colspan.clamp(1, 63) as usize).sum::<usize>()).max().unwrap_or(0)
    }
    /// After an importer that gives `rowspan` but no placeholder cells (HTML): insert covered
    /// cells into the rows below each spanning cell.
    pub fn insert_covered(&mut self) {
        // Each spanning cell touches up to `rowspan - 1` rows below it; a table of many rows each
        // carrying a large rowspan would otherwise be O(rows × rowspan) covered cells, each of
        // which becomes a document cell downstream. Cap the total touched so a small file can't
        // multiply into a huge table, whatever the rowspans claim.
        const MAX_COVERED_WORK: usize = 1 << 17;
        let mut work = 0usize;
        let nrows = self.rows.len();
        for r in 0..nrows {
            let mut g = 0usize;
            let mut ci = 0usize;
            while let Some(c) = self.rows.get(r).and_then(|row| row.get(ci)) {
                let (span, rs, covered) = (c.colspan.clamp(1, 63) as usize, c.rowspan.clamp(1, 1000) as usize, c.covered);
                if rs > 1 && !covered {
                    for k in 1..rs {
                        work += 1;
                        if work > MAX_COVERED_WORK {
                            return;
                        }
                        let Some(row) = self.rows.get_mut(r + k) else { break };
                        // Find the index in that row at grid column `g`.
                        let mut x = 0usize;
                        let mut at = row.len();
                        for (i, cc) in row.iter().enumerate() {
                            if x >= g {
                                at = i;
                                break;
                            }
                            x += cc.colspan.clamp(1, 63) as usize;
                        }
                        if row.len() < 64 {
                            row.insert(at, Cell { colspan: span as u32, covered: true, ..Default::default() });
                        }
                    }
                }
                g += span;
                ci += 1;
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum FBlock {
    Para(Para),
    Table(FTable),
}

/// Document properties carried by the text formats.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meta {
    pub title: String,
    pub author: String,
    pub subject: String,
    pub keywords: String,
    pub description: String,
    pub created: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flow {
    pub blocks: Vec<FBlock>,
    pub meta: Meta,
    /// How the document's styles look, which the paragraphs and runs differ from: given by
    /// [`from_doc_tracked`], and by the readers of formats with styles of their own.
    pub looks: Looks,
    pub comments: std::collections::BTreeMap<u32, Comment>,
    /// The lists [`ListInfo::num`] names.
    pub numbering: Numbering,
}

/// `inlines` with equations as their linear text (default formatting), for formats that have no
/// equations.
pub fn equations_as_text(inlines: &[Inline]) -> std::borrow::Cow<'_, [Inline]> {
    if !inlines.iter().any(|i| matches!(i, Inline::Equation { .. })) {
        return std::borrow::Cow::Borrowed(inlines);
    }
    let mut p = Para::default();
    for i in inlines {
        match i {
            Inline::Equation { linear, .. } => p.push_text(linear, &Fmt::default()),
            Inline::Text(t, f) => p.push_text(t, f),
            other => p.inlines.push(other.clone()),
        }
    }
    std::borrow::Cow::Owned(p.inlines)
}

// ---------------------------------------------------------------------------------------------
// Flow → Document

/// Text with characters the model reserves (U+FFFC) and stray controls removed.
pub fn clean_text(s: &str) -> String {
    s.chars().filter(|c| *c != OBJ && (!c.is_control() || matches!(c, '\t' | '\n' | '\u{000C}' | '\u{000E}'))).collect()
}

pub fn char_props(f: &Fmt) -> CharProps {
    let on = |b: bool| if b { Some(true) } else { None };
    CharProps {
        bold: on(f.bold),
        italic: on(f.italic),
        underline: if f.underline { Some(Underline::Single) } else { None },
        strike: on(f.strike),
        vert_align: if f.sup {
            Some(VertAlign::Superscript)
        } else if f.sub {
            Some(VertAlign::Subscript)
        } else {
            None
        },
        link: f.link.clone().filter(|l| !l.is_empty()),
        color: f.color.map(TextColor::Rgb),
        size: f.size.filter(|s| s.is_finite() && *s >= 1.0 && *s <= 1638.0),
        font: if f.code { Some(MONO_FONT.to_string()) } else { f.font.clone().filter(|s| !s.is_empty()) },
        shading: f.background,
        spacing: f.metrics.spacing,
        scale: f.metrics.scale,
        position: f.metrics.position,
        kern: f.metrics.kern,
        ..Default::default()
    }
}

fn code_style() -> Style {
    Style {
        id: CODE_STYLE.into(),
        name: CODE_STYLE.into(),
        kind: StyleKind::Paragraph,
        based_on: Some("Normal".into()),
        para: ParaProps { space_after: Some(0.0), space_before: Some(0.0), line_spacing: Some(Default::default()), ..Default::default() },
        chr: CharProps { font: Some(MONO_FONT.into()), size: Some(10.0), ..Default::default() },
        quick: false,
        ..Default::default()
    }
}

fn rule_borders() -> Borders {
    Borders { bottom: Some(Border { style: BorderStyle::Single, width: 0.75, color: Some(Rgb(0xA0, 0xA0, 0xA0)), space: 1.0 }), ..Default::default() }
}

/// Append text (without object characters) or one inline object to the end of `p`.
fn append(p: &mut Paragraph, text: &str, props: &CharProps, obj: Option<InlineObject>) {
    let text: std::borrow::Cow<str> = if text.contains(OBJ) { text.chars().filter(|c| *c != OBJ).collect::<String>().into() } else { text.into() };
    let piece = match obj {
        Some(o) => {
            p.objects.push(o);
            OBJ.to_string()
        }
        None => text.into_owned(),
    };
    if piece.is_empty() {
        return;
    }
    p.text.push_str(&piece);
    match p.runs.last_mut() {
        Some(last) if last.props == *props => last.len += piece.len(),
        _ => p.runs.push(Run { len: piece.len(), props: props.clone() }),
    }
}

/// The paragraph properties of a flow paragraph (its list as instance `list_num`, when given).
fn para_props(p: &Para, list_num: Option<u32>) -> ParaProps {
    let mut out = ParaProps {
        style: match p.kind {
            Kind::Heading(n) => Some(format!("Heading{}", n.clamp(1, 6))),
            Kind::Title => Some("Title".into()),
            Kind::Quote => Some("Quote".into()),
            Kind::Code => Some(CODE_STYLE.into()),
            Kind::Rule | Kind::Normal => None,
        },
        ..Default::default()
    };
    if p.kind == Kind::Rule {
        out.borders = Some(rule_borders());
    } else if p.borders.is_some() {
        out.borders = p.borders;
    }
    if let (Some(li), Some(num)) = (p.list, list_num) {
        if out.style.is_none() {
            out.style = Some("ListParagraph".into());
        }
        out.numbering = Some(NumRef { num, level: li.level.min(8) });
    }
    out.align = p.align;
    let sp = p.spacing;
    out.space_before = sp.before;
    out.space_after = sp.after;
    [out.space_before_auto, out.space_after_auto] = sp.auto;
    out.line_spacing = sp.line;
    out.indent_left = sp.left;
    out.indent_right = sp.right;
    out.indent_first = sp.first;
    out.contextual_spacing = sp.contextual;
    out.widow_control = sp.widow;
    out.keep_lines = sp.keep_lines;
    if !p.tabs.is_empty() {
        out.tabs = Some(p.tabs.clone());
    }
    if p.page_break {
        out.page_break_before = Some(true);
    }
    out
}

struct Builder<'a> {
    doc: &'a mut Document,
    /// Revisions already in `doc` by (kind, author, date), so each change is added once.
    revs: std::collections::HashMap<(u8, RevMark), u32>,
    /// Comments whose start and whose end the content has.
    started: std::collections::HashSet<u32>,
    ended: std::collections::HashSet<u32>,
    /// The note whose text is being made.
    note: Option<InlineObject>,
    /// The text of a box is being made.
    in_box: bool,
}

fn rev_key(kind: RevisionKind) -> u8 {
    match kind {
        RevisionKind::Insert => 0,
        RevisionKind::Delete => 1,
        RevisionKind::Format => 2,
    }
}

impl<'a> Builder<'a> {
    fn new(doc: &'a mut Document) -> Builder<'a> {
        let mut revs = std::collections::HashMap::new();
        for (i, r) in doc.revisions.ids() {
            if r.move_name.is_none() {
                let mark = RevMark { author: r.author.clone(), date: r.date.clone(), id: None };
                revs.entry((rev_key(r.kind), mark)).or_insert(i);
            }
        }
        Builder { doc, revs, started: Default::default(), ended: Default::default(), note: None, in_box: false }
    }

    /// [`Builder::blocks`] of a whole story.
    fn story(mut self, blocks: &[FBlock]) -> Blocks {
        self.comment_marks(blocks);
        self.blocks(blocks, 0)
    }

    fn comment_marks(&mut self, blocks: &[FBlock]) {
        for b in blocks {
            match b {
                FBlock::Para(p) => {
                    for i in &p.inlines {
                        match i {
                            Inline::CommentStart(id) => _ = self.started.insert(*id),
                            Inline::CommentEnd(id) => _ = self.ended.insert(*id),
                            _ => {}
                        }
                    }
                }
                FBlock::Table(t) => t.rows.iter().flatten().for_each(|c| self.comment_marks(&c.blocks)),
            }
        }
    }

    /// A note with its text as a part of the document, as the object that refers to it.
    fn note(&mut self, n: &Note) -> Option<InlineObject> {
        // A note's text has no notes.
        if self.note.is_some() {
            return None;
        }
        let (kind, part) = if n.endnote { (NoteKind::Endnote, PartKind::Endnote) } else { (NoteKind::Footnote, PartKind::Footnote) };
        let id = self.doc.try_add_part(part, Blocks::new()).ok()?;
        let obj = InlineObject::NoteRef { kind, id, custom: clean_text(&n.mark) };
        self.note = Some(obj.clone());
        let blocks = self.blocks(&n.blocks, 0);
        self.note = None;
        if let Some(p) = self.doc.parts.get_mut(&id).filter(|_| !blocks.is_empty()) {
            p.blocks = blocks;
        }
        Some(obj)
    }

    fn drawing(&mut self, d: &Drawing) -> Option<InlineObject> {
        let size = |v: f32, least: f32| finite_or(v, 72.0).clamp(least, 1584.0);
        let mut float = d.float.clone();
        for v in [&mut float.x, &mut float.y, &mut float.dist, &mut float.dist_top, &mut float.dist_bottom, &mut float.rot] {
            *v = finite_or(*v, 0.0).clamp(-3168.0, 3168.0);
        }
        Some(match &d.what {
            Drawn::Picture(img) => {
                let media = self.doc.add_media(img.data.to_vec(), &img.ext);
                InlineObject::Image { media, w: size(d.w, 1.0), h: size(d.h, 1.0), alt: img.alt.clone(), float, crop: img.crop, ole: None }
            }
            // The text of what is drawn in a box is in the box's own ([`spill`]).
            _ if self.in_box => return None,
            Drawn::Shape(s) => {
                let story = s.text.as_ref().and_then(|blocks| {
                    let id = self.doc.try_add_part(PartKind::TextBox, Blocks::new()).ok()?;
                    self.in_box = true;
                    let blocks = self.blocks(&spill(blocks), 0);
                    self.in_box = false;
                    let part = self.doc.parts.get_mut(&id)?;
                    part.body = s.body;
                    if !blocks.is_empty() {
                        part.blocks = blocks;
                    }
                    Some(id)
                });
                let extra =
                    wordcraft_doc::connector::ShapeExtra { arrow_start: s.arrows.0, arrow_end: s.arrows.1, corner: s.corner, ..Default::default() };
                InlineObject::Shape {
                    kind: s.kind,
                    w: size(d.w, 0.0),
                    h: size(d.h, 0.0),
                    fill: s.fill,
                    stroke: s.stroke,
                    stroke_width: finite_or(s.stroke_width, 0.75).clamp(0.0, 1584.0),
                    float,
                    story,
                    freeform: None,
                    effects: Default::default(),
                    extra,
                }
            }
            Drawn::Group { w, h, children } => InlineObject::Group {
                w: size(d.w, 1.0),
                h: size(d.h, 1.0),
                float,
                ch_w: size(*w, 1.0),
                ch_h: size(*h, 1.0),
                children: children
                    .iter()
                    .take(wordcraft_doc::para::MAX_GROUP_CHILDREN)
                    .filter_map(|(x, y, c)| {
                        Some(wordcraft_doc::para::GroupChild { x: finite_or(*x, 0.0), y: finite_or(*y, 0.0), obj: self.drawing(c)? })
                    })
                    .collect(),
                canvas: None,
            },
        })
    }

    /// The document revision for a tracked change, added the first time it is seen.
    fn revision(&mut self, kind: RevisionKind, m: &RevMark) -> u32 {
        let key = (rev_key(kind), m.clone());
        if let Some(i) = self.revs.get(&key) {
            return *i;
        }
        let i = self.doc.revisions.push(Revision::new(kind, m.author.clone(), m.date.clone()));
        self.revs.insert(key, i);
        i
    }

    fn para(&mut self, p: &Para, list_num: Option<u32>) -> Paragraph {
        let mut out = Paragraph::new();
        out.props = para_props(p, list_num);
        if let Some(c) = &p.fmt_change {
            // A list item stays in its list instance (only its level may differ); an old list on a
            // paragraph that is no list now gets an instance of its own, so Reject can restore it.
            // The same goes for an item whose list kind changed (numbered to bulleted or back).
            let old_num = match (c.old.list, p.list, list_num) {
                (Some(old), ..) if self.doc.numbering.num(old.num).is_some() => Some(old.num),
                (Some(old), Some(now), Some(num)) if old.ordered == now.ordered => Some(num),
                (Some(old), _, _) => Some(self.new_list(&[old])),
                _ => None,
            };
            let old = para_props(&c.old, old_num);
            out.props.fmt_change = PropChange::boxed(self.revision(RevisionKind::Format, &c.mark), old);
        }
        if p.keep_next {
            out.props.keep_next = Some(true);
        }
        out.section.clone_from(&p.section);
        // Inlines are appended in order, so build the runs directly: inserting each one through
        // `Paragraph::insert_text` rescans every earlier run and is quadratic in their number.
        for i in &p.inlines {
            match i {
                Inline::Text(t, f) => {
                    let t = clean_text(t);
                    let mut cp = char_props(f);
                    cp.ins = f.ins.as_ref().map(|m| self.revision(RevisionKind::Insert, m));
                    cp.del = f.del.as_ref().map(|m| self.revision(RevisionKind::Delete, m));
                    if let Some(c) = &f.fmt_change {
                        cp.fmt_change = PropChange::boxed(self.revision(RevisionKind::Format, &c.mark), char_props(&c.old));
                    }
                    if p.kind == Kind::Code {
                        // Code's font comes from its style, before a change as after it.
                        if cp.font.as_deref() == Some(MONO_FONT) {
                            cp.font = None;
                        }
                        if let Some(c) = cp.fmt_change.as_deref_mut()
                            && c.old.font.as_deref() == Some(MONO_FONT)
                        {
                            c.old.font = None;
                        }
                    }
                    append(&mut out, &t, &cp, None);
                }
                Inline::Image(img) => {
                    let key = self.doc.add_media(img.data.to_vec(), &img.ext);
                    let (w, h) = (finite_or(img.w, 72.0).clamp(1.0, 1584.0), finite_or(img.h, 72.0).clamp(1.0, 1584.0));
                    let obj = InlineObject::Image { media: key, w, h, alt: img.alt.clone(), float: Default::default(), crop: img.crop, ole: None };
                    append(&mut out, "", &CharProps::default(), Some(obj));
                }
                Inline::Anchor(name) => {
                    append(&mut out, "", &CharProps::default(), Some(InlineObject::BookmarkStart { name: name.clone() }));
                    append(&mut out, "", &CharProps::default(), Some(InlineObject::BookmarkEnd { name: name.clone() }));
                }
                Inline::Figure(_) => {}
                Inline::Drawing(d) => {
                    if let Some(obj) = self.drawing(d) {
                        append(&mut out, "", &CharProps::default(), Some(obj));
                    }
                }
                Inline::Equation { linear, display } => {
                    let linear = clean_text(linear);
                    if !linear.is_empty() {
                        let obj = InlineObject::Equation { linear, display: *display, math: Default::default() };
                        append(&mut out, "", &CharProps::default(), Some(obj));
                    }
                }
                Inline::Auto(..) | Inline::Note(..) => {
                    let page = |instr: &str| InlineObject::Field {
                        instr: instr.into(),
                        result: "1".into(),
                        locked: false,
                        dirty: false,
                        code: false,
                        form: String::new(),
                    };
                    let obj = match i {
                        Inline::Auto(Auto::Page, _) => Some(page("PAGE")),
                        Inline::Auto(Auto::Pages, _) => Some(page("NUMPAGES")),
                        Inline::Auto(Auto::Note, _) => self.note.clone(),
                        Inline::Note(n, _) => self.note(n),
                        _ => None,
                    };
                    if let (Some(obj), Some(f)) = (obj, i.fmt()) {
                        let mut cp = char_props(f);
                        cp.ins = f.ins.as_ref().map(|m| self.revision(RevisionKind::Insert, m));
                        cp.del = f.del.as_ref().map(|m| self.revision(RevisionKind::Delete, m));
                        append(&mut out, "", &cp, Some(obj));
                    }
                }
                Inline::CommentStart(id) | Inline::CommentEnd(id) => {
                    if !self.doc.comments.contains_key(id) {
                        continue;
                    }
                    let start = matches!(i, Inline::CommentStart(_));
                    if start || !self.started.contains(id) {
                        append(&mut out, "", &CharProps::default(), Some(InlineObject::CommentStart { id: *id }));
                    }
                    if !start || !self.ended.contains(id) {
                        append(&mut out, "", &CharProps::default(), Some(InlineObject::CommentEnd { id: *id }));
                    }
                }
            }
        }
        if let Some(f) = &p.mark {
            out.mark = CharProps { link: None, ..char_props(f) };
        }
        out.mark.ins = p.mark_ins.as_deref().map(|m| self.revision(RevisionKind::Insert, m));
        out.mark.del = p.mark_del.as_deref().map(|m| self.revision(RevisionKind::Delete, m));
        out.normalize();
        out.touch();
        out
    }

    /// A new list instance whose levels follow the kinds used in `group` (first use per level).
    fn new_list(&mut self, group: &[ListInfo]) -> u32 {
        let num_levels = levels_for(ListKind::Numbered);
        let bul_levels = levels_for(ListKind::Bullet);
        let mut kinds: [Option<bool>; 9] = [None; 9];
        for li in group {
            if let Some(k) = kinds.get_mut(li.level.min(8) as usize)
                && k.is_none()
            {
                *k = Some(li.ordered);
            }
        }
        let mut starts: [Option<u32>; 9] = [None; 9];
        for li in group {
            if let Some(s) = starts.get_mut(li.level.min(8) as usize)
                && s.is_none()
            {
                *s = Some(li.start);
            }
        }
        // Levels nobody used follow the first level's kind.
        let first = group.first().map(|l| l.ordered).unwrap_or(false);
        let levels: Vec<Level> = (0..9)
            .map(|i| {
                let ordered = kinds.get(i).copied().flatten().unwrap_or(first);
                let src = if ordered { &num_levels } else { &bul_levels };
                let mut level = src.get(i).cloned().unwrap_or_default();
                if ordered && let Some(s) = starts.get(i).copied().flatten() {
                    level.start = s;
                }
                level
            })
            .collect();
        let numbering = &mut self.doc.numbering;
        let aid = numbering.abstracts.iter().map(|a| a.id + 1).max().unwrap_or(0);
        numbering.abstracts.push(AbstractNum { id: aid, name: None, levels, ..Default::default() });
        let nid = numbering.nums.iter().map(|n| n.id + 1).max().unwrap_or(1).max(1);
        numbering.nums.push(Num { id: nid, abstract_id: aid, ..Default::default() });
        nid
    }

    fn blocks(&mut self, blocks: &[FBlock], depth: usize) -> Blocks {
        let mut out = Blocks::new();
        let mut i = 0;
        while let Some(b) = blocks.get(i) {
            match b {
                FBlock::Para(p) if p.list.is_some_and(|l| self.doc.numbering.num(l.num).is_some()) => {
                    out.push(para_block(self.para(p, p.list.map(|l| l.num))));
                }
                FBlock::Para(p) if p.list.is_some() => {
                    // A run of consecutive list paragraphs is one list, until a top-level item of
                    // the other kind (bulleted or numbered) starts a new one.
                    let mut j = i;
                    let mut group: Vec<ListInfo> = Vec::new();
                    let mut top: Option<bool> = None;
                    while let Some(FBlock::Para(q)) = blocks.get(j) {
                        let Some(li) = q.list.filter(|l| self.doc.numbering.num(l.num).is_none()) else { break };
                        if li.level == 0 {
                            if top.is_some_and(|o| o != li.ordered) {
                                break;
                            }
                            top = Some(li.ordered);
                        }
                        group.push(li);
                        j += 1;
                    }
                    let num = self.new_list(&group);
                    for q in blocks.get(i..j).unwrap_or(&[]) {
                        if let FBlock::Para(q) = q {
                            let para = self.para(q, Some(num));
                            out.push(para_block(para));
                        }
                    }
                    i = j.max(i + 1);
                    continue;
                }
                FBlock::Para(p) => out.push(para_block(self.para(p, None))),
                FBlock::Table(t) => {
                    if depth >= MAX_DEPTH {
                        // Too deep: flatten into paragraphs.
                        for row in &t.rows {
                            for c in row {
                                out.extend(self.blocks(&c.blocks, depth));
                            }
                        }
                    } else if let Some(tb) = self.table(t, depth) {
                        out.push(Arc::new(Block::Table(tb)));
                    }
                }
            }
            i += 1;
        }
        out
    }

    fn table(&mut self, t: &FTable, depth: usize) -> Option<Table> {
        if t.rows.iter().all(Vec::is_empty) {
            return None;
        }
        let cols = t.cols().clamp(1, wordcraft_doc::table::MAX_COLS);
        let width = self.doc.last_section.text_width().max(72.0);
        // One template row for the grid widths and props; the real rows are built below. Sizing it
        // to `rows.len()` would allocate a full rows × cols cell grid only to clear it, which a
        // tall table (many rows, wide from merged cells) turns into a large transient spike.
        let mut tb = Table::new(1, cols, width);
        if t.borderless {
            tb.props.style = None;
        }
        if t.widths.len() == cols && t.widths.iter().all(|w| w.is_finite() && *w > 1.0) {
            tb.grid = t.widths.iter().map(|w| w.clamp(6.0, 1584.0)).collect();
        }
        tb.props.borders = t.borders;
        tb.props.cell_spacing = t.cell_spacing;
        tb.props.indent = t.indent;
        tb.props.align = t.align;
        tb.props.cell_margins = t.margins;
        tb.props.float = t.float;
        tb.props.fixed = t.autofit == Some(false);
        (tb.props.width, tb.props.width_pct) = Width::props(t.width);
        tb.rows.clear();
        for (ri, r) in t.rows.iter().enumerate().filter(|(_, r)| !r.is_empty()).take(wordcraft_doc::table::MAX_ROWS) {
            let mut row = wordcraft_doc::Row { props: RowProps::default(), cells: Vec::new(), controls: Default::default() };
            if let Some((h, exact)) = t.heights.get(ri).copied().flatten() {
                row.props.height = Some(h);
                row.props.height_rule = if exact { HeightRule::Exact } else { HeightRule::AtLeast };
            }
            row.props.header = !r.is_empty() && r.iter().all(|c| c.header);
            let mut g = 0usize;
            for c in r.iter().take(wordcraft_doc::table::MAX_COLS) {
                let span = (c.colspan.clamp(1, 63) as usize).min(cols.saturating_sub(g).max(1));
                let w: f32 = tb.grid.get(g..(g + span).min(tb.grid.len())).map(|s| s.iter().sum()).unwrap_or(72.0);
                g += span;
                let mut blocks = self.blocks(&c.blocks, depth + 1);
                if blocks.is_empty() || matches!(blocks.last().map(|b| &**b), Some(Block::Table(_))) {
                    blocks.push(para_block(Paragraph::new()));
                }
                let (width, width_pct) = if t.fit { Width::props(c.width) } else { (Some(w), None) };
                let vmerge = if c.covered {
                    VMerge::Continue
                } else if c.rowspan > 1 {
                    VMerge::Restart
                } else {
                    VMerge::None
                };
                row.cells.push(wordcraft_doc::Cell {
                    props: CellProps {
                        width,
                        width_pct,
                        span: span as u32,
                        vmerge,
                        shading: c.shading,
                        borders: c.borders,
                        valign: c.valign,
                        margins: c.margins,
                        ..Default::default()
                    },
                    blocks,
                    controls: Default::default(),
                });
            }
            if row.cells.is_empty() {
                row.cells.push(wordcraft_doc::Cell::empty());
            }
            tb.rows.push(row);
        }
        Some(tb)
    }
}

fn finite_or(v: f32, d: f32) -> f32 {
    if v.is_finite() { v } else { d }
}

/// Build a document from a flow.
pub fn to_doc(flow: &Flow) -> Document {
    to_doc_in(flow, wordcraft_doc::SectionProps::default())
}

/// [`to_doc`] on a page of the source's own size and margins (`section`), which tables size to.
pub fn to_doc_in(flow: &Flow, section: wordcraft_doc::SectionProps) -> Document {
    let mut doc = Document::new();
    doc.last_section = section;
    doc.numbering = flow.numbering.clone();
    let uses_code = uses_kind(&flow.blocks, Kind::Code, 0);
    if uses_code {
        doc.styles.upsert(code_style());
    }
    for (kind, look) in &flow.looks.0 {
        apply_look(&mut doc, *kind, look);
    }
    for (id, c) in &flow.comments {
        let blocks = part_blocks(&mut doc, &c.blocks);
        let Ok(part) = doc.try_add_part(PartKind::Comment, blocks) else { break };
        let (author, initials, date) = (clean_text(&c.author), clean_text(&c.initials), c.date.clone());
        doc.comments.insert(*id, wordcraft_doc::Comment { author, initials, date, part, ..Default::default() });
    }
    doc.body = Builder::new(&mut doc).story(&flow.blocks);
    let m = &flow.meta;
    doc.core.title = m.title.clone();
    doc.core.creator = m.author.clone();
    doc.core.subject = m.subject.clone();
    doc.core.keywords = m.keywords.clone();
    doc.core.description = m.description.clone();
    doc.core.created = m.created.clone();
    doc.ensure_nonempty();
    doc
}

/// Make the style of `kind` paragraphs look like `look`; normal text's look is the document's
/// defaults.
fn apply_look(doc: &mut Document, kind: Kind, look: &Look) {
    let f = &look.fmt;
    let chr = CharProps {
        bold: Some(f.bold),
        italic: Some(f.italic),
        underline: Some(if f.underline { Underline::Single } else { Underline::None }),
        strike: Some(f.strike),
        color: Some(f.color.map_or(TextColor::Auto, TextColor::Rgb)),
        ..char_props(f)
    };
    let sp = look.spacing;
    let para = ParaProps {
        align: look.align,
        space_before: sp.before,
        space_after: sp.after,
        space_before_auto: sp.auto[0],
        space_after_auto: sp.auto[1],
        line_spacing: sp.line,
        indent_left: sp.left,
        indent_right: sp.right,
        indent_first: sp.first,
        contextual_spacing: sp.contextual,
        widow_control: sp.widow,
        keep_lines: sp.keep_lines,
        ..Default::default()
    };
    if kind == Kind::Normal {
        // Unset or switched off is what the defaults already are.
        let set = CharProps {
            bold: chr.bold.filter(|b| *b),
            italic: chr.italic.filter(|b| *b),
            underline: None,
            strike: None,
            color: chr.color.filter(|c| *c != TextColor::Auto),
            ..chr
        };
        doc.styles.default_chr.overlay(&set);
        doc.styles.default_para.overlay(&para);
        return;
    }
    let Some(id) = STYLED.iter().find(|(k, _)| *k == kind).map(|(_, id)| *id) else { return };
    if kind == Kind::Code && doc.styles.get(id).is_none() {
        doc.styles.upsert(code_style());
    }
    if let Some(st) = doc.styles.get_mut(id) {
        st.chr.overlay(&chr);
        st.para.overlay(&para);
        st.para.keep_next = Some(look.keep_next);
    }
}

/// `blocks` as document blocks of `doc` (their pictures go into its media), for a header,
/// footer or other part an importer adds itself.
pub fn part_blocks(doc: &mut Document, blocks: &[FBlock]) -> Blocks {
    let mut out = Builder::new(doc).story(blocks);
    if out.is_empty() {
        out.push(para_block(Paragraph::new()));
    }
    out
}

fn uses_kind(blocks: &[FBlock], k: Kind, depth: usize) -> bool {
    depth <= MAX_DEPTH
        && blocks.iter().any(|b| match b {
            FBlock::Para(p) => p.kind == k,
            FBlock::Table(t) => t.rows.iter().flatten().any(|c| uses_kind(&c.blocks, k, depth + 1)),
        })
}

// ---------------------------------------------------------------------------------------------
// Document → Flow

/// Is this a monospace family name?
pub fn is_mono(font: &str) -> bool {
    let f = font.to_ascii_lowercase();
    f.contains("courier") || f.contains("mono") || f.contains("consolas") || f.contains("menlo") || f.contains("code") || f == "monaco"
}

fn is_code_style(doc: &Document, id: &str) -> bool {
    let names = |s: &str| {
        let l = s.to_ascii_lowercase().replace([' ', '-', '_'], "");
        l == "code" || l.contains("preformatted") || l == "plaintext" || l == "codeblock" || l == "sourcecode"
    };
    doc.styles.chain(id).iter().any(|s| names(&s.id) || names(&s.name)) || names(id)
}

/// Character formatting from a run's character style chain plus direct formatting (the
/// paragraph style is left out: it is expressed by the paragraph kind).
fn effective(doc: &Document, cp: &CharProps) -> CharProps {
    let mut out = CharProps::default();
    if let Some(cs) = cp.style.as_deref() {
        for s in doc.styles.chain(cs) {
            if s.kind == StyleKind::Character {
                out.overlay(&s.chr);
            }
        }
    }
    let mut direct = cp.clone();
    direct.style = None;
    out.overlay(&direct);
    out
}

fn fmt_of(doc: &Document, cp: &CharProps, in_code: bool) -> Fmt {
    plain_fmt(&effective(doc, cp), in_code)
}

/// Character properties as a flow's formatting, no style looked up.
pub fn plain_fmt(e: &CharProps, in_code: bool) -> Fmt {
    let code = !in_code && e.font.as_deref().is_some_and(is_mono);
    Fmt {
        bold: e.bold.unwrap_or(false),
        italic: e.italic.unwrap_or(false),
        underline: e.underline.is_some_and(|u| u != Underline::None) && e.link.is_none(),
        strike: e.strike.unwrap_or(false) || e.double_strike.unwrap_or(false),
        code,
        sup: e.vert_align == Some(VertAlign::Superscript),
        sub: e.vert_align == Some(VertAlign::Subscript),
        link: e.link.clone(),
        color: match e.color {
            Some(TextColor::Rgb(c)) => Some(c),
            _ => None,
        },
        size: e.size,
        font: if code || in_code { None } else { e.shown_font().map(str::to_string) },
        background: e.highlight.and_then(|h| h.rgb()).or(e.shading),
        ..Default::default()
    }
}

/// Revision `i` as a flow mark (unknown author and date when there is none).
fn rev_mark(doc: &Document, i: u32) -> RevMark {
    doc.revisions.get(i as usize).map(|r| RevMark { author: r.author.clone(), date: r.date.clone(), id: Some(i) }).unwrap_or_default()
}

/// The insertion and deletion `cp` tracks, as flow marks.
fn rev_marks(doc: &Document, cp: &CharProps) -> (Option<RevMark>, Option<RevMark>) {
    (cp.ins.map(|i| rev_mark(doc, i)), cp.del.map(|i| rev_mark(doc, i)))
}

/// `obj` as a flow's drawing; `None` for what isn't one, and for a picture in line with the text
/// (unless it is a `member` of a group).
fn drawing_of(doc: &Document, looks: &Looks, part: Option<u32>, obj: &InlineObject, member: bool) -> Option<Drawing> {
    let (w, h, float) = obj.frame()?;
    let what = match obj {
        InlineObject::Image { media, alt, crop, .. } if member || float.wrap != Wrap::Inline => {
            let data = doc.media.get(media)?;
            Drawn::Picture(Img { data: data.clone(), ext: media_ext(media, data), w, h, alt: alt.clone(), crop: sane_crop(*crop) })
        }
        // A text box has no text boxes in it.
        InlineObject::Shape { .. } | InlineObject::Group { .. }
            if part.and_then(|p| doc.parts.get(&p)).is_some_and(|p| p.kind == PartKind::TextBox) =>
        {
            return None;
        }
        InlineObject::Shape { kind, fill, stroke, stroke_width, story, extra, .. } => {
            let box_ = story.and_then(|id| Some((id, doc.parts.get(&id)?)));
            let mut text = box_.map(|(id, _)| part_flow(doc, looks, id));
            let body = box_.map_or_else(TextBody::default, |(_, p)| p.body);
            if let Some(c) = body.auto_color {
                for b in text.iter_mut().flatten() {
                    if let FBlock::Para(p) = b {
                        p.inlines.iter_mut().filter_map(Inline::fmt_mut).for_each(|f| f.color = f.color.or(Some(c)));
                    }
                }
            }
            let (fill, stroke, stroke_width, corner) = (*fill, *stroke, *stroke_width, extra.corner);
            Drawn::Shape(Shape { kind: *kind, fill, stroke, stroke_width, corner, arrows: (extra.arrow_start, extra.arrow_end), body, text })
        }
        InlineObject::Group { ch_w, ch_h, children, canvas, .. } => {
            let mut members: Vec<(f32, f32, Drawing)> = Vec::new();
            // Drawn or not, it holds the group at the canvas's size.
            if let Some(c) = canvas {
                let back = Shape { fill: c.fill, stroke: c.stroke, stroke_width: c.stroke_width, ..Default::default() };
                members.push((0.0, 0.0, Drawing { w: *ch_w, h: *ch_h, float: Float::default(), what: Drawn::Shape(back) }));
            }
            members.extend(children.iter().filter_map(|c| Some((c.x, c.y, drawing_of(doc, looks, part, &c.obj, true)?))));
            Drawn::Group { w: *ch_w, h: *ch_h, children: members }
        }
        _ => return None,
    };
    Some(Drawing { w, h, float: float.clone(), what })
}

/// Paragraph kind and list membership of a document paragraph.
pub fn para_kind(doc: &Document, p: &Paragraph) -> (Kind, Option<ListInfo>) {
    let blank = p.plain_text().trim().is_empty() && p.objects.iter().all(|o| o.is_marker());
    props_kind(doc, &p.props, blank)
}

/// Paragraph kind and list membership of paragraph properties; `blank` = the paragraph shows
/// nothing (a bottom border then makes it a rule).
fn props_kind(doc: &Document, props: &ParaProps, blank: bool) -> (Kind, Option<ListInfo>) {
    let rp = doc.styles.resolve_para(props);
    let style = props.style.as_deref().unwrap_or("Normal");
    let kind = if let Some(l) = rp.outline_level {
        Kind::Heading((l + 1).min(6))
    } else if doc.styles.chain(style).iter().any(|s| s.id == "Title") {
        Kind::Title
    } else if doc.styles.chain(style).iter().any(|s| s.id == "Quote" || s.id == "IntenseQuote") {
        Kind::Quote
    } else if is_code_style(doc, style) {
        Kind::Code
    } else if blank && rp.borders.and_then(|b| b.bottom).is_some_and(|b| b.is_visible()) {
        Kind::Rule
    } else {
        Kind::Normal
    };
    let list = rp.numbering.and_then(|n| {
        let lv = doc.numbering.level(n.num, n.level)?;
        Some(ListInfo { ordered: !matches!(lv.format, NumFormat::Bullet | NumFormat::None), level: n.level.min(8), start: lv.start, num: n.num })
    });
    (kind, list)
}

fn media_ext(key: &str, data: &[u8]) -> String {
    match image::guess_format(data) {
        Ok(image::ImageFormat::Png) => "png".into(),
        Ok(image::ImageFormat::Jpeg) => "jpeg".into(),
        Ok(image::ImageFormat::Gif) => "gif".into(),
        Ok(image::ImageFormat::WebP) => "webp".into(),
        Ok(image::ImageFormat::Bmp) => "bmp".into(),
        _ => key.rsplit('.').next().filter(|e| e.len() <= 5 && *e != key).unwrap_or("png").to_ascii_lowercase(),
    }
}

/// Resolved character formatting as a flow's, complete.
fn full_fmt(rc: &ResolvedChar) -> Fmt {
    let code = is_mono(&rc.font);
    Fmt {
        bold: rc.bold,
        italic: rc.italic,
        underline: rc.underline != Underline::None && rc.link.is_none(),
        strike: rc.strike || rc.double_strike,
        code,
        sup: rc.vert_align == VertAlign::Superscript,
        sub: rc.vert_align == VertAlign::Subscript,
        link: rc.link.clone(),
        color: match rc.color {
            TextColor::Rgb(c) => Some(c),
            TextColor::Auto => None,
        },
        size: Some(rc.size),
        font: (!code).then(|| rc.font.clone()),
        background: rc.highlight.or(rc.shading),
        metrics: Metrics { spacing: Some(rc.spacing), scale: Some(rc.scale), position: Some(rc.position), kern: Some(rc.kern) },
        ..Default::default()
    }
}

/// `full` without what the paragraph's style already gives (`look`).
// shortcut: formatting a run switches off (a light word in a bold heading) is lost; needs flags with an "off".
pub fn fmt_over(full: Fmt, look: &Fmt) -> Fmt {
    let differs = |a: &Option<String>, b: &Option<String>| match (a, b) {
        (Some(a), Some(b)) => !a.eq_ignore_ascii_case(b),
        _ => a.is_some(),
    };
    Fmt {
        bold: full.bold && !look.bold,
        italic: full.italic && !look.italic,
        underline: full.underline && !look.underline,
        strike: full.strike && !look.strike,
        code: full.code && !look.code,
        color: match (full.color, look.color) {
            (a, b) if a == b => None,
            // Automatic text in a coloured style; a link takes the colour links have.
            (None, _) => full.link.is_none().then_some(Rgb(0, 0, 0)),
            (a, _) => a,
        },
        size: full.size.filter(|s| look.size != Some(*s)),
        font: if differs(&full.font, &look.font) { full.font } else { None },
        background: full.background.filter(|b| look.background != Some(*b)),
        metrics: full.metrics.over(look.metrics),
        ..full
    }
}

/// Resolved spacing and indents, complete.
fn full_spacing(rp: &ResolvedPara) -> Spacing {
    Spacing {
        before: Some(rp.space_before),
        after: Some(rp.space_after),
        auto: [None; 2],
        line: Some(rp.line_spacing),
        left: Some(rp.indent_left),
        right: Some(rp.indent_right),
        first: Some(rp.indent_first),
        contextual: Some(rp.contextual_spacing),
        widow: Some(rp.widow_control),
        keep_lines: Some(rp.keep_lines),
    }
}

/// How the document's styles look (see [`Flow::looks`]).
fn looks_of(doc: &Document) -> Looks {
    let look = |id: &str| {
        let rp = doc.styles.resolve_para(&ParaProps { style: Some(id.into()), ..Default::default() });
        let fmt = full_fmt(&doc.styles.resolve_char(Some(id), &CharProps::default()));
        Look { fmt, align: Some(rp.align), spacing: full_spacing(&rp), keep_next: rp.keep_next }
    };
    let mut all = vec![(Kind::Normal, look("Normal"))];
    all.extend(STYLED.iter().filter(|(_, id)| doc.styles.get(id).is_some()).map(|(k, id)| (*k, look(id))));
    if doc.styles.get(CODE_STYLE).is_none() {
        let mut l = look("Normal");
        l.fmt.code = true;
        l.fmt.font = None;
        l.fmt.size = Some(10.0);
        (l.spacing.before, l.spacing.after) = (Some(0.0), Some(0.0));
        all.push((Kind::Code, l));
    }
    Looks(all)
}

/// What a table's style gives the paragraphs in one of its cells.
type CellText = (ParaProps, CharProps);

/// What the flow of a document is made with: `looks` when it goes to a format that keeps
/// tracked changes, page formatting and styles (RTF, ODT); `None` for the plain ones.
struct FlowCtx<'a> {
    doc: &'a Document,
    looks: Option<&'a Looks>,
    /// In the text of this note, comment, header or footer.
    part: Option<u32>,
}

impl FlowCtx<'_> {
    /// A run's formatting over what a paragraph of `kind` has (`style`, in `table`).
    fn run_fmt(&self, looks: &Looks, kind: Kind, style: Option<&str>, table: Option<&CellText>, cp: &CharProps) -> Fmt {
        let rc = self.doc.styles.resolve_char_in(style, table.map(|t| &t.1), cp);
        fmt_over(full_fmt(&rc), &looks.of(kind).fmt)
    }

    /// The paragraph formatting of `props`, complete, with no text.
    fn para_shell(&self, looks: &Looks, props: &ParaProps, blank: bool, table: Option<&CellText>) -> Para {
        let doc = self.doc;
        let (kind, list) = props_kind(doc, props, blank);
        let look = looks.of(kind);
        let mut rp = doc.styles.resolve_para_in(props, table.map(|t| &t.0));
        // The list level's indents, unless the paragraph or the style that gives the list has its own.
        if let Some(lv) = rp.numbering.and_then(|n| doc.numbering.level(n.num, n.level)) {
            let (left, first) =
                if props.numbering.is_some() { (false, false) } else { doc.styles.indents_over_list(props.style.as_deref().unwrap_or("Normal")) };
            if props.indent_left.is_none() && !left {
                rp.indent_left = lv.indent;
            }
            if props.indent_first.is_none() && !first {
                rp.indent_first = -lv.hanging;
            }
        }
        Para {
            kind,
            list,
            align: props.align.or_else(|| (Some(rp.align) != look.align).then_some(rp.align)),
            page_break: rp.page_break_before,
            keep_next: rp.keep_next && !look.keep_next,
            spacing: full_spacing(&rp),
            borders: rp.borders.filter(|_| kind != Kind::Rule),
            tabs: rp.tabs,
            ..Default::default()
        }
    }

    /// What a table style gives the text of a cell in its parts `at`.
    fn cell_text(&self, st: Option<&TableStyleProps>, at: PartSet) -> Option<CellText> {
        let st = st?;
        let (mut para, mut chr) = (st.para.clone(), st.chr.clone());
        for part in at.iter() {
            let f = st.part(part);
            chr.overlay(&f.chr);
            para.align = f.align.or(para.align);
        }
        Some((para, chr))
    }
}

/// The borders and shading a cell shows: the table's, its style's for the parts `at` it is in,
/// then its own. `edge` = whether the cell is at the table's top, left, bottom and right.
fn cell_look(t: &Table, st: Option<&TableStyleProps>, at: PartSet, props: &CellProps, edge: [bool; 4]) -> (Borders, Option<Rgb>, Option<VAlign>) {
    let sides = |b: &Borders| Borders {
        top: if edge[0] { b.top } else { b.between },
        left: if edge[1] { b.left } else { b.inside_v },
        bottom: if edge[2] { b.bottom } else { b.between },
        right: if edge[3] { b.right } else { b.inside_v },
        ..Default::default()
    };
    let mut table = st.and_then(|s| s.parts.borders).unwrap_or_default();
    if let Some(b) = &t.props.borders {
        table.overlay(b);
    }
    let mut borders = sides(&table);
    let (mut fill, mut valign) = (None, None);
    for part in at.iter() {
        let Some(f) = st.map(|s| s.part(part)) else { break };
        fill = f.fill.or(fill);
        valign = f.v_align.or(valign);
        if part != TablePart::WholeTable
            && let Some(b) = f.borders
        {
            let b = if part.is_row() {
                Borders { top: b.top, bottom: b.bottom, ..sides(&b) }
            } else if part.is_column() {
                Borders { left: b.left, right: b.right, ..sides(&b) }
            } else {
                b
            };
            borders.overlay(&b);
        }
    }
    if let Some(b) = &props.borders {
        borders.overlay(b);
    }
    (Borders { between: None, inside_v: None, ..borders }, props.shading.or(fill), props.valign.or(valign))
}

/// A document paragraph as flow paragraphs: a page break character inside the text ends the
/// paragraph, and the text after it starts a new one that carries `page_break`.
pub fn flow_paras(doc: &Document, p: &Paragraph) -> Vec<Para> {
    flow_paras_in(&FlowCtx { doc, looks: None, part: None }, p, None)
}

/// [`flow_paras`]; a context with looks keeps tracked changes (deleted text stays, and text
/// carries its insertion and deletion marks), the formatting styles give, and page break
/// characters in the text.
fn flow_paras_in(ctx: &FlowCtx<'_>, p: &Paragraph, table: Option<&CellText>) -> Vec<Para> {
    let doc = ctx.doc;
    let tracked = ctx.looks.is_some();
    let style = p.props.style.as_deref();
    let (kind, list) = para_kind(doc, p);
    let mut done: Vec<Para> = Vec::new();
    let borders = if kind == Kind::Rule { None } else { p.props.borders.filter(|b| b.any_visible()) };
    let mut out = Para {
        kind,
        list,
        align: p.props.align,
        page_break: p.props.page_break_before.unwrap_or(false),
        keep_next: p.props.keep_next.unwrap_or(false),
        inlines: Vec::new(),
        borders,
        ..Default::default()
    };
    let blank = p.plain_text().trim().is_empty() && p.objects.iter().all(|o| o.is_marker());
    if let Some(looks) = &ctx.looks {
        out = ctx.para_shell(looks, &p.props, blank, table);
        out.mark = Some(ctx.run_fmt(looks, kind, style, table, &p.mark)).filter(|f| *f != Fmt::default()).map(Box::new);
    }
    let in_code = kind == Kind::Code;
    // Inside a page number field, whose result isn't text of its own.
    let mut page_field = false;
    let mut k = 0usize;
    for (range, props) in p.run_ranges() {
        let Some(text) = p.text.get(range.clone()) else { continue };
        // Deleted objects and page breaks stay out even when tracking: the flow has no marks for them.
        let hidden = props.hidden.unwrap_or(false) || props.del.is_some();
        let hidden_text = props.hidden.unwrap_or(false) || (props.del.is_some() && !tracked);
        let mut f = match &ctx.looks {
            Some(looks) => ctx.run_fmt(looks, kind, style, table, props),
            None => fmt_of(doc, props, in_code),
        };
        if let Some(looks) = &ctx.looks {
            (f.ins, f.del) = rev_marks(doc, props);
            f.fmt_change = props
                .fmt_change
                .as_deref()
                .map(|c| Box::new(FmtChange { mark: rev_mark(doc, c.rev), old: ctx.run_fmt(looks, kind, style, table, &c.old) }));
        }
        let mut buf = String::new();
        for c in text.chars() {
            if page_field && c != OBJ {
                continue;
            }
            if c == PAGE_BREAK && !(tracked && !hidden) {
                if !hidden {
                    out.push_text(&std::mem::take(&mut buf), &f);
                    let next = Para {
                        kind,
                        list: None,
                        align: p.props.align,
                        page_break: true,
                        keep_next: p.props.keep_next.unwrap_or(false),
                        inlines: Vec::new(),
                        borders,
                        ..Default::default()
                    };
                    let prev = std::mem::replace(&mut out, next);
                    if prev.inlines.is_empty() {
                        out.page_break |= prev.page_break;
                        out.list = prev.list;
                    } else {
                        done.push(prev);
                    }
                }
                continue;
            }
            if c != OBJ {
                buf.push(c);
                continue;
            }
            let obj = p.objects.get(k);
            k += 1;
            // Hidden text, or a hidden drawing: not in the copy.
            if hidden || obj.and_then(InlineObject::frame).is_some_and(|(_, _, f)| f.hidden) {
                continue;
            }
            let drawing = ctx.looks.and_then(|looks| drawing_of(doc, looks, ctx.part, obj?, false));
            match obj {
                _ if drawing.is_some() => {
                    if !buf.is_empty() {
                        out.push_text(&std::mem::take(&mut buf), &f);
                    }
                    out.inlines.extend(drawing.map(|d| Inline::Drawing(Box::new(d))));
                }
                Some(InlineObject::Image { media, w, h, alt, crop, .. }) => {
                    if !buf.is_empty() {
                        out.push_text(&std::mem::take(&mut buf), &f);
                    }
                    match doc.media.get(media) {
                        Some(data) => out.inlines.push(Inline::Image(Img {
                            data: data.clone(),
                            ext: media_ext(media, data),
                            w: *w,
                            h: *h,
                            alt: alt.clone(),
                            crop: sane_crop(*crop),
                        })),
                        None if !alt.is_empty() => buf.push_str(alt),
                        None => {}
                    }
                }
                Some(InlineObject::Graphic { alt, .. }) => {
                    if !buf.is_empty() {
                        out.push_text(&std::mem::take(&mut buf), &f);
                    }
                    if !alt.trim().is_empty() {
                        out.inlines.push(Inline::Figure(alt.clone()));
                    }
                }
                Some(InlineObject::Equation { linear, display, math }) => {
                    if !buf.is_empty() {
                        out.push_text(&std::mem::take(&mut buf), &f);
                    }
                    // The linear format is the shared form; an equation known only by its
                    // structure gets it from there.
                    let linear = if linear.is_empty() { wordcraft_doc::math::to_linear(&math.nodes) } else { linear.clone() };
                    out.inlines.push(Inline::Equation { linear, display: *display });
                }
                Some(InlineObject::BookmarkStart { name }) if name != "_GoBack" => {
                    if !buf.is_empty() {
                        out.push_text(&std::mem::take(&mut buf), &f);
                    }
                    out.inlines.push(Inline::Anchor(name.clone()));
                }
                Some(InlineObject::FieldEnd) => page_field = false,
                Some(InlineObject::NoteRef { kind, id, custom }) if ctx.looks.is_none() && ctx.part.is_none() && doc.parts.contains_key(id) => {
                    if !buf.is_empty() {
                        out.push_text(&std::mem::take(&mut buf), &f);
                    }
                    let inside = FlowCtx { doc, looks: None, part: Some(*id) };
                    let blocks = doc.parts.get(id).map(|p| flow_blocks(&inside, &p.blocks, 0, None)).unwrap_or_default();
                    let note = Note { endnote: *kind == NoteKind::Endnote, mark: custom.clone(), blocks };
                    out.inlines.push(Inline::Note(Box::new(note), f.clone()));
                }
                Some(o) => {
                    let inline = ctx.looks.and_then(|looks| match o {
                        InlineObject::Field { instr, .. } => Some(Inline::Auto(Auto::of_field(instr)?, f.clone())),
                        InlineObject::FieldStart { instr, .. } => {
                            let a = Auto::of_field(instr)?;
                            page_field = true;
                            Some(Inline::Auto(a, f.clone()))
                        }
                        // A note's own number at the start of its text refers to the note itself.
                        InlineObject::NoteRef { id, .. } if ctx.part == Some(*id) => Some(Inline::Auto(Auto::Note, f.clone())),
                        InlineObject::NoteRef { kind, id, custom } if ctx.part.is_none() => {
                            let note = Note { endnote: *kind == NoteKind::Endnote, mark: custom.clone(), blocks: part_flow(doc, looks, *id) };
                            Some(Inline::Note(Box::new(note), f.clone()))
                        }
                        InlineObject::CommentStart { id } if ctx.part.is_none() => Some(Inline::CommentStart(*id)),
                        InlineObject::CommentEnd { id } if ctx.part.is_none() => Some(Inline::CommentEnd(*id)),
                        _ => None,
                    });
                    match inline {
                        Some(i) => {
                            if !buf.is_empty() {
                                out.push_text(&std::mem::take(&mut buf), &f);
                            }
                            out.inlines.push(i);
                        }
                        None => buf.push_str(o.plain_text()),
                    }
                }
                None => {}
            }
        }
        if !hidden_text {
            out.push_text(&buf, &f);
        }
    }
    if let Some(looks) = &ctx.looks {
        let (ins, del) = rev_marks(doc, &p.mark);
        (out.mark_ins, out.mark_del) = (ins.map(Box::new), del.map(Box::new));
        // The formatting change belongs to the paragraph the mark ends.
        out.fmt_change = p.props.fmt_change.as_deref().map(|c| {
            let blank = out.inlines.is_empty();
            Box::new(FmtChange { mark: rev_mark(doc, c.rev), old: ctx.para_shell(looks, &c.old, blank, table) })
        });
    }
    // The paragraph that ends a section carries its properties (the last piece of it does).
    out.section.clone_from(&p.section);
    done.push(out);
    done
}

/// The text of the shapes in `p`, and the pictures grouped with them, for the formats that can't draw
/// them: after the paragraph, in order. Word leaves them out of plain text.
fn drawn_blocks(ctx: &FlowCtx<'_>, p: &Paragraph, depth: usize, out: &mut Vec<FBlock>) {
    fn walk(ctx: &FlowCtx<'_>, obj: &InlineObject, member: bool, depth: usize, out: &mut Vec<FBlock>) {
        match obj {
            InlineObject::Shape { story: Some(id), .. } => {
                let Some(part) = ctx.doc.parts.get(id) else { return };
                let text = flow_blocks(ctx, &part.blocks, depth + 1, None);
                if !text.iter().all(|b| matches!(b, FBlock::Para(p) if p.inlines.is_empty())) {
                    out.extend(text);
                }
            }
            InlineObject::Image { media, w, h, alt, crop, .. } if member => {
                if let Some(data) = ctx.doc.media.get(media) {
                    let img = Img { data: data.clone(), ext: media_ext(media, data), w: *w, h: *h, alt: alt.clone(), crop: sane_crop(*crop) };
                    out.push(FBlock::Para(Para { inlines: vec![Inline::Image(img)], ..Default::default() }));
                }
            }
            InlineObject::Group { children, .. } => children.iter().for_each(|c| walk(ctx, &c.obj, true, depth, out)),
            _ => {}
        }
    }
    let mut objects = p.objects.iter();
    for (range, props) in p.run_ranges() {
        let gone = props.hidden.unwrap_or(false) || props.del.is_some();
        for _ in p.text.get(range).unwrap_or_default().chars().filter(|c| *c == OBJ) {
            let Some(o) = objects.next() else { return };
            if !gone && !o.frame().is_some_and(|(_, _, f)| f.hidden) {
                walk(ctx, o, false, depth, out);
            }
        }
    }
}

fn flow_blocks(ctx: &FlowCtx<'_>, bl: &Blocks, depth: usize, cell: Option<&CellText>) -> Vec<FBlock> {
    let mut out = Vec::new();
    for b in bl {
        match &**b {
            Block::Para(p) => {
                out.extend(flow_paras_in(ctx, p, cell).into_iter().map(FBlock::Para));
                if ctx.looks.is_none() && depth < MAX_DEPTH {
                    drawn_blocks(ctx, p, depth, &mut out);
                }
            }
            Block::Table(t) if depth < MAX_DEPTH => out.push(FBlock::Table(flow_table(ctx, t, depth))),
            Block::Table(t) => {
                for r in &t.rows {
                    for c in &r.cells {
                        out.extend(flow_blocks(ctx, &c.blocks, depth, cell));
                    }
                }
            }
        }
    }
    out
}

fn flow_table(ctx: &FlowCtx<'_>, t: &Table, depth: usize) -> FTable {
    let doc = ctx.doc;
    let rich = ctx.looks.is_some();
    let style = t.props.style.as_deref().filter(|_| rich).and_then(|id| doc.styles.table_style(id));
    let band = style.as_ref().and_then(|s| s.parts.band_size).unwrap_or(1);
    let (nrows, ncols) = (t.rows.len(), t.cols().max(1));
    let margins = t.props.cell_margins.or(style.as_ref().and_then(|s| s.parts.cell_margins)).unwrap_or([0.0, 5.4, 0.0, 5.4]);
    let mut rows = Vec::new();
    for (ri, r) in t.rows.iter().enumerate() {
        let header = r.props.header || (!rich && ri == 0 && t.props.look.header_row && t.rows.len() > 1);
        let mut cells = Vec::new();
        for (ci, c) in r.cells.iter().enumerate() {
            let g = t.grid_col(ri, ci);
            let mut rowspan = 1;
            if c.props.vmerge == VMerge::Restart {
                for (k, below) in t.rows.iter().enumerate().skip(ri + 1) {
                    let cont = t.cell_at_grid(k, g).and_then(|i| below.cells.get(i)).is_some_and(|bc| bc.props.vmerge == VMerge::Continue);
                    if !cont {
                        break;
                    }
                    rowspan += 1;
                }
            }
            let at = PartSet::of_cell(&t.props.look, band, (ri, nrows), (g, c.span(), ncols));
            let (borders, shading, valign) = if rich {
                // A cell merged down shows its last row's bottom edge.
                let bottom = ri + rowspan as usize >= nrows;
                let (b, f, v) = cell_look(t, style.as_ref(), at, &c.props, [ri == 0, g == 0, bottom, g + c.span() >= ncols]);
                (Some(b), f, v)
            } else {
                (c.props.borders, c.props.shading, c.props.valign)
            };
            let text = ctx.cell_text(style.as_ref(), at);
            cells.push(Cell {
                blocks: flow_blocks(ctx, &c.blocks, depth + 1, text.as_ref()),
                colspan: c.span() as u32,
                rowspan,
                covered: c.props.vmerge == VMerge::Continue,
                header,
                shading,
                borders,
                valign,
                margins: Some(c.props.resolved_margins(margins)).filter(|m| rich && *m != margins),
                width: None,
            });
        }
        rows.push(cells);
    }
    // Without a table style and without visible table or cell borders the table shows no grid.
    let visible = |b: &Option<wordcraft_doc::props::Borders>| b.as_ref().is_some_and(|b| b.any_visible());
    let borderless =
        t.props.style.is_none() && !visible(&t.props.borders) && t.rows.iter().flat_map(|r| &r.cells).all(|c| !visible(&c.props.borders));
    let mut out = FTable { rows, widths: t.grid.clone(), borderless, ..Default::default() };
    if rich {
        // Up to Word 2010 a table hangs out by its cell margin; from 2013 its edge is at the indent.
        let hang = if doc.settings.compat_mode < 15 { margins[1] } else { 0.0 };
        out.indent = Some(t.props.indent.unwrap_or(0.0) - hang);
        out.align = t.props.align;
        out.float = t.props.float;
        out.autofit = Some(!t.props.fixed);
        out.margins = Some(margins);
        out.heights = t
            .rows
            .iter()
            .map(|r| {
                r.props.height.filter(|h| *h > 0.0 && r.props.height_rule != HeightRule::Auto).map(|h| (h, r.props.height_rule == HeightRule::Exact))
            })
            .collect();
    }
    out
}

/// Footnotes and endnotes as text, for formats without them, the way Word writes them in HTML: a mark
/// in brackets where each stands, linked to its text, which `notes` gets (footnotes, then endnotes).
fn settle_notes(blocks: &mut [FBlock], count: &mut [[u32; 2]; 2], notes: &mut [Vec<FBlock>; 2]) {
    for b in blocks {
        let p = match b {
            FBlock::Para(p) => p,
            FBlock::Table(t) => {
                t.rows.iter_mut().flatten().for_each(|c| settle_notes(&mut c.blocks, count, notes));
                continue;
            }
        };
        if !p.inlines.iter().any(|i| matches!(i, Inline::Note(..))) {
            continue;
        }
        for i in std::mem::take(&mut p.inlines) {
            let Inline::Note(note, fmt) = i else {
                p.inlines.push(i);
                continue;
            };
            let Note { endnote, mark, mut blocks } = *note;
            let k = usize::from(endnote);
            count[k][0] += 1;
            let (n, tag) = (count[k][0], ["ftn", "edn"][k]);
            // One with a mark of its own takes no number.
            let shown = if mark.is_empty() {
                count[k][1] += 1;
                [NumFormat::Decimal, NumFormat::LowerRoman][k].format(count[k][1])
            } else {
                mark
            };
            let link = |to: String| Fmt { link: Some(to), ..Default::default() };
            p.inlines.push(Inline::Anchor(format!("_{tag}ref{n}")));
            p.inlines.push(Inline::Text(format!("[{shown}]"), Fmt { sup: true, link: Some(format!("#_{tag}{n}")), ..fmt }));
            if !matches!(blocks.first(), Some(FBlock::Para(_))) {
                blocks.insert(0, FBlock::Para(Para::default()));
            }
            if let Some(FBlock::Para(first)) = blocks.first_mut() {
                let gap = if first.shown_text().starts_with([' ', '\t']) { "" } else { " " };
                let head = [
                    Inline::Anchor(format!("_{tag}{n}")),
                    Inline::Text(format!("[{shown}]"), link(format!("#_{tag}ref{n}"))),
                    Inline::Text(gap.into(), Fmt::default()),
                ];
                first.inlines.splice(0..0, head);
            }
            notes[k].append(&mut blocks);
        }
    }
}

/// `ftn3` of `_ftn3`, the anchor of a note's text ([`settle_notes`]); `None` for any other name.
pub fn note_anchor(name: &str) -> Option<&str> {
    let id = name.strip_prefix('_')?;
    let n = id.strip_prefix("ftn").or_else(|| id.strip_prefix("edn"))?;
    (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then_some(id)
}

/// Whether `i` is text linked to `anchor`.
fn links_to(i: &Inline, anchor: &str) -> bool {
    matches!(i, Inline::Text(_, f) if f.link.as_deref().and_then(|l| l.strip_prefix('#')) == Some(anchor))
}

/// The other way round from [`settle_notes`]: the `notes` among `blocks`, by their anchor, go back to
/// the marks linked to them. One without such a mark stays where it is.
pub fn gather_notes(blocks: &mut Vec<FBlock>, notes: Vec<(String, std::ops::Range<usize>)>) {
    /// Each mark linked to a note, right after its own anchor: the inlines it is made of.
    fn marks(blocks: &mut [FBlock], on: &mut dyn FnMut(&mut Vec<Inline>, usize, usize, &str)) {
        for b in blocks {
            let p = match b {
                FBlock::Para(p) => p,
                FBlock::Table(t) => {
                    t.rows.iter_mut().flatten().for_each(|c| marks(&mut c.blocks, on));
                    continue;
                }
            };
            for k in (0..p.inlines.len()).rev() {
                let Some(Inline::Anchor(a)) = p.inlines.get(k) else { continue };
                let Some((tag, n)) = a.split_once("ref") else { continue };
                let anchor = format!("{tag}{n}");
                let len = p.inlines.iter().skip(k + 1).take_while(|i| links_to(i, &anchor)).count();
                if len > 0 && note_anchor(&anchor).is_some() {
                    on(&mut p.inlines, k, len, &anchor);
                }
            }
        }
    }
    let mut marked = std::collections::HashSet::new();
    marks(blocks, &mut |_, _, _, anchor| {
        marked.insert(anchor.to_string());
    });
    let mut texts = std::collections::HashMap::new();
    for (anchor, at) in notes.into_iter().rev() {
        if at.is_empty() || at.end > blocks.len() || !marked.remove(&anchor) {
            continue;
        }
        let mut text: Vec<FBlock> = blocks.drain(at.clone()).collect();
        // The line above the notes.
        if let Some(line) = at.start.checked_sub(1).filter(|&k| matches!(blocks.get(k), Some(FBlock::Para(p)) if p.kind == Kind::Rule)) {
            blocks.remove(line);
        }
        if let Some(FBlock::Para(first)) = text.first_mut() {
            first.inlines.retain(|i| !matches!(i, Inline::Anchor(a) if *a == anchor));
            let (tag, n) = anchor.split_at(4);
            let back = format!("{tag}ref{n}");
            if first.inlines.first().is_some_and(|i| links_to(i, &back)) {
                let len = first.inlines.iter().take_while(|i| links_to(i, &back)).count();
                first.inlines.splice(0..len, [Inline::Auto(Auto::Note, Fmt { sup: true, ..Default::default() })]);
            }
        }
        texts.insert(anchor, text);
    }
    marks(blocks, &mut |inlines, k, len, anchor| {
        let Some(text) = texts.remove(anchor) else { return };
        let shown: String =
            inlines.iter().skip(k + 1).take(len).filter_map(|i| if let Inline::Text(t, _) = i { Some(t.as_str()) } else { None }).collect();
        let shown = shown.trim().trim_start_matches('[').trim_end_matches(']');
        let endnote = anchor.starts_with("_edn");
        // A number is worked out again; any other mark is the note's own.
        let number = shown.is_empty() || shown.bytes().all(|b| b.is_ascii_digit()) || endnote && shown.bytes().all(|b| b"ivxlcdm".contains(&b));
        let mark = if number { String::new() } else { shown.to_string() };
        let fmt = Fmt { sup: true, link: None, ..inlines.get(k + 1).and_then(Inline::fmt).cloned().unwrap_or_default() };
        inlines.splice(k..=k + len, [Inline::Note(Box::new(Note { endnote, mark, blocks: text }), fmt)]);
    });
}

/// The document body as a flow, its notes after it.
pub fn from_doc(doc: &Document) -> Flow {
    let mut flow = flow_of(doc, false);
    let mut notes = [Vec::new(), Vec::new()];
    settle_notes(&mut flow.blocks, &mut [[0; 2]; 2], &mut notes);
    if notes.iter().any(|n| !n.is_empty()) {
        flow.blocks.push(FBlock::Para(Para { kind: Kind::Rule, ..Default::default() }));
        flow.blocks.extend(notes.into_iter().flatten());
    }
    flow
}

/// [`from_doc`] for formats with styles, page formatting and revisions (RTF, ODT): tracked
/// changes stay (deleted text too, marked by [`Fmt::ins`] and [`Fmt::del`]), paragraphs have their
/// resolved spacing, indents and tab stops, cells their borders and shading, and runs what they
/// differ in from [`Flow::looks`].
pub fn from_doc_tracked(doc: &Document) -> Flow {
    flow_of(doc, true)
}

fn flow_of(doc: &Document, tracked: bool) -> Flow {
    let c = &doc.core;
    let looks = if tracked { looks_of(doc) } else { Looks::default() };
    let ctx = FlowCtx { doc, looks: tracked.then_some(&looks), part: None };
    let mut comments = std::collections::BTreeMap::new();
    if tracked {
        for (id, c) in &doc.comments {
            let blocks = part_flow(doc, &looks, c.part);
            let (author, initials, date) = (c.author.clone(), c.initials.clone(), c.date.clone());
            comments.insert(*id, Comment { author, initials, date, blocks });
        }
    }
    Flow {
        blocks: flow_blocks(&ctx, &doc.body, 0, None),
        comments,
        meta: Meta {
            title: c.title.clone(),
            author: c.creator.clone(),
            subject: c.subject.clone(),
            keywords: c.keywords.clone(),
            description: c.description.clone(),
            created: c.created.clone(),
        },
        looks,
        numbering: if tracked { doc.numbering.clone() } else { Numbering::default() },
    }
}

/// The text of a header, footer, note or comment of `doc`, as [`from_doc_tracked`] gives the body.
pub fn part_flow(doc: &Document, looks: &Looks, id: u32) -> Vec<FBlock> {
    let ctx = FlowCtx { doc, looks: Some(looks), part: Some(id) };
    doc.parts.get(&id).map(|p| flow_blocks(&ctx, &p.blocks, 0, None)).unwrap_or_default()
}

/// The flow as ODF and RTF can say it: a page break inside a paragraph splits it, and the space
/// between paragraphs of one style that want none is taken out of them (the flow's list items and
/// text would share a style there).
pub fn prepared(blocks: Vec<FBlock>, split_mark: bool) -> Vec<FBlock> {
    let mut out: Vec<FBlock> = Vec::with_capacity(blocks.len());
    let mut it = blocks.into_iter().peekable();
    let mut break_next = false;
    while let Some(b) = it.next() {
        match b {
            FBlock::Table(mut t) => {
                break_next = false;
                for c in t.rows.iter_mut().flatten() {
                    c.blocks = prepared(std::mem::take(&mut c.blocks), split_mark);
                }
                out.push(FBlock::Table(t));
            }
            FBlock::Para(mut p) => {
                p.page_break |= std::mem::take(&mut break_next);
                let mut pieces = split_breaks(p);
                // A break that ends a paragraph starts the next one's page; in a Word 97-2003
                // document the paragraph's end has a line of its own there.
                let next_para = matches!(it.peek(), Some(FBlock::Para(_)));
                if pieces.len() > 1
                    && !split_mark
                    && next_para
                    && pieces.last().is_some_and(|l| l.is_empty() && l.section.is_none() && l.mark_ins.is_none() && l.mark_del.is_none())
                {
                    pieces.pop();
                    break_next = true;
                }
                out.extend(pieces.into_iter().map(FBlock::Para));
            }
        }
    }
    let wants = |b: Option<&FBlock>| match b {
        Some(FBlock::Para(p)) if p.spacing.contextual == Some(true) => Some((p.kind, p.list.is_some())),
        _ => None,
    };
    let style = |b: Option<&FBlock>| match b {
        Some(FBlock::Para(p)) => Some((p.kind, p.list.is_some())),
        _ => None,
    };
    for i in 0..out.len() {
        let me = wants(out.get(i));
        if me.is_none() {
            continue;
        }
        let above = i.checked_sub(1).is_some_and(|j| style(out.get(j)) == me);
        let below = style(out.get(i + 1)) == me;
        if let Some(FBlock::Para(p)) = out.get_mut(i) {
            if above {
                p.spacing.before = Some(0.0);
            }
            if below {
                p.spacing.after = Some(0.0);
            }
            p.spacing.contextual = Some(false);
        }
    }
    out
}

/// `p` cut at the page break characters in its text; what follows one goes on as the same
/// paragraph does: no space before it, first-line indent or list label.
fn split_breaks(mut p: Para) -> Vec<Para> {
    let breaks = |i: &Inline| matches!(i, Inline::Text(t, f) if f.del.is_none() && t.contains('\u{c}'));
    if !p.inlines.iter().any(breaks) {
        return vec![p];
    }
    let mut out = Vec::new();
    let mut cur = Vec::new();
    for i in std::mem::take(&mut p.inlines) {
        match i {
            Inline::Text(t, f) if f.del.is_none() => {
                for (k, piece) in t.split('\u{c}').enumerate() {
                    if k > 0 {
                        out.push(std::mem::take(&mut cur));
                    }
                    if !piece.is_empty() {
                        cur.push(Inline::Text(piece.to_string(), f.clone()));
                    }
                }
            }
            i => cur.push(i),
        }
    }
    out.push(cur);
    let last = out.len() - 1;
    out.into_iter()
        .enumerate()
        .map(|(k, inlines)| {
            let mut q = Para { inlines, ..p.clone() };
            if k > 0 {
                q.page_break = true;
                q.list = None;
                q.spacing.before = Some(0.0);
                q.spacing.first = Some(0.0);
            }
            if k < last {
                q.spacing.after = Some(0.0);
                (q.section, q.mark_ins, q.mark_del) = (None, None, None);
            }
            q
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Shared helpers

/// Image extension from bytes, if it's a format we can display.
pub fn sniff_image(data: &[u8]) -> Option<&'static str> {
    // The start of an EMF ([MS-EMF] 2.3.4.2), a WMF with a place and one without ([MS-WMF] 2.3.2).
    if data.starts_with(&[1, 0, 0, 0]) && data.get(40..44) == Some(b" EMF") {
        return Some("emf");
    }
    if data.starts_with(&[0xd7, 0xcd, 0xc6, 0x9a]) || (data.len() >= 18 && matches!(data.get(..6), Some([1 | 2, 0, 9, 0, 0, 1 | 3]))) {
        return Some("wmf");
    }
    match image::guess_format(data).ok()? {
        image::ImageFormat::Png => Some("png"),
        image::ImageFormat::Jpeg => Some("jpeg"),
        image::ImageFormat::Gif => Some("gif"),
        image::ImageFormat::WebP => Some("webp"),
        image::ImageFormat::Bmp => Some("bmp"),
        _ => None,
    }
}

/// Pixel size of encoded image bytes.
pub fn image_px(data: &[u8]) -> Option<(u32, u32)> {
    image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().ok()?.into_dimensions().ok()
}

/// The size a picture has by itself, in points: its pixels at the resolution its file gives, 96 to the
/// inch without one. `None` for a metafile.
pub fn natural_size(data: &[u8]) -> Option<(f32, f32)> {
    let (w, h) = image_px(data)?;
    let num = |at: usize, n: usize| data.get(at..at + n).map(|b| b.iter().fold(0u32, |v, b| (v << 8) | u32::from(*b)));
    let per_inch = |unit: u8, x: u32, y: u32| {
        let k = match unit {
            1 => 1.0,
            2 => 2.54,
            _ => 0.0254,
        };
        Some((x as f32 * k, y as f32 * k)).filter(|(x, y)| (1.0..=10_000.0).contains(x) && (1.0..=10_000.0).contains(y))
    };
    let density = || {
        if data.get(6..11) == Some(b"JFIF\0") {
            return per_inch(*data.get(13).filter(|u| matches!(u, 1 | 2))?, num(14, 2)?, num(16, 2)?);
        }
        if !data.starts_with(b"\x89PNG") {
            return None;
        }
        // The chunks before the pixels.
        let mut at = 8usize;
        for _ in 0..64 {
            match data.get(at + 4..at + 8)? {
                b"pHYs" => return per_inch(0, num(at + 8, 4)?, num(at + 12, 4)?).filter(|_| data.get(at + 16) == Some(&1)),
                b"IDAT" => return None,
                _ => at = at.checked_add(num(at, 4)? as usize)?.checked_add(12)?,
            }
        }
        None
    };
    let (dx, dy) = density().unwrap_or((96.0, 96.0));
    Some((w as f32 * 72.0 / dx, h as f32 * 72.0 / dy))
}

/// Largest allocation one decoded picture may make when it is re-encoded on export: the `image`
/// crate's default, stated here so the bound doesn't depend on a library default that may change.
const MAX_DECODE_ALLOC: u64 = 512 << 20;

/// Decode an encoded image with a bounded allocation, so a small file that declares huge
/// dimensions can't exhaust memory when a picture is re-encoded on export. `None` when it would
/// be too large or doesn't decode.
pub fn decode_bounded(data: &[u8]) -> Option<image::DynamicImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    reader.limits(limits);
    reader.decode().ok()
}

/// The width a picture is shrunk to when nothing says it is wider: a 6.5" column.
pub const FIT_WIDTH: f32 = 468.0;

/// A picture from bytes with an optional display size (points); the natural size (96 dpi) is
/// used otherwise. A size not given in full is shrunk to fit a 6.5" column.
pub fn make_img(data: impl Into<Arc<Vec<u8>>>, w: Option<f32>, h: Option<f32>, alt: &str) -> Option<Img> {
    let data = data.into();
    let ext = sniff_image(&data)?;
    let (pw, ph) = image_px(&data).map(|(a, b)| (a as f32 * 0.75, b as f32 * 0.75)).unwrap_or((72.0, 72.0));
    let (pw, ph) = (pw.max(1.0), ph.max(1.0));
    let given = w.is_some() && h.is_some();
    let (mut w, mut h) = match (w.filter(|v| v.is_finite() && *v > 0.0), h.filter(|v| v.is_finite() && *v > 0.0)) {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => (w, w * ph / pw),
        (None, Some(h)) => (h * pw / ph, h),
        (None, None) => (pw, ph),
    };
    if w > FIT_WIDTH && !given {
        h *= FIT_WIDTH / w;
        w = FIT_WIDTH;
    }
    Some(Img { data, ext: ext.to_string(), w: w.clamp(1.0, 1584.0), h: h.clamp(1.0, 1584.0), alt: alt.to_string(), crop: [0.0; 4] })
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for ch in data.chunks(3) {
        let b = [ch.first().copied().unwrap_or(0), ch.get(1).copied().unwrap_or(0), ch.get(2).copied().unwrap_or(0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        let idx = [(n >> 18) & 63, (n >> 12) & 63, (n >> 6) & 63, n & 63];
        for (i, v) in idx.iter().enumerate() {
            if i <= ch.len() {
                out.push(B64.get(*v as usize).copied().unwrap_or(b'A') as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Lenient base64 (standard or URL-safe alphabet; whitespace and padding ignored).
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let mut acc = 0u32;
    let mut bits = 0u32;
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            c if c.is_ascii_whitespace() => continue,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// Decode a `data:` URI (base64 or percent-encoded).
pub fn data_uri(uri: &str) -> Option<Vec<u8>> {
    let rest = uri.trim().strip_prefix("data:")?;
    let (head, data) = rest.split_once(',')?;
    if head.ends_with(";base64") { base64_decode(data) } else { Some(percent_decode(data)) }
}

pub fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while let Some(&c) = b.get(i) {
        if c == b'%'
            && let Some(h) = b.get(i + 1..i + 3)
            && let Some(hex) = std::str::from_utf8(h).ok()
            && let Ok(v) = u8::from_str_radix(hex, 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

pub fn mime_of(ext: &str) -> &'static str {
    match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    }
}

/// List labels in document order for list paragraphs of a flow ("1.", "a.", "•"), computed by a
/// simple per-level counter (what text exports show).
#[derive(Default)]
pub struct ListCounter {
    counts: [u32; 9],
    ordered: [bool; 9],
}

impl ListCounter {
    pub fn reset(&mut self) {
        *self = ListCounter::default();
    }
    /// Advance for `li` and return its number (1-based; bullets also count).
    pub fn next(&mut self, li: ListInfo) -> u32 {
        let lv = li.level.min(8) as usize;
        if self.ordered.get(lv).copied() != Some(li.ordered)
            && let (Some(o), Some(c)) = (self.ordered.get_mut(lv), self.counts.get_mut(lv))
        {
            *o = li.ordered;
            *c = 0;
        }
        let n = match self.counts.get_mut(lv) {
            Some(c) => {
                if *c == 0 {
                    *c = li.start.saturating_sub(1);
                }
                *c = c.saturating_add(1);
                *c
            }
            None => 1,
        };
        for d in self.counts.iter_mut().skip(lv + 1) {
            *d = 0;
        }
        n
    }
    pub fn label(&mut self, li: ListInfo) -> String {
        let n = self.next(li);
        if !li.ordered {
            return ["•", "◦", "▪"].get(li.level as usize % 3).copied().unwrap_or("•").to_string();
        }
        match li.level % 3 {
            0 => format!("{n}."),
            1 => format!("{}.", wordcraft_doc::section::letters(n)),
            _ => format!("{}.", wordcraft_doc::section::roman(n)),
        }
    }
}

/// Parse a CSS / HTML colour: `#rgb`, `#rrggbb`, `rgb(r,g,b)` or a basic name.
pub fn parse_color(s: &str) -> Option<Rgb> {
    let s = s.trim().to_ascii_lowercase();
    if let Some(h) = s.strip_prefix('#') {
        if h.len() == 3 && h.is_ascii() {
            let d = |i: usize| h.get(i..i + 1).and_then(|x| u8::from_str_radix(x, 16).ok()).map(|v| v * 17);
            return Some(Rgb(d(0)?, d(1)?, d(2)?));
        }
        return Rgb::parse(h);
    }
    if let Some(inner) = s.strip_prefix("rgb(").or_else(|| s.strip_prefix("rgba(")) {
        let v: Vec<u8> = inner
            .trim_end_matches(')')
            .split(',')
            .take(3)
            .filter_map(|x| {
                let x = x.trim();
                if let Some(p) = x.strip_suffix('%') {
                    p.trim().parse::<f32>().ok().map(|f| (f.clamp(0.0, 100.0) * 2.55).round() as u8)
                } else {
                    x.parse::<f32>().ok().map(|f| f.clamp(0.0, 255.0).round() as u8)
                }
            })
            .collect();
        if let [r, g, b] = v[..] {
            return Some(Rgb(r, g, b));
        }
        return None;
    }
    Some(match s.as_str() {
        "black" => Rgb(0, 0, 0),
        "white" => Rgb(255, 255, 255),
        "red" => Rgb(255, 0, 0),
        "green" => Rgb(0, 128, 0),
        "lime" => Rgb(0, 255, 0),
        "blue" => Rgb(0, 0, 255),
        "yellow" => Rgb(255, 255, 0),
        "cyan" | "aqua" => Rgb(0, 255, 255),
        "magenta" | "fuchsia" => Rgb(255, 0, 255),
        "gray" | "grey" => Rgb(128, 128, 128),
        "silver" => Rgb(192, 192, 192),
        "maroon" => Rgb(128, 0, 0),
        "olive" => Rgb(128, 128, 0),
        "navy" => Rgb(0, 0, 128),
        "purple" => Rgb(128, 0, 128),
        "teal" => Rgb(0, 128, 128),
        "orange" => Rgb(255, 165, 0),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_covered_is_bounded_on_hostile_rowspan() {
        // Many rows each carrying the maximum rowspan would be O(rows × rowspan) covered cells;
        // the work cap must keep insertion bounded (and quick) instead of exhausting memory.
        let mut t = FTable {
            rows: (0..20_000).map(|_| vec![Cell { rowspan: 1000, ..Default::default() }]).collect(),
            borderless: false,
            ..Default::default()
        };
        t.insert_covered();
        assert!(t.rows.iter().all(|r| r.len() <= 64), "a row grew past the column cap");
    }

    #[test]
    fn base64_round_trip() {
        for data in [&b""[..], b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar", &[0, 255, 128, 7]] {
            let e = base64_encode(data);
            assert_eq!(base64_decode(&e).unwrap(), data, "{e}");
        }
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert!(base64_decode("@@").is_none());
        assert_eq!(data_uri("data:text/plain,a%20b").unwrap(), b"a b");
    }

    #[test]
    fn colors() {
        assert_eq!(parse_color("#f00"), Some(Rgb(255, 0, 0)));
        assert_eq!(parse_color("#0080FF"), Some(Rgb(0, 128, 255)));
        assert_eq!(parse_color("rgb(1, 2, 3)"), Some(Rgb(1, 2, 3)));
        assert_eq!(parse_color("navy"), Some(Rgb(0, 0, 128)));
        assert_eq!(parse_color("#zz"), None);
        assert_eq!(parse_color("rgb(1)"), None);
    }

    #[test]
    fn list_labels() {
        let mut c = ListCounter::default();
        let o = |level| ListInfo { ordered: true, level, start: 1, num: 0 };
        assert_eq!(c.label(o(0)), "1.");
        assert_eq!(c.label(o(1)), "a.");
        assert_eq!(c.label(o(1)), "b.");
        assert_eq!(c.label(o(0)), "2.");
        assert_eq!(c.label(ListInfo { ordered: false, level: 0, start: 1, num: 0 }), "•");
    }

    #[test]
    fn covered_cells_inserted() {
        let mut t = FTable {
            rows: vec![vec![Cell { rowspan: 2, ..Default::default() }, Cell::default()], vec![Cell::default()]],
            widths: vec![],
            borderless: false,
            ..Default::default()
        };
        t.insert_covered();
        assert_eq!(t.rows[1].len(), 2);
        assert!(t.rows[1][0].covered);
    }
}
