# Phase 9: the document server's live channel (WP4, WP5)

What the web client (WP6) talks to. Code: `services/docserver/src/coedit/` (`room.rs` the sequencer and log, `live.rs` the routes,
`mod.rs` the callbacks and closing, `headless.rs` the engine subprocess). Plan: `PLAN.md` 6.1-6.5, 10. Tests:
`services/docserver/tests/coedit.rs` and the unit tests in `room.rs`.

The server stores and relays `steps`, the engine layer's payload (`steps.md`, stream A), byte for byte; its default step check
(`DocsPolicy`) decodes it with `docs_coedit` (model and codec only, no engine) to refuse a group no replica could read. The server only orders, stamps, stores and relays.

## Opening

1. `POST /ds/session` as today. The answer has `"coedit": true` when the server co-edits this file type (Docs only for now, setting
   `coedit_types`) and the switch is on.
2. `GET /ds/session/{sid}/document` as today. Two additions: the header **`X-Coedit-Seq`** is the log position the returned bytes
   already contain. When the key has a live room the bytes are the room's snapshot and the header says which seq it holds (so a second
   user never gets a private copy from the host): the room's file at seq 0 (`X-Coedit-Snapshot: file`), else the server's newest model
   snapshot (`X-Coedit-Snapshot: model`, `application/json`, `docs_coedit::from_snapshot`; steps.md 4). Without a room the header is
   `0` for the provider's own bytes (`versions == 1`) and absent otherwise.
3. Connect, send `hello` with that seq, apply `welcome.records` (everything after it), then go live.

## Transport

**WebSocket** `GET /ds/session/{sid}/live` (`ws://` on plain http, `wss://` behind TLS; same origin, so the browser's `Origin` check
passes). The session token is **not** in the URL: the first text frame is
`{"t":"hello","token":"<session token>","seq":N}` (10 s allowed). Text frames, one JSON object each, at most
`coedit_max_step_kb` + 4 KiB. The token lasts 15 min: send `{"t":"renew","token":"<renewed token>"}` before it ends or the server sends
`{"t":"expired"}` and closes. The socket lives as long as the token it was opened or last renewed with (its own `exp`, WP12 S3), and a member's queue is
bounded in bytes too (twice `coedit_max_log_mb`, WP12 S4): a reader that falls that far behind is cut off and resyncs. A second connection of the same session replaces the first (`{"t":"replaced"}`).

**Long poll** (use it after two failed upgrades; same messages, bearer header on every request):
- `POST /ds/session/{sid}/steps` with one client message as the body. `hello` answers `{"ok":true,"client":N,"edit":bool}`; anything
  else `{"ok":true}`; a refusal is `409 {"ok":false,"reason":...}`.
- `GET /ds/session/{sid}/steps?since=C` returns `{"msgs":[...],"next":C2,"closed":bool}`: the server messages after cursor `C`
  (start with 0, then pass the `next` you got; what is before the cursor is dropped; a new `hello` replaces the connection and the cursor starts from 0 again). Held up to 25 s when empty. A client that has
  not asked for 45 s is treated as disconnected.

## Client to server

| `t` | Fields | Meaning |
|---|---|---|
| `hello` | `token` (WebSocket only), `seq` | join with the document at log position `seq` |
| `steps` | `base`, `cseq`, `prev`, `steps` | one user action's steps, based on log position `base`; `cseq` counts the sender's groups from 1; `prev` = the sender's last group that must already be in the log (0 or absent = none; always checked) |
| `presence` | `data` | caret and selection, any JSON; at most about 20 a second (the rest are dropped), relayed, never logged |
| `renew` | `token` | a fresh session token |
| `bye` | | leave (the session stays open; the close request ends it) |

`steps` is taken when every record after `base` is the sender's own and `prev` is the sender's last group in the log (steps.md 3,
the same rule as `docs_coedit::sequencer`): a client may send a batch of groups on one base. A stale one is answered `reject` with
the head, **after** the records up to that head have reached the sender (the server holds the reject until the log's sync relayed
them): apply them, rebase your unsent groups, send again. A group whose `prev` is not the sender's last is refused `out_of_order`.
A resend of an already taken `cseq` is answered with its `ack` (no duplicate in the log); a `cseq` at or below the sender's last one
is never logged again, so a client made fresh for the same session (a reload after a resync) must continue after `welcome.last`. The
server keeps each slot's last group across compactions and restarts (`room.json`). The default step check (`DocsPolicy`) refuses a
payload no replica can read (`bad_steps`) and a passthrough `mediaSet` (`passthrough`); it decodes outside the room's lock.

