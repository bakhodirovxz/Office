# Phase 9 WP2 + WP3: the Docs step layer, rebase and selective undo (stream A, engine)

| | |
|---|---|
| **Status** | Done on branch `p9-engine` (from `phase-9` 075851f0), 2026-12-14. Owner go: B (P9-O12), P9-O13 = (a). Not merged into `phase-9`. |
| **Code** | `domains/docs/crates/docs-coedit` (our crate); carried patches `patches/wordcraft/0170`-`0173`; `xtask` (`[<kind>] extensions`, the `coedit` register category); `scripts/ci.sh` job `coedit`; `scripts/coedit/word-roundtrip.ps1`. |
| **Contract for streams B and C** | `docs/phase9/steps.md` (payload, codec, ordering rule, id slots, base and snapshots, `docs-cli coedit-apply`). |
| **Fixtures** | Synthetic only (`tests/common/mod.rs`: text, table, comments, tracked changes, lists + footnote + header, every inline object kind). No corpus. |

## 1. What was built

| Part | Where | Content |
|---|---|---|
| Steps and codec | `src/step.rs` | 29 step kinds (`steps.md` §2): the spike's 24 plus keyed `revSet`, `absSet`, `numSet`, `styleSet` (two members adding a list, a style or a revision at once both keep theirs; the spike sent these fields whole, last writer won). Payload `{"v":1,"steps":[...]}`, one line of JSON; media bytes base64 (the spike sent them as JSON number arrays). Unknown versions refused. |
| Capture | `src/capture.rs` | Ported from the spike: pointer-equal blocks skipped, changed paragraphs aligned as one character stream with the **minimal Myers alignment** (F24), tables by rows and columns with the column index **checked on every row** (F26), fix-ups, a check and the coarse retry. New: keyed list diffs, per-entry revisions, `doc_eq` (pointer-aware model equality naming every `Document` field, so a field upstream adds fails to compile there instead of being skipped silently). |
| Apply | `src/apply.rs` | Through the `Document`/`Paragraph` primitives only; a step that does not fit changes nothing; `apply_group` = steps + the engine invariant, the same on every replica and in the headless apply. |
| Rebase | `src/rebase.rs` | The spike's inverse-and-mirror rebase (F23), debugging switches removed; failures returned classified by kind and text (F26). Two fixes found here (section 4: F27, F28). |
| Client | `src/client.rs` | Confirmed model, pending groups, **one batch in flight** (F29), acks and remote entries in seq order, rebase, dropped text and notices as events, the selection mapped through remote steps, selective undo and redo. |
| Sequencer | `src/sequencer.rs` | The server's ordering rule (`steps.md` §3) as a reference implementation (used by every test; stream B's room task follows it). |
| Room seam | `src/room.rs` + wordcraft/0171 | `Room` implements the engine's `Coedit` trait; `install`, `receive`, `outgoing`, `reject`, `reconnect`, `take_events`: the calls the WP6 bridge makes. |
| Headless apply | `src/cli.rs` + wordcraft/0173 | `docs-cli coedit-apply <base> <steps.jsonl> -o <out.docx|.json> [--model-out]` (`steps.md` §5). |

### 1.1 Carried patches (all `coedit` category, REGISTER rows)

