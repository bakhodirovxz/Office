# Phase 9 WP8: comments and review under co-editing (levels, stamping, tracked changes)

| | |
|---|---|
| **Status** | Done on branch `p9-review` (from `phase-9` e1b1df7d), 2026-12-16. Not merged, not pushed. |
| **Spec** | PLAN 9 (comments and review), 10.2 (permissions enforced on steps, server stamping), WP8 entry. |
| **Carried patches** | None. Everything here is our layer (`docs-coedit`, `docs-coedit-web`, `services/docserver`, the spec). |

## 1. What the engine already gave (WP2/WP3) and what WP8 adds

The step layer already carries comments and tracked changes: `commentSet` / `partSet` (comment text) / `revSet` are whole-value steps
by id, anchors are `CommentStart`/`CommentEnd` objects inside `textIns` (so they move with the text), tracked typing is a `textIns`
whose runs carry `ins` and a `revSet` for the record, tracked deletes are run marks (`del`), accept and reject are ordinary steps
(clear a mark, delete text, drop the record), and ids come from per-member ranges (`slot << 21`). The fuzz and the suite already
exercised them for edit sessions. WP8 adds the server's side: who may send what, and who an author is.

## 2. Design

### 2.1 Levels

`Perms::level()` (`services/docserver/src/sessions.rs`): edit (the session may edit) > review (`permissions.review`) > comment
(`permissions.comment`) > view. `review` and `comment` count only in an edit-mode config of a type the provider edits (`edit_types`);
both flags are still validated in every config. A host that sends `edit: false, comment: true` therefore gets a commenting
session (ONLYOFFICE's meaning of the pair), which used to be a view session. The generic test host got `?perm=comment|review`.

A room member now has `send` (may send steps: any level but view, with a slot, not a later joiner of a protected document) beside
`edit` (a full editor: counted for the status callbacks, the keeper, the saves). `welcome.edit` means `send`; `welcome` also carries
`level` and `name`. Comment and review sessions take a slot (their ids come from it) but are not editing sessions of the room:
they never hold the final copy and never keep a room open.

### 2.2 The check and the stamp: `domains/docs/crates/docs-coedit/src/policy.rs`

`admit(who, known, payload)` is pure over the payload (the server holds no document). It decodes the group (`bad_steps`), refuses
passthrough media (`passthrough`, all levels), applies the level table below (`forbidden`), then stamps.

**Own range.** An id is the sender's when `id >> 21 == slot`. A `commentSet` or `revSet` in the sender's own range must name the
session's display name as its author, else `forged`; its date is the server's clock (ISO UTC, as the engine writes it); a later
edit of the same id keeps the date first stamped. `dateUtc` is dropped. **Foreign range** (an edit session replying to or resolving
somebody else's comment): the author and date the room stamped on that id are put back, whatever the sender wrote; an id the room
does not know (an imported comment, or one compacted out of the log) is left as sent.

**The editor takes the stamped form.** The room rewrites the payload before logging it (the log, the relay and the headless apply all
hold the stamped form) and the sender's `ack` carries it (`steps`) when it differs, also on a resend after a reconnect. The client
(`Client::on_entries_mapping`) confirms with the logged steps instead of its own and refreshes the editor's model (`rebase` with no
remote steps), so every replica, the sender included, holds the same author and date. The editor sets `Session::author` to the
session's name from the `welcome` (`name`) and keeps it there (`Link::pump`), so an honest client never trips `forged`.

**Refusal.** `forbidden`, `forged`, `bad_steps` and `passthrough` are answered `refused (cseq)`, audited (`coedit.refused` with the
reason, `session` ref and `cseq`; every one, not rate limited), then the session's socket ends (`live.rs`; a long-poll member
leaves). Other refusals (`rate`, `too_large`, `read_only`...) stay as they were.

**The registry.** The room keeps `(kind, id) -> (author, date)` of what it stamped (`Room::stamps`), rebuilt at a restart from the
records still in the log.

### 2.3 Permission table as implemented

