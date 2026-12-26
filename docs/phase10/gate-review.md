# Phase 10 gate review (WP12): Release and operations

Date 2026-12-26, branch `phase-10`, every release file built from **`4032eeff`** (later commits: the re-vendoring rule of the two image build
scripts, more evidence in one test's error, documents). Prepared by the agent. Evidence: `docs/phase10/wp7-evidence.md` (E10-E15 below are its sections),
`docs/phase10/security-review.md` (SR). Logs under `E:/office-target/tmp/rc100*/` are outside the repo (synthetic files only).

**Who decides.** The gate and the release are the owner's. On 2026-12-26, told that only these two were left for them, the owner answered that the agent
should take the best option there too and continue. Every decision taken under that is in section 8 with its reason. The owner has not reviewed this report.

**Verdict: met, on virtual machines.** "A fresh install from the docs works on a clean server, and the security review has no open high-severity findings"
(`BRIEF.md`, Phase 10). The install ran on a new Ubuntu machine from the published guide only; **that machine is virtual and on the development PC, which
P10-O9 calls weaker than a separate server.** No High is open; **one of the three (C1) is "fixed, unverified"**: its hostile cases were never run.

## 1. Gate table

| # | Item | Evidence | Verdict |
|---|---|---|---|
| G1 | **Fresh install from the docs on a clean server** | E15: Ubuntu 24.04 with Docker on an empty disk; document server on http and https, converter; open, edit, save, reopen, download for docx, xlsx, pptx, pdf, view-only and two people in one docx, 9 of 9 on each scheme; backup and restore; upgrade; power cut | **PASS, weaker form** (virtual, loopback) |
| G2 | **No open High in the security review** | SR section 1: Critical 0; High 3, all fixed and merged; Medium 12, all fixed; advisories 4, all fixed | **PASS, C1 unverified** (section 2) |
| T1 | Desktop installer | MSI 1.0.0: `msi-test.ps1` 0 failed checks on a clean Windows 11 VM; upgrade from 0.7.0 and 0.9.3, way back to 0.7.0 (E15). Windows 10: 0.9.2 only (E13) | PASS; **unsigned** (P10-O3) |
| T1 | Android APK | release key, version code 2; view, send, read-only, picker on an emulator; two of the four needed a repeat (E15) | PASS on an emulator |
| T1 | iOS | no Mac; deferred by Phase 6 O3 | not done |
| T1 | Docker images | docserver 733 MB, converter 355 MB; 0 High or Critical with a fix (Trivy). PDF sidecar: a recipe, not an image (P10-O7) | PASS |
| T1 | Static assets and headers | `ci/release/headers.mjs --expect-gzip` on http and https against the clean server | PASS |
| T2 | Ops documentation: install, upgrade, backup, monitoring | `docs/ops/`; the install, upgrade and backup commands were the ones run in G1 | PASS |
| T3 | User guide in Uzbek with screenshots | `docs/guide/uz-Latn`, `uz-Cyrl`; reviewed by the agent, not by the owner | PASS |
| T4 | Security review, findings fixed | SR; Lows: 23 fixed, 24 documented with a reason (P10-O10) | PASS |
| T5 | Release notes, versioning policy | `docs/release/1.0.0.md`, `RELEASING.md` | PASS |

## 2. Security: what "no open High" does and does not say

- **B1** (quadratic RTF header scan) and **U1** (WOFF font that expands without limit): fixed, each with a test.
- **C1** (the installer, running as SYSTEM, could follow a junction a normal user planted under `ProgramData\Hoshiya`): rewritten; tested without administrator
  rights; ordinary install, repair, upgrade and uninstall pass on clean machines and leave the folder with the intended owner and rights. The ten hostile
  cases were **not run** (owner, 2026-12-25: skip). It concerns PCs where an untrusted person can sign in before the first install; the release notes say what to do.
- Residuals of fixed Mediums: scripts a user enables in a hostile PDF can use all memory of that viewer; two flooding co-edit rooms can hold both engine slots.
- The Linux memory limits were tested with a stand-in tool, not with real hostile files. The optional sidecars were not scanned.

## 3. Work packages

| WP | State |
|---|---|
| WP0-WP3 kick-off, versioning, images, headers | done |
| WP4 Windows installer | done, unsigned; a domain PC not run |
| WP5 Android | done; keys made by the agent on the owner's PC, not offline as P10-O4/O5 said |
| WP6 iOS | not done (no Mac) |
| WP7, WP8 operator guide, user guide | done |
| WP9, WP10 security review and fixes | done |
| WP11 notes, README, notices | done |
| WP12 gate | this report |
| Phase 9 follow-up: the 86 groups dropped in seed 2 | **not done**; the behaviour is in the known limitations |

## 4. Measurements

| | Result |
|---|---|
| Web sizes, brotli (budget) | Docs 10,004,945 (10,007,328, **2,383 left**); co-edit build 10,317,118 (10,346,784); Sheets 5,099,291 (5,146,995); Slides 9,667,697 (9,688,057); PDF 9,185,911 (9,599,462); shell 70,155 (81,920); plugins 15,898 (16,384) |
| MSI | 233,889,792 bytes |
| Image tarballs | 247,574,619 and 93,174,063 bytes |
| Containers healthy after a power cut | 59 s after power-on |
| Idle Docs, no graphics card | 77-107 % of a core before wordcraft/0944, 0 % after; 87 % while typing and about 5 s after (E14) |
| Co-edit fuzz, 200 sessions, seed 2026 | 0 diverged, 0 lost silently, 120,000 edits |

## 5. Fidelity trend (Phase 8)

`ci.sh fidelity-directions` on 2026-12-26 with the command-line tools of this branch, same synthetic files and method as the Phase 9 gate.

| Run | Directions / cases | ok / warn / failed / no result | Silent losses (ratchet) | Page count matches Office (all / Docs) |
|---|---|---|---|---|
| 2026-12-18 Phase 9 gate | 91 / 119 | 35 / 73 / 3 / 8 | 4 | 53 / 70, 32 / 43 |
| **2026-12-26 Phase 10 gate** | 91 / 119 | 35 / 73 / 3 / 8 | **4 (0 new)** | 53 / 70, 32 / 43 |

Every case has the same status, word similarity, kept characters, page match and losses as in `docs/phase9/evidence/fidelity-1218/cases.csv`, so no second copy is kept.
The PDFs that Word makes from our outputs were made anew this time (the 12-18 page counts had used stored ones). So Phase 10 neither improved
nor worsened fidelity: 51 of 119 cases still have a measured loss. The table goldens pass with the same known gaps. Not measured: the HRM corpus, LibreOffice and x2t.

## 6. CI

The first full run, on 4f476492, failed four jobs; the fixes are 324d88e0 and 4032eeff, and everything was rebuilt from 4032eeff.

| Job on 4032eeff | Result |
|---|---|
| build docs, sheets, slides, pdf; msi; sizes; brand; both images; APK; plugin packages | ok; docserver image after a repeat (old vendored crates, fixed in c12fec47) |
| `rehearse-generic.sh` https, http, nginx; upgrade 0.9.2 to 1.0.0; `rehearse-dropin.sh` | 9 of 9 each; passed; 67 of 67 |
| test-ours, bind, coedit, convert, convert-e2e, shell | ok |
| docserver | ok; Playwright 41 + 25 + 18 + 57 + 38 + 41 passed, 1 skipped. The test of section 7, item 1, passed |
| plugins, translit-npm, translit-preserve, web-smoke | ok |
| queue, lint, gen-check, deny, notices, brand, i18n, actionlint | ok |
| check docs; test wordcraft | ok; 3,537 of 3,537 |
| check sheets, slides, pdf; test gridcraft, deckcraft, pdfcraft | **run on 4f476492 only**: 1,831, 1,787 and 3,735 passed. The commits between change nothing in these engines |

The engine totals leave out the known failures listed with a reason in `ci/quarantine.toml` (still failing: wordcraft 3, deckcraft 3, gridcraft 1, pdfcraft 22).
The jobs ran one after another, not as one `ci.sh full`.

## 7. What failed, what is unknown

> **Update 2026-12-27.** Item 1 is explained: the fault was in the test, not in the product. The first plugin call is slow (it downloads the
> plugin); the test took it for a missed click, wiped its answer or clicked on while the plugin's panel opened and narrowed the editor,
> and so hit the toolbar switch. With the download held back 1.1-2.6 s the old test failed; the fixed one passed 24 of 24 (18 of them held back).
> The 86 dropped groups were a **product defect** in 1.0.0 (`docs/phase9/wp10.md` F10), fixed on `phase-9`, not yet released.

1. **One browser test sometimes fails, and the cause is not known**: "plugins in the wrapper (Sheets and Slides)" in `ci/web-smoke/docserver.spec.ts`. Eight failing
   logs since 2026-11-28; a plugin command does not start. One cause was in the test (a second click folds the ribbon) and is fixed; failures of another
   kind were seen before that. Since then it passed 38 repeats and the full run. A product fault that makes a plugin command do nothing now and then is
   **not excluded**. The isolation checks in the same test never failed. The next failure saves a screenshot, the status and the logs.
2. **Not run at all:** a separate server, a real network, a public certificate, a real phone, a domain PC, a real ONLYOFFICE installation replaced by ours, iOS.
3. **Not repeated on 1.0.0:** the MSI on Windows 10 (passed with 0.9.2).
4. Typing in Docs without a graphics card still takes most of one core.
5. The signing keys exist in one copy, on the owner's PC.

## 8. Decisions taken for the owner, with reasons

| # | Decision | Reason |
|---|---|---|
| 1 | **Gate: Go** | Both criteria are met in the form the plan allows (P10-O9 names a VM as the fallback). A separate server would test the network, not the install steps |
| 2 | **C1 goes out as "fixed, unverified"** | The owner's decision of 2026-12-25; stated in the release notes |
| 3 | **The unstable test does not hold the release** | It passed on the final build, and it fails on a command that does not start, not on isolation or lost data. A failure on the final build would have stopped the release |
| 4 | **Release 1.0.0 on GitHub:** MSI, two image tarballs, two plugin packages, notices, `SHA256SUMS` | P10-O2, P10-O6 |
| 5 | **No APK in the public release** | It is for IT staff only (Phase 6). Publishing also makes the key permanent, and there is only one copy of it |
| 6 | **No registry images yet** | The GitHub login on this PC may not write packages; the tarballs do the same job |
| 7 | **MSI unsigned, with `SHA256SUMS`** | P10-O3 |

## 9. Left for the owner

1. A second copy of the key folder, kept off this PC.
2. `gh auth refresh -s write:packages`, if the images should be pullable by name.
3. A new SignPath application after 1.0.0 (P10-O3).
4. When available: a separate server, a phone, a domain PC.

## 10. Next

There is no Phase 11 in the brief. Proposed order: the cause of the unstable test; the 86 dropped groups; Phase 8 fidelity (continuous); Sheets and
Slides co-editing (Phase 9 WP13, WP14), which needs its own go.
