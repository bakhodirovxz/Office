//! Linked workbooks' cached values (`xl/externalLinks/externalLinkN.xml`): what formulas such as `[1]Sheet1!A1` read,
//! as Excel reads them while the linked workbook is closed. Read-only: links are never refreshed and the linked files
//! never opened.

use std::collections::BTreeMap;

use gridcraft_core::{CellRef, RangeRef, Value};
use gridcraft_formula::split_book;

use crate::Workbook;

/// One linked workbook; `[n]` in formulas is its position in [`Workbook::linked`] plus one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LinkedBook {
    pub sheets: Vec<LinkedSheet>,
    pub names: Vec<LinkedName>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LinkedSheet {
    pub name: String,
    /// The cached cells; a cell not cached reads as blank.
    pub cells: BTreeMap<CellRef, Value>,
}

impl LinkedSheet {
    /// The smallest range holding every cached cell.
    pub fn used_range(&self) -> Option<RangeRef> {
        let (first, last) = (self.cells.keys().next()?, self.cells.keys().next_back()?);
        let (c0, c1) = self.cells.keys().fold((u32::MAX, 0), |(a, b), c| (a.min(c.col), b.max(c.col)));
        Some(RangeRef::new(CellRef::new(first.row, c0), CellRef::new(last.row, c1)))
    }
}

/// A defined name of a linked workbook. Its formula (without `=`) is in the linked workbook's terms (`Sheet1!$A$1`).
#[derive(Clone, Debug, PartialEq)]
pub struct LinkedName {
    pub name: String,
    /// The sheet (index into [`LinkedBook::sheets`]) of a sheet-level name.
    pub sheet: Option<usize>,
    pub formula: String,
}

/// Evaluator sheet numbers of linked sheets are past any real sheet: this bit, the book in bits 16 to 30, the sheet in
/// bits 0 to 15.
pub const LINKED_SHEET: usize = 1 << (usize::BITS - 1);

impl Workbook {
    /// The evaluator sheet number of the linked sheet `[n]Sheet1` (`None`: no such link or sheet).
    pub fn linked_sheet_index(&self, name: &str) -> Option<usize> {
        let (n, sheet) = split_book(name)?;
        let b = (n as usize).checked_sub(1)?;
        let s = self.linked.get(b)?.sheets.iter().position(|s| s.name.eq_ignore_ascii_case(sheet))?;
        (b < 1 << 15 && s < 1 << 16).then_some(LINKED_SHEET | b << 16 | s)
    }
    /// The linked sheet with evaluator sheet number `i` (see [`Workbook::linked_sheet_index`]).
    pub fn linked_sheet(&self, i: usize) -> Option<&LinkedSheet> {
        if i & LINKED_SHEET == 0 {
            return None;
        }
        self.linked.get((i & !LINKED_SHEET) >> 16)?.sheets.get(i & 0xFFFF)
    }
    /// The value of a linked sheet's cell (blank when the cache doesn't hold it).
    pub fn linked_value(&self, i: usize, c: CellRef) -> Value {
        self.linked_sheet(i).and_then(|s| s.cells.get(&c)).cloned().unwrap_or_default()
    }
    /// The defined name `name` of the linked book `[n]` (book level) or `[n]Sheet1` (sheet level).
    pub fn linked_name(&self, book: &str, name: &str) -> Option<&LinkedName> {
        let (n, sheet) = split_book(book)?;
        let b = self.linked.get((n as usize).checked_sub(1)?)?;
        let scope = match sheet {
            "" => None,
            s => Some(b.sheets.iter().position(|x| x.name.eq_ignore_ascii_case(s))?),
        };
        b.names.iter().find(|x| x.sheet == scope && x.name.eq_ignore_ascii_case(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linked_sheets_by_name_and_number() {
        let mut wb = Workbook::new();
        let mut s = LinkedSheet { name: "Data".into(), ..Default::default() };
        s.cells.insert(CellRef::new(0, 0), Value::Number(10.0));
        wb.linked = vec![LinkedBook::default(), LinkedBook { sheets: vec![LinkedSheet::default(), s], names: vec![] }];
        let i = wb.linked_sheet_index("[2]data").unwrap();
        assert!(i >= LINKED_SHEET && wb.sheet(i).is_none());
        assert_eq!(wb.linked_value(i, CellRef::new(0, 0)), Value::Number(10.0));
        assert_eq!(wb.linked_value(i, CellRef::new(5, 5)), Value::Empty);
        for unknown in ["[2]Other", "[3]Data", "[0]Data", "[1]Data", "Data"] {
            assert_eq!(wb.linked_sheet_index(unknown), None, "{unknown}");
        }
        assert_eq!(wb.linked_sheet(0), None);
    }
}
