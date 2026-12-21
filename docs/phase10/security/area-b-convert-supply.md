# Phase 10 WP9 security review, area B: converter, hostile files, images and supply chain

| | |
|---|---|
| **Status** | Read-only review on `phase-10` (27cef5b5), 2026-12-21. No repo file changed except this report. Nothing committed. |
| **Method** | PLAN §3: adversarial review with the attacker models of Phases 5, 7 and 9, on the same severity scale. Three parts were run in parallel: (1) `convert-api` and `convert`, reviewed directly; (2) the upstream readers reachable from a hostile file (opus, three forks for pdfcraft, gridcraft and deckcraft); (3) supply chain and images (sonnet). The reports of (2) and (3) were spot-checked against the code (U1 path, U3 path, CI trigger, `install.sh`, deny configs). |
| **Attackers** | (a) Any user who uploads a file: to the converter API, or to a host whose documents the docserver and the editors open. (b) A token holder of the convert API. (c) A compromised dependency or build input. |
| **PoCs** | Only outside the repo: `E:/office-target/tmp/p10-sec-b-poc/` (generated files, the `scanpoc` harness over the real `convert` crate), built into `E:/office-target/p10-sec-b`. The upstream PoCs used the phase-9 release CLIs, whose upstream trees are the same as phase-10's. No container was started. |

Severity scale, the same as in the Phase 5, 7 and 9 reviews:

- **Critical:** code execution, file access outside the job, or one user's data reaching another.
- **High:** SSRF or a local file read into the output; or one small file or request that takes down a shared, long-lived process or exhausts the host beyond the per-job limits.
- **Medium:** a bounded DoS that escapes a limit we claim; a hostile file that crashes or exhausts a shared editor or engine run; or missing defence in depth that a realistic chain needs.
- **Low:** contained by an existing limit, hygiene, or defence in depth.

## 1. Scope

**Read:**

- **`services/convert-api/src`:**
  - `jwt.rs`, all of it.
  - `routes.rs`: origin, guard, auth, healthz, options, precheck, create, lookup, download, stream, zip.
  - `app.rs`: hosts, ids, `get`, `admit`.
  - `crypt.rs`: format, nonce, AAD, reader and writer.
  - `gate.rs`, `runner.rs`.
  - `config.rs`: the auth, secret and TLS rules.
- **`services/convert/src`:**
  - `scan.rs` and `kind.rs`, all of each.
  - `exec.rs`: spawn, env, watchdog, kill.
  - `http.rs`: the sidecar client.
  - `names.rs`.
  - `job.rs`: the in-process output checks, staging and the verdict reuse.
  - `xdfu.rs`: detection helpers and the xlsx path.
  - `plan.rs`: the script builders and sheet names.
  - `text.rs` and `csvloc.rs`, headers only.
- **`sidecars/pdf2docx`:** `server.py`, `worker.py` (limits), `Dockerfile`, `requirements.lock`, `run.sh`.
- **`sidecars/soffice`:** `Dockerfile`, `run.sh`, `worker.py`.
- **Upstream readers, as far as a hostile file reaches them:** wordcraft (docx, odt, rtf, html, doc, fonts), gridcraft (xlsx, xls, ods, csv, recalc), deckcraft (pptx, native format), pdfcraft (cos, filters, hayro, XFA/JS, render), and the converter-facing CLIs.
- **Images:** `packaging/docserver/{Dockerfile,Dockerfile.fake-hrm,entrypoint.sh,compose.yml,install.sh}` and the sidecar Dockerfiles.
- **Supply chain:** `deny.toml`, `ci/deny/*.toml`, `.github/workflows/ci.yml`, `.github/actions/setup/action.yml`, `scripts/verify-queue.sh`, `scripts/tools.lock`, and the fetch scripts.

**Not read or not run:**

