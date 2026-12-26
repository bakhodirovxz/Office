//! Server-ordered steps with rebase (PLAN 5.3, approach B chosen by the spike): map steps through each other. Only pending local steps are ever rebased; remote steps are applied
//! in the server's order, so every replica holds base + the same list (convergence by construction, given a deterministic
//! apply). The rules below decide intent only.
//!
//! `map(x, o, o_first)`: `x` and `o` are defined on the same state; the result is `x` for the state after `o`. `o_first` says
//! whether `o` comes before `x` in the final order (it breaks ties between two insertions at one place).
use wordcraft_doc::{Cell, Row, StoryRef};

use crate::delta;
use crate::step::{P, Step};

fn prefix_idx(xp: &[u32], c: &[u32]) -> Option<usize> {
    (xp.len() > c.len() && xp[..c.len()] == *c).then_some(c.len())
}

/// Does `x` name an insertion point at depth `d` of its path (a `BlockIns` at its own last index)?
fn ins_point(x: &Step, d: usize) -> bool {
    matches!(x, Step::BlockIns { p, .. } if p.len() == d + 1)
}

fn with_path(x: &Step, p: P) -> Step {
    let mut y = x.clone();
    if let Some(q) = y.path_mut() {
        *q = p;
    }
    y
}

/// Text positions of a step in its paragraph: offsets that move with text edits.
enum TextPos {
    Point(usize), // an insertion point: TextIns, Split
    Char(usize),  // an existing character: ObjSet
    End(usize),   // the end of the paragraph: Join's `at`
    Range(usize, usize),
    None,
}

fn text_pos(x: &Step) -> TextPos {
    match x {
        Step::TextIns { off, .. } | Step::Split { off, .. } => TextPos::Point(*off),
        Step::ObjSet { off, .. } => TextPos::Char(*off),
        Step::Join { at, .. } => TextPos::End(*at),
        Step::TextDel { from, to, .. } | Step::TextFmt { from, to, .. } | Step::TextProps { from, to, .. } => TextPos::Range(*from, *to),
        _ => TextPos::None,
    }
}

fn set_point(x: &Step, v: usize) -> Step {
    let mut y = x.clone();
    match &mut y {
        Step::TextIns { off, .. } | Step::Split { off, .. } | Step::ObjSet { off, .. } => *off = v,
        Step::Join { at, .. } => *at = v,
        _ => {}
    }
    y
}

fn set_range(x: &Step, a: usize, b: usize) -> Step {
    let mut y = x.clone();
    if let Step::TextDel { from, to, .. } | Step::TextFmt { from, to, .. } | Step::TextProps { from, to, .. } = &mut y {
        *from = a;
        *to = b;
    }
    y
}

fn is_para_level(x: &Step) -> bool {
    matches!(x, Step::ParaFmt { .. } | Step::ParaMark { .. } | Step::ParaSect { .. })
}

pub fn map(x: &Step, o: &Step, o_first: bool) -> Vec<Step> {
    let out = map_inner(x, o, o_first);
    match eaten(x, o) {
        Some(text) if !out.is_empty() && !text.is_empty() => std::iter::once(Step::Notice { text }).chain(out).collect(),
        _ => out,
    }
}

/// Text `o` adds inside what the structural delete `x` removes (a paragraph, a block, a row, a column): `x` still removes
/// it (no fragment stays), and the group carries a notice with it (C6, C8 when the typing came first).
fn eaten(x: &Step, o: &Step) -> Option<String> {
    let (xs, xp) = x.loc()?;
    let (os, op) = o.loc()?;
    if xs != os {
        return None;
    }
    let inside = match x {
        Step::BlockDel { .. } | Step::BlockSet { .. } => {
            op.len() >= xp.len() && op[..xp.len()] == xp[..] && !(matches!(o, Step::BlockIns { .. }) && op.len() == xp.len())
        }
        Step::RowDel { row, .. } => op.len() > xp.len() + 1 && op[..xp.len()] == xp[..] && op[xp.len()] as usize == *row,
        Step::ColDel { col, .. } => op.len() > xp.len() + 1 && op[..xp.len()] == xp[..] && op[xp.len() + 1] as usize == *col,
        _ => false,
    };
    inside.then(|| o.told())
}

