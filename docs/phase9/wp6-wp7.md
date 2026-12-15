# Phase 9 WP6 + WP7: the web side of Docs co-editing (transport, editor bridge, presence, offline and reconnect)

| | |
|---|---|
| **Status** | Done on branch `p9-web` (from `phase-9` 0c9d6293), 2026-12-15. Not merged, not pushed. |
| **Owner decisions in force** | P9-O13 (the co-edit code is a separate, lazily loaded module; the single-user Docs wasm budget is not raised), O3 (only through the document server), O2 (Docs only), O5 (no co-editing on protected documents), O6 (every dropped or notice step is shown), O9 (offline edits in memory only), O11 (plain `ws://`). |
| **Contract read** | `steps.md` (payload, ordering, base and snapshots), `server-protocol.md` (live channel, refusals, saves), `wp2-wp3.md` §2, §4a, §4b. |

## 1. Bridge design (decided before the code)

### 1.1 Where each part runs

```
host page ── api.js ── /ds/editor (editor.js) ────────────── postMessage ───────────── /docs-coedit/ (Docs, `--features coedit`)
                        │  session, saves, history (as today)                           docs-coedit-web::frame (each frame):
                        │  /ds/coedit.js (lazy, only for a room):                         room install from the room's base,
                        │    WebSocket /ds/session/{sid}/live,                             receive (all queued entries at once),
                        │    long-poll fallback after two failed upgrades,                 outgoing, reject, on_refused/resume,
                        │    reconnect with backoff, token renew on the socket,            reconnect + welcomed(last), events,
                        │    users strip, offline status, notices (O6),                    presence out (10 Hz), remote carets
                        │    seq-tagged save / autosave (keeper only) / close             painted at the end of each pass
```

- **The socket stays in the wrapper** (PLAN F13: the editor never talks to the network). The wrapper relays server messages to the
  editor as the server's own JSON text, and sends what the editor hands it as is: the wrapper never parses a step payload.
- **The co-edit module is a second build of the Docs web app** (`wp2-wp3.md` §2): `docs-web --features coedit`, built into
  `dist/docs-web-coedit` and served at `/docs-coedit/`. Only that build links `docs-coedit` and our bridge crate
  `domains/docs/crates/docs-coedit-web`. The wrapper loads it instead of `/docs/` only when the session answer says `coedit: true`
  and the shell config names the co-edit route; a single-user open, local mode and the APK keep `/docs/` (P9-O13, O3).
- **Wrapper code for rooms is lazy too**: `services/docserver/static/coedit.js` (`/ds/coedit.js`), fetched by `editor.js` only for a
  co-editing session. `editor.js` gets small hooks (route, open, save/close seq, renew).

### 1.2 The upstream hook (one carried patch, default build untouched)

`wordcraft/0175` (category `coedit`):
- `apps/wordcraft-web/Cargo.toml`: a `coedit = []` feature (the domain build maps it to `dep:docs-coedit-web`).
- `apps/wordcraft-web/src/web.rs`: the one line `bridge.sync(ctx, &mut self.app, self.warm.is_some());` becomes
  `sync(bridge, ctx, &mut self.app, self.warm.is_some());`, and a function `sync` at the **end of the file** calls the host bridge and,
  `#[cfg(feature = "coedit")]`, `docs_coedit_web::frame`. No line above the end of the file moves, so no panic location of the default
  build changes (Rust embeds file:line:column of every `#[track_caller]` site, `RefCell::borrow_mut` included).
- Nothing in `host.rs`: the bridge crate adds its own `message` listener with the same parent-window and origin check as `host.rs`,
  wraps `Services::blocked` once (Open and New refused in a room), and pushes its opens into `Services::host_opens` so the host bridge's
  own `opened`/`failed` answer, name, read-only and download flags apply unchanged.

The generator learns one key: `domain.toml [web] features = { coedit = ["docs-coedit-web"] }` adds an optional path dependency and
the named feature to the generated `docs-web` manifest. The default build does not enable it.

### 1.3 Messages between the wrapper and the editor (`wordcraft:` prefix)

