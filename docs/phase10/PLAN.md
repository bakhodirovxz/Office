# Phase 10 (Release and operations): execution plan

> **Owner decisions and requirements in force**
> - **Phase 9 gate passed 2026-12-18** (owner "Go" in advance; `docs/phase9/gate-review.md` §11). Decisions 2-6 of §9: every
>   recommendation: **Phase 10 next**, Sheets/Slides co-editing (WP13/WP14) after v1; S9, S10, S11, F3b and the comment/review-only UI
>   as Phase 9 follow-ups (done and merged into `phase-9`: `b9f8c1b2`, `033adb42`); S8 and S12 stay documented; F10, F7, F8 accepted
>   for v1 with the seed-2 drop of 86 groups analysed as a follow-up; one WP10 series on the real phone when it arrives.
> - **The owner's Phase 10 decision in the brief: release channels and signing identities** (`docs/BRIEF.md:576`).
> - **No push, no remote repos, no releases, no deploys without the owner's explicit OK** (CLAUDE.md "Git"). Publishing goes only
>   through the sanitizing script (`docs/phase4/signing.md:55`). Nothing in this plan publishes by itself.
> - **Plain http allowed, as ONLYOFFICE does** (owner 2026-11-27); https stays the production recommendation. **Accounts optional**,
>   the HRM never required (owner 2026-10-21, 2026-11-24): every gate check uses the generic ONLYOFFICE-API host, never an HRM profile.
> - **Mobile:** APK to IT staff only, by sideload or MDM; the Android id `io.github.bakhodirovxz.hoshiya` is permanent once
>   published (`brand/brand.toml:90`); iOS deferred (Phase 6 O3, `docs/phase6/PLAN.md:479-480`).
> - **Licensing:** our layer MIT OR Apache-2.0; linked deps permissive only (`deny.toml:5`, `:13`); MPL-2.0 only for symphonia;
>   GPL/AGPL only as separate sidecar processes or containers. **Clean-room:** ops docs are written from our code and public API docs
>   only, never from ONLYOFFICE's or LibreOffice's text.
> - **Uzbek strings and texts:** review delegated to the agent, marked `reviewed:agent-<model>:<date>` (owner 2026-10-18).
> - **Evidence over assertion:** every claim below about the current state cites `file:line` on `phase-10` at `e84a1cd8` (= the
>   `phase-9` head), or is marked **projection**.

| | |
|---|---|
| **Status** | Plan, written 2026-12-19 on branch `phase-10` (cut from `phase-9` `e84a1cd8`). No product code. |
| **Inputs** | `docs/BRIEF.md` Phase 10 (:522-539), App. B (:576); `docs/phase1/SIZING.md` §2.9 (:391-407); `docs/phase9/gate-review.md` §8-11; `docs/phase7/gate-review.md` §2, §10; `docs/phase6/gate-review.md` §9; `docs/phase4/signing.md`; `docs/phase5/deploy.md`, `dropin.md`; `packaging/`, `sidecars/`, `services/suite-serve`, `.github/workflows/ci.yml`; `README.md`; `CODE-SIGNING-POLICY.md`. |
| **Exit gate (brief)** | **A fresh install from the docs works on a clean server, and the security review has no open high-severity finding** (`BRIEF.md:538-539`). Tasks (:528-536): signed desktop installers; Android APK/AAB and an iOS build; Docker images for the document server, the converter and the PDF sidecar; static web assets with correct headers; ops docs (install, upgrade, backup, monitoring); Uzbek user guide with screenshots; whole-system security review with fixes; release notes and versioning policy. |
| **Estimate** | **27 stream-days likely (18-41.5)**, plus a 6-day risk buffer; SIZING said 18/26.5/37.5 + 6 (`SIZING.md:391-407`). §6.1. |

---

## 0. New facts found while planning

