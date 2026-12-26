# Phase 10 WP9/WP10: consolidated security report

| | |
|---|---|
| **Date / head** | 2026-12-21, `phase-10` at `b0505ece` (WP10 batch 3 merged). Docs only; nothing was built or run to write this report. |
| **Sources** | The three area reports and the triage in `docs/phase10/security/` (`area-a-server.md`, `area-b-convert-supply.md`, `area-c-clients.md`, `wp10-lows-triage.md`); the fix notes `docs/phase4/p10-sec-b-fixes.md`, `docs/phase4/p10-sec-u-fixes.md`, `docs/phase5/p10-sec-a-fixes.md`, `docs/phase9/p10-sec-a-fixes.md`, `docs/phase9/p10-u1-docserver-mem.md`, `docs/phase9/p10-c3-notices.md`, `docs/phase7/c1-c2-fix.md`, `docs/phase7/p10-lows-fixes.md`; `docs/STATUS.md` (2026-12-21 entries); `patches/REGISTER.md` rows 0940-0942. |
| **Severity scale** | As Phases 5, 7, 9 (definitions in each area report). |

## 1. Summary

New findings of the three area reviews, plus the carried findings that were re-checked. Fixed means a code or doc change merged
into `phase-10` with the test named in section 2. Documented means open on purpose, with a reason and a place.

| Severity | Found | Fixed | Documented / accepted | Open (unaddressed) |
|---|---|---|---|---|
| Critical | 0 | 0 | 0 | 0 |
| High | 3 (B1, U1, C1) | 3 | 0 | 0 |
| Medium | 12 (A1-A3, B4, U2-U8, C2) | 12 | 0 | 0 (but see U3 residual, section 3c) |
| Low, new | 24 (A4-A7, B2, B3, B5-B7, U9-U14, SC1-SC8, C3) | 13 | 11 | 0 |
| Low, carried | 23 (Phase 7 L1-L16, Phase 9 S8, S12, S6 rest, p9-sec L5-L7, plain-http residuals) | 10 | 13 | 0 |
| Info | 6 (A8, C4, C5, two area B Infos, S13) | 2 (A8, C5) | 4 (C4, two area B Infos documented; S13 accepted) | 0 |
| Advisories | 4 (RUSTSEC-2026-0691..0693, wasmtime; -0717, tao) | 4 (bumps to 48.0.12 and 0.37.3) | 0 | 0 |

Notes on the counts: B1 and U1 are High in area B. U3 is counted once (Medium) though it was fixed in two steps. R1-R6 (the
re-check of the first C1 attempt) are part of C1, not counted again. L17 is done and not counted. Area B's own header says
"Medium 9"; its tables list 8 Medium rows plus U1 (High for the docserver and editors, Medium for the converter), so that 9th is
U1's converter rating.

### Gate rule (P10-O10, `docs/phase10/PLAN.md` §3 and §6): no open Critical/High, every Medium fixed, Lows fixed when small else documented

| Rule | Verdict |
|---|---|
| No open Critical or High | **Met in code.** B1, U1 and C1 are fixed and merged. C1's fix is not yet proven as SYSTEM on a clean Windows VM (section 3a); until the VM checklist passes, treat C1 as "fixed, unverified". **Owner decision 2026-12-25: skip the VM checklist**; C1 goes to the gate as "fixed, unverified". |
| Every Medium fixed | **Met, with one stated residual.** All 12 are fixed. U3 is fixed for the converter and the CLI and for the four string builders; other script allocation paths are not capped (section 3c). A1 is fixed to one engine run per room; fair-share between rooms is partial (section 3d). The owner decides whether those two residuals are within the rule. |
| Lows fixed when small, else documented with a reason | **Met.** 23 fixed, 24 documented (reason and destination per row in section 2). The destination docs (operator guide, release notes, `RELEASING.md`, CI checklist) were written on 2026-12-22 (WP7: `docs/ops/`; WP11: `docs/release/1.0.0.md`, `RELEASING.md`, `docs/plugins.md`, the checklist in `.github/workflows/ci.yml`); each row was checked against its text. |

## 2. Every finding

