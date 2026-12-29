//! Rich Text Format.
//!
//! Export: font and colour tables, a small stylesheet (headings with outline levels, Title,
//! Quote, Code), list tables (`\listtable` / `\listoverridetable` with `\listtext` labels for
//! older readers), document info, page setup, paragraph formatting (`\pard`, alignment, page
//! break before), character formatting (`\b \i \ul \strike \super \sub \f \fs \cf \chcbpat`),
//! hyperlinks as `HYPERLINK` fields, bookmarks, pictures (`\pngblip` / `\jpegblip`) and tables
//! (`\trowd … \cellx … \cell … \row`, header rows, vertical merges, shading).
//!
//! Import: a tolerant reader for groups and destinations (unknown `\*` destinations
//! and objects are skipped), `\par \line \tab \page`, `\uN` with `\ucN`
//! fallback skipping, `\'hh` and 8-bit text in the document's code page (`\ansicpg`, `\mac`, `\pc`, `\pca`) or
//! the current font's (`\fcharset`, `\cpg`: Cyrillic, Central European, Greek, Mac OS Roman…;
//! Windows-1252 when none is named), the formatting words above, stylesheet-based
//! headings and `\outlinelevel`, lists through `\ls`/`\ilvl`, fields, bookmarks, pictures and
//! tables. Group nesting and picture sizes are capped.
//!
//! Headers and footers, footnotes, endnotes, comments and page numbers go both ways. A comment's
//! replies are read and written as comments of their own.

use std::collections::{BTreeMap, HashMap};

use wordcraft_doc::{Align, Document, Rgb, TEXT_BOX_INSET, TextBody};

use wordcraft_doc::numbering::{AbstractNum, Counters, Level, LevelSuffix, Num, Numbering};
use wordcraft_doc::para::{Anchor, Float, FloatAlign, ShapeKind, Wrap, WrapText};
use wordcraft_doc::props::{LineSpacing, TabAlign, TabLeader, TabStop, TableFloat, TextVert, VAlign};
use wordcraft_doc::section::NumFormat;

use crate::model::{
    self, Auto, Cell, Drawing, Drawn, FBlock, FTable, Flow, Fmt, Inline, Kind, ListInfo, Look, Looks, Meta, Metrics, Para, RevMark, Shape, Spacing,
    make_img,
};

/// Deepest group nesting we track; deeper groups share the innermost state.
const MAX_GROUPS: usize = 512;
/// Largest picture we decode (bytes).
const MAX_PICT: usize = 64 << 20;
/// Most comments we read.
const MAX_COMMENTS: usize = 50_000;
/// Most sections we read (`\sect`); later breaks end paragraphs only.
const MAX_SECTIONS: usize = 10_000;

// ---------------------------------------------------------------------------------------------
// Export

/// RTF-escape text (non-ASCII as `\uN?`).
pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '{' => o.push_str("\\{"),
            '}' => o.push_str("\\}"),
            '\t' => o.push_str("\\tab "),
            '\n' => o.push_str("\\line "),
            '\u{000C}' => o.push_str("\\page "),
            '\u{00A0}' => o.push_str("\\~"),
            '\u{00AD}' => o.push_str("\\-"),
            '\u{2011}' => o.push_str("\\_"),
            c if c.is_ascii_control() => {}
            c if c.is_ascii() => o.push(c),
            c => {
                let mut buf = [0u16; 2];
                for u in c.encode_utf16(&mut buf) {
                    o.push_str(&format!("\\u{}?", *u as i16));
                }
            }
        }
    }
    o
}

#[derive(Default)]
struct Tables {
    fonts: Vec<String>,
    colors: Vec<Rgb>,
}

impl Tables {
    fn font(&mut self, name: &str) -> usize {
        match self.fonts.iter().position(|f| f.eq_ignore_ascii_case(name)) {
            Some(i) => i,
            None => {
                self.fonts.push(name.to_string());
                self.fonts.len() - 1
            }
        }
    }
    /// Colour table index (1-based; 0 is "auto").
    fn color(&mut self, c: Rgb) -> usize {
        match self.colors.iter().position(|x| *x == c) {
            Some(i) => i + 1,
            None => {
                self.colors.push(c);
                self.colors.len()
            }
        }
    }
}

#[derive(Default)]
struct Writer {
    t: Tables,
    numbering: Numbering,
    counters: Counters,
    /// The lists used, in the order of their `\ls` numbers, from 1.
    nums: Vec<u32>,
    /// How the document's styles look.
    looks: Looks,
    /// Authors of tracked changes (`\revtbl` entries after "Unknown"), when the text has any.
    authors: Option<Vec<String>>,
    /// The character formatting the current paragraph's style gives its runs (heading bold and
    /// size, code font…): what a run's formatting without a direct value resolves to.
    base: Fmt,
    /// What starts each of the body's sections, in order (the last is the document's); empty when it has just one.
    sections: Vec<String>,
    /// The headers and footers written, by part id, and the length of all that sections have.
    stories: HashMap<u32, String>,
    story_len: usize,
    comments: std::collections::BTreeMap<u32, model::Comment>,
    /// The mark of the note being written, empty when it is numbered.
    note_mark: String,
    /// The section being written.
    sect_i: usize,
    /// Shapes written.
    shapes: usize,
    /// The tables being written, one in a cell of the other.
    tables: usize,
    /// The width of the cell being written and of the text in it, in twips.
    room: Option<(f32, f32)>,
}

/// `\sectd` and a section's formatting, in the words the reader reads back.
fn sect_words(s: &wordcraft_doc::SectionProps) -> String {
    use wordcraft_doc::section::{NumFormat, SectionStart};
    let tw = |v: f32| if v.is_finite() { ((v * 20.0).round() as i64).max(0) } else { 0 };
    let mut o = String::from("\\sectd");
    o.push_str(match s.start {
        SectionStart::Continuous => "\\sbknone",
        SectionStart::NextColumn => "\\sbkcol",
        SectionStart::NextPage => "\\sbkpage",
        SectionStart::EvenPage => "\\sbkeven",
        SectionStart::OddPage => "\\sbkodd",
    });
    o.push_str(&format!("\\pgwsxn{}\\pghsxn{}", tw(s.page_w), tw(s.page_h)));
    if s.landscape {
        o.push_str("\\lndscpsxn");
    }
    o.push_str(&format!(
        "\\marglsxn{}\\margrsxn{}\\margtsxn{}\\margbsxn{}\\headery{}\\footery{}",
        tw(s.margin_left),
        tw(s.margin_right),
        tw(s.margin_top),
        tw(s.margin_bottom),
        tw(s.header),
        tw(s.footer)
    ));
    if s.columns.count > 1 {
        o.push_str(&format!("\\cols{}\\colsx{}", s.columns.count, tw(s.columns.space)));
        if s.columns.separator {
            o.push_str("\\linebetcol");
        }
    }
    if let Some(n) = s.page_num_start {
        o.push_str(&format!("\\pgnrestart\\pgnstarts{n}"));
    }
    match s.page_num_format {
        NumFormat::UpperRoman => o.push_str("\\pgnucrm"),
        NumFormat::LowerRoman => o.push_str("\\pgnlcrm"),
        NumFormat::UpperLetter => o.push_str("\\pgnucltr"),
        NumFormat::LowerLetter => o.push_str("\\pgnlcltr"),
        _ => {}
    }
    if s.title_page {
        o.push_str("\\titlepg");
    }
    o.push('\n');
    o
}

/// Points as twips.
fn tw(v: f32) -> i64 {
    if v.is_finite() { (v * 20.0).round() as i64 } else { 0 }
}

/// Spacing, line height and indents, in the words the reader reads back; what is zero, single or
/// left out isn't written (`\pard` resets it).
fn spacing_words(s: &Spacing) -> String {
    let mut o = String::new();
    if s.contextual == Some(true) {
        o.push_str("\\contextualspace");
    }
    if s.widow == Some(true) {
        o.push_str("\\widctlpar");
    }
    if s.keep_lines == Some(true) {
        o.push_str("\\keep");
    }
    for (v, words) in [(s.before, ["sb", ""]), (s.after, ["sa", ""]), (s.first, ["fi", ""]), (s.left, ["li", "lin"]), (s.right, ["ri", "rin"])] {
        let v = v.map_or(0, tw);
        for w in words.into_iter().filter(|w| v != 0 && !w.is_empty()) {
            o.push_str(&format!("\\{w}{v}"));
        }
    }
    match s.line {
        Some(LineSpacing::Multiple(m)) if (m - 1.0).abs() > 0.001 => o.push_str(&format!("\\sl{}\\slmult1", tw(m * 12.0))),
        Some(LineSpacing::AtLeast(v)) if v > 0.0 => o.push_str(&format!("\\sl{}\\slmult0", tw(v))),
        Some(LineSpacing::Exactly(v)) => o.push_str(&format!("\\sl-{}\\slmult0", tw(v).max(1))),
        _ => {}
    }
    o
}

/// Tab stops (`\tqc\tldot\tx4680`…).
fn tab_words(tabs: &[TabStop]) -> String {
    let mut o = String::new();
    for t in tabs {
        let pos = tw(t.pos);
        if t.align == TabAlign::Bar {
            o.push_str(&format!("\\tb{pos}"));
            continue;
        }
        o.push_str(match t.align {
            TabAlign::Center => "\\tqc",
            TabAlign::Right => "\\tqr",
            TabAlign::Decimal => "\\tqdec",
            _ => "",
        });
        o.push_str(match t.leader {
            TabLeader::None => "",
            TabLeader::Dot => "\\tldot",
            TabLeader::Hyphen => "\\tlhyph",
            TabLeader::Underscore => "\\tlul",
            TabLeader::MiddleDot => "\\tlmdot",
        });
        o.push_str(&format!("\\tx{pos}"));
    }
    o
}

/// The look of a paragraph kind nothing says more about.
fn plain_look(kind: Kind) -> Look {
    let mut l = Look { fmt: style_fmt(kind), ..Default::default() };
    match kind {
        Kind::Heading(_) => {
            (l.spacing.before, l.spacing.after) = (Some(12.0), Some(4.0));
            l.keep_next = true;
        }
        Kind::Title => l.spacing.after = Some(4.0),
        Kind::Quote => (l.spacing.left, l.spacing.right) = (Some(36.0), Some(36.0)),
        _ => {}
    }
    l
}

const HEAD_SIZES: [f32; 6] = [20.0, 16.0, 14.0, 12.0, 12.0, 11.0];

fn style_num(k: Kind) -> Option<u32> {
    match k {
        Kind::Heading(n) => Some(u32::from(n.clamp(1, 6))),
        Kind::Title => Some(7),
        Kind::Quote => Some(8),
        Kind::Code => Some(9),
        _ => None,
    }
}

fn rtf_border_style(s: wordcraft_doc::props::BorderStyle) -> &'static str {
    use wordcraft_doc::props::BorderStyle;
    match s {
        BorderStyle::None => "\\brdrnone",
        BorderStyle::Single => "\\brdrs",
        BorderStyle::Double => "\\brdrdb",
        BorderStyle::Dotted => "\\brdrdot",
        BorderStyle::Dashed => "\\brdrdash",
        BorderStyle::Thick => "\\brdrth",
        BorderStyle::Triple => "\\brdrtriple",
        BorderStyle::DotDash => "\\brdrdashd",
        BorderStyle::Wave => "\\brdrwavy",
    }
}

fn align_word(a: Option<Align>) -> &'static str {
    match a {
        Some(Align::Center) => "\\qc",
        Some(Align::Right) => "\\qr",
        Some(Align::Justify | Align::Distribute) => "\\qj",
        _ => "\\ql",
    }
}

/// The character spacing, width, position and kerning words for what `m` sets.
fn metric_words(m: Metrics) -> String {
    let mut o = String::new();
    let mut put = |word: &str, v: Option<f32>, unit: f32| {
        if let Some(v) = v {
            o.push_str(&format!("\\{word}{}", (v * unit).round() as i32));
        }
    };
    put("expndtw", m.spacing, 20.0);
    put("charscalex", m.scale, 1.0);
    match m.position {
        Some(v) if v < 0.0 => put("dn", Some(-v), 2.0),
        v => put("up", v, 2.0),
    }
    put("kerning", m.kern, 2.0);
    o
}

/// Take a character spacing, width, position or kerning word into `m`; false = another word.
fn read_metric(m: &mut Metrics, w: &str, param: Option<i32>) -> bool {
    let v = |default: i32, unit: f32| Some((param.unwrap_or(default) as f32 / unit).clamp(-1584.0, 1584.0));
    match w {
        "expndtw" => m.spacing = v(0, 20.0),
        // The older word, in quarter points, which Word writes before the exact one.
        "expnd" => m.spacing = v(0, 4.0),
        "charscalex" => m.scale = v(100, 1.0).map(|s| s.clamp(1.0, 600.0)),
        "up" => m.position = v(6, 2.0),
        "dn" => m.position = v(6, 2.0).map(|p| -p),
        "kerning" => m.kern = v(0, 2.0).map(|k| k.max(0.0)),
        _ => return false,
    }
    true
}

impl Writer {
    fn look(&self, kind: Kind) -> Look {
        if self.looks.0.is_empty() { plain_look(kind) } else { self.looks.of(kind) }
    }

    /// The paragraph formatting words of a style look: spacing, then text formatting. Font 0,
    /// the default font, isn't named.
    fn look_words(&mut self, look: &Look) -> String {
        let font = look.fmt.font.clone().filter(|f| self.t.font(f) != 0);
        // `\plain` has none of the metrics; a style based on Normal may switch Normal's off.
        let m = look.fmt.metrics;
        let metrics = m.over(Metrics::OFF).or(m.over(self.look(Kind::Normal).fmt.metrics));
        spacing_words(&look.spacing) + &self.char_ctl(&Fmt { font, link: None, metrics, ..look.fmt.clone() })
    }

    /// The `\stylesheet`.
    fn stylesheet(&mut self) -> String {
        let normal = self.look(Kind::Normal);
        let mut out = format!("{{\\stylesheet{{\\s0{}\\snext0 Normal;}}", self.look_words(&normal));
        for (kind, _) in model::STYLED {
            let (Some(n), look) = (style_num(kind), self.look(kind)) else { continue };
            let (next, name) = match kind {
                Kind::Heading(h) => (0, format!("heading {h}")),
                Kind::Code => (n, "Code".to_string()),
                Kind::Quote => (0, "Quote".to_string()),
                _ => (0, "Title".to_string()),
            };
            let outline = if let Kind::Heading(h) = kind { format!("\\outlinelevel{}", h - 1) } else { String::new() };
            let keep = if look.keep_next { "\\keepn" } else { "" };
            let align = align_word(look.align);
            out.push_str(&format!("{{\\s{n}\\sbasedon0\\snext{next}{outline}{align}{keep}{} {name};}}", self.look_words(&look)));
        }
        out + "}\n"
    }

    fn write_border(&mut self, prefix: &str, side: char, b: wordcraft_doc::props::Border, out: &mut String) {
        out.push_str(&format!("\\{prefix}{side}"));
        out.push_str(rtf_border_style(b.style));
        let w = ((b.width * 20.0).round() as i64).clamp(1, 150);
        out.push_str(&format!("\\brdrw{w}"));
        if prefix == "brdr" {
            let sp = (b.space * 20.0).round() as i64;
            if sp > 0 {
                out.push_str(&format!("\\brsp{sp}"));
            }
        }
        if let Some(c) = b.color {
            let i = self.t.color(c);
            out.push_str(&format!("\\brdrcf{i}"));
        }
    }

    fn cell_borders(&mut self, borders: Option<&wordcraft_doc::props::Borders>, borderless: bool, out: &mut String) {
        if let Some(b) = borders {
            for (side, opt) in [('t', &b.top), ('l', &b.left), ('b', &b.bottom), ('r', &b.right)] {
                if let Some(border) = opt.filter(|x| x.is_visible()) {
                    self.write_border("clbrdr", side, border, out);
                }
            }
        } else if !borderless {
            out.push_str("\\clbrdrt\\brdrs\\brdrw10\\clbrdrl\\brdrs\\brdrw10\\clbrdrb\\brdrs\\brdrw10\\clbrdrr\\brdrs\\brdrw10");
        }
    }

    /// `\revtbl` index of a tracked change's author (0 = "Unknown").
    fn author(&mut self, a: &str) -> usize {
        let authors = self.authors.get_or_insert_with(Vec::new);
        let a = a.trim();
        if a.is_empty() {
            return 0;
        }
        match authors.iter().position(|x| x == a) {
            Some(i) => i + 1,
            None => {
                authors.push(a.to_string());
                authors.len()
            }
        }
    }

    /// Control words of a tracked insertion and deletion (`\revised`, `\deleted`).
    fn rev_ctl(&mut self, ins: Option<&RevMark>, del: Option<&RevMark>) -> String {
        let mut ctl = String::new();
        if let Some(m) = ins {
            ctl.push_str(&self.rev_words("\\revised\\revauth", "\\revdttm", m));
        }
        if let Some(m) = del {
            ctl.push_str(&self.rev_words("\\deleted\\revauthdel", "\\revdttmdel", m));
        }
        ctl
    }

    /// `auth` with the `\revtbl` index of `m`'s author, then `date` with its DTTM when it has one.
    fn rev_words(&mut self, auth: &str, date: &str, m: &RevMark) -> String {
        let mut s = format!("{auth}{}", self.author(&m.author));
        if let Some(d) = iso_to_dttm(&m.date) {
            s.push_str(&format!("{date}{}", d as i32));
        }
        s
    }

    fn run(&mut self, t: &str, f: &Fmt, out: &mut String) {
        let mut ctl = String::new();
        if let Some(c) = &f.fmt_change {
            // RTF 1.9.1, as Word writes it: the properties the change altered, as they were,
            // then who changed it and when, all in the group. The group goes first so a control
            // word, not the group, ends the run's properties.
            let old = self.char_diff(&c.old, f);
            let words = self.rev_words("\\crauth", "\\crdate", &c.mark);
            ctl.push_str(&format!("{{\\*\\oldcprops {old}{words}}}"));
        }
        ctl.push_str(&self.rev_ctl(f.ins.as_ref(), f.del.as_ref()));
        ctl.push_str(&self.char_ctl(f));
        let body = if ctl.is_empty() { esc(t) } else { format!("{{{ctl} {}}}", esc(t)) };
        // A script, `file:`, UNC or other non-web target is written as plain text, as the HTML and
        // Markdown exporters do: Word follows a HYPERLINK field's target on click, and a UNC one
        // leaks the reader's NTLM credentials.
        match f.link.as_deref().filter(|l| wordcraft_doc::link::is_safe_href(l)) {
            Some(l) => {
                out.push_str(&format!("{{\\field{{\\*\\fldinst{{HYPERLINK \"{}\"}}}}{{\\fldrslt{{{}}}}}}}", esc(&l.replace('"', "%22")), body));
            }
            None => out.push_str(&body),
        }
    }

    /// The character formatting control words that turn `cur` back into `old`: only the
    /// properties that differ, with explicit "off" values (`\b0`, `\ulnone`, `\cf0`…).
    fn char_diff(&mut self, old: &Fmt, cur: &Fmt) -> String {
        // A link's underline and colour are the link's, before the change and after; what a run
        // doesn't set directly is its paragraph style's, as Word writes resolved values.
        let old = &styled(&self.base, &Fmt { link: cur.link.clone(), ..old.clone() });
        let cur = &styled(&self.base, cur);
        let mut ctl = String::new();
        let underline = |f: &Fmt| f.underline || f.link.is_some();
        let flags = [
            (old.bold, cur.bold, "\\b", "\\b0"),
            (old.italic, cur.italic, "\\i", "\\i0"),
            (underline(old), underline(cur), "\\ul", "\\ulnone"),
            (old.strike, cur.strike, "\\strike", "\\strike0"),
        ];
        for (o, c, on, off) in flags {
            if o != c {
                ctl.push_str(if o { on } else { off });
            }
        }
        if (old.sup, old.sub) != (cur.sup, cur.sub) {
            ctl.push_str(if old.sup {
                "\\super"
            } else if old.sub {
                "\\sub"
            } else {
                "\\nosupersub"
            });
        }
        let font = |f: &Fmt| if f.code { Some(model::MONO_FONT.to_string()) } else { f.font.clone() };
        let old_font = font(old);
        if old_font != font(cur) {
            // No font is the document's default font, font 0 (Normal's).
            let i = old_font.map_or(0, |n| self.t.font(&n));
            ctl.push_str(&format!("\\f{i}"));
        }
        let half_points = |s: Option<f32>| s.map(|s| (s * 2.0).round().clamp(2.0, 3276.0) as i32);
        let old_size = half_points(old.size);
        if old_size != half_points(cur.size) {
            // No size is Normal's, RTF's default 12 pt.
            ctl.push_str(&format!("\\fs{}", old_size.unwrap_or(24)));
        }
        let color = |f: &Fmt| f.color.or(if f.link.is_some() { Some(Rgb(0x05, 0x63, 0xC1)) } else { None });
        let old_color = color(old);
        if old_color != color(cur) {
            let i = old_color.map_or(0, |c| self.t.color(c));
            ctl.push_str(&format!("\\cf{i}"));
        }
        if old.background != cur.background {
            let i = old.background.map_or(0, |c| self.t.color(c));
            ctl.push_str(&format!("\\chcbpat{i}"));
        }
        ctl + &metric_words(old.metrics.or(Metrics::OFF).over(cur.metrics.or(Metrics::OFF)))
    }

    /// Character formatting control words of `f` (no revision marks).
    fn char_ctl(&mut self, f: &Fmt) -> String {
        let mut ctl = String::new();
        if f.bold {
            ctl.push_str("\\b");
        }
        if f.italic {
            ctl.push_str("\\i");
        }
        if f.underline || f.link.is_some() {
            ctl.push_str("\\ul");
        }
        if f.strike {
            ctl.push_str("\\strike");
        }
        if f.sup {
            ctl.push_str("\\super");
        } else if f.sub {
            ctl.push_str("\\sub");
        }
        if f.code {
            let i = self.t.font(model::MONO_FONT);
            ctl.push_str(&format!("\\f{i}"));
        } else if let Some(fam) = &f.font {
            let i = self.t.font(fam);
            ctl.push_str(&format!("\\f{i}"));
        }
        if let Some(s) = f.size {
            ctl.push_str(&format!("\\fs{}", (s * 2.0).round().clamp(2.0, 3276.0) as i32));
        }
        let color = f.color.or(if f.link.is_some() { Some(Rgb(0x05, 0x63, 0xC1)) } else { None });
        if let Some(c) = color {
            let i = self.t.color(c);
            ctl.push_str(&format!("\\cf{i}"));
        }
        if let Some(c) = f.background {
            let i = self.t.color(c);
            ctl.push_str(&format!("\\chcbpat{i}"));
        }
        ctl + &metric_words(f.metrics)
    }

    fn picture(&mut self, img: &model::Img, out: &mut String) {
        let (data, blip) = match img.ext.as_str() {
            "emf" => (img.data.to_vec(), "\\emfblip"),
            // A metafile goes in without the 22 bytes that place it.
            "wmf" => (img.data.strip_prefix(&[0xd7, 0xcd, 0xc6, 0x9a]).and_then(|d| d.get(18..)).unwrap_or(&img.data).to_vec(), "\\wmetafile8"),
            "png" => (img.data.to_vec(), "\\pngblip"),
            "jpeg" | "jpg" => (img.data.to_vec(), "\\jpegblip"),
            _ => {
                // Re-encode other formats as PNG, bounding the decode so a tiny file declaring
                // huge dimensions can't exhaust memory on export.
                let Some(dec) = model::decode_bounded(&img.data) else { return };
                let mut buf = Vec::new();
                if dec.write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png).is_err() {
                    return;
                }
                (buf, "\\pngblip")
            }
        };
        // The size is the whole picture's, and what is cut off comes off it.
        let (w, h) = img.whole();
        // Pixels; of a metafile, hundredths of a millimetre.
        let (pw, ph) = match img.ext.as_str() {
            "emf" | "wmf" => ((w * 2540.0 / 72.0).round() as u32, (h * 2540.0 / 72.0).round() as u32),
            _ => model::image_px(&data).unwrap_or((1, 1)),
        };
        let twips = |v: f32| (v * 20.0).round() as i64;
        out.push_str(&format!("{{\\pict{blip}\\picw{pw}\\pich{ph}\\picwgoal{}\\pichgoal{}", twips(w), twips(h)));
        if img.crop != [0.0; 4] {
            let [l, t, r, b] = img.crop;
            out.push_str(&format!("\\piccropl{}\\piccropt{}\\piccropr{}\\piccropb{}", twips(l * w), twips(t * h), twips(r * w), twips(b * h)));
        }
        out.push('\n');
        for chunk in data.chunks(64) {
            for b in chunk {
                out.push_str(&format!("{b:02x}"));
            }
            out.push('\n');
        }
        out.push('}');
    }

    fn inlines(&mut self, inl: &[Inline], out: &mut String) {
        let inl = model::equations_as_text(inl);
        for i in inl.iter() {
            match i {
                Inline::Text(t, f) => self.run(t, f, out),
                Inline::Image(img) => self.picture(img, out),
                Inline::Anchor(a) => {
                    let a = esc(a);
                    out.push_str(&format!("{{\\*\\bkmkstart {a}}}{{\\*\\bkmkend {a}}}"));
                }
                Inline::Drawing(d) => self.drawing(d, None, out),
                Inline::Figure(_) | Inline::Equation { .. } => {}
                Inline::Auto(a, f) => {
                    let inner = match a {
                        Auto::Page => "{\\field{\\*\\fldinst  PAGE }{\\fldrslt 1}}".to_string(),
                        Auto::Pages => "{\\field{\\*\\fldinst  NUMPAGES }{\\fldrslt 1}}".to_string(),
                        Auto::Note if self.note_mark.is_empty() => "\\chftn".to_string(),
                        Auto::Note => esc(&self.note_mark),
                    };
                    self.wrapped(f, &inner, out);
                }
                Inline::Note(n, f) => {
                    let mark = if n.mark.is_empty() { "\\chftn".to_string() } else { esc(&n.mark) };
                    let base = std::mem::take(&mut self.base);
                    let note_mark = std::mem::replace(&mut self.note_mark, n.mark.clone());
                    let mut text = String::new();
                    self.blocks(&n.blocks, false, "", &mut text, 1);
                    (self.base, self.note_mark) = (base, note_mark);
                    let end = if n.endnote { "\\ftnalt" } else { "" };
                    self.wrapped(f, &format!("{mark}{{\\footnote{end} {}}}", text.trim_end()), out);
                }
                Inline::CommentStart(id) if self.comments.contains_key(id) => out.push_str(&format!("{{\\*\\atrfstart {id}}}")),
                Inline::CommentEnd(id) => {
                    let Some(c) = self.comments.get(id).cloned() else { continue };
                    let base = std::mem::take(&mut self.base);
                    let mut text = String::new();
                    self.blocks(&c.blocks, false, "", &mut text, 1);
                    self.base = base;
                    let date = iso_to_dttm(&c.date).map_or(String::new(), |d| format!("{{\\*\\atndate {}}}", d as i32));
                    out.push_str(&format!(
                        "{{\\*\\atrfend {id}}}{{\\*\\atnid {}}}{{\\*\\atnauthor {}}}\\chatn{{\\*\\annotation{{\\*\\atnref {id}}}{date}{}}}",
                        esc(&c.initials),
                        esc(&c.author),
                        text.trim_end()
                    ));
                }
                Inline::CommentStart(_) => {}
            }
        }
    }

    /// `inner` with the formatting and tracked change of `f`.
    fn wrapped(&mut self, f: &Fmt, inner: &str, out: &mut String) {
        let ctl = self.rev_ctl(f.ins.as_ref(), f.del.as_ref()) + &self.char_ctl(f);
        let sp = if inner.starts_with(['\\', '{']) { "" } else { " " };
        out.push_str(&format!("{{{ctl}{sp}{inner}}}"));
    }

    /// The header and footer groups of a section (what it leaves out is as in the one before).
    fn headers(&mut self, doc: &Document, s: &wordcraft_doc::SectionProps) -> String {
        let mut o = String::new();
        let looks = self.looks.clone();
        let odd = if doc.settings.even_odd_headers { "r" } else { "" };
        for (name, set) in [("header", s.headers), ("footer", s.footers)] {
            for (suffix, id) in [(odd, set.default), ("f", set.first), ("l", set.even.filter(|_| !odd.is_empty()))] {
                let Some(id) = id else { continue };
                // Sections can share a header.
                if !self.stories.contains_key(&id) {
                    let blocks = model::part_flow(doc, &looks, id);
                    let mut text = String::new();
                    self.blocks(&blocks, false, "\\par", &mut text, 1);
                    self.stories.insert(id, text);
                }
                let text = self.stories.get(&id).map_or("", String::as_str);
                self.story_len += text.len();
                if self.story_len > model::MAX_STORY_TEXT {
                    break;
                }
                o.push_str(&format!("{{\\{name}{suffix} {}}}\n", text.trim_end()));
            }
        }
        o
    }

    /// The `\ls` number of list `num`.
    fn ls(&mut self, num: u32) -> usize {
        self.nums.iter().position(|n| *n == num).unwrap_or_else(|| {
            self.nums.push(num);
            self.nums.len() - 1
        }) + 1
    }

    fn para(&mut self, p: &Para, intbl: bool, end: &str, out: &mut String) {
        let ctl = self.para_ctl(p, intbl);
        out.push_str(&ctl);
        if let Some(c) = &p.fmt_change {
            // RTF 1.9.1: the paragraph formatting before the change, then who changed it and when.
            let old = self.para_ctl(&c.old, intbl);
            let list = c.old.list.map_or(String::new(), |li| format!("\\ls{}\\ilvl{}", self.ls(li.num), li.level.min(8)));
            out.push_str(&format!("{{\\*\\oldpprops {old}{list}}}"));
            let words = self.rev_words("\\prauth", "\\prdate", &c.mark);
            out.push_str(&words);
        }
        if p.kind != Kind::Rule
            && let Some(b) = &p.borders
        {
            for (side, opt) in [('t', &b.top), ('l', &b.left), ('b', &b.bottom), ('r', &b.right)] {
                if let Some(border) = opt.filter(|x| x.is_visible()) {
                    self.write_border("brdr", side, border, out);
                }
            }
        }
        if let Some(li) = p.list {
            let (label, chr) = self.counters.next_label(&self.numbering, li.num, li.level).map(|(t, l)| (t, l.chr)).unwrap_or_default();
            let ctl = self.char_ctl(&model::plain_fmt(&chr, false));
            // The closing brace ends the label; a space after it would be text.
            out.push_str(&format!("\\ls{}\\ilvl{} {{\\listtext\\pard\\plain{ctl} {}\\tab}}", self.ls(li.num), li.level.min(8), esc(&label)));
        } else {
            out.push(' ');
        }
        self.base = self.look(p.kind).fmt;
        self.inlines(&p.inlines, out);
        self.base = Fmt::default();
        // A tracked paragraph mark is the `\par` inside the revision's group.
        let mut marks = self.rev_ctl(p.mark_ins.as_deref(), p.mark_del.as_deref());
        if end != "\\par" {
            marks.clear();
        }
        if let Some(f) = &p.mark {
            marks.push_str(&self.char_ctl(f));
        }
        if matches!(end, "\\par" | "\\cell") && !marks.is_empty() {
            out.push_str(&format!("{{{marks} {end}}}"));
        } else {
            out.push_str(end);
        }
        out.push('\n');
    }

    /// The words for a paragraph in a cell, with the depth of a table in a table.
    fn in_table(&self) -> String {
        if self.tables > 1 { format!("\\intbl\\itap{}", self.tables) } else { "\\intbl".into() }
    }

    /// The paragraph formatting control words of `p`, from `\pard\plain` (its list left out).
    fn para_ctl(&mut self, p: &Para, intbl: bool) -> String {
        let mut out = String::from("\\pard\\plain");
        if intbl {
            out.push_str(&self.in_table());
        }
        if let Some(s) = style_num(p.kind) {
            out.push_str(&format!("\\s{s}"));
        }
        if let Kind::Heading(n) = p.kind {
            out.push_str(&format!("\\outlinelevel{}", n.clamp(1, 6) - 1));
        }
        let look = self.look(p.kind);
        out.push_str(align_word(p.align.or(look.align)));
        if p.page_break {
            out.push_str("\\pagebb");
        }
        if p.keep_next || look.keep_next {
            out.push_str("\\keepn");
        }
        if p.kind == Kind::Rule {
            out.push_str("\\brdrb\\brdrs\\brdrw15\\brsp20");
        }
        out.push_str(&tab_words(&p.tabs));
        out.push_str(&self.look_words(&Look { spacing: p.spacing.or(look.spacing), ..look }));
        out
    }

    fn blocks(&mut self, blocks: &[FBlock], intbl: bool, last_end: &str, out: &mut String, depth: usize) {
        let n = blocks.len();
        for (i, b) in blocks.iter().enumerate() {
            let mut end = if i + 1 == n { last_end.to_string() } else { "\\par".to_string() };
            match b {
                FBlock::Para(p) => {
                    // A paragraph that ends a section ends it with `\sect`; the next one begins.
                    if p.section.is_some() && !intbl && depth == 0 && self.sect_i + 1 < self.sections.len() {
                        self.sect_i += 1;
                        end = format!("\\sect\n{}", self.sections.get(self.sect_i).cloned().unwrap_or_default());
                        // A body that ends on the break keeps its last section: an empty paragraph holds it.
                        if i + 1 == n {
                            end.push_str("\\pard\\plain \\par");
                        }
                    }
                    self.para(p, intbl, &end, out);
                }
                FBlock::Table(t) => {
                    if intbl && self.tables < model::MAX_DEPTH {
                        self.table(t, out, depth);
                        // A cell ends with a paragraph.
                        if i + 1 == n && !end.is_empty() {
                            out.push_str(&format!("\\pard\\plain{} {end}\n", self.in_table()));
                        }
                    } else if intbl || depth > 0 {
                        // Its cells' paragraphs flow into this cell.
                        let inner: Vec<FBlock> = t.rows.iter().flatten().flat_map(|c| c.blocks.clone()).collect();
                        if depth < model::MAX_DEPTH {
                            self.blocks(&inner, intbl, &end, out, depth + 1);
                        }
                    } else {
                        self.table(t, out, depth);
                    }
                }
            }
        }
        if blocks.is_empty() && !last_end.is_empty() {
            let place = if intbl { self.in_table() } else { String::new() };
            out.push_str(&format!("\\pard\\plain{place} {last_end}\n"));
        }
    }

    fn table(&mut self, t: &FTable, out: &mut String, depth: usize) {
        let cols = t.cols().max(1);
        let total = 9360.0f32; // 6.5" in twips
        let mut widths: Vec<f32> = if t.widths.len() == cols && t.widths.iter().all(|w| w.is_finite() && *w > 0.0) {
            t.widths.iter().map(|w| w * 20.0).collect()
        } else {
            vec![total / cols as f32; cols]
        };
        // Word fits a table to the cell it is in, but takes the widths written here as they are.
        let around = self.room;
        let sum: f32 = widths.iter().sum();
        if let Some((cell, text)) = around.filter(|_| t.autofit != Some(false))
            && sum > cell
        {
            widths.iter_mut().for_each(|w| *w *= text / sum);
        }
        // `\trleft` is where the text of the first cell starts; the table's edge is a cell margin before it.
        let pad = t.margins.unwrap_or([0.0, 5.4, 0.0, 5.4]);
        // Word adds it to the place of a floating table that is aligned, not placed.
        let indent = t.indent.filter(|_| t.float.is_none_or(|f| f.h_align.is_none()));
        let left = indent.map_or(0, |i| tw(i + pad[1]));
        self.tables += 1;
        // A table in a cell has its rows' formatting after their cells, where older readers skip it.
        let nested = self.tables > 1;
        let whole = out;
        for (ri, row) in t.rows.iter().enumerate() {
            let mut head = String::new();
            let out = &mut head;
            out.push_str(&format!("\\trowd\\trgaph{}\\trleft{left}", tw(pad[1])));
            if indent.is_some() {
                out.push_str(&format!("\\tblind{left}\\tblindtype3"));
            }
            if t.margins.is_some() {
                for (side, v) in ["t", "l", "b", "r"].iter().zip(pad) {
                    out.push_str(&format!("\\trpadd{side}{}\\trpaddf{side}3", tw(v)));
                }
            }
            match t.align {
                Some(Align::Center) => out.push_str("\\trqc"),
                Some(Align::Right) => out.push_str("\\trqr"),
                _ => {}
            }
            if t.autofit == Some(true) {
                out.push_str(&format!("\\trautofit1\\trftsWidth3\\trwWidth{}", widths.iter().sum::<f32>().round() as i64));
            }
            if let Some(f) = &t.float {
                out.push_str(&float_words(f));
            }
            if let Some((h, exact)) = t.heights.get(ri).copied().flatten() {
                out.push_str(&format!("\\trrh{}{}", if exact { "-" } else { "" }, tw(h)));
            }
            if !row.is_empty() && row.iter().all(|c| c.header) {
                out.push_str("\\trhdr");
            }
            let mut g = 0usize;
            let mut x = left as f32;
            for c in row {
                let span = c.colspan.clamp(1, 63) as usize;
                let w: f32 = widths.get(g..(g + span).min(widths.len())).map_or(0.0, |w| w.iter().sum());
                x += w;
                if t.autofit == Some(true) {
                    out.push_str(&format!("\\clftsWidth3\\clwWidth{}", w.round() as i64));
                }
                g += span;
                if c.covered {
                    out.push_str("\\clvmrg");
                } else if c.rowspan > 1 {
                    out.push_str("\\clvmgf");
                }
                match c.valign {
                    Some(VAlign::Center) => out.push_str("\\clvertalc"),
                    Some(VAlign::Bottom) => out.push_str("\\clvertalb"),
                    _ => {}
                }
                self.cell_borders(c.borders.as_ref(), t.borderless, out);
                if let Some(s) = c.shading {
                    let i = self.t.color(s);
                    out.push_str(&format!("\\clcbpat{i}"));
                }
                if let Some(m) = c.margins {
                    for (side, v) in CELL_PAD.into_iter().zip(m) {
                        out.push_str(&format!("\\clpad{side}{}\\clpadf{side}3", tw(v)));
                    }
                }
                out.push_str(&format!("\\cellx{}", x.round() as i64));
            }
            let end = if nested { "\\nestcell{\\nonesttables\\par}" } else { "\\cell" };
            if !nested {
                whole.push_str(&head);
                whole.push('\n');
            }
            let mut g = 0usize;
            for c in row {
                let span = c.colspan.clamp(1, 63) as usize;
                let w: f32 = widths.get(g..(g + span).min(widths.len())).map_or(0.0, |w| w.iter().sum());
                g += span;
                let m = c.margins.unwrap_or(pad);
                self.room = Some((w, (w - (m[1] + m[3]) * 20.0).max(20.0)));
                if c.covered {
                    whole.push_str(&format!("\\pard\\plain{} {end}\n", self.in_table()));
                } else {
                    self.blocks(&c.blocks, true, end, whole, depth);
                }
            }
            if nested {
                whole.push_str(&format!("{{\\*\\nesttableprops{head}\\nestrow}}{{\\nonesttables\\par}}\n"));
            } else {
                whole.push_str("\\row\n");
            }
        }
        self.tables -= 1;
        self.room = around;
    }
}

