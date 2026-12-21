# Phase 10 WP10: triage of the open Low and Info security findings

| | |
|---|---|
| **Status** | Read-only triage on `phase-10` 850bb56e, 2026-12-21. Nothing else in the repo changed, nothing committed. |
| **Rule** | P10-O10: small Lows are fixed with a test, the rest are documented with a reason. The gate needs no open High and every Medium fixed. |
| **Sources** | `area-a-server.md`, `area-b-convert-supply.md` and `area-c-clients.md` (this folder); `docs/phase7/gate-review.md:73-92` (L1-L17); `docs/phase9/wp12-security.md:39-44`; `docs/phase9/wp8.md:161-163`. |
| **Already fixed (not listed)** | A1-A6 (`docs/phase5/p10-sec-a-fixes.md`, `docs/phase9/p10-sec-a-fixes.md`); B1-B7 and the converter-script half of U3 (`docs/phase4/p10-sec-b-fixes.md`); U1, U2, U4-U8 (`docs/phase4/p10-sec-u-fixes.md`, and `docs/phase9/p10-u1-docserver-mem.md` for the docserver half of U1); C1/C2 (`docs/phase7/c1-c2-fix.md`); L17. |
| **"Small"** | Under about half a day with its test, and a low regression risk. |

Every cited line was read on this head (`file:line` = 850bb56e).

## 1. One item is higher than Low: the rest of U3 (Medium, still open)

`p10-sec-b-fixes.md` fixed U3 only for the scripts we generate. It left the direct CLI calls "to the upstream CLI patch (other agent)".
That patch is not in the queue: `patches/pdfcraft/` stops at 0940 (JPX), and `patches/REGISTER.md` has no JS or XFA row.

- **Converter.** These calls still open a user's PDF with JS on:
  - `pdf-cli text <input>` for pdf to txt (`services/convert/src/plan.rs:641`).
  - `pdf-cli info <pdf>` in the PDF check (`services/convert/src/job.rs:713`, `:717`).
  - `info`/`text` in XDFU (`xdfu.rs:608`, `:614`).

  On open, the engine runs the XFA scripts unless `js_off` is set (`upstream/pdfcraft/crates/engine/src/lib.rs:3467`). B4's OS memory limit now stops the 24 GB `repeat` (exit 5). The rest is not contained: an untrusted script still runs server-side and can change the extracted text.
- **Viewers.** The boa built-ins (`String.prototype.repeat`, `padStart`/`padEnd`, `Array.prototype.join`) still allocate without a cap (`crates/js/src/lib.rs:1123`, `xfa.rs:1452`, `:1460` create plain `Context::default()`). A 1 KB PDF crashes the web PDF tab or commits many GB in the desktop app. This is the same class as U5, U7 and U8, which were rated "Medium (editors)" and fixed.
- **Fix: batch 3.** Two carried pdfcraft patches:
  1. The CLI's `info`, `text` and `render` subcommands open with JS off.
  2. A prelude in `crates/js` that throws when a `repeat`/`pad*`/`join` result would pass a string cap. The existing FormCalc `MAX_STRING` is the model.

Borderline: **C3** is filed as Low, but it fits area A's Medium wording ("an authorised actor ... degrades other users' documents in a bounded way"). An edit-level member can crash every other member's tab. It is in batch 4 either way.

## 2. Triage table

Legend: **F** = fix now (batch number in brackets); **D** = document.

### Area A (server)