| # | Fact | Evidence | Consequence |
|---|---|---|---|
| F1 | **The docserver image does not carry the co-edit engine tool, so co-editing is off by default in the image.** `build.sh` builds and copies only `docs-diff` and `sheets-diff` into `/app/diff`; the entrypoint turns co-editing on (`auto`) only when `/app/diff/docs-cli` exists. The README says the tool is "present in the image". The Phase 9 gate ran natively, never from the image (T4). | `packaging/docserver/build.sh:31`, `:33`; `entrypoint.sh:101-107`; `README.md:129`, `:135`, `:166`; `docs/phase9/gate-review.md:37` | WP2 adds `docs-cli` to the image; the gate's fresh install proves co-editing from the image (WP12). |
| F2 | **There is no converter image.** The docserver image sets the four domain CLIs to `unused`; `convert-api` exists as its own binary. Only two Dockerfiles exist besides the docserver's: `pdf2docx` (AGPL image) and `soffice` (test-only renderer). | `packaging/docserver/Dockerfile:15-16`; `services/convert-api/Cargo.toml:15-17`; `sidecars/pdf2docx/Dockerfile:1`; `sidecars/soffice/Dockerfile:1` | WP2 builds a converter image (`convert-api` + Linux CLIs + fonts). |
| F3 | **No image carries NOTICE or licence files.** The MSI installs `NOTICE`, both licences and a `licenses/` folder; the docserver Dockerfile copies the binary, dists and brand file only. | `packaging/windows/suite.wxs:69-71`, `:86`; `packaging/docserver/Dockerfile:8-12` | Distributing an image without notices breaks MIT/Apache attribution of our deps. WP2. |
| F4 | **Web assets are precompressed with brotli only.** `ServeDir::precompressed_br()` for editors and the shell; no gzip variant, no on-the-fly compression. Browsers advertise `br` only to secure origins (**projection**, not measured here), so a plain-http client may receive the raw Docs wasm (about 45.9 MB raw against about 10.0 MB brotli, `docs/STATUS.md:9`). | `services/suite-serve/src/lib.rs:194`, `:419-421` | WP3 measures it on plain http; if confirmed, add precompressed gzip. |
| F5 | **Cache and CSP rules already exist.** Hashed trunk files `public, max-age=31536000, immutable`, everything else `no-cache`; a CSP per editor; `X-Frame-Options` by mode; `application/wasm` on the plugin and dist routes; `convert-api` baseline headers (CSP, `no-store`, HSTS on https). | `services/suite-serve/src/lib.rs:178-196`, `:218-238`, `:359`; `services/convert-api/src/routes.rs:104-111`, `:146` | WP3 is a conformance check plus F4, not new header code. |
| F6 | **Backups of the data folder were decided against** (Phase 5 Q10: retention 7 days, "no backups of the data folder"; owner 2026-10-31 set 7 days for both). The server is not the system of record: the integrator's storage is. | `docs/phase5/PLAN.md:751`; `docs/phase5/deploy.md:188-194` | The backup doc covers secrets and config; the `/data` question for `history = "keep"` providers is P10-O8. |
| F7 | **Upgrade is documented in four lines and untested**; nothing marks the on-disk format of `/data` with a version (no format/schema version found by search in `services/docserver/src`). No docserver image was ever published, so there is no "previous release" image to upgrade from. | `packaging/docserver/README.md:342-346` | WP7 tests upgrade rc1 -> rc2 with live data and adds a format marker if the review finds none (small). |
| F8 | **Monitoring today = `/healthz` + the image `HEALTHCHECK` + log lines + the audit log in `/data`.** No metrics endpoint. | `packaging/docserver/Dockerfile:21-22`; `services/docserver/src/routes.rs:253`; `services/convert-api/src/routes.rs:376`; `README.md:348-351` | WP7 documents what exists; a metrics endpoint is P10-O11. |
| F9 | **Windows signing: no certificate.** SignPath Foundation declined on 2026-11-24 ("new, not yet widely known"; re-apply later). `sign.ps1` (signtool, SHA-256, RFC 3161) and the `-SignThumbprint` path of `build-msi.ps1` exist; the `signpath` CI job is a disabled stub; `ci.yml` runs on `workflow_dispatch` only and was never run on a remote. | `CODE-SIGNING-POLICY.md:6-8`; `scripts/sign.ps1:17`, `:39-41`; `packaging/windows/README.md:13`; `.github/workflows/ci.yml:1-3`, `:487-490` | P10-O3. The MSI build itself works (v0.7.0 shipped, unsigned). |
| F10 | **Android: the release path exists, the key does not.** `build.sh --release` drops `--debug-mode` and signs with `HOSHIYA_KS*` from the environment; "no release key is ever created here". No AAB path (aapt2 + d8, no bundletool). Every debug-signed APK must be uninstalled before a release-signed one installs (Phase 6 H2). | `packaging/android/build.sh:6-8`, `:47`, `:55-59`; `docs/phase6/gate-review.md:57`, `:245` | P10-O4. |
| F11 | **Versions: one product version `0.7.0` in `brand.toml`, unchanged since the v0.7.0 tag (2026-11-22, Phase 4).** Tags v0.4.0-v0.7.0 came within two days; add-in tags `addin-v0.1.0`..`addin-v0.2.2`; no `keyboard-v*` tag in this repo (the keyboard lives on branch `keyboard-release`). Android `version_code = 1`. No written versioning policy (`plugins.md` §12 covers plugins only). MSI `MajorUpgrade` with a frozen UpgradeCode. | `brand/brand.toml:9-11`, `:91`; `git tag -l`; `packaging/windows/suite.wxs:4-5`; `docs/plugins.md:626` | WP1. |
| F12 | **Public docs are stale in places:** README roadmap shows phases 4-7 "in progress" and "real-time co-editing" as not available; the download table lists add-in 0.2.1 while `addin-v0.2.2` exists; the docserver README still says "no comment-only or review-only mode; co-editing is not offered". | `README.md:127`, `:161-166`; `packaging/docserver/README.md:338-339` | WP11; a doc error found by the fresh install is exactly what the gate is for. |
| F13 | **No user guide exists**; `brand.toml [links] help = ""` hides the Help link; README: "no screenshots in the repository yet". | `brand/brand.toml:105`; `README.md:149` | WP8 from zero. |
| F14 | **The fresh-install harness exists:** `rehearse-generic.sh` runs a fresh `docker run` configured only by the documented env, a generic DocsAPI host and Chromium through open/edit/save/reopen/download for docx/xlsx/pptx/pdf and a view-only open, over https or plain http (`SCHEME=http`). It passed 8 of 8 at the Phase 5 gate; it has no co-editing leg and was not re-run on `phase-9`. | `packaging/docserver/rehearse-generic.sh:1-9`; `docs/phase5/gate-review.md:21`; `docs/phase9/gate-review.md:37`, `:261` | WP12 extends it (two users, a second machine, the clean server). |
| F15 | **Plugin publisher keys are empty** until the owner's offline key exists. | `brand/brand.toml:114-118`; `docs/phase7/gate-review.md:271` | P10-O5. |