/// The letters of `\clpad…` for a cell's top, left, bottom and right margin: Word has the first two
/// the other way round than the specification.
const CELL_PAD: [&str; 4] = ["l", "t", "b", "r"];

/// The words that place a floating table (`\tpvpara`, `\tposx`… and the distances from text).
fn float_words(f: &TableFloat) -> String {
    let rel = |a: Anchor, text| match a {
        Anchor::Page => "pg",
        Anchor::Margin => "mrg",
        _ => text,
    };
    let at = |axis: &str, v: f32, align: Option<FloatAlign>, start: &str, end: &str| match align {
        Some(FloatAlign::Start) => format!("\\tpos{axis}{start}"),
        Some(FloatAlign::Center) => format!("\\tpos{axis}c"),
        Some(FloatAlign::End) => format!("\\tpos{axis}{end}"),
        Some(FloatAlign::Inside) => format!("\\tpos{axis}{}", if axis == "x" { "i" } else { "in" }),
        Some(FloatAlign::Outside) => format!("\\tpos{axis}{}", if axis == "x" { "o" } else { "out" }),
        None if v < 0.0 => format!("\\tposneg{axis}{}", tw(v)),
        None => format!("\\tpos{axis}{}", tw(v)),
    };
    let mut s = format!("\\tpv{}\\tph{}", rel(f.v_rel, "para"), rel(f.h_rel, "col"));
    s.push_str(&at("x", f.x, f.h_align, "l", "r"));
    s.push_str(&at("y", f.y, f.v_align, "t", "b"));
    for (side, v) in ["Left", "Top", "Right", "Bottom"].into_iter().zip(f.dist_from_text()) {
        s.push_str(&format!("\\tdfrmtxt{side}{}", tw(v)));
    }
    if !f.overlap {
        s.push_str("\\tabsnoovrlp1");
    }
    s
}

/// The shape type ([MS-ODRAW] MSOSPT) of `kind`.
fn shape_type(kind: ShapeKind) -> u32 {
    match kind {
        ShapeKind::Rectangle | ShapeKind::Freeform => 1,
        ShapeKind::RoundedRectangle => 2,
        ShapeKind::Ellipse => 3,
        ShapeKind::Diamond => 4,
        ShapeKind::Triangle => 5,
        ShapeKind::RightTriangle => 6,
        ShapeKind::Star => 12,
        ShapeKind::Arrow => 13,
        ShapeKind::Line => 20,
        ShapeKind::StraightConnector => 32,
        ShapeKind::ElbowConnector => 34,
        ShapeKind::CurvedConnector => 38,
        ShapeKind::Heart => 74,
        ShapeKind::FlowchartOr => 124,
        ShapeKind::TextBox => 202,
    }
}

/// A shape property.
fn sp(name: &str, v: impl std::fmt::Display) -> String {
    format!("{{\\sp{{\\sn {name}}}{{\\sv {v}}}}}")
}

/// Points in English Metric Units, and a colour, as shape properties have them.
fn emu(v: f32) -> i64 {
    (f64::from(v) * 12_700.0).round() as i64
}
fn bgr(c: Rgb) -> u32 {
    u32::from(c.0) | u32::from(c.1) << 8 | u32::from(c.2) << 16
}

impl Writer {
    /// A drawing: a `\shp` or `\shpgrp`, placed by itself or, as a member of a group, `at` a
    /// place in the group's space.
    fn drawing(&mut self, d: &Drawing, at: Option<(f32, f32)>, out: &mut String) {
        self.shapes += 1;
        let id = self.shapes;
        let f = &d.float;
        let inline = f.wrap == Wrap::Inline;
        out.push_str(if matches!(d.what, Drawn::Group { .. }) { "{\\shpgrp{\\*\\shpinst" } else { "{\\shp{\\*\\shpinst" });
        let mut p = String::new();
        // What is nearer to upright on its side has its place given as it is there ([MS-ODRAW] 2.2.46).
        let side = (45.0..135.0).contains(&f.rot.rem_euclid(180.0));
        let (w, h, dx, dy) = if side { (d.h, d.w, (d.w - d.h) / 2.0, (d.h - d.w) / 2.0) } else { (d.w, d.h, 0.0, 0.0) };
        match at {
            Some((x, y)) => {
                let (x, y) = (x + dx, y + dy);
                for (n, v) in [("relLeft", x), ("relTop", y), ("relRight", x + w), ("relBottom", y + h)] {
                    p.push_str(&sp(n, emu(v)));
                }
            }
            None => {
                let x = dx + if inline || f.h_align.is_some() { 0.0 } else { f.x };
                let y = dy + if inline || f.v_align.is_some() { 0.0 } else { f.y };
                out.push_str(&format!("\\shpleft{}\\shptop{}\\shpright{}\\shpbottom{}\\shpfhdr0", tw(x), tw(y), tw(x + w), tw(y + h)));
                let (bx, rel_h) = match f.h_rel {
                    Anchor::Page => ("page", 1),
                    Anchor::Margin => ("margin", 0),
                    _ => ("column", 2),
                };
                let (by, rel_v) = match f.v_rel {
                    Anchor::Page => ("page", 1),
                    Anchor::Margin => ("margin", 0),
                    _ => ("para", 2),
                };
                let wrap = match f.wrap {
                    Wrap::TopAndBottom => 1,
                    Wrap::Square => 2,
                    Wrap::Tight => 4,
                    Wrap::Through => 5,
                    Wrap::Inline | Wrap::BehindText | Wrap::InFrontOfText => 3,
                };
                let side = match f.wrap_text {
                    WrapText::BothSides => 0,
                    WrapText::Left => 1,
                    WrapText::Right => 2,
                    WrapText::Largest => 3,
                };
                let behind = u8::from(f.wrap == Wrap::BehindText);
                out.push_str(&format!(
                    "\\shpbx{bx}\\shpbxignore\\shpby{by}\\shpbyignore\\shpwr{wrap}\\shpwrk{side}\\shpfblwtxt{behind}\\shpz{id}\\shplid{}",
                    1024 + id
                ));
                let align = |a: FloatAlign| match a {
                    FloatAlign::Start => 1,
                    FloatAlign::Center => 2,
                    FloatAlign::End => 3,
                    FloatAlign::Inside => 4,
                    FloatAlign::Outside => 5,
                };
                for (n, a, r) in [("h", f.h_align, rel_h), ("v", f.v_align, rel_v)] {
                    if !inline {
                        // Word takes the anchor from here, not from `\shpbxpage`.
                        p.push_str(&(a.map_or(String::new(), |a| sp(&format!("pos{n}"), align(a))) + &sp(&format!("posrel{n}"), r)));
                    }
                }
                for (n, v) in [("Left", f.dist), ("Right", f.dist), ("Top", f.dist_top), ("Bottom", f.dist_bottom)] {
                    let axis = if matches!(n, "Left" | "Right") { 'x' } else { 'y' };
                    p.push_str(&sp(&format!("d{axis}WrapDist{n}"), emu(v)));
                }
                p.push_str(
                    &(sp("fBehindDocument", behind) + &sp("fPseudoInline", u8::from(inline)) + &sp("fLayoutInCell", u8::from(!f.outside_cell))),
                );
            }
        }
        // A line of ours rises from its left end; theirs falls.
        let line = matches!(&d.what, Drawn::Shape(s) if s.kind == ShapeKind::Line);
        for (n, on) in [("FlipH", f.flip_h), ("FlipV", f.flip_v != line)] {
            if on {
                p.push_str(&sp(&format!("{}{n}", if at.is_some() { "fRel" } else { "f" }), 1));
            }
        }
        // Word keeps the text of a turned shape upright; a box on its side has lines that run
        // that way instead.
        // shortcut: at another angle than a right one the box is off by the rest of it.
        let turned = match &d.what {
            Drawn::Shape(s)
                if side
                    && s.text.is_some()
                    && s.body.vert == TextVert::Horz
                    && matches!(
                        s.kind,
                        ShapeKind::TextBox
                            | ShapeKind::Rectangle
                            | ShapeKind::RoundedRectangle
                            | ShapeKind::Ellipse
                            | ShapeKind::Diamond
                            | ShapeKind::Freeform
                    ) =>
            {
                let [l, t, r, b] = s.body.inset.unwrap_or(TEXT_BOX_INSET);
                let down = f.rot.rem_euclid(360.0) < 180.0;
                let (vert, inset) = if down { (TextVert::Vert, [b, l, t, r]) } else { (TextVert::Vert270, [t, r, b, l]) };
                Some(TextBody { vert, inset: Some(inset), ..s.body })
            }
            _ => None,
        };
        if f.rot != 0.0 && turned.is_none() {
            // A mirrored shape turns the other way. A group's member has one name for it, a
            // canvas's the other.
            let rot = if f.flip_h == f.flip_v { f.rot } else { -f.rot };
            let v = (rot.rem_euclid(360.0) * 65_536.0).round() as i64;
            if at.is_some() {
                p.push_str(&sp("relRotation", v));
            }
            p.push_str(&sp("rotation", v));
        }
        if !f.alt.text.is_empty() {
            p.push_str(&sp("wzDescription", esc(&f.alt.text)));
        }
        match &d.what {
            Drawn::Picture(img) => {
                p.push_str(&sp("shapeType", 75));
                let mut pict = String::new();
                self.picture(&model::Img { crop: [0.0; 4], ..img.clone() }, &mut pict);
                for (name, v) in CROP_PROPS.iter().zip(img.crop).filter(|(_, v)| *v != 0.0) {
                    p.push_str(&sp(name, (v * 65_536.0).round() as i64));
                }
                p.push_str(&(sp("pib", pict) + &sp("fLine", 0)));
                out.push_str(&p);
            }
            Drawn::Shape(s) => {
                self.shape_props(s, turned.as_ref().unwrap_or(&s.body), &mut p);
                if s.kind == ShapeKind::Arrow && d.w > 0.0 {
                    // The head is half as long as the arrow is high; theirs is a quarter of the length.
                    p.push_str(&sp("adjustValue", ((1.0 - 0.5 * (d.h / d.w).min(1.0)) * 21_600.0).round() as i64));
                }
                out.push_str(&p);
                if let Some(blocks) = &s.text {
                    let base = std::mem::take(&mut self.base);
                    let mut text = String::new();
                    self.blocks(blocks, false, "\\par", &mut text, 1);
                    self.base = base;
                    out.push_str(&format!("{{\\shptxt {}}}", text.trim_end()));
                }
            }
            Drawn::Group { w, h, children } => {
                out.push_str(&(sp("groupLeft", 0) + &sp("groupTop", 0) + &sp("groupRight", emu(*w)) + &sp("groupBottom", emu(*h))));
                out.push_str(&p);
                for (x, y, c) in children {
                    self.drawing(c, Some((*x, *y)), out);
                }
            }
        }
        out.push_str("}}");
    }

    fn shape_props(&mut self, s: &Shape, body: &TextBody, p: &mut String) {
        // shortcut: a shape drawn point by point keeps only its text; its paths need pVertices.
        let drawn = s.kind != ShapeKind::Freeform;
        p.push_str(&sp("shapeType", shape_type(s.kind)));
        if let Some(c) = s.corner.filter(|_| s.kind == ShapeKind::RoundedRectangle) {
            p.push_str(&sp("adjustValue", c * 27 / 125));
        }
        match s.fill.filter(|_| drawn) {
            Some(c) => p.push_str(&(sp("fillColor", bgr(c)) + &sp("fFilled", 1))),
            None => p.push_str(&sp("fFilled", 0)),
        }
        match s.stroke.filter(|_| drawn) {
            Some(c) => p.push_str(&(sp("lineColor", bgr(c)) + &sp("lineWidth", emu(s.stroke_width)) + &sp("fLine", 1))),
            None => p.push_str(&sp("fLine", 0)),
        }
        for (n, on) in [("Start", s.arrows.0), ("End", s.arrows.1)] {
            if on {
                p.push_str(&sp(&format!("line{n}Arrowhead"), 1));
            }
        }
        if s.text.is_some() {
            for (n, v) in ["dxTextLeft", "dyTextTop", "dxTextRight", "dyTextBottom"].into_iter().zip(body.insets_pt()) {
                p.push_str(&sp(n, emu(v)));
            }
            let anchor = match body.anchor {
                VAlign::Center => 1,
                VAlign::Bottom => 2,
                _ => 0,
            };
            let flow = match body.vert {
                TextVert::Horz => 0,
                TextVert::Vert270 => 2,
                TextVert::Vert | TextVert::Stacked => 3,
            };
            p.push_str(&(sp("anchorText", anchor) + &sp("txflTextFlow", flow) + &sp("fFitShapeToText", u8::from(body.auto_fit))));
        }
    }
}

/// The number format code ([MS-OSHARED] MSONFC) of `f`; what RTF has no code for is decimal.
fn nfc(f: NumFormat) -> usize {
    match f {
        NumFormat::None => 255,
        f => NumFormat::ALL.iter().position(|x| *x == f).filter(|i| *i <= 0x27).unwrap_or(0),
    }
}

impl Writer {
    /// A `\listlevel`.
    fn level_def(&mut self, l: &Level) -> String {
        let (mut text, mut places, mut n) = (String::new(), String::new(), 0usize);
        let mut it = l.text.chars().peekable();
        while let Some(c) = it.next().filter(|_| n < 250) {
            match it.peek().and_then(|d| d.to_digit(10)).filter(|d| c == '%' && *d > 0 && l.format != NumFormat::Bullet) {
                Some(d) => {
                    it.next();
                    n += 1;
                    text.push_str(&format!("\\'{:02x}", d - 1));
                    places.push_str(&format!("\\'{n:02x}"));
                }
                None => {
                    n += c.len_utf16();
                    text.push_str(&esc(c.encode_utf8(&mut [0; 4])));
                }
            }
        }
        let nfc = nfc(l.format);
        let jc = match l.align {
            Align::Center => 1,
            Align::Right => 2,
            _ => 0,
        };
        let follow = match l.suffix {
            LevelSuffix::Tab => 0,
            LevelSuffix::Space => 1,
            LevelSuffix::Nothing => 2,
        };
        let legal = if l.legal { "\\levellegal1" } else { "" };
        let restart = if l.restart { "" } else { "\\levelnorestart1" };
        let tab = l.tab.map_or(String::new(), |t| format!("\\jclisttab\\tx{}", tw(t)));
        let chr = self.char_ctl(&model::plain_fmt(&l.chr, false));
        format!(
            "{{\\listlevel\\levelnfc{nfc}\\levelnfcn{nfc}\\leveljc{jc}\\leveljcn{jc}\\levelfollow{follow}\\levelstartat{}\\levelspace0\\levelindent0{{\\leveltext\\'{n:02x}{text};}}{{\\levelnumbers{places};}}{legal}{restart}{chr}\\fi{}\\li{}\\lin{2}{tab}}}",
            l.start,
            -tw(l.hanging),
            tw(l.indent)
        )
    }

    /// The `\listtable` and `\listoverridetable` of the lists used: a list definition is a
    /// `\list`, a list of it an override, as in Word's own files, so lists that go on counting do.
    fn list_tables(&mut self) -> String {
        if self.nums.is_empty() {
            return String::new();
        }
        let numbering = std::mem::take(&mut self.numbering);
        let nums: Vec<&Num> = self.nums.iter().filter_map(|n| numbering.num(*n)).collect();
        let mut defs: Vec<u32> = Vec::new();
        for n in &nums {
            if !defs.contains(&n.abstract_id) {
                defs.push(n.abstract_id);
            }
        }
        let none = Level { format: NumFormat::None, text: String::new(), ..Default::default() };
        let mut out = String::from("{\\*\\listtable");
        for (i, a) in defs.iter().enumerate() {
            let id = i + 1;
            let a = numbering.abstracts.iter().find(|x| x.id == *a);
            let hybrid = if a.and_then(|a| a.multi_level_type.as_deref()) == Some("multilevel") { "" } else { "\\listhybrid" };
            out.push_str(&format!("\n{{\\list\\listtemplateid{id}{hybrid}"));
            for l in 0..9 {
                out.push_str(&self.level_def(a.and_then(|a| a.levels.get(l)).unwrap_or(&none)));
            }
            out.push_str(&format!("{{\\listname ;}}\\listid{id}}}"));
        }
        out.push_str("}\n{\\*\\listoverridetable");
        for (i, n) in nums.iter().enumerate() {
            let id = defs.iter().position(|a| *a == n.abstract_id).unwrap_or(0) + 1;
            let plain = n.start_overrides.is_empty() && n.level_overrides.is_empty();
            out.push_str(&format!("{{\\listoverride\\listid{id}\\listoverridecount{}", if plain { 0 } else { 9 }));
            for l in (0..9u8).filter(|_| !plain) {
                out.push_str("{\\lfolevel");
                let level = n.level_overrides.iter().find(|(k, _)| *k == l).map(|(_, d)| d);
                let start = n.start_overrides.iter().find(|(k, _)| *k == l).map(|(_, s)| *s);
                if let Some(s) = start {
                    out.push_str(&format!("\\listoverridestartat\\levelstartat{s}"));
                }
                if let Some(d) = level {
                    out.push_str("\\listoverrideformat1");
                    out.push_str(&self.level_def(&Level { start: start.unwrap_or(d.start), ..d.clone() }));
                }
                out.push('}');
            }
            out.push_str(&format!("\\ls{}}}", i + 1));
        }
        out.push_str("}\n");
        self.numbering = numbering;
        out
    }
}

fn rtf_date(s: &str) -> Option<String> {
    let num = |a: usize, b: usize| s.get(a..b).and_then(|x| x.parse::<u32>().ok());
    let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (h, mi) = (num(11, 13).unwrap_or(0), num(14, 16).unwrap_or(0));
    Some(format!("\\yr{y}\\mo{mo}\\dy{d}\\hr{h}\\min{mi}"))
}