- **TLS and the listener:** `convert-api/src/tls.rs` and the listener limits (reviewed in Phase 5, S19 and M-items, and not changed since).
- **The XDFU stamping and audit paths:** XDFU is off by default (`config.rs:130`).
- **The docserver's own routes:** that is area A. The docserver's engine runs appear here only where a hostile file reaches them (U1).
- **Fuzzing and font parsers:** no fuzzing, and no line-by-line review of the font parsers (hayro Type1/CFF, skrifa, rustybuzz) or of the zune-jpeg and hayro-jpeg2000 internals.
- **Builds:** no wasm builds. Linux behaviour (overcommit, the 8 MB main stack) is reasoned, not measured; every PoC ran on Windows.
- **Native CVEs in the Python wheels** (MuPDF, the libxml2 in lxml, the libraries in opencv) and the Debian CVE state of LibreOffice 7.4.7. Both need a scanner or network access.
- **Not checked:** `scripts/build-msi.ps1`, the WiX path beyond the hash checks, the npm lockfiles, and the per-domain `cargo deny` runs (docs, sheets, slides, pdf).

## 2. Findings

Counts: **Critical 0, High 2, Medium 9, Low 19.**

### High

| Id | Sev. | Title | Where | Attack | Impact | Proposed fix | Test idea |
|---|---|---|---|---|---|---|---|
| B1 | **High** | **Quadratic RTF header search in the API's upload check. It cannot be cancelled and it holds a CPU slot.** Reproduced. | `services/convert/src/scan.rs:376-389` (`rtf_headers_with_text` restarts `rtf_group_has_text`, `:392`, at every `{\header`/`{\footer` and scans to the group's end, or to EOF); called from `scan_text`, `:301`; run in-process by `precheck` (`services/convert-api/src/routes.rs:867-868`) in a `spawn_blocking`, `:1019`, while holding a CPU slot, `:1001-1038` | A token holder posts a `.rtf` made only of `{\header` repeated: no text and no closing brace. Measured on the real `convert::scan::scan`, release build, on a busy PC: 32 KB took 0.14 s, 128 KB 2.0 s, 512 KB 37 s and 1 MB 80 s. The work is N groups × the rest of the file, so it is quadratic. Extrapolated from 1 MB to 50 MB (`max_file_mb`): at least about 1 h even if the cost grew only linearly from there, and about 2 days if it stays quadratic. | Each request pins one CPU for hours or days inside the API process. With the default 1-4 `cpu_slots` (`config.rs:554`), a few requests (3 active per user, `app.rs:550`) leave every other user with 503 `busy` for as long as the scan runs. DELETE and `job_timeout_s` do not reach the blocking task. If the client disconnects, the handler future and its `Permit` drop and `Admitted` removes the job, but the thread runs on (not tested). The user can then start more scans, limited only by the rate limit (30 per minute) and Tokio's 512 blocking threads, until the host's CPUs are pinned. The local CLI (`job.rs:1394`) has the same cost, but the user only hurts themself. | One pass instead of a restart at each match: keep a stack of open groups and mark every open, still unmarked header or footer group when visible text appears. Alternatively, stop after N header groups (real RTF files have a few per section) and mark the rest as present. Also see B3 (a deadline for the whole precheck). | `scan::tests`: 512 KB of `{\header` scans in under 50 ms, and a 4x larger file takes under 5x the time. An API test where a 2 MB RTF of that shape gets its 202 within 2 s. |
| U1 | **High** (docserver engine run, editors) / Medium (converter) | **A WOFF1 font in a docx expands without a limit.** Reproduced with `docs-cli convert`. | `upstream/wordcraft/crates/engine/src/io.rs:183-200` (`open_bytes_in` calls `load_embedded_fonts`); `crates/fonts/src/fontdb/user.rs:143-160` (`MAX_DECODED_BYTES` is checked only after `wuff::decompress_woff1`); wuff 0.2.9 `decompress_woff1.rs:13-17,93-98` (`Vec::with_capacity(origLength)` per table, unchecked; table data may overlap) | `word/fonts/font1.odttf` (no `w:fontKey`) is a WOFF1 with `origLength` 0xF0000000 over a 3.9 MB zlib stream of zeros. The docx is 8 KB. With k tables sharing that one stream the cost grows with k. | Converter: 7.7 GB peak in 6.3 s; the 3 GB watchdog catches it late (see B4). The docserver runs `docs-cli coedit-apply` on the room's base through `open_bytes` (`domains/docs/crates/docs-coedit/src/lib.rs:85`), with a timeout only, no memory limit, and 2 at a time (`services/docserver/src/coedit/headless.rs:68-98`). One small uploaded docx can therefore exhaust the host (code path read, not run). In the web editors it crashes the tab of every user who opens the file (4 GB wasm). The desktop app allocates 7.7 GB or more. | Carried wordcraft patch: in `decode_font_file`, for WOFF, parse the header before calling wuff. Refuse `numTables > 1024`, any `origLength` above `MAX_DECODED_BYTES`, and a u64 sum of `origLength` above it. Report the issue to wuff. Area A: put the docserver's engine runs (`coedit-apply`, `{docs,sheets}-diff` in `history.rs:332-480`) under the same memory limit as the converter (see B4). | A fonts unit test: that header with a 1 KB stream returns `TooLarge` without allocating. `docs-cli convert woff_bomb.docx` peaks under 200 MB. |