## 1. Inventory: what exists for release today

| Item | State | Evidence | Gap to the gate |
|---|---|---|---|
| Windows suite MSI | Built by `build-msi.ps1` with WiX 5.0.2 (pinned); per-machine, "Open with" only, no default change; `msi-test.ps1` install/open/uninstall/registry diff; v0.7.0 published unsigned (231 MB) with `SHA256SUMS` | `packaging/windows/README.md:1-13`; `scripts/build-msi.ps1:1-25`; `scripts/msi-test.ps1:1-5`; `README.md:126`, `:130-134` | Signing identity (P10-O3); release version; clean-PC run; upgrade from 0.7.0; Windows 11 not available here |
| Office add-in, keyboard | Own release lines, own workflows on their branches (`ms-addin.yml`, `keyboard.yml`), unsigned | `CODE-SIGNING-POLICY.md` "What is signed" table | Only named in the versioning policy (WP1); not Phase 10 scope otherwise |
| Android APK | Debug-signed test builds; release switch ready; no key; no AAB | F10 | Owner key (P10-O4); a release-signed install; AAB per P10-O4 |
| iOS | Not built. **Blocked on this PC (no macOS) and deferred** (Phase 6 O3) | `docs/phase6/PLAN.md:479-480` | Stated in the gate report; not a gate condition |
| Docserver image | `debian:bookworm-slim` pinned by digest, uid 10002, read-only root, `HEALTHCHECK`; built offline on this PC (vendored crates, no fetch in containers); drop-in installer `install.sh` with rollback; never published to a registry | `packaging/docserver/Dockerfile:1-24`; `build.sh:1-47`; `install.sh:1-13`; `docs/phase5/deploy.md:7-12`, `:45` | F1, F3; a channel (P10-O2) |
| Converter image | None | F2 | WP2 |
| PDF sidecar (`pdf2docx`) | Image recipe with hash-checked wheels; AGPL-3.0 as a whole; optional, off by default | `sidecars/pdf2docx/Dockerfile:1-20`; `services/convert-api/src/config.rs:80` | P10-O7 (recipe or published image) |
| LibreOffice sidecar | Test-only reference renderer; nothing in the product calls it | `sidecars/soffice/Dockerfile:1` | Not shipped (SIZING 10.3 listed it; P10-O7) |
| Static web assets | `hoshiya-serve` serves dists with CSP, cache rules, brotli | F4, F5 | WP3 check and F4 |
| Ops docs | Docserver README: quick start (plain http), production (https), settings, co-editing, sizing, connecting, mobile apps, upgrade (4 lines), logs and health; `deploy.md` (drop-in, retention) | `packaging/docserver/README.md:11`, `:49`, `:103`, `:142`, `:179`, `:342-351`; `docs/phase5/deploy.md` | One operator guide covering install, upgrade (tested), backup and restore (tested), monitoring, converter and sidecar (WP7) |
| User guide (Uzbek) | None | F13 | WP8 |
| Release notes | GitHub release pages for v0.7.0, addin-v0.2.x, keyboard-v0.4.0 (per README) | `README.md:130-132` | A notes template with known limitations (WP11) |
| Versioning policy | None written | F11 | WP1 |
| CI for releases | `ci.yml` mirrors `scripts/ci.sh`, `workflow_dispatch` only, never run remotely; `msi` job on a self-hosted runner; `signpath` stub | `.github/workflows/ci.yml:1-12`, `:469-512` | Releases are built on this PC unless P10-O2/O3 change that |

## 2. Shape

One release, **`1.0.0`** (P10-O6), made of: the suite MSI; the APK; three Docker artefacts (docserver image, converter image, the
pdf2docx recipe or image); the web dists inside the images and the MSI; one operator guide; one Uzbek user guide; release notes with
known limitations; `SHA256SUMS` for every file. Release candidates `0.9.N` go through the full gate check; the gate is run on the last
rc, and `1.0.0` is that rc rebuilt with the version changed only.

Branch `phase-10` from `phase-9`; fixes from earlier phases flow **phase-4 → 5 → 6 → 7 → 9 → 10** by merge-forward, never back. Phase 8
(fidelity) items stay on `phase-4`.

## 3. Security review (WP9-WP10)