Status: **fixed**, **documented** (open on purpose), **accepted** (owner decision or same as ONLYOFFICE), **open**. "Merge" is the
merge commit on `phase-10` (or on the named branch where phase-10 got it through a phase-N merge chain); the fix branch is the
one in the fix notes. Where a fix note gives no test name the cell says "not named".

### Area A, document server (`docs/phase10/security/area-a-server.md`)

| Id | Sev. | Title | Status | Where fixed | Test | Reason / where documented |
|---|---|---|---|---|---|---|
| A1 | Medium | One editor's saves starve the two engine slots | fixed (partial fair-share) | `p9-sec-a` 66a35df6, merge f1bdd543 / 25154742; `docs/phase9/p10-sec-a-fixes.md` | `a_save_flood_in_one_room_runs_the_engine_once_per_head` (`tests/coedit.rs`) | Residual: two rooms flooding real new heads can still hold both slots. Operator guide, sizing (WP7). |
| A2 | Medium | First `GET /document` raced: N fetches, N copies, N versions | fixed | `p5-sec-a` 93e5f5fc, merge 73366a07 ... a85fdc0e; `docs/phase5/p10-sec-a-fixes.md` | `parallel_first_reads_of_a_session_make_one_fetch_and_one_version` (`tests/outbound.rs`) | - |
| A3 | Medium | Anonymous 2 MiB bodies buffered before the token check on `/steps` | fixed | `p9-sec-a` 66a35df6 | `the_steps_body_is_read_after_its_token_and_capped` | - |
| A4 | Low | No timeout on reading a request body | fixed | `p5-sec-a` 93e5f5fc (minimum rate 8 KiB/s after a 60 s grace, `convert-api/src/tls.rs`) | `a_trickled_request_body_is_cut_at_the_body_deadline` (`tests/hardening.rs`) | - |
| A5 | Low | History compare: no concurrency cap, no disk floor | fixed | `p5-sec-a` 93e5f5fc (2 slots, `min_free_mb` floor) | `compare_honours_the_disk_floor_and_the_slot_cap` (`tests/history.rs`) | - |
| A6 | Low | Plaintext engine scratch folders survive a crash | fixed | `p9-sec-a` 66a35df6 | `engine_scratch_folders_a_crash_left_behind_are_removed_at_start` (`tests/history.rs`) | - |
| A7 | Low | README nginx snippet omits `Host` and `X-Forwarded-Proto` | fixed | `p9-wp10-b5`, merge 62133ffb / 28b68cb4 | run through nginx and Traefik on 2026-12-23 (`wp7-evidence.md` section 10); `Host $host` was wrong on ports other than 443, now `$http_host` | none |
| A8 | Info | Quick start without `--read-only`, caps, no-new-privileges; secret in env | fixed | `p5-wp10-b5`, merge 0af45790 | quick-start flags run once with `docker run` of the 0.7.0 image (STATUS) | - |

### Area B, converter, hostile files, supply chain (`docs/phase10/security/area-b-convert-supply.md`)

