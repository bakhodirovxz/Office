# Phase 9 WP12: security review of co-editing (PLAN 10)

| | |
|---|---|
| **Status** | Done on branch `p9-wp12sec` (from `phase-9` b4688081), 2026-12-17. Not merged, not pushed. |
| **Spec** | PLAN 10.1-10.4, WP12 ("forged steps, cross-room joins, replay, resource exhaustion, token expiry on a live socket"), F5/F15. |
| **Before this** | The WP8/WP9 review (`p9-sec`, 0caf3b00; `wp8.md` 6): level shapes, stamp registry, forged foreign ids, comment parts, slot reserve, plugin cap. Not repeated here. |
| **Carried patches** | None. Our layer only (`docs-coedit` policy, `services/docserver`). The plain Docs wasm is untouched (P9-O13). |

## 1. Scope and method

Attacker model: a holder of a valid session token for one document at some level (view, comment, review, edit), or of no token;
a modified client that sends any frame. Owner decisions taken as given: co-editing only through the document server, Docs only, no
co-editing on protected documents, plain `ws://` allowed, accounts optional, a provider JWT on every config (there is no unsigned
provider: `sessions.rs` verifies every config against a provider secret).

Read: `services/docserver/src/coedit/{live,mod,room}.rs`, `api.rs` (authorize, save, autosave, close), `tokens.rs`, `history.rs`,
`static/coedit.js`; `domains/docs/crates/docs-coedit/src/{policy,apply,step,cli,lib}.rs`; `docs-coedit-web/src/{proto,link}.rs`;
the wordcraft reader/writer and UI where a hostile model could hurt (comment parent walks, settings lookup).

Evidence: Rust tests in the room (unit), over a real socket (`tests/coedit.rs`), in the policy, and a new hostile-groups test that
runs admitted payloads through every replica's path (apply, .docx write and reopen, model snapshot, layout).

## 2. Findings

Severity: High = a lower level gets what a higher level or another document has, or a member breaks the room for all; Medium = an
authorised member forges attribution or exhausts a shared resource; Low = bounded, needs an unusual setup, or defence in depth.
No Critical or High finding was found.