- **Scope = the whole shipped system**, not new code only: `services/docserver` (routes, tokens, sessions, history, co-edit), `convert-api`
  and the converter core on untrusted files, `suite-serve` (web local), the desktop host (`suite-desktop`, `suite-winsec`), the APK
  (`MainActivity`, plugin store), the plugin host (native and web), the images (users, mounts, capabilities, base image age), the MSI
  (install ACLs, registry), the installer `install.sh`, supply chain (`cargo deny`, pinned actions, vendored crates, pinned wheels).
- **Method:** as in Phases 5, 7 and 9: an opus adversarial review per area in parallel, the attacker models of those reviews (a token
  holder with a modified client; a hostile file; a hostile plugin; a network peer on plain http), severities on the same scale, each
  finding with a test or a documented reason.
- **Carried in (verified open on this head):**
  - Phase 7 **L1-L16** (`docs/phase7/gate-review.md:77-92`; no commit after the gate fixes them, checked with `git log`); **L17 is done**
    (`packaging/android/build.sh:32` skips the template).
  - Phase 9 **S8, S12** (documented by decision 3; `docs/phase9/wp12-security.md:39`, `:43`), **S13** (accepted), **p9-sec L5**
    (partly: resend ack after compaction, `dateUtc` of an edited imported comment; `docs/phase9/wp8.md:161`), L6, L7 (documented).
  - Not covered by WP12 of Phase 9: `wss://` and a proxy path, a load test of S4-S6 against a running server, the egui UI painting a
    hostile model (`docs/phase9/gate-review.md:78-79`).
- **Gate rule:** no open Critical or High. Mediums fixed (as every earlier gate did). Lows fixed when small, otherwise documented
  with a reason (P10-O10).

## 4. Fresh install on a clean server (the gate check, WP12)

From the published docs only, copied line by line, on a clean machine (P10-O9), with nothing from this repo on it but the release files:

1. **Docserver, plain http quick start** and **https production** (own certificate), each by `docker load` or `docker pull` per P10-O2;
   the generic DocsAPI host on a **second machine**; Chromium runs open → edit → save → reopen → download for docx, xlsx, pptx, pdf and
   a view-only open (the `rehearse-generic.sh` specs).
2. **Two co-editing users** on one `document.key` from two machines (or two browsers on the host machine if only one extra machine
   exists): both see each other's edits, callback statuses 1/6/2 arrive as documented, the final file equals the room's state (the
   check folded in from Phase 9 WP5, `docs/phase9/gate-review.md:261`).
3. **Converter image**: the documented conversions through its API, plus one pdf → docx through the sidecar when built per the docs.
4. **Headers** (WP3 script) against the running server, http and https.
5. **Upgrade** rc(N-1) → rc(N) with open documents and a live room, as the upgrade doc says; **backup and restore** of what the backup
   doc says to keep, onto a second clean install; reopen a document.
6. **MSI** on a clean Windows 10 VM (`msi-test.ps1`), plus an upgrade over 0.7.0; **APK** on a fresh AVD (release-signed if P10-O4 gives
   a key).

Pass = every step done from the docs without an undocumented step; every doc fix found on the way is made and the step re-run.

## 5. Work packages

Each WP: goal, done-check, estimate (stream-days low/likely/high), tier. **[go]** = needs only the owner's go on this plan; **[owner]** =
needs an owner decision or input.

### WP0. Kick-off  [go]
- **Goal:** merge forward if earlier branches moved; STATUS line; baseline `ci.sh quick` and `sizes` on `phase-10`; record that S9-S11,
  F3b and the comment/review-only UI are merged (`STATUS.md` still says "not merged", see §8).
- **Done-check:** STATUS line with the baseline numbers. **Estimate:** 0.5 (0.5/0.5/1). **Tier:** builder.

### WP1. Versioning policy and one version source  [owner: P10-O6]
- **Goal:** `RELEASING.md`: SemVer for the suite (MAJOR.MINOR.PATCH from `brand.toml [product].version`), rc as `0.9.N` (MSI upgrade
  logic compares three fields only, so no fourth-field builds); Android `version_code` strictly increasing; image tags = the version,
  released by digest, no `latest`; add-in and keyboard keep their own lines (`addin-v`, `keyboard-v`); what a patch release may change;
  the release checklist (build, check, `SHA256SUMS`, sanitize, owner OK, publish). `cargo xt brand check` fails when the MSI, APK and
  image versions disagree with `brand.toml`.
- **Done-check:** the file; the brand check fails on a planted mismatch and passes on the head.
- **Estimate:** 1 (0.5/1/1.5). **Tier:** builder.

### WP2. Docker images  [owner: P10-O2, P10-O7]
- **Goal:** (a) docserver image with `docs-cli` in `/app/diff` (F1), `NOTICE`, both licences and a generated third-party notice file
  (F3), OCI labels (version, source, licence), base image digest refreshed with a written refresh rule; (b) converter image:
  `convert-api` + the four Linux domain CLIs + the fallback fonts, same hardening (non-root, read-only root, `/tmp` only), its own
  `HEALTHCHECK` on `/healthz`; (c) pdf2docx per P10-O7, with `SOURCES.md`/`LICENSES.md` beside it; (d) one `compose.yml` example with
  all three; (e) `docker save` tarballs and `SHA256SUMS`. All built offline on this PC as today (`build.sh:1-3`).
