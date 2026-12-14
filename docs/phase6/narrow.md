# WP18: the desktop UI on narrow screens (owner decision 2026-11-30, branch `p6-narrow`)

Owner, after testing the APK on a real phone (2026-11-30, translated): "Adding a phone mode is not needed. Let it work in the computer
version: the phone version is very confusing and uncomfortable, the computer version is familiar and convenient for everyone." Refined the
same day: "or the desktop mode by default, and switch to the phone mode with one button". His two screenshots showed the Docs desktop UI on
the phone: the Backstage rail took half the width and cut off the Options pane, the status bar texts were drawn on top of each other, and
the page opened small.

This file records what was tied to the phone layout and untied, the narrow-screen fixes per editor, the open-a-file walk, and the
evidence. Plan: `PLAN.md` WP18; ADR Appendix C; patches wordcraft/0190 and 0191, gridcraft/0192, deckcraft/0190, pdfcraft/0132 and 0133.
Not verified on a real phone: everything here is desktop Chromium or the emulator.

## 1. The phone layout is opt-in

| What | Before | Now |
|---|---|---|
| Docs layout choice | automatic: window or screen short side at most 600 CSS px and a finger (`phone.rs` `decide`, D5) | the desktop UI unless the user chose the phone layout on this device or `?phone=on` (`domains/docs/crates/docs-office/src/phone.rs` `AUTO = false`, `decide`) |
| Switch to the phone layout | none (automatic) | a labelled **Phone** button (phone glyph + "Phone", accessible name "Phone layout") in the desktop status bar, offered where the main pointer is a finger or the window is at most 600 CSS px (`phone.rs` `switch_button`, `offered`; drawn through `office_overlay::phone_switch`, wordcraft/0190 `chrome.rs`) |
| Switch back | More > Desktop layout, for this page load only | a labelled **Desktop** button on the phone row (monitor glyph + "Desktop") and the menu row, both `phone::choose(false)` |
| Kept | never | per device: `localStorage["docs-office.phone"]` = `on` / `off`, written by `choose` (`set_store`, wordcraft-web `web.rs`), read at start; `?phone=on/off` still overrides (developer use) |
| DocsAPI `type:"mobile"` | the wrapper added `&phone=on` | nothing added: the desktop UI (`services/docserver/static/editor.js:373`) |
| Shell header and keyboard viewport | `interactive-widget=resizes-content` whenever Docs is shown | only while the phone layout is on (`web/shell/shell.js` `bars`); the desktop UI keeps Chrome's default, which WP7 measured to keep the caret above the keyboard (`keyboard.md` section 3) |

Strings: "Phone", "Phone layout", "Desktop" (new rows in `i18n/wordcraft.tsv`, uz-Latn, uz-Cyrl and ru `reviewed:agent-opus:2026-11-30`, `OWN` in
`xtask/src/i18n/extract.rs`); "Desktop layout" existed.

### 1.1 Touch features that are not layout: were they tied to the phone layout?

