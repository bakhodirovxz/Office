# Phase 9 spike report (WP1): CRDT (yrs) vs server-ordered steps with rebase

| | |
|---|---|
| **Status** | Spike WP0-WP1 done 2026-12-14 on `phase-9` (owner "Go" 2026-12-14, P9-O1). Code: `spikes/p9-coedit` (throwaway, own workspace). |
| **Outcome** | **Candidate B (server-ordered steps with rebase) is chosen by the decision rule (PLAN 4.5, step 1-2).** Candidate A (yrs) is out on M7 (wasm delta 346.7 KiB > 256 KiB) and on M9 (`cargo deny` red: `smallstr` unmaintained, pulled by yrs). B passes M1, M4, M7 and M9. |
| **Asked of the owner** | The implementation go (WP2 onward) for B, and the Docs wasm budget raise it needs (section 8). |
| **Machine** | This PC: Windows 10, 12 cores, release builds `x86_64-pc-windows-gnu` (Docs domain profile: opt 3, thin LTO), wasm32 through wasm-bindgen 0.2.129 and wasm-opt -Oz, headless Chromium 141 (Playwright). The 10,000-session runs and the other agent's CI shared the CPU with most measurements: timings are upper bounds. |
| **Fixtures** | Synthetic only: the Phase 2 108-page file (`scripts/translit/make-108.py --script latn`, 481 body blocks, 937 paragraphs, model 2.15 MB in memory), and three small documents built with the engine's commands (text with headings and bold/italic; a 3 x 3 table with text; five paragraphs with two comments; `harness/src/fixtures.rs`). No corpus, no private file. |

## 1. What was built

| Part | Where | Content |
|---|---|---|
| S0 capture | `core/src/capture.rs`, `step.rs`, `apply.rs` | The model before and after a command is diffed: pointer-equal blocks skipped, changed paragraphs aligned as one character stream with a paragraph-boundary token (minimal Myers alignment; a deleted boundary is a join, an inserted one a split), tables by rows and columns, maps and document fields by key. Every paragraph is checked against the target; a miss falls back to replacing the block (counted). Apply goes through the `Document`/`Paragraph` primitives, never a command or the layout. 24 step kinds. |
| S1 B | `core/src/rebase.rs`, `collab.rs`, `server/` | Server accepts a submission only when it is based on the head (ProseMirror-collab rule; the server holds no model). The client rebases its pending steps through remote ones with the PLAN 5.3 rules, mapping each pending step through the inverses of the earlier pending steps, the remote steps and the rebased earlier steps, with mirror maps for places inside what an earlier pending step created (text, blocks, rows, columns, nested). Structural deletes that remove text their author had not seen carry a notice (C6, C8). WebSocket server: axum 0.8 `ws`, plain `ws://` (O11). |
| S2 A | `crdt/src/lib.rs` | The model in a yrs 0.28.2 document as PLAN 1.2 specifies: body = array of block maps, paragraph text = `Y.Text` with UTF-8 byte offsets and one format attribute per `CharProps` field, objects as attributed U+FFFC, tables as nested arrays, properties as map values. Local: the S0 steps replayed as Y edits. Remote: deep observers name the touched top-level blocks, which are rebuilt from the Y state. y-sync style relay on the same server. Engine invariant (`ensure_nonempty`) restored and written back after merges. |
| Harness | `harness/src/` | The engine as the editor: a seeded random editor running real commands (typing bursts, deletes in and across paragraphs, bold/italic/underline/size/colour, Enter, Backspace joins, alignment, bullets, styles, table rows and columns, typing in cells, comments, line breaks, tables). Discrete-event network simulation (one-way latency 10-200 ms, +0-30 % jitter, FIFO links, one 5-minute disconnect per session with typing continuing offline). Conflict suite C1-C14. Real-time client over the socket server. |
| D8 ids | `harness/src/editor.rs` `remap_new_ids` | Emulated: ids the engine allocates "largest + 1" (comments, parts) are moved into the client's namespace after each command, with their references. The product needs this as a carried patch (M8). |

