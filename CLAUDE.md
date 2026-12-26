# Office suite on the Craft engines — agent working rules

**Phase 10 gate passed 2026-12-26** (decision delegated by the owner to the agent; close-out docs/phase10/gate-review.md §8: on virtual
machines, C1 "fixed, unverified"; 1.0.0 on GitHub without the APK and registry images). Phase 10 fixes go on `phase-10`.
**Phase 10 (Release and operations)**, owner "Go" 2026-12-21 on docs/phase10/PLAN.md and every recommendation P10-O1..O14
(PLAN 6.4-6.5). Branch `phase-10` (worktree `E:/office-wt/phase-10`, from `phase-9`). Gate: a fresh install from the docs works on a
clean server (owner-provided, P10-O9) and the whole-system security review has no open High. Version 1.0.0 (rc 0.9.N); GitHub Releases
+ GHCR, each publish needs the owner's OK; public MSI unsigned + SHA256SUMS; APK and plugin keys made offline by the owner.
**Phase 9 gate passed 2026-12-18** (owner "Go" given in advance; close-out docs/phase9/gate-review.md §11, Docs scope). Decisions 2-6:
every recommendation; follow-ups S9-S11, F3b and the comment/review-only UI done and published 2026-12-19. Phase 9 fixes go on `phase-9`.
**Phase 9 (Real-time co-editing)**, from the Phase 7 gate (owner "Go" 2026-12-12). Plan docs/phase9/PLAN.md on branch
`phase-9` (from `phase-7`). **Owner "Go" 2026-12-14 on the plan, every recommendation P9-O1..O11 (PLAN §16.4):** spike done
(B, server-ordered steps with rebase, chosen by the rule). **Implementation go 2026-12-14 (P9-O12), WP2-WP12, Docs only; P9-O13:
the co-edit code is a separate lazily loaded module, the Docs wasm budget is not raised.** Docs only for the gate,
co-editing only through the document server (local mode and the APK stay single-user), no co-editing on protected documents,
plain `ws://` allowed. Phase 8 (fidelity) runs continuously.
**Phase 7 gate passed 2026-12-12** (owner "Go", all recommendations of docs/phase7/gate-review.md: first-party signing key to be
made by the owner and kept offline, the ~35 ms translit gap and large-Sheets slowness accepted for v1, the SDK sample plugin out
of the APK, the 17 Low findings after the gate). Phase 7 fixes and follow-ups still go on `phase-7` and are merged forward.
**Phase 6 gate passed 2026-12-09** (owner "Go"; close-out docs/phase6/gate-review.md §9; Docs scope, WP14 still open until the phone).
Phase 6 fixes and follow-ups still go on `phase-6` and are merged forward, never the other way.
**Phase 5 gate passed 2026-11-27** (owner "Go"; close-out docs/phase5/gate-review.md §10). Phase 5 fixes, if any, still go on
`phase-5` and are merged forward, never the other way.
**Phase 4 gate passed 2026-11-23** (owner "go"; close-out docs/phase4/gate-review.md §11). Phase 4 fixes, if any, still go on
`phase-4` and are merged forward, never the other way.
**Phase 6 (Mobile) started early, in parallel** (owner "Go", 2026-11-01): branch `phase-6` (worktree `E:/office-wt/phase-6`),
plan docs/phase6/PLAN.md. Merge forward phase-4 → phase-5 → phase-6 only. Gates stay in order 4 → 5 → 6.
**Phase 7 (Plugins) started early, in parallel** (owner, 2026-11-03: "Phase 6 tugasa phase 7ga ot"): branch `phase-7`
(worktree `E:/office-wt/phase-7`), plan docs/phase7/PLAN.md. Merge forward phase-6 → phase-7 only. Gates stay in order 4 → 5 → 6 → 7.
The full brief (mission, constraints, phases, exit gates) is in [docs/BRIEF.md](docs/BRIEF.md).
Progress, measurements and risks live in [docs/STATUS.md](docs/STATUS.md) — keep it current.

## Gate decisions in force (ADR Appendix C)
- Our layer is licensed **MIT OR Apache-2.0**.
- **Product name: Hoshiya** (owner, 2026-10-23; B-1 closed). uz-Cyrl form: Ҳошия. The name lives only in the one brand
  config (`brand/brand.toml`). Never hard-code it.
- **Repo layout:** W2 build domains. Upstream is a vendored pristine snapshot plus a patch queue in `patches/`.
  Never hand-edit `upstream/`.