- **Done-check:** a fresh `docker run` of the docserver image logs co-editing on with the tool; `docker run --rm <img> ls /app/licenses`
  lists the notices; the converter image converts the synthetic fixtures (docx → pdf, xlsx → csv, pptx → pdf, pdf → txt) with the same
  page counts as the Windows CLI; image sizes in STATUS.
- **Estimate:** 3.5 (2.5/3.5/5). **Tier:** builder.

### WP3. Static assets and headers  [go]
- **Goal:** a header check script (`ci/release/headers.mjs` or a `ci.sh` job) that requests every editor's `index.html`, wasm, js and
  the shell over http and https with and without `Accept-Encoding: br`, and asserts `Content-Type` (`application/wasm`), encoding,
  `Cache-Control` (immutable vs `no-cache`), CSP, XFO, HSTS on https. Measure F4 in Chromium on a non-localhost plain-http origin; if the
  raw wasm is sent, add precompressed `.gz` next to `.br` in the dists and `.precompressed_gzip()`.
- **Done-check:** the script green against the image on both schemes; the transfer size of a first Docs open on plain http in STATUS
  (before and after if changed).
- **Estimate:** 1 (0.5/1/2). **Tier:** builder.

### WP4. Windows installer  [owner: P10-O3]
- **Goal:** the MSI at the release version; signed per P10-O3 (exes first, then the MSI, `docs/phase4/signing.md:15`) or unsigned with
  `SHA256SUMS`; `THIRD-PARTY-NOTICES.txt` regenerated; `msi-test.ps1` on a clean Windows 10 VM (Hyper-V; Windows Sandbox is not
  installed on this PC); upgrade over the published 0.7.0 MSI keeps the files associations and removes the old version; uninstall leaves
  the registry diff empty.
- **Done-check:** `msi-test.ps1` result lines all pass on the VM; with a certificate, `signtool verify /pa` passes on a machine that
  trusts the chain. Windows 11 rows (`docs/phase4/windows-verification.md:30-37`) go to the owner's IT (P10-O12).
- **Estimate:** 2 (1.5/2/3). **Tier:** builder.

### WP5. Android release build  [owner: P10-O4]
- **Goal:** `build.sh --release` with the owner's key (the owner runs the signing step or provides the keystore for that one run, never
  stored on E: or in the repo); `version_code` from WP1; first-party plugins signed with the owner's plugin key if P10-O5 delivers it;
  install on a fresh AVD and over nothing (a debug-signed install must be removed first, F10).
- **Done-check:** `apksigner verify --print-certs` shows the owner's certificate; `aapt2 dump badging` shows no `application-debuggable`;
  the Phase 6 touch smoke on the emulator passes. AAB per P10-O4.
- **Estimate:** 1 (0.5/1/2). **Tier:** builder.

### WP6. iOS  [owner]
- **Goal:** none. **Blocked on this PC (no macOS, no simulator) and deferred by Phase 6 O3.** The gate report says so. Integrator
  WKWebView embeds stay "unverified" as in `docs/phase6/mobile-embed.md`. **Estimate:** 0 (10 with a Mac, SIZING).