No file under `upstream/` was changed and no patch was added (M8).

## 2. Results per metric

| # | Metric | B (rebase) | A (yrs) | Threshold | How measured |
|---|---|---|---|---|---|
| **M1** | Convergence | **0 divergences**: 10,000 sessions on the final code (`6734450f`): 0 of 10,000 diverged (6.0 M edits, 5.72 M model changes, 6.46 M steps; 452 k steps dropped, 203 k of them with text, every one told; 946 rebased steps that did not apply, joins of paragraphs no longer neighbours by the 400-session classification, F26); 10,000 on the first full code (`1f146224`): 0 of 10,000 diverged (6.0 M edits, 6.48 M steps). Real-time: 3 of 3 runs converged on each of the two binaries (6 runs; 2,720 edits on the final binary; editor 2 had 62-92 drops, 35-69 with text, all told) | **0 divergences**: final code: 0 of 10,000 diverged (6.0 M edits, 6.46 M steps; nothing dropped or told: A has no drops, its losses are silent, section 3; 80 engine-invariant write-backs); first code: 0 of 10,000 diverged. Real-time: 3 of 3 converged on each binary (6 runs; 2,729 edits on the final binary) | zero divergences | Fast-forward: 3 editors x 200 edits, fixtures rotated, one editor offline 5 minutes (seed 2026); at quiescence every editor model, every replica's own state (B: confirmed model; A: model rebuilt from its Y state) and the server's view (B: replay of the log; A: its Y state) compared with `PartialEq`, and each one's saved `word/document.xml` byte for byte. Real-time: 3 processes + `p9-server`, 10 minutes, editor 2 offline from 60 s to 360 s, latency injected client-side (32-107 ms one-way). |
| M2 | Intent (C1-C14) | **13 of 14** | **5 of 14** (8 on a lenient reading) | | Section 3. |
| M3 | Bandwidth | message p50 156 B, p95 827 B (JSON); per client per 10 minutes up 56-141 KB, down 103-130 KB (both sets of real-time runs); server log 125-147 KB per 10-minute room; one session's messages as postcard -82 %, permessage-deflate (context takeover) -87 % (33 B/msg) | message p50 21 B, p95 529 B (yrs v1 updates); per client per 10 minutes up 18-37 KB, down 63-90 KB; deflate -65 % (38 B/msg) | | Client-to-server message sizes from 3 simulated sessions on the 108-page file (`bench m3`); per-client bytes from the real-time runs (they include A's first sync). Join on the 108-page file: A full state 414 KB (native) / 464 KB (wasm), applied in 50 ms + model rebuilt in 12 ms; B a .docx snapshot (68 KB) + the log tail. |
| **M4** | Latency, 108-page file | Chromium: keystroke capture p95 **0.26 ms** (incl. model clone and insert; capture alone about 0.1 ms); remote keystroke applied p95 **0.11 ms** (0 pending) / **0.25 ms** (5 pending); 300 pending keystrokes through 300 remote ones: 219 ms (one arriving batch, after an offline stretch). Native: capture p95 0.054 ms, remote p95 0.10 / 0.32 ms, 300 x 300 rebase 389 ms. | Chromium: local keystroke into Y p95 **0.48 ms**; remote keystroke applied p95 **1.29 ms**. Native: 0.14 / 0.74 ms; merge of a 300-step divergence 13 ms. | capture p95 <= 5 ms, remote apply p95 <= 10 ms (Chromium) | `bench m4` (native, 1000 keystrokes at random places, other command kinds 200 each), `web/bench.html` (wasm, each export timed per call, cross-origin isolated). Relayout excluded (PLAN 4.2). |
| M5 | Memory, 108-page file | **+59 KB = +2.8 %** of the model (the confirmed model shares every unchanged block with the editor's); server: the step log only | **+4.29 MB = +200 %** of the model (the Y document); server: a Y document per room | (rule 3: A <= +50 %) | Counting global allocator, live heap delta (`bench m5`). |
| M6 | Open/join | client state 0.1 ms; joiner = snapshot + tail | Y document from the model: 31 ms native, 35-98 ms Chromium | | `bench m5`, `web/bench.html`. |
| **M7** | wasm size (brotli -q 11 --lgwin=24 after wasm-opt -Oz) | **+226,526 B = 221.2 KiB** (final code) | **+355,014 B = 346.7 KiB** (final code) | <= 256 KiB | `scripts/sizes.sh`: one probe crate built as base / base+B / base+A, the delta against base. Base = what the Docs wasm already links for this (model, .docx reader, serde_json of the model and of `CharProps`/`ParaProps`, wasm-bindgen). First round with a naive codec: B +419 KB, A +603 KB (section 6, F19). |
| M8 | Carried engine patch | **0 lines in the spike**; projected the same seam set as A | **0 lines in the spike**; projected the same | fewer is better | Both sit on the same capture seam; section 6.1. |
| **M9** | Licence / advisories (`cargo deny`, `ci/deny/docs.toml`) | **green** (advisories, bans, licenses, sources ok) | **red**: advisories FAILED, `smallstr 0.3.1` unmaintained (RUSTSEC-2026-0215, no safe upgrade), pulled by yrs 0.28.2; licenses ok (all MIT/Apache-2.0) | green | `cargo deny --workspace --exclude <the others> check` per candidate's own crate graph. |

## 3. Conflict suite (M2)

Each scenario: two editors edit the same state unseen by each other; their messages reach the server A-first, then again
B-first; every replica must converge and the expectation hold in both orders (`harness/src/suite.rs`). **Every scenario
converged for both candidates** (C1-C13 in both orders, C14 on 5 seeds). A is scored against the same expectations; where an expectation names "server order",
A's order is the order the relay received them; the "lenient" column accepts any one consistent order for A (C1, C9, C10).

| # | Expected | B | A |
|---|---|---|---|
| C1 | same-offset typing: both, contiguous, server order | pass | fail (contiguous, but ordered by client id: lenient pass) |
| C2 | typing inside a range another deletes survives | pass | pass |
| C3 | bold [5,15) + italic [10,20): [10,15) both | pass | pass |
| C4 | typing right after a range another bolds inherits from the left in server order | pass | fail (never inherits) |
| C5 | Enter at 10, typing at 12: text in the second paragraph at 2 | pass | **fail** (the text stays at the end of the first paragraph) |
| C6 | paragraph deleted while typed in: no fragment, typist told | pass (both orders; when the typing came first, the delete's notice carries the text) | **fail** (no fragment, but the loss is silent) |
| C7 | row inserted above, typing in the row below: same logical cell | pass | pass |
| C8 | column deleted while typed in: dropped, told | pass | **fail** (silent) |
| C9 | two rows inserted at one index: two rows, server order | pass | fail (both rows, client-id order: lenient pass) |
| C10 | centre vs right: one value, the later in server order | pass | fail (one value by client id: lenient pass) |
| C11 | comment [10,30) vs delete [20,40): comment anchored to [10,20) | pass | pass |
| C12 | list style vs typing: both | pass | pass |
| C13 | track changes: A types, B rejects all: defined result, attribution kept | **fail** (A-first: Alice's revision loses its author: revisions are a `Vec` addressed by index, F7) | **fail** (both orders, same cause) |
| C14 | editor offline 5 minutes typing 300 characters while two others edit: converges, drops told | pass (5 seeds: all 300 unique characters kept, 0 lost) | **fail** (converges, but 15-51 % of the offline typist's characters are lost silently: a join deletes the joined paragraph's Y text with the typing in it) |

C13 needs the stable revision ids already planned (PLAN 5.4); it was not emulated in the spike.

## 4. S0: the capture (both candidates use it)

Property test (`p9-harness s0 --per-cmd 3`): every mutating command id of the families `text. format. font. para. list. table.
insert. review.` run three times at random selections on four synthetic documents (the three above and one with tracked
changes), each run's capture checked by applying it to the before-model and comparing with the engine's after-model.

**2,484 command runs; 1,575 changed the model; all 1,575 reproduced exactly; 0 misses.** 1,559 with fine-grained steps,
16 with a whole block replaced (coarse).

| family | ids | changed the model | all exact, fine steps | exact, a block replaced in the worst run | not exact |
|---|---|---|---|---|---|
| `text.` | 21 | 20 | 20 | 0 | 0 |
| `format.` | 37 | 33 | 33 | 0 | 0 |
| `font.` | 0 | 0 | 0 | 0 | 0 |
| `para.` | 49 | 40 | 40 | 0 | 0 |
| `list.` | 2 | 1 | 1 | 0 | 0 |
| `table.` | 42 | 26 | 23 | 3 (`deleteCells`, `sort`, `split`) | 0 |
| `insert.` | 41 | 30 | 30 | 0 | 0 |
| `review.` | 15 | 9 | 9 | 0 | 0 |
| **all** | **207** | **159** | **156** | **3** | **0** |

48 ids never changed a model under this driver (they need a context it did not set up: dialogs, pictures from files, headers
created elsewhere, specific table selections); WP2's test must reach every id (PLAN WP2 done-check). In the 10,000-session
runs the capture had 0 misses and 0 coarse blocks for B on 5.72 M edits that changed a model (A: 0 misses, 394 coarse blocks,
from tables that A's merges left ragged). Over the 10,000 sessions a client sent and received on average: B 46.7 KB up and
67.6 KB down per session (JSON, no compression), A 12.6 KB and 22.1 KB.

## 5. Decision rule (PLAN 4.5, applied as written)

1. *A candidate that fails M1, M4, M7 or M9 is out.* B: M1 pass, M4 pass, M7 pass (221.2 KiB <= 256 KiB), M9 pass.
   **A: M7 fail (346.7 KiB > 256 KiB), M9 fail (`smallstr` advisory)**; M1 and M4 pass. **A is out.**
2. *If only one remains, it is chosen.* **B is chosen.**
3. Not reached. For completeness: A would also have failed step 3 (C-suite 5 vs 13, M5 +200 % vs the +50 % limit).

The thresholds were not changed after the numbers. One thing changed in how M7 is measured between the first and the final
round, and it is reported: the first round's base did not contain the model's JSON deserializer that the Docs wasm already has
(`upstream/wordcraft/crates/engine/src/io.rs:222`), and the step codec used an internally tagged enum and JSON values,
which duplicate serde code; the final round measures against the fairer base, with the codec changed. Both rounds are below.

| Round | base | base + B | delta B | base + A | delta A |
|---|---|---|---|---|---|
| 1 (naive base, internally tagged steps, `to_value`) | 495,305 | 914,295 | +418,990 | 1,098,055 | +602,750 |
| 3 (base with the model's JSON (de)serializer; externally tagged steps; document fields as JSON text) | 793,797 | 1,011,005 | +217,208 | 1,159,340 | +365,543 |
| final (round 3 on `6734450f`: F26's fixes and the bench's two extra exports) | 793,797 | 1,020,323 | **+226,526** | 1,148,811 | **+355,014** |

A fails M7 in every round; B passes only from round 3 on (35.6 KB under the ceiling). The outcome holds on either criterion
alone: A fails M7 in every round, and M9. M9's failure is an "unmaintained" notice (no vulnerability), the kind
`ci/deny/docs.toml:50-55` ignores for crates upstream pulls in; an ignore for a dependency we would choose ourselves would be an
owner decision, and would not bring A back (M7).

## 6. Findings

| # | Fact | Evidence | Consequence |
|---|---|---|---|
| F19 | **B's Docs wasm delta is 221 KiB, not the 40-80 KB projected.** Most of it is serde code the step codec instantiates; the codec's shape moved it by 200 KB. | Section 5 table; `wasm/src/lib.rs` | A budget raise of about 221-244 KiB (measured + 10 %) is needed for WP6 (Docs headroom is 32,505 B, F18). WP2 picks the codec with size as a criterion (D9): externally tagged, model-shared deserializers, binary encoding measured in the browser. |
| F20 | yrs 0.28.2 depends on `smallstr` 0.3.1, unmaintained (RUSTSEC-2026-0215), no safe upgrade. | `cargo deny` on `p9-crdt`'s graph | Using yrs would need a policy exception or a fork. Not needed for B. |
| F21 | **The block-map mapping of PLAN 1.2 loses concurrent typing silently in A**: a join deletes the joined paragraph's `Y.Text` (its concurrent insertions with it); a split re-creates the tail (C5: the typing stays in the first paragraph). | C5, C6, C8, C14 (15-51 % of an offline typist's characters lost) | A flat per-story `Y.Text` with paragraph separators might avoid it; not tried (A is out on M7 and M9 regardless). |
| F22 | **Tracked-change attribution breaks under a concurrent reject-all for both candidates.** | C13 | The stable revision ids of PLAN 5.4 are required, not optional (WP2/WP8). |
| F23 | **The rebase needs inverses and mirror maps (ProseMirror's scheme), not a pairwise transform.** A pairwise (Jupiter-style) transform dropped or misplaced own steps after an earlier own step was dropped or changed: 438 rebased steps failed to apply in 96 sessions, text among them, silently. With inverses, mirrors (text, blocks, rows, columns, a cell of an own row and column, an own table) and two tie rules for joins: 8 failures in 96 sessions, all joins of two paragraphs that were no longer neighbours (no text). | `core/src/rebase.rs` `rebase_apply`; fuzz runs before/after | WP3's rebase is about 900 lines of spike code with 0 divergences on 10,000 sessions (and see F26); selective undo is still to build. |
| F24 | **A non-minimal alignment in the capture re-inserts text a user did not change** (patience diff), and a concurrent edit inside re-inserted text can be lost or doubled. | C14 with the patience alignment: one seed ended with 301 of 300 typed characters (a re-inserted copy), another with 6 lost of which 5 told; with the minimal Myers alignment (`capture.rs` `myers`) all 5 seeds keep exactly 300 | WP2 uses a minimal alignment for paragraph text. |
| F25 | B's server rejects stale submissions (85-124 of 738-791 per 10-minute room, 12-16 %); each costs one more round trip. | Real-time runs, `p9-server /dump` | Fine at 3 users; WP11 measures it under load. |
| F26 | **The 10,000-session run found two more B defects that 96-session runs had not**, both now fixed: a column insert detected from the first row only (equal neighbouring cells made the index ambiguous, so the inserted column carried another cell's text and a later keystroke in it failed: **one silently lost keystroke in 400 sessions**), and a delete of a split paragraph mapped to two deletes defined on different states (a block delete fell out of range: about 40 in 400 sessions, no text lost). First run: 3,431 rebased steps did not apply in 10,000 sessions; after the fixes: 35 in 400 sessions, all joins of two paragraphs that are no longer neighbours (a no-op, no text). | `capture.rs` `table`, `rebase.rs` `map_split`; `P9_DEBUG_FAIL` classification of 400 sessions before and after | Silent text loss is exactly what the fuzz must catch: WP3's CI job must count failed rebased steps by kind, not only divergence. |

### 6.1 M8: what each candidate would carry

Neither candidate needed an engine change in the spike: capture, apply, rebase and the Y binding all sit outside `upstream/`;
the editor's model is replaced through `Session`'s public fields. The product needs the same carried patches for both (PLAN 12):
the capture seam in `Session::run` (the before-model is already cloned there, `upstream/wordcraft/crates/engine/src/session.rs:1367-1369`),
namespaced ids at the "largest + 1" allocation sites (18 found by search; emulated here by `harness/src/editor.rs`
`remap_new_ids`), stable revision ids (C13), room-mode undo delegation, the web bridge and the remote-caret paint. A could
reuse the yrs undo manager for undo, but still needs the delegation seam. M8 is a tie.

## 7. What this changes in the PLAN 14 estimates (stream-days, low / likely / high)

| WP | Was | Now | Why |
|---|---|---|---|
| WP2 step layer | 8 (6/8/12) | **7 (5/7/10)** | Capture and apply exist and are exact on every exercised command (0 misses); left: the seam patch, namespaced ids at about 18 allocation sites, the codec chosen with size in mind (F19), the `docs-cli coedit-apply` entry. |
| WP3 rebase and selective undo | 5 (4/5/8) | **5 (4/5/7)** | The rebase exists and held on 10,000 sessions; selective undo not started; high end lower. |
| WP6 web | 6 (4/6/9) | **6.5 (4.5/6.5/9.5)** | +0.5 for the size work and the budget re-base with its STATUS line (F19). |
| WP8 comments and review | 4 (3/4/6) | **5.5 (4/5.5/8)** | Stable revision ids are required (C13, F22): a carried patch through the reader, writer, accept/reject and the runs' revision references. |
| Others | | unchanged | The spike server (about 150 lines) does not shorten WP4: persistence, fsync batching, limits and restart are its bulk. |
| **Docs scope total** | 55.5 (41-84.5) | **56.5 (41.5-85)** | |

## 8. Owner decisions

| # | Decision | Recommendation |
|---|---|---|
| P9-O12 | **Implementation go (WP2 onward) with B** (the P9-O1 second go) | **Go**: B is what the rule chose; it also scored 13 of 14 conflicts vs 5, and costs +2.8 % memory vs +200 %. |
| P9-O13 | **Docs wasm budget raise** for co-editing | **Accept about +221 KiB brotli (measured on the probe; re-measured in WP6 on the real Docs build, `delta_br_max` re-based to measured + 10 % with a STATUS line).** The alternative, keeping co-editing out of the Docs wasm (a lazily loaded second module only in a room), saves the bytes for single-user opens and costs about +2 days in WP6. |

## 9. Not measured or still unknown

- **M7 on the real Docs build**: measured on a probe crate (base vs base + candidate). The real delta may be smaller (more shared
  code) or larger (bridge and paint code, WP6). WP6 re-measures with `ci.sh sizes`.
- **Phones**: no real phone (B-10); no emulator run in the spike. Chromium on this desktop only.
- **Selective undo, stable revision ids, server persistence and restart, presence**: not built (WP3, WP2/WP8, WP4, WP7).
- **More than 3 users, capacity**: not measured (WP11).
- **Real documents**: the 108-page file and the small fixtures are synthetic; the HRM corpus is still not delivered.
- **S0 coverage**: 48 of 207 command ids were not exercised (section 4).
- **Which code each run used**: the first 10,000-session runs (`1f146224`) and the first three real-time runs per candidate used
  binaries from before F26's two fixes; the final 10,000-session runs and the real-time reruns use `6734450f` (F26 fixed). The
  suites, S0, M3-M6 and the Chromium bench ran on code between the two (the codec change of section 5 included, F26 not); F26
  changed neither the suites' results (re-run: B 13/14, A 5/14) nor sizes beyond noise (M7 re-measured on the final code).
- **Timings** were taken while other builds and runs shared the CPU: they are upper bounds.

## 10. Where the evidence is

`spikes/p9-coedit/` (code and `README.md`); run outputs on this PC under `E:/office-target/phase-9/`: `runs/` and `runs2/`
(`fuzz10k-{a,b}.txt`, first and final code), `rt/` and `rt2/` (`run-r*-{a,b}/check.txt`), `results/` (suites, M3, failure
classifications), `wasm/round1`, `round3`, `final` (sizes) and `wasm/chromium-bench-*.txt`.
