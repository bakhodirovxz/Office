# Phase 6 gate review (WP16): Mobile, Docs scope

Date 2026-12-03, branch `p6-gate`, cut from `phase-6` at `dea73fbc` (the merge of `p6-landscape`, wordcraft/0195). Prepared by the agent
for the owner's decision. Every `file:line` is on that commit. Logs and recordings named `E:/office-target/...` are outside the repo
(synthetic fixtures only, no corpus, no HRM data). Draft: the Uzbek owner report is written separately.

Gate scope after the owner decisions of 2026-11-30 (PLAN §13.4 O1-O10, ADR Appendix C): **Docs only** (O4), **iOS deferred** (O3), **WP9
cancelled** (O6-O8: no HRM mobile app change), APK to IT staff only by sideload or MDM (O10), the gate may pass on the emulator while a
mid-range phone is provided for WP14 (O2). Two later owner requirements are gate rows too: the mobile embed for any integrator (WP17,
`mobile-embed.md`) and the desktop UI on phones by default with one button to the phone layout (WP18, `narrow.md`, `checklist.md` F9-F14).

**Verdict: the gate rows are met on the emulator for Docs, except WP14 (performance), which is NOT RUN for want of a phone; but the APK
has two High findings (section 2: H1 a Save can overwrite a different file, H2 the APK is debuggable and debug-signed).** Recommendation:
fix H1 and H2, plus the two Medium open-path findings W1 and W2, before the "go" or as its explicit condition (about one to two days),
because the APK is the artifact that goes to IT staff. Nothing here was run on a real phone or on iOS.

---

## 1. Gate table

Surfaces: **C412 / C360** Chrome on the emulator at 412 / 360 dp, **A412 / A360** the Android app. Rig: AVD `HRM_Pixel_8` (API 36), Chrome
158, Android System WebView 157, Gboard 15.1, `wm size 540x1200` (`checklist.md` "Desktop UI re-run 2026-12-01"). Evidence paths are under
`docs/phase6/evidence/` unless written in full; recordings on E: are listed with SHA-256 in `evidence/SHA256SUMS`.