| Patch | Files / +/- | What |
|---|---|---|
| wordcraft/0170 | 4 / +103/-6 | `wordcraft_doc::ids`: a per-thread id space; `free_id` and `add_media` take ids and media names from the room member's range `ns << 21 ..` (outside a room: upstream's "largest + 1"); paste and templates list ids through `free_id`. |
| wordcraft/0171 | 2 / +77/-3 | `Session::coedit: Option<Box<dyn Coedit>>`: the outermost mutating command reports its change (with "new undo step"), runs in the room's id space; Undo/Redo/can_undo/can_redo ask the room; `coedit_sync` for host edits. `None` outside a room. |
| wordcraft/0172 | 10 / +145/-36 | Tracked-change revisions by **stable id** (`Revisions`, a map from id to record): accept/reject never renumber; `push` returns the id; saved as the list of records as before (old files and recovery copies read as before; a room's snapshots carry the ids beside it). C13 needs it (spike F22). |
| wordcraft/0173 | 1 / +6/-0 | `coedit-apply` dispatch in `wordcraft-cli` behind `office-ext`. |

## 2. Crate boundaries and the size rule (P9-O13 = a)

- `docs-coedit` is linked by `docs-cli` only (`domains/docs/domain.toml` `[cli] extensions = ["docs-coedit"]`, a new per-app key of
  `cargo xt gen-domain`). `cargo tree -p docs-web --target wasm32-unknown-unknown` lists neither `docs-coedit` nor `seq-diff`.
- What the Docs wasm gets is the engine side only: the id space (0170), the seam (0171) and stable revision ids (0172). Measured in
  section 3.5.
- **For WP6 (the co-edit module):** a separately loaded wasm cannot share the Docs wasm's memory, so the capture, apply and rebase
  must run where the `Document` lives. Recommended: a **second build of the Docs web app with a `coedit` feature** (docs-coedit plus
  a carried bridge patch for the `wordcraft:coedit*` messages behind that feature), output `dist/docs-web-coedit`, loaded by the
  wrapper instead of `docs-web` only when a room opens; single-user opens and phones keep today's `docs-web`. The alternative (a small
  module holding a mirror of the model, the editor exporting changed blocks as JSON) halves no download in practice (the mirror needs
  the model's serde code again, about the base the spike measured) and doubles model memory. The bridge calls are those of
  `room.rs`; WP6 adds the budget row for the co-edit build.

## 3. Measurements (this PC; release unless said)

### 3.1 Capture/apply over every mutating command id (`tests/s0.rs`)

382 mutating ids run (16 skipped: files, printing, export, macros, mail merge, read-aloud, Zotero, undo/redo which the room handles),
5 passes on 6 fixtures, random selections, object commands with an object selected: **11,460 runs, 5,419 changed the model, all
reproduced exactly: 5,381 with fine steps, 38 with a block replaced, 0 misses.** 242 ids changed a model (239 always fine; 3 needed a
whole block in their worst run: `table.deleteCells`, `table.sort`, `table.split`). In the spike's eight families 160 ids changed a model
(spike S0: 159). The other 140 ids open dialogs or need a context the driver does not make (charts' data, drawing canvas strokes,
picture effects); whatever they change is still captured: `codec::any_document_becomes_any_other_exactly` turns each fixture into
each other one exactly, through the fine capture and through the coarse form alone, which has a step for every `Document` field.

### 3.2 Conflict suite and undo (`tests/suite.rs`, the real engine through `Session::run`, both delivery orders)

| | Result |
|---|---|
| C1-C13 | **13 of 13 pass in both orders** (C13 now passes: Alice's tracked typing keeps her as author after Bob's concurrent reject-all, both orders) |
| C14 | 5 seeds, offline typist 300 keystrokes x 5 minutes while two others edit: converged (models and `document.xml`), no traced character lost silently, > 250 of 300 kept in every seed |
| Selective undo | A's typing undone after B typed before and after it: only A's text goes, B's stays, every replica; redo puts A's text back at the same logical place |
| Undo of a pending group, undo of a delete another user typed next to | both texts present, converged |
| Selection | a caret at offset 20 moves to 23 when another user types 3 characters before it |

### 3.3 Fuzz (M1, `tests/fuzz.rs`, CI job `coedit`)

3 editors x 200 edits through real commands (typing, deletes in and across paragraphs, formatting, Enter, joins, alignment, lists,
styles, table rows and columns, typing in cells, comments, track changes on/off, accept/reject all, **undo and redo**, line breaks,
tables), one editor offline 5 minutes, latency 10-200 ms + 30 % jitter, six fixtures. 70 % of typing is traced characters (one code
point each), so "no silent text loss" is checked exactly: every traced character typed is in the final document, or was deleted by a
user who had it on screen, or was told (dropped or notice). Convergence: every editor's model, every client's confirmed model and the
server's replay `doc_eq`-equal, and the editor's and the server's saved `document.xml` equal byte for byte.

| Run | Sessions | Diverged | Lost silently | Traced chars typed | Edits / groups / steps | Dropped (with text) | Notices | Rebased steps that did not apply | Capture misses | Wall |
|---|---|---|---|---|---|---|---|---|---|---|
| **seed 2026, release, code at `00162ac3` (revisions then in a sorted `Vec`; the final map form behaves the same), models and `document.xml` compared** | **10,000** | **0** | **0** | 2,942,303 | 6.0 M / 5.57 M / 7.65 M | 238,942 (85,672) | 7,040 | 504: join 489, text format 7, text insertion 6 (5 with text, told), split 1, text delete 1 | 0 | 4,413 s (8 threads, CPU shared) |
| seed 7, debug, 600 sessions | 600 | 0 | 0 | 176,520 | 360 k / 333 k / 457 k | 14,858 (5,359) | 444 | 39: join 30, text delete 4, text format 3, object 1, text insertion 1 (told) | 0 | 194 s |
| seed 11, debug, 600 sessions | 600 | 0 | 0 | 175,732 | 360 k / 333 k / 458 k | 15,494 (5,906) | 464 | 25: join 25 | 0 | 171 s |

The CI job `coedit` (S0, C1-C14, codec, 200 sessions with `document.xml`) passed on the final code (`ci.sh coedit`, 2026-12-15:
200 sessions, 0 diverged, 0 lost, 7 joins that no longer apply).

Joins that no longer apply are two paragraphs that are no longer neighbours (a block was inserted between them or one was
deleted): nothing is lost (spike F26 classification). Before the fixes of F32 the same seed lost text silently in about 0.9 % of
sessions while still converging: convergence alone does not catch it, the traced-character accounting does. Per client per
session about 47 KB of JSON up (uncompressed; the spike measured -87 % with permessage-deflate).

### 3.3a Fuzz after the review fixes (H4 accounting: an undo/redo "sees" only the actor's own text)

| Run | Sessions | Diverged | Lost silently | Traced chars typed | Edits / groups / steps | Dropped (with text) | Notices | Rebased steps that did not apply | Capture misses | Wall |
|---|---|---|---|---|---|---|---|---|---|---|
| **seed 2026, release, code at `4826640b`, models and `document.xml` compared** | **10,000** | **0** | **0** | 2,942,351 | 6.0 M / 5.57 M / 7.60 M | 239,395 (88,454) | 7,626 | 503: join 488, text format 7, text insertion 6 (6 with text, told), split 1, text delete 1 | 0 | 3,160 s (6 threads, CPU shared) |
| CI job `coedit` (200 sessions, same code) | 200 | 0 | 0 | 58,884 | 120 k / 111 k / 151 k | 5,062 (1,997) | 160 | 7 joins | 0 | 60 s |

Two 200-session runs of the same binary differ slightly (groups 111,024 vs 111,027, steps 150,985 vs 150,990; the correctness
counts stay 0): the fuzz is not bit-reproducible run to run. Not investigated; likely the engine's wall clock (comment and revision
dates, the typing-merge window).

