//! How an `.xls` workbook looks: fonts, colours, cell formats and conditional formats
//! ([MS-XLS] 2.4.122 Font, 2.4.353 XF, 2.4.355 XFExt, 2.4.42 CF, 2.5.92 DXFN).
//!
//! The classic records only know the 56 palette colours. Excel 2007 and later write the exact
//! colour beside them (XFExt, CFEx), which is used when the file still matches its checksum.

use std::sync::Arc;

use gridcraft_core::{CellRef, RangeRef};
use gridcraft_model::{
    Alignment, BorderLine, BorderStyle, Borders, CfOperator, CfRule, Color, CondFormat, Fill, Font, HAlign, NumFmt, PatternType, Style, Theme,
    Underline, VAlign, VertAlign, style::Protection,
};

use super::formula::{Links, Mode, decode};
use super::records::Cursor;
use crate::IoError;
use crate::tables::INDEXED;

const MAX_FONTS: usize = 65_536;
const MAX_CF_RANGES: usize = 8192;
/// The default cell format's place in the XF table.
const DEFAULT_CELL_XF: usize = 15;
/// Bytes of an XF record, and of the DXFN font and border blocks.
const XF_LEN: usize = 20;
const DXF_FONT_LEN: usize = 118;
/// FrtHeader: the start of every "future" record.
const FRT_HEADER: usize = 12;

/// The Office theme of Excel 2007 and 2010, which a workbook names by version only.
const THEME_2007: [u32; 12] =
    [0xFFFFFF, 0x000000, 0xEEECE1, 0x1F497D, 0x4F81BD, 0xC0504D, 0x9BBB59, 0x8064A2, 0x4BACC6, 0xF79646, 0x0000FF, 0x800080];
/// The Office theme of Excel 2013 to 2021.
const THEME_2013: [u32; 12] =
    [0xFFFFFF, 0x000000, 0xE7E6E6, 0x44546A, 0x4472C4, 0xED7D31, 0xA5A5A5, 0xFFC000, 0x5B9BD5, 0x70AD47, 0x0563C1, 0x954F72];
const LAST_2007_THEME: u32 = 124_226;

pub(super) struct Xf {
    pub ifmt: u16,
    font: usize,
    style: Style,
}

pub(super) struct Look {
    pub fonts: Vec<Font>,
    /// Their colours: the palette follows the fonts.
    font_colors: Vec<u16>,
    pub xfs: Vec<Xf>,
    palette: [u32; 64],
    /// The bytes of the XF records so far, checksummed by XFCRC.
    crc: u32,
    /// The XFExt records belong to these XFs.
    exts: bool,
    theme_version: Option<u32>,
    theme_package: Vec<u8>,
}

impl Default for Look {
    fn default() -> Self {
        Look { fonts: vec![], font_colors: vec![], xfs: vec![], palette: INDEXED, crc: 0, exts: false, theme_version: None, theme_package: vec![] }
    }
}

/// A colour given by an extension property ([MS-XLS] 2.5.107, ExtProp).
struct Ext {
    kind: u16,
    color: Color,
}

impl Look {
    pub fn color(&self, icv: u32) -> Color {
        usize::try_from(icv).ok().and_then(|i| self.palette.get(i)).map_or(Color::Auto, |&c| Color::Rgb(c))
    }

    /// Palette: the 56 changeable colours, from index 8.
    pub fn palette(&mut self, c: &mut Cursor<'_, '_>) -> Result<(), IoError> {
        let n = usize::from(c.u16()?);
        for slot in self.palette.iter_mut().skip(8).take(n) {
            let (r, g, b) = (c.u8()?, c.u8()?, c.u8()?);
            c.skip(1)?;
            *slot = u32::from_be_bytes([0, r, g, b]);
        }
        Ok(())
    }