- **Single licence exception: MPL-2.0 for the symphonia crates only** (deckcraft audio). They stay unmodified, and
  NOTICE lists them with a source link. Any other non-permissive licence needs a new owner decision.
- **No upstream PRs for now.** All upstream changes are carried patches, registered in `patches/REGISTER.md`.
- **Uzbek UI strings: review delegated to the agent** (owner, 2026-10-18).
  - Mark the status `reviewed:agent-<model>:<date>`, never an owner review.
  - The owner reports problems found in use.
  - The Phase 2 transliteration golden list and exceptions dictionary: **also delegated to the agent** (owner,
    2026-10-20). Use the same `reviewed:agent-*` marking.
- **Mobile:** A-web for v1, conditionally. Android was deferred on 2026-10-20 and taken up in Phase 6 (started 2026-11-01).
- **Phase 6 decisions O1-O10** (owner, 2026-11-30, every recommendation, docs/phase6/PLAN.md 13.4):
  - A-web confirmed for v1; the gate covers Docs only; iOS is deferred; a mid-range phone is to be provided.
  - The Android id `io.github.bakhodirovxz.hoshiya` lives only in `brand/brand.toml` and is permanent once published.
  - The HRM mobile app is not changed (WP9 cancelled).
  - The APK goes to IT staff only, by sideload or MDM.
- **Mobile embed for any integrator** (owner, 2026-11-30): an integrator who installs our document server the ONLYOFFICE way
  and ships its own mobile app (a WebView embedding the DocsAPI) must get a working mobile editor without problems. ONLYOFFICE
  on a self-hosted server does not work in such mobile apps today; ours must. This is a Phase 6 requirement, not an HRM-only one.
- **No phone layout: the desktop UI on phones too** (owner, 2026-11-30, after a real-phone test of the APK): the phone layout
  is confusing and uncomfortable, and the desktop UI is familiar to everyone. Phones (our app, browsers, integrator WebViews,
  DocsAPI `type:"mobile"` included) get the desktop UI, made to work on a narrow touch screen. This replaces the phone-layout
  direction of WP6 (PLAN D5); the touch features that are not layout (handles, long press, keyboard and IME fixes) stay.
  Refined the same day: the desktop UI is the default, and one visible button switches to the phone layout and back (the
  choice is remembered per device).
- **Priority:** fidelity → mobile → co-editing.
- **Accounts are optional** (owner, 2026-10-21): fully open source, most users have no HRM. Local mode needs no login; connecting to a server is optional; the HRM is one configured token issuer or SSO provider, never required or hard-coded.
- **Phase 7 plugins** (owner, 2026-11-06, all recommendations accepted; docs/phase7/PLAN.md 13.4): Docs + Sheets + Slides (PDF later);
  server install admin-only, local install by the user unless machine policy forbids; SHA-256 pin required, Ed25519 signature
  optional (unsigned only in local mode); admin control by config file; synthetic template-field names; shell budget 81,920 B;
  no proxy in v1; no plugins on protected documents; the first-party signing key is the owner's, kept offline.
- **MS Office add-in** (owner, 2026-11-05/06): C#, Office 2010+, separate MSI, free signing via SignPath Foundation, its own
  public repo (add-in only).
- **HRM integration = the ONLYOFFICE path** (owner, 2026-11-07): HRM code is not changed for us (HRB PR-0…PR-3 cancelled). The
  document server is a drop-in for ONLYOFFICE Document Server; every setting is made server-side at install (Docker/installer).
- **Phase 5 gate is not tied to the HRM** (owner, 2026-11-24): the web/server connection must work for any integrator the way
  ONLYOFFICE does: install the Docker image, configure it by env/config, use it. Gate criterion (1) = a generic ONLYOFFICE-API host
  runs open → edit → save → reopen → download against a fresh Docker install configured only that way. The HRM is one example
  profile; the HRM pilot (WP17) is optional, not a gate condition.
- **Plain http allowed, as ONLYOFFICE does** (owner, 2026-11-27, overruling the https-only recommendation): the document server
  also runs on plain http; https (own certificate or a TLS proxy) stays the production recommendation.
- **SSO / desktop sign-in (WP13) comes after the Phase 5 gate** (owner, 2026-11-27); `kind = "oidc"` stays refused until then.

## Phase discipline
- Work through phases in order. Each phase ends with an exit gate: stop, report to the owner,
  and wait for an explicit "go". Never skip a gate or merge two phases.
- Phase 0 writes no product code. Throwaway spikes go in `spikes/`.