fn map_inner(x: &Step, o: &Step, o_first: bool) -> Vec<Step> {
    let keep = || vec![x.clone()];
    let Some((xs, xp)) = x.loc() else {
        return keep();
    };
    let Some((os, op)) = o.loc() else {
        if let Step::PartSet { id, .. } = o
            && xs == StoryRef::Part(*id)
        {
            return vec![]; // the story was replaced or removed
        }
        return keep();
    };
    if xs != os {
        return keep();
    }
    let xp = xp.clone();
    match o {
        Step::BlockIns { .. } => {
            let (c, i) = (&op[..op.len() - 1], op[op.len() - 1]);
            let Some(d) = prefix_idx(&xp, c) else {
                return keep();
            };
            let j = xp[d];
            // a block inserted exactly between the two paragraphs a join merges: they are no longer neighbours
            if matches!(x, Step::Join { .. }) && xp.len() == d + 1 && j + 1 == i {
                return vec![];
            }
            let shift = if ins_point(x, d) && j == i { o_first } else { j >= i };
            if shift {
                let mut p = xp;
                p[d] += 1;
                return vec![with_path(x, p)];
            }
            keep()
        }
        Step::BlockDel { .. } => {
            let (c, i) = (&op[..op.len() - 1], op[op.len() - 1]);
            let Some(d) = prefix_idx(&xp, c) else {
                return keep();
            };
            let j = xp[d];
            // the paragraph a join would pull in was deleted
            if matches!(x, Step::Join { .. }) && xp.len() == d + 1 && j + 1 == i {
                return vec![];
            }
            if ins_point(x, d) {
                if j > i {
                    let mut p = xp;
                    p[d] -= 1;
                    return vec![with_path(x, p)];
                }
                return keep();
            }
            if j == i {
                return vec![];
            }
            if j > i {
                let mut p = xp;
                p[d] -= 1;
                return vec![with_path(x, p)];
            }
            keep()
        }
        Step::BlockSet { .. } => {
            let (c, i) = (&op[..op.len() - 1], op[op.len() - 1]);
            let Some(d) = prefix_idx(&xp, c) else {
                return keep();
            };
            if ins_point(x, d) || xp[d] != i {
                return keep();
            }
            // Same block: a later whole replace or delete still applies; anything inside the replaced block is gone.
            if xp.len() == d + 1 && matches!(x, Step::BlockSet { .. } | Step::BlockDel { .. }) {
                return keep();
            }
            vec![]
        }
        Step::Split { off: so, .. } => map_split(x, xp, op, *so, o_first),
        Step::Join { at: ja, .. } => map_join(x, xp, op, *ja),
        Step::RowIns { row, .. } => map_row(x, xp, op, *row, true, o_first),
        Step::RowDel { row, .. } => map_row(x, xp, op, *row, false, o_first),
        Step::ColIns { col, .. } => map_col(x, xp, op, *col, true, o_first),
        Step::ColDel { col, .. } => map_col(x, xp, op, *col, false, o_first),
        Step::TextIns { off, text, .. } if xp == *op => map_text_ins(x, *off, text.len(), o_first),
        Step::TextDel { from, to, .. } if xp == *op => map_text_del(x, *from, *to),
        Step::TextFmt { from, to, set, clear, .. } if xp == *op && o_first => inherit(x, *from, *to, |r: &mut Vec<wordcraft_doc::Run>| {
            for run in r.iter_mut() {
                delta::apply(&mut run.props, set, clear);
            }
        }),
        Step::TextProps { from, to, props, .. } if xp == *op && o_first => inherit(x, *from, *to, |r: &mut Vec<wordcraft_doc::Run>| {
            for run in r.iter_mut() {
                run.props = props.clone();
            }
        }),
        _ => keep(),
    }
}

/// Typing continues the formatting on its left (C4): a later insertion whose left neighbour got formatted first gets it too.
fn inherit(x: &Step, a: usize, b: usize, f: impl Fn(&mut Vec<wordcraft_doc::Run>)) -> Vec<Step> {
    if let Step::TextIns { off, .. } = x
        && ((*off > a && *off <= b) || (*off == 0 && a == 0 && b > 0))
    {
        let mut y = x.clone();
        if let Step::TextIns { runs, .. } = &mut y {
            f(runs);
        }
        return vec![y];
    }
    vec![x.clone()]
}

fn map_text_ins(x: &Step, off: usize, len: usize, o_first: bool) -> Vec<Step> {
    match text_pos(x) {
        TextPos::Point(o) if o > off || (o == off && o_first) => vec![set_point(x, o + len)],
        TextPos::Char(o) if o >= off => vec![set_point(x, o + len)],
        TextPos::End(o) if o >= off => vec![set_point(x, o + len)],
        TextPos::Range(a, b) => {
            if b <= off {
                vec![x.clone()]
            } else if a >= off {
                vec![set_range(x, a + len, b + len)]
            } else if matches!(x, Step::TextDel { .. }) {
                // The insertion lands inside the range: the range does not take text it never saw (C2's rule, both ways).
                // Two deletes: the later piece first, so the earlier piece's offsets stay valid.
                vec![set_range(x, off + len, b + len), set_range(x, a, off)]
            } else {
                vec![set_range(x, a, off), set_range(x, off + len, b + len)]
            }
        }
        _ => vec![x.clone()],
    }
}

fn map_text_del(x: &Step, f: usize, t: usize) -> Vec<Step> {
    let m = |o: usize| {
        if o <= f {
            o
        } else if o >= t {
            o - (t - f)
        } else {
            f
        }
    };
    match text_pos(x) {
        TextPos::Point(o) | TextPos::End(o) => vec![set_point(x, m(o))],
        TextPos::Char(o) => {
            if o >= f && o < t {
                vec![]
            } else {
                vec![set_point(x, m(o))]
            }
        }
        TextPos::Range(a, b) => {
            let (a2, b2) = (m(a), m(b));
            if a2 >= b2 { vec![] } else { vec![set_range(x, a2, b2)] }
        }
        TextPos::None => vec![x.clone()],
    }
}

