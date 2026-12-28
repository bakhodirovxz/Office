//! Styles, sheet settings, conditional formats, data validation, filters, comments and tables of
//! an `.xlsb` package as `.xlsx` XML.

use std::fmt::Write as _;

use gridcraft_core::CellRef;

use super::{Budget, Bytes, Links, Mode, Records, formula_text, invalid, rich_string};
use crate::xml::{encode_xstring, esc, esc_attr, num, t_el};
use crate::{IoError, ReadReport};

type Out = Result<String, IoError>;

/// A BrtColor's attributes; `None` when the record gives no colour.
fn color(b: &mut Bytes<'_>) -> Result<Option<String>, IoError> {
    let (kind, index, tint) = (b.u8()? >> 1, b.u8()?, b.u16()? as i16);
    let rgba = b.take(4)?;
    Ok(match (kind, rgba) {
        (1, _) => Some(format!("indexed=\"{index}\"")),
        (2, [r, g, b, _]) => Some(format!("rgb=\"FF{r:02X}{g:02X}{b:02X}\"")),
        (3, _) => Some(format!("theme=\"{index}\" tint=\"{}\"", num(f64::from(tint) / 32767.0))),
        _ => None,
    })
}

fn color_el(tag: &str, b: &mut Bytes<'_>) -> Out {
    Ok(color(b)?.map(|c| format!("<{tag} {c}/>")).unwrap_or_default())
}

fn border_el(side: &str, style: u16, color: &str) -> String {
    const STYLES: [&str; 14] = [
        "none",
        "thin",
        "medium",
        "dashed",
        "dotted",
        "thick",
        "double",
        "hair",
        "mediumDashed",
        "dashDot",
        "mediumDashDot",
        "dashDotDot",
        "mediumDashDotDot",
        "slantDashDot",
    ];
    format!("<{side} style=\"{}\">{color}</{side}>", STYLES.get(usize::from(style)).unwrap_or(&"none"))
}

fn pattern(i: u32) -> &'static str {
    const PATTERNS: [&str; 19] = [
        "none",
        "solid",
        "mediumGray",
        "darkGray",
        "lightGray",
        "darkHorizontal",
        "darkVertical",
        "darkDown",
        "darkUp",
        "darkGrid",
        "darkTrellis",
        "lightHorizontal",
        "lightVertical",
        "lightDown",
        "lightUp",
        "lightGrid",
        "lightTrellis",
        "gray125",
        "gray0625",
    ];
    PATTERNS.get(i as usize).copied().unwrap_or("none")
}

fn underline(v: u16) -> &'static str {
    match v {
        1 => "<u/>",
        2 => "<u val=\"double\"/>",
        0x21 => "<u val=\"singleAccounting\"/>",
        0x22 => "<u val=\"doubleAccounting\"/>",
        _ => "",
    }
}

fn script(v: u16) -> &'static str {
    match v {
        1 => "<vertAlign val=\"superscript\"/>",
        2 => "<vertAlign val=\"subscript\"/>",
        _ => "",
    }
}

/// The `.xlsx` part of the styles. A damaged record becomes an empty entry, so the numbers of the
/// entries after it stay right.
pub(super) fn styles(bytes: &[u8], report: &mut ReadReport) -> Out {
    let mut records = Records::new(bytes);
    let mut out = String::from("<styleSheet>");
    // The open collection, its element names and the entry a damaged record is replaced with.
    let mut open: Option<(&str, &str)> = None;
    let mut damaged = false;
    while let Some((id, payload)) = records.next(report)? {
        let begin = match id {
            615 => Some(("numFmts", "")),
            611 => Some(("fonts", "<font/>")),
            603 => Some(("fills", "<fill/>")),
            613 => Some(("borders", "<border/>")),
            626 => Some(("cellStyleXfs", "<xf/>")),
            617 => Some(("cellXfs", "<xf/>")),
            619 => Some(("cellStyles", "")),
            505 => Some(("dxfs", "<dxf/>")),
            565 => Some(("indexedColors", "<rgbColor/>")),
            _ => None,
        };
        if begin.is_some() {
            open = begin;
            let (tag, _) = begin.unwrap_or_default();
            let _ = write!(out, "{}<{tag}>", if id == 565 { "<colors>" } else { "" });
            continue;
        }
        let mut b = Bytes::new(payload);
        let entry = match (id, open) {
            (616 | 612 | 604 | 614 | 627 | 618 | 620 | 506 | 566, Some((tag, _))) => {
                let _ = write!(out, "</{tag}>{}", if id == 566 { "</colors>" } else { "" });
                open = None;
                continue;
            }
            (44, Some(_)) => num_fmt(&mut b),
            (43, Some(_)) => font(&mut b),
            (45, Some(_)) => fill(&mut b),
            (46, Some(_)) => border(&mut b),
            (47, Some(_)) => xf(&mut b),
            (48, Some(_)) => cell_style(&mut b),
            (507, Some(_)) => dxf(&mut b),
            (475, Some(_)) => b.take(4).map(|c| match c {
                [r, g, b, _] => format!("<rgbColor rgb=\"FF{r:02X}{g:02X}{b:02X}\"/>"),
                _ => String::new(),
            }),
            _ => continue,
        };
        match entry {
            Ok(xml) => out.push_str(&xml),
            Err(_) => {
                damaged = true;
                out.push_str(open.map(|(_, empty)| empty).unwrap_or(""));
            }
        }
    }
    if damaged {
        report.warn("Some XLSB styles are damaged and were not read.");
    }
    out.push_str("</styleSheet>");
    Ok(out)
}

