//! OpenDocument Text (`.odt`, ODF 1.3).
//!
//! Export writes `mimetype` (stored, first), `META-INF/manifest.xml`, `content.xml` (paragraphs,
//! `text:h` headings with outline levels, spans with automatic text styles, links, bookmarks,
//! line breaks / tabs / `text:s`, nested `text:list`s with generated list styles, tables with
//! header rows, column/row spans and cell shading, pictures as `draw:frame`/`draw:image` with the
//! bytes under `Pictures/`, page breaks), `styles.xml` (Standard, Heading 1–6, Title,
//! Quotations, Preformatted Text, page layout) and `meta.xml`.
//!
//! Import reads the same subset back from `content.xml` / `styles.xml` (style inheritance
//! resolved, both automatic and common styles), skipping text boxes and drawing shapes.
//!
//! Headers and footers (master pages, with first and even pages), footnotes, endnotes, comments and
//! page numbers go both ways. A comment's replies are read and written as comments of their own.
//!
//! Tracked changes (ODF 1.3 Part 3 §5.5) go both ways: `text:tracked-changes` holds one
//! `text:changed-region` per change; an insertion is the body text between
//! `text:change-start`/`text:change-end`, a deletion keeps the deleted paragraphs in its region
//! and leaves a `text:change` point in the body. They map to `Document::revisions` and the
//! `ins`/`del` marks of runs and paragraph marks; a deleted paragraph mark is a region of
//! several paragraphs. Format changes are read as no change.

use std::collections::{HashMap, hash_map::Entry};
use std::io::{Cursor, Read, Write};

use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use wordcraft_doc::connector;
use wordcraft_doc::graphic::PathSeg;
use wordcraft_doc::numbering::{Level, LevelSuffix, Num, Numbering};
use wordcraft_doc::para::{Anchor, Float, FloatAlign, ShapeKind, Wrap, WrapText};
use wordcraft_doc::props::{Border, BorderStyle, Borders, LineSpacing, TabAlign, TabLeader, TabStop, VAlign};
use wordcraft_doc::section::{Columns, HeaderSet, NumFormat, SectionStart};
use wordcraft_doc::{Align, Block, CharProps, Document, PartKind, RevisionKind, Rgb, SectionProps, TEXT_BOX_INSET, TextBody};

use crate::model::{
    self, Auto, Cell, Comment, Drawing, Drawn, FBlock, FTable, Flow, Fmt, Inline, Kind, ListInfo, Look, Looks, Meta, Note, Para, RevMark, Shape,
    Spacing, fmt_over, make_img, mime_of,
};

/// Largest zip entry we inflate.
const MAX_ENTRY: u64 = 256 << 20;
/// Deepest element nesting handled in content.xml.
const MAX_XML_DEPTH: usize = 512;
/// Most sections an import makes (page-style changes and column sections); later ones are ignored.
const MAX_SECTIONS: usize = 10_000;
/// Most `text:changed-region`s read (hostile input).
const MAX_REGIONS: usize = 10_000;
/// Most insertions open at once (`text:change-start` without its end yet).
const MAX_OPEN_INSERTIONS: usize = 64;
/// Longest change author or date kept, in characters.
const MAX_INFO_CHARS: usize = 256;
/// Most XML events kept of all headers and footers.
const MAX_STORY_EVENTS: usize = 500_000;
/// Least height of a header or footer: a line of text, points.
const HEADER_LINE: f32 = 13.8;
/// Spaces a document may gain from `text:s` runs in all (each element is a few bytes, so unbounded it multiplies the file by 40).
const MAX_TEXT_S_TOTAL: usize = 4_000_000;

// ---------------------------------------------------------------------------------------------
// Export

fn x(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            c if c.is_control() && !matches!(c, '\t' | '\n') => {}
            _ => o.push(c),
        }
    }
    o
}

const NS: &str = concat!(
    "xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" ",
    "xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" ",
    "xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" ",
    "xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" ",
    "xmlns:draw=\"urn:oasis:names:tc:opendocument:xmlns:drawing:1.0\" ",
    "xmlns:fo=\"urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0\" ",
    "xmlns:xlink=\"http://www.w3.org/1999/xlink\" ",
    "xmlns:dc=\"http://purl.org/dc/elements/1.1/\" ",
    "xmlns:meta=\"urn:oasis:names:tc:opendocument:xmlns:meta:1.0\" ",
    "xmlns:svg=\"urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0\" ",
    "office:version=\"1.3\""
);

fn pt(v: f32) -> String {
    let s = format!("{:.2}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    format!("{}pt", if s == "-0" { "0" } else { s })
}

/// A section that starts a page: the master page it uses and where page numbering restarts.
type SecStart = (String, Option<u32>);

#[derive(Default)]
struct Writer {
    /// Automatic text styles: properties XML → name.
    text_styles: Vec<(String, String)>,
    /// How the document's styles look, which automatic styles differ from.
    looks: Looks,
    /// Text properties the paragraph being written gives all its text.
    para_text: String,
    /// The list level's left and first-line indents, for the list paragraph being written.
    list_at: Option<(f32, f32)>,
    /// Automatic paragraph styles: (parent, properties elements, master page) → name.
    para_styles: Vec<((String, String, String), String)>,
    numbering: Numbering,
    /// The lists used, each with a list style, and how many `text:list`s were written.
    list_styles: Vec<u32>,
    lists: usize,
    /// `xml:id` of the last list written of each definition, for `text:continue-list`.
    last_list: HashMap<u32, String>,
    /// Table styles: column widths and position properties.
    tables: Vec<(Vec<f32>, String)>,
    /// The master page (and page-number restart) each table in `tables` starts.
    table_starts: Vec<Option<SecStart>>,
    /// Automatic styles of the columned `text:section`s written.
    section_styles: Vec<String>,
    /// The page a section starts, for the next top-level block.
    pending_start: Option<SecStart>,
    /// The page the block being written starts.
    master: Option<SecStart>,
    /// Cell and row styles: their properties.
    cell_styles: Vec<String>,
    row_styles: Vec<String>,
    pictures: Vec<(String, std::sync::Arc<Vec<u8>>, String)>,
    /// Styles of drawings: their graphic properties; and how many were written.
    graphic_styles: Vec<String>,
    drawings: usize,
    /// Writing headers and footers.
    header: bool,
    /// The headers and footers written, by part id, and the length of all that sections have.
    stories: HashMap<Option<u32>, String>,
    story_len: usize,
    comments: std::collections::BTreeMap<u32, Comment>,
    /// Notes written so far.
    notes: usize,
    /// `text:changed-region` elements written so far.
    regions: Vec<String>,
    /// The insertion open in the body, and its region id.
    open_ins: Option<(RevMark, String)>,
    /// Style of the paragraph being written.
    cur_style: String,
    /// Styles of the paragraphs joined into the one being written (deleted paragraph marks),
    /// and which of them the text being written belongs to.
    chain: Vec<String>,
    part: usize,
}

fn text_props(f: &Fmt) -> String {
    let mut p = String::new();
    if f.bold {
        p.push_str(" fo:font-weight=\"bold\" style:font-weight-asian=\"bold\" style:font-weight-complex=\"bold\"");
    }
    if f.italic {
        p.push_str(" fo:font-style=\"italic\" style:font-style-asian=\"italic\" style:font-style-complex=\"italic\"");
    }
    if f.underline {
        p.push_str(" style:text-underline-style=\"solid\" style:text-underline-width=\"auto\" style:text-underline-color=\"font-color\"");
    }
    if f.strike {
        p.push_str(" style:text-line-through-style=\"solid\"");
    }
    if f.sup {
        p.push_str(" style:text-position=\"super 58%\"");
    } else if f.sub {
        p.push_str(" style:text-position=\"sub 58%\"");
    }
    if let Some(c) = f.color {
        p.push_str(&format!(" fo:color=\"#{}\"", c.hex().to_ascii_lowercase()));
    }
    if let Some(c) = f.background {
        p.push_str(&format!(" fo:background-color=\"#{}\"", c.hex().to_ascii_lowercase()));
    }
    if let Some(s) = f.size {
        p.push_str(&format!(" fo:font-size=\"{}\"", pt(s)));
    }
    if f.code {
        p.push_str(&format!(" fo:font-family=\"'{}'\" style:font-family-generic=\"modern\" style:font-pitch=\"fixed\"", model::MONO_FONT));
    } else if let Some(fam) = &f.font {
        p.push_str(&format!(" fo:font-family=\"'{}'\"", x(&fam.replace('\'', ""))));
    }
    // shortcut: raised and lowered text is left out; ODF has it in percent of the size, which a
    // run that takes its size from the style doesn't know here.
    match f.metrics.spacing {
        Some(0.0) => p.push_str(" fo:letter-spacing=\"normal\""),
        Some(v) => p.push_str(&format!(" fo:letter-spacing=\"{}\"", pt(v))),
        None => {}
    }
    if let Some(v) = f.metrics.scale {
        p.push_str(&format!(" style:text-scale=\"{}%\"", v.round()));
    }
    if let Some(k) = f.metrics.kern {
        p.push_str(&format!(" style:letter-kerning=\"{}\"", k > 0.0 && f.size.is_none_or(|s| s >= k)));
    }
    p
}

/// A line of `fo:border-*`. A double line's width is the whole of it (two lines and the gap).
fn border_value(b: Option<Border>) -> String {
    let Some(b) = b.filter(|b| b.style != BorderStyle::None && b.width > 0.0) else { return "none".into() };
    let (style, times) = match b.style {
        BorderStyle::Double | BorderStyle::Triple => ("double", 3.0),
        BorderStyle::Dotted => ("dotted", 1.0),
        BorderStyle::Dashed | BorderStyle::DotDash => ("dashed", 1.0),
        _ => ("solid", 1.0),
    };
    format!("{} {style} #{}", pt(b.width * times), b.color.unwrap_or(Rgb(0, 0, 0)).hex().to_ascii_lowercase())
}

/// Paragraph spacing and indents where they differ from `base`.
fn spacing_props(s: &Spacing, base: &Spacing) -> String {
    let mut p = String::new();
    for (name, v, b) in [
        ("margin-top", s.before, base.before),
        ("margin-bottom", s.after, base.after),
        ("margin-left", s.left, base.left),
        ("margin-right", s.right, base.right),
        ("text-indent", s.first, base.first),
    ] {
        if let Some(v) = v.filter(|_| v != b) {
            p.push_str(&format!(" fo:{name}=\"{}\"", pt(v)));
        }
    }
    match s.line.filter(|_| s.line != base.line) {
        Some(LineSpacing::Multiple(m)) => p.push_str(&format!(" fo:line-height=\"{}%\"", (m * 1000.0).round() / 10.0)),
        Some(LineSpacing::Exactly(v)) => p.push_str(&format!(" fo:line-height=\"{}\"", pt(v))),
        // Only the automatic height undoes an exact one the style has.
        Some(LineSpacing::AtLeast(v)) => p.push_str(&format!(" fo:line-height=\"normal\" style:line-height-at-least=\"{}\"", pt(v))),
        None => {}
    }
    if let Some(on) = s.widow.filter(|_| s.widow != base.widow) {
        let n = if on { 2 } else { 0 };
        p.push_str(&format!(" fo:widows=\"{n}\" fo:orphans=\"{n}\""));
    }
    if let Some(on) = s.keep_lines.filter(|_| s.keep_lines != base.keep_lines) {
        p.push_str(&format!(" fo:keep-together=\"{}\"", if on { "always" } else { "auto" }));
    }
    p
}

fn align_prop(a: Option<Align>) -> &'static str {
    match a {
        Some(Align::Center) => " fo:text-align=\"center\"",
        Some(Align::Right) => " fo:text-align=\"end\"",
        Some(Align::Justify | Align::Distribute) => " fo:text-align=\"justify\"",
        Some(Align::Left) => " fo:text-align=\"start\"",
        None => "",
    }
}

/// `style:tab-stops`; positions are from the paragraph's left indent (ODF 1.3 §19.510).
fn tab_stops(tabs: &[TabStop], left: f32) -> String {
    let mut o = String::new();
    for s in tabs {
        let kind = match s.align {
            TabAlign::Center => " style:type=\"center\"",
            TabAlign::Right => " style:type=\"right\"",
            TabAlign::Decimal => " style:type=\"char\" style:char=\".\"",
            TabAlign::Left => "",
            TabAlign::Bar | TabAlign::Clear => continue,
        };
        let leader = match s.leader {
            TabLeader::None => "",
            TabLeader::Dot => " style:leader-style=\"dotted\" style:leader-text=\".\"",
            TabLeader::Hyphen => " style:leader-style=\"dash\" style:leader-text=\"-\"",
            TabLeader::Underscore => " style:leader-style=\"solid\" style:leader-text=\"_\"",
            TabLeader::MiddleDot => " style:leader-style=\"dotted\" style:leader-text=\"·\"",
        };
        o.push_str(&format!("<style:tab-stop style:position=\"{}\"{kind}{leader}/>", pt(s.pos - left)));
    }
    if o.is_empty() { o } else { format!("<style:tab-stops>{o}</style:tab-stops>") }
}

/// The properties elements of a style that looks like `look` over `base`.
fn look_xml(look: &Look, base: &Look) -> String {
    let mut para = spacing_props(&look.spacing, &base.spacing);
    if look.align != base.align {
        para.push_str(align_prop(look.align));
    }
    if look.keep_next != base.keep_next {
        para.push_str(if look.keep_next { " fo:keep-with-next=\"always\"" } else { " fo:keep-with-next=\"auto\"" });
    }
    let mut text = text_props(&fmt_over(look.fmt.clone(), &base.fmt));
    for (on, off, name) in [
        (base.fmt.bold, !look.fmt.bold, "fo:font-weight=\"normal\""),
        (base.fmt.italic, !look.fmt.italic, "fo:font-style=\"normal\""),
        (base.fmt.underline, !look.fmt.underline, "style:text-underline-style=\"none\""),
        (base.fmt.strike, !look.fmt.strike, "style:text-line-through-style=\"none\""),
    ] {
        if on && off {
            text.push_str(&format!(" {name}"));
        }
    }
    let mut o = String::new();
    if !para.is_empty() {
        o.push_str(&format!("<style:paragraph-properties{para}/>"));
    }
    if !text.is_empty() {
        o.push_str(&format!("<style:text-properties{text}/>"));
    }
    o
}

fn parent_style(k: Kind) -> &'static str {
    match k {
        Kind::Heading(1) => "Heading_20_1",
        Kind::Heading(2) => "Heading_20_2",
        Kind::Heading(3) => "Heading_20_3",
        Kind::Heading(4) => "Heading_20_4",
        Kind::Heading(5) => "Heading_20_5",
        Kind::Heading(_) => "Heading_20_6",
        Kind::Title => "Title",
        Kind::Quote => "Quotations",
        Kind::Code => "Preformatted_20_Text",
        Kind::Normal | Kind::Rule => "Standard",
    }
}

impl Writer {
    fn text_style(&mut self, f: &Fmt) -> Option<String> {
        let props = text_props(f);
        if props.is_empty() || props == self.para_text {
            return None;
        }
        if let Some((_, n)) = self.text_styles.iter().find(|(p, _)| *p == props) {
            return Some(n.clone());
        }
        let n = format!("T{}", self.text_styles.len() + 1);
        self.text_styles.push((props, n.clone()));
        Some(n)
    }

    fn para_style(&mut self, p: &Para) -> String {
        self.para_style_at(p, None, "")
    }

    /// The paragraph style of `p`, whose text has the properties `text`; `start` makes it begin a
    /// page of that master page (ODF 1.3 §19.471 `style:master-page-name`), restarting page
    /// numbering where asked (§20.322).
    fn para_style_at(&mut self, p: &Para, start: Option<&SecStart>, text: &str) -> String {
        let parent = parent_style(p.kind).to_string();
        let look = self.looks.of(p.kind);
        let mut base = look.spacing;
        // A list level's indents hold unless the paragraph's style has its own.
        if let Some((left, first)) = self.list_at.filter(|_| base.left.unwrap_or(0.0) == 0.0 && base.first.unwrap_or(0.0) == 0.0) {
            (base.left, base.first) = (Some(left), Some(first));
        }
        let mut props = spacing_props(&p.spacing, &base);
        props.push_str(align_prop(p.align.filter(|_| p.align != look.align)));
        // The master page starts the page itself: no page break besides.
        if p.page_break && start.is_none() {
            props.push_str(" fo:break-before=\"page\"");
        }
        if let Some(n) = start.and_then(|(_, n)| *n) {
            props.push_str(&format!(" style:page-number=\"{n}\""));
        }
        if p.keep_next {
            props.push_str(" fo:keep-with-next=\"always\"");
        }
        if p.kind == Kind::Rule {
            props.push_str(" fo:border-bottom=\"0.75pt solid #a0a0a0\" fo:padding-bottom=\"1pt\"");
        } else if let Some(b) = p.borders {
            for (side, b) in [("top", b.top), ("left", b.left), ("bottom", b.bottom), ("right", b.right)] {
                if b.is_some_and(|b| b.style != BorderStyle::None) {
                    let space = b.map_or(0.0, |b| b.space);
                    props.push_str(&format!(" fo:border-{side}=\"{}\" fo:padding-{side}=\"{}\"", border_value(b), pt(space)));
                }
            }
        }
        let tabs = tab_stops(&p.tabs, p.spacing.left.unwrap_or(0.0));
        let mut inner = String::new();
        if !props.is_empty() || !tabs.is_empty() {
            inner.push_str(&format!("<style:paragraph-properties{props}>{tabs}</style:paragraph-properties>"));
        }
        if !text.is_empty() {
            inner.push_str(&format!("<style:text-properties{text}/>"));
        }
        let master = start.map(|(m, _)| m.clone()).unwrap_or_default();
        if inner.is_empty() && master.is_empty() {
            return parent;
        }
        let key = (parent, inner, master);
        if let Some((_, n)) = self.para_styles.iter().find(|(k, _)| *k == key) {
            return n.clone();
        }
        let n = format!("P{}", self.para_styles.len() + 1);
        self.para_styles.push((key, n.clone()));
        n
    }

    /// The text properties all of `p`'s text has, as its mark: they go on the paragraph's style.
    fn whole_text(p: &Para) -> String {
        let Some(mark) = &p.mark else { return String::new() };
        let props = |f: &Fmt| text_props(&Fmt { link: None, ..f.clone() });
        let mark = props(mark);
        let same = p.inlines.iter().filter_map(Inline::fmt).all(|f| props(f) == mark);
        if same { mark } else { String::new() }
    }

    fn picture(&mut self, img: &model::Img) -> String {
        let ext = if img.ext == "jpeg" { "jpg".to_string() } else { img.ext.clone() };
        let name = format!("Pictures/{}{}.{}", if self.header { "header" } else { "image" }, self.pictures.len() + 1, ext);
        self.pictures.push((name.clone(), img.data.clone(), mime_of(&img.ext).to_string()));
        name
    }

    /// A new `text:changed-region` of `kind` by `m` with `body` after its change info; its id.
    fn region(&mut self, kind: &str, m: &RevMark, body: &str) -> String {
        let id = format!("ct{}", self.regions.len() + 1);
        // `dc:date` is required: a change without a date is dated now.
        let date = if m.date.trim().is_empty() { now_iso() } else { m.date.clone() };
        self.regions.push(format!(
            "<text:changed-region text:id=\"{id}\"><text:{kind}><office:change-info><dc:creator>{}</dc:creator><dc:date>{}</dc:date></office:change-info>{body}</text:{kind}></text:changed-region>",
            x(&m.author),
            x(&date)
        ));
        id
    }

    /// Make `m` the insertion open in `st` (closing another one first).
    fn ins_open(&mut self, st: &mut Option<(RevMark, String)>, m: &RevMark, out: &mut String) {
        if st.as_ref().is_some_and(|(o, _)| o == m) {
            return;
        }
        ins_close(st, out);
        let ct = self.region("insertion", m, "");
        out.push_str(&format!("<text:change-start text:change-id=\"{ct}\"/>"));
        *st = Some((m.clone(), ct));
    }

    fn open_ins(&mut self, m: &RevMark, out: &mut String) {
        let mut st = self.open_ins.take();
        self.ins_open(&mut st, m, out);
        self.open_ins = st;
    }

    fn close_ins(&mut self, out: &mut String) {
        ins_close(&mut self.open_ins, out);
    }

