# PDF document scripts off by default (owner decision 2026-12-21)

**Decision.** The PDF apps (desktop and web) open every document with its scripts off: PDF JavaScript (field, button, link
and document-level scripts) and XFA form scripts. A document that has scripts says so on its notice bar and offers
**Enable scripts**, which runs them in that one document until it is closed. Not persisted.

**Why.** Security review residual U3 (`docs/phase10/security/area-b-convert-supply.md`, U3; batch 3 in STATUS
2026-12-21): pdfcraft/0942 caps the string builders, but other script allocation paths (string doubling in a loop,
`ArrayBuffer`/typed arrays) are not capped, so a hostile PDF's script can exhaust the memory of the tab or app that opens
it. The CLI already runs no document scripts unless `--js` (pdfcraft/0941); the converter passes `--no-js`.

## Design (carried patch pdfcraft/0943)

| Part | Where |
|---|---|
| The switch is the existing preference, Preferences ▸ JavaScript ▸ Enable Acrobat JavaScript (`Session::js_off`, `set_javascript`). The engine default stays on (CLI with `--js`, automation, tests); both app entry points turn it off before restoring settings. | `apps/pdfcraft/src/main.rs` (`app_creator`), `apps/pdfcraft-web/src/main.rs` (`WebRunner::start` closure) |
| The preference is now "run scripts in every document". It is persisted under a new key, `javascript_every_document`: the old `javascript` key was written `true` on every start, so it is ignored rather than turning scripts back on for existing installs. | `crates/ui-egui/src/lib.rs` `persist` / `restore` |
| Per-document opt-in: `Document::scripts_allowed`, set by `Session::allow_scripts(id)`; `Session::scripts_on(id)` = preference on, or allowed in that document. `apply` (field and XFA event scripts) and `run_javascript` (buttons, console) ask `scripts_on(id)` instead of the session flag. `Session::reload` keeps the flag and opens with scripts on when it is set. | `crates/engine/src/js.rs` (`scripts_on`, `allow_scripts`, `run_javascript`), `crates/engine/src/lib.rs` (`Document`, `apply`, `reload`) |
| Detection: `Document::has_scripts()` = `DocInfo::has_javascript` (JavaScript actions on fields and widgets, link annotations, `/OpenAction`, the `/Names /JavaScript` tree; the existing Document Properties ▸ JavaScript row) or a laid-out XFA template that has scripts (`xfa_template`, only set when `pdfcraft_xfa::has_scripts`). | `crates/engine/src/lib.rs`, `crates/render/src/inspect.rs` (unchanged) |
| The bar: the existing notice bar above the pages. When scripts are held back (`has_scripts() && !scripts_on(id)`), "This document contains scripts. They are off for your safety." follows what the bar already says about the document (form, security, repair), as the security sentence does, or stands alone; on a signed document it follows the signature status. **Enable scripts** sits next to the bar's other buttons; Dismiss hides the bar as before. | `crates/ui-egui/src/canvas.rs` `notices` |
| Enable path: the click sets `DocView::scripts_requested`, acted on at the top of the next frame (like the snapshot bar's Close). `PdfCraftApp::enable_scripts` calls `allow_scripts`; a document without unsaved changes is reloaded in place from its bytes (same tab and place), so the opening scripts (XFA initialize/calculate) run now; one with unsaved changes keeps them, and its scripts run from the next change or click. | `crates/ui-egui/src/canvas.rs` `document_area`, `crates/ui-egui/src/js_ui.rs` `enable_scripts` |
| The JavaScript console's "JavaScript is turned off" line follows the active document (`scripts_on`). | `crates/ui-egui/src/js_ui.rs` `console_body` |

XFA forms keep their static layout with scripts off (layout runs no script; the existing engine test
`xfa_scripts_stay_off_with_javascript_off` and the CLI tests of pdfcraft/0941).

pdfcraft runs no `/OpenAction` JavaScript in any mode; the scripts that run on opening are an XFA form's initialize and
calculate scripts. Field scripts run on edits, button scripts on clicks.

## Strings

Two new UI strings, in all 22 upstream catalogs (the upstream literal-coverage tests require every language) and in
`i18n/pdfcraft.tsv` (uz-Latn, uz-Cyrl `reviewed:agent-opus:2026-12-21`; ru from upstream's catalog):

| en | uz-Latn | uz-Cyrl | ru |
|---|---|---|---|
| This document contains scripts. They are off for your safety. | Bu hujjatda skriptlar bor. Xavfsizligingiz uchun ular oʻchirilgan. | Бу ҳужжатда скриптлар бор. Хавфсизлигингиз учун улар ўчирилган. | Этот документ содержит скрипты. Для вашей безопасности они выключены. |
| Enable scripts | Skriptlarni yoqish | Скриптларни ёқиш | Включить скрипты |

## Tests

- Engine `held_back_scripts_run_only_in_the_document_that_allows_them`: with JavaScript off an XFA form's initialize
  script does not run and its button is refused; after `allow_scripts` and `reload` the initialize script has run
  (`qty` = 2) and the button works in that document only; a second copy stays held back; a plain PDF has no scripts;
  the scripted AcroForm's console script runs only after `allow_scripts`.
- UI `held_back_scripts_are_offered_per_document` (egui_kittest): the bar sentence shows for a form with a button
  script, the button script is refused, **Enable scripts** turns them on for that document only (the preference stays
  off) and the sentence goes; a form without scripts shows its form notice without the sentence; another copy of the
  scripted form is held back again.

Results (2026-12-21, `CARGO_TARGET_DIR` per worktree, debug info off): engine lib 285 pass, 1 ignored (the new test
included; all existing XFA and JavaScript tests pass), engine integration tests green; ui-egui `--test javascript` 6/6;
ui-egui lib 474 pass, 1 ignored (the 22 `*_covers_ui_literals` catalog tests included); `cargo check` of the desktop
app and of `pdfcraft-web` for wasm32 clean; `cargo fmt --all --check` clean; `cargo xt i18n lint` 0 errors, `check`,
`check-stale` and `roundtrip` OK; `scripts/verify-queue.sh pdfcraft` 25 patches OK; `cargo xt register check` 179 OK.

## Size (pdf web, release, `scripts/build.sh pdf web --release`, brotli -q 11 --lgwin=24)

| | wasm raw | wasm brotli |
|---|---|---|
| phase-4 d0b4d2be (before) | 39,925,459 | 9,573,828 |
| with pdfcraft/0943 | 39,937,745 | 9,577,483 |
| delta | +12,286 | **+3,655** |

`scripts/ci.sh sizes`: pdf 9,577,483 against the budget 9,599,462, headroom 21,979 B; JS glue 20,543 / 24,576.

## Not run

- The whole pdfcraft suite (`ci.sh test pdfcraft`) and the other ui-egui integration test files (forms, buttons,
  pickers, viewer, ...). They construct `PdfCraftApp::new()`, whose engine default stays on, so they run as before;
  only the javascript file and the lib tests were run.
- A web smoke check: `ci/web-smoke/bridge-pdf.spec.ts` is not on `phase-4` (it arrives on a later phase branch), and
  the bar is drawn on the egui canvas. Not checked in a browser or on the desktop by hand.
- No real hostile PDF was opened in the apps; the guarantee is the engine path (`scripts_on`) covered by the tests.

## Limits

- `has_javascript` counts any field or widget action (`/AA`, a widget `/A`), so a form whose only scripts are
  Acrobat's AF format/validate calls (which still work with JavaScript off) also gets the sentence.
- Enabling scripts on a document with unsaved changes does not rerun its opening scripts (they run on the next open).
- Dismissing the notice bar hides the sentence with the rest of the bar, as before.