| Id | Sev | Still open at | Decision | Branch / where the doc line goes | Fix (1-3 lines) or reason |
|---|---|---|---|---|---|
| A7 | Low | `packaging/docserver/README.md:164` (nginx line: no `Host`, no `X-Forwarded-*`) | **F [5]** | phase-9 (line from d2c6eb01) | Add `proxy_set_header Host $host; proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for; proxy_set_header X-Forwarded-Proto $scheme;`. Test: WP12 runs once through nginx and once through Traefik with `wss://` (the proxy path was never run). |
| A8 | Info | `README.md:15-27` (quick start: no `--read-only --cap-drop ALL --security-opt no-new-privileges`; `JWT_SECRET` in env) | **F [5]** | phase-5 (56b51ac7) | Add the three flags and `--tmpfs /tmp:size=256m,uid=10002,noexec,nosuid` (a read-only root needs the tmpfs). Show `JWT_SECRET_FILE` first and keep `JWT_SECRET` as the ONLYOFFICE-compatible alternative. Test: WP12 runs the quick start as written. |
| A1 residual | (Medium fixed) | `docs/phase9/p10-sec-a-fixes.md` "Limits" | D | Operator guide (WP7), sizing | Two rooms that both flood real new heads can still hold both engine slots. That needs real edits at the rate limit in two documents; the fix was one run per room. |
| S8 | Low | `domains/docs/crates/docs-coedit/src/policy.rs:539` (imported slot-0 records kept as sent) | D (owner decision) | Operator guide, co-editing: give untrusted people comment/review level | Needs the server to hold the model, or the seed file's records. |
| S12 | Low | `services/docserver/src/sessions.rs:168` (session lives to `exp`, max 12 h; no drop command) | D (owner decision) | Operator guide, integration: sign configs with a short `exp` when revocation matters | Needs a CommandService-style `drop` API, which is a new server feature. |
| S13 | Info | `coedit/room.rs:841` (`peer_json`) | D (accepted) | Operator guide, co-editing | Same as ONLYOFFICE. |
| S6 rest | Low | `coedit/mod.rs:543-546` (a repeated `hello` still writes an audit line and a `joined`) | D | Operator guide, audit log | Bounded by the request rate; a re-join is how a client reconnects. |
| p9 L5 | Low | `docs-coedit/src/policy.rs` (a resend ack after compaction carries no steps; `dateUtc` of an edited imported comment is not restored) | D | Release notes, known limitations | Needs the stamped form kept past compaction, which is a room-format change. Only that one client's copy is affected, never the server-built final file (S7). |
| p9 L6 | Low | `coedit/live.rs:62-81` (every refusal is audited and ends the socket) | D | Operator guide, audit log | Bounded by the connection rate. |
| p9 L7 | Low | `coedit/mod.rs:419-420` (protection is read from the seed only) | D | Release notes | The server has no model. A protected document takes no co-editing (WP9), and the room enforces protection from the next room. |
| Plain-http residuals (P5 S1/S11/S24, S13, S14, S17; P9 `ws://` token) | Low | `README.md:37-47` already warns | D (already done; P10-O14) | Nothing new | Owner decision: plain http is allowed, as in ONLYOFFICE. |

### Area B (converter, hostile files, supply chain)