    /// Inlines with their insertions as change ranges kept in `st`.
    fn ins_inlines(&mut self, items: &[Item<'_>], st: &mut Option<(RevMark, String)>, out: &mut String) {
        let mut k = 0;
        while k < items.len() {
            let ins = items.get(k).and_then(|i| i.marks().0);
            let mut j = k + 1;
            while j < items.len() && items.get(j).and_then(|i| i.marks().0) == ins {
                j += 1;
            }
            match ins {
                Some(m) => self.ins_open(st, m, out),
                None => ins_close(st, out),
            }
            let seg: Vec<Inline> = items.get(k..j).unwrap_or(&[]).iter().filter_map(|i| i.inline().cloned()).collect();
            self.plain_inlines(&seg, out);
            k = j;
        }
    }

    /// Deleted content: a region holding it (one paragraph per deleted paragraph mark plus
    /// one; text inserted before it was deleted as change ranges inside) and a `text:change`
    /// point in the body.
    fn deletion(&mut self, seg: &[Item<'_>], m: &RevMark, out: &mut String) {
        let mut body = String::new();
        let mut st: Option<(RevMark, String)> = None;
        let mut start = 0;
        let mut first = true;
        loop {
            let end = seg.iter().skip(start).position(|i| matches!(i, Item::Mark(_))).map(|e| start + e);
            if !first {
                self.part += 1;
            }
            first = false;
            let style = self.chain.get(self.part).cloned().unwrap_or_else(|| self.cur_style.clone());
            body.push_str(&format!("<text:p text:style-name=\"{style}\">"));
            self.ins_inlines(seg.get(start..end.unwrap_or(seg.len())).unwrap_or(&[]), &mut st, &mut body);
            // A deleted paragraph mark that had been inserted: the range runs on past it.
            match end.and_then(|e| seg.get(e)).and_then(|i| i.marks().0) {
                Some(ins) => self.ins_open(&mut st, ins, &mut body),
                None => ins_close(&mut st, &mut body),
            }
            body.push_str("</text:p>");
            match end {
                Some(e) => start = e + 1,
                None => break,
            }
        }
        let ct = self.region("deletion", m, &body);
        out.push_str(&format!("<text:change text:change-id=\"{ct}\"/>"));
    }

    /// Paragraph content, with tracked insertions as change ranges and deletions as change points.
    fn items(&mut self, items: &[Item<'_>], out: &mut String) {
        let mut k = 0;
        while k < items.len() {
            let key = items.get(k).map(Item::segment).unwrap_or_default();
            let mut j = k + 1;
            while j < items.len() && items.get(j).map(Item::segment).unwrap_or_default() == key {
                j += 1;
            }
            let seg = items.get(k..j).unwrap_or(&[]);
            match key {
                (_, Some(del)) => self.deletion(seg, del, out),
                (Some(ins), None) => {
                    self.open_ins(ins, out);
                    let inl: Vec<Inline> = seg.iter().filter_map(|i| i.inline().cloned()).collect();
                    self.plain_inlines(&inl, out);
                }
                (None, None) => {
                    self.close_ins(out);
                    let inl: Vec<Inline> = seg.iter().filter_map(|i| i.inline().cloned()).collect();
                    self.plain_inlines(&inl, out);
                }
            }
            k = j;
        }
    }

    fn plain_inlines(&mut self, inl: &[Inline], out: &mut String) {
        let mut prev_space = true;
        let inl = model::equations_as_text(inl);
        let last = inl.len().saturating_sub(1);
        for (idx, i) in inl.iter().enumerate() {
            match i {
                Inline::Text(t, f) => {
                    let mut body = String::new();
                    let mut spaces = 0usize;
                    let flush = |body: &mut String, spaces: &mut usize, prev_space: bool| {
                        if *spaces == 0 {
                            return;
                        }
                        let (lit, extra) = if prev_space { (0, *spaces) } else { (1, *spaces - 1) };
                        if lit == 1 {
                            body.push(' ');
                        }
                        if extra > 0 {
                            body.push_str(&format!("<text:s text:c=\"{extra}\"/>"));
                        }
                        *spaces = 0;
                    };
                    for c in t.chars() {
                        if c == ' ' {
                            spaces += 1;
                            continue;
                        }
                        flush(&mut body, &mut spaces, prev_space);
                        prev_space = false;
                        match c {
                            '\t' => {
                                // The reader collapses a literal space after a tab, so spaces
                                // that follow are written as `<text:s/>`.
                                body.push_str("<text:tab/>");
                                prev_space = true;
                            }
                            '\n' => {
                                body.push_str("<text:line-break/>");
                                prev_space = true;
                            }
                            '\u{000C}' | '\u{000E}' => {}
                            c => body.push_str(&x(&c.to_string())),
                        }
                    }
                    if spaces > 0 {
                        // The reader drops a literal space at the end of a paragraph.
                        flush(&mut body, &mut spaces, prev_space || idx == last);
                        prev_space = true;
                    }
                    // A script, `file:`, UNC or other non-web target is written as plain text, as
                    // the HTML and Markdown exporters do (LibreOffice follows `file:`/UNC hrefs).
                    let link = f.link.as_deref().filter(|l| wordcraft_doc::link::is_safe_href(l));
                    if let Some(l) = link {
                        out.push_str(&format!("<text:a xlink:type=\"simple\" xlink:href=\"{}\">", x(l)));
                    }
                    let fs = Fmt { link: None, ..f.clone() };
                    match self.text_style(&fs) {
                        Some(n) => out.push_str(&format!("<text:span text:style-name=\"{n}\">{body}</text:span>")),
                        None => out.push_str(&body),
                    }
                    if link.is_some() {
                        out.push_str("</text:a>");
                    }
                }
                Inline::Image(img) => {
                    let href = self.picture(img);
                    let n = self.pictures.len();
                    let style = match clip_prop(img) {
                        c if c.is_empty() => c,
                        c => format!(" draw:style-name=\"gr{}\"", index_of(&mut self.graphic_styles, c)),
                    };
                    out.push_str(&format!(
                        "<draw:frame{style} draw:name=\"Image{n}\" text:anchor-type=\"as-char\" svg:width=\"{}\" svg:height=\"{}\" draw:z-index=\"0\"><draw:image xlink:href=\"{href}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\"/>",
                        pt(img.w),
                        pt(img.h)
                    ));
                    if !img.alt.is_empty() {
                        out.push_str(&format!("<svg:desc>{}</svg:desc>", x(&img.alt)));
                    }
                    out.push_str("</draw:frame>");
                    prev_space = false;
                }
                Inline::Anchor(a) => out.push_str(&format!("<text:bookmark text:name=\"{}\"/>", x(a))),
                Inline::Drawing(d) => {
                    self.drawing(d, None, out);
                    prev_space = false;
                }
                Inline::Figure(_) | Inline::Equation { .. } => {}
                Inline::Auto(a, f) => {
                    let field = match a {
                        Auto::Page => "<text:page-number text:select-page=\"current\">1</text:page-number>",
                        Auto::Pages => "<text:page-count>1</text:page-count>",
                        // ODF numbers the text of a note itself.
                        Auto::Note => continue,
                    };
                    self.span(f, field, out);
                    prev_space = false;
                }
                Inline::Note(n, f) => {
                    self.notes += 1;
                    let text = self.nested(&n.blocks);
                    let (class, k) = (if n.endnote { "endnote" } else { "footnote" }, self.notes);
                    let label = if n.mark.is_empty() { String::new() } else { format!(" text:label=\"{}\"", x(&n.mark)) };
                    let mark = if n.mark.is_empty() { k.to_string() } else { x(&n.mark) };
                    let note = format!(
                        "<text:note text:id=\"ftn{k}\" text:note-class=\"{class}\"><text:note-citation{label}>{mark}</text:note-citation><text:note-body>{text}</text:note-body></text:note>"
                    );
                    self.span(f, &note, out);
                    prev_space = false;
                }
                Inline::CommentStart(id) => {
                    let Some(c) = self.comments.get(id).cloned() else { continue };
                    // Only paragraphs and lists have a place in a comment.
                    let blocks: Vec<FBlock> = c.blocks.into_iter().filter(|b| matches!(b, FBlock::Para(_))).collect();
                    let text = self.nested(&blocks);
                    let date = if c.date.trim().is_empty() { now_iso() } else { c.date };
                    let initials = if c.initials.is_empty() {
                        String::new()
                    } else {
                        format!("<meta:creator-initials>{}</meta:creator-initials>", x(&c.initials))
                    };
                    out.push_str(&format!(
                        "<office:annotation office:name=\"c{id}\"><dc:creator>{}</dc:creator><dc:date>{}</dc:date>{initials}{text}</office:annotation>",
                        x(&c.author),
                        // Local time; the Z that Word's files have on it would move it.
                        x(date.trim_end_matches('Z'))
                    ));
                }
                Inline::CommentEnd(id) if self.comments.contains_key(id) => {
                    out.push_str(&format!("<office:annotation-end office:name=\"c{id}\"/>"));
                }
                Inline::CommentEnd(_) => {}
            }
        }
    }

    /// `inner` in a span with the formatting `f`.
    fn span(&mut self, f: &Fmt, inner: &str, out: &mut String) {
        match self.text_style(&Fmt { link: None, ..f.clone() }) {
            Some(n) => out.push_str(&format!("<text:span text:style-name=\"{n}\">{inner}</text:span>")),
            None => out.push_str(inner),
        }
    }

    /// A drawing, placed by itself or, as a member of a group, by `group`: the group's place and
    /// how its space is stretched over it.
    fn drawing(&mut self, d: &Drawing, group: Option<[f32; 4]>, out: &mut String) {
        self.drawings += 1;
        let f = &d.float;
        let mut style = String::new();
        let inline = f.wrap == Wrap::Inline;
        let ([x0, y0, sx, sy], anchor) = match group {
            Some(g) => (g, ""),
            None if inline => ([0.0, 0.0, 1.0, 1.0], " text:anchor-type=\"as-char\""),
            None => {
                style.push_str(&place_props(f));
                let at = |v: f32, aligned: bool| if aligned { 0.0 } else { v };
                ([at(f.x, f.h_align.is_some()), at(f.y, f.v_align.is_some()), 1.0, 1.0], " text:anchor-type=\"paragraph\"")
            }
        };
        let (w, h) = (d.w * sx, d.h * sy);
        let name = format!("{anchor} draw:z-index=\"{0}\" draw:name=\"Drawing{0}\"", self.drawings);
        // Turned about its centre: ODF turns about the origin, then moves (ODF 1.3 §19.228).
        let place = if f.rot == 0.0 {
            format!(" svg:x=\"{}\" svg:y=\"{}\"", pt(x0), pt(y0))
        } else {
            let a = -f.rot.to_radians();
            let (cx, cy) = (x0 + w / 2.0, y0 + h / 2.0);
            let (tx, ty) = (cx - (w * a.cos() + h * a.sin()) / 2.0, cy - (h * a.cos() - w * a.sin()) / 2.0);
            format!(" draw:transform=\"rotate({a}) translate({} {})\"", pt(tx), pt(ty))
        };
        let size = format!(" svg:width=\"{}\" svg:height=\"{}\"", pt(w), pt(h));
        let desc = if f.alt.text.is_empty() { String::new() } else { format!("<svg:desc>{}</svg:desc>", x(&f.alt.text)) };
        match &d.what {
            Drawn::Group { w: gw, h: gh, children } => {
                let n = index_of(&mut self.graphic_styles, style);
                out.push_str(&format!("<draw:g draw:style-name=\"gr{n}\"{name}>{desc}"));
                let (sx, sy) = (if *gw > 0.0 { w / gw } else { 1.0 }, if *gh > 0.0 { h / gh } else { 1.0 });
                for (x, y, c) in children {
                    self.drawing(c, Some([x0 + x * sx, y0 + y * sy, sx, sy]), out);
                }
                out.push_str("</draw:g>");
            }
            Drawn::Picture(img) => {
                let href = self.picture(img);
                style.push_str(&clip_prop(img));
                let n = index_of(&mut self.graphic_styles, style);
                let alt = if img.alt.is_empty() { String::new() } else { format!("<svg:desc>{}</svg:desc>", x(&img.alt)) };
                out.push_str(&format!(
                    "<draw:frame draw:style-name=\"gr{n}\"{name}{place}{size}><draw:image xlink:href=\"{href}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\"/>{alt}</draw:frame>"
                ));
            }
            Drawn::Shape(s) => {
                // shortcut: a shape drawn point by point keeps only its text; its paths need draw:path.
                let drawn = s.kind != ShapeKind::Freeform;
                let (fill, stroke) = (s.fill.filter(|_| drawn), s.stroke.filter(|_| drawn));
                let hex = |c: Rgb| c.hex().to_ascii_lowercase();
                style.push_str(&match fill {
                    Some(c) => format!(" draw:fill=\"solid\" draw:fill-color=\"#{}\"", hex(c)),
                    None => " draw:fill=\"none\"".into(),
                });
                style.push_str(&match stroke {
                    Some(c) => format!(" draw:stroke=\"solid\" svg:stroke-color=\"#{}\" svg:stroke-width=\"{}\"", hex(c), pt(s.stroke_width)),
                    None => " draw:stroke=\"none\"".into(),
                });
                if s.text.is_some() {
                    for (side, v) in ["left", "top", "right", "bottom"].into_iter().zip(s.body.insets_pt()) {
                        style.push_str(&format!(" fo:padding-{side}=\"{}\"", pt(v)));
                    }
                    let v = match s.body.anchor {
                        VAlign::Center => "middle",
                        VAlign::Bottom => "bottom",
                        _ => "top",
                    };
                    style.push_str(&format!(" draw:textarea-vertical-align=\"{v}\" draw:textarea-horizontal-align=\"left\""));
                    if s.body.auto_fit {
                        style.push_str(" draw:auto-grow-height=\"true\"");
                    }
                }
                let text = s.text.as_ref().map_or(String::new(), |b| self.nested(b));
                if s.kind.is_open() {
                    for (n, on) in [("start", s.arrows.0), ("end", s.arrows.1)] {
                        if on {
                            style.push_str(&format!(" draw:marker-{n}=\"Arrow\" draw:marker-{n}-width=\"{}\"", pt(s.stroke_width.max(2.0) * 3.0)));
                        }
                    }
                }
                // Lines are written as they end up: Word puts a mirrored one that is turned elsewhere.
                let line = s.kind == ShapeKind::Line;
                let ends = [PathSeg::Move(0.0, 0.0), PathSeg::Line(w, h)];
                let segs = if line { Some(ends.to_vec()) } else { connector::connector_segs(s.kind, w, h) };
                if let Some(segs) = segs {
                    let n = index_of(&mut self.graphic_styles, style);
                    let (sin, cos) = f.rot.to_radians().sin_cos();
                    let (mut lo, mut hi) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
                    let mut at = |x: f32, y: f32| {
                        // A line of ours rises from its left end.
                        let x = if f.flip_h { w - x } else { x } - w / 2.0;
                        let y = if f.flip_v != line { h - y } else { y } - h / 2.0;
                        let p = (x0 + w / 2.0 + x * cos - y * sin, y0 + h / 2.0 + x * sin + y * cos);
                        lo = (lo.0.min(p.0), lo.1.min(p.1));
                        hi = (hi.0.max(p.0), hi.1.max(p.1));
                        p
                    };
                    let points: Vec<(char, Vec<(f32, f32)>)> = segs
                        .into_iter()
                        .map(|s| match s {
                            PathSeg::Move(x, y) => ('M', vec![at(x, y)]),
                            PathSeg::Line(x, y) => ('L', vec![at(x, y)]),
                            PathSeg::Cubic(a, b, c, d, x, y) => ('C', vec![at(a, b), at(c, d), at(x, y)]),
                            PathSeg::Close => ('Z', Vec::new()),
                        })
                        .collect();
                    if let [(_, a), (_, b)] = &points[..]
                        && let (Some(a), Some(b)) = (a.first(), b.first())
                    {
                        out.push_str(&format!(
                            "<draw:line draw:style-name=\"gr{n}\"{name} svg:x1=\"{}\" svg:y1=\"{}\" svg:x2=\"{}\" svg:y2=\"{}\">{desc}</draw:line>",
                            pt(a.0),
                            pt(a.1),
                            pt(b.0),
                            pt(b.1)
                        ));
                        return;
                    }
                    let (w, h) = (hi.0 - lo.0, hi.1 - lo.1);
                    let mut path = String::new();
                    for (c, ps) in points {
                        path.push(c);
                        for (x, y) in ps {
                            path.push_str(&format!(" {} {}", in_box(x - lo.0, w), in_box(y - lo.1, h)));
                        }
                        path.push(' ');
                    }
                    out.push_str(&format!(
                        "<draw:custom-shape draw:style-name=\"gr{n}\"{name} svg:x=\"{}\" svg:y=\"{}\" svg:width=\"{}\" svg:height=\"{}\">{desc}<draw:enhanced-geometry svg:viewBox=\"0 0 21600 21600\" draw:type=\"non-primitive\" draw:enhanced-path=\"{path}F N\"/></draw:custom-shape>",
                        pt(lo.0),
                        pt(lo.1),
                        pt(w),
                        pt(h)
                    ));
                    return;
                }
                let framed = s.text.is_some() && matches!(s.kind, ShapeKind::TextBox | ShapeKind::Rectangle | ShapeKind::Freeform);
                if framed {
                    let line = stroke.map_or("none".into(), |c| format!("{} solid #{}", pt(s.stroke_width), hex(c)));
                    let back = fill.map_or("transparent".into(), |c| format!("#{}", hex(c)));
                    style.push_str(&format!(" fo:border=\"{line}\" fo:background-color=\"{back}\""));
                    let n = index_of(&mut self.graphic_styles, style);
                    out.push_str(&format!(
                        "<draw:frame draw:style-name=\"gr{n}\"{name}{place}{size}><draw:text-box>{text}</draw:text-box>{desc}</draw:frame>"
                    ));
                    return;
                }
                let n = index_of(&mut self.graphic_styles, style);
                out.push_str(&format!(
                    "<draw:custom-shape draw:style-name=\"gr{n}\"{name}{place}{size}>{desc}{text}<draw:enhanced-geometry svg:viewBox=\"0 0 21600 21600\" draw:type=\"non-primitive\" draw:text-areas=\"0 0 21600 21600\" draw:enhanced-path=\"{}\"/></draw:custom-shape>",
                    shape_path(s, w, h, f)
                ));
            }
        }
    }

    /// The text of a note or comment, written while a paragraph is open.
    fn nested(&mut self, blocks: &[FBlock]) -> String {
        let style = std::mem::take(&mut self.cur_style);
        let chain = std::mem::take(&mut self.chain);
        let text = std::mem::take(&mut self.para_text);
        let (part, list_at, open_ins) = (self.part, self.list_at.take(), self.open_ins.take());
        let mut out = String::new();
        self.blocks(blocks, &mut out, 1);
        self.close_ins(&mut out);
        (self.cur_style, self.chain, self.para_text) = (style, chain, text);
        (self.part, self.list_at, self.open_ins) = (part, list_at, open_ins);
        if out.is_empty() {
            out.push_str("<text:p/>");
        }
        out
    }

    /// Paragraph `p`, or with `chain` the paragraphs joined at deleted paragraph marks (`p`
    /// is the first).
    fn para_in(&mut self, p: &Para, chain: Option<&Vec<Para>>, out: &mut String) {
        let paras: &[Para] = chain.map(|c| c.as_slice()).unwrap_or(std::slice::from_ref(p));
        let start = self.master.take();
        self.chain = chain.map(|c| c.iter().map(|q| self.para_style(q)).collect()).unwrap_or_default();
        self.part = 0;
        let text = if chain.is_none() { Self::whole_text(p) } else { String::new() };
        let style = self.para_style_at(p, start.as_ref(), &text);
        self.para_text = text;
        self.cur_style = style.clone();
        let tag = match p.kind {
            Kind::Heading(n) => {
                out.push_str(&format!("<text:h text:style-name=\"{style}\" text:outline-level=\"{}\">", n.clamp(1, 6)));
                "</text:h>"
            }
            _ => {
                out.push_str(&format!("<text:p text:style-name=\"{style}\">"));
                "</text:p>"
            }
        };
        let tracked = paras.len() > 1 || p.inlines.iter().filter_map(Inline::fmt).any(|f| f.ins.is_some() || f.del.is_some());
        if tracked {
            let mut items = Vec::new();
            for (k, q) in paras.iter().enumerate() {
                items.extend(q.inlines.iter().map(Item::Inl));
                if k + 1 < paras.len() {
                    items.push(Item::Mark(q));
                }
            }
            self.items(&items, out);
        } else {
            self.close_ins(out);
            self.plain_inlines(&p.inlines, out);
        }
        // An inserted paragraph mark: the insertion runs on past the paragraph's end.
        match paras.last().and_then(|q| q.mark_ins.as_deref()) {
            Some(m) => self.open_ins(m, out),
            None => self.close_ins(out),
        }
        out.push_str(tag);
        self.chain.clear();
        self.para_text.clear();
    }

    fn blocks(&mut self, blocks: &[FBlock], out: &mut String, depth: usize) {
        let joined = join_deleted_marks(blocks);
        let (blocks, chains) = match &joined {
            Some((b, c)) => (b.as_slice(), Some(c)),
            None => (blocks, None),
        };
        let chain = |i: usize| chains.and_then(|c| c.get(&i));
        let mut i = 0;
        while let Some(b) = blocks.get(i) {
            // Only the first top-level block of a section starts its page.
            if depth == 0 {
                self.master = self.pending_start.take();
            }
            match b {
                FBlock::Table(t) => {
                    if depth < model::MAX_DEPTH {
                        self.table(t, out, depth);
                    }
                    i += 1;
                }
                FBlock::Para(p) if p.list.is_some() => {
                    let start = i;
                    let num = p.list.map_or(0, |l| l.num);
                    while let Some(FBlock::Para(q)) = blocks.get(i)
                        && q.list.is_some_and(|l| l.num == num)
                    {
                        i += 1;
                    }
                    let first = !self.list_styles.contains(&num);
                    let lname = format!("L{}", index_of(&mut self.list_styles, num));
                    // Word's lists of one definition go on counting, but for one with a start of its own.
                    let (def, restarts) = self.numbering.num(num).map_or((0, true), |n| (n.abstract_id, !n.start_overrides.is_empty()));
                    // Open lists: per level, whether a list-item is open.
                    let mut stack: Vec<bool> = Vec::new();
                    for (qi, q) in blocks.get(start..i).unwrap_or(&[]).iter().enumerate() {
                        let FBlock::Para(q) = q else { continue };
                        let lv = q.list.map(|l| l.level.min(8) as usize).unwrap_or(0);
                        while stack.len() > lv + 1 {
                            if stack.pop() == Some(true) {
                                out.push_str("</text:list-item>");
                            }
                            out.push_str("</text:list>");
                        }
                        while stack.len() < lv + 1 {
                            if let Some(top) = stack.last_mut()
                                && !*top
                            {
                                out.push_str("<text:list-item>");
                                *top = true;
                            }
                            if stack.is_empty() {
                                self.lists += 1;
                                let id = format!("lst{}", self.lists);
                                // Continue-list names a list by its xml:id, whatever its style (ODF 1.3 §19.743).
                                let cont = match self.last_list.get(&def).filter(|_| !(first && restarts)) {
                                    Some(prev) => format!(" text:continue-list=\"{prev}\""),
                                    None => String::new(),
                                };
                                self.last_list.insert(def, id.clone());
                                out.push_str(&format!("<text:list xml:id=\"{id}\" text:style-name=\"{lname}\"{cont}>"));
                            } else {
                                out.push_str("<text:list>");
                            }
                            stack.push(false);
                        }
                        if let Some(top) = stack.last_mut() {
                            if *top {
                                out.push_str("</text:list-item>");
                            }
                            *top = true;
                        }
                        out.push_str("<text:list-item>");
                        self.list_at = self.numbering.level(num, lv as u8).map(|l| (l.indent, -l.hanging));
                        self.para_in(q, chain(start + qi), out);
                        self.list_at = None;
                    }
                    while let Some(open) = stack.pop() {
                        if open {
                            out.push_str("</text:list-item>");
                        }
                        out.push_str("</text:list>");
                    }
                    out.push('\n');
                }
                FBlock::Para(p) => {
                    self.para_in(p, chain(i), out);
                    out.push('\n');
                    i += 1;
                }
            }
        }
    }

    /// The style of a cell: its padding (else the table's `margins`), borders, shading and alignment.
    fn cell_style(&mut self, c: &Cell, margins: [f32; 4], borderless: bool) -> String {
        let mut props = String::new();
        for (side, v) in ["top", "left", "bottom", "right"].into_iter().zip(c.margins.unwrap_or(margins)) {
            props.push_str(&format!(" fo:padding-{side}=\"{}\"", pt(v)));
        }
        match c.borders {
            Some(b) => {
                for (side, b) in [("top", b.top), ("left", b.left), ("bottom", b.bottom), ("right", b.right)] {
                    props.push_str(&format!(" fo:border-{side}=\"{}\"", border_value(b)));
                }
            }
            None if borderless => props.push_str(" fo:border=\"none\""),
            None => props.push_str(" fo:border=\"0.5pt solid #000000\""),
        }
        if let Some(c) = c.shading {
            props.push_str(&format!(" fo:background-color=\"#{}\"", c.hex().to_ascii_lowercase()));
        }
        match c.valign {
            Some(VAlign::Center) => props.push_str(" style:vertical-align=\"middle\""),
            Some(VAlign::Bottom) => props.push_str(" style:vertical-align=\"bottom\""),
            _ => {}
        }
        format!("Cell{}", index_of(&mut self.cell_styles, props))
    }

    fn table(&mut self, t: &FTable, out: &mut String, depth: usize) {
        self.close_ins(out);
        let cols = t.cols().max(1);
        let widths: Vec<f32> = if t.widths.len() == cols && t.widths.iter().all(|w| w.is_finite() && *w > 0.0) {
            t.widths.clone()
        } else {
            vec![468.0 / cols as f32; cols]
        };
        // A table has no place of its own in ODF: a floating one keeps where it is across the page.
        use wordcraft_doc::para::FloatAlign;
        let across = t.float.and_then(|f| f.h_align).and_then(|a| match a {
            FloatAlign::Center => Some(Align::Center),
            FloatAlign::End => Some(Align::Right),
            _ => None,
        });
        let mut place = match across.or(t.align) {
            Some(Align::Center) => " table:align=\"center\"".to_string(),
            Some(Align::Right) => " table:align=\"right\"".to_string(),
            _ => format!(" table:align=\"left\" fo:margin-left=\"{}\"", pt(t.indent.unwrap_or(0.0))),
        };
        place.push_str(" table:border-model=\"collapsing\"");
        let margins = t.margins.unwrap_or([0.0, 5.4, 0.0, 5.4]);
        self.tables.push((widths, place));
        self.table_starts.push(self.master.take());
        let tn = self.tables.len();
        out.push_str(&format!("<table:table table:name=\"Table{tn}\" table:style-name=\"Table{tn}\">"));
        for c in 0..cols {
            out.push_str(&format!("<table:table-column table:style-name=\"Table{tn}.C{}\"/>", c + 1));
        }
        let header_rows = t.rows.iter().take_while(|r| !r.is_empty() && r.iter().all(|c| c.header)).count();
        for (ri, row) in t.rows.iter().enumerate() {
            if ri == 0 && header_rows > 0 {
                out.push_str("<table:table-header-rows>");
            }
            match t.heights.get(ri).copied().flatten() {
                Some((h, exact)) => {
                    let name = if exact { "row-height" } else { "min-row-height" };
                    let n = index_of(&mut self.row_styles, format!(" style:{name}=\"{}\"", pt(h)));
                    out.push_str(&format!("<table:table-row table:style-name=\"Row{n}\">"));
                }
                None => out.push_str("<table:table-row>"),
            }
            let mut g = 0usize;
            for c in row {
                let span = c.colspan.clamp(1, 63) as usize;
                g += span;
                if c.covered {
                    for _ in 0..span {
                        out.push_str("<table:covered-table-cell/>");
                    }
                    continue;
                }
                let st = self.cell_style(c, margins, t.borderless);
                let mut attrs = format!(" table:style-name=\"{st}\" office:value-type=\"string\"");
                if span > 1 {
                    attrs.push_str(&format!(" table:number-columns-spanned=\"{span}\""));
                }
                if c.rowspan > 1 {
                    attrs.push_str(&format!(" table:number-rows-spanned=\"{}\"", c.rowspan));
                }
                out.push_str(&format!("<table:table-cell{attrs}>"));
                if c.blocks.is_empty() {
                    out.push_str("<text:p text:style-name=\"Standard\"/>");
                }
                self.blocks(&c.blocks, out, depth + 1);
                self.close_ins(out);
                out.push_str("</table:table-cell>");
                for _ in 1..span {
                    out.push_str("<table:covered-table-cell/>");
                }
            }
            for _ in g..cols {
                out.push_str("<table:table-cell office:value-type=\"string\"><text:p/></table:table-cell>");
            }
            out.push_str("</table:table-row>");
            if ri + 1 == header_rows {
                out.push_str("</table:table-header-rows>");
            }
        }
        out.push_str("</table:table>\n");
    }

    /// The levels of the lists used, with the numbers of their list and level (from 1).
    fn list_levels(&self) -> impl Iterator<Item = (usize, usize, Level)> + '_ {
        let level = |num, l: u8| {
            let mut level = self.numbering.level(num, l)?.clone();
            if let Some((_, s)) = self.numbering.num(num)?.start_overrides.iter().find(|(k, _)| *k == l) {
                level.start = *s;
            }
            Some(level)
        };
        self.list_styles.iter().enumerate().flat_map(move |(i, num)| (0..9u8).filter_map(move |l| Some((i + 1, usize::from(l) + 1, level(*num, l)?))))
    }

    /// The font declarations the automatic styles need: the labels'.
    fn font_faces(&self) -> String {
        let mut s = String::new();
        let mut seen: Vec<String> = Vec::new();
        for font in self.list_levels().filter_map(|(_, _, l)| l.chr.font) {
            if seen.contains(&font) {
                continue;
            }
            let charset =
                if matches!(font.as_str(), "Symbol" | "Webdings") || font.starts_with("Wingdings") { " style:font-charset=\"x-symbol\"" } else { "" };
            let name = x(&font.replace('\'', ""));
            s.push_str(&format!("<style:font-face style:name=\"{name}\" svg:font-family=\"'{name}'\"{charset}/>"));
            seen.push(font);
        }
        if s.is_empty() { s } else { format!("<office:font-face-decls>{s}</office:font-face-decls>") }
    }

    /// The automatic styles of what was written.
    fn automatic_styles(&self) -> String {
        let mut s = String::new();
        for (props, n) in &self.text_styles {
            s.push_str(&format!("<style:style style:name=\"{n}\" style:family=\"text\"><style:text-properties{props}/></style:style>"));
        }
        for ((parent, inner, master), n) in &self.para_styles {
            let master = if master.is_empty() { String::new() } else { format!(" style:master-page-name=\"{}\"", x(master)) };
            s.push_str(&format!(
                "<style:style style:name=\"{n}\" style:family=\"paragraph\" style:parent-style-name=\"{parent}\"{master}>{inner}</style:style>"
            ));
        }
        let mut labels = String::new();
        let mut open = 0;
        for (i, lv, l) in self.list_levels() {
            if i != open {
                labels.push_str(if open == 0 { "" } else { "</text:list-style>" });
                labels.push_str(&format!("<text:list-style style:name=\"L{i}\">"));
                open = i;
            }
            // The label's formatting is named by a text style too: Word reads it only there.
            let font = l.chr.font.as_ref().map_or(String::new(), |f| format!(" style:font-name=\"{}\"", x(&f.replace('\'', ""))));
            let text = text_props(&model::plain_fmt(&CharProps { font: None, ..l.chr.clone() }, false)) + &font;
            let (named, text) = if text.is_empty() {
                (String::new(), text)
            } else {
                s.push_str(&format!("<style:style style:name=\"L{i}_{lv}\" style:family=\"text\"><style:text-properties{text}/></style:style>"));
                (format!(" text:style-name=\"L{i}_{lv}\""), format!("<style:text-properties{text}/>"))
            };
            let align = match l.align {
                Align::Center => " fo:text-align=\"center\"",
                Align::Right => " fo:text-align=\"end\"",
                _ => "",
            };
            let follow = match l.suffix {
                LevelSuffix::Tab => format!("listtab\" text:list-tab-stop-position=\"{}", pt(l.tab.unwrap_or(l.indent))),
                LevelSuffix::Space => "space".into(),
                LevelSuffix::Nothing => "nothing".into(),
            };
            let props = format!(
                "<style:list-level-properties text:list-level-position-and-space-mode=\"label-alignment\"{align}><style:list-level-label-alignment text:label-followed-by=\"{follow}\" fo:text-indent=\"{}\" fo:margin-left=\"{}\"/></style:list-level-properties>",
                pt(-l.hanging),
                pt(l.indent)
            );
            if l.format == NumFormat::Bullet {
                labels.push_str(&format!(
                    "<text:list-level-style-bullet text:level=\"{lv}\"{named} text:bullet-char=\"{}\">{props}{text}</text:list-level-style-bullet>",
                    x(&l.text)
                ));
            } else {
                labels.push_str(&format!(
                    "<text:list-level-style-number text:level=\"{lv}\"{named}{} text:start-value=\"{}\">{props}{text}</text:list-level-style-number>",
                    label_attrs(&l),
                    l.start.max(1)
                ));
            }
        }
        s.push_str(&labels);
        s.push_str(if open == 0 { "" } else { "</text:list-style>" });
        for (i, props) in self.graphic_styles.iter().enumerate() {
            s.push_str(&format!("<style:style style:name=\"gr{}\" style:family=\"graphic\"><style:graphic-properties{props}/></style:style>", i + 1));
        }
        for (i, (widths, place)) in self.tables.iter().enumerate() {
            let tn = i + 1;
            let total: f32 = widths.iter().sum();
            let (master, number) = match self.table_starts.get(i).and_then(Option::as_ref) {
                Some((m, n)) => {
                    (format!(" style:master-page-name=\"{}\"", x(m)), n.map(|n| format!(" style:page-number=\"{n}\"")).unwrap_or_default())
                }
                None => (String::new(), String::new()),
            };
            s.push_str(&format!(
                "<style:style style:name=\"Table{tn}\" style:family=\"table\"{master}><style:table-properties style:width=\"{}\"{place}{number}/></style:style>",
                pt(total)
            ));
            for (c, w) in widths.iter().enumerate() {
                s.push_str(&format!(
                    "<style:style style:name=\"Table{tn}.C{}\" style:family=\"table-column\"><style:table-column-properties style:column-width=\"{}\"/></style:style>",
                    c + 1,
                    pt(*w)
                ));
            }
        }
        for (i, props) in self.cell_styles.iter().enumerate() {
            s.push_str(&format!(
                "<style:style style:name=\"Cell{}\" style:family=\"table-cell\"><style:table-cell-properties{props}/></style:style>",
                i + 1
            ));
        }
        for (i, props) in self.row_styles.iter().enumerate() {
            s.push_str(&format!(
                "<style:style style:name=\"Row{}\" style:family=\"table-row\"><style:table-row-properties{props}/></style:style>",
                i + 1
            ));
        }
        for st in &self.section_styles {
            s.push_str(st);
        }
        s
    }

    /// The headers and footers of a master page: `parts` are the ids of the header's and footer's
    /// default, first-page and even-page text; what the pages differ in and has no text is blank.
    fn master_parts(&mut self, doc: &Document, parts: &[[Option<u32>; 3]; 2]) -> [String; 2] {
        let even = doc.settings.even_odd_headers;
        let looks = self.looks.clone();
        std::array::from_fn(|k| {
            let tag = if k == 0 { "header" } else { "footer" };
            let [default, _, left] = parts.get(k).copied().unwrap_or_default();
            if default.is_none() && (left.is_none() || !even) {
                return String::new();
            }
            let mut o = String::new();
            for (suffix, id, on) in [("", default, true), ("-left", left, even)] {
                if on {
                    // Sections mostly share their headers.
                    if !self.stories.contains_key(&id) {
                        let text = self.nested(&id.map(|id| model::part_flow(doc, &looks, id)).unwrap_or_default());
                        self.stories.insert(id, text);
                    }
                    let text = self.stories.get(&id).map_or("", String::as_str);
                    self.story_len += text.len();
                    if self.story_len > model::MAX_STORY_TEXT {
                        break;
                    }
                    o.push_str(&format!("<style:{tag}{suffix}>{text}</style:{tag}{suffix}>"));
                }
            }
            o
        })
    }
}

/// The number (from 1) of `props` among the styles `all`, added when new.
fn index_of<T: PartialEq>(all: &mut Vec<T>, props: T) -> usize {
    match all.iter().position(|p| *p == props) {
        Some(k) => k + 1,
        None => {
            all.push(props);
            all.len()
        }
    }
}

/// The graphic properties that place a drawing beside the text (ODF 1.3 §20.394 and on).
fn place_props(f: &Float) -> String {
    let pos = |a: Option<FloatAlign>, names: [&'static str; 4]| match a {
        None => names[0],
        Some(FloatAlign::Start | FloatAlign::Inside) => names[1],
        Some(FloatAlign::Center) => names[2],
        Some(FloatAlign::End | FloatAlign::Outside) => names[3],
    };
    let rel_h = match f.h_rel {
        Anchor::Page => "page",
        Anchor::Margin => "page-content",
        _ => "paragraph",
    };
    let rel_v = match f.v_rel {
        Anchor::Page => "page",
        Anchor::Margin => "page-content",
        _ => "paragraph",
    };
    let wrap = match (f.wrap, f.wrap_text) {
        (Wrap::BehindText, _) => "run-through\" style:run-through=\"background",
        (Wrap::InFrontOfText | Wrap::Inline, _) => "run-through\" style:run-through=\"foreground",
        (Wrap::TopAndBottom, _) => "none",
        (_, WrapText::BothSides) => "parallel",
        (_, WrapText::Left) => "left",
        (_, WrapText::Right) => "right",
        (_, WrapText::Largest) => "biggest",
    };
    let dist = pt(f.dist);
    format!(
        " style:horizontal-pos=\"{}\" style:horizontal-rel=\"{rel_h}\" style:vertical-pos=\"{}\" style:vertical-rel=\"{rel_v}\" style:wrap=\"{wrap}\" style:flow-with-text=\"false\" fo:margin-left=\"{dist}\" fo:margin-right=\"{dist}\" fo:margin-top=\"{}\" fo:margin-bottom=\"{}\"",
        pos(f.h_align, ["from-left", "left", "center", "right"]),
        pos(f.v_align, ["from-top", "top", "middle", "bottom"]),
        pt(f.dist_top),
        pt(f.dist_bottom)
    )
}

/// The enhanced path (ODF 1.3 §19.145) of shape `s` drawn `w` × `h`, in a 21600 × 21600 space.
fn shape_path(s: &Shape, w: f32, h: f32, f: &Float) -> String {
    let outline = closed_outline(s.kind, w, h, s.corner);
    let n = |v: f32, flip: bool| in_box(if flip { 1.0 - v } else { v }, 1.0);
    let points: Vec<String> = outline.iter().map(|(x, y)| format!("{} {}", n(*x, f.flip_h), n(*y, f.flip_v))).collect();
    format!("M {} Z N", points.join(" L "))
}

/// `v` of `of` in the space a path is drawn in, 21,600 across.
fn in_box(v: f32, of: f32) -> i64 {
    (if of > 0.0 { v / of } else { 0.0 } * 21_600.0).round() as i64
}

/// The attributes of a numbered level's label. ODF has one text before all the numbers, one after
/// them and dots between.
// shortcut: other text between numbers becomes a dot, and formats ODF doesn't name are decimal.
fn label_attrs(l: &Level) -> String {
    let format = match l.format {
        NumFormat::None => return " style:num-format=\"\"".into(),
        NumFormat::LowerLetter => "a",
        NumFormat::UpperLetter => "A",
        NumFormat::LowerRoman => "i",
        NumFormat::UpperRoman => "I",
        _ => "1",
    };
    // `%1.%2)` cut at each `%`: what is before the first number, then a digit and what follows it.
    let mut parts = l.text.split('%');
    let before = parts.next().unwrap_or("");
    let numbers: Vec<&str> = parts.collect();
    let Some(after) = numbers.last() else { return format!(" style:num-prefix=\"{}\" style:num-format=\"\"", x(before)) };
    let levels = if numbers.len() > 1 { format!(" text:display-levels=\"{}\"", numbers.len()) } else { String::new() };
    let part = |name: &str, v: &str| if v.is_empty() { String::new() } else { format!(" style:num-{name}=\"{}\"", x(v)) };
    let after: String = after.chars().skip(1).collect();
    format!("{}{} style:num-format=\"{format}\"{levels}", part("prefix", before), part("suffix", &after))
}

/// One piece of a paragraph being written: an inline, or the deleted mark of a paragraph
/// joined to the next one.
enum Item<'a> {
    Inl(&'a Inline),
    Mark(&'a Para),
}

impl Item<'_> {
    /// Its tracked insertion and deletion.
    fn marks(&self) -> (Option<&RevMark>, Option<&RevMark>) {
        match self {
            Item::Inl(i) => i.fmt().map_or((None, None), |f| (f.ins.as_ref(), f.del.as_ref())),
            Item::Mark(p) => (p.mark_ins.as_deref(), p.mark_del.as_deref()),
        }
    }

    /// What a run of content is written as: deleted content is one region whatever was
    /// inserted inside it, so only its deletion counts.
    fn segment(&self) -> (Option<&RevMark>, Option<&RevMark>) {
        match self.marks() {
            (_, Some(del)) => (None, Some(del)),
            k => k,
        }
    }

    fn inline(&self) -> Option<&Inline> {
        match self {
            Item::Inl(i) => Some(i),
            Item::Mark(_) => None,
        }
    }
}

/// Close the insertion open in `st`.
fn ins_close(st: &mut Option<(RevMark, String)>, out: &mut String) {
    if let Some((_, ct)) = st.take() {
        out.push_str(&format!("<text:change-end text:change-id=\"{ct}\"/>"));
    }
}

/// `blocks` with each run of paragraphs joined at tracked deleted paragraph marks (ODF keeps
/// such a deletion inside one body paragraph): the first paragraph stands for the run, and the
/// whole run is returned by its index. `None` when nothing is joined. A deleted mark with no
/// paragraph after it (before a table, at the end) is written as a plain mark.
#[allow(clippy::type_complexity)]
fn join_deleted_marks(blocks: &[FBlock]) -> Option<(Vec<FBlock>, HashMap<usize, Vec<Para>>)> {
    if !blocks.iter().any(|b| matches!(b, FBlock::Para(p) if p.mark_del.is_some())) {
        return None;
    }
    let mut out = Vec::with_capacity(blocks.len());
    let mut chains = HashMap::new();
    let mut i = 0;
    while let Some(b) = blocks.get(i) {
        i += 1;
        let FBlock::Para(p) = b else {
            out.push(b.clone());
            continue;
        };
        let mut chain = vec![p.clone()];
        while chain.last().is_some_and(|q| q.mark_del.is_some())
            && let Some(FBlock::Para(q)) = blocks.get(i)
        {
            chain.push(q.clone());
            i += 1;
        }
        if chain.len() > 1 {
            chains.insert(out.len(), chain);
        }
        out.push(FBlock::Para(p.clone()));
    }
    Some((out, chains))
}

/// Now, as an `xsd:dateTime` (UTC).
fn now_iso() -> String {
    let t = now_unix();
    let (days, secs) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    // Days since 1970-01-01 → civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", secs / 3600, secs / 60 % 60, secs % 60)
}

/// Seconds since the Unix epoch: the system clock, or the browser's on the web.
fn now_unix() -> i64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now().duration_since(UNIX_EPOCH).ok().and_then(|d| i64::try_from(d.as_secs()).ok()).unwrap_or(0)
    }
    // `SystemTime::now()` panics on wasm32-unknown-unknown, so ask the browser's clock.
    #[cfg(target_arch = "wasm32")]
    {
        let ms = js_sys::Date::now();
        if ms.is_finite() && ms > 0.0 { (ms / 1000.0) as i64 } else { 0 }
    }
}

