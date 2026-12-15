//! Capture what a command did as steps, by diffing the model before and after it (PLAN 5.2, D2, F3).
//!
//! Blocks untouched by a command are pointer-equal (`Arc`), so only the changed region is looked at. Inside a run of changed
//! paragraphs the texts are aligned as one character stream with a paragraph-boundary token (a deleted boundary is a join,
//! an inserted one a split); the formatting, objects and paragraph properties are then fixed up from the target. Every
//! paragraph is checked against the target after its steps; a mismatch falls back to replacing the block (coarse, counted).
use std::collections::HashMap;
use std::sync::Arc;

use wordcraft_doc::para::OBJ;
use wordcraft_doc::{Block, Cell, Document, Paragraph, Run, StoryRef, Table};

use crate::apply::{self, para_del, para_fmt, para_ins, para_obj, para_props};
use crate::delta;
use crate::step::{P, Step};

#[derive(Default, Debug, Clone)]
pub struct Capture {
    pub steps: Vec<Step>,
    /// Blocks replaced whole because no finer form reproduced them.
    pub coarse: usize,
}

const BOUNDARY: u32 = 0xFFFF_FFFF;

struct Cx {
    out: Vec<Step>,
    coarse: usize,
    /// Force the coarse form everywhere (the retry when the fine capture did not reproduce `after`).
    coarse_only: bool,
}

pub fn capture(before: &Document, after: &Document) -> Capture {
    capture_mode(before, after, false)
}

/// Capture and check: apply the steps to a copy of `before` and compare with `after`; on a mismatch retry coarse.
/// Returns the capture and whether it is exact (`false` = even the coarse form missed: a capture bug).
pub fn capture_checked(before: &Document, after: &Document) -> (Capture, bool) {
    let c = capture_mode(before, after, false);
    if c.steps.is_empty() && doc_eq(before, after) {
        return (c, true);
    }
    // checked as every replica applies a group: all of it, then the engine invariant
    let replay = |c: &Capture| {
        let mut d = before.clone();
        apply::apply_all(&mut d, &c.steps).is_ok() && {
            apply::settle(&mut d);
            doc_eq(&d, after)
        }
    };
    if replay(&c) {
        return (c, true);
    }
    let c = capture_mode(before, after, true);
    let ok = replay(&c);
    (c, ok)
}

/// `a == b`, with blocks that are the same `Arc` skipped (the derived `PartialEq` compares every block's content; a keystroke's
/// check must not walk a 100-page document). Every field is named, so a field upstream adds fails to compile here.
pub fn doc_eq(a: &Document, b: &Document) -> bool {
    fn blocks(x: &[Arc<Block>], y: &[Arc<Block>]) -> bool {
        x.len() == y.len() && x.iter().zip(y).all(|(p, q)| Arc::ptr_eq(p, q) || p == q)
    }
    let Document {
        body,
        last_section,
        parts,
        styles,
        numbering,
        comments,
        revisions,
        settings,
        core,
        sources,
        custom_props,
        footnote_separators,
        endnote_separators,
        media,
        passthrough,
        glossary,
    } = a;
    let parts_eq = parts.len() == b.parts.len()
        && parts.iter().zip(&b.parts).all(|((ka, pa), (kb, pb))| {
            let wordcraft_doc::Part { kind, blocks: bl, body: tb } = pa;
            ka == kb && *kind == pb.kind && blocks(bl, &pb.blocks) && *tb == pb.body
        });
    blocks(body, &b.body)
        && parts_eq
        && *last_section == b.last_section
        && *styles == b.styles
        && *numbering == b.numbering
        && *comments == b.comments
        && *revisions == b.revisions
        && *settings == b.settings
        && *core == b.core
        && *sources == b.sources
        && *custom_props == b.custom_props
        && *footnote_separators == b.footnote_separators
        && *endnote_separators == b.endnote_separators
        && *media == b.media
        && *passthrough == b.passthrough
        && *glossary == b.glossary
}

