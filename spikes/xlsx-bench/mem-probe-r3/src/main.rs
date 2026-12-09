//! Memory probe r3: where the live heap of an opened workbook goes, for the patched gridcraft of
//! this worktree (upstream/gridcraft). A counting global allocator records requested bytes. After
//! the engine's open path (`read_xlsx_reader` + `shrink_to_fit` + `Calc::open`, as `DocState::open`)
//! the live heap is attributed by taking the model apart piece by piece and measuring each drop.
//! Prints counts and sizes only, never cell content, names or strings (private workbooks).
//! Usage: gc-probe-r3 FILE.xlsx
use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use gridcraft_core::{CellRef, Value};
use gridcraft_model::{CellStore, CfRule, Formula, Style};

struct Counting;
static CUR: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static LIVE: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            let c = CUR.fetch_add(l.size(), Relaxed) + l.size();
            PEAK.fetch_max(c, Relaxed);
            LIVE.fetch_add(1, Relaxed);
        }
        p
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc_zeroed(l) };
        if !p.is_null() {
            let c = CUR.fetch_add(l.size(), Relaxed) + l.size();
            PEAK.fetch_max(c, Relaxed);
            LIVE.fetch_add(1, Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) };
        CUR.fetch_sub(l.size(), Relaxed);
        LIVE.fetch_sub(1, Relaxed);
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, l, n) };
        if !q.is_null() {
            if n >= l.size() {
                let c = CUR.fetch_add(n - l.size(), Relaxed) + (n - l.size());
                PEAK.fetch_max(c, Relaxed);
            } else {
                CUR.fetch_sub(l.size() - n, Relaxed);
            }
        }
        q
    }
}

#[global_allocator]
static A: Counting = Counting;

fn cur() -> (usize, usize) {
    (CUR.load(Relaxed), LIVE.load(Relaxed))
}
fn reset_peak() {
    PEAK.store(CUR.load(Relaxed), Relaxed);
}
fn mb(b: usize) -> f64 {
    b as f64 / 1048576.0
}

fn step(name: &str, before: (usize, usize), n: usize) -> (usize, usize) {
    let now = cur();
    let d = before.0.saturating_sub(now.0);
    let a = before.1.saturating_sub(now.1);
    println!("  {name:<40} {:>9.1} MiB  {:>8.1} B/unit (n={n})  {:>9} allocs", mb(d), d as f64 / n.max(1) as f64, a);
    now
}

fn cf_style(r: &CfRule) -> Option<&Style> {
    use CfRule::*;
    match r {
        CellIs { style, .. }
        | Expression { style, .. }
        | ContainsText { style, .. }
        | NotContainsText { style, .. }
        | BeginsWith { style, .. }
        | EndsWith { style, .. } => Some(style),
        _ => None,
    }
}