### WP7. Operator guide: install, upgrade, backup, monitoring  [owner: P10-O8, P10-O11]
- **Goal:** one operator guide (`docs/ops/` with the docserver README as its entry): requirements and sizing (from `wp11.md`); install
  (quick start on plain http as ONLYOFFICE, production on https, the drop-in installer, the converter and the sidecar); configuration
  reference (the existing settings table); **upgrade** (tested rc → rc with live sessions; what happens to open rooms; rollback);
  **backup and restore** per P10-O8 (secrets, env/config, `install.sh`'s `/opt/docserver`, and `/data` only if decided); **monitoring**
  (`/healthz`, `HEALTHCHECK`, the log and audit lines worth alerting on: `disk_low` 507, `coedit.final_failed`, callback retries;
  disk and memory); troubleshooting (proxies and `Upgrade`, clock skew and `exp`, `DOCSERVER_FETCH_ALLOW`). The stale lines of F12 fixed.
  If no `/data` format marker exists (F7), add one with a refusal on an unknown newer format (small, with a test).
- **Done-check:** each procedure run once on this PC's Docker and once in WP12; the commands in the guide are the ones run.
- **Estimate:** 3 (2/3/4). **Tier:** builder (writing), architect review of the upgrade/backup reasoning.

### WP8. Uzbek user guide with screenshots  [owner: P10-O13]
- **Goal:** `docs/guide/uz-Latn/`: getting started (desktop, web, Android), Docs, Sheets, Slides, PDF, transliteration, converter,
  plugins, co-editing through a server, offline/local mode, keyboard and add-in pointers. Screenshots made by a Playwright script on the
  web build in the uz-Latn UI with **synthetic documents only** (no corpus, no HRM data), so they can be re-made per release. uz-Cyrl
  produced with our own transliteration and reviewed; ru/en per P10-O13. The Help link (`brand.toml [links] help`) points at it if the
  owner wants it in the apps.
- **Done-check:** every page has its screenshots; the screenshot script re-runs; `reviewed:agent-<model>:<date>` on each page.
- **Estimate:** 4 (3/4/6). **Tier:** builder (text, script); sonnet review of the Uzbek.

### WP9. Whole-system security review  [go]
- **Goal:** §3, one report `docs/phase10/security-review.md` with every finding and its status.
- **Done-check:** the report; each area named with what was read and what was not.
- **Estimate:** 3 (2/3/4). **Tier:** architect (opus), areas in parallel.

### WP10. Security fixes  [go; P10-O10]
- **Goal:** fix every Critical/High/Medium of WP9 with a regression test; Phase 7 L1-L16 and the other carried Lows fixed or documented
  per P10-O10; merge-forward of fixes that belong to an earlier branch.
- **Done-check:** the report's table has no open High; each fix names its test; CI green.
- **Estimate:** 4 (2/4/7). **Tier:** builder; architect re-check of each High/Medium fix. **The fix budget is unknown until WP9.**

### WP11. Release notes, README, notices  [go]
- **Goal:** a release-notes template (what is new, known limitations, upgrade notes, checksums, signing status) and the 1.0.0 notes:
  known limitations from the gate reviews (Docs-only co-editing; F7/F10/F8; iOS; no phone measured; Phase 8 open items of §7; plain-http
  clipboard limits, `packaging/docserver/README.md:42-44`); README refresh (F12); `CODE-SIGNING-POLICY.md` updated to the chosen identities; notice bundles
  for the MSI, APK and images from the same generator.
- **Done-check:** the files; `cargo deny` and the notice generator green; no stale fact of F12 left (grep list in the STATUS line).
- **Estimate:** 1 (1/1/1.5). **Tier:** builder.

### WP12. Gate: fresh install on a clean server, report  [owner: P10-O9]
- **Goal:** §4 on the last rc; `rehearse-generic.sh` extended with the two-user co-editing leg and pointed at a remote server; the gate
  report in English and the short Uzbek owner report.
- **Done-check:** §4 steps 1-6 pass with logs and screenshots in `docs/phase10/evidence/`; WP9/WP10 table without an open High.
- **Estimate:** 3 (2/3/4.5). **Tier:** architect (report), builder (runs).

### Follow-up (on `phase-9`, during Phase 10): the seed-2 drop of 86 groups
- Analyse the 86 dropped groups of WP10 seed 2 one by one to confirm each is the designed C6 case (gate-review decision 4). Result goes
  into the release notes' known limitations. **Estimate:** 1 (0.5/1/2). **Tier:** architect.

## 6. Estimate, risks, gate mapping, owner decisions

### 6.1 Estimate (stream-days: low / likely / high)

| Group | WPs | Low | Likely | High |
|---|---|---|---|---|
| Kick-off, versioning | WP0-WP1 | 1 | 1.5 | 2.5 |
| Packages | WP2-WP6 | 5 | 7.5 | 12 |
| Docs | WP7-WP8 | 5 | 7 | 10 |
| Security | WP9-WP10 | 4 | 7 | 11 |
| Notes and gate | WP11-WP12 | 3 | 4 | 6 |
| **Total** | | **18** | **27** | **41.5** |
| Phase 9 follow-up (seed 2) | | 0.5 | 1 | 2 |

About SIZING's 26.5 likely. Larger than SIZING where facts were found (F1-F4: the converter image does not exist; the docserver image
lacks the co-edit tool and notices) and in security (carried Lows). Not counted: owner time (keys, clean server, Windows 11 and phone
runs, P10-O13 review if chosen) and waits for it; SIZING's 6-day buffer stands.

### 6.2 Risks

| # | Risk | Effect | Mitigation |
|---|---|---|---|
| **R1** | **The review finds a High in older code** (converter on hostile files, docserver, plugins) | the gate slips by the fix | review first in parallel with WP2-WP8; the fix budget is the range of WP10 |
| **R2** | **No signing identity in time** (SignPath declined, F9) | v1 public MSI unsigned, SmartScreen warns | P10-O3: public unsigned + `SHA256SUMS`, internal deploys signed with the organisation's certificate |
| R3 | **No clean server or second machine** | the fresh install is proven only in a VM on this PC, loopback | P10-O9; a Hyper-V VM as fallback, labelled weaker |
| R4 | The TLS-intercepting proxy blocks `docker pull` or builds inside containers | install by pull fails on networks like this PC's | images built offline (`build.sh`); `docker load` documented beside `pull` |
| R5 | Plain-http clients get the raw wasm (F4, projection) | slow first open over http | WP3 measures; gzip variant |
| R6 | Converter in Linux renders with different fonts than Windows | PDF exports differ from the MSI's | bundle the fallback fonts; WP2 compares page counts; known limitation |
| R7 | APK key or plugin key lost | the permanent id can no longer be updated | P10-O4: two offline copies, the owner's custody; never on E: |
| R8 | A later release changes `/data` without a marker (F7) | an upgrade reads old data wrongly | WP7 format marker and refusal |
| R9 | Screenshots or notes leak HRM or corpus data | publishing blocked or a privacy breach | synthetic documents only; the sanitizing publish script |
| R10 | E: HDD stalls (30-60 s fsync) | slow builds, flaky browser runs | data dirs of timing runs on C:; a failing web test is re-run before it is called a bug |
| R11 | Distributing the AGPL sidecar image | licence obligations we must meet | P10-O7: recipe only, or image + source offer |

