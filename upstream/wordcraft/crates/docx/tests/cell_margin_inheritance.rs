//! Original partial-cell-margin fixture (ECMA-376 §17.4.69).
use std::io::{Cursor, Read, Write};

fn fixture() -> Vec<u8> {
    let document = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:tbl><w:tblPr><w:tblCellMar><w:top w:w="55" w:type="dxa"/><w:left w:w="45" w:type="dxa"/><w:bottom w:w="55" w:type="dxa"/><w:right w:w="55" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tblGrid><w:gridCol w:w="4320"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcMar><w:left w:w="0" w:type="dxa"/></w:tcMar></w:tcPr><w:p><w:r><w:t>Point</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:body></w:document>"#;
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("word/document.xml", zip::write::SimpleFileOptions::default()).unwrap();
    zip.write_all(document.as_bytes()).unwrap();
    zip.finish().unwrap().into_inner()
}

#[test]
fn partial_margin_stays_partial() {
    let doc = wordcraft_docx::read(&fixture()).unwrap();
    let table = doc.body[0].as_table().unwrap();
    assert_eq!(table.rows[0].cells[0].props.margins, None, "a left-only margin is not a complete override");
    assert_eq!(table.rows[0].cells[0].props.resolved_margins([6.0, 7.0, 8.0, 9.0]), [6.0, 0.0, 8.0, 9.0]);
    let bytes = wordcraft_docx::write(&doc).unwrap();
    let reopened = wordcraft_docx::read(&bytes).unwrap();
    let cell = &reopened.body[0].as_table().unwrap().rows[0].cells[0];
    assert_eq!(cell.props.resolved_margins([6.0, 7.0, 8.0, 9.0]), [6.0, 0.0, 8.0, 9.0]);
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut xml = String::new();
    zip.by_name("word/document.xml").unwrap().read_to_string(&mut xml).unwrap();
    let margins = xml.split("<w:tcMar>").nth(1).unwrap().split("</w:tcMar>").next().unwrap();
    assert!(margins.contains("<w:left w:w=\"0\""));
    assert!(!margins.contains("<w:top"));
    assert!(!margins.contains("<w:bottom"));
    assert!(!margins.contains("<w:right"));
}

/// Word takes its own 108 twips only from the default table style: a table whose style is not based
/// on that one, or one in a file without it, has no cell margins.
#[test]
fn margins_nothing_names_come_from_the_default_table_style() {
    let margins = |styles: &str, table: &str| {
        let w = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
        let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/"#;
        let parts = [
            ("_rels/.rels", format!(r#"{rels}officeDocument" Target="word/document.xml"/></Relationships>"#)),
            ("word/_rels/document.xml.rels", format!(r#"{rels}styles" Target="styles.xml"/></Relationships>"#)),
            ("word/styles.xml", format!("<w:styles {w}>{styles}</w:styles>")),
            (
                "word/document.xml",
                format!(
                    r#"<w:document {w}><w:body><w:tbl><w:tblPr>{table}</w:tblPr><w:tblGrid><w:gridCol w:w="4320"/></w:tblGrid><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl><w:p/></w:body></w:document>"#
                ),
            ),
        ];
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, xml) in parts {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(xml.as_bytes()).unwrap();
        }
        let doc = wordcraft_docx::read(&zip.finish().unwrap().into_inner()).unwrap();
        doc.body[0].as_table().unwrap().props.cell_margins
    };
    let normal = r#"<w:style w:type="table" w:default="1" w:styleId="a1"><w:name w:val="Normal Table"/></w:style>"#;
    let own = r#"<w:style w:type="table" w:styleId="T"><w:name w:val="T"/></w:style>"#;
    let based = r#"<w:style w:type="table" w:styleId="T"><w:name w:val="T"/><w:basedOn w:val="a1"/></w:style>"#;
    let styled = r#"<w:tblStyle w:val="T"/>"#;
    let left = r#"<w:tblCellMar><w:left w:w="40" w:type="dxa"/></w:tblCellMar>"#;
    assert_eq!(margins(normal, ""), None);
    assert_eq!(margins(&format!("{normal}{based}"), styled), None);
    assert_eq!(margins("", ""), Some([0.0; 4]));
    assert_eq!(margins(&format!("{normal}{own}"), styled), Some([0.0; 4]));
    // The Table Grid of files we wrote ourselves, without the style it is based on.
    let ours = r#"<w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:uiPriority w:val="59"/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/></w:style>"#;
    assert_eq!(margins(ours, r#"<w:tblStyle w:val="TableGrid"/>"#), None);
    assert_eq!(margins(normal, left), Some([0.0, 2.0, 0.0, 5.4]));
    assert_eq!(margins("", left), Some([0.0, 2.0, 0.0, 0.0]));
}

/// A file without a styles part has no default table style either, and its tables no margins.
#[test]
fn a_file_without_styles_has_no_cell_margins() {
    let doc = wordcraft_docx::read(&fixture()).unwrap();
    assert!(doc.styles.table_style("TableNormal").is_none());
    let bare = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="4320"/></w:tblGrid><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl><w:p/></w:body></w:document>"#;
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file("word/document.xml", zip::write::SimpleFileOptions::default()).unwrap();
    zip.write_all(bare.as_bytes()).unwrap();
    let doc = wordcraft_docx::read(&zip.finish().unwrap().into_inner()).unwrap();
    assert_eq!(doc.body[0].as_table().unwrap().props.cell_margins, Some([0.0; 4]));
    let again = wordcraft_docx::read(&wordcraft_docx::write(&doc).unwrap()).unwrap();
    assert_eq!(again.body[0].as_table().unwrap().props.cell_margins, Some([0.0; 4]));
}
