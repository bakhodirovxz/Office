//! OpenDocument Spreadsheet import: values, formulas, cell and page styles, conditional formats and
//! names (`ods_look` reads what the styles and the formulas mean). All fixtures are authored in Rust.
//! Format reference: ODF 1.3, part 3, sections 6.1 and 9.1:
//! <https://docs.oasis-open.org/office/OpenDocument/v1.3/os/part3-schema/OpenDocument-v1.3-os-part3-schema.html>.

use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::sync::Arc;

use gridcraft_core::date::{days_in_month, serial_from_ymd};
use gridcraft_core::{CellRef, DateSystem, MAX_COLS, MAX_ROWS, RangeRef, Value};
use gridcraft_formula::adjust::shift_relative_wrapping;
use gridcraft_model::style::StyleTable;
use gridcraft_model::{
    Anchor, AnchorMode, AutoFilter, Cell, CondFormat, DefinedName, FormulaRuns, Image, LineInfo, NumFmt, Sheet, StyleId, Workbook,
};
use quick_xml::NsReader;
use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::ResolveResult;

use crate::ods_look::{Condition, Looks, address, formula, px};
use crate::package::{MAX_ENTRIES, Package};
use crate::xml::start_el;
use crate::{IoError, ReadReport};

const MIME: &[u8] = b"application/vnd.oasis.opendocument.spreadsheet";
const OFFICE: &[u8] = b"urn:oasis:names:tc:opendocument:xmlns:office:1.0";
const TABLE: &[u8] = b"urn:oasis:names:tc:opendocument:xmlns:table:1.0";
const TEXT: &[u8] = b"urn:oasis:names:tc:opendocument:xmlns:text:1.0";
const DRAW: &[u8] = b"urn:oasis:names:tc:opendocument:xmlns:drawing:1.0";
const CALC_EXT: &[u8] = b"urn:org:documentfoundation:names:experimental:calc:xmlns:calcext:1.0";
const MANIFEST: &[u8] = b"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0";
const MAX_CELLS: u64 = 1_000_000;
const MAX_MERGES: u64 = 100_000;
const MAX_CELL_TEXT: usize = 1024 * 1024;
const MAX_TEXT: u64 = 64 * 1024 * 1024;
const MAX_SHEETS: usize = 1024;
/// Charts and pictures read, and the bytes of the pictures.
const MAX_OBJECTS: usize = 4096;
const MAX_PICTURES: usize = 256 * 1024 * 1024;
/// Blank cells kept for their look alone.
const MAX_STYLED_BLANKS: u64 = 200_000;
/// A run of lines this long is the rest of the sheet: it says what a default line is.
const REST: u32 = 200;

/// Reads only the small, exact mimetype entry, including when the ZIP uses compression.
/// Looking at a filename or at arbitrary bytes inside the archive is not sufficient.
pub(crate) fn has_mimetype(bytes: &[u8]) -> bool {
    let Ok(mut zip) = zip::ZipArchive::new(Cursor::new(bytes)) else { return false };
    if zip.len() > MAX_ENTRIES {
        return false;
    }
    let Ok(mut file) = zip.by_name("mimetype") else { return false };
    if file.size() != MIME.len() as u64 {
        return false;
    }
    let mut value = Vec::new();
    (&mut file).take(MIME.len() as u64 + 1).read_to_end(&mut value).is_ok() && value == MIME
}

/// Imports ODS sheets: values, formulas, merges, styles, conditional formats, names and page setup.
/// A formula with no counterpart keeps its saved result as a constant. Always inspect the returned
/// warnings. Saving to ODS is not supported.
pub fn read_ods(bytes: &[u8]) -> Result<(Workbook, ReadReport), IoError> {
    let mut package = Package::open(bytes)?;
    if !has_mimetype(bytes) {
        return Err(IoError::Format("missing or invalid ODS mimetype".into()));
    }
    if let Some(manifest) = package.read("META-INF/manifest.xml")? {
        check_manifest(&manifest)?;
    }
    let content = package.read("content.xml")?.ok_or_else(|| IoError::Format("ODS content.xml is missing".into()))?;
    let mut looks = Looks::default();
    let mut lost = false;
    for part in [package.read("styles.xml")?.as_deref(), Some(content.as_slice())].into_iter().flatten() {
        lost |= looks.read(part).is_err();
    }
    let mut import = Import::new(looks);
    if lost {
        import.report.warn("Some ODS styles are damaged and were not read.");
    }
    import.parse(&content)?;
    if import.wb.sheets.is_empty() {
        return Err(IoError::Format("ODS contains no worksheets".into()));
    }
    objects(&mut package, &mut import)?;
    if let Some(settings) = package.read("settings.xml")? {
        view_settings(&settings, &mut import.wb);
    }
    Ok((import.wb, import.report))
}

/// Reads the charts and pictures the sheets show.
fn objects(package: &mut Package, import: &mut Import) -> Result<(), IoError> {
    let mut left = MAX_PICTURES;
    for f in std::mem::take(&mut import.frames) {
        let part = |href: &str| href.trim_start_matches("./").trim_end_matches('/').to_string();
        let chart = match &f.object {
            Some(object) => package.read(&format!("{}/content.xml", part(object)))?.and_then(|xml| crate::ods_chart::chart(&xml)),
            None => None,
        };
        // An object that is no chart may come with a picture of itself.
        let picture = match (&chart, &f.image) {
            (None, Some(image)) => package.read(&part(image))?,
            _ => None,
        };
        let mime = match picture.as_deref() {
            Some([0x89, b'P', b'N', b'G', ..]) => "image/png",
            Some([0xFF, 0xD8, 0xFF, ..]) => "image/jpeg",
            _ => "",
        };
        let id = import.wb.next_object_id();
        let Some(sheet) = import.wb.sheet_mut(f.sheet) else { continue };
        let (cell, dx, dy) = match f.cell {
            Some(cell) => (cell, f.x, f.y),
            None => {
                let cell = CellRef::new(sheet.row_at(f.y), sheet.col_at(f.x));
                (cell, f.x - sheet.col_left(cell.col), f.y - sheet.row_top(cell.row))
            }
        };
        let anchor = Anchor { cell, dx: dx as f32, dy: dy as f32, width: f.width as f32, height: f.height as f32, mode: f.mode };
        match (chart, picture) {
            (Some(chart), _) => sheet.charts.push(gridcraft_model::Chart { id, anchor, ..chart }),
            (None, Some(data)) if !mime.is_empty() && data.len() <= left => {
                left -= data.len();
                sheet.images.push(Image { id, anchor, data, mime: mime.into(), alt: f.name });
            }
            _ => import.report.warn("Some ODS charts, pictures or other objects are of a kind that is not imported."),
        }
    }
    Ok(())
}