fn days_in_month(y: u32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Day of the week, 0 = Sunday (Sakamoto's method).
fn weekday(y: u32, m: u32, d: u32) -> u32 {
    const T: [u32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y.saturating_sub(1) } else { y };
    (y + y / 4 - y / 100 + y / 400 + T.get(m.saturating_sub(1) as usize).copied().unwrap_or(0) + d) % 7
}

/// An RTF revision date (DTTM, RTF 1.9.1 "Revision Marks": minute in bits 0–5, hour 6–10, day
/// 11–15, month 16–19, year − 1900 20–28, weekday 29–31) as ISO 8601 (`2024-03-15T10:30:00Z`).
/// Zero or an impossible date is no date. DTTM has no time zone or seconds: times are read as
/// UTC (`Z`).
pub fn dttm_to_iso(v: u32) -> Option<String> {
    let (mi, h, d, mo, y) = (v & 0x3F, (v >> 6) & 0x1F, (v >> 11) & 0x1F, (v >> 16) & 0xF, 1900 + ((v >> 20) & 0x1FF));
    if v == 0 || mi > 59 || h > 23 || d == 0 || d > days_in_month(y, mo) {
        return None;
    }
    Some(format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:00Z"))
}

/// An ISO 8601 date (`YYYY-MM-DD`, optionally `THH:MM…`; seconds and zone ignored) as an RTF
/// DTTM; `None` when it isn't one or falls outside DTTM's years (1900–2411). DTTM has no time
/// zone or seconds: the clock time is written as given (WordCraft keeps UTC, `Z`), and seconds
/// and any offset are dropped.
pub fn iso_to_dttm(s: &str) -> Option<u32> {
    let num = |a: usize, b: usize| s.get(a..b).filter(|t| t.bytes().all(|c| c.is_ascii_digit())).and_then(|t| t.parse::<u32>().ok());
    let sep = |i: usize, c: &[&str]| s.get(i..i + 1).is_some_and(|t| c.contains(&t));
    let (y, mo, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    if !sep(4, &["-"]) || !sep(7, &["-"]) {
        return None;
    }
    let (h, mi) = if s.len() > 10 {
        if !sep(10, &["T", " "]) || !sep(13, &[":"]) {
            return None;
        }
        (num(11, 13)?, num(14, 16)?)
    } else {
        (0, 0)
    };
    if !(1900..=2411).contains(&y) || mi > 59 || h > 23 || d == 0 || d > days_in_month(y, mo) {
        return None;
    }
    Some(mi | (h << 6) | (d << 11) | (mo << 16) | ((y - 1900) << 20) | (weekday(y, mo, d) << 29))
}

/// RTF text of a document.
pub fn export(doc: &Document) -> String {
    let mut flow = model::from_doc_tracked(doc);
    flow.blocks = model::prepared(std::mem::take(&mut flow.blocks), doc.settings.split_page_break_and_mark);
    let base_font = flow.looks.of(Kind::Normal).fmt.font.unwrap_or_else(|| wordcraft_doc::styles::BODY_FONT.to_string());
    let mut w = Writer {
        t: Tables { fonts: vec![base_font], colors: Vec::new() },
        looks: flow.looks.clone(),
        comments: flow.comments.clone(),
        numbering: std::mem::take(&mut flow.numbering),
        ..Default::default()
    };
    let mut body = String::new();
    // Every section starts with its own `\sectd`; `\sect` breaks only where there are several.
    let secs: Vec<String> = doc.sections().into_iter().map(|(_, s)| sect_words(s) + &w.headers(doc, s)).collect();
    if let Some(first) = secs.first() {
        body.push_str(first);
    }
    if secs.len() > 1 {
        w.sections = secs;
    }
    w.blocks(&flow.blocks, false, "\\par", &mut body, 0);
    let stylesheet = w.stylesheet();
    let lists = w.list_tables();
    if doc.settings.even_odd_headers {
        body.insert_str(0, "\\facingp ");
    }
    // Without them Word doesn't break a line after a hyphen between Cyrillic words, leaves the text
    // of every box at its top, and widens dashes and quotes to those of East Asian text.
    body.insert_str(0, "\\jexpand \\notvatxbx \\dntblnsbdb ");
    // Without it Word adds a paragraph's space after to the next one's space before.
    if !doc.settings.sum_paragraph_spacing {
        body.insert_str(0, "\\htmautsp ");
    }
    export_with(&flow.meta, &w, &(stylesheet + &lists), &body, &doc.last_section)
}

fn export_with(m: &Meta, w: &Writer, stylesheet: &str, body: &str, sec: &wordcraft_doc::SectionProps) -> String {
    let mut out = String::from("{\\rtf1\\ansi\\ansicpg1252\\deff0\\deflang1033\\uc1\n{\\fonttbl");
    for (i, f) in w.t.fonts.iter().enumerate() {
        let fam = if model::is_mono(f) { "\\fmodern" } else { "\\fswiss" };
        let charset = if matches!(f.as_str(), "Symbol" | "Wingdings") { 2 } else { 0 };
        out.push_str(&format!("{{\\f{i}{fam}\\fcharset{charset} {};}}", esc(f)));
    }
    out.push_str("}\n{\\colortbl;");
    for c in &w.t.colors {
        out.push_str(&format!("\\red{}\\green{}\\blue{};", c.0, c.1, c.2));
    }
    out.push_str(&format!("}}\n{{\\*\\generator {};}}\n{stylesheet}", option_env!("OFFICE_PRODUCT_NAME").unwrap_or("WordCraft")));
    if let Some(authors) = &w.authors {
        out.push_str("{\\*\\revtbl {Unknown;}");
        for a in authors {
            out.push_str(&format!("{{{};}}", esc(&a.replace(';', ","))));
        }
        out.push_str("}\n");
    }
    out.push_str("{\\info");
    for (k, v) in [("title", &m.title), ("author", &m.author), ("subject", &m.subject), ("keywords", &m.keywords), ("doccomm", &m.description)] {
        if !v.is_empty() {
            out.push_str(&format!("{{\\{k} {}}}", esc(v)));
        }
    }
    if let Some(d) = rtf_date(&m.created) {
        out.push_str(&format!("{{\\creatim{d}}}"));
    }
    out.push_str("}\n");
    let tw = |v: f32| (v * 20.0).round() as i64;
    let landscape = if sec.landscape { "\\landscape" } else { "" };
    out.push_str(&format!(
        "\\paperw{}\\paperh{}\\margl{}\\margr{}\\margt{}\\margb{}{landscape}\\ftnbj\\aenddoc\\viewkind4\n",
        tw(sec.page_w),
        tw(sec.page_h),
        tw(sec.margin_left),
        tw(sec.margin_right),
        tw(sec.margin_top),
        tw(sec.margin_bottom)
    ));
    out.push_str(body);
    out.push_str("}\n");
    out
}

// ---------------------------------------------------------------------------------------------
// Import

#[derive(Clone, Copy, Debug, PartialEq)]
enum Dest {
    Body,
    Skip,
    FontTbl,
    ColorTbl,
    StyleSheet,
    Info(u8),
    ListTable,
    ListOverride,
    /// A list level's label (`\leveltext`).
    LevelText,
    FldInst,
    /// A comment's reference start and end, initials, author, date and reference.
    Atn(u8),
    Pict,
    Bookmark,
    /// The author table of tracked changes (`\revtbl`).
    RevTbl,
    /// A drawing (`\shp`, `\shpgrp`), and the name and value of a property of it.
    Shape,
    ShapeName,
    ShapeValue,
    /// Formatting before a tracked change (`\oldpprops` when true, else `\oldcprops`): read
    /// into the group's own state, which the group's end keeps as the change's old formatting.
    OldProps(bool),
}

/// A tracked formatting change being read (`\crauth`/`\crdate` with `\oldcprops`,
/// `\prauth`/`\prdate` with `\oldpprops`): author (`\revtbl` index), date (DTTM) and the old
/// formatting, once its group has been read.
#[derive(Clone, Debug, Default)]
struct FmtRevSt<T> {
    auth: i32,
    date: u32,
    old: Option<Box<T>>,
}

/// A list override: the list it is of, and the starts and definitions of levels it has of its own.
#[derive(Clone, Debug, Default)]
struct ListOver {
    list: i32,
    starts: Vec<(u8, u32)>,
    levels: Vec<(u8, Level)>,
}

/// A list level before its words are read.
fn blank_level() -> Level {
    Level { text: String::new(), indent: 0.0, hanging: 0.0, ..Default::default() }
}

/// Character formatting words of an `\oldcprops` group, with their parameters.
type OldWords = Vec<(String, Option<i32>)>;

/// Most words kept from one `\oldcprops` group (hostile input).
const MAX_OLD_WORDS: usize = 64;

/// Most authors read from a `\revtbl` (hostile input).
const MAX_REV_AUTHORS: usize = 10_000;

/// Tracked-change character properties: `\revised` / `\deleted`, their authors (`\revtbl`
/// indices) and dates (DTTM).
#[derive(Clone, Copy, Debug, Default)]
struct RevSt {
    ins: bool,
    del: bool,
    auth: i32,
    authdel: i32,
    dttm: u32,
    dttmdel: u32,
}

/// Which header or footer a `\header…`/`\footer…` group is: footer or header, and the pages
/// (`\headerf` first, `\headerl` left = even, `\header`/`\headerr` the others).
#[derive(Clone, Copy, Debug, PartialEq)]
struct HeaderFooter {
    footer: bool,
    pages: HfPages,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum HfPages {
    Default,
    First,
    Even,
}

/// The reader's output so far, set aside while a header or footer is read.
#[derive(Default)]
struct Output {
    body: Vec<FBlock>,
    para: Para,
    para_has: bool,
    table: Vec<Vec<Cell>>,
    row: Vec<Cell>,
    cell: Vec<FBlock>,
    defs: Vec<CellDef>,
    def_cur: CellDef,
    row_header: bool,
    rule_pending: bool,
    table_rights: Vec<Vec<i32>>,
    row_fmt: RowFmt,
    table_fmts: Vec<RowFmt>,
    outer: Vec<Output>,
}

/// Most properties of a drawing kept, the longest value, and the deepest groups (hostile files).
const MAX_SHAPE_PROPS: usize = 512;
const MAX_SHAPE_VALUE: usize = 8192;
const MAX_SHAPE_DEPTH: usize = 16;

/// A drawing being read: the depth of its group, its own words and its properties.
#[derive(Default)]
struct ShapeSt {
    depth: usize,
    group: bool,
    /// The properties of a picture in the text (`\picprop`), not a drawing.
    of_pict: bool,
    /// Left, top, right, bottom, twips.
    rect: [i32; 4],
    wrap: i32,
    side: i32,
    behind: bool,
    rel: (Anchor, Anchor),
    name: String,
    value: String,
    props: HashMap<String, String>,
    pict: Option<model::Img>,
    /// The depth its text started at, and the output set aside for it.
    held: Option<(usize, Box<Output>)>,
    text: Option<Vec<FBlock>>,
    children: Vec<(f32, f32, Drawing)>,
}

/// The shape properties for what is cut off a picture at the left, top, right and bottom, in 65536ths.
const CROP_PROPS: [&str; 4] = ["cropFromLeft", "cropFromTop", "cropFromRight", "cropFromBottom"];

impl ShapeSt {
    fn num(&self, name: &str) -> Option<f32> {
        self.props.get(name)?.trim().parse::<f32>().ok().filter(|v| v.is_finite())
    }
    /// A property in English Metric Units, in points.
    fn pt(&self, name: &str, default: f32) -> f32 {
        self.num(name).map_or(default, |v| v / 12_700.0)
    }
    fn on(&self, name: &str, default: bool) -> bool {
        self.num(name).map_or(default, |v| v != 0.0)
    }
    fn color(&self, name: &str) -> Option<Rgb> {
        let v = self.num(name)? as u32;
        Some(Rgb(v as u8, (v >> 8) as u8, (v >> 16) as u8))
    }

    fn word(&mut self, w: &str, pv: i32) {
        match w {
            "shpleft" => self.rect[0] = pv,
            "shptop" => self.rect[1] = pv,
            "shpright" => self.rect[2] = pv,
            "shpbottom" => self.rect[3] = pv,
            "shpwr" => self.wrap = pv,
            "shpwrk" => self.side = pv,
            "shpfblwtxt" => self.behind = pv != 0,
            "shpbxpage" => self.rel.0 = Anchor::Page,
            "shpbxmargin" => self.rel.0 = Anchor::Margin,
            "shpbxcolumn" => self.rel.0 = Anchor::Column,
            "shpbypage" => self.rel.1 = Anchor::Page,
            "shpbymargin" => self.rel.1 = Anchor::Margin,
            "shpbypara" => self.rel.1 = Anchor::Paragraph,
            _ => {}
        }
    }

    /// What was read, and its place: in the space of the group it is a `member` of, or in points.
    /// `None` when there is nothing to see or read in it.
    fn finish(mut self, member: bool) -> Option<(f32, f32, Drawing)> {
        let edge = |n: &str| self.num(n).unwrap_or(0.0);
        let [l, t, r, b] =
            if member { [edge("relLeft"), edge("relTop"), edge("relRight"), edge("relBottom")] } else { self.rect.map(|v| v as f32 / 20.0) };
        let (mut x, mut y, mut w, mut h) = (l.min(r), t.min(b), (r - l).abs(), (b - t).abs());
        let flip_h = self.on("fFlipH", false) || self.on("fRelFlipH", false);
        let flip_v = self.on("fFlipV", false) || self.on("fRelFlipV", false);
        // As written ([`Writer::drawing`]): a mirrored shape turns the other way, and what is on its
        // side has the place it takes up there.
        let rot = self.num("relRotation").or(self.num("rotation")).unwrap_or(0.0) / 65_536.0;
        let rot = if flip_h == flip_v { rot } else { -rot }.rem_euclid(360.0);
        if (45.0..135.0).contains(&rot.rem_euclid(180.0)) {
            (x, y, w, h) = (x + (w - h) / 2.0, y + (h - w) / 2.0, h, w);
        }
        let mut float = Float { rot, flip_h, flip_v, ..Default::default() };
        float.alt.text = self.props.remove("wzDescription").unwrap_or_default();
        if !member {
            let align = |n: &str| match self.num(n) {
                Some(1.0) => Some(FloatAlign::Start),
                Some(2.0) => Some(FloatAlign::Center),
                Some(3.0) => Some(FloatAlign::End),
                Some(4.0) => Some(FloatAlign::Inside),
                Some(5.0) => Some(FloatAlign::Outside),
                _ => None,
            };
            let rel = |n: &str, old: Anchor, text: Anchor| match self.num(n) {
                Some(0.0) => Anchor::Margin,
                Some(1.0) => Anchor::Page,
                Some(_) => text,
                None => old,
            };
            float.wrap = if self.on("fPseudoInline", false) {
                Wrap::Inline
            } else if self.behind || self.on("fBehindDocument", false) {
                Wrap::BehindText
            } else {
                match self.wrap {
                    1 => Wrap::TopAndBottom,
                    2 => Wrap::Square,
                    4 => Wrap::Tight,
                    5 => Wrap::Through,
                    _ => Wrap::InFrontOfText,
                }
            };
            float.wrap_text = match self.side {
                1 => WrapText::Left,
                2 => WrapText::Right,
                3 => WrapText::Largest,
                _ => WrapText::BothSides,
            };
            (float.h_align, float.v_align) = (align("posh"), align("posv"));
            float.h_rel = rel("posrelh", self.rel.0, Anchor::Column);
            float.v_rel = rel("posrelv", self.rel.1, Anchor::Paragraph);
            (float.x, float.y) = (x, y);
            float.dist = self.pt("dxWrapDistLeft", 9.0);
            float.dist_top = self.pt("dyWrapDistTop", 0.0);
            float.dist_bottom = self.pt("dyWrapDistBottom", 0.0);
            float.outside_cell = !self.on("fLayoutInCell", true);
            float.hidden = self.on("fHidden", false);
        }
        if self.group {
            let (gx, gy) = (self.num("groupLeft").unwrap_or(0.0), self.num("groupTop").unwrap_or(0.0));
            let (gw, gh) = (self.num("groupRight").unwrap_or(0.0) - gx, self.num("groupBottom").unwrap_or(0.0) - gy);
            let (sx, sy) = (if gw > 0.0 { w / gw } else { 1.0 }, if gh > 0.0 { h / gh } else { 1.0 });
            let mut children = self.children;
            if children.is_empty() {
                return None;
            }
            for (cx, cy, c) in &mut children {
                (*cx, *cy) = ((*cx - gx) * sx, (*cy - gy) * sy);
                c.stretch(sx, sy);
            }
            return Some((x, y, Drawing { w, h, float, what: Drawn::Group { w, h, children } }));
        }
        let crop = CROP_PROPS.map(|n| self.num(n));
        if let Some(mut img) = self.pict {
            if crop.iter().any(Option::is_some) {
                img.crop = model::sane_crop(crop.map(|v| v.unwrap_or(0.0) / 65_536.0));
            }
            img.alt = std::mem::take(&mut float.alt.text);
            return Some((x, y, Drawing { w, h, float, what: Drawn::Picture(img) }));
        }
        // shortcut: a shape of a type not named here is a rectangle, one drawn point by point only
        // its text; both need the preset paths and pVertices.
        let kind = match self.num("shapeType").unwrap_or(0.0) as u32 {
            2 | 116 | 176 => ShapeKind::RoundedRectangle,
            3 | 120 => ShapeKind::Ellipse,
            4 | 110 => ShapeKind::Diamond,
            5 => ShapeKind::Triangle,
            6 => ShapeKind::RightTriangle,
            12 => ShapeKind::Star,
            13 => ShapeKind::Arrow,
            20 => ShapeKind::Line,
            32 => ShapeKind::StraightConnector,
            33..=36 => ShapeKind::ElbowConnector,
            37..=40 => ShapeKind::CurvedConnector,
            74 => ShapeKind::Heart,
            124 => ShapeKind::FlowchartOr,
            202 => ShapeKind::TextBox,
            0 | 75 if self.text.is_none() => return None,
            0 | 75 => ShapeKind::TextBox,
            _ => ShapeKind::Rectangle,
        };
        let drawn = !matches!(self.num("shapeType"), None | Some(0.0 | 75.0));
        // A line of ours rises from its left end; theirs falls.
        float.flip_v = flip_v != (kind == ShapeKind::Line);
        let fill = (drawn && !kind.is_open() && self.on("fFilled", true)).then(|| self.color("fillColor").unwrap_or(Rgb(255, 255, 255)));
        let stroke = (drawn && self.on("fLine", true)).then(|| self.color("lineColor").unwrap_or(Rgb(0, 0, 0)));
        let adjust = self.num("adjustValue").filter(|_| self.num("shapeType") == Some(2.0));
        let mut body = TextBody::default();
        if self.text.is_some() {
            let inset = |n: &str, d: u32| self.num(n).map_or(d, |v| v.clamp(0.0, wordcraft_doc::MAX_TEXT_BOX_INSET as f32) as u32);
            let [dl, dt, dr, db] = TEXT_BOX_INSET;
            let insets = [inset("dxTextLeft", dl), inset("dyTextTop", dt), inset("dxTextRight", dr), inset("dyTextBottom", db)];
            body.inset = (insets != TEXT_BOX_INSET).then_some(insets);
            body.anchor = match self.num("anchorText") {
                Some(1.0 | 4.0) => VAlign::Center,
                Some(2.0 | 5.0) => VAlign::Bottom,
                _ => VAlign::Top,
            };
            body.vert = match self.num("txflTextFlow") {
                Some(1.0 | 3.0 | 5.0) => TextVert::Vert,
                Some(2.0) => TextVert::Vert270,
                _ => TextVert::Horz,
            };
            body.auto_fit = self.on("fFitShapeToText", false);
        }
        let shape = Shape {
            kind,
            fill,
            stroke,
            stroke_width: self.pt("lineWidth", 0.75),
            corner: adjust.map(|v| (v.clamp(0.0, 10_800.0) * 125.0 / 27.0).round() as u32),
            arrows: (self.on("lineStartArrowhead", false), self.on("lineEndArrowhead", false)),
            body,
            text: self.text,
        };
        Some((x, y, Drawing { w, h, float, what: Drawn::Shape(shape) }))
    }
}

/// The note or comment being read.
struct NoteSt {
    depth: usize,
    comment: bool,
    endnote: bool,
    /// What was being read before it.
    body: Box<Output>,
    /// The comment this is the text of, when the file marks its range.
    reference: Option<u32>,
}

#[derive(Clone, Debug)]
struct St {
    /// In the result of a page number field.
    page: Option<Auto>,
    dest: Dest,
    fmt: Fmt,
    rev: RevSt,
    /// Tracked change of the character formatting (reset by `\plain`). Its old formatting is
    /// the `\oldcprops` words, applied on top of the run's formatting when text is read: Word
    /// writes only the properties that changed there.
    chg_c: FmtRevSt<OldWords>,
    /// While an `\oldcprops` group is read: its character formatting words, and the author and
    /// date of the change (`\crauth`/`\crdate`, which Word writes inside the group).
    old_words: OldWords,
    old_rev: (Option<i32>, Option<u32>),
    /// Tracked change of the paragraph formatting (reset by `\pard`).
    chg_p: FmtRevSt<Para>,
    uc: usize,
    hidden: bool,
    // Paragraph properties.
    align: Option<Align>,
    style: i32,
    intbl: bool,
    /// How many tables the paragraph is in, one in a cell of the other (`\itap`).
    itap: u8,
    ls: Option<i32>,
    ilvl: u8,
    outline: Option<u8>,
    pagebb: bool,
    field: Option<usize>,
    /// The code page of the current font's charset (`\fcharset`), when it names one.
    cp: Option<u16>,
    /// Space before/after (`\sb`, `\sa`), line spacing (`\sl`, `\slmult`) and indents
    /// (`\li`, `\ri`, `\fi`), twips.
    /// The paragraph's borders (`\brdrt`, `\brdrb`, `\brdrl`, `\brdrr`) and the side being
    /// described.
    borders: wordcraft_doc::props::Borders,
    border_side: Option<char>,
    sb: Option<i32>,
    sa: Option<i32>,
    sl: i32,
    slmult: bool,
    li: Option<i32>,
    ri: Option<i32>,
    fi: Option<i32>,
    contextual: bool,
    /// `\widctlpar` or `\nowidctlpar`; without either the document's `\widowctrl` counts.
    widow: Option<bool>,
    keep: bool,
    keepn: bool,
    tabs: Vec<TabStop>,
    /// The kind and leader the next `\tx` takes.
    tab_next: (TabAlign, TabLeader),
}

impl Default for St {
    fn default() -> Self {
        St {
            dest: Dest::Body,
            fmt: Fmt::default(),
            rev: RevSt::default(),
            chg_c: FmtRevSt::default(),
            chg_p: FmtRevSt::default(),
            old_words: Vec::new(),
            old_rev: (None, None),
            uc: 1,
            hidden: false,
            align: None,
            style: 0,
            intbl: false,
            itap: 0,
            ls: None,
            ilvl: 0,
            outline: None,
            pagebb: false,
            page: None,
            field: None,
            cp: None,
            borders: Default::default(),
            border_side: None,
            sb: None,
            sa: None,
            sl: 0,
            slmult: false,
            li: None,
            ri: None,
            fi: None,
            contextual: false,
            widow: None,
            keep: false,
            keepn: false,
            tabs: Vec::new(),
            tab_next: Default::default(),
        }
    }
}

#[derive(Default, Clone)]
struct CellDef {
    vmerge: u8,
    hmerge: u8,
    shading: Option<Rgb>,
    right: i32,
    /// The borders the cell names (`\clbrdrt` … `\clbrdrr`, each with its line style, `\brdrw`
    /// width and `\brdrcf` colour).
    borders: wordcraft_doc::props::Borders,
    valign: Option<VAlign>,
    /// The cell's own margins (top, left, bottom, right).
    pad: [Option<i32>; 4],
}

/// A place in twips as points, within what a page can hold.
fn twips_pt(v: i32) -> f32 {
    (v as f32 / 20.0).clamp(-1584.0, 1584.0)
}

/// A table row's own formatting (`\trowd` resets it), twips.
#[derive(Clone, Copy, Debug, Default)]
struct RowFmt {
    /// Where the first cell's text starts (`\trleft`), and the table's indent (`\tblind`) that
    /// newer files give for it.
    left: i32,
    ind: Option<i32>,
    /// Half the space between cells, or the default cell margins (top, left, bottom, right).
    gaph: Option<i32>,
    pad: [Option<i32>; 4],
    /// `\trrh`: at least so high, or when negative exactly.
    height: i32,
    align: Option<Align>,
    float: Option<TableFloat>,
    /// `\trautofit1`: columns grow with their content.
    autofit: bool,
}

impl RowFmt {
    /// The place of a floating table, which its first word makes.
    fn float(&mut self) -> &mut TableFloat {
        self.float.get_or_insert(TableFloat { v_rel: Anchor::Margin, overlap: true, ..Default::default() })
    }

    /// Default cell margins, points: none on a side the row does not name, as in Word.
    fn margins(&self) -> [f32; 4] {
        std::array::from_fn(|i| {
            let v = self.pad[i].or(self.gaph.filter(|_| i % 2 == 1)).unwrap_or(0);
            (v as f32 / 20.0).clamp(0.0, 1584.0)
        })
    }
}

/// Page size and margins in twips (`\paperw`, `\margl`… and their `…sxn` section forms).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct PageGeom {
    w: Option<i32>,
    h: Option<i32>,
    left: Option<i32>,
    right: Option<i32>,
    top: Option<i32>,
    bottom: Option<i32>,
    header: Option<i32>,
    footer: Option<i32>,
    landscape: bool,
}

impl PageGeom {
    /// The section properties these give, Word's defaults where the file names none.
    fn section(&self) -> wordcraft_doc::SectionProps {
        let mut s = wordcraft_doc::SectionProps::default();
        // Twips to points, ignoring nonsense (zero, negative, or beyond Word's 22").
        let pt = |v: Option<i32>, lo: f32, hi: f32| v.map(|t| t as f32 / 20.0).filter(|v| v.is_finite() && (lo..=hi).contains(v));
        if let Some(w) = pt(self.w, 72.0, 1584.0) {
            s.page_w = w;
        }
        if let Some(h) = pt(self.h, 72.0, 1584.0) {
            s.page_h = h;
        }
        if self.landscape && s.page_w < s.page_h {
            std::mem::swap(&mut s.page_w, &mut s.page_h);
        }
        s.landscape = s.page_w > s.page_h;
        for (v, f) in [
            (self.left, &mut s.margin_left),
            (self.right, &mut s.margin_right),
            (self.top, &mut s.margin_top),
            (self.bottom, &mut s.margin_bottom),
            (self.header, &mut s.header),
            (self.footer, &mut s.footer),
        ] {
            if let Some(v) = pt(v, 0.0, 720.0) {
                *f = v;
            }
        }
        // Margins that leave no room for text fall back to Word's.
        let d = wordcraft_doc::SectionProps::default();
        if s.page_w - s.margin_left - s.margin_right < 72.0 {
            (s.margin_left, s.margin_right) = (d.margin_left, d.margin_right);
        }
        if s.page_h - s.margin_top - s.margin_bottom < 72.0 {
            (s.margin_top, s.margin_bottom) = (d.margin_top, d.margin_bottom);
        }
        s
    }
}

/// Section formatting (`\sectd` resets it): the section's page words (`\pgwsxn`…, over the
/// document's `\paperw`…), its break, columns, page numbering and title page.
#[derive(Clone, Debug, Default)]
struct SecFmt {
    page: PageGeom,
    start: wordcraft_doc::section::SectionStart,
    cols: Option<i32>,
    colsx: Option<i32>,
    linebetcol: bool,
    pgn_restart: bool,
    pgn_start: Option<i32>,
    pgn_fmt: wordcraft_doc::section::NumFormat,
    title_page: bool,
}

impl SecFmt {
    /// The section's properties over the document's page (`doc`); headers and footers unset.
    fn props(&self, doc: &PageGeom) -> wordcraft_doc::SectionProps {
        let p = &self.page;
        let page = PageGeom {
            w: p.w.or(doc.w),
            h: p.h.or(doc.h),
            left: p.left.or(doc.left),
            right: p.right.or(doc.right),
            top: p.top.or(doc.top),
            bottom: p.bottom.or(doc.bottom),
            header: p.header.or(doc.header),
            footer: p.footer.or(doc.footer),
            // A section that gives its own page size or orientation has its own orientation;
            // the document's `\landscape` only applies to sections that give neither.
            landscape: if p.w.is_some() || p.h.is_some() || p.landscape { p.landscape } else { doc.landscape },
        };
        let mut s = page.section();
        s.start = self.start;
        if let Some(n) = self.cols {
            s.columns.count = n.clamp(1, 45) as u32;
        }
        if let Some(x) = self.colsx {
            s.columns.space = (x as f32 / 20.0).clamp(0.0, 1584.0);
        }
        s.columns.separator = self.linebetcol;
        if self.pgn_restart {
            s.page_num_start = Some(self.pgn_start.unwrap_or(1).clamp(0, 32_767) as u32);
        }
        s.page_num_format = self.pgn_fmt;
        s.title_page = self.title_page;
        s
    }
}

#[derive(Default)]
struct Reader {
    st: St,
    stack: Vec<St>,
    overflow: usize,
    fonts: HashMap<i32, String>,
    font_cur: i32,
    font_name: String,
    /// Code pages of the fonts whose charset names one (`\fcharset204` → 1251).
    font_cps: HashMap<i32, u16>,
    font_cp_cur: Option<u16>,
    /// The document's code page (`\ansicpg`); 0 until it names one (Windows-1252 then).
    ansicpg: u16,
    /// The default font (`\deff`), whose charset applies before any `\f`.
    deff: i32,
    /// The document's page (`\paperw`, `\margl`…) and the current section's formatting.
    page: PageGeom,
    sec: SecFmt,
    /// The headers and footers of each section ended so far (`\sect`); `hf_parts` holds the
    /// current section's.
    section_parts: Vec<Vec<(HeaderFooter, Vec<FBlock>)>>,
    /// The header or footer being read: the group depth it started at, which one, and the
    /// body's output, put back when the group closes.
    hf: Option<(usize, HeaderFooter, Box<Output>)>,
    /// The current section's headers and footers, in order.
    hf_parts: Vec<(HeaderFooter, Vec<FBlock>)>,
    note: Option<NoteSt>,
    /// The drawings being read, the innermost last.
    shapes: Vec<ShapeSt>,
    /// A `\chftn` was read for the note that comes next.
    numbered: bool,
    /// The number of the page field being read is in the text.
    page_done: bool,
    /// `\facingp`: headers of even pages count.
    facing: bool,
    /// `\widowctrl`: widow control where a paragraph doesn't say.
    widow: bool,
    /// `\htmautsp`: of two paragraphs' spaces that meet, the larger one counts, not the sum.
    html_spacing: bool,
    atn_text: String,
    /// What is known of the comment whose text comes next.
    comment: model::Comment,
    comment_ids: HashMap<String, u32>,
    comments: std::collections::BTreeMap<u32, model::Comment>,
    /// The cell border side being described (`\clbrdrt`, `l`, `b`, `r`): its line style, width
    /// and colour follow.
    cell_side: Option<char>,
    /// Each table row's cell right edges (`\cellx`, twips), for the table's column grid.
    table_rights: Vec<Vec<i32>>,
    colors: Vec<Option<Rgb>>,
    color_cur: (u8, u8, u8, bool),
    styles: HashMap<i32, String>,
    /// Each style's own character formatting, as its `\stylesheet` entry writes it.
    style_defs: HashMap<i32, StyleDef>,
    style_cur: i32,
    style_name: String,
    style_def_cur: StyleDef,
    meta: Meta,
    info_text: String,
    // Lists: list id → levels; the levels being read, and the text of the last one.
    lists: BTreeMap<i32, Vec<Level>>,
    list_cur: Vec<Level>,
    level_text: String,
    /// List overrides by `\ls` number, and the one being read: its place and whether it has a start.
    overrides: BTreeMap<i32, ListOver>,
    over_cur: ListOver,
    over_at: Option<u8>,
    over_start: bool,
    fields: Vec<String>,
    // Picture being read.
    pict_depth: Option<usize>,
    pict_hex: Vec<u8>,
    pict_half: Option<u8>,
    pict_kind: u8,
    /// It only holds the place of the drawing before it, which is in line with the text.
    pict_stand_in: bool,
    pict_w: Option<f32>,
    /// What is cut off at the left, top, right and bottom, points before the scaling.
    pict_crop: [f32; 4],
    pict_h: Option<f32>,
    pict_sx: f32,
    pict_sy: f32,
    bkmk: Option<(usize, String)>,
    /// Authors of tracked changes (`\revtbl`), and the entry being read.
    rev_authors: Vec<String>,
    rev_name: String,
    skip_chars: usize,
    pending_high: Option<u16>,
    // Output.
    body: Vec<FBlock>,
    para: Para,
    para_has: bool,
    table: Vec<Vec<Cell>>,
    row: Vec<Cell>,
    cell: Vec<FBlock>,
    defs: Vec<CellDef>,
    def_cur: CellDef,
    row_header: bool,
    created: Option<(u32, u32, u32, u32, u32)>,
    in_creatim: bool,
    rule_pending: bool,
    /// The row's own formatting, and that of each row of the table.
    row_fmt: RowFmt,
    table_fmts: Vec<RowFmt>,
    /// The tables the one being read is in a cell of, outermost first.
    outer: Vec<Output>,
    /// The style (`\s`) that first gave each paragraph kind.
    kind_styles: Vec<(Kind, i32)>,
    info_depth: Option<usize>,
}

impl Reader {
    fn depth(&self) -> usize {
        self.stack.len()
    }

    /// Set the output aside (a header or footer starts) or put it back (it ended), returning the
    /// other one.
    fn swap_output(&mut self, mut o: Output) -> Output {
        std::mem::swap(&mut o.body, &mut self.body);
        std::mem::swap(&mut o.para, &mut self.para);
        std::mem::swap(&mut o.para_has, &mut self.para_has);
        std::mem::swap(&mut o.table, &mut self.table);
        std::mem::swap(&mut o.row, &mut self.row);
        std::mem::swap(&mut o.cell, &mut self.cell);
        std::mem::swap(&mut o.defs, &mut self.defs);
        std::mem::swap(&mut o.def_cur, &mut self.def_cur);
        std::mem::swap(&mut o.row_header, &mut self.row_header);
        std::mem::swap(&mut o.rule_pending, &mut self.rule_pending);
        std::mem::swap(&mut o.table_rights, &mut self.table_rights);
        std::mem::swap(&mut o.row_fmt, &mut self.row_fmt);
        std::mem::swap(&mut o.table_fmts, &mut self.table_fmts);
        std::mem::swap(&mut o.outer, &mut self.outer);
        o
    }

    /// The border of the cell side being described, else of the paragraph side.
    fn cell_border_slot(&mut self) -> Option<&mut Option<wordcraft_doc::props::Border>> {
        let (b, side) = match self.cell_side {
            Some(c) => (&mut self.def_cur.borders, c),
            None => (&mut self.st.borders, self.st.border_side?),
        };
        match side {
            't' => Some(&mut b.top),
            'l' => Some(&mut b.left),
            'b' => Some(&mut b.bottom),
            'r' => Some(&mut b.right),
            _ => None,
        }
    }

    /// A number worked out where it stands, formatted as the text at it.
    fn auto(&mut self, a: Auto) {
        self.para.inlines.push(Inline::Auto(a, self.st.fmt.clone()));
        self.para_has = true;
    }

    /// The text of a note or comment starts: read it into an output of its own.
    fn start_note(&mut self, comment: bool) {
        let body = Box::new(self.swap_output(Output::default()));
        self.note = Some(NoteSt { depth: self.depth(), comment, endnote: false, body, reference: None });
        self.st.intbl = false;
        self.st.page = None;
    }

    fn start_shape(&mut self, group: bool) {
        self.shapes.push(ShapeSt { depth: self.depth(), group, ..Default::default() });
        self.st.dest = Dest::Shape;
    }

    /// `\shptxt`: the drawing's text is read into an output of its own.
    fn start_shape_text(&mut self) {
        let out = Box::new(self.swap_output(Output::default()));
        let depth = self.depth();
        if let Some(s) = self.shapes.last_mut() {
            s.held = Some((depth, out));
        }
        self.st = St { dest: Dest::Body, uc: self.st.uc, ..Default::default() };
    }

    fn end_shape_text(&mut self) {
        let Some((_, out)) = self.shapes.last_mut().and_then(|s| s.held.take()) else { return };
        if self.para_has || !self.para.inlines.is_empty() {
            self.end_para(false);
        }
        self.close_table();
        let blocks = self.swap_output(*out).body;
        if let Some(s) = self.shapes.last_mut() {
            s.text = Some(blocks);
        }
    }

    /// The innermost drawing ends: it goes into the group it is in, or into the paragraph.
    fn end_shape(&mut self) {
        self.end_shape_text();
        let Some(s) = self.shapes.pop() else { return };
        if s.of_pict {
            self.pict_stand_in = s.on("fPseudoInline", false);
            return;
        }
        // A group with no text open is what this one is a member of.
        let group = self.shapes.last_mut().filter(|p| p.held.is_none());
        let Some((x, y, d)) = s.finish(group.is_some()) else { return };
        match group {
            Some(p) if p.children.len() < wordcraft_doc::para::MAX_GROUP_CHILDREN => p.children.push((x, y, d)),
            Some(_) => {}
            None => {
                self.para.inlines.push(Inline::Drawing(Box::new(d)));
                self.para_has = true;
            }
        }
    }

    fn end_note(&mut self) {
        let Some(n) = self.note.take() else { return };
        if self.para_has || !self.para.inlines.is_empty() {
            self.end_para(false);
        }
        self.close_table();
        let blocks = self.swap_output(*n.body).body;
        self.para_has = true;
        if n.comment {
            let c = model::Comment { blocks, ..std::mem::take(&mut self.comment) };
            let id = match n.reference {
                Some(id) => id,
                // No range: a comment on this point.
                None => {
                    let id = self.comment_id(format!(" {}", self.comment_ids.len()));
                    self.para.inlines.push(Inline::CommentStart(id));
                    id
                }
            };
            if self.comments.len() < MAX_COMMENTS {
                self.comments.entry(id).or_insert(c);
            }
            return;
        }
        // Without `\chftn` the text before the note is its mark.
        let mut mark = String::new();
        if !std::mem::take(&mut self.numbered)
            && let Some(Inline::Text(t, f)) = self.para.inlines.last()
            && f.sup
            && t.chars().count() <= 10
        {
            mark.clone_from(t);
            self.para.inlines.pop();
        }
        let f = Fmt { sup: true, sub: false, ..self.st.fmt.clone() };
        self.para.inlines.push(Inline::Note(Box::new(model::Note { endnote: n.endnote, mark, blocks }), f));
    }

    /// Our id of the comment the file calls `name`.
    fn comment_id(&mut self, name: String) -> u32 {
        let next = self.comment_ids.len() as u32 + 1;
        *self.comment_ids.entry(name).or_insert(next)
    }

    /// The text of a comment's `\atrfstart`… group.
    fn comment_info(&mut self, kind: u8, t: String) {
        match kind {
            0 | 1 if self.note.is_none() && self.hf.is_none() && self.comment_ids.len() < MAX_COMMENTS => {
                let id = self.comment_id(t);
                self.para.inlines.push(if kind == 0 { Inline::CommentStart(id) } else { Inline::CommentEnd(id) });
            }
            2 => self.comment.initials = t,
            3 => self.comment.author = t,
            4 => self.comment.date = t.parse::<i64>().ok().and_then(|d| dttm_to_iso(d as u32)).unwrap_or_default(),
            5 if self.comment_ids.contains_key(&t) => {
                let id = self.comment_id(t);
                if let Some(n) = &mut self.note {
                    n.reference = Some(id);
                }
            }
            _ => {}
        }
    }

    /// A header or footer group starts: read it into an output of its own.
    fn start_header_footer(&mut self, which: HeaderFooter) {
        let body = self.swap_output(Output::default());
        self.hf = Some((self.depth(), which, Box::new(body)));
        self.st.intbl = false;
    }

    /// The header or footer group closed: keep what it held and go back to the body.
    fn end_header_footer(&mut self) {
        let Some((_, which, body)) = self.hf.take() else { return };
        if self.para_has || !self.para.inlines.is_empty() {
            self.end_para(false);
        }
        self.close_table();
        let part = self.swap_output(*body);
        // A section names each one once; a repeat replaces it.
        self.hf_parts.retain(|(w, _)| *w != which);
        if self.hf_parts.len() < 16 {
            self.hf_parts.push((which, part.body));
        }
    }

    /// `\sect`: end the paragraph, and with it the section, which takes its formatting and the
    /// headers and footers read since the last break. Inside a header, footer or table, and past
    /// [`MAX_SECTIONS`], it only ends the paragraph.
    fn end_section(&mut self) {
        self.end_para_mark();
        if self.hf.is_some() || self.note.is_some() || !self.shapes.is_empty() || self.st.intbl || self.section_parts.len() + 1 >= MAX_SECTIONS {
            return;
        }
        let props = self.sec.props(&self.page);
        if let Some(FBlock::Para(p)) = self.body.last_mut() {
            p.section = Some(Box::new(props));
            self.section_parts.push(std::mem::take(&mut self.hf_parts));
        }
    }

    /// A section formatting word: applied to the current section, unless it's inside a header
    /// or footer (whose `\sectd` isn't the body's). False when `w` isn't one.
    fn section_word(&mut self, w: &str, p: Option<i32>) -> bool {
        use wordcraft_doc::section::{NumFormat, SectionStart};
        let on = p != Some(0);
        let pv = p.unwrap_or(0);
        // Inside a header or footer the word is read into a scratch copy and dropped.
        let mut scratch;
        let sec = if self.hf.is_some() || self.note.is_some() || !self.shapes.is_empty() {
            scratch = self.sec.clone();
            &mut scratch
        } else {
            &mut self.sec
        };
        match w {
            "sectd" => *sec = SecFmt::default(),
            "titlepg" => sec.title_page = on,
            "pgwsxn" => sec.page.w = Some(pv),
            "pghsxn" => sec.page.h = Some(pv),
            "marglsxn" => sec.page.left = Some(pv),
            "margrsxn" => sec.page.right = Some(pv),
            "margtsxn" => sec.page.top = Some(pv),
            "margbsxn" => sec.page.bottom = Some(pv),
            "headery" => sec.page.header = Some(pv),
            "footery" => sec.page.footer = Some(pv),
            "lndscpsxn" => sec.page.landscape = on,
            "sbknone" => sec.start = SectionStart::Continuous,
            "sbkcol" => sec.start = SectionStart::NextColumn,
            "sbkpage" => sec.start = SectionStart::NextPage,
            "sbkeven" => sec.start = SectionStart::EvenPage,
            "sbkodd" => sec.start = SectionStart::OddPage,
            "cols" => sec.cols = Some(pv),
            "colsx" => sec.colsx = Some(pv),
            "linebetcol" => sec.linebetcol = on,
            "pgnrestart" => sec.pgn_restart = true,
            "pgncont" => sec.pgn_restart = false,
            "pgnstarts" => sec.pgn_start = Some(pv),
            "pgndec" => sec.pgn_fmt = NumFormat::Decimal,
            "pgnucrm" => sec.pgn_fmt = NumFormat::UpperRoman,
            "pgnlcrm" => sec.pgn_fmt = NumFormat::LowerRoman,
            "pgnucltr" => sec.pgn_fmt = NumFormat::UpperLetter,
            "pgnlcltr" => sec.pgn_fmt = NumFormat::LowerLetter,
            _ => return false,
        }
        true
    }

    fn open(&mut self) {
        self.skip_chars = 0;
        if self.stack.len() >= MAX_GROUPS {
            self.overflow += 1;
            return;
        }
        self.stack.push(self.st.clone());
    }

    fn close(&mut self) {
        self.skip_chars = 0;
        if self.overflow > 0 {
            self.overflow -= 1;
            return;
        }
        let closing = self.st.dest;
        // Destination-level commits.
        match closing {
            Dest::FontTbl if !self.font_name.is_empty() => self.commit_font(),
            Dest::StyleSheet if !self.style_name.is_empty() => self.commit_style(),
            Dest::RevTbl if !self.rev_name.trim().is_empty() => self.commit_author(),
            Dest::LevelText => self.commit_level_text(),
            Dest::Info(k) => {
                let t = std::mem::take(&mut self.info_text).trim().to_string();
                match k {
                    1 => self.meta.title = t,
                    2 => self.meta.author = t,
                    3 => self.meta.subject = t,
                    4 => self.meta.keywords = t,
                    5 => self.meta.description = t,
                    _ => {}
                }
                self.in_creatim = false;
            }
            _ => {}
        }
        let Some(mut prev) = self.stack.pop() else { return };
        // The end of old formatting read in the body: the formatting it holds is the change's
        // old formatting (nested old-formatting groups only change their parent's copy).
        if let Dest::OldProps(para) = closing
            && prev.dest == Dest::Body
        {
            if para {
                prev.chg_p.old = Some(Box::new(self.para_props(&self.st)));
            } else {
                prev.chg_c.old = Some(Box::new(std::mem::take(&mut self.st.old_words)));
                if let Some(a) = self.st.old_rev.0 {
                    prev.chg_c.auth = a;
                }
                if let Some(d) = self.st.old_rev.1 {
                    prev.chg_c.date = d;
                }
            }
        }
        if self.pict_depth.is_some_and(|d| self.depth() < d) {
            self.pict_depth = None;
            self.finish_pict(prev.dest == Dest::ShapeValue);
        }
        if let Some((d, _)) = &self.bkmk
            && self.depth() < *d
            && let Some((_, name)) = self.bkmk.take()
        {
            let name = name.trim().to_string();
            if !name.is_empty() {
                self.para.inlines.push(Inline::Anchor(name));
                self.para_has = true;
            }
        }
        if let Dest::Atn(k) = closing {
            let t = std::mem::take(&mut self.atn_text).trim().to_string();
            self.comment_info(k, t);
        }
        if closing == Dest::ShapeValue
            && prev.dest != Dest::ShapeValue
            && let Some(s) = self.shapes.last_mut()
            && s.props.len() < MAX_SHAPE_PROPS
        {
            s.props.insert(s.name.clone(), std::mem::take(&mut s.value));
        }
        self.st = prev;
        let depth = self.depth();
        if self.shapes.last().and_then(|s| s.held.as_ref()).is_some_and(|(d, _)| depth < *d) {
            self.end_shape_text();
        }
        if self.shapes.last().is_some_and(|s| depth < s.depth) {
            self.end_shape();
        }
        if self.note.as_ref().is_some_and(|n| self.depth() < n.depth) {
            self.end_note();
        }
        if self.hf.as_ref().is_some_and(|(d, _, _)| self.depth() < *d) {
            self.end_header_footer();
        }
    }

    /// `\leveltext`: its length, then the text, where characters 0 to 8 stand for a level's number.
    fn commit_level_text(&mut self) {
        let read = std::mem::take(&mut self.level_text);
        let mut chars = read.chars();
        let mut left = chars.next().map_or(0, |c| c as usize);
        let Some(level) = self.list_cur.last_mut() else { return };
        level.text.clear();
        for c in chars {
            if left < c.len_utf16() {
                break;
            }
            left -= c.len_utf16();
            match c as u32 {
                k @ 0..=8 => level.text.push_str(&format!("%{}", k + 1)),
                _ => level.text.push(c),
            }
        }
    }

    /// A word of a `\listlevel`.
    fn level_word(&mut self, w: &str, pv: i32, on: bool) {
        let font = self.fonts.get(&pv).cloned();
        let color = self.color(pv);
        let pt = |v: i32| (v as f32 / 20.0).clamp(-1584.0, 1584.0);
        let Some(l) = self.list_cur.last_mut() else { return };
        match w {
            "levelnfc" | "levelnfcn" => {
                l.format = match pv {
                    255 => NumFormat::None,
                    v => usize::try_from(v).ok().filter(|v| *v <= 0x27).and_then(|v| NumFormat::ALL.get(v).copied()).unwrap_or_default(),
                }
            }
            "leveljc" | "leveljcn" => {
                l.align = match pv {
                    1 => Align::Center,
                    2 => Align::Right,
                    _ => Align::Left,
                }
            }
            "levelfollow" => {
                l.suffix = match pv {
                    1 => LevelSuffix::Space,
                    2 => LevelSuffix::Nothing,
                    _ => LevelSuffix::Tab,
                }
            }
            "levelstartat" => l.start = pv.clamp(0, 32_767) as u32,
            "levelnorestart" => l.restart = !on,
            "levellegal" => l.legal = on,
            "fi" => l.hanging = -pt(pv),
            "li" | "lin" => l.indent = pt(pv),
            "tx" => l.tab = Some(pt(pv)),
            "b" => l.chr.bold = Some(on),
            "i" => l.chr.italic = Some(on),
            "fs" => l.chr.size = (pv > 0).then(|| (pv as f32 / 2.0).clamp(1.0, 1638.0)),
            "cf" => l.chr.color = color.map(wordcraft_doc::TextColor::Rgb),
            "f" => l.chr.font = font,
            _ => {}
        }
    }

    /// End an override's level: the definition it has is that level's.
    fn end_over_level(&mut self) {
        self.over_start = false;
        if let (Some(l), Some(k)) = (self.list_cur.pop(), self.over_at.filter(|k| *k < 9)) {
            self.over_cur.levels.push((k, l));
        }
    }

    /// The file's lists: a `\list` is a definition, an override a list of it.
    fn numbering(&self) -> Numbering {
        let level = |l: &Level| {
            let mut l = l.clone();
            // A symbol font's characters are at U+F000.
            if l.format == NumFormat::Bullet && l.chr.font.as_deref().is_some_and(|f| matches!(f, "Symbol" | "Wingdings")) {
                l.text =
                    l.text.chars().map(|c| char::from_u32(c as u32 + 0xF000).filter(|_| (0x20..0x100).contains(&(c as u32))).unwrap_or(c)).collect();
            }
            l
        };
        let ids: Vec<i32> = self.lists.keys().copied().collect();
        Numbering {
            abstracts: self
                .lists
                .values()
                .enumerate()
                .map(|(i, ls)| AbstractNum { id: i as u32, levels: ls.iter().map(level).collect(), ..Default::default() })
                .collect(),
            nums: self
                .overrides
                .iter()
                .filter_map(|(ls, o)| {
                    Some(Num {
                        id: u32::try_from(*ls).ok().filter(|n| *n > 0)?,
                        abstract_id: ids.binary_search(&o.list).ok()? as u32,
                        start_overrides: o.starts.clone(),
                        level_overrides: o.levels.iter().map(|(k, l)| (*k, level(l))).collect(),
                    })
                })
                .collect(),
        }
    }

    fn commit_author(&mut self) {
        let name = std::mem::take(&mut self.rev_name).trim().to_string();
        if self.rev_authors.len() < MAX_REV_AUTHORS {
            self.rev_authors.push(name);
        }
    }

    /// The tracked-change mark for `\revtbl` author index `i` and DTTM `dttm`; an index outside
    /// the table is "Unknown".
    fn rev_mark(&self, i: i32, dttm: u32) -> model::RevMark {
        let author = usize::try_from(i).ok().and_then(|i| self.rev_authors.get(i)).cloned().unwrap_or_else(|| "Unknown".to_string());
        model::RevMark { author, date: dttm_to_iso(dttm).unwrap_or_default(), id: None }
    }

    fn commit_font(&mut self) {
        let name = std::mem::take(&mut self.font_name).trim().trim_end_matches(';').trim().to_string();
        if !name.is_empty() && self.fonts.len() < 4096 {
            self.fonts.insert(self.font_cur, name);
            if let Some(cp) = self.font_cp_cur.take() {
                self.font_cps.insert(self.font_cur, cp);
            }
        }
    }

    /// A byte of 8-bit text (`\'hh` or raw) as a char, in the current font's code page, else the
    /// default font's, else the document's.
    fn byte_char(&self, b: u8) -> char {
        let cp = self.st.cp.or_else(|| self.font_cps.get(&self.deff).copied()).unwrap_or(if self.ansicpg == 0 { 1252 } else { self.ansicpg });
        wordcraft_doc::encoding::code_page_byte(cp, b)
    }

    fn commit_style(&mut self) {
        let name = std::mem::take(&mut self.style_name).trim().trim_end_matches(';').trim().to_string();
        let def = std::mem::take(&mut self.style_def_cur);
        if self.styles.len() < 4096 {
            self.styles.insert(self.style_cur, name);
            self.style_defs.insert(self.style_cur, def);
        }
        // The next entry is style 0 (Normal) unless it names a number.
        self.style_cur = 0;
    }

    /// The character formatting style `id` gives its runs in this file: its stylesheet entry's,
    /// then its `\sbasedon` ancestors' (a bounded walk: loops and missing ids end it).
    fn file_style(&self, id: i32) -> StyleDef {
        let mut out = StyleDef::default();
        let mut seen: Vec<i32> = Vec::new();
        let mut cur = Some(id);
        while let Some(i) = cur {
            if seen.len() >= 16 || seen.contains(&i) {
                break;
            }
            seen.push(i);
            let Some(d) = self.style_defs.get(&i) else { break };
            out.bold = out.bold.or(d.bold);
            out.italic = out.italic.or(d.italic);
            out.size = out.size.or(d.size);
            out.font = out.font.or(d.font);
            out.color = out.color.or(d.color);
            out.metrics = out.metrics.or(d.metrics);
            cur = d.based_on;
        }
        out
    }

    /// The formatting a paragraph of kind `kind` in style `id` gives its runs. A style whose
    /// entry and `\sbasedon` chain set no character formatting (a bare `{\s2 heading 2;}`) has
    /// WordCraft's own (`style_fmt`); otherwise what the chain doesn't set is RTF's default (not
    /// bold, not italic, 12 pt). The font alone falls back per property: WordCraft writes the code
    /// font on each code paragraph, not in its Code entry.
    fn style_base(&self, kind: Kind, id: i32) -> Fmt {
        let mut f = style_fmt(kind);
        let d = self.file_style(id);
        if d.is_set() {
            f.bold = d.bold.unwrap_or(false);
            f.italic = d.italic.unwrap_or(false);
            f.size = Some(d.size.unwrap_or(12.0));
            f.color = self.color(d.color.unwrap_or(0));
            f.metrics = d.metrics.or(Metrics::OFF);
        }
        // A font is matched the way `\f` sets a run's: a monospaced one is the code font.
        if let Some(name) = d.font.and_then(|i| self.fonts.get(&i)) {
            f.code = model::is_mono(name);
            f.font = (!f.code).then(|| name.clone());
        }
        f
    }

    /// Colour table entry `i` (0 and unknown = automatic).
    fn color(&self, i: i32) -> Option<Rgb> {
        self.colors.get(i.max(0) as usize).copied().flatten()
    }

    /// The document's default size and font: what style 0 (Normal) sets, else RTF's own (12 pt,
    /// the `\deff` font).
    fn normal(&self) -> (f32, Option<String>) {
        let d = self.style_defs.get(&0).copied().unwrap_or_default();
        let named = |i: i32| self.fonts.get(&i).filter(|n| !model::is_mono(n)).cloned();
        (d.size.unwrap_or(12.0), d.font.and_then(named).or_else(|| named(self.deff)))
    }

    /// `f`, as read, over what a paragraph of `kind` has from its style: the document's default
    /// font and size are left out, and RTF's own, which text without a size or font has, named
    /// where they differ.
    fn over_defaults(&self, kind: Kind, base: &Fmt, f: &mut Fmt) {
        let (size, font) = self.normal();
        let same = |a: &Option<String>, b: &Option<String>| match (a, b) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => false,
        };
        if matches!(kind, Kind::Normal | Kind::Rule) {
            match f.size {
                None if size != 12.0 => f.size = Some(12.0),
                Some(s) if s == size => f.size = None,
                _ => {}
            }
        }
        if f.font.is_none() && !f.code {
            let deff = self.fonts.get(&self.deff).filter(|n| !model::is_mono(n)).cloned();
            if font.is_some() && !same(&deff, &font) {
                f.font = deff;
            }
        }
        let style_font = base.font.clone().or(font);
        if !base.code && same(&f.font, &style_font) {
            f.font = None;
        }
        let metrics = if matches!(kind, Kind::Normal | Kind::Rule) { self.file_style(0).metrics.or(Metrics::OFF) } else { base.metrics };
        // Without a look of the file's the style is WordCraft's own.
        f.metrics = if metrics == Metrics::default() { f.metrics.over(Metrics::OFF) } else { f.metrics.or(Metrics::OFF).over(metrics) };
        if base.color.is_some() {
            f.color = if f.color == base.color { None } else { f.color.or(Some(Rgb(0, 0, 0))) };
        }
    }

    /// How the file's own styles look: the document defaults, and the style of each paragraph
    /// kind it uses, where the stylesheet says so.
    fn looks(&self) -> Looks {
        let (size, font) = self.normal();
        let pt = |v: Option<i32>| Some((v.unwrap_or(0) as f32 / 20.0).clamp(0.0, 1584.0));
        let of = |d: &StyleDef| Spacing { before: pt(d.before), after: pt(d.after), line: Some(line_spacing(d.sl, d.slmult)), ..Default::default() };
        let spacing = of(&self.style_defs.get(&0).copied().unwrap_or_default());
        let spacing = Spacing { widow: Some(self.widow), ..spacing };
        let normal = Look {
            fmt: Fmt { size: Some(size), font: font.clone(), metrics: self.file_style(0).metrics.or(Metrics::OFF), ..Default::default() },
            spacing,
            ..Default::default()
        };
        let mut all = vec![(Kind::Normal, normal)];
        for &(kind, id) in &self.kind_styles {
            let d = self.file_style(id);
            if !d.is_set() {
                continue;
            }
            let mut fmt = self.style_base(kind, id);
            if !fmt.code && fmt.font.is_none() {
                fmt.font.clone_from(&font);
            }
            let d = self.style_defs.get(&id).copied().unwrap_or_default();
            let spacing = Spacing { left: Some(0.0), right: Some(0.0), first: Some(0.0), contextual: Some(false), ..of(&d) };
            all.push((kind, Look { fmt, align: Some(Align::Left), spacing, keep_next: d.keepn }));
        }
        Looks(all)
    }

    /// The picture read: one of a drawing's properties (`shape`), or one in the text.
    fn finish_pict(&mut self, shape: bool) {
        if self.pict_half.take().is_some() {
            // Odd hex digit count: drop the dangling nibble.
        }
        let data = std::mem::take(&mut self.pict_hex);
        if self.pict_kind == 0 || self.pict_stand_in || data.is_empty() {
            return;
        }
        let sx = if self.pict_sx > 0.0 { self.pict_sx / 100.0 } else { 1.0 };
        let sy = if self.pict_sy > 0.0 { self.pict_sy / 100.0 } else { 1.0 };
        // The size is the whole picture's; what is cut off comes off it, before the scaling.
        let natural = if self.pict_crop == [0.0; 4] { None } else { model::natural_size(&data) };
        let (gw, gh) = (self.pict_w.or(natural.map(|n| n.0)), self.pict_h.or(natural.map(|n| n.1)));
        let [l, t, r, b] = self.pict_crop;
        let crop = match (gw, gh) {
            (Some(w), Some(h)) => model::sane_crop([l / w, t / h, r / w, b / h]),
            _ => [0.0; 4],
        };
        let w = gw.map(|v| v * sx * (1.0 - crop[0] - crop[2]));
        let h = gh.map(|v| v * sy * (1.0 - crop[1] - crop[3]));
        if let Some(mut img) = make_img(data, w, h, "") {
            img.crop = crop;
            if shape {
                if let Some(s) = self.shapes.last_mut().filter(|s| s.name == "pib") {
                    s.pict = Some(img);
                }
                return;
            }
            self.para.inlines.push(Inline::Image(img));
            self.para_has = true;
        }
    }

    fn text(&mut self, s: &str) {
        match self.st.dest {
            Dest::Body => {
                if self.st.hidden {
                    return;
                }
                let mut f = self.st.fmt.clone();
                let r = self.st.rev;
                if r.ins {
                    f.ins = Some(self.rev_mark(r.auth, r.dttm));
                }
                if r.del {
                    f.del = Some(self.rev_mark(r.authdel, r.dttmdel));
                }
                let c = &self.st.chg_c;
                if let Some(words) = c.old.clone() {
                    let mark = self.rev_mark(c.auth, c.date);
                    let old = self.old_fmt(&words);
                    f.fmt_change = Some(Box::new(model::FmtChange { mark, old }));
                }
                if let Some(a) = self.st.page {
                    if !std::mem::replace(&mut self.page_done, true) {
                        self.para.inlines.push(Inline::Auto(a, f));
                        self.para_has = true;
                    }
                    return;
                }
                self.para.push_text(s, &f);
                self.para_has = true;
            }
            Dest::FontTbl => {
                for c in s.chars() {
                    if c == ';' {
                        self.commit_font();
                    } else {
                        self.font_name.push(c);
                    }
                }
            }
            Dest::ColorTbl => {
                for c in s.chars() {
                    if c == ';' {
                        let (r, g, b, set) = self.color_cur;
                        if self.colors.len() < 4096 {
                            self.colors.push(if set { Some(Rgb(r, g, b)) } else { None });
                        }
                        self.color_cur = (0, 0, 0, false);
                    }
                }
            }
            Dest::StyleSheet => {
                for c in s.chars() {
                    if c == ';' {
                        self.commit_style();
                    } else {
                        self.style_name.push(c);
                    }
                }
            }
            Dest::Info(_) => self.info_text.push_str(s),
            Dest::Atn(_) => {
                if self.atn_text.len() < 256 {
                    self.atn_text.push_str(s);
                }
            }
            Dest::FldInst => {
                if let Some(f) = self.st.field.and_then(|i| self.fields.get_mut(i))
                    && f.len() < 4096
                {
                    f.push_str(s);
                }
            }
            Dest::Pict => {
                for b in s.bytes() {
                    let v = match b {
                        b'0'..=b'9' => b - b'0',
                        b'a'..=b'f' => b - b'a' + 10,
                        b'A'..=b'F' => b - b'A' + 10,
                        _ => continue,
                    };
                    match self.pict_half.take() {
                        Some(h) => {
                            if self.pict_hex.len() < MAX_PICT {
                                self.pict_hex.push((h << 4) | v);
                            }
                        }
                        None => self.pict_half = Some(v),
                    }
                }
            }
            Dest::Bookmark => {
                if let Some((_, n)) = &mut self.bkmk
                    && n.len() < 256
                {
                    n.push_str(s);
                }
            }
            Dest::LevelText => {
                if self.level_text.len() < 1024 {
                    self.level_text.push_str(s);
                }
            }
            Dest::RevTbl => {
                for c in s.chars() {
                    if c == ';' {
                        self.commit_author();
                    } else if self.rev_name.len() < 256 {
                        self.rev_name.push(c);
                    }
                }
            }
            Dest::ShapeName | Dest::ShapeValue => {
                if let Some(sh) = self.shapes.last_mut() {
                    let (to, most) = if self.st.dest == Dest::ShapeName { (&mut sh.name, 64) } else { (&mut sh.value, MAX_SHAPE_VALUE) };
                    if to.len() + s.len() <= most {
                        to.push_str(s);
                    }
                }
            }
            Dest::Skip | Dest::ListTable | Dest::ListOverride | Dest::OldProps(_) | Dest::Shape => {}
        }
    }

    /// The formatting before a tracked character change: the current run's, with the
    /// `\oldcprops` words applied (a `\plain` among them starts from none).
    fn old_fmt(&mut self, words: &[(String, Option<i32>)]) -> Fmt {
        let fmt = Fmt { link: None, ins: None, del: None, fmt_change: None, ..self.st.fmt.clone() };
        let saved = std::mem::replace(&mut self.st, St { dest: Dest::OldProps(false), fmt, ..Default::default() });
        for (w, p) in words {
            self.word(w, *p, false, false);
        }
        let old = std::mem::replace(&mut self.st, saved).fmt;
        Fmt { link: None, ..old }
    }

    fn ch(&mut self, c: char) {
        if self.skip_chars > 0 {
            self.skip_chars -= 1;
            return;
        }
        let mut buf = [0u8; 4];
        self.text(c.encode_utf8(&mut buf));
    }

    /// The paragraph kind `st`'s style names, if it names one.
    fn style_kind(&self, st: &St) -> Option<Kind> {
        let name = self.styles.get(&st.style).map(|s| s.to_ascii_lowercase()).unwrap_or_default();
        if let Some(n) = name.strip_prefix("heading").and_then(|r| r.trim().parse::<u8>().ok()) {
            return Some(Kind::Heading(n.clamp(1, 6)));
        }
        if st.style != 0 {
            match name.as_str() {
                "title" => return Some(Kind::Title),
                "quote" | "intense quote" => return Some(Kind::Quote),
                "code" | "html preformatted" | "plain text" => return Some(Kind::Code),
                _ => {}
            }
        }
        None
    }

    fn para_kind(&self, st: &St) -> Kind {
        if let Some(k) = self.style_kind(st) {
            return k;
        }
        if let Some(o) = st.outline.filter(|o| *o < 9) {
            return Kind::Heading((o + 1).min(6));
        }
        Kind::Normal
    }

    /// The paragraph formatting of `st` (kind, alignment, page break, spacing, borders, list).
    fn para_props(&self, st: &St) -> Para {
        let mut p = Para::new(self.para_kind(st));
        p.align = st.align;
        p.page_break = st.pagebb;
        p.spacing = spacing(st);
        p.tabs.clone_from(&st.tabs);
        p.keep_next = st.keepn;
        // A style of the file's own replaces ours: what the paragraph doesn't state is RTF's
        // default there, not the style's.
        let own = self.style_kind(st) == Some(p.kind) && self.file_style(st.style).is_set();
        if own || p.kind == Kind::Normal {
            let unset = Spacing { before: Some(0.0), after: Some(0.0), line: Some(LineSpacing::Multiple(1.0)), ..Default::default() };
            p.spacing = p.spacing.or(unset);
        }
        if own {
            p.align = p.align.or(Some(Align::Left));
            p.keep_next &= !self.style_defs.get(&st.style).is_some_and(|d| d.keepn);
        }
        p.borders = st.borders.any_visible().then_some(st.borders);
        if let Some(ls) = st.ls.filter(|ls| *ls != 0) {
            let lv = st.ilvl.min(8);
            let level = self.overrides.get(&ls).and_then(|o| self.lists.get(&o.list)).and_then(|l| l.get(lv as usize));
            p.list = Some(ListInfo {
                ordered: level.is_some_and(|l| !matches!(l.format, NumFormat::Bullet | NumFormat::None)),
                level: lv,
                start: 1,
                num: level.and_then(|_| u32::try_from(ls).ok()).unwrap_or(0),
            });
            // Our list style has no space between items; the file says so itself.
            p.spacing.contextual = p.spacing.contextual.or(Some(false));
        }
        p
    }

    /// `\par` (or `\sect`): end the paragraph, whose mark is tracked as inserted or deleted when the text
    /// at it is.
    fn end_para_mark(&mut self) {
        let r = self.st.rev;
        self.para.mark_ins = r.ins.then(|| Box::new(self.rev_mark(r.auth, r.dttm)));
        self.para.mark_del = r.del.then(|| Box::new(self.rev_mark(r.authdel, r.dttmdel)));
        self.end_para(false);
    }

    /// End the current paragraph (`\par`, `\cell`).
    fn end_para(&mut self, in_cell: bool) {
        let read = std::mem::take(&mut self.para);
        let props = self.para_props(&self.st);
        if self.style_kind(&self.st) == Some(props.kind) && !self.kind_styles.iter().any(|(k, _)| *k == props.kind) {
            self.kind_styles.push((props.kind, self.st.style));
        }
        let mut p = Para { inlines: read.inlines, mark_ins: read.mark_ins, mark_del: read.mark_del, ..props };
        if p.kind == Kind::Normal && p.inlines.is_empty() && self.rule_pending {
            p.kind = Kind::Rule;
        }
        self.rule_pending = false;
        let c = &self.st.chg_p;
        if let Some(old) = &c.old {
            p.fmt_change = Some(Box::new(model::FmtChange { mark: self.rev_mark(c.auth, c.date), old: (**old).clone() }));
        }
        // Headings, code, titles and quotes keep their style formatting implicit, in the text's
        // formatting and in the formatting before a tracked change alike. The style is the
        // file's when its name gave the kind (not an outline level on another style).
        let base = if self.style_kind(&self.st) == Some(p.kind) { self.style_base(p.kind, self.st.style) } else { style_fmt(p.kind) };
        for i in &mut p.inlines {
            if let Some(f) = i.fmt_mut() {
                drop_style_formatting(p.kind, &base, f);
                self.over_defaults(p.kind, &base, f);
                if let Some(c) = f.fmt_change.as_deref_mut() {
                    drop_style_formatting(p.kind, &base, &mut c.old);
                    self.over_defaults(p.kind, &base, &mut c.old);
                }
            }
        }
        let mut mark = Fmt { link: None, ..self.st.fmt.clone() };
        drop_style_formatting(p.kind, &base, &mut mark);
        self.over_defaults(p.kind, &base, &mut mark);
        p.mark = (mark != Fmt::default()).then(|| Box::new(mark));
        self.para_has = false;
        if self.st.intbl || in_cell {
            self.nest_to(usize::from(self.st.itap));
            self.cell.push(FBlock::Para(p));
        } else {
            self.close_table();
            self.body.push(FBlock::Para(p));
        }
    }

    fn end_cell(&mut self) {
        self.end_para(true);
        let blocks = std::mem::take(&mut self.cell);
        if self.row.len() < 63 {
            self.row.push(Cell { blocks, ..Default::default() });
        }
    }

    fn end_row(&mut self) {
        if self.para_has {
            self.end_cell();
        }
        let mut cells = std::mem::take(&mut self.row);
        let defs = self.defs.clone();
        let mut out: Vec<Cell> = Vec::new();
        let mut rights: Vec<i32> = Vec::new();
        for (i, mut c) in cells.drain(..).enumerate() {
            let d = defs.get(i).cloned().unwrap_or_default();
            // Edges are from the column's left edge, the row's own start included.
            let d = CellDef { right: d.right.saturating_sub(self.row_fmt.left), ..d };
            // A merged-in cell widens the cell it joins.
            if d.hmerge == 2
                && let Some(last) = rights.last_mut()
            {
                *last = d.right;
            } else {
                rights.push(d.right);
            }
            c.shading = d.shading;
            c.borders = d.borders.any_visible().then_some(d.borders);
            c.valign = d.valign;
            if d.pad.iter().any(Option::is_some) {
                let table = self.row_fmt.margins();
                c.margins = Some(std::array::from_fn(|i| d.pad[i].map_or(table[i], |v| (v as f32 / 20.0).clamp(0.0, 1584.0))));
            }
            c.header = self.row_header;
            match d.vmerge {
                1 => c.rowspan = 2,
                2 => c.covered = true,
                _ => {}
            }
            if d.hmerge == 2
                && let Some(prev) = out.last_mut()
            {
                prev.colspan = (prev.colspan + 1).min(63);
                continue;
            }
            out.push(c);
        }
        if !out.is_empty() && self.table.len() < wordcraft_doc::table::MAX_ROWS {
            rights.truncate(out.len());
            self.table.push(out);
            self.table_rights.push(rights);
            self.table_fmts.push(self.row_fmt);
        }
    }

    /// The next paragraph is in `level` tables, one in a cell of the other: start or end tables in
    /// cells until that is so.
    fn nest_to(&mut self, level: usize) {
        while self.outer.len() + 1 < level {
            let mut outer = std::mem::take(&mut self.outer);
            outer.push(self.swap_output(Output::default()));
            self.outer = outer;
        }
        while self.outer.len() + 1 > level.max(1) {
            let table = self.take_table();
            let mut outer = std::mem::take(&mut self.outer);
            let Some(around) = outer.pop() else { break };
            let inner = self.swap_output(around);
            self.outer = outer;
            self.cell.extend(table.map(FBlock::Table));
            if inner.para_has {
                (self.para, self.para_has) = (inner.para, true);
            }
        }
    }

    fn close_table(&mut self) {
        self.nest_to(1);
        if let Some(t) = self.take_table() {
            self.body.push(FBlock::Table(t));
        }
    }

    /// The table read, its last row ended.
    fn take_table(&mut self) -> Option<FTable> {
        if !self.row.is_empty() || !self.cell.is_empty() {
            if !self.cell.is_empty() {
                let blocks = std::mem::take(&mut self.cell);
                self.row.push(Cell { blocks, ..Default::default() });
            }
            self.end_row();
        }
        if self.table.is_empty() {
            return None;
        }
        let mut rows = std::mem::take(&mut self.table);
        let rights = std::mem::take(&mut self.table_rights);
        let widths = column_grid(&mut rows, &rights);
        let fmts = std::mem::take(&mut self.table_fmts);
        let first = fmts.first().copied().unwrap_or_default();
        let margins = first.margins();
        let start = first.ind.unwrap_or(first.left) as f32 / 20.0;
        let heights = fmts.iter().map(|f| (f.height != 0).then(|| ((f.height.unsigned_abs() as f32 / 20.0).min(1584.0), f.height < 0))).collect();
        // Word draws only the borders the cells name: no grid style, each cell its own.
        Some(FTable {
            rows,
            widths,
            borderless: true,
            indent: Some((start - margins[1]).clamp(-1584.0, 1584.0)),
            align: first.align,
            margins: Some(margins),
            heights,
            float: first.float,
            autofit: Some(first.autofit),
            ..Default::default()
        })
    }

    fn word(&mut self, w: &str, p: Option<i32>, starred: bool, first_in_group: bool) {
        let on = p != Some(0);
        let pv = p.unwrap_or(0);
        if self.st.dest == Dest::Skip && !(self.in_info() && matches!(w, "title" | "author" | "subject" | "keywords" | "doccomm" | "creatim")) {
            if self.in_creatim {
                let v = pv.clamp(0, 9999) as u32;
                let c = self.created.get_or_insert((0, 1, 1, 0, 0));
                match w {
                    "yr" => c.0 = v,
                    "mo" => c.1 = v,
                    "dy" => c.2 = v,
                    "hr" => c.3 = v,
                    "min" => c.4 = v,
                    _ => {}
                }
            }
            return;
        }
        // Destinations.
        let in_shape = self.st.dest == Dest::Shape;
        let dest = match w {
            "shp" | "shpgrp" if (self.st.dest == Dest::Body || in_shape) && self.shapes.len() < MAX_SHAPE_DEPTH => {
                self.start_shape(w == "shpgrp");
                return;
            }
            "shp" | "shpgrp" => Some(Dest::Skip),
            "picprop" if self.st.dest == Dest::Pict && self.shapes.len() < MAX_SHAPE_DEPTH => {
                self.start_shape(false);
                if let Some(s) = self.shapes.last_mut() {
                    s.of_pict = true;
                }
                return;
            }
            "shpinst" | "sp" if in_shape => return,
            "shptxt" if in_shape && self.shapes.last().is_some_and(|s| !s.group && s.text.is_none()) => {
                self.start_shape_text();
                return;
            }
            // The same again for older readers.
            "shprslt" | "shptxt" if in_shape => Some(Dest::Skip),
            "sn" | "sv" if in_shape => {
                if let Some(s) = self.shapes.last_mut() {
                    if w == "sn" { &mut s.name } else { &mut s.value }.clear();
                }
                Some(if w == "sn" { Dest::ShapeName } else { Dest::ShapeValue })
            }
            "fonttbl" => Some(Dest::FontTbl),
            "colortbl" => Some(Dest::ColorTbl),
            "stylesheet" => Some(Dest::StyleSheet),
            "info" => Some(Dest::Skip),
            "title" if self.st.dest == Dest::Skip && self.in_info() => Some(Dest::Info(1)),
            "author" if self.in_info() => Some(Dest::Info(2)),
            "subject" if self.in_info() => Some(Dest::Info(3)),
            "keywords" if self.in_info() => Some(Dest::Info(4)),
            "doccomm" if self.in_info() => Some(Dest::Info(5)),
            "listtable" => Some(Dest::ListTable),
            "leveltext" if matches!(self.st.dest, Dest::ListTable | Dest::ListOverride) => Some(Dest::LevelText),
            // For readers without tables in cells.
            "levelnumbers" | "listname" | "nonesttables" => Some(Dest::Skip),
            "revtbl" => Some(Dest::RevTbl),
            "oldcprops" => Some(Dest::OldProps(false)),
            "oldpprops" => Some(Dest::OldProps(true)),
            "listoverridetable" => Some(Dest::ListOverride),
            "fldinst" => Some(Dest::FldInst),
            "footnote" | "annotation" if self.st.dest == Dest::Body && self.hf.is_none() && self.note.is_none() => {
                self.start_note(w == "annotation");
                return;
            }
            "atrfstart" => Some(Dest::Atn(0)),
            "atrfend" => Some(Dest::Atn(1)),
            "atnid" => Some(Dest::Atn(2)),
            "atnauthor" => Some(Dest::Atn(3)),
            "atndate" => Some(Dest::Atn(4)),
            "atnref" => Some(Dest::Atn(5)),
            // Transparent wrapper: read the nested pict without changing the destination.
            "shppict" => return,
            "pict" => Some(Dest::Pict),
            "bkmkstart" => Some(Dest::Bookmark),
            "header" | "footer" | "headerl" | "headerr" | "headerf" | "footerl" | "footerr" | "footerf"
                if self.hf.is_none() && self.note.is_none() && self.st.dest == Dest::Body && !self.st.intbl =>
            {
                let footer = w.starts_with("footer");
                let pages = match w.strip_prefix(if footer { "footer" } else { "header" }) {
                    Some("f") => HfPages::First,
                    Some("l") => HfPages::Even,
                    _ => HfPages::Default,
                };
                self.start_header_footer(HeaderFooter { footer, pages });
                return;
            }
            "header" | "footer" | "headerl" | "headerr" | "headerf" | "footerl" | "footerr" | "footerf" | "footnote" | "annotation" | "pntext"
            | "listtext" | "object" | "nonshppict" | "xe" | "tc" | "txe" | "private" | "bkmkend" | "comment" | "shpinst" | "do" | "operator"
            | "company" | "manager" | "category" | "hlinkbase" | "revtime" | "printim" | "buptim" | "version" | "nofpages" | "nofwords"
            | "nofchars" | "edmins" | "vern" | "themedata" | "colorschememapping" | "latentstyles" | "datastore" | "xmlnstbl" | "rsidtbl"
            | "generator" | "mmathPr" | "pgdsctbl" | "filetbl" | "listpicture" | "userprops" | "docvar" | "objdata" | "fontemb" | "fontfile"
            | "panose" | "falt" | "mhtmltag" | "htmltag" | "pnseclvl" | "background" | "sp" | "pn" | "pgptbl" => Some(Dest::Skip),
            "creatim" if self.in_info() => {
                self.in_creatim = true;
                Some(Dest::Skip)
            }
            _ => None,
        };
        if let Some(d) = dest {
            match d {
                Dest::Bookmark => {
                    self.bkmk = Some((self.depth(), String::new()));
                }
                Dest::Pict => {
                    self.pict_depth = Some(self.depth());
                    self.pict_hex.clear();
                    self.pict_half = None;
                    self.pict_kind = 0;
                    self.pict_stand_in = false;
                    self.pict_w = None;
                    self.pict_h = None;
                    self.pict_crop = [0.0; 4];
                    self.pict_sx = 0.0;
                    self.pict_sy = 0.0;
                }
                Dest::FldInst if self.st.field.is_none() => self.start_field(),
                // Old character formatting holds the properties that changed (Word) or, after a
                // `\plain`, all of them; old paragraph formatting is complete from `\pard`.
                Dest::OldProps(false) => {
                    self.st.old_words.clear();
                    self.st.old_rev = (None, None);
                }
                Dest::OldProps(true) => self.word("pard", None, false, false),
                _ => {}
            }
            self.st.dest = d;
            return;
        }
        if starred && first_in_group {
            // Unknown ignorable destination.
            if !matches!(w, "fldinst" | "bkmkstart" | "nesttableprops") {
                self.st.dest = Dest::Skip;
                return;
            }
        }
        match self.st.dest {
            Dest::Shape => {
                if let Some(s) = self.shapes.last_mut() {
                    s.word(w, pv);
                }
                return;
            }
            Dest::ShapeName | Dest::ShapeValue if !matches!(w, "u" | "uc") => return,
            Dest::ShapeName | Dest::ShapeValue => {}
            Dest::Skip => {
                if self.in_creatim {
                    let v = pv.clamp(0, 9999) as u32;
                    let c = self.created.get_or_insert((0, 1, 1, 0, 0));
                    match w {
                        "yr" => c.0 = v,
                        "mo" => c.1 = v,
                        "dy" => c.2 = v,
                        "hr" => c.3 = v,
                        "min" => c.4 = v,
                        _ => {}
                    }
                }
                return;
            }
            // Font names take Unicode escapes (with fallback skipping) like the body.
            Dest::FontTbl if !matches!(w, "u" | "uc") => {
                match w {
                    "f" => {
                        self.font_cur = pv;
                        self.font_name.clear();
                        self.font_cp_cur = None;
                    }
                    "fcharset" => self.font_cp_cur = wordcraft_doc::encoding::charset_code_page(pv),
                    // A font's explicit code page (`\cpg1251`) wins over its charset.
                    "cpg" => {
                        if let Some(cp) = u16::try_from(pv).ok().filter(|cp| wordcraft_doc::encoding::is_byte_code_page(*cp)) {
                            self.font_cp_cur = Some(cp);
                        }
                    }
                    _ => {}
                }
                return;
            }
            Dest::FontTbl => {}
            Dest::ColorTbl => {
                let v = pv.clamp(0, 255) as u8;
                match w {
                    "red" => {
                        self.color_cur.0 = v;
                        self.color_cur.3 = true;
                    }
                    "green" => {
                        self.color_cur.1 = v;
                        self.color_cur.3 = true;
                    }
                    "blue" => {
                        self.color_cur.2 = v;
                        self.color_cur.3 = true;
                    }
                    _ => {}
                }
                return;
            }
            Dest::StyleSheet => {
                let d = &mut self.style_def_cur;
                match w {
                    "s" | "cs" | "ds" | "ts" => {
                        self.style_cur = if w == "s" { pv } else { -1 - pv.saturating_abs() };
                        self.style_name.clear();
                        *d = StyleDef::default();
                    }
                    "sbasedon" => d.based_on = Some(pv),
                    "b" => d.bold = Some(on),
                    "i" => d.italic = Some(on),
                    "fs" => d.size = (pv > 0).then(|| (pv as f32 / 2.0).clamp(1.0, 1638.0)),
                    "f" => d.font = Some(pv),
                    "cf" => d.color = Some(pv),
                    _ if read_metric(&mut d.metrics, w, p) => {}
                    "sb" => d.before = Some(pv),
                    "sa" => d.after = Some(pv),
                    "sl" => d.sl = pv,
                    "slmult" => d.slmult = on,
                    "keepn" => d.keepn = on,
                    _ => {}
                }
                return;
            }
            Dest::ListTable => {
                match w {
                    "list" => self.list_cur.clear(),
                    "listlevel" if self.list_cur.len() < 9 => self.list_cur.push(blank_level()),
                    "listid" if self.lists.len() < 4096 => {
                        self.lists.insert(pv, std::mem::take(&mut self.list_cur));
                    }
                    _ => self.level_word(w, pv, on),
                }
                return;
            }
            Dest::ListOverride => {
                match w {
                    "listoverride" => {
                        self.over_cur = ListOver::default();
                        self.over_at = None;
                        self.list_cur.clear();
                    }
                    "listid" => self.over_cur.list = pv,
                    "lfolevel" => {
                        self.end_over_level();
                        self.over_at = Some(self.over_at.map_or(0, |k| k.saturating_add(1)));
                    }
                    "listoverridestartat" => self.over_start = on,
                    "listlevel" if self.list_cur.is_empty() => self.list_cur.push(blank_level()),
                    "levelstartat" if self.over_start => {
                        if let Some(k) = self.over_at.filter(|k| *k < 9 && self.over_cur.starts.iter().all(|s| s.0 != *k)) {
                            self.over_cur.starts.push((k, pv.clamp(0, 32_767) as u32));
                        }
                        self.level_word(w, pv, on);
                    }
                    "ls" => {
                        self.end_over_level();
                        if self.overrides.len() < 4096 {
                            self.overrides.insert(pv, std::mem::take(&mut self.over_cur));
                        }
                    }
                    _ => self.level_word(w, pv, on),
                }
                return;
            }
            Dest::LevelText if !matches!(w, "u" | "uc") => return,
            Dest::LevelText => {}
            // Author names take Unicode escapes like the other text destinations.
            Dest::RevTbl if !matches!(w, "u" | "uc") => return,
            Dest::RevTbl => {}
            Dest::Pict => {
                match w {
                    "pngblip" => self.pict_kind = 1,
                    "jpegblip" => self.pict_kind = 2,
                    "emfblip" | "wmetafile" => self.pict_kind = 3,
                    "picwgoal" => self.pict_w = Some(pv.clamp(1, 31_680) as f32 / 20.0),
                    "pichgoal" => self.pict_h = Some(pv.clamp(1, 31_680) as f32 / 20.0),
                    "piccropl" | "piccropt" | "piccropr" | "piccropb" => {
                        let k = "ltrb".find(w.trim_start_matches("piccrop")).unwrap_or(0);
                        self.pict_crop[k] = pv.clamp(-3_168_000, 3_168_000) as f32 / 20.0;
                    }
                    "picscalex" => self.pict_sx = pv.clamp(1, 1000) as f32,
                    "picscaley" => self.pict_sy = pv.clamp(1, 1000) as f32,
                    _ => {}
                }
                return;
            }
            // Text destinations take Unicode escapes (with fallback skipping) like the body.
            Dest::Info(_) | Dest::FldInst | Dest::Bookmark | Dest::Atn(_) if !matches!(w, "u" | "uc") => return,
            Dest::Info(_) | Dest::FldInst | Dest::Bookmark | Dest::Atn(_) => {}
            // Who changed the formatting and when, inside the old formatting (as Word writes it).
            Dest::OldProps(false) if matches!(w, "crauth" | "crdate") => {
                if w == "crauth" {
                    self.st.old_rev.0 = Some(pv);
                } else {
                    self.st.old_rev.1 = Some(pv as u32);
                }
                return;
            }
            // Old formatting takes formatting words only: no text, structure or document state,
            // and no paragraph reset among the character formatting.
            Dest::OldProps(_) if !is_format_word(w) => return,
            Dest::OldProps(false) if w == "pard" => return,
            // Border words there would edit the cell definition being read, not the group's copy.
            Dest::OldProps(_) if self.cell_side.is_some() && w.starts_with("brdr") => return,
            Dest::OldProps(false) => {
                if is_char_format_word(w) && self.st.old_words.len() < MAX_OLD_WORDS {
                    self.st.old_words.push((w.to_string(), p));
                }
            }
            Dest::OldProps(true) | Dest::Body => {}
        }
        match w {
            "par" => self.end_para_mark(),
            "sect" => self.end_section(),
            "cell" => {
                self.st.itap = 1;
                self.end_cell();
            }
            "nestcell" => {
                self.st.itap = self.st.itap.max(2);
                self.end_cell();
            }
            "row" => {
                self.nest_to(1);
                self.end_row();
            }
            "nestrow" if !self.outer.is_empty() => self.end_row(),
            "line" => self.ch('\n'),
            "tab" => self.ch('\t'),
            "page" => self.ch('\u{000C}'),
            "emdash" => self.ch('—'),
            "endash" => self.ch('–'),
            "bullet" => self.ch('•'),
            "lquote" => self.ch('‘'),
            "rquote" => self.ch('’'),
            "ldblquote" => self.ch('“'),
            "rdblquote" => self.ch('”'),
            "emspace" => self.ch('\u{2003}'),
            "enspace" => self.ch('\u{2002}'),
            "qmspace" => self.ch('\u{2005}'),
            "zwj" => self.ch('\u{200D}'),
            "zwnj" => self.ch('\u{200C}'),
            "u" => {
                let u = (pv as i64).rem_euclid(65_536) as u16;
                if (0xD800..0xDC00).contains(&u) {
                    self.pending_high = Some(u);
                } else {
                    let c = match self.pending_high.take() {
                        Some(h) if (0xDC00..0xE000).contains(&u) => char::decode_utf16([h, u]).next().and_then(|r| r.ok()).unwrap_or('\u{FFFD}'),
                        _ => char::from_u32(u32::from(u)).unwrap_or('\u{FFFD}'),
                    };
                    self.ch(c);
                }
                self.skip_chars = self.st.uc;
            }
            "uc" => self.st.uc = pv.clamp(0, 8) as usize,
            "plain" => {
                self.st.fmt = Fmt { link: self.st.fmt.link.clone(), ..Default::default() };
                self.st.rev = RevSt::default();
                self.st.chg_c = FmtRevSt::default();
                self.st.hidden = false;
            }
            "pard" => {
                let field = self.st.field;
                // Revision marks are character formatting, which `\pard` leaves alone.
                let (dest, fmt, rev, uc, hidden) = (self.st.dest, self.st.fmt.clone(), self.st.rev, self.st.uc, self.st.hidden);
                let chg_c = std::mem::take(&mut self.st.chg_c);
                self.st = St { dest, fmt, rev, chg_c, uc, hidden, field, ..Default::default() };
            }
            "revised" => self.st.rev.ins = on,
            "deleted" => self.st.rev.del = on,
            "revauth" => self.st.rev.auth = pv,
            "revauthdel" => self.st.rev.authdel = pv,
            // DTTMs are 32-bit patterns, written signed or unsigned.
            "revdttm" => self.st.rev.dttm = pv as u32,
            "revdttmdel" => self.st.rev.dttmdel = pv as u32,
            "crauth" => self.st.chg_c.auth = pv,
            "crdate" => self.st.chg_c.date = pv as u32,
            "prauth" => self.st.chg_p.auth = pv,
            "prdate" => self.st.chg_p.date = pv as u32,
            _ if read_metric(&mut self.st.fmt.metrics, w, p) => {}
            "b" => self.st.fmt.bold = on,
            "i" => self.st.fmt.italic = on,
            "ul" | "uld" | "uldash" | "uldashd" | "uldashdd" | "uldb" | "ulth" | "ulw" | "ulwave" | "ulhwave" | "ulldash" | "ulthd" => {
                self.st.fmt.underline = on
            }
            "ulnone" => self.st.fmt.underline = false,
            "strike" | "striked" => self.st.fmt.strike = on,
            "super" => {
                self.st.fmt.sup = on;
                self.st.fmt.sub = false;
            }
            "sub" => {
                self.st.fmt.sub = on;
                self.st.fmt.sup = false;
            }
            "nosupersub" => {
                self.st.fmt.sup = false;
                self.st.fmt.sub = false;
            }
            "fs" => self.st.fmt.size = if pv > 0 { Some((pv as f32 / 2.0).clamp(1.0, 1638.0)) } else { None },
            "ansicpg" => {
                if let Some(cp) = u16::try_from(pv).ok().filter(|cp| wordcraft_doc::encoding::is_byte_code_page(*cp)) {
                    self.ansicpg = cp;
                }
            }
            // The Macintosh and IBM PC character sets: 8-bit text is Mac OS Roman, or DOS code
            // page 437 (`\pc`) or 850 (`\pca`) (#1653).
            "mac" if self.ansicpg == 0 => self.ansicpg = wordcraft_doc::encoding::MAC_ROMAN_CODE_PAGE,
            "pc" if self.ansicpg == 0 => self.ansicpg = 437,
            "pca" if self.ansicpg == 0 => self.ansicpg = 850,
            "deff" => self.deff = pv,
            "f" => {
                self.st.cp = self.font_cps.get(&pv).copied();
                let name = self.fonts.get(&pv).cloned();
                match name {
                    Some(n) if model::is_mono(&n) => {
                        self.st.fmt.code = true;
                        self.st.fmt.font = None;
                    }
                    Some(n) => {
                        self.st.fmt.code = false;
                        self.st.fmt.font = Some(n);
                    }
                    None => {}
                }
            }
            "cf" => self.st.fmt.color = self.colors.get(pv.max(0) as usize).copied().flatten(),
            "highlight" | "chcbpat" | "cb" => self.st.fmt.background = self.colors.get(pv.max(0) as usize).copied().flatten(),
            "v" => self.st.hidden = on,
            "ql" => self.st.align = Some(Align::Left),
            "qc" => self.st.align = Some(Align::Center),
            "qr" => self.st.align = Some(Align::Right),
            "qj" | "qd" => self.st.align = Some(Align::Justify),
            "s" => self.st.style = pv,
            "outlinelevel" => self.st.outline = Some(pv.clamp(0, 9) as u8),
            "pagebb" => self.st.pagebb = on,
            "intbl" => self.st.intbl = true,
            "itap" => self.st.itap = pv.clamp(0, model::MAX_DEPTH as i32) as u8,
            "ls" => self.st.ls = Some(pv),
            "ilvl" => self.st.ilvl = pv.clamp(0, 8) as u8,
            "brdrb" | "brdrt" | "brdrl" | "brdrr" if self.cell_side.is_none() => {
                if w == "brdrb" && self.st.dest == Dest::Body {
                    self.rule_pending = true;
                }
                self.st.border_side = w.chars().last();
            }
            "trleft" => self.row_fmt.left = pv.clamp(-31_680, 31_680),
            "tblind" => self.row_fmt.ind = Some(pv.clamp(-31_680, 31_680)),
            "tblindtype" if pv != 3 => self.row_fmt.ind = None,
            "trgaph" => self.row_fmt.gaph = Some(pv),
            "trpaddt" => self.row_fmt.pad[0] = Some(pv),
            "trpaddl" => self.row_fmt.pad[1] = Some(pv),
            "trpaddb" => self.row_fmt.pad[2] = Some(pv),
            "trpaddr" => self.row_fmt.pad[3] = Some(pv),
            "trrh" => self.row_fmt.height = pv.clamp(-31_680, 31_680),
            "trqc" => self.row_fmt.align = Some(Align::Center),
            "trqr" => self.row_fmt.align = Some(Align::Right),
            "trqj" | "trql" => self.row_fmt.align = None,
            "clpadl" => self.def_cur.pad[0] = Some(pv),
            "clpadt" => self.def_cur.pad[1] = Some(pv),
            "clpadb" => self.def_cur.pad[2] = Some(pv),
            "clpadr" => self.def_cur.pad[3] = Some(pv),
            "tphpg" => self.row_fmt.float().h_rel = Anchor::Page,
            "tphmrg" => self.row_fmt.float().h_rel = Anchor::Margin,
            "tphcol" => self.row_fmt.float().h_rel = Anchor::Column,
            "tpvpg" => self.row_fmt.float().v_rel = Anchor::Page,
            "tpvmrg" => self.row_fmt.float().v_rel = Anchor::Margin,
            "tpvpara" => self.row_fmt.float().v_rel = Anchor::Paragraph,
            "tposx" | "tposnegx" => self.row_fmt.float().x = twips_pt(pv),
            "tposy" | "tposnegy" => self.row_fmt.float().y = twips_pt(pv),
            "tposxl" => self.row_fmt.float().h_align = Some(FloatAlign::Start),
            "tposxc" => self.row_fmt.float().h_align = Some(FloatAlign::Center),
            "tposxr" => self.row_fmt.float().h_align = Some(FloatAlign::End),
            "tposxi" => self.row_fmt.float().h_align = Some(FloatAlign::Inside),
            "tposxo" => self.row_fmt.float().h_align = Some(FloatAlign::Outside),
            "tposyt" => self.row_fmt.float().v_align = Some(FloatAlign::Start),
            "tposyc" => self.row_fmt.float().v_align = Some(FloatAlign::Center),
            "tposyb" => self.row_fmt.float().v_align = Some(FloatAlign::End),
            "tposyin" => self.row_fmt.float().v_align = Some(FloatAlign::Inside),
            "tposyout" => self.row_fmt.float().v_align = Some(FloatAlign::Outside),
            "tdfrmtxtLeft" => self.row_fmt.float().dist[0] = twips_pt(pv).max(0.0),
            "tdfrmtxtTop" => self.row_fmt.float().dist[1] = twips_pt(pv).max(0.0),
            "tdfrmtxtRight" => self.row_fmt.float().dist[2] = twips_pt(pv).max(0.0),
            "tdfrmtxtBottom" => self.row_fmt.float().dist[3] = twips_pt(pv).max(0.0),
            "tabsnoovrlp" => self.row_fmt.float().overlap = !on,
            "clvertalc" => self.def_cur.valign = Some(VAlign::Center),
            "clvertalb" => self.def_cur.valign = Some(VAlign::Bottom),
            "trowd" => {
                self.row_fmt = RowFmt::default();
                self.defs.clear();
                self.def_cur = CellDef::default();
                self.row_header = false;
            }
            "trhdr" => self.row_header = true,
            "clvmgf" => self.def_cur.vmerge = 1,
            "clvmrg" => self.def_cur.vmerge = 2,
            "clmgf" => self.def_cur.hmerge = 1,
            "clmrg" => self.def_cur.hmerge = 2,
            "clcbpat" => self.def_cur.shading = self.colors.get(pv.max(0) as usize).copied().flatten(),
            "sb" => self.st.sb = Some(pv),
            "sa" => self.st.sa = Some(pv),
            "sl" => self.st.sl = pv,
            "slmult" => self.st.slmult = on,
            "li" | "lin" => self.st.li = Some(pv),
            "ri" | "rin" => self.st.ri = Some(pv),
            "fi" => self.st.fi = Some(pv),
            "contextualspace" => self.st.contextual = on,
            "keepn" => self.st.keepn = on,
            "keep" => self.st.keep = on,
            "widctlpar" => self.st.widow = Some(on),
            "nowidctlpar" => self.st.widow = Some(false),
            "widowctrl" => self.widow = on,
            "trautofit" => self.row_fmt.autofit = on,
            "tqc" => self.st.tab_next.0 = TabAlign::Center,
            "tqr" => self.st.tab_next.0 = TabAlign::Right,
            "tqdec" => self.st.tab_next.0 = TabAlign::Decimal,
            "tldot" => self.st.tab_next.1 = TabLeader::Dot,
            "tlmdot" => self.st.tab_next.1 = TabLeader::MiddleDot,
            "tlhyph" => self.st.tab_next.1 = TabLeader::Hyphen,
            "tlul" | "tlth" => self.st.tab_next.1 = TabLeader::Underscore,
            "tx" | "tb" => {
                let (align, leader) = std::mem::take(&mut self.st.tab_next);
                let align = if w == "tb" { TabAlign::Bar } else { align };
                if self.st.tabs.len() < 64 {
                    self.st.tabs.push(TabStop { pos: (pv as f32 / 20.0).clamp(-1584.0, 1584.0), align, leader });
                }
            }
            "clbrdrt" => self.cell_side = Some('t'),
            "clbrdrl" => self.cell_side = Some('l'),
            "clbrdrb" => self.cell_side = Some('b'),
            "clbrdrr" => self.cell_side = Some('r'),
            "brdrs" | "brdrth" | "brdrsh" | "brdrdb" | "brdrdot" | "brdrdash" | "brdrdashsm" | "brdrdashd" | "brdrdashdd" | "brdrhair"
            | "brdrtriple" | "brdrthtnsg" | "brdrtnthsg" | "brdrthtnmg" | "brdrtnthmg" | "brdrwavy" | "brdrwavydb" | "brdrnone" | "brdrnil"
            | "brdrtbl"
                if self.cell_side.is_some() || self.st.border_side.is_some() =>
            {
                use wordcraft_doc::props::{Border, BorderStyle};
                let style = match w {
                    "brdrnone" | "brdrnil" | "brdrtbl" => BorderStyle::None,
                    "brdrth" => BorderStyle::Thick,
                    "brdrdb" | "brdrthtnsg" | "brdrtnthsg" | "brdrthtnmg" | "brdrtnthmg" | "brdrwavydb" => BorderStyle::Double,
                    "brdrdot" => BorderStyle::Dotted,
                    "brdrdash" | "brdrdashsm" => BorderStyle::Dashed,
                    "brdrdashd" | "brdrdashdd" => BorderStyle::DotDash,
                    "brdrtriple" => BorderStyle::Triple,
                    "brdrwavy" => BorderStyle::Wave,
                    _ => BorderStyle::Single,
                };
                let b = (style != BorderStyle::None).then_some(Border { style, ..Border::single(0.5) });
                if let Some(slot) = self.cell_border_slot() {
                    *slot = b;
                }
            }
            "brdrw" if self.cell_side.is_some() || self.st.border_side.is_some() => {
                let width = (pv as f32 / 20.0).clamp(0.25, 6.0);
                if let Some(Some(b)) = self.cell_border_slot() {
                    b.width = width;
                }
            }
            "brdrcf" if self.cell_side.is_some() || self.st.border_side.is_some() => {
                let color = self.colors.get(pv.max(0) as usize).copied().flatten();
                if let Some(Some(b)) = self.cell_border_slot() {
                    b.color = color;
                }
            }
            "paperw" => self.page.w = Some(pv),
            "paperh" => self.page.h = Some(pv),
            "margl" => self.page.left = Some(pv),
            "margr" => self.page.right = Some(pv),
            "margt" => self.page.top = Some(pv),
            "margb" => self.page.bottom = Some(pv),
            "landscape" => self.page.landscape = on,
            _ if self.section_word(w, p) => {}
            "cellx" => {
                self.cell_side = None;
                let mut d = std::mem::take(&mut self.def_cur);
                d.right = pv;
                if self.defs.len() < 63 {
                    self.defs.push(d);
                }
            }
            "field" => self.start_field(),
            "facingp" => self.facing = on,
            "htmautsp" => self.html_spacing = on,
            "chpgn" if self.st.dest == Dest::Body => self.auto(Auto::Page),
            "chftn" if self.st.dest == Dest::Body => match &self.note {
                Some(_) => self.auto(Auto::Note),
                None => self.numbered = true,
            },
            "ftnalt" => {
                if let Some(NoteSt { comment: false, endnote, .. }) = &mut self.note {
                    *endnote = true;
                }
            }
            "fldrslt" => {
                let link = self.st.field.and_then(|i| self.fields.get(i)).and_then(|s| hyperlink(s));
                if link.is_some() {
                    self.st.fmt.link = link;
                }
                // A page number: its result, whatever it is, stands for the number.
                self.st.page = self.st.field.and_then(|i| self.fields.get(i)).and_then(|s| Auto::of_field(s));
                self.page_done = false;
            }
            _ => {}
        }
    }

    fn start_field(&mut self) {
        if self.fields.len() < 100_000 {
            self.fields.push(String::new());
            self.st.field = Some(self.fields.len() - 1);
        }
    }

    fn in_info(&self) -> bool {
        self.info_depth.is_some_and(|d| self.depth() > d)
    }
}

/// The character formatting the paragraph style of `kind` gives its runs, as the writer's
/// stylesheet and paragraph properties set it.
fn style_fmt(kind: Kind) -> Fmt {
    match kind {
        Kind::Heading(n) => Fmt { bold: true, size: HEAD_SIZES.get(usize::from(n.clamp(1, 6)) - 1).copied(), ..Default::default() },
        Kind::Title => Fmt { size: Some(28.0), ..Default::default() },
        Kind::Quote => Fmt { italic: true, ..Default::default() },
        Kind::Code => Fmt { code: true, size: Some(10.0), ..Default::default() },
        Kind::Normal | Kind::Rule => Fmt::default(),
    }
}

/// `f` with what it doesn't set directly taken from its paragraph style's formatting `base`.
fn styled(base: &Fmt, f: &Fmt) -> Fmt {
    let mut e = f.clone();
    e.bold |= base.bold;
    e.italic |= base.italic;
    if e.size.is_none() {
        e.size = base.size;
    }
    if !e.code && e.font.is_none() {
        e.code = base.code;
    }
    e.metrics = e.metrics.or(base.metrics);
    e
}

/// A `\stylesheet` entry's character formatting; `None` where the entry doesn't set it.
#[derive(Clone, Copy, Debug, Default)]
struct StyleDef {
    based_on: Option<i32>,
    bold: Option<bool>,
    italic: Option<bool>,
    size: Option<f32>,
    /// A `\fonttbl` index, named when it's used (the table may follow).
    font: Option<i32>,
    /// A `\colortbl` index.
    color: Option<i32>,
    metrics: Metrics,
    /// Spacing (twips) and Keep with next, which paragraphs of the style repeat.
    before: Option<i32>,
    after: Option<i32>,
    sl: i32,
    slmult: bool,
    keepn: bool,
}

impl StyleDef {
    /// Whether it sets text formatting; a bare `{\s2 heading 2;}` leaves our own style alone.
    fn is_set(&self) -> bool {
        self.bold.is_some() || self.italic.is_some() || self.size.is_some() || self.font.is_some() || self.color.is_some()
    }
}

/// Clear from `f` the formatting a paragraph of kind `kind` gets from its style, whose
/// formatting is `base`: a heading's or title's size and bold when they equal the style's, a
/// quote's italic, a code run's font when it's the style's (and, as before, its size and bold).
fn drop_style_formatting(kind: Kind, base: &Fmt, f: &mut Fmt) {
    match kind {
        Kind::Heading(_) | Kind::Title => {
            if f.size.is_some() && f.size == base.size {
                f.size = None;
            }
            if base.bold {
                f.bold = false;
            }
        }
        Kind::Code => {
            f.size = None;
            f.bold = false;
            let same_font = match (&f.font, &base.font) {
                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                (a, b) => a.is_none() && b.is_none(),
            };
            if f.code == base.code && same_font {
                f.code = false;
                f.font = None;
            }
        }
        Kind::Quote => {
            if base.italic {
                f.italic = false;
            }
        }
        Kind::Normal | Kind::Rule => {}
    }
}

/// A character or paragraph formatting word: what old formatting (`\oldcprops`,
/// `\oldpprops`) may hold.
fn is_format_word(w: &str) -> bool {
    matches!(
        w,
        "plain"
            | "b"
            | "i"
            | "ulnone"
            | "strike"
            | "striked"
            | "super"
            | "up"
            | "expnd"
            | "expndtw"
            | "charscalex"
            | "kerning"
            | "sub"
            | "dn"
            | "nosupersub"
            | "fs"
            | "f"
            | "cf"
            | "highlight"
            | "chcbpat"
            | "cb"
            | "v"
            | "pard"
            | "ql"
            | "qc"
            | "qr"
            | "qj"
            | "qd"
            | "s"
            | "outlinelevel"
            | "pagebb"
            | "intbl"
            | "ls"
            | "ilvl"
            | "sb"
            | "sa"
            | "sl"
            | "slmult"
            | "li"
            | "lin"
            | "ri"
            | "rin"
            | "fi"
            | "contextualspace"
            | "widctlpar"
            | "nowidctlpar"
            | "keep"
            | "keepn"
            | "tx"
            | "tb"
            | "tqc"
            | "tqr"
            | "tqdec"
            | "tldot"
            | "tlmdot"
            | "tlhyph"
            | "tlul"
            | "tlth"
            | "brdrw"
            | "brdrcf"
    ) || (w.starts_with("ul") && w.len() <= 8)
        || w.starts_with("brdr")
}

/// A character formatting word: what an `\oldcprops` group's words are replayed from.
fn is_char_format_word(w: &str) -> bool {
    matches!(
        w,
        "plain"
            | "b"
            | "i"
            | "strike"
            | "striked"
            | "super"
            | "up"
            | "expnd"
            | "expndtw"
            | "charscalex"
            | "kerning"
            | "sub"
            | "dn"
            | "nosupersub"
            | "fs"
            | "f"
            | "cf"
            | "highlight"
            | "chcbpat"
            | "cb"
            | "v"
    ) || (w.starts_with("ul") && w.len() <= 8)
}

/// `\sl` and `\slmult`: line spacing; 0 is single.
fn line_spacing(sl: i32, slmult: bool) -> LineSpacing {
    let pt = |v: i32| (v as f32 / 20.0).clamp(0.0, 1584.0);
    if sl == 0 {
        LineSpacing::Multiple(1.0)
    } else if sl < 0 {
        LineSpacing::Exactly(pt(sl.saturating_neg()).max(1.0))
    } else if slmult {
        // \sl240\slmult1 is single spacing.
        LineSpacing::Multiple((sl as f32 / 240.0).clamp(0.06, 132.0))
    } else {
        LineSpacing::AtLeast(pt(sl))
    }
}

/// The spacing and indents in points of the paragraph formatting `st`.
fn spacing(st: &St) -> Spacing {
    let pt = |v: i32| (v as f32 / 20.0).clamp(-1584.0, 1584.0);
    let gap = |v: Option<i32>| v.map(|v| pt(v).max(0.0));
    Spacing {
        before: gap(st.sb),
        after: gap(st.sa),
        auto: [None; 2],
        line: (st.sl != 0).then(|| line_spacing(st.sl, st.slmult)),
        left: st.li.map(pt),
        right: st.ri.map(pt),
        first: st.fi.map(pt),
        // Our list style leaves the space between its items out; RTF does when it says so.
        contextual: (st.contextual || st.ls.is_some()).then_some(st.contextual),
        widow: st.widow,
        keep_lines: st.keep.then_some(true),
    }
}

/// The target of a `HYPERLINK "url"` (or `HYPERLINK "url" \l "bookmark"`, `HYPERLINK \l "bookmark"`) field instruction.
fn hyperlink(instr: &str) -> Option<String> {
    let t = instr.trim();
    let rest = if t.get(..9).is_some_and(|h| h.eq_ignore_ascii_case("hyperlink")) {
        t[9..].trim()
    } else {
        return None;
    };
    if rest.is_empty() {
        return None;
    }

    let mut url: Option<String> = None;
    let mut local: Option<String> = None;
    let mut switch: Option<&str> = None;

    let mut i = 0;
    let bytes = rest.as_bytes();
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'\\' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'*') {
                i += 1;
            }
            switch = Some(&rest[start..i]);
            continue;
        }
        let arg = if bytes[i] == b'"' {
            i += 1;
            let start = i;
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
            let val = &rest[start..i];
            if i < bytes.len() && bytes[i] == b'"' {
                i += 1;
            }
            val.to_string()
        } else {
            let start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            rest[start..i].to_string()
        };
        let clean_arg = arg.replace("%22", "\"");
        if switch.take() == Some("\\l") {
            local = Some(clean_arg);
        } else if url.is_none() {
            url = Some(clean_arg);
        }
    }

    match (url, local) {
        (Some(u), Some(l)) if !u.is_empty() && !l.is_empty() => {
            let frag = l.trim_start_matches('#');
            if u.contains('#') { Some(u) } else { Some(format!("{u}#{frag}")) }
        }
        (Some(u), _) if !u.is_empty() => Some(u),
        (None, Some(l)) if !l.is_empty() => {
            let frag = l.trim_start_matches('#');
            Some(format!("#{frag}"))
        }
        _ => None,
    }
}