| Feature | Tied to the phone layout? | Now |
|---|---|---|
| Selection handles and the long-press action bar (WP5, 0139) | no (`touch_select.rs` keys on the finger, not on the layout); the desktop mini toolbar already stands aside for a finger selection (`canvas.rs` `!app.canvas.tsel.touch`) | unchanged |
| One-finger scroll and momentum (0004, `touch_scroll.rs`) | no | unchanged |
| Pinch zoom and the press-once rule (0186) | no | unchanged |
| Wide-table pan in Web Layout (0188) | no (Web Layout, not phone mode) | unchanged; reached with the status bar's Web Layout button |
| Soft keyboard, IME, Cyrillic, autocorrect (WP7) | no (wordcraft-web text agent) | unchanged |
| Caret kept above the keyboard when the window shrinks (PLAN 5.3) | **yes** (`office_overlay::phone_chrome`, only after the phone check) | untied: the height check runs before it (wordcraft/0190) |
| No soft keyboard on open (0145) | **yes** (phone only) | untied: also in the desktop UI on a device whose main pointer is a finger (`set_phone_switch`'s `touch_first`, wordcraft/0190) |
| Dialogs at most the screen wide, scrolling inside (0140 `dialogs.rs`) | **yes** (`phone_on()`) | untied: also on a narrow window (`office_overlay::narrow`) |
| The shell's `resizes-content` viewport | Docs shown (not the layout) | now the phone layout only (above) |

## 2. Narrow-screen fixes (a window under 640 points; landscape is wider and keeps the desktop chrome)

Evidence in `evidence/narrow/`: desktop Chromium, touch, DPR 1 (`scripts/mobile/narrow-shots.mjs`; `before-*` = the phase-6 dists the owner's APK
was built from, `after-*` = this branch), sizes `p360` (360x780), `p412` (412x915), `l915` (915x412); the Android app on the emulator
(`app-before-*`, `app-*`, HRM_Pixel_8, API 36, 412 dp, 360 dp by `wm density 480`, landscape by `user_rotation 1`); Chrome on the emulator
(`chrome-*`). The `before-docs-*` Chromium shots use a mouse context, because the build before showed a touch phone the phone layout.

| Editor | Problem (before) | Fix (after) | Where |
|---|---|---|---|
| Docs | status bar texts drawn over each other (page, words, language, view buttons, slider, %) | the left items are drawn only while they fit beside the right group (its width as drawn the frame before); narrow: 40 px bar, no slider, no Zoom In/Out (pinch; the % opens the Zoom dialog), no Focus, 40 x 40 view buttons, the Phone switch | wordcraft/0190 `chrome.rs` `status_bar` |
| Docs | Backstage rail 200 px, Options cut at the right | rail of 56 px icons (names stay the accessible names, About in the rail), the rail scrolls when short, page margins 12/16 px, the page scrolls both ways; Options: pane names in wrapped rows above the pane | 0190 `backstage.rs` `show`, `options.rs` `page` |
| Docs | dialogs could run off the edge (only the phone layout capped them) | at most the screen wide, scrolling inside | 0190 `dialogs.rs` |
| Docs | a document opened at Page Width (32-34 %), 11 pt text about 5 px; New opened at 100 % with lines past the right edge | Text Width on a narrow window (the text between the margins fills the width: 52 % at 360, 60 % at 412; the left margin off the edge, as in Word), also for New, starting at the left edge; rulers not drawn | 0190 `canvas.rs` `geometry`, `host.rs`; 0191 |
| Docs | the soft keyboard came up on open (focus) | no focus on open on a touch-first device; the keyboard comes with the first tap | 0190 `office_overlay.rs` |
| Sheets | file name drawn over the quick-access icons | the centred title gives way to the controls; 40 px status bar | gridcraft/0192 |
| Slides | thumbnail rail about 65 % of the width, slide at 7 %; status bar texts overlapping; title over icons; the font notice cut at both sides | 84 px rail, slide at 23 %; status bar 40 px without language, slider, Comments/Notes text buttons; title gives way; the notice wraps | deckcraft/0190 |
| PDF | Tools and Inspector panels open, page about 0 px at 13 %; command box over the mode tabs | panels start closed once (also on a window under 480 points tall: landscape), page at 22-28 %; mode tabs scroll; a search button for the command box; Print and Properties stay in the menu | pdfcraft/0132, 0133 |
| Shell | two-row header with a large Home button; "Opening <name>…" twice (header and cover); four full-width cards on Home | one compact row (name with an ellipsis, Home a 40 px target), also in landscape (height under 500 px); the header line visually hidden while the cover shows it; two cards a row | `web/shell/shell.css` |

Not fixed (open, measured):
- Docs Options: rows with a label and a 200-220 px list (Interface theme, Interface size, ...) are about 30 px wider than a 360 dp window:
  they scroll sideways (nothing is unreachable); text in them wraps at the wider row. At 412 dp they fit.
- Docs in landscape (915 x 412): the desktop ribbon leaves about 80 dp of page (`app-land-docs.png`). Word collapses the ribbon to its tabs on
  a short window; ours has `ui.collapseRibbon` but no tap-to-show, so it was not switched on automatically (owner item 2).
- PDF in landscape: the right rail's buttons overlap each other at 412 dp height (`after-pdf-l915-editor.png`).
- Sheets at 360-412 dp: the quick-access dropdown and the next icon touch.
- The Zoom dialog has no "Text width" choice (upstream's dialog); Text Width is set by the open only.
- Leaving the Backstage puts the focus on the page (upstream `want_focus`), which raises the soft keyboard on a phone.
- In the (opt-in) phone layout a tap on its bars still raises the keyboard in editing, as before this change.

## 3. Opening a file: the walk (the app, emulator, first run after `pm clear`)

| # | Step | What a user saw | Status |
|---|---|---|---|
| 1 | App start | the splash, then a blank white screen for several seconds, then Home (`app-before-412-home.png`) | proposed (owner item 3) |
| 2 | Home | four full-width cards; "Open a file" and Recent were below the first screen at 360 dp | **fixed**: two cards a row (`app-412-home.png`) |
| 3 | Open a file / Files "Open with" / share | the system picker, then "Opening <name>…" twice (header and centre) | **fixed**: once, in the centre |
| 4 | The document opens | before: the phone layout (`app-before-412-docs-opened.png`); with the desktop UI: Page Width 32 %, rulers, keyboard on focus | **fixed**: desktop UI, Text Width (60 % at 412), no rulers, name in the header, no keyboard until a tap (`app-412-docs-opened.png`) |
| 5 | Home > New | a blank page at 100 % cut on the right | **fixed**: Text Width 58 %, typing visible above the keyboard (`app-412-docs-new-typed-keyboard.png`) |
| 6 | Home with unsaved work, then open a file | the shell asks "Leave it anyway?" (`app-412-docs-leave-unsaved.png`); after OK the app hung on "Opening…": the editor asked "Save changes to Document1?" again, under the cover (`app-412-docs-hidden-save-prompt-before-fix.png`) | **fixed** (`web/shell/shell.js` `show`: the frame starts clean after the user chose to leave, as New already did) |
| 7 | Home while a document has unsaved changes | no warning; the unsaved New document is not listed anywhere on Home | proposed (owner item 4) |
| 8 | The way back | "Home" in the header, one tap | kept |
| 9 | Phone layout | Phone in the status bar → the phone layout at 100 %, Desktop on its row → back; kept after the app restarts (`app-412-docs-phone-*.png`, `app-412-docs-desktop-*.png`) | new |

## 4. Tests and sizes

| Check | Result |
|---|---|
| docs-office (`cargo test -p docs-office --lib`, docs domain) | 40 passed (2 new: no automatic phone layout; touch keeps the desktop UI, the switch is offered at 360 and not at 1280, choose on and off) |
| wordcraft ui-egui (`cargo test -p wordcraft-ui-egui --lib`, upstream workspace) | 745 passed, 1 failed: `i18n::audit::untranslated_interface_text` (Auto-detect, Transliterate, Latin to Cyrillic, Cyrillic to Latin without ru/hu/tr rows: our translit strings, not this change) |
| `verify-queue.sh` wordcraft, gridcraft, deckcraft, pdfcraft | all OK (66, 81, 55, 26 patches) |
| `cargo xt register check`, `cargo xt i18n check-stale` | OK |
| Playwright `a11y-palette.spec.ts` (updated: the 360 px touch case now asserts the desktop UI and a compact bar; the phone-layout palette case reaches the phone layout through the stored choice) | 6 passed, against the rebuilt dists and `hoshiya-serve` (`E:/office-target/p5/services/release`) |
| Playwright `shell.spec.ts` | 28 passed |
| Playwright `mobile-embed.spec.ts` (updated: `type:"mobile"`, signed, unsigned or absent, gives no `phone` parameter and no phone layout) | **not run**: it needs a fresh docker image of the document server with these dists (`packaging/docserver/rehearse-generic.sh`) |
| `ci.sh sizes` | ok, table below |

`ci.sh sizes` (brotli -q 11 --lgwin=24, dists rebuilt from this branch into the shared `E:/office-target/p6-recheck`):

| App | brotli (B) | budget (B) | headroom (B) | phase-6 dists the owner's APK came from |
|---|---|---|---|---|
| docs | 9,901,646 | 9,904,416 | 2,770 | 9,886,467 |
| sheets | 4,967,614 | 5,032,307 | 64,693 | 4,967,896 |
| slides | 9,564,111 | 9,589,753 | 25,642 | 7,067,602 (built without craft-fonts, see below) |
| pdf | 9,575,546 | 9,599,462 | 23,916 | 9,576,647 |
| shell | 66,338 | 81,920 | 15,582 | |

Docs is close to its budget. Its size moved between three builds of nearly the same code (9,879,860, 9,886,183, 9,904,211,
9,901,646 B), so part of the +15 KB against the earlier dist is build-to-build variation (thin LTO, 16 codegen units), not the about
300 lines added. The Slides dist in `p6-recheck` that the owner's APK was built from had no bundled fonts (7.07 MB brotli): the fonts
tree `upstream/craft-fonts` is fetched, not committed, and was missing in that worktree. This branch's build has them (9.56 MB, within
budget), which is also why the APK grew by about 3 MB.

## 5. The APK

`E:/office-target/p6-narrow/hoshiya-narrow.apk` (not committed): 53,413,506 bytes, SHA-256
`a2c34bc4853b367f7e25b10011ddb3977da1d9ea9fe15e88a6751a668ea5dd73`, id `io.github.bakhodirovxz.hoshiya`, debug key, built with
`packaging/android/build.sh E:/office-target/p6-recheck/dist` from this branch. The earlier APK the owner tested (built the same day from
phase-6): 50,333,314 bytes.

## 6. For the owner (each with a recommendation)

1. **Readable text on open.** Text Width (52-60 %) is as large as Print Layout gets on a phone; 11 pt text is about 8-9 px. Web Layout
   (a desktop Word view, the status bar's third button) reflows the text at 100 % and is readable without zooming. Recommendation: keep
   Print Layout and Text Width as the default (it is "the computer version"), and tell users about Web Layout; switch the default to Web
   Layout on a narrow window only if users ask.
2. **Landscape.** The ribbon leaves about 80 dp of page. Recommendation: on a window under 500 points tall, collapse the ribbon to its tabs
   with a tap on a tab showing it over the page (Word's behaviour); about a day of work in each engine.
   **Owner approved 2026-12-01; Docs built 2026-12-02/03** (branch `p6-landscape`, wordcraft/0195, checklist F13): under 500 points tall the tab row only and the
   tapped tab's ribbon over the page, no rulers; under 220 points (keyboard up) no title bar or status bar either; the shell header hides under 260 px. Measured on the
   emulator (11 pt lines at Text Width): app 412 dp 3 to 8, 360 dp 1 to 7, Chrome 360 dp 0 to 7; keyboard up 0 to 2-4 lines with the caret line shown.
   **Sheets, Slides and PDF built 2026-12-10** (branch `p6-follow`, gridcraft/0196, deckcraft/0191, pdfcraft/0135; evidence `evidence/landscape/other-editors/`): the full ribbon of Sheets and Slides is its tab row with the tapped tab's card over the grid or slide; with the keyboard up (under 220 points) no title bar, status bar, sheet tabs, toolbar row or notes; PDF puts its document tab strip away there. The default simple toolbar (one row) stays in short windows: 11 rows at 412, 8 at 360 in Sheets.
3. **App start.** A white screen for a few seconds between the splash and Home. Recommendation: keep the splash until the shell has drawn
   (Android `SplashScreen.setKeepOnScreenCondition` with a page-ready signal); small.
   **Owner yes (gate-review §8.4); built 2026-12-10** (`p6-follow`): `MainActivity.holdSplash` holds the first frame (a pre-draw listener, no androidx) until the shell calls `SuiteHost.shellReady()` after its first paint, 10 s at most (Android 12+; older versions have no system splash). Emulator HRM_Pixel_8 (a host under load, shell start about 10 s): before, splash then a blank white frame, a loading frame, then Home; after, splash then Home (`evidence/p6-follow/cap-t12.png`; a first 4 s cap was shorter than this emulator's start and did nothing, so it is 10 s).
4. **Unsaved work and Home.** Home gives no sign that a document has unsaved changes (it warns only when another file is opened).
   Recommendation: a "Continue editing: <name> (not saved)" card at the top of Home while an editor has unsaved work.
   **Owner yes; built 2026-12-10** (`p6-follow`, `web/shell/shell.js` `render`, `reveal`; strings `home.continue`, `home.unsaved`, uz-Latn and uz-Cyrl `reviewed:agent-sonnet:2026-12-10`): the card names the document and returns to its editor without a question; test `shell.spec.ts` "unsaved work shows as a Continue editing card"; on the emulator after a kill (`evidence/p6-follow/f12-home.png`).
