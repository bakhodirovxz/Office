//! Original ODS packages assembled in Rust, not files from another spreadsheet application.

use gridcraft_core::{CellRef, RangeRef, Value};

use super::make_zip;
use crate::{Format, IoError, read_ods, read_xlsx, sniff, write_xlsx};

const MIME: &[u8] = b"application/vnd.oasis.opendocument.spreadsheet";
const MANIFEST: &[u8] = br#"<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0"><manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/></manifest:manifest>"#;

fn content(tables: &str) -> String {
    format!(
        r#"<?xml version="1.0"?><office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:of="urn:oasis:names:tc:opendocument:xmlns:of:1.2"><office:body><office:spreadsheet>{tables}</office:spreadsheet></office:body></office:document-content>"#
    )
}
fn ods(tables: &str) -> Vec<u8> {
    make_zip(&[("mimetype", MIME), ("META-INF/manifest.xml", MANIFEST), ("content.xml", content(tables).as_bytes())])
}
fn row(cells: &str) -> Vec<u8> {
    ods(&format!(r#"<table:table table:name="Data"><table:table-row>{cells}</table:table-row></table:table>"#))
}
fn text(s: &str) -> Value {
    Value::Text(s.into())
}

/// A start tag with thousands of `xmlns:` declarations is refused instead of allocated
/// (RUSTSEC-2026-0195: the resolver kept a binding per declaration, with no cap).
#[test]
fn ods_namespace_declaration_bomb_is_rejected() {
    let bomb = |n: usize| -> String { (0..n).map(|i| format!(" xmlns:p{i}=\"urn:p{i}\"")).collect() };
    let doc = |decls: &str| {
        format!(
            r#"<?xml version="1.0"?><office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"{decls}><office:body><office:spreadsheet><table:table table:name="Data"><table:table-row><table:table-cell office:value-type="float" office:value="1"><text:p>1</text:p></table:table-cell></table:table-row></table:table></office:spreadsheet></office:body></office:document-content>"#
        )
    };
    let build = |decls: &str| make_zip(&[("mimetype", MIME), ("META-INF/manifest.xml", MANIFEST), ("content.xml", doc(decls).as_bytes())]);
    let ok = read_ods(&build(&bomb(8)));
    assert!(ok.is_ok(), "a handful of namespaces still reads: {:?}", ok.err());
    assert!(read_ods(&build(&bomb(10_000))).is_err(), "a tag with thousands of declarations is refused");
}

#[test]
fn ods_typed_values_and_formulas_survive_xlsx() {
    let bytes = row(r#"
        <table:table-cell office:value-type="float" office:value="42.5"/>
        <table:table-cell office:value-type="boolean" office:boolean-value="true"/>
        <table:table-cell office:value-type="percentage" office:value="0.25"/>
        <table:table-cell office:value-type="currency" office:currency="USD" office:value="19.99"/>
        <table:table-cell office:value-type="string" office:string-value="literal =1+1"/>
        <table:table-cell table:formula="of:=A1*2" office:value-type="float" office:value="85"><text:p>85</text:p></table:table-cell>
        <table:table-cell table:formula="of:=1/0" office:value-type="string"><text:p>#DIV/0!</text:p></table:table-cell>
        <table:table-cell table:formula="of:=ORG.LIBREOFFICE.UNKNOWN()"/>
        <table:table-cell office:value-type="float" office:value="NaN"><text:p>unavailable</text:p></table:table-cell>
        <table:table-cell office:value-type="boolean" office:boolean-value="0"/>
    "#);
    let (wb, report) = read_ods(&bytes).unwrap();
    assert!(report.warnings.iter().any(|w| w.contains("unsupported or missing")));
    let expected = [
        Value::Number(42.5),
        Value::Bool(true),
        Value::Number(0.25),
        Value::Number(19.99),
        text("literal =1+1"),
        Value::Number(85.0),
        text("#DIV/0!"),
        text("[Unavailable ODS formula result]"),
        text("unavailable"),
        Value::Bool(false),
    ];
    for (c, value) in expected.iter().enumerate() {
        assert_eq!(&wb.sheets[0].value(CellRef::new(0, c as u32)), value);
    }
    let formula = |c| wb.sheets[0].cell(CellRef::new(0, c)).unwrap().formula.as_ref().map(|f| f.text().into_owned());
    assert_eq!([4, 5, 6, 7].map(formula), [None, Some("A1*2".to_string()), Some("1/0".to_string()), None]);
    let (reopened, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    for (c, value) in expected.iter().enumerate() {
        assert_eq!(&reopened.sheets[0].value(CellRef::new(0, c as u32)), value);
    }
}

#[test]
fn ods_ordered_text_preserves_paragraphs_runs_entities_spaces_tabs_and_breaks() {
    let bytes = row(
        r#"<table:table-cell office:value-type="string"><text:p>one <text:span>two &amp; three</text:span> four<text:s text:c="3"/><text:a>five</text:a><text:tab/>six<text:line-break/>seven&#33;<![CDATA[<eight>]]></text:p><text:p>nine</text:p><office:annotation><text:p>not cell text</text:p></office:annotation></table:table-cell>"#,
    );
    let (wb, _) = read_ods(&bytes).unwrap();
    assert_eq!(wb.sheets[0].value(CellRef::new(0, 0)), text("one two & three four   five\tsix\nseven!<eight>\nnine"));
    let bytes = row(r#"<table:table-cell office:value-type="string"><text:p>  one
        <text:span> two  </text:span>  three <text:s text:c="0"/>four<text:s text:c="2"/>  </text:p><text:p><text:s/>  five  </text:p></table:table-cell>"#);
    assert_eq!(read_ods(&bytes).unwrap().0.sheets[0].value(CellRef::new(0, 0)), text("one two three four  \n  five"));
}

#[test]
fn ods_repeats_merges_sheet_names_and_empty_tail_remain_sparse() {
    let bytes = ods(r#"
      <table:table table:name="First &amp; Second">
        <table:table-header-rows><table:table-row><table:table-cell table:number-columns-spanned="2" table:number-rows-spanned="2" office:value-type="string"><text:p>merged</text:p></table:table-cell><table:covered-table-cell office:value-type="float" office:value="99"/></table:table-row></table:table-header-rows>
        <table:table-row><table:covered-table-cell table:number-columns-repeated="2"/></table:table-row>
        <table:table-row-group><table:table-row table:number-rows-repeated="2"><table:table-cell table:number-columns-repeated="3" office:value-type="float" office:value="7"/></table:table-row></table:table-row-group>
        <table:table-row table:number-rows-repeated="1048572"><table:table-cell table:number-columns-repeated="16384"/></table:table-row>
      </table:table>
      <table:table table:name="Another"><table:table-row><table:table-cell office:value-type="string" office:string-value="second sheet"/></table:table-row></table:table>
    "#);
    let (wb, _) = read_ods(&bytes).unwrap();
    assert_eq!(wb.sheets.len(), 2);
    assert_eq!(wb.sheets[0].name, "First & Second");
    assert_eq!(wb.sheets[0].cells.len(), 8);
    assert_eq!(wb.sheets[0].value(CellRef::new(0, 1)), Value::Number(99.0));
    assert_eq!(wb.sheets[0].merges, vec![RangeRef::new(CellRef::new(0, 0), CellRef::new(1, 1))]);
    assert_eq!(wb.sheets[0].value(CellRef::new(3, 2)), Value::Number(7.0));
    assert_eq!(wb.sheets[1].value(CellRef::new(0, 0)), text("second sheet"));
}

#[test]
fn ods_dates_and_durations_use_formats_and_unsupported_values_stay_text() {
    let bytes = row(r#"
        <table:table-cell office:value-type="date" office:date-value="1900-02-28"/>
        <table:table-cell office:value-type="date" office:date-value="2026-10-07T18:30:00.125"/>
        <table:table-cell office:value-type="time" office:time-value="P1DT2H3M4.5S"/>
        <table:table-cell office:value-type="time" office:time-value="-PT2H"/>
        <table:table-cell office:value-type="date" office:date-value="1900-02-29"/>
        <table:table-cell office:value-type="date" office:date-value="2026-10-07T18:00:00Z"/>
        <table:table-cell office:value-type="time" office:time-value="P1M"/>
        <table:table-cell office:value-type="time" office:time-value="PT2M1H"/>
    "#);
    let (wb, report) = read_ods(&bytes).unwrap();
    let s = &wb.sheets[0];
    assert_eq!(s.value(CellRef::new(0, 0)), Value::Number(59.0));
    assert_eq!(s.value(CellRef::new(0, 1)), Value::Number(46302.0 + 66600.125 / 86400.0));
    assert_eq!(s.value(CellRef::new(0, 2)), Value::Number(1.0 + 7384.5 / 86400.0));
    assert_eq!(s.value(CellRef::new(0, 3)), Value::Number(-2.0 / 24.0));
    for (c, value) in [(4, "1900-02-29"), (5, "2026-10-07T18:00:00Z"), (6, "P1M"), (7, "PT2M1H")] {
        assert_eq!(s.value(CellRef::new(0, c)), text(value));
    }
    assert_eq!(wb.styles.get(s.cell(CellRef::new(0, 0)).unwrap().style).num_fmt.0.as_ref(), "yyyy-mm-dd");
    assert_eq!(wb.styles.get(s.cell(CellRef::new(0, 2)).unwrap().style).num_fmt.0.as_ref(), "[h]:mm:ss.000");
    assert_eq!(report.warnings.len(), 2);
}

#[test]
fn ods_namespaces_are_resolved_not_inferred_from_prefix_or_local_name() {
    let xml = content(r#"<table:table table:name="Actual"><table:table-row><table:table-cell office:value-type="float" office:value="9"/></table:table-row></table:table>"#)
        .replace("<office:", "<o:").replace("</office:", "</o:").replace(" office:", " o:").replace("xmlns:office=", "xmlns:o=")
        .replace("<table:", "<t:").replace("</table:", "</t:").replace(" table:", " t:").replace("xmlns:table=", "xmlns:t=");
    let bytes = make_zip(&[("mimetype", MIME), ("content.xml", xml.as_bytes())]);
    assert_eq!(read_ods(&bytes).unwrap().0.sheets[0].value(CellRef::new(0, 0)), Value::Number(9.0));
    let spoofed = xml.replace("urn:oasis:names:tc:opendocument:xmlns:table:1.0", "wrong-namespace");
    assert!(read_ods(&make_zip(&[("mimetype", MIME), ("content.xml", spoofed.as_bytes())])).is_err());
    let bytes =
        row(r#"<table:table-cell xmlns:fake="wrong-namespace" fake:value-type="float" fake:value="123"><text:p>kept</text:p></table:table-cell>"#);
    assert_eq!(read_ods(&bytes).unwrap().0.sheets[0].value(CellRef::new(0, 0)), text("kept"));
}

#[test]
fn ods_rejects_bad_packages_encryption_and_truncated_xml() {
    assert!(read_ods(b"not zip").is_err());
    let xml = content(r#"<table:table table:name="Data"/>"#);
    for mime in [b"application/zip".as_slice(), b"application/vnd.oasis.opendocument.spreadsheet "] {
        assert!(read_ods(&make_zip(&[("mimetype", mime), ("content.xml", xml.as_bytes())])).is_err());
    }
    let encrypted =
        br#"<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0"><manifest:encryption-data/></manifest:manifest>"#;
    assert!(
        read_ods(&make_zip(&[("mimetype", MIME), ("META-INF/manifest.xml", encrypted), ("content.xml", xml.as_bytes())]))
            .unwrap_err()
            .to_string()
            .contains("encrypted")
    );
    for bad in [
        xml.trim_end_matches("</office:document-content>").to_owned(),
        xml.replace("</office:spreadsheet>", "</office:wrong>"),
        "<root/>".to_owned(),
        format!("{xml}{xml}"),
    ] {
        assert!(read_ods(&make_zip(&[("mimetype", MIME), ("content.xml", bad.as_bytes())])).is_err(), "{bad}");
    }
    let deep = content(&format!("{}{}", "<x>".repeat(300), "</x>".repeat(300)));
    assert!(read_ods(&make_zip(&[("mimetype", MIME), ("content.xml", deep.as_bytes())])).is_err());
}

#[test]
fn ods_expansion_bounds_stop_small_repeat_bombs() {
    for cells in [
        r#"<table:table-cell table:number-columns-repeated="4294967296"/>"#,
        r#"<table:table-cell table:number-columns-repeated="4294967295" office:value-type="float" office:value="1"/>"#,
        r#"<table:table-cell table:number-columns-repeated="0"/>"#,
        r#"<table:table-cell table:number-columns-repeated="16384"/><table:table-cell office:value-type="float" office:value="1"/>"#,
        r#"<table:table-cell table:number-columns-repeated="16384"/><table:table-cell table:number-columns-spanned="2"/>"#,
        r#"<table:table-cell table:number-columns-repeated="16384" table:number-columns-spanned="2" office:value-type="float" office:value="1"/>"#,
        r#"<table:table-cell office:value-type="string"><text:p><text:s text:c="4294967295"/></text:p></table:table-cell>"#,
    ] {
        assert!(read_ods(&row(cells)).is_err(), "{cells}");
    }
    let cells = ods(
        r#"<table:table table:name="Data"><table:table-row table:number-rows-repeated="1048576"><table:table-cell office:value-type="float" office:value="1"/></table:table-row></table:table>"#,
    );
    assert!(matches!(read_ods(&cells), Err(IoError::TooLarge(_))));
    let text = format!(
        r#"<table:table table:name="Data"><table:table-row table:number-rows-repeated="100000"><table:table-cell office:value-type="string" office:string-value="{}"/></table:table-row></table:table>"#,
        "x".repeat(1024)
    );
    assert!(matches!(read_ods(&ods(&text)), Err(IoError::TooLarge(_))));
}

#[test]
fn ods_sniff_requires_exact_bounded_mimetype() {
    assert_eq!(sniff(&row("")), Format::Ods);
    assert_eq!(sniff(&make_zip(&[("mimetype", b"application/zip")])), Format::Xlsx);
    assert_eq!(sniff(&make_zip(&[("elsewhere", MIME)])), Format::Xlsx);
    assert_eq!(sniff(&make_zip(&[("mimetype", &vec![b'x'; 1_000_000])])), Format::Xlsx);
    assert_eq!(sniff(b"a,b\n1,2"), Format::Csv);
}

#[test]
fn ods_invalid_sheet_names_are_made_safe_for_xlsx() {
    let long = "A".repeat(50);
    let bytes = ods(&format!(
        r#"<table:table table:name="{long}"/><table:table table:name="{long}"/><table:table table:name="'History'"/><table:table table:name="[]:*?"/>"#
    ));
    let (wb, report) = read_ods(&bytes).unwrap();
    for (i, sheet) in wb.sheets.iter().enumerate() {
        assert!(wb.check_sheet_name(&sheet.name, Some(i)).is_ok());
    }
    assert!(report.warnings.iter().any(|w| w.contains("sheet names")));
    assert_eq!(read_xlsx(&write_xlsx(&wb).unwrap()).unwrap().0.sheets.len(), 4);
}

#[test]
fn ods_extension_error_cache_never_imports_its_placeholder_zero() {
    let bytes = row(
        r#"<table:table-cell xmlns:calcext="urn:org:documentfoundation:names:experimental:calc:xmlns:calcext:1.0" calcext:value-type="error" office:value-type="float" office:value="0" table:formula="of:=1/0"><text:p>#DIV/0!</text:p></table:table-cell>"#,
    );
    let (wb, report) = read_ods(&bytes).unwrap();
    let cell = wb.sheets[0].cell(CellRef::new(0, 0)).unwrap();
    assert_ne!(cell.value, Value::Number(0.0));
    assert_eq!(cell.formula.as_ref().unwrap().text(), "1/0");
    assert_eq!(report.warnings.len(), 1);
}

#[test]
fn ods_blank_repeats_past_the_sheet_edge_are_clipped() {
    // Writers with larger sheets pad to their own edge; blank padding past ours carries no data.
    let bytes = ods(r#"<table:table table:name="Data">
        <table:table-row><table:table-cell office:value-type="float" office:value="1"/><table:table-cell table:number-columns-repeated="4294967295"/><table:table-cell/></table:table-row>
        <table:table-row table:number-rows-repeated="16777215"><table:table-cell table:number-columns-repeated="16777216"/></table:table-row>
        <table:table-row table:number-rows-repeated="5"><table:table-cell/></table:table-row>
      </table:table>"#);
    let (wb, _) = read_ods(&bytes).unwrap();
    assert_eq!(wb.sheets[0].cells.len(), 1);
    assert_eq!(wb.sheets[0].value(CellRef::new(0, 0)), Value::Number(1.0));
    // Data after the clipped edge is still an error, never silently dropped.
    let late = ods(
        r#"<table:table table:name="Data"><table:table-row table:number-rows-repeated="1048576"><table:table-cell/></table:table-row><table:table-row><table:table-cell office:value-type="float" office:value="1"/></table:table-row></table:table>"#,
    );
    assert!(matches!(read_ods(&late), Err(IoError::TooLarge(_))));
}

const NS: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" xmlns:number="urn:oasis:names:tc:opendocument:xmlns:datastyle:1.0" xmlns:calcext="urn:org:documentfoundation:names:experimental:calc:xmlns:calcext:1.0" xmlns:config="urn:oasis:names:tc:opendocument:xmlns:config:1.0""#;

fn styled(styles: &str, automatic: &str, tables: &str, settings: &str) -> Vec<u8> {
    let styles = format!("<office:document-styles {NS}>{styles}</office:document-styles>");
    let content = format!(
        "<office:document-content {NS}><office:automatic-styles>{automatic}</office:automatic-styles><office:body><office:spreadsheet>{tables}</office:spreadsheet></office:body></office:document-content>"
    );
    let settings = format!("<office:document-settings {NS}><office:settings>{settings}</office:settings></office:document-settings>");
    make_zip(&[("mimetype", MIME), ("styles.xml", styles.as_bytes()), ("content.xml", content.as_bytes()), ("settings.xml", settings.as_bytes())])
}

#[test]
fn ods_cell_styles_lines_and_number_formats_are_read() {
    use gridcraft_model::{BorderStyle, Color, HAlign, StyleId};
    let styles = r##"<office:styles>
      <number:number-style style:name="N0"><number:number number:min-integer-digits="1"/></number:number-style>
      <number:number-style style:name="P0"><number:number number:decimal-places="2" number:min-integer-digits="1" number:grouping="true"/></number:number-style>
      <number:number-style style:name="N1"><style:text-properties fo:color="#ff0000"/><number:text>-</number:text><number:number number:decimal-places="2" number:min-integer-digits="1" number:grouping="true"/><style:map style:condition="value()&gt;=0" style:apply-style-name="P0"/></number:number-style>
      <number:date-style style:name="N2"><number:day number:style="long"/><number:text>.</number:text><number:month number:style="long"/><number:text>.</number:text><number:year number:style="long"/></number:date-style>
      <number:time-style style:name="N3" number:truncate-on-overflow="false"><number:hours/><number:text>:</number:text><number:minutes number:style="long"/></number:time-style>
      <number:currency-style style:name="N4"><number:number number:decimal-places="0" number:min-integer-digits="1"/><number:text> soʻm</number:text></number:currency-style>
      <style:style style:name="Default" style:family="table-cell" style:data-style-name="N0"><style:text-properties style:font-name="Arial" fo:font-size="10pt"/></style:style>
      <style:style style:name="Head" style:family="table-cell" style:parent-style-name="Default"><style:text-properties fo:font-weight="bold"/></style:style></office:styles>"##.replace("\\u02bb", "\u{2bb}");
    let automatic = r##"
      <style:style style:name="co1" style:family="table-column"><style:table-column-properties style:column-width="1in"/></style:style>
      <style:style style:name="co2" style:family="table-column"><style:table-column-properties style:column-width="0.75in"/></style:style>
      <style:style style:name="ro1" style:family="table-row"><style:table-row-properties style:row-height="15pt" style:use-optimal-row-height="true"/></style:style>
      <style:style style:name="ro2" style:family="table-row"><style:table-row-properties style:row-height="30pt" style:use-optimal-row-height="false" fo:break-before="page"/></style:style>
      <style:style style:name="a" style:family="table-cell" style:parent-style-name="Head"><style:table-cell-properties fo:background-color="#ffff00" fo:border="0.06pt solid #000000" fo:border-top="2pt solid #ff0000" fo:wrap-option="wrap"/><style:paragraph-properties fo:text-align="center"/></style:style>
      <style:style style:name="n1" style:family="table-cell" style:parent-style-name="Default" style:data-style-name="N1"/>
      <style:style style:name="n2" style:family="table-cell" style:parent-style-name="Default" style:data-style-name="N2"/>
      <style:style style:name="n3" style:family="table-cell" style:parent-style-name="Default" style:data-style-name="N3"/>
      <style:style style:name="n4" style:family="table-cell" style:parent-style-name="Default" style:data-style-name="N4"/>"##;
    let tables = r#"<table:table table:name="S">
      <table:table-column table:style-name="co1" table:default-cell-style-name="n1"/><table:table-column table:style-name="co2" table:visibility="collapse"/><table:table-column table:style-name="co2" table:number-columns-repeated="16382"/>
      <table:table-header-rows><table:table-row table:style-name="ro1"><table:table-cell office:value-type="float" office:value="5"/><table:table-cell table:style-name="a"/><table:table-cell table:number-columns-repeated="16382"/></table:table-row></table:table-header-rows>
      <table:table-row table:style-name="ro2"><table:table-cell table:style-name="n2" office:value-type="date" office:date-value="2026-10-12"/><table:table-cell table:style-name="n3" office:value-type="time" office:time-value="PT30H"/><table:table-cell table:style-name="n4" office:value-type="float" office:value="7"/><table:table-cell office:value-type="percentage" office:value="0.5"/></table:table-row>
      <table:table-row table:style-name="ro1" table:number-rows-repeated="1048574"><table:table-cell table:number-columns-repeated="16384"/></table:table-row></table:table>"#;
    let (wb, report) = read_ods(&styled(&styles, automatic, tables, "")).unwrap();
    let s = &wb.sheets[0];
    let style = |r, c| wb.styles.get(s.cell(CellRef::new(r, c)).unwrap().style);
    let fmt = |r, c| style(r, c).num_fmt.0.to_string();
    assert_eq!((wb.styles.get(StyleId::DEFAULT).font.name.as_str(), wb.styles.get(StyleId::DEFAULT).font.size), ("Arial", 10.0));
    // The cell names no style: it has its column's.
    assert_eq!(fmt(0, 0), "#,##0.00;[Red]-#,##0.00");
    assert_eq!([fmt(1, 0), fmt(1, 1), fmt(1, 2), fmt(1, 3)], ["dd.mm.yyyy", "[h]:mm", "0\" so\u{2bb}m\"", "0.00%"]);
    // A blank cell is kept for its look; its bold comes from the parent style.
    let a = style(0, 1);
    assert!(a.font.bold && a.align.wrap && a.align.h == HAlign::Center && a.fill.fg == Color::Rgb(0xFFFF00));
    assert_eq!((a.borders.left.style, a.borders.top.style, a.borders.top.color), (BorderStyle::Thin, BorderStyle::Medium, Color::Rgb(0xFF0000)));
    assert_eq!(s.cells.len(), 6);
    assert_eq!((s.default_col_width, s.default_row_height), (72.0, 20.0));
    assert_eq!((s.cols.get(&0).unwrap().size, s.cols.get(&1).unwrap().hidden, s.cols.get(&2)), (Some(96.0), true, None));
    assert_eq!((s.rows.get(&0), s.rows.get(&1).unwrap().size, s.rows.get(&1).unwrap().custom), (None, Some(40.0), true));
    assert_eq!((s.print.title_rows, s.print.row_breaks.clone()), (Some((0, 0)), vec![1]));
    assert_eq!(report.warnings.len(), 1);
}

#[test]
fn ods_formulas_become_the_models_and_names_are_kept() {
    let tables = r#"<table:table table:name="My data"><table:table-row>
        <table:table-cell table:formula="of:=SUMIFS([$'My data'.$E$4:.$E$15];[.A1];&quot;;[x]&quot;)+[Other.B2]" office:value-type="float" office:value="1"/>
        <table:table-cell table:formula="of:=COM.MICROSOFT.CONCAT({1;2|3;4})" office:value-type="string" office:string-value="1234"/>
        <table:table-cell table:formula="of:=['file:///x.ods'#$S.A1]" office:value-type="float" office:value="9"/>
        <table:table-cell table:formula="of:=[.A1:.A2]*2" table:number-matrix-rows-spanned="2" table:number-matrix-columns-spanned="1" office:value-type="float" office:value="2"/>
        <table:table-cell table:formula="of:=[.#REF!]+1" office:value-type="float" office:value="0"/></table:table-row>
        <table:named-expressions><table:named-range table:name="Print_Area" table:cell-range-address="'My data'.$A$1:.$C$9" table:base-cell-address="'My data'.$A$1"/><table:named-range table:name="Near" table:cell-range-address="Other.$A$1:Other.$B$2" table:base-cell-address="Other.$A$1"/></table:named-expressions></table:table>
      <table:table table:name="Other"/><table:named-expressions><table:named-expression table:name="Rate" table:expression="of:=[.B3]*2" table:base-cell-address="Other.$A$3"/></table:named-expressions>
      <table:database-ranges><table:database-range table:name="d" table:target-range-address="Other.A1:Other.C5" table:display-filter-buttons="true"/></table:database-ranges>"#;
    let (wb, report) = read_ods(&styled("", "", tables, "")).unwrap();
    let s = &wb.sheets[0];
    let formula = |c| s.cell(CellRef::new(0, c)).unwrap().formula.clone();
    let text_of = |c| formula(c).map(|f| f.text().into_owned());
    assert_eq!(text_of(0).as_deref(), Some("SUMIFS('My data'!$E$4:$E$15,A1,\";[x]\")+Other!B2"));
    assert_eq!(text_of(1).as_deref(), Some("CONCAT({1,2;3,4})"));
    // Another document: the value stays.
    assert_eq!((text_of(2), s.value(CellRef::new(0, 2))), (None, Value::Number(9.0)));
    assert_eq!(formula(3).unwrap().array(), RangeRef::parse("D1:D2"));
    assert_eq!(text_of(4).as_deref(), Some("#REF!+1"));
    assert_eq!(s.print.print_area, RangeRef::parse("A1:C9"));
    let names: Vec<_> = wb.names.iter().map(|n| (n.name.as_str(), n.scope, n.formula.as_str())).collect();
    assert_eq!(names, [("Near", Some(0), "Other!$A$1:$B$2"), ("Rate", None, "B1*2")]);
    assert_eq!(wb.sheets[1].autofilter.as_ref().map(|f| f.range), RangeRef::parse("A1:C5"));
    assert!(report.warnings.iter().any(|w| w.contains("no counterpart")));
}

#[test]
fn ods_conditions_page_setup_and_view_are_read() {
    use gridcraft_model::{CfOperator, CfRule, Color, Orientation, Visibility};
    let styles = r##"<office:styles><style:style style:name="Default" style:family="table-cell"/><style:style style:name="bad" style:family="table-cell" style:parent-style-name="Default"><style:table-cell-properties fo:background-color="#ffcccc"/></style:style></office:styles>
      <office:automatic-styles><style:page-layout style:name="pm"><style:page-layout-properties fo:page-width="29.7cm" fo:page-height="21cm" style:print-orientation="landscape" fo:margin-top="0.5in" fo:margin-left="1in" style:scale-to-X="1" style:table-centering="horizontal" style:print="grid objects"/><style:header-style><style:header-footer-properties fo:min-height="0.25in" fo:margin-bottom="0.1in"/></style:header-style></style:page-layout></office:automatic-styles>
      <office:master-styles><style:master-page style:name="mp" style:page-layout-name="pm"><style:header><style:region-left><text:p>R&amp;D</text:p></style:region-left><style:region-right><text:p>Page <text:page-number>1</text:page-number> of <text:page-count>9</text:page-count></text:p></style:region-right></style:header><style:footer/></style:master-page></office:master-styles>"##;
    let automatic = r#"<style:style style:name="ta" style:family="table" style:master-page-name="mp"/><style:style style:name="th" style:family="table"><style:table-properties table:display="false"/></style:style>
      <style:style style:name="c" style:family="table-cell" style:parent-style-name="Default"><style:map style:condition="of:cell-content()&gt;6000" style:apply-style-name="bad"/><style:map style:condition="cell-content-is-between(1,SUM([.B1:.B2]))" style:apply-style-name="bad" style:base-cell-address="A.A1"/></style:style>"#;
    let row = r#"<table:table-row><table:table-cell table:style-name="c" office:value-type="float" office:value="1"/><table:table-cell/><table:table-cell table:style-name="c"/></table:table-row>"#;
    let tables = format!(
        r#"<table:table table:name="A" table:style-name="ta">{row}{row}</table:table><table:table table:name="B" table:style-name="th"><calcext:conditional-formats><calcext:conditional-format calcext:target-range-address="B.B2:B.B9"><calcext:condition calcext:apply-style-name="bad" calcext:value="formula-is([.A1]&gt;0)" calcext:base-cell-address="B.B1"/><calcext:condition calcext:apply-style-name="bad" calcext:value="duplicate" calcext:base-cell-address="B.B1"/></calcext:conditional-format></calcext:conditional-formats></table:table>"#
    );
    let item = |n: &str, v: &str| format!(r#"<config:config-item config:name="{n}">{v}</config:config-item>"#);
    let settings = format!(
        r#"<config:config-item-set config:name="ooo:view-settings"><config:config-item-map-indexed config:name="Views"><config:config-item-map-entry><config:config-item-map-named config:name="Tables"><config:config-item-map-entry config:name="A">{}{}{}{}</config:config-item-map-entry></config:config-item-map-named></config:config-item-map-entry></config:config-item-map-indexed></config:config-item-set>"#,
        item("VerticalSplitMode", "2"),
        item("VerticalSplitPosition", "3"),
        item("ZoomValue", "150"),
        item("ShowGrid", "false")
    );
    let (wb, report) = read_ods(&styled(styles, automatic, &tables, &settings)).unwrap();
    let (a, b) = (&wb.sheets[0], &wb.sheets[1]);
    assert_eq!(a.cond_formats.len(), 2);
    assert_eq!(a.cond_formats[0].ranges, [RangeRef::parse("A1:A2").unwrap(), RangeRef::parse("C1:C2").unwrap()]);
    assert!(
        matches!(&a.cond_formats[0].rule, CfRule::CellIs { op: CfOperator::Greater, a, b: None, style } if a == "6000" && style.fill.fg == Color::Rgb(0xFFCCCC))
    );
    assert!(matches!(&a.cond_formats[1].rule, CfRule::CellIs { op: CfOperator::Between, a, b: Some(b), .. } if a == "1" && b == "SUM(B1:B2)"));
    // Written for B1, the first cell is B2.
    assert_eq!(b.cond_formats.len(), 1);
    assert!(matches!(&b.cond_formats[0].rule, CfRule::Expression { formula, .. } if formula == "A2>0"));
    assert!(report.warnings.iter().any(|w| w.contains("conditional formats")));
    let p = &a.print;
    assert_eq!((p.paper.as_str(), p.orientation, p.fit_to), ("A4", Orientation::Landscape, Some((1, 0))));
    assert_eq!((p.margins[0], p.margins[2], p.margins[4]), (1.0, 0.85, 0.5));
    assert_eq!((p.header.as_str(), p.footer.as_str()), ("&LR&&D&RPage &P of &N", ""));
    assert!(p.center_h && !p.center_v && p.gridlines && !p.headings);
    assert_eq!((a.freeze, a.zoom, a.show_gridlines, b.visibility), (Some((3, 0)), 150, false, Visibility::Hidden));
}

#[test]
fn ods_charts_and_pictures_are_read() {
    use gridcraft_model::{ChartKind, Color, LegendPos};
    const DRAW: &str = r#"xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:chart="urn:oasis:names:tc:opendocument:xmlns:chart:1.0""#;
    let png = b"\x89PNG\r\n\x1a\nrest";
    let chart = format!(
        r##"<office:document-content {NS} {DRAW}><office:automatic-styles><style:style style:name="p" style:family="chart"><style:chart-properties chart:vertical="true" chart:stacked="true"/></style:style><style:style style:name="s" style:family="chart"><style:chart-properties chart:data-label-number="value"/><style:graphic-properties draw:fill="solid" draw:fill-color="#4472c4"/></style:style></office:automatic-styles><office:body><office:chart><chart:chart chart:class="chart:bar"><chart:title><text:p>By <text:span>month</text:span></text:p></chart:title><chart:legend chart:legend-position="top"/><chart:plot-area chart:style-name="p"><chart:axis chart:dimension="x"><chart:title><text:p>M</text:p></chart:title><chart:categories table:cell-range-address="'My data'.A2:'My data'.A5"/></chart:axis><chart:axis chart:dimension="y"><chart:grid chart:class="major"/></chart:axis><chart:series chart:style-name="s" chart:label-cell-address="'My data'.$B$1" chart:values-cell-range-address="'My data'.$B$2:.$B$5"/><chart:series chart:values-cell-range-address="local-table.C2:.C5"/></chart:plot-area></chart:chart></office:chart></office:body></office:document-content>"##
    );
    let frame = |x: &str, inner: &str| {
        format!(r#"<draw:frame {DRAW} draw:name="N" svg:x="{x}" svg:y="0.25in" svg:width="2in" svg:height="1in">{inner}</draw:frame>"#)
    };
    let tables = format!(
        r#"<table:table table:name="My data"><table:shapes>{}</table:shapes><table:table-row/><table:table-row><table:table-cell/><table:table-cell office:value-type="float" office:value="4">{}</table:table-cell><table:table-cell>{}</table:table-cell></table:table-row></table:table>"#,
        frame("1in", r#"<draw:image xlink:href="Pictures/a.png"/>"#),
        frame("0.125in", r#"<draw:object xlink:href="./Object 1"/><draw:image xlink:href="./ObjectReplacements/Object 1"/>"#),
        frame("0in", r#"<draw:image xlink:href="Pictures/a.svm"/>"#)
    );
    let bytes = make_zip(&[
        ("mimetype", MIME),
        ("content.xml", content(&tables).as_bytes()),
        ("Object 1/content.xml", chart.as_bytes()),
        ("Pictures/a.png", png),
        ("Pictures/a.svm", b"VCLMTF"),
    ]);
    let (wb, report) = read_ods(&bytes).unwrap();
    let s = &wb.sheets[0];
    assert_eq!((s.charts.len(), s.images.len()), (1, 1));
    let c = &s.charts[0];
    assert_eq!((c.kind, c.legend, c.gridlines, c.data_labels), (ChartKind::BarStacked, LegendPos::Top, true, true));
    assert_eq!((c.title.as_deref(), c.x_title.as_deref(), c.y_title.as_deref()), (Some("By month"), Some("M"), None));
    assert_eq!((c.anchor.cell, c.anchor.dx, c.anchor.dy, c.anchor.width), (CellRef::new(1, 1), 12.0, 24.0, 192.0));
    assert_eq!(c.series.len(), 1);
    let series = &c.series[0];
    assert_eq!((series.name.as_deref(), series.values.as_str()), (Some("'My data'!$B$1"), "'My data'!$B$2:$B$5"));
    assert_eq!((series.categories.as_deref(), series.color), (Some("'My data'!$A$2:$A$5"), Some(Color::Rgb(0x4472C4))));
    // From the sheet's corner: one inch is 96 px, the second column starts at 64.
    let i = &s.images[0];
    assert_eq!((i.anchor.cell, i.anchor.dx, i.anchor.dy), (CellRef::new(1, 1), 32.0, 4.0));
    assert_eq!((i.data.as_slice(), i.mime.as_str()), (png.as_slice(), "image/png"));
    assert_ne!(i.id, c.id);
    assert!(report.warnings.iter().any(|w| w.contains("not imported")));
}
