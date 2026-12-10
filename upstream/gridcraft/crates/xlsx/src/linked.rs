//! The cached values of linked workbooks (`xl/externalLinks/externalLinkN.xml`, `<externalBook>`), which formulas such as
//! `[1]Sheet1!A1` read as Excel reads them while the linked workbook is closed. The parts themselves are kept and written
//! back by `passthrough`; nothing here follows a link or opens the linked file.

use gridcraft_core::{CellError, CellRef, Value};
use gridcraft_model::{LinkedBook, LinkedName, LinkedSheet};

use crate::IoError;
use crate::package::Rel;
use crate::read::Ctx;
use crate::xml::{self, El};

/// One book per `<externalReference>`, in order (`[n]` is position n): a link that isn't a workbook link (DDE, OLE) or
/// whose part is missing is an empty book, so references into it are `#REF!`.
pub(crate) fn read(cx: &mut Ctx<'_>, wb_xml: &El, wb_rels: &[Rel]) -> Result<Vec<LinkedBook>, IoError> {
    let ids: Vec<Option<String>> = wb_xml
        .child("externalReferences")
        .map(|e| e.kids("externalReference").map(|x| x.attr("id").map(str::to_string)).collect())
        .unwrap_or_default();
    let mut books = Vec::with_capacity(ids.len());
    for id in ids {
        let part = id.and_then(|id| wb_rels.iter().find(|r| r.id == id && r.kind == "externalLink" && !r.external)).map(|r| r.target.clone());
        let x = match part {
            Some(p) => cx.optional_xml(&p)?,
            None => None,
        };
        books.push(x.as_ref().and_then(|x| x.child("externalBook")).map(book).unwrap_or_default());
    }
    Ok(books)
}

fn book(b: &El) -> LinkedBook {
    let mut sheets: Vec<LinkedSheet> = b
        .child("sheetNames")
        .map(|s| s.kids("sheetName").map(|n| LinkedSheet { name: n.attr("val").unwrap_or("").to_string(), ..Default::default() }).collect())
        .unwrap_or_default();
    for data in b.child("sheetDataSet").into_iter().flat_map(|d| d.kids("sheetData")) {
        let Some(sheet) = data.attr_u32("sheetId").and_then(|i| sheets.get_mut(i as usize)) else { continue };
        for cell in data.kids("row").flat_map(|r| r.kids("cell")) {
            let (Some(at), Some(v)) = (cell.attr("r").and_then(CellRef::parse), cell.child("v")) else { continue };
            let v = v.text.as_str();
            let value = match cell.attr("t").unwrap_or("n") {
                "b" => Value::Bool(matches!(v.trim(), "1" | "true" | "TRUE")),
                "e" => Value::Error(CellError::parse(v.trim()).unwrap_or(CellError::Value)),
                "n" => match v.trim().parse::<f64>() {
                    Ok(n) if n.is_finite() => Value::Number(if n == 0.0 { 0.0 } else { n }),
                    _ => continue,
                },
                // `str` (and anything else) is the text itself: a link's cache has no shared strings.
                _ => Value::Text(xml::decode_xstring(v).into()),
            };
            sheet.cells.insert(at, value);
        }
    }
    let names = b
        .child("definedNames")
        .into_iter()
        .flat_map(|d| d.kids("definedName"))
        .filter_map(|d| {
            Some(LinkedName {
                name: d.attr("name")?.to_string(),
                sheet: d.attr_u32("sheetId").map(|i| i as usize),
                formula: crate::fmla::from_file(d.attr("refersTo").unwrap_or("#REF!")),
            })
        })
        .collect();
    LinkedBook { sheets, names }
}