/// Parse RTF bytes into the flow model.
pub fn parse(bytes: &[u8]) -> Result<Flow, String> {
    parse_with_page(bytes).map(|(f, _, _)| f)
}

/// The flow, the page, and the default font (`\deff`, font 0 when the file names none), which
/// is the font of all text that doesn't select one.
fn parse_with_page(bytes: &[u8]) -> Result<(Flow, PageGeom, Option<String>), String> {
    parse_full(bytes).map(|r| (r.flow, r.page, r.default_font))
}

/// Everything an import takes from an RTF file.
struct Parsed {
    flow: Flow,
    page: PageGeom,
    /// The last section's properties (the others are on the paragraphs that end them).
    last_section: wordcraft_doc::SectionProps,
    default_font: Option<String>,
    /// Each section's headers and footers, in order, the last section's last.
    headers_footers: Vec<Vec<(HeaderFooter, Vec<FBlock>)>>,
    facing: bool,
    html_spacing: bool,
}

fn parse_full(bytes: &[u8]) -> Result<Parsed, String> {
    let start = bytes.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(0);
    if !bytes.get(start..).is_some_and(|b| b.starts_with(b"{\\rtf")) {
        return Err("not an RTF document (it doesn't start with {\\rtf)".into());
    }
    let mut r = Reader::default();
    let mut i = start;
    let mut first_in_group = false;
    let mut starred = false;
    while let Some(&c) = bytes.get(i) {
        match c {
            b'{' => {
                r.open();
                first_in_group = true;
                starred = false;
                i += 1;
                continue;
            }
            b'}' => {
                r.close();
                if r.info_depth.is_some_and(|d| r.depth() < d) {
                    r.info_depth = None;
                }
                first_in_group = false;
                starred = false;
                i += 1;
                continue;
            }
            b'\\' => {
                let Some(&n) = bytes.get(i + 1) else { break };
                if n.is_ascii_alphabetic() {
                    let mut j = i + 1;
                    while bytes.get(j).is_some_and(|b| b.is_ascii_alphabetic()) && j - i <= 32 {
                        j += 1;
                    }
                    let word = std::str::from_utf8(bytes.get(i + 1..j).unwrap_or(b"")).unwrap_or("");
                    let mut k = j;
                    let neg = bytes.get(k) == Some(&b'-');
                    if neg {
                        k += 1;
                    }
                    let d0 = k;
                    while bytes.get(k).is_some_and(|b| b.is_ascii_digit()) && k - d0 < 10 {
                        k += 1;
                    }
                    let param = if k > d0 {
                        let v = std::str::from_utf8(bytes.get(d0..k).unwrap_or(b"0")).ok().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
                        let v = if neg { -v } else { v };
                        // A date (DTTM) is a 32-bit pattern some writers put unsigned.
                        let v = if matches!(word, "revdttm" | "revdttmdel" | "crdate" | "prdate")
                            && v > i64::from(i32::MAX)
                            && v <= i64::from(u32::MAX)
                        {
                            v - (1i64 << 32)
                        } else {
                            v
                        };
                        Some(v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32)
                    } else {
                        if neg {
                            k -= 1;
                        }
                        None
                    };
                    if bytes.get(k) == Some(&b' ') {
                        k += 1;
                    }
                    i = k;
                    if word == "bin" {
                        let n = param.unwrap_or(0).max(0) as usize;
                        let end = i.saturating_add(n).min(bytes.len());
                        if r.st.dest == Dest::Pict
                            && let Some(data) = bytes.get(i..end)
                            && r.pict_hex.len() + data.len() <= MAX_PICT
                        {
                            r.pict_hex.extend_from_slice(data);
                        }
                        i = end;
                        continue;
                    }
                    if word == "info" {
                        r.info_depth = Some(r.depth());
                    }
                    if r.skip_chars > 0
                        && matches!(
                            r.st.dest,
                            Dest::Body | Dest::Info(_) | Dest::FldInst | Dest::Bookmark | Dest::Atn(_) | Dest::FontTbl | Dest::ShapeValue
                        )
                        && !matches!(word, "par" | "pard" | "cell" | "row")
                    {
                        r.skip_chars -= 1;
                        first_in_group = false;
                        continue;
                    }
                    r.word(word, param, starred, first_in_group);
                    first_in_group = false;
                    starred = false;
                    continue;
                }
                match n {
                    b'\'' => {
                        let h = bytes.get(i + 2..i + 4).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
                        match h {
                            Some(v) => {
                                if r.st.dest == Dest::Pict {
                                    r.text(&format!("{v:02x}"));
                                } else {
                                    let c = r.byte_char(v);
                                    r.ch(c);
                                }
                                i += 4;
                            }
                            None => i += 2,
                        }
                    }
                    b'*' => {
                        starred = true;
                        i += 2;
                        continue;
                    }
                    b'~' => {
                        r.ch('\u{00A0}');
                        i += 2;
                    }
                    b'-' => {
                        r.ch('\u{00AD}');
                        i += 2;
                    }
                    b'_' => {
                        r.ch('\u{2011}');
                        i += 2;
                    }
                    b'\n' | b'\r' => {
                        r.word("par", None, false, false);
                        i += 2;
                    }
                    b'\\' | b'{' | b'}' => {
                        r.ch(n as char);
                        i += 2;
                    }
                    _ => i += 2,
                }
                first_in_group = false;
            }
            b'\r' | b'\n' | 0 => i += 1,
            _ => {
                // A run of plain text.
                let mut j = i;
                while bytes.get(j).is_some_and(|b| !matches!(b, b'{' | b'}' | b'\\' | b'\r' | b'\n' | 0)) {
                    j += 1;
                }
                let chunk = bytes.get(i..j).unwrap_or(b"");
                if r.skip_chars == 0 && chunk.is_ascii() {
                    if let Ok(s) = std::str::from_utf8(chunk) {
                        r.text(s);
                    }
                } else {
                    for b in chunk {
                        let c = r.byte_char(*b);
                        r.ch(c);
                    }
                }
                i = j;
                first_in_group = false;
            }
        }
    }
    // A drawing, note, header or footer left open by a truncated file ends here.
    while !r.shapes.is_empty() {
        r.end_shape();
    }
    r.end_note();
    r.end_header_footer();
    if r.para_has || !r.para.inlines.is_empty() {
        r.end_para(false);
    }
    r.close_table();
    if let Some((y, mo, d, h, mi)) = r.created
        && y > 0
    {
        r.meta.created = format!("{y:04}-{:02}-{:02}T{:02}:{:02}:00Z", mo.clamp(1, 12), d.clamp(1, 31), h.min(23), mi.min(59));
    }
    let mut blocks = std::mem::take(&mut r.body);
    // A file that ends with `\sect` ends its last section there: no empty one follows, and
    // header or footer groups after that `\sect` (a section without text) are dropped.
    let mut last_section = r.sec.props(&r.page);
    let mut headers_footers = std::mem::take(&mut r.section_parts);
    if let Some(FBlock::Para(p)) = blocks.last_mut()
        && let Some(s) = p.section.take()
    {
        last_section = *s;
    } else {
        headers_footers.push(std::mem::take(&mut r.hf_parts));
    }
    if blocks.is_empty() {
        blocks.push(FBlock::Para(Para::default()));
    }
    let default_font = r.normal().1;
    let looks = r.looks();
    drop_style_spacing(&mut blocks, &looks);
    let numbering = r.numbering();
    Ok(Parsed {
        flow: Flow { blocks, meta: r.meta, looks, comments: r.comments, numbering },
        facing: r.facing,
        html_spacing: r.html_spacing,
        page: r.page,
        last_section,
        default_font,
        headers_footers,
    })
}

