# WP17: mobile embed for any integrator (owner requirement 2026-11-30, branch `p6-mobembed`)

Requirement (CLAUDE.md, "Mobile embed for any integrator"): an integrator installs our document server the documented generic way
(`packaging/docserver/README.md`) and embeds the editor in its own native app (Android WebView, iOS WKWebView) with the public DocsAPI.
It must work: open, view, edit, save (callback), reopen, download/export, phone layout, soft keyboard, rotation, and nothing may fail
silently inside a WebView.

Two embed shapes are covered: **page** (the app's WebView loads the integrator's own web page, which loads `api.js` and calls
`new DocsAPI.DocEditor`) and **inline** (the app builds the HTML itself and loads it with `loadDataWithBaseURL(baseUrl = the document
server)`, the shape of F10 / `webview-embed.md`). Two more were probed: inline HTML with no `baseUrl` (opaque origin) and with a
`file:///android_asset/` `baseUrl`.

## 1. Survey: what can fail inside a third-party WebView

Status: **works** (measured), **fixed** (was broken, fixed here, measured), **host code** (the app must do it; in the guide, measured
with the test app unless said), **broken** (still), **unverified**. Evidence: `docs/phase6/evidence/mobile-embed/` (`http/`, `https/`,
`opaque-off/`, `opaque-on/`, `probes/probes.json`, `playwright/`), Android System WebView 133.0.6943.137, API 36, Gboard 15.1.

