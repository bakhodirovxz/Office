# Phase 9 (Real-time co-editing): execution plan

> **Owner decisions and requirements in force**
> - **Owner "Go" 2026-12-14 on the implementation with B (P9-O12), and P9-O13 = (a): co-editing code is NOT added to the Docs wasm;
>   it ships as a separate lazily loaded module fetched only when a co-editing room opens (+~2 d in WP6), so single-user opens and
>   phones keep today's Docs size and budget.** WP2-WP12 go (Docs scope); WP13/WP14 still wait for the Docs gate (O2).
> - **Spike done 2026-12-14 (`docs/phase9/spike-report.md`): the decision rule (§4.5) chooses B**, server-ordered steps with rebase;
>   A (yrs) is out on M7 and M9. The implementation go (WP2 onward) is asked there (P9-O12, P9-O13).
> - **Owner "Go" 2026-12-14 on this plan: every recommendation of §16.4 (P9-O1..O11).** The spike (WP0-WP1) starts now; the
>   implementation (WP2 onward) needs a second go after the spike report (P9-O1). Docs only for the gate (O2), co-editing only through
>   the document server (O3), strict runs as fast with a warning (O4), no co-editing on protected documents (O5), an unmergeable edit is
>   dropped with a notice showing its text (O6), step log kept with no UI (O7), no `changesurl`/`history` (O8), offline edits in memory
>   only (O9), capacity measured and documented on one node (O10), plain `ws://` allowed (O11).
> - **Phase 7 gate passed 2026-12-12** (owner "Go"). The owner accepted the next-phase proposal (`docs/phase7/gate-review.md` §9):
>   **write this plan, then only the CRDT-vs-OT spike after the owner's go**; Phase 8 (fidelity) runs on continuously, and its loss-rate
>   trend is reported with this plan (§17, `docs/phase9/fidelity-trend.md`). **No spike code and no product code before that go.**
> - Branch `phase-9`, cut from `phase-7` at `364028fd`. Fixes flow **phase-6 → phase-7 → phase-9** by merge-forward, never back.
> - **Priority: fidelity → mobile → co-editing** (`docs/ARCHITECTURE-DECISION.md:34`, B-4). Phase 9 must not take people from
>   the first two; SIZING already names co-editing as the first scope cut (`docs/phase1/SIZING.md:498`, `:557`).
> - **ONLYOFFICE drop-in for any integrator** (owner 2026-11-24, 2026-11-07): co-editing must work for a generic DocsAPI host that
>   installs the Docker image and configures it by env/config only. ONLYOFFICE's co-editing contract is "same `document.key` = same
>   editing session" with `editorConfig.coEditing`, callback `users`/`actions` (public API docs, §6.5). Clean-room: public docs only.
> - **Accounts are optional** (owner 2026-10-21): local mode (desktop, Android app) needs no login and is unaffected. Co-editing exists
>   where a document server exists; identity is the integrator's `editorConfig.user` in the signed config (§10).
> - **Plain http allowed** (owner 2026-11-27): the live channel also runs over plain `ws://`; `wss://` stays the production
>   recommendation (O11).
> - **Licensing:** our layer MIT OR Apache-2.0; linked deps permissive only (`deny.toml:13-25`); MPL-2.0 only for symphonia.
> - **Thin layers:** new crates are ours; engine changes only as carried patches with a `patches/REGISTER.md` row; never hand-edit
>   `upstream/`. Product name only from `brand/brand.toml`.
> - **Web:** each editor lazy-loaded; budgets in `web/budgets.toml`; raising `delta_br_max` above measured + 10 % needs a STATUS line
>   (`web/budgets.toml:19`).
> - **Evidence over assertion:** every claim below cites code (`file:line` on `phase-9` `364028fd`) or a measurement, or is marked
>   **projection**.

