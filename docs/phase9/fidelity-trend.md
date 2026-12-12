# Phase 8 loss-rate trend (reported with the Phase 9 plan)

Brief: Phase 8 has no single end point; "a loss-rate trend is reported at every other phase gate" (`docs/BRIEF.md:497-498`). The last
measurement was the Phase 3 close-out (2026-10-22, `docs/STATUS.md:1210`); the Phase 7 gate did not re-measure
(`docs/phase7/gate-review.md:237`). This file re-measures on `phase-9` and compares.

## Method

- **Tool:** the nightly `fidelity-directions` job (`scripts/ci.sh:780-794`): `scripts/fidelity/run.py --directions all` through the
  product's own `convert --json`, then `silent_baseline.py check` against `ci/fidelity/silent-baseline.json`, then the Docs tables golden
  check (`tables.py --golden`).
- **Command:** `OFFICE_TARGET=E:/office-target/phase-9 CI_FID_FIXTURES=E:/office-target/phase-9/fid-fixtures scripts/ci.sh --run p9-fid fidelity-directions`
  (release builds of the services and the four CLIs from this branch; log `E:/office-target/phase-9/ci/p9-fid/`).
- **Same fixtures as the last run:** the synthetic fixture set of 2026-10-22 (copied read-only from `E:/office-target/p1/fidelity-directions/fixtures`).
  It has no `staff.csv`/`staff.tsv`, so 6 csv/tsv cases have no candidate result in both runs (as on 2026-10-22).
- **Synthetic fixtures only. `corpus/` is still not delivered** (no `corpus/` directory on this PC; `ci.sh fidelity` skips: "corpus/
  not delivered", `scripts/ci.sh:797`): the HRM-corpus loss rate the brief asks for cannot be measured. This trend is the synthetic
  directions set.
- **References:** MS Office 16 through COM (on this PC). LibreOffice (soffice sidecar) and ONLYOFFICE x2t references were not running, as
  on 2026-10-22; they only add reference columns and do not change the candidate's losses.
- **Measurement fix needed to run it:** `scripts/fidelity/fid/util.py` hard-coded `E:/office-target/p1` as the place of `pdf-cli`
  (used to count and rasterise pages); that directory no longer holds the CLIs, and on GitHub runners `OFFICE_TARGET` is `.ci-target`
  (`.github/workflows/ci.yml:51`). It now follows `OFFICE_TARGET` (exported by `scripts/env.sh:7`), with the old path as the default.

Definitions (per case = one fixture through one direction):
- **silent loss**: a measured structural, text, page or Cyrillic loss of our output with no matching warning in the convert report (the
  ratchet; must not grow).
- **with loss**: any measured loss, warned or not (many are by design and warned, e.g. docx → txt drops tables).
- **loss rate** = cases with loss / cases.

## Results

Run of 2026-12-12 on `phase-9` `364028fd` (the code of `phase-7` `f57b5d09`): job `fidelity-directions` **fail (exit 1)**: one new
silent loss (below). `fidelity-run` 6,471 s (Office references made fresh; the 2026-10-22 run reused cached ones: 689 s),
`tables-golden` ok. Raw output: `E:/office-target/phase-9/fidelity-directions/summary.json`, `.../directions/*.json`.

### Trend (synthetic directions set, every case through `convert --json`)

| Run | Directions | Cases | ok / warn / failed / no result | Cases with a measured loss | **Loss rate** | **Silent losses** | Median word similarity | Page count matches Office |
|---|---|---|---|---|---|---|---|---|
| 2026-10-21 Phase 3 WP10 (`E:/office-target/p3/fidelity`) | 90 | 117 | 42 / 72 / 3 / 0 | 49 | 41.9 % | 4 | 0.866 | 47 / 72 |
| 2026-10-22 Phase 3 close-out (`STATUS.md:1210`) | 90 | 117 | 35 / 73 / 3 / 6 | 51 | 43.6 % | 4 | 0.796 | 45 / 70 |
| **2026-12-12 Phase 9 plan** | 91 | 119 | 36 / 72 / 3 / 8 | 49 | **41.2 %** | **5 (1 new)** | 0.876 | 53 / 70 |

"No result": the csv/tsv cases whose fixture `staff.csv`/`staff.tsv` is not in the 2026-10-22 fixture set (6, now 7 with the new
`sheets.csv2csv.enus` direction), and `p2d_letter.pdf`, a fixture added on 2026-10-29 (`c05de0a5`) that the reused set does not have.
The 2026-10-21 run had the csv fixtures; its higher "ok" count is those.

### Per editor, 2026-10-22 → 2026-12-12

| Editor | Cases | With loss | Loss rate | Silent | Median word sim. | Page matches |
|---|---|---|---|---|---|---|
| Docs | 67 → 67 | 40 → **38** | 59.7 % → **56.7 %** | 4 → 4 | 0.776 → **0.876** | 24/43 → **32/43** |
| Sheets | 26 → 27 | 11 → 11 | 42.3 % → 40.7 % | 0 → 0 | 0.567 → 0.567 | 9/15 → 9/15 |
| Slides | 9 → 9 | 0 → 0 | 0 % | 0 → 0 | 1.0 | 7/7 |
| PDF | 15 → 16 | 0 → 0 | 0 % | 0 → **1** | 0.934 → 0.934 | 5/5 |

- **Better: 19 cases lost fewer features, none lost more** (same fixture, same direction). All in Docs: `text` losses 29 → 15 and
  `pagination` 22 → 14 (doc/docx/odt/rtf to html/txt/odt/rtf). Loss features now: headers/footers 21, comments 17, footnotes 17, text 15,
  pagination 14, Cyrillic 12, merged cells 12, images 9, revisions 6, tables 6, formulas 5, sheets 2 (most are by design and warned,
  e.g. docx → txt).
- **Worse: one NEW silent loss, `pdf.pdf2docx | p2d_widths.pdf | tables`** (native engine). 2026-10-22: the docx had the table (4 of 5
  columns, the D5 defect, `docs/phase3/defects.md:61`) and the `PdfTextGuard` warned `pdf_text_missing` because letters were missing.
  Now: every letter is kept (Cyrillic kept 1.0, text similarity 0.761 → 0.866) but **the table is gone** (`document.xml`: 0 `w:tbl`,
  34 paragraphs; was 1 table), so the letter-count guard no longer fires and the result says `ok`. The guard checks letters only, not
  structure. The cause is not bisected here (planning job). The only change to the pdfcraft export, edit or compare code since the last run is
  `c05de0a5` (pdfcraft/0001, 2026-10-29), whose own STATUS note says the flow-mode fixtures (widths among them) kept their table
  counts; dependency bumps since then are the other suspects. A Phase 8 item for `phase-4`, where PDF fixes go.
  Two fixes are possible and both are small: restore the table in the native export, and make the guard compare table counts (the
  `tables_src`/`tables_out` the harness already measures) so a dropped table warns or falls back to the sidecar.
- The 4 baseline silent losses (`docs.txt2{docx,odt,rtf,pdf} | order.txt | pagination`) are unchanged.
- **Tables golden** (Docs tables vs Word's rule positions): 8 ok + 3 known gaps, unchanged since Phase 4.

### What this trend is not
- **Not the HRM corpus**: `corpus/` has not been delivered, so the corpus loss rate (BRIEF Phase 8 task 1) is still unmeasured.
- Not a render diff against reference images for every page (only the first 30 pages, at 96 dpi; `scripts/fidelity/fid/util.py`).
- LibreOffice and x2t columns were not run (sidecar and x2t not up), as in October.