/// `style:columns` (ODF 1.3 §17.12) of equal columns with their gap and, when on, the line between.
fn columns_xml(c: &Columns) -> String {
    let sep = if c.separator { "<style:column-sep style:width=\"0.5pt\" style:style=\"solid\" style:color=\"#000000\"/>" } else { "" };
    format!("<style:columns fo:column-count=\"{}\" fo:column-gap=\"{}\">{sep}</style:columns>", c.count.clamp(1, 45), pt(c.space))
}

/// A page style to write: name, setup, header and footer, and those of the pages after the first
/// when it has its own.
type PageStyle = (String, SectionProps, [String; 2], Option<[String; 2]>);

/// One master page per entry of `pages`, each with its own page layout `pm1`, `pm2`… (§16.5, §16.9);
/// the first is the default one, "Standard".
fn styles_xml(pages: &[PageStyle], looks: &Looks, tab: f32, parts: &Writer) -> String {
    let mut s = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-styles {NS}>{}<office:styles>", parts.font_faces());
    // The arrowhead that lines name.
    s.push_str("<draw:marker draw:name=\"Arrow\" svg:viewBox=\"0 0 20 30\" svg:d=\"m10 0-10 30h20z\"/>");
    let normal = looks.of(Kind::Normal);
    // Every value, so that nothing is left to a reader's own defaults.
    let none = Look { spacing: Spacing::default(), align: None, ..Default::default() };
    s.push_str(&format!(
        "<style:default-style style:family=\"paragraph\">{}</style:default-style>",
        look_xml(&normal, &none).replacen(
            "<style:paragraph-properties",
            &format!("<style:paragraph-properties style:tab-stop-distance=\"{}\"", pt(tab)),
            1
        )
    ));
    s.push_str("<style:style style:name=\"Standard\" style:family=\"paragraph\" style:class=\"text\"/>");
    for (kind, _) in model::STYLED {
        let name = parent_style(kind);
        let more = match kind {
            Kind::Heading(n) => format!(" style:next-style-name=\"Standard\" style:default-outline-level=\"{n}\" style:class=\"text\""),
            Kind::Title => " style:class=\"chapter\"".to_string(),
            _ => " style:class=\"html\"".to_string(),
        };
        s.push_str(&format!(
            "<style:style style:name=\"{name}\" style:display-name=\"{}\" style:family=\"paragraph\" style:parent-style-name=\"Standard\"{more}>{}</style:style>",
            name.replace("_20_", " "),
            look_xml(&looks.of(kind), &normal)
        ));
    }
    s.push_str("</office:styles><office:automatic-styles>");
    s.push_str(&parts.automatic_styles());
    for (i, (_, sec, text, _)) in pages.iter().enumerate() {
        // A page of several columns carries them in its layout.
        let cols = if sec.columns.count > 1 { columns_xml(&sec.columns) } else { String::new() };
        // With a header the page's margin is the header's distance, and the header takes the rest.
        let mut areas = String::new();
        let mut margin = |tag: &str, text: &str, margin: f32, at: f32| {
            if text.is_empty() {
                return margin;
            }
            let at = at.min(margin);
            areas.push_str(&format!(
                "<style:{tag}-style><style:header-footer-properties style:dynamic-spacing=\"true\" fo:min-height=\"{}\"/></style:{tag}-style>",
                pt(margin - at)
            ));
            at
        };
        let top = margin("header", &text[0], sec.margin_top, sec.header);
        let bottom = margin("footer", &text[1], sec.margin_bottom, sec.footer);
        s.push_str(&format!(
            "<style:page-layout style:name=\"pm{}\"><style:page-layout-properties fo:page-width=\"{}\" fo:page-height=\"{}\" fo:margin-top=\"{}\" fo:margin-bottom=\"{}\" fo:margin-left=\"{}\" fo:margin-right=\"{}\" style:print-orientation=\"{}\">{cols}</style:page-layout-properties>{areas}</style:page-layout>",
            i + 1,
            pt(sec.page_w),
            pt(sec.page_h),
            pt(top),
            pt(bottom),
            pt(sec.margin_left),
            pt(sec.margin_right),
            if sec.page_w > sec.page_h { "landscape" } else { "portrait" }
        ));
    }
    s.push_str("</office:automatic-styles><office:master-styles>");
    for (i, (name, _, [header, footer], next)) in pages.iter().enumerate() {
        let (name, layout) = (x(name), i + 1);
        let follow = if next.is_some() { format!(" style:next-style-name=\"{name}Next\"") } else { String::new() };
        s.push_str(&format!(
            "<style:master-page style:name=\"{name}\" style:page-layout-name=\"pm{layout}\"{follow}>{header}{footer}</style:master-page>"
        ));
        if let Some([header, footer]) = next {
            s.push_str(&format!(
                "<style:master-page style:name=\"{name}Next\" style:page-layout-name=\"pm{layout}\">{header}{footer}</style:master-page>"
            ));
        }
    }
    s.push_str("</office:master-styles></office:document-styles>\n");
    s
}

fn meta_xml(m: &Meta) -> String {
    let mut s = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-meta {NS}><office:meta><meta:generator>{}</meta:generator>",
        option_env!("OFFICE_PRODUCT_NAME").unwrap_or("WordCraft")
    );
    if !m.title.is_empty() {
        s.push_str(&format!("<dc:title>{}</dc:title>", x(&m.title)));
    }
    if !m.subject.is_empty() {
        s.push_str(&format!("<dc:subject>{}</dc:subject>", x(&m.subject)));
    }
    if !m.description.is_empty() {
        s.push_str(&format!("<dc:description>{}</dc:description>", x(&m.description)));
    }
    if !m.author.is_empty() {
        s.push_str(&format!("<meta:initial-creator>{}</meta:initial-creator><dc:creator>{}</dc:creator>", x(&m.author), x(&m.author)));
    }
    for k in m.keywords.split([',', ';']).map(str::trim).filter(|k| !k.is_empty()) {
        s.push_str(&format!("<meta:keyword>{}</meta:keyword>", x(k)));
    }
    if !m.created.is_empty() {
        s.push_str(&format!("<meta:creation-date>{}</meta:creation-date>", x(m.created.trim_end_matches('Z'))));
    }
    s.push_str("</office:meta></office:document-meta>\n");
    s
}

/// The sections of a flow: each one's setup and the top-level blocks it holds. A paragraph that
/// carries a section's properties ends it; the document's last section follows the last such
/// paragraph (and is left out when nothing follows it, unless it is the only one).
fn flow_sections(blocks: &[FBlock], last: &SectionProps) -> Vec<(SectionProps, std::ops::Range<usize>)> {
    let mut out = Vec::new();
    let mut from = 0;
    for (i, b) in blocks.iter().enumerate() {
        if let FBlock::Para(p) = b
            && let Some(s) = &p.section
        {
            out.push(((**s).clone(), from..i + 1));
            from = i + 1;
        }
    }
    if from < blocks.len() || out.is_empty() {
        out.push((last.clone(), from..blocks.len()));
    }
    out
}

/// Write an `.odt` package.
pub fn export(doc: &Document) -> Result<Vec<u8>, String> {
    let mut flow = model::from_doc_tracked(doc);
    flow.blocks = model::prepared(std::mem::take(&mut flow.blocks), doc.settings.split_page_break_and_mark);
    let mut w =
        Writer { looks: flow.looks.clone(), numbering: flow.numbering.clone(), comments: std::mem::take(&mut flow.comments), ..Default::default() };
    // Headers and footers are in styles.xml, with automatic styles of their own.
    let mut hw = Writer { looks: flow.looks.clone(), numbering: flow.numbering.clone(), header: true, ..Default::default() };
    // The headers and footers in force: a section has those of the one before that it doesn't replace.
    let mut parts = [[None; 3]; 2];
    let mut body = String::new();
    let sections = flow_sections(&flow.blocks, &doc.last_section);
    // One master page per section that starts a page; the first one is "Standard".
    let mut pages: Vec<PageStyle> = Vec::new();
    // The columns of the page in force: a continuous section with others is a `text:section`.
    let mut page_cols = Columns::default();
    for (k, (sec, range)) in sections.iter().enumerate() {
        for (slots, set) in parts.iter_mut().zip([sec.headers, sec.footers]) {
            for (slot, id) in slots.iter_mut().zip([set.default, set.first, set.even]) {
                *slot = id.or(*slot);
            }
        }
        let new_page = k == 0 || sec.start != SectionStart::Continuous;
        if new_page {
            let name = if k == 0 { "Standard".to_string() } else { format!("Page{}", pages.len() + 1) };
            let mut text = hw.master_parts(doc, &parts);
            let mut next = None;
            if sec.title_page {
                // A first page of its own is a page style that the usual one follows: Word calls a
                // file with `style:header-first` (ODF 1.3) corrupt.
                let mut first = hw.master_parts(doc, &parts.map(|[_, first, _]| [first, None, None]));
                // An area nothing is in holds no text down.
                let spacing = Spacing { before: Some(0.0), after: Some(0.0), line: Some(LineSpacing::Exactly(1.0)), ..Default::default() };
                let nothing = hw.nested(&[FBlock::Para(Para { spacing, ..Default::default() })]);
                for (k, tag) in ["header", "footer"].into_iter().enumerate() {
                    // They share a layout, so both have the area or neither has.
                    let empty = format!("<style:{tag}>{nothing}</style:{tag}>");
                    match (first[k].is_empty(), text[k].is_empty()) {
                        (true, false) => first[k] = empty,
                        (false, true) => text[k] = empty,
                        _ => {}
                    }
                }
                next = Some(std::mem::replace(&mut text, first));
            }
            pages.push((name.clone(), sec.clone(), text, next));
            page_cols = sec.columns.clone();
            // The first section needs its paragraph to name the page only to restart numbering, and
            // for Word when another page style follows.
            if k > 0 || sec.page_num_start.is_some() || sec.title_page {
                w.pending_start = Some((name, sec.page_num_start));
            }
        }
        // A continuous section whose columns differ from the page's is a `text:section` (§5.4)
        // with them (one column included). A restart of page numbering isn't written for it: ODF
        // applies `style:page-number` only together with a master page.
        let wrapped = k > 0
            && sec.start == SectionStart::Continuous
            && (sec.columns.count != page_cols.count || (sec.columns.count > 1 && sec.columns != page_cols));
        if wrapped {
            w.close_ins(&mut body);
            let n = w.section_styles.len() + 1;
            w.section_styles.push(format!(
                "<style:style style:name=\"Sect{n}\" style:family=\"section\"><style:section-properties>{}</style:section-properties></style:style>",
                columns_xml(&sec.columns)
            ));
            body.push_str(&format!("<text:section text:style-name=\"Sect{n}\" text:name=\"Section{n}\">"));
        }
        w.blocks(flow.blocks.get(range.clone()).unwrap_or(&[]), &mut body, 0);
        w.pending_start = None;
        if wrapped {
            w.close_ins(&mut body);
            body.push_str("</text:section>\n");
        }
    }
    w.close_ins(&mut body);
    let tracked = if w.regions.is_empty() && !doc.settings.track_changes {
        String::new()
    } else {
        format!("<text:tracked-changes text:track-changes=\"{}\">{}</text:tracked-changes>\n", doc.settings.track_changes, w.regions.concat())
    };
    let content = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-content {NS}>{}<office:automatic-styles>{}</office:automatic-styles><office:body><office:text>\n{tracked}{body}</office:text></office:body></office:document-content>\n",
        w.font_faces(),
        w.automatic_styles()
    );
    let styles = styles_xml(&pages, &flow.looks, doc.settings.default_tab, &hw);
    let meta = meta_xml(&flow.meta);
    let mut manifest = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\" manifest:version=\"1.3\">\n<manifest:file-entry manifest:full-path=\"/\" manifest:version=\"1.3\" manifest:media-type=\"application/vnd.oasis.opendocument.text\"/>\n<manifest:file-entry manifest:full-path=\"content.xml\" manifest:media-type=\"text/xml\"/>\n<manifest:file-entry manifest:full-path=\"styles.xml\" manifest:media-type=\"text/xml\"/>\n<manifest:file-entry manifest:full-path=\"meta.xml\" manifest:media-type=\"text/xml\"/>\n",
    );
    for (name, _, mime) in w.pictures.iter().chain(&hw.pictures) {
        manifest.push_str(&format!("<manifest:file-entry manifest:full-path=\"{}\" manifest:media-type=\"{mime}\"/>\n", x(name)));
    }
    manifest.push_str("</manifest:manifest>\n");

    let err = |e: zip::result::ZipError| format!("ODT: {e}");
    let ioerr = |e: std::io::Error| format!("ODT: {e}");
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let deflated = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    z.start_file("mimetype", stored).map_err(err)?;
    z.write_all(b"application/vnd.oasis.opendocument.text").map_err(ioerr)?;
    for (name, data) in [
        ("META-INF/manifest.xml", manifest.as_bytes()),
        ("content.xml", content.as_bytes()),
        ("styles.xml", styles.as_bytes()),
        ("meta.xml", meta.as_bytes()),
    ] {
        z.start_file(name, deflated).map_err(err)?;
        z.write_all(data).map_err(ioerr)?;
    }
    for (name, data, _) in w.pictures.iter().chain(&hw.pictures) {
        z.start_file(name.as_str(), stored).map_err(err)?;
        z.write_all(data).map_err(ioerr)?;
    }
    let cur = z.finish().map_err(err)?;
    Ok(cur.into_inner())
}

// ---------------------------------------------------------------------------------------------
// Import

#[derive(Clone, Debug, Default)]
struct FmtDelta {
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
    sup: Option<bool>,
    sub: Option<bool>,
    color: Option<Rgb>,
    background: Option<Rgb>,
    size: Option<f32>,
    font: Option<String>,
    code: Option<bool>,
    metrics: model::Metrics,
}

impl FmtDelta {
    fn apply(&self, f: &mut Fmt) {
        macro_rules! set {
            ($($k:ident),*) => { $( if let Some(v) = self.$k.clone() { f.$k = v; } )* };
        }
        set!(bold, italic, underline, strike, sup, sub);
        f.metrics = self.metrics.or(f.metrics);
        // A style names either a fixed-width font or another one.
        if self.code == Some(true) {
            f.code = true;
            f.font = None;
        }
        if self.color.is_some() {
            f.color = self.color;
        }
        if self.background.is_some() {
            f.background = self.background;
        }
        if self.size.is_some() {
            f.size = self.size;
        }
        if let Some(fam) = &self.font {
            f.font = Some(fam.clone());
            f.code = false;
        }
    }
}

/// Name [`Styles::map`] has the paragraphs' `style:default-style` under (no XML name has a space).
const DEFAULT: &str = " default";

/// What a paragraph's style gives it.
#[derive(Default)]
struct ParaStyle {
    kind: Kind,
    align: Option<Align>,
    page_break: bool,
    rule: bool,
    borders: Option<Borders>,
    keep_next: bool,
    /// All text formatting of the style and those it is based on.
    fmt: Fmt,
    spacing: Spacing,
    /// Left and first-line indents of the automatic style, which hold over a list level's.
    own: (Option<f32>, Option<f32>),
    tabs: Vec<TabStop>,
}

/// One level of a list style: its label, the label's own formatting and text style, and the text's place.
#[derive(Clone, Debug, Default)]
struct ListLv {
    level: Level,
    fmt: FmtDelta,
    style: Option<String>,
    left: Option<f32>,
    first: Option<f32>,
}

/// Read the label of level `lv` (from 1) of a list style.
fn read_label(l: &mut Level, number: bool, lv: usize, a: &Attrs) {
    let part = |k: &str| get(a, k).unwrap_or("");
    if !number {
        // An image's place is a bullet's.
        l.format = NumFormat::Bullet;
        l.text = get(a, "text:bullet-char").unwrap_or("•").to_string();
        return;
    }
    let format = match part("style:num-format") {
        "" => None,
        "a" => Some(NumFormat::LowerLetter),
        "A" => Some(NumFormat::UpperLetter),
        "i" => Some(NumFormat::LowerRoman),
        "I" => Some(NumFormat::UpperRoman),
        _ => Some(NumFormat::Decimal),
    };
    let shown = get(a, "text:display-levels").and_then(|n| n.trim().parse::<usize>().ok()).unwrap_or(1).clamp(1, lv);
    let numbers: Vec<String> = (lv + 1 - shown..=lv).filter(|_| format.is_some()).map(|k| format!("%{k}")).collect();
    l.text = format!("{}{}{}", part("style:num-prefix"), numbers.join("."), part("style:num-suffix"));
    // Text without a number is still a label.
    l.format = format.unwrap_or(if l.text.is_empty() { NumFormat::None } else { NumFormat::Decimal });
    l.start = get(a, "text:start-value").and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(1).min(32_767);
}

/// A `fo:border` value (`0.5pt solid #000000`).
fn border_of(v: &str) -> Option<Border> {
    let mut b = Border { style: BorderStyle::Single, width: 0.75, color: None, space: 0.0 };
    for w in v.split_whitespace() {
        match w {
            "none" | "hidden" => return None,
            "double" => b.style = BorderStyle::Double,
            "dotted" => b.style = BorderStyle::Dotted,
            "dashed" => b.style = BorderStyle::Dashed,
            _ if w.starts_with('#') => b.color = model::parse_color(w),
            _ => b.width = length(w).map_or(b.width, |v| v.clamp(0.0, 12.0)),
        }
    }
    if b.style == BorderStyle::Double {
        b.width /= 3.0;
    }
    (b.width > 0.0).then_some(b)
}

#[derive(Clone, Debug, Default)]
struct StyleInfo {
    parent: Option<String>,
    display: Option<String>,
    auto: bool,
    fmt: FmtDelta,
    align: Option<Align>,
    page_break: bool,
    /// `fo:keep-with-next`: `Some(true)` for "always", `Some(false)` for "auto".
    keep_next: Option<bool>,
    outline: Option<u8>,
    spacing: Spacing,
    tabs: Option<Vec<TabStop>>,
    /// `fo:border` and `fo:padding` (top, left, bottom, right) of a paragraph or cell; `Some(None)` = no line.
    borders: [Option<Option<Border>>; 4],
    padding: [Option<f32>; 4],
    valign: Option<VAlign>,
    /// `style:column-width` of a table-column style.
    width: Option<f32>,
    /// Row height of a table-row style (`true` = exactly).
    height: Option<(f32, bool)>,
    /// `table:align` and `fo:margin-left` of a table style.
    indent: Option<f32>,
    /// `fo:background-color` of a table-cell style's `style:table-cell-properties`.
    cell_background: Option<Rgb>,
    /// `style:master-page-name` of a paragraph or table style: its paragraphs (tables) start a
    /// page of that master page. Empty: explicitly none, which stops the lookup up the chain.
    master_page: Option<String>,
    /// `style:page-number` of a paragraph or table style (applied only with a master page): `Some(Some(n))` restarts page numbering at n,
    /// `Some(None)` ("auto") continues it.
    page_number: Option<Option<u32>>,
    /// `style:columns` of a section style.
    columns: Option<Columns>,
    /// `style:graphic-properties`, as they are.
    graphic: Attrs,
}

impl StyleInfo {
    /// `fo:border*` and `fo:padding*`.
    fn read_box(&mut self, a: &Attrs) {
        let line = |k: &str| get(a, k).map(border_of);
        let pad = |k: &str| get(a, k).and_then(length).map(|v| v.clamp(0.0, 1584.0));
        for (k, side) in ["top", "left", "bottom", "right"].into_iter().enumerate() {
            if let Some(b) = self.borders.get_mut(k) {
                *b = line(&format!("fo:border-{side}")).or_else(|| line("fo:border")).or(*b);
            }
            if let Some(p) = self.padding.get_mut(k) {
                *p = pad(&format!("fo:padding-{side}")).or_else(|| pad("fo:padding")).or(*p);
            }
        }
    }

    fn read_spacing(&mut self, a: &Attrs) {
        let len = |k: &str, min: f32| get(a, k).and_then(length).map(|v| v.clamp(min, 1584.0));
        let own = Spacing {
            before: len("fo:margin-top", 0.0).or_else(|| len("fo:margin", 0.0)),
            auto: [None; 2],
            after: len("fo:margin-bottom", 0.0).or_else(|| len("fo:margin", 0.0)),
            left: len("fo:margin-left", -1584.0).or_else(|| len("fo:margin", 0.0)),
            right: len("fo:margin-right", -1584.0).or_else(|| len("fo:margin", 0.0)),
            first: len("fo:text-indent", -1584.0),
            line: len("style:line-height-at-least", 0.0).filter(|v| *v > 0.0).map(LineSpacing::AtLeast).or_else(|| {
                let v = get(a, "fo:line-height")?.trim();
                match v.strip_suffix('%') {
                    _ if v == "normal" => Some(LineSpacing::Multiple(1.0)),
                    Some(p) => p
                        .trim()
                        .parse::<f32>()
                        .ok()
                        .filter(|p| p.is_finite() && *p > 0.0)
                        .map(|p| LineSpacing::Multiple((p / 100.0).clamp(0.06, 132.0))),
                    None => length(v).filter(|v| *v > 0.0).map(|v| LineSpacing::Exactly(v.min(1584.0))),
                }
            }),
            contextual: get(a, "style:contextual-spacing").or_else(|| get(a, "loext:contextual-spacing")).map(|v| v == "true"),
            widow: get(a, "fo:widows").or_else(|| get(a, "fo:orphans")).and_then(|v| v.trim().parse::<u32>().ok()).map(|n| n > 1),
            keep_lines: get(a, "fo:keep-together").map(|v| v == "always"),
        };
        self.spacing = own.or(self.spacing);
    }
}

/// A `style:tab-stop`, its position from the paragraph's left indent.
fn tab_stop_of(a: &Attrs) -> Option<TabStop> {
    let align = match get(a, "style:type") {
        Some("center") => TabAlign::Center,
        Some("right") => TabAlign::Right,
        Some("char") => TabAlign::Decimal,
        _ => TabAlign::Left,
    };
    let leader = match (get(a, "style:leader-style"), get(a, "style:leader-text")) {
        (None | Some("none"), _) => TabLeader::None,
        (_, Some("-")) | (Some("dash" | "long-dash"), None) => TabLeader::Hyphen,
        (_, Some("_")) | (Some("solid"), None) => TabLeader::Underscore,
        (_, Some("·")) => TabLeader::MiddleDot,
        _ => TabLeader::Dot,
    };
    Some(TabStop { pos: get(a, "style:position").and_then(length)?.clamp(-1584.0, 1584.0), align, leader })
}

/// Columns of a `style:columns` element (ODF 1.3 §17.12): count and gap, clamped as the RTF and
/// DOCX readers do; equal widths only (`style:column` widths are not read).
fn columns_of(a: &Attrs) -> Columns {
    let mut c = Columns::default();
    if let Some(n) = get(a, "fo:column-count").and_then(|v| v.trim().parse::<u64>().ok()) {
        c.count = n.clamp(1, 45) as u32;
    }
    if let Some(g) = get(a, "fo:column-gap").and_then(length).filter(|v| *v >= 0.0) {
        c.space = g.min(1584.0);
    }
    c
}

/// A `style:column-sep` (ODF 1.3 §17.13) draws a line between columns unless its style is "none".
fn column_sep(a: &Attrs) -> bool {
    get(a, "style:style") != Some("none")
}

/// Length → points.
fn length(v: &str) -> Option<f32> {
    let v = v.trim();
    let num = |s: &str| s.trim().parse::<f32>().ok().filter(|x| x.is_finite());
    if let Some(n) = v.strip_suffix("pt") {
        num(n)
    } else if let Some(n) = v.strip_suffix("in") {
        num(n).map(|x| x * 72.0)
    } else if let Some(n) = v.strip_suffix("cm") {
        num(n).map(|x| x * 72.0 / 2.54)
    } else if let Some(n) = v.strip_suffix("mm") {
        num(n).map(|x| x * 72.0 / 25.4)
    } else if let Some(n) = v.strip_suffix("pc") {
        num(n).map(|x| x * 12.0)
    } else if let Some(n) = v.strip_suffix("px") {
        num(n).map(|x| x * 0.75)
    } else {
        num(v)
    }
}

type Attrs = Vec<(String, String)>;

fn attrs_of(e: &BytesStart<'_>) -> Attrs {
    let mut v = Vec::new();
    for a in e.attributes().with_checks(false).flatten().take(128) {
        let k = String::from_utf8_lossy(a.key.as_ref()).into_owned();
        let val =
            a.normalized_value(XmlVersion::Explicit1_0).map(|c| c.into_owned()).unwrap_or_else(|_| String::from_utf8_lossy(&a.value).into_owned());
        v.push((k, val));
    }
    v
}

fn get<'a>(a: &'a Attrs, k: &str) -> Option<&'a str> {
    a.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
}

fn local(q: &str) -> &str {
    q.rsplit(':').next().unwrap_or(q)
}

enum Ev {
    Start(String, Attrs),
    End(String),
    Text(String),
}

/// Stream XML events (empty elements become start + end). Malformed XML ends the stream.
fn events(xml: &[u8], mut f: impl FnMut(Ev)) {
    let mut r = quick_xml::Reader::from_reader(xml);
    let cfg = r.config_mut();
    cfg.trim_text(false);
    cfg.check_end_names = false;
    cfg.allow_unmatched_ends = true;
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match r.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => f(Ev::Start(String::from_utf8_lossy(e.name().as_ref()).into_owned(), attrs_of(&e))),
            Ok(Event::Empty(e)) => {
                let n = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                f(Ev::Start(n.clone(), attrs_of(&e)));
                f(Ev::End(n));
            }
            Ok(Event::End(e)) => f(Ev::End(String::from_utf8_lossy(e.name().as_ref()).into_owned())),
            Ok(Event::Text(t)) => f(Ev::Text(t.decode().map(|c| c.into_owned()).unwrap_or_default())),
            Ok(Event::CData(t)) => f(Ev::Text(String::from_utf8_lossy(&t).into_owned())),
            Ok(Event::GeneralRef(r)) => {
                let name = String::from_utf8_lossy(&r).into_owned();
                let s = match name.as_str() {
                    "amp" => "&".to_string(),
                    "lt" => "<".to_string(),
                    "gt" => ">".to_string(),
                    "quot" => "\"".to_string(),
                    "apos" => "'".to_string(),
                    _ => r.resolve_char_ref().ok().flatten().map(|c| c.to_string()).unwrap_or_default(),
                };
                f(Ev::Text(s));
            }
            Ok(Event::Eof) | Err(_) => break,
            Ok(_) => {}
        }
    }
}

#[derive(Default)]
struct Styles {
    map: HashMap<String, StyleInfo>,
    lists: HashMap<String, Vec<ListLv>>,
}

impl Styles {
    fn read(&mut self, xml: &[u8], auto_section_is_auto: bool) {
        let mut in_auto = false;
        let mut cur: Option<(String, StyleInfo)> = None;
        let mut list: Option<(String, Vec<ListLv>)> = None;
        let mut level = 0usize;
        events(xml, |ev| match ev {
            Ev::Start(q, a) => match local(&q) {
                "automatic-styles" => in_auto = true,
                "style" if q.starts_with("style:") => {
                    if let Some(name) = get(&a, "style:name") {
                        let info = StyleInfo {
                            parent: get(&a, "style:parent-style-name").map(String::from),
                            display: get(&a, "style:display-name").map(String::from),
                            auto: in_auto && auto_section_is_auto,
                            outline: get(&a, "style:default-outline-level").and_then(|v| v.trim().parse::<u8>().ok()),
                            master_page: get(&a, "style:master-page-name").map(String::from),
                            ..Default::default()
                        };
                        cur = Some((name.to_string(), info));
                    }
                }
                "default-style" if get(&a, "style:family") == Some("paragraph") => {
                    cur = Some((DEFAULT.to_string(), StyleInfo { auto: auto_section_is_auto, ..Default::default() }));
                }
                "default-style" if get(&a, "style:family") == Some("graphic") => {
                    cur = Some((DEFAULT_GRAPHIC.to_string(), StyleInfo { auto: true, ..Default::default() }));
                }
                "graphic-properties" => {
                    if let Some((_, s)) = &mut cur {
                        s.graphic = a;
                    }
                }
                "text-properties" => {
                    let label = list.as_mut().and_then(|(_, v)| v.get_mut(level.wrapping_sub(1))).map(|l| &mut l.fmt);
                    if let Some(d) = label.or(cur.as_mut().map(|(_, s)| &mut s.fmt)) {
                        if let Some(w) = get(&a, "fo:font-weight") {
                            d.bold = Some(w == "bold" || w.parse::<u32>().is_ok_and(|n| n >= 600));
                        }
                        if let Some(v) = get(&a, "fo:font-style") {
                            d.italic = Some(v == "italic" || v == "oblique");
                        }
                        if let Some(v) = get(&a, "style:text-underline-style") {
                            d.underline = Some(v != "none");
                        }
                        if let Some(v) = get(&a, "style:text-line-through-style") {
                            d.strike = Some(v != "none");
                        }
                        if let Some(v) = get(&a, "style:text-position") {
                            let v = v.trim();
                            let first = v.split_whitespace().next().unwrap_or("");
                            let pct = first.trim_end_matches('%').parse::<f32>().unwrap_or(0.0);
                            d.sup = Some(first == "super" || pct > 0.0);
                            d.sub = Some(first == "sub" || pct < 0.0);
                        }
                        if let Some(c) = get(&a, "fo:color").and_then(model::parse_color) {
                            d.color = Some(c);
                        }
                        if let Some(c) = get(&a, "fo:background-color").and_then(model::parse_color) {
                            d.background = Some(c);
                        }
                        if let Some(sz) = get(&a, "fo:font-size").and_then(length).filter(|v| *v >= 1.0 && *v <= 1638.0) {
                            d.size = Some(sz);
                        }
                        if let Some(v) = get(&a, "fo:letter-spacing") {
                            d.metrics.spacing = if v == "normal" { Some(0.0) } else { length(v).map(|v| v.clamp(-1584.0, 1584.0)) };
                        }
                        if let Some(v) = get(&a, "style:text-scale").and_then(|v| v.trim().trim_end_matches('%').parse::<f32>().ok()) {
                            d.metrics.scale = Some(v.clamp(1.0, 600.0));
                        }
                        if let Some(v) = get(&a, "style:letter-kerning") {
                            d.metrics.kern = Some(if v == "true" { 1.0 } else { 0.0 });
                        }
                        if let Some(fam) = get(&a, "fo:font-family").or_else(|| get(&a, "style:font-name")) {
                            let fam = fam.split(',').next().unwrap_or("").trim().trim_matches(['\'', '"']).to_string();
                            if model::is_mono(&fam) || get(&a, "style:font-pitch") == Some("fixed") {
                                d.code = Some(true);
                            } else if !fam.is_empty() {
                                d.font = Some(fam);
                            }
                        }
                    }
                }
                "table-properties" => {
                    if let Some((_, s)) = &mut cur {
                        if let Some(v) = get(&a, "style:page-number") {
                            s.page_number = Some(v.trim().parse::<u32>().ok().map(|n| n.min(32_767)));
                        }
                        s.indent = get(&a, "fo:margin-left").and_then(length).map(|v| v.clamp(-1584.0, 1584.0));
                        s.align = match get(&a, "table:align") {
                            Some("center") => Some(Align::Center),
                            Some("right") => Some(Align::Right),
                            _ => None,
                        };
                    }
                }
                "table-column-properties" => {
                    if let Some((_, s)) = &mut cur {
                        s.width = get(&a, "style:column-width").and_then(length).filter(|v| *v > 0.0).map(|v| v.min(1584.0));
                    }
                }
                "table-row-properties" => {
                    if let Some((_, s)) = &mut cur {
                        let h = |k: &str| get(&a, k).and_then(length).filter(|v| *v > 0.0).map(|v| v.min(1584.0));
                        s.height = h("style:row-height").map(|v| (v, true)).or_else(|| h("style:min-row-height").map(|v| (v, false)));
                    }
                }
                "table-cell-properties" => {
                    if let Some((_, s)) = &mut cur {
                        if let Some(c) = get(&a, "fo:background-color").and_then(model::parse_color) {
                            s.cell_background = Some(c);
                        }
                        s.valign = match get(&a, "style:vertical-align") {
                            Some("middle") => Some(VAlign::Center),
                            Some("bottom") => Some(VAlign::Bottom),
                            Some("top") => Some(VAlign::Top),
                            _ => None,
                        };
                        s.read_box(&a);
                    }
                }
                "tab-stops" => {
                    if let Some((_, s)) = &mut cur {
                        s.tabs = Some(Vec::new());
                    }
                }
                "tab-stop" => {
                    if let Some((_, s)) = &mut cur
                        && let Some(tabs) = s.tabs.as_mut().filter(|t| t.len() < 64)
                    {
                        tabs.extend(tab_stop_of(&a));
                    }
                }
                "paragraph-properties" => {
                    if let Some((_, s)) = &mut cur {
                        s.align = match get(&a, "fo:text-align") {
                            Some("center") => Some(Align::Center),
                            Some("end") | Some("right") => Some(Align::Right),
                            Some("justify") => Some(Align::Justify),
                            Some("start") | Some("left") => Some(Align::Left),
                            _ => s.align,
                        };
                        if get(&a, "fo:break-before") == Some("page") {
                            s.page_break = true;
                        }
                        match get(&a, "fo:keep-with-next") {
                            Some("always") => s.keep_next = Some(true),
                            Some("auto") => s.keep_next = Some(false),
                            _ => {}
                        }
                        if let Some(v) = get(&a, "style:page-number") {
                            s.page_number = Some(v.trim().parse::<u32>().ok().map(|n| n.min(32_767)));
                        }
                        s.read_box(&a);
                        s.read_spacing(&a);
                    }
                }
                "columns" if q.starts_with("style:") => {
                    if let Some((_, s)) = &mut cur {
                        s.columns = Some(columns_of(&a));
                    }
                }
                "column-sep" => {
                    if let Some((_, s)) = &mut cur
                        && let Some(c) = &mut s.columns
                    {
                        c.separator = column_sep(&a);
                    }
                }
                "list-style" => {
                    list = get(&a, "style:name").map(|n| {
                        (
                            n.to_string(),
                            vec![
                                ListLv { level: Level { format: NumFormat::None, text: String::new(), ..Default::default() }, ..Default::default() };
                                10
                            ],
                        )
                    })
                }
                "list-level-style-number" | "list-level-style-bullet" | "list-level-style-image" => {
                    if let Some((_, v)) = &mut list {
                        let lv = get(&a, "text:level").and_then(|l| l.trim().parse::<usize>().ok()).unwrap_or(1).clamp(1, 10);
                        if let Some(slot) = v.get_mut(lv - 1) {
                            slot.style = get(&a, "text:style-name").map(String::from);
                            read_label(&mut slot.level, local(&q) == "list-level-style-number", lv, &a);
                        }
                        level = lv;
                    }
                }
                // The label's place: from ODF 1.2 the paragraph's indents, before it the space the label takes.
                "list-level-properties" => {
                    if let Some(l) = list.as_mut().and_then(|(_, v)| v.get_mut(level.wrapping_sub(1))) {
                        l.level.align = match get(&a, "fo:text-align") {
                            Some("center") => Align::Center,
                            Some("end" | "right") => Align::Right,
                            _ => Align::Left,
                        };
                    }
                    let len = |k: &str| get(&a, k).and_then(length).map(|v| v.clamp(-1584.0, 1584.0));
                    if let Some(l) = list.as_mut().and_then(|(_, v)| v.get_mut(level.wrapping_sub(1)))
                        && let Some(label) = len("text:min-label-width")
                    {
                        l.left = Some(len("text:space-before").unwrap_or(0.0) + label);
                        l.first = Some(-label);
                    }
                }
                "list-level-label-alignment" => {
                    let len = |k: &str| get(&a, k).and_then(length).map(|v| v.clamp(-1584.0, 1584.0));
                    if let Some(l) = list.as_mut().and_then(|(_, v)| v.get_mut(level.wrapping_sub(1))) {
                        l.left = len("fo:margin-left").or(l.left);
                        l.first = len("fo:text-indent").or(l.first);
                        l.level.suffix = match get(&a, "text:label-followed-by") {
                            Some("space") => LevelSuffix::Space,
                            Some("nothing") => LevelSuffix::Nothing,
                            _ => LevelSuffix::Tab,
                        };
                        l.level.tab = len("text:list-tab-stop-position").filter(|t| l.left != Some(*t));
                    }
                }
                _ => {}
            },
            Ev::End(q) => match local(&q) {
                "automatic-styles" => in_auto = false,
                "style" | "default-style" if q.starts_with("style:") => {
                    if let Some((n, s)) = cur.take()
                        && self.map.len() < 100_000
                    {
                        self.map.insert(n, s);
                    }
                }
                "list-style" => {
                    if let Some((n, v)) = list.take() {
                        self.lists.insert(n, v);
                    }
                }
                _ => {}
            },
            Ev::Text(_) => {}
        });
    }

