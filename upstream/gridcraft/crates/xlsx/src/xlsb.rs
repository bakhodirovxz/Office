//! XLSB import, implemented from Microsoft's public MS-XLSB specification:
//! <https://learn.microsoft.com/en-us/openspecs/office_file_formats/ms-xlsb/acc8aa92-1f02-4167-99f5-84f9f676b95a>.
//!
//! An `.xlsb` package is an `.xlsx` package whose workbook, sheet, style, string, comment and table
//! parts are binary records. They are checked here, rewritten in memory as the XML the `.xlsx`
//! reader takes, and read by it, together with the parts that are XML in both (drawings, charts,
//! theme). Macros and features without a counterpart are not imported.

mod look;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;

use gridcraft_core::{CellError, CellRef, MAX_COLS, MAX_ROWS, RangeRef};
use gridcraft_model::{Sheet, Workbook};
use quick_xml::NsReader;
use quick_xml::XmlVersion;
use quick_xml::events::Event;
use quick_xml::name::ResolveResult;

use crate::package::{Package, Rel, normalize, resolve, split_dir};
use crate::passthrough::rels_part_name;
use crate::xls::formula::{Links, Mode, SupBook, Xti, decode};
use crate::xml::{encode_xstring, esc, esc_attr, num, t_el};
use crate::{IoError, ReadReport};

const MAIN: &str = "application/vnd.ms-excel.main";
const BINARY_MAIN: &str = "application/vnd.ms-excel.sheet.binary.macroEnabled.main";
const WORKSHEET: &str = "application/vnd.ms-excel.worksheet";
const STRINGS: &str = "application/vnd.ms-excel.sharedStrings";
const CT_NS: &[u8] = b"http://schemas.openxmlformats.org/package/2006/content-types";
const REL_NS: &[u8] = b"http://schemas.openxmlformats.org/package/2006/relationships";
const REL_TYPE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
const STRICT_REL_TYPE: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships/";
const MS_REL_TYPE: &str = "http://schemas.microsoft.com/office/2006/relationships/";
const MAX_META: u64 = 1024 * 1024;
const MAX_TEXT: usize = 64 * 1024 * 1024;
const MAX_FORMULAS: usize = 512 * 1024 * 1024;
const MAX_CELLS: usize = 1_000_000;
const MAX_STRINGS: usize = 1_000_000;
const MAX_SHEETS: usize = 1024;
const MAX_RECORDS: usize = 5_000_000;

fn invalid(msg: impl Into<String>) -> IoError {
    IoError::Format(format!("XLSB: {}", msg.into()))
}

#[derive(Default)]
struct Budget {
    cells: usize,
    text: usize,
    formulas: usize,
}
impl Budget {
    fn text(&mut self, len: usize) -> Result<(), IoError> {
        self.text = self.text.saturating_add(len);
        if self.text > MAX_TEXT {
            return Err(IoError::TooLarge("XLSB decoded text exceeds 64 MiB".into()));
        }
        Ok(())
    }
    /// Formula text can be far longer than its tokens (names, table columns).
    fn formula(&mut self, len: usize) -> Result<(), IoError> {
        self.formulas = self.formulas.saturating_add(len);
        if self.formulas > MAX_FORMULAS {
            return Err(IoError::TooLarge("XLSB decoded formulas exceed 512 MiB".into()));
        }
        Ok(())
    }
    fn cell(&mut self) -> Result<(), IoError> {
        self.cells += 1;
        if self.cells > MAX_CELLS {
            return Err(IoError::TooLarge("XLSB exceeds 1 million imported cells".into()));
        }
        Ok(())
    }
}

const LOST_CELLS: &str = "Some XLSB formulas could not be read";

