# Phase 6 touch checklist, Docs (WP13) and the WP5 done-check

Run 2026-11-11 on branch `p6-check` (from `phase-6` d1fe9c5b). Docs only (O4 not decided: Sheets, Slides, PDF only have the WP10a survey,
`other-editors.md`). BRIEF `docs/BRIEF.md:424-433`.

## Rig
- AVD `HRM_Pixel_8` (API 36, Chrome 133.0.6943.137, Android System WebView 133, Gboard 15.1) at `wm size 540x1200`, the same 360/412 dp as the
  rig's other runs (a quarter of the pixels; keyboard.md explains why): **412 dp = density 210 (DPR 1.3125), 360 dp = density 240 (DPR 1.5)**.
  Changing the density restarts the activity: the page is reopened each time.
- Page: `dist-final` of `p6-tapfix` (Docs wasm 9,875,600 B brotli: includes wordcraft/0139, 0140, 0143, 0149), served by `hoshiya-serve`,
  opened through `scripts/mobile/session.mjs`. App: `packaging/android/build.sh` over the same dist, 53,208,707 B, `app.hoshiya.suite`, opened by a VIEW intent
  with a write grant. Fixture `scripts/mobile/fixtures/wp13.docx` (synthetic, 3 pages, a wide 5-column table, a hard page break; `make-wp13.py`).
- Input: `adb shell input swipe` and the emulator console (`scripts/mobile/touch.mjs`: drag, press, two-finger pinch; Gboard glide and key taps as in WP7).
  Recordings and screenshots: `docs/phase6/evidence/checklist/` (small ones) and `E:/office-target/p6-check/rec/` (originals).