    pub fn font(&mut self, c: &mut Cursor<'_, '_>) -> Result<(), IoError> {
        if self.fonts.len() >= MAX_FONTS {
            return Ok(());
        }
        let size = f32::from(c.u16()?) / 20.0;
        let flags = c.u16()?;
        let icv = c.u16()?;
        let weight = c.u16()?;
        let vert = script(c.u16()?);
        let underline = underline(c.u8()?);
        c.skip(3)?;
        let name = c.short_string()?;
        self.font_colors.push(icv);
        self.fonts.push(Font {
            name,
            size,
            bold: weight >= 600,
            italic: flags & 0x02 != 0,
            strike: flags & 0x08 != 0,
            underline,
            color: Color::Auto,
            vert,
        });
        Ok(())
    }

    pub fn xf(&mut self, c: &mut Cursor<'_, '_>) -> Result<(), IoError> {
        let mut raw = c.rest();
        if raw.len() < XF_LEN {
            // Kept for its place in the table.
            raw.resize(XF_LEN, 0);
        }
        self.crc = checksum(self.crc, &raw);
        let parts = [raw.as_slice()];
        let mut c = Cursor::new(&parts);
        // Font 4 does not exist: the number after 3 is 5.
        let font = usize::from(c.u16()?);
        let ifmt = c.u16()?;
        let flags = c.u16()?;
        let (align, rotation, indent, _used) = (c.u8()?, c.u8()?, c.u8()?, c.u8()?);
        let (side, side_color, fill_color) = (c.u32()?, c.u32()?, u32::from(c.u16()?));
        let line = |style: u32, icv: u32| BorderLine { style: border(style & 0xF), color: self.border_color(icv & 0x7F) };
        let diag = line(side_color >> 21, side_color >> 14);
        let none = BorderLine::default();
        let style = Style {
            align: Alignment {
                h: halign(align & 7),
                v: valign((align >> 4) & 7),
                wrap: align & 0x08 != 0,
                shrink: indent & 0x10 != 0,
                indent: indent & 0x0F,
                rotation: degrees(rotation),
            },
            borders: Borders {
                left: line(side, side >> 16),
                right: line(side >> 4, side >> 23),
                top: line(side >> 8, side_color),
                bottom: line(side >> 12, side_color >> 7),
                diag_down: if side & 0x4000_0000 != 0 { diag } else { none },
                diag_up: if side & 0x8000_0000 != 0 { diag } else { none },
            },
            fill: match pattern(side_color >> 26) {
                PatternType::None => Fill::default(),
                pattern => Fill { pattern, fg: self.color(fill_color & 0x7F), bg: self.color((fill_color >> 7) & 0x7F) },
            },
            protection: Protection { locked: flags & 1 != 0, hidden: flags & 2 != 0 },
            ..Style::default()
        };
        self.xfs.push(Xf { ifmt, font: if font > 4 { font - 1 } else { font }, style });
        Ok(())
    }

    /// A line without a colour of its own is automatic.
    fn border_color(&self, icv: u32) -> Color {
        if icv == 0 { Color::Auto } else { self.color(icv) }
    }

    /// XFCRC: the XFExt records are only true while the XFs are the ones they were written for.
    pub fn xf_crc(&mut self, c: &mut Cursor<'_, '_>) -> Result<(), IoError> {
        c.skip(FRT_HEADER + 2)?;
        self.exts = usize::from(c.u16()?) == self.xfs.len() && c.u32()? == self.crc;
        Ok(())
    }

    pub fn xf_ext(&mut self, c: &mut Cursor<'_, '_>) -> Result<(), IoError> {
        if !self.exts {
            return Ok(());
        }
        c.skip(FRT_HEADER + 2)?;
        let i = usize::from(c.u16()?);
        c.skip(2)?;
        let exts = ext_props(c)?;
        let Some(xf) = self.xfs.get_mut(i) else { return Ok(()) };
        apply_exts(&mut xf.style, &exts);
        Ok(())
    }

    pub fn theme(&mut self, c: &mut Cursor<'_, '_>) -> Result<(), IoError> {
        c.skip(FRT_HEADER)?;
        self.theme_version = Some(c.u32()?);
        self.theme_package = c.rest();
        Ok(())
    }

