//! Per-line settings of a sheet axis (column widths, row heights, hidden, outline, line style),
//! kept as runs of equal lines.
//!
//! A file can give one setting to thousands of lines at once (Excel writes
//! `<col min="27" max="16384" style="5"/>` for columns formatted to the end of the sheet). One
//! map entry per line made that 16,358 entries in every such sheet; a run is one entry. The map
//! behaves as a `BTreeMap<u32, LineInfo>` with one entry per line, except that iteration yields
//! the line by value.

use std::collections::BTreeMap;
use std::ops::{Bound, RangeBounds};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::features::LineInfo;

/// Line → [`LineInfo`], stored as runs of consecutive lines with the same info.
#[derive(Clone, Default)]
pub struct LineMap {
    /// First line of a run → (last line of the run, inclusive; its info). Runs never overlap.
    runs: BTreeMap<u32, (u32, LineInfo)>,
}

/// [`LineMap::entry`]: the line's info, inserted on first use.
pub struct LineEntry<'a> {
    map: &'a mut LineMap,
    line: u32,
}

impl<'a> LineEntry<'a> {
    pub fn or_default(self) -> &'a mut LineInfo {
        self.or_insert(LineInfo::default())
    }
    pub fn or_insert(self, info: LineInfo) -> &'a mut LineInfo {
        if !self.map.contains_key(&self.line) {
            self.map.insert(self.line, info);
        }
        self.map.single(self.line)
    }
}

impl LineMap {
    pub fn new() -> LineMap {
        LineMap::default()
    }

    /// The run holding `line`: (first, last).
    fn run_of(&self, line: u32) -> Option<(u32, u32)> {
        let (&first, &(last, _)) = self.runs.range(..=line).next_back()?;
        (last >= line).then_some((first, last))
    }

    /// Makes `at` the first line of its run, when a run holds it.
    fn split(&mut self, at: u32) {
        let Some((first, last)) = self.run_of(at) else { return };
        if first == at {
            return;
        }
        if let Some(run) = self.runs.get_mut(&first) {
            run.0 = at - 1;
            let info = run.1;
            self.runs.insert(at, (last, info));
        }
    }

    /// Joins the run starting at `first` with the runs right before and after it when their info
    /// is the same.
    fn join(&mut self, first: u32) {
        let mut first = first;
        if let Some((&pf, &(pl, pinfo))) = first.checked_sub(1).and_then(|p| self.runs.range(..=p).next_back())
            && pl.checked_add(1) == Some(first)
            && self.runs.get(&first).is_some_and(|r| r.1 == pinfo)
            && let Some((last, _)) = self.runs.remove(&first)
        {
            self.runs.insert(pf, (last, pinfo));
            first = pf;
        }
        let Some(&(last, info)) = self.runs.get(&first) else { return };
        if let Some(next) = last.checked_add(1)
            && self.runs.get(&next).is_some_and(|r| r.1 == info)
            && let Some((nl, _)) = self.runs.remove(&next)
        {
            self.runs.insert(first, (nl, info));
        }
    }

    /// The info of `line` alone in its run, to be changed; the line must be in the map.
    fn single(&mut self, line: u32) -> &mut LineInfo {
        self.split(line);
        if let Some(next) = line.checked_add(1) {
            self.split(next);
        }
        // `line` is in the map (the callers check), so the run starting at it exists.
        &mut self.runs.entry(line).or_insert((line, LineInfo::default())).1
    }