### 6.3 Exit-gate items → proving WP

| Gate item / brief task | Proof | WP |
|---|---|---|
| **A fresh install from the docs works on a clean server** | §4 steps 1-6 from the published docs only, logs and screenshots | WP12 (with WP2, WP3, WP7) |
| **The security review has no open high-severity finding** | the review table, every High/Medium fixed with a test | WP9, WP10 |
| Task 1: signed desktop installers | MSI per P10-O3, `msi-test.ps1` on a clean VM | WP4 |
| Task 1: Android APK/AAB, iOS | release-signed APK (P10-O4); iOS stated blocked/deferred | WP5, WP6 |
| Task 1: images for docserver, converter, PDF sidecar | three artefacts, sizes, checks | WP2 |
| Task 1: static assets with correct headers | header script on http and https | WP3 |
| Task 2: ops docs | the operator guide, each procedure run | WP7 |
| Task 3: Uzbek user guide with screenshots | the guide and its script | WP8 |
| Task 5: release notes and versioning policy | `RELEASING.md`, notes | WP1, WP11 |
| Integrator drop-in with co-editing (Phase 5/9 carry) | two-user leg in §4 | WP12 |

### 6.4 Owner decisions (each with a recommendation)

| # | Decision | Options | Recommendation |
|---|---|---|---|
| **P10-O1** | **Go on this plan** | go / change | **Go** for WP0-WP12 and the seed-2 follow-up. Publishing anything still needs a separate OK per release. |
| **P10-O2** | **Release channels** | GitHub Releases only (files + image tarballs) / plus a container registry (GHCR) / plus an app store | **GitHub Releases of the public repo for every file, with `SHA256SUMS`; images also on GHCR** (integrators expect `docker pull`, as with ONLYOFFICE), tarballs kept for offline sites. No app store (APK stays IT-only, Phase 6). |
| **P10-O3** | **Windows signing identity** | stay unsigned / re-apply to SignPath Foundation / the organisation's AD CS certificate for internal deploys / buy a commercial certificate | **Public: unsigned + `SHA256SUMS` for 1.0.0 and re-apply to SignPath with the 1.0.0 release; internal: the organisation's AD CS certificate** (`docs/phase4/signing.md:29-47`, an IT-side call of the owner). A commercial certificate only if a customer requires it (cost, and the key must sit on a token or HSM). |
| **P10-O4** | **Android release key and AAB** | owner makes the key / agent makes it / no release build | **The owner makes it offline** (`keytool`, RSA 4096, long validity), two offline copies, and runs or attends the signing step; **no AAB** (no Play channel; it can be added when a store is chosen). |
| **P10-O5** | **First-party plugin key** (decided 2026-12-12: the owner's, offline) | make it now / later | **Make it in the same session as the APK key**, so 1.0.0 ships with `publisher_keys` filled; otherwise our plugins keep needing an admin's key on a server. |
| **P10-O6** | **Version of the gate release** | 1.0.0 / 0.8.0 | **1.0.0**, release candidates `0.9.N`. |
| **P10-O7** | **Which images ship** | docserver + converter + pdf2docx image / docserver + converter, pdf2docx as a recipe / one combined image | **Docserver and converter as two images; pdf2docx as a recipe the operator builds** (AGPL image not distributed by us; the sidecar is optional and off by default); the LibreOffice renderer is test-only and not shipped. |
| **P10-O8** | **Backups** (Phase 5 Q10: no backups of the data folder) | keep Q10: back up secrets and config only / also `/data` | **Keep Q10**: the guide backs up secrets, env/config and the installer folder; `/data` is documented as working copies only. A provider with `history = "keep"` is told its history lives in `/data` and that backing it up is its own choice. |
| **P10-O9** | **The clean server for the gate** | an owner-provided clean Linux VM/server on the real network / a fresh VM on this PC | **Owner-provided** (Debian 12 or Ubuntu 24.04, Docker only, 4 cores, 8 GB, 40 GB) plus a second machine for the host page and second user; this PC's Hyper-V VM only as a fallback, reported as weaker. |
| **P10-O10** | **Low findings at the gate** | all Lows fixed / small ones fixed, the rest documented | **Small ones fixed with tests, the rest documented with a reason** (as S8/S12); the gate condition is no open High, and every Medium fixed. |
| **P10-O11** | **Monitoring and update checks in v1** | add a metrics endpoint and an in-app update check / health, logs and audit only | **Health, logs and audit only; no update check** (the privacy statement promises no network use the user did not ask for, `CODE-SIGNING-POLICY.md` "Privacy statement"; `brand.toml:98`). Upgrades by MSI redeploy (GPO) and image tags. |
| **P10-O12** | **Windows 11 and the real phone** | gate conditions / owner-side checks when available | **Not gate conditions** (as Phases 6, 7, 9): the owner's IT runs the Windows 11 rows; the phone runs Phase 6 WP14 and the WP10 series when it arrives. |
| **P10-O13** | **User guide languages and review** | uz-Latn only / uz-Latn + uz-Cyrl / all four | **uz-Latn written, uz-Cyrl transliterated by our engine, both agent-reviewed** (the 2026-10-18 delegation; the owner reports problems found in use); ru and en after v1. |
| **P10-O14** | **Plain http in the docs** | keep the quick start on plain http / lead with https | **No change**: the quick start stays plain http, as ONLYOFFICE, with its warning (`packaging/docserver/README.md:37-47`); the production section and the operator guide's install path lead with https. The gate runs both. |

### 6.5 Owner answer (2026-12-21)

**Owner "go" on 2026-12-21**, given in answer to the Uzbek summary that offered "hammasi tavsiya bo'yicha, Go" as the short reply:
recorded as **Go on the plan and every recommendation P10-O1..O14**. Still open: when the owner can provide the clean server and the
second machine (P10-O9), and the APK and plugin keys (P10-O4, P10-O5; the owner makes them offline). Every publish, image push and
release still needs its own OK.

**Owner, 2026-12-25:** skip the C1 VM checklist (C1 goes to the gate "fixed, unverified"); sign the APK with the release key; for now the
clean-server check stays on virtual machines on this PC (P10-O9: no separate server or second machine yet).

**Owner, 2026-12-26:** fix the Docs load, build 0.9.3 and sign its APK; continue the remaining work without waiting for an answer; and for the
phase gate and the 1.0.0 release as well, "take the most suitable solution and continue". Decisions taken under this are written with
their reasons in `docs/phase10/gate-review.md`; a criterion that was not met is not reported as passed.

## 7. Carry-overs and where they go

| Item | Where | Why |
|---|---|---|
| First-party plugin signing key (owner, offline; not received) | P10-O5, WP5 | needed for signed first-party plugins in 1.0.0 |
| APK release key (not provided) | P10-O4, WP5 | gate task 1 |
| Real phone: Phase 6 WP14, Phase 9 WP10 series | when the phone arrives; not a gate condition (P10-O12) | no phone here |
| Phase 8: header/footer text missing in txt/html/odt/rtf exports (`docs/phase9/gate-review.md` §5) | Phase 8 on `phase-4`, merged forward; a known limitation in the notes if not fixed by the rc | fidelity priority |
| Phase 8: HRM corpus not delivered | waits for the owner; synthetic fixtures only | — |
| Sheets/Slides co-editing (WP13/WP14) | after v1 (gate decision 2) | — |
| Setup EXEs: one each for the suite, the Office add-in and the keyboard | after 1.0.0; one EXE for all three was the plan (owner, 2026-12-23), one per product replaced it (owner, 2026-12-27); the MSIs stay for IT | convenience for home users, not a gate item |
| Seed-2 drop of 86 groups | follow-up on `phase-9` during Phase 10 (§5) | known limitations text |
| Phase 5 R6 (`ci.sh full` job order in a fresh target, `docs/phase5/gate-review.md:38`) | WP0 if still open | gate CI |
| Docs default wasm headroom ~3.6 KB (`STATUS.md:9`) | watched in WP0/WP12 `sizes` | — |

## 8. What this PC can and cannot prove

- **No macOS:** no iOS build, no simulator, no Safari. Stated, not worked around.
- **Windows 10 only:** Windows 11 and a domain PC are the owner's IT (P10-O12). Windows Sandbox is not installed here; Hyper-V is
  (`vmms.exe` present), so a clean Windows 10 VM is possible if an ISO can be fetched through the proxy (not yet tried).
- **No phone:** the APK is checked on the emulator only.
- **One machine, a TLS-intercepting proxy:** containers cannot fetch over TLS (images are built offline); a "clean server" on this PC is a
  VM, and a second user is another browser on the same host. P10-O9 asks for real machines.
- **Disk:** E: is an HDD with fsync stalls; 178 GB free on 2026-12-19 (keep at least 60-70 GB free before full builds: image builds
  vendor three workspaces and build four Linux CLIs, **projection** 15-25 GB in `E:/office-target`). C: has about 38 GB free.
- **No remote CI:** `ci.yml` has never run on GitHub (`.github/workflows/ci.yml:1-3`); release builds are local until the owner enables it.

## 9. Order

1. WP0, WP1 (half a week), then in parallel: **WP9 (review) early**, so its fixes (WP10) overlap the packaging and docs work; WP2 → WP3;
   WP4, WP5 when P10-O3/O4 are answered; WP7, WP8 alongside.
2. rc `0.9.0` when WP2-WP5 are done: first pass of §4 on this PC's VM to find doc errors cheaply.
3. WP10 and WP11 to completion; rc `0.9.N`; WP12 on the clean server; gate report.

## 10. Phase 8: loss-rate trend

Last measured at the Phase 9 gate, 2026-12-18 (`docs/phase9/gate-review.md` §5: 4 silent losses, 0 new; per-case results in
`docs/phase9/evidence/fidelity-1218/cases.csv`). Not re-run for this plan (no export code changed since); the next run is part of WP12.