| Id | Sev. | Title | Status | Where fixed | Test | Reason / where documented |
|---|---|---|---|---|---|---|
| B1 | High | Quadratic RTF header scan holds a CPU slot | fixed | `p4-sec-b`, merge b045c4a2 / 8fe0e2e0 (`services/convert/src/scan.rs`) | `rtf_header_scan_is_linear_and_honours_the_deadline` | - |
| U1 | High (docserver, editors) / Medium (converter) | WOFF1 font in a docx expands without limit | fixed | wordcraft/0940 (`p4-sec-u`, merge 19a6e92a / 5ff8ca1a); docserver half `p9-cli-mem`, merge bd1023d2 / 850bb56e (`engine_max_mem_mb`) | `a_woff1_declaring_a_huge_table_is_refused_before_decoding`; `a_tool_over_the_memory_cap_fails_as_an_engine_failure_and_the_server_stays_up` | Linux limit tested with fake tools only (section 3b) |
| B2 | Low | Header/footer parts held in memory outside the budget | fixed | `p4-sec-b` (`KEPT_CAP` 64 MiB) | `kept_header_bytes_are_capped_per_file` | - |
| B3 | Low | Precheck has no deadline or cancel | fixed | `p4-sec-b` (`scan_with(.., Deadline)`, 120 s, slot moved into the blocking task) | covered by the B1 test | - |
| B4 | Medium | Tool memory cap is a 100 ms sampler only | fixed | `p4-sec-b` (new crate `services/suite-oslimit`: Windows Job Object memory limit, Linux `RLIMIT_DATA`) | not named in the fix note; the docserver use is tested by the U1 test above | Linux paths written, not run (section 3b) |
| B5 | Low | No cap on bytes a tool writes | fixed | `p4-sec-b` (`max_output_mb`, default 2048, exit 9) | not named | - |
| B6 | Low | pdf2docx sidecar slot taken before the body is read | fixed | `p4-sec-b` (`sidecars/pdf2docx/server.py`) | not named (Python sidecar, no test harness in the note) | - |
| B7 | Low | pdf2docx documented only through a dev relay with egress | fixed | `p4-sec-b` (`sidecars/pdf2docx/compose.yaml`, `run.sh` marked dev only) | none (recipe) | - |
| U2 | Medium | JPX declares 60000 x 60000 in 729 bytes | fixed | pdfcraft/0940 (2^27 samples) | `huge_jpx_headers_are_refused_before_decoding` (size check only, not a file-level test) | - |
| U3 | Medium | XFA scripts run on open; boa built-ins allocate without a cap | fixed (residual) | scripts off in generated scripts: `p4-sec-b` (`plan::js_off()`); CLI commands off unless `--js`: pdfcraft/0941; `repeat`/`padStart`/`padEnd`/`join` capped at 4,194,304 characters: pdfcraft/0942 (`p4-wp10-b3`, merge d0b4d2be / 144c352d ... b0505ece) | `pdf_commands_that_open_the_file_run_with_js_off` (`exec.rs`); the 1,117-byte PoC ends in 0.02-0.3 s | Other script allocation paths uncapped (section 3c); not run: full pdfcraft suite, wasm size |
| U4 | Medium | pptx table padding 2 KB to 7.7 GB | fixed | deckcraft/0940 | `a_table_of_empty_rows_is_capped` | - |
| U5 | Medium | Sheets recalc stack overflow | fixed | gridcraft/0940 | `long_chains_compute_without_deep_recursion`, `deep_wide_range_chain_does_not_overflow_the_stack` | Nesting through ranges over 256 cells or INDIRECT/OFFSET gives `#CIRC!` at 512 KB of stack |
| U6 | Medium | Self-referencing SmartArt recurses exponentially | fixed | deckcraft/0941 | `smartart_guard_refuses_cycles_and_floods` | - |
| U7 | Medium | Array formula fills up to 16M cells | fixed | gridcraft/0941 | `array_formula_ranges_share_a_budget` (budget function; no file-level test) | - |
| U8 | Medium | ODT `text:s` expands 24 bytes to 1000 characters | fixed | wordcraft/0941 | `text_s_runs_are_capped_in_total` | - |
| U9 | Low | Flate bomb inside PDF streams (CPU) | documented | - | - | CPU only; job timeout and B5 stop it in the converter; release notes, known limitations |
| U10 | Low | Quadratic .xls shared-string parsing | documented | - | - | Bounded by the job timeout; release notes |
| U11 | Low | Sheets PDF export decodes a picture per anchor | documented | - | - | CPU only, already capped at 60 Mpx; release notes |
| U12 | Low | deckcraft native loader has looser caps | documented | - | - | Converter bounded by `scan.rs` and B4; lowering caps needs an upstream decision; release notes |
| U13 | Low | HTML `rowspan` amplifies about 850 times | documented | - | - | Linear; a cell budget would hit the Docs wasm (about 3.6 KB headroom); release notes |
| U14 | Low | Hyperlinks of any scheme become PDF URI actions | fixed | wordcraft/0942, deckcraft/0942 (http, https, mailto, internal anchors); `p4-wp10-b3` | tests next to `wordcraft/crates/pdf/src/tests.rs:159` and the deckcraft equivalent (names not in the notes) | Triage found wordcraft affected too (area B had not checked it) |
| SC1 | Low | `install.sh` loads a tarball without a digest check | documented | - | - | `install.sh` downloads nothing; integrity is the `SHA256SUMS` check at download (WP11); operator guide, `RELEASING.md` |
| SC2 | Low | No image scanner, no rebuild cadence | documented | - | - | Needs a scanner and network; `RELEASING.md` checklist |
| SC3 | Low | CI installs unpinned tools | documented | - | - | CI is `workflow_dispatch` only; pin in the change that enables CI; CI enablement checklist |
| SC4 | Low | `yanked = "warn"`, Windows `db-path` | documented | - | - | Yank status needs an online check (not verified); domain locks are upstream-pinned; CI enablement checklist |
| SC5 | Low | Deny ignores without expiry; two TLS crates | fixed (expiry documented) | `p4-wp10-b3`: the two RUSTSEC-2026-0382/-0383 ignores removed; STATUS says the pristine pdfcraft lock already had rustls-webpki 0.103.16 and webpki-root-certs 1.0.10 | `cargo deny` green (STATUS) | Expiry dates need a `ci.sh` check: CI enablement checklist |
| SC6 | Low | Five deny configs have drifted | documented | - | - | `wildcards = "warn"` in the domains is deliberate (generated manifests); CI enablement checklist |
| SC7 | Low | Docserver tmpfs without `noexec,nosuid` | fixed | `p5-wp10-b5`, merge 0af45790 (`install.sh`, `compose.yml`) | quick start run with the 0.7.0 image (STATUS) | - |
| SC8 | Low | Rehearsal files are loose | documented | - | - | Never shipped; one line in the operator guide that `compose.yml` and `rehearse*.sh` are test harnesses |
| - | Info | soffice sidecar sets no macro policy | documented | - | - | Test-only, `Dockerfile:1` says so |
| - | Info | `healthz` does not charge failed attempts to `auth_rl` | documented | - | - | Secret is 32 bytes or more |