| Step | view | comment | review | edit |
|---|---|---|---|---|
| any | `read_only` | | | |
| `commentSet` (set or delete) | | own range only, and its text `part` of its own range too (security review M3) | same | all |
| `partSet` | | own range, `kind` comment | own range, `kind` comment | all |
| `textIns` | | only comment anchors (U+FFFC objects, `CommentStart`/`End`, ids of its own range), runs with no props, story the body or a part of its own or of no member's range | anchors, or every run carries an own-range `ins` and no `del`/`fmtChange`, no foreign comment anchor in `objs`, same stories | all |
| `revSet` | | no | own range, a record (not a removal) | all |
| `textProps` | | no | no (replaces the whole props; the server cannot see the range's other marks) | all |
| `textFmt` | | no | exactly `set == {"del": <own record>}`, `clear` empty (a tracked delete; nothing else) | all |
| `paraMark` | | no | the mark is exactly `{del: own}`, or exactly `{ins: own}` as the mark of a tracked Enter (a `split` of the group on that paragraph or the one before) | all |
| `split` | | no | each `split` has its own `paraMark {ins: own}` in the group (same story, same or next paragraph, one mark per split) | all |
| `textDel`, `join`, `paraFmt`, `objSet`, blocks, tables, `docSet`, styles, numbering, `mediaSet`, `notice` | | no | no | all |
| `mediaSet` with `pass` | `passthrough` for every level, edit included |||||

A group with one step the level may not send is refused whole. Review includes the comment rows (a reviewer comments too). Accept and
reject are not in the review column on purpose: accepting clears a mark (`textFmt clear ins/del`, `textProps` without the mark),
rejecting deletes text (`textDel`) and drops the record (`revSet` null), and none of these carries a mark of the sender's own.

## 3. Limits, known and left open

1. **Closed (2026-12-18, branch `p9-follow-web`): editing UI for comment-only and review-only sessions.** The wrapper opens such a
   session editable (`coedit.js` sends `welcome.level` in `coeditOpen`), and the editor limits it with the engine's own Restrict
   Editing modes, put on its model only: `comments` (only the comment commands run) or `trackedChanges` (every change tracked; accept,
   reject and the Track Changes switch refused) (`docs-coedit-web` `app.rs` `restrict`). The room keeps the mode and the tracking out
   of the steps and checks each group with the server's own table before it is queued (`policy::permits`, `Room::level`): what the
   level may not send (a reviewer's Backspace over its own tracked text, limit 2; resolving another user's comment) is taken back with
   a notice (`co.restricted`) instead of being refused, so the socket never ends. Undo and Redo are off below edit (their inverse is a
   delete); Stop Protection is withheld; Save answers from the room (the server refuses a non-edit save). Notices `co.level.comment`,
   `co.level.review`, `co.restricted` in the four catalogs. A file whose own protection is set keeps it (the mode is not put over it);
   the room's check stays the backstop. Known: a download from a review session keeps Track Changes on; deleting one's own comment
   thread is taken back too (removing its anchors is a `textDel`, in no row below edit); a Backspace that is taken back still moves
   the caret. Tests: `docs-coedit-web` `link::tests::a_comment_session_comments_and_sends_nothing_else` and
   `a_review_session_sends_tracked_changes_and_takes_back_its_own_deletes` (every group checked with `policy::admit`), and two spec
   tests in `coedit-docs.spec.ts` (a comment-only and a review-only browser session next to an editor: no `coedit.refused`, the
   socket stays; screenshots `docs/phase9/evidence/p9-follow/`).
2. **A review session cannot delete anything**, its own tracked insertion included (the engine removes that text for real, a `textDel`
   that carries no mark; the server holds no document to know whose text it is). A backspace over its own tracked typing is refused,
   audited and ends the socket; since limit 1 was closed the editor takes it back first and the socket stays. A tracked delete of text
   the reviewer did not insert (`textFmt set {del: own}`) is allowed. Lifting it needs a server-side model of who inserted what; until then it stays closed.
3. **Marks are checked structurally.** The server cannot tell which marks a range had, so a review session may send only the shapes
   in the table that cannot touch another author's marks (a tracked delete as `textFmt set {del: own}`, tracked typing, a tracked
   Enter); `textProps` (which replaces the whole props, so it would drop another author's `ins`) is refused, and so is tracked
   formatting (`fmtChange.old` cannot be verified). Accept and reject are refused by the lack of an own mark, not by reading the
   document. Limits that follow: a tracked Enter in a paragraph whose mark carries direct formatting is refused (the mark must be
   exactly `{ins: own}`); a tracked delete sets one key (`del`), so it leaves another author's `ins` alone but replaces another author's `del` on text they
   already deleted (the server cannot see it).
4. **Foreign ids.** An imported comment (slot 0) is not stamped for an edit session; an edit session can already change everything,
   text included. An id of a member's range that the room never stamped is `forged` (security review M2). The registry now survives
   compaction and restart (the snapshot step stores it in `room.json`), so every record made in the room stays known; what is not
   seeded is a registry from a model snapshot the room did not make itself (none exists in v1: a room starts from the provider's
   file, whose ids are slot 0).
5. A resolve or an edit of one's own comment keeps the first stamped date; there is no "modified" date.
6. Sheets and Slides comments (by cell and shape id) are WP13/WP14.
7. Pre-existing hazard fixed on the way: a socket's cleanup (`coedit_left`, up to a second after the socket ended) removed the member
   a quick reconnect had just joined; now it leaves only the connection it belongs to (`Room::leave_conn`).

## 4. Tests and evidence (numbers in section 5)

- `docs-coedit` `policy::tests`: view, edit (all kinds), comment (accepted and refused rows), review (accepted and refused rows),
  stamping (date, forged at every level, kept date, foreign range, unknown id, no-op payload), ISO dates.
- `docs-coedit` `tests/review.rs`: a stamped ack replaces the sender's values; a plain ack leaves the model.
- `services/docserver` `coedit::room::tests`: every level on the real room with `DocsPolicy` (welcome `edit`/`level`/`name`, each row,
  passthrough, `bad_steps`), stamping with the relayed form and the ack's `steps`, the registry across a restart, a protected document.
- `services/docserver/tests/coedit.rs`: over a real socket, a commenting session is stamped, a forged author and a text step are refused
  (`refused`, `error`), the socket ends and the audit log holds both lines.
- `ci/web-smoke/coedit-docs.spec.ts` (3 new tests; the 8 earlier ones still pass): two users comment, reply, resolve, reopen, delete under
  the anchor and delete the thread, with Alice's browser clock a year fast (the comment's date is the server's); tracked typing by two
  users with a third accepting and rejecting (authors, server dates, ids in each author's range, no tracked run left); a commenting
  and a reviewing session over raw sockets next to a browser editor (stamped ack, the editor shows the comment, forged and forbidden
  refused, audited, socket ended, reviewer's tracked text allowed and untracked refused).
- Probe additions for the specs (`__coeditProbe`): `commentList`, `revisions`, `tracked`.

## 5. Results (this PC, 2026-12-16, merged with phase-9 20275f1b = WP9; the machine was loaded by other builds)

| Check | Result |
|---|---|
| `docs-coedit` lib / codec / suite / s0 / review | 12 / 5 / 5 / 1 / 10 passed (new: 5 `policy::tests`, 1 review test) |
| `docs-coedit-web` lib | 14 passed |
| Fuzz (`COEDIT_FUZZ_SESSIONS=200`, XML on, run before the merge, same client code) | `diverged=0 lost_silently=0`, 111,049 groups, 1,674 comment and 551 review edits |
| `docserver` lib | 43 passed (1 ignored: the latency measurement); 3 new room tests |
| `docserver` `tests/coedit.rs` | 21 passed (1 new over a real socket); the rest of the docserver suites passed before the merge when not run under load (auth 12, outbound 26; a first run under load failed 5 timing tests that pass alone) |
| clippy `-D warnings` | docs-coedit, docs-coedit-web, docserver: clean |
| Playwright `coedit-docs.spec.ts`, whole file | 13 passed (9.7 min): the 8 earlier, 3 WP8, 2 WP9 (protected document, plugin run) |
| Co-edit wasm, brotli (`brotli -q 11 --lgwin=24`) | 10,314,679 B against 10,346,784 (headroom 32,105; WP9 alone 10,311,587, so WP8 adds 3,092). JS glue 21,229 against 24,576 |
| Default Docs wasm | untouched: no wordcraft patch, `docs-coedit` is not linked into `docs-web` without `coedit` (9,979,728 of 10,002,720 as before) |

Screenshots: `docs/phase9/evidence/wp8/` (comments, tracked changes). The latency numbers of the older spec were taken on a loaded PC
(remote p50 1.3 s) and say nothing about WP8.

## 6. Security review fixes (p9-sec, from phase-9 8215e775, 2026-12-16)

An independent review of WP8/WP9 found the items below. Each line: status, and the test that fails before and passes after.

| # | Finding | Status | Test |
|---|---|---|---|
| H1 | review session could accept/reject others' changes and make untracked formatting or structure changes (`textProps`, `textFmt` with null or extra keys, `paraMark` with formatting, a `split` paired with any mark) | **Fixed** below edit level: `textProps` refused; `textFmt` only `set == {del: own}` with empty `clear`; `paraMark` only exactly `{del: own}` or `{ins: own}` paired with a `split`; each `split` pairs with its own mark. Tracked formatting by reviewers is refused in v1 (documented, 3 above); limit 3 above corrected | `policy::tests::review_cannot_change_formatting_or_other_authors_marks` |
| M1 | stamp registry unbounded; stamped payload over the size limit; lock per step | **Fixed**: entry removed when its maker deletes the record, at most 1024 per slot (`quota`), the size limit is checked on the stamped payload (`too_large`), registry persisted at compaction. Not done: one lock per group for `known` (the lookup is a map get; the lock is not held across the decode) | `room::tests::the_stamp_registry_is_bounded_kept_across_compaction_and_vouches_for_foreign_ids`, `the_size_limit_holds_for_the_stamped_payload` |
| M2 | an edit session could forge any author through an id it does not own | **Fixed**: a record of another member's range the room never stamped is `forged`; the registry is persisted at every compaction so a restart after one still knows its records. A foreign delete keeps the stamp (an undo of it must still resolve), so deletes by others do not free entries | `policy::tests::the_server_stamps_the_date_and_refuses_a_forged_author` (updated), the room test above |
| M3 | a commenter's comment could point its text part at any part | **Fixed**: below edit level `c.part` must be of the sender's range | `policy::tests::a_comment_below_edit_level_points_at_its_own_part` |
| M4 | comment/review sessions could exhaust the 1023 slots | **Fixed**: they stop taking slots 64 before the end (`EDITOR_RESERVE`); an editor can always join while the 64 last slots are free. A user's other comment sessions each still take a slot (a shared slot would share a `cseq` order) | `room::tests::comment_sessions_leave_slots_for_editors` |
| L1 | plugin hold unbounded (`more:true` reset the clock; page `timeoutMs` unbounded) | **Fixed**: an invocation ends 60 s after it began (`bridge::TOTAL_MAX_MS`), whatever the rounds and the page timeout | `docs-coedit-web` `link::tests::a_plugin_invocation_ends_at_the_total_cap` |
| L2 | a room with only commenters never finished | **Fixed**: the last comment/review session closing a room nobody edits (no editing session, no sender connected, the log holds groups) finishes it like an editor's close: headless final file, status 2, room set aside; a join of a sender cancels the grace | `tests/coedit.rs::the_last_commenter_closing_finishes_a_room_nobody_edits` |
| L3 | anchor `textIns` runs props and story, reviewer `objs` not checked | **Fixed** (table above). Stories: the body, a part of the sender's own range or of no member's range (imported); a part of another member's range may be its comment text, so it is refused | `policy::tests::anchors_and_tracked_text_carry_nothing_else` |
| L4 | `initials`, `durableId` not stamped | **Fixed**: initials from the session name; `durableId` dropped on the sender's own records (the writer assigns one) | `policy::tests::initials_and_durable_id_are_the_servers` |
| L5 | `stamps_of` hard-coded `>> 21`; resend ack after compaction carries no steps; `dateUtc` dropped on an imported comment | `>> 21` **fixed** (`slot_of`). **Left open**: the ack of a resend whose record was compacted away has no `steps`, so that one client keeps its unstamped copy (needs the stamped form kept past compaction); `dateUtc` of an imported comment edited by an edit session is not restored | none |
| L6 | audit flood by refusals | **Documented**: bounded by the connection rate (every refusal ends the socket, a new one needs a new connect and the connection limits) | none |
| L7 | protection is read only from the seed | **Documented**: the room's protection comes from the file it was created from; a protection set during a session by an edit session is not seen by the server (protected documents take no co-editing at all, WP9) | none |