    pub fn get(&self, line: &u32) -> Option<&LineInfo> {
        let (_, (last, info)) = self.runs.range(..=*line).next_back()?;
        (*last >= *line).then_some(info)
    }
    pub fn contains_key(&self, line: &u32) -> bool {
        self.get(line).is_some()
    }
    pub fn get_mut(&mut self, line: &u32) -> Option<&mut LineInfo> {
        if self.contains_key(line) { Some(self.single(*line)) } else { None }
    }
    pub fn entry(&mut self, line: u32) -> LineEntry<'_> {
        LineEntry { map: self, line }
    }
    pub fn insert(&mut self, line: u32, info: LineInfo) -> Option<LineInfo> {
        let old = self.get(&line).copied();
        match old {
            Some(_) => *self.single(line) = info,
            None => {
                self.runs.insert(line, (line, info));
            }
        }
        self.join(line);
        old
    }
    /// Sets lines `first..=last` to `info` (one run).
    pub fn insert_span(&mut self, first: u32, last: u32, info: LineInfo) {
        if last < first {
            return;
        }
        self.split(first);
        if let Some(next) = last.checked_add(1) {
            self.split(next);
        }
        let inside: Vec<u32> = self.runs.range(first..=last).map(|(&f, _)| f).collect();
        for f in inside {
            self.runs.remove(&f);
        }
        self.runs.insert(first, (last, info));
        self.join(first);
    }
    pub fn remove(&mut self, line: &u32) -> Option<LineInfo> {
        let info = *self.get(line)?;
        self.single(*line);
        self.runs.remove(line);
        Some(info)
    }
    pub fn clear(&mut self) {
        self.runs.clear();
    }
    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }
    /// Lines in the map (not runs).
    pub fn len(&self) -> usize {
        self.runs.iter().map(|(&f, &(l, _))| (l - f) as usize + 1).sum()
    }
    /// Runs: (first line, last line inclusive, info), in order. Adjacent runs may have the same info.
    pub fn runs(&self) -> impl DoubleEndedIterator<Item = (u32, u32, &LineInfo)> + '_ {
        self.runs.iter().map(|(&f, (l, i))| (f, *l, i))
    }
    /// Every line in the map with its info, in order.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (u32, &LineInfo)> + '_ {
        self.range(..)
    }
    pub fn keys(&self) -> impl DoubleEndedIterator<Item = u32> + '_ {
        self.iter().map(|(l, _)| l)
    }
    pub fn values(&self) -> impl DoubleEndedIterator<Item = &LineInfo> + '_ {
        self.iter().map(|(_, i)| i)
    }
    /// The lines of `range` in the map, in order.
    pub fn range(&self, range: impl RangeBounds<u32>) -> impl DoubleEndedIterator<Item = (u32, &LineInfo)> + '_ {
        let lo = match range.start_bound() {
            Bound::Included(&a) => Some(a),
            Bound::Excluded(&a) => a.checked_add(1),
            Bound::Unbounded => Some(0),
        };
        let hi = match range.end_bound() {
            Bound::Included(&b) => Some(b),
            Bound::Excluded(&b) => b.checked_sub(1),
            Bound::Unbounded => Some(u32::MAX),
        };
        let (lo, hi) = match (lo, hi) {
            (Some(lo), Some(hi)) if lo <= hi => (lo, hi),
            _ => (1, 0),
        };
        let start = if lo > hi { None } else { self.run_of(lo).map(|(f, _)| f) };
        let runs = if lo > hi { self.runs.range(1..1) } else { self.runs.range(start.unwrap_or(lo)..=hi) };
        runs.flat_map(move |(&f, (l, i))| (f.max(lo)..=(*l).min(hi)).map(move |line| (line, i)))
    }
    /// Every run's info once, to be changed: for a change that depends on the info alone, the
    /// same as changing each line.
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut LineInfo> + '_ {
        self.runs.values_mut().map(|(_, i)| i)
    }
    /// Keeps the lines for which `keep` is true; `keep` may change a line's info.
    pub fn retain(&mut self, mut keep: impl FnMut(&u32, &mut LineInfo) -> bool) {
        let old = std::mem::take(&mut self.runs);
        for (first, (last, info)) in old {
            for line in first..=last {
                let mut i = info;
                if keep(&line, &mut i) {
                    self.insert(line, i);
                }
            }
        }
    }
}

impl PartialEq for LineMap {
    /// Line by line: the same lines can be split into runs differently.
    fn eq(&self, other: &LineMap) -> bool {
        self.iter().eq(other.iter())
    }
}

impl std::fmt::Debug for LineMap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map().entries(self.runs.iter().map(|(&first, (last, info))| ((first, *last), info))).finish()
    }
}

