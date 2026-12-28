//! Charts and pictures of an `.xls` sheet: the drawing container ([MS-ODRAW] 2.2, only the
//! anchor, the picture number and the stored PNG/JPEG pictures are read) and the chart substream
//! ([MS-XLS] 2.1.7.20.1).

use gridcraft_core::{CellRef, MAX_COLS, MAX_ROWS};
use gridcraft_model::{Anchor, AnchorMode, Chart, ChartKind, Color, LegendPos, Series, Sheet};

use super::formula::{Links, Mode, decode};
use super::records::{Cursor, Record, Records};
use super::{BOF, Budget, EOF, look::Look};
use crate::IoError;

const MAX_SERIES: usize = 4096;
/// Chart distances are in 1/4000 of the chart.
const CHART_UNITS: u32 = 4000;

/// Calls `f` with the type, instance and body of every drawing record that holds data. A
/// container's length is not used: Excel splits a drawing over many BIFF records.
fn each<'a>(data: &'a [u8], f: &mut dyn FnMut(u16, u16, &'a [u8])) {
    let mut rest = data;
    while let Some((&[v0, v1, t0, t1, l0, l1, l2, l3], body)) = rest.split_first_chunk::<8>() {
        let ver = u16::from_le_bytes([v0, v1]);
        if ver & 0xF == 0xF {
            rest = body;
            continue;
        }
        let len = u32::from_le_bytes([l0, l1, l2, l3]) as usize;
        let (body, after) = body.split_at(len.min(body.len()));
        f(u16::from_le_bytes([t0, t1]), ver >> 4, body);
        rest = after;
    }
}