/// The active sheet, zoom, gridlines and frozen panes from `settings.xml`.
fn view_settings(part: &[u8], wb: &mut Workbook) {
    use crate::xml::El;
    fn find<'a>(el: &'a El, name: &str) -> Option<&'a El> {
        el.children.iter().find_map(|c| if c.attr("name") == Some(name) { Some(c) } else { find(c, name) })
    }
    let Ok(root) = crate::xml::parse(part) else { return };
    let Some(views) = find(&root, "Views") else { return };
    if let Some(i) = find(views, "ActiveTable").and_then(|t| wb.sheets.iter().position(|s| s.name == t.text)) {
        wb.active_sheet = i;
    }
    for table in find(views, "Tables").into_iter().flat_map(|t| &t.children) {
        let Some(i) = wb.sheets.iter().position(|s| Some(s.name.as_str()) == table.attr("name")) else { continue };
        let Some(sheet) = wb.sheet_mut(i) else { continue };
        let number = |name: &str| find(table, name).and_then(|v| v.text.trim().parse::<u32>().ok());
        if let Some(zoom) = number("ZoomValue") {
            sheet.zoom = zoom.clamp(10, 400) as u16;
        }
        if let Some(grid) = find(table, "ShowGrid") {
            sheet.show_gridlines = grid.text.trim() == "true";
        }
        // Mode 2 is a frozen split, its position the first line below or right of it.
        let frozen = |axis: &str, max: u32| {
            number(&format!("{axis}SplitMode"))
                .filter(|m| *m == 2)
                .and_then(|_| number(&format!("{axis}SplitPosition")))
                .filter(|n| *n < max)
                .unwrap_or(0)
        };
        let (rows, cols) = (frozen("Vertical", MAX_ROWS), frozen("Horizontal", MAX_COLS));
        if rows > 0 || cols > 0 {
            sheet.freeze = Some((rows, cols));
        }
    }
}

fn is_ns(ns: ResolveResult<'_>, expected: &[u8]) -> bool {
    matches!(ns, ResolveResult::Bound(n) if n.as_ref() == expected)
}

fn attr(reader: &mut NsReader<&[u8]>, e: &BytesStart<'_>, ns: &[u8], name: &[u8]) -> Result<Option<String>, IoError> {
    let mut found = None;
    for a in e.attributes() {
        let a = a.map_err(|e| IoError::Xml(e.to_string()))?;
        let (resolved, local) = reader.resolver_mut().resolve_attribute(a.key);
        if is_ns(resolved, ns) && local.as_ref() == name {
            let value = a.normalized_value(XmlVersion::Explicit1_0).map_err(|e| IoError::Xml(e.to_string()))?;
            if value.len() > MAX_CELL_TEXT {
                return Err(IoError::TooLarge("ODS attribute exceeds 1 MiB".into()));
            }
            found = Some(value.into_owned());
        }
    }
    Ok(found)
}

fn positive(value: Option<String>, default: u32, limit: u32) -> Result<u32, IoError> {
    let n = match value {
        Some(s) => s.parse::<u32>().map_err(|_| IoError::Format("invalid ODS repeat or span count".into()))?,
        None => default,
    };
    if n == 0 || n > limit {
        return Err(IoError::TooLarge("ODS repeat or span exceeds worksheet bounds".into()));
    }
    Ok(n)
}

fn xml_error(e: impl std::fmt::Display) -> IoError {
    IoError::Xml(format!("ODS: {e}"))
}