    /// A graphic property of style `name` or of one it is based on.
    fn graphic<'a>(&'a self, name: &'a str, key: &str) -> Option<&'a str> {
        self.chain(name).into_iter().find_map(|(_, s)| get(&s.graphic, key))
    }

    fn chain<'a>(&'a self, name: &'a str) -> Vec<(&'a str, &'a StyleInfo)> {
        let mut out = Vec::new();
        let mut cur = Some(name);
        while let Some(n) = cur {
            if out.len() >= 16 {
                break;
            }
            let Some(s) = self.map.get(n) else { break };
            if out.iter().any(|(m, _): &(&str, &StyleInfo)| *m == n) {
                break;
            }
            out.push((n, s));
            cur = s.parent.as_deref();
        }
        out
    }

    /// Text formatting of a text style (whole chain).
    fn text_fmt(&self, name: &str, base: &Fmt) -> Fmt {
        let mut f = base.clone();
        for (_, s) in self.chain(name).iter().rev() {
            s.fmt.apply(&mut f);
        }
        f
    }

    /// The page a paragraph style starts (`style:master-page-name` and `style:page-number`,
    /// ODF 1.3 §16.2 and §17.6): the nearest master page and page-number setting in its chain.
    fn page_start<'a>(&'a self, name: &'a str) -> (Option<&'a str>, Option<Option<u32>>) {
        let chain = self.chain(name);
        let master = chain.iter().find_map(|(_, s)| s.master_page.as_deref()).filter(|m| !m.is_empty());
        (master, chain.iter().find_map(|(_, s)| s.page_number))
    }

    /// Columns of a section style (whole chain).
    fn columns(&self, name: &str) -> Option<Columns> {
        self.chain(name).iter().find_map(|(_, s)| s.columns.clone())
    }

    /// Background colour of a table-cell style (whole chain).
    fn cell_background(&self, name: &str) -> Option<Rgb> {
        self.chain(name).iter().find_map(|(_, s)| s.cell_background)
    }

    /// The paragraph kind a style is for, by its name or outline level.
    fn kind_of(n: &str, s: &StyleInfo) -> Option<Kind> {
        let dn = s.display.as_deref().unwrap_or(n).to_ascii_lowercase().replace("_20_", " ");
        let nn = n.to_ascii_lowercase().replace("_20_", " ");
        for cand in [dn.as_str(), nn.as_str()] {
            if let Some(d) = cand.strip_prefix("heading ").and_then(|r| r.trim().parse::<u8>().ok()) {
                return Some(Kind::Heading(d.clamp(1, 6)));
            }
            match cand {
                "title" => return Some(Kind::Title),
                "quotations" | "quote" => return Some(Kind::Quote),
                "preformatted text" | "source text" | "code" => return Some(Kind::Code),
                _ => {}
            }
        }
        s.outline.filter(|o| (1..=10).contains(o)).map(|o| Kind::Heading(o.min(6)))
    }

    /// All a paragraph style gives, with what it is based on and the default style
    /// (ODF 1.3 §16.2 inheritance).
    fn para(&self, name: &str) -> ParaStyle {
        let mut chain = self.chain(name);
        let kind = chain.iter().find_map(|(n, s)| Self::kind_of(n, s)).unwrap_or(Kind::Normal);
        let page_break = chain.iter().take_while(|(_, s)| s.auto).any(|(_, s)| s.page_break);
        let mut own = Spacing::default();
        for (_, s) in chain.iter().take_while(|(_, s)| s.auto) {
            own = own.or(s.spacing);
        }
        chain.extend(self.map.get_key_value(DEFAULT).map(|(n, s)| (n.as_str(), s)));
        let mut fmt = Fmt::default();
        for (_, s) in chain.iter().rev() {
            s.fmt.apply(&mut fmt);
        }
        let mut spacing = Spacing::default();
        for (_, s) in &chain {
            spacing = spacing.or(s.spacing);
        }
        let side = |k: usize| {
            let line = chain.iter().find_map(|(_, s)| s.borders.get(k).copied().flatten()).flatten();
            let space = chain.iter().find_map(|(_, s)| s.padding.get(k).copied().flatten()).unwrap_or(0.0);
            line.map(|b| Border { space: space.min(31.0), ..b })
        };
        let borders = Borders { top: side(0), left: side(1), bottom: side(2), right: side(3), ..Default::default() };
        ParaStyle {
            kind,
            align: chain.iter().find_map(|(_, s)| s.align),
            page_break,
            rule: borders.bottom.is_some() && borders.top.is_none() && borders.left.is_none() && borders.right.is_none(),
            borders: borders.any_visible().then_some(borders),
            keep_next: chain.iter().find_map(|(_, s)| s.keep_next).unwrap_or(false),
            fmt,
            spacing,
            own: (own.left, own.first),
            tabs: chain.iter().find_map(|(_, s)| s.tabs.clone()).unwrap_or_default(),
        }
    }

    /// How the document's own styles look, complete where it states its defaults.
    fn looks(&self) -> Looks {
        let common = |n: &str| self.map.get(n).is_some_and(|s| !s.auto);
        let defaults = common(DEFAULT) || common("Standard");
        let look = |name: &str| {
            let p = self.para(name);
            let mut l = Look { fmt: p.fmt, align: p.align, spacing: p.spacing, keep_next: p.keep_next };
            if defaults {
                l.align = l.align.or(Some(Align::Left));
                l.fmt.size = l.fmt.size.or(Some(12.0));
                l.fmt.metrics = l.fmt.metrics.or(model::Metrics::OFF);
                l.spacing = l.spacing.or(UNSET);
            }
            l
        };
        let mut all = Vec::new();
        if defaults {
            all.push((Kind::Normal, look("Standard")));
        }
        let mut names: Vec<(&String, Kind)> = self.map.iter().filter(|(_, s)| !s.auto).filter_map(|(n, s)| Some((n, Self::kind_of(n, s)?))).collect();
        // The usual style of a kind first, then by name.
        names.sort_by_key(|(n, k)| (n.as_str() != parent_style(*k), n.as_str()));
        for (n, k) in names {
            if !all.iter().any(|(x, _)| *x == k) {
                all.push((k, look(n)));
            }
        }
        Looks(all)
    }

    /// A cell style's borders, shading, padding and vertical alignment, if it exists.
    fn cell(&self, name: &str) -> Option<(Cell, [f32; 4])> {
        let chain = self.chain(name);
        if chain.is_empty() {
            return None;
        }
        let side = |k: usize| chain.iter().find_map(|(_, s)| s.borders.get(k).copied().flatten()).flatten();
        let pad = |k: usize| chain.iter().find_map(|(_, s)| s.padding.get(k).copied().flatten()).unwrap_or(0.0);
        let cell = Cell {
            shading: self.cell_background(name),
            borders: Some(Borders { top: side(0), left: side(1), bottom: side(2), right: side(3), ..Default::default() }),
            valign: chain.iter().find_map(|(_, s)| s.valign),
            ..Default::default()
        };
        Some((cell, [pad(0), pad(1), pad(2), pad(3)]))
    }
}

/// Paragraph spacing where a document that has default styles states none.
const UNSET: Spacing = Spacing {
    before: Some(0.0),
    after: Some(0.0),
    auto: [None; 2],
    line: Some(LineSpacing::Multiple(1.0)),
    left: Some(0.0),
    right: Some(0.0),
    first: Some(0.0),
    contextual: Some(false),
    widow: None,
    keep_lines: Some(false),
};

#[derive(Default)]
struct TableB {
    rows: Vec<Vec<Cell>>,
    row: Vec<Cell>,
    /// Covered cells still owed to the previous cell's column span.
    hcover: usize,
    /// Column widths, `None` where the column has none.
    widths: Vec<Option<f32>>,
    heights: Vec<Option<(f32, bool)>>,
    /// The open row's height.
    height: Option<(f32, bool)>,
    indent: Option<f32>,
    align: Option<Align>,
    /// Padding of the first styled cell, for the whole table.
    margins: Option<[f32; 4]>,
}

impl TableB {
    fn finish(self) -> FTable {
        FTable {
            rows: self.rows,
            widths: self.widths.into_iter().collect::<Option<Vec<f32>>>().unwrap_or_default(),
            // Styled cells have the borders they name and no others.
            borderless: self.margins.is_some(),
            indent: self.indent,
            align: self.align,
            margins: self.margins,
            heights: self.heights,
            float: None,
            autofit: None,
            ..Default::default()
        }
    }
}

/// A `text:changed-region` read from `text:tracked-changes`.
#[derive(Default)]
struct Region {
    kind: Option<RevisionKind>,
    /// Sequence number: tells regions by the same author at the same time apart.
    id: u32,
    author: String,
    date: String,
    /// A deletion's deleted paragraphs.
    blocks: Vec<FBlock>,
}

impl Region {
    fn mark(&self) -> RevMark {
        RevMark { author: self.author.trim().to_string(), date: self.date.trim().to_string(), id: Some(self.id) }
    }
}

/// An open `text:list`: its style (its own or the outer list's), whether an item is open, and its
/// list in the numbering (0 = its style defines none).
#[derive(Clone, Debug, Default)]
struct ListOpen {
    style: Option<String>,
    item: bool,
    num: u32,
}

/// Most lists made of a document's list styles (hostile input: each is looked up by number).
const MAX_LISTS: usize = 4096;

/// A new list of `num`'s definition that starts its levels at `starts`.
fn restarted(numbering: &mut Numbering, num: u32, starts: Vec<(u8, u32)>) -> Option<u32> {
    let abstract_id = numbering.num(num)?.abstract_id;
    let id = u32::try_from(numbering.nums.len() + 1).ok().filter(|_| numbering.nums.len() < MAX_LISTS)?;
    numbering.nums.push(Num { id, abstract_id, start_overrides: starts, ..Default::default() });
    Some(id)
}

/// Reader state saved while a deletion's content is read into its own container.
struct DelState {
    containers: usize,
    tables: usize,
    cells: usize,
    lists_saved: usize,
    fmt: usize,
    lists: Vec<ListOpen>,
    item_used: Vec<bool>,
    /// Insertions open inside the deleted content (text inserted, then deleted).
    ins: Vec<(String, RevMark)>,
}

/// The properties shapes have that no style gives them (`style:default-style`).
const DEFAULT_GRAPHIC: &str = "\u{0}graphic";

/// Deepest groups of drawings read (hostile files).
const MAX_SHAPES_DEEP: usize = 16;

/// Reader state set aside while the text of a drawing is read.
struct Held {
    para: Option<Para>,
    fmt: Vec<Fmt>,
    look: Look,
    lists: Vec<ListOpen>,
    item_used: Vec<bool>,
    para_cont: bool,
}

/// A drawing being read.
#[derive(Default)]
struct DrawSt {
    /// Element depth.
    at: usize,
    tag: String,
    style: String,
    anchor: String,
    transform: String,
    place: (f32, f32),
    size: (Option<f32>, Option<f32>),
    flip: (bool, bool),
    /// What a rectangle or connector is.
    kind: ShapeKind,
    /// `draw:enhanced-geometry`: type, path, space, mirrored left to right and top to bottom.
    geometry: [String; 5],
    /// It grows with its text.
    grows: bool,
    alt: String,
    image: Option<Vec<u8>>,
    held: Option<Held>,
    text: Option<Vec<FBlock>>,
    children: Vec<(f32, f32, Drawing)>,
}

impl DrawSt {
    /// What was read, and its place (a `member`'s in the space of the whole drawing). `None` when
    /// there is nothing to see or read in it.
    fn finish(self, styles: &Styles, member: bool) -> Option<(f32, f32, Drawing)> {
        let frame = self.tag == "frame";
        let prop = |k: &str| styles.graphic(&self.style, k).or_else(|| styles.graphic(DEFAULT_GRAPHIC, k).filter(|_| !frame));
        let len = |k: &str| prop(k).and_then(length);
        let mut float = if member { Float::default() } else { self.float(&prop) };
        let alt = self.alt.trim().to_string();
        if self.tag == "g" {
            let mut children = self.children;
            let (mut lo, mut hi) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
            for (x, y, c) in &children {
                let (sin, cos) = c.float.rot.to_radians().sin_cos();
                let (rx, ry) = ((c.w * cos.abs() + c.h * sin.abs()) / 2.0, (c.w * sin.abs() + c.h * cos.abs()) / 2.0);
                let (cx, cy) = (x + c.w / 2.0, y + c.h / 2.0);
                lo = (lo.0.min(cx - rx), lo.1.min(cy - ry));
                hi = (hi.0.max(cx + rx), hi.1.max(cy + ry));
            }
            if children.is_empty() {
                return None;
            }
            for (x, y, _) in &mut children {
                (*x, *y) = (*x - lo.0, *y - lo.1);
            }
            let (w, h) = (hi.0 - lo.0, hi.1 - lo.1);
            (float.x, float.y) = lo;
            float.alt.text = alt;
            return Some((lo.0, lo.1, Drawing { w, h, float, what: Drawn::Group { w, h, children } }));
        }
        let (w, h) = (self.size.0, self.size.1);
        if let Some(data) = self.image {
            let mut img = make_img(data, w, h, &alt)?;
            if let Some((c, (nw, nh))) = prop("fo:clip").and_then(clip_of).zip(model::natural_size(&img.data)) {
                img.crop = model::sane_crop([c[3] / nw, c[0] / nh, c[1] / nw, c[2] / nh]);
            }
            let (x, y, rot) = turned(&self.transform, self.place, img.w, img.h);
            (float.x, float.y, float.rot) = (x, y, rot);
            return Some((x, y, Drawing { w: img.w, h: img.h, float, what: Drawn::Picture(img) }));
        }
        let blank = |b: &FBlock| matches!(b, FBlock::Para(p) if p.inlines.is_empty());
        let text = self.text.filter(|t| frame || !t.iter().all(blank));
        let (mut w, mut h) = (w.unwrap_or(72.0), h.unwrap_or(0.0));
        let (mut x, mut y, mut rot) = turned(&self.transform, self.place, w, h);
        let (mut flip, mut corner, mut drawn) = (self.flip, None, true);
        let kind = match self.tag.as_str() {
            "rect" | "connector" => self.kind,
            "ellipse" | "circle" => ShapeKind::Ellipse,
            "line" => ShapeKind::StraightConnector,
            "custom-shape" => {
                let g = custom_shape(&self.geometry, w, h);
                (flip, corner) = (g.flip, g.corner);
                // One mirrored one way is turned the other way round (measured in LibreOffice).
                if (self.geometry[3] == "true") != (self.geometry[4] == "true") {
                    rot = (360.0 - rot).rem_euclid(360.0);
                }
                if g.side {
                    (x, y, w, h) = (x + (w - h) / 2.0, y + (h - w) / 2.0, h, w);
                    rot = (rot + 90.0).rem_euclid(360.0);
                }
                g.kind
            }
            "frame" if text.is_some() => ShapeKind::TextBox,
            // shortcut: a shape drawn point by point keeps only its text; its path needs a freeform.
            _ => {
                text.as_ref()?;
                drawn = false;
                ShapeKind::TextBox
            }
        };
        (float.x, float.y, float.rot) = (x, y, rot);
        (float.flip_h, float.flip_v) = flip;
        float.alt.text = alt;
        let line = |on: Option<&str>, color: &str| match on {
            Some("none") => None,
            Some(_) => Some(prop(color).and_then(model::parse_color)),
            None => prop(color).and_then(model::parse_color).map(Some),
        };
        let border = ["fo:border", "fo:border-top"].into_iter().find_map(&prop).filter(|_| frame).and_then(border_of);
        let fill = line(prop("draw:fill"), "draw:fill-color").flatten();
        let fill = fill.or_else(|| prop("fo:background-color").filter(|_| frame).and_then(model::parse_color)).filter(|_| drawn && !kind.is_open());
        let stroke = line(prop("draw:stroke"), "svg:stroke-color").map(|c| c.unwrap_or(Rgb(0, 0, 0)));
        let stroke = stroke.or(border.map(|b| b.color.unwrap_or(Rgb(0, 0, 0)))).filter(|_| drawn);
        let stroke_width = len("svg:stroke-width").or(border.map(|b| b.width)).filter(|v| *v > 0.0).unwrap_or(0.75);
        let marker = |k: &str| prop(k).is_some_and(|v| !v.is_empty());
        let arrows = (kind.is_open() && marker("draw:marker-start"), kind.is_open() && marker("draw:marker-end"));
        let mut body = TextBody::default();
        if text.is_some() {
            let own = if frame { [0; 4] } else { TEXT_BOX_INSET };
            let all = len("fo:padding");
            let pad = |k: &str, d: u32| len(k).or(all).map_or(d, |v| (v.clamp(0.0, 1584.0) * 12_700.0).round() as u32);
            let inset =
                [pad("fo:padding-left", own[0]), pad("fo:padding-top", own[1]), pad("fo:padding-right", own[2]), pad("fo:padding-bottom", own[3])];
            body.inset = (inset != TEXT_BOX_INSET).then_some(inset);
            body.anchor = match prop("draw:textarea-vertical-align") {
                Some("middle") => VAlign::Center,
                Some("bottom") => VAlign::Bottom,
                _ => VAlign::Top,
            };
            body.auto_fit = self.grows || prop("draw:auto-grow-height") == Some("true");
        }
        let shape = Shape { kind, fill, stroke, stroke_width, corner, arrows, body, text };
        Some((x, y, Drawing { w, h, float, what: Drawn::Shape(shape) }))
    }

    /// How the text goes around it and what its place is measured from (ODF 1.3 §20.394 and on);
    /// the inverse of [`place_props`].
    fn float<'a>(&self, prop: &dyn Fn(&str) -> Option<&'a str>) -> Float {
        let mut f = Float { wrap: Wrap::Inline, ..Default::default() };
        if self.anchor == "as-char" {
            return f;
        }
        let page = self.anchor == "page";
        f.wrap = match prop("style:wrap") {
            Some("none") => Wrap::TopAndBottom,
            Some("run-through") if prop("style:run-through") == Some("background") => Wrap::BehindText,
            Some("run-through") => Wrap::InFrontOfText,
            None if self.tag != "frame" => Wrap::InFrontOfText,
            _ => Wrap::Square,
        };
        f.wrap_text = match prop("style:wrap") {
            Some("left") => WrapText::Left,
            Some("right") => WrapText::Right,
            Some("biggest") => WrapText::Largest,
            _ => WrapText::BothSides,
        };
        let rel = |k: &str, text: Anchor| match prop(k) {
            Some("page") => Anchor::Page,
            Some(v) if v.starts_with("page-content") => Anchor::Margin,
            None if page => Anchor::Page,
            _ => text,
        };
        f.h_rel = rel("style:horizontal-rel", Anchor::Column);
        f.v_rel = rel("style:vertical-rel", Anchor::Paragraph);
        f.h_align = match prop("style:horizontal-pos") {
            Some("left") => Some(FloatAlign::Start),
            Some("center") => Some(FloatAlign::Center),
            Some("right") => Some(FloatAlign::End),
            Some("inside") => Some(FloatAlign::Inside),
            Some("outside") => Some(FloatAlign::Outside),
            _ => None,
        };
        f.v_align = match prop("style:vertical-pos") {
            Some("top") => Some(FloatAlign::Start),
            Some("middle") => Some(FloatAlign::Center),
            Some("bottom") => Some(FloatAlign::End),
            _ => None,
        };
        let dist = |k: &str| prop(k).and_then(length).unwrap_or(0.0);
        (f.dist, f.dist_top, f.dist_bottom) = (dist("fo:margin-left"), dist("fo:margin-top"), dist("fo:margin-bottom"));
        f
    }
}

/// Where a `w` × `h` drawing at `place` is after `draw:transform` `t` (ODF 1.3 §19.228), as the
/// place it has unturned, and its turn, degrees clockwise.
fn turned(t: &str, place: (f32, f32), w: f32, h: f32) -> (f32, f32, f32) {
    let (mut cx, mut cy, mut turn) = (place.0 + w / 2.0, place.1 + h / 2.0, 0.0f32);
    for f in t.split(')') {
        let Some((name, args)) = f.split_once('(') else { continue };
        let mut args = args.split([' ', ',']).filter(|v| !v.is_empty());
        match name.trim() {
            "rotate" => {
                let a = -args.next().and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite()).unwrap_or(0.0);
                let (sin, cos) = a.sin_cos();
                (cx, cy) = (cx * cos - cy * sin, cx * sin + cy * cos);
                turn += a.to_degrees();
            }
            "translate" => {
                let mut by = || args.next().and_then(length).unwrap_or(0.0);
                (cx, cy) = (cx + by(), cy + by());
            }
            _ => {}
        }
    }
    // Radians come rounded: a hundredth of a degree is as exact as they are.
    (cx - w / 2.0, cy - h / 2.0, ((turn * 100.0).round() / 100.0).rem_euclid(360.0))
}

/// `fo:clip` for a picture with parts cut off: the lengths at its top, right, bottom and left in the
/// size it has by itself (measured in Word and LibreOffice).
// shortcut: a metafile, which has no such size here, is shown whole; needs the size in its header.
fn clip_prop(img: &model::Img) -> String {
    let [l, t, r, b] = img.crop;
    match model::natural_size(&img.data).filter(|_| img.crop != [0.0; 4]) {
        Some((w, h)) => format!(" fo:clip=\"rect({}, {}, {}, {})\"", pt(t * h), pt(r * w), pt(b * h), pt(l * w)),
        None => String::new(),
    }
}

/// The four lengths of an `fo:clip`, points: top, right, bottom, left.
fn clip_of(v: &str) -> Option<[f32; 4]> {
    let inner = v.trim().strip_prefix("rect(")?.strip_suffix(')')?;
    let mut parts = inner.split([',', ' ']).filter(|p| !p.is_empty()).map(|p| if p == "auto" { Some(0.0) } else { length(p) });
    Some([parts.next()??, parts.next()??, parts.next()??, parts.next()??])
}

/// What a `draw:custom-shape` is.
struct Custom {
    kind: ShapeKind,
    flip: (bool, bool),
    corner: Option<u32>,
    /// It is as wide as it is said to be high: turned a quarter.
    side: bool,
}

/// The shape a `draw:enhanced-geometry` ([`DrawSt::geometry`]) draws `w` × `h`.
// shortcut: a path with formulas (Word's, LibreOffice's) is told by its make-up, not worked out;
// what isn't told is a rectangle.
fn custom_shape(g: &[String; 5], w: f32, h: f32) -> Custom {
    let [name, path, space, mirror_h, mirror_v] = g;
    let mirror = (mirror_h == "true", mirror_v == "true");
    let is = |kind, h, v| Custom { kind, flip: (mirror.0 != h, mirror.1 != v), corner: None, side: false };
    match name.trim_start_matches("ooxml-") {
        "round-rectangle" | "roundRect" | "flowchart-alternate-process" | "flowChartAlternateProcess" => {
            return is(ShapeKind::RoundedRectangle, false, false);
        }
        "ellipse" | "flowchart-connector" | "flowChartConnector" => return is(ShapeKind::Ellipse, false, false),
        "isosceles-triangle" | "triangle" => return is(ShapeKind::Triangle, false, false),
        "right-triangle" | "rtTriangle" => return is(ShapeKind::RightTriangle, false, false),
        "diamond" | "flowchart-decision" | "flowChartDecision" => return is(ShapeKind::Diamond, false, false),
        "right-arrow" | "rightArrow" => return is(ShapeKind::Arrow, false, false),
        "left-arrow" | "leftArrow" => return is(ShapeKind::Arrow, true, false),
        "star5" => return is(ShapeKind::Star, false, false),
        "heart" => return is(ShapeKind::Heart, false, false),
        "flowchart-or" | "flowChartOr" => return is(ShapeKind::FlowchartOr, false, false),
        // `mso-spt`: LibreOffice's name for a preset of the old drawing format, by its number.
        "bentConnector2" | "bentConnector3" | "bentConnector4" | "bentConnector5" | "mso-spt33" | "mso-spt34" | "mso-spt35" | "mso-spt36" => {
            return is(ShapeKind::ElbowConnector, false, false);
        }
        "curvedConnector2" | "curvedConnector3" | "curvedConnector4" | "curvedConnector5" | "mso-spt37" | "mso-spt38" | "mso-spt39" | "mso-spt40" => {
            return is(ShapeKind::CurvedConnector, false, false);
        }
        "line" | "straightConnector1" | "mso-spt20" | "mso-spt32" => return is(ShapeKind::StraightConnector, false, false),
        "non-primitive" | "" => {}
        _ => return is(ShapeKind::Rectangle, false, false),
    }
    let mut box_ = space.split_whitespace().filter_map(|v| v.parse::<f32>().ok()).skip(2);
    let (bw, bh) = (box_.next().unwrap_or(21_600.0).max(1.0), box_.next().unwrap_or(21_600.0).max(1.0));
    let operands: Vec<&str> = path.split_whitespace().filter(|v| !v.starts_with(|c: char| c.is_ascii_alphabetic())).take(4096).collect();
    let numbers: Option<Vec<f32>> = operands.iter().map(|v| v.parse::<f32>().ok()).collect();
    let points: Vec<(f32, f32)> = numbers.iter().flatten().copied().collect::<Vec<_>>().chunks_exact(2).map(|p| (p[0] / bw, p[1] / bh)).collect();
    let near = |a: f32, b: f32| (a - b).abs() < 0.003;
    if let ([a, b, .., d], false) = (&points[..], path.contains('Z')) {
        let kind = match (path.contains('C'), points.len()) {
            (true, _) => ShapeKind::CurvedConnector,
            (_, 2) => ShapeKind::StraightConnector,
            _ => ShapeKind::ElbowConnector,
        };
        // Its first leg goes down: a connector turned a quarter.
        if points.len() > 2 && near(a.0, b.0) && !near(a.1, b.1) {
            return Custom { side: true, ..is(kind, d.1 < a.1, d.0 > a.0) };
        }
        return is(kind, d.0 < a.0, d.1 < a.1);
    }
    let least = w.min(h).max(0.01);
    let corner = points.iter().filter(|p| near(p.1, 0.0)).map(|p| p.0.min(1.0 - p.0)).fold(1.0, f32::min) * w / least;
    let corner = (corner * 100_000.0).round().clamp(0.0, 50_000.0) as u32;
    for kind in [
        ShapeKind::Rectangle,
        ShapeKind::Ellipse,
        ShapeKind::Diamond,
        ShapeKind::Triangle,
        ShapeKind::RightTriangle,
        ShapeKind::Arrow,
        ShapeKind::Star,
        ShapeKind::Heart,
        ShapeKind::FlowchartOr,
        ShapeKind::RoundedRectangle,
    ] {
        let corner = (kind == ShapeKind::RoundedRectangle).then_some(corner);
        let outline = closed_outline(kind, w, h, corner);
        let same = |fh: bool, fv: bool| {
            outline.len() == points.len()
                && outline
                    .iter()
                    .zip(&points)
                    .all(|(o, p)| near(if fh { 1.0 - o.0 } else { o.0 }, p.0) && near(if fv { 1.0 - o.1 } else { o.1 }, p.1))
        };
        if let Some((fh, fv)) = [(false, false), (true, false), (false, true), (true, true)].into_iter().find(|(fh, fv)| same(*fh, *fv)) {
            return Custom { corner, ..is(kind, fh, fv) };
        }
    }
    let arcs = path.contains(['A', 'B', 'G', 'T', 'U', 'V', 'W', 'X', 'Y', 'Q', 'C']);
    let kind = match (arcs, path.contains('L'), operands.len() / 2) {
        (true, true, _) => ShapeKind::RoundedRectangle,
        (true, false, _) => ShapeKind::Ellipse,
        (_, _, 3) => ShapeKind::Triangle,
        (_, _, 7) => ShapeKind::Arrow,
        (_, _, 10) => ShapeKind::Star,
        _ => ShapeKind::Rectangle,
    };
    is(kind, false, false)
}