fn num_fmt(b: &mut Bytes<'_>) -> Out {
    Ok(format!("<numFmt numFmtId=\"{}\" formatCode=\"{}\"/>", b.u16()?, esc_attr(&b.text(255)?)))
}

fn font(b: &mut Bytes<'_>) -> Out {
    let (size, flags, weight, sup, u) = (b.u16()?, b.u16()?, b.u16()?, b.u16()?, b.u8()?);
    b.take(3)?;
    let color = color_el("color", b)?;
    b.u8()?;
    let name = b.text(255)?;
    Ok(format!(
        "<font>{}{}{}{}{}<sz val=\"{}\"/>{color}<name val=\"{}\"/></font>",
        if weight >= 600 { "<b/>" } else { "" },
        if flags & 2 != 0 { "<i/>" } else { "" },
        if flags & 8 != 0 { "<strike/>" } else { "" },
        underline(u16::from(u)),
        script(sup),
        num(f64::from(size) / 20.0),
        esc_attr(&name)
    ))
}

fn fill(b: &mut Bytes<'_>) -> Out {
    let kind = b.u32()?;
    let (fg, bg) = (color_el("fgColor", b)?, color_el("bgColor", b)?);
    if kind == 0x28 {
        // A gradient: its kind, angle and box, then its stops. The first stop stands for it.
        b.take(4 + 8 + 32)?;
        if b.u32()? > 0 {
            return Ok(format!("<fill><gradientFill><stop position=\"0\">{}</stop></gradientFill></fill>", color_el("color", b)?));
        }
    }
    Ok(format!("<fill><patternFill patternType=\"{}\">{fg}{bg}</patternFill></fill>", pattern(kind)))
}

fn border(b: &mut Bytes<'_>) -> Out {
    let flags = b.u8()?;
    let mut s = format!("<border diagonalDown=\"{}\" diagonalUp=\"{}\">", flags & 1, flags >> 1 & 1);
    for side in ["top", "bottom", "left", "right", "diagonal"] {
        let style = b.u16()? & 0xFF;
        s.push_str(&border_el(side, style, &color_el("color", b)?));
    }
    s.push_str("</border>");
    Ok(s)
}

fn xf(b: &mut Bytes<'_>) -> Out {
    b.u16()?;
    let (fmt, font, fill, border, rotation, indent, flags) = (b.u16()?, b.u16()?, b.u16()?, b.u16()?, b.u8()?, b.u8()?, b.u16()?);
    const H: [&str; 8] = ["general", "left", "center", "right", "fill", "justify", "centerContinuous", "distributed"];
    const V: [&str; 5] = ["top", "center", "bottom", "justify", "distributed"];
    let bit = |n: u16| flags >> n & 1;
    Ok(format!(
        "<xf numFmtId=\"{fmt}\" fontId=\"{font}\" fillId=\"{fill}\" borderId=\"{border}\"><alignment horizontal=\"{}\" vertical=\"{}\" wrapText=\"{}\" shrinkToFit=\"{}\" indent=\"{indent}\" textRotation=\"{rotation}\"/><protection locked=\"{}\" hidden=\"{}\"/></xf>",
        H.get(usize::from(flags & 7)).unwrap_or(&"general"),
        V.get(usize::from(flags >> 3 & 7)).unwrap_or(&"bottom"),
        bit(6),
        bit(8),
        bit(12),
        bit(13)
    ))
}

fn cell_style(b: &mut Bytes<'_>) -> Out {
    let xf = b.u32()?;
    b.take(4)?;
    Ok(format!("<cellStyle name=\"{}\" xfId=\"{xf}\"/>", esc_attr(&b.text(255)?)))
}