| Id | Sev. | Finding | Where | Status | Test |
|---|---|---|---|---|---|
| S1 | - | **Hostile but admitted groups do not crash a replica.** 18 cases (commenter: reply cycles, self-reply, missing text part, anchors without record or out of order, a comment part holding an empty table; reviewer: a mark naming no revision; editor: malformed glossary and note separators via `docSet`, tables with no rows / no cells, absurd grid, style `basedOn` cycle, a revision list with one id twice, a shape naming no part). Each lands (0 steps skipped) and survives apply, .docx write and reopen, snapshot round trip and layout. | `docs-coedit/tests/hostile.rs` | No finding | `hostile::admitted_hostile_groups_do_not_crash_a_replica` passes |
| S2 | Medium | **An edit session could forge any revision author through `docSet revisions`** (the coarse fallback carries the whole list). The stamp covered `commentSet` and `revSet` only; the list went through untouched, so an editor could rename every tracked change's author, own or other members'. | `docs-coedit/src/policy.rs:258` (was the `_ => continue` arm) | **Fixed**: each record of the list goes through the same rule as a `revSet` (`stamp`, `policy.rs:179`): own range must name the session, others' get the room's stamp, an unknown member id is `forged`, an unreadable list is `bad_steps` | `policy::tests::the_whole_revision_list_is_stamped_like_a_rev_set` (before: the forged list was admitted) |
| S3 | Low | **A live socket outlived its token by up to 15 min.** The socket's end was set to `now + 15 min` at the hello and at each renew, not the token's own `exp`: a token with seconds left (a stolen one, on plain `ws://`) held a socket, and its live edits, for a quarter of an hour. | `coedit/live.rs:194-200`, `:102`; `tokens.rs` (`SessionClaims.exp`) | **Fixed**: the socket ends at the hello's token `exp` (and the renewing token's), never past the session | `tests/coedit.rs::a_live_socket_ends_when_its_token_does`: before the fix a token with 8 s left got `expired` after **900.6 s**; after, within one 5 s tick |
| S4 | Medium | **A member's queue was bounded in messages only** (4096). A stamped ack carries the steps, so a commenter flooding 256 KiB groups at the rate limit while reading its long poll with `since=0` (the cursor never moves) kept about 1 GiB in the server per session; 20 sessions from one signed config, about 20 GiB. | `coedit/room.rs:148` (`Outbox::push`), `:80` (`Limits::queue_bytes`), `:952` | **Fixed**: also bounded in bytes, twice `coedit_max_log_mb` (at least 16 MiB; a `welcome` is at most the log, so it always fits); past it the member is cut off and resyncs, as at 4096 | `room::tests::a_queue_is_bounded_in_bytes_and_viewers_leave_places_for_editors` |
| S5 | Medium | **Viewers could fill a room and lock its editors out.** `coedit_max_users` counted every member; one signed view (or comment) config opens as many sessions as the create limit allows, so 20 sockets made every editor's join `room_full`. | `coedit/room.rs:906` | **Fixed**: sessions that may not edit take at most three quarters of the places (15 of 20); the last quarter is the editors' (as `EDITOR_RESERVE` does for slots). README and `server-protocol.md` say so | same room test |
| S6 | Low | **A repeated `hello` (long poll: one per request) wrote the session file each time**, under the sessions' one lock with a disk sync, plus an audit line and a `joined` to every member. A view token could load the server's one lock. | `coedit/mod.rs:385` | **Partly fixed**: the session file is written only when the room or `dirty_sent` changes. The audit line and the `joined` broadcast stay (bounded by the request rate; a re-join is how a client reconnects) | covered by `tests/coedit.rs` (24 pass, long-poll test included) |
| S7 | Medium | **With the engine tool, a client's bytes could still become the room's final file** when the headless apply failed or stayed busy: the closing editor's copy, the newest editor save or the recovery copy, at a seq the client names (the autosave's `seq` is not checked against the log), was promoted when it claimed the head. That file is not built from the log, so it skips the step check and the stamping (any author, any content). Also: a forced save stored the client's copy (and sent it in the status 6) when the headless apply failed, and at head 0 the close promoted a recovery copy the client stored. Without the engine tool (an operator override, warned at start) the client's copy is the design. | `coedit/mod.rs:640-715` (`coedit_final_bytes`), `:753` (`coedit_save_bytes`), `api.rs` autosave | **Fixed 2026-12-18** (branch `p9-s7`; owner 2026-12-18: "pick the best solution", delegated): with `coedit_cli` set only a server-made file is final (a non-model snapshot at the head, or the headless apply); otherwise the finish is deferred and the client copies are kept as recovery copies, never promoted. A forced save the server cannot build is a 409. After 12 failed tries (`FINAL_TRIES`, counted across restarts) the host gets status 3 without a url, the room's log and the copies stay on disk until the retention sweep. See section 6 | `tests/coedit.rs`: `with_the_engine_tool_failing_no_client_copy_becomes_the_final_file`, `an_engine_tool_that_never_makes_the_final_file_ends_in_status_3`, `a_comment_only_room_deferred_at_its_close_is_finished_by_the_idle_close` |
| S8 | Low | **Attribution the server cannot check without a model.** An edit session may rewrite the author of an imported comment or revision (slot 0: kept as sent, `policy.rs:202`) and may type text whose run mark names another member's revision id (that member then shows as its author). Review and comment levels cannot (own-range marks only). | `policy.rs:202`, `:89` | **Open**, documented: closing it needs the server to hold the model (or the seed file's records for slot 0) | none |
| S9 | Low | **The protection check differs from the engine's.** The room reads `word/settings.xml` by name and scans its text for `enforcement` 1/true/on; the engine finds settings by relationship type and treats any value but 0/false/off as on. A crafted file (settings under another part name, `enforcement="True"`) is protected for a single user but co-edited. Also an editor may turn protection on mid-room (`docSet settings`); the room enforces it only from the next room. The file's author is the only one who can craft this, so it is not a privilege gain. | `coedit/mod.rs:144-170` | **Fixed 2026-12-18** (branch `p9-follow-srv`): `protected()` finds the main part through `_rels/.rels` (default `word/document.xml`), the settings part through the main part's rels by relationship type, reads `w:documentProtection` start tags and treats any `w:enforcement` but `0`/`false`/`off` (exact case, as wordcraft `read_protection`) as on. The mid-room `docSet settings` part stays documented (the room enforces it from the next room) | `tests/coedit.rs`: `protection_is_read_through_the_rels_with_the_engines_rule` |
| S10 | Low | **History restore ignores the room.** `history/restore` puts the old version in the session and in the key's history but not in the room's log, so co-editors never see it and the room's final file overwrites it; a later joiner of a protected document (edit config, view in the room) can still restore and name versions. Functional inconsistency more than a leak. | `history.rs:255-275` | **Fixed 2026-12-18** (branch `p9-follow-srv`): `history/restore` is a 409 while the key has a live room (`history.rs`, `coedit_room(.., false)`). Naming a version only sets a label on the key's history, never the document, so it has no room problem and stays as it is | `tests/coedit.rs`: `history_restore_is_refused_while_the_key_has_a_live_room` |
| S11 | Low | **Callback amplification.** Every reconnect of an editor sends status 1 twice (leave, join) to the host through an unbounded job queue; a client that reconnects in a loop is limited only by the connection limits. | `coedit/mod.rs:113`, `:402`, `:430` | **Fixed 2026-12-18** (branch `p9-follow-srv`): status 1 is coalesced per room (`Coedit::status1`, `STATUS1_QUIET` 1.5 s): one callback with the latest editor set after a quiet moment, none when the host already has that set. The final status 2 and a forced save's status 6 flush the waiting 1 first (`drain`), so none lands after them | `tests/coedit.rs`: `a_reconnect_loop_sends_a_couple_of_status_1_callbacks`; `the_host_sees_status_1_for_each_join_and_leave_and_2_after_the_last` adapted |
| S12 | Low | **No revocation of a live session.** A permission change at the host needs a new session; there is no ONLYOFFICE `CommandService drop`, so a revoked user keeps the socket (renewing its token) until the session ends: the config token's `exp`, at most 12 h. Same as before co-editing for saves; now it also means live edits. | `sessions.rs:383-386` | **Open, documented**: a host that needs it signs configs with a short `exp` | none |
| S13 | Info | **Peers' host user ids reach every member, viewers included** (`welcome.peers`, `joined`), as in ONLYOFFICE. A `notice` step (edit level only) shows its text to every member: a social-engineering channel for an editor. | `room.rs` `peer_json`; `step.rs` `Notice` | Accepted, documented | none |