    /// ContinueFrt12 after the Theme record.
    pub fn theme_more(&mut self, c: &mut Cursor<'_, '_>) -> Result<(), IoError> {
        if self.theme_version.is_some() {
            c.skip(FRT_HEADER)?;
            self.theme_package.extend_from_slice(&c.rest());
        }
        Ok(())
    }

    /// The workbook's theme; `None` for files older than themes.
    pub fn read_theme(&self) -> Option<Theme> {
        let version = self.theme_version?;
        if version == 0 {
            let root = crate::package::Package::open(&self.theme_package).ok()?.read_xml("theme/theme/theme1.xml").ok()??;
            return Some(crate::theme::read_theme(&root));
        }
        let colors = if version <= LAST_2007_THEME { THEME_2007 } else { THEME_2013 };
        Some(Theme { name: "Office".into(), colors, ..Theme::default() })
    }

    /// One model style per XF, and the default cell format among them.
    pub fn styles(&self, num_fmt: impl Fn(u16) -> NumFmt) -> (Vec<Style>, Option<Style>) {
        let styles: Vec<Style> = self
            .xfs
            .iter()
            .map(|xf| {
                let mut s = Style { num_fmt: num_fmt(xf.ifmt), ..xf.style.clone() };
                let exact = s.font.color;
                if let (Some(f), Some(icv)) = (self.fonts.get(xf.font), self.font_colors.get(xf.font)) {
                    s.font = f.clone();
                    s.font.color = match exact {
                        Color::Auto => self.color(u32::from(*icv)),
                        // Text 1 is what "automatic" means in practice, as when an .xlsx is read.
                        Color::Theme(1, 0) => Color::Auto,
                        c => c,
                    };
                }
                s
            })
            .collect();
        let default = styles.get(DEFAULT_CELL_XF).cloned();
        (styles, default)
    }

    /// A differential format ([MS-XLS] 2.5.92): only what it sets is taken.
    fn dxf(&self, c: &mut Cursor<'_, '_>, num_fmt: impl Fn(u16) -> NumFmt) -> Result<Style, IoError> {
        let unset = c.u32()?;
        let more = c.u16()?;
        let has = |bit: u32| unset & (1 << bit) != 0;
        let set = |bit: u32| !has(bit);
        let mut s = Style::default();
        if has(25) {
            if more & 1 == 0 {
                c.skip(1)?;
                let ifmt = u16::from(c.u8()?);
                if set(19) {
                    s.num_fmt = num_fmt(ifmt);
                }
            } else {
                c.skip(2)?;
                let code = c.string()?;
                if set(19) {
                    s.num_fmt = NumFmt::new(&code);
                }
            }
        }
        if has(26) {
            let raw = c.take(DXF_FONT_LEN)?;
            let parts = [raw.as_slice()];
            let mut f = Cursor::new(&parts);
            f.skip(64 + 4)?; // the name, the height
            let flags = f.u32()?;
            let (weight, vert, line) = (f.u16()?, f.u16()?, f.u8()?);
            f.skip(3)?;
            let icv = f.u32()?;
            f.skip(4)?;
            let (flags_unset, vert_unset, line_unset, weight_unset) = (f.u32()?, f.u32()?, f.u32()?, f.u32()?);
            s.font.italic = flags_unset & 0x02 == 0 && flags & 0x02 != 0;
            s.font.strike = flags_unset & 0x80 == 0 && flags & 0x80 != 0;
            s.font.bold = weight_unset == 0 && weight >= 600;
            if vert_unset == 0 {
                s.font.vert = script(vert);
            }
            if line_unset == 0 {
                s.font.underline = underline(line);
            }
            s.font.color = self.color(icv);
        }
        if has(27) {
            c.skip(8)?;
        }
        if has(28) {
            let (side, side_color) = (c.u32()?, c.u32()?);
            let line = |bit: u32, style: u32, icv: u32| {
                if set(bit) { BorderLine { style: border(style & 0xF), color: self.border_color(icv & 0x7F) } } else { BorderLine::default() }
            };
            s.borders.left = line(10, side, side >> 16);
            s.borders.right = line(11, side >> 4, side >> 23);
            s.borders.top = line(12, side >> 8, side_color);
            s.borders.bottom = line(13, side >> 12, side_color >> 7);
        }
        if has(29) {
            let v = c.u32()?;
            let fg = if set(17) { self.color((v >> 16) & 0x7F) } else { Color::Auto };
            let bg = if set(18) { self.color((v >> 23) & 0x7F) } else { Color::Auto };
            s.fill = dxf_fill(set(16).then(|| pattern((v >> 10) & 0x3F)), fg, bg);
        }
        if has(30) {
            c.skip(2)?;
        }
        Ok(s)
    }
}