| # | Item | Status | Evidence / where |
|---|---|---|---|
| 1 | DocsAPI `type: "mobile"` | **changed 2026-11-30: desktop UI** | Owner decision 2026-11-30 (no phone layout unless the user picks it): the wrapper no longer adds `?phone=on`; `type: "mobile"` opens the desktop UI like every other type and still changes no right (`services/docserver/static/editor.js:373`; `ci/web-smoke/mobile-embed.spec.ts` now asserts no `phone` parameter and no phone layout). The user can switch to the phone layout with the status bar's Phone button (kept per device). Until then: Before: ignored (F10; `docs/phase5/hrb-handoff.md:102`). Now the wrapper opens Docs with `?phone=on` for `type: "mobile"`, signed or not; it changes the layout only, never a right (`services/docserver/static/editor.js:375`; the editor's force switch `upstream/wordcraft/apps/wordcraft-web/src/web.rs:111`). Playwright: signed, unsigned and absent `type`, and a view config with `type: "mobile"` stays view-only (`ci/web-smoke/mobile-embed.spec.ts`). Emulator: inline runs show `phone=on` in the editor frame (`http/result.json`, `frames`). |
| 2 | Phone layout without `type` | **off by default since 2026-11-30** | Every editor now shows its desktop UI made for a narrow screen (docs/phase6/narrow.md); the Docs phone layout is opt-in. Until then: The editor decides by its own frame width (at most 600 CSS px) and a coarse pointer (`domains/docs/crates/docs-office/src/phone.rs:52`); inside both nested frames of a 360 dp WebView it is the phone layout (`http/page-docx-open.png`, page mode sends no `type`). Sheets, Slides and PDF have no phone layout yet: desktop layout squeezed (`http/page-xlsx-open.png`, `page-pptx-open.png`, `inline-pdf-open.png`), as in `other-editors.md`. |
| 3 | Soft keyboard (adjustResize, edge to edge) | **works** + **host code** | Gboard key taps typed into Docs (both modes, http and https) and into a Sheets cell (inline mode); the top page shrank to 457 CSS px with the keyboard up and the Docs bottom bar sits on the keyboard (`http/page-docx-edited.png`). Host: `adjustResize`, view focus (`requestFocus`, else no keyboard; WP4), and on target SDK 35+ the IME and system-bar insets as padding (edge to edge is enforced there; `ci/mobile-host/src/test/mobilehost/MainActivity.java`). |
| 4 | Rotation | **works** + **host code** | Landscape and back: width 360 → 800 → 360 CSS px, no page reload, no `onError` (`http/result.json` `rotate`, `page-docx-landscape.png`). Host: `configChanges` covering orientation and screen size, or the activity is recreated and the page reloads (a reload ends the session; the idle close then saves). |
| 5 | Frame origins: page mode | **works** | The page origin is listed in `DOCSERVER_FRAME_ORIGINS` (http run). Over https only `https://` (or localhost) page origins may be listed (`services/docserver/src/config.rs:661`): an https server cannot be embedded by a plain-http page (the container refuses to start with such a list; measured). |
| 6 | Frame origins: inline with `baseUrl` = the server | **works** | The page has the server's own origin, which the entrypoint always adds (`packaging/docserver/entrypoint.sh:102`); http and https runs needed no frame setting for it. |
| 7 | Inline without `baseUrl` (opaque `null`) or with a `file://` base | **fixed** (with the switch) | Switch off: refused by `frame-ancestors` (console "Refused to frame"), as D3b says; before, the host page heard nothing (silent). Now api.js reports `onError` after 30 s ("the editor did not answer: is this page allowed...", `services/docserver/static/api.js:48`; `opaque-off/`). Switch on (`DOCSERVER_ALLOW_OPAQUE_ORIGIN=1`): the opaque page worked already; a `file://` page did not (the wrapper took only `http(s)` or `null`, silently). Now api.js names any non-web page origin `null` (`api.js:36`) and the wrapper, with the switch, accepts a non-web parent origin from `window.parent` (`editor.js:400`). Both pass open → edit → save (1, 6, 2) → export → reopen (`opaque-on/`). |
| 8 | Downloads and exports (`<a download>`, `blob:`) | **fixed** + **host code** | Before: an export from the editor (Export PDF, a picture, Save As another format) went to `/save` and failed (415, `onError`), and the History panel's copy was a `blob:` link, which a WebView drops. Now a file whose type is not the session's is an export: stored with a new route (`POST /ds/session/{sid}/export/{name}`, `services/docserver/src/api.rs:416`) and handed to the host as a link `/ds/exports/{sid}/{name}?t=` (10 min, purpose-bound token, attachment, `api.rs:456`), through the DocsAPI events `onRequestSaveAs` ({fileType, title, url}) or else `onDownloadAs` ({fileType, url}); with neither, api.js opens the link, which a browser downloads and a WebView hands to the app's `DownloadListener` (`api.js:69`, `editor.js:89,118,181`). Measured: page mode via `DownloadListener`, inline via `onRequestSaveAs` → the app's own download, PDF magic checked, the History copy byte-identical to what the host received (`http/result.json` `export`, `copy`; all four types for the copy). Host: a `DownloadListener` or the events. Without either, nothing happens and the page stays (`probes.json` `no_download_listener`): silent, by the platform. A script of the host page cannot read the link (the server refuses cross-origin requests, `services/convert-api/src/routes.rs:280`); a navigation, the app or a back end can. |
| 9 | File picker (Insert > Picture) | **host code**, works | The phone layout's Insert > Picture opens `<input type=file>`; the test app's `onShowFileChooser` answered with a picture and it was inserted (`probes/chooser-2.png`; accept list `.png,.jpg,...`). Without `onShowFileChooser` the WebView never opens a picker (Android documented behaviour; not measured). |
| 10 | Print | **broken** in a WebView | Docs prints a PDF in a hidden frame and calls `print()` (`upstream/wordcraft/apps/wordcraft-web/src/web.rs:739`); in the WebView the Print page's button showed no system dialog (`probes/print-1.png`). The phone layout does not offer Print (`phone-layout.md` 4); Export PDF is the working route. A host that wants printing uses Android `PrintManager` on the exported PDF. |
| 11 | Clipboard | **partly** | Async clipboard API absent over http (`clipboardApi: false` in every frame), present over https (`https/result.json` `frames`). Copy to the system clipboard needs https (README, plain-http list). Copy and paste inside the editor and paste from other apps were not exercised in the WebView: **unverified**. |
| 12 | `window.open`, links | **host code** | `window.open('https://example.org/help', '_blank')` from the editor frame with a user gesture made the WebView navigate the **main frame** (shouldOverrideUrlLoading, `mainFrame: true`); the test app kept the page because it returns `true` for foreign URLs (`probes.json` `window_open`). Without that, a hyperlink would replace the editor page. Sheets opens links this way (`upstream/gridcraft/apps/gridcraft-web/src/web.rs:204`). |
| 13 | DOM storage off (the WebView default) | **works** | `setDomStorageEnabled(false)`: `localStorage` is null in the editor frame, the editor opens with no console error (`probes.json` `dom_storage_off`). The guide still asks for it (settings such as the ribbon choice live there). |
| 14 | Storage partitioning, IndexedDB recovery in a cross-origin frame | **works** | No cookies anywhere (D3b); `localStorage` and `indexedDB` usable in all three frames in page mode (cross-origin) and inline mode (`frames`). Recovery copies go to the server (autosave), not to browser storage. |
| 15 | `postMessage` origin checks | **works** | api.js and the wrapper check origin and window both ways; inline mode = server origin everywhere; page mode = the listed page origin (`frames` show the ancestor chain). |
| 16 | WebGL | **works** | The editors draw in both nested frames on WebView 133 (all four types opened; WP4 measured WebGL2 in WebView 109). |
| 17 | Mixed content | **host code** (rules) | An https page cannot load `api.js` from an http server (WebView default `MIXED_CONTENT_NEVER_ALLOW`; Chromium blocks it): use https for both or http for both. An http page may embed an http server (http run); an https server accepts only https/localhost page origins (#5). Not run as a negative case. |
| 18 | Back key, app closed | **host code**, works | The test app calls `destroyEditor()` on Back: the host got status 2 at once (`probes.json` `back_key`). App killed with unsaved edits (no Back): the server's idle close sent status 2, 155 s after the kill (`app_killed`). |
| 19 | Secure context over http | **works** | Every frame `isSecureContext: false` over http, yet open, edit, save, export and reopen passed for all four types; nothing needs a secure context except the async clipboard (#11). |
| 20 | iOS WKWebView | **unverified** | No Mac here. The guide's Swift snippet is written from Apple's public API docs and not run. Whether a WKWebView inline page without a web `baseUrl` is opaque, and which origin WebKit reports for a custom scheme, stays open (D3b). |

Not fixed, seen on the way: the wrapper's bar (History button) takes one row above the Docs phone layout (about 35 CSS px of a 457 px
page with the keyboard up), and in the squeezed desktop layouts of Sheets and Slides at 360 dp the floating History button overlaps their
title row (`web/shell/history.css:65-66`, `http/page-pptx-edited.png`). Both are layout items for WP10, not WebView failures.

## 2. Fixes (smallest changes, drop-in contract kept)

- `type: "mobile"` → `phone=on` for Docs; layout only (item 1). An unsigned `type` is read because it grants nothing. **Withdrawn 2026-11-30** (owner): `type: "mobile"` gives the desktop UI; `?phone=on` on the editor URL stays a developer override.
- Exports and History copies reach the host through the DocsAPI's own events (`onRequestSaveAs`, `onDownloadAs`) or as a plain link the
  WebView can download (item 8). Server route needs `permissions.download`; with xdfu on it refuses a document with the grif (an export
  cannot be stamped). One export per session is kept (sealed at rest like the versions), the link dies with the next export or after 10 min.
- Opaque and `file://` host pages work with `allow_opaque_origin` (item 7); a page the server refuses to be framed by now gets `onError`
  instead of silence.
- No integrator code change beyond the public DocsAPI: a host that already handles `onRequestSaveAs` gets exports there; one that does not
  gets a download.

Tests: `services/docserver/tests/history.rs` (export link: attachment, UTF-8 name, no CORS, sealed at rest, wrong/foreign/session
token refused, replaced by the next export, bad names, audit without tokens; `download:false` refused and audited, view session with
`download:true` allowed), `tests/wp14.rs` (xdfu refusal), `ci/web-smoke/mobile-embed.spec.ts` (412 x 915 touch viewport: three `type`
cases with the phone layout reported by the editor, view stays view, export via plain download / `onRequestSaveAs` / `onDownloadAs`, no
callback from an export).

## 3. Rehearsal (generic integrator app on the emulator)

Generic integrator app: `ci/mobile-host/` (thin WebView app written here, MIT OR Apache-2.0, target SDK 35), backend
`ci/web-smoke/generic-host/host.mjs`, server image `hoshiya-docserver:p6-mobembed` (`packaging/docserver/build.sh`, this branch) started
fresh with the README quick-start settings only. Driver `ci/mobile-host/run.mjs` (`--scheme http|https`), probes `ci/mobile-host/probes.mjs`.
AVD `HRM_Pixel_8` at `wm size 540x1200`, density 240 (360 dp, DPR 1.5).

| Run | docx | xlsx | pptx | pdf |
|---|---|---|---|---|
| http, page mode | Gboard edit; callbacks 1, 6, 2; Export PDF via DownloadListener (31,561 B); copy = host bytes; reopen shows it; rotation | edit by CDP keys (keyboard did not come up at the tap point); 1, 6, 2; copy; reopen | new slide (CDP keys, no text target); 1, 6, 2; slides 1 → 2; copy; reopen | rotate (palette, CDP keys); 1, 6, 2; copy; reopen |
| http, inline (`type: "mobile"`, `onRequestSaveAs`) | Gboard edit; 1, 6, 2; Export PDF via event (31,574 B); copy; reopen | **Gboard** edit in A1; 1, 6, 2; copy; reopen | as page | as page |
| https, inline | Gboard; 1, 6, 2; export via event (31,552 B); copy; reopen | Gboard; 1, 6, 2; copy; reopen | 1, 6, 2; copy; reopen | 1, 6, 2; copy; reopen |
| opaque, switch off / on | `onError` after 30 s / full pass | | | |
| `file://` base, switch off / on | `onError` after 30 s / full pass (was silent before the fix) | | | |

Open to `onDocumentReady`: 12-18 s (http), 10-12 s (https), on the emulator's software GL (indicative only). Server log: 0 tokens in
every run. Playwright `mobile-embed.spec.ts`: 7 of 7 over http and over https; the generic spec `generic.spec.ts`: 8 of 8 on the same image.

Recordings (on E:, SHA-256 in `docs/phase6/evidence/mobile-embed/SHA256SUMS`): `E:/office-target/p6-mobembed/run-http-2026-11-29T20-41-59/rec/`,
`run-https-2026-11-29T20-57-40/rec/`, `run-http-2026-11-29T21-03-22/rec/` (opaque and file with the switch).

### 3.1 Addendum 2026-12-01: the rehearsal again in the desktop UI (branch `p6-desk-check`)

Why: item 1 and 2 of the survey changed on 2026-11-30 (desktop UI by default, `type: "mobile"` adds nothing). The table above was measured with the phone layout. Same driver, same emulator, now with the desktop UI.

Setup: server image `hoshiya-docserver:p6-desk` (404 MB, `OFFICE_TARGET=E:/office-target/p6-desk TAG=p6-desk SKIP_FAKEHRM=1 packaging/docserver/build.sh`) built from this HEAD with the `p6-recheck` dists (p6-narrow + p6-openfix) copied into its own target;
started fresh by `ci/mobile-host/run.mjs` with the README quick-start settings only. `run.mjs` now takes `MH_TARGET` (the directory for its run files; the default is unchanged). `HRM_Pixel_8` at `wm size 540x1200`, density 240 (360 dp, DPR 1.5),
Chrome 158, Android System WebView 157 (the earlier run had 133), Gboard 15.1. Evidence: `docs/phase6/evidence/desktop/mobile-embed/` (`http/`, `https/`, `probes/`), recordings on `E:/office-target/p6-desk/mh/` with SHA-256 in `docs/phase6/evidence/SHA256SUMS`.

| Run | docx | xlsx | pptx | pdf |
|---|---|---|---|---|
| http, page mode | Gboard edit (keyboard up: top page 457 CSS px, the typed word above it, desktop UI); callbacks 1, 6, 2; Export PDF via `DownloadListener` (31,779 B, `%PDF`); History copy = host bytes; reopen; rotation 360 to 800 to 360 CSS px, no `onError`; open 19.8 s | CDP keys (no keyboard at the tap point, as before); 1, 6, 2; copy; reopen; 12.4 s | new slide (CDP keys); 1, 6, 2; slides 1 to 2; copy; reopen; 14.8 s | rotate pages (palette, CDP keys); 1, 6, 2; copy; reopen; 15.1 s |
| http, inline (`type: "mobile"`, `onRequestSaveAs`) | Gboard; 1, 6, 2; Export PDF via the event (31,801 B); copy; reopen; 17.3 s | Gboard in A1; 1, 6, 2; copy; reopen; 11.7 s | 1, 6, 2; slides 2 to 3; copy; reopen; 16.8 s | 1, 6, 2; copy; reopen; 20.3 s |
| https, inline | Gboard; 1, 6, 2; export via the event (31,548 B); copy; reopen; 11.6 s | Gboard; 1, 6, 2; copy; reopen; 10.1 s | 1, 6, 2; copy; reopen; 12.4 s | 1, 6, 2; copy; reopen; 9.3 s |

All 12 items: save callback 6 with the saved bytes, the copy the app received is byte-identical to what the host stored (SHA-256), close gives status 2, the reopen shows the edit with no error, **0 tokens in the server log** (http and https). In every frame `phone` is `null`:
the editor got no `phone` parameter and showed the desktop UI (`http/page-docx-edited.png`, `https/inline-docx-edited.png`). Open to `onDocumentReady` 9-20 s on the emulator's software GL (indicative only), about the same as the phone-layout run (10-18 s).

Playwright `ci/web-smoke/mobile-embed.spec.ts` against the same image through `packaging/docserver/rehearse-generic.sh` (`CONFIG=playwright.mobile-embed.config.ts`, `IMAGE=hoshiya-docserver:p6-desk`): **7 of 7 over http (54.6 s) and 7 of 7 over https (57.4 s)**, 0 tokens in the server log both times; the export PDF is 31,524 B in all three export cases.

Probes (`ci/mobile-host/probes.mjs`, `docs/phase6/evidence/desktop/mobile-embed/probes/probes.json`), against the same image: DOM storage off: opens, `localStorage` null, no console error (same); no download listener: the app stays, the navigation is seen (same);
`window_open`: the main frame navigates, the test app keeps the page (same); Back: statuses 1, 2 at once (same); app killed with unsaved edits: the idle close sent status 2 after 186 s (155 s before); print: no system dialog (same).
**File chooser: not re-measured.** The probe taps the phone layout's bottom bar (Insert) to reach Insert > Picture; the desktop UI has no such bar, so the tap reached nothing (`chooser: []`). The ribbon route (Insert tab, Pictures) is not driven yet: survey item 9 stays "host code, works" from the phone-layout run and is **unverified in the desktop UI**.

Not re-run: opaque and `file://` base cases (they do not depend on the layout), iOS. Containers (`mh-docserver`, `mh-app`, `qs-docserver`, `qs-app`), their volumes and networks were removed; the image tag `hoshiya-docserver:p6-desk` is kept.

## 4. What stays open

- iOS WKWebView (no Mac), a real phone (B-10), OEM keyboards, older WebViews (WP4 ran 109 for the inline shape before these fixes).
- Sheets, Slides and PDF phone layouts (WP10); Sheets typing came up with Gboard only where the tap opened the cell editor; Slides and PDF
  edits on a phone were made with CDP keys, not touch UI.
- `downloadAs()` (host-initiated) stays unsupported (throws); the user's exports are what reach the host.
- Print in a WebView (item 10).

## 5. Security review (2026-11-30, branch `p6-mobembed-sec`)

An adversarial review of the export routes, the wrapper and `api.js`.
- **Medium, fixed (1425f7fb):** the export route let any session holder put a file with any extension on the server origin and
  hand out the link for 10 minutes. Examples: `setup.exe`, `.hta`, and a name using U+202E to show `.pdf` for an `.exe`. Now the
  names are limited to the formats the editors hand over (`EXPORT_EXTS`), and direction and invisible characters are refused
  (`hidden()`). Test: `services/docserver/tests/history.rs` `an_export_name_is_a_document_type_without_direction_tricks`, which
  fails without the fix.
- **Low, open:**
  - (1) An export link stays valid up to 10 minutes after its session closes. This is the same as the file token, and it lets
    the app download right after the user leaves.
  - (2) The export audit line names the file. This matches the session line, which already logs the title.
  - (3) The token is in the URL. It lands in download history, the host's logs and any front proxy's access log; in plain-http
    mode it can also be read on the wire, as the plain-http rows in `docs/phase5/gate-security.md` say.
  - (4) An export with the same file type as the session (a docx copy in a docx session) goes through `/save` and becomes a new
    version, with every save check intact.
  - (5) xdfu checks the stored document, not the uploaded export bytes. The exporter already holds that working copy.
    **Fixed 2026-12-09 (gate review D3, branch `p6-dsfix`):** with xdfu on, a docx/xlsx/pptx export body is checked itself, and a
    recovery copy newer than the last version is checked as well. Left: a pdf, picture or text export of edits newer than the last
    autosave (no pdf tool in the server).
- **Phase 6 gate review (2026-12-03), fixed 2026-12-09 (branch `p6-dsfix`):** D1, an export link is served only under the name its
  token was minted for; D2, `EXPORT_EXTS` holds only the types the editors hand over (no `docm`, `dotm`, `xlsm`, `htm`, nor the types
  Sheets and Slides download in the browser themselves) and the body must be of its type (`ooxml::check_export`).
- **Holding:**
  - The token cannot be replayed for another session or file, or used for another purpose (purpose, sid and digest bound;
    HMAC-SHA256).
  - An export needs the `download` permission and is refused for a document with the grif.
  - An export never writes a version or a callback.
  - The size cap and the free-space floor apply.
  - `Content-Disposition` is RFC 8187 encoded.
  - The postMessage target is the named host origin. With `allow_opaque_origin` off, frame-ancestors is unchanged.
  - `type:"mobile"` changes nothing: the desktop UI, made for a narrow screen, as for every type (owner 2026-11-30); the user may pick the Docs phone layout.