/// Reads an `.xlsb` package. What could not be imported is in the report.
pub fn read_xlsb(bytes: &[u8]) -> Result<(Workbook, ReadReport), IoError> {
    let mut package = Package::open(bytes)?;
    let types = content_types(&mut package)?;
    let roots = relationships(&mut package, "")?;
    let roots: Vec<_> = roots.iter().filter(|r| r.kind == "officeDocument").collect();
    if roots.len() != 1 {
        return Err(invalid("expected one workbook relationship"));
    }
    let root = roots.first().ok_or_else(|| invalid("missing workbook relationship"))?;
    if root.external {
        return Err(invalid("external workbook relationship"));
    }
    check_type(&types, &root.target, MAIN)?;
    let mut report = ReadReport::default();
    report.warn("Opened from an XLSB workbook: save it as a new .xlsx file, XLSB saving is not supported.");
    let records = required(&mut package, &root.target)?;
    // Only the revision identity sits in the workbook's extension blocks.
    let mut book = workbook(&records, &mut ReadReport::default())?;
    let rels = relationships(&mut package, &root.target)?;
    let mut budget = Budget::default();
    let sst_rels: Vec<_> = rels.iter().filter(|r| r.kind == "sharedStrings").collect();
    if sst_rels.len() > 1 {
        return Err(invalid("multiple shared-string relationships"));
    }
    let mut strings = 0;
    if let Some(rel) = sst_rels.first() {
        if rel.external {
            return Err(invalid("external shared-string relationship"));
        }
        check_type(&types, &rel.target, STRINGS)?;
        let (count, xml) = shared_strings(&required(&mut package, &rel.target)?, &mut budget, &mut report)?;
        strings = count;
        package.replace(&rel.target, xml.into_bytes());
    }
    // The worksheets, by their place in the workbook's list; names refer to sheets by that place.
    let mut names = Workbook::new();
    names.sheets.clear();
    let mut parts: Vec<Option<(String, Vec<Rel>)>> = vec![];
    for info in &book.sheets {
        let Some(id) = &info.rel else {
            if info.state != "veryHidden" {
                return Err(invalid("worksheet relationship is null"));
            }
            report.warn("XLSB module sheets were skipped.");
            parts.push(None);
            continue;
        };
        let rel = rels.iter().find(|r| r.id == *id).ok_or_else(|| invalid("worksheet relationship is missing"))?;
        if rel.external {
            return Err(invalid("external sheet relationship"));
        }
        if rel.kind != "worksheet" {
            if !matches!(rel.kind.as_str(), "chartsheet" | "dialogsheet" | "xlMacrosheet" | "xlIntlMacrosheet") {
                return Err(invalid("unknown sheet relationship type"));
            }
            report.warn("XLSB non-worksheet sheets were skipped.");
            parts.push(None);
            continue;
        }
        check_type(&types, &rel.target, WORKSHEET)?;
        names.check_sheet_name(&info.name, None).map_err(invalid)?;
        names.sheets.push(Arc::new(Sheet::new(&info.name)));
        let sheet_rels = if package.has(&rels_part_name(&rel.target)) { relationships(&mut package, &rel.target)? } else { vec![] };
        parts.push(Some((rel.target.clone(), sheet_rels)));
    }
    if names.sheets.is_empty() {
        return Err(invalid("no supported worksheets"));
    }
    // Tables come first: formulas on any sheet can refer to them.
    let mut tables = vec![];
    for rel in parts.iter().flatten().flat_map(|(_, rels)| rels).filter(|r| r.kind == "table" && !r.external) {
        match look::table(&required(&mut package, &rel.target)?, &mut report) {
            Ok(t) => {
                book.links.tables.insert(t.id, (t.name.clone(), t.columns.iter().map(|c| c.name.clone()).collect()));
                tables.push((rel.target.clone(), t));
            }
            Err(_) => report.warn("Some XLSB tables could not be read and became plain cells."),
        }
    }
    book.links.skipped = book.names.iter().map(|n| !n.stub && name_formula(n, &book.links).is_none()).collect();
    for (target, t) in &tables {
        package.replace(target, t.xml(&book.links).into_bytes());
    }
    for rel in rels.iter().filter(|r| !r.external) {
        match rel.kind.as_str() {
            "styles" => {
                let xml = look::styles(&required(&mut package, &rel.target)?, &mut report)?;
                package.replace(&rel.target, xml.into_bytes());
            }
            "vbaProject" => report.warn("The workbook's macros were not imported."),
            "externalLink" => report.warn("Links to other workbooks were not imported; cells using them keep their saved results."),
            "pivotCacheDefinition" => report.warn("PivotTables were imported as plain cells."),
            _ => {}
        }
    }
    for (target, sheet_rels) in parts.iter().flatten() {
        let bytes = required(&mut package, target)?;
        let xml = worksheet(&bytes, strings, &book.links, &mut budget, &mut report)?;
        package.replace(target, xml.into_bytes());
        for rel in sheet_rels.iter().filter(|r| r.kind == "comments" && !r.external) {
            let xml = look::comments(&required(&mut package, &rel.target)?, &mut budget, &mut report)?;
            package.replace(&rel.target, xml.into_bytes());
        }
        package.replace(&rels_part_name(target), rels_xml(sheet_rels, SHEET_RELS).into_bytes());
    }
    let xml = book.xml(&parts, &mut report);
    package.replace(&root.target, xml.into_bytes());
    package.replace(&rels_part_name(&root.target), rels_xml(&rels, BOOK_RELS).into_bytes());
    let (wb, read) = crate::read::read_xlsx(package)?;
    for w in read.warnings {
        report.warn(w);
    }
    report.calculated = read.calculated;
    Ok((wb, report))
}

/// The relationships whose parts are rewritten here or are XML in both formats.
const BOOK_RELS: &[&str] = &["worksheet", "sharedStrings", "styles", "theme", "person"];
const SHEET_RELS: &[&str] = &["drawing", "vmlDrawing", "hyperlink", "comments", "threadedComment", "image", "table"];

fn rels_xml(rels: &[Rel], kinds: &[&str]) -> String {
    let mut s = String::from("<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">");
    for r in rels.iter().filter(|r| kinds.contains(&r.kind.as_str())) {
        // Targets are already resolved: an internal one is written from the package root.
        let (root, mode) = if r.external { ("", " TargetMode=\"External\"") } else { ("/", "") };
        let _ = write!(s, "<Relationship Id=\"{}\" Type=\"{REL_TYPE}{}\" Target=\"{root}{}\"{mode}/>", esc_attr(&r.id), r.kind, esc_attr(&r.target));
    }
    s.push_str("</Relationships>");
    s
}

/// The text of a parsed formula, or why it has none.
fn formula_text(rgce: &[u8], rgcb: &[u8], base: CellRef, mode: Mode, links: &Links) -> Result<String, &'static str> {
    decode(rgce, rgcb, base, mode, links).map(|e| gridcraft_formula::print(&e)).map_err(|e| e.0)
}