/// As in an .xlsx, the colour of a solid differential fill is its background colour.
fn dxf_fill(pattern: Option<PatternType>, fg: Color, bg: Color) -> Fill {
    match pattern {
        None | Some(PatternType::Solid) => match if bg != Color::Auto { bg } else { fg } {
            Color::Auto if pattern.is_none() => Fill::default(),
            c => Fill::solid(c),
        },
        Some(PatternType::None) => Fill::default(),
        Some(pattern) => Fill { pattern, fg, bg },
    }
}

fn apply_exts(s: &mut Style, exts: &[Ext]) {
    for e in exts {
        match e.kind {
            4 => s.fill.fg = e.color,
            5 => s.fill.bg = e.color,
            7 => s.borders.top.color = e.color,
            8 => s.borders.bottom.color = e.color,
            9 => s.borders.left.color = e.color,
            10 => s.borders.right.color = e.color,
            11 => {
                s.borders.diag_down.color = e.color;
                s.borders.diag_up.color = e.color;
            }
            13 => s.font.color = e.color,
            _ => {}
        }
    }
    // A side without a line has no colour to keep: equal styles stay equal.
    let b = &mut s.borders;
    for l in [&mut b.left, &mut b.right, &mut b.top, &mut b.bottom, &mut b.diag_down, &mut b.diag_up] {
        if l.is_none() {
            *l = BorderLine::default();
        }
    }
    if s.fill.pattern == PatternType::None {
        s.fill = Fill::default();
    }
}

/// `cexts` and the extension properties after it; only colours are kept.
fn ext_props(c: &mut Cursor<'_, '_>) -> Result<Vec<Ext>, IoError> {
    let n = usize::from(c.u16()?);
    let mut out = vec![];
    for _ in 0..n.min(c.remaining() / 4) {
        let kind = c.u16()?;
        let len = usize::from(c.u16()?).saturating_sub(4);
        let data = c.take(len)?;
        if !matches!(kind, 4 | 5 | 7..=11 | 13) {
            continue;
        }
        // FullColorExt: the colour's type, its tint and its value.
        let parts = [data.as_slice()];
        let mut d = Cursor::new(&parts);
        let (Ok(ty), Ok(tint), Ok(value)) = (d.u16(), d.u16(), d.u32()) else { continue };
        let [r, g, b, _] = value.to_le_bytes();
        let color = match ty {
            2 => Color::rgb(r, g, b),
            3 if value < 12 => Color::Theme(r, (f64::from(tint as i16) / f64::from(i16::MAX) * 1000.0).round() as i16),
            _ => continue,
        };
        out.push(Ext { kind, color });
    }
    Ok(out)
}

/// MsoCrc32Compute ([MS-OSHARED] 2.4.3).
fn checksum(mut crc: u32, bytes: &[u8]) -> u32 {
    for b in bytes {
        let mut v = (crc >> 24 ^ u32::from(*b)) << 24;
        for _ in 0..8 {
            v = if v & 0x8000_0000 != 0 { v << 1 ^ 0xAF } else { v << 1 };
        }
        crc = crc << 8 ^ (v & 0xFFFF);
    }
    crc
}

fn script(v: u16) -> VertAlign {
    match v {
        1 => VertAlign::Superscript,
        2 => VertAlign::Subscript,
        _ => VertAlign::Baseline,
    }
}