| Message | Direction | Fields | What the editor does |
|---|---|---|---|
| `coeditOpen` | wrapper → editor | `name, bytes, kind ("file"\|"model"), seq, client, edit, readOnly, canDownload, canPrint` | The room's base read with `docs_coedit::base_from_bytes` (`file`) or `from_snapshot` (`model`, `x-coedit-snapshot: model`); opened through the host-open path (a `model` snapshot as a .docx made from that base, for the name and flags only); once shown, the session's model is set to the exact base unless it is already model-equal, and `room::install(Room::new(base, seq, client))`. A room already installed is left first: its unsent text is shown (`Dropped`). |
| `coedit` | wrapper → editor | `msgs: [server message text]` | Queued; each frame (not during an IME composition) consecutive `welcome`/`remote`/`ack` entries go to **one** `room::receive` call (positions of remote carets mapped too); `reject` → `room::reject`; `refused` with `cseq` → `room::refused`; a `welcome` (first or after a reconnect) → `room::reconnect`, `room::welcomed(welcome.last)`, then its records; `presence` → a remote caret. |
| `coeditPeers` | wrapper → editor | `peers: [{client, name}]` | Names for the remote carets (colour by slot, same palette as the strip). |
| `coeditNet` | wrapper → editor | `online` | Nothing is sent while offline; the next `welcome` resumes. |
| `coeditSend` | editor → wrapper | `msgs: [text]` | `steps {base, cseq, prev, steps}` (prev always, steps.md 3) and `presence {data:{a, f}}` (at most 10 a second, on change, editors only). |
| `coeditState` | editor → wrapper | `seq, pending, ready` | The wrapper tags save, autosave and close with `?seq=`, and uses `seq` for the next `hello`. |
| `coeditEvent` | editor → wrapper | `kind (dropped\|notice\|badGroup\|retry\|resync), text` | Shown to the user (O6): dropped and notice text in a panel with Copy; bad groups and retries as passing notes; a resync reloads the room's document. |

### 1.4 Rules that follow from the contract

- **Base**: never the editor's own open result as the base: the base is `base_from_bytes` / `from_snapshot`, and the shown model is set
  to it (steps.md 4).
- **One batch in flight** is `docs_coedit::Client`'s; the bridge calls `room::outgoing` every frame while online and the session may
  edit, which also captures host edits made outside a command (`Session::coedit_sync` semantics: the plugin text-map apply,
  `stamp_save`); the bridge calls `coedit_sync` explicitly when the document's revision or its save stamp moved without a command.
- **`welcomed(welcome.last)` after every welcome**; `reconnect` before it clears the batch so pending groups go again (the server acks
  a resend it already holds).
- **IME**: while the editor shows a preedit (composition), remote entries wait in the queue; they are applied when it commits.
- **Selection**: `room::receive` maps the local anchor and focus through remote steps; remote carets are mapped the same way.
- **Open/New in a room** are refused (`file.new`, `file.open`, `file.newFromTemplate`, `file.recover`, `file.close`, `file.versions`,
  the Backstage New/Open/Recover pages); any other command that replaces the document ends the room and resyncs.
- **Saves**: `?seq=` = the editor's confirmed seq. Save is taken only at the head (`catch_up` 409: the wrapper asks again shortly);
  only the room's keeper sends the recovery copy; the close carries the final copy as today, tagged.
- **Read-only members** (view sessions, later joiners of a protected document, `welcome.edit == false`) install the room to see edits
  live and never send.
- **Resync** (`Event::Resync`, a gap, `refused resync`): the wrapper reloads the room's document (`/document`), reconnects, and sends a
  new `coeditOpen`; the editor shows the text of edits it could not send first.

## 2. What was built