fn name_formula(n: &Name<'_>, links: &Links) -> Option<String> {
    formula_text(n.formula.0, n.formula.1, CellRef::new(0, 0), Mode::Name, links).ok()
}

pub(crate) fn is_xlsb(bytes: &[u8]) -> bool {
    let inspect = || -> Result<bool, IoError> {
        let mut package = Package::open(bytes)?;
        let types = content_types(&mut package)?;
        let roots = relationships(&mut package, "")?;
        let mut books = roots.iter().filter(|r| r.kind == "officeDocument");
        let Some(root) = books.next() else { return Ok(false) };
        Ok(books.next().is_none() && !root.external && check_type(&types, &root.target, MAIN).is_ok())
    };
    inspect().unwrap_or(false)
}

fn required(package: &mut Package<'_>, path: &str) -> Result<Vec<u8>, IoError> {
    package.read(path)?.ok_or_else(|| invalid(format!("missing part {path}")))
}

struct Entry {
    name: String,
    attrs: Vec<(String, String)>,
}
impl Entry {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

/// The two package metadata parts are flat, namespace-qualified XML documents. Keep only
/// direct child entries, and reject truncated XML instead of guessing a partial relationship.
fn metadata(bytes: &[u8], ns: &[u8], root_name: &[u8]) -> Result<Vec<Entry>, IoError> {
    let mut reader = NsReader::from_reader(bytes);
    let mut depth = 0usize;
    let mut seen = false;
    let mut entries = vec![];
    loop {
        let event = reader.read_event().map_err(|e| IoError::Xml(e.to_string()))?;
        match &event {
            Event::Start(e) | Event::Empty(e) => {
                let (namespace, local) = reader.resolver_mut().resolve_element(e.name());
                let valid_ns = matches!(namespace, ResolveResult::Bound(n) if n.as_ref() == ns);
                if depth == 0 {
                    if seen || !valid_ns || local.as_ref() != root_name {
                        return Err(invalid("invalid package metadata root"));
                    }
                    seen = true;
                } else if depth == 1 && valid_ns {
                    let mut attrs = vec![];
                    for a in e.attributes() {
                        let a = a.map_err(|e| IoError::Xml(e.to_string()))?;
                        if !a.key.as_ref().contains(&b':') {
                            attrs.push((
                                String::from_utf8_lossy(a.key.as_ref()).into_owned(),
                                a.normalized_value(XmlVersion::Explicit1_0).map_err(|e| IoError::Xml(e.to_string()))?.into_owned(),
                            ));
                        }
                    }
                    entries.push(Entry { name: String::from_utf8_lossy(local.as_ref()).into_owned(), attrs });
                }
                if matches!(event, Event::Start(_)) {
                    depth += 1;
                    if depth > crate::xml::MAX_DEPTH {
                        return Err(invalid("package metadata is nested too deeply"));
                    }
                }
            }
            Event::End(_) => depth = depth.checked_sub(1).ok_or_else(|| invalid("unexpected metadata end"))?,
            Event::Text(t) if depth == 0 && !t.xml_content(XmlVersion::Explicit1_0).map_err(|e| IoError::Xml(e.to_string()))?.trim().is_empty() => {
                return Err(invalid("text outside package metadata"));
            }
            Event::DocType(_) => return Err(invalid("DOCTYPE in package metadata is unsupported")),
            Event::Eof => break,
            _ => {}
        }
    }
    if !seen || depth != 0 {
        return Err(invalid("incomplete package metadata"));
    }
    Ok(entries)
}

fn content_types(package: &mut Package<'_>) -> Result<Vec<Entry>, IoError> {
    let data = package.read_limited("[Content_Types].xml", MAX_META)?.ok_or_else(|| invalid("missing content types"))?;
    metadata(&data, CT_NS, b"Types")
}

fn check_type(types: &[Entry], path: &str, expected: &str) -> Result<(), IoError> {
    let found = types.iter().find(|e| e.name == "Override" && e.attr("PartName").is_some_and(|p| normalize(p) == normalize(path))).or_else(|| {
        types.iter().find(|e| {
            e.name == "Default" && e.attr("Extension").is_some_and(|ext| path.rsplit('.').next().is_some_and(|p| p.eq_ignore_ascii_case(ext)))
        })
    });
    let actual = found.and_then(|e| e.attr("ContentType"));
    if actual != Some(expected) && !(expected == MAIN && actual == Some(BINARY_MAIN)) {
        return Err(invalid(format!("wrong or missing content type for {path}")));
    }
    Ok(())
}

fn relationships(package: &mut Package<'_>, path: &str) -> Result<Vec<Rel>, IoError> {
    let (dir, _) = split_dir(path);
    let data = package.read_limited(&rels_part_name(path), MAX_META)?.ok_or_else(|| invalid(format!("missing relationships for {path}")))?;
    let mut out: Vec<Rel> = vec![];
    for e in metadata(&data, REL_NS, b"Relationships")? {
        if e.name != "Relationship" {
            continue;
        }
        let id = e.attr("Id").filter(|s| !s.is_empty()).ok_or_else(|| invalid("relationship has no ID"))?;
        if out.iter().any(|r| r.id == id) {
            return Err(invalid("duplicate relationship ID"));
        }
        let ty = e.attr("Type").ok_or_else(|| invalid("relationship has no type"))?;
        let kind = ty
            .strip_prefix(REL_TYPE)
            .or_else(|| ty.strip_prefix(STRICT_REL_TYPE))
            .or_else(|| ty.strip_prefix(MS_REL_TYPE))
            .map(str::to_owned)
            .unwrap_or_else(|| format!("unsupported:{ty}"));
        let target = e.attr("Target").ok_or_else(|| invalid("relationship has no target"))?;
        let external = e.attr("TargetMode") == Some("External");
        out.push(Rel { id: id.into(), kind, target: if external { target.into() } else { resolve(dir, target) }, external });
    }
    Ok(out)
}

struct Bytes<'a> {
    rest: &'a [u8],
}
impl<'a> Bytes<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { rest: bytes }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], IoError> {
        let out = self.rest.get(..n).ok_or_else(|| invalid("truncated record or string"))?;
        self.rest = self.rest.get(n..).ok_or_else(|| invalid("truncated record"))?;
        Ok(out)
    }
    fn u8(&mut self) -> Result<u8, IoError> {
        self.take(1)?.first().copied().ok_or_else(|| invalid("truncated byte"))
    }
    fn u16(&mut self) -> Result<u16, IoError> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().map_err(|_| invalid("truncated u16"))?))
    }
    fn u32(&mut self) -> Result<u32, IoError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().map_err(|_| invalid("truncated u32"))?))
    }
    fn f64(&mut self) -> Result<f64, IoError> {
        let n = f64::from_le_bytes(self.take(8)?.try_into().map_err(|_| invalid("truncated number"))?);
        if !n.is_finite() {
            return Err(invalid("nonfinite numeric value"));
        }
        Ok(n)
    }
    fn string(&mut self, max: u32, nullable: bool) -> Result<Option<String>, IoError> {
        let count = self.u32()?;
        if nullable && count == u32::MAX {
            return Ok(None);
        }
        if count > max {
            return Err(IoError::TooLarge("XLSB string length exceeds its limit".into()));
        }
        let size = (count as usize).checked_mul(2).ok_or_else(|| invalid("string length overflow"))?;
        let bytes = self.take(size)?;
        let mut text = String::new();
        for ch in char::decode_utf16(bytes.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes)) {
            text.push(ch.map_err(|_| invalid("invalid UTF-16 string"))?);
        }
        Ok(Some(text))
    }
    fn text(&mut self, max: u32) -> Result<String, IoError> {
        self.string(max, false)?.ok_or_else(|| invalid("null string"))
    }
    /// A parsed formula: its tokens and the extra data that follows them.
    fn formula(&mut self) -> Result<(&'a [u8], &'a [u8]), IoError> {
        let n = self.u32()?;
        let rgce = self.take(n as usize)?;
        let n = self.u32()?;
        Ok((rgce, self.take(n as usize)?))
    }
    /// A range, first and last row before first and last column.
    fn range(&mut self) -> Result<RangeRef, IoError> {
        let (r0, r1, c0, c1) = (self.u32()?, self.u32()?, self.u32()?, self.u32()?);
        if r0 > r1 || c0 > c1 || r1 >= MAX_ROWS || c1 >= MAX_COLS {
            return Err(invalid("range outside the grid"));
        }
        Ok(RangeRef::new(CellRef::new(r0, c0), CellRef::new(r1, c1)))
    }
    fn finish(self) -> Result<(), IoError> {
        if !self.rest.is_empty() {
            return Err(invalid("unexpected bytes after record payload"));
        }
        Ok(())
    }
}