### Area C, clients, plugins, installers (`docs/phase10/security/area-c-clients.md`)

| Id | Sev. | Title | Status | Where fixed | Test | Reason / where documented |
|---|---|---|---|---|---|---|
| C1 | High | MSI's SYSTEM `icacls /T` follows junctions under `ProgramData\Hoshiya` | fixed in code, **not proven as SYSTEM** | `p7-msi-acl`: DLL custom action `services/machine-ca`, `suite-core` `winsec::prepare`; commit ccad40b5, merge a747e981 / 955d87ca / b3b9b3ca; later `afa5fd75` (retry the move-aside briefly on a sharing violation; merges 721742fb, 5ce9a2ab) | `a_junction_as_the_folder_is_moved_aside_and_never_followed`, `a_folder_re_created_during_the_install_never_passes` (run unelevated); MSI table checked, nothing installed | VM checklist in `docs/phase7/c1-c2-fix.md` (10 cases) not run (section 3a) |
| C2 | Medium | User-made machine folder adopted by the installer | fixed in code, not proven as SYSTEM | same commit; runtime: `plugins::trust` walks everything below `plugins` (depth 16), TrustedInstaller the only service writer | `a_user_folder_is_moved_aside_unless_it_holds_a_policy`, `under_a_good_folder_only_bad_entries_below_plugins_move_and_a_bad_policy_stops`, `one_bad_entry_deep_below_a_good_machine_folder_closes_it` | as C1 |
| R1 | High | Re-check of the first fix: race rename to `CreateFolders`, `icacls /L` follows a parent mount point | fixed | rework above (no `icacls`; create with descriptor; non-following handles; 8 bounded rounds) | race test above (20 runs, the re-create won a round in 20 of 20, never a bad folder) | VM case 3 |
| R2 | not rated | Inherited Users write until the lock | fixed | folders born with their final DACL | via `prepare` tests | VM checklist |
| R3 | not rated | Whole tree moved aside, `policy.toml` with it, reason invisible | fixed | only bad entries below `plugins` move; bad `policy.toml` stops the install; MSI log lines and runtime Plugins row | `under_a_good_folder_...` | VM cases 7-10 |
| R4 | Low | A user can make the install stop | accepted | partly mitigated (deny-SYSTEM DACL via backup/restore privileges, GUID names, brief retry on a sharing violation) | - | Fail-closed with a stated reason; operator guide, MSI section |
| R5 | not rated | PowerShell under Constrained Language Mode | fixed | native DLL; a WDAC policy needs the DLL signed like the exes | - | - |
| R6 | not rated | Any `S-1-5-80-*` accepted, unbounded walk, no bad-child test | fixed | TrustedInstaller only, depth 16 | `one_bad_entry_deep_below_a_good_machine_folder_closes_it` | - |
| C3 | Low (triage: borderline Medium) | Co-edit notices kept without bound in every member's page | fixed | `p9-wp10-b4`, commit 3fb40d55, merge ca9dd83b / ad69a0d4 (20 items, 4096 chars each, newest 64 in the wasm client) | `keep_last_tests` (10,000 pushes stay at 64) | Playwright flood of 500 notices not run |
| C4 | Info | Same-origin editor frames inside the host trust boundary | documented | - | - | No finding; WP3 header check that editor `script-src` has no `'unsafe-*'` except `'wasm-unsafe-eval'` |
| C5 | Info | `allow_opaque_origin` posts to `'*'`, no `frame-ancestors` | fixed (doc) | `p6-wp10-b5`, merge 634ef639 / a007f447 / b9db2267 (README sentence) | none (doc) | D3b is an owner decision |