| | |
|---|---|
| **Status** | Plan, written 2026-12-12 on branch `phase-9`. **No spike run for it** (the owner's order: spike only after the go). The Phase 8 loss-rate ratchet was re-run for it (§17). |
| **Inputs** | `docs/BRIEF.md` Phase 9 (:502-517), Phase 8 (:478-498); `docs/phase1/SIZING.md` §2.8 (:371-390); `docs/ARCHITECTURE-DECISION.md:136`, `:466`, `:527`; `docs/phase5/PLAN.md`, `onlyoffice-compat.md`; `docs/phase6/PLAN.md` WP17 (:486-499), `mobile-embed.md`; `docs/phase7/PLAN.md`, `gate-review.md` §4, §9; `docs/STATUS.md`; the code cited below; public library and ONLYOFFICE API docs (§1.3, §6.5). |
| **Exit gate (brief)** | **Three simultaneous users on web and mobile edit one document for 10 minutes with scripted random edits, and every replica converges to the same final state** (`BRIEF.md:515-517`). Tasks: spike (:508-512), implementation in the document server with presence, cursors, conflict-free merging, offline edits merged on reconnect (:513-514), comments and review under co-editing (:515). |
| **Estimate** | **Docs scope: 55.5 stream-days likely (41–84.5)**, critical path about 38. SIZING said 38/57.5/87 (`SIZING.md:384`). Sheets +8, Slides +7 (UNSIZED in SIZING) if the owner puts them in v1 (O2). §16.1. |

**Citation note.** `upstream/<repo>` is the pristine snapshot with our queue applied (`docs/UPSTREAM.md:10-11`), so `upstream/...:N` is
the code as built today, carried patches included. Services paths are under `services/docserver/`.

How to use this plan. §0 facts found while planning. §1 the approach question and the recommendation. §2 shape. §3 decisions. §4 the
spike (what is built, the harness, metrics, the decision rule). §5 the Docs operation model. §6 the document server. §7 presence and
cursors. §8 offline and reconnect. §9 comments and review. §10 security. §11 mobile. §12 patches and size budgets. §13 what this PC can
and cannot prove. §14 work packages. §15 order. §16 estimate, risks, gate mapping, owner decisions. §17 the Phase 8 loss-rate trend.

---

## 0. New facts found while planning

| # | Fact | Evidence | Consequence |
|---|---|---|---|
| F1 | **No engine has an operation type below its commands.** Docs: `CommandSpec{run: fn(&mut Session, &Value)}`, about 770 specs; Sheets and Slides the same shape. The only serialisable edit enum in the repo is pdfcraft's `Edit` (PDF). | `upstream/wordcraft/crates/engine/src/lib.rs:61-131`; `upstream/gridcraft/crates/engine/src/cmd/mod.rs:45`; `upstream/deckcraft/crates/engine/src/lib.rs:582`; `upstream/pdfcraft/crates/engine/src/lib.rs:1266` | Both CRDT and OT need a new operation layer. SIZING called it "the largest single item" (`SIZING.md:378`, 15/25/40 d). |
| F2 | **Docs commands act on the implicit selection and read local state**: `text.insert {text}` types at `s.sel`; typing reads autocorrect, smart quotes and overtype prefs; `caret.down` keeps a `goal_x`; some editing commands ask the layout. | `upstream/wordcraft/crates/engine/src/cmd/text.rs:13`, `:51`, `:83`, `:110`; `cmd/caret.rs:89`; `cmd/edit.rs:722-726` | **Replaying commands on another replica is not deterministic** (other selection, prefs, fonts, viewport). "OT on top of the command stream" must work on what a command *did*, not on the command. |
| F3 | **The document model is diffable cheaply.** `Document` is `Clone + PartialEq + Serialize + Deserialize`; the body is `Vec<Arc<Block>>`, so unchanged blocks are pointer-equal across a command. Paragraph text is one `String` with runs as byte lengths and inline objects at U+FFFC. | `upstream/wordcraft/crates/doc/src/lib.rs:701-712`, `:101`; `para.rs:40-41`, `:846`; `crates/seq-diff/src/lib.rs:1-19` | A command's effect can be **captured generically by diffing the before/after `Document`** (pointer-equal blocks skipped, `seq-diff` for block lists, a text diff inside changed paragraphs). One capture layer for all 770 commands, with no per-command code (§5.2). |
| F4 | **Positions are index paths, not ids**: `Pos{story, path: Vec<u32>, off}` (byte offset). No stable node ids. | `upstream/wordcraft/crates/doc/src/lib.rs:237` | Positions held across concurrent edits (pending ops, remote cursors, comment anchors) must be **mapped** through every other edit. That is OT's position transform, or a CRDT's id space built alongside. |
| F5 | **The Document edit primitives already take explicit positions**: `insert_text(&Pos, s, props)`, `split_paragraph`, `insert_block`, `remove_block`, `delete_range(a, b)`, `format_range(a, b, f)`. | `upstream/wordcraft/crates/doc/src/edit.rs:342`, `:356`, `:365`, `:376`, `:405`, `:570` | Applying a remote step needs no new engine edit code for text and blocks; it needs a serialisable form of these calls (`format_range` takes a closure: the step carries a property delta instead). |
| F6 | **Undo is whole-document snapshots**: `checkpoint` pushes `Undo{doc: Document, sel, ...}` (limit 500); `Session::run` snapshots doc and stacks before every mutating command. Sheets: `Arc<Workbook>` per step (limit 100) and a full recalc-graph rebuild per undo; Slides: `Arc<Presentation>` per step (256 MiB budget). | `upstream/wordcraft/crates/engine/src/session.rs:613`, `:966-980`, `:1364-1368`; `upstream/gridcraft/crates/engine/src/lib.rs:120`, `cmd/edit.rs:607-642`; `upstream/deckcraft/crates/engine/src/lib.rs:734` | **Ctrl+Z in a shared document would revert other users' edits.** A live session needs selective undo of the user's own steps (inverse steps rebased through later remote steps). New engine seam (§5.5). |
| F7 | **Ids are allocated "max + 1"** (comments, parts, bookmarks: `free_id`); tracked-change revisions are anchored by **index** into `Vec<Revision>`, which accept/reject shrink; dates come from the wall clock. Slides: one shared `alloc_id` counter for slides and shapes. Sheets: `StyleId` is an intern-order index. | `upstream/wordcraft/crates/doc/src/lib.rs:79`, `:711-712`; `cmd/mod.rs:162`, `:444`; `upstream/deckcraft/crates/model/src/lib.rs:989`, `:1029`; `upstream/gridcraft/crates/model/src/style.rs:11`, `:396` | Two users creating a comment or a tracked change at once would **collide on ids**; replicas would intern styles in different orders. Needs client-namespaced ids (or server-assigned ids) and steps that carry values (dates, styles), never ids the receiver allocates (§5.4). |
| F8 | **Sheets cells are addressed by `(row, col)` with no ids**, but the engine already has the position map for structure edits: `formula::adjust::Edit` = `Insert / Delete / Move / InsertCells / DeleteCells / MoveToSheet`, applied by `adjust(expr, host, target, edit)`; the store shifts with `shift_rows/cols`; `CellStore::diff` exists. Cell text is one plain string (rich runs are dropped on read). | `upstream/gridcraft/crates/formula/src/adjust.rs:189-207`; `upstream/gridcraft/crates/model/src/store.rs:470`, `:559-591`; `upstream/gridcraft/crates/core/src/addr.rs:15`; `STATUS.md:1055` | **Sheets fits position-mapping (OT) directly**: a pending `set_cell` maps through a remote row insert with the same `adjust` the engine uses for formulas. A CRDT would first need stable row/column ids in the model (a deep carried change). |
| F9 | **Slides shapes and slides have stable u32 ids**; shape text is `paragraphs → runs{text}` addressed `(para, char)`; the engine has an `edit(|doc, sel|)` seam and an office hook with an `EDIT` id for pointer edits. | `upstream/deckcraft/crates/model/src/lib.rs:54-55`, `:329`, `:610`; `crates/model/src/edit.rs:77-420`; `crates/engine/src/lib.rs:658-670` | Slides steps address shapes by id (good for both approaches), with per-client id allocation (F7). |
| F10 | **The document server has one independent session per open**: a random 128-bit `sid`; `document.key` is validated and echoed but never used to look a session up; each open fetches its own copy; one process-wide lock; state on disk only. | `services/docserver/src/sessions.rs:1-8`, `:23`, `:355-387`; `sessions.rs:683` (`ensure_document`) | **Two users with the same key today get two private copies and the later save wins.** Co-editing needs a **room** keyed by (provider, `document.key`) shared by many sessions (§6.1). |
| F11 | **HTTP/1 only: axum 0.8 with `http1` + `tokio`, no `ws` feature; no WebSocket or SSE anywhere**; the wrapper pings every 60 s; whole-file save and autosave (3 s quiet, 30 s max). | `services/docserver/Cargo.toml:22`; `services/docserver/src/api.rs:507-527`; `static/editor.js:366`; `upstream/wordcraft/apps/wordcraft-web/src/web/host.rs:24-30` | A live channel is new (§6.2). Whole-file autosave from three clients every few seconds is waste once the server has the operation log (§6.4). |
| F12 | **Callbacks carry one user**: `{key, status, users: [rec.user_id], url?, forcesavetype?, token}`; statuses 1 (first dirty), 2, 4, 6 are sent, 3 and 7 never; no `actions`, `changesurl`, `history`. `coEditing` is not read. | `services/docserver/src/callback.rs:105-122`; `docs/phase5/onlyoffice-compat.md:18-19`, `:71`, `:117`, `:121` | The compat rows change for a live room: status 1 per connect/disconnect with `users` and `actions`, status 2 after the last user leaves (§6.5). |
| F13 | **The editor iframe never talks to the network**: the wrapper `editor.js` owns every server call and talks to the editor over `<prefix>:` postMessages (origin and window checked); the editor's `wordcraft:run` takes only `{id}` with no params. | `services/docserver/static/editor.js:78-82`, `:105`, `:116-143`, `:415-427`; `upstream/wordcraft/apps/wordcraft-web/src/web/host.rs:1-53`, `:313`, `:327` | The live socket lives in the **wrapper**, which relays steps to the editor over new bridge messages; the editor's CSP and origin rules stay as they are (§2). |
| F14 | **`review` and `comment` permissions are parsed but not enforced** (a review-only open is a plain view). | `services/docserver/src/sessions.rs:54`, `:344-347`; `docs/phase5/onlyoffice-compat.md:56-57` | Steps make them enforceable **on the server**, by step kind and shape, without an engine there (§10.2). |
| F15 | **A security note assumes live sharing the code does not do**: "co-editors of one key already see each other's live edits" (the argument for sharing a key's history). | `docs/phase5/gate-security.md:164` (the history sharing itself: `docs/phase5/security-rehearsal.md:137-139`) | Reworded in WP0; the history argument becomes true only once rooms exist (§6.1), so the F5 history question is re-checked in WP12. |
| F16 | **The Android app has no INTERNET permission** (local mode only); integrator WebViews reach the docserver (Phase 6 WP17). | `packaging/android/AndroidManifest.xml:2-3`; `docs/phase6/PLAN.md:486-499` | "Mobile" in the gate = a phone browser or an integrator WebView against the docserver (§11). Our APK gains a server mode only by owner decision (O3). |
| F17 | **The plugin text-map apply is a stale-checked replace**: refused when `rev()` moved since the read. | `domains/docs/crates/docs-plugins/src/exec.rs:102`, `:258-268`, `:521` | Remote steps arriving during a plugin invocation would make every plugin call stale; the bridge holds remote steps for the invocation (§10.4). |
| F18 | **Budgets now** (brotli, `f57b5d09`): Docs 9,970,215 of 10,002,720 (**headroom 32,505 B**), Sheets 5,091,020 of 5,146,995, Slides 7,173,959 of 9,688,057. | `docs/phase7/gate-review.md:166-168`; `web/budgets.toml` `[docs]` | Neither approach fits the Docs headroom (projection §12): a budget raise with a STATUS line is unavoidable, and the spike measures the size of each candidate (M7). |

---

## 1. The approach question

### 1.1 Why "OT on the command stream" cannot mean replaying commands

F2: a Docs command depends on the caller's selection, prefs, clock and layout. Replayed on another replica it can do something else.
Every co-editing design here therefore needs the same first layer: **capture what a command did as explicit, deterministic steps**
(F3, F5). The command stream stays the **hook point**: `Session::run` (`session.rs:1326`) and the Sheets/Slides office hooks
(`upstream/gridcraft/crates/engine/src/office_hook.rs:31`) mark where one user action begins and ends, and the capture diffs the model
across it. All non-determinism (selection, autocorrect, layout, clock) stays on the replica that typed; the others apply the result.

### 1.2 The two candidates the spike compares

| | **A. CRDT (yrs)** | **B. Server-ordered steps with rebase ("OT-lite")** |
|---|---|---|
| Idea | Mirror the document into a Y.Doc (body = Y.Array of block maps, paragraph text = Y.Text with format attributes, tables = nested arrays, props = LWW map values). Local captured steps become Y edits; remote Y updates are observed as deltas and applied to the engine model. The server relays and stores Y updates. | The server is the single authority: it numbers steps in arrival order. A client applies its own steps at once, sends them with the server sequence it was based on, and on receiving remote steps **rebases** its pending steps through them by mapping their positions (the ProseMirror-collab model, design public). Steps that no longer apply are dropped and reported. |
| Convergence | By the CRDT's maths, if the engine-model binding is exact in both directions. | **By construction**: at quiescence every replica holds base + the same server-ordered list of steps; equal iff step apply is deterministic, which a property test checks. |
| Intent | Y.Text formatting uses start/end markers; overlapping concurrent formatting can be lost (Peritext's analysis). Tables as nested arrays: concurrent row + column inserts can leave ragged rows (needs normalising). | Per step-pair rules we write (position mapping; LWW by server order for properties). Concurrent structure edits get explicit rules (§5.3). |
| Offline | Native: merge any divergence. | Rebase of the pending list on reconnect; long divergence = more drops (reported). |
| Memory | A second copy of the document (Y structures with per-character ids) on every replica and on the server. | Steps only; the server needs no model (§6.4). |
| Server | Relay + Y.Doc persistence; producing a .docx still needs an engine or a client. | Sequencer + append-only step log; producing a .docx the same way. |
| Sheets fit | Needs stable row/column ids in the model first (F8). | Direct: rebase maps cells with the engine's own `adjust` (F8). |
| Size (Docs wasm) | **projection** 100-250 KB brotli (a third-party measure of ywasm 0.17.4: 284,616 B gzip incl. glue, `loro.dev/docs/performance`) | **projection** 40-80 KB brotli (capture, step codec, rebase, presence paint) |
| Licence | yrs 0.28.2 MIT (crates.io, 2026-12-12); transitive graph unchecked | ours |

### 1.3 Libraries considered and set aside before the spike

| Library | Licence | Why not in the spike |
|---|---|---|
| automerge (crate 0.12.0; JS/wasm 3.x) | MIT | Largest wasm of the four (about 0.5-1 MB gzip, not measured here) and slower than Yjs on the B4 trace (14.3 s vs 5.7 s, older versions, `github.com/dmonad/crdt-benchmarks`); rich-text marks exist but tables would be hand-built as in yrs. Nothing it does that yrs does not, at a larger size. |
| loro 1.20.0 | MIT | Feature-rich (Fugue text, rich text, movable tree), fastest on B4 (3.1 s), but the wasm is about 0.5-0.9 MB gzip (`loro.dev/docs/performance`, older builds): 15-30 times the Docs headroom. Re-check if the spike's yrs size fails M7 by a small margin only. |
| diamond-types 1.0.0 | ISC | Plain text only; crates.io release 2022, README says out of date. Its eg-walker idea (event graph replayed only to merge branches) is noted for offline merge (§8). |

### 1.4 Recommendation (prior, to be confirmed or overturned by the spike's decision rule, §4.5)

**B, server-ordered steps with rebase**, for Docs, Sheets and Slides. Deciding trade-off: the document server is always present in a
co-editing session (the ONLYOFFICE topology; local mode has no co-editing, O3), so a CRDT's one real advantage, merging without a
central authority, buys nothing here; its costs are real: a second per-character copy of every document on every replica, a two-way
binding of the whole engine model (props, styles, numbering, sections, fields, objects, revisions, comments, parts), a wasm size we
cannot afford (F18), and Sheets would first need stable row/column ids (F8). B's costs are the transform rules for structure steps
(§5.3) and drops when a target vanished, which we must report (no silent loss). The spike measures exactly these.

---

## 2. Shape

```
 integrator page ── DocsAPI (api.js) ── iframe /ds/editor (wrapper, editor.js) ──postMessage── editor iframe (/docs/?host=parent)
                                         │  owns the live socket                                 capture: diff Document before/after
                                         │  ws(s)://…/ds/session/{sid}/live  (long-poll fallback) each Session::run → steps (§5.2)
                                         │                                                       apply remote steps, rebase pending,
                                         ▼                                                       paint remote carets (§7)
                        docserver: room (provider, document.key)
                          · sessions (one per user, existing tokens, perms)      · sequencer: seq++ per accepted step
                          · step log  <data_dir>/rooms/<room>/steps.log (append, fsync batched)
                          · snapshot  vN.bin tagged with the seq it contains (from a client, §6.4)
                          · presence relay (not logged)                          · callbacks: status 1 per connect/disconnect, 2, 6
                          · headless apply: docs-cli subprocess (base + steps → docx) only when no client can deliver the bytes
```

- **One capture/apply layer per engine** in our domain crates (`domains/docs/crates/docs-coedit`, later `sheets-coedit`,
  `slides-coedit`), compiled into the web editor and into the CLI (for the headless apply and for the tests). The same Rust runs in
  the browser, natively in tests, and in the server's subprocess.
- **The server links no engine** (as `ARCHITECTURE-DECISION.md:136` allows only "later"): it orders, checks permissions on step
  kinds, stores, relays. When it needs a file it gets one from a client or runs the CLI as a subprocess, the converter's pattern.
- **The editor stays offline-shaped**: it never opens a socket (F13); the wrapper relays.

---

## 3. Design decisions (options, recommendation, deciding trade-off)

| # | Question | Options | Recommendation | Why |
|---|---|---|---|---|
| D1 | Merge model | CRDT (yrs) / server-ordered steps with rebase / paragraph locks only (ONLYOFFICE "strict"-like) | **Decided by the spike's rule (§4.5); prior: rebase** | §1.4. Paragraph locks alone fail the gate's "random concurrent edits" spirit and still need the same capture layer. |
| D2 | How steps are produced | per-command lowering (770 commands × code) / **generic before/after model diff at the command boundary** | **Diff** | F3: pointer-equal blocks make it cheap; one layer, no per-command code, new commands are covered automatically. Cost: a diff on every mutating command; measured in the spike (M4), with typing fast-pathed (a single-paragraph text diff). |
| D3 | Step granularity (Docs) | character ops everywhere / **text ops inside paragraphs + block- and property-level steps for the rest** | **Mixed** (§5.1) | Concurrent typing in one paragraph is the common conflict and needs character positions; a changed table property or a style is a whole value, last writer (in server order) wins. |
| D4 | Where steps live while editing | server log + snapshots / CRDT state / whole-file saves only | **Log + periodic snapshots** | Joiners get snapshot + tail; restart recovers; whole-file uploads drop to one client (§6.4). |
| D5 | Transport | **WebSocket with an HTTP long-poll fallback** / WebSocket only / SSE + POST | **WS + long-poll** | WS is what ONLYOFFICE integrators' proxies already pass (they proxy ONLYOFFICE's own socket); long-poll on the same handlers covers a proxy that does not, for about 1 d. axum's `ws` feature adds tungstenite (MIT/Apache). |
| D6 | Who produces the .docx in a room | the server links the engine / **a client at a known seq, headless CLI as the fallback** | **Client + CLI fallback** | No engine in the server binary; the CLI already exists and is the converter's pattern. The client's bytes are trusted no more than today (same `ooxml::check`, `api.rs:238`). |
| D7 | Undo in a room | keep snapshot undo / **selective undo of own steps** | **Selective** | F6: snapshot undo reverts other users. Inverse steps of the user's last group, rebased through later steps; redo likewise. Outside a room the existing undo is untouched. |
| D8 | Ids under concurrency | server-assigned ids with remap / **client-namespaced ids** | **Namespaced** (client slot in the high bits, F7) | No round trip before a comment or tracked change exists; OOXML `w:id` is a decimal number, so large ids stay valid. Checked against Word in the spike (open, save, reopen). |
| D9 | Wire format | JSON / postcard / CBOR | **JSON in the spike, measured against postcard** (M3); pick in WP2 | Bandwidth per keystroke matters on phones; permessage-deflate may close the gap. |
| D10 | Presence | in the step log / **separate, unlogged, throttled 10 Hz** | **Separate** | Cursors are not document state; mapping them through steps is the same code as pending-step rebase. |

---

## 4. The spike (WP1, after the owner's go)

Throwaway code in `spikes/p9-coedit/` (as `spikes/p7-runtime`), Docs only, native and wasm32, headless (no UI). Time box 8 stream-days
(6-12). It measures; it does not ship.

### 4.1 What is built

| Part | Content |
|---|---|
| S0 capture (shared) | Before/after `Document` diff at the `Session::run` boundary (F3): block list via `seq-diff`, paragraph text diff, run-property diff, table structure diff, map diffs (comments, parts, styles, numbering) as whole-value sets. Property test: for random command sequences from the editing families (the Phase 7 allowlist prefixes `text. format. font. para. list. table. insert. review.`, `crates/plugin-api/src/allow.rs:13-27`), `apply(capture(before, after), before) == after`. Coverage table: share of command ids whose effect round-trips exactly. |
| S1 rebase (B) | Step set of §5.1, position mapping, rebase of pending steps, a tiny in-process sequencer and the same over a local axum WebSocket server. |
| S2 CRDT (A) | yrs mapping of the same model subset (body Y.Array, paragraph Y.Text with attributes = run props, tables as nested arrays, props as map values), both directions, y-sync relay on the same server. |
| Harness | Three replicas + server; a network model (latency 20-400 ms, jitter, a 5-minute disconnect of one replica with continued typing); a seeded random editor that types bursts, deletes, selects and formats, splits and joins paragraphs, inserts and deletes table rows and columns, types in cells, adds comments; plus the scripted conflict suite C1-C14 (§4.3). Fast-forward mode (10,000 sessions of 3 × 200 edits) and a real-time 10-minute mode against the socket server. Fixtures: the synthetic `docs/phase2` 108-page files and three synthetic table/comment documents (no corpus). |

### 4.2 Metrics

| # | Metric | How |
|---|---|---|
| M1 | **Convergence** | At quiescence: canonical JSON of each replica's `Document` (serde, F3) equal, and the saved `document.xml` of each replica equal byte for byte. Over 10,000 fast-forward sessions and 3 real-time 10-minute runs. |
| M2 | **Intent** | C1-C14 pass count (expected outcomes below). |
| M3 | **Bandwidth** | Bytes per step on the wire (p50/p95), bytes per client per 10-minute script, join cost on the 108-page document mid-session; JSON vs postcard, with and without deflate. |
| M4 | **Latency** | Release native and Chromium wasm on the 108-page file: capture per keystroke (p50/p95); remote step apply to model (p50/p95); rebase of 300 pending steps through 300 remote steps. Relayout is excluded (measured separately in Phase 2: 0.35-0.44 s for a whole-document command, `docs/phase7/PLAN.md` F6). |
| M5 | Memory | Extra resident bytes per replica and on the server for the 108-page file. |
| M6 | Open/join overhead | Time to build the replica state (A: the Y.Doc from the model) on the 108-page file. |
| M7 | **Size** | Brotli delta of each candidate inside a wasm32 release build of the Docs domain (as `ci.sh sizes` measures). |
| M8 | Carry cost | Lines of carried engine patch each needs (fewer is better: no upstream PRs, every line is carried forever). |
| M9 | Licence | `cargo deny` with `ci/deny/docs.toml` on the yrs graph. |

### 4.3 The conflict suite (expected outcome = the rule for B; A is scored against the same expectations)

| # | Concurrent edits | Expected |
|---|---|---|
| C1 | A and B type at the same offset of one paragraph | both texts present, each burst contiguous (no interleaving), order = server order |
| C2 | A types inside a range B deletes | A's text survives (the delete does not eat text it never saw) |
| C3 | A bolds [5,15), B italicises [10,20) | [10,15) bold and italic |
| C4 | A bolds [5,15), B types at 15 | B's text formatted as a single user's typing there would be (inherits from the left), same on every replica |
| C5 | A splits the paragraph at 10, B types at 12 | B's text in the second paragraph at offset 2 |
| C6 | A deletes a paragraph, B types inside it | B's step dropped, **B is told** (notice with the text), no replica keeps a fragment |
| C7 | A inserts a table row above row 2, B types in row 2 cell 1 | B's text in the same logical cell (now row 3) |
| C8 | A deletes column 2, B types in row 1 column 2 | dropped and told, as C6 |
| C9 | A and B insert a row at the same index | two rows, same order everywhere |
| C10 | A centres a paragraph, B right-aligns it | one value everywhere (server order) |
| C11 | A comments [10,30), B deletes [20,40) | the comment stays, anchored to [10,20) |
| C12 | A applies a list style to a paragraph, B types in it | both |
| C13 | Track changes on: A types; B rejects all | defined result everywhere, author attribution kept |
| C14 | C offline 5 minutes with 300 steps while A and B edit | converges on reconnect; drops counted and told |

### 4.4 Thresholds

- M1: **zero** divergences in 10,000 sessions and in every real-time run (any divergence is a bug to fix inside the time box; one
  left at the end disqualifies the candidate).
- M4: capture p95 ≤ 5 ms per keystroke and remote apply p95 ≤ 10 ms per step on the 108-page file in Chromium (a keystroke must
  stay well under the frame budget; relayout is the existing cost on top).
- M7: ≤ 256 KiB brotli (hard ceiling; anything above needs the owner, F18).
- M9: green.

### 4.5 Decision rule (agreed now, applied by the spike report)

1. A candidate that fails M1, M4, M7 or M9 is out.
2. If only one remains, it is chosen.
3. If both remain, **the CRDT is chosen only if it passes at least two more C-scenarios than B and its M7 is at most twice B's and its
   M5 is at most +50 % of the document model's own size**. Otherwise B is chosen: equal intent at lower size, memory and carry.
4. If neither remains: report to the owner with the numbers and the fallback (paragraph locks over B's capture layer, the ONLYOFFICE
   "strict"-like mode, about −30 % of WP3).

The report (`spikes/p9-coedit/README.md` and a STATUS line) gives every metric for both, the rule's outcome, and the implementation go
request for the owner.

---

## 5. The Docs operation model (implementation, assuming B; the A variant changes WP2-WP3 only)

### 5.1 Steps

| Step | Fields | Notes |
|---|---|---|
| `text.ins` | `at: Pos`, `text`, `props` (run props JSON) | inline objects travel as an `objects` list for the U+FFFC they add |
| `text.del` | `from: Pos`, `to: Pos` | within one paragraph; cross-paragraph deletes are `text.del` + `para.join` steps |
| `text.fmt` | `from`, `to`, `set: {prop: value}`, `clear: [prop]` | a property delta, never a closure (F5) |
| `para.split` / `para.join` | `at: Pos` / `path` | |
| `para.props` | `path`, `props` (whole value) | LWW by server order |
| `block.ins` / `block.del` | `story`, `path`, `block` (serde) | tables, section breaks, and anything the diff cannot express finer |
| `table.row` / `table.col` | `path`, `index`, `ins|del`, `cells` | structure steps; rebase maps cell paths through them (C7-C9) |
| `map.set` | `map: comments|parts|styles|numbering|revisions|settings`, `id`, `value?` | whole values, `null` = delete; ids namespaced (D8) |

Every step carries `client`, `user` (stamped by the server, §10.2), `base_seq`, `group` (one user action = one group = one undo unit).

### 5.2 Capture

After each mutating `Session::run` (and each remote-free local edit outside it, such as the plugin apply at
`domains/docs/crates/docs-plugins/src/exec.rs:267`): compare `before.body` and `after.body` by `Arc::ptr_eq`; align the changed region
with `seq-diff` (`crates/seq-diff/src/lib.rs:19`); inside a paragraph changed in place, diff text and run lengths/props; nested
stories (`parts`) the same; maps by key. Typing fast path: when exactly one paragraph changed and its text grew at the caret, emit one
`text.ins` without the general diff. A diff that finds no expressible form falls back to `block.del` + `block.ins` of the whole block
(coarse but correct; counted in the S0 coverage table).

### 5.3 Rebase rules (B)

Position mapping as in any OT: an insert before a position shifts it; a delete covering it collapses it to the delete's start (and
marks a step whose target vanished as dropped, C6/C8); `para.split` maps offsets past the split into the next paragraph (C5); table
row/column steps map cell paths (C7) and tie-break equal indexes by server order (C9). Property steps are last-writer-wins in server
order (C10). Only pending local steps are ever rebased; remote steps are applied as the server ordered them, so there is no TP2 problem.

### 5.4 Determinism

- Steps carry values, not instructions that read local state: dates, authors, ids, resolved styles, numbering values (F7).
- Comment, part, bookmark, footnote and revision ids are allocated from a per-client namespace (D8): a carried patch to `free_id`
  callers and to `new_revision` (`upstream/wordcraft/crates/engine/src/cmd/mod.rs:162`); revisions move from Vec index to stable id.
- The paragraph `rev` counter is process-local and outside `PartialEq` (`para.rs:30-36`): no effect on convergence.
- Apply never calls the layout (F2): steps are applied through the `Document` primitives (F5), not through commands.

### 5.5 Undo and redo in a room

A carried session seam: when a room is active, `edit.undo`/`edit.redo` ask the co-edit layer, which inverts the user's last group
(inverse steps computed at capture time from the before-model), rebases it through every later step, applies it as a new local group
and sends it. Steps of other users are never undone. Typing coalescing stays as today (`session.rs:966-972`).

### 5.6 Sheets and Slides (WP13, WP14; O2)

- Sheets: `cell.set {sheet, row, col, cell}` (value + formula text + resolved style), `rows/cols ins/del/move`, `sheet.*`, feature map
  steps (merges, CF, validation, comments by cell). Rebase maps cells and formula references with `formula::adjust`
  (`adjust.rs:189-207`, F8). Recalc stays local; volatile functions (NOW, RAND) are excluded from the convergence check.
- Slides: shape-property steps by shape id (LWW), slide order steps, text steps inside a shape by `(para, char)` reusing the Docs text
  rules; ids from the per-client namespace (F7, F9).

---

## 6. The document server

### 6.1 Rooms

- A room is keyed by `(provider, document.key)`. The first edit session for a key creates it and fetches the document as today
  (`sessions.rs:683`); later sessions for the same provider and key **join** it (ONLYOFFICE's contract: same key = same session).
  A view session for a live key joins read-only (sees edits live).
- Sessions keep their own `sid`, tokens, permissions, idle close and renewals (`sessions.rs`, `tokens.rs` unchanged); the room holds
  the step log, the snapshot and the presence table.
- The global lock (`sessions.rs:23`) stays for session files; the hot path (accept, sequence, append, broadcast) gets a per-room
  task (tokio) with a bounded channel.

### 6.2 Live channel

- `GET /ds/session/{sid}/live` upgrades to WebSocket; the first message carries the session token (never in the URL: logs);
  `Origin` must be the docserver's own public origin (the wrapper is ours). Messages: `hello {base_seq}`, `steps {base_seq, group,
  steps}`, `ack {seq}`, `remote {from_seq, steps}`, `presence {...}`, `refused {reason}`, `resync {snapshot_url, from_seq}`.
- Fallback: `POST /ds/session/{sid}/steps` and `GET /ds/session/{sid}/steps?since=N` (held up to 25 s) on the same handlers; the
  wrapper switches after two failed upgrades.
- Plain `ws://` when the server runs on plain http (O11); behind a TLS proxy the proxy must pass `Upgrade` (documented in
  `packaging/docserver/README.md` with the Traefik and nginx lines, as the ONLYOFFICE proxy docs do for their own socket).

