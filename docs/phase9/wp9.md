# Phase 9 WP9: protected documents and plugins under co-editing

| | |
|---|---|
| **Status** | Done on branch `p9-protect` (from `phase-9` e1b1df7d), 2026-12-16. Not merged, not pushed. |
| **Owner decisions in force** | O5 (no co-editing on protected documents), P9-O13 (the co-edit code stays in the lazily loaded co-edit build; the default Docs wasm budget is not raised), O2 (Docs only). |
| **Spec** | `PLAN.md` 10.3 (protected documents), 10.4 (plugins under co-editing), F17 (the plugin text-map apply is a stale-checked replace). |

## 1. Protected documents (PLAN 10.3)

**Already in place from WP4/WP6 (checked, not rewritten):**
- Server: `coedit/mod.rs` `protected()` reads `word/settings.xml` of the room's seed (`documentProtection` with enforcement on, any prefix or
  quote; a settings part over 1 MiB counts as protected). The room keeps `protected_owner`: the first editing session to join holds the edit;
  a later editing session gets `welcome.edit = false`, `reason = "protected"`, client slot 0, and `Room::submit` answers `refused protected`
  (`room.rs` 1059-1065), like a view session. A protected document first opened by a viewer is held for the first editor to come (`room.rs`
  792-797). After a restart only the owner counts as an editor (`room.rs` 642). Rust tests: `room.rs`
  `a_protected_document_has_one_editor_and_presence_is_relayed_not_logged`, and over a real socket
  `services/docserver/tests/coedit.rs` `a_protected_document_lets_one_editor_type_and_the_rest_view` (a forged `steps` from the later joiner is
  `refused protected`).
- Client: `coedit.js` shows `co.protected` when the welcome says `edit:false` with `reason:"protected"`, and `coeditOpen` carries
  `edit:false, readOnly:true`: the editor installs the room to see the edits live and never sends (`Link::may_send`).
- Strings: `co.protected` in `i18n/shell.tsv` (en, uz-Latn, uz-Cyrl, ru; Uzbek `reviewed:agent-opus:2026-12-15`). No new string was needed.

**Added here:** the end-to-end check (section 3) and a fixture, `ci/web-smoke/fixtures/coedit-protected.docx` (the sample with
`<w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>`, so the first editor can still type, tracked).

## 2. Plugins under co-editing (PLAN 10.4)

How a plugin runs on the web (Phase 7): the page owns the Worker; the editor keeps the invocation pending (`docs-plugins` `bridge.rs`),
**locks input with a temporary Restrict Editing mark** (`settings.protection = readOnly`, lifted while an answer's actions run, never saved:
`without_lock` is the save filter), and the answer's actions run as ordinary commands (`Action::Run`, through `Session::run`) or as the
text-map apply (`textmap.apply`, written outside `Session::run`, refused as stale when `rev()` moved since the read, F17).

Two problems, both found by the native test of section 3 and fixed:

1. **Remote groups must not land during an invocation (F17).** `Link::pump` (docs-coedit-web `link.rs`) now holds the queued server
   messages that change the model (not acks, rejects, carets: `quiet`) while `docs_plugins::bridge::locked()` is true; `Bridge::frame`
   sets `Link::plugin` each frame (`app.rs`). The hold is **not capped by the bridge's cap of 10 s for IME** because the plugin's own round
   deadline bounds it: `bridge::tick` ends an invocation with no answer after `WAIT_MS` (20 s, or the page's `timeoutMs`), restores the
   snapshot and unlocks, and the next frame applies the held groups. After the answer the held groups are applied by `room::receive`, which
   rebases them under the plugin's groups exactly as it rebases pending local groups.
2. **The input lock leaked into the room as a step.** A plugin command ran with `settings.protection = readOnly` set inside `Session::run`;
   the capture at the seam saw a changed `settings` and sent a `docSet settings` group. Every other replica would have become read-only and
   refused plugins (`PROTECTED`), and the lock would have been saved into the room's state. `docs-coedit` `room.rs` now has
   `set_local_view(Some(f))` (a host-set function `Document -> Option<Document>`): the room captures and keeps `last` from the view, so a
   local-only state never becomes a step, and a model the room puts back keeps its local lock. `docs-coedit-web` installs
   `docs_plugins::bridge::without_lock` (made `pub`, same function the save path uses) when a room is installed. When the model carries no
   lock the view is `None` (no clone, no cost on a keystroke).

The plugin's own steps are the user's: the command and the text-map apply go through the same capture, so they are attributed to the
session (the server stamps user and time), and they are checked against the session's permissions (`DocsPolicy`, PLAN 10.2) like typing.
`Link::pump` calls `Session::coedit_sync` when `rev()` moved without a command (the text-map apply), as before.

**Plugins on protected documents stay refused** (Phase 7: `exec.rs` 515-517 and `bridge.rs` `PROTECTED`); nothing changed there. A later
joiner of a protected document is view-only and has no plugin commands that write.

Footprint: `docs-coedit-web` gains a normal dependency on `docs-plugins` (already in every Docs build through `docs-office`); no carried
patch, nothing in `upstream/`. The default Docs wasm links neither `docs-coedit` nor `docs-coedit-web`; its only touched line is `pub` on a
function that was already linked (not rebuilt here, see section 4).

## 3. Evidence

| Check | Result |
|---|---|
| Native, `docs-coedit-web` `link::tests::a_plugin_invocation_holds_remote_groups_and_its_lock_stays_out_of_the_room` | The test failed first with the leaked `docSet settings` group in `Link::out` (the bug of section 2.2), then passed after the fix: a pending invocation holds a remote group (text unchanged), no group carries the lock, the answer's insert goes out as exactly 1 group, the remote text and the plugin's text are both there, `protection` is `None` again. |
| `cargo test -p docs-coedit-web --lib` | **14 of 14** (13 before) |
| Playwright, protected document (`coedit-docs.spec.ts`) | pass (5 runs): Bob (an edit session) opens `protected.docx` second: the status line shows the `co.protected` text, Alice (first) gets none, Alice's typing reaches Bob live, Bob's keystrokes never leave his editor (`sentGroups` 0, `refused` 0), texts equal, seq 12 |
| Playwright, uz-translit during remote typing | pass in 6 runs after the spec fixes of 3.1 (4 consecutive, then 2 inside longer runs); 4 earlier runs failed from spec problems, none from the product: 2 before the command was re-sent on refusal, 1 server start over the 30 s budget, 1 over-strict "no Latin" check. Alice runs `plugin.uz-translit.toCyrillic` (the real signed first-party module in the Worker of the real page host) while Bob types 50 digits at 120 ms spacing: both replicas end with the same canonical model hash, the 50 digits once each, the fixture's Latin words all Cyrillic ("Шаҳар"), no "Plugin stopped" note, and the saved file (both close, the host's copy) holds the Cyrillic text and the 50 digits. Alice rebased 23 times, Bob once (the held groups go under the plugin's groups). Seq 51. |
| Playwright, the whole `coedit-docs.spec.ts` | the 8 earlier specs green in the full run (8.6 min, 300 s cut): keystroke to the other tab p50 366 ms, p95 478 ms (n 20); C14 live 300 s offline, 134 groups, 36 of 36 words, 0 dropped, 0 notices; restart re-converged in 2,782 ms. |
| `cargo test -p docs-coedit` (lib 7, codec 5, suite 9, s0 1, review 5) and fuzz 300 sessions (seed 2026, `COEDIT_FUZZ_XML=1`) | all pass; fuzz: **diverged 0, lost silently 0** (88,338 characters typed, 166,600 groups). `cargo clippy -D warnings` on docs-coedit, docs-coedit-web, docs-plugins (all targets): clean. |
| Sizes (`brotli -q 11 --lgwin=24`) | co-edit build: wasm 48,642,633 raw, **10,311,587 B brotli of 10,346,784** (headroom 35,197), JS 21,225 B. Default Docs: not rebuilt (it links none of the changed crates; 9,979,728 B at `phase-9` is unchanged by construction, **not measured here**). |

### 3.1 Spec findings

- The plugin command is refused (`ok:false`) until the page host's `register` message has crossed to the editor; the spec runs it with
  `__coeditRun` and sends it again on a refusal (a refused call changes nothing, so no run can double).
- The server with a plugin package needs more than 30 s to start on this PC when the disk stalls; the plugin spec starts it with 120 s.
- `sample.docx` holds what the earlier specs saved into it, so the check names the fixture's own Latin words rather than "no Latin".

## 4. Not done / limits

- The default Docs wasm was not rebuilt, so "byte-identical to `phase-9`" is argued, not measured. The co-edit row is 10,311,587 against the
  `p9-web` round-3 figure 10,292,076 (+19,511 B): the `docs-plugins` link and the room's view hook; not separated further.
- A reject (a server's refusal of a pending group) arriving inside an invocation is applied under the hold (rejects are `quiet`); it changes
  the model, so the invocation ends as stale and the document is restored: safe, not tested.
- Only the uz-translit module was run end to end. A plugin that does its own `fetch` or a panel is not different for the hold; not run.
- Protected document with the first editor's reconnect after the later joiner was refused: covered by the Rust tests, not by a browser spec.

## 5. Files

`domains/docs/crates/docs-coedit/src/room.rs` (`set_local_view`), `domains/docs/crates/docs-coedit-web/src/{link.rs,app.rs}`,
`domains/docs/crates/docs-coedit-web/Cargo.toml`, `domains/docs/Cargo.lock`, `domains/docs/crates/docs-plugins/src/bridge.rs` (`pub`),
`ci/web-smoke/coedit-docs.spec.ts`, `ci/web-smoke/fixtures/coedit-protected.docx`, this file, `docs/STATUS.md`.