fn map_split(x: &Step, xp: P, op: &P, so: usize, _o_first: bool) -> Vec<Step> {
    let (c, i) = (&op[..op.len() - 1], op[op.len() - 1]);
    let Some(d) = prefix_idx(&xp, c) else {
        return vec![x.clone()];
    };
    let j = xp[d];
    let next = || {
        let mut p = xp.clone();
        p[d] += 1;
        p
    };
    if ins_point(x, d) {
        return if j > i { vec![with_path(x, next())] } else { vec![x.clone()] };
    }
    if j > i {
        return vec![with_path(x, next())];
    }
    if j < i || xp.len() != d + 1 {
        return vec![x.clone()];
    }
    // x addresses the split paragraph itself.
    match x {
        // both halves go; the later one first, so the two deletes are each defined on the same state
        Step::BlockDel { .. } => return vec![with_path(x, next()), x.clone()],
        Step::BlockSet { s, .. } => return vec![Step::BlockDel { s: *s, p: next() }, x.clone()],
        _ if is_para_level(x) => return vec![x.clone()],
        _ => {}
    }
    match text_pos(x) {
        TextPos::Point(o) | TextPos::Char(o) | TextPos::End(o) => {
            if o >= so {
                vec![set_point(&with_path(x, next()), o - so)]
            } else {
                vec![x.clone()]
            }
        }
        TextPos::Range(a, b) => {
            if b <= so {
                vec![x.clone()]
            } else if a >= so {
                vec![set_range(&with_path(x, next()), a - so, b - so)]
            } else {
                vec![set_range(x, a, so), set_range(&with_path(x, next()), 0, b - so)]
            }
        }
        TextPos::None => vec![x.clone()],
    }
}

fn map_join(x: &Step, xp: P, op: &P, at: usize) -> Vec<Step> {
    let (c, i) = (&op[..op.len() - 1], op[op.len() - 1]);
    let Some(d) = prefix_idx(&xp, c) else {
        return vec![x.clone()];
    };
    let j = xp[d];
    let prev = || {
        let mut p = xp.clone();
        p[d] -= 1;
        p
    };
    if ins_point(x, d) {
        return if j > i + 1 { vec![with_path(x, prev())] } else { vec![x.clone()] };
    }
    if j > i + 1 {
        return vec![with_path(x, prev())];
    }
    if xp.len() != d + 1 {
        return vec![x.clone()]; // inside a table at i or before: unaffected (a paragraph has no children)
    }
    if j == i {
        return match x {
            // The same join twice is one join.
            Step::Join { .. } => vec![],
            // Deleting the paragraph another user joined the next one into deletes only what was this paragraph: the text
            // joined to it was never in the deleted range (a whole-block delete here lost it silently, 10,000-session fuzz).
            Step::BlockDel { s, p } if at > 0 => vec![Step::TextDel { s: *s, p: p.clone(), from: 0, to: at }],
            Step::BlockDel { .. } => vec![],
            _ => vec![x.clone()],
        };
    }
    if j != i + 1 {
        return vec![x.clone()];
    }
    // x addresses the paragraph that was joined into the previous one.
    if is_para_level(x) || matches!(x, Step::BlockDel { .. } | Step::BlockSet { .. }) {
        return vec![];
    }
    match text_pos(x) {
        TextPos::Point(o) | TextPos::Char(o) | TextPos::End(o) => {
            vec![set_point(&with_path(x, prev()), o + at)]
        }
        TextPos::Range(a, b) => vec![set_range(&with_path(x, prev()), a + at, b + at)],
        TextPos::None => vec![x.clone()],
    }
}

fn map_row(x: &Step, xp: P, tp: &P, r0: usize, ins: bool, o_first: bool) -> Vec<Step> {
    if xp == *tp {
        let mut y = x.clone();
        match &mut y {
            Step::RowIns { row, .. } => {
                if ins {
                    if *row > r0 || (*row == r0 && o_first) {
                        *row += 1;
                    }
                } else if *row > r0 {
                    *row -= 1;
                }
            }
            Step::RowDel { row, .. } | Step::RowMeta { row, .. } | Step::CellMeta { row, .. } => {
                if ins {
                    if *row >= r0 {
                        *row += 1;
                    }
                } else if *row == r0 {
                    return vec![];
                } else if *row > r0 {
                    *row -= 1;
                }
            }
            Step::ColIns { cells, .. } => {
                if ins {
                    cells.insert(r0.min(cells.len()), Cell::empty());
                } else if r0 < cells.len() {
                    cells.remove(r0);
                }
            }
            _ => {}
        }
        return vec![y];
    }
    let Some(d) = prefix_idx(&xp, tp) else {
        return vec![x.clone()];
    };
    if xp.len() < d + 3 {
        return vec![x.clone()];
    }
    let r = xp[d] as usize;
    let mut p = xp;
    if ins {
        if r >= r0 {
            p[d] += 1;
        }
    } else if r == r0 {
        return vec![];
    } else if r > r0 {
        p[d] -= 1;
    }
    vec![with_path(x, p)]
}

fn row_cells(row: &mut Row, c0: usize, ins: bool) {
    if ins {
        row.cells.insert(c0.min(row.cells.len()), Cell::empty());
    } else if c0 < row.cells.len() {
        row.cells.remove(c0);
    }
}

fn map_col(x: &Step, xp: P, tp: &P, c0: usize, ins: bool, o_first: bool) -> Vec<Step> {
    if xp == *tp {
        let mut y = x.clone();
        match &mut y {
            Step::ColIns { col, .. } => {
                if ins {
                    if *col > c0 || (*col == c0 && o_first) {
                        *col += 1;
                    }
                } else if *col > c0 {
                    *col -= 1;
                }
            }
            Step::ColDel { col, .. } | Step::CellMeta { col, .. } => {
                if ins {
                    if *col >= c0 {
                        *col += 1;
                    }
                } else if *col == c0 {
                    return vec![];
                } else if *col > c0 {
                    *col -= 1;
                }
            }
            Step::RowIns { data, .. } => row_cells(data, c0, ins),
            _ => {}
        }
        return vec![y];
    }
    let Some(d) = prefix_idx(&xp, tp) else {
        return vec![x.clone()];
    };
    if xp.len() < d + 3 {
        return vec![x.clone()];
    }
    let cc = xp[d + 1] as usize;
    let mut p = xp;
    if ins {
        if cc >= c0 {
            p[d + 1] += 1;
        }
    } else if cc == c0 {
        return vec![];
    } else if cc > c0 {
        p[d + 1] -= 1;
    }
    vec![with_path(x, p)]
}