### 6.3 Persistence and restart

- `<data_dir>/rooms/<room-id>/steps.log`: length-prefixed records `{seq, client, user, group, time, steps}`, appended under the room
  task, fsync batched every 50 ms or 64 records (an `ack` is sent only after its record is synced). Encrypted at rest when
  `encrypt_at_rest` is on (`atrest.rs`, as the versions).
- Snapshot: the newest `vN.bin` tagged with the seq it contains; joiners get snapshot + log tail. The log before the newest snapshot
  is kept for `keep_closed_hours` (attribution, O7) and then compacted.
- Restart: rooms are rebuilt from snapshot + log on the first request; clients reconnect with their `base_seq` and resync (§8).

### 6.4 Saves under co-editing

- **Autosave**: only the room's *keeper* (the longest-connected editor client; re-elected when it leaves) sends its recovery copy,
  tagged with its applied seq, every 30 s of activity: one upload per room instead of one per user (F11).
- **Save button / `requestSave` / forcesave (status 6)**: the requesting client uploads its bytes tagged with its seq; accepted when
  that seq equals the room head, otherwise the server answers "catch up" and the client resends after applying the tail.
- **Last user leaves**: the leaving client hands its final copy (`__hostFinalCopy`, as today, `editor.js:303-309`) tagged with its
  seq; if the copy is missing or older than the head (crash, killed tab), the server runs the **headless apply**: `docs-cli coedit-apply
  <snapshot> <steps> -o out.docx` as a subprocess with the converter's limits (timeout, memory cap), then status 2.