pub fn capture_mode(before: &Document, after: &Document, coarse_only: bool) -> Capture {
    let mut cx = Cx { out: Vec::new(), coarse: 0, coarse_only };
    // Parts added or replaced whole first (stories below may point into them), removed last.
    let mut part_story = Vec::new();
    for (id, np) in &after.parts {
        match before.parts.get(id) {
            None => cx.out.push(Step::PartSet { id: *id, part: Some(Box::new(np.clone())) }),
            Some(op) if coarse_only || op.kind != np.kind || op.body != np.body => {
                cx.out.push(Step::PartSet { id: *id, part: Some(Box::new(np.clone())) })
            }
            Some(op) => part_story.push((*id, op, np)),
        }
    }
    doc_level(&mut cx, before, after);
    container(&mut cx, StoryRef::Body, &[], &before.body, &after.body);
    for (id, op, np) in part_story {
        container(&mut cx, StoryRef::Part(id), &[], &op.blocks, &np.blocks);
    }
    for id in before.parts.keys().filter(|k| !after.parts.contains_key(*k)) {
        cx.out.push(Step::PartSet { id: *id, part: None });
    }
    Capture { steps: cx.out, coarse: cx.coarse }
}

/// Document-level fields: keyed lists entry by entry (so two users adding a list, a style or a revision at once both keep
/// theirs), maps by key, the rest whole. In the coarse retry the keyed lists go whole too.
fn doc_level(cx: &mut Cx, before: &Document, after: &Document) {
    for k in apply::doc_fields_changed(before, after) {
        cx.out.push(Step::DocSet { key: k.to_string(), value: apply::doc_field(after, k) });
    }
    let (bs, as_) = (&before.styles, &after.styles);
    if bs != as_ {
        let rest_same = bs.default_chr == as_.default_chr
            && bs.default_para == as_.default_para
            && bs.default_para_present == as_.default_para_present
            && bs.latent_styles == as_.latent_styles;
        match (rest_same && !cx.coarse_only).then(|| keyed(&bs.styles, &as_.styles, |s| s.id.clone())).flatten() {
            Some(v) => cx.out.extend(v.into_iter().map(|(id, at, x)| Step::StyleSet { id, at, style: x.map(Box::new) })),
            None => cx.out.push(Step::DocSet { key: "styles".into(), value: apply::doc_field(after, "styles") }),
        }
    }
    if before.numbering != after.numbering {
        let (bn, an) = (&before.numbering, &after.numbering);
        let a = keyed(&bn.abstracts, &an.abstracts, |x| x.id);
        let n = keyed(&bn.nums, &an.nums, |x| x.id);
        match (a, n, cx.coarse_only) {
            (Some(a), Some(n), false) => {
                // definitions before the instances that point at them, removals of definitions last
                let (a_del, a_set): (Vec<_>, Vec<_>) = a.into_iter().partition(|x| x.2.is_none());
                cx.out.extend(a_set.into_iter().map(|(id, at, def)| Step::AbsSet { id, at, def }));
                cx.out.extend(n.into_iter().map(|(id, at, num)| Step::NumSet { id, at, num }));
                cx.out.extend(a_del.into_iter().map(|(id, at, def)| Step::AbsSet { id, at, def }));
            }
            _ => cx.out.push(Step::DocSet { key: "numbering".into(), value: apply::doc_field(after, "numbering") }),
        }
    }
    if before.revisions != after.revisions {
        if cx.coarse_only {
            cx.out.push(Step::DocSet { key: "revisions".into(), value: apply::doc_field(after, "revisions") });
        } else {
            for (id, r) in after.revisions.ids() {
                if before.revisions.get(id as usize) != Some(r) {
                    cx.out.push(Step::RevSet { id, rev: Some(r.clone()) });
                }
            }
            for (id, _) in before.revisions.ids().filter(|(id, _)| after.revisions.get(*id as usize).is_none()) {
                cx.out.push(Step::RevSet { id, rev: None });
            }
        }
    }
    if before.comments != after.comments {
        for (id, c) in &after.comments {
            if before.comments.get(id) != Some(c) {
                cx.out.push(Step::CommentSet { id: *id, c: Some(c.clone()) });
            }
        }
        for id in before.comments.keys().filter(|k| !after.comments.contains_key(*k)) {
            cx.out.push(Step::CommentSet { id: *id, c: None });
        }
    }
    for (pass, a, b) in [(false, &before.media, &after.media), (true, &before.passthrough, &after.passthrough)] {
        if a != b {
            for (k, v) in b {
                if a.get(k).is_none_or(|x| !Arc::ptr_eq(x, v) && x != v) {
                    cx.out.push(Step::MediaSet { pass, key: k.clone(), b64: Some(v.clone()) });
                }
            }
            for k in a.keys().filter(|k| !b.contains_key(*k)) {
                cx.out.push(Step::MediaSet { pass, key: k.clone(), b64: None });
            }
        }
    }
}