// ---------------------------------------------------------------- rebase with inverses and mirrors

/// The position map of undoing `p` (only for mapping; never applied). `None` = no position effect.
fn inverse(p: &Step) -> Option<Step> {
    Some(match p {
        Step::TextIns { s, p, off, text, .. } => Step::TextDel { s: *s, p: p.clone(), from: *off, to: off + text.len() },
        Step::TextDel { s, p, from, to } => {
            Step::TextIns { s: *s, p: p.clone(), off: *from, text: "x".repeat(to - from), runs: Vec::new(), objs: Vec::new() }
        }
        Step::Split { s, p, off } => Step::Join { s: *s, p: p.clone(), at: *off },
        Step::Join { s, p, at } => Step::Split { s: *s, p: p.clone(), off: *at },
        Step::BlockIns { s, p, .. } => Step::BlockDel { s: *s, p: p.clone() },
        Step::BlockDel { s, p } => Step::BlockIns { s: *s, p: p.clone(), block: std::sync::Arc::new(wordcraft_doc::Block::Para(Default::default())) },
        Step::RowIns { s, p, row, .. } => Step::RowDel { s: *s, p: p.clone(), row: *row },
        Step::RowDel { s, p, row } => Step::RowIns { s: *s, p: p.clone(), row: *row, data: Row::default() },
        Step::ColIns { s, p, col, .. } => Step::ColDel { s: *s, p: p.clone(), col: *col },
        Step::ColDel { s, p, col } => Step::ColIns { s: *s, p: p.clone(), col: *col, cells: Vec::new() },
        _ => return None,
    })
}

/// Where a later step sits inside what an earlier pending step created (kept relative, restored at the rebased step:
/// ProseMirror's "mirror" maps).
#[derive(Clone, Debug)]
enum Rel {
    /// offsets relative to the inserted text
    Text(TextPos2),
    /// the path below the inserted block
    Block(Vec<u32>),
    /// below the inserted row: (cell index, path below the cell); `None` = the row itself (a table-level step)
    Row(Option<(u32, Vec<u32>)>),
    /// in the inserted column: (row, path below the cell); `None` path = the cell itself (a table-level step)
    Col(u32, Option<Vec<u32>>),
    /// a join of the boundary a split created
    JoinOfSplit,
    /// a join that pulls an inserted paragraph into the one before it
    JoinInto,
    /// anywhere in the part (header, note, comment) an earlier pending step made or replaced whole: nobody else can have moved it
    Part,
}

#[derive(Clone, Copy, Debug)]
enum TextPos2 {
    Point(usize),
    Range(usize, usize),
}

/// A carried step: which pending step it waits for, where it sits, and (rows and columns) a probe that follows the table
/// meanwhile, so the other index can move with concurrent row and column edits.
#[derive(Clone, Debug)]
struct Mirror {
    j: usize,
    rel: Rel,
    probe: Option<Step>,
    /// the other index (column of a row mirror, row of a column mirror) was itself created by this earlier pending step:
    /// it is taken from that step's rebased form
    other_from: Option<usize>,
    /// the probe's table sits in a block an earlier pending step inserted: (that step, the path below its block)
    probe_from: Option<(usize, Vec<u32>)>,
}

/// Where an operation a carried step follows comes from.
#[derive(Clone, Copy, PartialEq)]
enum Src {
    /// the inverse of pending step i
    Inv(usize),
    Remote,
    /// the rebased form of pending step i
    Rebased(usize),
}

fn table_probe(s: StoryRef, tp: &P) -> Step {
    Step::TableMeta { s, p: tp.clone(), props: Default::default(), grid: Vec::new(), controls: Default::default() }
}

