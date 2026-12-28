//! Original BIFF12 records and ZIP packages assembled in Rust from the public format schema.
use gridcraft_core::{CellError, CellRef, DateSystem, RangeRef, Value};
use gridcraft_model::Visibility;

use super::make_zip;
use crate::{Format, read_xlsb, read_xlsx, sniff, write_xlsx};

const ROOT: &str = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="book" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="records/book.bin"/></Relationships>"#;
const RELS: &str = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="one" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="../data/one.bin"/><Relationship Id="two" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="../data/two.bin"/><Relationship Id="strings" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="../text/strings.bin"/></Relationships>"#;
const TYPES: &str = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Override PartName="/records/book.bin" ContentType="application/vnd.ms-excel.sheet.binary.macroEnabled.main"/><Override PartName="/data/one.bin" ContentType="application/vnd.ms-excel.worksheet"/><Override PartName="/data/two.bin" ContentType="application/vnd.ms-excel.worksheet"/><Override PartName="/text/strings.bin" ContentType="application/vnd.ms-excel.sharedStrings"/></Types>"#;

fn record(id: u16, bytes: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    if id < 128 {
        out.push(id as u8);
    } else {
        out.extend([(id as u8 & 0x7f) | 0x80, (id >> 7) as u8]);
    }
    let mut len = bytes.len();
    loop {
        let byte = (len & 0x7f) as u8;
        len >>= 7;
        out.push(if len == 0 { byte } else { byte | 0x80 });
        if len == 0 {
            break;
        }
    }
    out.extend(bytes);
    out
}
fn wide(text: &str) -> Vec<u8> {
    let units: Vec<_> = text.encode_utf16().collect();
    let mut out = (units.len() as u32).to_le_bytes().to_vec();
    for unit in units {
        out.extend(unit.to_le_bytes());
    }
    out
}
fn rich(text: &str, extras: bool) -> Vec<u8> {
    let mut out = vec![if extras { 3 } else { 0 }];
    out.extend(wide(text));
    if extras {
        out.extend(1u32.to_le_bytes());
        out.extend([0, 0, 0, 0]); // One original formatting run.
        out.extend(wide("sound"));
        out.extend(1u32.to_le_bytes());
        out.extend([0, 0, 0, 0, 1, 0, 0, 0, 0, 0]); // One ten-byte phonetic run.
    }
    out
}
fn row(r: u32) -> Vec<u8> {
    let mut out = r.to_le_bytes().to_vec();
    out.extend([0; 13]);
    record(0, &out)
}
fn cell(id: u16, col: u32, value: &[u8]) -> Vec<u8> {
    let mut data = col.to_le_bytes().to_vec();
    data.extend([0; 4]);
    data.extend(value);
    if (8..=11).contains(&id) {
        data.extend([0; 2]); // Formula flags.
        data.extend(3u32.to_le_bytes());
        data.extend([0x1e, 1, 0]); // PtgInt(1); its result is not the saved one, so the two can be told apart.
        data.extend(0u32.to_le_bytes());
    }
    record(id, &data)
}
fn worksheet(data: &[u8], tail: &[u8]) -> Vec<u8> {
    let mut out = record(129, &[]);
    out.extend(record(148, &[0xff; 16])); // A bogus dimension must never allocate a dense grid.
    out.extend(record(145, &[]));
    out.extend(data);
    out.extend(record(146, &[]));
    out.extend(tail);
    out.extend(record(130, &[]));
    out
}
fn book(date1904: bool) -> Vec<u8> {
    let mut out = record(131, &[]);
    let mut props = u32::from(date1904).to_le_bytes().to_vec();
    props.extend(0u32.to_le_bytes());
    props.extend(wide(""));
    out.extend(record(153, &props));
    out.extend(record(143, &[]));
    for (id, rel, name, state) in [(1u32, "one", "Data", 0u32), (2, "two", "Hidden", 1)] {
        let mut data = state.to_le_bytes().to_vec();
        data.extend(id.to_le_bytes());
        data.extend(wide(rel));
        data.extend(wide(name));
        out.extend(record(156, &data));
    }
    out.extend(record(144, &[]));
    out.extend(record(132, &[]));
    out
}
fn sst() -> Vec<u8> {
    let mut out = record(159, &[1, 0, 0, 0, 1, 0, 0, 0]);
    out.extend(record(19, &rich("shared 🦀 café", true)));
    out.extend(record(160, &[]));
    out
}
fn package(book: &[u8], sheet: &[u8], strings: &[u8], roots: &str, rels: &str, types: &str) -> Vec<u8> {
    make_zip(&[
        ("[Content_Types].xml", types.as_bytes()),
        ("_rels/.rels", roots.as_bytes()),
        ("records/book.bin", book),
        ("records/_rels/book.bin.rels", rels.as_bytes()),
        ("data/one.bin", sheet),
        ("data/two.bin", &worksheet(&[], &[])),
        ("text/strings.bin", strings),
    ])
}
fn file(sheet: &[u8]) -> Vec<u8> {
    package(&book(false), sheet, &sst(), ROOT, RELS, TYPES)
}
fn text(s: &str) -> Value {
    Value::Text(s.into())
}