| # | Gate item (PLAN §13.3, CLAUDE.md) | Evidence | Verdict |
|---|---|---|---|
| G1 | Touch: selection handles and the long-press menu | Desktop UI re-run rows 1-3, all four surfaces PASS: `desktop/c412-2-handles-2up.png`, `desktop/c360-2-3-handles-bar-4up.png`, `desktop/a412-1-longpress-bar.png`, `desktop/a360-2-handles-3up.png`; page-break drag A360 PASS (shot on E: only); ui-egui `touch_select` tests (wordcraft/0139, 0186). Phone-layout runs: `checklist/fix-c412-handles-4up.png` and the 2026-11-12 table | **PASS with finding**: F4, the first long press after load did nothing on C412 (the second worked); one drag of six on a heading word did not extend. Page-break drag run on A360 only |
| G2 | Native keyboard: autocorrect, swipe typing, Cyrillic | Desktop re-run rows 4, 4b, 5, 6/6b PASS on all four surfaces (`desktop/c412-45-autocorrect-glide.png`, `desktop/a412-4-autocorrect-teh-adn.png`, `*-6b-result-cyrillic-after-handle.png`); WP7 matrix `kbd/` (`kbd-glide-360.mp4`, `kbd-cyrillic-yo-360.mp4`, `kbd-uz-apostrophes-360.mp4`); `keyboard.md` | **PASS** (Gboard leaves `wolrd` uncorrected in every run, `teh`, `adn`, `recieve` are corrected: Gboard state, not the page) |
| G3 | Pinch zoom, momentum scroll, rotation | Row 7 pinch A412 PASS (`desktop/a412-7-pinch-3up.png`), A360 PASS; row 8 momentum PASS on four surfaces (`desktop/c360-8-9-momentum-rotation.png`); row 9 rotation keeps the document on four surfaces (`desktop/c412-9-rotation-2up.png`); landscape page room after wordcraft/0195: app 412 dp 3 to 8 lines, 360 dp 1 to 7, Chrome 360 dp 0 to 7 (`landscape/app-412-after.png`, `landscape/chrome-360-after.png`) | **PASS with finding**: Chrome pinch on C412/C360 is BLOCKED (F14, the emulator froze; the one returning pinch zoomed the wrong way once, `desktop/c412-7-pinch-anomaly-4up.png`). Pinch is proven in the app's WebView only |
| G4 | 360 px, no overflow | Row 12 C360 and A360 PASS with finding F11 (`desktop/a360-0-opened-autosave-label-clipped.png`), F11 fixed by wordcraft/0194 (`chrome::tests::autosave_label_yields_to_the_search_box_on_a_narrow_title_bar`); WP18 shots `narrow/after-docs-p360-*.png`, dialogs `narrow/360-dlg-*.png`; Zoom dialog and Backstage fit (`desktop/a360-13-backstage-360.png`) | **PASS with finding**: the second template card of the Backstage is cut by the page edge at 360 dp; F11 fix not re-shot on the emulator |
| G5 | iOS passes or is deferred | Owner O3 (2026-11-30), ADR Appendix C | **DEFERRED by owner** |
| G6 | Task 1, Android app: open from the device, share sheet, edit, save ("HRM links": O6 = our app opens device files only) | Row 13: A412 VIEW + Save written into the file (pulled, text checked); A360 VIEW, Files picker, SEND, Save (`desktop/a360-13-files-picker.png`, `desktop/a360-13-opened-from-files-picker.png`); read-only source goes to Save as (`android/readonly-save-as-dialog.png`); `android-app.md` "Verified" | **PASS with finding**: functional on the emulator, but H1 (Save writes into the last-opened file, section 2) and H2 (debuggable, debug key) block distribution; a real share-sheet chooser was not exercised (`am start` with the uri in `-d`) |
| G7 | Task 3, compact contextual bottom toolbar | Owner 2026-11-30: the phone layout is opt-in behind one button. Bottom toolbar per selection: first table row 11 (`checklist/c360-table-hswipe.png`), `phone-layout/`, `phone-ux/`, docs-office `phone` tests; the button and the per-device choice: desktop re-run row 14, C412, A412, A360 PASS (`desktop/a412-12-phone-kept-desktop-3up.png`) | **PASS** (opt-in); C360 Phone button BLOCKED (F14) |
| G8 | Task 4, performance on a mid-range phone | No phone. Emulator numbers, indicative only: section 4 (`m3.md` §1, `mobile-embed.md` §3.1) | **NOT RUN**: the owner must run WP14 on the phone (O2), section 7 |
| G9 | Task 5, iOS app | O3 | **DEFERRED by owner** |
| G10 | Task 6, HRM mobile app embed | WP9 cancelled (O6-O8). The shape (inline HTML, `baseUrl` = the server, Android WebView) is proven by WP4 (`webview-embed.md`, `webview/webview-embed.mp4`) and superseded by G11 | **DEFERRED by owner** (WP9 cancelled); shape proven on the emulator |
| G11 | Mobile embed for any integrator (WP17) | Generic integrator app `ci/mobile-host/` against a fresh `hoshiya-docserver:p6-desk` with README settings only, desktop UI: **12 of 12** (docx, xlsx, pptx, pdf x http page, http inline with `type:"mobile"`, https inline): open, edit, callbacks 1/6/2, export or copy byte-identical, close 2, reopen, 0 tokens in the server log (`desktop/mobile-embed/http/`, `https/`, `probes/probes.json`); `mobile-embed.spec.ts` 7/7 over http and https; opaque and `file://` pages with the switch (`mobile-embed/opaque-on/`) | **PASS with finding**: Insert > Picture (file chooser) unverified in the desktop UI; Print does not work inside a WebView (Export PDF is the route); iOS WKWebView unverified; security findings D1-D3 (section 2) |
| G12 | Desktop UI on phones by default, one button to the phone layout, kept per device (WP18) | `narrow.md` §1-5 (before/after `narrow/`), desktop re-run rows 1-15, F9-F11 fixed (`shell.spec.ts` F9/F10 cases, wordcraft/0194), F13 fixed for Docs (wordcraft/0195, `landscape/`), `mobile-embed.spec.ts` asserts `type:"mobile"` gives no phone layout | **PASS with finding**: W3 status messages do not show on a phone (section 2), F12 recovery prompt on VIEW, F13 for Sheets, Slides and PDF not done, C360 rows BLOCKED by F14 |
| G13 | Accessibility minimum (WP11, O9 option b) | `a11y-palette.md`, Playwright `a11y-palette.spec.ts` 6/6, TalkBack tree `recheck/tb-palette-tree.txt`, `recheck/tb-palette-selectall-f6.mp4`; F7 fixed (`checklist.md` F7) | **PASS with finding**: TalkBack was not re-run after the F7 fix |
| G14 | Lifecycle, no lost edits (WP12) | `lifecycle.md` "Re-run of the lost cases": WebGL loss, background kill (app and Chrome), crash after 30 s all recovered unsaved, 55,495 B copy with the picture | **PASS with stated loss window**: a renderer crash in the foreground loses up to 30 s (`AUTOSAVE_MS`); Sheets, Slides and PDF send no autosave; findings A3, A4, W4 (section 2) |
| G15 | Large documents (M3, WP2) | `m3.md` §5 (wordcraft/0142, 0144); emulator opens the 108-page file and a tap places the caret | **PASS with finding**: the 1.5x-of-one-page target is not met on desktop Chromium at 6x CPU (`opened` 12.0-12.1 s against 12.4-12.9 s before); phone numbers belong to WP14 |

## 2. Adversarial review of the Phase 6 code