struct Records<'a> {
    bytes: Bytes<'a>,
    count: usize,
    blocks: Vec<u16>,
}
impl<'a> Records<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes: Bytes::new(bytes), count: 0, blocks: vec![] }
    }
    fn next(&mut self, report: &mut ReadReport) -> Result<Option<(u16, &'a [u8])>, IoError> {
        while !self.bytes.rest.is_empty() {
            self.count += 1;
            if self.count > MAX_RECORDS {
                return Err(IoError::TooLarge("XLSB part contains too many records".into()));
            }
            let first = self.bytes.u8()?;
            let id = if first & 0x80 == 0 {
                first as u16
            } else {
                let id = u16::from(first & 0x7f) | (u16::from(self.bytes.u8()? & 0x7f) << 7);
                if id < 128 {
                    return Err(invalid("invalid two-byte record type"));
                }
                id
            };
            let mut size = 0usize;
            for shift in [0, 7, 14, 21] {
                let b = self.bytes.u8()?;
                size |= usize::from(b & 0x7f) << shift;
                // The high bit of the fourth length byte is ignored by MS-XLSB.
                if b & 0x80 == 0 || shift == 21 {
                    break;
                }
            }
            let payload = self.bytes.take(size)?;
            match id {
                35 | 37 => {
                    let mut b = Bytes::new(payload);
                    if id == 35 {
                        b.take(4)?;
                    } else {
                        let count = b.u16()?;
                        if count == 0 {
                            return Err(invalid("empty alternate-content version list"));
                        }
                        b.take(usize::from(count) * 4)?;
                    }
                    b.finish()?;
                    if self.blocks.len() >= 64 {
                        return Err(invalid("extension blocks nested too deeply"));
                    }
                    self.blocks.push(id + 1);
                    // Alternate content only repeats or numbers what the other records say.
                    if id == 35 {
                        report.warn("Some features newer than Excel 2007 are in XLSB extension blocks; the blocks were skipped.");
                    }
                }
                36 | 38 => {
                    if self.blocks.pop() != Some(id) || !payload.is_empty() {
                        return Err(invalid("mismatched extension block end"));
                    }
                }
                _ if !self.blocks.is_empty() => {}
                _ => return Ok(Some((id, payload))),
            }
        }
        if !self.blocks.is_empty() {
            return Err(invalid("unterminated extension block"));
        }
        Ok(None)
    }
    fn first(&mut self, id: u16, report: &mut ReadReport) -> Result<(), IoError> {
        if self.next(report)? != Some((id, &[])) {
            return Err(invalid("missing part begin record"));
        }
        Ok(())
    }
    fn end(&mut self, payload: &[u8], report: &mut ReadReport) -> Result<(), IoError> {
        if !payload.is_empty() || self.next(report)?.is_some() {
            return Err(invalid("records after part end"));
        }
        Ok(())
    }
}