### Carried findings

| Id | Sev. | Title | Status | Where fixed | Test | Reason / where documented |
|---|---|---|---|---|---|---|
| L1 | Low | Plugin text change joins the next undo step | documented | - | - | Correctness; needs a wordcraft API patch in the Docs wasm; release notes |
| L2 | Low | Slots refilled in order | documented | - | - | One-frame window, no gain for the plugin; `docs/plugins.md` security section |
| L3 | Low | Lock is `protection = readOnly` | documented | - | - | Correctness; the tighter lock also blocks the plugin's own changes; release notes |
| L4 | Low | No round count, switch-off count, `enabled` re-check (narrowed by the 60 s total cap) | documented | - | - | `host.js` enforces each limit; `docs/plugins.md` |
| L5 | Low | `Apply::decode` allocates before validating | fixed | `p7-wp10-b12`, merge d770cff1 / 733bfca6 / c955a9af | `apply_decode_for_refuses_counts_before_allocating` | - |
| L6 | Low | DNS without timeout, read timeout set once | fixed | same | `a_resolver_that_hangs_ends_at_the_total_deadline`; slow-trickle read not unit-tested | Fetch timeouts still do not count toward switch-off (L4) |
| L7 | Low | `Module::new` unbounded | documented | - | - | wasmtime has no compile budget; a real bound needs a separate process; `docs/plugins.md:661-663` |
| L8 | Low | Missing special-use address ranges | fixed | same | `net::tests::address_table` | - |
| L9 | Low | Whole plugin fetch body read then cut | fixed | same | reader loop checked in Node (1,048,576 bytes kept); Playwright spec not added or run | - |
| L10 | Low | Consent left for an id that is not installed | fixed | same | `a_first_install_clears_consent_left_for_an_id_that_is_not_installed`; Android compiled only | - |
| L11 | Low | "Changed" compares the manifest hash only | fixed | same | `a_new_signer_with_the_same_manifest_resets_consent`; Android compiled only | - |
| L12 | Low | `user_install = "false"` allows | fixed | same | `a_policy_that_is_not_understood_is_closed` | Behaviour change: a typo in the policy file now closes it |
| L13 | Low | `settings.toml` read-modify-write with no lock | fixed | `p4-wp10-b3` (`File::lock` on `settings.toml.lock`), merge d0b4d2be | `concurrent_sets_of_different_keys_all_land` (8 threads) | - |
| L14 | Low | Wrapper `connect-src` is the union of every provider's grants | documented | - | - | Policy fixed before the provider is known; per-provider page is an API change; `docs/plugins.md`, operator guide |
| L15 | Low | `suite-serve` accepts an enabled plugin without a pin | fixed | same as L5 | `an_enabled_plugin_without_a_pin_is_left_out` | Behaviour change: operators must add a pin per enabled id |
| L16 | Low | `lockEdit` not in `DENIED_KEYS` | fixed | same | `a_plugin_may_not_clear_a_content_control_edit_lock` | - |
| S8 | Low | Imported slot-0 records kept as sent | documented | - | - | Owner decision 3; needs the server to hold the model; operator guide, co-editing |
| S12 | Low | No revocation of a live session (to `exp`, max 12 h) | documented | - | - | Owner decision; needs a drop API; operator guide, short `exp` when revocation matters |
| S13 | Info | `peers` in `welcome` | accepted | - | - | Same as ONLYOFFICE |
| S6 rest | Low | A repeated `hello` writes an audit line and a `joined` | documented | - | - | Bounded by the request rate; operator guide, audit log |
| p9-sec L5 | Low | Resend ack after compaction carries no steps; `dateUtc` of an edited imported comment not restored | documented | - | - | Room-format change; only that client's copy affected, never the final file (S7); release notes |
| p9-sec L6 | Low | Audit flood bounded by the connection rate | documented | - | - | `coedit/live.rs:62-81`; operator guide |
| p9-sec L7 | Low | Protection read from the seed only | documented | - | - | Server has no model; protected documents take no co-editing; release notes |
| P5 residuals | Low | Plain-http residuals (S1/S11/S24 sniffable tokens, S13, S14, S17; `ws://` token in `hello`) | accepted | - | - | Owner decisions (plain http allowed, P10-O14); `packaging/docserver/README.md:37-47` |
| L17 | - | Android build flag | done | `packaging/android/build.sh:32` | - | not counted |