/// A differential format ([MS-XLSB] 2.4.355): numbered properties, each with its size.
fn dxf(b: &mut Bytes<'_>) -> Out {
    b.take(4)?;
    let (mut font, mut fill, mut borders, mut fmt) = (String::new(), String::new(), String::new(), String::new());
    let mut pattern_type = String::new();
    for _ in 0..b.u16()? {
        let (kind, size) = (b.u16()?, b.u16()?);
        let mut p = Bytes::new(b.take(usize::from(size).checked_sub(4).ok_or_else(|| invalid("property too short"))?)?);
        let on = |v: u8| if v != 0 { "" } else { " val=\"0\"" };
        match kind {
            0 => pattern_type = format!(" patternType=\"{}\"", pattern(u32::from(p.u8()?))),
            1 => fill.push_str(&color_el("fgColor", &mut p)?),
            2 => fill.push_str(&color_el("bgColor", &mut p)?),
            5 => font.push_str(&color_el("color", &mut p)?),
            6..=9 => {
                let color = color_el("color", &mut p)?;
                let side = match kind {
                    6 => "top",
                    7 => "bottom",
                    8 => "left",
                    _ => "right",
                };
                borders.push_str(&border_el(side, p.u16()?, &color));
            }
            0x19 => font.push_str(if p.u16()? >= 600 { "<b/>" } else { "<b val=\"0\"/>" }),
            0x1A => font.push_str(underline(p.u16()?)),
            0x1B => font.push_str(script(p.u16()?)),
            0x1C => {
                let _ = write!(font, "<i{}/>", on(p.u8()?));
            }
            0x1D => {
                let _ = write!(font, "<strike{}/>", on(p.u8()?));
            }
            0x26 => {
                let n = usize::from(p.u16()?);
                let units: Vec<u16> = p.take(n * 2)?.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
                fmt = format!("<numFmt formatCode=\"{}\"/>", esc_attr(&String::from_utf16_lossy(&units)));
            }
            0x29 if fmt.is_empty() => fmt = format!("<numFmt numFmtId=\"{}\"/>", p.u16()?),
            _ => {}
        }
    }
    let mut s = String::from("<dxf>");
    if !font.is_empty() {
        let _ = write!(s, "<font>{font}</font>");
    }
    s.push_str(&fmt);
    if !fill.is_empty() || !pattern_type.is_empty() {
        let _ = write!(s, "<fill><patternFill{pattern_type}>{fill}</patternFill></fill>");
    }
    if !borders.is_empty() {
        let _ = write!(s, "<border>{borders}</border>");
    }
    s.push_str("</dxf>");
    Ok(s)
}

/// The attributes of a legacy 16-bit password verifier, if there is one.
pub(super) fn legacy_password(hash: u16, attr: &str) -> String {
    if hash == 0 { String::new() } else { format!(" {attr}=\"{hash:04X}\"") }
}

/// The attributes of an iterated password hash: hash, salt and algorithm name.
pub(super) fn password(b: &mut Bytes<'_>, spin: u32, prefix: &str) -> Out {
    let mut blob = || -> Out {
        let n = b.u32()?;
        Ok(gridcraft_model::b64::encode(b.take(n as usize)?))
    };
    let (hash, salt) = (blob()?, blob()?);
    let algorithm = b.string(255, true)?.unwrap_or_default();
    if hash.is_empty() {
        return Ok(String::new());
    }
    let name = |base: &str| crate::sheet_read::password_attr(prefix, base);
    Ok(format!(
        " {}=\"{}\" {}=\"{hash}\" {}=\"{salt}\" {}=\"{spin}\"",
        name("algorithmName"),
        esc_attr(&algorithm),
        name("hashValue"),
        name("saltValue"),
        name("spinCount")
    ))
}

const OPERATORS: [&str; 8] = ["between", "notBetween", "equal", "notEqual", "greaterThan", "lessThan", "greaterThanOrEqual", "lessThanOrEqual"];

const ICON_SETS: [&str; 17] = [
    "3Arrows",
    "3ArrowsGray",
    "3Flags",
    "3TrafficLights1",
    "3TrafficLights2",
    "3Signs",
    "3Symbols",
    "3Symbols2",
    "4Arrows",
    "4ArrowsGray",
    "4RedToBlack",
    "4Rating",
    "4TrafficLights",
    "5Arrows",
    "5ArrowsGray",
    "5Rating",
    "5Quarters",
];

fn icon_set(b: &mut Bytes<'_>) -> Result<&'static str, IoError> {
    ICON_SETS.get(b.u32()? as usize).copied().ok_or_else(|| invalid("unknown icon set"))
}

/// An open conditional-format block.
struct Rules {
    sqref: String,
    base: CellRef,
    rules: String,
    /// The open rule: its attributes, formulas and inner element.
    rule: Option<(String, String)>,
}

/// An AutoFilter being read, on a sheet or in a table.
#[derive(Default)]
struct Filter {
    out: String,
}

impl Filter {
    /// Handles a filter record; `false` when it is of another kind.
    fn record(&mut self, id: u16, b: &mut Bytes<'_>) -> Result<bool, IoError> {
        let s = &mut self.out;
        let flag = |v: u32| u8::from(v != 0);
        let _ = match id {
            161 => write!(s, "<autoFilter ref=\"{}\">", b.range()?.a1()),
            162 => write!(s, "</autoFilter>"),
            163 => write!(s, "<filterColumn colId=\"{}\">", b.u32()?),
            164 => write!(s, "</filterColumn>"),
            165 => write!(s, "<filters blank=\"{}\">", flag(b.u32()?)),
            166 => write!(s, "</filters>"),
            167 => write!(s, "<filter val=\"{}\"/>", esc_attr(&b.text(32767)?)),
            168 => write!(s, "<colorFilter dxfId=\"{}\" cellColor=\"{}\"/>", b.u32()?, flag(b.u32()?)),
            169 => {
                let set = icon_set(b)?;
                match b.u32()? {
                    u32::MAX => write!(s, "<iconFilter iconSet=\"{set}\"/>"),
                    icon => write!(s, "<iconFilter iconSet=\"{set}\" iconId=\"{icon}\"/>"),
                }
            }
            170 => {
                let flags = b.u8()?;
                write!(s, "<top10 top=\"{}\" percent=\"{}\" val=\"{}\"/>", flags & 1, flags >> 1 & 1, num(b.f64()?))
            }
            171 => {
                let kind = match b.u32()? {
                    1 => "aboveAverage",
                    2 => "belowAverage",
                    _ => "date",
                };
                write!(s, "<dynamicFilter type=\"{kind}\"/>")
            }
            172 => write!(s, "<customFilters and=\"{}\">", flag(b.u32()?)),
            173 => write!(s, "</customFilters>"),
            174 => {
                let (kind, op) = (b.u8()?, b.u8()?);
                let op = match op {
                    1 => "lessThan",
                    3 => "lessThanOrEqual",
                    4 => "greaterThan",
                    5 => "notEqual",
                    6 => "greaterThanOrEqual",
                    _ => "equal",
                };
                let val = match kind {
                    4 => num(b.f64()?),
                    6 => {
                        b.take(8)?;
                        b.text(32767)?
                    }
                    8 => if b.u8()? != 0 { "TRUE" } else { "FALSE" }.to_string(),
                    _ => String::new(),
                };
                write!(s, "<customFilter operator=\"{op}\" val=\"{}\"/>", esc_attr(&val))
            }
            _ => return Ok(false),
        };
        Ok(true)
    }

    /// The whole element; empty when it was cut short.
    fn finish(self) -> String {
        if self.out.ends_with("</autoFilter>") { self.out } else { String::new() }
    }
}

/// The settings of a worksheet around its cells.
pub(super) struct SheetLook<'a> {
    links: &'a Links,
    /// Elements before and after `<sheetData>`.
    pub head: String,
    pub tail: String,
    view: String,
    filter: Filter,
    rules: Option<Rules>,
    breaks: (String, String),
    row_breaks: bool,
    protection: String,
    lost: Option<&'static str>,
}