## Server to client

| `t` | Fields | Meaning |
|---|---|---|
| `welcome` | `protocol`, `room`, `client`, `last`, `max_step`, `head`, `snapshot`, `edit`, `reason`, `peers`, `records` | `last` is this session's last group in the log (`cseq`, 0 = none): a new client continues at `last + 1` with `prev = last`; `max_step` is the most bytes one group's `steps` may have (`coedit_max_step_kb`; WP6: the editor refuses a larger group itself, since a message past the frame limit closes the socket instead of being answered); `client` is your slot (1 to 1023, stable per editing session, never reused in a room: the high bits of the ids you allocate; **0 for a session that may not edit**, which also sends no presence; an editor past slot 1023 joins read-only with `reason` `slots_full`; comment and review sessions stop taking slots 64 short of that, so they cannot lock editors out); `head` is the synced head; `snapshot` the seq the stored snapshot holds; `edit` false = you may not send steps (WP8: true for any session that may send something: edit, review or comment), `level` (`view`, `comment`, `review`, `edit`: what the server lets you send, `wp8.md`), `name` (the session's display name: the only author your comments and tracked changes may carry), `reason` `"protected"` when it is a later joiner of a protected document; `peers` = `{client, user, name, edit, presence}`; `records` = the log after your `seq` |
| `remote` | `records` | other users' records, in order |
| `ack` | `seq`, `cseq`, `steps`? | your group is `seq` in the log (after the sync to disk); `steps` = the logged payload when the server stamped author or date on it (WP8): take it instead of your own |
| `reject` | `head`, `cseq` | stale base, see above |
| `refused` | `reason`, `cseq`? | not taken: `read_only`, `protected`, `not_joined`, `rate`, `too_large`, `log_full`, `room_closed`, `storage`, or a step policy's reason (`forbidden`: a step the session's level may not send; `forged`: an author other than the session's on a record of your own id range, or any author on a record of another member's range that the room never stamped; `bad_steps`; `passthrough`; each of these four also ends the socket, audited); `quota` (also: a slot may have 1024 stamped comment and revision records in a room), `too_large` (also for the stamped form of a group, which stamping can make larger than the one sent), `bad_steps` (a payload with a line break: one group is one line); at join: `unsupported`, `not_loaded`, `room_full`, `bad_seq`, `unauthorized`, `room_closed` (the room is being finished, or this session already closed: reload and open again), `resync` (the records the client lacks went to the archive: reload the document) |
| `joined`, `left` | `peer` / `client` | a user came or went |
| `presence` | `client`, `data` | someone's caret |
| `keeper` | `client` | this client uploads the room's recovery copy (below) |
| `snapshot` | `seq` | the room's snapshot moved to `seq` |
| `error` | `reason` | a bad message: the server closes the socket (audited) |
| `closed` | | the room ended (the last editor left): reopen the document |
| `replaced` | | the same session connected again elsewhere |

A record: `{seq, client, cseq, base, user, name, ts, steps}`. `user` and `name` are stamped from the session, `ts` is server time in
milliseconds; the client's own values for them are never read. Your own records appear in `welcome.records` after a reconnect: match
them by `(client, cseq)` and treat them as acknowledged.

## Saves (WP5)