### 6.5 ONLYOFFICE contract (public API docs; `api.onlyoffice.com/docs/docs-api/usage-api/callback-handler/`, `.../config/editor/`, `.../config/events/`)

| Item | Public behaviour | Ours after Phase 9 | Today |
|---|---|---|---|
| Same `document.key` | one co-editing session | one room per (provider, key) | private copy per open (F10) |
| Status 1 | "being edited", sent on every connect/disconnect | sent on each join and leave with `users` (all current editors) and `actions` `[{type: 1|0, userid}]` | once, on first dirty |
| Status 2 | about 10 s after the last editor closes, `users` = last editor | after the last editor leaves (+10 s grace for a reload), with `url` | at close |
| Status 4 | closed with no changes | unchanged | same |
| Status 6, `actions` type 2 | force save; `users` = the user who saved | `users` = requester, `actions: [{type: 2, userid}]` when from the button | status 6 without actions |
| `coEditing.mode` `fast`/`strict`, `coEditing.change` | fast = live; strict = changes on Save, `onCollaborativeChanges` | `fast`; `strict` accepted and run as fast with an `onWarning` (O4) | ignored |
| `changesurl`, `history` | change data for `setHistoryData`/`refreshHistory` | not sent in v1 (our history routes exist) (O8) | not sent |
| `onRequestUsers`, `setUsers` | user list for mentions | not in v1 (mentions later) | throws "not supported" |