fn underline(v: u8) -> Underline {
    match v {
        1 => Underline::Single,
        2 => Underline::Double,
        0x21 => Underline::SingleAccounting,
        0x22 => Underline::DoubleAccounting,
        _ => Underline::None,
    }
}

fn halign(v: u8) -> HAlign {
    match v {
        1 => HAlign::Left,
        2 => HAlign::Center,
        3 => HAlign::Right,
        4 => HAlign::Fill,
        5 => HAlign::Justify,
        6 => HAlign::CenterAcross,
        7 => HAlign::Distributed,
        _ => HAlign::General,
    }
}

fn valign(v: u8) -> VAlign {
    match v {
        0 => VAlign::Top,
        1 => VAlign::Center,
        3 => VAlign::Justify,
        4 => VAlign::Distributed,
        _ => VAlign::Bottom,
    }
}

fn degrees(v: u8) -> i16 {
    match v {
        0..=90 => i16::from(v),
        91..=180 => 90 - i16::from(v),
        255 => 255,
        _ => 0,
    }
}

fn border(v: u32) -> BorderStyle {
    match v {
        1 => BorderStyle::Thin,
        2 => BorderStyle::Medium,
        3 => BorderStyle::Dashed,
        4 => BorderStyle::Dotted,
        5 => BorderStyle::Thick,
        6 => BorderStyle::Double,
        7 => BorderStyle::Hair,
        8 => BorderStyle::MediumDashed,
        9 => BorderStyle::DashDot,
        10 => BorderStyle::MediumDashDot,
        11 => BorderStyle::DashDotDot,
        12 => BorderStyle::MediumDashDotDot,
        13 => BorderStyle::SlantDashDot,
        _ => BorderStyle::None,
    }
}

fn pattern(v: u32) -> PatternType {
    match v {
        1 => PatternType::Solid,
        2 => PatternType::Gray50,
        3 => PatternType::Gray75,
        4 => PatternType::Gray25,
        5 => PatternType::DarkHorizontal,
        6 => PatternType::DarkVertical,
        7 => PatternType::DarkDown,
        8 => PatternType::DarkUp,
        9 => PatternType::DarkGrid,
        10 => PatternType::DarkTrellis,
        11 => PatternType::LightHorizontal,
        12 => PatternType::LightVertical,
        13 => PatternType::LightDown,
        14 => PatternType::LightUp,
        15 => PatternType::LightGrid,
        16 => PatternType::LightTrellis,
        17 => PatternType::Gray125,
        18 => PatternType::Gray0625,
        _ => PatternType::None,
    }
}

/// The conditional formats of one sheet while its records are read.
#[derive(Default)]
pub(super) struct CondFormats {
    out: Vec<CondFormat>,
    /// CondFmt.nID and the number of the rule in its block, for the CFEx record that adds to it.
    ids: Vec<(u16, u16)>,
    block: Option<(u16, u16, Vec<RangeRef>)>,
}

impl CondFormats {
    /// CondFmt: the cells the next CF records are for.
    pub fn block(&mut self, c: &mut Cursor<'_, '_>) -> Result<(), IoError> {
        c.skip(2)?;
        let id = c.u16()? >> 1;
        c.skip(8)?;
        let n = usize::from(c.u16()?);
        let mut ranges = vec![];
        for _ in 0..n.min(c.remaining() / 8).min(MAX_CF_RANGES) {
            let (r0, r1, c0, c1) = (c.u16()?, c.u16()?, c.u16()?, c.u16()?);
            if r0 <= r1 && c0 <= c1 && c1 < 256 {
                ranges.push(RangeRef::new(CellRef::new(u32::from(r0), u32::from(c0)), CellRef::new(u32::from(r1), u32::from(c1))));
            }
        }
        self.block = Some((id, 0, ranges));
        Ok(())
    }