/// Split `x` into the pieces inside what `p` created (with their relative place) and the pieces outside.
fn created(x: &Step, p: &Step) -> (Vec<(Step, Rel, Option<Step>)>, Vec<Step>) {
    let none = || (Vec::new(), vec![x.clone()]);
    if let (Step::PartSet { id, part: Some(_) }, Some((StoryRef::Part(at), _))) = (p, x.loc())
        && at == *id
    {
        return (vec![(x.clone(), Rel::Part, None)], Vec::new());
    }
    let (Some((xs, xp)), Some((ps, pp))) = (x.loc(), p.loc()) else {
        return none();
    };
    if xs != ps {
        return none();
    }
    let one = |rel: Rel, probe: Option<Step>| (vec![(x.clone(), rel, probe)], Vec::new());
    match p {
        Step::Split { .. } if xp == pp && matches!(x, Step::Join { .. }) => one(Rel::JoinOfSplit, None),
        Step::BlockIns { .. }
            if matches!(x, Step::Join { .. })
                && xp.len() == pp.len()
                && xp[..xp.len() - 1] == pp[..pp.len() - 1]
                && xp[xp.len() - 1] + 1 == pp[pp.len() - 1] =>
        {
            one(Rel::JoinInto, None)
        }
        Step::TextIns { off, text, .. } if xp == pp => {
            let (lo, hi) = (*off, off + text.len());
            match text_pos(x) {
                TextPos::Point(o) | TextPos::End(o) if o >= lo && o <= hi => one(Rel::Text(TextPos2::Point(o - lo)), None),
                TextPos::Char(o) if o >= lo && o < hi => one(Rel::Text(TextPos2::Point(o - lo)), None),
                TextPos::Range(a, b) if b > lo && a < hi => {
                    let (ia, ib) = (a.max(lo), b.min(hi));
                    let inside = (set_range(x, ia, ib), Rel::Text(TextPos2::Range(ia - lo, ib - lo)), None);
                    let mut out = Vec::new();
                    if a < lo {
                        out.push(set_range(x, a, lo));
                    }
                    if b > hi {
                        out.push(set_range(x, hi, b));
                    }
                    (vec![inside], out)
                }
                _ => none(),
            }
        }
        // a block replaced whole holds what is typed in it afterwards, as a new one does
        Step::BlockIns { .. } | Step::BlockSet { .. } => {
            if xp.len() >= pp.len() && xp[..pp.len()] == pp[..] && !(matches!(x, Step::BlockIns { .. }) && xp.len() == pp.len()) {
                one(Rel::Block(xp[pp.len()..].to_vec()), None)
            } else {
                none()
            }
        }
        Step::RowIns { row, .. } => {
            let d = pp.len();
            if xp.len() > d + 2 && xp[..d] == pp[..] && xp[d] as usize == *row {
                return one(Rel::Row(Some((xp[d + 1], xp[d + 2..].to_vec()))), Some(table_probe(xs, pp)));
            }
            if *xp == *pp && matches!(x, Step::RowMeta { row: r, .. } | Step::CellMeta { row: r, .. } if r == row) {
                return one(Rel::Row(None), Some(table_probe(xs, pp)));
            }
            none()
        }
        Step::ColIns { col, .. } => {
            let d = pp.len();
            if xp.len() > d + 2 && xp[..d] == pp[..] && xp[d + 1] as usize == *col {
                return one(Rel::Col(xp[d], Some(xp[d + 2..].to_vec())), Some(table_probe(xs, pp)));
            }
            if *xp == *pp
                && let Step::CellMeta { row, col: c, .. } = x
                && c == col
            {
                return one(Rel::Col(*row as u32, None), Some(table_probe(xs, pp)));
            }
            none()
        }
        _ => none(),
    }
}

/// While a carried step waits, row and column edits on its table move the index it keeps; `false` = its cell is gone.
fn follow(m: &mut Mirror, o: &Step, src: Src) -> bool {
    if let Some((i, tail)) = &m.probe_from {
        if let (Src::Rebased(r), Step::BlockIns { p, .. } | Step::BlockSet { p, .. }) = (src, o)
            && r == *i
            && let Some(Step::TableMeta { p: pp, .. }) = &mut m.probe
        {
            *pp = p.iter().chain(tail.iter()).copied().collect();
            m.probe_from = None;
        }
        return true;
    }
    let Some(probe) = &m.probe else { return true };
    // an own part set comes before the row or column this step waits for: the table is where it was
    if matches!((src, o), (Src::Rebased(_), Step::PartSet { .. })) {
        return true;
    }
    // the table's own block was inserted by an earlier pending step: wait for its rebased form
    if let (Src::Inv(i), Step::BlockDel { p: bp, .. }, Some((ps, pp))) = (src, o, probe.loc())
        && o.loc().is_some_and(|(s, _)| s == ps)
        && pp.len() >= bp.len()
        && pp[..bp.len()] == bp[..]
    {
        m.probe_from = Some((i, pp[bp.len()..].to_vec()));
        return true;
    }
    let (Some((ps, pp)), Some((os, op))) = (probe.loc(), o.loc()) else {
        return true;
    };
    if ps == os && pp == op {
        // the cell's other index belongs to an earlier pending step too (a cell of an inserted row and column)
        match (&mut m.rel, o, src) {
            (Rel::Row(Some((c, _))), Step::ColDel { col, .. }, Src::Inv(i)) if *c as usize == *col && m.other_from.is_none() => {
                m.other_from = Some(i);
            }
            (Rel::Col(r, _), Step::RowDel { row, .. }, Src::Inv(i)) if *r as usize == *row && m.other_from.is_none() => {
                m.other_from = Some(i);
            }
            (Rel::Row(Some((c, _))), Step::ColIns { col, .. }, Src::Rebased(i)) if m.other_from == Some(i) => {
                *c = *col as u32;
                m.other_from = None;
            }
            (Rel::Col(r, _), Step::RowIns { row, .. }, Src::Rebased(i)) if m.other_from == Some(i) => {
                *r = *row as u32;
                m.other_from = None;
            }
            _ if m.other_from.is_some() => {}
            (rel, o, _) => match (rel, o) {
                (Rel::Row(Some((c, _))), Step::ColIns { col, .. }) if *c as usize >= *col => *c += 1,
                (Rel::Row(Some((c, _))), Step::ColDel { col, .. }) if *c as usize == *col => {
                    return false;
                }
                (Rel::Row(Some((c, _))), Step::ColDel { col, .. }) if *c as usize > *col => *c -= 1,
                (Rel::Col(r, _), Step::RowIns { row, .. }) if *r as usize >= *row => *r += 1,
                (Rel::Col(r, _), Step::RowDel { row, .. }) if *r as usize == *row => return false,
                (Rel::Col(r, _), Step::RowDel { row, .. }) if *r as usize > *row => *r -= 1,
                _ => {}
            },
        }
    }
    let next = map_inner(probe, o, true);
    match next.into_iter().find(|s| matches!(s, Step::TableMeta { .. })) {
        Some(p) => {
            m.probe = Some(p);
            true
        }
        None => false,
    }
}

