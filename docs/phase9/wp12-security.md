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
| S7 | Medium | **With the engine tool, a client's bytes can still become the room's final file** when the headless apply fails or stays busy: the closing editor's copy or its recovery copy, at a seq the client names (the autosave's `seq` is not checked against the log), is promoted when it claims the head. That file is not built from the log, so it skips the step check and the stamping (any author, any content). Without the engine tool (an operator override, warned at start) the client's copy is the design. | `coedit/mod.rs:634-667` (`coedit_final_bytes`), `api.rs` autosave | **Open (owner decision)**: with `coedit_cli` set, take only server-made files (snapshot, headless, a server-made save) and defer otherwise. This turns today's "headless failed, client copy at head" finishes into deferrals, so a document the engine tool cannot write would never reach the host: a behaviour change, not made here | none |
| S8 | Low | **Attribution the server cannot check without a model.** An edit session may rewrite the author of an imported comment or revision (slot 0: kept as sent, `policy.rs:202`) and may type text whose run mark names another member's revision id (that member then shows as its author). Review and comment levels cannot (own-range marks only). | `policy.rs:202`, `:89` | **Open**, documented: closing it needs the server to hold the model (or the seed file's records for slot 0) | none |
| S9 | Low | **The protection check differs from the engine's.** The room reads `word/settings.xml` by name and scans its text for `enforcement` 1/true/on; the engine finds settings by relationship type and treats any value but 0/false/off as on. A crafted file (settings under another part name, `enforcement="True"`) is protected for a single user but co-edited. Also an editor may turn protection on mid-room (`docSet settings`); the room enforces it only from the next room. The file's author is the only one who can craft this, so it is not a privilege gain. | `coedit/mod.rs:144-170` | **Open**: read the settings part through `[Content_Types]`/rels and use the reader's rule (or the model) | none |
| S10 | Low | **History restore ignores the room.** `history/restore` puts the old version in the session and in the key's history but not in the room's log, so co-editors never see it and the room's final file overwrites it; a later joiner of a protected document (edit config, view in the room) can still restore and name versions. Functional inconsistency more than a leak. | `history.rs:255-275` | **Open**: refuse restore while the key has a live room (409), or make it a room step | none |
| S11 | Low | **Callback amplification.** Every reconnect of an editor sends status 1 twice (leave, join) to the host through an unbounded job queue; a client that reconnects in a loop is limited only by the connection limits. | `coedit/mod.rs:113`, `:402`, `:430` | **Open**: coalesce status 1 per room (send the last editor set after a short quiet time) | none |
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