/// Run census: vertical runs as the graph forms them (same tree and origin, consecutive rows),
/// then horizontal chains among the formulas left over; duplicate own-formula texts; distinct
/// conditional-format styles. Counts only.
fn census(wb: &gridcraft_model::Workbook) {
    use std::collections::{HashMap, HashSet};
    let (mut vmem, mut single, mut hmem, mut hgroups, mut hgroups_long) = (0usize, 0usize, 0usize, 0usize, 0usize);
    let mut own_texts: HashMap<String, usize> = HashMap::new();
    let (mut own, mut own_text_bytes) = (0usize, 0usize);
    let mut cf_styles: HashSet<Style> = HashSet::new();
    let mut ncf = 0usize;
    for sh in &wb.sheets {
        let mut keyed: Vec<(u32, u32, usize, i64, i64)> = Vec::new();
        for (pos, cell) in sh.cells.iter() {
            let Some(f) = &cell.formula else { continue };
            match f.template() {
                Some((b, dr, dc)) => {
                    keyed.push((pos.col, pos.row, Arc::as_ptr(b) as usize, i64::from(pos.row) - dr, i64::from(pos.col) - dc));
                    if dr == 0 && dc == 0 {
                        own += 1;
                        let t = f.text().into_owned();
                        own_text_bytes += t.len();
                        *own_texts.entry(t).or_default() += 1;
                    }
                }
                None => single += 1,
            }
        }
        keyed.sort_unstable();
        let mut left: Vec<(u32, u32, usize, i64, i64)> = Vec::new();
        let mut i = 0;
        while i < keyed.len() {
            let mut j = i + 1;
            while j < keyed.len() && keyed[j].0 == keyed[i].0 && keyed[j].1 == keyed[j - 1].1 + 1 && (keyed[j].2, keyed[j].3, keyed[j].4) == (keyed[i].2, keyed[i].3, keyed[i].4) {
                j += 1;
            }
            if j - i >= 2 { vmem += j - i } else { left.push(keyed[i]) }
            i = j;
        }
        // Horizontal: by (row, col).
        left.sort_unstable_by_key(|k| (k.1, k.0));
        let mut i = 0;
        while i < left.len() {
            let mut j = i + 1;
            while j < left.len() && left[j].1 == left[i].1 && left[j].0 == left[j - 1].0 + 1 && (left[j].2, left[j].3, left[j].4) == (left[i].2, left[i].3, left[i].4) {
                j += 1;
            }
            if j - i >= 2 {
                hmem += j - i;
                hgroups += 1;
                if j - i >= 8 { hgroups_long += 1 }
            } else {
                single += 1;
            }
            i = j;
        }
        for c in &sh.cond_formats {
            ncf += 1;
            if let Some(st) = cf_style(&c.rule) { cf_styles.insert(st.clone()); }
        }
    }
    let dup: usize = own_texts.values().map(|n| n - 1).sum();
    let dup_bytes: usize = own_texts.iter().map(|(t, n)| t.len() * (n - 1)).sum();
    println!("census: vertical-run members {vmem}; left over {} of which horizontal-chain members {hmem} in {hgroups} chains ({hgroups_long} of 8+), singles {single}", hmem + single);
    println!("census: own formulas {own} ({:.1} MiB text), distinct texts {}, duplicates {dup} ({:.1} MiB of their text)", mb(own_text_bytes), own_texts.len(), mb(dup_bytes));
    println!("census: cond formats {ncf} with {} distinct styles", cf_styles.len());
    let mut shifted_keys: HashSet<(usize, i64, i64)> = HashSet::new();
    let mut nshift = 0usize;
    for sh in &wb.sheets {
        for (_, cell) in sh.cells.iter() {
            if let Some((b, dr, dc)) = cell.formula.as_ref().and_then(|f| f.template()).filter(|(_, dr, dc)| *dr != 0 || *dc != 0) {
                nshift += 1;
                shifted_keys.insert((Arc::as_ptr(b) as usize, dr, dc));
            }
        }
    }
    println!("census: shifted copies {nshift}, distinct (tree, offset) {}", shifted_keys.len());
}