Scope: the carried patches added or changed in Phase 6 (`git diff --name-status 4ec16e7d dea73fbc -- patches/`): wordcraft 0139-0146, 0149,
0186-0188, 0190-0195, 0922 and the rebased 0152, 0160, 0161, 0164; gridcraft 0156, 0192; deckcraft 0156, 0190; pdfcraft 0132, 0133; and our
own code: `packaging/android/`, `web/shell/`, `services/docserver` (WP17 export routes, `EXPORT_EXTS`, `hidden()`, `editor.js`, `api.js`),
`domains/docs/crates/docs-office/src/phone.rs`, `ci/mobile-host/`. Read in the patched trees under `upstream/` and in the shipped APK
manifest (`aapt2 dump badging`). Each finding below was checked against the code; nothing was fixed in this review except one stale
README paragraph (D4). Four parallel opus reviews, then my own check of every High and Medium.

### High

| # | Finding | Where | Failure scenario | Fix |
|---|---|---|---|---|
| **H1** | **Save can overwrite a different file.** The write-back target `curUri` is one global, switched as soon as the page fetches `/__open`, before the shell asks "leave unsaved changes?" and before the editor accepts the file; New and templates never clear it. The only check before an in-place `"wt"` write is that the extension matches | `packaging/android/src/office/android/MainActivity.java:361` (set in `opened()`), `:184-192` (`save`); `web/shell/shell.js:138` (Cancel returns), `:189` (`SuiteHost.save(name, b64)` carries no document identity) | (a) Open `report.docx` from Files, go Home, New document, type, Save: `report.docx` is overwritten with the new document, the status says "Saved report.docx". (b) Edit A.docx, a VIEW of B.docx arrives, answer Cancel and keep editing A, Save: A's content is written into B, A is not saved. (c) With W1 below: a refused B leaves `curUri` = B. The activity is exported, so any app's VIEW can move the target | `/__open` returns a per-document token (header); the shell keeps it per frame and passes it to `SuiteHost.save(name, b64, token)`; the host keeps token to Uri; no or unknown token = Save as. Shell test plus an emulator run of (a) and (b) **Fixed in p6-apkfix a47f3876.** |
| **H2** | **The product APK is debuggable and debug-signed** | `packaging/android/build.sh:30` (`--debug-mode`, unconditional); `MainActivity.java:99` (WebView devtools when debuggable); shipped APK: `aapt2 dump badging` shows `application-debuggable`; signer `CN=debug` (SHA-256 `7eee15c3...28db`), keystore password `android` (`android-app.md` "Signing") | On a device with USB debugging on, `adb run-as` reads `files/recover/*` (the user's unsaved documents) and a debugger or devtools attaches. Because the id is permanent (O5), every APK signed with the throwaway key now has to be uninstalled before a release-signed one can be installed | A release switch in `build.sh` (no `--debug-mode`, the owner's key, decision 3); hand out no APK before it **Fixed in p6-apkfix 1345c28f.** |

### Medium

| # | Finding | Where | Failure scenario | Fix |
|---|---|---|---|---|
| **W1** | **A refused first open is answered `opened`** (wordcraft/0192). `ready` is posted before the first frame (`web.rs:157`), so the parent's `open` is drained in the first frame, when the last-reported document is `None`: `refused` is false and `opened` goes out | `upstream/wordcraft/apps/wordcraft-web/src/web/host.rs:230-253` | A fresh editor gets a damaged docx: the host fires onDocumentReady over the blank page (DocsAPI integrators and the shell treat it as opened), the name is already the refused file's (`host.rs:459`), so a later Save stores a blank document under it (in the app, together with H1, into the original file). The shell's F9 fix does not see it because no `failed` arrives. Also: an unrelated open dialog makes a refusal report `opened`, and a stale `status_msg` can become the `failed` reason | Record each host open's own outcome (ok, error text, pending dialog) where the inbox is drained (`ui-egui/src/lib.rs` `drain_inbox`) and answer from it, not from document ids, `dialog` and the status line **fixed in p6-hostfix 7cf80025, wordcraft/0196 (each host open is answered from its own outcome)** |
| **W2** | **The "recovered, keep it unsaved" flag is not tied to its open** (wordcraft/0146) | `host.rs:454` (set on `open`), `host.rs:221` (consumed by the next document change) | The recovery copy of a password-protected document (the autosave keeps the password, `office_overlay.rs:446`) is reopened, the user cancels the password dialog: the flag stays. File > New: the blank document is marked unsaved, autosaved 3 s later under the recovered name, and `shell.js:185` (`recPut`) overwrites the only recovery copy: the recovered edits are lost | Carry `dirty` with the inbox entry and set it after that file's own open succeeds; at least clear the flag when the open is answered **fixed in p6-hostfix 7cf80025, wordcraft/0196 (the mark follows its own open; a cancelled question drops it)** |
| **W3** | **Status messages never show on a phone and long ones vanish on desktop** (wordcraft/0190): the message is drawn only if it `fits`, after the left items | `upstream/wordcraft/crates/ui-egui/src/chrome.rs:540-548` | At 360-412 dp the room left is under the message width, so "not available in this session", save failures and refusals are silent in the editor; on desktop a message longer than the free space is dropped (before the patch it was always drawn) | Give a fresh status message priority over the left items, truncated with an ellipsis **Fixed in p6-wfix 977cf00e (wordcraft/0197, a fresh status message makes the left items yield and is cut with an ellipsis).** |
| **A1** | **Large files kill the app process** | `MainActivity.java:50` (`MAX_BYTES` 256 MiB), `:159-168` (`readAll`), `:296-308` (base64 over the bridge); catches are `Exception`, not `OutOfMemoryError` | A 100 MB pptx: `ByteArrayOutputStream` growth plus `toByteArray` and the base64 String exceed a typical 192-256 MB Java heap; the OOM escapes the catch and the process dies, during a hide-time autosave too, so no recovery copy is written. Not measured on a phone | Cap at about `Runtime.maxMemory()/4`, catch `OutOfMemoryError`, answer with a clear error **Fixed in p6-apkfix a47f3876.** |
| **A2** | **A recovered copy can crash-loop the app** | `MainActivity.java:316` (`onRenderProcessGone` reloads), `web/shell/shell.js:365-367` (reopens the copy without asking) | A document that kills the renderer (renderer OOM after an edit) is reopened at once, kills it again, and again at every cold start; the only way out is clearing app data, which deletes the document | Count renderer deaths; after two within a minute start on Home with a "recovered copy" button instead of auto-opening **Fixed in p6-apkfix a47f3876.** |
| **P1** | **pdfcraft can lose its saved panel layout on small laptops** (pdfcraft/0132, 0133) | `upstream/pdfcraft/crates/ui-egui/src/lib.rs:3181-3187`; persisted at `:2259`, `:2315` | A maximised window under 480 points tall (1280x720 at 150 %, or 125 % UI scale) closes both panels at start and the closed state is saved: the desktop user's layout is reset each run | Close them for the session only (do not persist), or only on web/coarse pointer **Fixed in p6-wfix 977cf00e (pdfcraft/0134, the auto-close is session-only; `persist` saves the state from before it).** |