fn check_manifest(bytes: &[u8]) -> Result<(), IoError> {
    let mut reader = NsReader::from_reader(bytes);
    let mut depth = 0usize;
    let mut root_seen = false;
    loop {
        let event = reader.read_event().map_err(xml_error)?;
        match &event {
            Event::Start(e) | Event::Empty(e) => {
                let (ns, name) = reader.resolver_mut().resolve_element(e.name());
                if is_ns(ns.clone(), MANIFEST) && name.as_ref() == b"encryption-data" {
                    return Err(IoError::Format("encrypted ODS files are not supported".into()));
                }
                if depth == 0 {
                    if root_seen || !is_ns(ns, MANIFEST) || name.as_ref() != b"manifest" {
                        return Err(xml_error("expected one manifest:manifest root"));
                    }
                    root_seen = true;
                }
                if matches!(event, Event::Start(_)) {
                    depth += 1;
                    if depth > crate::xml::MAX_DEPTH {
                        return Err(xml_error("manifest nested too deeply"));
                    }
                }
            }
            Event::End(_) => depth = depth.checked_sub(1).ok_or_else(|| xml_error("unexpected manifest closing element"))?,
            Event::DocType(_) => return Err(xml_error("DOCTYPE is not supported")),
            Event::Eof => break,
            _ => {}
        }
    }
    if !root_seen || depth != 0 {
        return Err(xml_error("incomplete manifest"));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tag {
    Document,
    Body,
    Spreadsheet,
    Table,
    Columns,
    HeaderColumns,
    Column,
    Rows,
    HeaderRows,
    RowGroup,
    NamedExpressions,
    NamedExpression,
    DatabaseRange,
    ConditionalFormat,
    Condition,
    Shapes,
    Frame,
    Object,
    Picture,
    Row,
    Cell,
    Covered,
    Paragraph,
    Inline,
    Space,
    Tab,
    Break,
    Other,
}

fn tag(reader: &mut NsReader<&[u8]>, e: &BytesStart<'_>) -> Tag {
    let (ns, name) = reader.resolver_mut().resolve_element(e.name());
    let local = name.as_ref();
    if is_ns(ns.clone(), OFFICE) {
        return match local {
            b"document-content" => Tag::Document,
            b"body" => Tag::Body,
            b"spreadsheet" => Tag::Spreadsheet,
            _ => Tag::Other,
        };
    }
    if is_ns(ns.clone(), TABLE) {
        return match local {
            b"table" => Tag::Table,
            b"table-column-group" | b"table-columns" => Tag::Columns,
            b"table-header-columns" => Tag::HeaderColumns,
            b"table-column" => Tag::Column,
            b"table-row-group" => Tag::RowGroup,
            b"table-header-rows" => Tag::HeaderRows,
            b"table-rows" => Tag::Rows,
            b"shapes" => Tag::Shapes,
            b"named-expressions" => Tag::NamedExpressions,
            b"named-range" | b"named-expression" => Tag::NamedExpression,
            b"database-range" => Tag::DatabaseRange,
            b"table-row" => Tag::Row,
            b"table-cell" => Tag::Cell,
            b"covered-table-cell" => Tag::Covered,
            _ => Tag::Other,
        };
    }
    if is_ns(ns.clone(), DRAW) {
        return match local {
            b"frame" => Tag::Frame,
            b"object" => Tag::Object,
            b"image" => Tag::Picture,
            _ => Tag::Other,
        };
    }
    if is_ns(ns.clone(), CALC_EXT) {
        return match local {
            b"conditional-format" => Tag::ConditionalFormat,
            b"condition" => Tag::Condition,
            _ => Tag::Other,
        };
    }
    if is_ns(ns, TEXT) {
        return match local {
            b"p" | b"h" => Tag::Paragraph,
            b"span" | b"a" | b"meta" | b"meta-field" | b"ruby" | b"ruby-base" => Tag::Inline,
            b"s" => Tag::Space,
            b"tab" => Tag::Tab,
            b"line-break" => Tag::Break,
            _ => Tag::Other,
        };
    }
    Tag::Other
}

/// A chart or a picture: what it shows and where it is, in pixels from its cell or its sheet.
struct Frame {
    sheet: usize,
    cell: Option<CellRef>,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    mode: AnchorMode,
    name: String,
    object: Option<String>,
    image: Option<String>,
}
struct SheetDraft {
    sheet: Sheet,
    depth: usize,
    row: u32,
    col: u32,
    /// Column runs: the first column, the one after the last, and the style of cells that name none.
    cols: Vec<(u32, u32, String)>,
    lines: [Vec<(u32, u32, LineInfo)>; 2],
    runs: FormulaRuns,
    /// The cells of each style with conditions, by its name.
    mapped: Vec<(String, Vec<RangeRef>)>,
    /// The cells the conditions being read are for.
    target: Vec<RangeRef>,
}
struct RowDraft {
    depth: usize,
    repeat: u32,
    col: u32,
    cells: Vec<RepeatedCell>,
    info: LineInfo,
    /// A page starts at it.
    breaks: bool,
    style: Option<String>,
    mapped: Vec<(String, u32, u32)>,
}
struct RepeatedCell {
    col: u32,
    repeat: u32,
    width: u32,
    height: u32,
    cell: Cell,
    formula: Option<(gridcraft_formula::Expr, Option<(u32, u32)>)>,
}
struct CellDraft {
    depth: usize,
    repeat: u32,
    width: u32,
    height: u32,
    covered: bool,
    kind: Option<String>,
    raw: Option<String>,
    formula: Option<String>,
    /// The rows and columns of an array formula.
    matrix: Option<(u32, u32)>,
    style: Option<String>,
    text: String,
    paragraph: Option<usize>,
    paragraphs: usize,
    paragraph_started: bool,
    pending_space: bool,
}
struct Import {
    wb: Workbook,
    report: ReadReport,
    stack: Vec<Tag>,
    sheet: Option<SheetDraft>,
    row: Option<RowDraft>,
    cell: Option<CellDraft>,
    cells: u64,
    merges: u64,
    text: u64,
    blanks: u64,
    looks: Looks,
    /// Cell styles by name: the model's, and whether it has conditions.
    styles: HashMap<String, (StyleId, bool)>,
    formats: Vec<(&'static str, StyleId, StyleId)>,
    filters: Vec<(Option<String>, RangeRef)>,
    frames: Vec<Frame>,
    spreadsheet_seen: bool,
}

impl Import {
    fn new(looks: Looks) -> Self {
        let mut wb = Workbook::new();
        wb.sheets.clear();
        wb.styles = StyleTable::with_default(looks.cell("Default"));
        let mut report = ReadReport::default();
        report.warn("ODS import: comments, links, shapes and data validation are not imported. Save a new .xlsx file; ODS saving is not supported.");
        Self {
            wb,
            report,
            stack: vec![],
            sheet: None,
            row: None,
            cell: None,
            cells: 0,
            merges: 0,
            text: 0,
            blanks: 0,
            looks,
            styles: HashMap::new(),
            formats: vec![],
            filters: vec![],
            frames: vec![],
            spreadsheet_seen: false,
        }
    }

    /// The model's style for a cell style of the file, and whether it has conditions.
    fn style(&mut self, name: &str) -> (StyleId, bool) {
        if let Some(known) = self.styles.get(name) {
            return *known;
        }
        let made = (self.wb.styles.intern(self.looks.cell(name)), !self.looks.conditions(name).is_empty());
        self.styles.insert(name.to_string(), made);
        made
    }

    fn parse(&mut self, bytes: &[u8]) -> Result<(), IoError> {
        let mut reader = NsReader::from_reader(bytes);
        let mut root_seen = false;
        loop {
            match reader.read_event().map_err(xml_error)? {
                Event::Start(e) => {
                    if self.stack.len() >= crate::xml::MAX_DEPTH {
                        return Err(xml_error("XML nested too deeply"));
                    }
                    if self.stack.is_empty() {
                        if root_seen || tag(&mut reader, &e) != Tag::Document {
                            return Err(xml_error("expected one office:document-content root"));
                        }
                        root_seen = true;
                    }
                    self.start(&mut reader, &e)?;
                }
                Event::Empty(e) => {
                    if self.stack.is_empty() {
                        return Err(xml_error("expected office:document-content with a spreadsheet"));
                    }
                    self.start(&mut reader, &e)?;
                    self.end()?;
                }
                Event::End(_) => self.end()?,
                Event::Text(t) => {
                    let text = t.xml_content(XmlVersion::Explicit1_0).map_err(xml_error)?;
                    if self.stack.is_empty() && !text.trim().is_empty() {
                        return Err(xml_error("text outside the document"));
                    }
                    self.append(&text)?;
                }
                Event::CData(t) => self.append(&t.decode().map_err(xml_error)?)?,
                Event::GeneralRef(r) => {
                    let ch = match r.resolve_char_ref().map_err(xml_error)? {
                        Some(c) => c,
                        None => match &*r {
                            b"amp" => '&',
                            b"lt" => '<',
                            b"gt" => '>',
                            b"apos" => '\'',
                            b"quot" => '"',
                            _ => return Err(xml_error("unsupported XML entity")),
                        },
                    };
                    self.append(ch.encode_utf8(&mut [0; 4]))?;
                }
                Event::DocType(_) => return Err(xml_error("DOCTYPE is not supported")),
                Event::Eof => break,
                _ => {}
            }
        }
        if !root_seen || !self.stack.is_empty() || !self.spreadsheet_seen {
            return Err(xml_error("incomplete ODS document"));
        }
        Ok(())
    }

    fn start(&mut self, reader: &mut NsReader<&[u8]>, e: &BytesStart<'_>) -> Result<(), IoError> {
        let t = tag(reader, e);
        let depth = self.stack.len();
        match t {
            Tag::Spreadsheet if self.stack == [Tag::Document, Tag::Body] => {
                if self.spreadsheet_seen {
                    return Err(xml_error("multiple spreadsheets in one document"));
                }
                self.spreadsheet_seen = true;
            }
            Tag::Table if self.stack == [Tag::Document, Tag::Body, Tag::Spreadsheet] => {
                if self.wb.sheets.len() >= MAX_SHEETS {
                    return Err(IoError::TooLarge("ODS contains more than 1024 sheets".into()));
                }
                let original = attr(reader, e, TABLE, b"name")?.unwrap_or_default();
                let mut name = crate::read::unique_name(&self.wb, original.trim_matches('\''), self.wb.sheets.len());
                if self.wb.check_sheet_name(&name, None).is_err() {
                    name = self.wb.next_sheet_name();
                }
                if name != original {
                    self.report.warn("Some ODS sheet names were shortened or renamed to valid, unique XLSX sheet names.");
                }
                let mut sheet = Sheet::new(name);
                sheet.print.paper.clear();
                if let Some(style) = attr(reader, e, TABLE, b"style-name")? {
                    self.looks.sheet(&style, &mut sheet);
                }
                if let Some(ranges) = attr(reader, e, TABLE, b"print-ranges")? {
                    let mut all = ranges.split_whitespace();
                    // shortcut: a sheet name with a space splits here and gives no area, read quoted names when a file has one.
                    sheet.print.print_area = all.next().filter(|_| all.next().is_none()).and_then(address).map(|(_, r)| r);
                }
                let draft = SheetDraft {
                    sheet,
                    depth,
                    row: 0,
                    col: 0,
                    cols: vec![],
                    lines: [vec![], vec![]],
                    runs: FormulaRuns::default(),
                    mapped: vec![],
                    target: vec![],
                };
                self.sheet = Some(draft);
            }
            Tag::Column if self.within(&[Tag::Columns, Tag::HeaderColumns]) => self.column(&start_el(e))?,
            Tag::Row if self.within(&[Tag::Rows, Tag::HeaderRows, Tag::RowGroup]) => {
                let el = start_el(e);
                let mut info = self.line("table-row", &el);
                info.outline = self.stack.iter().filter(|t| **t == Tag::RowGroup).count().min(7) as u8;
                self.row = Some(RowDraft {
                    depth,
                    repeat: positive(attr(reader, e, TABLE, b"number-rows-repeated")?, 1, u32::MAX)?,
                    col: 0,
                    cells: vec![],
                    info,
                    breaks: el.attr("style-name").is_some_and(|n| self.looks.line("table-row", n).2),
                    style: attr(reader, e, TABLE, b"default-cell-style-name")?,
                    mapped: vec![],
                });
            }
            Tag::NamedExpression if self.stack.last() == Some(&Tag::NamedExpressions) => self.name(&start_el(e)),
            Tag::Frame if self.sheet.is_some() && matches!(self.stack.last(), Some(Tag::Cell | Tag::Shapes)) && self.frames.len() < MAX_OBJECTS => {
                let el = start_el(e);
                let place = self.sheet.as_ref().zip(self.row.as_ref()).filter(|_| self.stack.last() == Some(&Tag::Cell));
                let cell = place.map(|(s, r)| CellRef::new(s.row.min(MAX_ROWS - 1), r.col.min(MAX_COLS - 1)));
                let at = |key: &str, max: f64| el.attr(key).and_then(px).unwrap_or(0.0).clamp(0.0, max);
                self.frames.push(Frame {
                    sheet: self.wb.sheets.len(),
                    cell,
                    x: at("x", 1e8),
                    y: at("y", 1e8),
                    width: at("width", 1e5),
                    height: at("height", 1e5),
                    mode: if el.attr("end-cell-address").is_some() { AnchorMode::MoveAndSize } else { AnchorMode::MoveOnly },
                    name: el.attr("name").unwrap_or_default().to_string(),
                    object: None,
                    image: None,
                });
            }
            Tag::Object | Tag::Picture if self.stack.last() == Some(&Tag::Frame) => {
                let at = (self.sheet.is_some() && self.stack.iter().rev().nth(1).is_some_and(|t| matches!(t, Tag::Cell | Tag::Shapes)))
                    .then(|| self.frames.last_mut())
                    .flatten();
                if let Some(frame) = at {
                    let slot = if t == Tag::Object { &mut frame.object } else { &mut frame.image };
                    if slot.is_none() {
                        *slot = start_el(e).attr("href").map(str::to_string);
                    }
                }
            }
            Tag::DatabaseRange => {
                let el = start_el(e);
                if el.attr_bool("display-filter-buttons") == Some(true) {
                    self.filters.extend(el.attr("target-range-address").and_then(address));
                }
            }
            Tag::ConditionalFormat => {
                if let Some(sheet) = self.sheet.as_mut() {
                    let el = start_el(e);
                    sheet.target =
                        el.attr("target-range-address").into_iter().flat_map(str::split_whitespace).filter_map(address).map(|(_, r)| r).collect();
                }
            }
            Tag::Condition => {
                let el = start_el(e);
                let rule = el.attr("value").and_then(|v| self.looks.condition(v, &el));
                if let Some(sheet) = self.sheet.as_mut() {
                    match rule {
                        Some(rule) => add_rules(&mut sheet.sheet, sheet.target.clone(), vec![rule]),
                        None => self.report.warn(LOST_CONDITIONS),
                    }
                }
            }
            Tag::Cell | Tag::Covered if self.row.as_ref().is_some_and(|r| depth == r.depth + 1) => {
                let kind = if attr(reader, e, CALC_EXT, b"value-type")?.as_deref() == Some("error") {
                    Some("error".into())
                } else {
                    attr(reader, e, OFFICE, b"value-type")?
                };
                let key: &[u8] = match kind.as_deref() {
                    Some("boolean") => b"boolean-value",
                    Some("date") => b"date-value",
                    Some("time") => b"time-value",
                    Some("string") => b"string-value",
                    _ => b"value",
                };
                self.cell = Some(CellDraft {
                    depth,
                    repeat: positive(attr(reader, e, TABLE, b"number-columns-repeated")?, 1, u32::MAX)?,
                    width: positive(attr(reader, e, TABLE, b"number-columns-spanned")?, 1, MAX_COLS)?,
                    height: positive(attr(reader, e, TABLE, b"number-rows-spanned")?, 1, MAX_ROWS)?,
                    covered: t == Tag::Covered,
                    kind,
                    raw: attr(reader, e, OFFICE, key)?,
                    formula: attr(reader, e, TABLE, b"formula")?,
                    matrix: match (attr(reader, e, TABLE, b"number-matrix-rows-spanned")?, attr(reader, e, TABLE, b"number-matrix-columns-spanned")?)
                    {
                        (None, None) => None,
                        (rows, cols) => Some((positive(rows, 1, MAX_ROWS)?, positive(cols, 1, MAX_COLS)?)),
                    },
                    style: attr(reader, e, TABLE, b"style-name")?,
                    text: String::new(),
                    paragraph: None,
                    paragraphs: 0,
                    paragraph_started: false,
                    pending_space: false,
                });
            }
            Tag::Paragraph if self.cell.as_ref().is_some_and(|c| depth == c.depth + 1) => {
                if let Some(cell) = self.cell.as_mut() {
                    if cell.paragraphs > 0 {
                        push_text(&mut cell.text, "\n")?;
                    }
                    cell.paragraph = Some(depth);
                    cell.paragraphs += 1;
                    cell.paragraph_started = false;
                    cell.pending_space = false;
                }
            }
            Tag::Space | Tag::Tab | Tag::Break if self.captures_text() => {
                let count = if t == Tag::Space {
                    let n = attr(reader, e, TEXT, b"c")?.map(|s| s.parse::<u32>()).transpose().map_err(xml_error)?.unwrap_or(1);
                    if n as usize > MAX_CELL_TEXT {
                        return Err(IoError::TooLarge("ODS repeated spaces exceed 1 MiB".into()));
                    }
                    n
                } else {
                    1
                };
                let value = match t {
                    Tag::Space => " ",
                    Tag::Tab => "\t",
                    _ => "\n",
                };
                if let Some(cell) = self.cell.as_mut() {
                    if cell.pending_space {
                        push_text(&mut cell.text, " ")?;
                        cell.pending_space = false;
                    }
                    cell.paragraph_started = true;
                    if cell.text.len().saturating_add(count as usize) > MAX_CELL_TEXT {
                        return Err(IoError::TooLarge("ODS cell text exceeds 1 MiB".into()));
                    }
                    for _ in 0..count {
                        cell.text.push_str(value);
                    }
                }
            }
            _ => {}
        }
        self.stack.push(t);
        Ok(())
    }

    /// Whether the elements between the sheet and here are all of `groups`.
    fn within(&self, groups: &[Tag]) -> bool {
        self.sheet.as_ref().is_some_and(|s| self.stack.get(s.depth + 1..).is_some_and(|p| p.iter().all(|t| groups.contains(t))))
    }

    /// The size and visibility of a column or a row.
    fn line(&self, family: &str, el: &crate::xml::El) -> LineInfo {
        let (size, custom, _) = el.attr("style-name").map_or((None, false, false), |n| self.looks.line(family, n));
        let hidden = matches!(el.attr("visibility"), Some("collapse" | "filter"));
        LineInfo { size, hidden, custom: custom && family == "table-row", ..LineInfo::default() }
    }

    fn column(&mut self, el: &crate::xml::El) -> Result<(), IoError> {
        let repeat = positive(el.attr("number-columns-repeated").map(str::to_string), 1, u32::MAX)?;
        let name = el.attr("default-cell-style-name").unwrap_or("Default").to_string();
        let mut info = self.line("table-column", el);
        info.outline = self.stack.iter().filter(|t| **t == Tag::Columns).count().min(7) as u8;
        let style = self.style(&name).0;
        info.style = Some(style).filter(|s| *s != StyleId::DEFAULT);
        let breaks = el.attr("style-name").is_some_and(|n| self.looks.line("table-column", n).2);
        let header = self.stack.last() == Some(&Tag::HeaderColumns);
        let Some(sheet) = self.sheet.as_mut() else { return Ok(()) };
        let (first, end) = (sheet.col, sheet.col.saturating_add(repeat).min(MAX_COLS));
        if first < end {
            sheet.cols.push((first, end, name));
            sheet.lines[0].push((first, end, info));
            if breaks && first > 0 {
                sheet.sheet.print.col_breaks.push(first);
            }
            if header {
                let from = sheet.sheet.print.title_cols.map_or(first, |(a, _)| a);
                sheet.sheet.print.title_cols = Some((from, end - 1));
            }
        }
        sheet.col = end;
        Ok(())
    }

    /// A named range or expression, or the print area and titles Excel keeps as names.
    fn name(&mut self, el: &crate::xml::El) {
        let Some(name) = el.attr("name") else { return };
        let text = match (el.attr("cell-range-address"), el.attr("expression")) {
            (Some(range), _) => formula(&format!("of:=[{range}]")),
            (None, Some(text)) => formula(&if text.contains(":=") { text.to_string() } else { format!("of:={text}") }),
            _ => None,
        };
        let base = el.attr("base-cell-address").and_then(address).map_or(CellRef::new(0, 0), |(_, r)| r.start);
        let expr = text.as_deref().and_then(|t| gridcraft_formula::parse(t).ok());
        let (Some(text), Some(expr)) = (text, expr) else {
            self.report.warn("Some ODS names use features with no counterpart and were skipped.");
            return;
        };
        match (name, self.sheet.as_mut()) {
            ("Print_Area", Some(s)) => s.sheet.print.print_area = crate::read::parse_print_area(&text),
            ("Print_Titles", Some(s)) => (s.sheet.print.title_rows, s.sheet.print.title_cols) = crate::read::parse_print_titles(&text),
            ("_FilterDatabase" | "_xlnm._FilterDatabase", _) => {}
            (_, sheet) => self.wb.names.push(DefinedName {
                name: name.to_string(),
                scope: sheet.map(|_| self.wb.sheets.len()),
                formula: gridcraft_formula::print(&shift_relative_wrapping(expr, -i64::from(base.row), -i64::from(base.col))),
                comment: String::new(),
                hidden: false,
            }),
        }
    }

    fn captures_text(&self) -> bool {
        self.cell
            .as_ref()
            .and_then(|c| c.paragraph)
            .is_some_and(|depth| self.stack.get(depth..).is_some_and(|p| p.iter().all(|t| matches!(t, Tag::Paragraph | Tag::Inline))))
    }

    fn append(&mut self, text: &str) -> Result<(), IoError> {
        if self.captures_text()
            && let Some(cell) = self.cell.as_mut()
        {
            // ODF 1.3 section 6.1.2: collapse XML whitespace across inline runs,
            // but expand explicit text:s/tab/line-break elements separately.
            for ch in text.chars() {
                if matches!(ch, ' ' | '\t' | '\n' | '\r') {
                    cell.pending_space = cell.paragraph_started;
                } else {
                    if cell.pending_space {
                        push_text(&mut cell.text, " ")?;
                        cell.pending_space = false;
                    }
                    push_text(&mut cell.text, ch.encode_utf8(&mut [0; 4]))?;
                    cell.paragraph_started = true;
                }
            }
        }
        Ok(())
    }

    fn end(&mut self) -> Result<(), IoError> {
        self.stack.pop().ok_or_else(|| xml_error("unexpected closing element"))?;
        let depth = self.stack.len();
        if let Some(cell) = self.cell.as_mut()
            && cell.paragraph == Some(depth)
        {
            cell.paragraph = None;
        }
        if self.cell.as_ref().is_some_and(|c| c.depth == depth) {
            self.finish_cell()?;
        }
        if self.row.as_ref().is_some_and(|r| r.depth == depth) {
            self.finish_row()?;
        }
        if self.sheet.as_ref().is_some_and(|s| s.depth == depth)
            && let Some(sheet) = self.sheet.take()
        {
            let sheet = self.finish_sheet(sheet);
            self.wb.sheets.push(Arc::new(sheet));
        }
        if self.stack.is_empty() {
            for (name, range) in std::mem::take(&mut self.filters) {
                if let Some(i) = self.wb.sheets.iter().position(|s| Some(&s.name) == name.as_ref())
                    && let Some(sheet) = self.wb.sheet_mut(i)
                {
                    sheet.autofilter = Some(AutoFilter { range, criteria: vec![] });
                }
            }
        }
        Ok(())
    }

    fn finish_sheet(&mut self, draft: SheetDraft) -> Sheet {
        let SheetDraft { mut sheet, lines: [cols, rows], mapped, .. } = draft;
        let rest =
            |lines: &[(u32, u32, LineInfo)]| lines.iter().rev().find(|(a, b, _)| b - a >= REST).and_then(|(_, _, i)| i.size.filter(|_| !i.hidden));
        sheet.default_col_width = rest(&cols).unwrap_or(sheet.default_col_width);
        sheet.default_row_height = rest(&rows).unwrap_or(sheet.default_row_height);
        for (lines, map, usual) in [(cols, &mut sheet.cols, sheet.default_col_width), (rows, &mut sheet.rows, sheet.default_row_height)] {
            for (first, end, mut info) in lines {
                if info.size.is_some_and(|s| (s - usual).abs() <= 0.5) {
                    (info.size, info.custom) = (None, false);
                }
                if info != LineInfo::default() && first < end {
                    map.insert_span(first, end - 1, info);
                }
            }
        }
        // LibreOffice writes its conditions both ways; its own way holds more.
        if sheet.cond_formats.is_empty() {
            for (name, ranges) in mapped {
                add_rules(&mut sheet, ranges, self.looks.conditions(&name));
            }
        }
        sheet
    }

    fn finish_cell(&mut self) -> Result<(), IoError> {
        let Some(draft) = self.cell.take() else { return Ok(()) };
        let formula = draft.formula.as_deref().and_then(formula).and_then(|t| gridcraft_formula::parse(&t).ok());
        let (value, format) = self.convert(&draft, formula.is_some());
        let (width, height) = if draft.covered { (1, 1) } else { (draft.width, draft.height) };
        let Some(first) = self.row.as_ref().map(|r| r.col) else { return Ok(()) };
        let data = value != Value::Empty || formula.is_some() || width > 1 || height > 1;
        // Writers pad rows with blank repeats up to their own (possibly wider) sheet edge;
        // blank cells past ours carry no data, so clip them instead of rejecting the file.
        let end = match first.checked_add(draft.repeat).filter(|n| *n <= MAX_COLS) {
            Some(end) => end,
            None if !data => MAX_COLS,
            None => return Err(IoError::TooLarge("ODS row exceeds worksheet width".into())),
        };
        // A cell that names no style has the row's, or else its column's.
        let own = draft.style.clone().or_else(|| self.row.as_ref().and_then(|r| r.style.clone()));
        let mut col = first;
        while col < end {
            let run = self.sheet.as_ref().and_then(|s| s.cols.iter().find(|(a, b, _)| (*a..*b).contains(&col)));
            let (until, column) = run.map_or((end, "Default".to_string()), |(_, b, n)| ((*b).min(end), n.clone()));
            let name = own.clone().unwrap_or_else(|| column.clone());
            let (id, mapped) = self.style(&name);
            let style = format.map_or(id, |f| self.formatted(id, f));
            let shown = style != self.style(&column).0;
            let Some(row) = self.row.as_mut() else { return Ok(()) };
            if mapped {
                row.mapped.push((name, col, until - 1));
            }
            if !data && shown && until - col >= REST {
                // The rest of the row: its look is the row's.
                row.info.style = Some(style);
            } else if data || shown {
                let cell = Cell { style, ..Cell::value(value.clone()) };
                let formula = formula.clone().map(|f| (f, draft.matrix));
                row.cells.push(RepeatedCell { col, repeat: until - col, width, height, cell, formula });
            }
            col = until;
        }
        if let Some(row) = self.row.as_mut() {
            row.col = end;
        }
        Ok(())
    }

    /// `style` with the format of a value that names none.
    fn formatted(&mut self, style: StyleId, code: &'static str) -> StyleId {
        if self.wb.styles.get(style).num_fmt != NumFmt::default() {
            return style;
        }
        if let Some((.., id)) = self.formats.iter().find(|(f, s, _)| *f == code && *s == style) {
            return *id;
        }
        let id = self.wb.styles.derive(style, |s| s.num_fmt = NumFmt::new(code));
        self.formats.push((code, style, id));
        id
    }

    /// The value of a cell, and the number format it has when its style names none.
    fn convert(&mut self, draft: &CellDraft, live: bool) -> (Value, Option<&'static str>) {
        let raw = draft.raw.as_deref();
        let mut format = None;
        let value = match draft.kind.as_deref() {
            Some("float" | "percentage" | "currency") => raw.and_then(|s| s.parse::<f64>().ok()).filter(|n| n.is_finite()).map(|n| {
                if draft.kind.as_deref() == Some("percentage") {
                    format = Some("0.00%");
                }
                Value::Number(n)
            }),
            Some("boolean") => match raw {
                Some("true" | "1") => Some(Value::Bool(true)),
                Some("false" | "0") => Some(Value::Bool(false)),
                _ => None,
            },
            Some("string") if raw.is_some() || draft.paragraphs > 0 || draft.formula.is_none() => {
                Some(Value::Text(Arc::from(raw.unwrap_or(&draft.text))))
            }
            Some("void") if draft.formula.is_none() => Some(Value::Empty),
            Some("date") => raw.and_then(parse_date).map(|(n, f)| {
                format = Some(f);
                Value::Number(n)
            }),
            Some("time") => raw.and_then(parse_duration).map(|n| {
                format = Some("[h]:mm:ss.000");
                Value::Number(n)
            }),
            None if draft.formula.is_none() => Some(if draft.text.is_empty() { Value::Empty } else { Value::Text(Arc::from(draft.text.as_str())) }),
            _ => None,
        };
        if live {
            // Calculated when the workbook opens; an error's saved text is not a value.
            return (value.unwrap_or(Value::Empty), format);
        }
        if draft.formula.is_some() {
            self.report.warn("Some ODS formulas have no counterpart here; their saved results were kept as values and will not recalculate.");
        }
        let value = value.unwrap_or_else(|| {
            self.report.warn("Some ODS values or formula caches were unsupported or missing; their displayed text (or raw value) was kept as text. A formula without either is marked [Unavailable ODS formula result].");
            let text = if !draft.text.is_empty() { draft.text.as_str() } else if let Some(raw) = raw { raw } else if draft.formula.is_some() { "[Unavailable ODS formula result]" } else { "[Unsupported ODS value]" };
            Value::Text(Arc::from(text))
        });
        (value, format)
    }

    fn finish_row(&mut self) -> Result<(), IoError> {
        let Some(row) = self.row.take() else { return Ok(()) };
        let Some(sheet) = self.sheet.as_mut() else { return Ok(()) };
        // Blank trailing row repeats past the sheet edge (e.g. from larger-sheet writers) are clipped.
        let end = match sheet.row.checked_add(row.repeat).filter(|n| *n <= MAX_ROWS) {
            Some(end) => end,
            None if row.cells.is_empty() => MAX_ROWS,
            None => return Err(IoError::TooLarge("ODS exceeds worksheet height".into())),
        };
        if sheet.row < end {
            sheet.lines[1].push((sheet.row, end, row.info));
            if row.breaks && sheet.row > 0 {
                sheet.sheet.print.row_breaks.push(sheet.row);
            }
            // Header rows are the ones every printed page repeats.
            if self.stack.last() == Some(&Tag::HeaderRows) {
                let from = sheet.sheet.print.title_rows.map_or(sheet.row, |(a, _)| a);
                sheet.sheet.print.title_rows = Some((from, end - 1));
            }
            for (name, first, last) in row.mapped {
                let range = RangeRef::new(CellRef::new(sheet.row, first), CellRef::new(end - 1, last));
                let at = sheet.mapped.iter().position(|(n, _)| *n == name).unwrap_or_else(|| {
                    sheet.mapped.push((name, vec![]));
                    sheet.mapped.len() - 1
                });
                let Some((_, ranges)) = sheet.mapped.get_mut(at) else { continue };
                // The same columns of the row above.
                match ranges.iter_mut().rev().take(16).find(|r| r.end.row + 1 == range.start.row && (r.start.col, r.end.col) == (first, last)) {
                    Some(above) => above.end.row = range.end.row,
                    None => ranges.push(range),
                }
            }
        }
        for entry in row.cells {
            let count = u64::from(entry.repeat) * u64::from(row.repeat);
            if entry.cell.value != Value::Empty || entry.formula.is_some() {
                self.cells = self.cells.saturating_add(count);
                if let Value::Text(t) = &entry.cell.value {
                    self.text = self.text.saturating_add(count.saturating_mul(t.len() as u64));
                }
            }
            let merged = entry.width > 1 || entry.height > 1;
            if !merged && entry.formula.is_none() && entry.cell.value == Value::Empty {
                self.blanks = self.blanks.saturating_add(count);
                if self.blanks > MAX_STYLED_BLANKS {
                    self.blanks -= count;
                    self.report.warn("The formatting of some large empty areas was not imported.");
                    continue;
                }
            }
            if merged {
                self.merges = self.merges.saturating_add(count);
            }
            if self.cells > MAX_CELLS || self.merges > MAX_MERGES || self.text > MAX_TEXT {
                return Err(IoError::TooLarge("ODS expands beyond the import limit (1 million cells, 100000 merges or 64 MiB of text)".into()));
            }
            let last_col = entry.col.checked_add(entry.repeat - 1).and_then(|c| c.checked_add(entry.width - 1));
            let last_row = end.checked_add(entry.height - 1);
            if last_col.is_none_or(|c| c >= MAX_COLS) || last_row.is_none_or(|r| r > MAX_ROWS) {
                return Err(IoError::TooLarge("ODS merged cell exceeds worksheet bounds".into()));
            }
            if merged && ((entry.repeat > 1 && entry.width > 1) || (row.repeat > 1 && entry.height > 1)) {
                return Err(IoError::Format("repeated ODS cells have overlapping merges".into()));
            }
            for r in sheet.row..end {
                for c in entry.col..entry.col + entry.repeat {
                    let pos = CellRef::new(r, c);
                    let mut cell = entry.cell.clone();
                    if let Some((expr, matrix)) = &entry.formula {
                        let mut f = sheet.runs.formula(pos, expr.clone());
                        if let Some((rows, cols)) = matrix {
                            let corner = CellRef::new((r + rows - 1).min(MAX_ROWS - 1), (c + cols - 1).min(MAX_COLS - 1));
                            f.set_array(Some(RangeRef::new(pos, corner)));
                        }
                        cell.formula = Some(Arc::new(f));
                    }
                    if !cell.is_blank() {
                        sheet.sheet.cells.set(pos, cell);
                    }
                    if merged {
                        sheet.sheet.merges.push(RangeRef::new(pos, CellRef::new(r + entry.height - 1, c + entry.width - 1)));
                    }
                }
            }
        }
        sheet.row = end;
        Ok(())
    }
}

const LOST_CONDITIONS: &str = "Some ODS conditional formats have no counterpart and were skipped.";

/// Adds the conditions of `ranges`, the first one the strongest.
fn add_rules(sheet: &mut Sheet, ranges: Vec<RangeRef>, conditions: Vec<Condition>) {
    let Some(first) = ranges.first().map(|r| CellRef::new(r.start.row, ranges.iter().map(|r| r.start.col).min().unwrap_or(r.start.col))) else {
        return;
    };
    for rule in conditions.into_iter().filter_map(|c| c.rule(first)) {
        // The first condition that holds is the only one used.
        let priority = sheet.cond_formats.len() as u32 + 1;
        sheet.cond_formats.push(CondFormat { ranges: ranges.clone(), rule, priority, stop_if_true: true });
    }
}

fn push_text(out: &mut String, text: &str) -> Result<(), IoError> {
    if out.len().saturating_add(text.len()) > MAX_CELL_TEXT {
        return Err(IoError::TooLarge("ODS cell text exceeds 1 MiB".into()));
    }
    out.push_str(text);
    Ok(())
}

/// Support unzoned ISO calendar dates and times. A timezone, invalid date or out-of-range
/// calendar year remains text; never silently discard an offset or roll an invalid date.
fn parse_date(s: &str) -> Option<(f64, &'static str)> {
    let (date, time) = s.split_once('T').map_or((s, None), |(d, t)| (d, Some(t)));
    if date.len() != 10 || date.get(4..5)? != "-" || date.get(7..8)? != "-" {
        return None;
    }
    let year: i32 = digits(date.get(..4)?)?.parse().ok()?;
    let month: u32 = digits(date.get(5..7)?)?.parse().ok()?;
    let day: u32 = digits(date.get(8..10)?)?.parse().ok()?;
    if !(1900..=9999).contains(&year) || !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
        return None;
    }
    let day = serial_from_ymd(DateSystem::D1900, year.into(), month.into(), day.into())?;
    let Some(time) = time else { return Some((day, "yyyy-mm-dd")) };
    let mut parts = time.split(':');
    let h = parts.next()?;
    let m = parts.next()?;
    let sec = parts.next()?;
    if parts.next().is_some() || h.len() != 2 || m.len() != 2 || sec.split('.').next()?.len() != 2 {
        return None;
    }
    let h: u32 = digits(h)?.parse().ok()?;
    let m: u32 = digits(m)?.parse().ok()?;
    let sec = decimal(sec)?;
    if h >= 24 || m >= 60 || sec >= 60.0 {
        return None;
    }
    Some((day + (h as f64 * 3600.0 + m as f64 * 60.0 + sec) / 86400.0, "yyyy-mm-dd hh:mm:ss.000"))
}

fn digits(s: &str) -> Option<&str> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then_some(s)
}
fn decimal(s: &str) -> Option<f64> {
    match s.split_once('.') {
        Some((a, b)) => {
            digits(a)?;
            digits(b)?;
        }
        None => {
            digits(s)?;
        }
    }
    s.parse::<f64>().ok().filter(|n| n.is_finite())
}

/// A bounded ISO day/time duration. Calendar years/months cannot be represented as days.
fn parse_duration(s: &str) -> Option<f64> {
    let (negative, s) = s.strip_prefix('-').map_or((false, s), |s| (true, s));
    let mut rest = s.strip_prefix('P')?;
    let mut total = 0.0;
    let mut any = false;
    if let Some((days, tail)) = rest.split_once('D') {
        total += digits(days)?.parse::<f64>().ok()? * 86400.0;
        rest = tail;
        any = true;
    }
    if let Some(mut time) = rest.strip_prefix('T') {
        let mut time_any = false;
        for (unit, factor) in [('H', 3600.0), ('M', 60.0), ('S', 1.0)] {
            if let Some((n, tail)) = time.split_once(unit) {
                let value = if unit == 'S' { decimal(n)? } else { digits(n)?.parse::<f64>().ok()? };
                total += value * factor;
                time = tail;
                time_any = true;
            }
        }
        if !time.is_empty() || !time_any {
            return None;
        }
        any = true;
    } else if !rest.is_empty() {
        return None;
    }
    let days = total / 86400.0;
    (any && days.is_finite() && days <= 2_958_465.0).then_some(if negative { -days } else { days })
}