impl<'a> SheetLook<'a> {
    pub fn new(links: &'a Links) -> Self {
        SheetLook {
            links,
            head: String::new(),
            tail: String::new(),
            view: String::new(),
            filter: Filter::default(),
            rules: None,
            breaks: Default::default(),
            row_breaks: false,
            protection: String::new(),
            lost: None,
        }
    }

    /// What of this sheet could not be kept.
    pub fn lost(&self) -> Option<&'static str> {
        self.lost
    }

    pub fn finish(&mut self) -> String {
        let mut s = std::mem::take(&mut self.tail);
        s.push_str(&std::mem::take(&mut self.filter).finish());
        for (tag, breaks) in [("rowBreaks", &self.breaks.0), ("colBreaks", &self.breaks.1)] {
            if !breaks.is_empty() {
                let _ = write!(s, "<{tag}>{breaks}</{tag}>");
            }
        }
        s
    }

    fn text(&mut self, f: (&[u8], &[u8]), base: CellRef) -> Option<String> {
        let text = formula_text(f.0, f.1, base, Mode::Shared, self.links);
        if text.is_err() {
            self.lost = Some("Some XLSB conditional formats or validation rules use formulas with no counterpart and were skipped.");
        }
        text.ok()
    }

    /// Handles a record other than cells and merges. An error leaves nothing of it behind.
    pub fn record(&mut self, id: u16, mut b: Bytes<'_>) -> Result<(), IoError> {
        let b = &mut b;
        if self.filter.record(id, b)? {
            return Ok(());
        }
        let xml = match id {
            147 => {
                let flags = b.take(3)?.get(1).copied().unwrap_or(0);
                let tab = color_el("tabColor", b)?;
                let xml = format!("<sheetPr>{tab}<pageSetUpPr fitToPage=\"{}\"/></sheetPr>", flags & 1);
                self.head.push_str(&xml);
                return Ok(());
            }
            137 => {
                let flags = b.u16()?;
                let view = match b.u32()? {
                    1 => "pageBreakPreview",
                    2 => "pageLayout",
                    _ => "normal",
                };
                let top = CellRef::new(b.u32()?, b.u32()?);
                b.take(4)?;
                let zoom = b.u16()?;
                let bit = |n: u16| flags >> n & 1;
                self.view = format!(
                    "<sheetView view=\"{view}\" showFormulas=\"{}\" showGridLines=\"{}\" showRowColHeaders=\"{}\" showZeros=\"{}\" rightToLeft=\"{}\" topLeftCell=\"{}\" zoomScale=\"{}\">",
                    bit(1),
                    bit(2),
                    bit(3),
                    bit(4),
                    bit(5),
                    top.a1(),
                    if zoom == 0 { 100 } else { zoom }
                );
                return Ok(());
            }
            151 => {
                let (x, y) = (b.f64()?, b.f64()?);
                let top = CellRef::new(b.u32()?, b.u32()?);
                let active = pane(b.u32()?);
                let state = if b.u8()? & 1 != 0 { "frozen" } else { "split" };
                let _ = write!(
                    self.view,
                    "<pane xSplit=\"{}\" ySplit=\"{}\" topLeftCell=\"{}\" activePane=\"{active}\" state=\"{state}\"/>",
                    num(x),
                    num(y),
                    top.a1()
                );
                return Ok(());
            }
            152 => {
                let (pane, cell) = (pane(b.u32()?), CellRef::new(b.u32()?, b.u32()?));
                // An unsplit view has one selection, in the pane a file without panes doesn't name.
                let at = if self.view.contains("<pane ") { format!(" pane=\"{pane}\"") } else { String::new() };
                let _ = write!(self.view, "<selection{at} activeCell=\"{}\"/>", cell.a1());
                return Ok(());
            }
            138 => {
                // Only the first window's view is read.
                if !self.view.is_empty() && !self.head.contains("<sheetViews>") {
                    let _ = write!(self.head, "<sheetViews>{}</sheetView></sheetViews>", self.view);
                }
                return Ok(());
            }
            485 => {
                let (width, chars, height) = (b.u32()?, b.u16()?, b.u16()?);
                let width = if width == u32::MAX { String::new() } else { format!(" defaultColWidth=\"{}\"", num(f64::from(width) / 256.0)) };
                let _ = write!(self.head, "<sheetFormatPr baseColWidth=\"{chars}\"{width} defaultRowHeight=\"{}\"/>", num(f64::from(height) / 20.0));
                return Ok(());
            }
            60 => {
                let (first, last, width, style, flags) = (b.u32()?, b.u32()?, b.u32()?, b.u32()?, b.u16()?);
                let _ = write!(
                    self.head,
                    "<cols><col min=\"{}\" max=\"{}\" width=\"{}\" style=\"{style}\" hidden=\"{}\" customWidth=\"{}\" outlineLevel=\"{}\" collapsed=\"{}\"/></cols>",
                    first.saturating_add(1),
                    last.saturating_add(1),
                    num(f64::from(width) / 256.0),
                    flags & 1,
                    flags >> 1 & 1,
                    flags >> 8 & 7,
                    flags >> 12 & 1
                );
                return Ok(());
            }
            // Conditional formats.
            461 => {
                b.take(8)?;
                let (sqref, base) = sqref(b)?;
                self.rules = Some(Rules { sqref, base, rules: String::new(), rule: None });
                return Ok(());
            }
            463 => {
                let Some(base) = self.rules.as_ref().map(|r| r.base) else { return Ok(()) };
                let rule = self.rule(b, base)?;
                if let Some(r) = self.rules.as_mut() {
                    r.rule = rule;
                }
                return Ok(());
            }
            469 | 470 | 467 | 468 | 465 | 466 | 471 | 564 | 464 | 462 => return self.rule_part(id, b),
            64 => {
                let flags = b.u32()?;
                let (sqref, base) = sqref(b)?;
                let mut texts = [const { None }; 4];
                for t in &mut texts {
                    *t = b.string(255, true)?;
                }
                let (f1, f2) = (b.formula()?, b.formula()?);
                const KINDS: [&str; 8] = ["none", "whole", "decimal", "list", "date", "time", "textLength", "custom"];
                const STYLES: [&str; 3] = ["stop", "warning", "information"];
                let mut s = format!(
                    "<dataValidations><dataValidation type=\"{}\" errorStyle=\"{}\" operator=\"{}\" allowBlank=\"{}\" showDropDown=\"{}\" showInputMessage=\"{}\" showErrorMessage=\"{}\" sqref=\"{sqref}\"",
                    KINDS.get((flags & 15) as usize).unwrap_or(&"none"),
                    STYLES.get((flags >> 4 & 7) as usize).unwrap_or(&"stop"),
                    OPERATORS.get((flags >> 20 & 15) as usize).unwrap_or(&"between"),
                    flags >> 8 & 1,
                    flags >> 9 & 1,
                    flags >> 18 & 1,
                    flags >> 19 & 1
                );
                for (name, t) in ["errorTitle", "error", "promptTitle", "prompt"].iter().zip(&texts) {
                    if let Some(t) = t {
                        let _ = write!(s, " {name}=\"{}\"", esc_attr(&encode_xstring(t)));
                    }
                }
                s.push('>');
                for (i, f) in [f1, f2].into_iter().enumerate().filter(|(_, f)| !f.0.is_empty()) {
                    let Some(t) = self.text(f, base) else { return Ok(()) };
                    let _ = write!(s, "<formula{0}>{1}</formula{0}>", i + 1, esc(&t));
                }
                s + "</dataValidation></dataValidations>"
            }
            494 => {
                let mut s = format!("<hyperlinks><hyperlink ref=\"{}\"", b.range()?.a1());
                for name in ["id", "location", "tooltip", "display"] {
                    let v = b.text(32767)?;
                    if !v.is_empty() {
                        let _ = write!(s, " {name}=\"{}\"", esc_attr(&encode_xstring(&v)));
                    }
                }
                s + "/></hyperlinks>"
            }
            // Printing.
            477 => {
                let f = b.u16()?;
                format!(
                    "<printOptions horizontalCentered=\"{}\" verticalCentered=\"{}\" headings=\"{}\" gridLines=\"{}\"/>",
                    f & 1,
                    f >> 1 & 1,
                    f >> 2 & 1,
                    f >> 3 & 1
                )
            }
            476 => {
                let mut s = String::from("<pageMargins");
                for side in ["left", "right", "top", "bottom", "header", "footer"] {
                    let _ = write!(s, " {side}=\"{}\"", num(b.f64()?));
                }
                s + "/>"
            }
            478 => {
                let (paper, scale) = (b.u32()?, b.u32()?);
                b.take(12)?;
                let (first, fit_w, fit_h, f) = (b.u32()?, b.u32()?, b.u32()?, b.u16()?);
                const ERRORS: [&str; 4] = ["displayed", "blank", "dash", "NA"];
                format!(
                    "<pageSetup paperSize=\"{paper}\" scale=\"{}\" firstPageNumber=\"{first}\" fitToWidth=\"{fit_w}\" fitToHeight=\"{fit_h}\" pageOrder=\"{}\" orientation=\"{}\" blackAndWhite=\"{}\" draft=\"{}\" cellComments=\"{}\" useFirstPageNumber=\"{}\" errors=\"{}\"/>",
                    if scale == 0 { 100 } else { scale },
                    if f & 1 != 0 { "overThenDown" } else { "downThenOver" },
                    if f & 2 != 0 { "landscape" } else { "portrait" },
                    f >> 3 & 1,
                    f >> 4 & 1,
                    match (f & 0x20, f & 0x100) {
                        (0, _) => "none",
                        (_, 0) => "asDisplayed",
                        _ => "atEnd",
                    },
                    f >> 7 & 1,
                    ERRORS.get(usize::from(f >> 9 & 3)).unwrap_or(&"displayed")
                )
            }
            479 => {
                let f = b.u16()?;
                let mut s = format!(
                    "<headerFooter differentOddEven=\"{}\" differentFirst=\"{}\" scaleWithDoc=\"{}\" alignWithMargins=\"{}\">",
                    f & 1,
                    f >> 1 & 1,
                    f >> 2 & 1,
                    f >> 3 & 1
                );
                for tag in ["oddHeader", "oddFooter", "evenHeader", "evenFooter", "firstHeader", "firstFooter"] {
                    if let Some(t) = b.string(32767, true)? {
                        let _ = write!(s, "<{tag}>{}</{tag}>", esc(&t));
                    }
                }
                s + "</headerFooter>"
            }
            392 | 394 => {
                self.row_breaks = id == 392;
                return Ok(());
            }
            396 => {
                let to = if self.row_breaks { &mut self.breaks.0 } else { &mut self.breaks.1 };
                let _ = write!(to, "<brk id=\"{}\"/>", b.u32()?);
                return Ok(());
            }
            // Protection: the iterated hash comes in a record of its own, before the legacy one.
            678 => {
                let spin = b.u32()?;
                b.take(64)?;
                self.protection = password(b, spin, "")?;
                return Ok(());
            }
            535 => {
                let hash = b.u16()?;
                if b.u32()? == 0 {
                    return Ok(());
                }
                let mut s = String::from("<sheetProtection sheet=\"1\"");
                s.push_str(&if self.protection.is_empty() { legacy_password(hash, "password") } else { std::mem::take(&mut self.protection) });
                for name in [
                    "objects",
                    "scenarios",
                    "formatCells",
                    "formatColumns",
                    "formatRows",
                    "insertColumns",
                    "insertRows",
                    "insertHyperlinks",
                    "deleteColumns",
                    "deleteRows",
                    "selectLockedCells",
                    "sort",
                    "autoFilter",
                    "pivotTables",
                    "selectUnlockedCells",
                ] {
                    // The record says what is allowed, the attribute what is not.
                    let _ = write!(s, " {name}=\"{}\"", u8::from(b.u32()? == 0));
                }
                s + "/>"
            }
            550 => format!("<drawing id=\"{}\"/>", esc_attr(&b.text(255)?)),
            661 => format!("<tableParts><tablePart id=\"{}\"/></tableParts>", esc_attr(&b.text(255)?)),
            _ => return Ok(()),
        };
        self.tail.push_str(&xml);
        Ok(())
    }

    /// A conditional-format rule up to its inner element; `None` when it can't be kept.
    fn rule(&mut self, b: &mut Bytes<'_>, base: CellRef) -> Result<Option<(String, String)>, IoError> {
        let (kind, template, dxf, priority, param) = (b.u32()?, b.u32()?, b.u32()?, b.u32()?, b.u32()?);
        b.take(8)?;
        let flags = b.u16()?;
        let sizes = [b.u32()?, b.u32()?, b.u32()?];
        let text = b.string(32767, true)?;
        let mut attrs = format!(" priority=\"{priority}\" stopIfTrue=\"{}\"", flags >> 1 & 1);
        if dxf != u32::MAX {
            let _ = write!(attrs, " dxfId=\"{dxf}\"");
        }
        let mut formulas = String::new();
        for _ in sizes.iter().filter(|&&n| n > 0) {
            let f = b.formula()?;
            // Only these two kinds are their formulas; the others name what they test.
            if kind == 1 || (kind == 2 && template == 1) {
                let Some(t) = self.text(f, base) else { return Ok(None) };
                let _ = write!(formulas, "<formula>{}</formula>", esc(&t));
            }
        }
        let mut add = |kind: &str, more: String| {
            let _ = write!(attrs, " type=\"{kind}\"{more}");
        };
        match (kind, template) {
            (1, _) => {
                let op = param.checked_sub(1).and_then(|i| OPERATORS.get(i as usize)).ok_or_else(|| invalid("unknown operator"))?;
                add("cellIs", format!(" operator=\"{op}\""));
            }
            (3, _) => add("colorScale", String::new()),
            (4, _) => add("dataBar", String::new()),
            (5, _) => add("top10", format!(" rank=\"{param}\" bottom=\"{}\" percent=\"{}\"", flags >> 3 & 1, flags >> 4 & 1)),
            (6, _) => add("iconSet", String::new()),
            (_, 7) => add("uniqueValues", String::new()),
            (_, 8) => {
                let kind = match param {
                    0 => "containsText",
                    1 => "notContainsText",
                    2 => "beginsWith",
                    _ => "endsWith",
                };
                add(kind, format!(" text=\"{}\"", esc_attr(&encode_xstring(&text.unwrap_or_default()))));
            }
            (_, 9) => add("containsBlanks", String::new()),
            (_, 10) => add("notContainsBlanks", String::new()),
            (_, 11) => add("containsErrors", String::new()),
            (_, 12) => add("notContainsErrors", String::new()),
            (_, 15..=24) => {
                const PERIODS: [&str; 10] =
                    ["today", "tomorrow", "yesterday", "last7Days", "lastMonth", "nextMonth", "thisWeek", "nextWeek", "lastWeek", "thisMonth"];
                add("timePeriod", format!(" timePeriod=\"{}\"", PERIODS.get(template as usize - 15).unwrap_or(&"today")));
            }
            (_, 25 | 26 | 29 | 30) => {
                let (above, equal) = (matches!(template, 25 | 29), matches!(template, 29 | 30));
                add("aboveAverage", format!(" aboveAverage=\"{}\" equalAverage=\"{}\" stdDev=\"{param}\"", u8::from(above), u8::from(equal)));
            }
            (_, 27) => add("duplicateValues", String::new()),
            (_, 1) => add("expression", String::new()),
            _ => return Ok(None),
        }
        Ok(Some((attrs, formulas)))
    }

    /// The records inside a rule, and the ends of the rule and its block.
    fn rule_part(&mut self, id: u16, b: &mut Bytes<'_>) -> Result<(), IoError> {
        let Some(rules) = self.rules.as_mut() else { return Ok(()) };
        if id == 462 {
            if !rules.rules.is_empty() {
                let _ = write!(self.tail, "<conditionalFormatting sqref=\"{}\">{}</conditionalFormatting>", rules.sqref, rules.rules);
            }
            self.rules = None;
            return Ok(());
        }
        let base = rules.base;
        let Some((attrs, mut inner)) = rules.rule.take() else { return Ok(()) };
        let xml = match id {
            464 => {
                let _ = write!(rules.rules, "<cfRule{attrs}>{inner}</cfRule>");
                return Ok(());
            }
            469 => "<colorScale>".to_string(),
            470 => "</colorScale>".to_string(),
            467 => format!("<dataBar minLength=\"{}\" maxLength=\"{}\" showValue=\"{}\">", b.u8()?, b.u8()?, b.u8()?),
            468 => "</dataBar>".to_string(),
            465 => {
                let set = icon_set(b)?;
                let f = b.u16()?;
                format!("<iconSet iconSet=\"{set}\" showValue=\"{}\" reverse=\"{}\">", u8::from(f & 2 == 0), f >> 2 & 1)
            }
            466 => "</iconSet>".to_string(),
            564 => format!("<color {}/>", color(b)?.unwrap_or_else(|| "auto=\"1\"".into())),
            _ => {
                let kind = match b.u32()? {
                    2 => "min",
                    3 => "max",
                    4 => "percent",
                    5 => "percentile",
                    7 => "formula",
                    _ => "num",
                };
                let n = b.f64()?;
                b.take(8)?;
                let val = if b.u32()? > 0 {
                    let f = b.formula()?;
                    // Without its formula the rule would mean something else: it is dropped.
                    let Some(t) = self.text(f, base) else { return Ok(()) };
                    esc_attr(&t)
                } else {
                    num(n)
                };
                format!("<cfvo type=\"{kind}\" val=\"{val}\"/>")
            }
        };
        inner.push_str(&xml);
        if let Some(rules) = self.rules.as_mut() {
            rules.rule = Some((attrs, inner));
        }
        Ok(())
    }
}