struct SheetInfo {
    name: String,
    rel: Option<String>,
    state: &'static str,
}

struct Name<'a> {
    name: String,
    /// The sheet it belongs to, by place in the workbook's list; `None` for the whole workbook.
    scope: Option<u32>,
    hidden: bool,
    /// A stand-in for a newer function (`_xlfn.IFS`) or a macro, or empty: formulas only call it.
    stub: bool,
    formula: (&'a [u8], &'a [u8]),
}

#[derive(Default)]
struct Book<'a> {
    sheets: Vec<SheetInfo>,
    names: Vec<Name<'a>>,
    links: Links,
    active: u32,
    /// Elements written before and after the sheet list.
    head: String,
    tail: String,
}

impl Book<'_> {
    fn xml(&self, parts: &[Option<(String, Vec<Rel>)>], report: &mut ReadReport) -> String {
        // Skipped sheets leave the list, so places in it move.
        let place = |i: u32| {
            let i = i as usize;
            parts.get(i).filter(|p| p.is_some()).map(|_| parts.iter().take(i).flatten().count())
        };
        let shown = |i: usize| self.sheets.get(i).is_some_and(|s| s.state == "visible");
        let active = Some(self.active).filter(|&i| shown(i as usize)).and_then(place);
        let active = active.or_else(|| (0..parts.len()).filter(|&i| shown(i)).find_map(|i| place(i as u32))).unwrap_or(0);
        let mut s = format!("<workbook>{}<bookViews><workbookView activeTab=\"{active}\"/></bookViews><sheets>", self.head);
        for (info, _) in self.sheets.iter().zip(parts).filter(|(_, p)| p.is_some()) {
            let _ = write!(
                s,
                "<sheet name=\"{}\" state=\"{}\" id=\"{}\"/>",
                esc_attr(&info.name),
                info.state,
                esc_attr(info.rel.as_deref().unwrap_or(""))
            );
        }
        s.push_str("</sheets><definedNames>");
        for n in self.names.iter().filter(|n| !n.stub) {
            let scope = match n.scope.map(place) {
                Some(None) => continue,
                Some(Some(i)) => format!(" localSheetId=\"{i}\""),
                None => String::new(),
            };
            let Some(f) = name_formula(n, &self.links) else {
                report.warn("Some XLSB defined names use features with no counterpart and were skipped.");
                continue;
            };
            let _ = write!(s, "<definedName name=\"{}\"{scope} hidden=\"{}\">{}</definedName>", esc_attr(&n.name), u8::from(n.hidden), esc(&f));
        }
        let _ = write!(s, "</definedNames>{}</workbook>", self.tail);
        s
    }
}