Checked and found sound (no finding): cross-room and cross-provider joins (the room id is `sha256(provider \0 key)` from the
signed config, `rec.room` is server-written, the WebSocket token is bound to the path's `sid`, provider and user,
`api.rs:123-147`); the socket's `Origin` must equal `Host` and the token never rides in the URL; frames are capped before parsing
(`max_message_size`); the rate limit runs before the step decode; replay (a `cseq` at or below the slot's last is acknowledged, never
logged again; a closed session never rejoins, `closed_sids`); a renew must carry a token of the same session; a closed session's
socket ends (`leave` closes its queue); viewers and later joiners of a protected document cannot save, autosave or close a copy
into the room (`coedit_gate`, the `perms.edit` filter, `add_sessions` keeps only the owner after a restart); `room.json`, the log, the
archive and the snapshot are sealed at rest per room; presence is capped (2 KiB), throttled, never logged, never from viewers, and the
client clamps every caret it receives (`link.rs:116-122`); `coedit.js` writes no peer data into HTML.

## 3. F5 / F15 re-check (history sharing)

The Phase 5 note (`docs/phase5/gate-security.md:164`) argued that edit sessions of one key may share its history because they see
each other's edits live; WP0 marked this as true only once rooms exist. With rooms it now holds **for concurrent edit sessions of a
Docs key with co-editing on**: they are members of one room and see every group anyway. It still does not hold for (a) earlier
editing periods of a stable key that is never rotated (an edit user sees versions saved before access was given), (b) Sheets and
Slides, which have no rooms yet, (c) a server with co-editing off. View sessions still see no history unless the provider sets
`view_history` (`history.rs:215`), though as room members they receive the live groups. F5 stays as the Phase 5 gate left it
(owner-known residual; `history = "session"` limits it for providers with per-open keys).

## 4. Not covered

- The egui UI (`ui-egui` canvas, panes) under a hostile model was not driven: S1 lays the document out but does not paint it. The
  upstream code already guards comment parent cycles (`balloons.rs`, `comments.rs`, `review.rs::thread_of`).
- The wasm build was not run (no trunk builds on this machine during the p9-gate runs); S1 ran native.
- No load test of S4/S5/S6 against a running `hoshiya-serve`; the fixes are proved by unit and socket tests.
- TLS (`wss://`) and the proxy path were not tested; plain `ws://` is an owner decision.
- The previous review's open items (`wp8.md` 6: L5, L6) were not revisited.

## 5. Results (this PC, 2026-12-17, debug builds at -j 4 beside the p9-gate runs)

| Suite | Result |
|---|---|
| `docs-coedit` lib | 17 passed (1 new) |
| `docs-coedit` `tests/hostile.rs` (new) | 1 passed: 18 cases, 0 skipped, 0 panics |
| `docserver` lib `coedit` | 23 passed, 1 ignored (latency measurement); 1 new |
| `docserver` `tests/coedit.rs` | 24 passed (1 new) |
| `docserver` `tests/auth.rs` | 12 passed |
| S3 before the fix | `a_live_socket_ends_when_its_token_does` failed: `expired` after 900.6 s |

## 6. S7 fix (2026-12-18, branch `p9-s7`)

Owner decision 2026-12-18: the choice was delegated ("pick the best solution"). With the engine tool (`coedit_cli`) configured, the
server is the only author of a co-editing room's file; without it nothing changes (the client's copy is the design, an operator
override warned at start; `packaging/docserver/README.md` says so).