    /// CF: one rule. `Ok(false)` when it uses something the model can't hold.
    pub fn rule(&mut self, c: &mut Cursor<'_, '_>, look: &Look, links: &Links, num_fmt: impl Fn(u16) -> NumFmt) -> Result<bool, IoError> {
        let Some((id, index, ranges)) = self.block.as_mut() else { return Ok(true) };
        let key = (*id, *index);
        *index = index.saturating_add(1);
        let Some(base) = ranges.first().map(|r| r.start) else { return Ok(true) };
        let ranges = ranges.clone();
        let (kind, op) = (c.u8()?, c.u8()?);
        let (len_a, len_b) = (usize::from(c.u16()?), usize::from(c.u16()?));
        let style = Arc::new(look.dxf(c, num_fmt)?);
        let (a, b) = (c.take(len_a)?, c.take(len_b)?);
        // The references are offsets from the cell the rule is tested on.
        let text = |rgce: &[u8]| decode(rgce, &[], base, Mode::Shared, links).ok().map(|e| gridcraft_formula::print(&e));
        let Some(a) = text(&a) else { return Ok(false) };
        let b = if b.is_empty() { None } else { text(&b) };
        let rule = match (kind, op) {
            (1, 1..=8) => {
                let op = match op {
                    1 => CfOperator::Between,
                    2 => CfOperator::NotBetween,
                    3 => CfOperator::Equal,
                    4 => CfOperator::NotEqual,
                    5 => CfOperator::Greater,
                    6 => CfOperator::Less,
                    7 => CfOperator::GreaterOrEqual,
                    _ => CfOperator::LessOrEqual,
                };
                if b.is_none() && matches!(op, CfOperator::Between | CfOperator::NotBetween) {
                    return Ok(false);
                }
                CfRule::CellIs { op, a, b, style }
            }
            (2, _) => CfRule::Expression { formula: a, style },
            _ => return Ok(false),
        };
        let priority = u32::try_from(self.out.len()).unwrap_or(u32::MAX).saturating_add(1);
        // Before Excel 2007 the first true rule was the only one applied.
        self.out.push(CondFormat { ranges, rule, priority, stop_if_true: true });
        self.ids.push(key);
        Ok(true)
    }

    /// CFEx: what Excel 2007 and later add to a rule (order, exact colours). `Ok(false)` for a
    /// rule of a newer kind.
    pub fn more(&mut self, c: &mut Cursor<'_, '_>, look: &Look, num_fmt: impl Fn(u16) -> NumFmt) -> Result<bool, IoError> {
        c.skip(FRT_HEADER)?;
        if c.u32()? != 0 {
            return Ok(false);
        }
        let key = (c.u16()?, c.u16()?);
        c.skip(2)?;
        let priority = u32::from(c.u16()?);
        let flags = c.u8()?;
        let has_dxf = c.u8()? != 0;
        let Some(cf) = self.ids.iter().position(|k| *k == key).and_then(|i| self.out.get_mut(i)) else { return Ok(true) };
        cf.priority = priority;
        cf.stop_if_true = flags & 0x02 != 0;
        if !has_dxf {
            return Ok(true);
        }
        let len = c.u32()? as usize;
        let raw = c.take(len.min(c.remaining()))?;
        let parts = [raw.as_slice()];
        let mut d = Cursor::new(&parts);
        let mut style = look.dxf(&mut d, num_fmt)?;
        if d.remaining() > 8 {
            d.skip(6)?;
            for e in ext_props(&mut d)? {
                match e.kind {
                    4 | 5 if matches!(style.fill.pattern, PatternType::Solid | PatternType::None) => style.fill = Fill::solid(e.color),
                    13 => style.font.color = e.color,
                    _ => apply_exts(&mut style, &[e]),
                }
            }
        }
        if let CfRule::CellIs { style: s, .. } | CfRule::Expression { style: s, .. } = &mut cf.rule {
            *s = Arc::new(style);
        }
        Ok(true)
    }

    pub fn finish(mut self) -> Vec<CondFormat> {
        self.out.sort_by_key(|c| c.priority);
        self.out
    }
}