/// Entry steps `(id, at, value)` turning the keyed list `old` into `new`: removals, then replacements and insertions in
/// `new`'s order (an insertion's `at` is its index in `new`). `None` when ids repeat or surviving entries changed order
/// (then the caller sends the whole field).
pub(crate) fn keyed<T: Clone + PartialEq, K: Clone + Ord>(old: &[T], new: &[T], key: impl Fn(&T) -> K) -> Option<Vec<(K, usize, Option<T>)>> {
    use std::collections::BTreeMap;
    let om: BTreeMap<K, usize> = old.iter().enumerate().map(|(i, x)| (key(x), i)).collect();
    let nm: BTreeMap<K, usize> = new.iter().enumerate().map(|(i, x)| (key(x), i)).collect();
    if om.len() != old.len() || nm.len() != new.len() {
        return None;
    }
    // surviving entries keep their relative order
    let kept: Vec<usize> = new.iter().filter_map(|x| om.get(&key(x)).copied()).collect();
    if kept.windows(2).any(|w| w[0] > w[1]) {
        return None;
    }
    let mut out: Vec<(K, usize, Option<T>)> = old.iter().filter(|x| !nm.contains_key(&key(x))).map(|x| (key(x), 0, None)).collect();
    for (j, x) in new.iter().enumerate() {
        match om.get(&key(x)) {
            Some(&i) if old[i] == *x => {}
            _ => out.push((key(x), j, Some(x.clone()))),
        }
    }
    Some(out)
}

fn same(a: &Arc<Block>, b: &Arc<Block>) -> bool {
    Arc::ptr_eq(a, b) || a == b
}

fn path(prefix: &[u32], i: usize) -> P {
    let mut p = prefix.to_vec();
    p.push(i as u32);
    p
}

/// Diff one block list (a story or a cell).
fn container(cx: &mut Cx, s: StoryRef, prefix: &[u32], old: &[Arc<Block>], new: &[Arc<Block>]) {
    let mut pre = 0;
    while pre < old.len() && pre < new.len() && same(&old[pre], &new[pre]) {
        pre += 1;
    }
    let mut suf = 0;
    while suf < old.len() - pre && suf < new.len() - pre && same(&old[old.len() - 1 - suf], &new[new.len() - 1 - suf]) {
        suf += 1;
    }
    let (om, nm) = (&old[pre..old.len() - suf], &new[pre..new.len() - suf]);
    if om.is_empty() && nm.is_empty() {
        return;
    }
    if cx.coarse_only {
        coarse(cx, s, prefix, pre, om, nm);
        return;
    }
    // Unchanged blocks inside the middle (pointer-equal) are anchors; the gaps between them are diffed back to front so
    // the indices of the gaps before stay valid.
    let mut gaps = Vec::new();
    if om.len() > 1 || nm.len() > 1 {
        let ids: HashMap<*const Block, u64> = om.iter().enumerate().map(|(i, b)| (Arc::as_ptr(b), i as u64)).collect();
        let ok: Vec<u64> = (0..om.len() as u64).collect();
        let nk: Vec<u64> = nm.iter().enumerate().map(|(j, b)| ids.get(&Arc::as_ptr(b)).copied().unwrap_or(u64::MAX - j as u64)).collect();
        let m = seq_diff::matches(&ok, &nk);
        let (mut pi, mut pj) = (0, 0);
        for (i, j) in m.into_iter().chain(std::iter::once((om.len(), nm.len()))) {
            if i > pi || j > pj {
                gaps.push((pi, i, pj, j));
            }
            pi = i + 1;
            pj = j + 1;
        }
    } else {
        gaps.push((0, om.len(), 0, nm.len()));
    }
    for (a, b, c, d) in gaps.into_iter().rev() {
        gap(cx, s, prefix, pre + a, &om[a..b], &nm[c..d]);
    }
}