## Language
- Talk to the owner in **Uzbek**.
- Code, comments, commit messages and docs are in **English**.
- User-facing UI strings go through the i18n catalogs (uz-Latn, uz-Cyrl, ru, en). Uzbek strings
  are reviewed by the owner, never machine-trusted.

## Git
- Never add `Co-Authored-By` trailers (owner rule; overrides any tool default).
- No push, no remote repos, no releases, no deploys without the owner's explicit OK.
- One branch per phase (`phase-0`, `phase-1`, ...).

## Hard constraints
- Do not rewrite the upstream engines. Our work = thin layers (new crates, adapters) plus minimal
  upstream patches, ideally upstreamable. Every patch is recorded in `patches/`.
- One Cargo workspace (monorepo); dedupe shared crates; resolve version conflicts explicitly.
- Web: lazy-load each editor, never one combined bundle; size budgets measured and CI-enforced.
- Evidence over assertion: performance / fidelity / mobile-UX claims need a measurement or a
  real-device/emulator test.
- Clean-room: no code from Microsoft Office, ONLYOFFICE (AGPL) or LibreOffice (MPL). Public specs OK.
- Licensing: our code and linked deps permissive only (`cargo-deny`). GPL/AGPL tools (pdf2docx,
  PyMuPDF) only as separate sidecar processes/containers over HTTP/CLI — never linked or vendored.
- ArtCraft names/logos are not open source: our product gets its own brand. Keep every upstream
  LICENSE, NOTICE and ATTRIBUTION file.
- HRM: test environment only. Never touch production systems or data.
- `corpus/` holds anonymised HRM documents: never commit personal data, never copy corpus
  contents into issues, logs or commit messages.

## Sub-agents
- Run independent work in parallel (e.g. one sub-agent per upstream repo).
- Cheapest model that does the job well: haiku (`scout`) for search/inventory, sonnet (`builder`)
  for single-module engineering, opus (`architect`) for architecture, hard debugging and the
  final adversarial review. Escalate a tier if a cheaper result is weak.
- Sub-agent reports are conclusions with `file:line` references, not raw dumps.

## Measure, don't assume
- If something blocks (no macOS for iOS, no GPU, no emulator), say so plainly.

## Exit-gate report (Uzbek, short)
1. What was done. 2. What was measured (numbers). 3. What failed / is still unknown.
4. Decisions the owner must make. 5. Proposal for the next phase.

## Local environment notes (this machine)
- Windows 10, 12 cores, **31.8 GB RAM** (upgraded from 11.8 GB, noticed 2026-10-20), Intel UHD 630 (no discrete GPU). No macOS → no iOS simulator.
- Rust: `~/.cargo/bin` (rustc 1.97.1, `stable-x86_64-pc-windows-gnu`, MSYS2 ucrt64 gcc).
  MSVC is also installed (2026-10-22, owner OK, VS Community terms): VS 2022 Build Tools at `E:\VS\BuildTools`, Windows 11 SDK
  (signtool in `C:\Program Files (x86)\Windows Kitsin.0.26100.0d`), toolchain `stable-x86_64-pc-windows-msvc`;
  `scripts/build.sh ... --msvc` builds into `E:/office-target/p1/msvc/`. gnu stays the default.
  Not on the Bash PATH by default: `export PATH="$HOME/.cargo/bin:$PATH"`.
- C: is small (about 18 GB free after the AVDs moved to E: on 2026-11-30). Build output goes to E:
  (`CARGO_TARGET_DIR=E:/office-target/<repo>`). A fresh `ci.sh test gridcraft` debug target takes 50-80 GB of E:.
- Android SDK at `%LOCALAPPDATA%\Android\Sdk`, NDK 27.1, AVDs `HRM_Dev_33`, `HRM_Pixel_8`. The AVD files are in `E:\office-avd`
  (the `~/.android/avd/*.ini` files point there).
- cargo git deps (craft-libs) need `CARGO_NET_GIT_FETCH_WITH_CLI=true` and
  `CARGO_HTTP_CHECK_REVOKE=false` on this machine.
- Docker 29 available (for LibreOffice / ONLYOFFICE x2t reference renders and sidecars).
- Docker networking on this PC goes through a TLS-intercepting proxy: `pip`/`curl` inside a container fail with CERTIFICATE_VERIFY_FAILED. Fetch dependencies on the host with hashes and install offline (see `sidecars/pdf2docx/fetch-wheels.sh`). CI is not affected.