fn main() {
    use std::mem::size_of;
    println!("== size_of: Style {} CondFormat {} CfRule {} Cell {} Formula {}", size_of::<Style>(), size_of::<gridcraft_model::CondFormat>(), size_of::<CfRule>(), size_of::<gridcraft_model::Cell>(), size_of::<Formula>());
    let path = std::env::args().nth(1).expect("FILE");
    let t = std::time::Instant::now();
    reset_peak();
    let file = std::fs::File::open(&path).expect("open");
    let (mut wb, rep) = gridcraft_xlsx::read_xlsx_reader(std::io::BufReader::new(file)).expect("read");
    let after_read = cur();
    println!(
        "read {:.1} s: peak {:.1} MiB, live {:.1} MiB in {} allocs, warnings {}, calculated {}",
        t.elapsed().as_secs_f64(),
        mb(PEAK.load(Relaxed)),
        mb(after_read.0),
        after_read.1,
        rep.warnings.len(),
        rep.calculated
    );
    wb.shrink_to_fit();
    println!("after shrink_to_fit live {:.1} MiB", mb(cur().0));

    // Census (counts only).
    let (mut cells, mut nf, mut own, mut shifted, mut ntext, mut nnum, mut styled) = (0usize, 0, 0, 0, 0, 0, 0);
    let mut forms: HashSet<*const Formula> = HashSet::new();
    let mut bases: HashSet<usize> = HashSet::new();
    let (mut ncf, mut ncf_ranges, mut ncf_styled, mut ncf_text) = (0usize, 0usize, 0usize, 0usize);
    let (mut nval, mut ncols, mut nrows, mut nmerge, mut ncomm, mut nlink) = (0usize, 0, 0, 0, 0, 0);
    let (mut pparts, mut pbytes, mut pelem) = (0usize, 0usize, 0usize);
    let mut cf_kinds = std::collections::BTreeMap::<String, usize>::new();
    let (mut blank, mut blank_same) = (0usize, 0usize);
    let (mut vjoin, mut hjoin, mut dc_nonzero) = (0usize, 0usize, 0usize);
    for sh in &wb.sheets {
        let mut colprev: std::collections::HashMap<u32, (u32, usize, (i64, i64))> = Default::default();
        let mut rowprev: Option<(CellRef, usize, (i64, i64))> = None;
        for (pos, cell) in sh.cells.iter() {
            if let Some((b, dr, dc)) = cell.formula.as_ref().and_then(|f| f.template()) {
                let key = (Arc::as_ptr(b) as usize, (i64::from(pos.row) - dr, i64::from(pos.col) - dc));
                if dc != 0 {
                    dc_nonzero += 1;
                }
                if colprev.get(&pos.col).is_some_and(|p| p.0 + 1 == pos.row && (p.1, p.2) == key) {
                    vjoin += 1;
                }
                if rowprev.is_some_and(|p| p.0.row == pos.row && p.0.col + 1 == pos.col && (p.1, p.2) == key) {
                    hjoin += 1;
                }
                colprev.insert(pos.col, (pos.row, key.0, key.1));
                rowprev = Some((pos, key.0, key.1));
            }
        }
        for (pos, cell) in sh.cells.iter() {
            if cell.formula.is_none() && cell.value.is_empty() {
                blank += 1;
                let under = sh.rows.get(&pos.row).and_then(|r| r.style).or_else(|| sh.cols.get(&pos.col).and_then(|r| r.style)).unwrap_or_default();
                if under == cell.style {
                    blank_same += 1;
                }
            }
            cells += 1;
            if cell.style.0 != 0 {
                styled += 1;
            }
            if let Some(f) = &cell.formula {
                nf += 1;
                forms.insert(Arc::as_ptr(f));
                match f.template() {
                    Some((b, dr, dc)) if dr != 0 || dc != 0 => {
                        shifted += 1;
                        bases.insert(Arc::as_ptr(b) as usize);
                    }
                    _ => own += 1,
                }
            }
            match &cell.value {
                Value::Text(_) => ntext += 1,
                Value::Number(_) => nnum += 1,
                _ => {}
            }
        }
        for c in &sh.cond_formats {
            ncf += 1;
            ncf_ranges += c.ranges.len();
            if cf_style(&c.rule).is_some() {
                ncf_styled += 1;
            }
            let dbg = format!("{:?}", c.rule);
            ncf_text += dbg.len();
            let kind: String = dbg.chars().take_while(|ch| ch.is_alphanumeric()).collect();
            *cf_kinds.entry(kind).or_default() += 1;
        }
        nval += sh.validations.len();
        ncols += sh.cols.len();
        nrows += sh.rows.len();
        nmerge += sh.merges.len();
        ncomm += sh.comments.len();
        nlink += sh.hyperlinks.len();
        if let Some(p) = &sh.preserved {
            pparts += p.parts.len();
            pbytes += p.parts.iter().map(|x| x.data.len()).sum::<usize>();
            pelem += p.elements.iter().map(|x| x.xml.len()).sum::<usize>();
        }
    }
    if let Some(p) = &wb.preserved {
        pparts += p.parts.len();
        pbytes += p.parts.iter().map(|x| x.data.len()).sum::<usize>();
        pelem += p.elements.iter().map(|x| x.xml.len()).sum::<usize>();
    }
    println!("sheets {} cells {cells} (styled {styled}, text {ntext}, number {nnum})", wb.sheets.len());
    println!("formulas {nf}: own trees {own}, shifted copies {shifted} (distinct bases {}), distinct Arc<Formula> {}", bases.len(), forms.len());
    println!("blank cells (style only) {blank}, of which the row/column style gives the same style {blank_same}");
    println!("formulas joining the one above with the same tree {vjoin}, the one to the left {hjoin}; shifted with dc != 0 {dc_nonzero}");
    println!("cond formats {ncf} (ranges {ncf_ranges}, with a dxf style {ncf_styled}, Debug text {:.1} MiB), kinds {cf_kinds:?}", mb(ncf_text));
    println!("validations {nval} cols {ncols} rows {nrows} merges {nmerge} comments {ncomm} hyperlinks {nlink}");
    println!("styles {} names {} preserved parts {pparts} ({:.1} MiB) + elements {:.1} MiB", wb.styles.len(), wb.names.len(), mb(pbytes), mb(pelem));
    drop((forms, bases, cf_kinds));
    census(&wb);
    let model = cur();
    println!("model live {:.1} MiB in {} allocs", mb(model.0), model.1);

    reset_peak();
    let t = std::time::Instant::now();
    let mut calc = gridcraft_calc::Calc::new();
    let kept = calc.open(&mut wb, rep.calculated);
    let after = cur();
    println!(
        "Calc::open {:.1} s (values kept {kept}): peak {:.1} MiB (+{:.1} over the model), live {:.1} MiB, graph entries {}",
        t.elapsed().as_secs_f64(),
        mb(PEAK.load(Relaxed)),
        mb(PEAK.load(Relaxed).saturating_sub(model.0)),
        mb(after.0),
        calc.graph.len()
    );

    reset_peak();
    let t = std::time::Instant::now();
    calc.recalc_all(&mut wb);
    println!("recalc_all (F9) {:.1} s: peak {:.1} MiB, live {:.1} MiB", t.elapsed().as_secs_f64(), mb(PEAK.load(Relaxed)), mb(cur().0));

    println!("== live heap after open, by component (drop each and measure)");
    let mut s = cur();
    drop(calc);
    s = step("dependency graph (Calc)", s, nf);
    for sh in wb.sheets.iter_mut() {
        Arc::make_mut(sh).cond_formats = Vec::new();
    }
    s = step("conditional formats", s, ncf);
    for sh in wb.sheets.iter_mut() {
        Arc::make_mut(sh).validations = Vec::new();
    }
    s = step("validations", s, nval);
    for sh in wb.sheets.iter_mut() {
        Arc::make_mut(sh).preserved = None;
    }
    wb.preserved = None;
    s = step("preserved parts", s, pparts);
    for sh in wb.sheets.iter_mut() {
        let sh = Arc::make_mut(sh);
        sh.cols.clear();
        sh.rows.clear();
        sh.merges = Vec::new();
    }
    s = step("cols/rows/merges", s, ncols + nrows);
    for sh in wb.sheets.iter_mut() {
        let sh = Arc::make_mut(sh);
        sh.comments.clear();
        sh.hyperlinks.clear();
        sh.charts = Vec::new();
        sh.images = Vec::new();
        sh.shapes = Vec::new();
        sh.tables = Vec::new();
    }
    s = step("comments/links/charts/images/tables", s, ncomm + nlink);
    for sh in wb.sheets.iter_mut() {
        let sh = Arc::make_mut(sh);
        let keys: Vec<CellRef> = sh.cells.iter().filter(|(_, c)| matches!(c.value, Value::Text(_))).map(|(k, _)| k).collect();
        for k in keys {
            if let Some(c) = sh.cells.get_mut(k) {
                c.value = Value::Number(0.0);
            }
        }
    }
    s = step("text values", s, ntext);
    for sh in wb.sheets.iter_mut() {
        let sh = Arc::make_mut(sh);
        let keys: Vec<CellRef> =
            sh.cells.iter().filter(|(_, c)| c.formula.as_ref().and_then(|f| f.template()).is_some_and(|(_, dr, dc)| dr != 0 || dc != 0)).map(|(k, _)| k).collect();
        for k in keys {
            if let Some(c) = sh.cells.get_mut(k) {
                c.formula = None;
            }
        }
    }
    s = step("formulas: shifted copies", s, shifted);
    for sh in wb.sheets.iter_mut() {
        let sh = Arc::make_mut(sh);
        let keys: Vec<CellRef> = sh.cells.iter().filter(|(_, c)| c.formula.is_some()).map(|(k, _)| k).collect();
        for k in keys {
            if let Some(c) = sh.cells.get_mut(k) {
                c.formula = None;
            }
        }
    }
    s = step("formulas: own trees (+ unparsed)", s, own);
    for sh in wb.sheets.iter_mut() {
        let sh = Arc::make_mut(sh);
        let keys: Vec<CellRef> = sh.cells.iter().filter(|(_, c)| c.formula.is_none() && c.value.is_empty()).map(|(k, _)| k).collect();
        for k in keys {
            sh.cells.remove(k);
        }
        sh.cells.shrink_to_fit();
    }
    s = step("cell store: blank styled cells", s, blank);
    for sh in wb.sheets.iter_mut() {
        Arc::make_mut(sh).cells = CellStore::new();
    }
    s = step("cell store", s, cells);
    wb.names = Vec::new();
    s = step("defined names", s, 1);
    let nst = wb.styles.len();
    wb.styles = Default::default();
    s = step("style table", s, nst);
    let nsh = wb.sheets.len();
    wb.sheets = Vec::new();
    s = step("sheets (rest of each Sheet)", s, nsh);
    drop(wb);
    step("rest of the workbook", s, 1);
    println!("left: {:.1} MiB", mb(cur().0));
}