fn workbook<'a>(bytes: &'a [u8], report: &mut ReadReport) -> Result<Book<'a>, IoError> {
    let mut records = Records::new(bytes);
    records.first(131, report)?;
    let mut book = Book::default();
    book.links.wide = true;
    let mut bundle = false;
    let mut bundle_seen = false;
    while let Some((id, payload)) = records.next(report)? {
        let mut b = Bytes::new(payload);
        match id {
            132 => {
                if bundle || !bundle_seen {
                    return Err(invalid("incomplete worksheet list"));
                }
                records.end(payload, report)?;
                book.links.sheets = book.sheets.iter().map(|s| s.name.clone()).collect();
                book.links.names = book.names.iter().map(|n| n.name.clone()).collect();
                // A name reached through a sheet link is one of this workbook's own.
                for b in book.links.books.iter_mut().filter(|b| b.internal) {
                    b.names = book.links.names.clone();
                }
                return Ok(book);
            }
            143 => {
                if bundle_seen {
                    return Err(invalid("duplicate worksheet list"));
                }
                bundle_seen = true;
                bundle = true;
                b.finish()?;
            }
            144 => {
                if !bundle {
                    return Err(invalid("unexpected worksheet list end"));
                }
                bundle = false;
                b.finish()?;
            }
            153 => {
                let date1904 = b.u32()? & 1;
                b.u32()?;
                b.text(31)?;
                b.finish()?;
                let _ = write!(book.head, "<workbookPr date1904=\"{date1904}\"/>");
            }
            156 => {
                if !bundle {
                    return Err(invalid("worksheet outside the worksheet list"));
                }
                if book.sheets.len() >= MAX_SHEETS {
                    return Err(IoError::TooLarge("XLSB exceeds 1024 sheets".into()));
                }
                let state = match b.u32()? {
                    0 => "visible",
                    1 => "hidden",
                    2 => "veryHidden",
                    _ => return Err(invalid("invalid sheet visibility")),
                };
                let sheet_id = b.u32()?;
                if !(1..=65535).contains(&sheet_id) {
                    return Err(invalid("invalid worksheet ID"));
                }
                let rel = b.string(255, true)?;
                let name = b.text(31)?;
                b.finish()?;
                book.sheets.push(SheetInfo { name, rel, state });
            }
            // The window: its position and size, then the first and the active sheet.
            158 => {
                b.take(24)?;
                book.active = b.u32()?;
            }
            // Supporting links: this workbook or sheet, add-in functions, other workbooks.
            357 | 358 => book.links.books.push(SupBook { internal: true, ..SupBook::default() }),
            355 | 667 => book.links.books.push(SupBook { addin: id == 667, ..SupBook::default() }),
            362 => {
                for _ in 0..b.u32()?.min(65_536) {
                    book.links.xti.push(Xti { book: b.u32()?, first: b.u32()? as i32, last: b.u32()? as i32 });
                }
            }
            39 => {
                if book.names.len() >= 65_536 {
                    return Err(IoError::TooLarge("XLSB exceeds 65536 defined names".into()));
                }
                let flags = b.u32()?;
                b.u8()?;
                let scope = Some(b.u32()?).filter(|&i| i != u32::MAX);
                let mut name = b.text(255)?;
                if flags & 0x20 != 0 {
                    name.insert_str(0, "_xlnm.");
                }
                let formula = b.formula()?;
                book.names.push(Name { name, scope, hidden: flags & 1 != 0, stub: flags & 8 != 0 || formula.0.is_empty(), formula });
            }
            157 => {
                b.u32()?;
                let mode = match b.u32()? {
                    0 => "manual",
                    2 => "autoNoTable",
                    _ => "auto",
                };
                let (count, delta) = (b.u32()?, b.f64()?);
                b.u32()?;
                let flags = b.u16()?;
                let _ = write!(
                    book.tail,
                    "<calcPr calcMode=\"{mode}\" iterateCount=\"{count}\" iterateDelta=\"{}\" fullCalcOnLoad=\"{}\" iterate=\"{}\" fullPrecision=\"{}\"/>",
                    num(delta),
                    flags & 1,
                    flags >> 2 & 1,
                    flags >> 3 & 1
                );
            }
            // Workbook protection, with an iterated or a legacy password hash.
            677 => {
                let spin = b.u32()?;
                b.u32()?;
                let structure = b.u16()? & 1;
                let _ = write!(book.head, "<workbookProtection lockStructure=\"{structure}\"{}/>", look::password(&mut b, spin, "workbook")?);
            }
            534 if !book.head.contains("<workbookProtection") => {
                let hash = b.u16()?;
                b.u16()?;
                let structure = b.u16()? & 1;
                let _ = write!(book.head, "<workbookProtection lockStructure=\"{structure}\"{}/>", look::legacy_password(hash, "workbookPassword"));
            }
            _ => {}
        }
    }
    Err(invalid("missing workbook end record"))
}

fn rich_string(b: &mut Bytes<'_>) -> Result<String, IoError> {
    let flags = b.u8()?;
    let text = b.text(32767)?;
    if flags & 1 != 0 {
        let count = b.u32()?;
        if count > 32767 {
            return Err(invalid("too many rich-text runs"));
        }
        b.take(count as usize * 4)?;
    }
    if flags & 2 != 0 {
        b.text(32767)?;
        let count = b.u32()?;
        if count > 32767 {
            return Err(invalid("too many phonetic runs"));
        }
        // [MS-XLSB] 2.5.103 PhRun: ichFirst, ichMom, cchMom, ifnt (u16 each)
        // then phType/alcH/unused1 (16 bits) = 10 bytes. A RichStr is always
        // the last field of its record (BrtSSTItem, BrtCellRichSt) and
        // phonetic data is not imported, so tolerate writers that pad runs:
        // require the documented size, then drop whatever follows.
        b.take(count as usize * 10)?;
        b.rest = &[];
    }
    Ok(text)
}

/// The number of shared strings and their `.xlsx` part.
fn shared_strings(bytes: &[u8], budget: &mut Budget, report: &mut ReadReport) -> Result<(usize, String), IoError> {
    let mut records = Records::new(bytes);
    let Some((159, payload)) = records.next(report)? else {
        return Err(invalid("missing shared-string begin record"));
    };
    let mut header = Bytes::new(payload);
    let total = header.u32()?;
    let unique = header.u32()?;
    header.finish()?;
    if unique > total || unique as usize > MAX_STRINGS {
        return Err(IoError::TooLarge("invalid or oversized shared-string count".into()));
    }
    let mut count = 0;
    let mut xml = String::from("<sst>");
    while let Some((id, payload)) = records.next(report)? {
        match id {
            160 => {
                records.end(payload, report)?;
                if count != unique as usize {
                    return Err(invalid("shared-string count does not match records"));
                }
                xml.push_str("</sst>");
                return Ok((count, xml));
            }
            19 => {
                if count >= unique as usize {
                    return Err(invalid("too many shared-string items"));
                }
                let mut b = Bytes::new(payload);
                let text = rich_string(&mut b)?;
                b.finish()?;
                budget.text(text.len())?;
                let _ = write!(xml, "<si>{}</si>", t_el(&text));
                count += 1;
            }
            _ => return Err(invalid("unexpected shared-string record")),
        }
    }
    Err(invalid("missing shared-string end record"))
}