**What changed** (`services/docserver/src/coedit/mod.rs` unless named):

- `coedit_final_bytes` (`:640`): with the engine tool the final file is the room's non-model snapshot at the head (`:659`; at head 0
  that is the room's seed, so a recovery copy stored at seq 0 is no longer promoted) or the headless apply of snapshot + log (`:662`),
  else `(None, "deferred")`. The candidates (closing copy, newest save, recovery copy, stale snapshot) are used only without the tool.
  An unreadable snapshot is never returned as `(None, "snapshot")` any more (that let the close promote the recovery copy).
- `coedit_finish` (`:539-632`): a deferral stores the closing copy as the session's recovery copy (kept, audited by
  `coedit.final_deferred` with `tries`), never promotes it; the room stays open for joins and keeps its log; the idle close retries.
- **Bound:** the finishing session counts its failed tries (`SessionRecord.final_tries`, `sessions.rs:146`, persisted, so a restart
  does not reset it). At `FINAL_TRIES` = 12 (`:30`: about an hour at the default `close_idle_minutes` of 5, three hours at the image's
  15) the session is closed with status 3 directly (no promotion of its recovery copy), `coedit.final_failed` is audited, a clear
  stderr line is printed, the 1s are drained, the host gets one status 3, and the room is retired (`rooms/<id>.closed-<t>`, kept with
  the sessions' copies until `keep_closed_hours`, 7 days by default).
  Why status 3, and without a url: in the DocsAPI contract 3 is "document saving error" for the final save of a key and 7 is the
  forcesave error; this is the final save. ONLYOFFICE sends 3 with the last file it has, but here there is no server-made file at the
  head: a client copy would reopen S7, and a stale snapshot would be stored as the newest version by hosts that treat 3 like 2 (the
  public integration examples do). Without a url the host keeps its last good file and stops waiting; the edits since are on disk for
  the admin. Why give up at all rather than retry for ever: the host holds the document as "being edited" and the key cannot be
  finished; 3 is terminal for the key, so the room is retired rather than kept retrying, which would let a later status 2 for the same
  key overwrite whatever the host did after the 3. No new setting: the bound scales with `close_idle_minutes`.
- `callback.rs:207`: a closed session with status 3 sends it once, like 4 (also for a comment session that finished a room).
- `coedit_save_bytes` (`:753`): with the engine tool a forced save the headless apply cannot build is a 409 (`catch_up`, "save again
  in a moment"); the editor retries a few times and then shows the error. Before, the client's bytes became a version, went to the
  host in the status 6 and were a final-file candidate.
- `coedit_idle` (`:787`): a comment or review session is idle-closed too when its room is drained (nobody left to finish it). Before,
  a comment-only room whose finish was deferred, or whose last commenter's tab died, was never finished.

**Paths checked:**

| Path | With the engine tool now |
|---|---|
| Last close, headless fails, client copy / save / recovery copy at the head | deferred; copies kept, not promoted |
| Model snapshot at the head (`head == snap`, after compaction) | headless only; deferred when it fails |
| Non-model snapshot at the head | final (server-made) |
| Head 0 (nobody typed) with a recovery copy | the seed is passed as the final file; the recovery copy is not promoted (status 4 when the seed equals the session's file) |
| Restart during deferral | session open, room rebuilt from disk, idle close retries, `final_tries` continues |
| Reopen: a new editor joins a deferred room | gets the snapshot and the log (welcome), its edits go into the final file; the deferring session is closed quietly when the new one finishes |
| Comment or review only room | finished by the closing or idle commenter, deferred and retried like an edit room |
| Forced save (`room.saved()`, status 6) | server-made or 409; `saved` is not a final candidate with the tool |
| An editor that is not the last closes with a copy | kept as a version of its own session, no callback (unchanged, p9-web H1) |

Still a way for client bytes to reach the host with the engine tool, outside S7's scope: an edit session whose room cannot be found
any more (room folder unreadable or missing while the session is open) falls back to the ordinary idle close, which promotes its
recovery copy (`callback.rs` `close_idle` after `coedit_idle` returns false). Only damage to the data folder gets there. A session that
never joined a room keeps the single-user rules (its own saves), as before co-editing.

**Run (2026-12-18):** `cargo fmt --check` clean; `cargo clippy -p docserver --all-targets --locked -j 4 -- -D warnings` clean (checked
in the idle `E:/office-target/p9-wp12sec/services` target, not a fresh one). The tests were run after the merge into `phase-9` (02097b49), when the disk had room: `ci.sh docserver` with the engine tool (`DOCS_CLI`): clippy clean, `cargo test -p docserver -p fake-hrm -p suite-serve` ok including the three new tests in `tests/coedit.rs`, the co-edit Playwright spec 15/15 (`E:/office-target/phase-9/p9gate-ci2.log`).