#[test]
fn xlsb_scalar_caches_rk_unicode_visibility_and_epochs_survive_xlsx_save() {
    let mut data = row(2);
    let real_rk = (3.5f64.to_bits() >> 32) as u32;
    let encoded = [
        cell(1, 0, &[]),
        cell(2, 1, &((-123i32 << 2) | 2).to_le_bytes()),
        cell(2, 2, &((123i32 << 2) | 3).to_le_bytes()),
        cell(2, 3, &real_rk.to_le_bytes()),
        cell(2, 4, &(real_rk | 1).to_le_bytes()),
        cell(3, 5, &[0x17]),
        cell(4, 6, &[1]),
        cell(5, 7, &123.5f64.to_le_bytes()),
        cell(6, 8, &wide("inline λ")),
        cell(7, 9, &0u32.to_le_bytes()),
        cell(8, 10, &wide("cached text")),
        cell(9, 11, &2.0f64.to_le_bytes()),
        cell(10, 12, &[0]),
        cell(11, 13, &[7]),
        cell(62, 14, &rich("rich text", true)),
    ];
    for cell in encoded {
        data.extend(cell);
    }
    let mut merge = vec![];
    for n in [5u32, 6, 0, 1] {
        merge.extend(n.to_le_bytes());
    }
    let sheet = worksheet(&data, &record(176, &merge));
    let expected = [
        Value::Empty,
        Value::Number(-123.0),
        Value::Number(1.23),
        Value::Number(3.5),
        Value::Number(0.035),
        Value::Error(CellError::Ref),
        Value::Bool(true),
        Value::Number(123.5),
        text("inline λ"),
        text("shared 🦀 café"),
        text("cached text"),
        Value::Number(2.0),
        Value::Bool(false),
        Value::Error(CellError::Div0),
        text("rich text"),
    ];
    for epoch in [false, true] {
        let bytes = package(&book(epoch), &sheet, &sst(), ROOT, RELS, TYPES);
        assert_eq!(sniff(&bytes), Format::Xlsb);
        let (wb, report) = read_xlsb(&bytes).unwrap();
        assert_eq!(wb.date_system, if epoch { DateSystem::D1904 } else { DateSystem::D1900 });
        assert_eq!(wb.sheets.len(), 2);
        assert_eq!(wb.sheets[1].visibility, Visibility::Hidden);
        assert_eq!(wb.sheets[0].cells.len(), 14);
        assert_eq!(wb.sheets[0].merges, vec![RangeRef::new(CellRef::new(5, 0), CellRef::new(6, 1))]);
        assert!(report.warnings.iter().any(|w| w.contains("XLSB saving is not supported")));
        for (col, expected) in expected.iter().enumerate() {
            assert_eq!(&wb.sheets[0].value(CellRef::new(2, col as u32)), expected);
        }
        for (pos, c) in wb.sheets[0].cells.iter() {
            let formula = c.formula.as_ref().map(|f| f.text().into_owned());
            assert_eq!(formula.as_deref(), (10..=13).contains(&pos.col).then_some("1"), "{pos:?}");
        }
        let (roundtrip, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
        assert_eq!(roundtrip.date_system, wb.date_system);
        for (col, expected) in expected.iter().enumerate() {
            assert_eq!(&roundtrip.sheets[0].value(CellRef::new(2, col as u32)), expected);
        }
    }
}

#[test]
fn xlsb_extension_blocks_are_skipped_with_strict_boundaries_and_record_framing() {
    let mut data = row(0);
    data.extend(cell(5, 0, &1.0f64.to_le_bytes()));
    data.extend(record(35, &[0; 4]));
    data.extend(record(37, &[1, 0, 0, 0, 0, 0]));
    data.extend(cell(5, 1, &99.0f64.to_le_bytes()));
    data.extend(record(130, &[])); // Looks like EndSheet, but is inside an ignored extension.
    data.extend(record(38, &[]));
    data.extend(record(36, &[]));
    data.extend([0xe8, 0x87, 0x80, 0x80, 0x80, 0x80]); // ID1000: ignored high second-ID/fourth-length bits.
    data.extend(cell(5, 1, &2.0f64.to_le_bytes()));
    let (wb, report) = read_xlsb(&file(&worksheet(&data, &[]))).unwrap();
    assert_eq!(wb.sheets[0].cells.len(), 2);
    assert_eq!(wb.sheets[0].value(CellRef::new(0, 1)), Value::Number(2.0));
    assert!(report.warnings.iter().any(|w| w.contains("blocks were skipped")));
    for bad in [
        vec![0x81],
        vec![0x81, 0],
        vec![1, 0x80],
        vec![1, 10, 0],
        record(36, &[]),
        [record(35, &[0; 4]), record(38, &[])].concat(),
        record(35, &[0; 4]),
        record(37, &[0, 0]),
    ] {
        assert!(read_xlsb(&file(&worksheet(&bad, &[]))).is_err(), "{bad:?}");
    }
    let nested = record(35, &[0; 4]).repeat(65);
    assert!(read_xlsb(&file(&worksheet(&nested, &[]))).unwrap_err().to_string().contains("nested too deeply"));
    let mut missing_end = worksheet(&[], &[]);
    missing_end.truncate(missing_end.len() - record(130, &[]).len());
    assert!(read_xlsb(&file(&missing_end)).is_err());
}

#[test]
fn xlsb_bad_values_strings_and_coordinates_fail_without_silent_data_loss() {
    let malformed = [
        cell(4, 0, &[2]),
        cell(3, 0, &[0xff]),
        cell(5, 0, &f64::INFINITY.to_le_bytes()),
        cell(2, 0, &0x7ff00000u32.to_le_bytes()),
        cell(7, 0, &1u32.to_le_bytes()),
        cell(6, 0, &[1, 0, 0, 0, 0, 0xd8]),
        cell(6, 0, &u32::MAX.to_le_bytes()),
        cell(5, 16384, &1.0f64.to_le_bytes()),
        cell(5, 0, &[0; 3]),
        cell(62, 0, &[1, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff]),
    ];
    for bad in malformed {
        assert!(read_xlsb(&file(&worksheet(&[row(0), bad].concat(), &[]))).is_err());
    }
    assert!(read_xlsb(&file(&worksheet(&cell(5, 0, &1.0f64.to_le_bytes()), &[]))).is_err());
    assert!(read_xlsb(&file(&worksheet(&row(1048576), &[]))).is_err());
    let repeated = [row(0), cell(5, 0, &1.0f64.to_le_bytes()), cell(5, 0, &2.0f64.to_le_bytes())].concat();
    assert!(read_xlsb(&file(&worksheet(&repeated, &[]))).is_err());
    let mut formula_payload = [0u8; 18].to_vec(); // Cell header + f64 cache + flags, but no parsed-formula structure.
    assert!(read_xlsb(&file(&worksheet(&[row(0), record(9, &formula_payload)].concat(), &[]))).is_err());
    formula_payload.extend(0u32.to_le_bytes()); // Invalid zero token count.
    assert!(read_xlsb(&file(&worksheet(&[row(0), record(9, &formula_payload)].concat(), &[]))).is_err());
    let bad_sst = [record(159, &[1, 0, 0, 0, 2, 0, 0, 0]), record(160, &[])].concat();
    assert!(read_xlsb(&package(&book(false), &worksheet(&[], &[]), &bad_sst, ROOT, RELS, TYPES)).is_err());
}

#[test]
fn xlsb_requires_internal_typed_relationships_and_sniffs_only_root_workbook() {
    let sheet = worksheet(&[], &[]);
    for (roots, rels, types) in [
        (ROOT.replace("officeDocument\"", "wrong\""), RELS.to_owned(), TYPES.to_owned()),
        (ROOT.replace("Target=", "TargetMode=\"External\" Target="), RELS.to_owned(), TYPES.to_owned()),
        (ROOT.to_owned(), RELS.replace("Target=\"../data/one.bin\"", "Target=\"missing.bin\""), TYPES.to_owned()),
        (
            ROOT.to_owned(),
            RELS.replace("Target=\"../data/one.bin\"", "TargetMode=\"External\" Target=\"https://example.com/data.bin\""),
            TYPES.to_owned(),
        ),
        (
            ROOT.to_owned(),
            RELS.replace("Target=\"../text/strings.bin\"", "TargetMode=\"External\" Target=\"https://example.com/strings.bin\""),
            TYPES.to_owned(),
        ),
        (ROOT.to_owned(), RELS.to_owned(), TYPES.replace("application/vnd.ms-excel.worksheet", "application/xml")),
        (ROOT.to_owned(), RELS.trim_end_matches("</Relationships>").to_owned(), TYPES.to_owned()),
        (ROOT.to_owned(), RELS.to_owned(), TYPES.replace("http://schemas.openxmlformats.org/package/2006/content-types", "wrong")),
    ] {
        assert!(read_xlsb(&package(&book(false), &sheet, &sst(), &roots, &rels, &types)).is_err());
    }
    let chartsheet = RELS.replace(
        "Id=\"two\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet",
        "Id=\"two\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/chartsheet",
    );
    let (wb, report) = read_xlsb(&package(&book(false), &sheet, &sst(), ROOT, &chartsheet, TYPES)).unwrap();
    assert_eq!(wb.sheets.len(), 1);
    assert!(report.warnings.iter().any(|w| w.contains("non-worksheet")));
    // An unrelated binary part must not change the format of an XML workbook package.
    let xml_book = TYPES.replace(
        "/records/book.bin\" ContentType=\"application/vnd.ms-excel.sheet.binary.macroEnabled.main",
        "/elsewhere.bin\" ContentType=\"application/vnd.ms-excel.sheet.binary.macroEnabled.main",
    );
    assert_eq!(sniff(&package(&book(false), &sheet, &sst(), ROOT, RELS, &xml_book)), Format::Xlsx);
    let spec_type = TYPES.replace("application/vnd.ms-excel.sheet.binary.macroEnabled.main", "application/vnd.ms-excel.main");
    assert_eq!(sniff(&package(&book(false), &sheet, &sst(), ROOT, RELS, &spec_type)), Format::Xlsb);
    assert!(read_xlsb(&package(&book(false), &sheet, &sst(), ROOT, RELS, &spec_type)).is_ok());
}

#[test]
fn xlsb_declared_counts_and_decoded_text_are_bounded() {
    let bad_sst = record(159, &[0xff; 8]);
    assert!(read_xlsb(&package(&book(false), &worksheet(&[], &[]), &bad_sst, ROOT, RELS, TYPES)).is_err());
    let mut count_mismatch = record(159, &[1, 0, 0, 0, 1, 0, 0, 0]);
    count_mismatch.extend(record(160, &[]));
    assert!(read_xlsb(&package(&book(false), &worksheet(&[], &[]), &count_mismatch, ROOT, RELS, TYPES)).is_err());
    let mut data = row(0);
    let text = wide(&"x".repeat(32767));
    for col in 0..2050 {
        data.extend(cell(6, col, &text));
    }
    assert!(read_xlsb(&file(&worksheet(&data, &[]))).unwrap_err().to_string().contains("64 MiB"));
}

#[test]
fn xlsb_phonetic_runs_use_documented_size_and_tolerate_padding() {
    // [MS-XLSB] 2.5.103: a PhRun is 10 bytes. Phonetic data is not imported, so
    // padding after the documented runs (e.g. 12-byte runs) is ignored, while
    // a run shorter than documented is still rejected.
    let phonetic = |runs: u32, bytes: usize| {
        let mut out = vec![2];
        out.extend(wide("ruby"));
        out.extend(wide("ルビ"));
        out.extend(runs.to_le_bytes());
        out.extend(vec![0; bytes]);
        out
    };
    for padded in [phonetic(1, 10), phonetic(1, 12), phonetic(2, 24)] {
        let (wb, _) = read_xlsb(&file(&worksheet(&[row(0), cell(62, 0, &padded)].concat(), &[]))).unwrap();
        assert_eq!(wb.sheets[0].value(CellRef::new(0, 0)), text("ruby"));
    }
    assert!(read_xlsb(&file(&worksheet(&[row(0), cell(62, 0, &phonetic(2, 12))].concat(), &[]))).is_err());
}

/// Bytes written as hex, spaces ignored. The records below have the layout Excel 2019 writes.
fn hx(s: &str) -> Vec<u8> {
    let digits: Vec<u32> = s.chars().filter_map(|c| c.to_digit(16)).collect();
    digits.chunks(2).map(|d| (d[0] * 16 + d[1]) as u8).collect()
}
/// A formula cell with a number for its saved result: value, flags, tokens, extra data.
fn formula(col: u32, result: f64, rgce: &str, rgcb: &str) -> Vec<u8> {
    record(9, &[&col.to_le_bytes()[..], &[0; 4], &result.to_le_bytes(), &[0; 2], &parsed(rgce, rgcb)].concat())
}
fn parsed(rgce: &str, rgcb: &str) -> Vec<u8> {
    let (rgce, rgcb) = (hx(rgce), hx(rgcb));
    [&(rgce.len() as u32).to_le_bytes()[..], &rgce, &(rgcb.len() as u32).to_le_bytes(), &rgcb].concat()
}
fn range(r0: u32, r1: u32, c0: u32, c1: u32) -> Vec<u8> {
    [r0, r1, c0, c1].iter().flat_map(|n| n.to_le_bytes()).collect()
}

/// A package with styles, a comments part and a table beside the usual parts.
fn full_package(book: &[u8], sheet: &[u8], styles: &[u8], comments: &[u8], table: &[u8]) -> Vec<u8> {
    let office = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let rels = RELS
        .replace("</Relationships>", &format!("<Relationship Id=\"st\" Type=\"{office}/styles\" Target=\"../data/styles.bin\"/></Relationships>"));
    let sheet_rels = format!(
        "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"c\" Type=\"{office}/comments\" Target=\"comments.bin\"/><Relationship Id=\"t\" Type=\"{office}/table\" Target=\"table.bin\"/><Relationship Id=\"l\" Type=\"{office}/hyperlink\" Target=\"https://example.com/\" TargetMode=\"External\"/><Relationship Id=\"p\" Type=\"{office}/printerSettings\" Target=\"printer.bin\"/></Relationships>"
    );
    make_zip(&[
        ("[Content_Types].xml", TYPES.as_bytes()),
        ("_rels/.rels", ROOT.as_bytes()),
        ("records/book.bin", book),
        ("records/_rels/book.bin.rels", rels.as_bytes()),
        ("data/one.bin", sheet),
        ("data/_rels/one.bin.rels", sheet_rels.as_bytes()),
        ("data/two.bin", &worksheet(&[], &[])),
        ("data/styles.bin", styles),
        ("data/comments.bin", comments),
        ("data/table.bin", table),
        ("data/printer.bin", b"not a part we keep"),
        ("text/strings.bin", &sst()),
    ])
}

fn excel_like() -> Vec<u8> {
    let color = "05 ff 0000 ff0000 ff"; // Red.
    // The name of a newer function, a name of the second sheet and one of the workbook.
    let name = |flags: u32, scope: u32, name: &str, f: &[u8]| {
        record(39, &[&flags.to_le_bytes()[..], &[0], &scope.to_le_bytes(), &wide(name), f, &[0xff; 4]].concat())
    };
    let tail = [
        record(357, &[]),
        record(362, &hx("02000000 00000000 00000000 00000000 00000000 01000000 01000000")),
        name(0x0002_000b, u32::MAX, "_xlfn.IFS", &parsed("1c1d", "")),
        name(0, 1, "Local", &parsed("3a 0100 01000000 0000", "")),
        name(0, u32::MAX, "Rate", &parsed("1e0700 1e6400 06", "")),
        name(0x20, 0, "Print_Area", &parsed("3b 0000 00000000 13000000 0000 0700", "")),
        record(157, &hx("35ea0200 00000000 32000000 7b14ae47e17a843f 0c000000 6e00")),
    ];
    let mut book = book(false);
    book.truncate(book.len() - record(132, &[]).len());
    book.extend(tail.concat());
    book.extend(record(132, &[]));

    let styles = [
        record(278, &[]),
        record(615, &hx("01000000")),
        record(44, &[&hx("a600")[..], &wide("0.0\" m\"")].concat()),
        record(616, &[]),
        record(611, &hx("02000000")),
        record(43, &[&hx("dc00 0000 9001 0000 00 02 00 00 0701000000000000 02")[..], &wide("Calibri")].concat()),
        record(43, &[&hx(&format!("1801 0a00 bc02 0000 02 02 00 00 {color} 00"))[..], &wide("Arial")].concat()),
        record(612, &[]),
        record(603, &hx("02000000")),
        record(45, &hx(&format!("00000000 {0} {0} {1}", "0100000000000000", "00".repeat(48)))),
        record(45, &hx(&format!("01000000 {color} 0100000000000000 {}", "00".repeat(48)))),
        record(604, &[]),
        record(613, &hx("02000000")),
        record(46, &hx(&"00".repeat(51))),
        record(46, &hx(&format!("00 0200 {color} {}", "00".repeat(40)))),
        record(614, &[]),
        record(617, &hx("02000000")),
        record(47, &hx("0000 0000 0000 0000 0000 00 00 1010 0000")),
        // Centred, wrapped, unlocked, turned by 45 degrees.
        record(47, &hx("0000 a600 0100 0100 0100 2d 00 4a00 0000")),
        record(618, &[]),
        record(505, &hx("01000000")),
        // Yellow fill, bold, a number format of its own.
        record(507, &hx("0080 0000 0300 0200 0c00 05ff0000ffff00ff 1900 0600 bc02 2600 0800 0100 3000")),
        record(506, &[]),
        record(279, &[]),
    ]
    .concat();

    let shared = "01 00000000";
    let mut cells = row(0);
    cells.extend(formula(0, 7.0, shared, "00000000")); // A1:A2 share =$C1*2.
    cells.extend(record(427, &[range(0, 1, 0, 0), parsed("4c 00000000 0280 1e0200 05", "")].concat()));
    cells.extend(formula(1, 2.0, shared, "01000000")); // {=SUM({1,2})} in B1.
    let extra = "01000000 02000000 00 000000000000f03f 00 0000000000000040";
    cells.extend(record(426, &[range(0, 0, 1, 1), vec![0], parsed(&format!("60 {} 22 01 0400", "00".repeat(14)), extra)].concat()));
    cells.extend(formula(2, 0.0, "23 01000000 1d01 1e0500 42 03 ff00", "")); // =IFS(TRUE,5), called by name.
    cells.extend(formula(3, 0.0, "1819 0000 4106 01000000 0100 0100", "")); // =Tab[[#This Row],[Q]]
    cells.extend(formula(4, 0.0, "23 03000000 1e0000 41 e001", "")); // =IFERROR(Rate,0)
    cells.extend(formula(5, 0.0, "3a 0000 ffff0f00 ffff 25 00000000 ffff0f00 0000 0100 22 02 0400", "")); // The last cell and whole columns.
    cells.extend(formula(6, 4.0, "39 0900 01000000", "")); // A link that isn't there.
    // Row 2: 30 pt high by hand, level 1; a styled empty cell.
    cells.extend(record(0, &hx("01000000 00000000 5802 00 21 00 00000000")));
    cells.extend(formula(0, 8.0, shared, "00000000"));
    cells.extend(record(1, &hx("01000000 01000000")));

    let base = range(2, 11, 0, 0);
    let tail = [
        record(161, &range(0, 8, 0, 0)),
        record(163, &hx("00000000 0000")),
        record(172, &hx("01000000")),
        record(174, &hx("04 04 0000000000000840")),
        record(174, &[&hx("06 02 0000000000000000")[..], &wide("v*")].concat()),
        record(173, &[]),
        record(164, &[]),
        record(162, &[]),
        record(678, &[&hx("a0860100")[..], &[0; 64], &hx("02000000 0102 02000000 0304"), &wide("SHA-512")].concat()),
        record(535, &hx(&format!("0000 01000000 00000000 00000000 01000000 {} 01000000", "00000000".repeat(11)))),
        record(461, &[&hx("02000000 00000000 01000000")[..], &base].concat()),
        record(
            463,
            &[
                &hx("02000000 01000000 00000000 01000000 00000000 00000000 00000000 0200 01000000 00000000 00000000 ffffffff")[..],
                &parsed("4c 00000000 00c0 1e0100 0d", ""),
            ]
            .concat(),
        ),
        record(464, &[]),
        record(463, &hx("06000000 04000000 ffffffff 02000000 00000000 00000000 00000000 0000 00000000 00000000 00000000 ffffffff")),
        record(465, &hx("09000000 7c00")),
        record(471, &hx("04000000 0000000000003940 01000000 01000000 00000000")),
        record(466, &[]),
        record(464, &[]),
        record(462, &[]),
        record(
            64,
            &[
                &hx("83010c00 01000000")[..],
                &range(2, 4, 6, 6),
                &wide("No"),
                &hx("ffffffff ffffffff ffffffff"),
                &parsed("17 0500 61002c0062002c006300", ""),
                &parsed("", ""),
            ]
            .concat(),
        ),
        record(494, &[range(13, 13, 0, 0), wide("l"), wide(""), wide("Tip"), wide("")].concat()),
        record(477, &hx("1900")),
        record(476, &[0.5f64, 0.7, 0.75, 0.75, 0.3, 0.3].iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<_>>()),
        record(478, &hx("09000000 46000000 58020000 58020000 01000000 05000000 01000000 02000000 8300 ffffffff")),
        record(479, &[&hx("0e00")[..], &wide("&Codd"), &hx("ffffffff ffffffff ffffffff"), &wide("&Cfirst"), &hx("ffffffff")].concat()),
        record(392, &hx("01000000 01000000")),
        record(396, &hx("05000000 00000000 ff3f0000 01000000 00000000")),
        record(393, &[]),
        record(660, &hx("01000000")),
        record(661, &wide("t")),
        record(662, &[]),
    ]
    .concat();
    let head = [
        record(147, &hx(&format!("c90502 {color} ffffffff ffffffff 00000000"))),
        record(133, &[]),
        record(137, &hx("d803 00000000 00000000 00000000 40000000 5500 0000 0000 0000 00000000")),
        record(151, &hx("000000000000f03f 0000000000000040 02000000 01000000 00000000 01")),
        record(152, &hx("00000000 04000000 01000000 00000000 01000000 04000000 04000000 01000000 01000000")),
        record(138, &[]),
        record(134, &[]),
        record(485, &hx("ffffffff 0800 2c01 0000 0000")),
        record(60, &hx("01000000 02000000 000a0000 01000000 0301")),
    ]
    .concat();
    let mut sheet = worksheet(&cells, &tail);
    let at = record(129, &[]).len();
    sheet.splice(at..at, head);

    let comments = [
        record(628, &[]),
        record(632, &wide("Ann")),
        record(635, &[&0u32.to_le_bytes()[..], &range(13, 13, 1, 1), &[0; 16]].concat()),
        record(637, &rich("Ann:\nA note", false)),
        record(636, &[]),
        record(629, &[]),
    ]
    .concat();
    let column = |id: u32, name: &str| {
        record(347, &[&id.to_le_bytes()[..], &6u32.to_le_bytes(), &[0xff; 12], &[0; 4], &[0xff; 4], &wide(name), &[0xff; 16]].concat())
    };
    let table = [
        record(
            343,
            &[
                &range(0, 4, 0, 1)[..],
                &hx("00000000 01000000 01000000 01000000 00000000"),
                &[0xff; 24],
                &[0; 4],
                &wide("Tab"),
                &wide("Tab"),
                &[0xff; 16],
            ]
            .concat(),
        ),
        column(1, "Name"),
        record(348, &[]),
        column(2, "Q"),
        record(348, &[]),
        record(513, &[&hx("0400")[..], &wide("TableStyleMedium4")].concat()),
        record(344, &[]),
    ]
    .concat();
    full_package(&book, &sheet, &styles, &comments, &table)
}

#[test]
fn xlsb_formulas_names_and_tables_stay_live() {
    let (wb, report) = read_xlsb(&excel_like()).unwrap();
    let sheet = &wb.sheets[0];
    let f = |a1: &str| sheet.cell(CellRef::parse(a1).unwrap()).and_then(|c| c.formula.as_ref()).map(|f| f.text().into_owned());
    let expected = [
        ("A1", "$C1*2"),
        ("A2", "$C2*2"),
        ("B1", "SUM({1,2})"),
        ("C1", "IFS(TRUE,5)"),
        ("D1", "Tab[[#This Row],[Q]]"),
        ("E1", "IFERROR(Rate,0)"),
        ("F1", "SUM(Data!XFD1048576,$A:$B)"),
    ];
    for (cell, text) in expected {
        let text = gridcraft_formula::print(&gridcraft_formula::parse(text).unwrap());
        assert_eq!(f(cell), Some(text), "{cell}");
    }
    assert!(sheet.cell(CellRef::parse("B1").unwrap()).unwrap().formula.as_ref().unwrap().array().is_some());
    // A formula that can't be read keeps its saved result, and the report says so.
    assert_eq!((f("G1"), sheet.value(CellRef::new(0, 6))), (None, Value::Number(4.0)));
    assert!(report.warnings.iter().any(|w| w.contains("saved results were kept")));
    let names: Vec<_> = wb.names.iter().map(|n| (n.name.as_str(), n.scope, n.formula.as_str())).collect();
    assert_eq!(names, [("Local", Some(1), "Hidden!$A$2"), ("Rate", None, "7/100")]);
    assert_eq!(sheet.print.print_area.map(|r| r.a1()).as_deref(), Some("A1:H20"));
    assert_eq!((sheet.tables[0].name.as_str(), sheet.tables[0].columns.len(), sheet.tables[0].totals_row), ("Tab", 2, true));
    assert!(wb.calc.mode == gridcraft_model::CalcMode::Manual && wb.calc.iterative);
    // Everything is written out as .xlsx, the printer settings of the binary file aside.
    let (back, _) = read_xlsx(&write_xlsx(&wb).unwrap()).unwrap();
    assert_eq!(back.sheets[0].cell(CellRef::new(1, 0)).unwrap().formula.as_ref().unwrap().text(), "$C2*2");
}

#[test]
fn xlsb_look_and_settings_are_read() {
    use gridcraft_model::{BorderStyle, CfRule, Color, FilterCriterion, HAlign, Orientation, PasswordHash, Underline, ValidationKind};
    let (wb, _) = read_xlsb(&excel_like()).unwrap();
    let sheet = &wb.sheets[0];
    let red = Color::Rgb(0xFF0000);
    let s = wb.styles.get(sheet.cell(CellRef::new(1, 1)).unwrap().style);
    assert_eq!((s.font.name.as_str(), s.font.size, s.font.bold, s.font.italic, s.font.strike), ("Arial", 14.0, true, true, true));
    assert_eq!((s.font.underline, s.font.color, s.fill.fg), (Underline::Double, red, red));
    assert_eq!((s.borders.top.style, s.borders.top.color, s.borders.left.style), (BorderStyle::Medium, red, BorderStyle::None));
    assert_eq!((s.align.h, s.align.wrap, s.align.rotation, s.protection.locked), (HAlign::Center, true, 45, false));
    assert_eq!(s.num_fmt.as_str(), "0.0\" m\"");
    assert_eq!((sheet.tab_color, sheet.zoom, sheet.show_gridlines, sheet.freeze), (Some(red), 85, false, Some((2, 1))));
    assert_eq!(sheet.view_active, CellRef::new(4, 1));
    let row = sheet.rows.get(&1).unwrap();
    assert_eq!((row.size, row.custom, row.outline), (Some(40.0), true, 1));
    let col = sheet.cols.get(&1).unwrap();
    assert!(col.hidden && col.style.is_some() && col.outline == 1);
    assert!(
        matches!(&sheet.cond_formats[0].rule, CfRule::Expression { formula, style } if formula == "A3>1" && style.font.bold && style.fill.fg == Color::Rgb(0xFFFF00) && style.num_fmt.as_str() == "0")
    );
    assert!(
        matches!(&sheet.cond_formats[1].rule, CfRule::IconSet { set, reverse: true, show_value: true, thresholds } if set == "4ArrowsGray" && thresholds.len() == 1)
    );
    let v = &sheet.validations[0];
    assert_eq!((v.kind, v.f1.as_str(), v.ranges[0].a1().as_str()), (ValidationKind::List, "\"a,b,c\"", "G3:G5"));
    let filter = sheet.autofilter.as_ref().unwrap();
    assert!(
        matches!(&filter.criteria[..], [(0, FilterCriterion::Custom { a, b: Some(b), and: true })] if a == &(">".into(), "3".into()) && b == &("=".into(), "v*".into()))
    );
    let p = sheet.protection.as_ref().unwrap();
    assert!(p.format_cells && !p.format_rows && p.select_unlocked && !p.select_locked);
    assert!(
        matches!(&p.password, Some(PasswordHash::Iterated { algorithm, hash, salt, spin_count: 100_000 }) if algorithm == "SHA-512" && hash == "AQI=" && salt == "AwQ=")
    );
    let pr = &sheet.print;
    assert_eq!((pr.orientation, pr.scale, pr.paper.as_str(), pr.gridlines, pr.center_h), (Orientation::Landscape, 70, "A4", true, true));
    assert_eq!((pr.margins[0], pr.different_first, pr.first_header.as_str(), &pr.row_breaks[..]), (0.5, true, "&Cfirst", &[5][..]));
    let note = sheet.comments.get(&CellRef::new(13, 1)).unwrap();
    assert_eq!((note.author.as_str(), note.text.as_str()), ("Ann", "A note"));
    assert_eq!(sheet.hyperlinks.len(), 1);
}

#[test]
fn xlsb_damaged_look_records_never_stop_the_import() {
    // Every settings record cut short: the cells are still read.
    let ids =
        [147u16, 137, 151, 152, 485, 60, 461, 463, 471, 467, 465, 564, 64, 494, 477, 476, 478, 479, 396, 678, 535, 550, 661, 161, 163, 174, 170];
    for id in ids {
        for payload in [&[][..], &[0xff; 3], &[0xff; 40]] {
            let tail = [record(461, &hx("01000000 00000000 01000000 00000000 00000000 00000000 00000000")), record(id, payload)].concat();
            let data = [row(0), cell(5, 0, &1.0f64.to_le_bytes())].concat();
            let (wb, _) = read_xlsb(&file(&worksheet(&data, &tail))).unwrap_or_else(|e| panic!("{id}: {e}"));
            assert_eq!(wb.sheets[0].value(CellRef::new(0, 0)), Value::Number(1.0), "{id}");
        }
    }
}

#[test]
fn xlsb_with_random_damage_never_panics() {
    use std::io::Read as _;
    let bytes = excel_like();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&bytes[..])).unwrap();
    let mut parts: Vec<(String, Vec<u8>)> = vec![];
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).unwrap();
        let mut data = vec![];
        f.read_to_end(&mut data).unwrap();
        parts.push((f.name().unwrap().to_string(), data));
    }
    let bins: Vec<usize> = parts.iter().enumerate().filter(|(_, (n, _))| n.ends_with(".bin") && !n.contains("printer")).map(|(i, _)| i).collect();
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    let mut read = 0;
    for _ in 0..1500 {
        let mut damaged = parts.clone();
        for _ in 0..=next(3) {
            let part = &mut damaged[bins[next(bins.len())]].1;
            let at = next(part.len());
            part[at] = [0, 0xff, 0x80, next(256) as u8][next(4)];
        }
        let list: Vec<(&str, &[u8])> = damaged.iter().map(|(n, d)| (n.as_str(), d.as_slice())).collect();
        read += usize::from(read_xlsb(&make_zip(&list)).is_ok());
    }
    assert!(read > 300, "only {read} damaged files were still read");
}
