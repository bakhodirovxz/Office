# Docs co-editing steps: payload, codec, ordering rule, headless apply (Phase 9 WP2)

| | |
|---|---|
| **Owner of this format** | Stream A (engine), crate `domains/docs/crates/docs-coedit` (`step.rs`, `codec.rs`). |
| **Readers** | Stream B (document server, WP4/WP5: relays the payload as opaque bytes, applies the ordering rule below, calls `docs-cli coedit-apply`), stream C (web, WP6: the lazily loaded co-edit module and the wrapper transport). |
| **Status** | v1, 2026-12-14. Changes to anything in this file need a version bump (`v`) and a note here. |

## 1. What travels

One **group** = one user action (one command, one undo unit) = one **payload**. The server wraps each payload in its own
envelope `(room, client id, client seq, base server seq, user)` and never parses the payload for ordering.

```
payload := UTF-8 JSON, one line, no trailing newline
{"v":1,"steps":[<step>, ...]}
```

- `v`: format version. A reader refuses a payload whose `v` it does not know (the editor then resyncs from a snapshot).
- `steps`: applied in order to the document the group was based on (after the server's ordering, section 3). Never empty.
- JSON was chosen over postcard (PLAN D9): the model types use serde features a non-self-describing format cannot read back
  (`skip_serializing_if`, internally tagged blocks), and the spike measured permessage-deflate at -87 % on JSON (33 B per message
  after deflate, spike-report M3), so the transport should enable permessage-deflate (context takeover) instead.
- Byte sizes: a keystroke is about 150-250 B of JSON (spike M3 p50 156 B). A pasted picture carries its bytes once, base64
  (`mediaSet`). The server's limit per message is `coedit_max_step_kb` (default 256 KiB, `services/docserver/src/config.rs`); a
  larger group is refused `too_large`, and the editor takes it back out of the document and shows its text (`Event::Dropped`).
- Limits every reader applies (`decode`): at most 50,000 steps and 50,000 text runs per group; every block, row, column and part a
  step carries must be well formed (runs covering the text exactly, one object per U+FFFC), else the step is refused alike everywhere.
- **A group no replica can read is an empty group everywhere**: the client counts it and raises `Event::BadGroup(seq)`, the headless
  apply counts it in `failed`; the server's default step check (`DocsPolicy`) refuses such a group before it is logged.

## 2. Steps (v1)

Every step is externally tagged: `{"<kind>": {fields}}`. Field names are camelCase. Common fields:

- `s`: story, `"body"` or `{"part": <id>}` (a header, footer, note, comment text or text box).
- `p`: index path. In a story `[block]`; in a table cell `[table, row, cell, block]` (nested tables continue the pattern).
  For text and paragraph steps `p` is a paragraph; for block steps the block (for an insert: the index it gets); for table steps
  the table.
- offsets (`off`, `from`, `to`, `at`) are **UTF-8 byte offsets** in the paragraph text; inline objects (pictures, comment anchors,
  fields...) are U+FFFC (3 bytes) and their data travels in `objs`, in order.
- `props`, `runs`, `block`, `row`, `cells`, `obj`, `part`, `c`, `rev`, `def`, `num`, `style`: the model's own serde form
  (`upstream/wordcraft/crates/doc`), the same JSON the engine's `.json` format reads.

| kind | fields | effect |
|---|---|---|
| `textIns` | `s p off text runs objs?` | insert `text` at `off`; `runs` (`{len, props}`) cover `text` exactly |
| `textDel` | `s p from to` | delete `from..to` inside one paragraph |
| `textFmt` | `s p from to set clear` | formatting delta: `set` = CharProps fields (JSON object) to set, `clear` = field names to clear |
| `textProps` | `s p from to props` | whole CharProps over the range (fallback when a delta does not reproduce the result) |
| `objSet` | `s p off obj` | replace the inline object at `off` |
| `split` | `s p off` | split the paragraph at `off` (Enter) |
| `join` | `s p at` | join paragraph `p` with the next one; `at` = the length of `p` before the join (position mapping only) |
| `paraFmt` | `s p set clear` | paragraph properties delta (alignment, list, style...) |
| `paraMark` | `s p mark` | the paragraph mark's CharProps |
| `paraSect` | `s p sect` | the section break carried by the paragraph (`null` = none) |
| `blockIns` / `blockDel` / `blockSet` | `s p block?` | insert / delete / replace a whole block (tables, and the coarse fallback) |
| `tableMeta` | `s p props grid controls` | table properties and column grid |
| `rowIns` / `rowDel` / `rowMeta` | `s p row data? props? controls?` | table rows |
| `colIns` / `colDel` | `s p col cells?` | table columns (`cells`: one per row, padded or cut deterministically) |
| `cellMeta` | `s p row col props controls` | cell properties |
| `partSet` | `id part?` | a whole part (`null` = removed) |
| `commentSet` | `id c?` | a comment record (author, date, parent, resolved, text part); `null` = removed |
| `revSet` | `id rev?` | a tracked-change revision record (kind, author, date); `null` = removed. Revision ids are stable (patch wordcraft/0172) |
| `absSet` / `numSet` | `id at def?` / `id at num?` | one list definition (`numbering.abstracts` / `numbering.nums`) by id; `at` = its index for an insert |
| `styleSet` | `id at style?` | one style by its id (`"Heading1"`); `at` = its index for an insert |
| `docSet` | `key value` | a whole document-level field as JSON text: `lastSection`, `styles` (defaults changed), `settings`, `core`, `sources`, `customProps`, `footnoteSeparators`, `endnoteSeparators`, `glossary`; the coarse fallback also sends `numbering` and `revisions` (as `[[id, record], ...]`) whole |
| `mediaSet` | `pass key b64?` | media bytes by key, base64 (`pass: true` = the passthrough map); `null` = removed |
| `notice` | `text` | no model effect: this group removes text another user typed concurrently; every editor that applies it shows the text (owner O6) |

Determinism: a step carries values, never instructions that read local state (dates, authors, ids, styles are resolved at
capture). Apply goes through the `Document`/`Paragraph` primitives only, never a command or the layout. A step that does not fit
(bad path or offset) changes nothing, identically on every replica; after each group the engine invariant
(`Document::ensure_nonempty`) is restored.

### 2.1 Fields the server may read (WP8, permissions and stamping, PLAN 10.2)

- `commentSet.c.author`, `.date`, `.dateUtc` and `revSet.rev.author`, `.date` (implemented in WP8, `docs_coedit::policy`, `wp8.md`):
  on a record of the sender's own id range the author must be the session's user name (else `forged`) and the date is the server's
  (the date the server first stamped on that id, when it knows it); on a record of another member's range the author and date the
  server stamped are put back. The server sends the stamped payload back in the sender's `ack` (`steps`), and the editor takes it.
  (Replies and resolves are `commentSet` on an existing id.)
- Every session: a `mediaSet` into the passthrough map (`pass: true`) is refused (`passthrough`: it could plant a part such as a
  macro project; the editor's UI never makes one).
- Step kinds per permission: view = none; comment = `commentSet` for the user's own comments, `partSet` of that comment's text part,
  `textIns`/`textDel` whose `objs` are only comment anchors; review = text and format steps whose runs carry the user's tracked marks;
  edit = all. A payload that does not parse is refused and the socket closed (audited).

## 3. Ordering rule (the server, WP4)

The server never transforms steps. It keeps the room's log: `seq` 1, 2, 3, ... in arrival order. A group with envelope
`(client c, client seq k, base server seq b, prev p)` is **accepted iff every log entry with `seq > b` was submitted by the same
client `c`** (the client has seen everything else) **and `p` is `c`'s last group in the log** (0 for none; always checked, refused `out_of_order`
otherwise, so a client's groups never enter the log out of their order when an earlier one of the same batch was not taken; the
server keeps each slot's last group across log compaction and restarts). Accepted: appended (`seq = head + 1`), acked to `c` with `(k, seq)`, relayed to the others
with `(seq, c, user, payload)`. Not accepted: answered `reject (k, head)`; the client receives the missing entries (they were sent
to it before the reject on the same ordered link), rebases its pending groups and sends them again with a new base.

- This lets a client pipeline several groups with the same base (its own groups do not make it stale). The client sends one
  **batch** at a time: up to 16 pending groups, in order, on one base, each naming the one before it as `prev`; it sends nothing
  more until each group of the batch is acked or refused, nor after a `reject (k, head)` before it holds `head`. A refused batch is
  sent again, rebased, once all its answers are in.
- Refusals (`refused (k, reason)`): `out_of_order` = an earlier group of the batch was not taken (sent again with the next batch);
  `rate`, `quota`, `log_full`, `storage` = sending holds until the bridge calls `resume` (about a second later, `Event::Retry`);
  `read_only`, `protected`, `room_closed`, `not_joined` = this session cannot send any more (`Event::Resync`); any other reason
  (`too_large`, `bad_steps`, `passthrough`, a step policy's) = the group is taken back out of the editor, the later ones rebased over
  its removal, and its text shown (`Event::Dropped`).
- **Per connection, acks, rejects and relayed entries go out in log order on one ordered channel**, a reject only after the
  records up to the head it names (the server acks and relays after the log's sync, so it holds a reject back until then). The
  client relies on it: a remote entry that arrives before the ack of a group in flight means that group will be refused.
- **Relay entries to a connection only after its `hello` was answered with the tail**, so a reconnecting client never sees an
  entry newer than the tail first (that would be a gap: the client then asks for a resync).
- `client id` must stay the same across reconnects of one editor instance; `client seq` grows by one per group and is never reused,
  so a group sent again after a reconnect whose `(c, k)` is already in the log is acked again, not appended twice. A `k` at or below
  `c`'s last logged group is never appended, so **a client made fresh for the same session (a reload after a resync) must call
  `Client::welcomed(welcome.last)`** (`room::welcomed`) before its first group: it continues at `last + 1` with `prev = last`.
- On (re)connect the client says `hello {seq}` (the last seq it applied); the server sends every entry after it (the client's own
  entries count as acks), or a snapshot (section 4) when the tail was compacted.

### 3.1 Id namespace slot

Comments, parts (notes, headers, comment texts), list definitions and revisions get ids from a per-client range (PLAN D8):
`ns << 21 .. (ns + 1) << 21`, `ns` in `1..=1023`, so every id stays a positive 32-bit decimal (OOXML `w:id`).
**The server assigns `ns` per room member and never gives the same `ns` to two members of one room while the room lives**
(a member that left keeps its slot reserved: its ids are in the document). It travels to the client in the server's `hello`
reply. Past 1023 members the server refuses further editors of that room (view-only), which is far beyond the target (PLAN O10).

## 4. Base document and snapshots

- The room's **base** is the document as `docs_coedit::base_from_bytes(name, bytes)` reads it (the engine's `io::open_bytes` with
  the default region). Every replica, the server's headless apply included, starts from the same bytes read by this function.
  **WP6: the co-edit module must read the seq-0 file with `base_from_bytes`**, never with the editor's own open path (which may
  warm, repair or recover the document differently).
- A **snapshot** for joiners or log compaction is `{"v":1,"doc":<the model's JSON>,"revIds":[...]}` (`docs_coedit::snapshot`,
  lossless: `PartialEq`-equal after a round trip; the model saves tracked-change revisions as a list, their stable ids travel
  in `revIds`), tagged with the seq it contains. **Never use a .docx as a co-editing base mid-session**: a
  .docx round trip normalises the model, and steps addressed to the editors' model could then land elsewhere on the joiner.
  .docx bytes are only an output (saves, forcesave, the callback `url`).
- **Snapshots are built by the server**, never uploaded by an editor (review N2: one editor's doctored or buggy snapshot would become
  what every joiner and the final file see): `docs-cli coedit-apply <snapshot or base> <log> -o out.json`, every 2,000 groups or
  when an eighth of the log limit is used, checked with `from_snapshot` (which refuses a revision id twice) before it is stored.
  Without the CLI the server makes none and the log is not compacted. The document route answers a joiner with the room's file at seq 0 (`x-coedit-snapshot: file`)
  or the newest model snapshot (`x-coedit-snapshot: model`, `application/json`) and its seq (`x-coedit-seq`); the headless apply
  gets the snapshot as `base.json`. A save or autosave (.docx) never becomes the room's snapshot (review C1).

## 5. Headless apply: `docs-cli coedit-apply` (for the server, PLAN 6.4)

```
docs-cli coedit-apply <base> <steps> -o <out> [--model-out <model.json>]
  <base>    the room's base: the original document (.docx, read as in section 4) or a snapshot (.json, section 4)
  <steps>   the log tail in server order: one payload per line (JSON Lines, exactly the payload bytes); "-" = stdin
  <out>     .docx (the file for the callback) or .json (a snapshot)
  stdout    one JSON line: {"groups": n, "steps": n, "failed": n, "notices": n}
  exit      0 = written; 1 = an input could not be read or the output not written (message on stderr)
```

A step that does not fit is skipped exactly as every editor skips it (counted in `failed`, not an error): the output equals what
each editor holds after the same groups. Limits (timeout, memory) are the converter's, set by the caller.

## 6. Where the code lives (P9-O13: nothing of this in the Docs wasm)

| Piece | Crate / file | In the Docs wasm? |
|---|---|---|
| Steps, codec, capture, apply, rebase, selective undo, client state machine, reference sequencer | `domains/docs/crates/docs-coedit` | **no**: linked by `docs-cli` (domain.toml `[cli] extensions`) and by WP6's co-edit module only |
| Engine seam: `Session::coedit` slot (`Coedit` trait), id space (`wordcraft_doc::ids`, per thread, set around each command in a room), stable revision ids | carried patches wordcraft/0170-0172 | yes: the measured delta is in `docs/phase9/wp2-wp3.md` section 3.5 |
| `coedit-apply` subcommand dispatch | wordcraft/0173 (`apps/wordcraft-cli`) | no (CLI only) |

The seam is a trait object that stays `None` in a single-user session; the co-edit module installs it
(`docs_coedit::Room::install(&mut session)`) when a room opens.
