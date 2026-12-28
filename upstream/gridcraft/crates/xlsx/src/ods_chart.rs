//! A chart object of an ODS file (ODF 1.3 part 3, section 11) as the model's chart.

use std::collections::HashMap;

use gridcraft_core::col_to_letters;
use gridcraft_model::{Anchor, Chart, ChartKind, Color, LegendPos, Series};

use crate::ods_look::address;
use crate::xml::{El, parse};

const MAX_SERIES: usize = 4096;

/// Reads the `content.xml` of a chart object. `None` when it shows no series from cells in a
/// chart type the model has.
pub(crate) fn chart(part: &[u8]) -> Option<Chart> {
    let root = parse(part).ok()?;
    let styles = Styles(root.child("automatic-styles")?.kids("style").filter_map(|s| Some((s.attr("name")?, s))).collect());
    let chart = root.path(&["body", "chart", "chart"])?;
    let plot = chart.child("plot-area")?;
    let whole = [plot, chart];
    let class = chart.attr("class")?;
    let kind = kind(class, &styles, plot.child("series"), whole)?;

    let mut series = vec![];
    let mut combo = false;
    // The x values of a scatter chart are given once, with the first series that has them.
    let mut domains: Vec<String> = vec![];
    let categories = plot.kids("axis").find_map(|a| a.child("categories")).and_then(|c| cells(c.attr("cell-range-address")?));
    for s in plot.kids("series").take(MAX_SERIES) {
        let Some(values) = s.attr("values-cell-range-address").and_then(cells) else { continue };
        let own: Vec<String> = s.kids("domain").filter_map(|d| cells(d.attr("cell-range-address")?)).collect();
        if !own.is_empty() {
            domains = own;
        }
        let differs = s.attr("class").is_some_and(|c| c != class);
        let secondary = s.attr("attached-axis").is_some_and(|a| a.starts_with("secondary"));
        combo |= differs || secondary;
        let shown = if differs { self::kind(s.attr("class")?, &styles, Some(s), whole)? } else { kind };
        let lines = matches!(
            shown,
            ChartKind::Line | ChartKind::LineMarkers | ChartKind::LineStacked | ChartKind::Scatter | ChartKind::ScatterLines | ChartKind::Radar
        );
        let look = |key: &str| styles.get(&[s], "graphic-properties", key);
        let color = if lines { look("stroke-color") } else { look("fill-color").filter(|_| look("fill") != Some("none")) };
        // A bubble series gives its sizes as the values, then its y and its x.
        let (values, x, bubble_sizes) = match (shown, domains.as_slice()) {
            (ChartKind::Bubble, [y, x, ..]) => (y.clone(), Some(x.clone()), Some(values)),
            (ChartKind::Scatter | ChartKind::ScatterLines, [x, ..]) => (values, Some(x.clone()), None),
            _ => (values, categories.clone(), None),
        };
        series.push(Series {
            name: s.attr("label-cell-address").and_then(cells),
            categories: x,
            values,
            bubble_sizes,
            // The points of a pie have colours of their own.
            color: color.filter(|_| !matches!(shown, ChartKind::Pie | ChartKind::Doughnut)).and_then(Color::from_hex),
            kind: differs.then_some(shown),
            secondary,
            smooth: styles.get(&[s, plot, chart], "chart-properties", "interpolation").is_some_and(|i| i != "none"),
            ..Series::default()
        });
    }
    if series.is_empty() {
        return None;
    }
    let axis = |name: &str| plot.kids("axis").find(move |a| a.attr("dimension") == Some(name));
    let title = |el: Option<&El>| el.and_then(|e| e.child("title")).map(text).filter(|t| !t.is_empty());
    let first = plot.child("series").unwrap_or(plot);
    Some(Chart {
        id: 0,
        kind: if combo { ChartKind::Combo } else { kind },
        anchor: Anchor::default(),
        title: title(Some(chart)),
        series,
        legend: chart.child("legend").map_or(LegendPos::None, |l| match l.attr("legend-position").unwrap_or("end") {
            "bottom" => LegendPos::Bottom,
            "top" => LegendPos::Top,
            "start" | "top-start" | "bottom-start" => LegendPos::Left,
            _ => LegendPos::Right,
        }),
        data_labels: styles.get(&[first, plot, chart], "chart-properties", "data-label-number").is_some_and(|l| l != "none"),
        gridlines: axis("y").is_some_and(|a| a.kids("grid").any(|g| g.attr("class") != Some("minor"))),
        style: 2,
        x_title: title(axis("x")),
        y_title: title(axis("y")),
        source: None,
        by_rows: false,
        pivot: None,
        plain: false,
    })
}

struct Styles<'a>(HashMap<&'a str, &'a El>);

impl<'a> Styles<'a> {
    /// A property from the first of the elements whose style has it.
    fn get(&self, elements: &[&El], group: &str, key: &str) -> Option<&'a str> {
        elements.iter().find_map(|e| self.0.get(e.attr("style-name")?)?.child(group)?.attr(key))
    }
}

fn kind(class: &str, styles: &Styles<'_>, series: Option<&El>, [plot, chart]: [&El; 2]) -> Option<ChartKind> {
    let series = series.unwrap_or(plot);
    let on = |key: &str| styles.get(&[plot, chart, series], "chart-properties", key) == Some("true");
    let own = |group: &str, key: &str| styles.get(&[series, plot, chart], group, key);
    let (stacked, percentage) = (on("stacked"), on("percentage"));
    Some(match class.rsplit(':').next()? {
        "bar" => match (on("vertical"), stacked, percentage) {
            (false, _, true) => ChartKind::ColumnStacked100,
            (false, true, _) => ChartKind::ColumnStacked,
            (false, false, _) => ChartKind::ColumnClustered,
            (true, _, true) => ChartKind::BarStacked100,
            (true, true, _) => ChartKind::BarStacked,
            (true, false, _) => ChartKind::BarClustered,
        },
        "line" if stacked || percentage => ChartKind::LineStacked,
        "line" if own("chart-properties", "symbol-type").is_none_or(|t| t == "none") => ChartKind::Line,
        "line" => ChartKind::LineMarkers,
        "area" if stacked || percentage => ChartKind::AreaStacked,
        "area" => ChartKind::Area,
        "circle" => ChartKind::Pie,
        "ring" => ChartKind::Doughnut,
        "scatter" if own("graphic-properties", "stroke") == Some("none") => ChartKind::Scatter,
        "scatter" => ChartKind::ScatterLines,
        "bubble" => ChartKind::Bubble,
        "radar" | "filled-radar" => ChartKind::Radar,
        _ => return None,
    })
}

/// A cell range as the absolute reference a series keeps.
fn cells(text: &str) -> Option<String> {
    let (sheet, r) = address(text)?;
    // The chart's own table, not cells of a sheet.
    let sheet = sheet.filter(|s| s != "local-table")?;
    let cell = |row: u32, col: u32| format!("${}${}", col_to_letters(col), row + 1);
    let mut out = format!("{}!{}", gridcraft_formula::quote_sheet(&sheet), cell(r.start.row, r.start.col));
    if r.start != r.end {
        out.push(':');
        out.push_str(&cell(r.end.row, r.end.col));
    }
    Some(out)
}

fn text(el: &El) -> String {
    let lines: Vec<String> = el
        .kids("p")
        .map(|p| {
            let mut s = p.text.clone();
            p.children.iter().for_each(|c| s.push_str(&c.text));
            s
        })
        .collect();
    lines.join("\n")
}
