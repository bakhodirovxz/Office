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
use wordcraft_doc::{CharProps, InlineObject, PartKind, Run};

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
}

fn own(slot: u32, id: u32) -> bool {
    slot != 0 && id >> wordcraft_doc::ids::SPACE_BITS == slot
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

fn anchors_only(text: &str, objs: &[InlineObject], slot: u32) -> bool {
    !objs.is_empty()
        && text.chars().all(|c| c == OBJ)
        && text.chars().count() == objs.len()
        && objs.iter().all(|o| matches!(o, InlineObject::CommentStart { id } | InlineObject::CommentEnd { id } if own(slot, *id)))
}

fn mark_own(p: &CharProps, slot: u32) -> bool {
    p.ins.is_some_and(|r| own(slot, r)) || p.del.is_some_and(|r| own(slot, r)) || p.fmt_change.as_ref().is_some_and(|c| own(slot, c.rev))
}

fn delta_own(set: &serde_json::Map<String, Value>, slot: u32) -> bool {
    let id = |k: &str| set.get(k).and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok());
    id("ins").is_some_and(|r| own(slot, r))
        || id("del").is_some_and(|r| own(slot, r))
        || set.get("fmtChange").and_then(|c| c.get("rev")).and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()).is_some_and(|r| own(slot, r))
}

fn runs_tracked(runs: &[Run], slot: u32) -> bool {
    !runs.is_empty() && runs.iter().all(|r| r.props.ins.is_some_and(|x| own(slot, x)))
}

/// Whether `step` of a group (`group`: all its steps) is allowed for a session below edit level.
fn allowed(level: Level, slot: u32, step: &Step, group: &[Step]) -> bool {
    let review = level >= Level::Review;
    match step {
        Step::CommentSet { id, .. } => own(slot, *id),
        Step::PartSet { id, part } => own(slot, *id) && part.as_ref().is_none_or(|p| p.kind == PartKind::Comment),
        Step::TextIns { text, runs, objs, .. } => anchors_only(text, objs, slot) || (review && runs_tracked(runs, slot)),
        Step::RevSet { id, rev } => review && own(slot, *id) && rev.is_some(),
        Step::TextProps { props, .. } => review && mark_own(props, slot),
        Step::TextFmt { set, clear, .. } => review && delta_own(set, slot) && !clear.iter().any(|k| k == "ins" || k == "del"),
        Step::ParaMark { mark, .. } => review && mark_own(mark, slot),
        // Enter in a tracked session: the new paragraph mark carries the user's insertion mark
        Step::Split { .. } => review && group.iter().any(|g| matches!(g, Step::ParaMark { mark, .. } if mark.ins.is_some_and(|r| own(slot, r)))),
        _ => false,
    }
}

/// Checks and stamps one payload. `known(kind, id)` = the (author, date) the server stamped when the record was made, if it knows.
/// Err: `read_only` (view), `bad_steps` (does not decode), `passthrough`, `forbidden` (a step the level may not send) or `forged` (an
/// author other than the session's user on a record of the sender's own range).
pub fn admit(who: &Who, known: &dyn Fn(Kind, u32) -> Option<(String, String)>, bytes: &[u8]) -> Result<Admitted, &'static str> {
    if who.level == Level::View {
        return Err("read_only");
    }
    let mut steps = decode(bytes).map_err(|_| "bad_steps")?;
    if steps.iter().any(|s| matches!(s, Step::MediaSet { pass: true, .. })) {
        return Err("passthrough");
    }
    if who.level < Level::Edit {
        let group = steps.clone();
        if steps.iter().any(|s| !allowed(who.level, who.slot, s, &group)) {
            return Err("forbidden");
        }
    }
    let date = iso(who.now_ms);
    let mut out = Admitted::default();
    let mut changed = false;
    let mut seen = BTreeSet::new();
    for st in &mut steps {
        let (kind, id, author, when, fixed): (Kind, u32, &mut String, &mut String, bool) = match st {
            Step::CommentSet { id, c: Some(c) } => {
                let fixed = c.date_utc.take().is_some();
                (Kind::Comment, *id, &mut c.author, &mut c.date, fixed)
            }
            Step::RevSet { id, rev: Some(r) } => (Kind::Revision, *id, &mut r.author, &mut r.date, false),
            _ => continue,
        };
        changed |= fixed;
        let (want_author, want_date) = if own(who.slot, id) {
            if *author != who.name {
                return Err("forged");
            }
            let d = known(kind, id).map_or_else(|| date.clone(), |k| k.1);
            (who.name.to_string(), d)
        } else if let Some(k) = known(kind, id) {
            k
        } else {
            continue;
        };
        if *author != want_author || *when != want_date {
            *author = want_author.clone();
            *when = want_date.clone();
            changed = true;
        }
        if own(who.slot, id) && seen.insert((kind as u8, id)) {
            out.records.push((kind, id, want_author, want_date));
        }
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
        serde_json::to_value(Step::CommentSet { id: n, c: Some(Comment { author: author.into(), date: "x".into(), ..Default::default() }) }).unwrap()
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
        assert!(ok(Level::Review, vec![del]));
        let fc = json!({"textProps": {"s": "body", "p": [0], "from": 0, "to": 2, "props": {"bold": true, "fmtChange": {"rev": id(3), "old": {}}}}});
        assert!(ok(Level::Review, vec![fc]));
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
        assert!(admit(&who(Level::Edit), &none, &pay(vec![json!({"commentSet": {"id": id(1)}})])).unwrap().payload.is_none());
        // a payload that needs no stamp comes back untouched (the same bytes)
        assert!(admit(&who(Level::Edit), &none, &pay(vec![text("a", json!({}))])).unwrap().payload.is_none());
    }

    #[test]
    fn dates_are_iso_utc() {
        assert_eq!(iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso(951_782_400_000 + 1000 * 3661), "2000-02-29T01:01:01Z");
    }
}