/// The outline of a closed shape drawn `w` × `h`, in a 1 × 1 space.
fn closed_outline(kind: ShapeKind, w: f32, h: f32, corner: Option<u32>) -> Vec<(f32, f32)> {
    wordcraft_doc::wrap::shape_outline(kind, w, h, corner).unwrap_or_else(|| vec![(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)])
}

/// The note or comment being read, and the paragraph it stands in.
struct Nest {
    /// Element depth.
    at: usize,
    /// The comment's id, or none for a note.
    comment: Option<u32>,
    note: Note,
    info: Comment,
    /// What text goes to instead of a paragraph: the comment's author, date or initials.
    field: Option<u8>,
    para: Option<Para>,
    fmt: Vec<Fmt>,
    look: Look,
    lists: Vec<ListOpen>,
    item_used: Vec<bool>,
    para_cont: bool,
}

struct Body<'a> {
    nest: Option<Box<Nest>>,
    comments: std::collections::BTreeMap<u32, Comment>,
    /// Comment ids by the file's names for them.
    comment_ids: HashMap<String, u32>,
    styles: &'a Styles,
    /// How the styles look, and the look of the open paragraph's: text keeps what it differs in.
    looks: &'a Looks,
    look: Look,
    zip: &'a mut dyn FnMut(&str) -> Option<Vec<u8>>,
    numbering: Numbering,
    /// The definition of each list style used and its last list, and the lists by their `xml:id`.
    list_defs: HashMap<String, (u32, u32)>,
    list_ids: HashMap<String, u32>,
    containers: Vec<Vec<FBlock>>,
    fmt: Vec<Fmt>,
    para: Option<Para>,
    /// The text read last ended in a space collapsed from XML whitespace (not a `text:s`).
    xml_space_end: bool,
    /// Spaces `text:s` may still add to this document.
    s_budget: usize,
    para_cont: bool,
    /// Open lists, and whether their item has a paragraph.
    lists: Vec<ListOpen>,
    item_used: Vec<bool>,
    /// Lists outside the table cells being read.
    lists_saved: Vec<(Vec<ListOpen>, Vec<bool>)>,
    tables: Vec<TableB>,
    cells: Vec<Cell>,
    in_text: bool,
    skip: usize,
    depth: usize,
    /// The drawings being read, the innermost last; those of the page, which go into the next
    /// paragraph.
    shapes: Vec<DrawSt>,
    waiting: Vec<Inline>,
    in_desc: bool,
    /// The master pages' page setups.
    pages: &'a Pages,
    /// The current master page's setup (a column section's page, without its columns).
    page: SectionProps,
    /// The open section; where its blocks start in the body; how many sections have ended.
    sec: SectionProps,
    sec_from: usize,
    sections: usize,
    /// Element depth of the open columned `text:section`.
    cols_at: Option<usize>,
    /// Inside `text:tracked-changes`.
    in_tc: bool,
    /// `text:track-changes` of the document's tracked changes (default on), when it has them.
    track: Option<bool>,
    /// Changed regions read, by id.
    regions: HashMap<String, Region>,
    /// Regions seen (capped at [`MAX_REGIONS`]).
    region_count: usize,
    /// The region being read.
    region: Option<(String, Region)>,
    /// Depth of the `office:change-info` being read, and the field its text goes to.
    info_at: Option<usize>,
    info_field: Option<bool>,
    /// Reading a deletion's content.
    del: Option<DelState>,
    /// Insertions open in the body: (region id, revision).
    active_ins: Vec<(String, RevMark)>,
}

impl<'a> Body<'a> {
    fn new(styles: &'a Styles, looks: &'a Looks, pages: &'a Pages, page: SectionProps, zip: &'a mut dyn FnMut(&str) -> Option<Vec<u8>>) -> Body<'a> {
        Body {
            nest: None,
            comments: Default::default(),
            comment_ids: HashMap::new(),
            styles,
            looks,
            look: Look::default(),
            zip,
            numbering: Numbering::default(),
            list_defs: HashMap::new(),
            list_ids: HashMap::new(),
            containers: vec![Vec::new()],
            fmt: Vec::new(),
            para: None,
            xml_space_end: false,
            s_budget: MAX_TEXT_S_TOTAL,
            para_cont: false,
            lists: Vec::new(),
            lists_saved: Vec::new(),
            item_used: Vec::new(),
            tables: Vec::new(),
            cells: Vec::new(),
            in_text: false,
            skip: 0,
            depth: 0,
            shapes: Vec::new(),
            waiting: Vec::new(),
            in_desc: false,
            pages,
            sec: page.clone(),
            page,
            sec_from: 0,
            sections: 0,
            cols_at: None,
            in_tc: false,
            track: None,
            regions: HashMap::new(),
            region_count: 0,
            region: None,
            info_at: None,
            info_field: None,
            del: None,
            active_ins: Vec::new(),
        }
    }

    /// The list a `text:list` starts or goes on with (ODF 1.3 §5.3.1).
    fn open_list(&mut self, a: &Attrs) -> ListOpen {
        let own = get(a, "text:style-name").map(String::from);
        if let Some(outer) = self.lists.last()
            && (own.is_none() || own == outer.style)
        {
            return ListOpen { item: false, ..outer.clone() };
        }
        let Some((name, levels)) = own.as_ref().and_then(|n| Some((n.clone(), self.styles.lists.get(n)?))) else {
            return ListOpen { style: own, ..Default::default() };
        };
        let last = self.list_defs.get(&name).copied();
        let goes_on = get(a, "text:continue-list")
            .and_then(|id| self.list_ids.get(id).copied())
            .or_else(|| last.filter(|_| get(a, "text:continue-numbering") == Some("true")).map(|l| l.1));
        let num = match (goes_on, last) {
            (Some(n), _) => n,
            // A style's next list starts over.
            (None, Some((_, last))) => {
                let starts = levels.iter().take(9).enumerate().map(|(i, l)| (i as u8, l.level.start)).collect();
                restarted(&mut self.numbering, last, starts).unwrap_or(last)
            }
            (None, None) => {
                let levels = levels
                    .iter()
                    .take(9)
                    .map(|l| {
                        let mut f = l.style.as_ref().map_or_else(Fmt::default, |s| self.styles.text_fmt(s, &Fmt::default()));
                        l.fmt.apply(&mut f);
                        let (indent, hanging) = (l.left.unwrap_or(0.0), -l.first.unwrap_or(0.0));
                        Level { chr: model::char_props(&f), indent, hanging, ..l.level.clone() }
                    })
                    .collect();
                self.numbering.try_add_levels(None, levels).unwrap_or(0)
            }
        };
        if let Some(def) = self.numbering.num(num).map(|n| n.abstract_id) {
            self.list_defs.insert(name, (def, num));
        }
        if let Some(id) = get(a, "xml:id") {
            self.list_ids.insert(id.to_string(), num);
        }
        ListOpen { style: own, item: false, num }
    }

    fn event(&mut self, ev: &Ev) {
        match ev {
            Ev::Start(q, a) => {
                if self.depth < MAX_XML_DEPTH {
                    self.start(q, a);
                } else {
                    self.depth += 1;
                }
            }
            Ev::End(q) => {
                if self.depth <= MAX_XML_DEPTH {
                    self.end(q);
                } else {
                    self.depth -= 1;
                }
            }
            Ev::Text(t) => self.text(t),
        }
    }

    /// The end of the text: what is still open closes.
    fn finish(&mut self) {
        while !self.shapes.is_empty() {
            self.end_shape();
        }
        for i in std::mem::take(&mut self.waiting) {
            self.push_inline(i);
        }
        self.close_nest();
        self.end_para();
        while self.containers.len() > 1 {
            let c = self.containers.pop().unwrap_or_default();
            self.container().extend(c);
        }
    }

    fn container(&mut self) -> &mut Vec<FBlock> {
        if self.containers.is_empty() {
            self.containers.push(Vec::new());
        }
        let n = self.containers.len() - 1;
        &mut self.containers[n]
    }

    fn cur_fmt(&self) -> Fmt {
        self.fmt.last().cloned().unwrap_or_default()
    }

    /// Reading the body itself, not a table cell or a frame.
    fn in_body(&self) -> bool {
        self.containers.len() == 1 && self.tables.is_empty() && self.shapes.is_empty()
    }

    /// End the open section before what comes next, which starts section `next`. An open section
    /// with nothing in it yet takes `next`'s place instead. Only in the body, and at most
    /// [`MAX_SECTIONS`]. True when what comes next follows a section break.
    fn break_section(&mut self, next: SectionProps) -> bool {
        if !self.in_body() {
            return false;
        }
        let Some(body) = self.containers.first_mut() else { return false };
        if body.len() <= self.sec_from {
            let restart = self.sec.page_num_start;
            self.sec = next;
            self.sec.page_num_start = self.sec.page_num_start.or(restart);
            return self.sections > 0;
        }
        if self.sections + 1 >= MAX_SECTIONS {
            return false;
        }
        // A section ends on a paragraph: after a table, an empty one (as Word writes it).
        if !matches!(body.last(), Some(FBlock::Para(p)) if p.section.is_none()) {
            body.push(FBlock::Para(Para::default()));
        }
        if let Some(FBlock::Para(p)) = body.last_mut() {
            p.section = Some(Box::new(std::mem::replace(&mut self.sec, next)));
        }
        self.sec_from = body.len();
        self.sections += 1;
        true
    }

    /// A body paragraph or table of style `name` that names a master page starts a new page with
    /// that page's setup and, when the style says so, page numbering restarted (ODF 1.3 applies
    /// `style:page-number` only with a master page). The section that starts there, if any.
    ///
    /// Rare cases left simple: a master-page paragraph first inside a columned `text:section`
    /// replaces that (still empty) column section, so the columns are lost; a columned section
    /// nested in another is read as part of the outer one.
    fn page_section(&mut self, name: &str) -> Option<SectionProps> {
        if !self.in_body() {
            return None;
        }
        let (master, number) = self.styles.page_start(name);
        let restart = number.flatten();
        let page = master.and_then(|m| self.pages.masters.get(m))?.clone();
        self.page = page.clone();
        Some(SectionProps { start: SectionStart::NextPage, page_num_start: restart, ..page })
    }

    /// Add `i` to the open paragraph, or to a new one.
    fn push_inline(&mut self, i: Inline) {
        if self.para.is_none() {
            self.start_para(None, None);
        }
        self.xml_space_end = false;
        if let Some(p) = &mut self.para {
            p.inlines.push(i);
        }
    }

    /// The formatting of what is read next, as it differs from the paragraph's style.
    fn own_fmt(&self) -> Fmt {
        Fmt { ins: self.open_insertion(), ..fmt_over(self.cur_fmt(), &self.look.fmt) }
    }

    /// A drawing starts.
    fn start_shape(&mut self, q: &str, a: &Attrs) {
        if self.shapes.len() >= MAX_SHAPES_DEEP || (self.del.is_some() && local(q) != "frame") {
            self.skip = 1;
            return;
        }
        let len = |k: &str| get(a, k).and_then(length);
        let mut d = DrawSt {
            at: self.depth,
            tag: local(q).to_string(),
            style: get(a, "draw:style-name").unwrap_or_default().to_string(),
            anchor: get(a, "text:anchor-type").unwrap_or_default().to_string(),
            transform: get(a, "draw:transform").unwrap_or_default().to_string(),
            place: (len("svg:x").unwrap_or(0.0), len("svg:y").unwrap_or(0.0)),
            size: (len("svg:width"), len("svg:height")),
            kind: match get(a, "draw:type") {
                Some("curve") => ShapeKind::CurvedConnector,
                Some("line") => ShapeKind::StraightConnector,
                _ => ShapeKind::ElbowConnector,
            },
            ..Default::default()
        };
        if local(q) == "rect" {
            d.kind = if len("draw:corner-radius").is_some_and(|r| r > 0.0) { ShapeKind::RoundedRectangle } else { ShapeKind::Rectangle };
        }
        if let [Some(x1), Some(y1), Some(x2), Some(y2)] = ["svg:x1", "svg:y1", "svg:x2", "svg:y2"].map(len) {
            d.place = (x1.min(x2), y1.min(y2));
            d.size = (Some((x2 - x1).abs()), Some((y2 - y1).abs()));
            d.flip = (x2 < x1, y2 < y1);
        }
        let text = !matches!(d.tag.as_str(), "frame" | "g");
        self.shapes.push(d);
        if text {
            self.hold();
        }
    }

    /// The text of the drawing just started goes to a container of its own.
    fn hold(&mut self) {
        let held = Held {
            para: self.para.take(),
            fmt: std::mem::take(&mut self.fmt),
            look: std::mem::take(&mut self.look),
            lists: std::mem::take(&mut self.lists),
            item_used: std::mem::take(&mut self.item_used),
            para_cont: std::mem::take(&mut self.para_cont),
        };
        self.xml_space_end = false;
        self.containers.push(Vec::new());
        if let Some(d) = self.shapes.last_mut() {
            d.held = Some(held);
        }
    }

    fn unhold(&mut self) {
        let Some(h) = self.shapes.last_mut().and_then(|d| d.held.take()) else { return };
        self.end_para();
        let blocks = if self.containers.len() > 1 { self.containers.pop().unwrap_or_default() } else { Vec::new() };
        (self.para, self.fmt, self.look) = (h.para, h.fmt, h.look);
        (self.lists, self.item_used, self.para_cont) = (h.lists, h.item_used, h.para_cont);
        if let Some(d) = self.shapes.last_mut() {
            d.text = Some(blocks);
        }
    }

    /// The innermost drawing ends: it goes into the group it is in, or into the paragraph.
    fn end_shape(&mut self) {
        self.unhold();
        let Some(d) = self.shapes.pop() else { return };
        // A group with no text open is what this one is a member of.
        let group = self.shapes.last_mut().filter(|p| p.held.is_none());
        let page = d.anchor == "page";
        let of_text = !page && d.tag == "frame" && d.image.is_some() && matches!(d.anchor.as_str(), "" | "as-char");
        let i = match (d.finish(self.styles, group.is_some()), group) {
            (Some(mut c), Some(p)) => {
                // The group has a member's place.
                (c.2.float.x, c.2.float.y) = (0.0, 0.0);
                if p.children.len() < wordcraft_doc::para::MAX_GROUP_CHILDREN {
                    p.children.push(c);
                }
                return;
            }
            (Some((_, _, Drawing { what: Drawn::Picture(img), .. })), None) if of_text => Inline::Image(img),
            (Some((_, _, d)), None) => Inline::Drawing(Box::new(d)),
            (None, _) => return,
        };
        if page && self.para.is_none() && self.in_body() {
            self.waiting.push(i);
        } else {
            self.push_inline(i);
        }
    }

    /// A note or comment starts: its text goes to a container of its own.
    fn open_nest(&mut self, comment: Option<u32>, endnote: bool) {
        if self.para.is_none() {
            self.start_para(None, None);
        }
        self.xml_space_end = false;
        self.containers.push(Vec::new());
        self.nest = Some(Box::new(Nest {
            at: self.depth,
            comment,
            note: Note { endnote, ..Default::default() },
            info: Comment::default(),
            field: None,
            para: self.para.take(),
            fmt: std::mem::take(&mut self.fmt),
            look: std::mem::take(&mut self.look),
            lists: std::mem::take(&mut self.lists),
            item_used: std::mem::take(&mut self.item_used),
            para_cont: std::mem::take(&mut self.para_cont),
        }));
    }

    fn close_nest(&mut self) {
        if self.nest.is_none() {
            return;
        }
        self.end_para();
        let Some(n) = self.nest.take() else { return };
        let blocks = if self.containers.len() > 1 { self.containers.pop().unwrap_or_default() } else { Vec::new() };
        (self.para, self.fmt, self.look) = (n.para, n.fmt, n.look);
        (self.lists, self.item_used, self.para_cont) = (n.lists, n.item_used, n.para_cont);
        if let Some(id) = n.comment {
            self.comments.insert(id, Comment { blocks, ..n.info });
            self.push_inline(Inline::CommentStart(id));
            return;
        }
        let mut note = Note { blocks, ..n.note };
        let f = Fmt { sup: true, sub: false, ..self.own_fmt() };
        // ODF numbers the text of a note itself; here the number is part of the text.
        if let Some(FBlock::Para(p)) = note.blocks.iter_mut().find(|b| matches!(b, FBlock::Para(_))) {
            if !matches!(p.inlines.first(), Some(Inline::Text(t, _)) if t.starts_with([' ', '\t'])) {
                p.inlines.insert(0, Inline::Text(" ".into(), Fmt::default()));
            }
            p.inlines.insert(0, Inline::Auto(Auto::Note, Fmt { sup: true, ..Default::default() }));
        }
        self.push_inline(Inline::Note(Box::new(note), f));
    }

    fn start_para(&mut self, style: Option<&str>, heading: Option<u8>) {
        self.end_para();
        let st = style.filter(|s| !self.styles.chain(s).is_empty()).unwrap_or("Standard");
        let st = self.styles.para(st);
        let (mut kind, mut pb) = (st.kind, st.page_break);
        // The section break starts the new page; no page break besides.
        if let Some(next) = style.and_then(|s| self.page_section(s))
            && self.break_section(next)
        {
            pb = false;
        }
        if let Some(h) = heading {
            kind = Kind::Heading(h.clamp(1, 6));
        }
        self.look = self.looks.of(kind);
        let look = &self.look;
        let full = if self.looks.of(Kind::Normal).spacing.before.is_some() { st.spacing.or(UNSET) } else { st.spacing };
        let mut p = Para {
            kind,
            align: st.align.or(look.align.map(|_| Align::Left)).filter(|a| look.align != Some(*a)),
            page_break: pb,
            keep_next: st.keep_next && !look.keep_next,
            spacing: full.over(&look.spacing),
            borders: st.borders,
            ..Default::default()
        };
        let mark = fmt_over(st.fmt.clone(), &look.fmt);
        p.mark = (mark != Fmt::default()).then(|| Box::new(mark));
        if st.rule && kind == Kind::Normal {
            p.kind = Kind::Rule;
        }
        if let Some(lv) = self.lists.len().checked_sub(1)
            && self.lists.last().is_some_and(|l| l.item)
        {
            let (style, num) = self.lists.last().map(|l| (l.style.clone(), l.num)).unwrap_or_default();
            let at = style.and_then(|s| self.styles.lists.get(&s)).and_then(|v| v.get(lv.min(9)));
            let ordered = at.is_some_and(|l| !matches!(l.level.format, NumFormat::Bullet | NumFormat::None));
            let (at_left, at_first) = at.map_or((None, None), |l| (l.left, l.first));
            // The level's indents, unless the paragraph has its own.
            let common = |v: Option<f32>| v.filter(|v| *v != 0.0);
            p.spacing.left = st.own.0.or(at_left).or(common(st.spacing.left));
            p.spacing.first = st.own.1.or(at_first).or(common(st.spacing.first));
            // Our list style has no space between items; the file's says so itself.
            p.spacing.contextual = p.spacing.contextual.or(full.contextual);
            p.list = Some(ListInfo { ordered, level: lv.min(8) as u8, start: 1, num });
            self.para_cont = self.item_used.last().copied().unwrap_or(false);
            if let Some(u) = self.item_used.last_mut() {
                *u = true;
            }
        } else {
            self.para_cont = false;
        }
        let left = if p.list.is_some() { p.spacing.left } else { st.spacing.left }.unwrap_or(0.0);
        p.tabs = st.tabs.into_iter().map(|t| TabStop { pos: t.pos + left, ..t }).collect();
        self.fmt.push(st.fmt);
        self.para = Some(p);
        if self.in_body() {
            for i in std::mem::take(&mut self.waiting) {
                self.push_inline(i);
            }
        }
    }

    fn end_para(&mut self) {
        let Some(mut p) = self.para.take() else { return };
        self.fmt.pop();
        // A paragraph ending inside an open insertion has an inserted mark. (Paragraphs that
        // `place_deletion` splits off keep only the marks read inside their region.)
        if p.mark_ins.is_none() {
            p.mark_ins = self.open_insertion().map(Box::new);
        }
        self.finish_para(p);
    }

    /// The innermost insertion open where text is being read (the body, or deleted content).
    fn open_insertion(&self) -> Option<RevMark> {
        let open = match &self.del {
            Some(d) => &d.ins,
            None => &self.active_ins,
        };
        open.last().map(|(_, m)| m.clone())
    }

    /// Add a finished paragraph to the current container.
    fn finish_para(&mut self, mut p: Para) {
        // Spaces next to tracked text are part of a change.
        let tracked = self.del.is_some()
            || p.mark_ins.is_some()
            || p.mark_del.is_some()
            || p.inlines.iter().filter_map(Inline::fmt).any(|f| f.ins.is_some() || f.del.is_some());
        // Leading XML whitespace is never read (see `text`); a trailing one is trimmed here.
        // Explicit `text:s` spaces and tabs stay.
        let xml_space_end = std::mem::take(&mut self.xml_space_end);
        if p.kind != Kind::Code
            && !tracked
            && xml_space_end
            && let Some(Inline::Text(t, _)) = p.inlines.last_mut()
            && t.ends_with(' ')
        {
            t.pop();
            if t.is_empty() {
                p.inlines.pop();
            }
        }
        if p.kind == Kind::Rule {
            if p.is_empty() {
                p.borders = None;
            } else {
                p.kind = Kind::Normal;
            }
        }
        if p.kind == Kind::Code {
            for i in &mut p.inlines {
                if let Inline::Text(_, f) = i {
                    f.code = false;
                }
            }
        }
        let cont = std::mem::take(&mut self.para_cont);
        let level = p.list.map(|l| l.level);
        let c = self.container();
        if cont
            && let Some(FBlock::Para(prev)) = c.last_mut()
            && prev.list.is_some()
            && prev.list.map(|l| l.level) == level
        {
            prev.push_text("\n", &Fmt::default());
            prev.inlines.extend(p.inlines);
            return;
        }
        c.push(FBlock::Para(p));
    }

    fn push_text(&mut self, t: &str) {
        if self.para.is_none() {
            if t.trim().is_empty() {
                return;
            }
            self.start_para(None, None);
        }
        let f = self.own_fmt();
        self.xml_space_end = false;
        if let Some(p) = &mut self.para {
            p.push_text(t, &f);
        }
    }

    fn text(&mut self, t: &str) {
        if self.skip > 0 || !self.in_text {
            return;
        }
        if self.info_at.is_some() {
            if let (Some(field), Some((_, r))) = (self.info_field, &mut self.region) {
                let s = if field { &mut r.author } else { &mut r.date };
                let room = MAX_INFO_CHARS.saturating_sub(s.chars().count());
                s.extend(t.chars().take(room));
            }
            return;
        }
        if self.in_tc && self.del.is_none() {
            return;
        }
        if let Some(n) = &mut self.nest
            && let Some(k) = n.field
        {
            let s = match k {
                0 => &mut n.info.author,
                1 => &mut n.info.date,
                _ => &mut n.info.initials,
            };
            let room = MAX_INFO_CHARS.saturating_sub(s.chars().count());
            s.extend(t.chars().take(room));
            return;
        }
        if self.in_desc {
            if let Some(d) = self.shapes.last_mut() {
                d.alt.push_str(t);
            }
            return;
        }
        let Some(p) = &self.para else {
            return;
        };
        // Collapse XML whitespace.
        let shows = |i: &&Inline| !matches!(i, Inline::Anchor(_) | Inline::CommentStart(_) | Inline::CommentEnd(_));
        let mut prev_space = match p.inlines.iter().rev().find(shows) {
            Some(Inline::Text(x, _)) => x.ends_with([' ', '\n', '\t']),
            Some(_) => false,
            None => true,
        };
        let mut s = String::with_capacity(t.len());
        for c in t.chars() {
            if matches!(c, ' ' | '\t' | '\n' | '\r') {
                if !prev_space {
                    s.push(' ');
                    prev_space = true;
                }
            } else {
                s.push(c);
                prev_space = false;
            }
        }
        if !s.is_empty() {
            self.push_text(&s);
            self.xml_space_end = s.ends_with(' ');
        }
    }

    fn start(&mut self, q: &str, a: &Attrs) {
        self.depth += 1;
        if q == "office:text" {
            self.in_text = true;
            return;
        }
        if self.skip > 0 {
            self.skip += 1;
            return;
        }
        if !self.in_text {
            return;
        }
        if self.info_at.is_some() {
            self.info_field = match local(q) {
                "creator" => Some(true),
                "date" => Some(false),
                _ => None,
            };
            return;
        }
        if self.in_tc {
            if self.del.is_none() {
                self.tracked_start(q, a);
                return;
            }
            // Inside deleted content: only insertions (text inserted, then deleted) nest.
            if matches!(local(q), "change-start" | "change-end") {
                let regions = &self.regions;
                if let Some(d) = &mut self.del {
                    change_mark(regions, &mut d.ins, local(q) == "change-start", a);
                }
                return;
            }
            if matches!(local(q), "tracked-changes" | "changed-region" | "insertion" | "deletion" | "format-change" | "change") {
                self.skip = 1;
                return;
            }
            if local(q) == "change-info" && self.region.is_some() {
                self.info_at = Some(self.depth);
                return;
            }
        }
        match local(q) {
            "tracked-changes" => {
                if self.para.is_none() && self.tables.is_empty() && self.cells.is_empty() && self.shapes.is_empty() {
                    self.in_tc = true;
                    self.track = Some(get(a, "text:track-changes") != Some("false"));
                } else {
                    self.skip = 1;
                }
            }
            "change" => {
                if let Some(id) = get(a, "text:change-id")
                    && self.regions.get(id).is_some_and(|r| r.kind == Some(RevisionKind::Delete))
                    && let Some(r) = self.regions.remove(id)
                {
                    let mark = r.mark();
                    self.place_deletion(r.blocks, mark);
                }
            }
            "change-start" | "change-end" => change_mark(&self.regions, &mut self.active_ins, local(q) == "change-start", a),
            "note" if self.nest.is_none() => self.open_nest(None, get(a, "text:note-class") == Some("endnote")),
            "note-citation" => {
                if let Some(n) = &mut self.nest {
                    n.note.mark = get(a, "text:label").unwrap_or("").chars().take(MAX_INFO_CHARS).collect();
                }
                self.skip = 1;
            }
            "annotation" if self.nest.is_none() && self.comment_ids.len() < MAX_REGIONS => {
                let next = self.comment_ids.len() as u32 + 1;
                let name = get(a, "office:name").map_or_else(|| format!(" {next}"), String::from);
                match self.comment_ids.entry(name) {
                    Entry::Occupied(_) => self.skip = 1,
                    Entry::Vacant(e) => {
                        e.insert(next);
                        self.open_nest(Some(next), false);
                    }
                }
            }
            "annotation-end" => {
                if let Some(id) = get(a, "office:name").and_then(|n| self.comment_ids.get(n)).copied() {
                    self.push_inline(Inline::CommentEnd(id));
                }
            }
            "creator" | "date" | "creator-initials" if self.nest.as_ref().is_some_and(|n| n.comment.is_some()) => {
                if let Some(n) = &mut self.nest {
                    n.field = Some(match local(q) {
                        "creator" => 0,
                        "date" => 1,
                        _ => 2,
                    });
                }
            }
            "page-number" | "page-count" if q.starts_with("text:") => {
                if self.para.is_some() {
                    let a = if local(q) == "page-number" { Auto::Page } else { Auto::Pages };
                    let f = self.own_fmt();
                    self.push_inline(Inline::Auto(a, f));
                }
                // What it holds is the number as it was.
                self.skip = 1;
            }
            "note"
            | "annotation"
            | "sequence-decls"
            | "forms"
            | "variable-decls"
            | "user-field-decls"
            | "index-title-template"
            | "table-of-content-source" => {
                self.skip = 1;
            }
            "text-box" if self.del.is_none() && self.shapes.last().is_some_and(|d| d.held.is_none() && d.text.is_none()) => {
                // A frame's height is the least one its text can have (ODF 1.3 §20.182).
                if let Some(d) = self.shapes.last_mut()
                    && let Some(h) = get(a, "fo:min-height").and_then(length)
                {
                    (d.size.1, d.grows) = (Some(d.size.1.map_or(h, |v| v.max(h))), true);
                }
                self.hold();
            }
            "text-box" => self.skip = 1,
            "enhanced-geometry" => {
                if let Some(d) = self.shapes.last_mut() {
                    d.geometry = ["draw:type", "draw:enhanced-path", "svg:viewBox", "draw:mirror-horizontal", "draw:mirror-vertical"]
                        .map(|k| get(a, k).unwrap_or_default().to_string());
                }
                self.skip = 1;
            }
            // Drawing shapes (ODF 1.3 §10.3), with their text.
            "g" if q.starts_with("draw:") => self.start_shape(q, a),
            "rect" | "line" | "polyline" | "polygon" | "regular-polygon" | "path" | "circle" | "ellipse" | "connector" | "caption" | "measure"
            | "custom-shape"
                if q.starts_with("draw:") =>
            {
                self.start_shape(q, a);
            }
            "p" | "h" if !self.in_desc => {
                let h =
                    if local(q) == "h" { Some(get(a, "text:outline-level").and_then(|v| v.trim().parse::<u8>().ok()).unwrap_or(1)) } else { None };
                self.start_para(get(a, "text:style-name"), h);
            }
            "span" => {
                let base = self.cur_fmt();
                let f = match get(a, "text:style-name") {
                    Some(s) => self.styles.text_fmt(s, &base),
                    None => base,
                };
                self.fmt.push(f);
            }
            "a" => {
                let mut f = self.cur_fmt();
                if let Some(h) = get(a, "xlink:href").filter(|h| !h.is_empty()) {
                    f.link = Some(h.to_string());
                }
                if let Some(s) = get(a, "text:style-name") {
                    f = self.styles.text_fmt(s, &f);
                }
                self.fmt.push(f);
            }
            "s" => {
                let n = get(a, "text:c").and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1).clamp(1, 1000).min(self.s_budget);
                self.s_budget -= n;
                self.push_text(&" ".repeat(n));
            }
            "tab" => self.push_text("\t"),
            "line-break" => self.push_text("\n"),
            "bookmark" | "bookmark-start" => {
                if let Some(n) = get(a, "text:name") {
                    if self.para.is_none() {
                        self.start_para(None, None);
                    }
                    if let Some(p) = &mut self.para {
                        p.inlines.push(Inline::Anchor(n.to_string()));
                    }
                }
            }
            "list" => {
                self.end_para();
                if self.lists.len() < 64 {
                    let open = self.open_list(a);
                    self.lists.push(open);
                    self.item_used.push(false);
                } else {
                    self.skip = 1;
                }
            }
            "list-item" | "list-header" => {
                let level = self.lists.len().saturating_sub(1).min(8) as u8;
                let start = get(a, "text:start-value").and_then(|v| v.trim().parse::<u32>().ok()).map(|v| v.min(32_767));
                if let Some(l) = self.lists.last_mut() {
                    l.item = true;
                    if let Some(v) = start
                        && let Some(n) = restarted(&mut self.numbering, l.num, vec![(level, v)])
                    {
                        l.num = n;
                    }
                }
                if let Some(u) = self.item_used.last_mut() {
                    *u = false;
                }
            }
            "table" if q.starts_with("table:") => {
                self.end_para();
                // A body table whose style names a master page starts that page (ODF 1.3 §19.509).
                if let Some(next) = get(a, "table:style-name").and_then(|s| self.page_section(s)) {
                    self.break_section(next);
                }
                if self.tables.len() >= model::MAX_DEPTH {
                    self.skip = 1;
                    return;
                }
                let chain = get(a, "table:style-name").map(|s| self.styles.chain(s)).unwrap_or_default();
                self.tables.push(TableB {
                    indent: chain.iter().find_map(|(_, s)| s.indent),
                    align: chain.iter().find_map(|(_, s)| s.align),
                    ..Default::default()
                });
            }
            "table-column" => {
                let w = get(a, "table:style-name").and_then(|s| self.styles.chain(s).iter().find_map(|(_, s)| s.width));
                let n = get(a, "table:number-columns-repeated").and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(1).clamp(1, 63);
                if let Some(t) = self.tables.last_mut() {
                    let room = 63usize.saturating_sub(t.widths.len());
                    t.widths.extend(std::iter::repeat_n(w, n.min(room)));
                }
            }
            "table-row" => {
                let height = get(a, "table:style-name").and_then(|s| self.styles.chain(s).iter().find_map(|(_, s)| s.height));
                if let Some(t) = self.tables.last_mut() {
                    t.height = height;
                    t.row.clear();
                    t.hcover = 0;
                }
            }
            "table-cell" => {
                self.end_para();
                let span = get(a, "table:number-columns-spanned").and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(1).clamp(1, 63);
                let rows = get(a, "table:number-rows-spanned").and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(1).clamp(1, 1000);
                let (cell, margins) = get(a, "table:style-name").and_then(|s| self.styles.cell(s)).unzip();
                let mut own = None;
                if let Some(t) = self.tables.last_mut() {
                    t.hcover = span as usize - 1;
                    t.margins = t.margins.or(margins);
                    own = margins.filter(|m| Some(*m) != t.margins);
                }
                self.cells.push(Cell { colspan: span, rowspan: rows, margins: own, ..cell.unwrap_or_default() });
                self.containers.push(Vec::new());
                self.lists_saved.push((std::mem::take(&mut self.lists), std::mem::take(&mut self.item_used)));
            }
            "covered-table-cell" => {
                if let Some(t) = self.tables.last_mut() {
                    if t.hcover > 0 {
                        t.hcover -= 1;
                    } else if t.row.len() < 63 {
                        t.row.push(Cell { covered: true, ..Default::default() });
                    }
                }
                // The merged cell covers whatever is in it.
                self.skip = 1;
            }
            "frame" => {
                self.start_shape(q, a);
            }
            "image" => {
                if let Some(href) = get(a, "xlink:href")
                    && let Some(d) = self.shapes.last_mut()
                    && d.image.is_none()
                {
                    let path = href.trim_start_matches("./");
                    d.image = (self.zip)(path);
                }
            }
            "desc" | "title" if self.shapes.last().is_some_and(|d| d.at + 1 == self.depth) => self.in_desc = true,
            // A columned section (ODF 1.3 §5.4) is a continuous section with its columns.
            "section" if q.starts_with("text:") => {
                self.end_para();
                if self.cols_at.is_none()
                    && self.in_body()
                    && let Some(columns) = get(a, "text:style-name")
                        .and_then(|s| self.styles.columns(s))
                        // A section whose columns match the open section's (a plain one-column
                        // section in a one-column page) is no new section.
                        .filter(|c| c.count != self.sec.columns.count || (c.count > 1 && *c != self.sec.columns))
                {
                    let next = SectionProps { start: SectionStart::Continuous, page_num_start: None, columns, ..self.page.clone() };
                    self.break_section(next);
                    self.cols_at = Some(self.depth);
                }
            }
            _ => {}
        }
    }

    /// An element inside `text:tracked-changes`, outside deleted content.
    fn tracked_start(&mut self, q: &str, a: &Attrs) {
        match local(q) {
            "changed-region" if self.region.is_none() && self.region_count < MAX_REGIONS => {
                let id = get(a, "text:id").unwrap_or_default().to_string();
                let r = Region { id: self.region_count as u32, ..Default::default() };
                self.region_count += 1;
                self.region = Some((id, r));
            }
            "insertion" | "deletion" | "format-change" if self.region.as_ref().is_some_and(|(_, r)| r.kind.is_none()) => {
                let kind = match local(q) {
                    "insertion" => RevisionKind::Insert,
                    "deletion" => RevisionKind::Delete,
                    _ => RevisionKind::Format,
                };
                if let Some((_, r)) = &mut self.region {
                    r.kind = Some(kind);
                }
                if kind == RevisionKind::Delete {
                    self.containers.push(Vec::new());
                    self.del = Some(DelState {
                        containers: self.containers.len(),
                        tables: self.tables.len(),
                        cells: self.cells.len(),
                        lists_saved: self.lists_saved.len(),
                        fmt: self.fmt.len(),
                        lists: std::mem::take(&mut self.lists),
                        item_used: std::mem::take(&mut self.item_used),
                        ins: Vec::new(),
                    });
                }
            }
            "change-info" if self.region.is_some() => self.info_at = Some(self.depth),
            _ => self.skip = 1,
        }
    }

    /// End a deletion's content: its paragraphs go to the region being read.
    fn close_deletion(&mut self) {
        if self.del.is_none() {
            return;
        }
        self.end_para();
        let Some(d) = self.del.take() else { return };
        let base = d.containers.saturating_sub(1).min(self.containers.len());
        let blocks: Vec<FBlock> = self.containers.split_off(base).into_iter().flatten().filter(|b| matches!(b, FBlock::Para(_))).collect();
        if self.containers.is_empty() {
            self.containers.push(Vec::new());
        }
        self.tables.truncate(d.tables);
        self.cells.truncate(d.cells);
        self.lists_saved.truncate(d.lists_saved);
        self.fmt.truncate(d.fmt);
        self.lists = d.lists;
        self.item_used = d.item_used;
        self.shapes.clear();
        self.in_desc = false;
        self.para_cont = false;
        if let Some((_, r)) = &mut self.region {
            r.blocks = blocks;
        }
    }

    /// Put a deletion's paragraphs back at a `text:change` point, as deleted text. Inside a
    /// paragraph, each deleted paragraph mark splits it; between paragraphs, each deleted
    /// paragraph stands alone with its mark deleted.
    fn place_deletion(&mut self, blocks: Vec<FBlock>, mark: RevMark) {
        let mut paras: Vec<Para> = Vec::new();
        for b in blocks {
            let FBlock::Para(mut p) = b else { continue };
            // Pictures and other objects carry no revision mark: leave them out.
            p.inlines.retain(|i| matches!(i, Inline::Text(..) | Inline::Anchor(_)));
            for i in &mut p.inlines {
                if let Inline::Text(_, f) = i {
                    f.del = Some(mark.clone());
                }
            }
            paras.push(p);
        }
        let append = |dst: &mut Para, src: Vec<Inline>| {
            for i in src {
                match i {
                    Inline::Text(t, f) => dst.push_text(&t, &f),
                    other => dst.inlines.push(other),
                }
            }
        };
        let Some(mut cur) = self.para.take() else {
            self.para_cont = false;
            for mut p in paras {
                p.mark_del = Some(Box::new(mark.clone()));
                self.finish_para(p);
            }
            return;
        };
        let n = paras.len();
        let mut it = paras.into_iter();
        let mut first_mark_ins = None;
        if let Some(first) = it.next() {
            first_mark_ins = first.mark_ins;
            append(&mut cur, first.inlines);
        }
        if n < 2 {
            self.para = Some(cur);
            return;
        }
        let mut rest = Para { kind: cur.kind, list: cur.list, align: cur.align, ..Default::default() };
        // The host paragraph now ends at the first deleted paragraph's mark.
        cur.mark_del = Some(Box::new(mark.clone()));
        cur.mark_ins = first_mark_ins;
        self.finish_para(cur);
        for (k, mut p) in it.enumerate() {
            if k + 2 == n {
                // The last deleted paragraph runs on into the rest of the body paragraph.
                rest.kind = p.kind;
                rest.align = p.align.or(rest.align);
                append(&mut rest, p.inlines);
            } else {
                p.mark_del = Some(Box::new(mark.clone()));
                self.finish_para(p);
            }
        }
        self.para = Some(rest);
    }

    fn end(&mut self, q: &str) {
        self.depth = self.depth.saturating_sub(1);
        if q == "office:text" {
            if self.del.is_some() {
                // Unclosed deleted content (hostile): drop it.
                self.close_deletion();
            }
            self.in_tc = false;
            self.region = None;
            self.info_at = None;
            self.close_nest();
            self.end_para();
            self.in_text = false;
            return;
        }
        if self.skip > 0 {
            self.skip -= 1;
            return;
        }
        if !self.in_text {
            return;
        }
        if let Some(d) = self.info_at {
            if self.depth < d {
                self.info_at = None;
            }
            self.info_field = None;
            return;
        }
        if self.in_tc {
            match local(q) {
                "deletion" if self.del.is_some() => {
                    self.close_deletion();
                    return;
                }
                "changed-region" => {
                    // A deletion left open (hostile) ends with its region.
                    self.close_deletion();
                    if let Some((id, r)) = self.region.take()
                        && r.kind.is_some()
                    {
                        // The first region with an id wins.
                        self.regions.entry(id).or_insert(r);
                    }
                    return;
                }
                "tracked-changes" => {
                    self.close_deletion();
                    self.in_tc = false;
                    self.region = None;
                    return;
                }
                _ if self.del.is_some() => {}
                _ => return,
            }
        }
        match local(q) {
            "note" | "annotation" if self.nest.as_ref().is_some_and(|n| n.at == self.depth + 1) => self.close_nest(),
            "creator" | "date" | "creator-initials" => {
                if let Some(n) = &mut self.nest {
                    n.field = None;
                }
            }
            "p" | "h" if !self.in_desc => self.end_para(),
            "span" | "a" if self.fmt.len() > usize::from(self.para.is_some()) => {
                self.fmt.pop();
            }
            "list" => {
                self.end_para();
                self.lists.pop();
                self.item_used.pop();
            }
            "list-item" | "list-header" => {
                self.end_para();
                if let Some(l) = self.lists.last_mut() {
                    l.item = false;
                }
            }
            "table-cell" => {
                self.end_para();
                let blocks = if self.containers.len() > 1 { self.containers.pop().unwrap_or_default() } else { Vec::new() };
                (self.lists, self.item_used) = self.lists_saved.pop().unwrap_or_default();
                let mut cell = self.cells.pop().unwrap_or_default();
                cell.blocks = blocks;
                if let Some(t) = self.tables.last_mut()
                    && t.row.len() < 63
                {
                    t.row.push(cell);
                }
            }
            "table-row" => {
                if let Some(t) = self.tables.last_mut() {
                    let r = std::mem::take(&mut t.row);
                    if !r.is_empty() && t.rows.len() < wordcraft_doc::table::MAX_ROWS {
                        t.rows.push(r);
                        t.heights.push(t.height.take());
                    }
                }
            }
            "table-header-rows" => {
                if let Some(t) = self.tables.last_mut() {
                    for r in &mut t.rows {
                        for c in r {
                            c.header = true;
                        }
                    }
                }
            }
            "table" if q.starts_with("table:") => {
                self.end_para();
                if let Some(t) = self.tables.pop()
                    && !t.rows.is_empty()
                {
                    self.container().push(FBlock::Table(t.finish()));
                }
            }
            "desc" | "title" => self.in_desc = false,
            "section" if q.starts_with("text:") && self.cols_at == Some(self.depth + 1) => {
                self.end_para();
                self.cols_at = None;
                let next = SectionProps { start: SectionStart::Continuous, page_num_start: None, ..self.page.clone() };
                self.break_section(next);
            }
            "text-box" => self.unhold(),
            _ if self.shapes.last().is_some_and(|d| d.at == self.depth + 1) => self.end_shape(),
            _ => {}
        }
    }
}