With the stricter accounting no character was lost silently: every other user's character an undo or redo removed was told.
Notices went from 7,040 to 7,626 (undo now keeps the notices of its rebase). Messages up fell from 8.28 M to 6.69 M and bytes up from 1.41 GB to
1.15 GB (not broken down; the batch cap and the reject wait change what is resent).

### 3.4 Word (desktop Word 16 on this PC, `scripts/coedit/word-roundtrip.ps1`)

Three room members (id slots 1-3) each add a comment, a footnote with text, tracked typing and a numbered list; the groups go through
the sequencer and are applied. Ids: comments 2097152, 4194304, 6291456; revisions the same three (authors User1-User3); lists in the
three ranges. **Word opened the file (3 comments, 3 revisions, 3 footnotes, 3 lists), saved it (`SaveAs2`, docx), reopened its own
file with the same counts; our reader read Word's file back with the three comment texts, the tracked texts and the authors User1-User3
kept.** Word's own process only (PID attributed, quit and stopped at the end).

### 3.5 Docs wasm size (`ci.sh sizes`, brotli -q 11)

Base = this branch before the patches (`phase-9` 075851f0), built here: **9,970,789 B** brotli (raw 45,583,814; the budget
table's last measured base is 9,970,215). Budget `base_br + delta_br_max` = 10,002,720 (unchanged).

| Build (all release, `scripts/build.sh docs web`, `ci.sh sizes`) | wasm brotli | delta vs base | headroom left |
|---|---|---|---|
| 0170 + 0171 only (id space, Session seam) | 9,981,134 | +10,345 | 21,586 |
| 0170-0172, revisions in a `BTreeMap`, id space set by a closure, revisions saved as a map when sparse | 9,993,490 | +22,701 | 9,230 |
| 0170-0172, revisions in a sorted `Vec`, map serde | 9,998,898 | +28,109 | 3,822 |
| 0170-0172, sorted `Vec`, list serde, no closure | 9,998,713 | +27,924 | 4,007 |
| 0170-0172, sorted `Vec`, search off the inline path | 9,995,742 | +24,953 | 6,978 |
| **final: 0170-0172, `BTreeMap`, list serde, no closure** | **9,990,034** | **+19,245** | **12,686** |

`docs-coedit` itself adds nothing (not a dependency of `docs-web`). The engine patches cost more than their line count suggests
(about 70 KB raw for 0170 + 0171, whose code is a few hundred bytes: thin LTO and `wasm-opt` re-inline around the changed
functions); the budget holds, but the Docs headroom shrinks from about 32 KB to 12.7 KB.

### 3.5a Docs wasm after wordcraft/0174 (the `coedit` feature off in docs-web)

| Build (`scripts/build.sh docs web --release`, `ci.sh sizes`) | wasm brotli | delta vs base | headroom left |
|---|---|---|---|
| base (`phase-9` 075851f0, section 3.5) | 9,970,789 | 0 | 31,931 |
| 0170-0172 always on (section 3.5 final) | 9,990,034 | +19,245 | 12,686 |
| **0170-0174, feature off (this branch at `4826640b`)** | **9,979,599** | **+8,810** | **23,121** |

The id space, the `Session` seam and the map of revisions are gone from the default build. What is left (+8.8 KB, not attributed
by measurement) is the code both builds share on purpose: the `Revisions` type and its call sites in accept/reject, moves, tools,
the .docx reader and the formats model (the list variant keeps upstream's positions, but through the same API), and paste,
templates and Protect listing ids through `free_id`. Gating those call sites too would mean two code paths in about eight upstream
files for revision handling, with the risk that docs-cli (feature on) and docs-web (feature off) differ in more than the id
representation; not done. The JS glue is 21,117 B of 24,576.

### 3.6 CI jobs run (`OFFICE_TARGET=E:/office-target/p9-engine`)

| Job | Result |
|---|---|
| `queue` | ok: verify-queue all five repos (wordcraft 83 patches), `cargo xt register check`, quarantine format; patch files 281 = REGISTER rows 281 |
| `deny` | ok (root + 4 domains) |
| `lint` | ok for the root workspace and wordcraft (fmt, clippy `-D warnings`, layers, assets, the upstream clippy ratchet); the other three upstream trees were not touched and not linted here |
| `test wordcraft` | ok: nextest 3,526 passed, 6 skipped; quarantine pass; doctests |
| `coedit` | ok on the final code (section 3.3) |
| `sizes` | Docs ok (section 3.5); the other dists were not built here |
| `gen-check` | gen-domain (all four domains) and lockdiff x4 ok (0 version changes, 0 foreign additions); the `plugin commands --check` step was cut by my own 40-minute timeout while it was still compiling, not run to the end |
| `test-ours` | not run: E: was at 66-69 GB free during the session (other agents building); the docs-coedit tests ran in `coedit`, the engine changes in `test wordcraft` |

## 4. Findings

| # | Fact | Evidence | Consequence |
|---|---|---|---|
| F27 | **A notice was lost when a pending group was rebased twice**: the second rebase mapped the first rebase's `notice` step like any step and dropped it, so a typist was told only the characters that arrived last ("T" of "LOST"). The spike delivered whole batches at once and never saw it. | C6 B-first with one remote entry per keystroke | Notices keep their place in their group through every rebase (`rebase_apply`). |
| F28 | **Typing after one's own typing did not follow formatting the first keystroke gained in a rebase** (C4 with keystroke-by-keystroke groups: the first Q bold, the second not). | C4 A-first | A mirrored insertion takes what its creating insertion gained (`restore` with `props_at`). |
| F29 | **Pipelining new groups while an earlier group of the same client was in flight let a later group be accepted before an earlier one it depends on** (the server keeps no per-client order of its own): 24 of 24 fuzz sessions stalled or lost text. | fuzz, first run of the in-flight rule | One batch in flight per client (`steps.md` §3): nothing more is sent until every group of the batch is answered. |
| F30 | **A reconnecting client must get the tail before any newer relayed entry**, and as one message: one entry at a time costs one rebase per entry (the fuzz ran 7 times slower). | fuzz timings 92 s -> 13 s for 24 sessions (debug) | Server: relay to a connection only after its `hello` was answered; send the tail in one message; the bridge hands queued entries to `receive` together. |
| F31 | **The engine side of co-editing costs about 19 KB brotli in the Docs wasm**, though `docs-coedit` is not linked there: about 10 KB for the id space and the seam, about 9 KB for stable revision ids. Variants measured (section 3.5): a sorted `Vec` searched at every call site was larger than a map. | `ci.sh sizes` on six builds | 0171 sets the id space without a closure; 0172 keeps a map and saves revisions with the model's existing list serde (a room's snapshots carry the ids beside it). Within the budget; the headroom left is small (owner, section 6). |
| F32 | **The fuzz's text accounting found silent losses the spike's fuzz could not see** (it checked convergence only): (a) deleting a paragraph another user had meanwhile joined the next one into deleted the joined text too (about 0.9 % of sessions, seed 2026); (b) a mirror added for "delete the tail of one's own pending split" let that delete take text another user had typed after the split point (removed again: the delete is dropped instead, text kept). | `COEDIT_TRACE` (the log entry that removed a lost character) and per-step traces of the rebase | (a) the delete becomes a text delete of the paragraph's own part (`map_join`); (b) no such mirror. |
| F33 | **A few rebased steps still do not apply** (600 sessions, seed 7: 30 joins of paragraphs no longer neighbours, 4 text deletes, 3 format steps, 1 object step, 1 text insertion; seed 11: 25 joins only). Their text is now told like a dropped step's (never silent), and the fuzz counts them by kind. The non-join ones come from long offline stretches inside a table the same user created offline (mapping through the user's own later row/column steps). | fuzz classification | Open: root cause of the non-join failures (WP7 offline work may revisit); none loses text silently. |
## 4a. Adversarial review fixes (2026-12-15, after merging `phase-9` with the server code)

