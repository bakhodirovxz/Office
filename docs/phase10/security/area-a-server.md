# Phase 10 WP9 security review, area A: the document server side

| | |
|---|---|
| **Status** | Read-only review of `phase-10` head 27cef5b5, 2026-12-21. No repo file changed except this report. Not committed. |
| **Scope** | `services/docserver` (routes, tokens, sessions, history, callbacks and SSRF lists, fetch, forcesave, co-edit server), `services/suite-serve` (local web server), `packaging/docserver` (Dockerfile, entrypoint, build, install), plain-http mode, `wss://`. |
| **Attacker models** | (T) a token holder (any session level) with a modified client; (N) a network peer on plain http; (H) a hostile host-supplied file or callback URL; (U) an unauthenticated internet client. |
| **Severity scale** | As Phases 5, 7, 9. High: a lower level gets what a higher level or another document has, or one actor breaks the server or other users' documents broadly. Medium: an authorised (or anonymous) actor exhausts a shared resource or degrades other users' documents in a bounded way. Low: bounded, needs an unusual setup, or defence in depth. |

## 1. Scope read

Read in full: `services/docserver/src/{lib,routes,tokens,api,sessions,callback,outbound,history,plugins,ooxml}.rs`,
`src/config.rs:296-892` (resolve and every start check), `src/audit.rs`, `src/coedit/{mod,live,headless}.rs`, `src/coedit/room.rs`
(limits, `Outbox`, join/leave/finish: `:60-300`, `:880-1110`), the head of `src/atrest.rs`, `src/xdfu.rs` (export and copy gates),
`static/editor.js` (origin handling), `services/suite-serve/src/{lib,main}.rs`, `services/convert-api/src/{routes.rs:96-400, tls.rs:55-240,
jwt.rs}` (the guard, headers, connection limits and JWT the docserver relies on), `packaging/docserver/{Dockerfile, entrypoint.sh,
build.sh, compose.yml, install.sh (secret handling, ports, run flags), README.md (quick start, co-editing, proxy)}`. Diffs since the
Phase 9 WP12 review on the docserver and `docs-coedit` policy (`git log 0caf3b00..`): 8e53a93a, e7ea5a15, e0cc8863 read.

Not read, or only skimmed: `coedit/room.rs` sequencing/rebase/persistence internals (`submit_ordered`, log and fsync, compaction
bookkeeping; reviewed in depth by Phase 9 WP12 and p9-sec, no commit since except S4/S5), `retention.rs` beyond its deletes,
`static/{api.js,coedit.js}` beyond the URL and origin lines, `docs-coedit` policy beyond the 8e53a93a diff, the convert-api converter
routes (`/api/v1/jobs`, area B), `rehearse*.sh`, Traefik files, `fake-hrm`.

## 2. Findings

No Critical and no High finding. Three Medium, four Low, one Info. Every Medium is reproduced against a running `hoshiya-serve`
built from this head (section 5).