/// A picture stored in the workbook: its MIME type and bytes. `None` for a format not read here.
pub(super) type Blip = Option<(&'static str, Vec<u8>)>;

/// The workbook's picture store (the MsoDrawingGroup records), in the order shapes number it.
pub(super) fn blips(data: &[u8]) -> Vec<Blip> {
    let mut out = vec![];
    each(data, &mut |kind, _, body| {
        // OfficeArtFBSE: 36 bytes, the name, then the picture.
        if kind != 0xF007 {
            return;
        }
        let name = body.get(33).map_or(0, |n| usize::from(*n));
        let mut blip = None;
        each(body.get(36 + name..).unwrap_or(&[]), &mut |kind, instance, body| {
            let mime = match kind {
                0xF01D | 0xF02A => "image/jpeg",
                0xF01E => "image/png",
                _ => return,
            };
            // One or two 16-byte checksums and a tag byte.
            let head = if instance & 1 != 0 { 33 } else { 17 };
            blip = body.get(head..).map(|b| (mime, b.to_vec()));
        });
        out.push(blip);
    });
    out
}

/// Where the shape of one MsoDrawing record is, and the number (from 1) of the picture it shows.
pub(super) fn shape(data: &[u8], sheet: &Sheet) -> (Option<Anchor>, Option<usize>) {
    let (mut anchor, mut picture) = (None, None);
    each(data, &mut |kind, instance, body| match kind {
        0xF010 => anchor = client_anchor(body, sheet),
        0xF00B => {
            picture = body
                .as_chunks::<6>()
                .0
                .iter()
                .take(usize::from(instance))
                .find(|[a, b, ..]| u16::from_le_bytes([*a, *b]) & 0x3FFF == 0x0104)
                .and_then(|[_, _, v @ ..]| usize::try_from(u32::from_le_bytes(*v)).ok());
        }
        _ => {}
    });
    (anchor, picture)
}

fn client_anchor(body: &[u8], sheet: &Sheet) -> Option<Anchor> {
    let parts = [body];
    let mut c = Cursor::new(&parts);
    let mut next = || c.u16().ok().map(u32::from);
    let flags = next()?;
    let (c1, x1, r1, y1) = (next()?, next()?, next()?, next()?);
    let (c2, x2, r2, y2) = (next()?, next()?, next()?, next()?);
    if c1.max(c2) >= MAX_COLS || r1.max(r2) >= MAX_ROWS {
        return None;
    }
    // Offsets are in 1/1024 of the column's width and 1/256 of the row's height.
    let dx = |col: u32, x: u32| f64::from(sheet.col_width(col)) * f64::from(x.min(1024)) / 1024.0;
    let dy = |row: u32, y: u32| f64::from(sheet.row_height(row)) * f64::from(y.min(256)) / 256.0;
    let (left, top) = (dx(c1, x1), dy(r1, y1));
    Some(Anchor {
        cell: CellRef::new(r1, c1),
        dx: left as f32,
        dy: top as f32,
        width: (sheet.col_left(c2) + dx(c2, x2) - sheet.col_left(c1) - left).max(0.0) as f32,
        height: (sheet.row_top(r2) + dy(r2, y2) - sheet.row_top(r1) - top).max(0.0) as f32,
        mode: match flags & 3 {
            0 => AnchorMode::MoveAndSize,
            3 => AnchorMode::Absolute,
            _ => AnchorMode::MoveOnly,
        },
    })
}

/// Records that hold others between Begin and End.
const SERIES: u16 = 0x1003;
const DATA_FORMAT: u16 = 0x1006;
const CHART_FORMAT: u16 = 0x1014;
const AXIS: u16 = 0x101D;
const TEXT: u16 = 0x1025;

#[derive(Default)]
struct SeriesIn {
    series: Series,
    /// Its chart group.
    group: usize,
    /// A trendline or error bars, stored as a series of its own.
    child: bool,
    /// A colour kept by Excel 2007 and later; `Some(None)` is "automatic".
    exact: Option<Option<Color>>,
    fill: Option<Color>,
    line: Option<Color>,
}

struct Group {
    kind: Option<ChartKind>,
    secondary: bool,
}

/// Reads the chart substream whose BOF was just read, up to and with its EOF. `None` when it
/// shows no series from cells in a chart type the model has.
pub(super) fn chart(recs: &mut Records<'_>, budget: &mut Budget, links: &Links, look: &Look) -> Result<Option<Chart>, IoError> {
    let mut r = Reader::new(links, look);
    let mut depth = 1usize;
    while let Some(rec) = recs.next_record()? {
        budget.record()?;
        match rec.id {
            BOF => depth += 1,
            EOF => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            // A damaged record costs its own detail, not the chart.
            _ if depth == 1 => drop(r.record(&rec)),
            _ => {}
        }
    }
    Ok(r.finish())
}

struct Reader<'a> {
    links: &'a Links,
    look: &'a Look,
    /// The records whose Begin is open, and the record before this one.
    open: Vec<u16>,
    last: u16,
    series: Vec<SeriesIn>,
    groups: Vec<Group>,
    /// What the link of the last BRAI record is for: a series name follows as text.
    link: u8,
    secondary: bool,
    axis: u16,
    /// DataFormat.xi: 0xFFFF for the whole series.
    point: u16,
    text: Option<String>,
    text_for: u16,
    titles: [Option<String>; 3],
    legend: LegendPos,
    gridlines: bool,
    labels: bool,
    no_marker: bool,
    no_line: bool,
}

impl<'a> Reader<'a> {
    fn new(links: &'a Links, look: &'a Look) -> Self {
        Reader {
            links,
            look,
            open: vec![],
            last: 0,
            series: vec![],
            groups: vec![],
            link: 0,
            secondary: false,
            axis: 0,
            point: 0,
            text: None,
            text_for: 0,
            titles: [None, None, None],
            legend: LegendPos::None,
            gridlines: false,
            labels: false,
            no_marker: false,
            no_line: false,
        }
    }

    fn within(&self, id: u16) -> bool {
        self.open.contains(&id)
    }

