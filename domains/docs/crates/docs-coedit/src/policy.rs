//! The server's step check and stamping (PLAN 10.2, Phase 9 WP8, `docs/phase9/wp8.md`). Pure over the payload: the server holds no
//! document, so the rules read only the steps, the session's level and slot, and the id namespace (an id whose high bits equal the
//! sender's slot was made by the sender, `wordcraft_doc::ids`).
//!
//! - **Level** (from the session's permissions): view sends nothing; comment sends only its own comments (`commentSet`, the comment's
//!   text `partSet`) and comment anchors; review adds text and format steps that carry its own tracked-change marks (and its own
//!   `revSet` records), never an accept or reject; edit sends everything.
//! - **Stamping**: a comment or revision record in the sender's own range must name the session's user as its author (else
//!   `forged`) and gets the server's time as its date; a record of another member's range (an edit session resolving or replying)
//!   keeps the author and date the server stamped when it was made, when it knows them.
use std::collections::BTreeSet;

use serde_json::Value;
use wordcraft_doc::para::OBJ;
use wordcraft_doc::{CharProps, InlineObject, PartKind, Run, StoryRef};

use crate::step::{Step, decode, encode};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    View,
    Comment,
    Review,
    Edit,
}

/// The kind of a stamped record (the server remembers who made which).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Comment,
    Revision,
}

pub struct Who<'a> {
    pub level: Level,
    /// the sender's slot = its id namespace
    pub slot: u32,
    /// the session's display name: the only author the sender may write
    pub name: &'a str,
    /// server time, milliseconds since the epoch
    pub now_ms: u64,
}

/// An accepted payload: `payload` is the stamped form when stamping changed it, `records` the stamps to remember.
#[derive(Debug, Default, PartialEq)]
pub struct Admitted {
    pub payload: Option<Vec<u8>>,
    pub records: Vec<(Kind, u32, String, String)>,
    /// own-range records the sender deleted: the room forgets their stamps
    pub removed: Vec<(Kind, u32)>,
}

/// The slot an id was made in (its high bits; 0 = imported).
pub fn slot_of(id: u32) -> u32 {
    id >> wordcraft_doc::ids::SPACE_BITS
}

fn own(slot: u32, id: u32) -> bool {
    slot != 0 && slot_of(id) == slot
}

/// The initials of a display name: the first letter of each word, upper case, at most three.
fn initials(name: &str) -> String {
    name.split_whitespace().filter_map(|w| w.chars().next()).flat_map(char::to_uppercase).take(3).collect()
}

/// ISO 8601 UTC, as the engine writes dates.
pub fn iso(ms: u64) -> String {
    let secs = ms / 1000;
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let t = secs % 86_400;
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", t / 3600, t / 60 % 60, t % 60)
}

fn is_own_mark(r: Option<u32>, slot: u32) -> bool {
    r.is_some_and(|r| own(slot, r))
}

/// Run props below edit level: marks of the sender's own insertion only (`ins` own; no `del`, no `fmtChange` that could name another
/// author); with `tracked` false (comment anchors) no props at all.
fn run_ok(p: &CharProps, slot: u32, tracked: bool) -> bool {
    if tracked { is_own_mark(p.ins, slot) && p.del.is_none() && p.fmt_change.is_none() } else { p.is_empty() }
}

fn anchor_ok(o: &InlineObject, slot: u32) -> bool {
    !matches!(o, InlineObject::CommentStart { id } | InlineObject::CommentEnd { id } if !own(slot, *id))
}

fn anchors_only(text: &str, objs: &[InlineObject], runs: &[Run], slot: u32) -> bool {
    !objs.is_empty()
        && text.chars().all(|c| c == OBJ)
        && text.chars().count() == objs.len()
        && objs.iter().all(|o| matches!(o, InlineObject::CommentStart { id } | InlineObject::CommentEnd { id } if own(slot, *id)))
        && runs.iter().all(|r| run_ok(&r.props, slot, false))
}

/// A story the sender may write into below edit level: the body, or a part of its own range or of no member's (an imported one).
/// Another member's range may hold its comment text.
fn story_ok(s: StoryRef, slot: u32) -> bool {
    match s {
        StoryRef::Body => true,
        StoryRef::Part(id) => slot_of(id) == 0 || own(slot, id),
    }
}

/// A mark of exactly this one tracked-change record and nothing else (the server cannot verify more).
fn mark_is(m: &CharProps, slot: u32, ins: bool) -> bool {
    let r = if ins { m.ins } else { m.del };
    is_own_mark(r, slot) && *m == if ins { CharProps { ins: r, ..Default::default() } } else { CharProps { del: r, ..Default::default() } }
}