fn coarse(cx: &mut Cx, s: StoryRef, prefix: &[u32], i0: usize, om: &[Arc<Block>], nm: &[Arc<Block>]) {
    for _ in 0..om.len() {
        cx.out.push(Step::BlockDel { s, p: path(prefix, i0) });
    }
    for (k, b) in nm.iter().enumerate() {
        cx.out.push(Step::BlockIns { s, p: path(prefix, i0 + k), block: b.clone() });
    }
    cx.coarse += om.len().max(nm.len());
}

/// A gap of changed blocks: paired tables (same count on both sides, in order) are diffed in place; the paragraphs between
/// them as one stream; unpaired tables are deleted or inserted.
fn gap(cx: &mut Cx, s: StoryRef, prefix: &[u32], i0: usize, om: &[Arc<Block>], nm: &[Arc<Block>]) {
    let ot: Vec<usize> = om.iter().enumerate().filter(|(_, b)| matches!(***b, Block::Table(_))).map(|(i, _)| i).collect();
    let nt: Vec<usize> = nm.iter().enumerate().filter(|(_, b)| matches!(***b, Block::Table(_))).map(|(i, _)| i).collect();
    let pairs: Vec<(usize, usize)> = if ot.len() == nt.len() { ot.iter().copied().zip(nt.iter().copied()).collect() } else { Vec::new() };
    // Segments between paired tables, processed from the last.
    let mut bounds_o = vec![0];
    let mut bounds_n = vec![0];
    for (a, b) in &pairs {
        bounds_o.push(*a);
        bounds_n.push(*b);
    }
    let k = pairs.len();
    for seg in (0..=k).rev() {
        let os = if seg == 0 { 0 } else { bounds_o[seg] + 1 };
        let oe = if seg == k { om.len() } else { bounds_o[seg + 1] };
        let ns = if seg == 0 { 0 } else { bounds_n[seg] + 1 };
        let ne = if seg == k { nm.len() } else { bounds_n[seg + 1] };
        segment(cx, s, prefix, i0 + os, &om[os..oe], &nm[ns..ne]);
        if seg > 0 {
            let (a, b) = pairs[seg - 1];
            if let (Block::Table(ta), Block::Table(tb)) = (&*om[a], &*nm[b]) {
                table(cx, s, &path(prefix, i0 + a), ta, tb, &nm[b]);
            }
        }
    }
}

fn segment(cx: &mut Cx, s: StoryRef, prefix: &[u32], i0: usize, om: &[Arc<Block>], nm: &[Arc<Block>]) {
    // Unpaired old tables go first (back to front).
    for (j, b) in om.iter().enumerate().rev() {
        if matches!(**b, Block::Table(_)) {
            cx.out.push(Step::BlockDel { s, p: path(prefix, i0 + j) });
        }
    }
    let ro: Vec<&Paragraph> = om.iter().filter_map(|b| b.as_para()).collect();
    let rn: Vec<&Arc<Block>> = nm.iter().filter(|b| matches!(***b, Block::Para(_))).collect();
    if ro.is_empty() {
        for (k, b) in rn.iter().enumerate() {
            cx.out.push(Step::BlockIns { s, p: path(prefix, i0 + k), block: (*b).clone() });
        }
    } else if rn.is_empty() {
        for _ in 0..ro.len() {
            cx.out.push(Step::BlockDel { s, p: path(prefix, i0) });
        }
    } else {
        stream(cx, s, prefix, i0, &ro, &rn);
    }
    for (j, b) in nm.iter().enumerate() {
        if matches!(**b, Block::Table(_)) {
            cx.out.push(Step::BlockIns { s, p: path(prefix, i0 + j), block: b.clone() });
        }
    }
}

fn tokens(ps: &[&Paragraph]) -> Vec<u32> {
    let mut t = Vec::with_capacity(ps.iter().map(|p| p.text.len() + 1).sum());
    for (k, p) in ps.iter().enumerate() {
        if k > 0 {
            t.push(BOUNDARY);
        }
        t.extend(p.text.chars().map(|c| c as u32));
    }
    t
}

fn tok_len(t: u32) -> usize {
    char::from_u32(t).map(|c| c.len_utf8()).unwrap_or(0)
}