    fn record(&mut self, rec: &Record<'_>) -> Result<(), IoError> {
        let before = std::mem::replace(&mut self.last, rec.id);
        let mut c = Cursor::new(&rec.parts);
        match rec.id {
            0x1033 => self.open.push(before),
            0x1034 => {
                if self.open.pop() == Some(TEXT)
                    && let Some(text) = self.text.take()
                    && let Some(slot) = usize::from(self.text_for).checked_sub(1).and_then(|i| self.titles.get_mut(i))
                {
                    *slot = Some(text);
                }
            }
            SERIES if self.series.len() < MAX_SERIES => self.series.push(SeriesIn::default()),
            TEXT => (self.text, self.text_for) = (None, 0),
            // ObjectLink: 1 the chart's title, 2 the value axis, 3 the category axis.
            0x1027 => self.text_for = c.u16()?,
            0x100D => {
                c.skip(2)?;
                let text = c.short_string()?;
                if self.within(TEXT) {
                    self.text = Some(text);
                } else if self.within(SERIES)
                    && self.link == 0
                    && let Some(s) = self.series.last_mut()
                {
                    // The cached text of a name taken from a cell comes after its link.
                    s.series.name.get_or_insert(text);
                }
            }
            0x1051 if self.within(SERIES) => {
                self.link = c.u8()?;
                let from_cells = c.u8()? == 2;
                c.skip(4)?;
                let len = usize::from(c.u16()?);
                let rgce = c.take(len)?;
                let text = if from_cells { decode(&rgce, &[], CellRef::new(0, 0), Mode::Cell, self.links).ok() } else { None };
                let text = text.map(|e| gridcraft_formula::print(&e));
                let Some(s) = self.series.last_mut().map(|s| &mut s.series) else { return Ok(()) };
                match self.link {
                    0 => s.name = text,
                    1 => s.values = text.unwrap_or_default(),
                    2 => s.categories = text,
                    3 => s.bubble_sizes = text,
                    _ => {}
                }
            }
            0x1045 => {
                let group = usize::from(c.u16()?);
                if let Some(s) = self.series.last_mut() {
                    s.group = group;
                }
            }
            0x104A => {
                if let Some(s) = self.series.last_mut() {
                    s.child = true;
                }
            }
            // The look of the whole series; the points' own looks (xi below 0xFFFF) are not kept.
            DATA_FORMAT => self.point = c.u16()?,
            0x1007 | 0x100A if self.within(DATA_FORMAT) => {
                let (red, green, blue) = (c.u8()?, c.u8()?, c.u8()?);
                c.skip(1)?;
                let color = Color::rgb(red, green, blue);
                let auto = if rec.id == 0x1007 {
                    self.no_line |= c.u16()? == 5;
                    c.skip(2)?;
                    c.u16()? & 1 != 0
                } else {
                    c.skip(6)?;
                    c.u16()? & 1 != 0
                };
                if self.point == u16::MAX
                    && self.within(SERIES)
                    && !auto
                    && let Some(s) = self.series.last_mut()
                {
                    *(if rec.id == 0x1007 { &mut s.line } else { &mut s.fill }) = Some(color);
                }
            }
            // ShapePropsStream: the same look as DrawingML; empty when it is automatic.
            0x08A4 if self.point == u16::MAX && self.within(SERIES) && self.within(DATA_FORMAT) => {
                c.skip(20)?;
                let len = c.u32()? as usize;
                let xml = c.take(len.min(c.remaining()))?;
                let sp = if xml.is_empty() { None } else { crate::xml::parse(&xml).ok() };
                let color = sp.and_then(|sp| {
                    let own = sp.child("solidFill").and_then(crate::drawing::dml_color);
                    own.or_else(|| sp.path(&["ln", "solidFill"]).and_then(crate::drawing::dml_color))
                });
                if let Some(s) = self.series.last_mut() {
                    s.exact = Some(color);
                }
            }
            0x1009 if self.within(DATA_FORMAT) => {
                c.skip(8)?;
                self.no_marker |= c.u16()? == 0;
            }
            0x100C if self.within(DATA_FORMAT) => self.labels |= c.u16()? & 1 != 0,
            0x105D if self.within(SERIES) => {
                let smooth = c.u16()? & 1 != 0;
                if let Some(s) = self.series.last_mut() {
                    s.series.smooth |= smooth;
                }
            }
            0x1041 => self.secondary = c.u16()? == 1,
            CHART_FORMAT => self.groups.push(Group { kind: None, secondary: self.secondary }),
            AXIS => self.axis = c.u16()?,
            // The value axis (1) and its major gridlines (1).
            0x1021 if self.within(AXIS) && self.axis == 1 => self.gridlines |= c.u16()? == 1,
            0x1015 => {
                let (x, y, dx, dy) = (c.u32()?, c.u32()?, c.u32()?, c.u32()?);
                let mid = |at: u32, size: u32| at.saturating_add(size / 2);
                self.legend = match c.u8()? {
                    0 => LegendPos::Bottom,
                    2 => LegendPos::Top,
                    4 => LegendPos::Left,
                    // Placed by its coordinates.
                    7 if mid(x, dx) < CHART_UNITS / 4 => LegendPos::Left,
                    7 if mid(x, dx) <= CHART_UNITS / 4 * 3 && mid(y, dy) < CHART_UNITS / 2 => LegendPos::Top,
                    7 if mid(x, dx) <= CHART_UNITS / 4 * 3 => LegendPos::Bottom,
                    _ => LegendPos::Right,
                };
            }
            0x1017..=0x101B | 0x103E | 0x1040 if self.within(CHART_FORMAT) => {
                let kind = group_kind(rec.id, &mut c)?;
                if let Some(g) = self.groups.last_mut() {
                    g.kind = Some(kind);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn finish(self) -> Option<Chart> {
        let combo = self.groups.len() > 1;
        let refine = |kind: ChartKind| match kind {
            ChartKind::LineMarkers if self.no_marker => ChartKind::Line,
            ChartKind::ScatterLines if self.no_line => ChartKind::Scatter,
            k => k,
        };
        // Excel 2007 and later write the exact look of every series; in an older chart an
        // automatic series takes its colour from the palette by its place.
        let exact = self.series.iter().any(|s| s.exact.is_some());
        let mut series = vec![];
        for (i, s) in self.series.into_iter().filter(|s| !s.child).enumerate() {
            let Some(group) = self.groups.get(s.group) else { continue };
            let Some(kind) = group.kind.filter(|_| !s.series.values.is_empty()) else { continue };
            let lines = matches!(kind, ChartKind::LineMarkers | ChartKind::LineStacked | ChartKind::ScatterLines | ChartKind::Radar);
            let place = (i % 8) as u32;
            let classic = || match (lines, s.line, s.fill) {
                (true, line, _) => line.unwrap_or_else(|| self.look.color(32 + place)),
                (false, _, fill) => fill.unwrap_or_else(|| self.look.color(24 + place)),
            };
            let pie = matches!(kind, ChartKind::Pie | ChartKind::Doughnut);
            series.push(Series {
                color: if exact {
                    s.exact.flatten()
                } else if pie {
                    None
                } else {
                    Some(classic())
                },
                kind: (combo && s.group > 0).then(|| refine(kind)),
                secondary: s.group > 0 && group.secondary,
                ..s.series
            });
        }
        let first = self.groups.first()?.kind?;
        if series.is_empty() {
            return None;
        }
        let [title, y_title, x_title] = self.titles;
        Some(Chart {
            id: 0,
            kind: if combo { ChartKind::Combo } else { refine(first) },
            anchor: Anchor::default(),
            title,
            series,
            legend: self.legend,
            data_labels: self.labels,
            gridlines: self.gridlines,
            style: 2,
            x_title,
            y_title,
            source: None,
            by_rows: false,
            pivot: None,
            plain: true,
        })
    }
}

fn group_kind(id: u16, c: &mut Cursor<'_, '_>) -> Result<ChartKind, IoError> {
    Ok(match id {
        0x1017 => {
            c.skip(4)?;
            let flags = c.u16()?;
            match (flags & 1 != 0, flags & 2 != 0, flags & 4 != 0) {
                (false, false, _) => ChartKind::ColumnClustered,
                (false, true, false) => ChartKind::ColumnStacked,
                (false, true, true) => ChartKind::ColumnStacked100,
                (true, false, _) => ChartKind::BarClustered,
                (true, true, false) => ChartKind::BarStacked,
                (true, true, true) => ChartKind::BarStacked100,
            }
        }
        0x1018 => {
            if c.u16()? & 1 != 0 {
                ChartKind::LineStacked
            } else {
                ChartKind::LineMarkers
            }
        }
        0x1019 => {
            c.skip(2)?;
            if c.u16()? > 0 { ChartKind::Doughnut } else { ChartKind::Pie }
        }
        0x101A => {
            if c.u16()? & 1 != 0 {
                ChartKind::AreaStacked
            } else {
                ChartKind::Area
            }
        }
        0x101B => {
            c.skip(4)?;
            if c.u16()? & 1 != 0 { ChartKind::Bubble } else { ChartKind::ScatterLines }
        }
        _ => ChartKind::Radar,
    })
}