### Medium

| Id | Sev. | Title | Where | Attack | Impact | Proposed fix | Test idea |
|---|---|---|---|---|---|---|---|
| B4 | Medium | **The tool memory cap is a 100 ms sampler only; there is no OS limit** | `services/convert/src/exec.rs:105-125` (Windows Job Object with kill-on-close only, nothing on Linux), `:369` (`sample_ms: 100`), `:617-635` | Any reader allocation spike: U1, U2 or U4. | The converter claims 2-6 GB per class (`exec.rs:93-100`). A tool commits 14-45 GB within one sample interval (U2 measured 45 GB and an abort), which pushes the host into swap, or OOM-kills other processes, before the watchdog acts. With 4 slots and no container `--memory`, the claimed `mem_budget_mb` (12 GB) is not a bound. On Linux nothing ties the tools to the API's lifetime either. | Windows: set `JOB_OBJECT_LIMIT_PROCESS_MEMORY` (or the job memory limit) on the existing Job Object, at the class cap. Linux: `RLIMIT_AS` or a cgroup per tool (for example a `prlimit` wrapper, since our crates forbid `unsafe` `pre_exec`), plus `PR_SET_PDEATHSIG` or a process group. Use the same mechanism for the docserver's engine runs (U1). | The U2 PDF through `convert --to png` gets exit 5 with a peak commit under 6.5 GB. |
| U2 | Medium | **A JPX image declares 60000×60000 inside a 729-byte PDF.** Reproduced. | `upstream/pdfcraft/vendor/hayro-syntax/src/filter/jpx.rs:34-61` (no pixel budget); `vendor/hayro-interpret/src/x_object.rs:542,1242` (checks only the dictionary's /Width and /Height) | The PDF is converted to png, or natively to docx (`run --script` with `page_render`), or opened in the PDF viewers. | 45 GB committed, then an abort (0xC0000409), before the watchdog acted. | Carried pdfcraft patch: after `Image::new`, apply `image_size_ok(w, h)` and a cap on w × h × components. | Next to `absurd_mask_and_fax_sizes_are_refused_before_decoding`: a blank page, a warning, and a peak under 100 MB. |
| U3 | Medium | **XFA scripts run on open in the converter; boa built-ins allocate without a cap.** Reproduced. | `upstream/pdfcraft/crates/engine/src/lib.rs:3466-3475` (runs unless `js_off`); our scripts never set it: `services/convert/src/plan.rs:673`, `:763`, `services/convert/src/xdfu.rs:1221`; boa 0.22 `String.prototype.repeat` and `Array.prototype.join` call `with_capacity(n)` | An `initialize` script `'x'.repeat(1<<30)` in a 1 KB PDF. | `pdf-cli info` committed 24.6 GB; `text` aborted. Untrusted document script also runs in a server-side conversion and can change the rendered result. | Ours, no upstream change: put `{"tool":"js_enabled","args":{"enabled":false}}` first in every generated script (the tool exists at `upstream/pdfcraft/crates/automation/src/a11y.rs:1013`). Carried CLI patch: no JS in `info` and `text`. For the viewers: capped `repeat`, `pad*` and `join` in `crates/js`. | pdf→png, pdf→txt and pdf→docx on `xfa-one.pdf` each peak under 200 MB. A plan test checks that every script starts with `js_enabled false`. |
| U4 | Medium | **pptx table padding: 2 KB becomes 7.7 GB.** Reproduced, import only. | `upstream/deckcraft/crates/pptx/src/read/shapes.rs:741-756`, `crates/model/src/table.rs:299-308` | 1000 `a:gridCol` and 1000 empty `<a:tr/>` are padded to 1M cells of 3.9 KB each. Up to 10,000 `sldId` entries may point at that one slide. | 7.7 GB in 3 s; three tables passed 12.8 GB and were still growing. It runs in the converter and the Slides editors. | Carried patch: pad only to the widest real row, and/or a per-import cell budget (for example 100k). | The file imports in under 100 MB and 1 s. |
| U5 | Medium (editors) / Low (converter) | **Sheets recalc on open overflows the stack.** Reproduced. | `upstream/gridcraft/crates/calc/src/recalc.rs:1010,1024`, `calc/src/eval.rs:20,131,215` (the depth of 400 restarts for each cell) | A 2000-cell reverse chain with no cached `<v>` (or `fullCalcOnLoad`; .xls is always recalculated). The file is 3-18 KB. | Process abort ("main has overflowed its stack", exit 127). It kills a job in the converter; in the desktop and web editors it loses the user's session. | Carried patch: one depth budget across nested `compute` calls and/or recalc on a big-stack thread; give `#CALC!` instead of aborting. | The file opens with `#CALC!`/`#CIRC!` and no abort. |
| U6 | Medium | **SmartArt that references itself recurses exponentially.** Reproduced. | `upstream/deckcraft/crates/pptx/src/read/shapes.rs:538-552` (from `:430-434`; the only bound is a depth of 32; `diagram_data` is not cached) | A 3.2 KB pptx with two diagram frames that point at each other. | It never finishes (killed at 40 s with 1.95 GB and still rising). The timeout bounds it in the converter, but it hangs the Slides editors. | A set of the drawing parts already on the path; no SmartArt inside SmartArt; cache `diagram_data` per part. | Import in under 1 s. |
| U7 | Medium (editors) / Low (converter) | **A legacy array formula fills up to 16M cells per formula.** Reproduced. | `upstream/gridcraft/crates/xlsx/src/sheet_read.rs:543-555`, `calc/src/recalc.rs:1142-1160` | A 1.4 KB xlsx with one array formula over a huge `ref`; 40 such formulas in 1.7 KB. | 1.4 GB for one formula; over 8 GB in 7 s for 40. The 6 GB watchdog contains one converter job, but not an editor. | A workbook-wide budget for array-fit and spill cells. | arr40.xlsx opens in under 200 MB. |
| U8 | Medium (editors) / Low (converter) | **ODT `<text:s text:c="1000"/>` turns 24 bytes into 1000 characters.** Reproduced. | `upstream/wordcraft/crates/formats/src/odt.rs:1866-1867` (no text budget; content.xml may be up to 256 MiB, `:31`) | A 56 KB .odt. | 4.85 GB in 50 s, caught by the watchdog in the converter. A file of about 250 KB reaches about 11 GB in the editors. | A per-document text budget, as in docbin `MAX_TOTAL_CHARS` (`docbin/src/lib.rs:51`). | s1m.odt opens in under 300 MB. |

### Low

| Id | Sev. | Title | Where | Attack | Impact | Proposed fix | Test idea |
|---|---|---|---|---|---|---|---|
| B2 | Low | Up to 1 GiB of header and footer parts is held in the API's memory per file during the upload check, outside `mem_budget_mb` | `scan.rs:130-137` (`wants_content` keeps every `word/header*`/`footer*` part), `:571-583` (`PART_CAP` 64 MiB each; parts of 1 MiB or less escape the ratio check) | 1,024 `word/headerN.xml` parts of 1 MiB of zeros each. With an upload of about 21 MB the inflate budget reaches 1 GiB. | About 1 GiB per concurrent precheck (up to 4) in the long-lived API process. Not reproduced. | Count the needles while streaming, so the bytes are not kept, or cap the kept bytes per file (for example 64 MiB in all; past it, count as "has it"). | A scan of that file keeps the RSS growth under 100 MB. |
| B3 | Low | The precheck has no deadline and no cancel flag | `routes.rs:1001-1038` | Any slow scan (B1 is the worst case). | The precheck is not bounded by `job_timeout_s` or DELETE, and a client disconnect frees the slot while the work goes on. | Give `scan_with` a deadline or cancel flag that it checks between parts and inside the RTF and HTML loops, and keep the slot until the blocking task returns. | With B1's file and B1 unfixed, a 1 s budget gives exit 9. |
| B5 | Low | No cap on the bytes a tool writes | `exec.rs` (only memory and time are watched); work dirs on tmpfs are recommended (`app.rs:341-371`) | An output that is much larger than its input (csv or txt from an amplifying input). | On a tmpfs `work_dir`, written pages count against RAM, not against the tool's watchdog. The admission check for free disk (`app.rs:569`) runs before the job only. Not reproduced. | Size the tmpfs (as the docserver image does, 256 MB) and check the size of `out/` in the sampler. | A fake tool that writes 2 GB is stopped with exit 9. |
| B6 | Low | pdf2docx sidecar: the slot is taken before the body is read, and the socket has no timeout | `sidecars/pdf2docx/server.py:79-82` | A peer on the sidecar's network sends `Content-Length` and stalls. | The only slot (`SLOTS=1`) is held for ever, and every pdf→docx through the sidecar gets 503. Only reachable from the internal network. | Read the body (with `self.connection.settimeout`) before `sem.acquire`. | A stalled client does not stop a second request. |
| B7 | Low | The only documented way to run pdf2docx publishes it through a dev relay that has egress | `sidecars/pdf2docx/run.sh:56`, `sidecars/soffice/run.sh:74-77` | Operator misuse: the relay runs on the default bridge. | Gives the converter's network an egress path. The relay does no parsing and holds no secrets. | Ship a production compose (sidecar and converter on one `internal` network, no relay), and mark `run.sh` as dev only. | `docker network inspect` shows no default bridge on the production recipe. |
| U9 | Low | A Flate bomb inside PDF streams (scan.rs cannot see it) costs CPU, not memory | `upstream/pdfcraft/crates/cos/src/object.rs:160`, `vendor/hayro-syntax/src/filter/mod.rs:145` | 40 streams of 256 MiB each in 10.4 MB. | `text` took 84 s; the job timeout kills it. `per_page_s` times an attacker-chosen page count buys up to 15 min (`exec.rs:149`). | A per-document budget for decoded bytes. | - |
| U10 | Low | Quadratic .xls shared-string parsing | `upstream/gridcraft/crates/xlsx/src/xls/records.rs:116-119,141`, `xls/mod.rs:381` | 65k CONTINUE records. | Bounded by the timeout. Code reading only. | Keep a running counter. | - |
| U11 | Low | The Sheets PDF export decodes each picture again for every page and anchor | `upstream/gridcraft/crates/engine/src/cmd/print.rs:1255-1262,1300` | Many anchors of a large picture. | Bounded by the timeout. | Cache the decoded picture per export. | - |
| U12 | Low | The deckcraft native loader has looser caps (2 GiB per entry, 4 GiB of media) and is reached by content sniffing under a `.pptx` name | `upstream/deckcraft/crates/format/src/lib.rs:26-30,146-178`; `crates/engine/src/cmd/file.rs:161` | A native-format file named `.pptx`. | In the converter, scan.rs is the effective bound; in the editors there is none. | Lower the caps, or send pptx input to the pptx reader only. | - |
| U13 | Low | HTML `rowspan` amplifies about 850 times | `upstream/wordcraft/crates/formats/src/html.rs:1263`, `:995`; `model.rs:671-719` | 1.16 MB of HTML. | 981 MB in 7 s; linear and not zipped. | A per-document cell budget. | - |
| U14 | Low | Slide hyperlinks of any scheme (`file:`, `javascript:`) are copied into PDF URI actions | `upstream/deckcraft/crates/pdf/src/lib.rs:550` (wordcraft not checked) | A link in a slide. | The output PDF carries the link, which the user's viewer acts on. This is not a fetch. | Allow only http, https and mailto. | - |
| SC1 | Low | `install.sh` loads a tarball, or pulls a tag, without checking a digest | `packaging/docserver/install.sh:364-365`; `--image REF` | A swapped tarball, or a re-pointed tag. | That image runs with the provider secret mounted. The script itself downloads nothing. | Accept `--image-sha256` or `name@sha256:`, refuse a mismatch, and publish the digest with each release. | A tar with one byte changed is refused. |
| SC2 | Low | No image scanner and no rebuild cadence | `packaging/docserver/Dockerfile:5`, `Dockerfile.fake-hrm:2`, `sidecars/*/Dockerfile` | Base CVEs build up over time. | The `bookworm-slim` digest is 62 days old and has no apt layer; `python:3.12-slim-bookworm` is about 61 days old. No concrete CVE was identified. | `trivy`/`grype` and a digest bump in the release checklist (Phase 10 release WP). | A CI job fails on fixable High findings. |
| SC3 | Low | CI installs unpinned tools | `.github/actions/setup/action.yml:19-24` (`stable` toolchain; `tool: cargo-deny,cargo-nextest,trunk` with no versions); `ci.yml:126` (actionlint via `curl \| bash` from a tag) | A new tool release, or a moved tag. | CI is `workflow_dispatch` only and not enabled (`ci.yml:1-16`), with `permissions: contents: read` (`:44`). | Pin the versions from `scripts/tools.lock` (`tool@ver`), check the actionlint archive's hash, and add `rust-toolchain.toml`, before enabling CI. | Lint: every `tool:` entry carries an `@`. |
| SC4 | Low | `yanked = "warn"` in all five deny configs, and `db-path` is a Windows path | `deny.toml:43,45`, `ci/deny/*.toml:45-49` | - | serde, serde_core and serde_derive 1.0.229 (`Cargo.lock:1005`, `services/Cargo.lock`) show as yanked in the offline cache (yank status not verified online). On Linux CI the `E:/...` path becomes a relative directory. | `cargo update -p serde`, then `yanked = "deny"`; set `db-path` per environment. | - |
| SC5 | Low | Deny ignores have no expiry; the distrusted-root fixes are deferred | `ci/deny/{pdf,docs,slides,sheets}.toml` (RUSTSEC-2026-0382/-0383, rustls-webpki 0.103.15 and webpki-root-certs 1.0.9, "next upstream sync"); RUSTSEC-2023-0071 (rsa, "verify only") is not verified | - | Known fixes stay open with no deadline. | Put an `expires` date in each reason, and have `ci.sh` fail when one has passed. Bump the two crates in a carried lock patch in Phase 10. | - |
| SC6 | Low | The five deny configs have drifted | `wildcards` is "deny" in the root and services configs and "warn" in the domains; only `services.toml` has `targets` | - | Policy drift. | One template, or a CI diff of the shared sections. | - |
| SC7 | Low | The docserver tmpfs has no `noexec,nosuid` | `install.sh:396`, `compose.yml:232` | Defence in depth after code execution. | - | Use `--tmpfs /tmp:size=256m,uid=10002,noexec,nosuid`. | - |
| SC8 | Low | The rehearsal files are loose (never shipped) | `compose.yml:215` (`traefik:v3.1` tag, image from 2024-10); `rehearse.sh:22-32` (secrets `chmod 644`); `rehearse-dropin.sh:157` (docker.sock mounted into Traefik) | - | Only a risk if someone copies the rehearsal as a deployment. | Pin by digest, use 600 for the secrets, and add a "not for deployment" header. | - |

**Info:**

- The soffice sidecar (`sidecars/soffice/worker.py:18`) sets no macro or link policy. It is test-only ("Nothing in the product calls it", `Dockerfile:1`) and has no egress.
- The `healthz` route verifies a bearer token without charging failed attempts to `auth_rl` (`routes.rs:444`). This is not a brute-force concern with a secret of 32 bytes or more.

## 3. Checked and sound

**convert-api:**

- **JWT** (`jwt.rs:61-95`): `alg` must be exactly `HS256` before the MAC is computed; the MAC is compared in constant time; `exp` is required, with a 60 s leeway; `nbf` is honoured. `claims` requires `scope = convert`, the configured `iss`/`aud`, a maximum lifetime, and a `sub` of 128 characters or fewer with no control characters. The token is capped at 8 KiB (`routes.rs:306`). The secret must be at least 32 bytes (`config.rs:467`). `auth = none` is refused off loopback (`:440-445`).
- **Job isolation:** `App::get` checks the owner and the id format (`app.rs:610-620`). Ids are 128 random bits from OsRng (`:313-318`). Output names come from `safe_name` (`convert/src/names.rs:19-47`: no separators, controls, bidi characters or devices). The zip entries are deduped from those names (`routes.rs:1361+`). Outputs are served as `attachment` with a fixed type per extension (`:1234-1279`).
- **Encryption at rest** (`crypt.rs`): a key per job, kept in memory and zeroed on drop; nonce = file id ‖ frame index; the AAD binds the job, the role and the LAST flag (truncation, swaps and reordering all fail). The plaintext in `work_dir` is documented (`docs/phase3/api.md:203-217`).
- **Host and Origin rules** (`routes.rs:216-296`) and the trusted-proxy walk of `X-Forwarded-For` (`:162-203`).

**convert:**

- **Subprocess hygiene** (`exec.rs:500-560`): `env_clear`, tools resolved by absolute path, PATH = the tools folder only, stdin null, stdout capped at 8 MiB and stderr at 1 MiB, Windows kill-on-close.
- **Sheet names** reach only argv (no shell), and a leading `-` is refused (`plan.rs:945-948`, `:970-973`). Scripts and `--cmd` are built with serde_json from fixed paths, and pdf-cli confines paths with `resolve_in_root`.
- **Zip scan** (`scan.rs:470-585`): limits from the central directory first, then the measured inflate (each part's declared size, the 1 GiB per-file total, and the request budget); overlapping or out-of-file entries are rejected. A flood of EOCD signatures is rejected at `kind::detect` in 0.01 s (PoC).
- **The sidecar client** (`http.rs`): no proxy, a global timeout, and an answer capped at 4× the input limit.

**Upstream:**

- **No XXE or DTD expansion anywhere:** quick-xml uses home-made trees with depth and node caps; pdfcraft uses roxmltree with `allow_dtd: false`.
- **No zip-slip:** part names never become file paths.
- **Nothing fetched or read:** external relationships, INCLUDEPICTURE/INCLUDETEXT, WEBSERVICE and external workbooks are never fetched or read. HTML images are confined to the HTML file's own folder.
- **No `unsafe` in any upstream workspace.**
- **Nesting and size caps:** depth caps on XML, RTF, HTML, fields, styles, PDF COS objects and the page tree; `image::Limits` on wordcraft decodes; capped metafile, docbin and CFB readers; ODS repeats clipped (1M cells).
- **Nested packages** are kept as bytes and never opened.

**Images:**

- The docserver image: base pinned by digest, numeric non-root user `10002`, no ADD or fetch at build. Compose and `install.sh` run it `--read-only`, with `cap_drop ALL` and `no-new-privileges`. Secrets are mounted as files (700/600). The entrypoint fails closed and echoes no secret.
- The sidecars: on an internal network, with a read-only root, a tmpfs, memory, CPU and pids limits, a non-root user, and `python -I`.

**Supply chain:**

- pdf2docx wheels are installed with `--no-index --require-hashes --no-deps`, and all 10 lines have hashes; `merge_lines.py` is checked by SHA-256.
- Every `uses:` in CI is pinned to a 40-character SHA. The workflow is `workflow_dispatch` only, with no `pull_request_target` and no `inputs.*` inside `run:`.
- `verify-queue.sh` proves that the pristine subtree plus the replayed patch queue equals `HEAD:upstream/<repo>`, and it gates every CI job.
- Git dependencies (craft-libs, winprint) are pinned by `rev`, and `unknown-git`/`unknown-registry` are set to deny.
- The WiX, font and icon fetches check their hashes.

## 4. Carried findings re-verified

PLAN §3 carries no open finding in area B. The carried items are Phase 7 L1-L16 (plugins) and Phase 9 S8/S12/S13, L5-L7 (docserver and co-editing), which belong to areas A and C. In this area:

- **Phase 5 S22 (`cargo deny`):** re-run offline on this head for `services/` and the root (`cargo-deny 0.20.2 ... check advisories`): **advisories ok**. The only warnings are 3 yanked entries (SC4). The local DB is from 2026-12-18. Not re-run per domain.
- **Phase 5 L3 (secrets on the data volume):** still fixed. `entrypoint.sh` reads the secrets from `/run/secrets`, and the converter secret is made anew in the tmpfs each start (`entrypoint.sh:120-123`).
- **Phase 3 gate m4 (container paths in sidecar messages):** still fixed (`http.rs:46-60` `without_paths`).
- **Phase 3 m13 (XDFU):** still partly open, as recorded: the PDF mark is a full save (`xdfu.rs:1224`, `:1276`, `"full": true`), and `x:`-prefixed SpreadsheetML is not scanned. This is functional, not security, and deferred until XDFU is switched on (O10).
- **Phase 7 L7** (Cranelift compile of an untrusted module has no limit) is the plugin host's, and is not repeated here. Phase 9 "not covered" items (`wss://`, load tests) are area A.

## 5. Suggested order for WP10

1. **B1:** a one-pass RTF scan, plus B3 (a precheck deadline). This is ours and small.
2. **U1:** a carried wordcraft patch, plus B4, applied also to the docserver's engine runs (area A).
3. **U3:** `js_enabled false` in our generated scripts (ours, one line per script builder).
4. **B4:** OS memory limits for the tool processes. This mitigates U2, U4, U7 and U8 in the converter.
5. **U2, U4, U5, U6, U7, U8:** carried upstream patches. Report them upstream when that is allowed (no upstream PRs for now).
6. **Lows:** SC3 and SC4 before CI is enabled; SC1 and SC2 in the release WP; the rest when small.
