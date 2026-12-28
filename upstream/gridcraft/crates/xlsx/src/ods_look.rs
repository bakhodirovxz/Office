//! What an ODS file's styles and formulas mean in the workbook model: cell, column, row and page
//! styles and number formats (ODF 1.3 part 3, sections 16, 17 and 20) and OpenFormula text
//! (ODF 1.3 part 4).

use std::collections::HashMap;
use std::sync::Arc;

use gridcraft_core::{CellRef, RangeRef};
use gridcraft_formula::adjust::shift_relative;
use gridcraft_model::{
    BorderLine, BorderStyle, CfOperator, CfRule, Color, Fill, HAlign, NumFmt, Orientation, Sheet, Style, Underline, VAlign, VertAlign, Visibility,
};

use quick_xml::events::Event;
use quick_xml::{Reader, XmlVersion};

use crate::IoError;
use crate::xml::{El, parse, start_el};

/// Parent styles followed at most.
const MAX_PARENTS: usize = 32;
const PX_PER_INCH: f64 = 96.0;
/// Paper sizes in points, with the names the model gives them.
const PAPERS: [(&str, f64, f64); 6] = [
    ("A4", 595.28, 841.89),
    ("Letter", 612.0, 792.0),
    ("A3", 841.89, 1190.55),
    ("A5", 419.53, 595.28),
    ("Legal", 612.0, 1008.0),
    ("Tabloid", 792.0, 1224.0),
];

/// The styles of `styles.xml` and of the head of `content.xml`, by family and name.
#[derive(Default)]
pub(crate) struct Looks {
    styles: HashMap<(String, String), El>,
    defaults: HashMap<String, El>,
    formats: HashMap<String, El>,
    fonts: HashMap<String, String>,
    layouts: HashMap<String, El>,
    masters: HashMap<String, El>,
    /// The text of a master page's `header` or `footer`, in the model's codes.
    headers: HashMap<(String, String), String>,
}