`docs/phase5/onlyoffice-compat.md` rows change in WP5 with this table.

---

## 7. Presence and cursors

- `presence {user, name, colour, anchor, focus, base_seq}` at most 10 per second per client, only on change; colour from a hash of the
  user id; the server relays and drops (no log).
- The editor maps remote positions through steps it applied after `base_seq` (the rebase code), and paints a caret and selection tint
  with the user's name tag: a carried `ui-egui` overlay patch (SIZING 9.4).
- A users strip in the wrapper (DOM, our strings in `i18n/shell.tsv`, four languages, Uzbek `reviewed:agent-<model>:<date>`), with
  accessible names; on a phone it collapses to a count (the desktop UI on phones rule, owner 2026-11-30).

## 8. Offline and reconnect

- Socket lost (network, phone background, server restart): the wrapper keeps the editor editable, pending steps queue in the editor;
  a quiet "offline, your changes will be merged" status. On reconnect: `hello {base_seq}` → server sends the tail since `base_seq` (or
  `resync` with a snapshot when the tail is compacted) → the editor rebases pending steps → sends them.
- Dropped steps (target deleted meanwhile, C6/C8/C14) are **never silent**: a notice lists them with their text so the user can copy it
  (O6). Counted in the harness.
- Page death while offline: the existing autosave recovery (`dirty: true` open, wordcraft/0146) reopens the user's copy; its steps since
  the last ack are not replayed into the room (they cannot be rebased without the pending list): the copy opens as a separate document
  with a notice. Persisting the pending list in the browser is O9.