fn error(code: u8) -> Result<CellError, IoError> {
    Ok(match code {
        0x00 => CellError::Null,
        0x07 => CellError::Div0,
        0x0f => CellError::Value,
        0x17 => CellError::Ref,
        0x1d => CellError::Name,
        0x24 => CellError::Num,
        0x2a => CellError::NA,
        0x2b => CellError::GettingData,
        _ => return Err(invalid("unknown cell error code")),
    })
}
fn boolean(b: &mut Bytes<'_>) -> Result<bool, IoError> {
    match b.u8()? {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(invalid("invalid boolean value")),
    }
}
/// A cell's `t` attribute and value text.
fn value(id: u16, b: &mut Bytes<'_>, strings: usize, budget: &mut Budget) -> Result<(&'static str, String), IoError> {
    Ok(match id {
        1 => ("", String::new()),
        2 => {
            let rk = b.u32()?;
            let n = if rk & 2 != 0 { ((rk as i32) >> 2) as f64 } else { f64::from_bits(u64::from(rk & !3) << 32) };
            let n = if rk & 1 != 0 { n / 100.0 } else { n };
            if !n.is_finite() {
                return Err(invalid("nonfinite RK number"));
            }
            ("n", num(n))
        }
        3 | 11 => ("e", error(b.u8()?)?.as_str().to_string()),
        4 | 10 => ("b", u8::from(boolean(b)?).to_string()),
        5 | 9 => ("n", num(b.f64()?)),
        6 | 8 | 62 => {
            let s = if id == 62 { rich_string(b)? } else { b.text(32767)? };
            budget.text(s.len())?;
            ("str", esc(&encode_xstring(&s)))
        }
        7 => {
            let i = b.u32()?;
            if i as usize >= strings {
                return Err(invalid("shared-string index is out of bounds"));
            }
            ("s", i.to_string())
        }
        _ => return Err(invalid("unsupported cell record")),
    })
}

/// The formulas of a worksheet that several cells share, by the cell that carries them.
#[derive(Default)]
struct Shared {
    /// The number of a shared formula; `None` for an array formula or one that could not be read.
    groups: HashMap<(u32, u32), Option<usize>>,
    /// A cell waiting for the shared or array formula that follows it: where its `<f>` goes.
    pending: Option<(usize, CellRef)>,
    count: usize,
}

/// Where cells are written, with what their formulas need.
struct Cells<'a> {
    out: String,
    shared: Shared,
    links: &'a Links,
}

impl Cells<'_> {
    /// The `<f>` element of a cell, empty when its formula follows, belongs to another cell or
    /// could not be read.
    fn formula(&mut self, (rgce, rgcb): (&[u8], &[u8]), pos: CellRef, budget: &mut Budget, report: &mut ReadReport) -> Result<String, IoError> {
        if rgce.first() != Some(&0x01) {
            return Ok(match formula_text(rgce, rgcb, pos, Mode::Cell, self.links) {
                Ok(t) => {
                    budget.formula(t.len())?;
                    format!("<f>{}</f>", esc(&t))
                }
                Err(why) => {
                    report.warn(format!("{LOST_CELLS} ({why}); their saved results were kept as values."));
                    String::new()
                }
            });
        }
        // PtgExp: the cell that carries the formula.
        let key = (Bytes::new(rgce.get(1..).unwrap_or(&[])).u32()?, Bytes::new(rgcb).u32()?);
        if key == (pos.row, pos.col) {
            self.shared.pending = Some((self.out.len(), pos));
            return Ok(String::new());
        }
        Ok(match self.shared.groups.get(&key) {
            Some(Some(si)) => format!("<f t=\"shared\" si=\"{si}\"/>"),
            _ => String::new(),
        })
    }

    /// The shared (427) or array (426) formula of the cell before it.
    fn carried(&mut self, id: u16, b: &mut Bytes<'_>, report: &mut ReadReport) -> Result<(), IoError> {
        let Some((at, pos)) = self.shared.pending.take() else { return Ok(()) };
        let range = b.range()?;
        if id == 426 {
            b.u8()?;
        }
        let (rgce, rgcb) = b.formula()?;
        let mode = if id == 426 { Mode::Cell } else { Mode::Shared };
        let mut group = None;
        match formula_text(rgce, rgcb, pos, mode, self.links) {
            Ok(t) if id == 426 => self.out.insert_str(at, &format!("<f t=\"array\" ref=\"{}\">{}</f>", range.a1(), esc(&t))),
            Ok(t) => {
                group = Some(self.shared.count);
                self.out.insert_str(at, &format!("<f t=\"shared\" ref=\"{}\" si=\"{}\">{}</f>", range.a1(), self.shared.count, esc(&t)));
                self.shared.count += 1;
            }
            Err(why) => report.warn(format!("{LOST_CELLS} ({why}); their saved results were kept as values.")),
        }
        self.shared.groups.insert((pos.row, pos.col), group);
        Ok(())
    }
}