/// The text, runs and objects of `np` over `a..b` (bytes), for a `TextIns`.
fn slice(np: &Paragraph, a: usize, b: usize) -> (String, Vec<Run>, Vec<wordcraft_doc::InlineObject>) {
    let text = np.text[a..b].to_string();
    let mut runs = Vec::new();
    for (r, props) in np.run_ranges() {
        let (x, y) = (r.start.max(a), r.end.min(b));
        if y > x {
            runs.push(Run { len: y - x, props: props.clone() });
        }
    }
    let k0 = np.text[..a].chars().filter(|c| *c == OBJ).count();
    let n = text.chars().filter(|c| *c == OBJ).count();
    let objs = np.objects.get(k0..k0 + n).map(|o| o.to_vec()).unwrap_or_default();
    (text, runs, objs)
}

/// Paragraph runs `ro` (at `i0..`) become `rn`: text and boundary edits, then per-paragraph fix-ups, then a check.
fn stream(cx: &mut Cx, s: StoryRef, prefix: &[u32], i0: usize, ro: &[&Paragraph], rn: &[&Arc<Block>]) {
    let rnp: Vec<&Paragraph> = rn.iter().filter_map(|b| b.as_para()).collect();
    let start = cx.out.len();
    let (ot, nt) = (tokens(ro), tokens(&rnp));
    // Alignment: common prefix and suffix, the middle by seq-diff (patience, bounded Myers).
    let mut pre = 0;
    while pre < ot.len() && pre < nt.len() && ot[pre] == nt[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < ot.len() - pre && suf < nt.len() - pre && ot[ot.len() - 1 - suf] == nt[nt.len() - 1 - suf] {
        suf += 1;
    }
    let mut m: Vec<(usize, usize)> = (0..pre).map(|i| (i, i)).collect();
    let (om, nm) = (&ot[pre..ot.len() - suf], &nt[pre..nt.len() - suf]);
    if !om.is_empty() && !nm.is_empty() {
        let mm = myers(om, nm, 1024).unwrap_or_else(|| seq_diff::matches(om, nm));
        m.extend(mm.into_iter().map(|(i, j)| (i + pre, j + pre)));
    }
    m.extend((0..suf).map(|k| (ot.len() - suf + k, nt.len() - suf + k)));

    let mut scratch: Vec<Paragraph> = ro.iter().map(|p| (*p).clone()).collect();
    let (mut k, mut off) = (0usize, 0usize); // cursor in the scratch (evolving)
    let (mut nk, mut noff) = (0usize, 0usize); // cursor in the target
    let (mut pi, mut pj) = (0usize, 0usize);
    let mut ok = true;
    for (i, j) in m.into_iter().chain(std::iter::once((ot.len(), nt.len()))) {
        // deletions ot[pi..i]
        let mut x = pi;
        while x < i {
            if ot[x] == BOUNDARY {
                cx.out.push(Step::Join { s, p: path(prefix, i0 + k), at: scratch[k].text.len() });
                let next = scratch.remove(k + 1);
                scratch[k].append(next);
                x += 1;
            } else {
                let mut bytes = 0;
                while x < i && ot[x] != BOUNDARY {
                    bytes += tok_len(ot[x]);
                    x += 1;
                }
                cx.out.push(Step::TextDel { s, p: path(prefix, i0 + k), from: off, to: off + bytes });
                ok &= para_del(&mut scratch[k], off, off + bytes).is_ok();
            }
        }
        // insertions nt[pj..j]
        let mut y = pj;
        while y < j {
            if nt[y] == BOUNDARY {
                cx.out.push(Step::Split { s, p: path(prefix, i0 + k), off });
                let tail = scratch[k].split_off(off);
                match tail {
                    Ok(t) => scratch.insert(k + 1, t),
                    Err(_) => ok = false,
                }
                k += 1;
                off = 0;
                nk += 1;
                noff = 0;
                y += 1;
            } else {
                let mut bytes = 0;
                while y < j && nt[y] != BOUNDARY {
                    bytes += tok_len(nt[y]);
                    y += 1;
                }
                let (text, runs, objs) = slice(rnp[nk], noff, noff + bytes);
                ok &= para_ins(&mut scratch[k], off, &text, &runs, &objs).is_ok();
                cx.out.push(Step::TextIns { s, p: path(prefix, i0 + k), off, text, runs, objs });
                off += bytes;
                noff += bytes;
            }
        }
        if i < ot.len() {
            if ot[i] == BOUNDARY {
                k += 1;
                off = 0;
                nk += 1;
                noff = 0;
            } else {
                off += tok_len(ot[i]);
                noff += tok_len(ot[i]);
            }
        }
        pi = i + 1;
        pj = j + 1;
    }
    if !ok || scratch.len() != rnp.len() {
        // The stream walk itself failed (never expected): replace the run of blocks.
        cx.out.truncate(start);
        for _ in 0..ro.len() {
            cx.out.push(Step::BlockDel { s, p: path(prefix, i0) });
        }
        for (k, b) in rn.iter().enumerate() {
            cx.out.push(Step::BlockIns { s, p: path(prefix, i0 + k), block: (*b).clone() });
        }
        cx.coarse += rnp.len();
        return;
    }
    for (k, (sp, target)) in scratch.iter_mut().zip(rn.iter()).enumerate() {
        let np = target.as_para().expect("para");
        fixup(cx, s, &path(prefix, i0 + k), sp, np, target);
    }
}

/// Make `sp` (same text as `np`) equal to `np`: objects, run formatting, paragraph properties, mark, section.
fn fixup(cx: &mut Cx, s: StoryRef, p: &P, sp: &mut Paragraph, np: &Paragraph, target: &Arc<Block>) {
    if sp.text != np.text {
        cx.out.push(Step::BlockSet { s, p: p.clone(), block: target.clone() });
        cx.coarse += 1;
        return;
    }
    if sp.objects != np.objects {
        let offs = sp.object_offsets();
        for (k, (a, b)) in sp.objects.clone().iter().zip(np.objects.iter()).enumerate() {
            if a != b {
                cx.out.push(Step::ObjSet { s, p: p.clone(), off: offs[k], obj: b.clone() });
                let _ = para_obj(sp, offs[k], b);
            }
        }
    }
    if sp.runs != np.runs {
        // Cut both run lists at every boundary; each piece where the formatting differs gets a delta; neighbours with the
        // same delta are merged.
        let mut cuts: Vec<usize> = sp.run_ranges().map(|(r, _)| r.end).chain(np.run_ranges().map(|(r, _)| r.end)).collect();
        cuts.push(0);
        cuts.sort_unstable();
        cuts.dedup();
        let mut pending: Vec<(usize, usize, serde_json::Map<String, serde_json::Value>, Vec<String>)> = Vec::new();
        for w in cuts.windows(2) {
            let (a, b) = (w[0], w[1]);
            let (pa, pb) = (sp.props_of_char(a), np.props_of_char(a));
            if pa == pb {
                continue;
            }
            let (set, clear) = delta::diff(pa, pb);
            match pending.last_mut() {
                Some(l) if l.1 == a && l.2 == set && l.3 == clear => l.1 = b,
                _ => pending.push((a, b, set, clear)),
            }
        }
        for (a, b, set, clear) in pending {
            let _ = para_fmt(sp, a, b, &set, &clear);
            cx.out.push(Step::TextFmt { s, p: p.clone(), from: a, to: b, set, clear });
        }
        if sp.runs != np.runs {
            // The delta did not reproduce it (a field that does not round-trip through serde): whole props per run.
            for (r, props) in np.run_ranges() {
                let _ = para_props(sp, r.start, r.end, props);
                cx.out.push(Step::TextProps { s, p: p.clone(), from: r.start, to: r.end, props: props.clone() });
            }
        }
    }
    if sp.props != np.props {
        let (set, clear) = delta::diff(&sp.props, &np.props);
        delta::apply(&mut sp.props, &set, &clear);
        cx.out.push(Step::ParaFmt { s, p: p.clone(), set, clear });
    }
    if sp.mark != np.mark {
        sp.mark = np.mark.clone();
        cx.out.push(Step::ParaMark { s, p: p.clone(), mark: np.mark.clone() });
    }
    if sp.section != np.section {
        sp.section = np.section.clone();
        cx.out.push(Step::ParaSect { s, p: p.clone(), sect: np.section.clone() });
    }
    if *sp != *np {
        cx.out.push(Step::BlockSet { s, p: p.clone(), block: target.clone() });
        cx.coarse += 1;
    }
}

fn table(cx: &mut Cx, s: StoryRef, tp: &P, ot: &Table, nt: &Table, target: &Arc<Block>) {
    let start = cx.out.len();
    let coarse_table = |cx: &mut Cx| {
        cx.out.truncate(start);
        cx.out.push(Step::BlockSet { s, p: tp.clone(), block: target.clone() });
        cx.coarse += 1;
    };
    // Rows: common prefix and suffix by equality; the middle paired in order, the rest inserted or deleted.
    let (no, nn) = (ot.rows.len(), nt.rows.len());
    let mut pre = 0;
    while pre < no && pre < nn && ot.rows[pre] == nt.rows[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < no - pre && suf < nn - pre && ot.rows[no - 1 - suf] == nt.rows[nn - 1 - suf] {
        suf += 1;
    }
    let (mo, mn) = (no - pre - suf, nn - pre - suf);
    let paired_mid = mo.min(mn);
    // (old index, new index) of rows that stay
    let mut paired: Vec<(usize, usize)> = (0..pre).map(|i| (i, i)).collect();
    paired.extend((0..paired_mid).map(|k| (pre + k, pre + k)));
    paired.extend((0..suf).map(|k| (no - suf + k, nn - suf + k)));
    // Columns: every paired row one cell longer (or shorter) at the same index.
    let mut col_op: Option<(bool, usize)> = None;
    let diffs: Vec<isize> = paired.iter().map(|(a, b)| nt.rows[*b].cells.len() as isize - ot.rows[*a].cells.len() as isize).collect();
    // The column index must explain every paired row: the row without that cell is the other row exactly (neighbouring
    // equal cells make the first difference ambiguous, and a wrong index would carry another cell's text).
    let without = |cells: &[Cell], c: usize| -> Vec<Cell> { cells.iter().enumerate().filter(|(i, _)| *i != c).map(|(_, x)| x.clone()).collect() };
    if !paired.is_empty() && diffs.iter().all(|d| *d == 1) {
        let n = nt.rows[paired[0].1].cells.len();
        match (0..n).find(|&c| paired.iter().all(|(a, b)| without(&nt.rows[*b].cells, c) == ot.rows[*a].cells)) {
            Some(c) => col_op = Some((true, c)),
            None => {
                coarse_table(cx);
                return;
            }
        }
    } else if !paired.is_empty() && diffs.iter().all(|d| *d == -1) {
        let n = ot.rows[paired[0].0].cells.len();
        match (0..n).find(|&c| paired.iter().all(|(a, b)| without(&ot.rows[*a].cells, c) == nt.rows[*b].cells)) {
            Some(c) => col_op = Some((false, c)),
            None => {
                coarse_table(cx);
                return;
            }
        }
    } else if diffs.iter().any(|d| *d != 0) {
        coarse_table(cx);
        return;
    }
    // Ragged rows (a merge can leave them): the column index must exist in every paired row, else replace the table.
    let fits = match col_op {
        Some((true, c)) => paired.iter().all(|(_, b)| c < nt.rows[*b].cells.len()),
        Some((false, c)) => paired.iter().all(|(a, _)| c < ot.rows[*a].cells.len()),
        None => true,
    };
    if !fits {
        coarse_table(cx);
        return;
    }
    match col_op {
        Some((true, c)) => {
            let mut cells = vec![Cell::empty(); no];
            for (a, b) in &paired {
                cells[*a] = nt.rows[*b].cells[c].clone();
            }
            cx.out.push(Step::ColIns { s, p: tp.clone(), col: c, cells });
        }
        Some((false, c)) => cx.out.push(Step::ColDel { s, p: tp.clone(), col: c }),
        None => {}
    }
    if mo > mn {
        for _ in 0..(mo - mn) {
            cx.out.push(Step::RowDel { s, p: tp.clone(), row: pre + mn });
        }
    } else {
        for k in mo..mn {
            cx.out.push(Step::RowIns { s, p: tp.clone(), row: pre + k, data: nt.rows[pre + k].clone() });
        }
    }
    for (a, b) in &paired {
        let (ro, rn) = (&ot.rows[*a], &nt.rows[*b]);
        let mut cells: Vec<&Cell> = ro.cells.iter().collect();
        match col_op {
            Some((true, c)) => cells.insert(c.min(cells.len()), &rn.cells[c]),
            Some((false, c)) if c < cells.len() => {
                cells.remove(c);
            }
            _ => {}
        }
        if cells.len() != rn.cells.len() {
            coarse_table(cx);
            return;
        }
        for (j, (co, cn)) in cells.iter().zip(rn.cells.iter()).enumerate() {
            if co.props != cn.props || co.controls != cn.controls {
                cx.out.push(Step::CellMeta { s, p: tp.clone(), row: *b, col: j, props: cn.props.clone(), controls: cn.controls.clone() });
            }
            let mut cp = tp.clone();
            cp.extend([*b as u32, j as u32]);
            container(cx, s, &cp, &co.blocks, &cn.blocks);
        }
        if ro.props != rn.props || ro.controls != rn.controls {
            cx.out.push(Step::RowMeta { s, p: tp.clone(), row: *b, props: rn.props.clone(), controls: rn.controls.clone() });
        }
    }
    if ot.props != nt.props || ot.grid != nt.grid || ot.controls != nt.controls {
        cx.out.push(Step::TableMeta { s, p: tp.clone(), props: nt.props.clone(), grid: nt.grid.clone(), controls: nt.controls.clone() });
    }
}

/// Minimal alignment (Myers O(ND), greedy forward with a trace): the fewest deleted plus inserted tokens, so a capture never
/// deletes and re-inserts text it did not change (patience alignment can, and a re-inserted piece would lose a concurrent
/// edit inside it). `None` when more than `max_d` edits are needed.
pub fn myers(a: &[u32], b: &[u32], max_d: usize) -> Option<Vec<(usize, usize)>> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let max = (n + m) as usize;
    let max_d = max_d.min(max);
    let off = max_d as isize + 1;
    let mut v = vec![0isize; 2 * max_d + 3];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    for d in 0..=max_d as isize {
        trace.push(v.clone());
        let mut k = -d;
        while k <= d {
            let i = (k + off) as usize;
            let mut x = if k == -d || (k != d && v[i - 1] < v[i + 1]) { v[i + 1] } else { v[i - 1] + 1 };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[i] = x;
            if x >= n && y >= m {
                // backtrack
                let mut out = Vec::new();
                let (mut x, mut y) = (n, m);
                for dd in (1..=d).rev() {
                    let vv = &trace[dd as usize];
                    let k = x - y;
                    let i = (k + off) as usize;
                    let down = k == -dd || (k != dd && vv[i - 1] < vv[i + 1]);
                    let pk = if down { k + 1 } else { k - 1 };
                    let px = vv[(pk + off) as usize];
                    let py = px - pk;
                    while x > px.max(0) && y > py.max(0) && (x - 1, y - 1) >= (px, py) && x - 1 >= if down { px } else { px + 1 } {
                        x -= 1;
                        y -= 1;
                        out.push((x as usize, y as usize));
                    }
                    x = px;
                    y = py;
                }
                while x > 0 && y > 0 {
                    x -= 1;
                    y -= 1;
                    out.push((x as usize, y as usize));
                }
                out.reverse();
                return Some(out);
            }
            k += 2;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::myers;

    fn lcs(a: &[u32], b: &[u32]) -> usize {
        let mut t = vec![vec![0usize; b.len() + 1]; a.len() + 1];
        for i in (0..a.len()).rev() {
            for j in (0..b.len()).rev() {
                t[i][j] = if a[i] == b[j] { t[i + 1][j + 1] + 1 } else { t[i + 1][j].max(t[i][j + 1]) };
            }
        }
        t[0][0]
    }

    #[test]
    fn myers_is_minimal_and_valid() {
        let mut seed = 7u64;
        let mut r = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as u32
        };
        for _ in 0..2000 {
            let (la, lb) = (r() % 12, r() % 12);
            let a: Vec<u32> = (0..la).map(|_| r() % 4).collect();
            let b: Vec<u32> = (0..lb).map(|_| r() % 4).collect();
            let m = myers(&a, &b, 64).unwrap();
            assert_eq!(m.len(), lcs(&a, &b), "{a:?} {b:?} {m:?}");
            for w in m.windows(2) {
                assert!(w[0].0 < w[1].0 && w[0].1 < w[1].1);
            }
            for (i, j) in &m {
                assert_eq!(a[*i], b[*j]);
            }
        }
    }
}