- The session's 12 h maximum (`sessions.rs:21`) bounds an offline window.

## 9. Comments and review under co-editing

- Comments: `map.set comments` (author, date, parent, resolved, text part) + the anchor objects `CommentStart/End` as inline objects in
  `text.ins` (`upstream/wordcraft/crates/doc/src/para.rs:559-563`); ids namespaced (D8); replies and resolve are `map.set` on the
  comment; anchors move with text (C11).
- Tracked changes: with Track Changes on, captured steps carry the `ins`/`del` revision marks the engine already writes
  (`upstream/wordcraft/crates/doc/src/props.rs:433-439`); revisions get stable ids (§5.4); accept/reject are ordinary steps (C13).
- Author and date on comments and revisions are **stamped by the server** from the session identity (§10.2), never trusted from the
  client.
- Sheets comments are by cell and move with `adjust` (F8); Slides comments by shape id.

## 10. Security

### 10.1 Identity and transport
Per-user identity is the integrator's `editorConfig.user` from the signed config (`sessions.rs:324-334`); the live socket
authenticates with the existing session token (`tokens.rs:42`, 15 min, renewed by the wrapper); expiry closes the socket; the room
checks the session's `prov` equals the room's provider (no cross-provider joins by guessing a key).

### 10.2 Permissions enforced on steps (server side, no engine needed)
| Session permission | Accepted steps |
|---|---|
| view | none (receives steps and presence) |
| comment | `map.set comments` for comments the user authors, comment anchor objects only |
| review | text and format steps that carry the user's tracked-change marks; no accept/reject |
| edit | all |
Server stamping: `user`, comment/revision `author` and `date` are overwritten with the session identity and server time (mirrors the
Phase 7 refusal of `ins`/`del` parameters, `crates/plugin-api/src/allow.rs:93`). Size and rate limits per session (step bytes, steps
per second, log growth per room); a malformed step closes that session's socket and is audited (`audit.rs`). This also closes F14.

### 10.3 Protected documents
A document with its own protection (Restrict Editing, `protect::check_before`, `session.rs:1326-1338`) is enforced by the editor that
types, which a modified client could skip. **v1: no co-editing on protected documents**: the first editor holds the edit; later joiners
open view-only with a notice (O5), as Phase 7 refuses plugins on them.

### 10.4 Plugins under co-editing
Plugin actions run as the user's commands and are captured like typing (attributed to the user, checked by §10.2). While an invocation
runs, the editor holds incoming remote steps (bounded by the plugin round deadline) so the text-map apply is not refused as stale (F17);
the plugin's own steps are then rebased like any pending steps. Plugins on protected documents stay refused.

## 11. Mobile

- The gate's mobile user runs the Phase 6 WP17 path: the integrator test app (`ci/mobile-host/`) or Chrome on the `HRM_Pixel_8`
  emulator against the docserver (the emulator reaches the host at 10.0.2.2), desktop UI on the phone (owner 2026-11-30).
- WebView lifecycle: backgrounding drops the socket; reconnect is §8. Typing through Gboard/IME composition must not be interrupted by
  remote steps: remote steps landing inside an open composition are held until it commits (a bridge rule, tested on the emulator).
- Our APK stays local-only (F16) unless O3 adds a server mode (INTERNET permission, network security config).
- Bandwidth per user (M3) is reported for a phone; real mobile networks are emulated only (§13).

## 12. Carried patches and size budgets

| Patch (projection) | Content |
|---|---|
| wordcraft/0xxx co-edit seam | hook after `Session::run` with before/after docs; apply-remote entry that bypasses commands; room-mode undo/redo delegation |
| wordcraft/0xxx ids | namespaced `free_id` for comments, parts, bookmarks, notes; stable revision ids |
| wordcraft/0xxx web bridge | `wordcraft:coedit*` messages (steps out, remote in, presence, hold during composition/plugin) |
| wordcraft/0xxx ui-egui | remote carets, selections and name tags |
| gridcraft, deckcraft | the same four, in WP13/WP14 |

Size: Docs headroom 32,505 B (F18). Projection B: 40-80 KB brotli; A: 100-250 KB. **A budget raise is needed either way**; the
measured delta is recorded in STATUS and `delta_br_max` re-based by the rule (`web/budgets.toml:19`). The wrapper JS (`editor.js`,
served by the docserver, not in `ci.sh sizes`) gains the socket client: about 3-5 KB.

## 13. What this PC can and cannot prove

| Can prove here | Cannot prove here |
|---|---|
| Three replicas: two Chromium (Playwright) + one Android emulator (Chrome or the WP17 test app) against a local docserver; 10-minute runs with recordings | A real phone (still none; B-10, Phase 6 WP14) |
| Network shaping per client (Chrome DevTools network conditions; a delay/drop proxy in the harness) | Real mobile networks and WAN latency (emulated only) |
| Server restart mid-session, reconnect, offline 5 minutes | Multi-node server, load beyond one PC |
| Capacity of one node on this PC (rooms × users, CPU, memory) | iOS (no Mac, Phase 6 O3) |
| Word opening our saved files with namespaced ids (Office 16 COM) | |

E: is a failing HDD with 30-60 s fsync stalls: soak and latency runs put the docserver `data_dir` on C: (small files) and say so,
otherwise a stall reads as a server latency spike.

---

## 14. Work packages

Each WP: goal, done-check, estimate (stream-days low/likely/high), tier, availability: **[go]** = needs only the owner's go;
**[spike]** = after the spike report and the implementation go; **[owner]** = needs an owner decision.

### WP0. Kick-off  [go]
- **Goal:** merge `phase-7` forward if it moved; STATUS lines; correct F15's stale wording; baseline `ci.sh quick` and `sizes`.
- **Done-check:** STATUS lines. **Estimate:** 0.5 (0.5/0.5/1). **Tier:** builder.

### WP1. Spike: CRDT (yrs) vs server-ordered rebase  [go]
- **Goal:** §4 complete: S0, S1, S2, harness, M1-M9, C1-C14, the report with the decision rule applied.
- **Done-check:** `spikes/p9-coedit/README.md` with every number; STATUS line; the owner gets the result and the implementation go request.
- **Estimate:** 8 (6/8/12). **Tier:** architect (design, rule), builder (harness).

### WP2. Docs step layer `domains/docs/crates/docs-coedit`  [spike]
- **Goal:** §5.1-5.2, 5.4: step types and codec (D9), capture at the `Session::run` seam, deterministic apply through the `Document`
  primitives, namespaced ids and stable revision ids (patches), `docs-cli coedit-apply` for the server.
