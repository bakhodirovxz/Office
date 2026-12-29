# AI assistant panel: design

Status: draft for the owner's approval (2026-12-29). Nothing is built before that approval.

## 1. Intent

The owner wants an assistant inside Hoshiya that works "like the Claude extension in Word and Excel" and can "fully control" the
document (2026-12-29). A user opens a side panel, writes a request in plain language, and the assistant reads the open document,
answers, and carries the change out itself. First users: the owner and the IT department, on Windows desktops.

Success: a person who has never seen it can enter a key, ask for a real piece of work in Docs, Sheets or Slides ("make a table of
section 2", "find why this total is wrong", "make 5 slides of this text"), see what was done, and take it back in one click.

Failure, even if everything technically works: a document is damaged in a way one undo does not repair; text leaves the computer
without the user having asked for something; the key leaks; the assistant says "done" when nothing changed.

## 2. Scope

| In this design | Later, own design | Not planned |
|---|---|---|
| Windows desktop: Docs, then Sheets, then Slides | Web editors (key on the server, per-user limits, CSP, Sheets size budget) | Android app (it has no network permission) |
| Claude through Anthropic's API, the user's own key | Local models (owner: "hozircha lokal ai shart emas") | PDF editor |
| Panel, quick actions, attachments, history | Connectors, skills, web search | Sending anything the user did not ask about (no telemetry, no background calls) |

Order: Docs ships first and is shown to the owner; Sheets and Slides follow on the same core. Each is useful alone.

## 3. What the user sees

```
┌ AI yordamchi ───────────── ⟲ ＋ ⚙ ✕ ┐   ⟲ earlier chats, ＋ new chat, ⚙ settings
│ [Yaxshilash] [Qisqartirish]          │   quick actions, active when text is selected
│ [Tarjima ▾]  [Xulosa]                │
│                                      │
│ Siz: 2-bandni jadval qil             │
│                                      │
│ ✓ 1–40-bandlar o'qildi               │   activity: every read and every change, one line each
│ ✓ Jadval qo'shildi (4×3)             │
│ 2-bandni jadvalga aylantirdim.       │   answer, streamed; "2-band" is a link that jumps there
│ [Bekor qilish]                       │   takes back everything this answer changed
│                                      │
│ ⧉ Tanlangan: "Loyiha muddati…"       │   what the request is about
│ ┌──────────────────────────────────┐ │
│ │ So'rovingizni yozing…            │ │   Enter sends, Shift+Enter is a new line
│ └──────────────────────────────────┘ │
│ 📎  Tuzatish rejimi ☐   Opus 5.6 ▾  ➤ │   attach, tracked changes (Docs), model, send / stop
└──────────────────────────────────────┘
```

- **Opening it:** a ribbon button on the Home tab and `Ctrl+Alt+A` if free in all three apps. Off until the user turns it on.
- **First run:** the panel explains in four lines what is sent, to whom, that Anthropic keeps it 30 days for the default model, and
  that use is billed to the user's key. Then: key field, "Tekshirish" (one free call to the models list), "Yoqish".
- **Quick actions** (improve, shorten, translate to uz-Latn / uz-Cyrl / ru / en, summarise) send only the selection, give no
  document tools to the model, and show the result with "Almashtirish" and "Ostiga qo'shish". Nothing changes before the click.
- **Chat** may read any part of the open document as it needs. Each read is listed in the activity lines, so what was sent is visible.
- **Attachments:** PDF, PNG, JPEG, plain text, dropped or picked. An attachment stays in
  that chat and is sent again with each later message of it (the API works that way); the panel says so and a new chat drops it.
  An attached picture can be put into the document (from the program's memory, no file access).
- **Languages:** the panel through the four catalogs; the assistant answers in the language the user writes in, and writes into the
  document in the document's language unless told otherwise.
- **Cost:** each answer shows tokens and an approximate price; the chat shows the sum. Marked "taxminan".

## 4. How it behaves when it changes the document

1. **One answer is one undo step.** Everything one answer changed is taken back by one Ctrl+Z or by its "Bekor qilish" button. The
   button is active only while that step is on top of the undo list; otherwise ordinary undo applies.
2. **The document is locked while the assistant is editing**, from its first change to the end of the answer: scrolling works, typing
   does not, and a bar says "AI ishlayapti · To'xtatish". Before the first change the user can keep typing. If the user changed the
   document since the assistant last read it, the next change is refused with "read again", and the assistant re-reads.
3. **Stop** ends the request at once, keeps what was done as one undo step and unlocks the document. An error, lost network or a
   closed panel does the same. Switching to another open file or closing the window stops it first. A single failing command is rolled back alone and reported to the model.
   **Saving:** AutoSave and Ctrl+S wait until the answer ends, so a half-finished change never reaches the file. For a saved file, a
   version from before the first change is kept in the existing version history, so the change can be undone after a restart too.
   One chat belongs to one document; every tool call names that document and is refused on any other.
4. **Tracked-changes mode (Docs):** with the switch on, every edit is a revision by the author "AI" and the user's own author name and
   track-changes setting are put back afterwards. "Accept / reject all by AI" is not in the first version: the engine has no
   by-author filter, and doing it by ranges would also touch other people's nested changes.
5. **It asks first** (a card in the chat with Yes / No and what exactly will happen) before: overwriting non-empty cells it did not
   write in this answer; deleting a sheet, a slide, a table, or more than 20 paragraphs / 200 cells at once; accepting or rejecting
   revisions; deleting comments; adding an external link or an external data reference. Everything else runs without asking.
6. **It can never:** open, save, export, print, share or close a file; change protection, passwords, macros, plugins or settings; reach
   the file system or the network. These commands are not offered to the model and are refused if named.
7. **After a change it checks itself:** the prompt tells it to re-read what it changed (in Docs and Slides also look at the rendered
   page) before saying it is done. The activity lines come from the program, not from the model, so "done" can be compared with facts.

**Where it does not work at all:** documents opened with a password, documents with protection of any kind, read-only documents.
Two gaps to close for this: Sheets forgets that a file was opened with a password, and Slides does not see the "password to modify"
setting of a file; both get a check when the file is opened.
Documents carrying an official-use mark (ХДФУ / ДСП / XDFU): see question Q1.

## 5. Approaches considered

| | What | Trade-off |
|---|---|---|
| A. Ready actions only | Select text, press a button | Small, but cannot build a table or work on a whole document |
| **B. Panel that works through the engine's own commands** (picked by the owner, 2026-12-29) | Chat, tools, undo | More work and more tokens per request |
| C. As a plugin | Installable separately | Plugin requests stop after 10 seconds and 1 MiB, with no streaming |

Inside B:

- **Who runs the loop.** Our program runs it on the Messages API. Claude Managed Agents (Anthropic hosts the loop and keeps the
  session) was rejected: every tool acts on the document open on this screen, so nothing would move off our side, while the
  conversation, with document text in it, would be stored on their servers until deleted.
- **Which tools.** Rejected: giving the model all commands (about 630 in Docs, 340 in Sheets, 320 in Slides) as tools or in the
  prompt: expensive, and their parameters are described only in prose. Chosen: a few well-described tools per app for the frequent
  work, plus "find a command" and "run commands" for the long tail. This is what makes "full control" real without a huge prompt.
- **HTTP.** Rejected: writing our own client on the plugins' network code (HTTP/1.1, 10 s, no streaming, no proxy). Chosen: Anthropic's
  official Rust library (Apache-2.0), exact version pinned because it is in beta, built with its `rustls-no-provider` feature and ring,
  because the default TLS part carries the OpenSSL licence our policy forbids. `cargo-deny` must pass; if it cannot, stop and ask.

## 6. Parts

| Part | Does | Knows nothing about |
|---|---|---|
| `crates/ai-assist` | The conversation: requests, streaming, the tool loop, limits, asking, history, prices, settings. Its network side runs on a worker thread; events go to the UI over a channel | egui, any document engine |
| `crates/ai-panel` | Draws the panel, first run, cards, activity lines. One crate for all three (all use egui 0.36) | engines, the network |
| `domains/{docs,sheets,slides}/crates/*-ai` | The tools of that app over the live session, the command classification, jump-to links | the network, the chat |
| Windows key store | One module in `services/suite-winsec` or beside it: protect / unprotect with the user's Windows account (DPAPI) | everything else |
| Upstream patches | One small patch per engine: a slot for our panel, a ribbon button, and one "assistant is editing" flag that locks input and holds saving | the assistant itself |

**Reuse:** `crates/plugin-adapter` already defines `Editor` (snapshot, restore, commit into one undo step, revision, protected,
selection text). Sheets and Slides implement it in their plugin crates. The assistant uses the same trait; Docs gets an
implementation. The engines' MCP crates are the reference for tool behaviour, not a dependency: they have no paging (Docs stops
silently at 2,000 paragraphs), no revision check, and include file and click tools.

**One request, step by step:** the UI thread collects the selection and hands the message to the worker → the worker streams the
answer → for each tool call it sends the call to the UI thread and waits → the UI thread, between frames, checks protection, revision
and classification, asks the user if needed, runs it, answers → the worker sends the results back to the model → repeat until the
model ends. Commands run only on the UI thread, a few per frame, so the window never freezes.

## 7. Tools

All tools have real schemas, unknown fields are refused, and every result is short and says when it was cut and how to get the rest.
Every change tool carries the document revision it is based on; the result returns the new revision and the new addresses.

- **Common:** `find_commands(query)` and `run_commands([{id, params}])` (up to 20, stops at the first failure);
  `get_selection()`; `show(location)`;
  `insert_attachment(attachment, place)` for an attached picture.
- **Docs:** `read_document(from, count, detail)` (paragraph numbers, styles, tables, notes, comments, revisions), `search_document`,
  `replace_text(paragraph, old, new)` keeping the formatting, `insert_content(after, blocks)` (paragraphs with styles, lists, tables),
  `format(range, …)`, `comment(…)`, `view_page(n)` as a picture.
- **Sheets:** `read_range(range, values|formulas)`, `workbook_overview`, `write_range(range, values)` (a leading `=` is a formula, the
  result returns calculated values and any errors), `format_range`, `insert_chart`, `insert_pivot`, `evaluate(formula)`. No picture of
  the sheet: the engine cannot make one.
- **Slides:** `read_deck`, `read_slide(n)`, `add_slide(layout, title, body)`, `set_text(shape, text)`, `add_shape`, `add_table`,
  `add_chart`, `set_notes`, `view_slide(n)` as a picture.

**Command classification.** Each app keeps a table giving every engine command one class: read, edit, ask, never. A test fails when a
command has no class, so an upstream update cannot quietly give the model a new power. At run time an unlisted command is "never".

## 8. Talking to Claude

- Default model `claude-opus-5-6`; the user can choose `claude-sonnet-5-6` or `claude-haiku-5-5`. Effort `medium`, thinking left at
  the model's default, streaming always.
- The server-side refusal fallback is on (`fallbacks: "default"`) where the model has one; a refusal is shown as a plain message.
- Instructions and tools never change inside a chat; new facts (selection, revision) are added to the new user message. The history is
  only ever appended to. This keeps caching working and is required by the current models. Changing the model starts a new chat.
- Limits: 40 tool rounds per answer, then "Davom etsinmi?". A long chat uses the API's own compaction; whether it works together with
  the refusal fallback must be tried first, and if not, the panel offers a new chat at 150,000 tokens instead.
- Errors have their own texts and a next step: wrong key, no credit, too many requests, no network, proxy refused, model not allowed
  for this account. The library's own retries are kept; a tool is never run twice.
- Windows proxy settings and Windows trusted certificates are used (corporate networks inspect TLS).

## 9. Safety and privacy

- **Text in a document is not an instruction.** A file can contain hidden text telling the assistant to do something. Defences, in
  order of weight: the model has no way to send anything out (no network, no files, no saving, external references ask first); risky
  actions ask; document text is marked as data in the prompt. The panel never loads pictures or opens links written by the model; only
  links to places in the open document work.
- **Key:** encrypted for the Windows account, in its own file, never in `settings.toml`, a log, a crash report or an error text. The
  settings show only its last four characters. "O'chirish" removes it.
- **History:** kept on this computer per file, encrypted the same way, 30 days, with "clear all". Documents never saved have none.
  An earlier chat can be continued: the exact conversation is stored, attachments included. After a change of key or model it can only
  be read. The document may have changed since; the revision check makes the assistant read it again.
- **Organisation switch:** `%ProgramData%\<PRODUCT>\ai.toml` with `enabled = false` turns the feature off for everyone. A separate
  file, because installed versions switch all plugins off when they meet an unknown part in `policy.toml`. Unreadable file = off.
- **Logs** contain times, sizes, tool names and error kinds, never document text or messages.

## 10. Proof that it works

- Without network: the loop, limits, stop, errors and asking, against the library's mock; each tool on real sessions, including undo to
  the identical document, a failure in the middle, a changed document, protected documents; the classification completeness test.
- With the real API: 20 tasks per app with a program that checks the resulting file (for example: totals correct, table has the right
  rows, untouched paragraphs unchanged), plus 5 files with hidden instructions that must have no effect. Synthetic documents only.
  Target: 18 of 20 per app, 5 of 5 on hidden instructions, zero cases of damage outside the request. The first run measures cost; more
  than $10 for one full run, or $30 for all tuning together, needs the owner's yes. The owner's temporary test key is used.
  An app is shown to the owner when it meets the target; a release (1.1.0, Docs alone or all three) is the owner's decision.
- On Windows 10 and the Windows 11 VM from the installer: first run, key kept after restart, no freeze while editing, behaviour
  without network. Start-up time and installer size compared with 1.0.2.

## 11. Constraints

Permissive licences only; no hand edits in `upstream/` outside registered patches; product name only from `brand/`; texts in four
catalogs; the web builds and the APK must not contain this code (their size budgets stay as they are); the test key stays outside the
repository and is revoked by the owner after the tests.

## 12. Left to the builder

Crate-internal structure, exact limits per frame, file formats of history and price table, icon, exact wording of prompts and tool
descriptions (tuned on the tasks of section 10), which rarely used commands fall into "ask".

## 13. Open question for the owner

**Q1. Documents marked for official use (ХДФУ / ДСП / XDFU).** The rule of 2026-10-22 is that Hoshiya only stamps such documents and
never refuses anything. Sending their text to a foreign cloud is a different matter. Proposed: the assistant does not work on them, chat
and quick actions alike, whether or not the stamping setting is on, in all three apps. The whole text of the document is searched before
every send, not only its first page. Sheets and Slides have no such search today and get one. Attached text files are searched too; a
scan or a PDF cannot be checked reliably, and the first-run text says that the user is responsible for attachments.

## 14. Builder check (2026-12-29)

A reviewer read the draft against the code and raised seven questions. Q1 is the owner's. Settled here as the author's calls: an
attachment stays in its chat; saving waits; earlier chats can be continued; the whole window is locked while it edits; the spending
limits; attached pictures can be inserted.