/// A `text:change-start` (`start`) or `text:change-end` (attributes `a`) among the insertions
/// `open`: unknown ids, ends without a start and starts past [`MAX_OPEN_INSERTIONS`] are ignored.
fn change_mark(regions: &HashMap<String, Region>, open: &mut Vec<(String, RevMark)>, start: bool, a: &Attrs) {
    let Some(id) = get(a, "text:change-id") else { return };
    if !start {
        if let Some(k) = open.iter().position(|(o, _)| o == id) {
            open.remove(k);
        }
        return;
    }
    if let Some(r) = regions.get(id).filter(|r| r.kind == Some(RevisionKind::Insert))
        && open.len() < MAX_OPEN_INSERTIONS
        && !open.iter().any(|(o, _)| o == id)
    {
        open.push((id.to_string(), r.mark()));
    }
}

fn read_entry(z: &mut zip::ZipArchive<Cursor<&[u8]>>, name: &str) -> Option<Vec<u8>> {
    let f = z.by_name(name).ok()?;
    if f.size() > MAX_ENTRY {
        return None;
    }
    let mut out = Vec::new();
    f.take(MAX_ENTRY).read_to_end(&mut out).ok()?;
    Some(out)
}

/// The pictures a package's frames point at, within one byte budget. Each entry is inflated
/// at most once, and only when the size it declares fits in what is left; the bytes inflated
/// (even from an entry bigger than it declares) and every later copy are charged, so repeated
/// references and lying entries can't go past the budget, and nothing is inflated after it.
struct Pictures {
    /// Entry name → its bytes (`None`: missing, unreadable or over the budget; not retried).
    seen: HashMap<String, Option<Vec<u8>>>,
    /// Bytes still allowed.
    room: u64,
}

impl Pictures {
    fn new(budget: u64) -> Self {
        Pictures { seen: HashMap::new(), room: budget }
    }

    /// The bytes of entry `name`, or `None` when it can't be read or doesn't fit.
    fn get(&mut self, z: &mut zip::ZipArchive<Cursor<&[u8]>>, name: &str) -> Option<Vec<u8>> {
        if let Some(hit) = self.seen.get(name) {
            let d = hit.as_ref().filter(|d| d.len() as u64 <= self.room)?;
            self.room = self.room.saturating_sub(d.len() as u64);
            return Some(d.clone());
        }
        let d = self.inflate(z, name);
        self.seen.insert(name.to_string(), d.clone());
        d
    }

    /// Inflate entry `name`, charging the bytes inflated; `None` when it doesn't fit or fails.
    fn inflate(&mut self, z: &mut zip::ZipArchive<Cursor<&[u8]>>, name: &str) -> Option<Vec<u8>> {
        let room = self.room;
        if room == 0 {
            return None;
        }
        let f = z.by_name(name).ok()?;
        if f.size() > room {
            return None;
        }
        let mut out = Vec::new();
        let read = f.take(room.saturating_add(1)).read_to_end(&mut out);
        self.room = room.saturating_sub(out.len() as u64);
        (read.is_ok() && out.len() as u64 <= room).then_some(out)
    }
}

fn read_meta(xml: &[u8]) -> Meta {
    let mut m = Meta::default();
    let mut cur: Option<String> = None;
    let mut keywords: Vec<String> = Vec::new();
    events(xml, |ev| match ev {
        Ev::Start(q, _) => cur = Some(q),
        Ev::End(_) => cur = None,
        Ev::Text(t) => match cur.as_deref() {
            Some("dc:title") => m.title.push_str(&t),
            Some("dc:subject") => m.subject.push_str(&t),
            Some("dc:description") => m.description.push_str(&t),
            Some("meta:initial-creator") => m.author.push_str(&t),
            Some("dc:creator") if m.author.is_empty() => m.author.push_str(&t),
            Some("meta:keyword") => keywords.push(t),
            Some("meta:creation-date") => m.created.push_str(&t),
            _ => {}
        },
    });
    m.keywords = keywords.join(", ");
    if !m.created.is_empty() && !m.created.ends_with('Z') && !m.created.contains('+') {
        let base = m.created.split('.').next().unwrap_or("").to_string();
        m.created = format!("{base}Z");
    }
    m
}

/// Parse an `.odt` package into the flow model.
pub fn parse(bytes: &[u8]) -> Result<Flow, String> {
    parse_full(bytes).map(|(flow, _)| flow)
}

/// [`parse`], with the last section's properties (the others are on the paragraphs that end them).
fn parse_full(bytes: &[u8]) -> Result<(Flow, SectionProps), String> {
    parse_tracked(bytes).map(|p| (p.flow, p.last))
}

/// A whole document as read.
struct Parsed {
    flow: Flow,
    last: SectionProps,
    /// Whether change tracking is on (`None`: the document has no tracked changes).
    track: Option<bool>,
    /// The headers' and footers' text (see [`Pages`]).
    stories: Vec<Vec<FBlock>>,
    even: bool,
}

fn parse_tracked(bytes: &[u8]) -> Result<Parsed, String> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("ODT: not a valid package ({e})"))?;
    if let Some(mt) = read_entry(&mut z, "mimetype") {
        let mt = String::from_utf8_lossy(&mt);
        if !mt.trim().starts_with("application/vnd.oasis.opendocument.text") {
            return Err(format!("ODT: not a text document ({})", mt.trim()));
        }
    }
    let content = read_entry(&mut z, "content.xml").ok_or("ODT: content.xml is missing")?;
    let mut styles = Styles::default();
    let mut pages = Pages::default();
    // The styles headers and footers use: the automatic ones of styles.xml, not of content.xml.
    let mut page_styles = Styles::default();
    if let Some(s) = read_entry(&mut z, "styles.xml") {
        styles.read(&s, false);
        pages = read_pages(&s);
        page_styles.read(&s, !pages.stories.is_empty());
    }
    let page = pages.first.clone().unwrap_or_default();
    styles.read(&content, true);
    let mut looks = styles.looks();
    let meta = read_entry(&mut z, "meta.xml").map(|m| read_meta(&m)).unwrap_or_default();
    let mut pictures = Pictures::new(MAX_ENTRY);
    let mut fetch = |path: &str| -> Option<Vec<u8>> {
        // A frame may point at any entry, as often as it likes: `Pictures` keeps that bounded.
        pictures.get(&mut z, path)
    };
    let mut body = Body::new(&styles, &looks, &pages, page, &mut fetch);
    events(&content, |ev| body.event(&ev));
    body.finish();
    let mut blocks = body.containers.pop().unwrap_or_default();
    for t in body.tables.drain(..) {
        if !t.rows.is_empty() {
            blocks.push(FBlock::Table(t.finish()));
        }
    }
    // An open section with nothing in it (after a column section at the end) isn't one: the
    // section before it ends the document.
    let mut last = body.sec;
    if blocks.len() <= body.sec_from
        && let Some(FBlock::Para(p)) = blocks.last_mut()
        && let Some(s) = p.section.take()
    {
        last = *s;
    }
    if blocks.is_empty() {
        blocks.push(FBlock::Para(Para::default()));
    }
    let track = body.track;
    let comments = std::mem::take(&mut body.comments);
    let mut numbering = std::mem::take(&mut body.numbering);
    let stories = pages
        .stories
        .iter()
        .map(|evs| {
            let mut b = Body::new(&page_styles, &looks, &pages, SectionProps::default(), &mut fetch);
            b.in_text = true;
            b.numbering = std::mem::take(&mut numbering);
            evs.iter().for_each(|ev| b.event(ev));
            b.finish();
            numbering = std::mem::take(&mut b.numbering);
            b.containers.pop().unwrap_or_default()
        })
        .collect();
    // Black text of the styles themselves is the automatic colour, as other editors state it.
    for (_, l) in &mut looks.0 {
        l.fmt.color = l.fmt.color.filter(|c| *c != Rgb(0, 0, 0));
    }
    Ok(Parsed { flow: Flow { blocks, meta, looks, comments, numbering }, last, track, stories, even: pages.even })
}

/// Parse an `.odt` package into a document.
pub fn import(bytes: &[u8]) -> Result<Document, String> {
    let Parsed { flow, last, track, stories, even } = parse_tracked(bytes)?;
    let mut doc = model::to_doc(&flow);
    doc.last_section = last;
    doc.settings.even_odd_headers = even;
    place_stories(&mut doc, &stories);
    if let Some(t) = track {
        doc.settings.track_changes = t;
    }
    Ok(doc)
}

/// The page setup of each master page in `styles.xml` (ODF 1.3 §16.9), and of the first one,
/// which pages use until a paragraph names another.
#[derive(Default)]
struct Pages {
    /// Their headers and footers are named by place in `stories`, from 1.
    masters: HashMap<String, SectionProps>,
    first: Option<SectionProps>,
    stories: Vec<Vec<Ev>>,
    /// Some page has other headers on even pages.
    even: bool,
}

/// What a page layout says.
#[derive(Default)]
struct Layout {
    attrs: Attrs,
    cols: Option<Columns>,
    /// Height of the header and footer areas with their distance from the text.
    areas: [Option<f32>; 2],
}

/// A master page being read: its name, layout, the one the next page has, and the numbers of its
/// headers' and footers' texts (default, first page, even pages).
type Master = (String, String, Option<String>, [[Option<u32>; 3]; 2]);

fn read_pages(xml: &[u8]) -> Pages {
    let mut layouts: HashMap<String, Layout> = HashMap::new();
    let mut cur: Option<String> = None;
    let mut area: Option<usize> = None;
    let mut masters: Vec<Master> = Vec::new();
    let mut pages = Pages::default();
    // The header or footer being read, and elements open in it.
    let mut story: Option<(Vec<Ev>, usize)> = None;
    let mut budget = MAX_STORY_EVENTS;
    events(xml, |ev| {
        if let Some((evs, open)) = &mut story {
            match &ev {
                Ev::Start(..) => *open += 1,
                Ev::End(_) if *open == 0 => {
                    pages.stories.extend(story.take().map(|(evs, _)| evs));
                    return;
                }
                Ev::End(_) => *open -= 1,
                Ev::Text(_) => {}
            }
            if budget > 0 {
                budget -= 1;
                evs.push(ev);
            }
            return;
        }
        match ev {
            Ev::Start(q, a) => match local(&q) {
                "page-layout" if q.starts_with("style:") => cur = get(&a, "style:name").map(String::from),
                "header-style" => area = Some(0),
                "footer-style" => area = Some(1),
                "page-layout-properties" => {
                    if let Some(n) = &cur
                        && layouts.len() < MAX_SECTIONS
                    {
                        layouts.insert(n.clone(), Layout { attrs: a, ..Default::default() });
                    }
                }
                "header-footer-properties" => {
                    if let Some(k) = area
                        && let Some(slot) = cur.as_ref().and_then(|n| layouts.get_mut(n)).and_then(|l| l.areas.get_mut(k))
                    {
                        let len = |k: &str| get(&a, k).and_then(length).filter(|v| *v >= 0.0);
                        let gap = len(if k == 0 { "fo:margin-bottom" } else { "fo:margin-top" }).unwrap_or(0.0);
                        let height = len("svg:height").or_else(|| len("fo:min-height")).unwrap_or(0.0);
                        // The height has the gap to the text in it (measured in LibreOffice; Word writes
                        // no gap). A dynamic gap gives way to the header's text, a fixed one stays.
                        let eaten = get(&a, "style:dynamic-spacing") == Some("true");
                        *slot = Some(if eaten { height } else { height.max(HEADER_LINE + gap) });
                    }
                }
                "columns" if q.starts_with("style:") => {
                    if let Some(l) = cur.as_ref().and_then(|n| layouts.get_mut(n)) {
                        l.cols = Some(columns_of(&a));
                    }
                }
                "column-sep" => {
                    if let Some(c) = cur.as_ref().and_then(|n| layouts.get_mut(n)).and_then(|l| l.cols.as_mut()) {
                        c.separator = column_sep(&a);
                    }
                }
                "master-page" if masters.len() < MAX_SECTIONS => {
                    if let (Some(n), Some(l)) = (get(&a, "style:name"), get(&a, "style:page-layout-name")) {
                        masters.push((n.to_string(), l.to_string(), get(&a, "style:next-style-name").map(String::from), Default::default()));
                    }
                }
                part @ ("header" | "header-first" | "header-left" | "footer" | "footer-first" | "footer-left") if q.starts_with("style:") => {
                    let on = get(&a, "style:display") != Some("false");
                    if let Some((_, _, _, parts)) = masters.last_mut().filter(|_| on) {
                        let slot = match part.rsplit('-').next() {
                            Some("first") => 1,
                            Some("left") => 2,
                            _ => 0,
                        };
                        if let Some(s) = parts.get_mut(usize::from(part.starts_with("footer"))).and_then(|p| p.get_mut(slot)) {
                            *s = Some(pages.stories.len() as u32 + 1);
                            story = Some((Vec::new(), 0));
                        }
                    }
                }
                _ => {}
            },
            Ev::End(q) => match local(&q) {
                "page-layout" => cur = None,
                "header-style" | "footer-style" => area = None,
                _ => {}
            },
            Ev::Text(_) => {}
        }
    });
    pages.even = masters.iter().any(|(.., p)| p.iter().any(|s| s[2].is_some()));
    let by_name: HashMap<String, (String, [[Option<u32>; 3]; 2])> = masters.iter().map(|(n, l, _, p)| (n.clone(), (l.clone(), *p))).collect();
    for (name, layout, next, mut parts) in masters {
        let Some(mut sec) = layouts.get(&layout).map(page_of) else { continue };
        sec.title_page = parts.iter().any(|p| p[1].is_some());
        // A page style that another one of the same paper follows is that one's first page (how
        // Word and LibreOffice give a first page headers of its own).
        let follows = next.filter(|n| *n != name).and_then(|n| by_name.get(&n)).filter(|(_, p)| *p != parts).and_then(|(l, p)| {
            let page = page_of(layouts.get(l)?);
            let near = |a: f32, b: f32| (a - b).abs() < 1.0;
            let paper = near(page.page_w, sec.page_w)
                && near(page.page_h, sec.page_h)
                && near(page.margin_left, sec.margin_left)
                && near(page.margin_right, sec.margin_right)
                && page.columns == sec.columns;
            // shortcut: a first page with a text height of its own gets the other pages' one, as a
            // section has one; the alternative is losing their headers.
            let text = near(page.margin_top, sec.margin_top) && near(page.margin_bottom, sec.margin_bottom);
            (paper && (text || p.iter().flatten().any(|s| s.is_some()))).then_some((page, p))
        });
        let own_first = !sec.title_page && follows.is_some();
        if let Some((page, rest)) = follows.filter(|_| own_first) {
            sec = page;
            for (p, r) in parts.iter_mut().zip(rest) {
                *p = [r[0], p[0], r[2]];
            }
            sec.title_page = true;
        }
        for p in &mut parts {
            // Pages with nothing of their own have what the others do.
            if sec.title_page && !own_first {
                p[1] = p[1].or(p[0]);
            }
            if pages.even {
                p[2] = p[2].or(p[0]);
            }
        }
        let set = |p: [Option<u32>; 3]| HeaderSet { default: p[0], first: p[1], even: p[2] };
        (sec.headers, sec.footers) = (set(parts[0]), set(parts[1]));
        if pages.first.is_none() {
            pages.first = Some(sec.clone());
        }
        pages.masters.entry(name).or_insert(sec);
    }
    pages
}

/// Give the sections of `doc` their headers and footers: from places in `stories` (see [`Pages`])
/// to parts of the document. A section that has the same ones as the section before only follows it.
fn place_stories(doc: &mut Document, stories: &[Vec<FBlock>]) {
    let mut before: [Option<u32>; 6] = [None; 6];
    // Sections with the same page style share its headers, as they do in the file.
    let mut placed: HashMap<u32, u32> = HashMap::new();
    let mut place = |doc: &mut Document, s: &mut SectionProps| {
        let (h, f) = (s.headers, s.footers);
        let mut now = [h.default, h.first, h.even, f.default, f.first, f.even];
        // First-page text counts only where the section has it.
        for (k, n) in now.iter_mut().enumerate() {
            if k % 3 == 1 && !s.title_page {
                *n = before.get(k).copied().flatten();
            }
        }
        let mut ids = [None; 6];
        for (k, id) in ids.iter_mut().enumerate() {
            let (new, old) = (now.get(k).copied().flatten(), before.get(k).copied().flatten());
            if new != old {
                *id = new.and_then(|n| placed.get(&n)).copied();
                if id.is_some() {
                    continue;
                }
                let blocks = new.and_then(|n| stories.get(n as usize - 1)).map_or(&[][..], Vec::as_slice);
                let blocks = model::part_blocks(doc, blocks);
                *id = doc.try_add_part(if k < 3 { PartKind::Header } else { PartKind::Footer }, blocks).ok();
                placed.extend(new.zip(*id));
            }
        }
        before = now;
        s.headers = HeaderSet { default: ids[0], first: ids[1], even: ids[2] };
        s.footers = HeaderSet { default: ids[3], first: ids[4], even: ids[5] };
    };
    for i in 0..doc.body.len() {
        let Some(mut s) = doc.body.get(i).and_then(|b| b.as_para()).and_then(|p| p.section.clone()) else { continue };
        place(doc, &mut s);
        if let Some(Block::Para(p)) = doc.body.get_mut(i).map(std::sync::Arc::make_mut) {
            p.section = Some(s);
        }
    }
    let mut last = doc.last_section.clone();
    place(doc, &mut last);
    doc.last_section = last;
}

/// Replace `sec` with the page setup of the first master page in `styles.xml`, if any.
#[cfg(test)]
fn apply_page_layout(xml: &[u8], sec: &mut SectionProps) {
    if let Some(first) = read_pages(xml).first {
        *sec = first;
    }
}

/// The page a layout gives: size, margins, columns, and where headers and footers are.
fn page_of(l: &Layout) -> SectionProps {
    let mut sec = SectionProps::default();
    apply_layout(&l.attrs, &mut sec);
    // A one-column layout keeps the default columns (and their gap).
    if let Some(c) = l.cols.as_ref().filter(|c| c.count > 1) {
        sec.columns = c.clone();
    }
    let most = sec.page_w.max(sec.page_h);
    for (k, area) in l.areas.iter().enumerate() {
        // The page's margin is the header's distance; the text starts after the header, even one
        // with nothing in it. Without an area the margin is the text's, as Word has it.
        let Some(area) = area else { continue };
        let (margin, at) = if k == 0 { (&mut sec.margin_top, &mut sec.header) } else { (&mut sec.margin_bottom, &mut sec.footer) };
        *at = *margin;
        *margin = (*margin + area).min(most);
    }
    sec
}