impl FromIterator<(u32, LineInfo)> for LineMap {
    fn from_iter<I: IntoIterator<Item = (u32, LineInfo)>>(iter: I) -> LineMap {
        let mut m = LineMap::new();
        m.extend(iter);
        m
    }
}

impl Extend<(u32, LineInfo)> for LineMap {
    fn extend<I: IntoIterator<Item = (u32, LineInfo)>>(&mut self, iter: I) {
        for (line, info) in iter {
            self.insert(line, info);
        }
    }
}

impl<const N: usize> From<[(u32, LineInfo); N]> for LineMap {
    fn from(a: [(u32, LineInfo); N]) -> LineMap {
        a.into_iter().collect()
    }
}

/// Serialized as the line → info map it stands for (the format of a `BTreeMap<u32, LineInfo>`).
impl Serialize for LineMap {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_map(self.iter())
    }
}

impl<'de> Deserialize<'de> for LineMap {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<LineMap, D::Error> {
        Ok(BTreeMap::<u32, LineInfo>::deserialize(d)?.into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(n: u8) -> LineInfo {
        LineInfo { outline: n, ..LineInfo::default() }
    }

    /// Random edits give, line by line, what a `BTreeMap` gives.
    #[test]
    fn behaves_like_a_map_of_lines() {
        let mut seed = 7u64;
        let mut next = |n: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        for _ in 0..40 {
            let (mut m, mut b) = (LineMap::new(), BTreeMap::<u32, LineInfo>::new());
            for _ in 0..300 {
                let line = next(40) as u32;
                let i = info(next(3) as u8);
                match next(7) {
                    0 | 1 => assert_eq!(m.insert(line, i), b.insert(line, i)),
                    2 => assert_eq!(m.remove(&line), b.remove(&line)),
                    3 => {
                        let last = line + next(10) as u32;
                        m.insert_span(line, last, i);
                        for l in line..=last {
                            b.insert(l, i);
                        }
                    }
                    4 => {
                        m.entry(line).or_default().hidden ^= true;
                        b.entry(line).or_default().hidden ^= true;
                    }
                    5 => {
                        if let (Some(x), Some(y)) = (m.get_mut(&line), b.get_mut(&line)) {
                            x.collapsed = true;
                            y.collapsed = true;
                        }
                    }
                    _ => {
                        let cut = next(40) as u32;
                        m.retain(|&l, i| {
                            i.custom = l % 2 == 0;
                            l != cut
                        });
                        b.retain(|&l, i| {
                            i.custom = l % 2 == 0;
                            l != cut
                        });
                    }
                }
                assert!(m.iter().eq(b.iter().map(|(&l, i)| (l, i))));
                assert_eq!(m.len(), b.len());
                let (a, z) = (next(45) as u32, next(45) as u32);
                assert!(m.range(a..z.max(a)).eq(b.range(a..z.max(a)).map(|(&l, i)| (l, i))));
                assert!(m.range(..=a).rev().eq(b.range(..=a).rev().map(|(&l, i)| (l, i))));
                assert_eq!(m.get(&a), b.get(&a));
            }
            let json = serde_json::to_string(&m).unwrap_or_default();
            assert_eq!(json, serde_json::to_string(&b).unwrap_or_default());
            assert_eq!(serde_json::from_str::<LineMap>(&json).ok(), Some(m));
        }
    }

    #[test]
    fn a_span_is_one_run_and_edits_split_it() {
        let mut m = LineMap::new();
        m.insert_span(26, 16383, info(1));
        assert_eq!(m.runs().count(), 1);
        assert_eq!(m.len(), 16358);
        assert_eq!(m.get(&16383), Some(&info(1)));
        assert_eq!(m.get(&25), None);
        m.entry(100).or_default().hidden = true;
        assert_eq!(m.runs().count(), 3);
        m.insert(100, info(1));
        assert_eq!(m.runs().count(), 1, "equal neighbours join again");
        m.remove(&26);
        assert_eq!(m.range(..30).map(|(l, _)| l).collect::<Vec<_>>(), vec![27, 28, 29]);
        assert_eq!(m.range(16383..).count(), 1);
        assert_eq!(m.range(16384..).count(), 0);
    }
}