### Low

| # | Finding | Where | Fix |
|---|---|---|---|
| D1 | The export link's file name is not checked against the token: `/ds/exports/{sid}/update.apk?t=<token for a.txt>` is served; the code itself says Android names a download from the URL when it cannot parse the header. Within 10 minutes a `download:true` user can hand a victim a link that saves as `.apk` from the trusted server | `services/docserver/src/api.rs:473` (`_name` ignored) | 404 unless the path name equals the token's name; a test **Fixed in p6-dsfix 761c4e58, test `services/docserver/tests/history.rs` `an_export_link_is_served_only_under_its_tokens_name`.** |
| D2 | `EXPORT_EXTS` allows macro and markup types (`docm`, `dotm`, `xlsm`, `htm`, `html`) and the export bytes are never checked against the type, against its own comment "no program or script type" | `api.rs:358-364` | Drop the types the editors do not produce; `ooxml::check` or a magic check on the body **Fixed in p6-dsfix 761c4e58 (`EXPORT_EXTS` = pdf, png, docx, dotx, odt, rtf, txt, html, md, xml, xlsx, pptx; body checked by `ooxml::check_export`, else 415), tests `history.rs` `an_export_body_must_be_of_its_named_type`, `ooxml.rs` `an_export_body_is_of_its_named_type`.** |
| D3 | With xdfu on, the export check reads the newest stored version, not the exported bytes: a grif typed and not saved leaves unstamped and unaudited. Recorded as accepted Low (5) in `mobile-embed.md` §5; xdfu is off by default | `services/docserver/src/xdfu.rs:36-47`, `api.rs:453` | With xdfu on, also run `grif_in_ooxml` on an OOXML export body, or refuse while the session is dirty **Fixed in p6-dsfix 761c4e58 (body check, plus a recovery copy newer than the last version; refusing while dirty was not taken: the server's dirty state is the provider's ack, and it would refuse Export PDF after any unsaved edit, which ONLYOFFICE allows). Test `services/docserver/tests/wp14.rs` `with_xdfu_on_an_export_of_a_grif_document_is_refused`. Left: a pdf/picture/text export of edits newer than the last autosave.** |
| A3 | Missing `configChanges` flags (`keyboard`, `navigation`, `touchscreen`, `fontScale`, `colorMode`): attaching a Bluetooth/USB keyboard or DeX recreates the activity, the page reloads (edits since the last autosave, up to 30 s, lost; the write-back target lost); `restoreState`'s null result is ignored (blank WebView). The same omission is in the integrator guide's manifest line | `packaging/android/AndroidManifest.xml:9`, `MainActivity.java:87`, `packaging/docserver/README.md` "Mobile apps" | Add the flags; `if (b == null || web.restoreState(b) == null) web.loadUrl(ORIGIN)` **Fixed in p6-apkfix a47f3876, da737d4f.** |
| A4 | `take()` accepts any URI scheme: a VIEW with `file:///dev/zero` reads to the cap and crashes the app (A1); `file:` paths into the app's own files are readable | `MainActivity.java:140-142` | Accept `content:` only **Fixed in p6-apkfix a47f3876.** |
| A5 | Save as keeps one unsynchronised pending save: a second Save gives a second dialog and a 0-byte file with no answer; a process death while the dialog is open leaves an empty new file | `MainActivity.java:196`, `:261-263` | One pending save, refuse a second, report a 0-byte result **Fixed in p6-apkfix a47f3876.** |
| A6 | Write-back is not atomic (`"wt"` truncates first) and runs on the JS bridge thread: a kill mid-write leaves a truncated original (the recovery copy covers up to the last autosave); a slow provider freezes the page | `MainActivity.java:188-192` | Write on a worker thread; document the window **Fixed in p6-apkfix a47f3876.** |
| A7 | The integrator guide's Kotlin link handler calls `startActivity(ACTION_VIEW, url)` for any scheme without a catch: an unknown scheme crashes the integrator's app | `packaging/docserver/README.md` "Mobile apps" (Kotlin snippet) | Only http/https, wrap in try/catch **Fixed in p6-apkfix da737d4f.** |
| W4 | A second open during the sliced warm-up gets one answer for two (wordcraft/0142 with 0192); an `open` whose bytes are neither ArrayBuffer nor Uint8Array returns with no answer, so the host's cover stays up | `host.rs:244`, `host.rs:452` | Count pending opens; post `failed` for unusable bytes **fixed in p6-hostfix 7cf80025, wordcraft/0196 (one answer per open; unusable bytes get `failed`)** |
| W5 | Documents replaced from the UI (password OK, the save-changes answer, Backstage New/Open) are not warmed in slices, because `shown` is read after the previous frame's `ui()`; the first layout is one long task again | `upstream/wordcraft/apps/wordcraft-web/src/web.rs:256` | Keep the last-seen document id in `WebShell` **fixed in p6-hostfix 7cf80025, wordcraft/0196 (`WebShell.doc`)** |
| W6 | Text Width shifts all pages by the first page's body offset: a later landscape page or a wider-margin section is cut off on the left and cannot be scrolled to | `upstream/wordcraft/crates/ui-egui/src/canvas.rs:717-720` (wordcraft/0190) | Use the minimum over all pages **Fixed in p6-wfix 977cf00e (wordcraft/0197, one shift for all pages, the one the page with the least left margin allows).** |
| W7 | The dropped-down ribbon (wordcraft/0195) closes on a press outside in the same frame, so a focused text field in it (Picture Format's Alt text) never gets `lost_focus` and the typed text is not applied; also on a short desktop window (SHORT 500, minimum height 480) | `upstream/wordcraft/crates/ui-egui/src/office_overlay.rs:247-249`, `ribbon.rs:2721` | Do not close while a field in the drop-down has focus, or draw it one more frame **Fixed in p6-wfix 977cf00e (wordcraft/0197, a press outside with a field focused closes it one frame later).** |
| W8 | The AutoSave label threshold (370 pt) was set for the English label; the Russian label is about 37 pt wider and is still covered between about 370 and 407 pt | `chrome.rs:257` (wordcraft/0194) | Measure the translated label **Fixed in p6-wfix 977cf00e (wordcraft/0197, the threshold moves by the measured width of the translated label).** |
| S1 | gridcraft/0156 lowers the device texture limit to 4096 but sheet pictures still allow 8192 (cell pictures) or have no cap (floating images): a 5000 px picture on a 4096 device fails texture creation (wordcraft and deckcraft downscale to `max_texture_side`) | `upstream/gridcraft/crates/ui-egui/src/cell_pictures.rs:84-85,102-103`, `chartview.rs:336-343` | Downscale to `max_texture_side` **Fixed in p6-xlsxmem3 34808be4 (gridcraft/0194; test `pictures_larger_than_the_texture_limit_are_shrunk_to_it`).** |

### Info

- D4 (fixed here, doc only): `packaging/docserver/README.md` "Mobile apps" still said `type:"mobile"` "always gets the phone layout", against
  the owner decision of 2026-11-30 and `editor.js:372-374`. Rewritten in this commit.
- The APK handed out on 2026-12-03 (`E:/office-target/p6-landscape/Hoshiya-2026-12-03.apk`, byte-identical to `hoshiya-landscape-signed.apk`)
  is 142,263,932 B with every entry stored uncompressed, while `build.sh` produces 53,413,506 B (`hoshiya-landscape.apk`, SHA-256
  `e423039e...b2f150`) with the same debug signer. How the 142 MB file was made is not recorded in the repo. Record it or ship the
  `build.sh` output.
- wordcraft/0193: the `wordcraft.testPanic` seam ships in production (same-origin only); panic text can carry build-machine paths and up to
  about 256 characters of document text, posted only to the configured parent origin, which already holds the document.
- deckcraft/0190: `toast.rs` can compute a negative width below 44 pt; `status.rs` has a dead narrow branch. gridcraft/0192 paints the
  title above the controls on wide windows (a z-order change, not "unchanged" as registered).
- `allowBackup=false` does not cover device-to-device transfer on Android 12+; add `dataExtractionRules` if recovery files must not move.
- The `SuiteHost` bridge is visible to the editor iframes too (same origin, no other origin can load); impact limited to the Save as name.
- Export link `?t=` lands in proxy logs and Android's download database for its 10 minutes (as the Phase 5 file token, S11); `export.bin`
  stays until the retention sweep after its link has expired (sealed at rest).
- 0164: the final copy is withheld while a save is unacknowledged; harmless with today's keepalive budget.

### Checked and fine (one line each)

APK: no permissions (no INTERNET), `usesCleartextTraffic=false`, `allowBackup=false`, minSdk 26 / target 35, one exported activity with
VIEW/SEND filters for the ten office MIME types only, no providers, services or receivers (matches the source). WebView: file and content
access off, mixed content never, no multiple windows; `shouldInterceptRequest` serves assets only, rejects other hosts, non-GET and `..`;
`shouldOverrideUrlLoading` keeps navigation on the virtual host; `DISPLAY_NAME` never reaches a path; both writes use `"wt"`; the autosave is
temp + fsync + rename. Docserver: export names refuse `%2F`, `%5C`, controls, bidi and invisible characters, leading dots, trailing dot or
space, over 255 characters; the name never touches the file system; `Content-Disposition` is RFC 8187 encoded; the export POST checks the
session token, then `permissions.download`, then reads the body (G1 order), size cap and free-space floor; the export token has its own
subkey and purpose, is bound to sid, digest and name, 10 minutes, constant-time compare; `type:"mobile"` changes no right. postMessage:
the wordcraft bridge accepts only the configured origin and `window.parent` (`host.rs:445`), editor routes are framed SAMEORIGIN only, so
`wordcraft:run` comes only from our wrapper or shell and goes through `WordApp::run` with the read-only refusals; `api.js`, `editor.js` and
`shell.js:168` check origin and window both ways; `palette.js` builds DOM nodes, no `innerHTML`. Patches: selection ends are clamped
(`doc.clamp`), so Cyrillic or stale positions cannot panic (0139); the warm-up cache keys include the paragraph revision (0142); the phone
hooks are `OnceLock`s only the web app sets, so desktop is inert (0140, 0143); `docs-office.phone` storage survives a throwing
`localStorage` (0190); the Phone/Desktop toggle reloads nothing (0190); Text Width has no division by zero (0191); the texture clamp
`min(offered)` is right (0156); 0193's hook is chained once; desktop minimum windows cannot trigger `narrow` at 100 % UI zoom.
`verify-queue.sh all` on `dea73fbc`: wordcraft 70, gridcraft 81, deckcraft 55, pdfcraft 27 patches, tree OK (run for this review).

## 3. Work packages WP0-WP18

| WP | Status | Evidence |
|---|---|---|
| WP0 baseline | done | `STATUS.md` "Phase 6: kick-off" |
| WP1 emulator rig | done | `scripts/mobile/`, `evidence/rig/` |
| WP2 M3 large documents | done (target not met, G15) | `m3.md`, wordcraft/0142, 0144 |
| WP3 | not tracked separately | PLAN §12 |
| WP4 WebView embed proof | done | `webview-embed.md`, `ci/android-harness/` |
| WP5 touch selection | done | wordcraft/0139, 0186; checklist |
| WP6 phone layout | done, now opt-in (owner 2026-11-30) | `phone-layout.md`, wordcraft/0140, 0143, 0145, 0149 |
| WP7 keyboard, IME, viewport | done | `keyboard.md`, `evidence/kbd/` |
| WP8 Android app | done, H1/H2 open | `android-app.md`, `packaging/android/` |
| WP9 HRM mobile app embed | cancelled (O6-O8) | ADR Appendix C |
| WP10a other editors survey | done | `other-editors.md`; texture clamp gridcraft/deckcraft 0156 |
| WP10b-d Sheets, Slides, PDF phone rows | out of the gate (O4) | narrow-screen fixes only (WP18) |
| WP11 accessibility minimum | done, TalkBack re-run open | `a11y-palette.md` |
| WP12 lifecycle | done with a 30 s window | `lifecycle.md` |
| WP13 checklist recordings | done (emulator) | `checklist.md` |
| WP14 performance on a phone | **not run** (no phone) | section 4 (indicative) |
| WP15 iOS | deferred (O3) | |
| WP16 gate review | this file | |
| WP17 mobile embed for any integrator | done (emulator) | `mobile-embed.md` |
| WP18 desktop UI on narrow screens | done for Docs; F13 Docs only | `narrow.md`, checklist F9-F14 |

## 4. Measurements

**Sizes** (brotli -q 11 --lgwin=24, bytes; `web/budgets.toml`):

| App | brotli | budget | headroom | Source |
|---|---|---|---|---|
| docs | 9,903,154 | 9,937,184 | 34,030 | `ci.sh sizes` on `p6-landscape` (STATUS 2026-12-02/03) |
| sheets | 4,966,507 | 5,032,307 | 65,800 | `ci.sh full` second half, `E:/office-target/phase-6/ci/20261202-204739/sizes.log` |
| slides | 9,557,714 | 9,589,753 | 32,039 | same |
| pdf | 9,575,437 | 9,599,462 | 24,025 | same |
| shell | 66,717 | 81,920 | 15,203 | same |
| npm | 31,710 | 49,152 | 17,442 | same |

Docs `delta_br_max` was raised once in Phase 6 by the rule (229,376 to 262,144 B, 2026-12-01, `budgets.toml` comment). Every JS chunk is
under 24,576 B.

**APK:** `build.sh` output 53,413,506 B (`hoshiya-landscape.apk`, SHA-256 `e423039e09539cf2f0af7c963f83b75b4627eec038d56f40f9733583e6b2f150`,
debug key, id `io.github.bakhodirovxz.hoshiya`, version 0.6.0 / code 1); the handed-out copy 142,263,932 B (Info above).

**Emulator, indicative only (software GL, x86_64; not a phone):**
- Large document (`m3.md` §1, Chrome 133): `opened` median 24.7 s (412 dp) and 26.4 s (360 dp) for the 108-page file, 17.5 s and 26.6 s for
  one page; wasm memory 161-171 MB for the big file. Native layout of the 108-page file 255 ms cold, 38 ms warm (85 % shaping).
- Desktop Chromium 6x CPU after wordcraft/0142 (`m3.md` §5): longest task 5.6-6.7 s to 3.8-4.1 s; `opened` 12.4-12.9 s to 12.0-12.1 s.
- Mobile embed, open to `onDocumentReady`: 9-20 s (desktop UI, `mobile-embed.md` §3.1).
- Recovery: copy written 0.6-1.0 s after hide; WebGL loss back in about 2.5 s (`lifecycle.md`).
- Landscape page room (11 pt lines at Text Width): app 412 dp 3 to 8, 360 dp 1 to 7, Chrome 360 dp 0 to 7; keyboard up 0 to 2-4 (`checklist.md` F13).

**Checklist counts:** first table (phone layout, 40 rows after superseding): PASS 36, INCONCLUSIVE 1, BLOCKED 1, partial 1, FAIL 0.
Desktop UI re-run (68 cells): PASS 50, PASS with a finding 3, PARTIAL 1, FAIL 1 (F9, since fixed), BLOCKED 3 (F14), not run 6, n/a 4.

**Mobile embed:** 12 of 12 integrator-app items; `mobile-embed.spec.ts` 7/7 http and 7/7 https; 0 tokens in the server log.

**CI.** The last `ci.sh full` on `phase-6` ran in two halves at `d53bc6a1` (wordcraft 69 patches): `E:/office-target/phase-6/ci/20261201-090730`
(queue, lint, gen-check, deny, brand, i18n, test-ours, notices, test wordcraft 3,514 passed with 3 quarantined still failing, gridcraft,
deckcraft: all ok) and `.../20261202-204739` (test pdfcraft, check and build x4, bind, convert, convert-e2e, shell, docserver, translit,
sizes, brand, web-smoke, actionlint: all ok; the docserver Docker rehearsal was not requested). An earlier run `20261201-041620` was red
on a deny finding (RUSTSEC-2026-0620, fixed by the curve25519-dalek bump `ee094cc0`) and its cascade. **wordcraft/0195 (`p6-landscape`)
is not covered by a full run**: its branch ran `ci.sh sizes`, Playwright shell 34, a11y 6, bridge-docs 19 and four kittests (STATUS).

## 5. Known open items

| Item | State |
|---|---|
| `i18n::audit::untranslated_interface_text` (ui-egui) | fails before and after Phase 6: our transliteration strings (Auto-detect, Transliterate, Latin to Cyrillic, Cyrillic to Latin) lack the upstream languages' rows (ru/hu/tr). Not a Phase 6 change (`narrow.md` §4) |
| F13 for Sheets, Slides, PDF | **Done 2026-12-10 (`p6-follow`, gridcraft/0196, deckcraft/0191, pdfcraft/0135)**, see `checklist.md` F13 follow-up; open: PDF's right rail overlaps its own buttons in short windows (needs an owner choice) |
| Insert > Picture in the desktop UI (WP17 item 9) | unverified: the probe drove the phone layout's bottom bar; the ribbon route was not driven (`mobile-embed.md` §3.1) |
| F12 | **Done 2026-12-10 (`p6-follow`)**: the question now names the document (`web/shell/i18n.json` `ed.dirty`) |
| iOS | unverified (no Mac); the guide's Swift snippet was never run |
| F14 | the emulator froze 6 times with Chrome in front (pinch, zoom 100 %, the Phone button); the app's WebView never froze. Environmental until a phone says otherwise; Chrome pinch and C360 rows BLOCKED |
| Owner's real-phone report "old docx hangs on Opening…" | the cause found (refused or asking opens were never answered) is fixed by wordcraft/0192 and the shell, but the owner's own files were not reproduced (300 Word-made docx opened); W1 shows one path 0192 still answers wrongly |
| Keyboard after a command from the dropped-down ribbon | open question: a tab tap keeps the keyboard down, but a command that takes focus (Format Painter, upstream `widgets::run_from_ribbon`) raises it (`checklist.md` F13, `landscape/app-412-after-command-ran.png`); decision 6 |
| `narrow.md` §6 items 1, 3, 4 | item 2 approved and built; 1 (Web Layout default), 3 (white screen between splash and Home), 4 ("Continue editing" card on Home) not answered |
| Sheets fast-burst reordering (F8) | no character lost, but a 0-5 ms/char burst can reorder characters; not root-caused |
| Recovery limits | Sheets, Slides and PDF send no autosave; a recovered document has no write-back URI after process death (Save as) |

## 6. Licences and brand

The APK carries no new runtime dependency beyond the platform (no Gradle, no AndroidX); `android-licences.md` lists what the build uses.
No new licence exception in Phase 6; the symphonia MPL-2.0 exception is unchanged. The product name appears in no Java or XML source
(`gen-brand.py` writes it from `brand/brand.toml`); the Android id lives only there (O5). `brand` and `deny` jobs ok in the last full run.

## 7. What was not verified

- **A real phone (B-10, O2).** WP14 is not run. What the owner must run once the phone exists: cold and warm start to `ready` and `opened`
  (the app and Chrome), renderer PSS by `dumpsys meminfo`, scroll FPS (in-page rAF sampler plus `dumpsys gfxinfo`), the 108-page M3 file;
  name the phone model and Android/WebView versions; plus the timing-sensitive checklist rows (first long press F4, pinch in Chrome, momentum
  feel) and the owner's "old docx" files. The scripts exist (`scripts/mobile-m3.mjs`, `scripts/mobile/checklists/m3-big.mjs`).
- iOS (Safari, WKWebView), OEM keyboards (Samsung, SwiftKey), WebView versions other than 133 and 157, API levels below 36.
- A real share-sheet chooser, `ACTION_OPEN_DOCUMENT_TREE`, cloud document providers, write failures mid-way.
- TalkBack after the F7 fix; Print inside a WebView (broken, by design route Export PDF); clipboard paste from other apps in a WebView.
- The docserver Docker rehearsal in `ci.sh full` (run separately for WP17 on `p6-desk`).
- Release signing, store or MDM install, and an upgrade over an earlier APK.

## 8. Decisions for the owner

| # | Decision | Recommendation |
|---|---|---|
| 1 | **The Phase 6 gate ("go")** on the Docs scope, with WP14 not run | **Go after the APK fixes**: fix H1 and H2 and the Medium findings W1 and W2 first (about 1-2 days, each with a test), then go. The touch, keyboard, embed and narrow-screen rows are measured on the emulator; WP14 stays open until the phone (O2) and B-3 stays "A-web, conditional" until it passes |
| 2 | **WP14 and the phone** | **Provide the phone now** (O2 already accepted): WP14 and the real-phone rows of section 7 are the only way to close O1's "conditionally" and the owner's "old docx" report |
| 3 | **The release signing key for the APK** (permanent with the id `io.github.bakhodirovxz.hoshiya`: every update must be signed with it) | **The owner's own key, generated once and kept offline** like the plugin key; `build.sh` gets a release switch that signs with it and drops `--debug-mode`. Hand out no further debug APK; tell testers to uninstall the debug ones before the first release install |
| 4 | `narrow.md` §6 items 3 and 4 (keep the splash until the shell has drawn; a "Continue editing (not saved)" card on Home) | **Yes to both**, small, Docs scope, before the APK goes to IT staff. Item 1 (Web Layout default): **no**, keep Print Layout at Text Width |
| 5 | F13 landscape for Sheets, Slides and PDF | **After the gate**, as Phase 6 follow-ups before the IT-staff APK (O4 keeps them out of the gate) |
| 6 | Whether a command run from the dropped-down ribbon keeps the soft keyboard down | **Keep it down** for formatting commands (as Word on Android: formatting does not raise the keyboard); the user taps the page to type. Commands that need typing open their own field and raise it there |

## 9. Close-out (2026-12-09): owner "Go"

The owner closed the Phase 6 gate on 2026-12-09 ("Go") on the Docs scope, after the condition of decision 1 was met: H1, H2 (p6-apkfix),
W1, W2 (p6-hostfix, wordcraft/0196) fixed, and since then A1-A7, W3-W8, S1, P1 and D1-D3 fixed too (rows above). Head at close: `phase-6`
7bfaa894 (merge of `p6-wfix`). Answers to section 8:

| # | Owner answer | What follows |
|---|---|---|
| 1 | Go | Current phase is 7 (CLAUDE.md, STATUS) |
| 2 | Not answered; stays the recommendation | WP14 (G8) stays NOT RUN until the phone; B-3 stays "A-web, conditional" |
| 3 | Not answered | The APK stays a debug-signed test build until the owner's release key exists; no release install |
| 4 | Not answered; stays the recommendation | `narrow.md` §6 items 3 and 4, Phase 6 follow-ups |
| 5 | F13 landscape approved earlier | Sheets, Slides and PDF landscape, Phase 6 follow-ups on `phase-6` |
| 6 | Not answered; stays the recommendation | - |

Not run at the close, carried forward so nobody reads them as passed: G8/WP14 and every row of section 7 (real phone, iOS, OEM keyboards,
TalkBack after F7, release signing and upgrade), the open items of section 5 (F4, F12, F14, F8, Insert > Picture in the desktop UI), and the
Phase 5 carry-over. Follow-ups and fixes land on `phase-6` and merge forward to `phase-7`.