/// The `.xlsx` part of a worksheet.
fn worksheet(bytes: &[u8], strings: usize, links: &Links, budget: &mut Budget, report: &mut ReadReport) -> Result<String, IoError> {
    let mut records = Records::new(bytes);
    records.first(129, report)?;
    let mut cells = Cells { out: String::from("<sheetData>"), shared: Shared::default(), links };
    let mut look = look::SheetLook::new(links);
    let mut data = false;
    let mut data_seen = false;
    let mut row = None;
    let mut col = None;
    let mut merges = 0;
    // The next cell has cell metadata: its array formula spills.
    let mut dynamic = false;
    while let Some((id, payload)) = records.next(report)? {
        let mut b = Bytes::new(payload);
        match id {
            130 => {
                if data || !data_seen {
                    return Err(invalid("incomplete worksheet data"));
                }
                records.end(payload, report)?;
                if let Some(lost) = look.lost() {
                    report.warn(lost);
                }
                let tail = look.finish();
                return Ok(format!("<worksheet>{}{}</sheetData>{tail}</worksheet>", look.head, cells.out));
            }
            145 => {
                if data_seen {
                    return Err(invalid("duplicate worksheet data"));
                }
                data_seen = true;
                data = true;
                b.finish()?;
            }
            146 => {
                if !data {
                    return Err(invalid("unexpected worksheet data end"));
                }
                data = false;
                if row.is_some() {
                    cells.out.push_str("</row>");
                }
                b.finish()?;
            }
            0 => {
                if !data {
                    return Err(invalid("row outside worksheet data"));
                }
                let r = b.u32()?;
                if r >= MAX_ROWS || row.is_some_and(|previous| r <= previous) {
                    return Err(invalid("row is out of bounds or unordered"));
                }
                let (style, height) = (b.u32()?, b.u16()?);
                b.u8()?;
                let flags = b.u8()?;
                b.u8()?;
                let spans = b.u32()?;
                if spans > 16 {
                    return Err(invalid("too many row spans"));
                }
                b.take(spans as usize * 8)?;
                b.finish()?;
                if row.is_some() {
                    cells.out.push_str("</row>");
                }
                let _ = write!(cells.out, "<row r=\"{}\" outlineLevel=\"{}\"", r + 1, flags & 7);
                if height > 0 {
                    let _ = write!(cells.out, " ht=\"{}\"", num(f64::from(height) / 20.0));
                }
                for (bit, attr) in [(0x08, "collapsed"), (0x10, "hidden"), (0x20, "customHeight"), (0x40, "customFormat")] {
                    if flags & bit != 0 {
                        let _ = write!(cells.out, " {attr}=\"1\"");
                    }
                }
                let _ = write!(cells.out, " s=\"{}\">", style & 0xFF_FFFF);
                row = Some(r);
                col = None;
            }
            49 if data => dynamic = true,
            1..=11 | 62 => {
                if !data {
                    return Err(invalid("cell outside worksheet data"));
                }
                let r = row.ok_or_else(|| invalid("cell before row header"))?;
                let c = b.u32()?;
                if c >= MAX_COLS || col.is_some_and(|previous| c <= previous) {
                    return Err(invalid("column is out of bounds or unordered"));
                }
                // The high byte holds the phonetic flag.
                let style = b.u32()? & 0xFF_FFFF;
                let (kind, text) = value(id, &mut b, strings, budget)?;
                let pos = CellRef::new(r, c);
                if id != 1 {
                    budget.cell()?;
                }
                if id != 1 || style != 0 {
                    let _ = write!(cells.out, "<c r=\"{}\" s=\"{style}\"", pos.a1());
                    if !kind.is_empty() {
                        let _ = write!(cells.out, " t=\"{kind}\"");
                    }
                    if dynamic {
                        cells.out.push_str(" cm=\"1\"");
                    }
                    cells.out.push('>');
                    if (8..=11).contains(&id) {
                        b.u16()?;
                        let formula = b.formula()?;
                        if !(1..=16384).contains(&formula.0.len()) {
                            return Err(invalid("invalid formula token length"));
                        }
                        let f = cells.formula(formula, pos, budget, report)?;
                        cells.out.push_str(&f);
                    }
                    if id != 1 {
                        let _ = write!(cells.out, "<v>{text}</v>");
                    }
                    cells.out.push_str("</c>");
                }
                b.finish()?;
                dynamic = false;
                col = Some(c);
            }
            426 | 427 if data => cells.carried(id, &mut b, report)?,
            176 => {
                if data {
                    return Err(invalid("merge inside worksheet data"));
                }
                let Ok(range) = b.range() else {
                    report.warn("Invalid XLSB merged ranges were skipped.");
                    continue;
                };
                b.finish()?;
                if merges >= 100_000 {
                    return Err(IoError::TooLarge("XLSB exceeds 100000 merges".into()));
                }
                merges += 1;
                let _ = write!(look.tail, "<mergeCells><mergeCell ref=\"{}\"/></mergeCells>", range.a1());
            }
            _ => {
                if look.record(id, b).is_err() {
                    report.warn("Some XLSB sheet settings are damaged and were not read.");
                }
            }
        }
    }
    Err(invalid("missing worksheet end record"))
}