/// The formatting of byte `at` of an insertion's runs.
fn props_at(runs: &[wordcraft_doc::Run], at: usize) -> Option<&wordcraft_doc::CharProps> {
    let mut end = 0;
    runs.iter()
        .find(|r| {
            end += r.len;
            at < end
        })
        .map(|r| &r.props)
}

/// Put `x` back relative to the rebased form of the step that created its place.
fn restore(x: &Step, rel: &Rel, q: &[Step], orig: &Step) -> Vec<Step> {
    match rel {
        Rel::Text(t) => {
            let Some(Step::TextIns { p, off, runs: qruns, .. }) = q.iter().find(|s| matches!(s, Step::TextIns { .. })) else {
                return vec![];
            };
            let mut y = with_path(x, p.clone());
            // Typing on inside one's own earlier typing continues its formatting (C4 across keystrokes): what that
            // typing gained or lost in the rebase (another user's bold over it, say), the typing after it gets too.
            if let (TextPos2::Point(r), Step::TextIns { runs: oruns, .. }, Step::TextIns { runs, .. }) = (t, orig, &mut y) {
                let at = r.saturating_sub(1);
                if let (Some(was), Some(now)) = (props_at(oruns, at), props_at(qruns, at))
                    && was != now
                {
                    for run in runs.iter_mut().filter(|run| run.props == *was) {
                        run.props = now.clone();
                    }
                }
            }
            match t {
                TextPos2::Point(r) => vec![set_point(&y, off + r)],
                TextPos2::Range(a, b) => vec![set_range(&y, off + a, off + b)],
            }
        }
        Rel::Block(tail) => {
            let Some(Step::BlockIns { p, .. } | Step::BlockSet { p, .. }) =
                q.iter().find(|s| matches!(s, Step::BlockIns { .. } | Step::BlockSet { .. }))
            else {
                return vec![];
            };
            let mut np = p.clone();
            np.extend(tail);
            vec![with_path(x, np)]
        }
        Rel::Part => {
            if q.iter().any(|s| matches!(s, Step::PartSet { .. })) {
                vec![x.clone()]
            } else {
                vec![]
            }
        }
        Rel::JoinOfSplit => {
            let Some(Step::Split { p, off, .. }) = q.iter().find(|s| matches!(s, Step::Split { .. })) else {
                return vec![];
            };
            vec![set_point(&with_path(x, p.clone()), *off)]
        }
        Rel::JoinInto => {
            let Some(Step::BlockIns { p, .. }) = q.iter().find(|s| matches!(s, Step::BlockIns { .. })) else {
                return vec![];
            };
            let mut np = p.clone();
            match np.last_mut() {
                Some(l) if *l > 0 => *l -= 1,
                _ => return vec![],
            }
            vec![with_path(x, np)]
        }
        Rel::Row(at) => {
            let Some(Step::RowIns { p, row, data, .. }) = q.iter().find(|s| matches!(s, Step::RowIns { .. })) else {
                return vec![];
            };
            match at {
                None => {
                    let mut y = with_path(x, p.clone());
                    if let Step::RowMeta { row: r, .. } | Step::CellMeta { row: r, .. } = &mut y {
                        *r = *row;
                    }
                    vec![y]
                }
                Some((c, tail)) => {
                    if *c as usize >= data.cells.len() {
                        return vec![];
                    }
                    let mut np = p.clone();
                    np.extend([*row as u32, *c]);
                    np.extend(tail);
                    vec![with_path(x, np)]
                }
            }
        }
        Rel::Col(r, tail) => {
            let Some(Step::ColIns { p, col, .. }) = q.iter().find(|s| matches!(s, Step::ColIns { .. })) else {
                return vec![];
            };
            match tail {
                None => {
                    let mut y = with_path(x, p.clone());
                    if let Step::CellMeta { row, col: c, .. } = &mut y {
                        (*row, *c) = (*r as usize, *col);
                    }
                    vec![y]
                }
                Some(tail) => {
                    let mut np = p.clone();
                    np.extend([*r, *col as u32]);
                    np.extend(tail);
                    vec![with_path(x, np)]
                }
            }
        }
    }
}

/// A rebased step that did not apply (classified by kind: F26 asks that none carries text).
#[derive(Debug, Clone)]
pub struct Failed {
    pub kind: &'static str,
    /// the kind of the pending step it came from
    pub from: &'static str,
    /// the text the failed step would have added (must stay empty: a failure with text is a silent loss)
    pub text: String,
}

/// One dropped pending step (its target vanished, PLAN O6): the step and the text it carried. Told to the user.
#[derive(Debug, Clone)]
pub struct Dropped {
    pub step: Step,
    pub text: String,
}

/// The result of [`rebase_apply`].
#[derive(Debug, Default)]
pub struct Rebased {
    /// the rebased pending steps with their group tags, as applied
    pub kept: Vec<(u64, Step)>,
    pub dropped: Vec<Dropped>,
    pub failed: Vec<Failed>,
}