| Id | Sev. | Title | Where | Attack | Impact | Proposed fix | Test idea |
|---|---|---|---|---|---|---|---|
| A1 | **Medium** | **One editor's saves starve the server's two engine slots; other documents' saves fail and their final files are deferred** | `coedit/mod.rs:936-951` (`coedit_save_bytes` runs the engine on every save in a room), `coedit/headless.rs:107-140` (`MAX_RUNNING = 2`, process-wide; a waiter gives up after `timeout_s` = 120 s, `config.rs:846`), `api.rs:328-340` (the engine runs before `put_version`, so the 500-version cap does not bound it) | (T, edit level) Mallory joins a room of any document she may edit and sends `POST /ds/session/{sid}/save?seq=0` with any sound .docx body from a dozen connections in a loop. Each request runs the engine on the room's snapshot and log; she can make each run long by growing her room's log (up to `coedit_max_log_mb`, 64 MiB) | Every other room on the server waits for a slot: a forced save in another user's document is refused 409 after 120 s (E3); a last close or idle close there gets no file (`"deferred"`, `mod.rs:724-750`), and after 12 tries (`FINAL_TRIES`, about 3 h at the image's 15-min idle close) the host gets **status 3, a save error, for documents Mallory has no access to**; compaction of every room stalls too (`mod.rs:987-1016`), so long rooms end at `log_full`. Bounded: it lasts while she keeps sending; the log and copies stay on disk | A per-session (or per-room) single-flight on the engine for saves: a save while the same room's engine run is in flight waits for that result instead of starting another (the head is the same), and a save whose head equals the last built head reuses that file. Also a per-room share of the slots (a room may hold at most one slot while another room waits), and check `room()`/the version cap before the engine run | Unit: two rooms, a fake `HeadlessApply` that sleeps; 8 parallel saves in room A must not delay a save in room B by more than one run. Socket test: room B's save answers 200 within 2 runs while room A is flooded |
| A2 | **Medium** | **The first `GET /document` of a session can be raced: N parallel calls make N provider fetches, N in-memory copies and N stored versions, from any session (view included)** | `sessions.rs:758-800` (`ensure_document`: "the fetch runs outside the lock; two racing opens may each fetch", the `shortcut:` note calls it harmless), `api.rs:249-254` | (T, any level) With one session token from any signed config (a view config is enough), send 32 `GET /ds/session/{sid}/document` at once before version 1 exists (per address; through a trusted proxy up to the 1024 total). Each request fetches `document.url` and holds the whole body (up to `max_document_mb`, 100 MB in env mode) plus a stamped copy for edit sessions; each one then adds a version file | Memory and disk amplification that bypasses both the create rate limit (one session) and the version cap's intent: measured 12 parallel calls on a 40 MB document: **12 provider fetches, 12 version files (480 MB on disk), peak working set 93 → 557 MiB** (E2). At 100 MB and 32 calls that is about 3.2 GB of memory in one burst: an OOM kill of the container (the G1 failure mode) for every user, by any viewer of a large document. Also N times the load on the provider | Make the first fetch single-flight per session: take a per-sid in-flight marker (or re-check `versions.is_empty()` under the lock and keep a "fetching" flag in the record) so later callers wait for the first fetch's result; and a process-wide cap on concurrent provider fetches (a semaphore of, say, 8). Then remove the `shortcut:` comment | `tests/outbound.rs`: a fake provider that counts GETs and answers after 1 s; 10 parallel `document` calls of one session → exactly 1 fetch, 1 version, all 10 answer 200 with the same bytes |
| A3 | **Medium** | **Anonymous 2 MiB bodies are buffered before the token check on the co-edit long-poll route (the G1 shape again)** | `coedit/live.rs:304-310` (`poll_post` takes `body: Bytes`; axum's default 2 MiB limit applies; `authorize` runs inside the handler at `:314`); the route has no `DefaultBodyLimit` (`api.rs:640-643`), and the extraction happens even with co-editing off (the `cfg.on` check is in the handler) | (U) No token, any 32-hex sid: open connections to `POST /ds/session/<sid>/steps` and send 2 MiB - 1 bytes on each, then hold them (there is no body read timeout, A4). 32 connections per address; behind the recommended TLS proxy the per-address cap does not apply (G2), so up to `max_connections` = 1024 | Server memory: measured **+61 MiB for 30 held connections from one address** (29 → 90 MiB, E1); a 2.2 MB body is answered 413 before any token check while a 1.5 MB one gets 401 (proof of pre-auth buffering). Behind a proxy about 2 GiB, enough to OOM a memory-limited container (the installer copies the old container's limit). Smaller than G1 (100 MB per request) but unauthenticated | Read the body after `authorize`, as `read_body` does for save (`api.rs:305-309`), capped at `max_step_bytes + 4096`; or at least `DefaultBodyLimit::max(limits.max_step_bytes + 4096)` on the `/steps` POST (the handler refuses anything longer anyway, `live.rs:318-321`) | Like `outbound.rs:1003` `a_body_is_read_only_after_its_token`: a 3 MB body with no or a junk token must get 401 (today 413) |
| A4 | Low | **No timeout on reading a request body: a trickled body holds a connection slot up to `max_age` (70 min)** | `convert-api/src/tls.rs:145-151` (only `header_read_timeout`; `max_age` = `max(upload_timeout_s, 3600) + 600` s, `:79`), reached through the docserver's pre-auth routes (`POST /ds/session`, 128 KB; A3's `/steps`) | (U) Send a request head with `Content-Length: 1000`, then one byte every 20 s. 32 such connections per address hold that address's share; addresses are keyed per IPv4 address or IPv6 /64, so an attacker with 32 IPv4 addresses (or one IPv6 /59, i.e. 32 /64s, `convert-api/src/app.rs:120-128`) holds all 1024 slots | Denial of service of the whole server (editors, saves, callbacks' file route excepted when on its own listener) for up to 70 min per wave. Behind Traefik its own `readTimeout` (60 s) cuts these; in the plain-http mode without a proxy (the ONLYOFFICE-style quick start, `README.md:11-35`) nothing does. Measured: a trickled create request was neither answered nor cut after 252 s with 12 body bytes sent (E5) | A body read deadline per request (e.g. a `tower_http::timeout::RequestBodyTimeoutLayer` of 30-60 s on every route except the converter's upload, which keeps `upload_timeout_s`); and a lower per-address share for unauthenticated routes | Hardening test: a body trickled 1 B / 5 s on `/ds/session` is cut within the deadline |
| A5 | Low | **History compare has no concurrency cap and no disk floor** | `history.rs:420-485` (each request writes both versions in plaintext to the session folder and starts `docs-diff`/`sheets-diff` with a 120 s deadline; no slot like the engine's, no `room()` check) | (T, edit session or a `view_history` provider) Many parallel `GET .../history/{a}/compare/{b}` on the two largest versions | N diff processes (each parsing two documents of up to `max_document_mb`) and 2 x N plaintext copies on the data volume, past `min_free_mb`. Bounded by connections and the 120 s deadline; same class as Phase 5 L1 | A small process-wide semaphore for compare (as `engine_slot`), and `ds.room(&rec, a+b, false)` before writing the scratch copies | Unit: with the cap at 1, a second concurrent compare waits or is refused 503; with `min_free_mb` huge, compare is 507 |
| A6 | Low | **Plaintext engine scratch folders survive a crash and are never swept** | `coedit/headless.rs:44-49`, `:104-106` (`<data_dir>/tmp/coedit-<rand>/` holds the room's base document and its whole step log in plaintext, removed only at the end of the call); `history.rs:179-193` sweeps `compare-*` leftovers at start, nothing sweeps `tmp/coedit-*`; `retention.rs` deletes only `sessions` and rooms | (H/operator) An OOM kill or restart during a final-file or compaction run (the 120 s window; A1 makes runs long) | With `encrypt_at_rest = true` the volume keeps an unencrypted copy of a document and its edits indefinitely: the at-rest promise (`atrest.rs:1-9`, theft of the disk or a backup) is broken for those documents | Sweep `<data_dir>/tmp/coedit-*` at start next to `sweep_compare_leftovers`; better, write the scratch files under `/tmp` (the container's tmpfs) instead of the data volume | Start test: plant `data_dir/tmp/coedit-x/base.docx`, start, assert it is gone |
| A7 | Low | **The README's nginx snippet for the live channel omits `Host` and `X-Forwarded-Proto`** | `packaging/docserver/README.md:163` | (operator) An nginx front copied from the README sends `Host: <upstream>` and no `X-Forwarded-Proto` | Fails closed (the guard answers 421 `bad_host` or redirects every request to `public_url`, `convert-api/src/routes.rs:243-279`), so no exposure; the WebSocket's `Origin == Host` check also needs the client's Host. A proxy path that was never tested (Phase 9 not-covered item) | Add `proxy_set_header Host $host; proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for; proxy_set_header X-Forwarded-Proto $scheme;` and run the WP10 gate harness once through nginx and once through Traefik with `wss://` | WP12 fresh-install check through a proxy |
| A8 | Info | The README quick start runs the container without `--read-only --cap-drop ALL --security-opt no-new-privileges` (the installer and compose set them) and puts `JWT_SECRET` in the container's environment (visible to `docker inspect`; ONLYOFFICE-compatible, the README already suggests `JWT_SECRET_FILE`) | `README.md:15-25` | - | Defence in depth only: the process is uid 10002 with no file capabilities | Add the three flags to the quick start and lead with `JWT_SECRET_FILE` | - |

## 3. Carried findings re-verified on this head

Only the carried items in this area. "No change" = the code at the cited place is as the earlier review described it and no
commit since touches it (`git log` on the files).

| Id | Origin | Status on 27cef5b5 | Evidence |
|---|---|---|---|
| L14 | Phase 7 (`docs/phase7/gate-review.md:90`) | **Open, unchanged.** The wrapper page's `connect-src` is the union of every provider's plugin grants | `services/docserver/src/routes.rs:66-70`, `plugins.rs:57-67` (`plugin_origins`, the `shortcut:` comment is still there) |
| L15 | Phase 7 (`gate-review.md:91`) | **Open, unchanged.** `suite-serve` web local mode accepts an enabled plugin without a SHA-256 pin (`pins.get(..).is_none_or(..)`) | `services/suite-serve/src/main.rs:191-200` |
| S8 | Phase 9 (`docs/phase9/wp12-security.md:39`) | **Open, documented** (decision 3). Policy unchanged except 8e53a93a, which only factors the level check into `permits()` (same result for every level, read) | `domains/docs/crates/docs-coedit/src/policy.rs` (8e53a93a diff) |
| S12 | Phase 9 (`wp12-security.md:43`) | **Open, documented.** No revocation of a live session; a session lives to the config's `exp` (max 12 h) | `sessions.rs:21`, `:391-394`; `coedit/live.rs:90-105` (renew re-checks only the token) |
| S13 | Phase 9 (`wp12-security.md:44`) | **Accepted**, unchanged | `room.rs:973` (`peers` in `welcome`) |
| p9-sec L5 | `docs/phase9/wp8.md:161` | **Open (partly), unchanged**: no commit to `room.rs` since 0caf3b00 except S4/S5 (72e7e34d) | `git log 0caf3b00.. -- services/docserver/src/coedit/room.rs` |
| p9-sec L6 | `wp8.md:162` | **Documented, still true**: every `forbidden/forged/bad_steps/passthrough` refusal is audited and ends the socket (`live.rs:67-73`); a new socket needs a new connection | `coedit/live.rs:62-81` |
| p9-sec L7 | `wp8.md:163` | **Documented, still true**: protection read from the seed only | `coedit/mod.rs:419-426` |
| Phase 9 "not covered": `wss://`, proxy path | `docs/phase9/gate-review.md:78-79` | `wss://` on the server's own TLS **tested here** (section 5, E4). The Traefik/nginx proxy path was not run (no proxy container started); see A7 for the nginx note | section 5 |
| Phase 9 "not covered": load test of S4-S6 against a running server | same | **Not run** (section 6). S4/S5/S6 code re-read: byte cap `room.rs:80-85`, `:145-156`; place reserve `room.rs:906-913`; repeated hello writes nothing `mod.rs:541-548` | read |
| Phase 5 G1 (pre-auth body) | `docs/phase5/gate-security.md:72` | Fixed for save/autosave/close/export (bodies read after `authorize`, `api.rs:305-309`). **A new instance on the co-edit long-poll route: A3** | E1 |
| Phase 5 plain-http residuals (S1/S11/S24 sniffable tokens, S13, S14, S17) | `gate-security.md:308-313` | Unchanged and documented (README quick start warns, `README.md:37-47`). The live channel adds one more: over `ws://` the session token in the `hello` frame is readable on the path (same exposure as the bearer header, owner decision P9 "plain ws allowed") | `coedit/live.rs:4`, `:189-192` |

## 4. Checked, no finding

- **Tokens.** Session, file and export tokens are HS256 under separate HMAC subkeys of `server_secret` (`tokens.rs:39-44`), with a
  `purpose` claim, strict `exp >= now` and a lifetime cap (`tokens.rs:56-60`); `alg` must be exactly HS256 before the MAC
  (`convert-api/src/jwt.rs:64-76`). A session token is bound to sid, user and provider and checked against the record on disk
  (`api.rs:133-146`); another session's token and a missing session get the same 404. File tokens bind sid, version and digest
  (`api.rs:466-472`); export tokens bind sid, digest and the path's name (`api.rs:604-609`).
- **Config tokens.** The provider is the one whose secret verifies (`sessions.rs:283-304`); an `iss` must match; `exp` over 12 h is
  refused; only the signed payload is read (S5). Every config text field is length- and control-checked (`sessions.rs:206-216`);
  `document.key` is `[0-9A-Za-z._=-]{1,128}`; the user name is XML-escaped before it goes into `core.xml` (`ooxml.rs:95-99`).
  Edit needs mode, permission, a callback URL and an `edit_types` entry (`sessions.rs:376-379`).
- **SSRF.** `document.url` and `callbackUrl` must match an exact `scheme://host:port` of the provider's list at create, and again at
  each fetch/callback (`sessions.rs:231-252`, `callback.rs:105`); the URL text admits only printable ASCII without `\`; the authority
  split (`/ ? #`) matches the `http` crate's, so no parser differential; user info, `%`, `@` are refused by `origin()`
  (`config.rs:326-332`). The resolver judges every address once and ureq connects to those (`outbound.rs:119-147`); no redirects,
  no proxy, size caps while streaming, total timeouts. 169.254.169.254 and fd00:ec2::254 are refused even for `internal` entries.
- **Internal listener.** File route only, peer-gated (`routes.rs:139-165`); shared layout merges only the file route
  (`routes.rs:170-175`). The installer maps the old container's port 80 to the public port, never the internal one
  (`install.sh:285-295`).
- **Routes and headers.** Baseline headers on every answer, a route may only set CSP/cache/XFO and CORP `cross-origin`
  (`convert-api/src/routes.rs:102-150`); only `api.js` is CORP cross-origin; only `/ds/editor` and the editors carry
  `frame-ancestors` with the providers' origins; exports are `Content-Disposition: attachment` with a type from a fixed list,
  body-type checked, names without bidi/invisible characters (`api.rs:483-545`). The Host/Origin guard covers every docserver route
  including the WebSocket upgrade, and the socket route checks `Origin == Host` again (`live.rs:133-151`, tested E4).
- **History.** Restore needs edit, a fetched document (G3) and no live room (S10); view sessions see history only with
  `view_history` (L4); `compare` runs a fixed tool path with argv only, a deadline and an output cap (`history.rs:332-418`).
- **Co-edit (changes since WP12).** S7 (`mod.rs:811-886`): with the engine tool no client bytes become the final file; S9
  protection read through rels; S10; S11 coalescing (`mod.rs:152-198`). 8e53a93a changes only client code and factors the server's
  level check (same results).
- **suite-serve.** Static files through tower-http `ServeDir` (normalised paths, no `..`); editor CSP hashes only inline blocks of the
  dist's own `index.html` (`lib.rs:103-150`); the desktop gate (`local_key`, cookie name derived from the key, constant-time compare,
  `lib.rs:251-305`); the docserver secrets must differ from the converter's (`lib.rs:510-532`).
- **Packaging.** Base image pinned by digest; non-root uid 10002; the installer runs `--read-only --cap-drop ALL
  --security-opt no-new-privileges`, tmpfs `/tmp`, secrets mounted read-only, 0600 files in a 0500 dir owned by 10002
  (`install.sh:368-374`, `:395-403`); the entrypoint refuses quotes, backslashes and control characters in every `DOCSERVER_*` value
  before writing TOML (`entrypoint.sh:53-56`, `:70`), never prints secrets, writes the provider secret 0600 (`umask 077`, `:22`) to the
  tmpfs and unsets `JWT_SECRET` before `exec` (`:32`); numbers are checked.

## 5. Evidence (this PC)

`hoshiya-serve` debug build of this head (`CARGO_TARGET_DIR=E:/office-target/p10-sec-a`, 6 min), run on 127.0.0.1 only: plain http
(`tls = "none"`, port 18787) and, for E4, the server's own TLS (port 18788, a throwaway self-signed certificate). A Python stand-in
for the host on 127.0.0.1:18790 serves the document and answers every callback `{"error":0}`. Co-editing on, `coedit_grace_s = 0`,
`coedit_cli` = a fake engine (`.bat`: wait 10 s or 30 s, then copy the base file to the output). The PoC scripts are kept in
`E:/office-target/p10-sec-a/poc/` (`poc1`..`poc6`, `lib.py`, `host.py`); the throwaway secrets, keys and data were deleted after. No
Docker container was started.

| # | Finding | Probe | Result |
|---|---|---|---|
| E1 | A3 | `POST /ds/session/000..0/steps`, no token, body 1.5 MB / 2.2 MB; then 30 connections each sending 2 MiB - 1 bytes and holding | 401 / **413 "Failed to buffer the request body"** (the limit is hit before the token check). Working set **29 → 90 MiB** with the 30 held, back to 31 MiB after they close |
| E2 | A2 | One **view** session, 12 parallel first `GET .../document`, host answers after 2 s | 12 x 200, **12 version files**; with a 40 MB document: peak working set **93 → 557 MiB**, 480 MB written |
| E3 | A1 | Mallory (edit, room "attacker-doc") loops `POST save?seq=0` on 12 connections; Alice (edit, room "victim-doc") saves once | fake engine 10 s: Alice's save **13.2 s idle → 82.0 s** under the flood; fake engine 30 s: Alice's save **409 "the server cannot build the document now" after 120.4 s** |
| E4 | carried (`wss://`) | Builtin TLS, `wss://.../live`, `hello` with the session token; a junk token; `Origin: https://evil.example` | `welcome` (level `edit`); `refused unauthorized`; **HTTP 403** on the upgrade. `wss://` works on the server's own TLS |
| E5 | A4 | `POST /ds/session` head with `Content-Length: 1000`, then 1 byte every 20 s | **still open after 252 s**, no answer (the connection would live to `max_age`, 4200 s) |
| E6 | A6 | A save in a room (engine running), then `taskkill /F` of the server, then a restart | `data/tmp/coedit-<rand>/{base.docx, steps.jsonl}` present during the run, **still there after the kill and after the restart** |

No repo test was run (the findings are open; their tests are proposed in the table).

## 6. Not covered

- **A proxy path** (Traefik or nginx in front, `tls = "upstream"`, `wss://` through it): not run; no container started. Only the server's
  own TLS was tested (E4). A7 is from reading.
- **A load test of S4-S6** against a running server (many members, slow readers, view sessions filling a room): not run; re-read only.
- **The real engine tool** (`docs-cli coedit-apply`): A1 was shown with a fake engine whose run time was chosen. How long the real tool
  takes on a large log was not measured; the finding stands on the shared two-slot design and the unbounded save rate, not on a number.
- **Docker image probes** (read-only root, capabilities, the entrypoint's refusals): not rerun on this head; the Phase 5 Docker results
  (`docs/phase5/gate-security.md:180-196`) and a read of the current files only. The base image digest's age (`Dockerfile:5`) was not
  checked against Debian security updates (no network fetch from this PC's containers).
- **Room internals** (`room.rs` sequencing, rebase, log persistence and fsync, compaction bookkeeping) and the `docs-coedit` policy
  beyond the 8e53a93a diff: left to the Phase 9 WP12 and p9-sec reviews; no commit since touches them except S4/S5.
- **The editors' handling of a hostile host file in the browser** and `static/coedit.js`/`api.js` beyond the origin and URL lines.
- **The converter API** mounted in the same server (`/api/v1/jobs`): area B. In the image it is reachable but its secret is made fresh in
  the tmpfs at every start and given to nobody (`entrypoint.sh`), so it answers 401 to everyone.
