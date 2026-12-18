# Phase 9 gate review (WP12): Real-time co-editing (Docs)

Date 2026-12-18, branch `phase-9`, code head **`3b598ddb`** (later commits: this report and its STATUS line only). Prepared by the agent
for the owner's decision. Every `file:line` is on the `phase-9` commit that carries this file. Logs named `E:/office-target/...` are
outside the repo (synthetic fixtures only, no corpus, no HRM data). The Uzbek owner report is written separately. **The gate is not
declared passed here; only the owner can.**

Gate scope after the owner decisions of 2026-12-14 (`PLAN.md:605-619` P9-O1..O11, `PLAN.md:4-6` P9-O12/O13): **Docs only** (O2);
co-editing **only through the document server**, local mode and our APK stay single-user (O3); `strict` runs as fast with a warning
(O4); **no co-editing on protected documents** (O5); an unmergeable edit is dropped **with a notice showing its text** (O6); step log
kept, no UI (O7); no `changesurl`/`history` (O8); offline edits in memory only (O9); capacity measured on one node (O10); plain `ws://`
allowed (O11); server-ordered steps with rebase (B, chosen by the spike's rule, P9-O12); the co-edit code is a **separate lazily
loaded build**, the default Docs wasm budget is not raised (P9-O13).

**Verdict: the brief's exit criterion is met on the emulator, as in Phases 6 and 7.** "Three simultaneous users on web and mobile edit
one document for 10 minutes with scripted random edits, and every replica converges to the same final state" (`BRIEF.md:517-518`):
**three consecutive 10-minute runs** (seeds 1-3, 2026-12-18) with two desktop Chromium editors and Chrome on the Android emulator, each
with its own seeded random edit script through real input, its own shaped link and one 60 s cut, **converged in every check**: the three
replicas' model hashes, the server's headless apply of the whole room log (0 failed steps), the server's snapshot + tail, and five saved
files read back equal (`wp10.md:142-170`, `evidence/wp10/run-s{1,2,3}.json` `converged: true`, `problems: []`). The harness found two
real client bugs (F2, F3) that are fixed with spec tests. The security review found **no Critical or High**; 3 Medium and 2 Low fixed,
S7 (Medium) fixed on 2026-12-18 under the owner's delegation, **S8-S12 (Low) open** (section 2). CI on the final head is green (section 6; `queue` was red on a REGISTER category
check from the phase-6 QA rows and was fixed on `phase-6` and merged forward, 6139f6fd). Not proven: a real phone
(emulator on SwiftShader and an HDD), a real network (one machine, loopback, a shaping proxy), and the integrator Docker rehearsal with
two users (section 8).

---

## 1. Gate table

| # | Gate item / brief task (`PLAN.md:595-603`) | Evidence on this head | Verdict |
|---|---|---|---|
| G1 | **Three simultaneous users on web and mobile, 10 minutes, scripted random edits, every replica converges** (exit gate, `BRIEF.md:517-518`) | `ci/coedit/` harness (`wp10.md:11-29`): Alice and Bob = headless Chromium (Playwright), Android = Chrome 158 on AVD `HRM_Pixel_8` (CDP over adb, text/Enter/Backspace as Gboard key touches) (`wp10.md:41-45`, `:76-85`); 14 weighted actions incl. formatting, tables, comments, undo/redo (`wp10.md:56-74`); links 20/80/150 ms + jitter at 20/4/1 Mbit/s, cuts reset / blackhole / airplane mode of 60 s (`wp10.md:41-49`). Series 3: seeds 1-3 **converged**, 5,058 / 4,979 / 6,628 groups, headless apply 0 failed steps, 2-3 server snapshots each, 5 saved files equal, final file callback status 2 (`wp10.md:144-170`); recordings of all three screens (`wp10.md:209-234`) | **PASS** (mobile = emulator) |
| T1 | Spike: CRDT vs OT; conflicts on typing, formatting, tables; bandwidth; latency (`BRIEF.md:508-512`) | `spike-report.md`: B (server-ordered steps with rebase) chosen by the agreed rule; A (yrs) out on M7 (+346.7 KiB wasm > 256 KiB) and M9 (`cargo deny` red) (`spike-report.md:6`); M1 0 of 10,000 diverged for both; M2 B 13/14, A 5/14; M3, M4 (`spike-report.md:25-35`, `:44-59`) | PASS |
| T2 | Implementation in the document server: presence, cursors, conflict-free merging, offline edits merged on reconnect (`BRIEF.md:513-514`) | WP2-WP7: step layer, rebase, selective undo (`wp2-wp3.md`), rooms, live channel, log, callbacks (`server-protocol.md`), web bridge, remote carets with names, users strip, offline status, notices panel (`wp6-wp7.md:80-94`); C14 live 300 s offline, 142 groups, 38 of 38 words, 0 dropped (`E:/office-target/phase-9/p9ds-1218.log:509`); server restart re-converged in 2.97 s (`wp6-wp7.md:135`) | PASS |
| T3 | Comments and review under co-editing (`BRIEF.md:515`) | WP8: levels view/comment/review/edit enforced on steps, author and date stamped by the server, forged authors refused and audited; spec: comment, reply, resolve, reopen, delete under the anchor; tracked typing by two users, accept/reject by a third (`wp8.md:101-115`, `:117-129`) | **PASS, with a UI gap**: a comment-only or review-only session has no editing UI in the browser yet (server side complete, exercised by raw clients; `wp8.md:77-80`) |
| T4 | Integrator drop-in unchanged (owner 2026-11-24; `PLAN.md:603`) | Every spec and the WP10 runs go through the generic ONLYOFFICE-API host (`ci/web-smoke/generic-host/host.mjs`) against `hoshiya-serve`; callbacks 1/2/6 with `users`/`actions` (`server-protocol.md:77-105`); README rows for the co-edit env keys (`packaging/docserver/README.md:128`) | **PARTLY**: the WP5 done-check "generic-integrator **Docker** rehearsal re-run with two users" (`PLAN.md:481`) was **not run** (`STATUS.md:2628-2630`) |
| T5 | Protected documents and plugins under co-editing (O5; `PLAN.md:502-506`) | First editor holds the edit, later joiners view-only with the notice; uz-translit run during remote typing applies once on every replica (`wp9.md:61-71`) | PASS |
| T6 | Capacity measured on one node (O10) | WP11: knee, memory, 2-hour soak with 4 kills, nothing lost (`wp11.md:38-136`, `:170-212`); sizing in `packaging/docserver/README.md` | PASS (section 4) |
| T7 | Size rule (P9-O13) | default Docs wasm 10,002,562 of 10,002,720; co-edit build 10,298,632 of its own row 10,346,784 (`E:/office-target/phase-9/ci/20261218-111536/sizes.log`) | PASS; default Docs headroom **158 B** (decision 6) |