- **Done-check:** capture/apply property test over every mutating command id in the registry (coverage ≥ the S0 table, the rest via
  the coarse block fallback, none unexpressed); Word opens, saves and reopens files with namespaced ids; `verify-queue.sh wordcraft`.
- **Estimate:** 8 (6/8/12). **Tier:** architect (review), builder.

### WP3. Rebase and selective undo  [spike]
- **Goal:** §5.3, §5.5 (or, if the spike chose A, the yrs binding and its UndoManager in their place).
- **Done-check:** C1-C14 green natively; 10,000-session fuzz with zero divergence in CI (a `coedit` job, quick when the co-edit crates change).
- **Estimate:** 5 (4/5/8). **Tier:** architect.

### WP4. Docserver rooms and live channel  [spike]
- **Goal:** §6.1-6.3: rooms, WebSocket + long-poll, sequencer, step log with batched fsync, snapshots, restart recovery, presence relay,
  per-room limits; config keys (`DOCSERVER_COEDIT=on|off`, limits) through the entrypoint as env (drop-in rule).
- **Done-check:** Rust tests for join/leave/sequence/restart/limits; a two-client test over a real socket; `ci.sh docserver` green.
- **Estimate:** 7 (5/7/10). **Tier:** builder; architect review of the room task and the persistence.

### WP5. Saves and the ONLYOFFICE contract under co-editing  [spike; O4, O8]
- **Goal:** §6.4-6.5: keeper autosave, seq-tagged forcesave, last-leave final copy and the headless fallback, status 1/2/6 with `users`
  and `actions`, `coEditing` handling, `onlyoffice-compat.md` rows.
- **Done-check:** the fake HRM host records the callback sequence for 1, 2, 3 users joining and leaving, crash of the last client
  (headless path), forcesave by each user; the generic-integrator Docker rehearsal (Phase 5 gate criterion 1) re-run with two users.
- **Estimate:** 4 (3/4/6). **Tier:** builder.

### WP6. Web: wrapper transport, editor bridge, presence paint  [spike]
- **Goal:** the socket client in `editor.js`; `wordcraft:coedit*` bridge messages (patch); remote steps applied without breaking the
  local selection or an IME composition; remote carets and names (§7); users strip; strings in four languages.
- **Done-check:** Playwright two-tab specs (typing, formatting, tables, comments, presence) in `ci/web-smoke/coedit-docs.spec.ts`;
  `sizes` with the re-based Docs budget and its STATUS line.
- **Estimate:** 6 (4/6/9). **Tier:** builder.

### WP7. Offline and reconnect  [spike; O6, O9]
- **Goal:** §8: offline status, resync, dropped-step notice, page-death path, server restart path.
- **Done-check:** Playwright with the network cut for 5 minutes on one tab (C14 live), server restart mid-session, drops reported.
- **Estimate:** 3 (2/3/5). **Tier:** builder.

### WP8. Comments and review  [spike]
- **Goal:** §9 in Docs, server stamping of author/date, the review/comment permission rules of §10.2.
- **Done-check:** two-user Playwright: comment, reply, resolve, delete-under-anchor; tracked typing by two users, accept/reject by a
  third; a forged author refused and audited.
- **Estimate:** 4 (3/4/6). **Tier:** builder; architect review of the permission checks.

### WP9. Protected documents and plugins under co-editing  [spike; O5]
- **Goal:** §10.3, §10.4.
- **Done-check:** protected document: the second editor opens view-only with the notice; uz-translit plugin run during remote typing
  applies once, correctly, on every replica.
- **Estimate:** 1.5 (1/1.5/2.5). **Tier:** builder.

### WP10. The gate harness: 3 users, web and mobile, 10 minutes  [spike]
- **Goal:** `ci/coedit/` runner: two Chromium editors (Playwright) and one Android emulator editor (Chrome via CDP over `adb forward`,
  reusing the Phase 6/7 runners in `scripts/mobile/`, and the WP17 test app), each driven by a seeded random script through real
  input (keyboard events for typing, shortcuts for selection and formatting, the table and comment commands), with network shaping,
  one 60 s disconnect per client; at the end every replica's canonical model hash, its saved file and the server's headless apply
  compared; recordings of all three screens.
- **Done-check:** three consecutive 10-minute runs converge; the JSON report and recordings in `docs/phase9/evidence/`.
- **Estimate:** 4 (3/4/6). **Tier:** builder; architect writes the edit-script distribution.

### WP11. Capacity and soak  [spike; O10]
- **Goal:** simulated clients against one docserver node: rooms × users × steps/s until p95 step latency passes 200 ms; memory per
  room; a 2-hour soak with restarts.
- **Done-check:** numbers in STATUS and `packaging/docserver/README.md` (sizing guidance). **Estimate:** 2 (1.5/2/3). **Tier:** builder.

### WP12. Gate: adversarial review, full CI, report  [at the end]
- **Goal:** security review of §10 (forged steps, cross-room joins, replay, resource exhaustion, token expiry on a live socket); `ci.sh
  full` plus the `coedit` job; the Uzbek gate report with the loss-rate trend (Phase 8, every other gate).
- **Estimate:** 2.5 (2/2.5/4). **Tier:** architect.

### WP13. Sheets co-editing  [O2]
- **Goal:** §5.6 Sheets: step layer from the commit diff (`commit`, `upstream/gridcraft/crates/engine/src/cmd/mod.rs:361`; `CellStore::diff`),
  rebase with `adjust`, recalc local, bridge and presence (cell highlight), comments by cell.
- **Estimate:** 8 (6/8/12). **Tier:** builder; architect review.

### WP14. Slides co-editing  [O2]
- **Goal:** §5.6 Slides: shape steps by id, slide order, text inside shapes, presence (shape outline).
- **Estimate:** 7 (5/7/10). **Tier:** builder.

---

## 15. Order, parallel streams, and what starts now

**On the owner's go:** WP0, then WP1 only. **On the spike report and the implementation go:** the rest.

| Stream | Sequence | Waits on |
|---|---|---|
| A, engine | WP2 → WP3 | WP1 |
| B, server | WP4 → WP5 | WP1 (the step envelope only) |
| C, web | WP6 → WP7 | WP2 (codec), WP4 (socket) |
| D, review | WP8 → WP9 | WP3, WP6 |
| Gate | WP10 → WP11 → WP12 | all of the above |
| Later | WP13, WP14 | the Docs gate (O2) |

- **Critical path:** WP0 → WP1 → WP2 → WP3 → WP6 → WP8 → WP10 → WP12, about **38 stream-days** likely (WP7, WP9, WP11 run beside it).
- **Merge-forward:** WP2, WP3, WP6 change `patches/wordcraft`, which Phases 6-7 follow-ups also change: merge `phase-7` before each and
  run `verify-queue.sh wordcraft` after.
- **Priority guard:** Phase 8 fixes and the Phase 6 WP14 phone run pre-empt Phase 9 work whenever both are ready.

---

## 16. Estimate, risks, gate mapping, owner decisions

### 16.1 Estimate (stream-days: low / likely / high)

| Group | WPs | Low | Likely | High |
|---|---|---|---|---|
| Kick-off and spike | WP0-WP1 | 6.5 | 8.5 | 13 |
| Engine (Docs) | WP2-WP3 | 10 | 13 | 20 |
| Server and saves | WP4-WP5 | 8 | 11 | 16 |
| Web, offline, review, plugins | WP6-WP9 | 10 | 14.5 | 22.5 |
| Gate | WP10-WP12 | 6.5 | 8.5 | 13 |
| **Total, Docs scope** | | **41** | **55.5** | **84.5** |
| Sheets (O2) | WP13 | 6 | 8 | 12 |
| Slides (O2) | WP14 | 5 | 7 | 10 |