/// The client's rebase. Pending steps are each defined on the state after the ones before them, `remote` on the state
/// before them all, and `d` holds that state with `remote` applied. Each pending step is mapped through the inverses of
/// the earlier pending steps, the remote steps, and the rebased earlier pending steps (as ProseMirror's collab does); a
/// place inside what an earlier pending step created is carried across and restored at that step's rebased form (F23).
/// Each rebased step is applied to `d` at once (a join's `at` is the real length; a step that does not fit is counted in
/// `failed`). `tags` are the pending steps' groups; the engine invariant is restored at each group end, as the
/// server-ordered replay does.
pub fn rebase_apply(tags: &[u64], pending: &[Step], remote: &[Step], d: &mut wordcraft_doc::Document) -> Rebased {
    let invs: Vec<Option<Step>> = pending.iter().map(inverse).collect();
    let mut rebased: Vec<Vec<Step>> = Vec::with_capacity(pending.len());
    let mut res = Rebased::default();
    type Item = (Step, Option<Mirror>);
    // map the free items through `o`, let the carried ones follow it
    let through = |items: Vec<Item>, o: &Step, notices: bool, src: Src| -> Vec<Item> {
        let mut next = Vec::with_capacity(items.len());
        for (x, m) in items {
            match m {
                Some(mut m) => {
                    if follow(&mut m, o, src) {
                        next.push((x, Some(m)));
                    }
                }
                None => {
                    let v = if notices { map(&x, o, true) } else { map_inner(&x, o, true) };
                    next.extend(v.into_iter().map(|y| (y, None)));
                }
            }
        }
        next
    };
    for k in 0..pending.len() {
        // A notice has no place: it stays with its group as it is (a later rebase must not lose an earlier one's text).
        if matches!(pending[k], Step::Notice { .. }) {
            res.kept.push((tags[k], pending[k].clone()));
            rebased.push(vec![pending[k].clone()]);
            if tags.get(k + 1) != tags.get(k) {
                crate::apply::settle(d);
            }
            continue;
        }
        let mut items: Vec<Item> = vec![(pending[k].clone(), None)];
        for j in (0..k).rev() {
            let mut next = Vec::with_capacity(items.len());
            for (x, m) in items {
                if m.is_some() {
                    next.extend(match &invs[j] {
                        Some(inv) => through(vec![(x, m)], inv, false, Src::Inv(j)),
                        // the table was replaced whole: its place is taken from that step's rebased form, as for a new one
                        None => match &pending[j] {
                            Step::BlockSet { s, p, .. } => through(vec![(x, m)], &Step::BlockDel { s: *s, p: p.clone() }, false, Src::Inv(j)),
                            _ => vec![(x, m)],
                        },
                    });
                    continue;
                }
                let (inside, outside) = created(&x, &pending[j]);
                next.extend(inside.into_iter().map(|(y, rel, probe)| (y, Some(Mirror { j, rel, probe, other_from: None, probe_from: None }))));
                for y in outside {
                    match &invs[j] {
                        Some(inv) => next.extend(map_inner(&y, inv, true).into_iter().map(|z| (z, None))),
                        None => next.push((y, None)),
                    }
                }
            }
            items = next;
        }
        for r in remote {
            items = through(items, r, true, Src::Remote);
        }
        for (j, q) in rebased.iter().enumerate() {
            let mut next = Vec::with_capacity(items.len());
            for (x, m) in items {
                match m {
                    Some(m) if m.j == j => next.extend(restore(&x, &m.rel, q, &pending[j]).into_iter().map(|y| (y, None))),
                    other => {
                        let mut v = vec![(x, other)];
                        for o in q {
                            v = through(v, o, false, Src::Rebased(j));
                        }
                        next.extend(v);
                    }
                }
            }
            items = next;
        }
        let mut out: Vec<Step> = items.into_iter().filter(|(_, m)| m.is_none()).map(|(x, _)| x).collect();
        let note: String = out.iter().filter_map(|s| if let Step::Notice { text } = s { Some(text.as_str()) } else { None }).collect();
        out.retain(|s| !matches!(s, Step::Notice { .. }));
        if out.iter().filter(|s| matches!(s, Step::TextDel { .. })).count() > 1 {
            // pieces of one delete: the later piece first, so the earlier one's offsets stay valid
            out.sort_by(|a, b| match (a, b) {
                (Step::TextDel { p: pa, from: fa, .. }, Step::TextDel { p: pb, from: fb, .. }) => (pb, fb).cmp(&(pa, fa)),
                _ => std::cmp::Ordering::Equal,
            });
        }
        let mut applied = Vec::with_capacity(out.len() + 1);
        if !note.is_empty() && !out.is_empty() {
            applied.push(Step::Notice { text: note });
        }
        for mut st in out {
            crate::apply::fix_join(d, &mut st);
            match crate::apply::apply(d, &st) {
                Ok(()) => applied.push(st),
                Err(_) => {
                    let text = st.told();
                    // never silent (O6): text a rebased step could not put back is told like a dropped step's
                    if !text.is_empty() {
                        res.dropped.push(Dropped { step: st.clone(), text: text.clone() });
                    }
                    res.failed.push(Failed { kind: st.kind(), from: pending[k].kind(), text });
                }
            }
        }
        if !applied.iter().any(|s| !matches!(s, Step::Notice { .. })) && !matches!(pending[k], Step::Notice { .. }) {
            res.dropped.push(Dropped { step: pending[k].clone(), text: pending[k].told() });
        }
        if tags.get(k + 1) != tags.get(k) {
            crate::apply::settle(d);
        }
        res.kept.extend(applied.iter().cloned().map(|s| (tags[k], s)));
        rebased.push(applied);
    }
    res
}