/// Take the space around paragraphs that their style gives off them.
fn drop_style_spacing(blocks: &mut [FBlock], looks: &Looks) {
    let drop = |p: &mut Para| {
        if let Some((_, look)) = looks.0.iter().find(|(k, _)| *k == p.kind) {
            let own = p.spacing.over(&look.spacing);
            (p.spacing.before, p.spacing.after, p.spacing.line) = (own.before, own.after, own.line);
        }
    };
    for b in blocks {
        match b {
            FBlock::Para(p) => {
                drop(p);
                if let Some(c) = p.fmt_change.as_deref_mut() {
                    drop(&mut c.old);
                }
            }
            FBlock::Table(t) => {
                for c in t.rows.iter_mut().flatten() {
                    drop_style_spacing(&mut c.blocks, looks);
                }
            }
        }
    }
}

/// The column grid of a table from its rows' cell right edges: every distinct edge starts a grid
/// column, and each cell spans the grid columns between its left and right edges, as Word lays
/// out RTF rows whose cells don't line up. Returns the widths in points, or none (equal columns)
/// when the edges don't make a grid.
fn column_grid(rows: &mut [Vec<Cell>], rights: &[Vec<i32>]) -> Vec<f32> {
    let mut edges: Vec<i32> = rights.iter().flatten().copied().filter(|&x| x > 0).collect();
    edges.sort_unstable();
    edges.dedup();
    let ok = rights.len() == rows.len()
        && rows
            .iter()
            .zip(rights)
            .all(|(r, x)| r.len() == x.len() && x.windows(2).all(|w| w.first() < w.get(1)) && x.first().is_some_and(|&v| v > 0))
        && !edges.is_empty()
        && edges.len() <= 63;
    if !ok {
        return Vec::new();
    }
    for (row, x) in rows.iter_mut().zip(rights) {
        let mut left = 0;
        for (c, &right) in row.iter_mut().zip(x) {
            let span = edges.iter().filter(|&&e| e > left && e <= right).count().max(1);
            c.colspan = span as u32;
            left = right;
        }
    }
    let mut prev = 0;
    edges
        .iter()
        .map(|&e| {
            let w = (e - prev) as f32 / 20.0;
            prev = e;
            w
        })
        .collect()
}