## 2. Adversarial security review (WP12)

Scope and method: `wp12-security.md:10-22`. Attacker = a holder of a valid session token at any level or none, with a modified client
that sends any frame. Read: `services/docserver/src/coedit/{live,mod,room}.rs`, `api.rs`, `tokens.rs`, `history.rs`, `static/coedit.js`;
`docs-coedit/src/{policy,apply,step,cli,lib}.rs`; `docs-coedit-web/src/{proto,link}.rs`. Earlier rounds on the same code are not
repeated there (summary below).

### Findings of the WP12 review

| # | Sev. | Finding (one line) | Status | Test |
|---|---|---|---|---|
| S1 | - | 18 hostile but admitted groups (commenter, reviewer, editor) do not crash a replica: apply, .docx write and reopen, snapshot, layout | no finding | `docs-coedit/tests/hostile.rs` (`wp12-security.md:32`) |
| S2 | Medium | An edit session could forge any revision author through `docSet revisions` | **fixed** (`policy.rs:258`, every record stamped like a `revSet`) | `policy::tests::the_whole_revision_list_is_stamped_like_a_rev_set` (`:33`) |
| S3 | Low | A live socket outlived its token by up to 15 min (measured 900.6 s for a token with 8 s left) | **fixed** (ends at the token's `exp`) | `tests/coedit.rs::a_live_socket_ends_when_its_token_does` (`:34`) |
| S4 | Medium | A member's queue was bounded in messages only (about 1 GiB per slow long-poll reader) | **fixed** (also bounded in bytes) | `room::tests::a_queue_is_bounded_in_bytes_and_viewers_leave_places_for_editors` (`:35`) |
| S5 | Medium | Viewers could fill `coedit_max_users` and lock editors out | **fixed** (non-editors take at most 3/4 of the places) | same room test (`:36`) |
| S6 | Low | A repeated `hello` rewrote the session file under the one sessions lock | **partly fixed** (file written only on change; audit line and `joined` stay) | `tests/coedit.rs` (`:37`) |
| S7 | Medium | With the engine tool, a client's bytes could still become the room's final file (skipping the step check and stamping) | **fixed 2026-12-18** (owner: "pick the best solution", delegated): with `coedit_cli` only a server-made file is final; else deferred, copies kept, never promoted; forced save the server cannot build = 409; after `FINAL_TRIES` = 12 (`coedit/mod.rs:30`) status 3 without a url (`wp12-security.md:86-136`) | `with_the_engine_tool_failing_no_client_copy_becomes_the_final_file`, `an_engine_tool_that_never_makes_the_final_file_ends_in_status_3`, `a_comment_only_room_deferred_at_its_close_is_finished_by_the_idle_close`: passed in the post-merge `docserver` job (`E:/office-target/phase-9/p9gate-ci2.log:184-215`) |
| S8 | Low | Attribution the server cannot check without a model (slot-0 records, a run mark naming another member's revision) | **open**, documented | none (`:39`) |
| S9 | Low | The room's protection check differs from the engine's (settings part by name, `enforcement` values) | **open** | none (`:40`) |
| S10 | Low | History restore ignores the room (co-editors never see it; the final file overwrites it) | **open** | none (`:41`) |
| S11 | Low | Callback amplification: every reconnect sends status 1 twice through an unbounded queue | **open** | none (`:42`) |
| S12 | Low | No revocation of a live session (up to the config token's `exp`, at most 12 h) | **open**, documented | none (`:43`) |
| S13 | Info | Peers' host user ids reach every member; a `notice` step is a social-engineering channel for an editor | accepted, documented | none (`:44`) |

Checked and found sound (`wp12-security.md:46-54`): cross-room and cross-provider joins (room id from the signed config, token bound to
`sid`, provider and user), `Origin` = `Host` and no token in the URL, frame caps before parsing, rate limit before decode, replay
(`cseq` at or below the slot's last acknowledged, never logged again), closed sessions never rejoin, viewers and later joiners of a
protected document cannot save or close a copy into the room, room files sealed at rest, presence capped and never logged.

Residual outside S7's scope (`wp12-security.md:133-136`): an edit session whose room folder is unreadable or missing falls back to the
ordinary idle close, which promotes its recovery copy; only damage to the data folder gets there.

F5/F15 (history sharing, `wp12-security.md:56-64`): the Phase 5 argument now holds for concurrent Docs co-editors of one key only; F5
stays as the Phase 5 gate left it.

Not covered (`wp12-security.md:66-73`): the egui UI painting a hostile model; S1 on the wasm build; a load test of S4-S6 against a running
server; `wss://` and a proxy path.

### Earlier review rounds in Phase 9 (all fixed unless said)

| Round | Findings | Where recorded |
|---|---|---|
| p9-engine, round 1 (2026-12-15) | C1, H1-H4, M1-M4 (M4 in part: +19,245 -> +8,810 B in the default Docs wasm), 8 Lows | `wp2-wp3.md:171-203` |
| p9-engine, round 2 (2026-12-15) | N1-N9 (N5 moot) | `wp2-wp3.md:205-231` |
| p9-server (WP4/WP5) | C1, H1-H5, M1-M11 | merge message `bb59a971` only (no per-finding write-up) |
| p9-web independent review (2026-12-15/16) | H1, H2, M1-M8, Lows; round 3 server-side caret fix | `wp6-wp7.md:208-269` |
| p9-sec, WP8/WP9 (2026-12-16) | H1, M1-M4, L1-L4 fixed; L5 partly (resend ack after compaction carries no stamped steps; `dateUtc` of an edited imported comment); L6, L7 documented | `wp8.md:134-151` |

## 3. Work packages WP0-WP14

| WP | Status | Evidence |
|---|---|---|
| WP0 kick-off | done 2026-12-14 (F15 wording) | `STATUS.md:2579-2580` |
| WP1 spike | done 2026-12-14; B chosen by the rule | `spike-report.md`; `spikes/p9-coedit` |
| WP2 step layer `docs-coedit` | done; patches wordcraft/0170-0174 (`coedit` category); review rounds 1-2 | `wp2-wp3.md`, `steps.md`; merge `48a5dead` |
| WP3 rebase and selective undo | done; C1-C14 pass, 10,000-session fuzz | `wp2-wp3.md:58-104` |
| WP4 rooms and live channel | done; review C1, H1-H5, M1-M11 | `server-protocol.md`; merge `bb59a971` |
| WP5 saves and ONLYOFFICE contract | done; **Docker rehearsal with two users not run**; final-file rules hardened by WP11 (`p9-cap`) and S7 | `server-protocol.md:77-105`, `STATUS.md:2619-2630` |
| WP6 web transport, bridge, presence | done; co-edit build `/docs-coedit/` + `coedit.js`; wordcraft/0175; default Docs wasm byte-identical | `wp6-wp7.md`; merge `e1b1df7d` |
| WP7 offline and reconnect | done; C14 live, restart | `wp6-wp7.md:128-143` |
| WP8 comments and review | done; p9-sec fixes; browser UI for comment/review-only sessions open | `wp8.md`; merges `8215e775`, `235ce2c7` |
| WP9 protected documents, plugins | done | `wp9.md`; merge `20275f1b` |
| WP10 gate harness | done; F2, F3 fixed; three runs converged | `wp10.md`; merge `c3622f3f` |
| WP11 capacity and soak | done; follow-up fixes `p9-cap`; default fsync 10 ms (owner 2026-12-16) | `wp11.md`; merges `fbea1f9f`, `3dd3fa8f` |
| WP12 review, CI, report | review `wp12-security.md` (merge `013cda5a`), S7 (merge `02097b49`), CI section 6, this file | |
| WP13 Sheets co-editing | **not started** (P9-O2: after the Docs gate) | `PLAN.md:527-530` |
| WP14 Slides co-editing | **not started** (P9-O2) | `PLAN.md:532-535` |

## 4. Measurements

**Gate runs** (series 3, 2026-12-18, `wp10.md:144-170`):

| | seed 1 | seed 2 | seed 3 |
|---|---|---|---|
| groups in the room log (head) | 5,058 (5,058) | 4,979 (4,979) | 6,628 (6,628) |
| groups per client A / B / Android | 2,528 / 2,116 / 414 | 1,622 / 2,910 / 447 | 2,873 / 3,081 / 674 |
| headless apply: steps, failed | 6,174, 0 | 6,040, 0 | 8,298, 0 |
| final text chars / tables / comments | 3,394 / 19 / 64 | 1,720 / 6 / 70 | 4,161 / 11 / 54 |
| rejects A / B / Android | 204 / 2,387 / 161 | 153 / 1,832 / 2,441 | 310 / 3,274 / 2,440 |
| drops told (C6) A / B / Android | 0 / 2 / 1 | 97 / 0 / 0 | 0 / 0 / 76 |
| Android airplane cut: back after | 34,907 ms | 18,363 ms | 23,506 ms |
| quiet after editing stopped | 16,883 ms | 95 ms | 32,304 ms |

Two earlier series found F2 and F3 (series 1 run 2 did **not** converge: F3) and four harness problems (`wp10.md:177-188`).

**Engine** (`wp2-wp3.md`): capture over 382 mutating command ids, 11,460 runs, 5,419 changed the model, all reproduced, 0 misses
(`:50-56`); C1-C13 pass in both orders, C14 on 5 seeds (`:60-66`); **10,000-session fuzz at `4826640b`: 0 diverged, 0 lost silently of
2,942,351 traced characters, 0 capture misses, 503 rebased steps not applied (488 joins)** (`:93-96`). On this head the `coedit` job's
200-session fuzz (seed 2026): diverged 0, lost silently 0, 120,000 edits, 111,000 groups, 7 failed rebased steps, all `join (from join)`,
none with text, 0 capture misses (`E:/office-target/phase-9/coedit-job-1218.log:414-415`). Word 16 opened, saved and reopened a
document with namespaced comment, revision and list ids (`wp2-wp3.md:106-112`).

**Latency.** Spike, 108-page file in Chromium: capture p95 0.26 ms, remote keystroke applied p95 0.11 ms (0 pending) / 0.25 ms (5
pending) (`spike-report.md:30`). Product, two tabs, keystroke to the other tab's model (through the test seam, SwiftShader, loopback;
upper bound): p50 251-389 ms, p95 397-590 ms in quiet runs (`wp6-wp7.md:117-126`); on this head p50 334 ms, p95 475 ms (n 20,
`E:/office-target/phase-9/coedit-cli-1218.log`, "latency" line). Not measured: paint latency on a GPU, a phone, a real network.

**Bandwidth** (spike, B): message p50 156 B, p95 827 B (JSON); per client per 10 minutes up 56-141 KB, down 103-130 KB;
permessage-deflate -87 % (`spike-report.md:29`).

**Capacity** (one node, 4 server threads, C: SSD; `wp11.md`):

| | Result |
|---|---|
| One room, 1 group/s per typist | knee (p95 ack 200 ms) at 3-4 typists with fsync 50 ms; beyond 20 typists at 10 ms (p95 33 ms) (`wp11.md:40-52`); **default now 10 ms** (owner 2026-12-16, `wp11.md:142-143`) |
| Many rooms, 2 editors each | knee 300-400 rooms, about 510 groups/s at 10 ms (`wp11.md:66-67`); after the `p9-cap` fixes 400 rooms p95 32 / 34 / 39 ms in 3 runs, no client out of step with the server log (`wp11.md:199`) |
| Memory | 9 MB + about 0.2 MB per connected editor + about 0.04 MB per room (45 KB document) (`wp11.md:89`) |
| Soak, 2 hours, 50 rooms x 2, 4 process kills | 723,170 groups acknowledged = in the logs, every client's map identical to the server log, p95 121.4 ms, RSS flat 43-69 MB (`wp11.md:117-127`) |
| 50 rooms closing at once | final files at the head 20 of 50 before, **50 of 50** after (`wp11.md:182-185`) |
| HDD data directory | 25 rooms collapse; unsupported (`wp11.md:101-109`) |
| Open | the joining herd: every session write is synced under one lock, about 40 a second under load (`wp11.md:164-168`) |

**Sizes** (brotli, `ci.sh sizes` on this head, `E:/office-target/phase-9/ci/20261218-111536/sizes.log`):

| Row | Measured | Budget | Headroom |
|---|---|---|---|
| docs (default, single-user) | 10,002,562 | 10,002,720 | **158** |
| docs+co (co-edit build, fetched only for a room) | 10,298,632 | 10,346,784 | 48,152 |
| shell | 69,875 | 81,920 | 12,045 |
| plugins | 15,714 | 16,384 | 670 |
| sheets / slides / pdf (dists in the phase-9 target, not rebuilt for this run) | 5,096,374 / 9,665,771 / 9,576,676 | 5,146,995 / 9,688,057 / 9,599,462 | 50,621 / 22,286 / 22,786 |

No co-edit code is in the default Docs wasm (P9-O13). Its growth over phase-7 is +81,771 B of pre-optimisation code, about +4.6 KB
brotli, from the ungated parts of wordcraft/0170-0174 shifting LLVM's inlining (`STATUS.md:7`). The co-edit build costs about
+302 KB over the default one for a room member only (`wp6-wp7.md:109-112`); `coedit.js` 4,979 B brotli, loaded only for a room
(`wp6-wp7.md:113`).

## 5. Phase 8 loss-rate trend

Re-measured 2026-12-18 with the nightly `fidelity-directions` job on `phase-9` (`ci.sh --run p9-fid-1218 fidelity-directions`, job
**ok**, `E:/office-target/phase-9/ci/p9-fid-1218/`), same synthetic fixtures and method as the 2026-12-12 run in `fidelity-trend.md`
(Office references reused from that run: `fidelity-run` 237 s against 6,471 s). Per-case results are now kept in the repo:
`docs/phase9/evidence/fidelity-1218/cases.csv` (119 rows), so the next trend compares case by case.

| Run | Directions / cases | ok / warn / failed / no result | **Silent losses (ratchet)** | Page count matches Office (all / Docs) |
|---|---|---|---|---|
| 2026-10-22 Phase 3 close-out | 90 / 117 | 35 / 73 / 3 / 6 | 4 | 45 / 70, 24 / 43 |
| 2026-12-12 Phase 9 plan | 91 / 119 | 36 / 72 / 3 / 8 | 5 (1 new: `pdf.pdf2docx p2d_widths.pdf tables`) | 53 / 70, 32 / 43 |
| **2026-12-18 Phase 9 gate** | 91 / 119 | 35 / 73 / 3 / 8 | **4 (0 new, the PDF table back: pdfcraft/0002 and the `pdf_table_missing` guard)** | 53 / 70, 32 / 43 |

- **Every case has the same status as on 2026-12-12** (the `[craft]` lines of the two job logs), except `pdf.pdf2docx p2d_widths.pdf`:
  `ok` with the table silently lost then, `warn` now (the table is kept or the loss is told). `tables-golden` ok (3 known gaps as before).
- **Loss rate and word similarity: not comparable with the 12-12 table.** The 12-12 per-case data was not kept, and the counts it reported
  (Docs 38 cases with loss, `text` 15, median word similarity 0.876) come from a script that is not in the repo. Counted from today's
  per-case data (any `losses` entry; median of `word_sim` over the cases that have one): **51 / 119 cases with a measured loss (42.9 %)**,
  Docs 40 / 67 (59.7 %), Sheets 11 / 27 (40.7 %), Slides 0 / 9, PDF 0 / 16; median word similarity all 0.836, Docs 0.832, Sheets 0.567,
  Slides 1.0, PDF 0.934; loss features: text 25, headers/footers 21, comments 17, footnotes 17, pagination 14, Cyrillic 12, merged cells 12,
  images 9, revisions 6, tables 6, formulas 5, sheets 2. Every feature count equals the 12-12 list except `text` (25 against 15).
  **That difference is not an output change:** no export code changed since 2026-12-03 except wordcraft/0172-0173 (co-editing ids, the
  `coedit-apply` command), the case statuses are unchanged, and `hrm_order.docx` -> txt/odt with the 2026-12-03 phase-7 `docs-cli` and the
  phase-9 one give the same files (318 words, no header text, no header/footer in `styles.xml`).
- **The ten extra `text` cases are a real gap, counted now:** exports of documents with a header and footer to txt/html/odt/rtf leave out
  the header and footer text that Word writes (`hrm`, `sinov`, `test`, "page N of M"): the Word reference holds 333 words, ours 318.
  Phase 8 item (headers/footers in the flat exports).
- **Not measured:** the HRM corpus (`corpus/` still not delivered); LibreOffice and x2t reference columns (not running).

## 6. Full CI on the final head

Logs under `E:/office-target/phase-9/` (`p9ds-1218.log`, `coedit-cli-1218.log`, `coedit-job-1218.log`, `p9gate-ci.log`, `p9gate-ci2.log`,
`p9gate-ci3.log`; run directories `ci/20261218-*`). The gate list ran on 2026-12-18 in parts: E: fell to 9 GB free during the first run,
it was stopped, the owner approved a broad build-cache cleanup, and the jobs then ran one by one. Commits after a job that could affect
it were followed by a re-run of that job.

| Job | Result | Head | Notes |
|---|---|---|---|
| docserver (before S7) | ok | c3622f3f | `p9ds-1218.log`: clippy, Rust tests, Playwright docserver 41 passed (`:462`), bridges, co-edit spec 14 passed + 1 skipped (`:526-530`: the F3 test needs `DOCS_CLI`, which `ci.sh` did not pass; fixed in `2db8b8f2`) |
| co-edit spec with `DOCS_CLI` | ok | c3622f3f | **15 of 15** incl. the WP10 F2/F3 tests (`coedit-cli-1218.log`) |
| coedit | ok | 2db8b8f2 | unit, codec, suite, s0, review, docs-coedit-web 15 (`coedit-job-1218.log:202-403`); fuzz 200 sessions (section 4) |
| queue | ok after a fix | 70a52dcc | first red: `cargo xt register check` failed with `REGISTER.md:153: unknown category 'ui'` (`p9gate-ci.log:24`): five rows from the phase-6 QA patches carried categories the checker does not know (`ui`: wordcraft/0205, pdfcraft/0141-0143; `privacy`: pdfcraft/0140; `xtask/src/main.rs:61-64`). Re-filed as `mobile` and `ci-fix` on `phase-6` (6139f6fd), merged 6 -> 7 -> 9; register check phase-6 284/284, phase-7 307/307, phase-9 314/314; `ci.sh queue` on 70a52dcc ok (verify-queue all, register check, quarantine 38 entries) |
| lint | ok | 2db8b8f2 | upstream clippy warnings all baselined |
| gen-check | ok | 2db8b8f2 | gen-domain, plugin commands, lockdiff x4 |
| deny | ok | 2db8b8f2 | root and domains (the services graph is checked in `convert`) |
| i18n, notices | ok | 2db8b8f2 | |
| test-ours | ok after a fix | 46219897 | first red (`p9gate-ci.log:1425-1487`): docs domain failed twice, fixed in `46219897` (section 7). After: root 373 passed (`p9gate-ci.log:1192`), docs 196 passed / 3 skipped, docs-coedit + cli + coedit-web 83 passed / 2 skipped (`p9gate-ci2.log:47`, `:78`), sheets 68, slides 58, pdf 74 (`p9gate-ci.log:1796`, `:2192`, `:2782`) |
| docserver (after S7) | ok but one load flake | 02097b49 | with `DOCS_CLI`: clippy clean, `cargo test -p docserver` ok incl. the 3 S7 tests (`p9gate-ci2.log:184-215`), bridges 25 / 56 / 38 / 40, co-edit spec 15 of 15 (`:638`); docserver spec 40 passed, 1 failed, 1 skipped (`:568-571`): "plugins in the wrapper (Sheets and Slides)" timed out on its 90 s poll under load and passed alone (1.1 min, re-run by hand); same code as phase-7 |
| test wordcraft | ok | 02097b49 | 3,532 passed, 6 skipped; the 3 quarantined fail as listed (`p9gate-ci3.log:385-408`) |
| check docs, bind, plugins, shell | ok | 02097b49 | `p9gate-ci3.log:1497`, `:2028`, `:3499`, `:3864` (plugins-host 17, bridge-plugins 17, bridge-plugins-apps 12; suite-serve 23, Playwright shell 43, templates 5) |
| convert | ok after a fix | 02097b49, a22405f5 | clippy and nextest 444 passed (`p9gate-ci3.log:3714`); `cargo deny` red: `wordcraft-doc` (now in the services graph through docs-coedit) is a public crate with a path dependency (`ci/20261218-104752/convert.log:372-404`); fixed by carried patch **wordcraft/0936** `publish = false` (`a22405f5`); cargo-deny services and services-linux then ok, verify-queue wordcraft ok (re-run by hand) |
| sizes | ok | a22405f5 | section 4 |
| brand | ok after a fix | 3b598ddb | brand-grep hit the build-generated, git-ignored `domains/docs/apps/docs-web/index-coedit.html` (`p9gate-ci3.log:3882-3887`); fixed in `xtask/src/brand.rs` (`3b598ddb`); brand-grep re-run on 3b598ddb: 0 hits; brand-scan-bin 0 leaks (`p9gate-ci.log:1013`); xtask clippy `-D warnings` clean and `cargo test -p xtask` 67 passed on 3b598ddb (by hand) |
| web-smoke, actionlint | ok | a22405f5 | `p9gate-ci3.log:3917`, `:3924` |

**Not run, with the reason:**
- `test gridcraft`, `test deckcraft`, `test pdfcraft`, `check`/`build` sheets, slides, pdf: their code is identical to `phase-7`, which
  passed CI at its publish (`6766d1d8`); a fresh gridcraft test target needs 50-80 GB of E:.
- `convert-e2e`, `translit-npm`, `translit-preserve`: no change to those surfaces since `phase-7`.
- The nightly `fidelity-directions`: running now (section 5).

## 7. Fixed on the way (not security-review findings)

| What | Cause | Fix |
|---|---|---|
| WP10 F2: the answer watchdog dropped a fresh socket after a long cut | it timed from the last ack before the cut (`wp10.md:195`) | `77be9feb`: the welcome restarts the clock; spec test |
| WP10 F3: a long-poll member refused `resync` at its hello asked again for ever (series 1 run 2 did not converge) | `pollHello` took the 409 for a network failure; `editor.js` dropped the `reason` (`wp10.md:196`) | `245d1b7e`; spec test (needs `DOCS_CLI`) |
| `ci.sh docserver` skipped the F3 test | the job did not pass `DOCS_CLI` to the co-edit spec | `2db8b8f2` |
| test-ours: docs domain compile error | the `docs-diff` golden test still built a `Vec<Revision>` (the `Revisions` wrapper of wordcraft/0172) | `46219897` |
| test-ours: docs-coedit test list broken | the `harness = false` fuzz binary ran when nextest listed the tests | `46219897` (`docs-coedit/tests/fuzz.rs` lists nothing) |
| convert: `cargo deny` bans | `wordcraft-doc` is now in the services graph and is a publishable crate with a path dependency | carried patch wordcraft/0936 `publish = false` (`a22405f5`) |
| brand-grep: 2 hits | the git-ignored `index-coedit.html` rendered by `build.sh` was scanned | `xtask/src/brand.rs` skips it like `index.html` (`3b598ddb`) |

## 8. What failed, and what is still unknown

- **`queue` was red** (five REGISTER rows with unknown categories, from the phase-6 QA patches): fixed on `phase-6` and merged forward
  (section 6).
- **Not a phone.** The mobile leg is Chrome on the `HRM_Pixel_8` emulator (SwiftShader, a 4-core guest, the AVD on an HDD); its numbers
  are not phone numbers. Only text, Enter and Backspace went through Gboard; shortcuts and caret placement went over CDP
  (`wp10.md:238-241`). Phase 6 WP14 (the phone) is still open.
- **One machine, loopback.** All clients, the server and the host share this PC; the shaping is a proxy's (no loss, reordering or MTU
  effects) (`wp10.md:242-243`). The desktop editors drew on the GPU in the gate runs; CI draws with SwiftShader (`wp10.md:244-245`).
- **Open WP10 behaviours** (`wp10.md:197-204`): **F3b** the long-poll fallback triggers on a network change and keeps a phone on the
  long poll for the rest of the session (works, latency not measured); **F7** slow links are rejected a lot under rule B (Bob 1,832-3,274
  rejects per run), starvation neither reproduced nor excluded; **F10** after a 60 s cut up to 86 keystroke groups (Alice, seed 2) and 76
  (phone, seed 3) were dropped and told, not analysed one by one; **F8** the headless file does not count `core.revision` (cosmetic).
- **Harness changes after series 3** (F13 quiet held twice, the report path, the dropped network-switch count) were not re-run as a
  gate series (`wp10.md:207`).
- **Security Lows S8-S12 open**; p9-sec L5 partly open (section 2).
- **Comment-only and review-only sessions have no browser editing UI**; a review session cannot delete anything, its own tracked
  insertion included (`wp8.md:77-83`).
- **The integrator Docker rehearsal with two users** (WP5 done-check, `PLAN.md:481`) was never run; Docker was not running during WP4/WP5
  (`STATUS.md:2628-2630`).
- **Docs default wasm headroom 158 B** (section 4): a phase-4..7 change that fits its own budget can exceed phase-9's by up to about
  4.6 KB when merged forward (`STATUS.md:7`).
- **The co-edit build is 4-7 times the plan's projection** (+301,578 B at WP6 against 40-80 KB projected; `wp6-wp7.md:109`, `:199`); a
  size pass on `docs-coedit` was proposed as a later item.
- **The fuzz is not bit-reproducible** run to run (two 200-session runs differ by a few groups; correctness counts stay 0;
  `wp2-wp3.md:98-100`). Not investigated.
- **Undo/redo in a room** is exercised natively and in the WP10 script, not in a dedicated browser spec (`wp6-wp7.md:182`).
- **Sheets and Slides** have no co-editing (P9-O2); their sessions keep the single-user rules, and the F5 history argument does not
  hold for them (`wp12-security.md:59-63`).

## 9. Decisions for the owner

| # | Decision | Recommendation |
|---|---|---|
| 1 | **The Phase 9 gate ("go")**, Docs scope | **Go**: three consecutive 10-minute three-user runs converged on web and the Android emulator (section 1), no Critical or High finding is open, every Medium is fixed with a test, and CI is green (section 6). Not a phone, as Phase 6 and 7 |
| 2 | **What comes next: Phase 10 (release and operations) or Sheets co-editing (WP13, +8 d likely, `PLAN.md:527-530`) first** | **Phase 10 next**, as the brief orders it and as priority fidelity -> mobile -> co-editing implies; WP13/WP14 after v1, or earlier only if an integrator asks for Sheets co-editing |
| 3 | **Phase 9 follow-ups before the Phase 10 security review**: S9 (protection check as the engine's), S10 (refuse history restore while a room is live), S11 (coalesce status 1), F3b (ignore socket failures just after `online`), the comment/review-only editing UI (needs strings in four catalogs) | **Do them as Phase 9 follow-ups on `phase-9`** (small, each with a test), so the Phase 10 whole-system review starts from no known co-edit item; **S8 and S12 stay documented** (S8 needs a server-side model; S12: hosts that need revocation sign configs with a short `exp`) |
| 4 | **Accept for v1 the measured co-editing behaviours**: F10 (a long offline period can cost a user a sentence, told in the notices panel, never silent; O6), F7 (many rejects on slow links under rule B, nothing lost), F8 (`core.revision` not counted in the room's final file) | **Accept**; analyse the seed-2 drop of 86 groups one by one as a follow-up to confirm each is the designed C6 case |
| 5 | **A real-phone run of the WP10 harness** when the mid-range phone arrives | **Yes, one 10-minute series then** (the harness takes `AVD_SERIAL`; `wp10.md:23-27`), together with Phase 6 WP14; not a condition of this gate |
| 6 | **The default Docs wasm budget** (P9-O13: not raised; headroom 158 B) | **Allow one measured budget step of up to about 4.6 KB** (the attributed phase-9 growth, `STATUS.md:7`), with its STATUS line, when the next forward merge needs it; gating the behaviour-neutral id changes behind the feature would split revision handling into two code paths in about eight upstream files (`wp2-wp3.md:142-145`) |
| 7 | **Next phase** | Section 10 |

## 10. Proposal for the next phase

The brief (`BRIEF.md:522-539`) puts **Phase 10, release and operations** after Phase 9: signed desktop installers, Android APK/AAB and
an iOS build, Docker images for the document server, the converter and the PDF sidecar, static web assets with correct headers, ops
documentation (install, upgrade, backup, monitoring), the user guide in Uzbek with screenshots, a security review of the whole system
with its findings fixed, release notes and a versioning policy. Exit gate: **a fresh install from the docs works on a clean server, and
the security review has no open high-severity finding** (`BRIEF.md:538-539`). The owner's Phase 10 decision is **release channels and
signing identities** (`BRIEF.md:576`). Proposal:

1. **Plan first** (`docs/phase10/PLAN.md`), the owner's go before code, as for every phase. Say plainly in it that the **iOS build is
   blocked** on this PC (no macOS) and deferred (Phase 6 decision).
2. **Fold the open integration checks into the Phase 10 gate:** the generic-integrator Docker rehearsal with two co-editing users
   (the WP5 item never run) is exactly the "fresh install from the docs on a clean server" shape.
3. **Signing identities** are carry-overs to decide then: the first-party plugin key (owner, offline; not received), the APK release
   key (not provided), the MSI.
4. **Phase 8 continuous:** the loss-rate trend of section 5; Phase 9 follow-ups of decision 3 on `phase-9`; the Phase 6 WP14 phone
   measurements and the WP10 phone series when the phone arrives.

## 11. Close-out (owner "Go", 2026-12-18)

- **The owner gave the Phase 9 gate "Go" in advance** on 2026-12-18 ("go, oldindan"), while the gate CI was finishing, on the condition
  (stated back to the owner) that nothing serious came out of the CI or the fidelity run. Nothing did: CI is green on the final head after
  the fixes of section 6 (`queue` REGISTER categories, wordcraft/0936 for `cargo deny`, the `brand-grep` rule for `index-coedit.html`, the
  two docs test fixes), and the fidelity ratchet is back at 4 silent losses (section 5). **Phase 9 is closed for the Docs scope.**
- **Decisions 2-6 of section 9: owner "Ha, hammasi tavsiya bo'yicha" (2026-12-18), every recommendation.** Phase 10 next (Sheets
  co-editing WP13/WP14 after v1); before it, the follow-ups S9, S10, S11, F3b and the comment/review-only editing UI on `phase-9`
  (S8 and S12 stay documented); F10, F7 and F8 accepted for v1, with the seed-2 drop of 86 groups analysed as a follow-up; one WP10
  series on the real phone when it arrives; one measured Docs budget step of up to about 4.6 KB allowed when a forward merge needs it.
- **Publishing:** the owner OK'd publishing `phase-9` (2026-12-18) by the usual sanitizing procedure, with `main` moved forward by the
  main-merge procedure.