### Dependency advisories

| Id | Sev. | Title | Status | Where fixed | Test | Reason |
|---|---|---|---|---|---|---|
| RUSTSEC-2026-0717 | not rated | tao (Linux/BSD window code; we ship it only in the Windows programs) | fixed 2026-12-26 | `phase-10` 324d88e0: 0.37.1 to 0.37.3 | `scripts/ci.sh convert` (`cargo deny`) | - |
| RUSTSEC-2026-0691, -0692, -0693 | not rated | wasmtime: nested Wasm entry on an async fiber; Winch `table.copy/fill/init`; GC on another thread | fixed | `p7-wasmtime`, a37546a9, merge 1c9a31e0 / bb1aa1c3 / 66acca6c: `plugin-host` pin `=48.0.12`, root, docs, sheets, slides locks; THIRD-PARTY-NOTICES regenerated (51a9e7c6) | `scripts/ci.sh deny`: 5 of 5 ok | Our host (cranelift, runtime, std; no Winch, no GC, no async) is probably not exposed; no deny ignore added |

## 3. Residual risks, stated plainly

a. **C1/C2 are not proven on Windows as SYSTEM.** The fix is a SYSTEM custom action; it was tested only unelevated on this PC (a
   standard user, with "admin" being the test user), and ordinary install, repair, upgrade and uninstall of the MSI passed on
   a clean Windows 10 VM (`wp7-evidence.md` section 13), and the action, run as SYSTEM, left the folder with the intended owner and
   rights. Not yet run: the ten cases of `docs/phase7/c1-c2-fix.md` (junction, mount point to `\RPC Control`,
   re-create race, deny-SYSTEM, open handle, robocopy tree, bad package, bad `policy.toml`, `/qn` log, Plugins-page row), and
   whether Windows writes the install error to the Application event log. A WDAC policy needs the DLL signed like the exes. Until then
   the High is "fixed, unverified".
   **Owner decision 2026-12-21: the owner (IT) provides a clean Windows 10 VM**; the agent prepares the MSI and the checklist run.
   **Owner decision 2026-12-25: skip the ten cases.** They stay not run; the risk above stays as written.