Every finding was checked against the code first; all were real. Tests named here are in `tests/review.rs` unless said.

| # | Finding | Result |
|---|---|---|
| C1 | The room snapshot was a client .docx (autosave/save), which `steps.md` §4 forbids | **Fixed.** New route `POST /ds/session/{sid}/snapshot?seq=N` takes only a model snapshot (`from_snapshot` must read it; a .docx is a 400 `bad_snapshot`); save and autosave are output only; the headless apply gets `base.json`; a model base is never handed back as the final .docx. Tests: `a_mid_session_snapshot_keeps_revision_ids_for_joiners_and_the_final_file` (save mid-session, a joiner from the snapshot, the final file keeps a tracked change by a member with ns 2), docserver `forcesave_by_each_user...` (a joiner gets the model, a .docx is refused). |
| H1 | One undecodable payload broke the room | **Fixed.** An undecodable group is an empty group everywhere: the client counts it (`bad_groups`, `Event::BadGroup(seq)`) and advances, `coedit-apply` counts it `failed`; the server's default `StepPolicy` (`DocsPolicy`) decodes every payload and refuses `bad_steps`. `encode` of a NaN f32 gives `null`, which `decode` refuses: the editor now checks its own group decodes and otherwise takes the change back (`Event::Dropped`). Test: `an_unreadable_group_is_skipped_by_everyone`. |
| H2 | The server's rule was `base == head`, rejects overtook their records, acks after fsync made batches cost O(N²) rejects | **Fixed.** One rule on both sides (`steps.md` §3): every entry after `base` is the sender's own **and** `prev` is the sender's last logged group (else `out_of_order`). Rejects go through the ordered delivery after the records up to their head; the client sends nothing after a reject until it holds that head. Test (docserver `three_clients_with_batches_converge_on_the_real_room`, log sync held 40 ms, three real `docs_coedit::Client`s): one client alone sends batches of up to 4 groups with **0 rejects**; then three clients converge on the server's log, every keystroke logged once, no reject before its records. |
| H3 | A refused group locked the outgoing queue; limits differed (256 KiB vs 8 MiB) | **Fixed.** `on_refused`: `out_of_order` waits for the next batch; `rate`/`quota`/`log_full`/`storage` hold until `resume` (`Event::Retry`); `read_only`/`protected`/`room_closed`/`not_joined`/`unauthorized` = `Event::Resync`; anything else (`too_large`, `bad_steps`, `passthrough`, a policy's reason) takes the group back out of the editor, rebases the later groups over its removal and tells its text. `steps.md` now states the server's 256 KiB. Batches are at most 16 groups. Test: `a_refused_group_is_taken_back_and_the_rest_goes_on`. |
| H4 | Selective undo deleted other users' text silently; the fuzz counted it as seen | **Fixed.** Undo keeps the notices of its rebase; the fuzz counts an undo/redo removal as seen only for the actor's own traced range. Test: `an_undo_that_takes_another_users_text_tells_them`. Fuzz re-run: section 3.3a. |
| M1 | Capture-miss repair used `apply_all` | **Fixed**: `apply_group`, as every replica applies it. |
| M2 | `para_ins` O(R²); inserted blocks and snapshots unchecked | **Fixed.** One splice and one normalise; checked run sums; `decode` caps 50,000 steps and 50,000 runs per insert; BlockIns/BlockSet/RowIns/ColIns/PartSet and `from_snapshot` validate what they insert (runs cover the text, one object per U+FFFC). Tests: `the_spliced_insert_matches_run_by_run`, `a_malformed_block_is_refused`. Not timed. |
| M3 | Objects dropped by a concurrent delete raised no event | **Fixed**: dropped steps are told with objects shown as `[object]` (`Step::told`). Test: `a_dropped_object_is_told`. |
| M4 | +19,245 B in the single-user Docs wasm | **Fixed, partly** (wordcraft/0174): +19,245 B -> **+8,810 B** (section 3.5a): the 0170-0172 seam is behind a `coedit` cargo feature that only docs-coedit enables (docs-cli and the future co-edit build). Without it: no id space, `Revisions` is a list with positions as ids (same JSON), no `Session::coedit`. Both modes tested (wordcraft-doc 175 tests without, 176 with). The rest is the shared `Revisions` API and `free_id` call sites, kept the same in both builds on purpose (section 3.5a). |
| L | `protect.rs`/`paste.rs` ids not through `free_id` | **Fixed** (0174). |
| L | `from_snapshot` accepted mismatched `revIds` | **Fixed**: an error. |
| L | `capture_checked` lacked `settle` | **Fixed.** |
| L | `apply.rs` `sum()` could overflow | **Fixed**: checked sums, the step is refused. |
| L | `MediaSet{pass:true}` unrestricted | **Fixed**: `DocsPolicy` refuses `passthrough`. |
| L | StyleSet/AbsSet/NumSet key id may differ from the value's id | **Fixed**: refused. |
| L | REGISTER.md whitespace churn | **Fixed**: rebuilt from `phase-9`'s bytes; vs `phase-9` the diff is the category line plus rows 0170-0174. |
| L | WP6 base must use `base_from_bytes` | **Done**: `steps.md` §4. |

Checks run after the fixes: `queue` ok (285 patch files = 285 REGISTER rows; wordcraft 84); `test wordcraft` ok (nextest 3,525
passed, 6 skipped; doctests; quarantine); `lint` ok; `deny` ok; `coedit` ok (above); docserver lib + integration tests and clippy
`-D warnings` ok; docs-coedit clippy `-D warnings` (with and without default features) clean after three older lints were fixed;
`notices` was stale already on `phase-9` (its WebSocket crates), regenerated; `sizes` Docs ok (section 3.5a). `gen-check` not
re-run (no generated file, `domain.toml` or xtask touched).

Also found while fixing H2: the server pushed an ack before an earlier remote record in the same flush (fixed), and a forcesave's
status 6 could overtake a queued status 1 (a flaky docserver test, 1 failure in 4 runs; the save now drains the queue first, 6 of 6
runs pass).

## 4b. Second review round (2026-12-15, after `phase-9` 48a5dead)

Each finding was checked against the code first; all were real. Tests are docserver `coedit::room::tests` unless said.

| # | Finding | Result |
|---|---|---|
| N1 | The server checked `prev` only when the slot had a `last` entry: a batch [too large, keystroke after it] logged the keystroke as written while its sender reverted the first and confirmed a rebased form (one client diverged) | **Fixed.** `prev` is always checked (a slot with no group = 0), the same rule as `docs_coedit::sequencer`; `live.rs` takes an absent `prev` as 0. Each slot's last `(cseq, seq)` is kept in `room.json` at every compaction (only groups on disk), so a restart after compaction still checks the order and recognises resends. Tests: `a_refused_group_holds_back_the_rest_of_its_batch_and_a_reconnect_converges` (real room, `DocsPolicy`, docs_coedit clients: refusals `["too_large", "out_of_order"]`, convergence; it fails with the old check: only `["too_large"]`), `a_slots_order_survives_compaction_and_restart_and_a_fresh_client_continues_after_it`; docs-coedit `a_refused_group_is_taken_back_and_the_rest_goes_on` now takes its `out_of_order` answers from the reference sequencer. |
| N2 | Any editor could upload the room's snapshot, unchecked against the log | **Fixed by removing the upload**: the server builds every snapshot itself (`Docserver::coedit_compact`: the engine tool applies the log since the current snapshot, `-o out.json`; `from_snapshot` must read it back; audited `coedit.snapshot`), every 2,000 groups or when an eighth of the log limit is used, from the 15 s maintenance loop on its own thread, one per room at a time. The route `POST /ds/session/{sid}/snapshot` is gone (the docserver test checks an upload is not taken). |
| N3 | A client made fresh for the same session reused cseq 1..: its groups were taken as resends, never logged or answered | **Fixed.** `welcome.last` = the session's last cseq; `Client::welcomed(last)` (`room::welcomed`) continues at `last + 1` with `prev = last`. Tests: the room test above shows the swallowed edit without it and the logged one with it; docs-coedit `a_fresh_client_of_the_same_session_continues_after_its_last_group`. |
| N4 | `DocsPolicy::admit` decoded under the room's lock | **Fixed**: the cheap checks and the rate count under the lock, the decode outside it, the rest under the lock again (a member gone meanwhile is `not_joined`). |
| N5 | The snapshot route buffered and parsed large bodies before the seq check | **Moot** (N2: no route). |
| N6 | A closing copy at exactly the snapshot's seq was ignored when the snapshot is a model; nothing compacted until WP6 | **Fixed**: such a copy is used (`stale_copy`). Compaction is the server's now (N2); without `coedit_cli` there is none and a long session ends at `log_full`/`quota` (documented in `server-protocol.md`). |
| N7 | `is_model_snapshot` sniffed a leading `{` (an RTF starts with one) | **Fixed**: `room.json` says what the snapshot is (`snap_model`); the sniff is gone. The snapshot, its seq and its kind are read together under the snapshot lock (`snapshot_at`). |
| N8 | `from_snapshot` took a revision id twice | **Fixed**: refused. docs-coedit test `a_snapshot_with_a_revision_id_twice_is_refused`. |
| N9 | `test-ours` ran the docs workspace with `coedit` on everywhere | **Fixed** in `ci.sh`: the docs domain runs without docs-cli and docs-coedit (feature off, as shipped; `cargo tree -e features` confirms no `coedit` then), then `-p docs-cli -p docs-coedit` with it. The job itself was not run here. |
| Tests | H1 did not check the server; the real-room test had no refusal or reconnect | **Fixed**: the refusal test checks `DocsPolicy` refusing an unreadable payload (`bad_steps`) on the real room and includes a reconnect with offline typing; the order test covers compaction, restart and a resync. |

Checks: docserver, fake-hrm and suite-serve tests and clippy `-D warnings` ok; `coedit` ok (docs-coedit lib, codec, suite, s0,
review 9/9; 200 sessions: 0 diverged, 0 lost, 7 joins not applied); docs-coedit clippy clean; `queue` ok (290 patch files = 290
rows); `deny`, `notices` ok; `lint` fails only on `upstream/deckcraft/crates/ui-egui/src/ribbon.rs` not being fmt-clean, which came
with `phase-9` (deckcraft/0192 via the phase-6 forward merge), not from this round. Not run: `test wordcraft` (no patch changed),
`sizes` (no input of docs-web changed since 48a5dead), the 10,000-session fuzz (the code under it did not change: the new
`Client::welcomed` is not called there, `from_snapshot` is not on its path), `test-ours` with the N9 split.

Found while fixing N2: a session's first version was the room's snapshot, which would have been a model snapshot (JSON) for a
session that joined after one: its status 2 could have sent JSON to the host. The room now keeps the provider's file as
`original.bin`, and a session's first version is always that file. Also `set_snapshot` is refused once the room is finishing.

## 5. Not done, not measured, open

- **WP6 builds the co-edit module, the bridge messages and the loader** (section 2); nothing here runs in a browser yet. The
  Chromium latencies are the spike's (M4); the product capture adds `doc_eq` per command (pointer-aware).
- **Remote carets** (presence) and the dropped-text notice UI are WP6/WP7; the events exist (`Event::Dropped`, `Event::Notice`).
- **Opening another file in a room** would be captured as a whole-document change and sent to everyone: WP6 must not offer
  Open/New in a room (or uninstall the room first).
- Hosts that edit `Session::doc` outside a command (the plugin text-map apply, `stamp_save`) must call `Session::coedit_sync`
  afterwards; otherwise the change goes out with the next command (still converges).
- Not namespaced (rare in practice, converge anyway, last writer wins): shape ids for connector glue (`next_shape_id`),
  `_Ref`/`_Toc` bookmark names. (Permission ranges and pasted list ids now go through `free_id`, wordcraft/0174.)
- Undo is selective per user; its list labels in the UI still show the snapshot history (unused in a room).
- No real phone; no real server (stream B); 3 users only (WP11).