- **The host was saturated** (a release wasm build and a CI run: Chrome's `requestAnimationFrame` ran at about 12 Hz idle). Long presses had to be held 2.5 s;
  a real phone at 60 Hz will behave differently for timing-dependent gestures (long press, two fingers landing in one frame). No real phone exists.

Surfaces: **C412 / C360** Chrome at 412 / 360 dp; **A412 / A360** the Android app. `ref` = evidence from an earlier WP on the same code path, not re-run today.

## Table

| # | Item | Surface | Result | Evidence | Date |
|---|---|---|---|---|---|
| 1 | Long press selects the word, handles and the action bar (Cut, Copy, Paste, Select All, ...) show | C412 | PASS | `c412-01-longpress.png`, `chrome-412-handles.mp4` | 2026-11-11 |
| 1 | same | C360 | PASS (empty area: bar with Cut greyed, no word select, PLAN 4.4) | `c360-longpress.png`, `chrome-360-handles.mp4` | 2026-11-11 |
| 1 | same | A412 | PASS | `a412-longpress.png`, `app-412-handles.mp4` | 2026-11-11 |
| 1 | same | A360 | PASS | `a360-longpress.png`, `app-360-session.mp4` | 2026-11-11 |
| 2 | Drag a handle across a line / a page break | C412 | ~~FAIL: a press on a handle clears the selection, nothing is dragged~~ **SUPERSEDED** by [Re-run 2026-11-12](#re-run-2026-11-12-after-the-f1f2f6-fix-wordcraft0186-branch-p6-handles) row 2 (PASS on all four surfaces) | `c412-handle-press-sequence-6up.png`, `c412-handle-press-midhold-4up.png`, `c412-a-2-after-drag.png` | 2026-11-11 |
| 2 | same | C360 | ~~FAIL (same)~~ **SUPERSEDED** by [Re-run 2026-11-12](#re-run-2026-11-12-after-the-f1f2f6-fix-wordcraft0186-branch-p6-handles) row 2 (PASS on all four surfaces) | `c360-handle-drag.png`, `chrome-360-handles.mp4` | 2026-11-11 |
| 2 | same | A412 | ~~FAIL (same)~~ **SUPERSEDED** by [Re-run 2026-11-12](#re-run-2026-11-12-after-the-f1f2f6-fix-wordcraft0186-branch-p6-handles) row 2 (PASS on all four surfaces) | `a412-handle-drag.png`, `app-412-handles.mp4` | 2026-11-11 |
| 2 | same | A360 | ~~FAIL (same)~~ **SUPERSEDED** by [Re-run 2026-11-12](#re-run-2026-11-12-after-the-f1f2f6-fix-wordcraft0186-branch-p6-handles) row 2 (PASS on all four surfaces) | `a360-handle-drag.png` | 2026-11-11 |
| 2b | ... across a page break | all | BLOCKED: Web Layout has no pages (phone mode); a page break needs "Desktop layout" and the handle drag fails first | | |
| 3 | Cut / Copy / Paste from the bar | A412 | ~~FAIL: Cut on a selected word: the text stays, the selection is gone~~ **SUPERSEDED** by [Re-run 2026-11-12](#re-run-2026-11-12-after-the-f1f2f6-fix-wordcraft0186-branch-p6-handles) row 3 (PASS; the C540 DPR 1 row was a diagnostic only) | `a412-bar-0.png`, `a412-bar-1-after-cut.png`, `app-412-bar.mp4` | 2026-11-11 |
| 3 | same (Select All tapped) | C540 DPR 1 (diagnostic, DPR 1.0 to rule out the scale) | ~~FAIL (same)~~ **SUPERSEDED** by [Re-run 2026-11-12](#re-run-2026-11-12-after-the-f1f2f6-fix-wordcraft0186-branch-p6-handles) row 3 (PASS; the C540 DPR 1 row was a diagnostic only) | `c540-dpr1-longpress.png`, `c540-dpr1-bar-selectall-tap.png` | 2026-11-11 |
| 3 | same | C412, C360, A360 | BLOCKED on 2026-11-11 (superseded: covered by the [Re-run 2026-11-12](#re-run-2026-11-12-after-the-f1f2f6-fix-wordcraft0186-branch-p6-handles) row 3, Cut on C412/C360, Select All on A360) | | |
| 4 | Gboard autocorrect | C412 | INCONCLUSIVE (still stands for `wolrd`, see the 2026-11-21 note and the [2026-11-29 re-run](#re-run-2026-11-29-p6-recheck) row 4): `wolrd ` was not corrected in this run (a document that had just taken `world`); WP7 row passes in a clean document | `c412-autocorrect.png`, `chrome-412-autocorrect.mp4`; ref `evidence/kbd/kbd-autocorrect-360.mp4` (2026-11-02) | 2026-11-11 |
| 4 | same | C360 | PASS (ref, WP7 on HEAD of 2026-11-02) | `evidence/kbd/kbd-autocorrect-360.mp4` | 2026-11-02 |
| 4 | same | A412, A360 | not run on 2026-11-11 (see the later re-runs) | | |
| 4b | Autocorrect right after a handle move | all | BLOCKED by row 2 (superseded: PASS 2026-11-21, see the rows 4b / 6b below) | | |
| 5 | Swipe typing (glide) | C412 | PASS (`world`, suggestions strip shows) | `c412-glide.png`, `chrome-412-glide.mp4` | 2026-11-11 |
| 5 | same | A360 | PASS | `a360-glide.png`, `app-360-session.mp4` | 2026-11-11 |
| 5 | same | C360 | PASS (ref, WP7) | `evidence/kbd/kbd-glide-360.mp4` | 2026-11-02 |
| 5 | same | A412 | not run on 2026-11-11 (see the later re-runs) | | |
| 6 | Cyrillic typing, also over a selection | C412 | PASS (a tapped word `dunyo` replaced by ` salom` + `привет`) | `c412-typed-over-selection.png`, `chrome-412-type-over-selection.mp4` | 2026-11-11 |
| 6 | same | A360 | PASS (same) | `a360-typed-over-selection.png`, `app-360-session.mp4` | 2026-11-11 |
| 6 | same | C360 | PASS (ref, WP7: Cyrillic with `ё`, Uzbek U+02BB/U+02BC) | `evidence/kbd/kbd-cyrillic-yo-360.mp4`, `kbd-uz-apostrophes-360.mp4` | 2026-11-02 |
| 6 | same | A412 | PASS (ref, WP8: EN + RU, saved and reopened) | `evidence/android/picker-typed.png` | 2026-11-03 |
| 6b | Cyrillic over a selection made with a **handle** | all | BLOCKED by row 2 (superseded: PASS 2026-11-21, see the rows 4b / 6b below) (a tapped or long-pressed selection was used) | | |
| 7 | Pinch zoom | C412 | ~~FAIL (partly): the zoom works (about 3x out, back in), but the same gesture drag-selects a large text range and raised the keyboard~~ **SUPERSEDED** by [Re-run 2026-11-12](#re-run-2026-11-12-after-the-f1f2f6-fix-wordcraft0186-branch-p6-handles) row 7 (PASS on C412, C360, A412) and the [2026-11-29 re-run](#re-run-2026-11-29-p6-recheck) row 7 (A360 PASS) | `chrome-412-pinch.mp4`, `c412-p1.png`, `c412-p2.png`, `c412-q1.png` | 2026-11-11 |
| 7 | same | A360 | ~~FAIL (partly) (same; a selection and the keyboard)~~ **SUPERSEDED** by [Re-run 2026-11-12](#re-run-2026-11-12-after-the-f1f2f6-fix-wordcraft0186-branch-p6-handles) row 7 (PASS on C412, C360, A412) and the [2026-11-29 re-run](#re-run-2026-11-29-p6-recheck) row 7 (A360 PASS) | `a360-pinch-out.png` | 2026-11-11 |
| 7 | same | C360, A412 | not run on 2026-11-11 (see the later re-runs) | | |
| 8 | Momentum scroll | C412 | PASS: a 600 px flick moved the page about 820 px in 0.4 s and on by about 210 px more | `chrome-412-momentum.mp4`, `c412-m1.png`, `c412-m2.png` | 2026-11-11 |
| 8 | same | A360 | PASS (flick scrolls on) | `a360-momentum.png` | 2026-11-11 |
| 8 | same | C360, A412 | not run on 2026-11-11 (see the later re-runs) | | |
| 9 | Rotation keeps the document | C412 | PASS: landscape shows the desktop ribbon (document area about one line), portrait again is the same state (zoom, selection) | `chrome-412-rotation.mp4`, `c412-rot-landscape.png` | 2026-11-11 |
| 9 | same | A360 | PASS (state kept) with a **finding**: landscape with the keyboard up shows no document at all | `a360-landscape.png` | 2026-11-11 |
| 9 | same | A412 | PASS (ref, WP8) | `evidence/android/view-landscape.png` | 2026-11-03 |
| 10 | 360 dp width, no layout overflow | C360 | ~~FAIL: no page overflow (`scrollWidth` 360 = `innerWidth`), top row and bottom bar fit, but a table wider than the page (the fixture's 5 columns, 6.25 in) is clipped (1D, 1E unreachable) and a horizontal swipe selects cells instead of scrolling~~ **SUPERSEDED** by F3 fix wordcraft/0188 (C412, C360 PASS 2026-11-24) and the [2026-11-29 re-run](#re-run-2026-11-29-p6-recheck) rows 10 (A412, A360 PASS) | `c360-table.png`, `c360-table-hswipe.png`, `chrome-360-overflow.mp4` | 2026-11-11 |
| 10 | same | A360 | ~~FAIL (same clipping, `a360-pinch-out.png` / app recording)~~ **SUPERSEDED** by F3 fix wordcraft/0188 (C412, C360 PASS 2026-11-24) and the [2026-11-29 re-run](#re-run-2026-11-29-p6-recheck) rows 10 (A412, A360 PASS) | `app-360-session.mp4` | 2026-11-11 |
| 10 | same | C412 / A412 | ~~FAIL (the same table clips 1D/1E at 412 dp)~~ **SUPERSEDED** by F3 fix wordcraft/0188 (C412, C360 PASS 2026-11-24) and the [2026-11-29 re-run](#re-run-2026-11-29-p6-recheck) rows 10 (A412, A360 PASS) | `c412-m1.png` | 2026-11-11 |
| 10 | Phone layout without overlaps at 360 / 412 | both | PASS (ref, WP6 screenshot check) | `evidence/phone-layout/`, `phone-layout.md` | 2026-11-02 |
| 11 | Contextual bottom toolbar (caret / text selected / table) | C360 | PASS: Format, List, Insert, Keyboard, More; Bold, Italic, Underline, Highlight, More; Row, Column, Delete, Format, Table | `c360-table-hswipe.png` | 2026-11-11 |
| 11 | same | C412, A412, A360 | PASS (the same bars in the other screenshots) | `c412-typed-over-selection.png`, `a412-longpress.png`, `a360-longpress.png` | 2026-11-11 |

Counts (40 table rows, one per item x surface or group): **PASS 20** (14 of them from today's runs, 6 `ref` rows from WP6/WP7/WP8), **FAIL 11**, INCONCLUSIVE 1, BLOCKED 4, not run 4.

> **Status 2026-11-29.** Every FAIL row of this first table is **superseded** (struck through, with the row that replaced it): F1/F2/F6 by wordcraft/0186 (2026-11-12), F3 by wordcraft/0188 (2026-11-24), the BLOCKED rows 4b and 6b by the 2026-11-21 run, and the rest by the [2026-11-29 re-run](#re-run-2026-11-29-p6-recheck). The counts under the table are the 2026-11-11 counts, kept as written; the **current counts** are in the re-run section.


## Re-run 2026-11-12 after the F1/F2/F6 fix (wordcraft/0186, branch `p6-handles`)

Rig as above (`HRM_Pixel_8`, Chrome 133, `wm size 540x1200`, density 210 = 412 dp and 240 = 360 dp, `touch.mjs` console touch, `RIG_SCALE=0.5`). Page: `p6-handles`
(phase-6 `f7743895` + wordcraft/0186) Docs built by `scripts/build.sh docs web --release` (wasm 9,872,684 B brotli of 9,904,416, `ci.sh sizes` ok), the other
editors copied from `p6-tapfix/dist-final`, served by `hoshiya-serve` through `session.mjs`. App: `packaging/android/build.sh` over that dist (53,188,227 B),
VIEW intent with a write grant. Same fixture. Screenshots `docs/phase6/evidence/checklist/fix-*.png`; recordings `E:/office-target/p6h/rec/` (SHA-256 in `evidence/SHA256SUMS`).

**Cause isolated before the rebuild** (`fix-old-wasm-cause-6up.png`, the checklist's old wasm): the first long press after load did nothing (F4), the second selected the
word, a handle drag cleared the selection (F1 as before). Then, with no wasm change, a capture-phase `pointerdown` listener that stops a finger's event on the canvas was
injected into the editor frame (`cdp-eval.mjs`; it logged the order `pointerdown:touch touchstart: pointerup:touch touchend:`): the same handle drag extended the selection
and Cut on the bar cut the text. A pinch still drag-selected and raised the keyboard with only that listener: the second finger's press needs the canvas fix too.

| # | Item | Surface | Result | Evidence | Date |
|---|---|---|---|---|---|
| 1 | Long press selects the word, handles and the bar show (first long press after load) | C412, C360, A412, A360 | PASS on the first try on all four (F4 not seen) | `fix-c412-handles-4up.png` (1st), `fix-c360-4up.png` (1st), `fix-a412-5up.png` (1st), `fix-a360-3up.png` (1st) | 2026-11-12 |
| 2 | Drag a handle across a line | C412 | PASS: end handle down two lines, start handle up into the heading (across a paragraph) | `fix-c412-handles-4up.png` (2nd, 3rd), `rec/c412-after.mp4` | 2026-11-12 |
| 2 | same | C360 | PASS (end handle from the heading into the next paragraph) | `fix-c360-4up.png` (2nd) | 2026-11-12 |
| 2 | same | A412 | PASS (end handle two lines down) | `fix-a412-5up.png` (2nd), `rec/a412-after.mp4` | 2026-11-12 |
| 2 | same | A360 | PASS | `fix-a360-3up.png` (2nd) | 2026-11-12 |
| 2b | ... across a page break | all | BLOCKED as before (Web Layout has no pages in phone mode); covered by the ui-egui test `dragging_a_handle_across_a_page_break` only | | |
| 3 | Cut / Copy / Paste / Select All from the bar | C412 | PASS: Cut removed the selection (Android clipboard chip shows it), Copy then Paste over another long-pressed word replaced it with the copied word, Select All selected the document | `fix-c412-handles-4up.png` (4th), `fix-c412-bar-4up.png` | 2026-11-12 |
| 3 | Cut | C360 | PASS | `fix-c360-4up.png` (3rd) | 2026-11-12 |
| 3 | Cut | A412 | PASS | `fix-a412-5up.png` (3rd) | 2026-11-12 |
| 3 | Select All | A360 | PASS | `fix-a360-3up.png` (3rd) | 2026-11-12 |
| 4b | Autocorrect right after a handle move (keyboard up, long press a word, drag a handle across words or a line, type `teh `) | C412 | PASS: the selection (several words, 1-2 lines) is replaced and Gboard turns `teh ` into `the ` (`wolrd ` was not corrected in the same flow, see below) | `hh-c412-4b-2-handle-moved.png`, `hh-c412-4b-3-teh-corrected.png` | 2026-11-21 |
| 4b | Autocorrect right after a handle move (keyboard up, long press a word, drag a handle across words or a line, type `teh `) | C360 | PASS: the selection (several words, 1-2 lines) is replaced and Gboard turns `teh ` into `the ` | `hh-c360-4b-1-handle-selected.png`, `hh-c360-4b-2-teh-corrected.png` | 2026-11-21 |
| 4b | Autocorrect right after a handle move (keyboard up, long press a word, drag a handle across words or a line, type `teh `) | A412 | PASS: the selection (several words, 1-2 lines) is replaced and Gboard turns `teh ` into `the ` | `hh-a412-4b-1-handle-selected.png`, `hh-a412-4b-2-teh-corrected.png` | 2026-11-21 |
| 4b | Autocorrect right after a handle move (keyboard up, long press a word, drag a handle across words or a line, type `teh `) | A360 | PASS: the selection (several words, 1-2 lines) is replaced and Gboard turns `teh ` into `the ` | `hh-a360-4b-1-handle-selected.png`, `hh-a360-4b-2-teh-corrected.png` | 2026-11-21 |
| 6b | Cyrillic over a selection made with a **handle** (RU layout, long press a word, drag a handle, type `привет`) | C412 | PASS: the whole handle selection is replaced by `привет`, text around it intact | `hh-c412-6b-1-handle-selected.png`, `hh-c412-6b-2-privet.png` | 2026-11-21 |
| 6b | Cyrillic over a selection made with a **handle** (RU layout, long press a word, drag a handle, type `привет`) | C360 | PASS: the whole handle selection is replaced by `привет`, text around it intact | `hh-c360-6b-1-handle-selected.png`, `hh-c360-6b-2-privet.png` | 2026-11-21 |
| 6b | Cyrillic over a selection made with a **handle** (RU layout, long press a word, drag a handle, type `привет`) | A412 | PASS: the whole handle selection is replaced by `привет`, text around it intact | `hh-a412-6b-1-handle-selected.png`, `hh-a412-6b-2-privet.png` | 2026-11-21 |
| 6b | Cyrillic over a selection made with a **handle** (RU layout, long press a word, drag a handle, type `привет`) | A360 | PASS: the whole handle selection is replaced by `привет`, text around it intact | `hh-a360-6b-1-handle-selected.png`, `hh-a360-6b-2-privet.png` | 2026-11-21 |

Rows 4b and 6b, 2026-11-21 (branch `p6-land`, run on the page and app of the 2026-11-12 re-run: `p6h` dist with wordcraft/0186; rig as above, `RIG_SCALE=0.5`, Gboard EN and RU
layouts through `lib.mjs` key maps (`typ`: one tap per key, 450 ms apart), the console `touch.mjs press 1200` then `drag` for the handle; the keyboard was raised by a tap in the
text before the long press and stayed up). The page was the 3-page `wp13.docx` (Chrome) and `phone-ux.docx` (the app; no wp13 media-store row on this AVD, same kind of text).
Text read from screenshots; nothing was saved. Screenshots `docs/phase6/evidence/checklist/hh-*.png` (22; no recordings).
- **Gboard autocorrect cannot be proved with `wolrd `** here: in the first C412 run `wolrd ` typed over a handle selection stayed `wolrd` (`hh-c412-4b-wolrd-not-corrected.png`), but
  `teh ` right after it, over a plain caret and over a handle selection, was corrected on C412 and on the other three surfaces. So the handle path delivers Gboard's
  `DeleteSurrounding` + commit as at a plain caret; whether Gboard corrects a given misspelling depends on its own dictionary state (same as row 4's earlier INCONCLUSIVE),
  not on the page. The WP7 `wolrd` PASS (clean document) stands.
- Gboard capitalises a sentence start: on A412 the result is `The inov matni.`, not `the` (Gboard, not the editor).
- Not run: a handle drag across a page break (2b, no pages in phone mode), a real phone, Gboard glide after a handle move.
- Side note, not a finding: `adb shell input keyevent 3` (Home) was sent once at the end to leave the app; the rig's own rule is never to send keyevents while Gboard is in use (it did not matter, the run was over).
| 7 | Pinch zoom: no selection, no keyboard | C412 | PASS: out about 3x and back, horizontal and vertical, fingers landing together and 80 ms apart; no selection, keyboard stays down | `fix-c412-pinch-5up.png`, `rec/c412-pinch.mp4` | 2026-11-12 |
| 7 | same | C360, A412 | PASS (out and back) | `fix-c360-4up.png` (4th), `fix-a412-5up.png` (4th, 5th) | 2026-11-12 |
| F6 | A tap places a caret | C412 | PASS: 6 of 6 taps on text gave a caret, none selected a word (the stray text in the shots is from my first taps landing on the raised keyboard and its clipboard chip, not from the app) | `fix-c412-taps-3up.png` | 2026-11-12 |

New observation (low): when the bar has no room above the selection it is placed below and can cover the end knob (`fix-c360-4up.png` 2nd, `fix-c412-handles-4up.png` 3rd).
`touch_select::show` puts it at `anchor.max.y + DROP + R + GAP`, i.e. below the knob of the *first* line; with a multi-line selection the end knob is lower and can sit under it.

## Re-run 2026-11-29 (p6-recheck)

Branch `p6-recheck` from `phase-6` `d1c1de7f` (includes wordcraft/0186-0188 and gridcraft/0190). Release web builds of all four editors from this HEAD (`scripts/build.sh <d> web --release`, target
`E:/office-target/p6-recheck`), `shell-dist.sh`, `ci.sh sizes`, then the APK (`packaging/android/build.sh`). **APK 50,333,315 B, SHA-256 `324bdfff0365cfbb9d079c6a869513dd264c2788b3460c651898818253255cfc`**
(`E:/office-target/p6-recheck/office.apk`, debug-signed). Sizes (brotli / budget / headroom, bytes): Docs 9,886,467 / 9,904,416 / 17,949; Sheets 4,968,316 / 5,032,307 / 63,991; Slides 7,067,602 / 9,589,753 / 2,522,151;
PDF 9,576,647 / 9,599,462 / 22,815; shell 65,707 / 81,920 / 16,213; `ci.sh sizes` ok.
Rig: `HRM_Pixel_8` (API 36, Chrome 133, Gboard 15.1) at `wm size 540x1200`, density 240 = 360 dp, 210 = 412 dp, `RIG_SCALE=0.5`; the AVD was **copied to E:** (C: had 1.6 GB free and the emulator refused to start:
`hasSufficientDiskSpace`), `ANDROID_AVD_HOME=E:/office-target/p6-recheck/avd`. Chrome page: `hoshiya-serve` over the new dist; app: the APK above (VIEW intent with a write grant). Synthetic fixtures
`wp13.docx`, `widepan.docx`, `survey.xlsx`. Evidence `docs/phase6/evidence/recheck/` (png composites and short mp4; the longer recordings stay on `E:/office-target/p6-recheck/rig/rec/`, SHA-256 in
`evidence/SHA256SUMS`). Still an emulator: frame timing, Gboard's real swipe model and multi-touch are not those of a phone.

| # | Item | Surface | Result | Evidence | Date |
|---|---|---|---|---|---|
| 4 | Gboard autocorrect | A360 | PASS: `teh ` became `The`, `recieve ` became `receive`; `wolrd ` stayed `Wolrd` (Gboard's own state, as 2026-11-21) | `recheck/a360-ac2.png`, `a360-ac3-crop.png`, `a360-autocorrect.mp4` | 2026-11-29 |
| 4 | same | A412 | PASS: `teh ` -> `The`, `recieve ` -> `receive`; `wolrd ` stayed `wolrd` | `recheck/a412-ac1.png`, `a412-autocorrect-glide.mp4` | 2026-11-29 |
| 5 | Swipe typing (glide, console injection) | A360 | PASS: `hello`, `world` typed in order, suggestion strip shows | `recheck/a360-gl2.png`, `a360-glide.mp4` | 2026-11-29 |
| 5 | same | A412 | PASS (same) | `recheck/a412-gl.png`, `a412-autocorrect-glide.mp4` | 2026-11-29 |
| 7 | Pinch zoom: no selection, no keyboard | A360 | PASS: out (zoomed in about 3x) and back, no selection, keyboard stays down | `recheck/a360-pinch.mp4` | 2026-11-29 |
| 8 | Momentum scroll (a 700 px flick, 90 ms) | A360 | PASS: the page keeps moving after the finger lifts (table row 625 -> 370 px -> off screen in 2.4 s) | `recheck/a360-momentum-3up.png`, `a360-momentum.mp4` | 2026-11-29 |
| 8 | same | A412 | PASS (table 440 -> 190 px -> off screen; "Second page" heading 720 -> 345) | `recheck/a412-momentum-3up.png`, `a412-momentum.mp4` | 2026-11-29 |
| 10 / F3 | Wide table pans by finger (wordcraft/0188), the swipe selects no cells | A360 | PASS: two swipes left pan 1A-1B-1C to 1C-1D-1E, stop at the table edge, caret stays in 2A | `recheck/a360-widepan-3up.png`, `a360-widepan.mp4` | 2026-11-29 |
| 10 / F3 | same | A412 | PASS (1D visible at rest, the pan reaches 1E) | `recheck/a412-widepan-3up.png`, `a412-widepan.mp4` | 2026-11-29 |
| 10 / F3 | same | C360 (page, new dist) | PASS (as 2026-11-24) | `recheck/c360-table-3up.png`, `c360-table-bar-pan.mp4` | 2026-11-29 |
| 11 | Contextual bottom bar after 0186-0188: caret = Format, List, Insert, Keyboard, More; selection = Bold, Italic, Underline, Highlight, More; table = Row, Column, Delete, Format, Table | C360 | PASS (all three states; the table bar stays above the keyboard) | `recheck/c360-sel.png`, `c360-table-3up.png`, `c360-bar-sel.mp4` | 2026-11-29 |
| 11 | same | A360 | PASS (all three states) | `recheck/a360-sel2.png`, `a360-widepan-3up.png`, `a360-bar-sel.mp4` | 2026-11-29 |
| 11 | same | A412 | PASS (caret and table bars) | `recheck/a412-widepan-3up.png` | 2026-11-29 |
| WP11 | TalkBack on, Docs command palette opens (F1), is named and listed, runs a command, Esc closes | A360 (app, TalkBack 16.0, "Display speech output" on) | PARTIAL: the palette works and is announced ("Command palette", "200 commands", "1 commands", "No matching command"); **it opens only with a hardware F1 key, and F6 has nowhere to go on the phone layout** (F7) | `recheck/tbs-4up.png`, `tbr-6up.png`, `tbp-6up.png`, `tb-palette-tree.txt`, `tb-editor-tree.txt`, `tb-palette-selectall-f6.mp4` | 2026-11-29 |
| S1 | Sheets type-ahead (gridcraft/0190): type fast into a selected cell, 12 trials of 20 characters each, desktop Chromium (Playwright `keyboard.type`) | with 0190, delay 0 / 5 / 15 ms | **no character lost** in 36 of 36; **order wrong in 8 of 12 / 2 of 12 / 0 of 12** (a run of characters after the first lands at the end: `acdefghijklmnopqrstb`) | `recheck/deskA-1.png`, `deskNew5-1.png`, `deskB-1.png` | 2026-11-29 |
| S1 | same, baseline: sheets built from this HEAD with the 0190 hunk of `grid.rs` removed (throwaway build, reverted) | without 0190, delay 0 / 15 ms | delay 0: **characters lost in 11 of 12** (`ast`, `aijklmnopqrst`); delay 15: 12 of 12 correct | `recheck/deskBase-1.png`, `deskBase15-1.png` | 2026-11-29 |
| S1 | same, on the phone: Chrome on the emulator (360 dp), `adb shell input text` burst of 20 characters on a selected cell | with 0190 | **no character lost** (20 of 20, twice) but the 2nd character moved to the end (`acdefghijklmnopqrstb`; `023456789ABCDEFGHIJ1` for `0123...`) | `recheck/sh3-zoom.png`, `sheets-typeahead-input-text.mp4` | 2026-11-29 |
| S1 | same, via Gboard | Chrome 360 dp | **not reachable as type-ahead**: tapping a cell in Sheets does not raise the soft keyboard, so Gboard can only type into an edit that is already open. Glide with no keyboard up went nowhere (`sheets-typeahead-glide.mp4`); with the formula bar tapped first (edit mode) glide `hello` `world` and tapped keys arrived in order | `recheck/sh10.png`, `sheets-gboard-glide-type.mp4` | 2026-11-29 |

**Current counts of the 40 rows of the first table** (after superseding): **PASS 36**, INCONCLUSIVE 1 (row 4, C412: `wolrd` is not corrected by Gboard in any run; `teh` and `recieve` are, on C412 2026-11-21 and on A412/A360 today),
BLOCKED 1 (2b, a handle drag across a page break: no pages in phone mode, covered by a ui-egui test only), diagnostic superseded 1 (row 3, C540 DPR 1), partial 1 (row 8, C360 / A412: A412 PASS today, C360 not run), **FAIL 0**.

**F7 (medium, new): the Docs command palette and the keyboard exit are unreachable by TalkBack on the phone layout.** `web/shell/shell.css:36` hides the shell's bar (Home, Commands) with `#editor.phone > .bar { display: none }`, so
TalkBack's tree of the app has only the WebView, the editor frame, an unlabelled `Image` (the canvas, A1) and the unnamed `EditText` proxy (`tb-editor-tree.txt`). F1 opens the palette (hardware key sent by `adb shell input keyevent 131`;
the dialog, combobox, listbox and options are in the tree with their text, `tb-palette-tree.txt`; the live region says "200 commands" / "1 commands"), and Enter runs the command (Select All selected the whole document), but a touch user
cannot press F1. F6 (`keyevent 136`) moves focus to `$('back')` (`shell.js:171`), which is `display: none` there, so focus stays on the `EditText`. The `a11y-palette.md` table ("Tab to the Commands button") holds only for the desktop layout.
**Fixed 2026-11-29 (branch `p6-palette`):** the bar stays in the tree on the phone (visually hidden, revealed by `:focus-within`), see `a11y-palette.md`; Playwright 360x800 touch case passes; TalkBack on the emulator not re-run. The sentence "TalkBack on a phone or
emulator was **not** run" in `a11y-palette.md` is answered by this row. Speech was read from TalkBack's own "Display speech output" overlay (the emulator audio was not recorded).

**F8 (medium, new): gridcraft/0190 stops the loss but not the reordering of a fast burst.** The baseline (0190 removed) loses characters in 11 of 12 zero-delay trials; with 0190 none is lost, but at 0 ms/char 8 of 12 trials and at 5 ms/char 2 of 12 end with a
run of characters moved behind the others (the second to fourth character after the first comes last); at 15 ms/char 0 of 12. The Android `input text` burst shows the same shape. Not root-caused: the characters that come last probably reach the
new editor by another path than the first ones (the 0190 test `several_text_events_in_one_frame_all_land_in_the_cell` feeds them as one frame and passes). A person types faster than 15 ms per character only in a paste-like burst, so the effect is
small in use, but "no character lost" is true and "in order" is not. Not a regression of 0190 (the baseline is worse), so no revert is proposed; it needs a look at how `Event::Text` and `Event::Key` for the characters after the first are queued
on the web while the editor takes focus.

## Findings

**F1 (high): selection handles and the action bar cannot be used by a finger in Chrome or in the app.** Reproduced on all four surfaces and on a DPR 1.0 run,
with two injectors (`input swipe`, console touch), press-and-drag at 250 ms and 800 ms holds: a press on a knob (or on a bar button) clears the selection and starts
nothing; with a hold of 0.8 s or more it is the old long-press-then-drag by words (that path works). A mid-hold screenshot already shows the selection gone
(`c412-handle-press-midhold-4up.png`), so it is the press, not the release. The kittest tests of wordcraft/0139 pass (the headless harness feeds the events in one shape).
Not root-caused. Suspects, in the order I would test them:
(a) the bar's buttons are plain `egui::Button::clicked()` (`touch_select.rs:210`); WP6 found that on the web egui does not hit-test a widget under a finger that
had no hover the frame before (`office_overlay.rs:230-235`, STATUS WP6: "egui did not hit-test the bar's widgets on the web"); the phone chrome fixed it by reading
the pointer events itself. The bar needs the same;
(b) `touch_select::pointer` (`touch_select.rs:98-125`, called at `canvas.rs:2343`) takes a press only when a `Touch Start` and `primary_pressed()` are in one frame and
`layer_id_at(at)` is the background: on the web the press may be taken by the held-press path first (`touch_scroll.rs` `hold_press`) or `at` may differ from the painted knob;
add a log of `start`, `grabbed` and the knob rectangle in a debug build and replay `touch.mjs drag`.
Fix is not small (needs a wasm rebuild, about 40 min on this host, and a new hand-rolled hit path) and was not attempted. WP5 stays open on this.
**Fixed 2026-11-12 (wordcraft/0186).** Root cause: neither suspect. Chromium fires `pointerdown` before `touchstart`; eframe 0.36 turns both into a primary press, and
its `pointerdown` handler runs a frame at once (`runner.logic()`) holding only `PointerButton { pressed }`, with no `Touch` event. In that frame `touch_select::pointer`
saw a mouse press (`touch_select.rs:110-111` set `tsel.touch = false`: no handles, the bar not drawn) and `touch_scroll::hold_press` (no `Touch Start`) let it through, so
`canvas::mouse` placed the caret under the finger; the `touchstart` frame then found a caret and nothing to grab. The bar's `Button::clicked` failed only because the bar
was gone in that frame. Fix: wordcraft-web stops a finger's `pointerdown` on the canvas in the capture phase (`web.rs` `finger_presses_once`), so a finger's press arrives once,
with its touch, as the kittest harness already fed it. Emulator re-run above: PASS on C412, C360, A412, A360.

**F2 (medium): a pinch also drag-selects text and raises the soft keyboard** (C412, A360; staged two-finger landing, 80 ms apart, did not avoid it on this slow host).
After `TouchScroll` leaves `Waiting` on a second finger (`touch_scroll.rs:96-99`, `phase = Idle`) the first finger is still the primary pointer and `canvas::mouse` takes it
as a drag-select (`canvas.rs:2343-2360`). A real phone may land the fingers differently; recheck on a device. Candidate fix: stay out of `mouse()` until the primary pointer lifts after a pinch.
**Fixed 2026-11-12 (wordcraft/0186).** Two presses caused it: the first finger's `pointerdown` frame (above, a mouse drag-select that the first finger's moves then
grew) and, independently, eframe's `touchstart` for the second finger, which presses the primary pointer again at the first finger (`multi_touch()` is already on in that
frame, so `hold_press` declines and `mouse()` took it as a click and drag; the drag's `drag_started` then focused the page: keyboard). Fix: `canvas::mouse` returns
during a multi-touch gesture, `touch_select` takes no handle press from a pinch, and `TouchScroll` counts a pinch as a scroll so the focus rule (`canvas.rs` `focus_click`)
ignores its drag. Test `touch_select::tests::a_pinch_neither_selects_nor_takes_the_keyboard` (fails without the change). Emulator: PASS on C412 (also staged 80 ms), C360, A412.

**F3 (medium): content wider than the phone is clipped, not reflowed or scrollable.** Web Layout reflows text but not a fixed-width table (`layout/src/lib.rs:2296`
branch, not traced further); 1D and 1E of a 6.25 in table are unreachable at 360 and 412 dp, and a horizontal swipe selects cells. Needs a decision: shrink to the web width
or allow a horizontal pan (SIZING 6.x, O4-style scope).
**Fixed 2026-11-24 (wordcraft/0188, branch `p6-widepan`; owner chose "horizontal pan").** Root cause: the Web Layout sheet was only as wide as the window, so a fixed-width table
(`tblW` set, as in the 6.25 in fixture) was clipped by the page raster and the canvas had nothing to scroll to; `TouchScroll` already turns horizontal travel into scroll. Fix: in
`ViewMode::Web` the layout widens each page to its table cells' right edge (+8 pt); text still wraps at the window width, so reflowing documents keep a sheet exactly as wide as before.
Test `touch_select::tests::a_horizontal_swipe_pans_a_wide_table_and_selects_nothing` (fails without the layout part). Emulator (`HRM_Pixel_8`, Chrome 133, 540x1200, density 210 = 412 dp
and 240 = 360 dp, synthetic `scripts/mobile/fixtures/widepan.docx`, swipes by `adb shell input swipe`): before (`widepan/before-c412-0.png`, `before-c412-1-swipe-left.png`) 1D is cut and
1E unreachable, the swipe moves nothing; after, C412 (`after-c412-1-swipe-left.png`) and C360 (`after-c360-1-swipe-left.png`) the swipe pans to 1C-1D-1E, stops at the table's right edge,
and selects no cells. The "before" page is the `p6-handles` dist (phase-6 without 0187), not a rebuild of phase-6 HEAD. Not run: the Android app (A412/A360; same wasm), a real phone,
caret scrolled into view by typing or arrow keys into an off-screen column (not tested: it goes through the canvas's existing scroll-to-caret, which scrolls both axes), tap and long press
on the panned table (unchanged code, ui-egui touch tests pass). Side effect: the page panned right shows blank sheet beside the text; desktop Web Layout also gains the scroll for a wide table.

**F4 (low): the first long press after a document opens often does nothing** (it only focuses; seen on the first try in the app twice and in Chrome twice, the second try works).
Also a long press on a word that already holds the caret just kept the caret (once). Timing under the slow host may be the cause; recheck on a device.
**2026-11-12:** reproduced once on the old wasm (first long press after load ignored), not seen after wordcraft/0186 in 4 of 4 first long presses (C412, C360, A412,
A360). Likely the same `pointerdown` frame (a mouse press before the first `touchstart` turned the phone's touch handling on), but not proven: keep it open for a real phone.

**F5 (low): landscape on a phone** shows the desktop ribbon: with Chrome's own bar about one line of document; in the app with the keyboard up none (`a360-landscape.png`).
Known (WP8 saw landscape); a landscape phone layout was not planned.
**Fixed 2026-11-21 (wordcraft/0187, branch `p6-land`).** The phone layout test was `innerWidth <= 600 && finger` (`docs_office::phone::decide`), so 915 CSS px wide in landscape
was the desktop. New rule: `finger && (innerWidth <= 600 || min(screen.width, screen.height) <= 600)`. The short side of the *screen* (reported by the web host through
`phone::set_screen_short_side`, 4 lines in `web.rs`) is the same in both orientations and does not shrink when the soft keyboard opens (the window height does, so a
window-height test would have flipped a tablet to the phone layout while typing). Unchanged: tablets with a short side of 768 and up (landscape and portrait, keyboard up or
not), desktop and touch laptops (short side 768 and up), a mouse as last pointer, a screen that cannot say (native, tests: width test alone), `?phone=on|off`. Changed
on purpose: a landscape phone, and any touch device whose screen is 600 CSS px or less on its short side (a 7 inch tablet in landscape; in portrait it was the phone layout already).
Tests: `docs-office` `the_mode_switch_needs_a_narrow_window_and_a_finger` (old table, now with the short side unknown) and
`a_phone_in_landscape_keeps_the_phone_layout_a_tablet_or_laptop_does_not` (915x412 phone = same as 412x915, 1280x800 and 800x800 tablets, 1366x768 laptop, mouse, unknown short side);
`cargo test -p docs-office phone` 19 passed. Emulator (HRM_Pixel_8, Chrome 133, density 210, rotation 90, wasm built with the change, wasm 9,877,537 B brotli of the 9,904,416
budget, `ci.sh sizes` ok): `f5-c412-landscape-phone-layout.png` shows the top row, the document (about 12 lines) and the bottom toolbar. **Still true:** with the soft keyboard up
in landscape (`f5-c412-landscape-keyboard-up.png`) Gboard fills the lower 340 of 540 px and with Chrome's own bar only the top row and a sliver of page remain, the bottom toolbar is
under the keyboard (Android's landscape keyboard, not the layout; the app has no Chrome bar and was not re-run, its APK was not rebuilt). A landscape-specific keyboard
arrangement (hide the top row while typing) was not attempted.

**F6 (info): a tap on text selected a word with handles** twice (C412 after a rest, A360) where a caret was expected. Not investigated.
**Fixed 2026-11-12 (wordcraft/0186).** Cause: one tap made two presses (`pointerdown` frame, then `touchstart`), so `canvas::press_count` saw the second as a
double-click within `max_double_click_delay` and selected the word (the tapfix run's "second tap selected a word" too). With one press per finger, 6 of 6 taps placed a caret.

## Tooling added
`scripts/mobile/touch.mjs` (drag, press, pinch through the console), `cdp-eval.mjs` (one expression in the emulator's tab), `fixtures/make-wp13.py` + `wp13.docx`,
`RIG_SVC` in `lib.mjs` (the `hoshiya-serve` to use: `p1/services` is gone).

## Real phone
BLOCKED on a phone, would differ: frame timing (long press, two fingers landing in one frame, momentum feel), the real Gboard swipe model, multi-touch hardware,
physical rotation sensor, thermal and memory (WP14).

## WP16 needs
a real-phone check of F4 (rows 4b and 6b passed on the emulator 2026-11-21); F3 decision; the same checklist for Sheets, Slides, PDF if O4 puts them in scope;
a real-phone pass of the timing rows; WP14 numbers.


## Desktop UI re-run 2026-12-01 (branch `p6-desk-check`, from `phase-6` 68ed36b6)

Why: the owner made the desktop UI the default on phones (2026-11-30: "no phone layout", refined to "desktop by default, one button to the phone layout"). The rows above were last run in the
phone layout. This run repeats every row that still applies in the **desktop UI**, in Chrome (C412, C360) and in the app (A412, A360). Docs only (O4 covers Docs).

**Rig.** `HRM_Pixel_8` (API 36, **Chrome 158, Android System WebView 157, Gboard 15.1**: the AVD image updated since the 133 runs above) at `wm size 540x1200`, density 210 = 412 dp, 240 = 360 dp,
`RIG_SCALE=0.5`, the AVD files on E:. Page: the p6-recheck dists (built from this code: p6-narrow + p6-openfix) served by `hoshiya-serve` through `scripts/mobile/session.mjs`. App: `E:/office-target/p6-openfix/hoshiya-openfix.apk`
(id `io.github.bakhodirovxz.hoshiya`, SHA-256 `887ebcf0...397cb0`). Fixture `scripts/mobile/fixtures/wp13.docx` (3 pages, a wide 5-column table, a hard page break); bad files `bad-garbage.docx`, `bad-ole.docx` (p6-openfix, synthetic).
Input: `touch.mjs` (console touch: press, drag, pinch), `adb shell input` taps and swipes, Gboard key taps and glide through `lib.mjs`; the keyboard was only dismissed with its own chevron, never a key event.
Evidence: `docs/phase6/evidence/desktop/` (PNG composites and crops), recordings (0.4-4 MB each) on `E:/office-target/p6-desk/rig/rec/`, SHA-256 in `evidence/SHA256SUMS`. Still an emulator: frame timing, Gboard's swipe model and multi-touch are not a phone's.

**What the desktop UI changes for these rows.** At Text Width (52 % at 360 dp, 60 % at 412 dp) all five columns of the fixture's table fit, so the table is no longer clipped on open; the wide-table row was therefore run in Web Layout at 100 % (the status bar's third button, then the Zoom dialog),
where the table is wider than the screen as before. Pages are visible in Print Layout, so the page-break drag (2b, BLOCKED before) is possible. There is no bottom toolbar (row 11 of the first table, "contextual bottom toolbar", is a phone-layout item and does not apply).

### Rows

| # | Item | C412 | C360 | A412 | A360 | Evidence (`evidence/desktop/`) |
|---|---|---|---|---|---|---|
| 1 | Long press: word selected, handles and the Cut/Copy/Paste bar | PASS (2nd try; **the 1st long press after load did nothing**, F4 again) | PASS | PASS | PASS | `c412-1-longpress-bar.png`, `c360-2-3-handles-bar-4up.png`, `a412-1-longpress-bar.png`, `a360-2-handles-3up.png` |
| 2 | Handle drag across lines/paragraphs (end handle down, start handle up into the heading) | PASS (5 of 6 drags; 1 on a heading word did not extend, a retry on another word did) | PASS | PASS | PASS | `c412-2-handles-2up.png`, `c360-2-3-handles-bar-4up.png`, `a412-2-handles-3up.png`, `a360-2-handles-3up.png`; `rec/c412-handles-bar.mp4` |
| 2b | Handle drag across a page break | not run | not run | not run | PASS (end handle from page 1 into page 2, status bar says "Page 2 of 3") | `E:/office-target/p6-desk/rig/shots/a360-2b-3.png` (not copied) |
| 3 | Copy then Paste over another word, Cut | PASS | PASS | PASS | PASS | `c412-3-paste-result.png`, `c412-3-cut-result.png`, `c360-3-*`, `a412-3-bar-paste-cut.png`, `a360-3-*` |
| 4 | Gboard autocorrect at a caret (`teh adn ` becomes `the and `) | PASS | PASS | PASS | PASS | `c412-45-autocorrect-glide.png`, `c360-45-*`, `a412-4-autocorrect-teh-adn.png`, `a360-45-*`; `rec/*-kbd-rows.mp4`, `rec/a412-kbd-ac-glide.mp4` |
| 4b | Autocorrect right after a handle move (`teh ` over a handle selection) | PASS | PASS | PASS | PASS | `*-4b-result-teh-the.png` (4 surfaces) |
| 5 | Swipe typing (glide `hello`, `world`) | PASS | PASS | PASS | PASS | same composites as row 4 |
| 6/6b | Cyrillic (RU layout, `привет`) over a selection made with a handle | PASS | PASS | PASS | PASS | `*-6b-result-cyrillic-after-handle.png` (4 surfaces) |
| 7 | Pinch zoom, no selection, no keyboard | **BLOCKED** (F14) | **BLOCKED** (F14) | PASS (60 % to 300 % and back, keyboard stays down) | PASS (52 % to 260 % and back) | `a412-7-pinch-3up.png`, `a360-7-8-pinch-momentum.png`, `c412-7-pinch-anomaly-4up.png`; `rec/a412-pinch.mp4` |
| 8 | Momentum scroll (a 600 px flick, 90 ms) | PASS (page keeps moving after lift-off) | PASS | PASS | PASS | `c412-8-momentum-3up.png`, `c360-8-9-momentum-rotation.png`, `a412-8-momentum-3up.png`, `a360-7-8-pinch-momentum.png` |
| 9 | Rotation keeps the document | PASS (landscape 132 %, about 2 lines of page under Chrome's bar) | PASS **but 0 lines of page**: ribbon, ruler and status bar fill the screen (F13) | PASS (about 8 lines) | PASS (about 4 lines) | `c412-9-rotation-2up.png`, `c360-8-9-momentum-rotation.png`, `a412-9-rotation-2up.png`, `a360-9-rotation-2up.png` |
| 10 | Wide table by finger (Web Layout, 100 %): a swipe pans the sheet to 1E, stops at the table edge, selects no cells | PASS | not run (F14: the emulator froze after setting 100 % in Chrome at 360 dp) | PASS | PASS | `c412-10-widepan-3up.png`, `a412-10-widepan-3up.png`, `a360-10-widepan-3up.png` |
| 11 | Soft keyboard does not cover the caret (tap a low line, type) | PASS (page scrolls, caret and typed text above the keyboard) | PASS | PASS | PASS | `c412-11-caret-above-keyboard-2up.png`, `c360-45-autocorrect-glide.png` (caret at the end of the typed line), `a412-11-caret-above-keyboard-2up.png`, `a360-11-caret-and-phone-3up.png`; `rec/a412-caret-kbd.mp4` |
| 12 | 360 dp, no overflow | n/a | PASS with finding F11 | n/a | PASS with finding F11; the Zoom dialog and the Backstage fit (the second template card is cut by the page edge) | `c360-0-opened-autosave-label-clipped.png`, `a360-0-opened-autosave-label-clipped.png`, `a360-13-backstage-360.png` |
| 13 | Open a docx in the app (VIEW with a write grant; Files picker; SEND share) and save back | n/a (the shell's file input) | n/a | VIEW PASS; Save in the Backstage wrote the edits into the file (pulled, text checked) | VIEW PASS; Files picker PASS; SEND PASS (with the uri in `-d` for the grant, as `android-app.mjs send`); Save PASS (`salom` in the pulled file) | `a412-13-backstage-recovered.png`, `a360-13-files-picker.png`, `a360-13-opened-from-files-picker.png`, `a360-13-backstage-360.png` |
| 14 | Phone button switches to the phone layout, Desktop button back, the choice kept after a restart | PASS (page reload) | **BLOCKED** (F14: froze right after the Phone tap) | PASS (force-stop and VIEW again: phone layout kept; Desktop, restart: desktop kept) | PASS (same) | `c412-12-phone-kept-2up.png`, `c412-12-desktop-back-kept-2up.png`, `a412-12-phone-kept-desktop-3up.png`, `a360-12-phone-kept-2up.png`, `a360-12-desktop-back-kept-2up.png` |
| 15 | The open-error message for a bad file | not run (see below) | not run | PARTIAL: a message exists but is cut off (F10) | **FAIL**: message cut (F10) and the previous document stays under the bad file's name (F9) | `a412-14-bad-file-garbage-truncated-message.png`, `a360-14-bad-ole-stale-document.png` |

Counts of the 68 cells (17 rows x 4 surfaces; 4, 4b, 5 and 6/6b separate): **PASS 50**, PASS with a finding 3, PARTIAL 1, **FAIL 1**, **BLOCKED 3** (pinch on C412 and C360, the Phone button on C360), not run 6 (2b x3, wide-pan C360, bad file C412 and C360), n/a 4.

### Findings (this run; what happens, and the likely cause where found)

- **F9 (medium) A refused open leaves the previous document in the editor under the bad file's name.** A360, Files picker, with `wp13.docx` open and edited: pick `bad-ole.docx`. The header turns to `bad-ole.docx` and the status line says the file could not be opened,
  but the page under it is still the old document (`a360-14-bad-ole-stale-document.png`); a user can go on editing and saving under the new name. With a fresh app (no previous document) the same kind of file leaves a blank page
  (`a412-14-bad-file-garbage-truncated-message.png`). Likely cause: `web/shell/shell.js:150` sets `#ed-title` to the new name when the open starts, and the `failed` case (`shell.js:180`) shows the message and lifts the cover but neither restores the title nor
  clears or replaces the document the editor still holds (wordcraft/0192 answers the open, the shell does not act on it).
  **Fixed 2026-12-01 (`p6-f9`):** the shell remembers the name the frame shows (`f.title`, `f.was`) and restores it when the open is refused (the blank state's app name after a first open or a discarded document); Save writes the editor's own document, so it targets the shown one. Test: `shell.spec.ts` "Docs phone 412x915 / desktop 1280x800 / narrow 360x740: a refused open keeps the shown document's name and Save writes it (F9)" and "a refused first open shows the blank state" (all four fail on the previous shell).
- **F10 (low) The open-error text is unreadable on a phone.** The message ("bad-garbage.docx could not be opened: not a valid zip package: invalid Zip archive: Could not find EOCD", read from the accessibility tree) is shown only in the header's `#ed-status`,
  one line with an ellipsis (`web/shell/shell.css:47`, `text-overflow: ellipsis; white-space: nowrap`): at 360-412 dp the user sees `bad-garbage.docx could...`. The reason is not reachable by touch (`#toast` is for the phone layout, `shell.css:40`).
  **Fixed 2026-12-01 (`p6-f9`):** while the page's error is up, `#ed-status` wraps (`shell.css`, `body:has(#error:not([hidden])) #ed-status`); normal status lines keep the one-line ellipsis. Test: the same three `shell.spec.ts` cases check the line's box is inside the viewport and not clipped (360, 412 and 1280 wide).
- **F11 (low) At 360 dp the Docs title bar's "AutoSave" label is covered by the search box ("AutoSav").** Chrome and app (`a360-0-opened-autosave-label-clipped.png`); at 412 dp it fits. Likely cause: `upstream/wordcraft/crates/ui-egui/src/chrome.rs:287` draws the label and the switch before the centred search box with no room check.
  **Fixed 2026-12-01 (`p6-f9`, wordcraft/0194):** below 370 points of title-bar width only the switch is drawn, with the accessible name "AutoSave". Test: `chrome::tests::autosave_label_yields_to_the_search_box_on_a_narrow_title_bar` (label and switch at 1440 and 412 points, switch only at 360).
- **F12 (info) After the app was killed with unsaved edits, opening a file by VIEW first asks "This document has unsaved changes. Leave it anyway?"** (A412, A360). The recovered document (header "Recovered unsaved changes: wp...", cut by the same ellipsis) is what Cancel returns to; OK opens the VIEW file.
  This is crash recovery plus the walk step 6 prompt working as built, but the user has not edited in this session and the file they opened is not shown until they answer.
- **F12 fixed 2026-12-10 (`p6-follow`):** the question is now "<name> has unsaved changes (a copy recovered after the app closed counts too). Open the other file and discard them?" (`ed.dirty` takes `{name}`; uz-Latn and uz-Cyrl `reviewed:agent-sonnet:2026-12-10`). Why this and not skipping the question: the recovered copy is real unsaved work, so asking is right; what confused was not saying which document. With the Home "Continue editing" card the recovered copy stays one tap away.
- **F13 for Sheets, Slides, PDF 2026-12-10 (`p6-follow`; gridcraft/0196, deckcraft/0191, pdfcraft/0135):** desktop Chromium, touch, DPR 1 (`scripts/mobile/landscape-editors.mjs`; DPR 2.625 headless Chromium draws the egui UI about 2.6 times too large, so it is not used), visible grid rows at 915x412 / 800x360 / 915x200 (keyboard up): Sheets full ribbon 7 / 3 / 0 before, 12 / 9 / 8 after; Sheets simple toolbar (the default) 11 / 8 / 1 before, 11 / 8 / 10 after; Slides zoom of the slide, full ribbon 11 % / 5 % / 0 before, 26 % / 16 % / shown after; PDF page area at 915x200 114 to 152 points. Shots in `evidence/landscape/other-editors/`. Not done: PDF's right rail still overlaps its own buttons in short windows.
- **F4 (2026-12-10):** not reproduced in the app on the emulator after a kill and recovery (first long press after load: selects the word, bar and handles shown; one handle drag extended the selection; `evidence/p6-follow/f4-lp1.png`, `f4-drag.png`). Chrome C412, where it was seen, was not re-run; the emulator ran at about a tenth of normal speed (ANRs of system apps), the same saturated-host condition as 2026-11-11 (long presses were timing-dependent then). Not root-caused; stays low.
- **F8 (2026-12-10):** PASS on the current build in the app (HRM_Pixel_8, Gboard): `teh recieve adn ` became `The receive and` (`evidence/p6-follow/f8-typed.png`). `recieve` is left as it is this time (Gboard's own state), as with `wolrd` before.
- **F13 (known, open since `narrow.md`) Landscape leaves little or no page.** About 8 lines (A412), 4 (A360), 2 (C412), **0 lines (C360 in Chrome)**: ribbon, ruler and status bar fill the window. Not new.
  **Fixed 2026-12-02/03 (`p6-landscape`, wordcraft/0195; owner approved 2026-12-01).** Below 500 points of window height the ribbon is its tab row only (Word's "Show Tabs");
  a tap on a tab drops that tab's ribbon over the page (the page does not move) and it goes away after a command, on Esc, on a tap outside it, on the same tab again or on a turn to
  portrait; no rulers there. Below 220 points (the soft keyboard up) the title bar and status bar step aside too; the shell's header is 41 px under 500 px and hides under 260 px
  (`web/shell/shell.css`; still in the accessibility tree, shown while focused). Two problems found on the emulator and fixed in the same patch: a tab tap gave the page the keyboard
  focus, so Gboard covered the dropped-down ribbon (`evidence/landscape/app-412-first-build-tab-raised-keyboard.png`); with the keyboard up at 360 dp the caret line stayed under it
  (the caret-follow margins were taller than the page).
  **Measured** (synthetic `scripts/mobile/fixtures/lines.docx`, 80 numbered 11 pt lines; full lines visible, opened in portrait at Text Width and turned; `HRM_Pixel_8`, Chrome 158,
  WebView 157, Gboard 15.1; APK `E:/office-target/p6-landscape/hoshiya-landscape.apk` 53,413,506 B, SHA-256 `e423039e09539cf2f0af7c963f83b75b4627eec038d56f40f9733583e6b2f150`, debug-signed;
  before = `p6-openfix` APK and the phase-6 CI dist):

  | Surface | Before | After | Evidence (`evidence/landscape/`) |
  |---|---|---|---|
  | App 412 dp (Text Width 132 / 135 %) | 3 | 8 | `app-412-before.png`, `app-412-after.png` |
  | App 360 dp (114 / 117 %) | 1 | 7 | `app-360-before.png`, `app-360-after.png` |
  | Chrome 412 dp (135 %) | about 2 (row 9 above) | 6 | `chrome-412-after.png` |
  | Chrome 360 dp (117 %) | 0 (row 9 above) | 7 (the shell header hides: the window is 251 px) | `chrome-360-after.png` |
  | App 412 dp, keyboard up | 0 (typing blind) | 4 at 100 %, caret line shown | `app-412-before-keyboard.png`, `app-412-after-keyboard.png` |
  | App 360 dp, keyboard up (117 %) | 0 | 2, caret line shown | `app-360-after-keyboard.png` |
  | Chrome 360 dp, keyboard up | not run | 2, caret line shown (Chrome pans the tab row out of view) | `chrome-360-after-keyboard.png` |
  | Desktop Chromium 915x412 / 800x360 / 915x200, touch | 5 / 4 / 0 | 9 / 8 / 5 | `before-docs-l*-editor.png`, `after-docs-l*-{editor,tab-tapped,command-ran}.png` |

  Tab tap and command: `app-412-after-tab-tapped.png` (ribbon over the page, no keyboard), `app-412-after-command-ran.png` (closed; Format Painter's own focus raises the keyboard, as with
  the full ribbon: upstream `widgets::run_from_ribbon`), `app-360-after-tab-tapped.png`. Tests: `office_overlay_tests::a_short_window_shows_the_ribbon_tabs_and_drops_a_tab_down_on_a_tap`,
  `a_tall_window_keeps_its_ribbon`, `a_tiny_window_keeps_its_height_for_the_page`, `the_caret_line_is_scrolled_into_a_tiny_page`.
  Docs only: Sheets and Slides draw tabs and ribbon in one panel and expand it inline on a tap (gridcraft `ribbon.rs:170`, deckcraft `ribbon.rs:174`), PDF has its own chrome: follow-ups.
- **F14 (environment, unresolved) The emulator froze 6 times while Chrome (not the app) was in the foreground**, each time right after a heavy Docs change in the tab: a pinch-out (3 times: C412 twice, C360 once), the Phone button on C412 after a reload (that one recovered by itself after about 3 minutes), setting the zoom to 100 % at 360 dp, and the Phone button at 360 dp.
  `adb shell` did not answer for 5 to over 10 minutes; 5 times (the last at the end of the run) the emulator had to be killed and cold booted. Host load was 3 % while it was frozen. The app's WebView ran the same gestures on both sizes with no freeze.
  The one Chrome pinch that returned at 412 dp zoomed **out** to 12 % for fingers moving apart (`c412-7-pinch-anomaly-4up.png`), and the next three behaved as expected (apart: 12 to 60 %, together: 60 to 12 %). So Chrome pinch is **unproven** here (BLOCKED), not shown broken;
  a real phone or another GPU mode would settle it. Chrome 158 here is newer than the 133 of the earlier runs. The emulator's log filled with `OleSetClipboard` warnings (host clipboard sync) around the first freeze; cause unknown.
- **F4 again (low):** the first long press after the page loaded did nothing on C412 (the second worked); not seen on the other three surfaces. One handle drag of six on C412 (on a selected heading word) did not extend the selection.
- Notes, not findings: Gboard on A412 typed `reci3ve` for `recieve` (the `e` key's long-press hint `3` arrived: rig key-tap noise), so autocorrect was shown with `teh adn ` instead; the first tap in text on C412 raised the keyboard after about 3 s (software GL);
  the desktop UI in Chrome sits under the browser's address bar (74 px), the app has none.

Rows not run and why: C360 wide-pan, Phone/Desktop persistence and pinch (F14); C412 and C360 bad file (`session.mjs`' `open` returns once the previous document's `wordcraft:opened` is already in its log, so the bad file never became the page under test; the app rows A412, A360 cover the shell's error path); 2b on three surfaces (time); a real phone (none).