b. **OS memory limits on Linux were tested with fake tools only.** The Windows Job Object path was run. The Linux path
   (`RLIMIT_DATA` in `pre_exec`, the Rust "memory allocation of ... failed" stderr rule) is written and unit-tested with a fake tool that
   asks for 2 GB, not with real hostile files in the converter or docserver images. On Linux a Rust tool whose allocation is refused aborts and is
   reported as exit 5 (memory) by the stderr rule (`exec.rs`, 89d3f6cb; the converter's fault tests pass on Linux in Docker). A non-Rust tool that is refused memory differently shows as a plain failure. Area B's PoCs all ran
   on Windows; overcommit and the 8 MB main stack on Linux were reasoned, not measured.

c. **PDF document scripts (U3 residual).** The CLI and the converter run with scripts off, and the four string builders
   (`repeat`, `padStart`, `padEnd`, `join`) are capped (pdfcraft/0942). Other script allocation paths are not capped: string
   doubling in a loop, `ArrayBuffer` and typed arrays. A hostile PDF can still exhaust memory in the PDF viewer tab or the desktop
   app of the user who opens it. The converter is contained by B4 (memory limit). Whether XFA scripts run on open in the web PDF
   viewer was taken from the area B review and not re-run.
   **Owner decision 2026-12-21: document scripts off by default when a PDF is opened in the viewers (web and desktop), with a
   bar that offers to enable them for that document** (new strings in the four catalogs). Done (`docs/phase4/pdf-scripts-off.md`); what
   remains is a user who enables the scripts of a hostile PDF.

d. **A1: fair-share between rooms is partial.** One room holds at most one engine run at a time and reuses the file at the same
   head, so one flooding room cannot hold both slots. Two rooms that both produce real new heads can still hold both slots; no
   per-room share of the slots was built. Sizing line goes in the operator guide (WP7).

e. **Not run, from the sources:**
   - Proxy path (Traefik or nginx in front, `tls = "upstream"`, `wss://` through it): run on 2026-12-23 on one PC (`wp7-evidence.md` section 10), not on a real network.
   - Load test of the co-edit limits S4-S6 against a running server (re-read only).
   - The real engine tool `docs-cli coedit-apply`: A1 was shown with a fake engine; how long it takes on a large log was not measured.
   - Docker image probes on this head (read-only root, capabilities, entrypoint refusals): not rerun beyond the quick-start `docker run` of the 0.7.0 image; the base-image digest age against Debian security updates was not checked.
   - Image CVE scanning of the two shipped images: **run on 2026-12-26** (Trivy, 0 High or Critical with a fix, `wp7-evidence.md` section 15). Not run: the native CVE state of the Python wheels (MuPDF, lxml's libxml2, opencv) and of LibreOffice 7.4.7: needs a scanner or network (SC2).
   - Android: no device or emulator run; L10 and L11 Android changes were compiled against android-36 only; `scripts/mobile/android-plugins.mjs` not re-run.
   - Playwright specs for L9 (plugin fetch cap) and C3 (500-notice flood) were not added or run; the C3 and L9 logic is unit- or Node-checked.
   - Not run for U3 and U14: the full pdfcraft, wordcraft and deckcraft suites and the wasm size budgets (Docs wasm headroom is about 3.6 KB).
   - Fuzzing, and a line-by-line review of the font parsers and JPEG/JPEG2000 decoders: not done.
   - SC4's yank status of serde 1.0.229 needs an online check; per-domain `cargo deny` was run at wasmtime bump time (5 of 5) but not re-reviewed per finding.
   - The Office add-in is not in this repo and was not reviewed.

## 4. Read and not read, per area

**Area A, server** (`area-a-server.md` §1, §6; head 27cef5b5).
- Read in full: `services/docserver/src/{lib,routes,tokens,api,sessions,callback,outbound,history,plugins,ooxml}.rs`, `config.rs:296-892`, `audit.rs`, `coedit/{mod,live,headless}.rs`, `coedit/room.rs` limits, `Outbox`, join/leave/finish, the head of `atrest.rs`, `xdfu.rs` export and copy gates, `static/editor.js` origin handling, `services/suite-serve/src/{lib,main}.rs`, the guard, headers and JWT parts of `services/convert-api`, `packaging/docserver/{Dockerfile,entrypoint.sh,build.sh,compose.yml,install.sh,README.md}`.
- Run: a debug `hoshiya-serve` on 127.0.0.1, plain http and own TLS (`wss://`), with a fake engine and a stand-in host (probes E1-E6).
- Not read or skimmed: `room.rs` sequencing, rebase, persistence and compaction internals; `retention.rs` beyond deletes; `static/{api,coedit}.js` beyond URL and origin lines; `docs-coedit` policy beyond one diff; converter routes (area B); `rehearse*.sh`, Traefik files, `fake-hrm`.
- Not covered: a proxy path, a load test of S4-S6, the real engine tool, image probes, room internals, the editors' handling of a hostile host file, the converter API mounted in the same server (in the image its secret is fresh per start and given to nobody, so it answers 401).

**Area B, converter, hostile files, supply chain** (`area-b-convert-supply.md` §1, §4; head 27cef5b5).
- Read: `convert-api/src/{jwt,routes,app,crypt,gate,runner,config}.rs`; `convert/src/{scan,kind,exec,http,names,job,xdfu,plan}.rs` (`text.rs`, `csvloc.rs` headers only); `sidecars/pdf2docx` and `sidecars/soffice` files; the upstream readers a hostile file reaches (wordcraft, gridcraft, deckcraft, pdfcraft) by three parallel forks, spot-checked; image files under `packaging/docserver` and the sidecar Dockerfiles; `deny.toml`, `ci/deny/*.toml`, `ci.yml`, the setup action, `verify-queue.sh`, `tools.lock`, fetch scripts.
- Run: PoCs outside the repo on Windows (generated hostile files, a `scanpoc` harness over the real `convert` crate); `cargo-deny` advisories offline for `services/` and the root (ok, 3 yanked warnings).
- Not read or not run: `convert-api/src/tls.rs` and the listener limits (reviewed in Phase 5); XDFU stamping and audit paths (XDFU is off by default); the docserver's own routes (area A); fuzzing; the font parsers (hayro Type1/CFF, skrifa, rustybuzz) and the JPEG internals; wasm builds; Linux behaviour (reasoned, not measured); native CVEs of the Python wheels and LibreOffice; `scripts/build-msi.ps1` and the WiX path beyond hash checks, the npm lockfiles, per-domain `cargo deny`; no container was started.

**Area C, clients, plugins, installers** (`area-c-clients.md` §1; head 27cef5b5).
- Read: `services/docserver/static/{api,editor,coedit}.js`, `web/plugins/{host,worker,page}.js`, `web/shell/{shell,history-ui}.js`, the co-edit message gate in `docs-coedit-web`, `docs-plugins/src/bridge.rs`, the editor CSP; desktop `suite-desktop/src/{lib,host,guard}.rs`, `suite-serve` local key gate, `suite-winsec`; `suite-core/src/{plugins,winsec}.rs`; `packaging/windows/suite.wxs` and `scripts/build-msi.ps1:100-130`; Android `AndroidManifest.xml`, `MainActivity.java`, `Plugins.java`, `build.sh`; hyperlink handling in the four editors.
- Run: a local `icacls` experiment as a standard user on folders under `E:\office-target\tmp` (C1 and C2 evidence).
- Not read or not covered: `plugin-host` wasmtime internals and `plugin-api` parsers beyond the carried-finding sites (deep-reviewed at the Phase 7 gate); `Signatures.java`, `Toml.java`; the native editors' `--control` channels (off by default); the egui UI painting a hostile co-edit model; the convert API and `suite-serve` local mode (areas A/B); the Office add-in; the MSI itself as SYSTEM (no VM); no Android device or emulator.

**WP10 triage** (`wp10-lows-triage.md`, head 850bb56e): read-only; every "still open" was read at the cited line; no code built or run. U14 in Sheets: no PDF link export found. The U3 viewer impact was taken from area B.

## 5. Sources that disagree

- Area B counts "Medium 9" in its header but lists 8 Medium rows; the ninth is U1's converter rating (High for the docserver and editors). This report counts U1 as High.
- `docs/phase4/p10-sec-b-fixes.md` leaves the direct `info`/`text`/`render` CLI calls to "the upstream CLI patch (other agent)"; the triage found no such patch in the queue and made it batch 3 (pdfcraft/0941, 0942). Resolved; the fix note is superseded for that item.
- SC5: the triage plans a bump of rustls-webpki and webpki-root-certs in the pdfcraft lock; STATUS records that the pristine lock already had the fixed versions and only the two deny ignores were removed.
- C3 is Low in area C; the triage calls it borderline Medium (an edit-level member can crash other members' tabs). It was fixed in batch 4 either way and is counted Low here.
- U14: area B did not check wordcraft; the triage found it affected and the fix covers both (wordcraft/0942, deckcraft/0942).
- The triage specifies Playwright tests for L9 and C3; the fix notes record that neither was added or run.
- Minor: A7's README line is 163 in area A and 164 in the triage; the triage says the C1/C2 R4 case is "Low (accepted)" while `c1-c2-fix.md` marks it "partly" closed.