fn pane(i: u32) -> &'static str {
    match i {
        0 => "bottomRight",
        1 => "topRight",
        2 => "bottomLeft",
        _ => "topLeft",
    }
}

/// A list of ranges as text, with the cell its rules' relative references count from.
fn sqref(b: &mut Bytes<'_>) -> Result<(String, CellRef), IoError> {
    let mut s = String::new();
    let mut base = None;
    for _ in 0..b.u32()? {
        let r = b.range()?;
        base = base.or(Some(r.start));
        if !s.is_empty() {
            s.push(' ');
        }
        s.push_str(&r.a1());
    }
    Ok((s, base.ok_or_else(|| invalid("rule without cells"))?))
}

/// The `.xlsx` part of a sheet's comments.
pub(super) fn comments(bytes: &[u8], budget: &mut Budget, report: &mut ReadReport) -> Out {
    let mut records = Records::new(bytes);
    let (mut authors, mut list) = (String::new(), String::new());
    let mut open = None;
    while let Some((id, payload)) = records.next(report)? {
        let mut b = Bytes::new(payload);
        match id {
            632 => {
                let _ = write!(authors, "<author>{}</author>", esc(&b.text(255)?));
            }
            635 => open = Some((b.u32()?, b.range()?.start)),
            637 => {
                if let Some((author, cell)) = open.take() {
                    let text = rich_string(&mut b)?;
                    budget.text(text.len())?;
                    let _ = write!(list, "<comment ref=\"{}\" authorId=\"{author}\"><text>{}</text></comment>", cell.a1(), t_el(&text));
                }
            }
            _ => {}
        }
    }
    Ok(format!("<comments><authors>{authors}</authors><commentList>{list}</commentList></comments>"))
}