/// A `style:page-layout-properties` element's page size, orientation and margins into `sec`.
fn apply_layout(a: &Attrs, sec: &mut SectionProps) {
    let len = |k: &str| get(a, k).and_then(length).filter(|v| *v >= 0.0);
    // Like the DOCX reader: a page is at least half an inch; at most 22 inches (Word's limit), so a hostile
    // `1e30pt` can't reach layout.
    let page = |k: &str| len(k).filter(|v| *v >= 36.0).map(|v| v.min(1584.0));
    if let (Some(w), Some(h)) = (page("fo:page-width"), page("fo:page-height")) {
        sec.page_w = w;
        sec.page_h = h;
    }
    sec.landscape = match get(a, "style:print-orientation") {
        Some("landscape") => true,
        Some("portrait") => false,
        _ => sec.page_w > sec.page_h,
    };
    for (k, slot) in [
        ("fo:margin-top", &mut sec.margin_top),
        ("fo:margin-bottom", &mut sec.margin_bottom),
        ("fo:margin-left", &mut sec.margin_left),
        ("fo:margin-right", &mut sec.margin_right),
    ] {
        if let Some(v) = len(k) {
            // No margin is larger than the page's longer side (as `w:pgMar` in the DOCX reader).
            *slot = v.min(sec.page_w.max(sec.page_h));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A document with a header, footnote and comment, read back from `format`.
    fn stories(write: fn(&Document) -> Vec<u8>, read: fn(&[u8]) -> Document) {
        let styles = format!(
            r#"<office:document-styles {NS_T}><office:automatic-styles><style:style style:name="B" style:family="text"><style:text-properties fo:font-weight="bold"/></style:style><style:page-layout style:name="L"><style:page-layout-properties fo:margin-top="36pt" fo:margin-bottom="30pt"/><style:header-style><style:header-footer-properties fo:min-height="24pt" fo:margin-bottom="4pt"/></style:header-style></style:page-layout></office:automatic-styles><office:master-styles><style:master-page style:name="M" style:page-layout-name="L"><style:header><text:p>Every <text:span text:style-name="B">page </text:span><text:page-number>7</text:page-number>/<text:page-count>9</text:page-count></text:p></style:header><style:header-left><text:p>Even</text:p></style:header-left><style:header-first><text:p>First</text:p></style:header-first><style:footer style:display="false"><text:p>Off</text:p></style:footer></style:master-page></office:master-styles></office:document-styles>"#
        );
        let content = format!(
            r#"<office:document-content {NS_T}><office:body><office:text><text:p>One<text:note text:note-class="footnote" text:id="n1"><text:note-citation>1</text:note-citation><text:note-body><text:p>Foot text</text:p></text:note-body></text:note> two <office:annotation office:name="c"><dc:creator>Ann</dc:creator><dc:date>2026-01-02T03:04:00</dc:date><text:p>Why?</text:p><text:p>Really</text:p></office:annotation>three<office:annotation-end office:name="c"/> four<text:note text:note-class="endnote" text:id="n2"><text:note-citation text:label="*">*</text:note-citation><text:note-body><text:p>End text</text:p></text:note-body></text:note>.</text:p><text:p>Next</text:p></office:text></office:body></office:document-content>"#
        );
        let mut doc = import(&package(&content, Some(&styles))).unwrap();
        // Formats without notes have them at the end, marked.
        let plain = String::from_utf8(crate::txt::export(&doc)).unwrap();
        assert_eq!(plain, "One[1] two three four[*].\r\nNext\r\n\r\n[1] Foot text\r\n[*] End text\r\n");
        let html = crate::html::export(&doc);
        assert!(html.contains("href=\"#_ftn1\"") && html.contains("<a id=\"_ftn1\">") && html.contains("href=\"#_ednref1\""), "{html}");
        for round in 0..3 {
            let text = |id: u32| doc.parts[&id].blocks.iter().filter_map(|b| b.as_para()).map(|p| p.plain_text()).collect::<Vec<_>>().join("|");
            let sec = &doc.last_section;
            assert!(sec.title_page && doc.settings.even_odd_headers, "round {round}");
            assert!((sec.header - 36.0).abs() < 0.1 && (sec.margin_top - 60.0).abs() < 0.1, "round {round}: {} {}", sec.header, sec.margin_top);
            assert!((sec.margin_bottom - 30.0).abs() < 0.1, "round {round}");
            assert_eq!(text(sec.headers.default.unwrap()), "Every page 1/1", "round {round}");
            assert_eq!(text(sec.headers.first.unwrap()), "First", "round {round}");
            assert_eq!(text(sec.headers.even.unwrap()), "Even", "round {round}");
            let fields = |id: u32| format!("{:?}", doc.parts[&id].blocks);
            let head = fields(sec.headers.default.unwrap());
            assert!(head.contains("PAGE") && head.contains("NUMPAGES"), "round {round}: {head}");
            // The numbers of the notes are objects in the text.
            let kinds: Vec<_> = doc.parts.iter().filter(|(_, p)| matches!(p.kind, PartKind::Footnote | PartKind::Endnote)).collect();
            assert_eq!(kinds.len(), 2, "round {round}");
            assert!(kinds.iter().any(|(id, p)| p.kind == PartKind::Footnote && text(**id).ends_with(" Foot text")), "round {round}");
            assert!(kinds.iter().any(|(id, p)| p.kind == PartKind::Endnote && text(**id).ends_with("End text")), "round {round}");
            let body = format!("{:?}", doc.body);
            assert!(body.contains('*'), "round {round}: {body}");
            let (_, c) = doc.comments.iter().next().unwrap();
            assert_eq!((doc.comments.len(), c.author.as_str(), c.date.trim_end_matches('Z')), (1, "Ann", "2026-01-02T03:04:00"), "round {round}");
            assert_eq!(text(c.part), "Why?|Really", "round {round}");
            doc = read(&write(&doc));
        }
    }

    /// Word calls a file with `style:header-first` corrupt; it and LibreOffice write a first page
    /// of its own as a page style that another one follows.
    #[test]
    fn a_first_page_of_its_own_is_a_page_style_the_usual_one_follows() {
        let styles = format!(
            r#"<office:document-styles {NS_T}><office:automatic-styles><style:page-layout style:name="L"><style:page-layout-properties fo:margin-top="36pt" fo:margin-bottom="30pt"/><style:header-style><style:header-footer-properties fo:min-height="24pt"/></style:header-style><style:footer-style><style:header-footer-properties fo:min-height="20pt"/></style:footer-style></style:page-layout></office:automatic-styles><office:master-styles><style:master-page style:name="Rest" style:page-layout-name="L"><style:header><text:p>Usual</text:p></style:header></style:master-page><style:master-page style:name="Title" style:next-style-name="Rest" style:page-layout-name="L"/></office:master-styles></office:document-styles>"#
        );
        let content = format!(
            r#"<office:document-content {NS_T}><office:automatic-styles><style:style style:name="P" style:family="paragraph" style:master-page-name="Title"/></office:automatic-styles><office:body><office:text><text:p text:style-name="P">One</text:p></office:text></office:body></office:document-content>"#
        );
        let mut doc = import(&package(&content, Some(&styles))).unwrap();
        for round in 0..3 {
            let sec = &doc.last_section;
            let text = |id: Option<u32>| {
                id.map(|id| doc.parts[&id].blocks.iter().filter_map(|b| b.as_para()).map(|p| p.plain_text()).collect::<String>()).unwrap_or_default()
            };
            assert!(sec.title_page, "round {round}");
            assert_eq!((text(sec.headers.default).as_str(), text(sec.headers.first).as_str()), ("Usual", ""), "round {round}");
            assert!((sec.header - 36.0).abs() < 0.1 && (sec.margin_top - 60.0).abs() < 0.1, "round {round}: {} {}", sec.header, sec.margin_top);
            // The footer's area holds the text up with nothing in it.
            assert!((sec.margin_bottom - 50.0).abs() < 0.1, "round {round}: {}", sec.margin_bottom);
            let file = export(&doc).unwrap();
            let xml = |n: &str| String::from_utf8(read_entry(&mut archive(&file), n).unwrap()).unwrap();
            let (content, styles) = (xml("content.xml"), xml("styles.xml"));
            assert!(!styles.contains("header-first") && styles.contains("style:next-style-name=\"StandardNext\""), "round {round}: {styles}");
            assert!(content.contains("style:master-page-name=\"Standard\""), "round {round}");
            doc = import(&file).unwrap();
        }
    }

    /// LibreOffice names a preset of the old drawing format by its number, its path written with formulas.
    #[test]
    fn connectors_named_by_number() {
        let kind = |name: &str| {
            let g = [name, "M 0 0 L ?f0 0 ?f0 21600 21600 21600 N", "0 0 21600 21600", "true", ""].map(String::from);
            let c = custom_shape(&g, 100.0, 50.0);
            assert_eq!(c.flip, (true, false), "{name}");
            c.kind
        };
        assert_eq!(
            ["mso-spt32", "mso-spt33", "mso-spt36"].map(kind),
            [ShapeKind::StraightConnector, ShapeKind::ElbowConnector, ShapeKind::ElbowConnector]
        );
        assert_eq!(
            ["mso-spt38", "ooxml-curvedConnector2", "mso-spt202"].map(kind),
            [ShapeKind::CurvedConnector, ShapeKind::CurvedConnector, ShapeKind::Rectangle]
        );
    }

    #[test]
    fn a_mirrored_shape_is_turned_the_other_way() {
        let rot = |mirror: &str| {
            let content = format!(
                r#"<office:document-content {NS_T} xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0"><office:body><office:text><text:p><draw:custom-shape svg:width="100pt" svg:height="40pt" draw:transform="rotate (-0.5235987755983) translate (100pt 100pt)"><draw:enhanced-geometry draw:type="right-triangle" {mirror}/></draw:custom-shape>a</text:p></office:text></office:body></office:document-content>"#
            );
            let doc = import(&package(&content, None)).unwrap();
            let obj = doc.body.iter().find_map(|b| b.as_para()?.objects.first()).unwrap();
            obj.frame().unwrap().2.rot.round()
        };
        let (h, v) = (r#"draw:mirror-horizontal="true""#, r#"draw:mirror-vertical="true""#);
        assert_eq!([rot(""), rot(h), rot(v), rot(&format!("{h} {v}"))], [30.0, 330.0, 330.0, 30.0]);
    }

    /// LibreOffice's files: the header's height has the gap in it, and the first page has a layout of its own.
    #[test]
    fn a_first_page_with_a_layout_of_its_own() {
        let page = |first_top: u32, height: &str| {
            let styles = format!(
                r#"<office:document-styles {NS_T}><office:automatic-styles><style:page-layout style:name="L"><style:page-layout-properties fo:margin-top="36pt" fo:margin-bottom="30pt"/><style:header-style><style:header-footer-properties {height}/></style:header-style></style:page-layout><style:page-layout style:name="F"><style:page-layout-properties fo:margin-top="{first_top}pt" fo:margin-bottom="30pt"/><style:header-style/></style:page-layout></office:automatic-styles><office:master-styles><style:master-page style:name="Rest" style:page-layout-name="L"><style:header><text:p>Usual</text:p></style:header></style:master-page><style:master-page style:name="Title" style:next-style-name="Rest" style:page-layout-name="F"/></office:master-styles></office:document-styles>"#
            );
            let content = format!(
                r#"<office:document-content {NS_T}><office:automatic-styles><style:style style:name="P" style:family="paragraph" style:master-page-name="Title"/></office:automatic-styles><office:body><office:text><text:p text:style-name="P">One</text:p></office:text></office:body></office:document-content>"#
            );
            let sec = import(&package(&content, Some(&styles))).unwrap().last_section;
            assert!(sec.title_page && sec.headers.default.is_some() && sec.headers.first.is_none(), "{first_top} {height}");
            assert!((sec.header - 36.0).abs() < 0.1, "{first_top} {height}: {}", sec.header);
            sec.margin_top
        };
        for (first_top, height, top) in [
            (60, r#"fo:min-height="24pt" fo:margin-bottom="20pt" style:dynamic-spacing="true""#, 60.0),
            (90, r#"fo:min-height="24pt" fo:margin-bottom="4pt""#, 60.0),
            (60, r#"fo:min-height="0pt" fo:margin-bottom="20pt""#, 36.0 + HEADER_LINE + 20.0),
        ] {
            let got = page(first_top, height);
            assert!((got - top).abs() < 0.1, "{height}: {got}");
        }
    }

    #[test]
    fn headers_notes_and_comments_go_both_ways() {
        stories(|d| export(d).unwrap(), |b| import(b).unwrap());
    }

    #[test]
    fn headers_notes_and_comments_go_both_ways_in_rtf() {
        stories(|d| crate::rtf::export(d).into(), |b| crate::rtf::import(b).unwrap());
    }

    #[test]
    fn sections_share_the_headers_of_their_page_style() {
        let page = |n: &str| {
            format!(
                r#"<style:master-page style:name="{n}" style:page-layout-name="L"><style:header><text:p>Head {n}</text:p></style:header></style:master-page>"#
            )
        };
        let styles = format!(
            r#"<office:document-styles {NS_T}><office:automatic-styles><style:page-layout style:name="L"><style:page-layout-properties fo:margin-top="50pt"/></style:page-layout></office:automatic-styles><office:master-styles>{}{}</office:master-styles></office:document-styles>"#,
            page("A"),
            page("B")
        );
        let paras: String = ["A", "B", "A", "A", "B"].iter().map(|n| format!(r#"<text:p text:style-name="{n}">{n}</text:p>"#)).collect();
        let style = |n: &str| format!(r#"<style:style style:name="{n}" style:family="paragraph" style:master-page-name="{n}"/>"#);
        let content = format!(
            r#"<office:document-content {NS_T}><office:automatic-styles>{}{}</office:automatic-styles><office:body><office:text>{paras}</office:text></office:body></office:document-content>"#,
            style("A"),
            style("B")
        );
        let mut doc = import(&package(&content, Some(&styles))).unwrap();
        let heads = |doc: &Document| {
            let mut now = None;
            let all: Vec<String> = doc
                .sections()
                .iter()
                .map(|(_, s)| {
                    now = s.headers.default.or(now);
                    now.map(|id| doc.parts[&id].blocks[0].as_para().unwrap().plain_text()).unwrap()
                })
                .collect();
            all
        };
        let want = ["Head A", "Head B", "Head A", "Head A", "Head B"];
        assert_eq!(heads(&doc), want);
        assert_eq!(doc.parts.len(), 2);
        doc = import(&export(&doc).unwrap()).unwrap();
        assert_eq!(heads(&doc), want);
        doc = crate::rtf::import(crate::rtf::export(&doc).as_bytes()).unwrap();
        assert_eq!(heads(&doc), want);
    }

    #[test]
    fn covered_cells_and_layouts_without_a_header_area() {
        let styles = format!(
            r#"<office:document-styles {NS_T}><office:automatic-styles><style:page-layout style:name="L"><style:page-layout-properties fo:margin-top="50pt"/></style:page-layout></office:automatic-styles><office:master-styles><style:master-page style:name="M" style:page-layout-name="L"><style:header><text:p>H</text:p></style:header></style:master-page></office:master-styles></office:document-styles>"#
        );
        let content = format!(
            r#"<office:document-content {NS_T}><office:body><office:text><table:table><table:table-column table:number-columns-repeated="2"/><table:table-row><table:table-cell table:number-columns-spanned="2"><text:p>Wide</text:p></table:table-cell><table:covered-table-cell><text:p>Hidden</text:p></table:covered-table-cell></table:table-row></table:table></office:text></office:body></office:document-content>"#
        );
        let doc = import(&package(&content, Some(&styles))).unwrap();
        assert!(matches!(doc.body.first().map(|b| &**b), Some(Block::Table(_))), "{:?}", doc.body);
        assert!(!format!("{:?}", doc.body).contains("Hidden"));
        assert!((doc.last_section.margin_top - 50.0).abs() < 0.1 && doc.last_section.headers.default.is_some());
    }

    #[test]
    fn text_s_runs_are_capped_in_total() {
        let n = MAX_TEXT_S_TOTAL / 1000 * 2; // twice the budget
        let body = format!("<text:p>{}</text:p>", r#"<text:s text:c="1000"/>"#.repeat(n));
        let content =
            format!(r#"<office:document-content {NS_T}><office:body><office:text>{body}</office:text></office:body></office:document-content>"#);
        let f = parse(&package(&content, None)).unwrap();
        let text = format!("{f:?}");
        assert!(text.matches(' ').count() < MAX_TEXT_S_TOTAL + 100_000, "the spaces were not capped");
    }

    #[test]
    fn lengths() {
        assert_eq!(length("1in"), Some(72.0));
        assert_eq!(length("12pt"), Some(12.0));
        assert!((length("2.54cm").unwrap() - 72.0).abs() < 0.01);
        assert_eq!(length("x"), None);
    }

    #[test]
    fn default_paragraph_style_font_becomes_document_font() {
        // LibreOffice keeps the font in the Standard style or in `style:default-style`; the import
        // used to skip both and the text fell back to the built-in body font.
        let content = format!(
            r#"<office:document-content {NS_T}><office:body><office:text><text:p>Hi</text:p></office:text></office:body></office:document-content>"#
        );
        let standard = format!(
            r#"<office:document-styles {NS_T}><office:styles><style:default-style style:family="paragraph"><style:text-properties style:font-name="DejaVu Serif"/></style:default-style><style:style style:name="Standard" style:family="paragraph"><style:text-properties style:font-name="Times New Roman"/></style:style></office:styles></office:document-styles>"#
        );
        let doc = import(&package(&content, Some(&standard))).unwrap();
        assert_eq!(doc.styles.default_chr.font.as_deref(), Some("Times New Roman"));
        let only_default = format!(
            r#"<office:document-styles {NS_T}><office:styles><style:default-style style:family="paragraph"><style:text-properties style:font-name="DejaVu Serif"/></style:default-style></office:styles></office:document-styles>"#
        );
        let doc = import(&package(&content, Some(&only_default))).unwrap();
        assert_eq!(doc.styles.default_chr.font.as_deref(), Some("DejaVu Serif"));
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse(b"not a zip").is_err());
    }

    /// A package holding `entries`, deflated.
    fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in entries {
            z.start_file(*name, o).unwrap();
            z.write_all(data).unwrap();
        }
        z.finish().unwrap().into_inner()
    }

    /// `bytes` (a package) with the size its central directory declares for `name` set to `size`.
    fn declare_size(mut bytes: Vec<u8>, name: &str, size: u32) -> Vec<u8> {
        let at = (0..bytes.len())
            .find(|&i| bytes[i..].starts_with(b"PK\x01\x02") && bytes.get(i + 46..).is_some_and(|r| r.starts_with(name.as_bytes())))
            .unwrap();
        bytes[at + 24..at + 28].copy_from_slice(&size.to_le_bytes());
        bytes
    }

    fn archive(bytes: &[u8]) -> zip::ZipArchive<Cursor<&[u8]>> {
        zip::ZipArchive::new(Cursor::new(bytes)).unwrap()
    }

    #[test]
    fn pictures_are_inflated_once_and_every_use_is_charged() {
        // Every frame on a picture inflated it again, even once the budget was used up.
        let a = zip_of(&[("p.png", &[1u8; 300])]);
        let b = zip_of(&[("p.png", &[2u8; 300]), ("q.png", &[3u8; 10])]);
        let (mut za, mut zb) = (archive(&a), archive(&b));
        let mut pics = Pictures::new(1000);
        assert_eq!(pics.get(&mut za, "p.png"), Some(vec![1u8; 300]));
        // Kept from the first read: the entry isn't read again (another package's would differ).
        assert_eq!(pics.get(&mut zb, "p.png"), Some(vec![1u8; 300]));
        assert_eq!(pics.get(&mut zb, "p.png"), Some(vec![1u8; 300]));
        assert_eq!(pics.room, 100);
        // A fourth copy doesn't fit; an entry that couldn't be read isn't looked up again.
        assert_eq!(pics.get(&mut za, "p.png"), None);
        assert_eq!(pics.get(&mut za, "q.png"), None);
        assert_eq!(pics.get(&mut zb, "q.png"), None);
        assert_eq!(pics.room, 100);
    }

    #[test]
    fn pictures_over_the_budget_are_not_inflated() {
        // An entry declaring more than is left is refused before inflating, and costs nothing.
        let pkg = zip_of(&[("big.png", &[0u8; 1200]), ("ok.png", &[5u8; 300])]);
        let mut z = archive(&pkg);
        let mut pics = Pictures::new(1000);
        assert_eq!(pics.get(&mut z, "big.png"), None);
        assert_eq!(pics.room, 1000);
        assert_eq!(pics.get(&mut z, "ok.png").map(|d| d.len()), Some(300));
        // One inflating to more than it declares: zip 9 fails the read past the declared size, so it
        // is refused before it reaches the budget and charges nothing.
        let liar = declare_size(zip_of(&[("liar.png", &[0u8; 5000]), ("ok.png", &[5u8; 10])]), "liar.png", 10);
        let mut z = archive(&liar);
        let mut pics = Pictures::new(1000);
        assert_eq!(pics.get(&mut z, "liar.png"), None);
        assert_eq!(pics.room, 1000);
        assert_eq!(pics.get(&mut z, "ok.png").map(|d| d.len()), Some(10));
    }

    #[test]
    fn frames_sharing_a_picture_all_show_it() {
        let png = [b"\x89PNG\r\n\x1a\n".as_slice(), &[7u8; 300]].concat();
        let frames = r#"<draw:frame svg:width="1in" svg:height="1in"><draw:image xlink:href="Pictures/a.png"/></draw:frame>"#.repeat(3);
        let content = format!(
            r#"<office:document-content {NS_T}><office:body><office:text><text:p>{frames}</text:p></office:text></office:body></office:document-content>"#
        );
        let pkg = zip_of(&[("content.xml", content.as_bytes()), ("Pictures/a.png", &png)]);
        let flow = parse(&pkg).unwrap();
        let imgs: Vec<&model::Img> =
            paras(&flow).into_iter().flat_map(|p| &p.inlines).filter_map(|i| if let Inline::Image(img) = i { Some(img) } else { None }).collect();
        assert_eq!(imgs.len(), 3);
        assert!(imgs.iter().all(|i| i.data.as_slice() == png.as_slice()));
        assert_eq!(import(&pkg).unwrap().media.len(), 1);
    }

    const NS_T: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0""#;

    /// A package with `content.xml` and, when given, `styles.xml`.
    fn package(content: &str, styles: Option<&str>) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, data) in
            [("mimetype", "application/vnd.oasis.opendocument.text"), ("content.xml", content)].into_iter().chain(styles.map(|s| ("styles.xml", s)))
        {
            z.start_file(name, o).unwrap();
            z.write_all(data.as_bytes()).unwrap();
        }
        z.finish().unwrap().into_inner()
    }

    fn paras(f: &Flow) -> Vec<&Para> {
        f.blocks.iter().filter_map(|b| if let FBlock::Para(p) = b { Some(p) } else { None }).collect()
    }

    #[test]
    fn common_paragraph_styles_give_text_formatting() {
        // #436: a common paragraph style's text properties reach its paragraphs, directly,
        // through a derived common style and through an automatic style's parent.
        let props = r##"<style:text-properties fo:font-weight="bold" fo:color="#ff0000" fo:font-size="24pt"/>"##;
        let styles = format!(
            r#"<office:document-styles {NS_T}><office:styles><style:style style:name="Standard" style:family="paragraph"/><style:style style:name="Emphasis" style:family="paragraph" style:parent-style-name="Standard">{props}</style:style><style:style style:name="Derived" style:family="paragraph" style:parent-style-name="Emphasis"/></office:styles></office:document-styles>"#
        );
        let content = format!(
            r#"<office:document-content {NS_T}><office:automatic-styles><style:style style:name="Bridge" style:family="paragraph" style:parent-style-name="Emphasis"/></office:automatic-styles><office:body><office:text><text:p>Plain</text:p><text:p text:style-name="Emphasis">Common</text:p><text:p text:style-name="Derived">Derived</text:p><text:p text:style-name="Bridge">Bridge</text:p></office:text></office:body></office:document-content>"#
        );
        let f = parse(&package(&content, Some(&styles))).unwrap();
        let ps = paras(&f);
        assert_eq!(ps.len(), 4);
        let fmt = |p: &Para| p.inlines.iter().find_map(|i| if let Inline::Text(_, f) = i { Some(f.clone()) } else { None }).unwrap();
        assert_eq!(fmt(ps[0]), Fmt::default());
        for p in &ps[1..] {
            let f = fmt(p);
            assert!(f.bold && f.color == Some(Rgb(255, 0, 0)) && f.size == Some(24.0), "{}: {f:?}", p.text());
        }
    }

    #[test]
    fn text_after_a_drawing_shape_stays_in_its_paragraph() {
        // #1654: a shape's own text:p closed the paragraph it is anchored in, and the text after
        // the shape was dropped. Shapes are skipped like text boxes; the paragraph keeps its text.
        let draw =
            r#"xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0""#;
        let content = format!(
            r#"<office:document-content {NS_T} {draw}><office:body><office:text><text:p text:style-name="Heading"><draw:custom-shape svg:width="20mm" svg:height="20mm"><text:p>In the shape</text:p><draw:enhanced-geometry draw:type="rectangle"/></draw:custom-shape>Before <draw:rect><text:p/></draw:rect>middle <draw:g><draw:ellipse><text:p>In the group</text:p></draw:ellipse></draw:g>after</text:p><text:p>Next</text:p></office:text></office:body></office:document-content>"#
        );
        let styles = format!(
            r#"<office:document-styles {NS_T}><office:styles><style:style style:name="Heading" style:family="paragraph"><style:text-properties fo:font-weight="bold"/></style:style></office:styles></office:document-styles>"#
        );
        let f = parse(&package(&content, Some(&styles))).unwrap();
        let ps = paras(&f);
        assert_eq!(ps.iter().map(|p| p.text()).collect::<Vec<_>>(), ["Before middle after", "Next"]);
        assert!(ps[0].inlines.iter().all(|i| !matches!(i, Inline::Text(_, f) if !f.bold)), "{:?}", ps[0].inlines);
    }

    #[test]
    fn page_size_orientation_and_margins_round_trip() {
        // #810: the page setup written on export is read back on import.
        let mut doc = Document::new();
        doc.last_section.page_w = 841.0;
        doc.last_section.page_h = 595.0;
        doc.last_section.landscape = true;
        doc.last_section.margin_left = 36.0;
        doc.last_section.margin_top = 54.0;
        let back = import(&export(&doc).unwrap()).unwrap();
        let s = &back.last_section;
        assert!(s.landscape);
        assert_eq!((s.page_w, s.page_h), (841.0, 595.0));
        assert_eq!((s.margin_left, s.margin_top), (36.0, 54.0));
    }

    #[test]
    fn page_layout_follows_the_first_master_page() {
        let xml = br#"<office:document-styles><office:automatic-styles>
            <style:page-layout style:name="pm1"><style:page-layout-properties fo:page-width="21cm" fo:page-height="29.7cm"/></style:page-layout>
            <style:page-layout style:name="pm2">
            <style:page-layout-properties fo:page-width="10in" fo:page-height="5in" fo:margin-left="1in" style:print-orientation="landscape"/>
            </style:page-layout>
            </office:automatic-styles><office:master-styles>
            <style:master-page style:name="Standard" style:page-layout-name="pm2"/>
            <style:master-page style:name="Other" style:page-layout-name="pm1"/>
            </office:master-styles></office:document-styles>"#;
        let mut sec = wordcraft_doc::SectionProps::default();
        apply_page_layout(xml, &mut sec);
        assert!(sec.landscape);
        assert_eq!((sec.page_w, sec.page_h, sec.margin_left, sec.margin_top), (720.0, 360.0, 72.0, 72.0));
    }

    #[test]
    fn hostile_page_layout_values_are_clamped() {
        let styles = |w: &str, h: &str, m: &str| {
            format!(
                r#"<office:document-styles><office:automatic-styles><style:page-layout style:name="pm1">
                <style:page-layout-properties fo:page-width="{w}" fo:page-height="{h}" fo:margin-top="{m}"
                fo:margin-bottom="{m}" fo:margin-left="{m}" fo:margin-right="{m}"/></style:page-layout>
                </office:automatic-styles><office:master-styles>
                <style:master-page style:name="Standard" style:page-layout-name="pm1"/></office:master-styles>
                </office:document-styles>"#
            )
        };
        // Huge values: the page is capped at 22 inches and margins at the page's longer side.
        let mut sec = wordcraft_doc::SectionProps::default();
        apply_page_layout(styles("1e30pt", "1e30in", "1e30pt").as_bytes(), &mut sec);
        assert_eq!((sec.page_w, sec.page_h), (1584.0, 1584.0));
        assert_eq!((sec.margin_top, sec.margin_left), (1584.0, 1584.0));
        // Negative, zero, tiny and non-numeric values leave the defaults alone.
        let def = wordcraft_doc::SectionProps::default();
        for (w, h, m) in [("-10in", "-5in", "-1in"), ("0pt", "0pt", "NaNpt"), ("1pt", "2pt", "infpt"), ("NaN", "inf", "x")] {
            let mut sec = wordcraft_doc::SectionProps::default();
            apply_page_layout(styles(w, h, m).as_bytes(), &mut sec);
            assert_eq!((sec.page_w, sec.page_h), (def.page_w, def.page_h), "{w} {h}");
            assert_eq!((sec.margin_top, sec.margin_right), (def.margin_top, def.margin_right), "{m}");
            assert!(sec.page_w.is_finite() && sec.margin_left.is_finite());
        }
    }

    #[test]
    fn table_cell_style_background_is_shading() {
        // #437: `fo:background-color` on `style:table-cell-properties` is the cell's shading.
        let content = format!(
            r##"<office:document-content {NS_T}><office:automatic-styles><style:style style:name="RedCell" style:family="table-cell"><style:table-cell-properties fo:background-color="#ff0000"/></style:style></office:automatic-styles><office:body><office:text><table:table><table:table-column table:number-columns-repeated="2"/><table:table-row><table:table-cell table:style-name="RedCell"><text:p>Red</text:p></table:table-cell><table:table-cell><text:p>Plain</text:p></table:table-cell></table:table-row></table:table></office:text></office:body></office:document-content>"##
        );
        let f = parse(&package(&content, None)).unwrap();
        let Some(FBlock::Table(t)) = f.blocks.iter().find(|b| matches!(b, FBlock::Table(_))) else { panic!("no table") };
        let row: Vec<_> = t.rows[0].iter().map(|c| (c.text(), c.shading)).collect();
        assert_eq!(row, vec![("Red".to_string(), Some(Rgb(255, 0, 0))), ("Plain".to_string(), None)]);
    }

    /// #1379: three master pages (A4 upright; A4 wide with page numbering restarting at 1; A4
    /// upright again with numbering continuing) and a two-column `text:section` in between.
    fn sections_package() -> Vec<u8> {
        let styles = format!(
            r#"<office:document-styles {NS_T}><office:automatic-styles>
            <style:page-layout style:name="pU"><style:page-layout-properties fo:page-width="21cm" fo:page-height="29.7cm" style:print-orientation="portrait" fo:margin-top="2cm" fo:margin-bottom="2cm" fo:margin-left="2.5cm" fo:margin-right="2.5cm"/></style:page-layout>
            <style:page-layout style:name="pW"><style:page-layout-properties fo:page-width="29.7cm" fo:page-height="21cm" style:print-orientation="landscape" fo:margin-top="1.5cm" fo:margin-bottom="1.5cm" fo:margin-left="1.5cm" fo:margin-right="1.5cm"/></style:page-layout>
            </office:automatic-styles><office:master-styles>
            <style:master-page style:name="Upright" style:page-layout-name="pU"/>
            <style:master-page style:name="Wide" style:page-layout-name="pW"/>
            <style:master-page style:name="Closing" style:page-layout-name="pU"/>
            </office:master-styles></office:document-styles>"#
        );
        let content = format!(
            r#"<office:document-content {NS_T}><office:automatic-styles>
            <style:style style:name="PStart" style:family="paragraph" style:master-page-name="Upright"/>
            <style:style style:name="PWide" style:family="paragraph" style:master-page-name="Wide"><style:paragraph-properties fo:break-before="page" style:page-number="1"/></style:style>
            <style:style style:name="PClose" style:family="paragraph" style:master-page-name="Closing"><style:paragraph-properties fo:break-before="page" style:page-number="auto"/></style:style>
            <style:style style:name="Two" style:family="section"><style:section-properties><style:columns fo:column-count="2" fo:column-gap="1cm"><style:column-sep style:width="0.02cm" style:style="solid"/></style:columns></style:section-properties></style:style>
            </office:automatic-styles><office:body><office:text>
            <text:p text:style-name="PStart">Opening words</text:p><text:p>More opening words</text:p>
            <text:h text:style-name="PWide" text:outline-level="1">Wide part</text:h>
            <table:table><table:table-column table:number-columns-repeated="2"/><table:table-row><table:table-cell><text:p>A</text:p></table:table-cell><table:table-cell><text:p>B</text:p></table:table-cell></table:table-row></table:table>
            <text:section text:name="Cols" text:style-name="Two"><text:p>Left column text</text:p><text:p>Right column text</text:p></text:section>
            <text:p text:style-name="PClose">Closing words</text:p><text:p>Last line</text:p>
            </office:text></office:body></office:document-content>"#
        );
        package(&content, Some(&styles))
    }

    #[test]
    fn master_pages_and_column_sections_become_sections() {
        use wordcraft_doc::section::SectionStart;
        let doc = import(&sections_package()).unwrap();
        let secs = doc.sections();
        let summary: Vec<_> =
            secs.iter().map(|(_, s)| (s.start, s.landscape, s.page_w.round(), s.page_h.round(), s.columns.count, s.page_num_start)).collect();
        assert_eq!(
            summary,
            [
                (SectionStart::NextPage, false, 595.0, 842.0, 1, None),
                (SectionStart::NextPage, true, 842.0, 595.0, 1, Some(1)),
                (SectionStart::Continuous, true, 842.0, 595.0, 2, None),
                (SectionStart::NextPage, false, 595.0, 842.0, 1, None),
            ]
        );
        // Margins come from each section's page layout; the columns from the section style.
        assert!((secs[0].1.margin_left - 70.87).abs() < 0.01 && (secs[1].1.margin_left - 42.52).abs() < 0.01);
        let cols = &secs[2].1.columns;
        assert!((cols.space - 28.35).abs() < 0.01 && cols.separator, "{cols:?}");
        // Each section ends on its own last paragraph; the wide one ends after its table.
        let text = |i: usize| match doc.body.get(i).map(|b| &**b) {
            Some(wordcraft_doc::Block::Para(p)) => p.plain_text().to_string(),
            _ => String::from("<not a paragraph>"),
        };
        assert_eq!(text(secs[0].0), "More opening words");
        assert!(matches!(doc.body.get(secs[1].0 - 1).map(|b| &**b), Some(wordcraft_doc::Block::Table(_))));
        assert_eq!(text(secs[2].0), "Right column text");
        assert_eq!(text(secs[3].0), "Last line");
    }

    /// (start, landscape, width, height, columns, restart, margins) of each section, and the
    /// text of the paragraph ending it.
    fn section_summary(doc: &Document) -> Vec<(wordcraft_doc::section::SectionStart, bool, f32, f32, u32, bool, Option<u32>, [f32; 4], String)> {
        doc.sections()
            .iter()
            .map(|(end, s)| {
                let text = match doc.body.get(*end).map(|b| &**b) {
                    Some(wordcraft_doc::Block::Para(p)) => p.plain_text().to_string(),
                    _ => String::new(),
                };
                (
                    s.start,
                    s.landscape,
                    s.page_w.round(),
                    s.page_h.round(),
                    s.columns.count,
                    s.columns.separator,
                    s.page_num_start,
                    [s.margin_top, s.margin_bottom, s.margin_left, s.margin_right].map(f32::round),
                    text,
                )
            })
            .collect()
    }

    #[test]
    fn export_writes_sections_that_import_back() {
        // Portrait; landscape on a new page restarting at 1; continuous two columns with a
        // separator; portrait again. Export, import: the same sections.
        let doc = import(&sections_package()).unwrap();
        let before = section_summary(&doc);
        assert_eq!(before.len(), 4, "{before:?}");
        let back = import(&export(&doc).unwrap()).unwrap();
        let after = section_summary(&back);
        assert_eq!(after, before);
        let (a, b) = (&doc.sections(), &back.sections());
        for (x, y) in a.iter().zip(b.iter()) {
            assert!((x.1.columns.space - y.1.columns.space).abs() < 0.1, "{:?} vs {:?}", x.1.columns, y.1.columns);
            assert!((x.1.margin_top - y.1.margin_top).abs() < 0.1 && (x.1.margin_right - y.1.margin_right).abs() < 0.1);
        }
    }

    #[test]
    fn export_starts_a_section_at_a_table_and_keeps_its_restart() {
        // A section that starts with a table names its master page on the table's style.
        let styles = format!(
            r#"<office:document-styles {NS_T}><office:automatic-styles><style:page-layout style:name="pU"><style:page-layout-properties fo:page-width="21cm" fo:page-height="29.7cm"/></style:page-layout><style:page-layout style:name="pW"><style:page-layout-properties fo:page-width="29.7cm" fo:page-height="21cm" style:print-orientation="landscape"/></style:page-layout></office:automatic-styles><office:master-styles><style:master-page style:name="Upright" style:page-layout-name="pU"/><style:master-page style:name="Wide" style:page-layout-name="pW"/></office:master-styles></office:document-styles>"#
        );
        let content = format!(
            r#"<office:document-content {NS_T}><office:automatic-styles><style:style style:name="WideTable" style:family="table" style:master-page-name="Wide"><style:table-properties style:page-number="5"/></style:style></office:automatic-styles><office:body><office:text><text:p>Intro</text:p><table:table table:style-name="WideTable"><table:table-column/><table:table-row><table:table-cell><text:p>Cell</text:p></table:table-cell></table:table-row></table:table><text:p>After</text:p></office:text></office:body></office:document-content>"#
        );
        let doc = import(&package(&content, Some(&styles))).unwrap();
        let before = section_summary(&doc);
        assert_eq!(before.len(), 2, "{before:?}");
        let back = import(&export(&doc).unwrap()).unwrap();
        assert_eq!(section_summary(&back), before);
        assert_eq!(back.sections()[1].1.page_num_start, Some(5));
    }

    /// Master pages `Standard` (portrait) and `Cols` (landscape, two columns with a line) for the
    /// round-trip tests below.
    fn cols_styles() -> String {
        format!(
            r#"<office:document-styles {NS_T}><office:automatic-styles><style:page-layout style:name="pU"><style:page-layout-properties fo:page-width="21cm" fo:page-height="29.7cm" fo:margin-top="2cm" fo:margin-bottom="2.2cm" fo:margin-left="2.5cm" fo:margin-right="2.6cm"/></style:page-layout><style:page-layout style:name="pC"><style:page-layout-properties fo:page-width="29.7cm" fo:page-height="21cm" style:print-orientation="landscape" fo:margin-top="1cm" fo:margin-bottom="1.1cm" fo:margin-left="1.2cm" fo:margin-right="1.3cm"><style:columns fo:column-count="2" fo:column-gap="1cm"><style:column-sep style:width="0.02cm" style:style="solid"/></style:columns></style:page-layout-properties></style:page-layout></office:automatic-styles><office:master-styles><style:master-page style:name="Standard" style:page-layout-name="pU"/><style:master-page style:name="Cols" style:page-layout-name="pC"/></office:master-styles></office:document-styles>"#
        )
    }

    /// Import `body` (with automatic `styles`) over [`cols_styles`], export, import: both summaries.
    fn round_trip(styles: &str, body: &str) -> (Vec<String>, Vec<String>) {
        let content = format!(
            r#"<office:document-content {NS_T}><office:automatic-styles>{styles}</office:automatic-styles><office:body><office:text>{body}</office:text></office:body></office:document-content>"#
        );
        let doc = import(&package(&content, Some(&cols_styles()))).unwrap();
        let back = import(&export(&doc).unwrap()).unwrap();
        let show = |d: &Document| section_summary(d).iter().map(|s| format!("{s:?}")).collect::<Vec<_>>();
        (show(&doc), show(&back))
    }

    #[test]
    fn export_keeps_a_columned_page_and_the_one_column_part_after_it() {
        let styles = r#"<style:style style:name="PC" style:family="paragraph" style:master-page-name="Cols"/><style:style style:name="One" style:family="section"><style:section-properties><style:columns fo:column-count="1" fo:column-gap="0cm"/></style:section-properties></style:style>"#;
        let body = r#"<text:p>Intro</text:p><text:p text:style-name="PC">Two columns</text:p><text:section text:name="S" text:style-name="One"><text:p>One column</text:p></text:section>"#;
        let (before, after) = round_trip(styles, body);
        assert_eq!(before.len(), 3, "{before:?}");
        assert!(before[1].contains(", 2, true,") && before[2].contains("Continuous") && before[2].contains(", 1, false,"), "{before:?}");
        assert_eq!(after, before);
    }

    #[test]
    fn plain_one_column_text_sections_do_not_make_sections() {
        let styles = r#"<style:style style:name="One" style:family="section"><style:section-properties><style:columns fo:column-count="1" fo:column-gap="0cm"/></style:section-properties></style:style>"#;
        let body = r#"<text:p>A</text:p><text:section text:name="S" text:style-name="One"><text:p>B</text:p></text:section><text:section text:name="T"><text:p>C</text:p></text:section>"#;
        let (before, after) = round_trip(styles, body);
        assert_eq!(before.len(), 1, "{before:?}");
        assert_eq!(after, before);
    }

    #[test]
    fn export_keeps_a_section_that_starts_on_a_list_item() {
        let styles = r#"<style:style style:name="PC" style:family="paragraph" style:master-page-name="Cols"/>"#;
        let body = r#"<text:p>Intro</text:p><text:list><text:list-item><text:p text:style-name="PC">First</text:p></text:list-item><text:list-item><text:p>Second</text:p></text:list-item></text:list><text:p>After</text:p>"#;
        let (before, after) = round_trip(styles, body);
        assert_eq!(before.len(), 2, "{before:?}");
        assert_eq!(after, before);
    }

    #[test]
    fn a_list_cut_at_a_section_boundary_goes_on_numbering() {
        let styles = r#"<style:style style:name="PC" style:family="paragraph" style:master-page-name="Cols"/>"#;
        let body = r#"<text:list><text:list-item><text:p>One</text:p></text:list-item><text:list-item><text:p text:style-name="PC">Two</text:p></text:list-item></text:list>"#;
        let content = format!(
            r#"<office:document-content {NS_T}><office:automatic-styles>{styles}</office:automatic-styles><office:body><office:text>{body}</office:text></office:body></office:document-content>"#
        );
        let doc = import(&package(&content, Some(&cols_styles()))).unwrap();
        let bytes = export(&doc).unwrap();
        let xml = String::from_utf8(read_entry(&mut archive(&bytes), "content.xml").unwrap()).unwrap();
        assert_eq!(xml.matches("text:continue-list=\"").count(), 1, "{xml}");
        // The continuation points at the first list's xml:id.
        assert!(xml.contains("xml:id=\"lst1\"") && xml.contains("text:continue-list=\"lst1\""), "{xml}");
        assert_eq!(section_summary(&import(&bytes).unwrap()), section_summary(&doc));
    }

    #[test]
    fn export_keeps_a_page_number_restart_on_the_first_section() {
        let styles = r#"<style:style style:name="PS" style:family="paragraph" style:master-page-name="Standard"><style:paragraph-properties style:page-number="7"/></style:style>"#;
        let body = r#"<text:p text:style-name="PS">First</text:p><text:p>Second</text:p>"#;
        let (before, after) = round_trip(styles, body);
        assert_eq!(before.len(), 1, "{before:?}");
        assert!(before[0].contains("Some(7)"), "{before:?}");
        assert_eq!(after, before);
    }

    #[test]
    fn export_of_a_one_section_document_stays_simple() {
        let doc = import(&sections_package()).unwrap();
        let one = import(&export(&doc).unwrap()).unwrap();
        let mut single = one.clone();
        for b in single.body.iter_mut() {
            if let wordcraft_doc::Block::Para(p) = std::sync::Arc::make_mut(b) {
                p.section = None;
            }
        }
        let bytes = export(&single).unwrap();
        let mut z = archive(&bytes);
        let styles = String::from_utf8(read_entry(&mut z, "styles.xml").unwrap()).unwrap();
        let content = String::from_utf8(read_entry(&mut z, "content.xml").unwrap()).unwrap();
        assert_eq!(styles.matches("<style:master-page ").count(), 1);
        assert!(styles.contains("style:name=\"Standard\" style:page-layout-name=\"pm1\""));
        assert!(!content.contains("text:section") && !content.contains("master-page-name"), "{content}");
    }

    #[test]
    fn one_master_page_stays_one_section() {
        let styles = format!(
            r#"<office:document-styles {NS_T}><office:automatic-styles><style:page-layout style:name="pU"><style:page-layout-properties fo:page-width="21cm" fo:page-height="29.7cm"/></style:page-layout></office:automatic-styles><office:master-styles><style:master-page style:name="Standard" style:page-layout-name="pU"/></office:master-styles></office:document-styles>"#
        );
        let content = format!(
            r#"<office:document-content {NS_T}><office:automatic-styles><style:style style:name="P1" style:family="paragraph" style:master-page-name="Standard"/></office:automatic-styles><office:body><office:text><text:p text:style-name="P1">One</text:p><text:p>Two</text:p></office:text></office:body></office:document-content>"#
        );
        let doc = import(&package(&content, Some(&styles))).unwrap();
        assert_eq!(doc.sections().len(), 1);
        assert_eq!(doc.last_section.page_w.round(), 595.0);
    }

    #[test]
    fn hostile_sections_are_capped_and_clamped() {
        // 20,000 master-page paragraphs give at most 10,000 sections; absurd column counts and
        // gaps are clamped; a column section at the very end leaves no empty section after it.
        let mut body = String::new();
        for _ in 0..20_000 {
            body.push_str(r#"<text:p text:style-name="PM">x</text:p>"#);
        }
        body.push_str(r#"<text:section text:style-name="Many"><text:p>cols</text:p></text:section>"#);
        let content = format!(
            r#"<office:document-content {NS_T}><office:automatic-styles><style:style style:name="PM" style:family="paragraph" style:master-page-name="Standard"/><style:style style:name="Many" style:family="section"><style:section-properties><style:columns fo:column-count="99999999999" fo:column-gap="1e30in"/></style:section-properties></style:style></office:automatic-styles><office:body><office:text>{body}</office:text></office:body></office:document-content>"#
        );
        let styles = format!(
            r#"<office:document-styles {NS_T}><office:automatic-styles><style:page-layout style:name="pU"><style:page-layout-properties fo:page-width="21cm" fo:page-height="29.7cm"/></style:page-layout></office:automatic-styles><office:master-styles><style:master-page style:name="Standard" style:page-layout-name="pU"/></office:master-styles></office:document-styles>"#
        );
        let doc = import(&package(&content, Some(&styles))).unwrap();
        assert_eq!(doc.sections().len(), 10_000);
        let content = format!(
            r#"<office:document-content {NS_T}><office:automatic-styles><style:style style:name="Many" style:family="section"><style:section-properties><style:columns fo:column-count="1000" fo:column-gap="1e30in"/></style:section-properties></style:style></office:automatic-styles><office:body><office:text><text:p>before</text:p><text:section text:style-name="Many"><text:p>cols</text:p></text:section></office:text></office:body></office:document-content>"#
        );
        let doc = import(&package(&content, None)).unwrap();
        let secs = doc.sections();
        assert_eq!(secs.len(), 2);
        assert_eq!(secs[1].1.columns.count, 45);
        assert!(secs[1].1.columns.space <= 1584.0);
    }

    #[test]
    fn master_page_on_a_table_style_starts_a_section() {
        // Review of #1379: a table style can name a master page too (ODF 1.3 §19.509), with its
        // page-number restart on `style:table-properties`. An empty name on a child style means
        // "no page style here", and a page-number restart without a master page starts nothing.
        use wordcraft_doc::section::SectionStart;
        let styles = format!(
            r#"<office:document-styles {NS_T}><office:styles><style:style style:name="WideParent" style:family="paragraph" style:master-page-name="Wide"/></office:styles><office:automatic-styles>
            <style:page-layout style:name="pU"><style:page-layout-properties fo:page-width="21cm" fo:page-height="29.7cm"><style:columns fo:column-count="1" fo:column-gap="0cm"/></style:page-layout-properties></style:page-layout>
            <style:page-layout style:name="pW"><style:page-layout-properties fo:page-width="29.7cm" fo:page-height="21cm" style:print-orientation="landscape"/></style:page-layout>
            </office:automatic-styles><office:master-styles>
            <style:master-page style:name="Upright" style:page-layout-name="pU"/><style:master-page style:name="Wide" style:page-layout-name="pW"/>
            </office:master-styles></office:document-styles>"#
        );
        let content = format!(
            r#"<office:document-content {NS_T}><office:automatic-styles>
            <style:style style:name="NoPage" style:family="paragraph" style:parent-style-name="WideParent" style:master-page-name=""/>
            <style:style style:name="Restart" style:family="paragraph"><style:paragraph-properties fo:break-before="page" style:page-number="3"/></style:style>
            <style:style style:name="WideTable" style:family="table" style:master-page-name="Wide"><style:table-properties style:page-number="1"/></style:style>
            </office:automatic-styles><office:body><office:text>
            <text:p>Intro</text:p><text:p text:style-name="NoPage">Not a new page style</text:p><text:p text:style-name="Restart">Page break only</text:p>
            <table:table table:style-name="WideTable"><table:table-column/><table:table-row><table:table-cell><text:p>Cell</text:p></table:table-cell></table:table-row></table:table>
            <text:p>After</text:p>
            </office:text></office:body></office:document-content>"#
        );
        let doc = import(&package(&content, Some(&styles))).unwrap();
        let secs = doc.sections();
        let summary: Vec<_> = secs.iter().map(|(i, s)| (*i, s.start, s.landscape, s.page_num_start)).collect();
        assert_eq!(summary, [(2, SectionStart::NextPage, false, None), (4, SectionStart::NextPage, true, Some(1))]);
        assert!(matches!(doc.body.get(3).map(|b| &**b), Some(wordcraft_doc::Block::Table(_))));
        // A one-column page layout keeps the default column gap.
        assert_eq!(secs[0].1.columns, wordcraft_doc::section::Columns::default());
    }

    #[test]
    fn keep_with_next_survives_import_and_export() {
        let content = format!(
            r#"<office:document-content {NS_T}><office:automatic-styles>
            <style:style style:name="Keep" style:family="paragraph"><style:paragraph-properties fo:keep-with-next="always"/></style:style>
            <style:style style:name="Loose" style:family="paragraph" style:parent-style-name="Keep"><style:paragraph-properties fo:keep-with-next="auto"/></style:style>
            </office:automatic-styles><office:body><office:text>
            <text:p text:style-name="Keep">Kept</text:p><text:p text:style-name="Loose">Loose</text:p><text:p>Plain</text:p>
            </office:text></office:body></office:document-content>"#
        );
        let doc = import(&package(&content, None)).unwrap();
        let flags = |d: &Document| d.body.iter().filter_map(|b| b.as_para()).map(|p| p.props.keep_next).collect::<Vec<_>>();
        assert_eq!(flags(&doc), [Some(true), None, None]);
        let again = import(&export(&doc).unwrap()).unwrap();
        assert_eq!(flags(&again), [Some(true), None, None]);
    }

    // --- Tracked changes (ODF 1.3 Part 3 §5.5) -------------------------------------------------

    const NS_TC: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:dc="http://purl.org/dc/elements/1.1/""#;

    /// An `.odt` whose body holds `regions` in `text:tracked-changes` and then `body`.
    fn tracked(regions: &str, body: &str) -> Vec<u8> {
        let content = format!(
            r#"<office:document-content {NS_TC}><office:body><office:text><text:tracked-changes text:track-changes="true">{regions}</text:tracked-changes>{body}</office:text></office:body></office:document-content>"#
        );
        package(&content, None)
    }

    fn region(id: &str, kind: &str, author: &str, date: &str, content: &str) -> String {
        format!(
            r#"<text:changed-region text:id="{id}"><text:{kind}><office:change-info><dc:creator>{author}</dc:creator><dc:date>{date}</dc:date><text:p>a remark on the change</text:p></office:change-info>{content}</text:{kind}></text:changed-region>"#
        )
    }

    /// Each body paragraph as (text, revision kind) runs, plus its mark's revision kind.
    type RevRuns = Vec<(Vec<(String, Option<wordcraft_doc::RevisionKind>)>, Option<wordcraft_doc::RevisionKind>)>;

    fn rev_runs(doc: &Document) -> RevRuns {
        let kind = |i: Option<u32>| i.and_then(|i| doc.revisions.get(i as usize)).map(|r| r.kind);
        doc.body
            .iter()
            .filter_map(|b| if let wordcraft_doc::Block::Para(p) = &**b { Some(p) } else { None })
            .map(|p| {
                let runs = p.run_ranges().map(|(r, cp)| (p.text[r].to_string(), kind(cp.del).or(kind(cp.ins)))).collect();
                (runs, kind(p.mark.del).or(kind(p.mark.ins)))
            })
            .collect()
    }

    fn insertion_and_deletion() -> Vec<u8> {
        let regions = region("ct1", "insertion", "Alice", "2024-03-01T10:00:00", "")
            + &region("ct2", "deletion", "Bob", "2024-03-02T11:30:00", "<text:p>old<text:s/></text:p>");
        tracked(
            &regions,
            r#"<text:p>Keep <text:change-start text:change-id="ct1"/>new <text:change-end text:change-id="ct1"/><text:change text:change-id="ct2"/>words.</text:p>"#,
        )
    }

    #[test]
    fn tracked_insertion_and_deletion_import_with_authors_and_dates() {
        use wordcraft_doc::RevisionKind::{Delete, Insert};
        let doc = import(&insertion_and_deletion()).unwrap();
        let s = |v: &str| v.to_string();
        assert_eq!(rev_runs(&doc), vec![(vec![(s("Keep "), None), (s("new "), Some(Insert)), (s("old "), Some(Delete)), (s("words."), None)], None)]);
        let revs: Vec<_> = doc.revisions.iter().map(|r| (r.kind, r.author.as_str(), r.date.as_str())).collect();
        assert_eq!(revs, vec![(Insert, "Alice", "2024-03-01T10:00:00"), (Delete, "Bob", "2024-03-02T11:30:00")]);
        assert!(doc.settings.track_changes, "text:track-changes=\"true\" turns tracking on");
    }

    #[test]
    fn tracked_deletion_across_paragraphs_keeps_the_deleted_paragraph_mark() {
        use wordcraft_doc::RevisionKind::Delete;
        // "First tail¶head rest." with "tail¶head " deleted: the body holds the merged paragraph.
        let regions = region("d1", "deletion", "Bob", "2024-03-02T11:30:00", "<text:p>tail</text:p><text:p>head<text:s/></text:p>");
        let doc = import(&tracked(&regions, r#"<text:p>First <text:change text:change-id="d1"/>rest.</text:p>"#)).unwrap();
        let s = |v: &str| v.to_string();
        assert_eq!(
            rev_runs(&doc),
            vec![(vec![(s("First "), None), (s("tail"), Some(Delete))], Some(Delete)), (vec![(s("head "), Some(Delete)), (s("rest."), None)], None),]
        );
    }

    #[test]
    fn tracked_changes_round_trip_through_export() {
        let regions = region("ct1", "insertion", "Alice", "2024-03-01T10:00:00", "")
            + &region("d1", "deletion", "Bob", "2024-03-02T11:30:00", "<text:p>tail</text:p><text:p></text:p><text:p>head<text:s/></text:p>");
        let body = r#"<text:p>First <text:change text:change-id="d1"/>rest <text:change-start text:change-id="ct1"/>added</text:p><text:p>whole new<text:change-end text:change-id="ct1"/></text:p><text:p>End.</text:p>"#;
        let doc = import(&tracked(&regions, body)).unwrap();
        let back = import(&export(&doc).unwrap()).unwrap();
        assert_eq!(rev_runs(&back), rev_runs(&doc));
        let revs = |d: &Document| d.revisions.iter().map(|r| (r.kind, r.author.clone(), r.date.clone())).collect::<Vec<_>>();
        assert_eq!(revs(&back), revs(&doc));
        assert_eq!(back.settings.track_changes, doc.settings.track_changes);
        // The inserted paragraph mark survives: "added¶" is part of the insertion.
        assert_eq!(rev_runs(&doc)[2].1, Some(wordcraft_doc::RevisionKind::Insert));
    }

    #[test]
    fn hostile_tracked_changes_are_bounded() {
        // Unknown and duplicate ids, a change-end without a start, nested regions, a deletion
        // inside a deletion, a change mark inside the deleted text and tracked changes inside a paragraph.
        let regions = region("d1", "deletion", "B", "x", r#"<text:p>gone<text:change text:change-id="d1"/></text:p>"#)
            + r#"<text:changed-region text:id="n"><text:changed-region text:id="m"><text:deletion><text:p>inner</text:p></text:deletion></text:changed-region></text:changed-region>"#
            + &region("dd", "deletion", "B", "x", "<text:deletion><text:p>deeper</text:p></text:deletion><text:p>ok</text:p>")
            + &region("d1", "insertion", "C", "y", "");
        let body = r#"<text:p>a<text:change-end text:change-id="zz"/><text:change text:change-id="d1"/><text:change text:change-id="d1"/><text:change-start text:change-id="nope"/>b<text:change text:change-id="m"/><text:change text:change-id="dd"/><text:tracked-changes><text:changed-region text:id="q"/></text:tracked-changes>c</text:p>"#;
        let doc = import(&tracked(&regions, body)).unwrap();
        let text: String = rev_runs(&doc).iter().flat_map(|(r, _)| r.iter().map(|(t, _)| t.clone())).collect();
        assert_eq!(text.matches("gone").count(), 1, "a deletion is placed once: {text}");
        assert!(!text.contains("deeper"), "{text}");
        assert!(text.starts_with('a') && text.ends_with('c'), "{text}");

        // A huge number of regions is capped.
        let many: String = (0..20_000).map(|i| format!(r#"<text:changed-region text:id="r{i}"><text:insertion/></text:changed-region>"#)).collect();
        let starts: String = (0..20_000).map(|i| format!(r#"<text:change-start text:change-id="r{i}"/>x"#)).collect();
        let doc = import(&tracked(&many, &format!("<text:p>{starts}</text:p>"))).unwrap();
        assert!(doc.revisions.len() <= 10_000, "{}", doc.revisions.len());
    }

    /// Every paragraph (body and table cells, in order) as (text, inserted, deleted) runs plus
    /// its mark's (inserted, deleted).
    type Marks = Vec<(Vec<(String, bool, bool)>, (bool, bool))>;

    fn marks(doc: &Document) -> Marks {
        fn walk(bl: &wordcraft_doc::Blocks, out: &mut Marks) {
            for b in bl {
                match &**b {
                    wordcraft_doc::Block::Para(p) => out.push((
                        p.run_ranges().map(|(r, cp)| (p.text[r].to_string(), cp.ins.is_some(), cp.del.is_some())).collect(),
                        (p.mark.ins.is_some(), p.mark.del.is_some()),
                    )),
                    wordcraft_doc::Block::Table(t) => {
                        for r in &t.rows {
                            for c in &r.cells {
                                walk(&c.blocks, out);
                            }
                        }
                    }
                }
            }
        }
        let mut out = Vec::new();
        walk(&doc.body, &mut out);
        out
    }

    #[test]
    fn inserted_then_deleted_text_keeps_both_marks() {
        // "new" was inserted by Alice, then Bob deleted "old new": the deletion's content holds
        // the insertion as a change range.
        let regions = region("i1", "insertion", "Alice", "2024-03-01T10:00:00", "")
            + &region(
                "d1",
                "deletion",
                "Bob",
                "2024-03-02T11:30:00",
                r#"<text:p>old <text:change-start text:change-id="i1"/>new<text:change-end text:change-id="i1"/></text:p>"#,
            );
        let doc = import(&tracked(&regions, r#"<text:p>Keep <text:change text:change-id="d1"/>end.</text:p>"#)).unwrap();
        let s = |v: &str| v.to_string();
        let want =
            vec![(vec![(s("Keep "), false, false), (s("old "), false, true), (s("new"), true, true), (s("end."), false, false)], (false, false))];
        assert_eq!(marks(&doc), want);
        let back = import(&export(&doc).unwrap()).unwrap();
        assert_eq!(marks(&back), want, "both marks survive a save");
        assert_eq!(back.revisions.len(), doc.revisions.len(), "one deletion stays one region and one revision: {:?}", back.revisions);
    }

    #[test]
    fn a_deleted_mark_inside_an_insertion_is_not_inserted() {
        // "A" inserted by Alice, then a paragraph break Bob deleted, then "C" inserted by Alice:
        // the insertion range runs across the deletion point, but the deleted mark wasn't inserted.
        let regions = region("i1", "insertion", "Alice", "2024-03-01T10:00:00", "")
            + &region("d1", "deletion", "Bob", "2024-03-02T11:30:00", "<text:p></text:p><text:p></text:p>");
        let body =
            r#"<text:p><text:change-start text:change-id="i1"/>A<text:change text:change-id="d1"/>C<text:change-end text:change-id="i1"/></text:p>"#;
        let doc = import(&tracked(&regions, body)).unwrap();
        let s = |v: &str| v.to_string();
        let want = vec![(vec![(s("A"), true, false)], (false, true)), (vec![(s("C"), true, false)], (false, false))];
        assert_eq!(marks(&doc), want);
        let back = import(&export(&doc).unwrap()).unwrap();
        assert_eq!(marks(&back), want, "after a save");
    }

    #[test]
    fn insertions_end_before_a_table_and_inside_a_cell() {
        let regions = region("i1", "insertion", "Alice", "2024-03-01T10:00:00", "") + &region("i2", "insertion", "Bob", "2024-03-02T10:00:00", "");
        let table = r#"<table:table><table:table-column/><table:table-row><table:table-cell><text:p>Cell <text:change-start text:change-id="i2"/>added</text:p><text:change-end text:change-id="i2"/></table:table-cell></table:table-row></table:table>"#;
        let body = format!(
            r#"<text:p>Start</text:p><text:p><text:change-start text:change-id="i1"/>New paragraph</text:p><text:change-end text:change-id="i1"/>{table}<text:p>End.</text:p>"#
        );
        let content = format!(
            r#"<office:document-content {NS_TC} xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0"><office:body><office:text><text:tracked-changes>{regions}</text:tracked-changes>{body}</office:text></office:body></office:document-content>"#
        );
        let doc = import(&package(&content, None)).unwrap();
        let s = |v: &str| v.to_string();
        let want = vec![
            (vec![(s("Start"), false, false)], (false, false)),
            (vec![(s("New paragraph"), true, false)], (true, false)),
            (vec![(s("Cell "), false, false), (s("added"), true, false)], (true, false)),
            (vec![(s("End."), false, false)], (false, false)),
        ];
        assert_eq!(marks(&doc), want);
        let back = import(&export(&doc).unwrap()).unwrap();
        assert_eq!(marks(&back), want);
        let authors = |d: &Document| d.revisions.iter().map(|r| r.author.clone()).collect::<Vec<_>>();
        assert_eq!(authors(&back), authors(&doc));
    }

    #[test]
    fn exported_changes_always_have_a_date_and_keep_paragraph_separators() {
        // A change without a date gets one on save (`dc:date` is required); a U+2029 in deleted
        // text is text, not a paragraph break.
        let regions = r#"<text:changed-region text:id="d1"><text:deletion><office:change-info><dc:creator>Bob</dc:creator></office:change-info><text:p>a&#x2029;b</text:p></text:deletion></text:changed-region>"#;
        let doc = import(&tracked(regions, r#"<text:p>x<text:change text:change-id="d1"/>y</text:p>"#)).unwrap();
        assert_eq!(doc.revisions.first().map(|r| r.date.as_str()), Some(""));
        let back = import(&export(&doc).unwrap()).unwrap();
        assert!(back.revisions.first().is_some_and(|r| r.date.len() >= 19 && r.date.starts_with("20")), "{:?}", back.revisions);
        assert_eq!(marks(&back), marks(&doc));
        assert_eq!(marks(&back).len(), 1);
    }

    #[test]
    fn spaces_after_a_tab_survive_a_round_trip() {
        for src in ["a\t b", "a\t  b", "a\t   éa", "é\t 😀a", "a\t\t b"] {
            let doc = Document::from_text(src);
            let back = import(&export(&doc).unwrap()).unwrap();
            assert_eq!(back.plain_text(wordcraft_doc::StoryRef::Body).trim_end(), src, "{src:?}");
        }
    }

    #[test]
    fn whitespace_in_attributes_is_trimmed() {
        let content = format!(
            r#"<office:document-content {NS_T}><office:body><office:text>
            <text:h text:outline-level=" 2 ">Heading</text:h>
            <text:p>A<text:s text:c=" 3 "/>B</text:p>
            <table:table>
                <table:table-column/>
                <table:table-row>
                    <table:table-cell table:number-columns-spanned=" 2 " table:number-rows-spanned=" 1 ">
                        <text:p>Cell</text:p>
                    </table:table-cell>
                </table:table-row>
            </table:table>
            </office:text></office:body></office:document-content>"#
        );
        let flow = parse(&package(&content, None)).unwrap();
        let h = match &flow.blocks[0] {
            FBlock::Para(p) => p.kind,
            _ => panic!("expected heading para"),
        };
        assert_eq!(h, Kind::Heading(2));

        let p_text = match &flow.blocks[1] {
            FBlock::Para(p) => p.text(),
            _ => panic!("expected paragraph"),
        };
        assert_eq!(p_text, "A   B");

        let colspan = match &flow.blocks[2] {
            FBlock::Table(t) => t.rows[0][0].colspan,
            _ => panic!("expected table"),
        };
        assert_eq!(colspan, 2);
    }

    #[test]
    fn explicit_spaces_at_paragraph_ends_are_kept() {
        // `text:s` spaces are content; only collapsible XML whitespace is trimmed at the ends.
        let content = format!(
            r#"<office:document-content {NS_T}><office:body><office:text><text:p><text:s text:c="4"/>lead</text:p><text:p>trail<text:s text:c="2"/></text:p><text:p>  plain  </text:p><text:p>  <text:s/>x <text:s/> </text:p></office:text></office:body></office:document-content>"#
        );
        let f = parse(&package(&content, None)).unwrap();
        let texts: Vec<String> = paras(&f).iter().map(|p| p.text()).collect();
        assert_eq!(texts, vec!["    lead", "trail  ", "plain", " x  "]);
        let d = Document::from_text("    indented code  ");
        let back = import(&export(&d).unwrap()).unwrap();
        assert_eq!(back.plain_text(wordcraft_doc::StoryRef::Body).trim_end_matches('\n'), "    indented code  ");
        for t in ["trail ", "trail  "] {
            let d = Document::from_text(t);
            let back = import(&export(&d).unwrap()).unwrap();
            assert_eq!(back.plain_text(wordcraft_doc::StoryRef::Body).trim_end_matches('\n'), t);
        }
    }
}