impl Looks {
    /// Adds the styles of a part, read up to its `office:body`.
    pub fn read(&mut self, part: &[u8]) -> Result<(), IoError> {
        let body = part.windows(6).position(|w| w == b":body>" || w == b":body ").and_then(|at| part.get(..at)?.iter().rposition(|b| *b == b'<'));
        let part = body.and_then(|at| part.get(..at)).unwrap_or(part);
        let root = parse(part)?;
        self.headers.extend(header_texts(part));
        for group in &root.children {
            for el in &group.children {
                let name = el.attr("name").unwrap_or_default().to_string();
                let family = el.attr("family").unwrap_or_default().to_string();
                match el.name.as_str() {
                    "style" => drop(self.styles.insert((family, name), el.clone())),
                    "default-style" => drop(self.defaults.insert(family, el.clone())),
                    "font-face" => {
                        let font = el.attr("font-family").unwrap_or(&name).trim_matches('\'').to_string();
                        self.fonts.insert(name, font);
                    }
                    "page-layout" => drop(self.layouts.insert(name, el.clone())),
                    "master-page" => drop(self.masters.insert(name, el.clone())),
                    n if n.ends_with("-style") => drop(self.formats.insert(name, el.clone())),
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn style(&self, family: &str, name: &str) -> Option<&El> {
        self.styles.get(&(family.to_string(), name.to_string()))
    }

    /// A style and its parents, the furthest first.
    fn chain(&self, family: &str, name: &str) -> Vec<&El> {
        let mut out = vec![];
        let mut at = self.style(family, name);
        while let Some(el) = at.filter(|_| out.len() < MAX_PARENTS) {
            out.push(el);
            at = el.attr("parent-style-name").and_then(|p| self.style(family, p));
        }
        out.reverse();
        out
    }

    /// The format of a cell with the style `name` (the file's default format: `Default`).
    pub fn cell(&self, name: &str) -> Style {
        let mut s = Style::default();
        if let Some(d) = self.defaults.get("table-cell") {
            self.apply(d, &mut s);
        }
        for el in self.chain("table-cell", name) {
            self.apply(el, &mut s);
        }
        s
    }

    /// What a style adds to the cells a condition is true for.
    fn differential(&self, name: &str) -> Style {
        let mut s = Style::default();
        for el in self.chain("table-cell", name).into_iter().filter(|e| e.attr("name") != Some("Default")) {
            self.apply(el, &mut s);
        }
        let font = Style::default().font;
        (s.font.name, s.font.size) = (font.name, font.size);
        s
    }

    fn apply(&self, el: &El, s: &mut Style) {
        if let Some(code) = el.attr("data-style-name").and_then(|n| self.num_fmt(n)) {
            s.num_fmt = NumFmt::new(&code);
        }
        if let Some(p) = el.child("table-cell-properties") {
            match p.attr("background-color") {
                Some("transparent") => s.fill = Fill::default(),
                Some(c) => s.fill = Color::from_hex(c).map_or(s.fill, Fill::solid),
                None => {}
            }
            let b = &mut s.borders;
            for (key, sides) in [
                ("border", vec![&mut b.left, &mut b.right, &mut b.top, &mut b.bottom]),
                ("diagonal-tl-br", vec![&mut b.diag_down]),
                ("diagonal-bl-tr", vec![&mut b.diag_up]),
            ] {
                if let Some(l) = p.attr(key).map(border) {
                    sides.into_iter().for_each(|side| *side = l);
                }
            }
            for (key, side) in
                [("border-left", &mut b.left), ("border-right", &mut b.right), ("border-top", &mut b.top), ("border-bottom", &mut b.bottom)]
            {
                if let Some(l) = p.attr(key).map(border) {
                    *side = l;
                }
            }
            match p.attr("vertical-align") {
                Some("top") => s.align.v = VAlign::Top,
                Some("middle") => s.align.v = VAlign::Center,
                Some("bottom" | "automatic") => s.align.v = VAlign::Bottom,
                _ => {}
            }
            if let Some(w) = p.attr("wrap-option") {
                s.align.wrap = w == "wrap";
            }
            if let Some(v) = p.attr_bool("shrink-to-fit") {
                s.align.shrink = v;
            }
            if let Some(a) = p.attr("rotation-angle").and_then(|a| a.trim_end_matches("deg").parse::<f64>().ok()) {
                s.align.rotation = match a.rem_euclid(360.0).round() as i16 {
                    r @ 0..=90 => r,
                    r @ 270..=359 => r - 360,
                    _ => 0,
                };
            }
            if p.attr("direction") == Some("ttb") {
                s.align.rotation = 255;
            }
            if let Some(v) = p.attr("cell-protect") {
                s.protection.locked = v.contains("protected");
                s.protection.hidden = v.contains("formula-hidden") || v.contains("hidden-and-protected");
            }
            if p.attr("text-align-source") == Some("value-type") {
                s.align.h = HAlign::General;
            }
            if p.attr_bool("repeat-content") == Some(true) {
                s.align.h = HAlign::Fill;
            }
        }
        if let Some(p) = el.child("paragraph-properties") {
            let by_value = el.child("table-cell-properties").and_then(|c| c.attr("text-align-source")) == Some("value-type");
            match p.attr("text-align").filter(|_| !by_value) {
                Some("start" | "left") => s.align.h = HAlign::Left,
                Some("end" | "right") => s.align.h = HAlign::Right,
                Some("center") => s.align.h = HAlign::Center,
                Some("justify") => s.align.h = HAlign::Justify,
                _ => {}
            }
            if let Some(left) = p.attr("margin-left").and_then(px) {
                // An indent step is about three characters of the default font.
                s.align.indent = (left / 12.0).round().clamp(0.0, 15.0) as u8;
            }
        }
        if let Some(t) = el.child("text-properties") {
            let f = &mut s.font;
            if let Some(n) = t.attr("font-name").and_then(|n| self.fonts.get(n).map(String::as_str).or(Some(n))).or_else(|| t.attr("font-family")) {
                f.name = n.trim_matches('\'').to_string();
            }
            if let Some(size) = t.attr("font-size").filter(|v| !v.ends_with('%')).and_then(px) {
                f.size = ((size * 72.0 / PX_PER_INCH * 20.0).round() / 20.0).clamp(1.0, 409.0) as f32;
            }
            if let Some(w) = t.attr("font-weight") {
                f.bold = w == "bold" || w.parse::<u32>().is_ok_and(|w| w >= 600);
            }
            if let Some(v) = t.attr("font-style") {
                f.italic = v != "normal";
            }
            if let Some(v) = t.attr("text-underline-style") {
                f.underline = match (v, t.attr("text-underline-type")) {
                    ("none", _) => Underline::None,
                    (_, Some("double")) => Underline::Double,
                    _ => Underline::Single,
                };
            }
            if let Some(v) = t.attr("text-line-through-style").or_else(|| t.attr("text-line-through-type")) {
                f.strike = v != "none";
            }
            if t.attr_bool("use-window-font-color") == Some(true) {
                f.color = Color::Auto;
            } else if let Some(c) = t.attr("color").and_then(Color::from_hex) {
                // Black is what "automatic" is written as.
                f.color = if c == Color::Rgb(0) { Color::Auto } else { c };
            }
            if let Some(v) = t.attr("text-position") {
                f.vert = match v.split_whitespace().next() {
                    Some("super") => VertAlign::Superscript,
                    Some("sub") => VertAlign::Subscript,
                    Some(n) if n.starts_with('-') => VertAlign::Subscript,
                    Some(n) if n.trim_end_matches('%').parse::<f64>().is_ok_and(|n| n > 0.0) => VertAlign::Superscript,
                    _ => VertAlign::Baseline,
                };
            }
        }
    }

    /// The conditions of a cell style (`style:map`).
    pub fn conditions(&self, name: &str) -> Vec<Condition> {
        let maps = self.chain("table-cell", name).into_iter().rev().find(|e| e.child("map").is_some());
        maps.into_iter().flat_map(|e| e.kids("map")).filter_map(|m| self.condition(m.attr("condition")?, m)).collect()
    }

    /// One condition, from the element that names its style and the cell its references are for.
    pub fn condition(&self, text: &str, el: &El) -> Option<Condition> {
        let style = Arc::new(self.differential(el.attr("apply-style-name")?));
        let base = el.attr("base-cell-address").and_then(address).map(|(_, r)| r.start);
        let text = text.trim();
        let text = text.strip_prefix("of:").unwrap_or(text).trim_start_matches('=').trim();
        let list = |t: &str| {
            let t = formula(&format!("of:=F({t})"))?;
            let gridcraft_formula::Expr::Call(_, args) = gridcraft_formula::parse(&t).ok()? else { return None };
            Some(args)
        };
        let inside = |t: &str, name: &str| Some(t.strip_prefix(name)?.trim().strip_prefix('(')?.strip_suffix(')')?.to_string());
        if let Some(f) = text.strip_prefix("is-true-formula(").or_else(|| text.strip_prefix("formula-is(")).and_then(|f| f.strip_suffix(')')) {
            return Some(Condition { base, rule: Rule::Formula, args: vec![gridcraft_formula::parse(&formula(&format!("of:={f}"))?).ok()?], style });
        }
        let text = text.strip_prefix("cell-content()").unwrap_or(text).trim();
        let between = [
            ("cell-content-is-between", CfOperator::Between),
            ("cell-content-is-not-between", CfOperator::NotBetween),
            ("between", CfOperator::Between),
            ("not-between", CfOperator::NotBetween),
        ];
        for (name, op) in between {
            if let Some(args) = inside(text, name) {
                let args = list(&args)?;
                return (args.len() == 2).then_some(Condition { base, rule: Rule::Compare(op), args, style });
            }
        }
        for (sign, op) in [
            ("<=", CfOperator::LessOrEqual),
            (">=", CfOperator::GreaterOrEqual),
            ("!=", CfOperator::NotEqual),
            ("<>", CfOperator::NotEqual),
            ("<", CfOperator::Less),
            (">", CfOperator::Greater),
            ("=", CfOperator::Equal),
        ] {
            if let Some(value) = text.strip_prefix(sign) {
                let value = gridcraft_formula::parse(&formula(&format!("of:={value}"))?).ok()?;
                return Some(Condition { base, rule: Rule::Compare(op), args: vec![value], style });
            }
        }
        None
    }

    /// The number format code of a data style.
    fn num_fmt(&self, name: &str) -> Option<String> {
        self.sections(self.formats.get(name)?, 0)
    }

    /// A data style with the styles its conditions name, as the `;` sections of one code.
    fn sections(&self, el: &El, depth: usize) -> Option<String> {
        let own = num_code(el);
        let mut out = String::new();
        let maps: Vec<&El> = el.kids("map").collect();
        for (i, m) in maps.iter().enumerate().take(3) {
            let (Some(cond), Some(part)) = (m.attr("condition"), m.attr("apply-style-name").and_then(|n| self.formats.get(n))) else { continue };
            if depth > 0 {
                return None;
            }
            let cond = cond.trim().trim_start_matches("value()").replace("!=", "<>");
            let usual = matches!((maps.len(), i, cond.as_str()), (1, 0, ">=0") | (2 | 3, 0, ">0") | (2 | 3, 1, "<0") | (3, 2, "=0"));
            if !usual {
                out.push_str(&format!("[{cond}]"));
            }
            out.push_str(&self.sections(part, depth + 1)?);
            out.push(';');
        }
        out.push_str(&own);
        Some(out)
    }

    /// A column's width or a row's height in pixels, whether it was set by hand, and whether a page starts at it.
    pub fn line(&self, family: &str, name: &str) -> (Option<f32>, bool, bool) {
        let mut out = (None, false, false);
        for el in self.defaults.get(family).into_iter().chain(self.chain(family, name)) {
            let Some(p) = el.child(&format!("{family}-properties")) else { continue };
            let (size, best) =
                if family == "table-row" { ("row-height", "use-optimal-row-height") } else { ("column-width", "use-optimal-column-width") };
            if let Some(size) = p.attr(size).and_then(px) {
                out.0 = Some(size.round().clamp(0.0, 4096.0) as f32);
                out.1 = !p.attr_bool(best).unwrap_or(false);
            }
            if let Some(v) = p.attr("break-before") {
                out.2 = v == "page";
            }
        }
        out
    }

    /// A sheet's own style: visibility, direction, tab colour and page setup.
    pub fn sheet(&self, name: &str, sheet: &mut Sheet) {
        let Some(el) = self.style("table", name) else { return };
        if let Some(p) = el.child("table-properties") {
            if p.attr_bool("display") == Some(false) {
                sheet.visibility = Visibility::Hidden;
            }
            sheet.right_to_left = p.attr("writing-mode") == Some("rl-tb");
            sheet.tab_color = p.attr("tab-color").and_then(Color::from_hex);
        }
        let Some(master) = el.attr("master-page-name").and_then(|n| self.masters.get(n)) else { return };
        let Some(layout) = master.attr("page-layout-name").and_then(|n| self.layouts.get(n)) else { return };
        let Some(p) = layout.child("page-layout-properties") else { return };
        let print = &mut sheet.print;
        let inches = |v: Option<&str>| v.and_then(px).map(|v| (v / PX_PER_INCH).clamp(0.0, 48.0) as f32);
        if p.attr("print-orientation") == Some("landscape") {
            print.orientation = Orientation::Landscape;
        }
        if let (Some(w), Some(h)) = (p.attr("page-width").and_then(px), p.attr("page-height").and_then(px)) {
            let (short, long) = (w.min(h) * 0.75, w.max(h) * 0.75);
            if let Some((name, ..)) = PAPERS.iter().find(|(_, a, b)| (a - short).abs() < 3.0 && (b - long).abs() < 3.0) {
                print.paper = (*name).to_string();
            }
        }
        let any = inches(p.attr("margin"));
        let margin = |key: &str| inches(p.attr(key)).or(any);
        // The margins are measured to the header and the footer, which take their own height.
        let shown = |part: &str| master.child(part).is_some_and(|h| h.attr_bool("display") != Some(false));
        let zone = |part: &str, style: &str, gap: &str| {
            let h = layout.child(style).and_then(|s| s.child("header-footer-properties")).filter(|_| shown(part));
            h.map_or(0.0, |h| inches(h.attr("min-height").or(h.attr("height"))).unwrap_or(0.0) + inches(h.attr(gap)).unwrap_or(0.0))
        };
        let [left, right, top, bottom, header, footer] = &mut print.margins;
        *left = margin("margin-left").unwrap_or(*left);
        *right = margin("margin-right").unwrap_or(*right);
        if let Some(m) = margin("margin-top") {
            (*header, *top) = (m, m + zone("header", "header-style", "margin-bottom"));
        }
        if let Some(m) = margin("margin-bottom") {
            (*footer, *bottom) = (m, m + zone("footer", "footer-style", "margin-top"));
        }
        if let Some(s) = p.attr("scale-to").and_then(|s| s.trim_end_matches('%').parse::<f64>().ok()) {
            print.scale = s.round().clamp(10.0, 400.0) as u16;
        }
        let pages = |key: &str| p.attr_u32(key).map(|n| n.min(32767) as u16);
        if let Some(n) = pages("scale-to-pages") {
            print.fit_to = Some((n, n));
        } else {
            print.fit_to = match (pages("scale-to-X"), pages("scale-to-Y")) {
                (None, None) => None,
                (x, y) => Some((x.unwrap_or(0), y.unwrap_or(0))),
            };
        }
        let centered = p.attr("table-centering").unwrap_or_default();
        print.center_h = matches!(centered, "horizontal" | "both");
        print.center_v = matches!(centered, "vertical" | "both");
        if let Some(what) = p.attr("print") {
            print.gridlines = what.split_whitespace().any(|w| w == "grid");
            print.headings = what.split_whitespace().any(|w| w == "headers");
        }
        for (part, slot) in [("header", &mut print.header), ("footer", &mut print.footer)] {
            let key = (master.attr("name").unwrap_or_default().to_string(), part.to_string());
            if let Some(text) = self.headers.get(&key).filter(|_| shown(part)) {
                slot.clone_from(text);
            }
        }
    }
}

/// A condition of a conditional format, before the cells it is for are known.
pub(crate) struct Condition {
    base: Option<CellRef>,
    rule: Rule,
    args: Vec<gridcraft_formula::Expr>,
    style: Arc<Style>,
}

enum Rule {
    Formula,
    Compare(CfOperator),
}

impl Condition {
    /// The rule for cells starting at `first`.
    pub fn rule(self, first: CellRef) -> Option<CfRule> {
        let base = self.base.unwrap_or(first);
        let (dr, dc) = (i64::from(first.row) - i64::from(base.row), i64::from(first.col) - i64::from(base.col));
        let mut args = self.args.into_iter().map(|e| gridcraft_formula::print(&shift_relative(e, dr, dc)));
        let a = args.next()?;
        Some(match self.rule {
            Rule::Formula => CfRule::Expression { formula: a, style: self.style },
            Rule::Compare(op) => CfRule::CellIs { op, a, b: args.next(), style: self.style },
        })
    }
}

/// A length in pixels.
pub(crate) fn px(v: &str) -> Option<f64> {
    let v = v.trim();
    let split = v.find(|c: char| c.is_ascii_alphabetic())?;
    let n: f64 = v.get(..split)?.trim().parse().ok()?;
    let per_inch = match v.get(split..)? {
        "in" => 1.0,
        "cm" => 2.54,
        "mm" => 25.4,
        "pt" => 72.0,
        "pc" => 6.0,
        "px" => PX_PER_INCH,
        _ => return None,
    };
    Some(n / per_inch * PX_PER_INCH).filter(|n| n.is_finite())
}

/// `0.06pt solid #000000`.
fn border(v: &str) -> BorderLine {
    let mut width = 0.0;
    let mut kind = "";
    let mut color = Color::Auto;
    for word in v.split_whitespace() {
        if let Some(w) = px(word) {
            width = w * 72.0 / PX_PER_INCH;
        } else if word.starts_with('#') {
            color = Color::from_hex(word).filter(|c| *c != Color::Rgb(0)).unwrap_or(Color::Auto);
        } else {
            match word {
                "thin" => width = 0.75,
                "medium" => width = 1.75,
                "thick" => width = 2.5,
                w => kind = w,
            }
        }
    }
    let thick = |thin: BorderStyle, medium: BorderStyle| if width >= 1.5 { medium } else { thin };
    let style = match kind {
        "none" | "hidden" | "" => return BorderLine::default(),
        "double" | "double-thin" => BorderStyle::Double,
        "dotted" => BorderStyle::Dotted,
        "dashed" | "fine-dashed" => thick(BorderStyle::Dashed, BorderStyle::MediumDashed),
        "dash-dot" => thick(BorderStyle::DashDot, BorderStyle::MediumDashDot),
        "dash-dot-dot" => thick(BorderStyle::DashDotDot, BorderStyle::MediumDashDotDot),
        _ if width >= 2.2 => BorderStyle::Thick,
        _ => thick(BorderStyle::Thin, BorderStyle::Medium),
    };
    BorderLine { style, color }
}

/// The page headers and footers of a part in the codes the model keeps (`&L`, `&C`, `&R`, `&P`…),
/// read apart from the tree, which does not keep the order of text and fields.
fn header_texts(part: &[u8]) -> HashMap<(String, String), String> {
    let mut reader = Reader::from_reader(part);
    let mut out: HashMap<(String, String), String> = HashMap::new();
    let (mut master, mut zone, mut region, mut paragraph, mut field) = (String::new(), None, "&C", 0, false);
    let mut text = String::new();
    loop {
        let event = reader.read_event();
        let name = |n: quick_xml::name::QName<'_>| String::from_utf8_lossy(n.local_name().as_ref()).into_owned();
        match event {
            Ok(Event::Start(e)) if zone.is_none() => match name(e.name()).as_str() {
                "master-page" => master = start_el(&e).attr("name").unwrap_or_default().to_string(),
                n @ ("header" | "footer") => (zone, region) = (Some(n.to_string()), "&C"),
                _ => {}
            },
            Ok(Event::Empty(_)) if zone.is_none() => {}
            Ok(Event::Start(e) | Event::Empty(e)) => {
                let code = match name(e.name()).as_str() {
                    "region-left" => {
                        region = "&L";
                        ""
                    }
                    "region-center" => {
                        region = "&C";
                        ""
                    }
                    "region-right" => {
                        region = "&R";
                        ""
                    }
                    "p" => {
                        paragraph += 1;
                        if paragraph > 1 { "\n" } else { "" }
                    }
                    "s" => " ",
                    "page-number" => "&P",
                    "page-count" => "&N",
                    "sheet-name" => "&A",
                    "date" => "&D",
                    "time" => "&T",
                    "file-name" | "title" => "&F",
                    _ => "",
                };
                // What a field showed when it was saved is not text.
                field = code.starts_with('&');
                text.push_str(code);
            }
            Ok(Event::End(e)) => {
                field = false;
                let n = name(e.name());
                if zone.as_deref() == Some(n.as_str()) || n.starts_with("region-") {
                    if let Some(z) = zone.as_ref().filter(|_| !text.is_empty()) {
                        let all = out.entry((master.clone(), z.clone())).or_default();
                        all.push_str(region);
                        all.push_str(&text);
                    }
                    text.clear();
                    paragraph = 0;
                    if !n.starts_with("region-") {
                        zone = None;
                    }
                }
            }
            Ok(Event::Text(t)) if paragraph > 0 && !field => {
                text.push_str(&t.xml_content(XmlVersion::Explicit1_0).unwrap_or_default().replace('&', "&&"));
            }
            Ok(Event::GeneralRef(r)) if paragraph > 0 && !field => match &*r {
                b"amp" => text.push_str("&&"),
                b"lt" => text.push('<'),
                b"gt" => text.push('>'),
                b"quot" => text.push('"'),
                b"apos" => text.push('\''),
                _ => text.extend(r.resolve_char_ref().ok().flatten()),
            },
            Ok(Event::Eof) | Err(_) => return out,
            _ => {}
        }
    }
}

/// The format code of one data style, without its conditions.
fn num_code(el: &El) -> String {
    let mut code = String::new();
    if let Some(c) = el.child("text-properties").and_then(|t| t.attr("color")) {
        let named =
            [("#ff0000", "Red"), ("#0000ff", "Blue"), ("#00ff00", "Green"), ("#ffff00", "Yellow"), ("#00ffff", "Cyan"), ("#ff00ff", "Magenta")];
        if let Some((_, name)) = named.iter().find(|(hex, _)| hex.eq_ignore_ascii_case(c)) {
            code = format!("[{name}]");
        }
    }
    let long = |e: &El| e.attr("style") == Some("long");
    // Only a time that runs past a day is written with its hours in brackets.
    let mut elapsed = el.attr_bool("truncate-on-overflow") == Some(false);
    for e in &el.children {
        let unit = |short: &str, wide: &str| if long(e) { wide.to_string() } else { short.to_string() };
        let mut time = |short: &str, wide: &str| {
            let u = unit(short, wide);
            if std::mem::take(&mut elapsed) { format!("[{u}]") } else { u }
        };
        let part = match e.name.as_str() {
            "number" => match number(e) {
                Some(n) => n,
                None if el.children.iter().filter(|c| c.name != "text-properties").count() == 1 => return "General".into(),
                None => "0".into(),
            },
            "scientific-number" => {
                let digits = e.attr_u32("min-exponent-digits").unwrap_or(2).clamp(1, 5) as usize;
                format!("{}E+{}", number(e).unwrap_or_else(|| "0".into()), "0".repeat(digits))
            }
            "fraction" => {
                let mark = |key: &str| "?".repeat(e.attr_u32(key).unwrap_or(1).clamp(1, 5) as usize);
                let below = e.attr("denominator-value").map(str::to_string).unwrap_or_else(|| mark("min-denominator-digits"));
                let whole = if e.attr("min-integer-digits").is_some() { "# " } else { "" };
                format!("{whole}{}/{below}", mark("min-numerator-digits"))
            }
            "text" | "currency-symbol" => literal(&e.text, matches!(el.name.as_str(), "date-style" | "time-style")),
            "day" => unit("d", "dd"),
            "month" if e.attr_bool("textual") == Some(true) => unit("mmm", "mmmm"),
            "month" => unit("m", "mm"),
            "year" => unit("yy", "yyyy"),
            "day-of-week" => unit("ddd", "dddd"),
            "hours" => time("h", "hh"),
            "minutes" => time("m", "mm"),
            "seconds" => {
                let places = e.attr_u32("decimal-places").unwrap_or(0).min(3) as usize;
                let dot = if places > 0 { "." } else { "" };
                format!("{}{dot}{}", time("s", "ss"), "0".repeat(places))
            }
            "am-pm" => "AM/PM".into(),
            "text-content" => "@".into(),
            "boolean" => return "General".into(),
            _ => continue,
        };
        code.push_str(&part);
    }
    if code.is_empty() { "General".into() } else { code }
}

/// The digits of a `number:number`; `None` when the file leaves the decimals to the program.
fn number(e: &El) -> Option<String> {
    let places = e.attr_u32("decimal-places")?.min(30) as usize;
    let sure = e.attr_u32("min-decimal-places").map_or(places, |n| (n as usize).min(places));
    let whole = e.attr_u32("min-integer-digits").unwrap_or(0).min(30) as usize;
    let mut out = if e.attr_bool("grouping") == Some(true) {
        format!("#,{}{}", "#".repeat(3usize.saturating_sub(whole.max(1))), "0".repeat(whole.max(1)))
    } else if whole == 0 {
        "#".into()
    } else {
        "0".repeat(whole)
    };
    if places > 0 {
        out.push('.');
        out.push_str(&"0".repeat(sure));
        out.push_str(&"#".repeat(places - sure));
    }
    let factor = e.attr_f64("display-factor").unwrap_or(1.0);
    if factor >= 1000.0 {
        out.push_str(&",".repeat((factor.log10() / 3.0).round().min(5.0) as usize));
    }
    Some(out)
}

/// Text inside a format code, quoted unless it means itself.
fn literal(text: &str, date: bool) -> String {
    if text.chars().all(|c| matches!(c, ' ' | '-' | '+' | '(' | ')' | ':' | '%' | '$' | '\u{A0}') || date && matches!(c, '.' | '/')) {
        text.to_string()
    } else {
        format!("\"{}\"", text.replace('"', "\"\\\"\""))
    }
}

/// A cell or range address (`$Sheet1.$A$1:.B2`): its sheet and its cells.
pub(crate) fn address(text: &str) -> Option<(Option<String>, RangeRef)> {
    let (sheet, a, b) = reference(text)?;
    let start = CellRef::parse(&a.replace('$', ""))?;
    let end = match b {
        Some(b) => CellRef::parse(&b.replace('$', ""))?,
        None => start,
    };
    Some((sheet, RangeRef::new(start, end)))
}

/// Splits a reference into its sheet and its corners as they are written.
fn reference(text: &str) -> Option<(Option<String>, String, Option<String>)> {
    fn corner(text: &str) -> Option<(Option<String>, String, &str)> {
        let mut rest = text;
        let mut sheet = None;
        let named = rest.strip_prefix('$').unwrap_or(rest);
        if let Some(quoted) = named.strip_prefix('\'') {
            let mut name = String::new();
            let mut chars = quoted.char_indices().peekable();
            let end = loop {
                match chars.next()? {
                    (_, '\'') if chars.peek().is_some_and(|(_, c)| *c == '\'') => {
                        chars.next();
                        name.push('\'');
                    }
                    (i, '\'') => break i,
                    (_, c) => name.push(c),
                }
            };
            rest = quoted.get(end + 1..)?.strip_prefix('.')?;
            sheet = Some(name);
        } else if let Some(dot) = named.find('.').filter(|dot| !named.get(..*dot).is_some_and(|n| n.contains(':'))) {
            if dot > 0 {
                sheet = named.get(..dot).map(str::to_string);
            }
            rest = named.get(dot + 1..)?;
        }
        let end = rest.find(':').unwrap_or(rest.len());
        Some((sheet, rest.get(..end)?.to_string(), rest.get(end..)?))
    }
    let (sheet, a, rest) = corner(text.trim())?;
    let b = match rest.strip_prefix(':') {
        Some(rest) => {
            let (other, b, after) = corner(rest)?;
            // A block of sheets has no single one.
            if !after.is_empty() || other.is_some() && other != sheet {
                return None;
            }
            Some(b)
        }
        None => None,
    };
    let known = |c: &str| !c.is_empty() && c.chars().all(|c| c.is_ascii_alphanumeric() || c == '$');
    (known(&a) && b.as_deref().is_none_or(known)).then_some((sheet, a, b))
}

/// An OpenFormula formula as the text the model parses; `None` for what has no counterpart
/// (another document, another program's own functions).
pub(crate) fn formula(text: &str) -> Option<String> {
    let body = match text.split_once('=') {
        // Excel's own syntax.
        Some(("msoxl:", body)) => return Some(body.to_string()),
        Some(("of:" | "oooc:" | "", body)) => body,
        _ => return None,
    };
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    let mut array = 0usize;
    while let Some(c) = rest.chars().next() {
        let mut len = c.len_utf8();
        match c {
            '"' | '\'' => {
                // Up to the closing quote; a doubled one starts the next piece.
                len = rest.get(1..)?.find(c)? + 2;
                out.push_str(rest.get(..len)?);
            }
            '[' => {
                let end = close(rest)?;
                let inner = rest.get(1..end)?;
                if inner.contains("#REF!") {
                    out.push_str("#REF!");
                } else {
                    let (sheet, a, b) = reference(inner)?;
                    if let Some(sheet) = sheet {
                        out.push_str(&gridcraft_formula::quote_sheet(&sheet));
                        out.push('!');
                    }
                    out.push_str(&a);
                    if let Some(b) = b {
                        out.push(':');
                        out.push_str(&b);
                    }
                }
                len = end + 1;
            }
            '{' | '}' => {
                array = if c == '{' { array + 1 } else { array.saturating_sub(1) };
                out.push(c);
            }
            ';' => out.push(','),
            '|' if array > 0 => out.push(';'),
            '~' => out.push(','),
            '!' => out.push(' '),
            c if c.is_alphabetic() || c == '_' => {
                len = rest.find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '.'))).unwrap_or(rest.len());
                let name = rest.get(..len)?;
                if name.starts_with("ORG.") {
                    return None;
                }
                out.push_str(name.strip_prefix("COM.MICROSOFT.").or_else(|| name.strip_prefix("LEGACY.")).unwrap_or(name));
            }
            _ => out.push(c),
        }
        rest = rest.get(len..)?;
    }
    Some(out)
}

/// The place of the `]` that ends the reference `text` starts with; a sheet name may hold one.
fn close(text: &str) -> Option<usize> {
    let mut quoted = false;
    text.char_indices()
        .find(|(_, c)| {
            quoted ^= *c == '\'';
            *c == ']' && !quoted
        })
        .map(|(i, _)| i)
}