All tagged with the seq the sent bytes contain, as `?seq=N`:
- Only an **editing member of the room** may send a copy. A viewer, a later joiner of a protected document, and an edit session that never opened the live channel while a room exists get 403 or 409, and every copy must name its seq (a missing `?seq=` is 409). The seq of an autosave must be on disk already.
- **Snapshots are the server's own** (review N2): no editor uploads one. Every 2,000 groups, or when an eighth of `coedit_max_log_mb`
  is used, the server builds the room's model at its synced head from the current snapshot and the log with `docs-cli coedit-apply
  ... -o out.json` (`coedit_cli`), checks that it reads back, stores it (`snapshot` message to everyone) and moves the older log
  frames to the archive. **A .docx never becomes the room's snapshot** (review C1: a .docx round trip renumbers tracked-change
  revisions). **Without `coedit_cli` there are no snapshots**: the log is never compacted, and a long session ends at `log_full` or
  an editor's `quota` (refused; the client holds and retries). A session's first version is always the provider's original file
  (`original.bin`), never a model snapshot.
- **Autosave** `POST /ds/session/{sid}/autosave?seq=N`: the recovery copy (a .docx), as outside a room; it no longer moves the room's
  snapshot (`"snapshot": false`).
  The session's recovery copy keeps the seq it names (`autosave.seq`).
- **The room's final file** (the last editor gone; a room only comment or review sessions joined finishes the same way when the last of them closes and the log holds groups, so its comments reach the host, review M1/M2): the snapshot when it is a file holding the whole log; else, with the engine tool, the snapshot with the log applied, and nothing else (WP12 S7: no client's copy is final then; when it cannot be made the finish is deferred and the idle close tries again; after 12 tries the host gets status 3 without a url, the log and the copies stay on disk); without the engine tool (an operator override, warned at start) the newest by seq of the closing editor's copy, the room's newest save, the closing session's recovery copy and the snapshot when it is a file (`coedit.final_stale` audited when behind).
- **A close of an editor that is not the last** with a copy (H1): the copy is kept as that session's recovery copy (a version of its
  own history at the quiet close) and audited (`coedit.close_copy`), never dropped.
- **Save / forcesave** `POST /ds/session/{sid}/save?seq=N`: `N` above the head is **409 `catch_up`**. With the engine tool (`coedit_cli`)
  the stored file is the server's own (the snapshot with the log applied, at the head), never the client's bytes, and a save it cannot
  build now is a 409 (WP12 S7; the editor retries, then shows the error); without it the
  client's copy is stored, and since the p9-web review (M6) a copy a little behind the head is taken too (a busy room no longer
  refuses every save). The room remembers the newest save (`room.json` `saved`: seq, session, version) as a candidate for its final
  file. Callback status 6 with `users` = you and `actions` `[{type:2}]`.
- **Close** `POST /ds/session/{sid}/close?seq=N` with the final copy as the body (as today): used as the room's final file when `N` is
  the head only without the engine tool (WP12 S7). Not the last editor: the server answers `{"status":null,"callback":"ok"|null}` (the status 1 for the disconnect, when it was
  sent) and does nothing else. The last editor: after `coedit_grace_s` the server makes the file (with the engine tool only the snapshot with the log applied by
  `docs-cli coedit-apply`; without it this copy, else the newest saved copy), sends status 2 or 4 and ends the room; the answer is `callback: "deferred"`.
- A page killed without a close: the idle close does the same after `close_idle_minutes`.

## Limits and refusals (config keys, `packaging/docserver/README.md`)

`coedit_max_users` per room (sessions that may not edit take at most three quarters of it, WP12 S5), `coedit_max_step_kb` per message, `coedit_max_msgs_per_s` per member, `coedit_max_log_mb` per room (the log since the last snapshot; one editor may use a quarter; a snapshot moves the older frames to `steps.archive` and the live log shrinks), `coedit_fsync_ms` and 64 records per
sync. A view session receives records and presence and sends none. A comment or review session sends what its level allows
(`DocsPolicy`, `docs_coedit::policy`, `wp8.md`). The protection rule
(PLAN 10.3) is by the document: `w:documentProtection` with enforcement on makes the first editor the only one who may type.

## The web client (WP6/WP7)

`services/docserver/static/coedit.js` (`/ds/coedit.js`, loaded by `editor.js` only for a co-editing session) and the co-edit build of
Docs (`/docs-coedit/`, `docs-coedit-web`): `docs/phase9/wp6-wp7.md`.

## Open ends for stream A / WP6

- `docs-cli coedit-apply <base> <steps.jsonl> -o <out>` (one `steps` payload per line, log order) is the command the server runs; if
  steps.md fixes another shape, change `headless.rs` only.
- The keeper's autosave timer, the seq bookkeeping, rebase and the presence throttle (10 Hz) are the client's.