/// Rebase `pending` (defined on the state before `remote`) through `remote` with the pairwise rules only (no document;
/// used by the unit tests of the rules). The product path is [`rebase_apply`].
pub fn rebase(pending: Vec<Step>, remote: &[Step]) -> (Vec<Step>, Vec<Dropped>) {
    let mut pend = pending;
    let mut dropped = Vec::new();
    for r in remote {
        let mut rs = vec![r.clone()]; // r in the coordinates of the next pending step
        let mut out = Vec::with_capacity(pend.len());
        for p in pend {
            let mut ps = vec![p.clone()];
            for x in &rs {
                ps = ps.iter().flat_map(|y| map(y, x, true)).collect();
            }
            if ps.is_empty() {
                let text = p.text_carried();
                dropped.push(Dropped { step: p.clone(), text });
            }
            rs = rs.iter().flat_map(|x| map(x, &p, false)).collect();
            out.extend(ps);
        }
        pend = out;
    }
    (pend, dropped)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ins(p: u32, off: usize, t: &str) -> Step {
        Step::TextIns {
            s: StoryRef::Body,
            p: vec![p],
            off,
            text: t.into(),
            runs: vec![wordcraft_doc::Run { len: t.len(), props: Default::default() }],
            objs: vec![],
        }
    }

    #[test]
    fn same_offset_inserts_order_by_server() {
        let a = ins(0, 3, "AA");
        let b = ins(0, 3, "BB");
        let (r, d) = rebase(vec![b], &[a]);
        assert!(d.is_empty());
        assert_eq!(r, vec![ins(0, 5, "BB")]);
    }

    #[test]
    fn insert_inside_a_deleted_range_survives() {
        let del = Step::TextDel { s: StoryRef::Body, p: vec![0], from: 2, to: 8 };
        let (r, _) = rebase(vec![ins(0, 5, "x")], &[del]);
        assert_eq!(r, vec![ins(0, 2, "x")]);
    }

    #[test]
    fn typing_after_a_split_goes_to_the_second_paragraph() {
        let sp = Step::Split { s: StoryRef::Body, p: vec![0], off: 10 };
        let (r, _) = rebase(vec![ins(0, 12, "x")], &[sp]);
        assert_eq!(r, vec![ins(1, 2, "x")]);
    }

    #[test]
    fn typing_in_a_deleted_paragraph_is_dropped_and_told() {
        let del = Step::BlockDel { s: StoryRef::Body, p: vec![1] };
        let (r, d) = rebase(vec![ins(1, 0, "lost")], &[del]);
        assert!(r.is_empty());
        assert_eq!(d[0].text, "lost");
    }

    /// An own pending step that replaces a table (or makes a part) whole does not drop what its user did in it afterwards (WP10 seed 2).
    #[test]
    fn edits_in_an_own_replaced_table_or_part_survive() {
        use wordcraft_doc::{Block, Document, Part, Table};
        let (body, part) = (StoryRef::Body, StoryRef::Part(77));
        let cell = || wordcraft_doc::Cell { blocks: vec![std::sync::Arc::new(Block::Para(Default::default()))], ..Default::default() };
        let row = || Row { cells: vec![cell(), cell()], ..Default::default() };
        let table = std::sync::Arc::new(Block::Table(Table { grid: vec![100.0, 100.0], rows: vec![row(), row()], ..Default::default() }));
        let mut base = Document::from_text("one\ntwo\nthree");
        base.body[1] = table.clone();
        for (s, at, first) in [
            (body, 1, Step::BlockSet { s: body, p: vec![1], block: table.clone() }),
            (part, 0, Step::PartSet { id: 77, part: Some(Box::new(Part { blocks: vec![table.clone()], ..Default::default() })) }),
        ] {
            let typed = |p: P, off: usize, t: &str| Step::TextIns {
                s,
                p,
                off,
                text: t.into(),
                runs: vec![wordcraft_doc::Run { len: t.len(), props: Default::default() }],
                objs: vec![],
            };
            let pending = vec![
                first,
                typed(vec![at, 0, 1, 0], 0, "a"),
                typed(vec![at, 0, 1, 0], 1, "b"),
                Step::RowIns { s, p: vec![at], row: 1, data: row() },
                typed(vec![at, 1, 0, 0], 0, "c"),
                typed(vec![at, 1, 0, 0], 1, "d"),
            ];
            // another user's paragraph above moves the body's table down
            let remote = [Step::BlockIns { s: body, p: vec![0], block: std::sync::Arc::new(Block::Para(Default::default())) }];
            let mut d = base.clone();
            crate::apply::apply(&mut d, &remote[0]).expect("remote");
            let r = rebase_apply(&[1, 2, 3, 4, 5, 6], &pending, &remote, &mut d);
            assert!(r.dropped.is_empty() && r.failed.is_empty(), "{s:?}: {:?} {:?}", r.dropped, r.failed);
            let blocks = if s == body { &d.body[2] } else { &d.parts[&77].blocks[0] };
            let t = blocks.as_table().expect("table");
            let text = |r: usize, c: usize| t.rows[r].cells[c].blocks[0].as_para().expect("para").text.clone();
            assert_eq!((t.rows.len(), text(0, 1), text(1, 0)), (3, "ab".into(), "cd".into()));
        }
    }
}