/// Tracked delete: `set` is exactly `{"del": <own record>}`, nothing cleared. A null or a second key could clear another author's
/// mark or carry formatting the server cannot compare with `fmtChange.old`, so tracked formatting is refused for reviewers (v1).
fn fmt_is_tracked_delete(set: &serde_json::Map<String, Value>, clear: &[String], slot: u32) -> bool {
    clear.is_empty() && set.len() == 1 && set.get("del").and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()).is_some_and(|r| own(slot, r))
}

/// Whether a paragraph mark at `mark` belongs to the split at `split`: the same paragraph or the one after it.
fn adjacent(split: &[u32], mark: &[u32]) -> bool {
    match (split.split_last(), mark.split_last()) {
        (Some((a, pa)), Some((b, pb))) => pa == pb && (b == a || a.checked_add(1) == Some(*b)),
        _ => false,
    }
}

/// Every `Split` of the group has its own `ParaMark {ins: own}` (same story, `adjacent`), one each.
fn splits_paired(slot: u32, group: &[Step]) -> bool {
    let mut used = vec![false; group.len()];
    group.iter().all(|g| {
        let Step::Split { s, p, .. } = g else { return true };
        let hit = group.iter().enumerate().position(|(i, m)| {
            !used[i] && matches!(m, Step::ParaMark { s: s2, p: p2, mark } if s2 == s && adjacent(p, p2) && mark_is(mark, slot, true))
        });
        hit.inspect(|i| used[*i] = true).is_some()
    })
}

/// Whether `step` of a group (`group`: all its steps) is allowed for a session below edit level.
fn allowed(level: Level, slot: u32, step: &Step, group: &[Step]) -> bool {
    let review = level >= Level::Review;
    match step {
        // the comment's text part must be its own too: deleting a thread deletes `parts[c.part]` for everyone
        Step::CommentSet { id, c } => own(slot, *id) && c.as_ref().is_none_or(|c| own(slot, c.part)),
        Step::PartSet { id, part } => own(slot, *id) && part.as_ref().is_none_or(|p| p.kind == PartKind::Comment),
        Step::TextIns { s, text, runs, objs, .. } => {
            story_ok(*s, slot)
                && (anchors_only(text, objs, runs, slot) || (review && runs_tracked(runs, slot) && objs.iter().all(|o| anchor_ok(o, slot))))
        }
        Step::RevSet { id, rev } => review && own(slot, *id) && rev.is_some(),
        // whole-props replace cannot be checked against the range's other marks
        Step::TextProps { .. } => false,
        Step::TextFmt { set, clear, .. } => review && fmt_is_tracked_delete(set, clear, slot),
        Step::ParaMark { mark, .. } => review && (mark_is(mark, slot, false) || (mark_is(mark, slot, true) && paired_mark(step, group))),
        Step::Split { .. } => review && splits_paired(slot, group),
        _ => false,
    }
}

/// Whether a session of `level` may send `group` (the level table of [`admit`], without the stamping). The editor of a comment or
/// review session checks its own groups with it before they leave (`room::Room::level`), so the server never has to end its socket.
pub fn permits(level: Level, slot: u32, group: &[Step]) -> bool {
    level == Level::Edit || (level > Level::View && group.iter().all(|s| allowed(level, slot, s, group)))
}

/// A `ParaMark {ins: own}` stands only as the mark of a tracked Enter: some `Split` of the group is adjacent to it.
fn paired_mark(step: &Step, group: &[Step]) -> bool {
    let Step::ParaMark { s, p, .. } = step else { return false };
    group.iter().any(|g| matches!(g, Step::Split { s: s2, p: p2, .. } if s2 == s && adjacent(p2, p)))
}

fn runs_tracked(runs: &[Run], slot: u32) -> bool {
    !runs.is_empty() && runs.iter().all(|r| run_ok(&r.props, slot, true))
}