| Id | Sev | Still open at | Decision | Branch / where the doc line goes | Fix (1-3 lines) or reason |
|---|---|---|---|---|---|
| U3 rest | **Medium** | See section 1 | **F [3]** | phase-4 (carried pdfcraft patches) | See section 1. Test: `pdf-cli text xfa-one.pdf` and `info` peak under 200 MB with no script run; a js unit test checks that `'x'.repeat(1<<30)` throws. |
| U14 | Low | `upstream/deckcraft/crates/pdf/src/lib.rs:550` **and** `upstream/wordcraft/crates/pdf/src/lib.rs:1500-1505` (the review did not check wordcraft; it also passes any scheme) | **F [3]** | phase-4 (two carried patches) | Emit a URI action only for http, https and mailto: use the existing `wordcraft_doc::link::is_safe_href` (already used in `formats/src/latex.rs:328`) and `deckcraft_anim::show::safe_url` (`anim/src/show.rs:35`), or copy its 3-line rule. Test: a slide/paragraph link `javascript:x` and `file:///c:/` exports with no `/URI`, while https still does (next to `wordcraft/crates/pdf/src/tests.rs:159`). |
| U9 | Low | `pdfcraft/crates/cos/src/object.rs:160` (1 GiB per stream, no per-document budget) | D | Release notes, known limitations ("a crafted file can make an editor slow") | CPU only. The job timeout (`exec.rs`) and B5's output cap stop it in the converter; in an editor only the user who opens the file is affected. Upstream-only; carry when upstream reports are allowed. |
| U10 | Low | `gridcraft/crates/xlsx/src/xls/records.rs:116-119` (`remaining()` sums every part), `xls/mod.rs:379-381` | D | Same | Same reason. Quadratic only in CONTINUE records; bounded by the job timeout. |
| U11 | Low | `gridcraft/crates/engine/src/cmd/print.rs:1255-1262`, `:1300` (decoded again for every anchor) | D | Same | CPU only, and only on Sheets PDF export. Already capped at 60 Mpx and thumbnailed. |
| U12 | Low | `deckcraft/crates/format/src/lib.rs:26-30`, `engine/src/cmd/file.rs:161` (sniffed native loader, 2 GiB/4 GiB caps) | D | Same | In the converter, `scan.rs` and B4's OS limit bound it. In the editors it is self-inflicted (own file). Lowering the caps could reject real native decks; that needs an upstream decision. |
| U13 | Low | `wordcraft/crates/formats/src/html.rs:1263` (`rowspan` up to 1000), `:995` | D | Same | Linear and not zipped, so an editor tab needs about 5 MB of HTML to reach 4 GB. The converter is bounded by B4. A cell budget touches the Docs wasm (about 3.6 KB headroom). |
| SC1 | Low | `packaging/docserver/install.sh:364-365` (`docker load` with no digest check) | D | Operator guide, install ("check `sha256sum -c SHA256SUMS`, or pull by `name@sha256:`"); `RELEASING.md` (publish the image digest) | `install.sh` downloads nothing. Integrity belongs at the download step, where WP11's SHA256SUMS applies. An optional flag that nobody passes adds nothing over the documented check. |
| SC2 | Low | `Dockerfile:5`, `Dockerfile.fake-hrm:2`, `sidecars/*/Dockerfile` (digest-pinned, no scanner) | D | `RELEASING.md` release checklist: trivy/grype on each image, then a base-digest bump | Needs a scanner and network access (this PC's containers sit behind the TLS proxy). Release-WP work. |
| SC3 | Low | `.github/actions/setup/action.yml:19-24` (`stable`, `tool:` with no versions), `ci.yml:126` (`curl \| bash`) | D | CI enablement checklist (header of `.github/workflows/ci.yml`, or `RELEASING.md`): pin `tool@ver` from `scripts/tools.lock`, hash the actionlint archive | CI is `workflow_dispatch` only, there is no remote, and enabling it needs the owner's OK. A pin cannot be proven without a runner. Do it in the same change that enables CI. |
| SC4 | Low | `deny.toml:43,45`, `ci/deny/*.toml:45-49` (`yanked = "warn"`, `db-path = "E:/..."`); `Cargo.lock:1005` serde 1.0.229 | D | CI enablement checklist | The yank status needs an online check (not verified). Domain locks are upstream-pinned (lockdiff gate), so `deny` there waits for an upstream sync. `db-path` only matters on a Linux runner. |
| SC5 | Low | `ci/deny/pdf.toml:56-57` (RUSTSEC-2026-0382/-0383 ignored until "next upstream sync"); no expiry on any ignore | **F [3]** for the two TLS crates; D for the expiry | phase-4 (carried pdfcraft lock patch, as the `0925-0928` lock patches); expiry: CI enablement checklist | Bump `rustls-webpki` 0.103.15 to 0.103.16 and `webpki-root-certs` 1.0.9 to 1.0.10 (patch-level) in `upstream/pdfcraft/Cargo.lock` through the queue, and drop the two ignores. Test: `cargo deny check advisories` for pdf passes without them; the pdf crates build. cargo-deny has no expiry field, so the expiry needs a `ci.sh` date check, which is CI work. |
| SC6 | Low | `ci/deny/{docs,pdf,sheets,slides}.toml:35` `wildcards = "warn"` against `deny` in root/services; only `services.toml:13` has `targets` | D | CI enablement checklist | The `warn` is deliberate (comment at `:34`: generated domain manifests lack `publish = false`). That is policy drift, not exposure. |
| SC7 | Low | `install.sh:396`, `compose.yml:30` (`--tmpfs /tmp:size=256m,uid=10002`) | **F [5]** | phase-5 (d5254338, bbcf5133) | Add `,noexec,nosuid` to both. Nothing runs from `/tmp`: the entrypoint writes only config there (`entrypoint.sh:23-24`), and the tools run from `/app`. Test: `install.sh --dry-run` prints the flags; one `rehearse-generic.sh` (or WP12) start proves the container still boots. |
| SC8 | Low | `compose.yml:13` (`traefik:v3.1` tag), `rehearse*.sh` (`chmod 644`), `rehearse-dropin.sh:157` (docker.sock) | D | Operator guide: one line saying `compose.yml` and `rehearse*.sh` are test harnesses, not deployment recipes | Never shipped, and `compose.yml:1` already says "Local rehearsal". 644 is needed: uid 10002 in the container reads files that the host user made. |
| Info: soffice macros | Info | `sidecars/soffice/worker.py:18` | D | None (`Dockerfile:1` already says "TEST ONLY ... Nothing in the product calls it") | Not in the product. |
| Info: healthz auth_rl | Info | `services/convert-api/src/routes.rs:442` | D | None | The secret is 32 bytes or more, so brute force is not a concern. |

### Area C and the carried Phase 7 plugin Lows

| Id | Sev | Still open at | Decision | Branch / where the doc line goes | Fix (1-3 lines) or reason |
|---|---|---|---|---|---|
| C3 | Low (borderline Medium, section 1) | `services/docserver/static/coedit.js:77-108` (one DOM item per notice, `area.value +=` within 2 s); `domains/docs/crates/docs-coedit/src/client.rs:112`, `:358` (`notices` Vec: pushed, never read or drained), `:111`, `:285`, `:429` (`dropped`) | **F [4]** | phase-9 (5d40b2b7, 9b44b347) | `told()` keeps the last 20 items, cuts each text at 4 KiB and shows one "more were dropped" line. `client.rs` keeps `notices`/`dropped` to the last 64 (or stops storing `notices`, since nobody reads it). Test: a `client.rs` unit test with 10,000 notices stays at the cap; `coedit-docs.spec.ts` sends 500 large notices from a second session and the panel holds at most 20 items. Check the co-edit wasm (32,105 B headroom). |
| C4 | Info | Editor CSP: `suite-serve/src/lib.rs:129-150` | D, as a WP3 check | WP3 header script: assert that the editor `script-src` has no `'unsafe-*'` except `'wasm-unsafe-eval'` | No finding, only a lock on what holds today. |
| C5 | Info | `README.md:241` says "removes the frame check for everyone" but not that `editor.js:28`/`:457` then posts to `'*'` | **F [5]** | phase-6 (3fde140b) | One sentence: with the switch on, any site can frame the wrapper and receive its events and export links. Doc-only (D3b is an owner decision). |
| C1/C2 R4 | Low (accepted) | `docs/phase7/c1-c2-fix.md` R4 | D | Operator guide, MSI section: "a user can make the install stop (a stated reason in the MSI log); remove the named entry and run it again" | A handle held without share-delete, a planted `policy.toml` or a re-create loop each stop the install with a reason. That is fail-closed, not an escalation. |
| L1 | Low | `domains/docs/crates/docs-plugins/src/exec.rs:247` (`join_next_undo` after `textmap.apply`) | D | Release notes (plugins): "the first edit after a plugin's text change can join its undo step" | Correctness, not security. `Session.join_next` is private upstream (`wordcraft engine session.rs:329`), so clearing it needs a wordcraft API patch in the Docs wasm (about 3.6 KB headroom). |
| L2 | Low | `docs-plugins/src/lib.rs:127-140` (slots refilled in order) | D | `docs/plugins.md` security section (`:648-663`) | A one-frame window, and the command runs with its own plugin's rights (no gain). Binding by id, as `plugin-adapter` does, is a Docs wasm change for no security gain. |
| L3 | Low | `docs-plugins/src/bridge.rs:111-135` (the lock is `protection = readOnly`) | D | Release notes (plugins): "typing in an editable range during a plugin call may be lost" | Correctness. The tighter `protect::set_host_read_only` (`wordcraft cmd/protect.rs:210`) also refuses the plugin's own changes and Undo, so it is not a drop-in. |
| L4 | Low | `bridge.rs:34`, `:394-395` (60 s total cap since p9-sec L1; no round count, no switch-off count, `answer()` at `:289` without an `enabled` re-check) | D | `docs/plugins.md` security section | Defence in depth: `host.js` enforces each of these limits, and the 60 s total cap closed the unbounded case. |
| L5 | Low | `crates/plugin-api/src/textmap.rs:184-203` (`Apply::decode` allocates about 24 B per input byte before any check); callers `domains/docs/crates/docs-plugins/src/exec.rs:265`, `crates/plugin-adapter/src/exec.rs:187` (both hold the map) | **F [1]** | phase-7 (123ffbe7) | `Apply::decode_for(bytes, &map)`: refuse when `np` differs from the map's paragraph count, or `ns` from that paragraph's segment count, before `with_capacity`. Both callers pass `map`. Test in `crates/plugin-api/tests/api.rs`: a 32 MiB blob of `None` segments against a one-paragraph map is refused, with no large allocation. |
| L6 | Low | `crates/plugin-host/src/net.rs:85-87` (`to_socket_addrs`, no DNS timeout); `:162-165` (read timeout set once); read loop `:193-205` | **F [1]** | phase-7 (16481520) | Re-arm `set_read_timeout(left()?)` before each `read` in the loop. Resolve on a helper thread with `recv_timeout(left)`, and on a timeout answer "the request timed out". Test: a resolver that sleeps 30 s fails at `TOTAL`, and a server that sends one byte every 5 s is cut at `TOTAL`, not 2x. (Counting fetch timeouts toward the switch-off stays documented with L4.) |
| L7 | Low | `crates/plugin-host/src/lib.rs:178-179` (`Module::new` unbounded) | D | `docs/plugins.md:661-663` (already names "an out-of-process host" as the hardening) | Packages are SHA-pinned or installed by the user, and compile runs on its own thread at load. wasmtime has no compile budget, so a real bound needs a separate process. |
| L8 | Low | `net.rs:44-73` (no 198.18/15, 192.0.0/24, TEST-NETs, 64:ff9b:1::/48, Teredo, ISATAP, SIIT) | **F [1]** | phase-7 (16481520) | `blocked_v4`: add 192.0.0.0/24, 192.0.2.0/24, 198.18.0.0/15, 198.51.100.0/24, 203.0.113.0/24. `blocked_v6`: block 2001::/32 (Teredo), 64:ff9b:1::/48, `embedded(12)` for ISATAP (`s[5]==0x5efe`, `s[4]` 0 or 0x0200) and SIIT (`::ffff:0:a.b.c.d`). Test: next to the `net.rs` tests (`:388+`), one address per range is blocked and a public one passes. |
| L9 | Low | `web/plugins/host.js:219-220` (`arrayBuffer()`, then slice) | **F [1]** | phase-7 (74d17bcc) | Read `r.body.getReader()` until `FETCH_BODY + 1` bytes, then `cancel()`. Test in `ci/web-smoke/plugins-host.spec.ts`: a routed 50 MB answer returns 1 MiB, and the page's heap stays far below 50 MB. |
| L10 | Low | `crates/suite-core/src/plugins.rs:891-893`, `:920` (no old copy, so "unchanged"); Android `packaging/android/src/office/android/Plugins.java:208-217`, `:162`, `MainActivity.java:359` (`plugins_enable` for any id) | **F [2]** | phase-7 (79603cce, f6490915) | Desktop: `changed = old.is_empty() \|\| old.iter().any(..)`. Android: `changed = !dir.isDirectory() \|\| ...`, and `plugins_enable` refuses an id that `list()` does not hold. Test: a suite-core unit test: an `enabled`/grant entry left for an id that is not installed is cleared by the first install. Android: one case in `scripts/mobile/android-plugins.mjs` (an AVD is available). |
| L11 | Low | `plugins.rs:891-893` (compares the manifest hash only); `Plugins.java:212-213` | **F [2]** | phase-7 | Desktop: also `p.signer != pkg.signer` (the `Package.signer` field exists, `plugins.rs:127`). Android: write the signer into `install.toml` (`record(..)`) and compare it as well. Test: the same manifest with a new wasm that is unsigned, or signed by another key, is installed switched off with its grants cleared. |
| L12 | Low | `plugins.rs:459-484` (`as_bool().unwrap_or(true)`; unknown keys ignored) | **F [2]** | phase-7 (79603cce) | A `[plugins]` key that is present but not a bool, a non-string `trusted_keys`, an unknown key in `[plugins]`, or a top-level key other than `plugins` all give `Policy::closed()`. This matches `docs/plugins.md:404`. Test: `user_install = "false"` and `[plugin] user_install = false` both give the closed policy. |
| L13 | Low | `crates/suite-core/src/settings.rs:9`, `:521-540` (read-modify-write with no cross-process lock) | **F [3]** | **phase-4** (settings.rs is from c120e798; the plugin impact arrived in Phase 7) | Take `std::fs::File::lock()` (std, stable since 1.89; the toolchain is 1.97) on `settings.toml.lock` around read, `f` and write. Treat `ErrorKind::Unsupported` as no lock (wasm32). Test: 8 threads, each with its own handle, set 8 different keys 50 times; every key is present at the end. |
| L14 | Low | `services/docserver/src/routes.rs:57-60`, `plugins.rs:56-68` (`shortcut:` comment) | D | `docs/plugins.md` (server section `:410-431`) and the operator guide: "the editor page's `connect-src` lists every provider's grants; each plugin still reaches only its own" | The policy is fixed before the session, and so before the provider, is known. A per-provider page needs the provider in the URL, which is an API change. The page host still enforces each plugin's own grant. |
| L15 | Low | `services/suite-serve/src/main.rs:181-183` (`is_none_or`: the pin is optional) | **F [2]** | phase-7 (9a55943c) | `is_some_and(\|h\| *h == e.package.sha256)`, with a "left out: no sha256 pin" message, as P7 decided ("SHA-256 pin required"). Fix the doc comment at `:90-92` and the `docs/plugins.md` line for the web host. Test: in `main.rs` tests (`:249+`), an enabled plugin without a pin is left out. |
| L16 | Low | `crates/plugin-api/src/allow.rs:131` (Docs `denied_keys` = `detect`, `includeTextBoxes`) | **F [1]** | phase-7 (123ffbe7) | Add `"lockEdit"` to the Docs `denied_keys`. `plugins/template-fields/src/lib.rs:212`, `:481` use `lockDelete` only, so they stay allowed. Test: `developer.properties {lockEdit:false}` is refused and `{lockDelete:true}` is allowed. |

## 3. Counts

| | Fix now | Document |
|---|---|---|
| Low | 15: A7, C3, SC5 (crate bumps), SC7, U14, L5, L6, L8, L9, L10, L11, L12, L13, L15, L16 | 24 |
| Info | 2: A8, C5 | 4: S13, C4, the two area B Infos |
| Residuals of fixed items | - | 2: A1 residual, C1/C2 R4 |
| Medium (rest) | 1: U3 rest (section 1) | - |
| **Total** | **18** | **30** |

**The 30 "document" rows:**

- **Area A:** A1 residual, S6 rest, S8, S12, S13, p9 L5, p9 L6, p9 L7, and the plain-http residuals.
- **Area B:** U9, U10, U11, U12, U13, SC1, SC2, SC3, SC4, SC6, SC8, and the two area B Infos.
- **Area C and plugins:** C4, C1/C2 R4, L1, L2, L3, L4, L7, L14.

SC5's expiry part rides on the CI checklist and is not counted separately.

**Doc lines by destination:**

| Destination | Items |
|---|---|
| Operator guide (WP7, `docs/ops/` with the docserver README as its entry) | A1 residual, S6, S8, S12, S13, p9 L6, SC1, SC8, L14, C1/C2 R4 |
| Release notes, known limitations (WP11) | U9-U13, p9 L5, p9 L7, L1, L3 |
| `docs/plugins.md` security section | L2, L4, L7, L14 |
| `RELEASING.md` | SC1 (publish the digest), SC2 |
| CI enablement checklist (`ci.yml` header or `RELEASING.md`) | SC3, SC4, SC5 expiry, SC6 |
| WP3 header script | C4 |

## 4. Work batches

No two batches touch the same file. Each batch works on its own feature branch from the branch named, and merges forward in the usual order
(phase-4 → 5 → 6 → 7 → 9 → 10). Batches 1 and 2 both sit on phase-7 but share no file.

| Batch | Branch | Items | Files (all `file:line` on this head) | Tier |
|---|---|---|---|---|
| **1. Plugin runtime** | `phase-7` | L5, L6, L8, L9, L16 | `crates/plugin-api/src/textmap.rs:184-203`, `crates/plugin-api/src/allow.rs:131`, `crates/plugin-api/tests/api.rs`; `domains/docs/crates/docs-plugins/src/exec.rs:265`; `crates/plugin-adapter/src/exec.rs:187`; `crates/plugin-host/src/net.rs:44-73`, `:85-87`, `:162-165`, `:193-205`; `web/plugins/host.js:216-220`; `ci/web-smoke/plugins-host.spec.ts` | builder |
| **2. Plugin store and policy** | `phase-7` | L10, L11, L12, L15 | `crates/suite-core/src/plugins.rs:459-484`, `:891-893`, `:920`; `packaging/android/src/office/android/Plugins.java:162`, `:208-217`; `packaging/android/src/office/android/MainActivity.java:359`; `services/suite-serve/src/main.rs:90-92`, `:181-183`; `docs/plugins.md` (web-host pin line); `scripts/mobile/android-plugins.mjs` | builder |
| **3. Engines, shared crate** | `phase-4` | **U3 rest (Medium)**, U14, SC5 (TLS crates), L13 | Carried patches: pdfcraft (CLI `info`/`text`/`render` with JS off; `crates/js/src/lib.rs:1123`, `xfa.rs:1452`, `:1460` built-in caps; the `Cargo.lock` bump), wordcraft (`crates/pdf/src/lib.rs:1500-1505`), deckcraft (`crates/pdf/src/lib.rs:550`); `patches/REGISTER.md`; `ci/deny/pdf.toml:56-57`; `crates/suite-core/src/settings.rs:9`, `:521-540` | architect for U3 (the JS prelude has to cover the boa built-ins correctly), builder for the rest |
| **4. Co-edit notices** | `phase-9` | C3 | `services/docserver/static/coedit.js:77-108`; `domains/docs/crates/docs-coedit/src/client.rs:111-112`, `:276-285`, `:358`, `:425-429`; `ci/web-smoke/coedit-docs.spec.ts` | builder |
| **5. Packaging docs and flags** (one builder, in order) | `phase-5`, then `phase-6`, then `phase-9` | A8 + SC7 (phase-5), C5 (phase-6), A7 (phase-9) | `packaging/docserver/README.md:15-27`, `:241`, `:164`; `packaging/docserver/install.sh:396`; `packaging/docserver/compose.yml:30` | builder |

Notes for the builders:

- **Batch 3 and the queue.** Only batch 3 touches `patches/`. Number the new patches after the 0940/0941 series (wordcraft 0942, deckcraft 0942, pdfcraft 0941+), run `scripts/verify-queue.sh`, and apply the existing `0950-*-rustfmt` patches last as before.
- **Batch 3 and the size budgets.** The wordcraft PDF change lands in the Docs wasm, and the Docs default wasm has about 3.6 KB of headroom (`STATUS.md:9`). Run `sizes`.
- **Batch 1 and the size budgets.** The L5 and L16 changes also land in the Docs wasm, through `docs-plugins`. Run `sizes`.
- **Batch 4.** Check the co-edit wasm budget (32,105 B headroom).
- **Batch 5 merge order.** The phase-5 commit must merge forward before the phase-6 and phase-9 commits, so README hunks do not conflict. Its proxy (A7) and quick-start (A8, SC7) tests run in WP12.

## 5. Not verified here

- No code was built or run. Each "still open" is from reading the cited line on 850bb56e.
- U14 in Sheets: no PDF link export was found in gridcraft (`grep LinkAction`), so only Docs and Slides are listed.
- Whether serde 1.0.229 is really yanked (SC4) needs an online check.
- The U3 viewer impact in the web PDF editor (whether XFA scripts run on open there) is taken from the area B review; it was not re-run.