pub(super) struct Column {
    pub name: String,
    attrs: String,
    /// Calculated-column and totals-row formulas: whether it is the totals one, tokens and extra data.
    formulas: Vec<(bool, Vec<u8>, Vec<u8>)>,
}

pub(super) struct Table {
    pub id: u32,
    pub name: String,
    pub columns: Vec<Column>,
    /// The first data row, which `[#This Row]` formulas are read at.
    base: CellRef,
    attrs: String,
    filter: String,
    style: String,
}

/// Reads a table part.
pub(super) fn table(bytes: &[u8], report: &mut ReadReport) -> Result<Table, IoError> {
    let mut records = Records::new(bytes);
    let Some((343, payload)) = records.next(report)? else { return Err(invalid("missing table begin record")) };
    let mut b = Bytes::new(payload);
    let range = b.range()?;
    b.u32()?;
    let (id, header, totals) = (b.u32()?, b.u32()?, b.u32()?);
    b.take(4 + 24 + 4)?;
    let name = b.string(255, true)?.unwrap_or_default();
    let shown = b.text(255)?;
    let attrs = format!(
        " id=\"{id}\" name=\"{}\" displayName=\"{}\" ref=\"{}\" headerRowCount=\"{header}\" totalsRowCount=\"{totals}\"",
        esc_attr(&name),
        esc_attr(&shown),
        range.a1()
    );
    let base = CellRef::new(range.start.row.saturating_add(header).min(range.end.row), range.start.col);
    let mut filter = Filter::default();
    let mut t = Table { id, name: shown, columns: vec![], base, attrs, filter: String::new(), style: String::new() };
    while let Some((id, payload)) = records.next(report)? {
        let mut b = Bytes::new(payload);
        if filter.record(id, &mut b)? {
            continue;
        }
        match id {
            347 => {
                const TOTALS: [&str; 10] = ["none", "average", "count", "countNums", "max", "min", "sum", "stdDev", "var", "custom"];
                let (id, totals) = (b.u32()?, b.u32()?);
                b.take(16)?;
                b.string(255, true)?;
                let (name, label) = (b.text(255)?, b.string(32767, true)?);
                let mut attrs = format!(" id=\"{id}\" totalsRowFunction=\"{}\"", TOTALS.get(totals as usize).unwrap_or(&"none"));
                if let Some(l) = label {
                    let _ = write!(attrs, " totalsRowLabel=\"{}\"", esc_attr(&encode_xstring(&l)));
                }
                t.columns.push(Column { name, attrs, formulas: vec![] });
            }
            351 | 352 => {
                b.u8()?;
                let (rgce, rgcb) = b.formula()?;
                if let Some(c) = t.columns.last_mut() {
                    c.formulas.push((id == 352, rgce.to_vec(), rgcb.to_vec()));
                }
            }
            513 => {
                let f = b.u16()?;
                t.style = format!(
                    "<tableStyleInfo name=\"{}\" showFirstColumn=\"{}\" showLastColumn=\"{}\" showRowStripes=\"{}\" showColumnStripes=\"{}\"/>",
                    esc_attr(&b.string(255, true)?.unwrap_or_default()),
                    f & 1,
                    f >> 1 & 1,
                    f >> 2 & 1,
                    f >> 3 & 1
                );
            }
            _ => {}
        }
    }
    t.filter = filter.finish();
    Ok(t)
}

impl Table {
    /// The `.xlsx` part; a column formula with no counterpart is left out.
    pub fn xml(&self, links: &Links) -> String {
        let mut s = format!("<table{}>{}<tableColumns>", self.attrs, self.filter);
        for c in &self.columns {
            let _ = write!(s, "<tableColumn name=\"{}\"{}>", esc_attr(&encode_xstring(&c.name)), c.attrs);
            for (totals, rgce, rgcb) in &c.formulas {
                if let Ok(t) = formula_text(rgce, rgcb, self.base, Mode::Cell, links) {
                    let tag = if *totals { "totalsRowFormula" } else { "calculatedColumnFormula" };
                    let _ = write!(s, "<{tag}>{}</{tag}>", esc(&t));
                }
            }
            s.push_str("</tableColumn>");
        }
        let _ = write!(s, "</tableColumns>{}</table>", self.style);
        s
    }
}