Against SIZING §2.8 (38/57.5/87, Docs only): about the same total, split differently. The engine item is smaller (WP2-WP3 13 likely
vs SIZING 9.2's 25) because the generic diff capture (D2) avoids per-command work and the apply reuses the `Document` primitives (F5).
What SIZING did not see takes that back: the ONLYOFFICE save and callback contract under co-editing (WP5), offline and reconnect as
its own package (WP7), permissions enforced on steps (WP8, §10.2), plugins and protected documents (WP9) and a capacity run (WP11).
SIZING's 20-day risk buffer stands.

### 16.2 Risks

| # | Risk | Effect | Mitigation |
|---|---|---|---|
| **R1** | **The diff capture misses or mis-expresses some command's effect** | divergence or a coarse whole-block step | S0 coverage table in the spike; the coarse fallback is still correct; the property test runs every registry id (WP2) |
| **R2** | **Hidden non-determinism in apply** (HashMap order, process-local counters, prefs) | replicas differ | apply never runs commands or layout (§5.4); canonical-hash compare in every harness run; the 10,000-session fuzz in CI |
| R3 | Intent anomalies users notice (formatting at boundaries, table conflicts) | "my edit moved/vanished" | C1-C14 explicit rules; drops always told (O6) |
| R4 | Undo surprises (selective undo differs from single-user undo) | confusion | room-only behaviour; inverse steps tested in C-suite variants |
| R5 | Carry cost: a deep series in wordcraft (SIZING "may be impractical to carry", `SIZING.md:390`) | upstream syncs get harder | capture is outside the engine (diff on the existing model); the patches are a seam, ids and paint only (§12) |
| R6 | Docs wasm budget (32,505 B headroom) | `sizes` red | measured in the spike (M7); re-base with a STATUS line |
| R7 | Integrator proxies that do not pass WebSocket | live channel fails | long-poll fallback (D5); README proxy lines |
| R8 | Server fsync stalls on slow disks (seen on this PC's E:) | latency spikes, acks late | batched fsync; acks after sync but local apply never waits; soak on C: |
| R9 | IME/composition broken by remote steps on phones | lost characters | hold remote steps during composition (§11), emulator tests with Gboard |
| R10 | Security: a modified client sends steps the UI would never make | forged authors, edits under review-only, protected regions | server-side step checks and stamping (§10.2); protected documents excluded (O5); WP12 review |
| R11 | Co-editing pulls effort from fidelity and mobile (priority B-4) | slower Phase 8 progress | priority guard (§15); Sheets/Slides only by O2 |

### 16.3 Exit-gate items → proving WP

| Gate item / brief task | Proof | WP |
|---|---|---|
| **Three simultaneous users on web and mobile, 10 minutes, scripted random edits, every replica converges** | three 10-minute runs (2 Chromium + 1 Android emulator), canonical hashes, saved files and the server's headless apply equal; recordings | WP10 |
| Task 1 spike: CRDT vs OT, conflicts on typing/formatting/tables, bandwidth, latency | M1-M9, C1-C14, decision rule | WP1 |
| Task 2 implementation in the document server: presence, cursors, merging, offline merge on reconnect | rooms, live channel, rebase, presence paint, offline path | WP2-WP7 |
| Task 3 comments and review under co-editing | §9 tests | WP8 |
| Integrator drop-in unchanged (owner 2026-11-24) | generic-integrator rehearsal with two users; callback sequences | WP5 |

### 16.4 Owner decisions (each with a recommendation)

| # | Decision | Options | Recommendation |
|---|---|---|---|
| **P9-O1** | **Start the spike (WP0-WP1)** | go / wait | **Go** for WP0-WP1 only (8.5 d likely). The decision rule of §4.5 is agreed now; the spike report comes back with numbers and the implementation go request. |
| **P9-O2** | **Which editors get co-editing in v1** | Docs only / Docs + Sheets / all three | **Docs only for the gate** (as SIZING, `SIZING.md:387`, and the Phase 6 Docs-scope gate); **Sheets next** (+8 d, the engine already has the position map, F8); Slides after; PDF none. |
| **P9-O3** | **Where co-editing exists** | only through the document server / also local mode and the native desktop windows / also our APK | **Only through the document server** (browsers, integrator WebViews, the docserver wrapper). Local mode stays single-user (accounts optional). Our APK stays local-only (no INTERNET permission); a server mode for it is a later, separate decision. |
| **P9-O4** | **`coEditing.mode = "strict"`** | implement strict (changes on Save, `onCollaborativeChanges`) / accept and run as fast with a warning | **Run as fast with an `onWarning`** in v1; strict is about +3 d later if an integrator needs it. |
| **P9-O5** | **Protected documents** | co-edit and trust clients / no co-editing on them | **No co-editing**: the first editor holds the edit, the rest open view-only with a notice (as plugins, Phase 7). |
| **P9-O6** | **An edit that cannot be merged** (its target was deleted) | drop with a notice listing the text / keep it as a comment / keep it at the nearest position | **Drop with a notice that shows the text** (copyable): nothing lost silently, no surprising text in the document. |
| **P9-O7** | **Per-change attribution** (`STATUS.md:100`) | keep the step log per user for N days, no UI in v1 / build a "who changed what" view now | **Keep the log (who, when, what) for `keep_closed_hours`, no UI in v1**; versions stay per save as today. |
| **P9-O8** | **ONLYOFFICE `changesurl` / `history` in callbacks** | provide / not in v1 | **Not in v1** (our own history routes exist; `onlyoffice-compat.md` says so). |
| **P9-O9** | **Persist offline edits across a page reload** | memory only (+ today's autosave recovery as a separate copy) / IndexedDB queue replayed into the room | **Memory only in v1**; IndexedDB replay is about +2 d and has quota and privacy questions on shared PCs. |
| **P9-O10** | **Capacity target for one server** | state a number now / measure in WP11 and document | **Measure and document** (WP11); one node in v1; several nodes (sticky routing by key) only if the HRM or another integrator needs it. |
| **P9-O11** | **Plain `ws://` on plain http** | allow (as plain http, owner 2026-11-27) / require TLS for the live channel | **Allow**, consistent with the plain-http decision; `wss://` recommended in the README. |

---

## 17. Phase 8: the loss-rate trend (reported with this plan)

Re-measured 2026-12-12 with the nightly `fidelity-directions` job (`scripts/ci.sh:780-794`) on this branch, the same synthetic fixtures
as the last measurement (Phase 3 close-out, 2026-10-22, `STATUS.md:1210`). Method, per-editor table and details:
`docs/phase9/fidelity-trend.md`.

| Run | Directions / cases | Loss rate (cases with a measured loss) | Silent losses (the ratchet) | Docs median word similarity | Docs page matches |
|---|---|---|---|---|---|
| 2026-10-21 (Phase 3 WP10) | 90 / 117 | 41.9 % | 4 | | |
| 2026-10-22 (Phase 3 close-out) | 90 / 117 | 43.6 % | 4 | 0.776 | 24 / 43 |
| **2026-12-12** | 91 / 119 | **41.2 %** | **5: 1 new** | **0.876** | **32 / 43** |

- **Better:** 19 Docs cases lose fewer features, none more (text losses 29 → 15, pagination 22 → 14).
- **Worse:** one new silent loss, **`pdf.pdf2docx | p2d_widths.pdf | tables`**: the native PDF → Word export now keeps every letter but
  drops the table to paragraphs, and the letter-count guard (`services/convert/src/job.rs:320`) no longer warns. The nightly job is red
  on it. Phase 8 item on `phase-4`: bisect and restore the table, and make the guard also compare table counts.
- **Not measured:** the HRM corpus (`corpus/` still not delivered); LibreOffice and x2t reference columns (not running).
- Tooling fix needed to run it: `scripts/fidelity/fid/util.py` hard-coded `E:/office-target/p1` for `pdf-cli`; it now follows
  `OFFICE_TARGET` (the GitHub job sets `OFFICE_TARGET=.ci-target`, `.github/workflows/ci.yml:51`, so it was broken there too).