| Part | Where | Content |
|---|---|---|
| Bridge crate | `domains/docs/crates/docs-coedit-web` (`proto.rs`, `link.rs`, `app.rs`, `web.rs`) | `proto`: the server messages the editor acts on (records keep their payload bytes, own records are acks), `steps`/`presence` out, the slot colours. `link`: the room calls on a `Session` in the contract's order (all entries of a batch in one `receive`, `reconnect` + `welcomed(last)` at every welcome, `reject`, `refused` with retry after 1 s, presence at most 10 a second, nothing sent offline or by a read-only member, a group over `welcome.max_step` refused before it is sent, the save stamp kept out of the room). `app`: open through the host-open path, install on the exact base, `Services::blocked` wrapper, remote carets on screen. `web` (wasm32 only): the listener (parent window and origin only), posting, painting at the end of each pass, test seams `__coeditProbe`/`__coeditRun`. |
| docs-coedit additions | `room.rs`, `client.rs` | `room::receive_mapping` (other users' carets through the same rebase as the selection), `room::unstamp`, `Client::pending_text` (shown before a resync). |
| Upstream hook | `patches/wordcraft/0175` (REGISTER row, category `coedit`) | `web.rs`: one line changed in place, a `sync` function appended at the end of the file; `Cargo.toml`: `coedit = []`. Nothing in `host.rs`. |
| Generator | `xtask/src/domain.rs`, `domains/docs/domain.toml` | `[web] features = { coedit = ["docs-coedit-web"] }`: an optional path dependency and a non-default feature in the generated `docs-web` manifest (unit test). |
| Build | `scripts/build.sh docs web-coedit` | the same page with `data-cargo-features="coedit"`, dist `$OFFICE_TARGET/dist/docs-web-coedit`; `ci.sh build docs web` builds it after the default one. |
| Serving | `services/suite-serve/src/lib.rs` | `/docs-coedit/` mounted like an editor when its dist is there, and named in `shell-config.json` (`apps[docs].coedit`); tests. Docker image: `packaging/docserver/build.sh` copies the dist when present. |
| Wrapper | `services/docserver/static/coedit.js` (new, `/ds/coedit.js`), `editor.js` | section 1.1, 1.3; users strip (names, colours, a count under 600 px), connection status, the notices panel (dropped / notice texts with Copy; the drops of one merge, one group per keystroke, shown as one text), long poll only when the socket brings no welcome twice while the server answers plain requests, renew on the socket, `?seq=` on save, autosave and close, keeper-only autosave (the others keep it as the close's final copy), no history restore in a room. The CSS is a constructed sheet: the wrapper's CSP (`style-src 'self'`) refuses an inline `<style>`. |
| Server | `services/docserver/src/coedit/room.rs` | `welcome.max_step` (the payload limit), with a test assertion; `server-protocol.md`. |
| Strings | `i18n/shell.tsv` (19 rows `co.*`), `web/shell/i18n.json` | en, uz-Latn, uz-Cyrl, ru; Uzbek `reviewed:agent-opus:2026-12-15`. |
| Specs | `ci/web-smoke/coedit-docs.spec.ts`, `playwright.coedit-docs.config.ts`; `generic-host/host.mjs` takes `?key=`, `?user=`, `?uname=`, `?lang=` | section 3.3. Wired into `ci.sh docserver` (fails when the co-edit dist is missing). |
| CI | `scripts/ci.sh` | `coedit` job also runs `docs-coedit-web` tests; `test-ours` runs it with the `coedit` feature group; `sizes` row `docs+co` against `[docs-coedit]`; quick-profile triggers. |

## 3. Measurements (this PC; Chromium with SwiftShader, loopback, plain http)

### 3.1 Sizes (`ci.sh sizes`, brotli -q 11 --lgwin=24)

| Build | wasm raw | wasm brotli | JS brotli | budget | headroom |
|---|---|---|---|---|---|
| default Docs, `phase-9` 0c9d6293 (built here) | 45,667,575 | 9,979,728 | 21,129 | 10,002,720 | 22,992 |
| **default Docs, `p9-web`** | 45,667,575 | **9,979,728** | 21,129 | 10,002,720 | 22,992 |
| **co-edit Docs (`--features coedit`), `p9-web`** | 48,394,562 | **10,281,306** (+301,578) | 21,216 | 10,346,784 (new `[docs-coedit]`) | 65,478 |

- **The default build is byte-for-byte unchanged**: the wasm and the JS glue have the same SHA-256 before and after
  (`90d48e18…719d`, `7a7efb36…8b13`); only trunk's file-name hash differs (`69c636d4…` vs `3014c445…`, it hashes the cargo invocation).
  No loader hook was needed in the default build.
- The co-edit build costs **+301,578 B brotli** over the default one (PLAN §12 projected 40-80 KB for B): the whole of `docs-coedit`
  (codec with serde for every step kind, capture with Myers alignment and `doc_eq`, apply, rebase, client), wordcraft's `coedit` seam
  (0170-0172 on: about 10 KB, `wp2-wp3.md` 3.5a) and the bridge. Not attributed further. Someone who opens a room downloads the
  co-edit build **instead of** the default one, so their extra download is about 302 KB; nobody else downloads anything more.
- Wrapper side (served by the docserver, not in a budget): `coedit.js` 16,430 B raw / 4,979 B brotli, loaded only for a room;
  `editor.js` +638 B brotli. The shell catalog `i18n.json` grows by 1,426 B brotli (the wrapper reads the shell's catalog): `[shell]`
  69,525 of 81,920.

### 3.2 Latency (the two-tab spec, 20 single keystrokes; through the test seam, so an upper bound)

| | p50 | p95 | max | runs |
|---|---|---|---|---|
| keystroke in tab A until tab B's model has it | 251-389 ms | 397-590 ms | 590 ms | 4 quiet runs |
| keystroke in tab A until A's group is acked (`pending` 0) | 317-453 ms | 449-658 ms | 658 ms | 4 quiet runs |

Each number includes Playwright's keystroke, two `evaluate` round trips and a 30 ms wait per probe poll, SwiftShader frames of two
editors on one CPU, and the server's batched fsync (20 ms here; data dir on C:). Runs while a cargo build (mine or another agent's) used the CPU gave p50 536-649 /
p95 1,546-1,880 ms. Not measured: paint latency on a GPU, a phone, a real network.

### 3.3 Specs (`ci/web-smoke/coedit-docs.spec.ts`, real `hoshiya-serve` with `coedit = true`, generic ONLYOFFICE-API host, final run 7 of 7 passed, 7.6 min)

| Test | Result |
|---|---|
| Two tabs: typing at once (start and end), bold while the other types, a table (2x3) and a comment at once, typing in the new cell, presence (the other's caret with the name, in the cell), users strip, `file.new` refused in a room, save in the room (callback 6, no `catch_up`), both close: callback 2, the host's file holds both users' text and the table | pass; models equal (hash), 1 table, 1 comment |
| IME: a composition (`Input.imeSetComposition`) open in tab A while B types; A's seq does not move during it; after the commit both converge with both texts | pass (`seq` 0 during the composition, then converged) |
| **C14 live**: three tabs, tab C offline (`setOffline`) for **300 s** while all three type (C 32 bursts, A at the start, B deletes), offline status shown; on reconnect all converge | pass: **118 offline groups, 32 of 32 words kept, 0 dropped, 0 notices, 1 rebase, 0 rebased steps that failed** |
| Server restart mid-session: both tabs type while it is down; restart; converge | pass, re-converged **2.97 s** after the restart began |
| Drops told: B (offline) types into a paragraph A deletes (C6): B sees the panel with the text; a 24 KB paste over a 16 KiB limit: refused before sending, taken out, shown to the paster | pass (screenshots `dropped-b.png`, `refused-paste-a.png`) |
| Long poll: a tab whose sockets are closed before any server message switches to the long poll and co-edits with a socket tab | pass |
| View-only member: sees the edits live, its typing goes nowhere | pass |

Natively (`cargo test -p docs-coedit-web`, 10 tests): two members through the reference sequencer converge; held during a composition;
nothing sent offline, `prev` after a reconnect; `too_large` told and `rate` retried; a group over `max_step` never sent; the save stamp
sends no group; remote carets map through later groups and not through the groups they came with. Clippy `-D warnings` clean (native and
wasm32).

### 3.4 Screenshots (`docs/phase9/evidence/wp6/`)

`before-a.png` (a room just opened: strip "Connecting/Connected"), `after-a-presence.png` / `after-b-presence.png` (Bob's caret in the
table cell with his name, Alice's selection tint, the strip), `offline-c.png` (the offline status), `reconnected-c.png`, `dropped-b.png`
(the notice panel with LOSTWORDS and Copy), `refused-paste-a.png`.

### 3.5 CI jobs (`OFFICE_TARGET=E:/office-target/p9-web`)

| Job | Result |
|---|---|
| `queue` | ok (wordcraft 85 patches, REGISTER check) |
| `i18n` | ok (lint, roundtrip, check-stale) |
| `notices` | ok (no new third-party crate) |
| `sizes` | Docs rows ok (section 3.1); sheets/slides/pdf INFRA (not built here) |
| docserver: clippy `-D warnings`, tests (docserver, fake-hrm, suite-serve) | ok |
| docserver: `fmt-services` | fails, **also on `phase-9`**: `cargo fmt --all` reaches the domain crates (docs-office, docs-plugins, docs-bind, docs-diff...) that are not fmt-clean at 100 columns; my files are clean |
| `coedit` | ok: docs-coedit lib, codec, suite, s0, review; docs-coedit-web 10/10; fuzz 200 sessions: 0 diverged, 0 lost silently, 7 joins not applied, 0 capture misses (55 s) |
| `lint` (part) | root `cargo fmt --check` and clippy `-D warnings` ok; wordcraft `cargo fmt --check` ok; xtask `domain::` tests 4/4. The four upstream clippy ratchets were not run (section 5) |

## 4. Findings

| # | Fact | Evidence | Consequence |
|---|---|---|---|
| F-W1 | **Rust panic locations would have changed the default build**: every `#[track_caller]` site (`RefCell::borrow_mut`, `unwrap`) embeds file:line:column, so a hook inserted above them changes bytes even when compiled out. | the hook design; SHA-256 equal after | the hook is one line changed in place plus code at the end of `web.rs`; `host.rs` untouched |
| F-W2 | **A save in a room was always answered `catch_up`**: `stamp_save` changes the model (core properties, zoom); captured and sent at once it moved the head between the copy and its `?seq=`, the retry stamped again. | spec: 409 `/save?seq=` six times, then the session failed | `room::unstamp`: a save stamp stays in the saved copy and out of the room (per-copy metadata). Deviation from the brief's "call `coedit_sync` after `stamp_save`": the plugin text-map apply is still synced at once (the document revision moved). |
| F-W3 | **A group larger than the server's frame limit closes the socket instead of being refused**: the server sets the WebSocket frame limit to `max_step_bytes + 4 KiB`, so a big paste reconnected forever (its resend closed the socket again). | spec: BIGPASTE never told | `welcome.max_step` (server) and the editor refuses such a group itself as `too_large`. |
| F-W4 | **A non-keeper's close had no final copy**: the editor counts every autosave as handed over, and the wrapper dropped non-keeper autosaves; with no `coedit_cli` the room's final file then fell back to the snapshot (the original file), losing everything. | spec: callback 2 delivered the original bytes | the non-keeper keeps its autosave as the close's final copy (not uploaded). **Server gap (stream B):** without `coedit_cli` the final-file choice never considers a forcesave copy at the head; with the CLI (the image's default) the headless apply covers it. |
| F-W5 | **Remote carets mapped through the groups they arrived with landed in the wrong place** (a caret typed into a new table drawn in the paragraph before it): the server relays presence at once and records after their sync. | after-a-presence screenshot | carets are set after their batch's groups, and mapped only through later batches |
| F-W6 | **The default idle close (5 min) ends an offline co-editor's session**: a 5-minute cut would close it and its unsent groups would be shown as dropped on return. | config | the spec sets `close_idle_minutes = 15`; owner decision below |
| F-W7 | **The wrapper CSP refuses inline styles** (`style-src 'self'`) | first strip unstyled | constructed stylesheet |
| F-W8 | Autocorrect capitalises a sentence start in the other tab's text too (it is part of the typist's group) | spec texts | none (expected); specs compare without case |

## 5. Not done, not measured, open

- The full **`ci.sh lint`** was not run: its four upstream clippy ratchets need tens of GB of E: and hours. Only
  `wordcraft-web/src/web.rs` and its manifest changed upstream (rustfmt-clean, the call compiled out in the upstream workspace).
  `gen-check`, `deny` and `test-ours` were not run either (`gen-domain docs` was run and its output committed; no dependency added).
- Undo/Redo in a room (selective, `docs-coedit`) is not exercised in the browser specs, only natively (`wp2-wp3.md`).
- **Not on a phone or the emulator** (PLAN 11): the IME hold is proven with CDP composition events in desktop Chromium only.
- **Comments**: a comment is created and travels; its author is the editor's default ("WordCraft User"), since server stamping is WP8.
- **Plugins during remote typing** (hold remote groups for an invocation, PLAN 10.4) and **protected documents** (the notice exists,
  `co.protected`, untested) are WP9.
- The long poll is proven only against a socket closed before any message (Playwright `routeWebSocket`), not behind a real proxy.
- Page death: the close carries the final copy with its seq (tested through `close()`); a killed tab (no close) relies on the server's
  idle close and the headless apply, not run here (no `coedit_cli` in the spec).
- Remote carets: drawn from the previous frame's page rectangles (one frame late while scrolling); a caret in a header/footer or
  text box story is clamped, not drawn specially; no selection tint across pages beyond what `selection_rects` gives.
- The test seams `__coeditProbe`/`__coeditRun` ship in the co-edit build (same-origin only; `__coeditRun` goes through the same
  `WordApp::run` and its blocked list as a ribbon button).

## 6. Decisions for the owner

| # | Decision | Options | Recommendation |
|---|---|---|---|
| W-O1 | **The co-edit build's own budget** `[docs-coedit] wasm_br_max = 10,346,784` (measured 10,281,306 + 10 % of the co-edit delta, rounded to 16 KiB; the default Docs budget unchanged) | accept / ask for a smaller module first | **Accept** for the gate: the module is only fetched for a room; the +301,578 B is 4-7 times the plan's projection, so a size pass on `docs-coedit` (serde of the step kinds, `doc_eq`) is worth a later work item. |
| W-O2 | **Idle close vs. an offline co-editor** (F-W6): the default `close_idle_minutes = 5` ends the session of a tab offline longer; its unsent edits are then only shown as dropped | keep 5 / raise the default for co-editing (e.g. 15) / let the room keep a member's session while its live channel is quiet | **Raise the documented recommendation to 15 for co-editing installs** (one env, `DOCSERVER_CLOSE_IDLE_MINUTES`), and a later server change that counts the live channel's last message as activity. |
| W-O3 | **Final file without `coedit_cli`** (F-W4, stream B): the room's final file ignores a newer forcesave copy | fix in the server / require the CLI for co-editing (the image's `auto` already does) | **Fix in the server** (small): a saved version at the head is a valid final file. |

## 7. Next

WP8 (comments and review: server stamping of author and date, the permission rules), WP9 (protected documents, plugins under
co-editing), then WP10's three-user harness, which can reuse this spec's host, seams and server setup.

## 8. Independent review (2026-12-15): one line per finding

Each finding was checked against the code first. None was refuted; one is fixed in part (M6 without the engine tool).

| # | Finding | Result |
|---|---|---|
| H1 | A non-last editor closing with unsent groups lost them silently (the server ignored its copy when others remained) | **Fixed.** The wrapper waits up to 5 s for the editor's pending groups before a close (not on `pagehide`, which cannot wait), else warns (`onWarning` 4) and sends the copy; the server keeps a non-last editor's copy as that session's recovery copy (a version of its own history at the quiet close) and audits `coedit.close_copy`. Tests: docserver `a_copy_from_an_editor_that_is_not_the_last_is_kept`; spec "closing" (Alice types a burst and closes at once, Bob has every letter). |
| H2 | A non-keeper's kept autosave was never cleared and could win as a stale or pre-resync copy | **Fixed.** Cleared on a successful save and on every (re)open; used only while its seq equals the editor's current seq. |
| M1 | The final file ignored the room's newest save | **Fixed.** `room.json` `saved` (seq, session, version), set by every save in a room; the final file takes the newest candidate by seq (client copy, save, recovery copy, file snapshot). Test: `without_the_engine_tool_the_final_file_is_the_newest_save`. |
| M2 | A client's `?seq=head` copy was trusted before the server's own file | **Fixed.** With `coedit_cli` the headless apply is used first for the final file and for every save in a room; client copies are a fallback. Test `one_user_alone...` now checks the server's file wins; four callback tests run the no-tool path explicitly. |
| M3 | Long poll: a failed `POST /steps` was swallowed, the batch hung | **Fixed.** A failed POST reconnects (the editor resends after the welcome); the watchdog runs from the last ack/reject/refused (or the start of a batch), not from any message. |
| M4 | Remote carets were moved twice through the sender's own group | **Fixed.** Presence carries `c`, the sender's last cseq; a caret waits until this editor holds the sender's groups up to `c` (3 s at most) and is then set as it is. Native test `a_caret_waits_for_the_senders_groups...`; the spec now compares the position Alice holds for Bob with Bob's own focus (after typing and in the new table cell). |
| M5 | A refusal during a resync's join left `C.first` unsettled and `resyncing` stuck | **Fixed.** A join refusal of the resync kind fails the pending join, which is retried up to 3 times (also the first open); other refusals fail it with their message. |
| M6 | Saves in a busy room failed after 5 `catch_up` retries | **Fixed with the engine tool** (the save stores the room's own file at the head; any `?seq` not above the head is taken); **without it** a copy behind the head is now taken as it is (the newest save candidate holds its seq) instead of refused. Only a copy claiming more than the head is `catch_up`. |
| M7 | `mailings.labels`, `mailings.envelopes`, `mailings.finish` replace the document but were not blocked | **Fixed**: blocked in a room (the blocked hook sees no parameters, so envelopes with `add` are refused too; the document-replaced guard covers the rest). |
| M8 | Test honesty | **Fixed:** a 72 KB synthetic fixture so the last editor's close goes as `/autosave?seq=` + a bodiless close (the recovery copy now records its seq, `AutosaveRec.seq`); the specs run without and with `DOCS_CLI` (section 8.1); the view-only spec asserts 0 groups sent and 0 refusals; `run()` waits for its own run counter; the C14 check matches whole words; probes wait for a frame made after the call. |
| L | IME held acks too and without a cap | **Fixed**: acks/rejects/carets are not held; the hold ends after 10 s (2 s first: the IME spec showed a word typed by the other tab on a loaded machine takes longer). |
| L | The notice panel stole focus | **Fixed**: announced (`aria-live`), not focused. |
| L | Ghost carets after a member left | **Fixed**: `left` removes the caret; the wrapper's member list prunes too. |
| L | Test seams always on | **Fixed**: only when the editor origin's `localStorage["wordcraft.coeditTest"] = "1"` (the specs set it with an init script). |
| L | `unstamp` reverted user edits of `created`/`last_modified_by`; a same-frame Ctrl+S could leak the stamp | **Fixed in part**: only when the revision moved (a stamp always moves it). A command run in the same frame as Ctrl+S captures the stamp before the bridge sees it: then it travels once (converges; costs at most one save retry). Documented. |
| L | No warning when the co-edit dist is missing | **Fixed**: suite-serve warns at start that co-editing falls back to one private copy per session. |
| L | `may_send` not refreshed on a read-only welcome | **Fixed**: a welcome with `edit:false` stops sending; the wrapper reopens the document read only. |
| W-O2 | Idle close vs. offline co-editors | **Done** (owner decision pending the owner's word): entrypoint default 15 min with co-editing on, README row; live channel messages touch the session (at most once a minute). |

Found while verifying M4: the server relayed a caret only when 50 ms had passed since the member's last one and **dropped** the others,
and a loaded server reads a socket in bursts, so the last caret of a burst could be dropped (seen in 3 of 4 runs: Alice held Bob's
caret at offset 2 while Bob's was at 10, though Alice held all of Bob's groups and no caret was waiting). Round 3 fixed it in the
server: a caret within the window is kept (the newest wins) and relayed when the window ends (`Room::presence`/`flush_presence`;
room test `the_last_caret_of_a_burst_reaches_the_others`: ten carets in one window arrive as the first and the tenth). The editor's
interim re-send (300 ms / 1.5 s / 5 s) was removed again (section 8.2).

### 8.1 Verification after the review fixes

| Check | Result |
|---|---|
| Default Docs wasm vs `phase-9` | **byte-identical**: SHA-256 `90d48e1804b566ac72906874290fab2bf474146f76cd54503f7d1649b3a9719d` (wasm) and `7a7efb36…8b13` (JS) for both, rebuilt from scratch after the review fixes |
| Co-edit build | 10,290,057 B brotli (+310,329 over the default; budget 10,346,784, headroom 56,727), built with the round's code before the last commit (`a4f11005`: caret resends, 10 s hold) |
| docs-coedit-web native tests | 13 of 13 at `ce1c3e2d`; clippy `-D warnings` clean (native, wasm32 earlier). The two tests changed by `a4f11005` were **not run** (disk, below) |
| docserver tests | `coedit.rs` 20 of 20 (with the two new tests H1, M1); lib, fake-hrm, suite-serve as before; clippy `-D warnings` ok |
| Specs without the engine tool (`ce1c3e2d` builds) | 7 of 8: closing (new, large document, `/autosave?seq=26` 74,313 B + bodiless `/close?seq=26`, final file holds both users' last edits), C14 300 s (122 offline groups, 33 of 33 words kept), restart, drops, long poll, view-only (0 groups sent, 0 refused), IME pass; **two tabs failed on the new caret-position check** (the dropped last caret above) |
| Specs with `DOCS_CLI` (the engine tool, `ce1c3e2d` builds) | 7 of 8: everything above passes with the server's headless files; **two tabs failed on the same caret check** |
| Recheck (caret bookkeeping build) | two tabs: the caret check passed with `DOCS_CLI` and failed once without; the save then timed out after 30 s with the engine tool on a machine at p50 1.6 s keystroke latency (other builds); IME failed at the 2 s cap (now 10 s) |
| `queue`, `i18n` | ok (`a4f11005`) |
| `notices` | ok earlier; no dependency added since (one web-sys feature) |
| `coedit` job, `sizes` job, a full spec run of `a4f11005` | **not run**: E: fell to 46-55 GB from other agents' builds (my output 1.3 GB), below the 70 GB rule, so no wasm or native rebuild was started |

### 8.2 Round 3: the server-side caret fix, verified (2026-12-16, `run-r3.sh` on `47874f28`, E: at 155-247 GB free)

The server now keeps the newest caret of a 50 ms window and relays it when the window ends (`7df0eb03`); the editor's interim re-send
was removed, since the server fix alone made the caret check pass in all four spec runs below.

| Check | Result |
|---|---|
| docserver, fake-hrm, suite-serve | build, clippy `-D warnings`, tests all ok; docserver lib 40 passed (with `the_last_caret_of_a_burst_reaches_the_others`), `coedit.rs` 20 of 20 |
| Default Docs wasm vs `phase-9` | **byte-identical again**: SHA-256 `90d48e1804b566ac72906874290fab2bf474146f76cd54503f7d1649b3a9719d` (wasm), `7a7efb36713fc7a990c7c39e7f649ee6770bf698ff894d63515d6dc783c78b13` (JS); 9,979,728 B brotli of budget 10,002,720 |
| Co-edit build | **10,292,076 B brotli** (+312,348 over the default) of the `[docs-coedit]` budget 10,346,784, headroom 54,708; JS 21,200 of 24,576 |
| `coedit` job | ok: docs-coedit lib, codec, suite, s0, review, **docs-coedit-web 13 of 13** (release); fuzz 200 sessions: 0 diverged, 0 lost silently, 7 joins not applied, 0 capture misses |
| `sizes` | Docs and docs+co ok, shell 69,525 of 81,920, plugins ok; exit 2 only for the sheets/slides/pdf dists not built in this target |
| `queue`, `i18n`, `notices` | ok |
| Specs, full file, 4 runs (300 s cut in each) | **8 of 8 in every run**: without the engine tool 8/8 (9.8 min) and 8/8 (9.0 min); with `DOCS_CLI` 8/8 (9.4 min) and 8/8 (8.6 min). C14 live: 114 / 110 / 110 / 122 offline groups, 31 / 30 / 30 / 33 of the words typed offline, **0 missing** in each. The caret check (Alice holds Bob's caret at Bob's own focus, after typing and in the new table cell) passed in all four. Keystroke to the other tab's model p50 442-1,234 ms, p95 1,012-2,454 ms (upper bound through the test seam; the machine was shared with other builds) |
| Screenshots | `docs/phase9/evidence/wp6/` from the first run without the engine tool (Bob's caret with its name tag in the table cell he typed in) |