/// Stamps one comment or revision record (see [`admit`]): true when it rewrote the author or the date.
#[allow(clippy::too_many_arguments)]
fn stamp(
    who: &Who,
    known: &dyn Fn(Kind, u32) -> Option<(String, String)>,
    date: &str,
    out: &mut Admitted,
    seen: &mut BTreeSet<(u8, u32)>,
    kind: Kind,
    id: u32,
    author: &mut String,
    when: &mut String,
) -> Result<bool, &'static str> {
    let (want_author, want_date) = if own(who.slot, id) {
        if *author != who.name {
            return Err("forged");
        }
        let d = known(kind, id).map_or_else(|| date.to_string(), |k| k.1);
        (who.name.to_string(), d)
    } else if let Some(k) = known(kind, id) {
        k
    } else if slot_of(id) != 0 {
        // a member's range, but not the sender's and not made through this room: an author the room cannot vouch for
        return Err("forged");
    } else {
        return Ok(false);
    };
    let fixed = *author != want_author || *when != want_date;
    if fixed {
        *author = want_author.clone();
        *when = want_date.clone();
    }
    if own(who.slot, id) && seen.insert((kind as u8, id)) {
        out.records.push((kind, id, want_author, want_date));
    }
    Ok(fixed)
}

/// Checks and stamps one payload. `known(kind, id)` = the (author, date) the server stamped when the record was made, if it knows.
/// Err: `read_only` (view), `bad_steps` (does not decode), `passthrough`, `forbidden` (a step the level may not send) or `forged` (an
/// author other than the session's user on a record of the sender's own range, or any author on a record of another member's range
/// that the room did not stamp).
pub fn admit(who: &Who, known: &dyn Fn(Kind, u32) -> Option<(String, String)>, bytes: &[u8]) -> Result<Admitted, &'static str> {
    if who.level == Level::View {
        return Err("read_only");
    }
    let mut steps = decode(bytes).map_err(|_| "bad_steps")?;
    if steps.iter().any(|s| matches!(s, Step::MediaSet { pass: true, .. })) {
        return Err("passthrough");
    }
    if !permits(who.level, who.slot, &steps) {
        return Err("forbidden");
    }
    let date = iso(who.now_ms);
    let mut out = Admitted::default();
    let mut changed = false;
    let mut seen = BTreeSet::new();
    for st in &mut steps {
        match st {
            Step::CommentSet { id, c: None } if own(who.slot, *id) => out.removed.push((Kind::Comment, *id)),
            Step::RevSet { id, rev: None } if own(who.slot, *id) => out.removed.push((Kind::Revision, *id)),
            _ => {}
        }
        let (kind, id, author, when, fixed): (Kind, u32, &mut String, &mut String, bool) = match st {
            Step::CommentSet { id, c: Some(c) } => {
                let mut fixed = c.date_utc.take().is_some();
                if own(who.slot, *id) {
                    // the writer assigns a durable id; one a client wrote could collide with another comment's
                    fixed |= c.durable_id.take().is_some();
                    let ini = initials(who.name);
                    fixed |= c.initials != ini;
                    c.initials = ini;
                }
                (Kind::Comment, *id, &mut c.author, &mut c.date, fixed)
            }
            Step::RevSet { id, rev: Some(r) } => (Kind::Revision, *id, &mut r.author, &mut r.date, false),
            // the whole revision list (the coarse fallback, edit level only) carries every record's author: each one is stamped by
            // the same rule as a `revSet`, or the list would forge any author past it (WP12 security review S2)
            Step::DocSet { key, value } if key == "revisions" => {
                let mut list: Vec<(u32, wordcraft_doc::Revision)> = serde_json::from_str(value).map_err(|_| "bad_steps")?;
                let mut fixed = false;
                for (id, r) in &mut list {
                    fixed |= stamp(who, known, &date, &mut out, &mut seen, Kind::Revision, *id, &mut r.author, &mut r.date)?;
                }
                if fixed {
                    *value = serde_json::to_string(&list).map_err(|_| "bad_steps")?;
                    changed = true;
                }
                continue;
            }
            _ => continue,
        };
        changed |= fixed;
        changed |= stamp(who, known, &date, &mut out, &mut seen, kind, id, author, when)?;
    }
    if changed {
        out.payload = Some(encode(&steps));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wordcraft_doc::{Comment, Revision, RevisionKind};

    const SLOT: u32 = 3;
    fn id(n: u32) -> u32 {
        (SLOT << 21) | n
    }
    fn who(level: Level) -> Who<'static> {
        Who { level, slot: SLOT, name: "Ana", now_ms: 1_800_000_000_000 }
    }
    fn none(_: Kind, _: u32) -> Option<(String, String)> {
        None
    }
    fn pay(steps: Vec<Value>) -> Vec<u8> {
        serde_json::to_vec(&json!({"v": 1, "steps": steps})).unwrap()
    }
    fn text(txt: &str, mark: Value) -> Value {
        json!({"textIns": {"s": "body", "p": [0], "off": 0, "text": txt, "runs": [{"len": txt.len(), "props": mark}]}})
    }
    fn anchor(n: u32) -> Value {
        json!({"textIns": {"s": "body", "p": [0], "off": 0, "text": "\u{FFFC}", "runs": [{"len": 3}], "objs": [{"type": "commentStart", "id": n}]}})
    }
    fn comment(n: u32, author: &str) -> Value {
        serde_json::to_value(Step::CommentSet {
            id: n,
            c: Some(Comment { author: author.into(), date: "x".into(), part: id(900), ..Default::default() }),
        })
        .unwrap()
    }
    fn ok(level: Level, steps: Vec<Value>) -> bool {
        admit(&who(level), &none, &pay(steps)).is_ok()
    }
    fn why(level: Level, steps: Vec<Value>) -> &'static str {
        admit(&who(level), &none, &pay(steps)).err().unwrap_or("accepted")
    }

    #[test]
    fn view_sends_nothing_edit_sends_everything() {
        assert_eq!(why(Level::View, vec![text("a", json!({}))]), "read_only");
        for s in [
            text("a", json!({})),
            json!({"textDel": {"s": "body", "p": [0], "from": 0, "to": 1}}),
            json!({"notice": {"text": "n"}}),
            json!({"docSet": {"key": "styles", "value": "{}"}}),
        ] {
            assert!(ok(Level::Edit, vec![s]));
        }
        let pass = json!({"mediaSet": {"pass": true, "key": "vbaProject.bin", "b64": "AA=="}});
        assert_eq!(why(Level::Edit, vec![pass.clone()]), "passthrough");
        assert_eq!(why(Level::Comment, vec![pass]), "passthrough");
        assert_eq!(why(Level::Edit, vec![]), "bad_steps");
    }

    #[test]
    fn comment_sends_only_its_own_comments_and_anchors() {
        assert!(ok(Level::Comment, vec![comment(id(1), "Ana")]));
        assert!(ok(Level::Comment, vec![json!({"commentSet": {"id": id(1)}})]), "delete own");
        assert!(ok(Level::Comment, vec![anchor(id(1))]));
        let part = json!({"partSet": {"id": id(2), "part": {"kind": "comment", "blocks": []}}});
        assert!(ok(Level::Comment, vec![part]));
        // another member's comment (resolve, edit, delete), a part of another range, a non-comment part
        assert_eq!(why(Level::Comment, vec![comment((4 << 21) | 1, "Ana")]), "forbidden");
        assert_eq!(why(Level::Comment, vec![json!({"commentSet": {"id": 7}})]), "forbidden");
        assert_eq!(why(Level::Comment, vec![json!({"partSet": {"id": 5, "part": null}})]), "forbidden");
        assert_eq!(why(Level::Comment, vec![json!({"partSet": {"id": id(2), "part": {"kind": "header", "blocks": []}}})]), "forbidden");
        // an anchor of another member's comment, text that is not only anchors, anchors mixed with text
        assert_eq!(why(Level::Comment, vec![anchor((4 << 21) | 1)]), "forbidden");
        assert_eq!(why(Level::Comment, vec![text("hi", json!({}))]), "forbidden");
        assert_eq!(why(Level::Comment, vec![text("hi", json!({"ins": id(1)}))]), "forbidden");
        // text, format, structure, revisions, notice
        for s in [
            json!({"textDel": {"s": "body", "p": [0], "from": 0, "to": 3}}),
            json!({"textFmt": {"s": "body", "p": [0], "from": 0, "to": 1, "set": {"bold": true}, "clear": []}}),
            json!({"split": {"s": "body", "p": [0], "off": 0}}),
            json!({"blockDel": {"s": "body", "p": [0]}}),
            json!({"revSet": {"id": id(1), "rev": {"kind": "insert", "author": "Ana", "date": "x"}}}),
            json!({"notice": {"text": "n"}}),
        ] {
            assert_eq!(why(Level::Comment, vec![s.clone()]), "forbidden", "{s}");
        }
        // one forbidden step refuses the whole group
        assert_eq!(why(Level::Comment, vec![comment(id(1), "Ana"), text("hi", json!({}))]), "forbidden");
    }

    #[test]
    fn review_sends_text_and_format_steps_that_carry_its_own_marks() {
        let rev = |n: u32| json!({"revSet": {"id": id(n), "rev": {"kind": "insert", "author": "Ana", "date": "x"}}});
        assert!(ok(Level::Review, vec![rev(1), text("hi", json!({"ins": id(1)}))]));
        assert!(ok(Level::Review, vec![comment(id(1), "Ana"), anchor(id(1))]), "a review session also comments");
        // tracked delete (the engine marks the run) and tracked formatting
        let del = json!({"textProps": {"s": "body", "p": [0], "from": 0, "to": 2, "props": {"del": id(2)}}});
        assert_eq!(why(Level::Review, vec![del]), "forbidden", "textProps replaces the whole props");
        let fc = json!({"textProps": {"s": "body", "p": [0], "from": 0, "to": 2, "props": {"bold": true, "fmtChange": {"rev": id(3), "old": {}}}}});
        assert_eq!(why(Level::Review, vec![fc]), "forbidden", "tracked formatting needs fmtChange.old, which the server cannot verify");
        let d = json!({"textFmt": {"s": "body", "p": [0], "from": 0, "to": 2, "set": {"del": id(2)}, "clear": []}});
        assert!(ok(Level::Review, vec![d]));
        let enter = vec![json!({"split": {"s": "body", "p": [0], "off": 1}}), json!({"paraMark": {"s": "body", "p": [1], "mark": {"ins": id(4)}}})];
        assert!(ok(Level::Review, enter));
        // untracked text, someone else's mark, an untracked split, a delete
        assert_eq!(why(Level::Review, vec![text("hi", json!({}))]), "forbidden");
        assert_eq!(why(Level::Review, vec![text("hi", json!({"ins": (4 << 21) | 1}))]), "forbidden");
        assert_eq!(why(Level::Review, vec![json!({"split": {"s": "body", "p": [0], "off": 1}})]), "forbidden");
        assert_eq!(why(Level::Review, vec![json!({"textDel": {"s": "body", "p": [0], "from": 0, "to": 1}})]), "forbidden");
        // accept (clear the mark, drop the record) and reject (physical delete + drop the record): no mark of its own
        let accept = json!({"textFmt": {"s": "body", "p": [0], "from": 0, "to": 2, "set": {"bold": true}, "clear": ["ins"]}});
        assert_eq!(why(Level::Review, vec![accept]), "forbidden");
        let accept = json!({"textFmt": {"s": "body", "p": [0], "from": 0, "to": 2, "set": {"del": id(2)}, "clear": ["ins"]}});
        assert_eq!(why(Level::Review, vec![accept]), "forbidden");
        let drop_rev = json!({"revSet": {"id": id(1)}});
        assert_eq!(why(Level::Review, vec![drop_rev]), "forbidden");
        let other = json!({"revSet": {"id": (4 << 21) | 1, "rev": {"kind": "insert", "author": "Ana", "date": "x"}}});
        assert_eq!(why(Level::Review, vec![other]), "forbidden");
        assert_eq!(why(Level::Review, vec![json!({"paraFmt": {"s": "body", "p": [0], "set": {}, "clear": []}})]), "forbidden");
        assert_eq!(why(Level::Review, vec![json!({"blockDel": {"s": "body", "p": [0]}})]), "forbidden");
    }

    #[test]
    fn the_server_stamps_the_date_and_refuses_a_forged_author() {
        let a = admit(&who(Level::Edit), &none, &pay(vec![comment(id(1), "Ana")])).unwrap();
        let steps = decode(a.payload.as_deref().unwrap()).unwrap();
        let Step::CommentSet { c: Some(c), .. } = &steps[0] else { panic!() };
        assert_eq!((c.author.as_str(), c.date.as_str()), ("Ana", "2027-01-15T08:00:00Z"));
        assert_eq!(a.records, vec![(Kind::Comment, id(1), "Ana".into(), "2027-01-15T08:00:00Z".into())]);
        // forged, at every level that may write a record
        for l in [Level::Comment, Level::Review, Level::Edit] {
            assert_eq!(why(l, vec![comment(id(1), "Boss")]), "forged", "{l:?}");
        }
        let rev = |a: &str| json!({"revSet": {"id": id(1), "rev": serde_json::to_value(Revision { kind: RevisionKind::Insert, author: a.into(), date: "x".into(), move_name: None }).unwrap()}});
        assert_eq!(why(Level::Edit, vec![rev("Boss")]), "forged");
        let r = admit(&who(Level::Edit), &none, &pay(vec![rev("Ana")])).unwrap();
        assert_eq!(r.records[0].0, Kind::Revision);
        // an edit of the sender's own record keeps the date the server first stamped
        let known = |_: Kind, i: u32| (i == id(1)).then(|| ("Ana".to_string(), "2020-02-02T00:00:00Z".to_string()));
        let a = admit(&who(Level::Edit), &known, &pay(vec![comment(id(1), "Ana")])).unwrap();
        let steps = decode(a.payload.as_deref().unwrap()).unwrap();
        let Step::CommentSet { c: Some(c), .. } = &steps[0] else { panic!() };
        assert_eq!(c.date, "2020-02-02T00:00:00Z");
        // another member's record (an edit session resolves it): the author and date the server knows win over the sender's
        let theirs = (4 << 21) | 9;
        let known = |_: Kind, i: u32| (i == theirs).then(|| ("Bob".to_string(), "2021-01-01T00:00:00Z".to_string()));
        let a = admit(&who(Level::Edit), &known, &pay(vec![comment(theirs, "Mallory")])).unwrap();
        let steps = decode(a.payload.as_deref().unwrap()).unwrap();
        let Step::CommentSet { c: Some(c), .. } = &steps[0] else { panic!() };
        assert_eq!((c.author.as_str(), c.date.as_str()), ("Bob", "2021-01-01T00:00:00Z"));
        assert!(a.records.is_empty(), "not the sender's record: nothing new to remember");
        // an id the server does not know (an imported comment) is left as sent; a deletion carries no author
        assert!(admit(&who(Level::Edit), &none, &pay(vec![comment(7, "Zed")])).unwrap().payload.is_none());
        // M2: a record in another member's range that the room never stamped is a forged author
        assert_eq!(why(Level::Edit, vec![comment((4 << 21) | 77, "Boss")]), "forged");
        assert_eq!(
            why(Level::Edit, vec![json!({"revSet": {"id": (4 << 21) | 77, "rev": {"kind": "insert", "author": "Boss", "date": "x"}}})]),
            "forged"
        );
        // ...but deleting it, or touching an own id, is fine; an own delete is reported so the room forgets the stamp
        let d =
            admit(&who(Level::Edit), &none, &pay(vec![json!({"commentSet": {"id": (4 << 21) | 77}}), json!({"commentSet": {"id": id(1)}})])).unwrap();
        assert_eq!(d.removed, vec![(Kind::Comment, id(1))]);
        assert!(admit(&who(Level::Edit), &none, &pay(vec![json!({"commentSet": {"id": id(1)}})])).unwrap().payload.is_none());
        // a payload that needs no stamp comes back untouched (the same bytes)
        assert!(admit(&who(Level::Edit), &none, &pay(vec![text("a", json!({}))])).unwrap().payload.is_none());
    }

    /// H1 (security review): a reviewer cannot rewrite, clear or accept another author's marks, nor ride formatting on a mark.
    #[test]
    fn review_cannot_change_formatting_or_other_authors_marks() {
        let fmt = |set: Value, clear: Vec<&str>| json!({"textFmt": {"s": "body", "p": [0], "from": 0, "to": 2, "set": set, "clear": clear}});
        let props = |p: Value| json!({"textProps": {"s": "body", "p": [0], "from": 0, "to": 2, "props": p}});
        // textProps replaces the whole props: never, even with an own mark
        assert_eq!(why(Level::Review, vec![props(json!({"del": id(2)}))]), "forbidden");
        assert_eq!(why(Level::Review, vec![props(json!({"ins": id(2), "bold": true}))]), "forbidden");
        // a tracked delete is exactly {del: own}
        assert!(ok(Level::Review, vec![fmt(json!({"del": id(2)}), vec![])]));
        assert_eq!(
            why(Level::Review, vec![fmt(json!({"del": id(2), "ins": Value::Null}), vec![])]),
            "forbidden",
            "null ins clears another author's mark"
        );
        assert_eq!(why(Level::Review, vec![fmt(json!({"del": Value::Null}), vec![])]), "forbidden");
        assert_eq!(why(Level::Review, vec![fmt(json!({"del": id(2), "bold": true}), vec![])]), "forbidden");
        assert_eq!(why(Level::Review, vec![fmt(json!({"del": id(2)}), vec!["ins"])]), "forbidden");
        assert_eq!(why(Level::Review, vec![fmt(json!({"del": id(2)}), vec!["bold"])]), "forbidden");
        assert_eq!(why(Level::Review, vec![fmt(json!({"ins": id(2)}), vec![])]), "forbidden", "an ins on existing text is not a tracked delete");
        assert_eq!(why(Level::Review, vec![fmt(json!({"fmtChange": {"rev": id(2), "old": {}}, "bold": true}), vec![])]), "forbidden");
        // paragraph marks: exactly one own record, and an {ins} only as the mark of a tracked Enter
        let mark = |m: Value| json!({"paraMark": {"s": "body", "p": [0], "mark": m}});
        assert!(ok(Level::Review, vec![mark(json!({"del": id(2)}))]));
        assert_eq!(why(Level::Review, vec![mark(json!({"del": id(2), "bold": true}))]), "forbidden");
        assert_eq!(why(Level::Review, vec![mark(json!({"ins": id(2)}))]), "forbidden", "an ins mark without a split");
        assert_eq!(why(Level::Review, vec![mark(json!({"ins": id(2), "hidden": true}))]), "forbidden");
        let split = |p: Value| json!({"split": {"s": "body", "p": p, "off": 1}});
        let pm = |p: Value, m: Value| json!({"paraMark": {"s": "body", "p": p, "mark": m}});
        assert!(ok(Level::Review, vec![split(json!([0])), pm(json!([0]), json!({"ins": id(4)}))]), "mark on the head");
        assert!(ok(Level::Review, vec![split(json!([0])), pm(json!([1]), json!({"ins": id(4)}))]), "mark on the tail");
        // a mark far from the split, in another story, with bloat or another author's id does not pair
        assert_eq!(why(Level::Review, vec![split(json!([0])), pm(json!([5]), json!({"ins": id(4)}))]), "forbidden");
        assert_eq!(why(Level::Review, vec![split(json!([0])), pm(json!([1]), json!({"ins": id(4), "bold": true}))]), "forbidden");
        assert_eq!(why(Level::Review, vec![split(json!([0])), pm(json!([1]), json!({"ins": (4 << 21) | 1}))]), "forbidden");
        // two splits need two marks; an empty path must not panic
        assert_eq!(why(Level::Review, vec![split(json!([0])), split(json!([1])), pm(json!([1]), json!({"ins": id(4)}))]), "forbidden");
        assert_eq!(why(Level::Review, vec![split(json!([])), pm(json!([]), json!({"ins": id(4)}))]), "forbidden");
    }

    /// M3: a comment's text part must be of the sender's range, or deleting the thread deletes someone else's part.
    #[test]
    fn a_comment_below_edit_level_points_at_its_own_part() {
        let set = |part: u32| json!({"commentSet": {"id": id(1), "c": {"author": "Ana", "initials": "", "date": "x", "parent": null, "resolved": false, "part": part}}});
        for l in [Level::Comment, Level::Review] {
            assert!(ok(l, vec![set(id(5))]));
            assert_eq!(why(l, vec![set(3)]), "forbidden", "an imported part (a header, a footnote)");
            assert_eq!(why(l, vec![set((4 << 21) | 5)]), "forbidden");
        }
        assert!(ok(Level::Edit, vec![set(3)]));
    }

    /// L3: anchors and tracked text carry no marks of other authors, and no foreign anchors or stories.
    #[test]
    fn anchors_and_tracked_text_carry_nothing_else() {
        let ins = |story: Value, runs: Value, objs: Value, txt: &str| json!({"textIns": {"s": story, "p": [0], "off": 0, "text": txt, "runs": runs, "objs": objs}});
        let obj = |n: u32| json!([{"type": "commentStart", "id": n}]);
        let anchor_runs = |p: Value| json!([{"len": 3, "props": p}]);
        assert_eq!(why(Level::Comment, vec![ins(json!("body"), anchor_runs(json!({"ins": (4 << 21) | 1})), obj(id(1)), "\u{FFFC}")]), "forbidden");
        assert_eq!(why(Level::Comment, vec![ins(json!("body"), anchor_runs(json!({"del": id(1)})), obj(id(1)), "\u{FFFC}")]), "forbidden");
        assert_eq!(
            why(Level::Comment, vec![ins(json!({"part": (4 << 21) | 2}), json!([{"len": 3}]), obj(id(1)), "\u{FFFC}")]),
            "forbidden",
            "another member's comment part"
        );
        assert!(ok(Level::Comment, vec![ins(json!({"part": id(2)}), json!([{"len": 3}]), obj(id(1)), "\u{FFFC}")]));
        // review text: only the own ins, no del or fmtChange of anyone, no foreign anchor in objs, not in another member's part
        let tracked = |p: Value, objs: Value, story: Value| ins(story, json!([{"len": 3, "props": p}]), objs, "\u{FFFC}");
        assert!(ok(Level::Review, vec![tracked(json!({"ins": id(1)}), json!([{"type": "bookmarkStart", "name": "b"}]), json!("body"))]));
        assert_eq!(why(Level::Review, vec![tracked(json!({"ins": id(1), "del": (4 << 21) | 1}), json!([]), json!("body"))]), "forbidden");
        assert_eq!(why(Level::Review, vec![tracked(json!({"ins": id(1)}), obj((4 << 21) | 1), json!("body"))]), "forbidden");
        assert_eq!(why(Level::Review, vec![tracked(json!({"ins": id(1)}), json!([]), json!({"part": (4 << 21) | 2}))]), "forbidden");
    }

    /// L4: initials come from the session, a durable id is dropped (the writer assigns one).
    #[test]
    fn initials_and_durable_id_are_the_servers() {
        let mut c = Comment {
            author: "Ana Maria".into(),
            initials: "XX".into(),
            date: "x".into(),
            part: id(9),
            durable_id: Some("0000ABCD".into()),
            ..Default::default()
        };
        let w = Who { name: "Ana Maria", ..who(Level::Edit) };
        let a = admit(&w, &none, &pay(vec![serde_json::to_value(Step::CommentSet { id: id(1), c: Some(c.clone()) }).unwrap()])).unwrap();
        let steps = decode(a.payload.as_deref().unwrap()).unwrap();
        let Step::CommentSet { c: Some(got), .. } = &steps[0] else { panic!() };
        assert_eq!((got.initials.as_str(), got.durable_id.as_ref()), ("AM", None));
        // an imported comment (slot 0) keeps both
        c.author = "Ana Maria".into();
        let a = admit(&w, &none, &pay(vec![serde_json::to_value(Step::CommentSet { id: 7, c: Some(c) }).unwrap()])).unwrap();
        assert!(a.payload.is_none());
    }

    #[test]
    fn dates_are_iso_utc() {
        assert_eq!(iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso(951_782_400_000 + 1000 * 3661), "2000-02-29T01:01:01Z");
    }

    /// WP12 security review S2: the whole revision list (`docSet revisions`, the coarse fallback) is stamped record by record, as a
    /// `revSet` is: an edit session cannot forge an author through it.
    #[test]
    fn the_whole_revision_list_is_stamped_like_a_rev_set() {
        let list = |entries: Vec<(u32, &str)>| {
            let v: Vec<(u32, Revision)> = entries
                .into_iter()
                .map(|(i, a)| (i, Revision { kind: RevisionKind::Insert, author: a.into(), date: "x".into(), move_name: None }))
                .collect();
            json!({"docSet": {"key": "revisions", "value": serde_json::to_string(&v).unwrap()}})
        };
        let theirs = (4 << 21) | 9;
        // an own record with another author, a member's record the room never stamped: forged
        assert_eq!(why(Level::Edit, vec![list(vec![(id(1), "Boss")])]), "forged");
        assert_eq!(why(Level::Edit, vec![list(vec![(theirs, "Boss")])]), "forged");
        // a member's known record gets back the author and date the room stamped; an own one gets the server's date
        let known = |_: Kind, i: u32| (i == theirs).then(|| ("Bob".to_string(), "2021-01-01T00:00:00Z".to_string()));
        let a = admit(&who(Level::Edit), &known, &pay(vec![list(vec![(theirs, "Mallory"), (id(1), "Ana"), (5, "Imported")])])).unwrap();
        let steps = decode(a.payload.as_deref().unwrap()).unwrap();
        let Step::DocSet { value, .. } = &steps[0] else { panic!() };
        let got: Vec<(u32, Revision)> = serde_json::from_str(value).unwrap();
        let who_when: Vec<(u32, &str, &str)> = got.iter().map(|(i, r)| (*i, r.author.as_str(), r.date.as_str())).collect();
        assert_eq!(who_when, vec![(theirs, "Bob", "2021-01-01T00:00:00Z"), (id(1), "Ana", "2027-01-15T08:00:00Z"), (5, "Imported", "x")]);
        assert_eq!(a.records, vec![(Kind::Revision, id(1), "Ana".into(), "2027-01-15T08:00:00Z".into())]);
        // a list no replica can read is refused, not passed on
        assert_eq!(why(Level::Edit, vec![json!({"docSet": {"key": "revisions", "value": "[1"}})]), "bad_steps");
    }
}