/// Parse RTF bytes into a document.
pub fn import(bytes: &[u8]) -> Result<Document, String> {
    let Parsed { flow, last_section, headers_footers, facing, html_spacing, .. } = parse_full(bytes)?;
    let mut doc = model::to_doc_in(&flow, last_section);
    doc.settings.even_odd_headers = facing;
    doc.settings.sum_paragraph_spacing = !html_spacing;
    // Each section's own headers and footers; those it leaves out stay linked to the previous.
    let mut sets = Vec::with_capacity(headers_footers.len());
    for parts in &headers_footers {
        let (mut headers, mut footers) = (wordcraft_doc::section::HeaderSet::default(), wordcraft_doc::section::HeaderSet::default());
        for (which, blocks) in parts {
            let blocks = model::part_blocks(&mut doc, blocks);
            let id = doc.add_part(if which.footer { wordcraft_doc::PartKind::Footer } else { wordcraft_doc::PartKind::Header }, blocks);
            let set = if which.footer { &mut footers } else { &mut headers };
            match which.pages {
                HfPages::Default => set.default = Some(id),
                HfPages::First => set.first = Some(id),
                HfPages::Even => set.even = Some(id),
            }
        }
        sets.push((headers, footers));
    }
    let mut sets = sets.into_iter();
    for b in &mut doc.body {
        if let wordcraft_doc::Block::Para(p) = &**b
            && p.section.is_some()
            && let wordcraft_doc::Block::Para(p) = std::sync::Arc::make_mut(b)
            && let Some(s) = p.section.as_deref_mut()
            && let Some((h, f)) = sets.next()
        {
            (s.headers, s.footers) = (h, f);
        }
    }
    if let Some((h, f)) = sets.next() {
        (doc.last_section.headers, doc.last_section.footers) = (h, f);
    }
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(f: &Flow) -> Vec<String> {
        f.blocks
            .iter()
            .map(|b| match b {
                FBlock::Para(p) => format!("{:?}:{}", p.kind, p.text()),
                FBlock::Table(t) => {
                    format!("table{}x{}:{}", t.rows.len(), t.cols(), t.rows.iter().flatten().map(|c| c.text()).collect::<Vec<_>>().join("|"))
                }
            })
            .collect()
    }

    /// A cell's own margins, a floating table's place and how paragraph spaces meet, as Word writes
    /// them (`\clpadl` is a cell's top margin, `\clpadt` its left one).
    /// Kerned text is narrower: without `\\kerning` Word widened a table column to fit its text.
    #[test]
    fn character_metrics_go_both_ways() {
        let mut doc = Document::from_text("plain wide");
        doc.styles.default_chr.kern = Some(1.0);
        let set = wordcraft_doc::CharProps { spacing: Some(2.0), scale: Some(80.0), position: Some(-3.0), kern: Some(0.0), ..Default::default() };
        let (a, b) = (wordcraft_doc::Pos::body(0, 6), wordcraft_doc::Pos::body(0, 10));
        doc.format_range(&a, &b, &|c| c.overlay(&set)).unwrap();
        let odt = crate::odt::import(&crate::odt::export(&doc).unwrap()).unwrap();
        for (name, back, position) in [("rtf", import(export(&doc).as_bytes()).unwrap(), -3.0), ("odt", odt, 0.0)] {
            let wordcraft_doc::Block::Para(p) = &*back.body[0] else { panic!("{name}") };
            let at = |i: usize| {
                let c = back.styles.resolve_char(p.props.style.as_deref(), p.props_at(i));
                (c.spacing, c.scale, c.position, c.kern)
            };
            assert_eq!(at(1), (0.0, 100.0, 0.0, 1.0), "{name}");
            assert_eq!(at(8), (2.0, 80.0, position, 0.0), "{name}");
        }
        // A file that says nothing of kerning has none.
        assert_eq!(import(br"{\rtf1 a\par}").unwrap().styles.default_chr.kern, Some(0.0));
        assert!(export(&doc).contains("\\jexpand \\notvatxbx \\dntblnsbdb "));
    }

    #[test]
    fn cell_margins_floating_tables_and_meeting_spaces_go_both_ways() {
        let rtf = br"{\rtf1\ansi\htmautsp\trowd\trgaph108\trleft0\trpaddl108\trpaddr108\tpvpara\tphmrg\tposxc\tposnegy-100\tdfrmtxtLeft180\tdfrmtxtRight180\tabsnoovrlp1\trautofit1\clpadl80\clpadt100\clpadfl3\clpadft3\cellx2000\cellx4000\pard\intbl a\cell b\cell\row\pard\nowidctlpar\keep x\par\pard\widctlpar y\par}";
        // The paragraphs whose lines stay together; the first one may leave a single line behind.
        let kept = |d: &Document| -> Vec<(String, Option<bool>)> {
            let paras: Vec<_> = d.body.iter().filter_map(|b| b.as_para()).filter(|p| !p.plain_text().is_empty()).collect();
            let widow = |p: &wordcraft_doc::Paragraph| d.styles.resolve_para(&p.props).widow_control;
            assert_eq!(paras.iter().map(|p| widow(p)).collect::<Vec<_>>(), [false, true]);
            paras.iter().map(|p| (p.plain_text(), p.props.keep_lines.filter(|k| *k))).collect()
        };
        let mut doc = import(rtf).unwrap();
        for round in 0..2 {
            assert!(!doc.settings.sum_paragraph_spacing, "round {round}");
            let t = doc.body.iter().find_map(|b| if let wordcraft_doc::Block::Table(t) = &**b { Some(t) } else { None }).unwrap();
            let f = t.props.float.unwrap();
            assert_eq!(
                (f.v_rel, f.h_rel, f.h_align, f.y, f.dist, f.overlap),
                (Anchor::Paragraph, Anchor::Margin, Some(FloatAlign::Center), -5.0, [9.0, 0.0, 9.0, 0.0], false)
            );
            assert_eq!((t.rows[0].cells[0].props.margins, t.rows[0].cells[1].props.margins), (Some([4.0, 5.0, 0.0, 5.4]), None), "round {round}");
            assert!(!t.props.fixed, "round {round}");
            assert_eq!(kept(&doc), [("x".into(), Some(true)), ("y".into(), None)], "round {round}");
            doc = import(export(&doc).as_bytes()).unwrap();
        }
        // ODF keeps the cell's margins and that the table is centred.
        let doc = crate::odt::import(&crate::odt::export(&doc).unwrap()).unwrap();
        let t = doc.body.iter().find_map(|b| if let wordcraft_doc::Block::Table(t) = &**b { Some(t) } else { None }).unwrap();
        assert_eq!(t.props.align, Some(Align::Center));
        assert_eq!(kept(&doc)[0], ("x".into(), Some(true)));
        let m = |c: usize| t.rows[0].cells[c].props.margins.or(t.props.cell_margins);
        assert_eq!((m(0), m(1)), (Some([4.0, 5.0, 0.0, 5.4]), Some([0.0, 5.4, 0.0, 5.4])));
        assert!(import(br"{\rtf1\ansi a\par}").unwrap().settings.sum_paragraph_spacing);
    }

    #[test]
    fn basic_reader() {
        let rtf = br#"{\rtf1\ansi{\fonttbl{\f0 Arial;}{\f1 Courier New;}}{\colortbl;\red255\green0\blue0;}{\stylesheet{\s0 Normal;}{\s1 heading 1;}}
{\info{\title My Doc}{\author Ann}}
\pard\s1 Head\par
\pard Plain {\b bold} \i it\i0  {\cf1 red} caf\'e9 \u8364? and\line next\tab x\par
{\*\unknown skip me}{\field{\*\fldinst{HYPERLINK "http://a.b"}}{\fldrslt{link}}}\par
\trowd\cellx100\cellx200 \pard\intbl a\cell b\cell\row
\pard after\par}"#;
        let f = parse(rtf).unwrap();
        assert_eq!(f.meta.title, "My Doc");
        assert_eq!(f.meta.author, "Ann");
        let t = texts(&f);
        assert_eq!(t[0], "Heading(1):Head");
        assert_eq!(t[1], "Normal:Plain bold it red café € and\nnext\tx");
        assert_eq!(t[2], "Normal:link");
        assert_eq!(t[3], "table1x2:a|b");
        assert_eq!(t[4], "Normal:after");
        let FBlock::Para(p) = &f.blocks[1] else { panic!() };
        assert!(p.inlines.iter().any(|i| matches!(i, Inline::Text(t, f) if t == "bold" && f.bold)));
        assert!(p.inlines.iter().any(|i| matches!(i, Inline::Text(t, f) if t == "red" && f.color == Some(Rgb(255, 0, 0)))));
        let FBlock::Para(l) = &f.blocks[2] else { panic!() };
        assert!(matches!(&l.inlines[0], Inline::Text(_, f) if f.link.as_deref() == Some("http://a.b")));
    }

    #[test]
    fn paragraph_borders() {
        // A heading with a grey rule under it, as hh.ru résumés write their section titles.
        let rtf = br"{\rtf1\ansi{\colortbl;\red0\green0\blue0;\red216\green216\blue216;}
\pard\brdrb\brdrs\brdrw10\brdrcf2 Section\par
\pard Body\par
\pard\brdrt\brdrdb\brdrl\brdrs\brdrr\brdrs Boxed\par
\pard\brdrb\brdrs\par}";
        let f = parse(rtf).unwrap();
        let paras: Vec<&Para> = f.blocks.iter().filter_map(|b| if let FBlock::Para(p) = b { Some(p) } else { None }).collect();
        let b = paras[0].borders.unwrap();
        let bottom = b.bottom.unwrap();
        assert_eq!((bottom.width, bottom.color), (0.5, Some(Rgb(216, 216, 216))));
        assert!(b.top.is_none());
        assert_eq!(paras[0].kind, Kind::Normal);
        // \pard resets them.
        assert!(paras[1].borders.is_none());
        let b = paras[2].borders.unwrap();
        assert_eq!(b.top.map(|x| x.style), Some(wordcraft_doc::props::BorderStyle::Double));
        assert!(b.left.is_some() && b.right.is_some() && b.bottom.is_none());
        // An empty paragraph with only a bottom border is still a rule.
        assert_eq!(paras[3].kind, Kind::Rule);
        // The document's paragraph carries them.
        let d = import(rtf).unwrap();
        let first = d.body.iter().find_map(|b| if let wordcraft_doc::Block::Para(p) = &**b { Some(p) } else { None }).unwrap();
        assert!(first.props.borders.and_then(|b| b.bottom).is_some());
        // Paragraph borders round-trip through export and import.
        let exported = export(&d);
        assert!(exported.contains("\\brdrb\\brdrs\\brdrw10\\brdrcf1"), "{exported}");
        let back = import(exported.as_bytes()).unwrap();
        let first = back.body.iter().find_map(|b| if let wordcraft_doc::Block::Para(p) = &**b { Some(p) } else { None }).unwrap();
        let b = first.props.borders.unwrap().bottom.unwrap();
        assert_eq!((b.style, b.width, b.color), (wordcraft_doc::props::BorderStyle::Single, 0.5, Some(Rgb(216, 216, 216))));
    }

    #[test]
    fn headers_and_footers() {
        let rtf = br"{\rtf1\ansi\titlepg
{\header \pard\qr Running head\par}
{\headerf \pard First head {\b bold}\par}
{\footer \pard Page \chpgn\par}
\pard Body text\par
\trowd\cellx2000\pard\intbl cell\cell\row
\pard after\par}";
        let d = import(rtf).unwrap();
        let s = &d.last_section;
        assert!(s.title_page);
        let text = |id: Option<u32>| {
            let p = id.and_then(|id| d.parts.get(&id)).unwrap();
            p.blocks
                .iter()
                .filter_map(|b| if let wordcraft_doc::Block::Para(p) = &**b { Some(p.text.clone()) } else { None })
                .collect::<Vec<_>>()
                .join("|")
        };
        assert_eq!(text(s.headers.default), "Running head");
        assert_eq!(text(s.headers.first), "First head bold");
        assert!(text(s.footers.default).starts_with("Page"));
        assert!(s.footers.first.is_none() && s.headers.even.is_none());
        // The body keeps only its own text, and its table survives the header groups.
        let f = parse(rtf).unwrap();
        let t = texts(&f);
        assert_eq!(t, ["Normal:Body text", "table1x1:cell", "Normal:after"]);
        // Without \titlepg there is no separate first page.
        let d = import(br"{\rtf1\ansi{\headerf x\par} y\par}").unwrap();
        assert!(!d.last_section.title_page && d.last_section.headers.first.is_some());
        // An unterminated header still ends, and the body text after it isn't lost.
        assert!(import(br"{\rtf1\ansi{\header x").is_ok());
    }

    #[test]
    fn paragraph_spacing_and_indents() {
        use wordcraft_doc::props::LineSpacing;
        let rtf = br"{\rtf1\ansi
\pard\sb120\sa150\sl360\slmult1\li720\ri360\fi-360 a\par
\pard\sl-280 b\par
\pard\sl300\slmult0 c\par
\pard d\par}";
        let f = parse(rtf).unwrap();
        let sp: Vec<model::Spacing> = f.blocks.iter().filter_map(|b| if let FBlock::Para(p) = b { Some(p.spacing) } else { None }).collect();
        assert_eq!(sp[0].before, Some(6.0));
        assert_eq!(sp[0].after, Some(7.5));
        assert_eq!(sp[0].line, Some(LineSpacing::Multiple(1.5)));
        assert_eq!((sp[0].left, sp[0].right, sp[0].first), (Some(36.0), Some(18.0), Some(-18.0)));
        assert_eq!(sp[1].line, Some(LineSpacing::Exactly(14.0)));
        assert_eq!(sp[2].line, Some(LineSpacing::AtLeast(15.0)));
        // \pard resets them.
        assert_eq!(sp[3], model::Spacing::default());
        // The document's defaults are RTF's: single, no space after; the paragraph's own win.
        let d = import(rtf).unwrap();
        assert_eq!(d.styles.default_para.space_after, Some(0.0));
        assert_eq!(d.styles.default_para.line_spacing, Some(LineSpacing::Multiple(1.0)));
        let first = d.body.iter().find_map(|b| if let wordcraft_doc::Block::Para(p) = &**b { Some(p) } else { None }).unwrap();
        assert_eq!(first.props.space_after, Some(7.5));
        assert_eq!(first.props.indent_first, Some(-18.0));
    }

    #[test]
    fn default_font_is_deff_or_font_zero() {
        // Text that never selects a font is in the default font: \deff, else font 0.
        let d = import(br"{\rtf1\ansi{\fonttbl{\f0\fnil Times New Roman Cyr;}{\f1 Arial;}}\plain x\par}").unwrap();
        assert_eq!(d.styles.default_chr.font.as_deref(), Some("Times New Roman Cyr"));
        let d = import(br"{\rtf1\ansi\deff1{\fonttbl{\f0 Times New Roman;}{\f1 Arial;}} x\par}").unwrap();
        assert_eq!(d.styles.default_chr.font.as_deref(), Some("Arial"));
        // No font table: our default stays.
        let d = import(br"{\rtf1\ansi x\par}").unwrap();
        assert_eq!(d.styles.default_chr.font, wordcraft_doc::StyleSheet::builtin().default_chr.font);
    }

    #[test]
    fn unicode_escapes_in_font_names() {
        // Ordinary fallback, hex fallback and \uc0 all give "Café Sans"; the fallback is not kept.
        for name in [r"Caf\u233? Sans", r"Caf\u233\'e9 Sans", r"\uc0 Caf\u233  Sans", r"\uc2 Caf\u233\'e9\'e9 Sans"] {
            let rtf = format!(r"{{\rtf1\ansi\deff0{{\fonttbl{{\f0 {name};}}{{\f1 \u923?ambda;}}}}\plain x {{\f1 y}}\par}}");
            let d = import(rtf.as_bytes()).unwrap();
            assert_eq!(d.styles.default_chr.font.as_deref(), Some("Café Sans"), "{name}");
            // A body run in a Unicode-named font keeps that name.
            let f = parse(rtf.as_bytes()).unwrap();
            let y_font = f.blocks.iter().find_map(|b| match b {
                FBlock::Para(p) => p.inlines.iter().find_map(|i| match i {
                    Inline::Text(t, fmt) if t.trim() == "y" => fmt.font.clone(),
                    _ => None,
                }),
                FBlock::Table(_) => None,
            });
            assert_eq!(y_font.as_deref(), Some("Λambda"), "{name}");
            // Our export writes font names as `\uN?`; reading it back gives the same name.
            let back = import(export(&d).as_bytes()).unwrap();
            assert_eq!(back.styles.default_chr.font.as_deref(), Some("Café Sans"), "{name}");
        }
    }

    #[test]
    fn page_size_and_margins() {
        let d = import(br"{\rtf1\ansi\paperw11906\paperh16838\margl1134\margr850\margt1134\margb1134 x\par}").unwrap();
        let s = &d.last_section;
        assert!((s.page_w - 595.3).abs() < 0.1 && (s.page_h - 841.9).abs() < 0.1, "{} x {}", s.page_w, s.page_h);
        assert!((s.margin_left - 56.7).abs() < 0.1 && (s.margin_right - 42.5).abs() < 0.1);
        assert!(!s.landscape);
        let d = import(br"{\rtf1\ansi\paperw11906\paperh16838\landscape x\par}").unwrap();
        assert!(d.last_section.landscape && d.last_section.page_w > d.last_section.page_h);
        let exported = export(&d);
        assert!(exported.contains("\\landscape"), "exported RTF must include \\landscape: {exported}");
        // Nonsense keeps Word's defaults.
        let d = import(br"{\rtf1\ansi\paperw0\margl99999 x\par}").unwrap();
        assert_eq!(d.last_section, wordcraft_doc::SectionProps::default());
    }

    #[test]
    fn table_grid_from_cell_edges_and_borders() {
        // Rows whose cells don't line up share one grid: edges 2000, 3000, 9000.
        let rtf = br"{\rtf1\ansi
\trowd\cellx2000\cellx9000 \pard\intbl a\cell b\cell\row
\trowd\cellx3000\cellx9000 \pard\intbl c\cell d\cell\row
\pard after\par}";
        let f = parse(rtf).unwrap();
        let FBlock::Table(t) = &f.blocks[0] else { panic!() };
        assert_eq!(t.widths, [100.0, 50.0, 300.0]);
        assert_eq!(t.rows[0].iter().map(|c| c.colspan).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(t.rows[1].iter().map(|c| c.colspan).collect::<Vec<_>>(), [2, 1]);
        assert_eq!(t.cols(), 3);
        // RTF tables have no grid style: each cell draws the borders it names, nothing else.
        assert!(t.borderless);
        assert!(t.rows.iter().flatten().all(|c| c.borders.is_none()));
        // A rule under a cell (a letterhead's line): the bottom side only, its width and colour.
        let f =
            parse(br"{\rtf1\ansi{\colortbl;\red174\green174\blue174;}\trowd\clbrdrb\brdrs\brdrw15\brdrcf1\cellx2000\pard\intbl a\cell\row}").unwrap();
        let FBlock::Table(t) = &f.blocks[0] else { panic!() };
        let b = t.rows[0][0].borders.unwrap();
        assert!(b.top.is_none() && b.left.is_none() && b.right.is_none());
        let bottom = b.bottom.unwrap();
        assert_eq!((bottom.style, bottom.width, bottom.color), (wordcraft_doc::props::BorderStyle::Single, 0.75, Some(Rgb(174, 174, 174))));
        // Every side, in different styles, per cell.
        let f = parse(br"{\rtf1\ansi\trowd\clbrdrt\brdrdb\clbrdrl\brdrs\brdrw10\clbrdrb\brdrdot\clbrdrr\brdrth\cellx2000\cellx4000\pard\intbl a\cell b\cell\row}").unwrap();
        let FBlock::Table(t) = &f.blocks[0] else { panic!() };
        let b = t.rows[0][0].borders.unwrap();
        use wordcraft_doc::props::BorderStyle as S;
        assert_eq!(
            [b.top.map(|x| x.style), b.left.map(|x| x.style), b.bottom.map(|x| x.style), b.right.map(|x| x.style)],
            [Some(S::Double), Some(S::Single), Some(S::Dotted), Some(S::Thick)]
        );
        assert_eq!(b.left.map(|x| x.width), Some(0.5));
        assert!(t.rows[0][1].borders.is_none(), "the second cell names no borders");
        // A border side set to none isn't a border.
        let f = parse(br"{\rtf1\ansi\trowd\clbrdrl\brdrnone\cellx2000\pard\intbl a\cell\row}").unwrap();
        let FBlock::Table(t) = &f.blocks[0] else { panic!() };
        assert!(t.rows[0][0].borders.is_none());
        // The document's cells carry them.
        let d = import(br"{\rtf1\ansi\trowd\clbrdrb\brdrs\cellx2000\pard\intbl a\cell\row}").unwrap();
        let t = d.body.iter().find_map(|b| if let wordcraft_doc::Block::Table(t) = &**b { Some(t) } else { None }).unwrap();
        assert!(t.props.style.is_none());
        assert!(t.rows[0].cells[0].props.borders.and_then(|b| b.bottom).is_some());
        // Borderless tables export without cell borders and round-trip borderless.
        let d = import(br"{\rtf1\ansi\trowd\cellx2000\pard\intbl a\cell\row}").unwrap();
        let exported = export(&d);
        assert!(!exported.contains("\\clbrdr"), "{exported}");
        let back = import(exported.as_bytes()).unwrap();
        let tb = back.body.iter().find_map(|b| if let wordcraft_doc::Block::Table(t) = &**b { Some(t) } else { None }).unwrap();
        assert!(tb.props.style.is_none());
        assert!(tb.rows[0].cells[0].props.borders.is_none());

        // Cell borders round-trip through export and import.
        let d = import(br"{\rtf1\ansi{\colortbl;\red174\green174\blue174;}\trowd\clbrdrb\brdrdb\brdrw15\brdrcf1\cellx2000\pard\intbl a\cell\row}")
            .unwrap();
        let exported = export(&d);
        assert!(exported.contains("\\clbrdrb\\brdrdb\\brdrw15\\brdrcf1"), "{exported}");
        let back = import(exported.as_bytes()).unwrap();
        let tb = back.body.iter().find_map(|b| if let wordcraft_doc::Block::Table(t) = &**b { Some(t) } else { None }).unwrap();
        let b = tb.rows[0].cells[0].props.borders.unwrap().bottom.unwrap();
        assert_eq!((b.style, b.width, b.color), (wordcraft_doc::props::BorderStyle::Double, 0.75, Some(Rgb(174, 174, 174))));

        // The table sizes to the document's page, not Letter.
        let d = import(br"{\rtf1\ansi\paperw11906\margl1134\margr1134\trowd\cellx4818\cellx9638\pard\intbl a\cell b\cell\row}").unwrap();
        let t = d.body.iter().find_map(|b| if let wordcraft_doc::Block::Table(t) = &**b { Some(t) } else { None }).unwrap();
        assert_eq!(t.grid, [240.9, 241.0]);
    }

    #[test]
    fn code_pages_from_ansicpg_and_font_charsets() {
        // The document's code page: Russian RTF as accounting systems write it.
        let f = parse(br"{\rtf1\ansi\ansicpg1251\deff0{\fonttbl{\f0 Times New Roman;}}\f0 \'cf\'f0\'e8\'e2\'e5\'f2, \'b8\'eb\'ea\'e0 \'b9 5\par}")
            .unwrap();
        assert_eq!(texts(&f), ["Normal:Привет, ёлка № 5"]);
        // Font charsets switch inside a Windows-1252 document: Western, Cyrillic, Central
        // European, then back to the first font.
        let f = parse(
            br"{\rtf1\ansi\ansicpg1252\deff0{\fonttbl{\f0 Arial;}{\f1\fcharset204 Arial CYR;}{\f2\fcharset238 Arial CE;}}\f0 caf\'e9 {\f1 \'c4\'e0} \f2 \'a3\'f3d\'9f \f0 na\'efve\par}",
        )
        .unwrap();
        assert_eq!(texts(&f), ["Normal:café Да Łódź naïve"]);
        // The default font's charset applies before any \f; an explicit \cpg wins over \fcharset.
        let f = parse(br"{\rtf1\ansi\deff1{\fonttbl{\f1\fcharset204 Times;}{\f2\fcharset0\cpg1253 Greek;}}\'cc\'e8\'f0 \f2 \'c1\'e2\par}").unwrap();
        assert_eq!(texts(&f), ["Normal:Мир Αβ"]);
        // Raw 8-bit text (not escaped) follows the same code page.
        let f = parse(b"{\\rtf1\\ansi\\ansicpg1251 \xc4\xee\xec\\par}").unwrap();
        assert_eq!(texts(&f), ["Normal:Дом"]);
        // #1653: a Macintosh document (LibreOffice's fdo85889-mac.rtf) is Mac OS Roman, and so is
        // a font with the Mac charset in a Windows document.
        let f = parse(br"{\rtf1\mac \deff0{\fonttbl{\f0\fmodern Helvetica;}}\pard\f0\fs20 \'f1\'f2\'f3\par}").unwrap();
        assert_eq!(texts(&f), ["Normal:ÒÚÛ"]);
        let f = parse(br"{\rtf1\ansi\deff0{\fonttbl{\f0 Arial;}{\f1\fcharset77 Geneva;}}caf\'e9 {\f1 caf\'8e \'d2ok\'d3}\par}").unwrap();
        assert_eq!(texts(&f), ["Normal:café café “ok”"]);
        // \fcharset255 is the standard OEM character set (CP437).
        let f = parse(br"{\rtf1\ansi\deff0{\fonttbl{\f0 Arial;}{\f1\fcharset255 Terminal;}}caf\'e9 {\f1 caf\'82}\par}").unwrap();
        assert_eq!(texts(&f), ["Normal:café café"]);
        // DOS documents: `\pc` is code page 437, `\pca` 850; a font can name one with `\cpg`.
        let f = parse(br"{\rtf1\pc\deff0{\fonttbl{\f0 Courier;}}caf\'82 \'a0 la carte\par}").unwrap();
        assert_eq!(texts(&f), ["Normal:café á la carte"]);
        let f = parse(br"{\rtf1\pca\deff0{\fonttbl{\f0 Courier;}{\f1\cpg437 Courier;}}\'9d {\f1 \'9d}\par}").unwrap();
        assert_eq!(texts(&f), ["Normal:Ø ¥"]);
        // A code page number out of range is ignored, not truncated to another one.
        let f = parse(br"{\rtf1\ansi\ansicpg65973 caf\'e9\par}").unwrap();
        assert_eq!(texts(&f), ["Normal:café"]);
    }

    #[test]
    fn shppict_imports_one_image_and_skips_legacy_duplicate() -> Result<(), String> {
        let pixels = image::RgbaImage::from_pixel(1, 1, image::Rgba([40, 80, 160, 255]));
        let mut png = Vec::new();
        pixels.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
        let hex: String = png.iter().map(|b| format!("{b:02x}")).collect();
        let pict = format!("{{\\pict\\pngblip\\picwgoal1440\\pichgoal720 {hex}}}");
        // Also use a supported PNG as the legacy duplicate: it must still be skipped.
        for legacy in [format!("{{\\pict\\wmetafile8 {hex}}}"), pict.clone()] {
            for picture in [format!("{{\\*\\shppict{pict}}}"), pict.clone()] {
                let f = parse(format!("{{\\rtf1\\ansi Before{picture}{{\\nonshppict{legacy}}}After\\par}}").as_bytes())?;
                let images: Vec<_> = f
                    .blocks
                    .iter()
                    .filter_map(|b| match b {
                        FBlock::Para(p) => Some(&p.inlines),
                        FBlock::Table(_) => None,
                    })
                    .flatten()
                    .filter_map(|i| match i {
                        Inline::Image(img) => Some(img),
                        _ => None,
                    })
                    .collect();
                assert_eq!(images.len(), 1, "{picture}");
                let img = images.first().ok_or("missing picture")?;
                assert_eq!(img.data.as_ref(), &png);
                assert_eq!(img.ext, "png");
                assert_eq!((img.w, img.h), (72.0, 36.0));
                assert_eq!(texts(&f), vec!["Normal:BeforeAfter"]);
            }
        }
        // Recognizing shppict must not resurrect pictures inside skipped destinations.
        for dest in ["nonshppict", "unknown"] {
            let f = parse(format!("{{\\rtf1{{\\*\\{dest}{{\\*\\shppict{pict}}}}}Before\\par}}").as_bytes())?;
            assert_eq!(texts(&f), vec!["Normal:Before"]);
            assert!(f.blocks.iter().all(|b| match b {
                FBlock::Para(p) => p.inlines.iter().all(|i| !matches!(i, Inline::Image(_))),
                FBlock::Table(_) => false,
            }));
        }
        Ok(())
    }

    #[test]
    fn unicode_in_info_bookmarks_and_field_instructions() {
        // #435: `\uN` (with its `\ucN` fallback skipped) decodes in every text destination.
        let rtf = br#"{\rtf1\ansi\uc1{\info{\title Caf\u233?}{\author Caf\u233\'3f}}{\*\bkmkstart caf\u233?}{\*\bkmkend caf\u233?}{\field{\*\fldinst{HYPERLINK "https://example.test/caf\u233?"}}{\fldrslt{link}}}\par Caf\u233?\par}"#;
        let f = parse(rtf).unwrap();
        assert_eq!(f.meta.title, "Café");
        assert_eq!(f.meta.author, "Café");
        let inl: Vec<&Inline> = f.blocks.iter().flat_map(|b| if let FBlock::Para(p) = b { p.inlines.iter().collect() } else { vec![] }).collect();
        assert!(inl.iter().any(|i| matches!(i, Inline::Anchor(n) if n == "café")), "{inl:?}");
        assert!(
            inl.iter().any(|i| matches!(i, Inline::Text(t, f) if t == "link" && f.link.as_deref() == Some("https://example.test/café"))),
            "{inl:?}"
        );
        assert_eq!(texts(&f).last().map(String::as_str), Some("Normal:Café"));
    }

    /// A hand-written RTF with tracked changes: Alice inserts "added ", Bob deletes "gone", and
    /// "both" is inserted by Alice then deleted by Bob.
    pub(crate) const TRACKED: &[u8] = br"{\rtf1\ansi\deff0{\fonttbl{\f0 Arial;}}{\*\revtbl {Unknown;}{Alice;}{Bob;}}
