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
| `commentSet` (set or delete) | | own range only | own range only | all |
| `partSet` | | own range, `kind` comment | own range, `kind` comment | all |
| `textIns` | | only comment anchors (U+FFFC objects, `CommentStart`/`End`, ids of its own range) | anchors, or every run carries an own-range `ins` | all |
| `revSet` | | no | own range, a record (not a removal) | all |
| `textProps` | | no | `ins`, `del` or `fmtChange.rev` of its own range | all |
| `textFmt` | | no | `set` has an own-range `ins`, `del` or `fmtChange.rev`, and `clear` has neither `ins` nor `del` | all |
| `paraMark` | | no | `ins`, `del` or `fmtChange` of its own range | all |
| `split` | | no | the group also holds a `paraMark` with its own `ins` (a tracked Enter) | all |
| `textDel`, `join`, `paraFmt`, `objSet`, blocks, tables, `docSet`, styles, numbering, `mediaSet`, `notice` | | no | no | all |
| `mediaSet` with `pass` | `passthrough` for every level, edit included |||||

A group with one step the level may not send is refused whole. Review includes the comment rows (a reviewer comments too). Accept and
reject are not in the review column on purpose: accepting clears a mark (`textFmt clear ins/del`, `textProps` without the mark),
rejecting deletes text (`textDel`) and drops the record (`revSet` null), and none of these carries a mark of the sender's own.

## 3. Limits, known and left open

1. **No editing UI for comment-only and review-only sessions.** The editor opens a non-edit session read-only (`rec.mode` view), so a
   browser user of such a session cannot yet write a comment; the server side is complete and exercised by raw clients (the spec and
   the Rust tests). The restricted editable mode (the wrapper opens the editor editable with commands limited to the level, and
   tracking forced on for review) is the open item; it needs UI strings in the four catalogs. This WP adds no UI string.
2. **A review session cannot delete anything**, its own tracked insertion included (the engine removes that text for real, a `textDel`
   that carries no mark; the server holds no document to know whose text it is). A backspace over its own tracked typing is refused,
   audited and ends the socket. Lifting it needs a server-side model of who inserted what; until then it stays closed.
3. **Marks are checked structurally.** A review session's `textProps` over another author's tracked text keeps that author's `ins`
   (the server cannot tell which marks the range had); it only needs one mark of its own. Accept and reject are refused by the lack
   of an own mark, not by reading the document.
4. **Foreign ids unknown to the room** (an imported comment, or one compacted out of the log) are not stamped for an edit session; an
   edit session can already change everything, text included. The registry is rebuilt from the records still in the log only.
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