\pard Keep {\revised\revauth1\revdttm-1480361314 added }text{\deleted\revauthdel2\revdttmdel-2016341499  gone} end{\revised\revauth1\revdttm-1480361314\deleted\revauthdel2\revdttmdel-2016341499  both}.\par}";

    /// (text, insertion (author, date), deletion (author, date)) of each run of the first paragraph.
    #[allow(clippy::type_complexity)]
    fn tracked_runs(doc: &Document) -> Vec<(String, Option<(String, String)>, Option<(String, String)>)> {
        let rev = |i: Option<u32>, kind: wordcraft_doc::RevisionKind| {
            i.map(|i| {
                let r = doc.revisions.get(i as usize).unwrap();
                assert_eq!(r.kind, kind);
                (r.author.clone(), r.date.clone())
            })
        };
        let Some(wordcraft_doc::Block::Para(p)) = doc.body.first().map(|b| &**b) else { panic!("no paragraph") };
        p.run_ranges()
            .map(|(r, cp)| {
                (p.text[r].to_string(), rev(cp.ins, wordcraft_doc::RevisionKind::Insert), rev(cp.del, wordcraft_doc::RevisionKind::Delete))
            })
            .collect()
    }

    fn expected_tracked() -> Vec<(String, Option<(String, String)>, Option<(String, String)>)> {
        let a = Some(("Alice".to_string(), "2024-03-15T10:30:00Z".to_string()));
        let b = Some(("Bob".to_string(), "2025-01-02T08:05:00Z".to_string()));
        vec![
            ("Keep ".into(), None, None),
            ("added ".into(), a.clone(), None),
            ("text".into(), None, None),
            (" gone".into(), None, b.clone()),
            (" end".into(), None, None),
            (" both".into(), a, b),
            (".".into(), None, None),
        ]
    }

    #[test]
    fn tracked_changes_import_with_authors_and_dates() {
        let doc = import(TRACKED).unwrap();
        assert_eq!(tracked_runs(&doc), expected_tracked());
        // One revision per (kind, author, date).
        assert_eq!(doc.revisions.len(), 2);
    }

    #[test]
    fn tracked_changes_survive_export_and_import() {
        let doc = import(TRACKED).unwrap();
        let rtf = export(&doc);
        assert!(rtf.contains("{\\*\\revtbl {Unknown;}{Alice;}{Bob;}}"), "{rtf}");
        assert!(rtf.contains("\\deleted\\revauthdel2\\revdttmdel-2016341499"), "{rtf}");
        let back = import(rtf.as_bytes()).unwrap();
        assert_eq!(tracked_runs(&back), expected_tracked());
    }

    #[test]
    fn plain_text_export_still_drops_deleted_text() {
        // Only RTF keeps the deletions: the shared flow for other formats leaves them out.
        let doc = import(TRACKED).unwrap();
        let flow = model::from_doc(&doc);
        assert_eq!(texts(&flow), vec!["Normal:Keep added text end."]);
    }

    #[test]
    fn dttm_converts_to_and_from_iso() {
        assert_eq!(dttm_to_iso(-1480361314i32 as u32).as_deref(), Some("2024-03-15T10:30:00Z"));
        assert_eq!(dttm_to_iso(-2016341499i32 as u32).as_deref(), Some("2025-01-02T08:05:00Z"));
        assert_eq!(iso_to_dttm("2024-03-15T10:30:00Z"), Some(-1480361314i32 as u32));
        assert_eq!(iso_to_dttm("2025-01-02T08:05:59.123+02:00"), Some(-2016341499i32 as u32));
        assert_eq!(iso_to_dttm("2000-02-29T00:00:00Z").and_then(dttm_to_iso).as_deref(), Some("2000-02-29T00:00:00Z"));
        // Zero, out-of-range fields and impossible days are no date.
        assert_eq!(dttm_to_iso(0), None);
        assert_eq!(dttm_to_iso(13 << 16 | 1 << 11 | 100 << 20), None);
        assert_eq!(dttm_to_iso(2 << 16 | 30 << 11 | 101 << 20), None);
        assert_eq!(dttm_to_iso(1 << 16 | 1 << 11 | 100 << 20 | 60), None);
        assert_eq!(iso_to_dttm(""), None);
        assert_eq!(iso_to_dttm("1899-12-31T00:00:00Z"), None);
        assert_eq!(iso_to_dttm("2024-02-30T00:00:00Z"), None);
        assert_eq!(iso_to_dttm("2024-1é-01T00:00:00Z"), None);
        assert_eq!(iso_to_dttm("2024-03-15"), iso_to_dttm("2024-03-15T00:00:00Z"));
    }

    #[test]
    fn hostile_revision_tables_and_indices() {
        // An author index past the table, a negative one, and a malformed table.
        let rtf = br"{\rtf1{\*\revtbl {Unknown;}{Ann}{;}{\b;}}{\revised\revauth99999999 a}{\deleted\revauthdel-5\revdttmdel4294967295 b}{\revised\revauth1 c}\par}";
        let doc = import(rtf).unwrap();
        let runs = tracked_runs(&doc);
        assert_eq!(runs.first().and_then(|r| r.1.clone()), Some(("Unknown".to_string(), String::new())));
        assert_eq!(runs.get(1).and_then(|r| r.2.clone()), Some(("Unknown".to_string(), String::new())));
        assert_eq!(runs.get(2).and_then(|r| r.1.clone()), Some(("Ann".to_string(), String::new())));
        // A huge table is capped, and indices past the cap are "Unknown".
        let mut rtf = String::from("{\\rtf1{\\*\\revtbl ");
        for i in 0..20_000 {
            rtf.push_str(&format!("{{A{i};}}"));
        }
        rtf.push_str("}{\\revised\\revauth15000 x}{\\revised\\revauth9999 y}\\par}");
        let doc = import(rtf.as_bytes()).unwrap();
        let runs = tracked_runs(&doc);
        assert_eq!(runs.first().and_then(|r| r.1.clone()).map(|a| a.0).as_deref(), Some("Unknown"));
        assert_eq!(runs.get(1).and_then(|r| r.1.clone()).map(|a| a.0).as_deref(), Some("A9999"));
        // Unterminated table and revision words outside the body never panic.
        for bad in [&br"{\rtf1{\*\revtbl {Al"[..], br"{\rtf1{\*\revtbl \revised\deleted{x}}y\par}", br"{\rtf1\revauth\revdttm\deleted"] {
            let _ = import(bad);
        }
    }

    #[test]
    fn unicode_author_names_survive_import_and_round_trip() {
        // `\uN` in the author table: "José" and "Дмитрий" (not "Jos?" / "???????").
        let rtf = br"{\rtf1\uc1{\*\revtbl {Unknown;}{Jos\u233?;}{\u1044?\u1084?\u1080?\u1090?\u1088?\u1080?\u1081?;}}{\revised\revauth1 a}{\deleted\revauthdel2 b}\par}";
        let authors = |d: &Document| tracked_runs(d).into_iter().map(|r| (r.1.map(|a| a.0), r.2.map(|a| a.0))).collect::<Vec<_>>();
        let want = vec![(Some("José".to_string()), None), (None, Some("Дмитрий".to_string()))];
        let doc = import(rtf).unwrap();
        assert_eq!(authors(&doc), want);
        let back = import(export(&doc).as_bytes()).unwrap();
        assert_eq!(authors(&back), want);
    }

    #[test]
    fn pard_keeps_revision_marks() {
        // Revision marks are character formatting: `\pard` resets paragraph formatting only.
        let rtf = br"{\rtf1{\*\revtbl {Unknown;}{Bob;}}\deleted\revauthdel1 gone\par\pard more\par}";
        let doc = import(rtf).unwrap();
        let Some(wordcraft_doc::Block::Para(p)) = doc.body.get(1).map(|b| &**b) else { panic!("no second paragraph") };
        assert_eq!(p.text, "more");
        let del = p.props_of_char(0).del.and_then(|i| doc.revisions.get(i as usize));
        assert_eq!(del.map(|r| (r.kind, r.author.as_str())), Some((wordcraft_doc::RevisionKind::Delete, "Bob")));
    }

    /// The body's paragraphs.
    fn doc_paras(doc: &Document) -> Vec<&wordcraft_doc::Paragraph> {
        doc.body
            .iter()
            .filter_map(|b| match &**b {
                wordcraft_doc::Block::Para(p) => Some(p),
                _ => None,
            })
            .collect()
    }

    /// A document of `paras` with `revisions`.
    fn doc_with(paras: Vec<wordcraft_doc::Paragraph>, revisions: Vec<wordcraft_doc::Revision>) -> Document {
        let mut doc = Document::new();
        doc.body = paras.into_iter().map(wordcraft_doc::para_block).collect();
        doc.revisions = revisions.into();
        doc
    }

    /// Kind, author and date of revision `i`.
    fn rev_of(doc: &Document, i: Option<u32>) -> Option<(wordcraft_doc::RevisionKind, String, String)> {
        i.and_then(|i| doc.revisions.get(i as usize)).map(|r| (r.kind, r.author.clone(), r.date.clone()))
    }

    #[test]
    fn character_formatting_change_round_trips() {
        use wordcraft_doc::props::{CharProps, PropChange};
        use wordcraft_doc::{Revision, RevisionKind};
        // "Bold" was made bold by Alice; before, it was plain italic.
        let old = CharProps { italic: Some(true), ..Default::default() };
        let cp = CharProps { bold: Some(true), fmt_change: PropChange::boxed(0, old), ..Default::default() };
        let doc = doc_with(
            vec![wordcraft_doc::Paragraph::with_text("Bold", cp)],
            vec![Revision::new(RevisionKind::Format, "Alice", "2024-03-15T10:30:00Z")],
        );
        let rtf = export(&doc);
        assert!(rtf.contains("\\crauth1\\crdate-1480361314"), "{rtf}");
        assert!(rtf.contains("{\\*\\oldcprops"), "{rtf}");
        let back = import(rtf.as_bytes()).unwrap();
        let paras = doc_paras(&back);
        let p = paras.first().unwrap();
        assert_eq!(p.text, "Bold");
        let cp = p.props_of_char(0);
        assert_eq!(cp.bold, Some(true));
        let change = cp.fmt_change.as_deref().expect("formatting change read back");
        assert_eq!(rev_of(&back, Some(change.rev)), Some((RevisionKind::Format, "Alice".into(), "2024-03-15T10:30:00Z".into())));
        assert_eq!(change.old.italic, Some(true));
        assert_ne!(change.old.bold, Some(true));
    }

    #[test]
    fn paragraph_formatting_change_round_trips() {
        use wordcraft_doc::props::{CharProps, ParaProps, PropChange};
        use wordcraft_doc::{Align, Revision, RevisionKind};
        // Bob centred a right-aligned paragraph.
        let mut p = wordcraft_doc::Paragraph::with_text("Centred", CharProps::default());
        p.props.align = Some(Align::Center);
        p.props.fmt_change = PropChange::boxed(0, ParaProps { align: Some(Align::Right), ..Default::default() });
        let doc = doc_with(vec![p], vec![Revision::new(RevisionKind::Format, "Bob", "2025-01-02T08:05:00Z")]);
        let rtf = export(&doc);
        assert!(rtf.contains("{\\*\\oldpprops"), "{rtf}");
        assert!(rtf.contains("\\prauth1\\prdate-2016341499"), "{rtf}");
        let back = import(rtf.as_bytes()).unwrap();
        let paras = doc_paras(&back);
        let p = paras.first().unwrap();
        assert_eq!(p.text, "Centred");
        assert_eq!(p.props.align, Some(Align::Center));
        let change = p.props.fmt_change.as_deref().expect("paragraph formatting change read back");
        assert_eq!(rev_of(&back, Some(change.rev)), Some((RevisionKind::Format, "Bob".into(), "2025-01-02T08:05:00Z".into())));
        assert_eq!(change.old.align, Some(Align::Right));
    }

    #[test]
    fn paragraph_mark_revisions_round_trip() {
        use wordcraft_doc::props::CharProps;
        use wordcraft_doc::{Revision, RevisionKind};
        // Bob deleted the mark after "One" (joining it to "Two"); Alice inserted the one after "Two".
        let mut one = wordcraft_doc::Paragraph::with_text("One", CharProps::default());
        one.mark.del = Some(0);
        let mut two = wordcraft_doc::Paragraph::with_text("Two", CharProps::default());
        two.mark.ins = Some(1);
        let three = wordcraft_doc::Paragraph::with_text("Three", CharProps::default());
        let doc = doc_with(
            vec![one, two, three],
            vec![
                Revision::new(RevisionKind::Delete, "Bob", "2025-01-02T08:05:00Z"),
                Revision::new(RevisionKind::Insert, "Alice", "2024-03-15T10:30:00Z"),
            ],
        );
        let rtf = export(&doc);
        let back = import(rtf.as_bytes()).unwrap();
        let paras = doc_paras(&back);
        let texts: Vec<&str> = paras.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(texts.get(..3), Some(&["One", "Two", "Three"][..]), "{rtf}");
        let marks: Vec<_> = paras.iter().take(3).map(|p| (rev_of(&back, p.mark.ins), rev_of(&back, p.mark.del))).collect();
        assert_eq!(
            marks,
            vec![
                (None, Some((RevisionKind::Delete, "Bob".into(), "2025-01-02T08:05:00Z".into()))),
                (Some((RevisionKind::Insert, "Alice".into(), "2024-03-15T10:30:00Z".into())), None),
                (None, None),
            ],
            "{rtf}"
        );
    }

    #[test]
    fn formatting_revisions_read_as_the_spec_writes_them() {
        use wordcraft_doc::{Align, RevisionKind};
        // RTF 1.9.1 "Revision Marks": `\crauth`/`\crdate` with `{\*\oldcprops …}` on a run,
        // `\prauth`/`\prdate` with `{\*\oldpprops …}` on a paragraph, and a `\par` inside a
        // `\revised` group.
        let rtf = br"{\rtf1\ansi{\fonttbl{\f0 Arial;}}{\*\revtbl {Unknown;}{Alice;}{Bob;}}
\pard\qc\prauth2\prdate-2016341499{\*\oldpprops \pard\ql}Plain {\b\crauth1\crdate-1480361314{\*\oldcprops \plain\i}bold}\par
\pard Next{\revised\revauth1\revdttm-1480361314 \par}After\par}";
        let doc = import(rtf).unwrap();
        let paras = doc_paras(&doc);
        let texts: Vec<&str> = paras.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(texts.get(..3), Some(&["Plain bold", "Next", "After"][..]));
        let p = paras.first().unwrap();
        assert_eq!(p.props.align, Some(Align::Center));
        let pc = p.props.fmt_change.as_deref().expect("paragraph change");
        assert_eq!(rev_of(&doc, Some(pc.rev)), Some((RevisionKind::Format, "Bob".into(), "2025-01-02T08:05:00Z".into())));
        assert_eq!(pc.old.align, Some(Align::Left));
        assert!(p.props_of_char(0).fmt_change.is_none());
        let cp = p.props_of_char(6);
        assert_eq!(cp.bold, Some(true));
        let cc = cp.fmt_change.as_deref().expect("character change");
        assert_eq!(rev_of(&doc, Some(cc.rev)), Some((RevisionKind::Format, "Alice".into(), "2024-03-15T10:30:00Z".into())));
        assert_eq!(cc.old.italic, Some(true));
        assert_ne!(cc.old.bold, Some(true));
        let next = paras.get(1).unwrap();
        assert_eq!(rev_of(&doc, next.mark.ins), Some((RevisionKind::Insert, "Alice".into(), "2024-03-15T10:30:00Z".into())));
        assert!(paras.first().unwrap().mark.ins.is_none());
        assert!(paras.get(2).unwrap().mark.ins.is_none());
    }

    #[test]
    fn list_item_with_a_formatting_change_keeps_its_list_on_reject() {
        use model::{FmtChange, ListInfo};
        // A numbered item Alice centred (it was left-aligned), and a second plain item.
        let li = Some(ListInfo { ordered: true, level: 0, start: 1, num: 0 });
        let mark = RevMark { author: "Alice".into(), date: "2024-03-15T10:30:00Z".into(), id: None };
        let old = Para { list: li, align: Some(Align::Left), ..Default::default() };
        let mut item = Para { list: li, align: Some(Align::Center), fmt_change: Some(Box::new(FmtChange { mark, old })), ..Default::default() };
        item.push_text("Item", &Fmt::default());
        let mut next = Para { list: li, ..Default::default() };
        next.push_text("Next", &Fmt::default());
        let flow = Flow { blocks: vec![FBlock::Para(item), FBlock::Para(next)], ..Default::default() };
        let check = |doc: &Document, what: &str| {
            let paras = doc_paras(doc);
            let p = paras.first().unwrap();
            assert!(p.props.numbering.is_some(), "{what}: the item is in a list");
            let change = p.props.fmt_change.as_deref().unwrap_or_else(|| panic!("{what}: change kept"));
            assert_eq!(change.old.align, Some(Align::Left), "{what}");
            // Reject puts the old properties back: the item stays in its list, with its style.
            let rejected = change.old.formatting();
            assert_eq!(rejected.numbering, p.props.numbering, "{what}");
            assert_eq!(rejected.style, p.props.style, "{what}");
        };
        let doc = model::to_doc(&flow);
        check(&doc, "flow to document");
        let rtf = export(&doc);
        check(&import(rtf.as_bytes()).unwrap(), &format!("RTF round trip\n{rtf}"));
    }

    #[test]
    fn paragraph_that_was_a_list_item_gets_its_old_list_back_on_reject() {
        use model::{FmtChange, ListInfo};
        // Alice took the paragraph out of a numbered list: it is no list item now, but was one.
        let mark = RevMark { author: "Alice".into(), date: "2024-03-15T10:30:00Z".into(), id: None };
        let old = Para { list: Some(ListInfo { ordered: true, level: 0, start: 1, num: 0 }), ..Default::default() };
        let mut item = Para { fmt_change: Some(Box::new(FmtChange { mark, old })), ..Default::default() };
        item.push_text("Item", &Fmt::default());
        let flow = Flow { blocks: vec![FBlock::Para(item)], ..Default::default() };
        let doc = model::to_doc(&flow);
        let paras = doc_paras(&doc);
        let p = paras.first().unwrap();
        assert!(p.props.numbering.is_none());
        let change = p.props.fmt_change.as_deref().expect("change kept");
        assert!(change.old.formatting().numbering.is_some(), "Reject restores the list");
    }

    #[test]
    fn numbered_item_made_bulleted_gets_its_numbered_list_back_on_reject() {
        use model::{FmtChange, ListInfo};
        let mark = RevMark { author: "Alice".into(), date: "2024-03-15T10:30:00Z".into(), id: None };
        let old = Para { list: Some(ListInfo { ordered: true, level: 0, start: 1, num: 0 }), ..Default::default() };
        let mut item = Para {
            list: Some(ListInfo { ordered: false, level: 0, start: 1, num: 0 }),
            fmt_change: Some(Box::new(FmtChange { mark, old })),
            ..Default::default()
        };
        item.push_text("Item", &Fmt::default());
        let flow = Flow { blocks: vec![FBlock::Para(item)], ..Default::default() };
        let doc = model::to_doc(&flow);
        let paras = doc_paras(&doc);
        let p = paras.first().unwrap();
        let change = p.props.fmt_change.as_deref().expect("change kept");
        let (now, was) = (p.props.numbering.unwrap(), change.old.formatting().numbering.unwrap());
        assert_ne!(now.num, was.num, "the old list is a list of its own");
    }

    #[test]
    fn heading_formatting_change_has_no_style_formatting_in_the_old_formatting() {
        // A heading's runs repeat its style's bold and size; the old formatting does too.
        let rtf = br"{\rtf1{\stylesheet{\s0 Normal;}{\s1 heading 1;}}{\*\revtbl {Unknown;}{Alice;}}
\pard\s1\b\fs32 {\i\crauth1{\*\oldcprops \plain\b\fs32}Head}\par}";
        let doc = import(rtf).unwrap();
        let paras = doc_paras(&doc);
        let cp = paras.first().unwrap().props_of_char(0);
        let old = cp.fmt_change.as_deref().map(|c| c.old.clone()).expect("change kept");
        assert_eq!((old.bold, old.size), (cp.bold, cp.size));
    }

    #[test]
    fn word_oldcprops_hold_only_the_changed_properties() {
        use wordcraft_doc::RevisionKind;
        // Word for Mac 16.113 saving tracked formatting changes as RTF: "beta" made bold,
        // "gamma" (bold) grown from 12 to 16 pt. `\oldcprops` holds only what changed, with
        // `\crauth`/`\crdate` inside the group; the rest of the old formatting is the run's.
        let rtf = br"{\rtf1\ansi\deff0{\fonttbl{\f0 Times New Roman;}{\f1 Arial;}}{\*\revtbl {Unknown;}{Alice;}}
\pard\plain \f1\fs24 alpha {\f1\fs24\b\insrsid12079894\charrsid12079894 {\*\oldcprops \b0\crauth1\crdate-2014675576\insrsid12079894\charrsid12079894}beta} {\b\f1\fs32 {\*\oldcprops \fs24\crauth1\crdate-2014675576\insrsid12079894\charrsid12079894}gamma}\par}";
        let doc = import(rtf).unwrap();
        let paras = doc_paras(&doc);
        let p = paras.first().unwrap();
        assert_eq!(p.text, "alpha beta gamma");
        let word_rev = Some((RevisionKind::Format, "Alice".to_string(), "2026-10-15T22:08:00Z".to_string()));
        // beta: Reject takes the bold off; font and size stay.
        let beta = p.props_of_char(6);
        assert_eq!(beta.bold, Some(true));
        let old = beta.fmt_change.as_deref().expect("beta's change");
        assert_eq!(rev_of(&doc, Some(old.rev)), word_rev);
        assert_ne!(old.old.bold, Some(true), "{:?}", old.old);
        // 12 pt is the document's own size, so it isn't on the run.
        let old_size = doc.styles.resolve_char(None, &old.old).size;
        assert_eq!((old.old.font.as_deref(), old_size), (beta.font.as_deref(), 12.0), "{:?}", old.old);
        // gamma: Reject puts 12 pt back; bold and font stay.
        let gamma = p.props_of_char(11);
        assert_eq!(gamma.size, Some(16.0));
        let old = gamma.fmt_change.as_deref().expect("gamma's change");
        assert_eq!(rev_of(&doc, Some(old.rev)), word_rev);
        let old_size = doc.styles.resolve_char(None, &old.old).size;
        assert_eq!((old.old.bold, old.old.font.as_deref(), old_size), (Some(true), gamma.font.as_deref(), 12.0), "{:?}", old.old);
        assert_eq!(gamma.font.as_deref(), Some("Arial"));
    }

    #[test]
    fn word_oldpprops_hold_the_full_old_paragraph_formatting() {
        use wordcraft_doc::{Align, RevisionKind};
        // Word for Mac 16.113: a paragraph centred with tracking on. `\oldpprops` is the full
        // old set from `\pard`; `\prauth`/`\prdate` are on the paragraph.
        let rtf = br"{\rtf1\ansi\deff0{\fonttbl{\f0 Times New Roman;}}{\*\revtbl {Unknown;}{Alice;}}
\pard\plain \ltrpar\qc \li0\ri0\sa160\sl278\slmult1\widctlpar\wrapdefault\aspalpha\aspnum\faauto\adjustright\rin0\lin0\itap0\prauth1\prdate-2014675576{\*\oldpprops \pard \ltrpar\ql \li0\ri0\sa160\sl278\slmult1\widctlpar\wrapdefault\aspalpha\aspnum\faauto\adjustright\rin0\lin0\itap0\pararsid12079894}\fs24 Centred\par}";
        let doc = import(rtf).unwrap();
        let paras = doc_paras(&doc);
        let p = paras.first().unwrap();
        assert_eq!(p.text, "Centred");
        assert_eq!(p.props.align, Some(Align::Center));
        let c = p.props.fmt_change.as_deref().expect("paragraph change");
        assert_eq!(rev_of(&doc, Some(c.rev)), Some((RevisionKind::Format, "Alice".into(), "2026-10-15T22:08:00Z".into())));
        assert_eq!(c.old.align, Some(Align::Left));
        assert_eq!(c.old.space_after, p.props.space_after);
        assert_eq!(c.old.line_spacing, p.props.line_spacing);
        assert!(p.props.space_after.is_some());
    }

    #[test]
    fn oldcprops_are_written_as_the_differences() {
        use wordcraft_doc::props::{CharProps, PropChange};
        use wordcraft_doc::{Revision, RevisionKind};
        let rev = || vec![Revision::new(RevisionKind::Format, "Alice", "2024-03-15T10:30:00Z")];
        // Made bold: the group holds `\b0` and who changed it, nothing else.
        let old = CharProps { font: Some("Arial".into()), size: Some(14.0), ..Default::default() };
        let cp =
            CharProps { bold: Some(true), font: Some("Arial".into()), size: Some(14.0), fmt_change: PropChange::boxed(0, old), ..Default::default() };
        let rtf = export(&doc_with(vec![wordcraft_doc::Paragraph::with_text("Bold", cp)], rev()));
        assert!(rtf.contains("{\\*\\oldcprops \\b0\\crauth1\\crdate-1480361314}"), "{rtf}");
        // Several changes, on and off, round-trip.
        let red = wordcraft_doc::props::TextColor::Rgb(wordcraft_doc::props::Rgb(255, 0, 0));
        let old = CharProps {
            italic: Some(true),
            underline: Some(wordcraft_doc::props::Underline::Single),
            size: Some(14.0),
            color: Some(red),
            font: Some("Arial".into()),
            ..Default::default()
        };
        let cp = CharProps {
            bold: Some(true),
            size: Some(16.0),
            font: Some("Courier New".into()),
            fmt_change: PropChange::boxed(0, old.clone()),
            ..Default::default()
        };
        let rtf = export(&doc_with(vec![wordcraft_doc::Paragraph::with_text("Mixed", cp)], rev()));
        let back = import(rtf.as_bytes()).unwrap();
        let paras = doc_paras(&back);
        let cp = paras.first().unwrap().props_of_char(0);
        assert_eq!((cp.bold, cp.size), (Some(true), Some(16.0)), "{rtf}");
        let got = &cp.fmt_change.as_deref().expect("change read back").old;
        assert_ne!(got.bold, Some(true), "{rtf}");
        assert_eq!(
            (got.italic, got.underline, got.size, got.color, got.font.as_deref()),
            (old.italic, old.underline, old.size, old.color, old.font.as_deref()),
            "{rtf}"
        );
    }

    #[test]
    fn old_formatting_in_styled_paragraphs_is_the_styles() {
        use model::{FmtChange, Kind};
        let mark = || RevMark { author: "Alice".into(), date: "2024-03-15T10:30:00Z".into(), id: None };
        // A heading 2 run grown to 20 pt and a code run grown to 14 pt, both from no direct
        // formatting: Reject gives back the style's size, not RTF's default 12 pt. (A code run's
        // own font doesn't reach the flow from a document, so the code font is checked below.)
        let mut head = Para { kind: Kind::Heading(2), ..Default::default() };
        head.push_text(
            "Head",
            &Fmt { size: Some(20.0), fmt_change: Some(Box::new(FmtChange { mark: mark(), old: Fmt::default() })), ..Default::default() },
        );
        let mut code = Para { kind: Kind::Code, ..Default::default() };
        code.push_text(
            "let x",
            &Fmt { size: Some(14.0), fmt_change: Some(Box::new(FmtChange { mark: mark(), old: Fmt::default() })), ..Default::default() },
        );
        let flow = Flow { blocks: vec![FBlock::Para(head), FBlock::Para(code)], ..Default::default() };
        let rtf = export(&model::to_doc(&flow));
        let back = parse(rtf.as_bytes()).unwrap();
        let runs: Vec<&Fmt> = back
            .blocks
            .iter()
            .filter_map(|b| match b {
                FBlock::Para(p) => p.inlines.first().and_then(|i| if let Inline::Text(_, f) = i { Some(f) } else { None }),
                _ => None,
            })
            .collect();
        let head = runs.first().expect("heading run");
        // The import takes a heading's direct size as the style's (as on main); the old size
        // written is the style's, so Reject gives it whichever way the import reads it.
        assert!(rtf.contains("{\\*\\oldcprops \\fs32\\crauth1"), "{rtf}");
        let old = &head.fmt_change.as_deref().expect("heading change").old;
        assert!(old.size.is_none_or(|s| s == 16.0), "{old:?}\n{rtf}");
        let code = runs.get(1).expect("code run");
        assert!(rtf.contains("{\\*\\oldcprops \\fs20\\crauth1"), "{rtf}");
        let old = &code.fmt_change.as_deref().expect("code change").old;
        assert!(old.size.is_none_or(|s| s == 10.0), "{old:?}\n{rtf}");
        assert!(old.font.is_none() || old.code, "{old:?}\n{rtf}");
    }

    #[test]
    fn old_formatting_in_a_code_paragraph_has_the_code_font() {
        use model::{FmtChange, Kind};
        // A code run set in Arial from no direct font: the old font written is the code font.
        let mark = RevMark { author: "Alice".into(), date: String::new(), id: None };
        let mut p = Para { kind: Kind::Code, ..Default::default() };
        p.push_text(
            "x",
            &Fmt { font: Some("Arial".into()), fmt_change: Some(Box::new(FmtChange { mark, old: Fmt::default() })), ..Default::default() },
        );
        let mut w = Writer { t: Tables { fonts: vec!["Aptos".into()], colors: Vec::new() }, ..Default::default() };
        let mut out = String::new();
        w.para(&p, false, "\\par", &mut out);
        let mono = w.t.font(model::MONO_FONT);
        assert!(out.contains(&format!("{{\\*\\oldcprops \\f{mono}\\crauth1}}")), "{out}");
    }

    /// The text runs of `rtf`'s paragraphs, in order, with their formatting.
    fn text_runs(rtf: &[u8]) -> Vec<(String, Fmt)> {
        let f = parse(rtf).unwrap();
        f.blocks
            .iter()
            .filter_map(|b| if let FBlock::Para(p) = b { Some(p) } else { None })
            .flat_map(|p| p.inlines.iter())
            .filter_map(|i| if let Inline::Text(t, f) = i { Some((t.clone(), f.clone())) } else { None })
            .collect()
    }

    /// The formatting of the run whose text is `t`.
    fn run_fmt<'a>(runs: &'a [(String, Fmt)], t: &str) -> &'a Fmt {
        runs.iter().find(|r| r.0 == t).map(|r| &r.1).unwrap_or_else(|| panic!("no run {t:?} in {runs:?}"))
    }

    #[test]
    fn heading_and_code_runs_take_their_style_formatting_on_import() {
        // A stylesheet entry without formatting words (WordCraft's older files, minimal
        // stylesheets): WordCraft's own heading and code formatting stand in for the style's.
        let rtf = br"{\rtf1\ansi{\fonttbl{\f0 Times New Roman;}{\f1 Arial;}{\f2 Courier New;}}{\stylesheet{\s0 Normal;}{\s2 heading 2;}{\s9 Code;}}
\pard\s2\b\fs32 Head\par
\pard\s2\b\fs26 Small\par
\pard\s9\f2\b\fs21 code\par
\pard\s9\f1\fs21 arial\par}";
        let runs = text_runs(rtf);
        let head = run_fmt(&runs, "Head");
        assert_eq!((head.size, head.bold), (None, false));
        // 13 pt isn't heading 2's 16 pt: a size set by hand.
        let small = run_fmt(&runs, "Small");
        assert_eq!((small.size, small.bold), (Some(13.0), false));
        let code = run_fmt(&runs, "code");
        assert_eq!((code.size, code.bold, code.font.as_deref(), code.code), (None, false, None, false));
        // Arial isn't the code font: set by hand.
        let arial = run_fmt(&runs, "arial");
        assert_eq!((arial.size, arial.font.as_deref(), arial.code), (None, Some("Arial"), false));
    }

    #[test]
    fn heading_runs_are_compared_with_the_files_heading_style() {
        // Word writes resolved values: a 13 pt bold Heading 2 has `\b\fs26` in its stylesheet
        // entry and on its runs. Only what differs from the entry is direct formatting.
        let rtf = br"{\rtf1\ansi{\fonttbl{\f0 Times New Roman;}}{\stylesheet{\ql \f0\fs24 Normal;}
{\s2\ql \keepn\outlinelevel1 \b\fs26 \sbasedon0 \snext0 heading 2;}{\s3\ql \keepn\b0\fs24 \sbasedon0 \snext0 heading 3;}}
\pard\s2\b\fs26 Head\par
\pard\s2\b\fs40 Big\par
\pard\s3\b\fs24 Bolded\par}";
        let runs = text_runs(rtf);
        let head = run_fmt(&runs, "Head");
        assert_eq!((head.size, head.bold), (None, false));
        let big = run_fmt(&runs, "Big");
        assert_eq!((big.size, big.bold), (Some(20.0), false));
        // Heading 3 isn't bold in this file: the bold is the user's.
        let bolded = run_fmt(&runs, "Bolded");
        assert_eq!((bolded.size, bolded.bold), (None, true));
    }

    #[test]
    fn style_formatting_is_resolved_through_sbasedon() {
        // LibreOffice's stylesheet: Heading 2 is based on Heading, which sets the boldness and
        // font; Code is based on a style that sets the font.
        let rtf = br"{\rtf1\ansi{\fonttbl{\f0 Liberation Serif;}{\f1 Liberation Sans;}{\f2 Iosevka;}{\f3 Courier New;}}
{\stylesheet{\s0\f0\fs24 Normal;}{\s1\sbasedon0\snext2\f1\b0\fs28 Heading;}{\s2\sbasedon1\snext3\ql\fs32 Heading 2;}
{\s10\sbasedon0\f2\fs20 Source Base;}{\s9\sbasedon10 Code;}}
\pard\s2\f1\fs32 Plain\par
\pard\s2\f1\b\fs32 Bolded\par
\pard\s9\f2\fs20 base\par
\pard\s9\f3\fs20 courier\par}";
        let runs = text_runs(rtf);
        let plain = run_fmt(&runs, "Plain");
        assert_eq!((plain.size, plain.bold), (None, false));
        // Heading isn't bold, so neither is Heading 2.
        let bolded = run_fmt(&runs, "Bolded");
        assert_eq!((bolded.size, bolded.bold), (None, true));
        let base = run_fmt(&runs, "base");
        assert_eq!((base.size, base.font.as_deref(), base.code), (None, None, false));
        // Code's font is Iosevka here, so Courier New was set by hand.
        let courier = run_fmt(&runs, "courier");
        assert_eq!((courier.size, courier.font.as_deref(), courier.code), (None, None, true));
    }

    #[test]
    fn code_runs_in_the_files_code_font_have_no_direct_font() {
        let rtf =
            br"{\rtf1\ansi{\fonttbl{\f0 Times New Roman;}{\f1 Courier New;}{\f2 Arial;}}{\stylesheet{\s0 Normal;}{\s9\sbasedon0\sa0\f1\fs21 Code;}}
\pard\s9\f1\fs21 mono\par
\pard\s9\f2\fs21 arial\par}";
        let runs = text_runs(rtf);
        let mono = run_fmt(&runs, "mono");
        assert_eq!((mono.size, mono.font.as_deref(), mono.code), (None, None, false));
        let arial = run_fmt(&runs, "arial");
        assert_eq!((arial.size, arial.font.as_deref(), arial.code), (None, Some("Arial"), false));
    }

    #[test]
    fn hostile_sbasedon_chains_are_harmless() {
        let mut chain = String::new();
        // s100 (heading 5) based on s101 … s139, the last one not bold: past the bound, so
        // heading 5 takes WordCraft's bold.
        for i in 100..140 {
            let name = if i == 100 { "heading 5".to_string() } else { format!("x{i}") };
            let b0 = if i == 139 { "\\b0" } else { "" };
            chain.push_str(&format!("{{\\s{i}\\sbasedon{}{b0} {name};}}", i + 1));
        }
        let rtf = format!(
            r"{{\rtf1{{\stylesheet{{\s0 Normal;}}{{\s1\sbasedon1 heading 1;}}{{\s3\sbasedon4\b0 heading 3;}}{{\s4\sbasedon3 heading 4;}}
{{\s6\sbasedon-5 heading 6;}}{{\s2\sbasedon2147483647\fs-40 heading 2;}}{{\s-2147483648\sbasedon-2147483648 Title;}}{chain}}}
\pard\s1\b\fs40 one\par
\pard\s3\b\fs24 three\par
\pard\s4\b\fs24 four\par
\pard\s6\b\fs22 six\par
\pard\s2\b\fs32 two\par
\pard\s100\b\fs24 five\par
\pard\s-2147483648\fs56 title\par}}"
        );
        let runs = text_runs(rtf.as_bytes());
        // Self-based heading 1: WordCraft's values.
        assert_eq!((run_fmt(&runs, "one").size, run_fmt(&runs, "one").bold), (None, false));
        // A loop between heading 3 and 4: both take heading 3's `\b0`.
        assert!(run_fmt(&runs, "three").bold);
        assert!(run_fmt(&runs, "four").bold);
        assert_eq!((run_fmt(&runs, "six").size, run_fmt(&runs, "six").bold), (None, false));
        assert_eq!((run_fmt(&runs, "two").size, run_fmt(&runs, "two").bold), (None, false));
        assert!(!run_fmt(&runs, "five").bold);
        let _ = run_fmt(&runs, "title");
    }

    #[test]
    fn a_word_365_heading_is_not_bold_so_a_bold_run_there_is_the_users() {
        // Word 365's Heading 1 isn't bold: its entry sets the font and size but no `\b`, so a
        // bold run, or a tracked change to or from bold, is the user's.
        let rtf = br"{\rtf1\ansi{\fonttbl{\f1 Aptos;}{\f2 Aptos Display;}}{\colortbl;\red15\green71\blue97;}
{\stylesheet{\ql \f1\fs24 Normal;}{\s1\ql \keepn\outlinelevel0 \f2\fs40\cf1 \sbasedon0 \snext0 heading 1;}}
{\*\revtbl {Unknown;}{Alice;}}
\pard\s1\f2\fs40 Plain\par
\pard\s1\f2\b\fs40 Bold\par
\pard\s1\f2\fs40 {\b{\*\oldcprops \b0\crauth1}Bolded}{\b0{\*\oldcprops \b\crauth1}Unbolded}\par}";
        let runs = text_runs(rtf);
        let plain = run_fmt(&runs, "Plain");
        assert_eq!((plain.size, plain.bold), (None, false));
        let bold = run_fmt(&runs, "Bold");
        assert_eq!((bold.size, bold.bold), (None, true));
        let bolded = run_fmt(&runs, "Bolded");
        let old = &bolded.fmt_change.as_deref().expect("change kept").old;
        assert_eq!((bolded.bold, old.bold, old.size), (true, false, None));
        let unbolded = run_fmt(&runs, "Unbolded");
        let old = &unbolded.fmt_change.as_deref().expect("change kept").old;
        assert_eq!((unbolded.bold, old.bold), (false, true));
    }

    #[test]
    fn a_style_chain_without_a_size_has_rtfs_default_size() {
        // The entries carry formatting words but no `\fs`: the style's size is RTF's 12 pt.
        let rtf = br"{\rtf1\ansi{\fonttbl{\f0 Times New Roman;}}{\stylesheet{\s0\f0 Normal;}{\s2\sbasedon0\b heading 2;}}
\pard\s2\b\fs24 Twelve\par
\pard\s2\b\fs40 Twenty\par}";
        let runs = text_runs(rtf);
        let twelve = run_fmt(&runs, "Twelve");
        assert_eq!((twelve.size, twelve.bold), (None, false));
        let twenty = run_fmt(&runs, "Twenty");
        assert_eq!((twenty.size, twenty.bold), (Some(20.0), false));
    }

    #[test]
    fn a_code_paragraph_round_trips_without_a_direct_code_font() {
        // WordCraft's Code entry has no `\f` (the code font is on the paragraph): the code font
        // stands in for the style's.
        let mut code = Para { kind: Kind::Code, ..Default::default() };
        code.push_text("let x", &Fmt::default());
        let flow = Flow { blocks: vec![FBlock::Para(code)], ..Default::default() };
        let rtf = export(&model::to_doc(&flow));
        let runs = text_runs(rtf.as_bytes());
        let f = run_fmt(&runs, "let x");
        assert_eq!((f.size, f.bold, f.code, f.font.as_deref()), (None, false, false, None), "{rtf}");
    }

    #[test]
    fn a_stylesheet_entry_without_a_number_is_normal() {
        // An entry without `\sN` is style 0; it doesn't replace the entry before it.
        let rtf = br"{\rtf1\ansi{\stylesheet{\s2\b\fs26 heading 2;}{\b0\fs30 Normal;}}
\pard\s2\b\fs26 Head\par
\pard\s2\b\fs30 Other\par}";
        let runs = text_runs(rtf);
        let head = run_fmt(&runs, "Head");
        assert_eq!((head.size, head.bold), (None, false));
        let other = run_fmt(&runs, "Other");
        assert_eq!((other.size, other.bold), (Some(15.0), false));
    }

    #[test]
    fn a_heading_size_set_by_hand_survives_in_the_old_formatting() {
        // Reject puts back a size set by hand: it isn't the file's heading size.
        let rtf = br"{\rtf1\ansi{\fonttbl{\f0 Times New Roman;}}{\stylesheet{\ql \fs24 Normal;}{\s2\ql \b\fs26 \sbasedon0 \snext0 heading 2;}}
{\*\revtbl {Unknown;}{Alice;}}
\pard\s2 {\b\fs26{\*\oldcprops \fs40\crauth1}Shrunk}{\b\fs40{\*\oldcprops \fs26\crauth1}Grown}\par}";
        let runs = text_runs(rtf);
        let shrunk = run_fmt(&runs, "Shrunk");
        assert_eq!(shrunk.size, None);
        let old = &shrunk.fmt_change.as_deref().expect("change kept").old;
        assert_eq!((old.size, old.bold), (Some(20.0), false));
        let grown = run_fmt(&runs, "Grown");
        assert_eq!(grown.size, Some(20.0));
        let old = &grown.fmt_change.as_deref().expect("change kept").old;
        assert_eq!((old.size, old.bold), (None, false));
    }

    #[test]
    fn pard_inside_oldcprops_keeps_the_words_before_it() {
        let doc = import(br"{\rtf1{\*\revtbl {Unknown;}{Alice;}}{\b{\*\oldcprops \i\crauth1\pard\b0}x}\par}").unwrap();
        let paras = doc_paras(&doc);
        let cp = paras.first().unwrap().props_of_char(0);
        let c = cp.fmt_change.as_deref().expect("change kept");
        assert_eq!(c.old.italic, Some(true));
        assert_ne!(c.old.bold, Some(true));
        assert_eq!(rev_of(&doc, Some(c.rev)).map(|r| r.1).as_deref(), Some("Alice"));
    }

    #[test]
    fn a_section_break_under_a_deletion_has_a_deleted_mark() {
        let rtf = br"{\rtf1{\*\revtbl {Unknown;}{Bob;}}\deleted\revauthdel1 one\sect\pard\plain two\par}";
        let doc = import(rtf).unwrap();
        let paras = doc_paras(&doc);
        assert_eq!(paras.first().map(|p| p.text.as_str()), Some("one"));
        assert_eq!(rev_of(&doc, paras.first().and_then(|p| p.mark.del)).map(|r| r.1).as_deref(), Some("Bob"));
    }

    #[test]
    fn hostile_formatting_revisions_never_panic() {
        let text = |rtf: &[u8]| import(rtf).map(|d| doc_paras(&d).iter().map(|p| p.text.clone()).collect::<Vec<_>>());
        // Old properties without an author: the text is kept and nothing else appears.
        assert_eq!(text(br"{\rtf1{\*\oldcprops \b}x\par}").unwrap().first().map(String::as_str), Some("x"));
        // Huge and negative indices and dates.
        let doc = import(br"{\rtf1{\b\crauth2147483647\crdate4294967295{\*\oldcprops \i}x}\pard\prauth-5\prdate4294967295{\*\oldpprops \qc}y\par}")
            .unwrap();
        let paras = doc_paras(&doc);
        let author = |i: Option<u32>| rev_of(&doc, i).map(|r| r.1);
        assert_eq!(paras.first().map(|p| p.text.as_str()), Some("xy"));
        assert_eq!(author(paras.first().and_then(|p| p.props_of_char(0).fmt_change.as_deref().map(|c| c.rev))).as_deref(), Some("Unknown"));
        // Structure inside old properties is ignored: no paragraphs, cells or text come from it.
        assert_eq!(
            text(br"{\rtf1\pard{\*\oldpprops \pard\qc\par\cell\row\trowd\cellx100 junk}z\par}").unwrap().first().map(String::as_str),
            Some("z")
        );
        assert_eq!(text(br"{\rtf1{\b\crauth1{\*\oldcprops {\*\oldcprops \i}\par x}y}\par}").unwrap().first().map(String::as_str), Some("y"));
        // Border words in old properties don't edit the cell border being defined.
        let f = parse(br"{\rtf1\ansi\trowd\clbrdrt\brdrs\brdrw10{\*\oldpprops \brdrdb\brdrw120\brdrcf1}\cellx2000\pard\intbl a\cell\row}").unwrap();
        let FBlock::Table(t) = &f.blocks[0] else { panic!() };
        let top = t.rows[0][0].borders.and_then(|b| b.top).unwrap();
        assert_eq!((top.style, top.width, top.color), (wordcraft_doc::props::BorderStyle::Single, 0.5, None));
        // Unterminated groups and deep nesting.
        for bad in [
            &br"{\rtf1\pard\prauth1\prdate5{\*\oldpprops \pard\qc"[..],
            br"{\rtf1{\crauth1{\*\oldcprops \b",
            br"{\rtf1\crauth\crdate\prauth\prdate{\*\oldcprops}{\*\oldpprops}",
        ] {
            let _ = import(bad);
        }
        let mut deep = String::from("{\\rtf1\\crauth1");
        for _ in 0..20_000 {
            deep.push_str("{\\*\\oldcprops \\b");
        }
        deep.push_str(" x\\par}");
        let _ = import(deep.as_bytes());
    }

    #[test]
    fn sections_keep_their_page_columns_numbering_and_headers() {
        use wordcraft_doc::section::{NumFormat, SectionStart};
        // A4 portrait → landscape restarting at 1 with its own header → continuous two columns
        // → portrait. A `\sectd` inside a footer group is the footer's, not the body's.
        let rtf = br"{\rtf1\ansi\paperw11906\paperh16838\margl1134\margr1134
\sectd\headery708\footery708
{\header \pard One head\par}
{\footer \pard Page {\field{\*\fldinst PAGE}{\fldrslt 1}}\sectd\par}
\pard First\par\sect
\sectd\lndscpsxn\pgwsxn16838\pghsxn11906\headery708\pgnrestart\pgnstarts1\pgnlcrm\titlepg
{\header \pard Two head\par}
{\headerf \pard Two first\par}
{\footer \pard Two foot\sectd\lndscpsxn\par}
\pard Second\par
\trowd\cellx2000\pard\intbl cell\cell\row
\pard{\sect}
\sectd\lndscpsxn\pgwsxn16838\pghsxn11906\headery708\sbknone\pgnrestart\cols2\colsx567\linebetcol
\pard Third\sect
\sectd\headery708\sbkodd
\pard Fourth\par}";
        let d = import(rtf).unwrap();
        let secs = d.sections();
        assert_eq!(secs.len(), 4, "{secs:?}");
        let s: Vec<&wordcraft_doc::SectionProps> = secs.iter().map(|(_, s)| *s).collect();
        // Page size and orientation; the document's margins apply to every section.
        for (i, land) in [(0, false), (1, true), (2, true), (3, false)] {
            assert_eq!(s[i].landscape, land, "section {i}");
            let (w, h) = if land { (841.9, 595.3) } else { (595.3, 841.9) };
            assert!((s[i].page_w - w).abs() < 0.1 && (s[i].page_h - h).abs() < 0.1, "section {i}: {} x {}", s[i].page_w, s[i].page_h);
            assert!((s[i].margin_left - 56.7).abs() < 0.1, "section {i}");
            assert!((s[i].header - 35.4).abs() < 0.1, "section {i}");
        }
        // Break types.
        assert_eq!(
            s.iter().map(|s| s.start).collect::<Vec<_>>(),
            [SectionStart::NextPage, SectionStart::NextPage, SectionStart::Continuous, SectionStart::OddPage]
        );
        // Columns.
        assert_eq!(s[2].columns.count, 2);
        assert!((s[2].columns.space - 28.35).abs() < 0.01 && s[2].columns.separator);
        assert_eq!(s[0].columns.count, 1);
        assert_eq!(s[3].columns.count, 1);
        // Page numbering: restart at 1 (lower roman) in 2 and 3; section 4 carries on.
        assert_eq!(s.iter().map(|s| s.page_num_start).collect::<Vec<_>>(), [None, Some(1), Some(1), None]);
        assert_eq!(s[1].page_num_format, NumFormat::LowerRoman);
        assert_eq!(s[0].page_num_format, NumFormat::Decimal);
        assert!(!s[0].title_page && s[1].title_page && !s[3].title_page);
        // Headers and footers: sections 1 and 2 have their own; 3 and 4 inherit (none set).
        let text = |id: Option<u32>| {
            let p = id.and_then(|id| d.parts.get(&id)).unwrap();
            p.blocks
                .iter()
                .filter_map(|b| if let wordcraft_doc::Block::Para(p) = &**b { Some(p.text.clone()) } else { None })
                .collect::<Vec<_>>()
                .join("|")
        };
        assert_eq!(text(s[0].headers.default), "One head");
        assert!(text(s[0].footers.default).starts_with("Page"));
        assert_eq!(text(s[1].headers.default), "Two head");
        assert_eq!(text(s[1].headers.first), "Two first");
        assert_eq!(text(s[1].footers.default), "Two foot");
        assert!(s[0].headers.first.is_none());
        for i in [2, 3] {
            assert_eq!((s[i].headers, s[i].footers), Default::default(), "section {i}");
        }
        // Each section ends on its own paragraph, after the text it holds.
        let body_text = |i: usize| match d.body.get(i).map(|b| &**b) {
            Some(wordcraft_doc::Block::Para(p)) => p.text.clone(),
            _ => "<table>".into(),
        };
        assert_eq!(body_text(secs[0].0 - 1), "First");
        assert_eq!(body_text(secs[1].0 - 1), "<table>");
        assert_eq!(body_text(secs[2].0), "Third");
        assert_eq!(body_text(secs[3].0), "Fourth");
        // A landscape document default doesn't turn a section that gives its own portrait page.
        let d = import(br"{\rtf1\ansi\paperw16838\paperh11906\landscape\sectd a\sect\sectd\pgwsxn11906\pghsxn16838 b\par}").unwrap();
        let secs = d.sections();
        assert_eq!(secs.len(), 2);
        assert!(secs[0].1.landscape && secs[0].1.page_w > secs[0].1.page_h, "{:?}", secs[0].1);
        assert!(!secs[1].1.landscape && secs[1].1.page_w < secs[1].1.page_h, "{:?}", secs[1].1);
    }

    #[test]
    fn export_writes_every_section() {
        use wordcraft_doc::section::{NumFormat, SectionStart};
        use wordcraft_doc::{Block, SectionProps};
        let mut d = wordcraft_doc::Document::from_text("one\ntwo\nthree");
        let s1 = SectionProps { margin_left: 90.0, header: 30.0, footer: 40.0, ..Default::default() };
        let mut s2 = SectionProps { start: SectionStart::Continuous, page_w: 792.0, page_h: 612.0, landscape: true, ..Default::default() };
        s2.columns.count = 2;
        s2.columns.space = 18.0;
        s2.columns.separator = true;
        s2.page_num_start = Some(3);
        s2.page_num_format = NumFormat::LowerRoman;
        let mut s3 = SectionProps { start: SectionStart::OddPage, title_page: true, ..Default::default() };
        s3.page_num_format = NumFormat::UpperLetter;
        for (i, s) in [(0usize, s1.clone()), (1, s2.clone())] {
            if let Some(Block::Para(p)) = d.body.get_mut(i).map(std::sync::Arc::make_mut) {
                p.section = Some(Box::new(s));
            }
        }
        d.last_section = s3.clone();
        let rtf = export(&d);
        assert_eq!(rtf.matches("\\sect\n").count() + rtf.matches("\\sect\\").count(), 2, "{rtf}");
        let back = import(rtf.as_bytes()).unwrap();
        let secs = back.sections();
        assert_eq!(secs.len(), 3, "{rtf}");
        let got: Vec<&SectionProps> = secs.iter().map(|(_, s)| *s).collect();
        for (g, want) in got.iter().zip([&s1, &s2, &s3]) {
            assert_eq!(g.start, want.start);
            assert_eq!(g.landscape, want.landscape);
            assert!((g.page_w - want.page_w).abs() < 0.1 && (g.page_h - want.page_h).abs() < 0.1);
            for (a, b) in [
                (g.margin_left, want.margin_left),
                (g.margin_right, want.margin_right),
                (g.margin_top, want.margin_top),
                (g.margin_bottom, want.margin_bottom),
            ] {
                assert!((a - b).abs() < 0.1);
            }
            assert!((g.header - want.header).abs() < 0.1 && (g.footer - want.footer).abs() < 0.1);
            assert_eq!(g.columns.count, want.columns.count);
            assert_eq!(g.columns.separator, want.columns.separator);
            assert_eq!(g.page_num_start, want.page_num_start);
            assert_eq!(g.page_num_format, want.page_num_format);
            assert_eq!(g.title_page, want.title_page);
        }
        assert!((got[1].columns.space - 18.0).abs() < 0.1);
        // Each section keeps its text.
        assert_eq!(secs.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [0, 1, 2]);
        // One section: no section break.
        let one = export(&wordcraft_doc::Document::from_text("a\nb"));
        assert!(!one.contains("\\sect\n") && !one.contains("\\sect\\"), "{one}");
    }

    #[test]
    fn export_keeps_a_single_sections_formatting() {
        use wordcraft_doc::SectionProps;
        let mut d = wordcraft_doc::Document::from_text("a\nb");
        d.last_section = SectionProps { title_page: true, ..Default::default() };
        d.last_section.columns.count = 2;
        d.last_section.columns.space = 20.0;
        let back = import(export(&d).as_bytes()).unwrap();
        assert_eq!(back.sections().len(), 1);
        assert_eq!(back.last_section.columns.count, 2);
        assert!(back.last_section.title_page);
    }

    #[test]
    fn export_keeps_a_section_that_ends_the_body() {
        use wordcraft_doc::{Block, SectionProps};
        let mut d = wordcraft_doc::Document::from_text("a\nb");
        let s1 = SectionProps { landscape: true, page_w: 792.0, page_h: 612.0, ..Default::default() };
        if let Some(Block::Para(p)) = d.body.get_mut(1).map(std::sync::Arc::make_mut) {
            p.section = Some(Box::new(s1));
        }
        d.last_section.columns.count = 3;
        let back = import(export(&d).as_bytes()).unwrap();
        let secs = back.sections();
        assert_eq!(secs.len(), 2);
        assert!(secs[0].1.landscape);
        assert_eq!(secs[1].1.columns.count, 3);
    }

    #[test]
    fn export_writes_no_section_break_inside_a_table() {
        use wordcraft_doc::{Block, SectionProps};
        let mut d = wordcraft_doc::Document::from_text("a");
        let mut t = wordcraft_doc::Table::new(1, 1, 400.0);
        if let Some(Block::Para(p)) =
            t.rows.first_mut().and_then(|r| r.cells.first_mut()).and_then(|c| c.blocks.first_mut()).map(std::sync::Arc::make_mut)
        {
            p.section = Some(Box::new(SectionProps::default()));
        }
        d.body.push(std::sync::Arc::new(Block::Table(t)));
        let rtf = export(&d);
        assert!(!rtf.contains("\\sect\n") && !rtf.contains("\\sect\\") && rtf.matches("\\sectd").count() == 1, "{rtf}");
        assert_eq!(import(rtf.as_bytes()).unwrap().sections().len(), 1);
    }

    #[test]
    fn sections_are_capped_and_a_trailing_sect_adds_no_empty_section() {
        // A file that ends with `\sect` has no empty section after it.
        let d = import(br"{\rtf1\ansi\sectd\sbknone a\sect\sectd\lndscpsxn b\sect}").unwrap();
        let secs = d.sections();
        assert_eq!(secs.len(), 2, "{secs:?}");
        assert!(secs[1].1.landscape && !secs[0].1.landscape);
        // Hostile: a flood of section breaks with headers is capped and never panics.
        let mut rtf = b"{\\rtf1\\ansi".to_vec();
        for _ in 0..(MAX_SECTIONS + 50) {
            rtf.extend_from_slice(b"\\sectd\\cols99999\\colsx-5\\pgnrestart\\pgnstarts-7{\\header h\\par}{\\footerl f\\par}x\\sect");
        }
        rtf.push(b'}');
        let d = import(&rtf).unwrap();
        let secs = d.sections();
        assert_eq!(secs.len(), MAX_SECTIONS);
        // Each section keeps its own header and footer; the ones past the cap replace the last's.
        assert!(d.parts.len() <= 2 * MAX_SECTIONS, "{}", d.parts.len());
        assert!(secs.iter().all(|(_, s)| s.columns.count <= 45 && s.columns.space >= 0.0 && s.page_num_start == Some(0)));
    }

    #[test]
    fn rejects_non_rtf() {
        assert!(parse(b"hello").is_err());
        assert!(parse(b"{\\rtf1").is_ok());
    }

    #[test]
    fn escapes() {
        assert_eq!(esc("a{b}\\c\té😀"), "a\\{b\\}\\\\c\\tab \\u233?\\u-10179?\\u-8704?");
    }

    #[test]
    fn hyperlink_field_targets() {
        assert_eq!(hyperlink(r#"HYPERLINK "http://example.com" \l "heading""#), Some("http://example.com#heading".into()));
        assert_eq!(hyperlink(r#"HYPERLINK \l "heading""#), Some("#heading".into()));
        assert_eq!(hyperlink(r#"Hyperlink "http://example.com""#), Some("http://example.com".into()));
        assert_eq!(hyperlink(r#"HYPERLINK "http://example.com/path\latest""#), Some("http://example.com/path\\latest".into()));
        assert_eq!(hyperlink(r#"HYPERLINK "http://example.com" \o "Help text""#), Some("http://example.com".into()));
    }
}
