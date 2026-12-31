# WP7 evidence: the operator guide, procedure by procedure

Date 2026-12-22, branch `p10-ops` (worktree `E:/office-wt/p10-ops`), Windows 10 host, Docker 29 (Docker Desktop), local only.
The guide is `docs/ops/`. What follows is what was actually run. Anything not listed here was **not run**. Sections 1-9 are the first
round; section 10 repeats and extends it on the release candidate 0.9.1.

## Images used

| Image | Built | Has the F7 format marker |
|---|---|---|
| `hoshiya-docserver:p9cli` (old) | 2026-12-19 | no |
| `hoshiya-docserver:0.7.0` (new) | 2026-12-21 | no |
| `hoshiya-converter:0.7.0` | 2026-12-21 | n/a |
| `office/pdf2docx:dev` (stands in for `pdf2docx:local`) | 2026-10-21 | n/a |

Both document server images are older than the code on `p10-ops`. The marker (below) needs a rebuilt image; building one is a
full Rust build in a container plus the dists, which was too heavy while a long CI run used this machine, so **the marker was not
tested in an image**. All image runs below therefore run servers without the marker, which is the "existing data without a marker" case.

## Test harness (not part of the repo, in `E:/office-target/p10ops-run`)

- Containers, network, volume, ports with the prefix `p10ops-` (`p10ops-net`, `p10ops-tools` internal, `p10ops-data`, host ports
  18081 and 18082). All removed at the end; no other container or image was touched.
- The "application" is `ci/web-smoke/generic-host/host.mjs` run in a `node:22-alpine` container (`p10ops-app`), with
  `docs-python-docx-blank.docx` from `ci/web-smoke/fixtures/`. It signs the editor config and takes the save callbacks.
- A small node driver (a throwaway file in the run folder) opens a session the way a page does (`POST /ds/session`), then calls
  `GET /ds/session/{sid}/document`, `POST .../save` and `POST .../close` with the session token. It sends `Host: localhost:18081`
  because the server answers 421 `bad_host` to any other host name (that refusal was seen and is in the troubleshooting table).
  There was **no browser** and **no co-editing room** in these runs.
- The commands in the guide use the names `docserver`, `docserver-data`, `appnet`, `app`; the runs used `p10ops-ds`,
  `p10ops-data`, `p10ops-net`, `p10ops-app` and `-p 18081:8787`, `DOCSERVER_PUBLIC_URL=http://localhost:18081`. Nothing else differed.
  Secrets were made with the guide's `openssl rand` lines (throwaway, never printed). The guide's `chown -R 10002 secrets && chmod 0400`
  line was **not run**: the bind mount is a Windows folder, where Linux permissions do not apply.

## Procedures

### 1. Install, plain-http quick start (image `p9cli`)

The guide's `docker run` (read-only root, `--cap-drop ALL`, `no-new-privileges`, tmpfs `/tmp`, volume on `/data`, `./secrets:ro`,
`JWT_SECRET_FILE`, public URL, fetch allow, frame origin, internal port/url/allow). Result after 15 s:

- `docker inspect --format '{{.State.Health.Status}}'` printed `healthy`.
- `curl http://localhost:18081/healthz` returned HTTP 200 with the body `{"ok":true}` (and the security headers).
- The log showed the four start-up lines the guide lists: `warning: internal_listen 0.0.0.0:8780 listens on every interface`, `warning: provider "docsapi": require_exp = false ...`, `tls = "none": plain http`, then `hoshiya-serve listening on http://0.0.0.0:8787`.
- Session A and B opened (HTTP 200), `document` returned 2306 bytes (the fixture), `save` answered `{"callback":"ok","dirty":false,"version":2}`
  and the host received status 6; `close` of A answered `{"callback":"ok","status":2}` and the host received status 2 with the
  same sha256. Session B was left open. `/data` then held `docserver/` (`audit.jsonl`, `history/`, `queue/`, `sessions/`) and
  `store/`; no `secrets/` (they were mounted).

Not run: the https production variant (certificate), the proxy path, `docker load` and `sha256sum -c SHA256SUMS`.

### 2. Backup (config, then data)

```
docker inspect --format '{{range .Config.Env}}{{println .}}{{end}}' p10ops-ds | grep -E '^(JWT_|DOCSERVER_)' > backup/docserver.env
tar czf backup/config.tgz ...            # run in the form: cp -a secrets backup/secrets; tar czf backup/config.tgz -C backup docserver.env secrets  (532 bytes)
docker stop p10ops-ds
docker run --rm -v p10ops-data:/data:ro -v "<run dir>/backup:/b" alpine tar czf /b/data.tgz -C /data .     (4656 bytes)
docker start p10ops-ds                   # healthy again after 12 s
```

The guide gives the simpler form `tar czf backup/config.tgz secrets backup/docserver.env`; that form was run afterwards on the same
files (it lists `secrets/audit-key`, `secrets/ds_jwt`, `secrets/server-secret`, `backup/docserver.env`; 540 bytes). The `docker`
`inspect` line and the data tar were run exactly as written.

### 3. Upgrade `p9cli` to `0.7.0`, data kept

`docker stop`, `docker rm`, then the same `docker run` with `hoshiya-docserver:0.7.0` on the same volume and secrets. Healthy after
15 s, `/healthz` `{"ok":true}`, log showed the same four lines and no refusal. The session B opened **before** the upgrade then
answered `document` 200 (2306 bytes, same sha256 prefix `2430a8215d26c814`) and `save` answered `{"callback":"ok",...,"version":3}`. The
closed session A answered 404 (`no such session`) before and after, as designed. This is the evidence for "an open session
survives a restart". Not run: a browser editor reconnecting, and a co-edit room across the restart (the guide cites the Phase 9
measurement instead and says so).

### 4. Rollback, `0.7.0` to `p9cli`

Same steps in reverse on the same volume: healthy in 15 s; session B `document` 200 and `save` version 4.

### 5. Audit check

`docker cp p10ops-ds:/data/docserver/audit.jsonl ...` and, with the converter image,
`docker run --rm -v <dir>:/w:ro --entrypoint /app/convert hoshiya-converter:0.7.0 xdfu-verify /w/audit-copy.jsonl --key /w/secrets/audit-key`
printed `the chain is intact (HMAC checked), 14 lines`; with a random key it printed `the audit log is broken at line 1: the hash does
not match its content (the line was changed, or the key is not the one that wrote the log)`. (`convert` is not on the PATH of the
converter image, hence `/app/convert` in the guide.) The 14 lines were `session.create` x2, `document.fetch` x2, `save` x4, `callback` x5, `close` x1.

### 6. Restore

- Disaster: `docker rm -f p10ops-ds; docker volume rm p10ops-data; rm -rf secrets`; `tar xzf backup/config.tgz` brought back
  `secrets/audit-key`, `ds_jwt`, `server-secret`.
- Config only: start `0.7.0` on a new empty volume: healthy; the old session B answered 404; a **new** session opened and read its
  document (200, 2306 bytes). The host application needed no change (same shared secret).
- With data: remove the container and volume, `docker volume create`, `docker run --rm -v p10ops-data:/data -v <dir>/backup:/b:ro alpine tar xzf /b/data.tgz -C /data`,
  start: healthy; session B `document` 200 again. Audit check of the restored log: `the chain is intact (HMAC checked), 10 lines`
  (the data copy was taken before the upgrade, so 10 lines, not 14).

### 7. Refusals quoted in the troubleshooting table (each seen once, on `0.7.0`)

- No `audit-key` with an existing keyed log: the container exited with code 2 and `server: docserver: the audit log /data/docserver/audit.jsonl is damaged: line 1: the log is keyed (HMAC-SHA256); give the key file`, after the entrypoint warning `no /run/secrets/audit-key: the audit log's chain is not keyed`.
- Missing shared secret file: `entrypoint: JWT_SECRET_FILE: cannot read /run/secrets/ds_jwt`.
- Missing setting: `entrypoint: DOCSERVER_FETCH_ALLOW is required (packaging/docserver/README.md, docs/phase5/dropin.md D6)`.
- Wrong `Host`: HTTP 421 `{"error":{"code":"bad_host","message":"this host name is not served here"}}`.

### 8. Converter and the pdf2docx helper

`hoshiya-converter:0.7.0` with the guide's `convert.toml` (secret of 32 bytes made with `head -c 32 /dev/urandom | od ...`), tmpfs
`/tmp:size=2g,uid=10003`, port 18082, and `office/pdf2docx:dev` on an internal network (`--memory 2g --pids-limit 128`, read-only root)
joined to the converter with `docker network connect`; env `CONVERT_PDF2DOCX_URL=http://p10ops-pdf2docx:8080`, `CONVERT_PDF_FALLBACK=1`.
Healthy in 15 s. `/healthz` without a token: `{"ok":true}`. With an HS256 token (`sub`, `scope = "convert"`, `exp`):
`{"ok":true,"queue":{"active":0,"max":100},"sidecars":{"pdf2docx":true},"tools":{"docs-cli":true,"pdf-cli":true,"sheets-cli":true,"slides-cli":true}}`;
`GET /api/v1/formats` answered the format lists. **No conversion was run**, and `pdf2docx:local` was not built (`fetch-wheels.sh` needs
index access); the existing local helper image was used.

### 9. F7: the data format marker (native only)

No marker existed (a search of `services/docserver/src` found no format or schema version; only the at-rest `DSAR1` file magic and the
`encrypt` check file). Added in `services/docserver/src/config.rs`: `check_data_format` runs at start (before the sweeps), reads
`<data_dir>/format`; a missing file is written as `1` (existing data with no marker is format 1); a number above 1 stops the start with
`docserver: data_dir is format N, written by a newer server (this one reads format 1): upgrade the server, or restore a backup made with this version`;
an unreadable value stops it with `docserver: <path>: not a format number`.

Test `config::tests::data_format_marker_is_written_and_a_newer_one_refuses` (existing data without a marker gets `1`; a second start
keeps it; `2` is refused; `x` is refused). Command, with `CARGO_TARGET_DIR=E:/office-target/p10-ops CARGO_BUILD_JOBS=2
CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0`:

```
cargo test -p docserver --lib data_format      -> 1 passed (first build 8 min 34 s)
cargo test -p docserver --lib                  -> 50 passed, 0 failed, 1 ignored
cargo fmt -p docserver                         -> no change beyond the new lines
```

Not run: an image with the marker, an upgrade from a marker-less image to a marker image, the integration tests of `services/docserver/tests/`
and `cargo clippy`.

### 10. Release candidate 0.9.1 (2026-12-22 and 2026-12-23)

Images built on `phase-10` 50d72ab8: `hoshiya-docserver:0.9.1` (733 MB, `sha256:32639ccb...`) and `hoshiya-converter:0.9.1` (355 MB,
`sha256:c0eab0ec...`). These runs close gaps named in sections 1-9.

| Run | Result |
|---|---|
| `rehearse-generic.sh` (own https certificate) | 9 passed |
| `SCHEME=http rehearse-generic.sh` | 9 passed |
| `SCHEME=nginx rehearse-generic.sh`, the README snippet in front (script and README newer than the image, server the same) | 9 passed; all 7 live-channel requests answered 101 |
| `rehearse-dropin.sh` (Traefik by labels, then by file; dry run, install, rerun, browser, rollback) | 67 passed, 0 failed; the room uses the WebSocket |
| `sha256sum -c SHA256SUMS` over both tarballs | OK |
| `docker load` of the tarballs | OK (section 11) |
| Conversions docx to pdf, xlsx to csv, pptx to pdf, pdf to txt | 4 of 4 on this image (`packaging/converter/test.sh`, 2026-12-23) |
| Format marker 0.7.0, 0.9.1, 0.7.0, 0.9.1 on one volume; then `2` | healthy each time; `2` refused (earlier 0.9.1 build) |

The ninth generic test is new: two people in one docx, `docker stop` and `docker start` of the server, both back on the WebSocket
without a reload, more typing, exactly one status 2 callback, each word once in the file.

Defects these runs found, all fixed:

- A co-edited document was reported as changed as soon as it was opened, also view-only (phase-9 ee93f676).
- Behind Traefik every room fell back to the long poll: Traefik sends `X-Forwarded-Proto: wss` for the handshake and the server
  answered 308 (phase-9 f114c090, test in `services/convert-api/tests/hardening.rs`).
- The README's nginx snippet sent `Host $host`, which drops the port: 421 on any port but 443, the editor did not open. It now sends
  `$http_host`, and also `X-Forwarded-For` and `client_max_body_size` (nginx's default is 1 MB).

### 11. Rehearsal of the clean-server gate (2026-12-23)

An empty Docker server (`docker:29-dind`, no images, no volumes) on this PC, given only the `release/` folder (two tarballs and
`SHA256SUMS`). It is not the gate: same PC, no DNS, no browser, no application behind the server.

First pass, the commands of `docs/ops/install.md` copied by hand. Two defects of the guide, both fixed:

- **No `--restart`:** after a restart of the Docker server both containers stayed down (`Exited (255)`). All `docker run` commands of
  the guide and of both image READMEs now have `--restart unless-stopped`.
- **The converter check answered 421**: the guide asked `http://localhost:8787/healthz`, but the server answers only to the name in
  `public_url`. The guide now uses that name and says why.

Second pass, on a new empty server, with the command blocks taken from the corrected guide by a script (placeholders filled in; short
waits added; `curl` was a wrapper over `wget`, because the image has no `curl`):

| Step | Result |
|---|---|
| `sha256sum -c`, `docker load` of both tarballs | OK |
| secrets, network, document server on plain http | healthy; `/healthz` `{"ok":true}`; the documented warnings only |
| converter with its config | `/healthz` `{"ok":true}` |
| restart of the Docker server (a host reboot) | both containers up and healthy without help |
| backup, loss of the container, volume and secrets, restore (`upgrade-backup.md`) | secrets identical, healthy, a probe file in `/data` came back |

The MSI 0.9.1 was unpacked without installing it (`msiexec /a`, 140 files, digest as in `SHA256SUMS`). Every program imports only Windows
system libraries and the `vcruntime140` files beside it. The four editors opened a sample file each; `hoshiya-convert.exe` did docx,
xlsx and pptx to pdf, pdf to docx, and docx transliteration (exit code 0 each; the outputs were not compared). This PC has developer
tools installed, so it does not replace the clean Windows VM.

### 12. Release candidate 0.9.2 (2026-12-24)

Reason for a second candidate: the last English texts are translated, and Docs lost a word (see "The defect" below). Everything was rebuilt on
`phase-10` 217a84d1: the four editors and the co-edit build, the MSI, both images (docserver `e6a6580efbe8`, converter `891c9dccb4cb`), the APK
with the debug key. `ci.sh sizes brand` passed.

| Rehearsal | Result |
|---|---|
| `rehearse-generic.sh`, https / http / behind nginx | 9 of 9 each |
| `rehearse-dropin.sh` behind Traefik | 67 of 67 |
| **Upgrade under two people in one docx** (`IMAGE=0.9.1 UPGRADE_TO=0.9.2`, new): 0.9.1 stopped and removed, 0.9.2 on the same volume | both editors reconnected by themselves, every word before and after once |

**The defect** (found with the 0.9.1 APK on an emulator, Android 13, real Gboard): a word the keyboard still underlines was on the screen
but not in the saved file when Save was tapped by finger. Docs only; Sheets and Slides keep the word. Reproduced in Chromium with a touch tap on 0.9.1:
the first save lacked the word and the second had lost it for good. Fixed in wordcraft/0943; the same run on the fixed build has the word once in
both saves.

**The APK** (0.9.2, debug key, emulator `HRM_Dev_33`, Android 13, real Gboard; `scripts/mobile/android-app.mjs`): view, send, the system picker, and a
read-only file saved as a copy. Each time both typed words are in the saved file, the second one still underlined when Save was tapped. The app's
data was cleared before each scenario; without that, a recovery question left by an interrupted run covered the start page and nothing was typed.
The first word came out in Cyrillic letters because the keyboard kept its Russian layout from the run before. On 0.9.1 the lost-file cases of
`android-h1.mjs` were run on `HRM_Pixel_8`: `dirty`, `inplace`, `readonly` passed; `new` and `recover` failed once on a loaded emulator, then
passed 2 of 2; they were not repeated on 0.9.2. No real phone.

The MSI 0.9.2 was unpacked, not installed: 140 files, digest OK, `hoshiya-convert.exe` turned docx, xlsx and pptx into pdf and pdf into docx (exit code 0).

### 13. Clean machines: Ubuntu server and Windows 10 (2026-12-24)

Two new virtual machines on this PC (QEMU, files in `E:/office-vm`, not in the repo), with the release files of 0.9.2.

**Server:** Ubuntu 24.04 cloud image, Docker 29.10.2 from Docker's own packages, nothing else installed. The commands of `docs/ops/install.md`:

| Step | Result |
|---|---|
| document server on plain http and a second one on https (own certificate), converter | all healthy |
| `generic.spec.ts` in a browser on the host, http and https | 9 of 9 each; on http 0.9.1 was replaced by 0.9.2 under two people in one docx |
| converter API | without a token 401; docx, xlsx, pptx to pdf, pdf to docx, docx to odt, xlsx to csv done |
| power-off and start of the VM | the three containers came back by themselves. A normal `reboot` hung in this QEMU after the guest's shutdown, so the VM was switched off and on |
| backup, loss of container, volume and secrets, restore | the 79 files of `/data` identical; docx and xlsx open, edit, save, reopen passed on the restored server |

Defect of the guide, fixed: the quick start did not say that its commands need root (`chown`, `docker`).

**Windows 10 Enterprise 22H2** (evaluation, 19045; ISO checksum as published by Microsoft), a clean user in the Administrators group, no Office:

| Check | Result |
|---|---|
| `scripts/msi-test.ps1` on the 0.9.2 MSI | 0 failed checks: install, 27 extension registrations, "Open with" for four types, files with Cyrillic names, single instance; uninstall left 0 of 457 registry lines and no program or Start menu folder |
| fresh install and repair (`/fa`, one program deleted before it), 2026-12-25 | exit 0, the program is back; `ProgramData\Hoshiya` and `plugins` each time: owner Administrators, SYSTEM and Administrators full, Users read, nothing inherited. Uninstall leaves these two empty folders (`docs/phase7/c1-c2-fix.md`) |
| "Always" (the script could not drive the dialog, done by keyboard) | pdf only: Hoshiya PDF chosen over Edge, the next open went to Hoshiya PDF |
| published 0.7.0, then 0.9.2 over it | exit 0, one product listed, associations kept, 0 of 7 settings files changed, 11 of 11 user values kept after the upgrade and after use |
| 0.7.0 over 0.9.2 | refused (1603), 0.9.2 stays |
| uninstall 0.9.2, install 0.7.0 on the data 0.9.2 had written | the four editors open their files, 11 of 11 values kept |

In one of the two upgrade runs the Sheets window was read as "Hoshiya Sheets" without the file name; in the other it was `tabel.xlsx`. The script takes
the first title it sees; measured on Windows 11, every start shows "Hoshiya Sheets" for about half a second before the file name.

**Windows 11 Enterprise** (evaluation, 26300; one virtual core, no graphics card; ISO checksum not compared), 2026-12-25, `msi-test.ps1` on 0.9.2, two runs:
install, 27 registrations, "Open with", uninstall (0 of 457 registry lines left) passed in both. **Neither run passed whole:** run 1 failed 2 checks
(Sheets: file name not in the title within 45 s, first and second window), run 2 failed 1 (Sheets, second window). Alone, Sheets shows the name in 1.3 s
(8 s the first time after an install). Upgrade was not run here.

**Defect behind it (fixed in 0.9.3, section 14): Docs keeps a processor core busy when it only has the focus and there is no graphics card** (Windows draws in software).
Idle Docs in front: 77-86 % of the one core, all in the interface thread; minimised: 0 %; Sheets and Slides in front: 0 %. With Docs in
front the other editors wait for the core. "Animation effects" off does not help (82 %), so it is not the caret's fade. Cause not found
(constant redraw or one very slow frame per caret blink); `docs/phase4/mobile-evidence.md` item 5 noted a similar load on slow phones. Likely
to matter on remote desktops and virtual PCs; not measured with a graphics card and focus.

**The APK with the release key** (2026-12-25, `hoshiya-0.9.2.apk`, SHA-256 `9aaf792d...fd0b48`, signed with the owner's OK): certificate SHA-256
`eea6024c...5a497` as in STATUS, not debuggable, no key file inside, the plugin public key inside. Installed on `HRM_Dev_33` after removing the
debug-signed one; `android-app.mjs` view, send, readonly, picker: both typed words in the saved file each time (the first in Cyrillic letters,
the keyboard's Russian layout, as in section 12). The web parts are the 0.9.2 build of 2026-12-24. No real phone.

These are ordinary installs on a machine without hostile folders. The ten hostile-folder cases of `docs/phase7/c1-c2-fix.md` were **not** run (`security-review.md` section 3a).

## 14. Release candidate 0.9.3 (2026-12-26, `phase-10` 154b3489)

**The Docs load is fixed (wordcraft/0944).** One frame drawn in software costs about 170-340 ms of processor time and the caret blink asked for about
three frames a second. The caret now stays on 5.3 s after the last input. Windows 11 VM without a graphics card, Docs in front: before 77-107 % of one core; now idle
0 %, 87 % for about 5 s after a key, then 0 %. Typing without a graphics card still costs that much. Test `an_idle_document_stops_asking_for_frames` fails without the fix.

| Check (built web parts, exes, MSI and APK of 0.9.3) | Result |
|---|---|
| web sizes, brand | ok; Docs 391 B under its budget |
| MSI on the Windows 11 VM, `msi-test.ps1 -NoAlways` | 0 failed checks, the Sheets titles included (0.9.2 failed 1-2) |
| 0.9.2, then 0.9.3 over it | exit 0 |
| published 0.7.0, 0.9.3 over it, back to 0.7.0 | 0 of 7 settings files changed, 11 of 11 user values kept at every step; 0.7.0 over 0.9.3 refused |
| APK signed with the release key, installed over 0.9.2 on `HRM_Dev_33` | send, readonly, picker: both typed words in the saved file; view: nothing typed in the first run (the script typed before the first, cold open ended), both words in the repeat. One word of each pair came out in the other keyboard layout, as in section 12 |
| Trivy on the 0.9.2 docserver image | 32 High or Critical in Debian packages, several with a fix: the base image was refreshed for 1.0.0 |

No images were made of 0.9.3; the server rehearsals run on the 1.0.0 candidate instead. `[android].version_code` had stayed 1 through 0.9.1-0.9.3 against `RELEASING.md`; it is 2 from 1.0.0.

## 15. The 1.0.0 candidate (2026-12-26, `phase-10` 4032eeff)

A first full build of 1.0.0 (4f476492) failed four CI jobs (a register category and a clippy warning; an advisory against `tao` 0.37.1, RUSTSEC-2026-0717;
missing census inputs; one Playwright test) and was thrown away. Everything below is the second build, all from 4032eeff.

**Clean Ubuntu 24.04 VM, a new empty disk, Docker 29.10.2; on it only the release files, the 0.9.2 image for the upgrade, and the test application.** The commands of `docs/ops/install.md`:

| Step | Result |
|---|---|
| `sha256sum -c SHA256SUMS`, `docker load` | OK |
| document server on plain http (0.9.2 at first), a second one on https (own certificate), converter | all healthy, the documented warnings only |
| `generic.spec.ts` from a browser on the host: open, edit, save, reopen, download for docx, xlsx, pptx, pdf; view-only; two people in one docx | http 9 of 9, https 9 of 9 |
| 0.9.2 replaced by 1.0.0 on the same volume under two people in one docx (part of the http run) | passed |
| converter API | without a token 401; docx, xlsx, pptx to pdf, pdf to docx, docx to odt, xlsx to csv done |
| backup, loss of container, volume and secrets, restore | the 79 files of `/data` identical; docx and xlsx open, edit, save, reopen on the restored server |
| power cut (the VM killed) and start | the three containers healthy by themselves 59 s after power-on |
| `ci/release/headers.mjs --expect-gzip`, http and https | all checks passed |

**The same images in Docker on the host:** `rehearse-generic.sh` 9 of 9 on https, http and behind nginx; `rehearse-dropin.sh` behind Traefik 67 of 67; upgrade under two people passed. **Trivy 0.77.0:**
0 High or Critical with a fix available in either image (those without a fix, and the optional sidecars, are not counted).

**Windows 11 VM** (evaluation, no graphics card): `msi-test.ps1 -NoAlways` 0 failed checks; 0.9.3, then 1.0.0 over it: exit 0; published 0.7.0, 1.0.0 over it, back to 0.7.0: 0 of 7 settings
files changed, 11 of 11 user values kept at every step, 0.7.0 over 1.0.0 refused. (In a first run 10 of 11: the script had killed 0.7.0 Docs before it wrote the file the value goes into.)
Not repeated on Windows 10, where 0.9.2 passed (section 13).

**The APK**, release key (certificate `eea6024c...5a497`), version code 2, over 0.9.3 on `HRM_Dev_33`: view, send, readonly, picker, both typed words in the saved file each time. View and send needed a repeat: with two
virtual machines running, the script typed before the document was open (view) and before the keyboard was up (send: its taps moved the caret in the text). One word in some pairs came out in the other keyboard layout, as before. No real phone.

**The two plugins** are signed with the project key; the signer in both packages is the key in `brand.toml`.

Defect found in the build scripts, fixed (c12fec47): the image builds kept an old copy of the crates after `Cargo.lock` changed, so the image build stopped.

## 16. PCs that block unsigned code (2026-12-27)

Reported: keyboard installer error 1722 on a Surface Pro 10 with a Core Ultra 7 (an Intel x64 PC, so not the ARM question). Reproduced on
the Windows 11 VM with an App Control policy made from Microsoft's own example `SmartAppControl.xml`, without the cloud reputation rule
(so the result does not depend on what the service knows) and without the lockdown rule that Microsoft says to remove. Control: an unsigned
test program ran before the policy, was blocked under it, and ran again after it was removed; a Windows program always ran.

| Published package | No policy | Policy | Policy, the MSI file itself allowed |
|---|---|---|---|
| keyboard 0.4.1 x64 | installs | 1625 | **1722**: `Reg_x64`, `regsvr32` code 3, Code Integrity names `kbd.dll` |
| Office add-in 0.2.2 | installs | 1625 | installs, but `UzTranslit.OfficeAddin.dll` and `uz_translit_ffi.dll` do not load (0x800711CF, 4559); both load without the policy |
| suite 1.0.0 | installs (section 15) | not run | **1723**: `Machine_folder`, the custom action DLL is blocked |

The third column gives the reported error exactly. **Not proven:** that this is what happened on the reported PC; that needs its
Smart App Control state or its Code Integrity event 3077. The decision of the real Smart App Control cloud service about our files was not tested.
Fix: sign every EXE, DLL and MSI with a certificate of a public CA (SignPath Foundation, P10-O3).

## 17. The 1.0.1 candidate (2026-12-27, `phase-10` 51e9b9b3)

Everything was rebuilt from 51e9b9b3 (later commits change documents only). Images `ef206137c160` (docserver) and `b849e6ceb1f5`
(converter); MSI SHA-256 `c178d6de...79ee25`.

**Images, Docker on the host:** `rehearse-generic.sh` 9 of 9 on https, http and behind nginx; `rehearse-dropin.sh` behind Traefik 67 of 67;
upgrade 1.0.0 to 1.0.1 under two people passed. Trivy: 0 High or Critical with a fix available in either image.

**CI jobs on this PC:** all passed (deny, brand, i18n, four web builds, tests, lints, notices, sizes, co-edit, shell, document server,
plugins, web-smoke), except `convert-e2e` at the first run: in `tls.spec.ts` the "#token= flow" test waited 60 s on a target-format
list that stayed disabled. **Cause not found**; the failure snapshot was overwritten by later runs. The test then passed 18 of 18, and the
whole job passed when repeated. The converter page and service did not change since 1.0.0, so 1.0.1 did not bring it. The page asks for
the format list once and does not ask again, so one lost answer would look like this (a reload helps); that is a guess, not a finding.

**Windows 11 VM:** 1.0.0, then 1.0.1 over it: exit 0. Published 0.7.0, 1.0.1 over it, back to 0.7.0: 0 of 7 settings files changed by the
upgrade, 11 of 11 user values kept at every step, 0.7.0 over 1.0.1 refused. `msi-test.ps1 -NoAlways`: 0 failed checks.
Not repeated: Windows 10, the fresh-server VM of section 15, the ten-minute run with three editors. No APK: 1.0.0 stays.

## 18. The 1.0.2 candidate (2026-12-29, `phase-10` cbc43ae1)

Everything was rebuilt from cbc43ae1 (later commits change documents only). Images `950576ac933e` (docserver) and `1d6f7299392a`
(converter); MSI SHA-256 `22d390c6...7b4e82`, setup EXE `23b19aad...248579`.

**Images, Docker on the host:** `rehearse-generic.sh` 9 of 9 on https, http and behind nginx; `rehearse-dropin.sh` behind Traefik 67 of 67;
upgrade 1.0.1 to 1.0.2 under two people passed. Trivy: 0 High or Critical with a fix available in either image.

**CI jobs on this PC:** all 32 steps passed at the first run (four web builds, MSI, images, tests, lints, deny, notices, fidelity, sizes,
co-edit, shell, document server, plugins, web-smoke). Engine tests: Docs 3,590, Sheets 1,847, Slides 1,787 passed, 0 failed; 8 tests that fail
upstream are quarantined as before. The PDF engine tests were not run: the PDF engine did not change. Smallest web size reserve: Sheets, 6,543 B.

**Windows 11 VM:** 1.0.1, then 1.0.2 over it: exit 0. Published 0.7.0, 1.0.2 over it, back to 0.7.0: 0 of 7 settings files changed by the
upgrade, 11 of 11 user values kept at every step, 0.7.0 over 1.0.2 refused. `msi-test.ps1 -NoAlways`: 0 failed checks. Setup EXE: over the
1.0.1 MSI, over its own MSI, over itself and alone exit 0; 54 tries to write or move the unpacked MSI, 0 succeeded; nothing left in `%TEMP%`.
Not repeated: Windows 10, the fresh-server VM of section 15, the policy test of section 16. No APK: 1.0.0 stays.

## 19. The 1.0.3 candidate (2026-12-31, `phase-10` 506cd11d)

Everything was rebuilt from 506cd11d. Later commits change documents and one test (pdfcraft/0952), not the programs. Images `e744ffdf5cc1`
(docserver) and `d467a96c9977` (converter); MSI SHA-256 `5da71dc6...9802860`, setup EXE `991b2dba...8b60a87`.

**Images, Docker on the host:** `rehearse-generic.sh` 9 of 9 on http, behind nginx and, at the third run, on https; `rehearse-dropin.sh`
behind Traefik 67 of 67; upgrade 1.0.2 to 1.0.3 under two people passed. Trivy: 0 High or Critical with a fix available in either image (its
first run ended at the five-minute limit without a result).

**The failed https runs.** The first run failed 3 of 9 (two view-only closes and one save later than the test allows) and the second 1 of 9 (two
people, one restart: no final copy in the time the test waits). Both ran beside an MSI build, an image scan and other tests. On the
quiet PC the same image then passed 9 of 9, and the two-user test 6 of 6 more. The test waits for 15 quiet seconds and the server sends the
final copy 10 seconds after the last editor leaves, so 5 seconds are left for the save. A busy PC is the likely cause, **not a proven one**:
it did not come back beside the PDF engine build and tests (4 of 4)
or with twelve busy loops on the twelve cores (3 of 3). In every run that passed the final copy came once, with the text of both people. The co-editing
code is the same as in 1.0.2.

**CI jobs on this PC:** every step passed except the PDF engine tests: 3,734 of 3,735, the phone find test did not wait for the page text, which a
worker thread reads. On one crowded core it failed 48 of 48 times and with the fix (0952, test only) passed 48 of 48. The whole job was then repeated: 3,735 of 3,735.
Engine tests: Docs 3,590, Sheets 1,852, Slides 1,788 passed, 0 failed; tests that fail upstream are quarantined as before.
Smallest web size reserve: Sheets, 16,675 B.

**Windows 11 VM:** closing Spreadsheets with unsaved work asks in the real window: Cancel keeps it open, Save writes the text to the file, Don't
save leaves the file as it was. 1.0.2, then 1.0.3 over it: exit 0. Published 0.7.0, 1.0.3 over it, back to 0.7.0, twice: 0 of 7 settings files
changed by the upgrade, 0.7.0 over 1.0.3 refused. Only 10 and 9 of the 11 test values were in place before the upgrade (0.7.0 did not start in
time on the slow VM to write the rest); all of those were kept. `msi-test.ps1 -NoAlways`: 0 failed checks. Setup EXE: over the 1.0.2 MSI,
over its own MSI, over itself and alone exit 0. The try to write to the unpacked MSI during setup was not made this time; that code did not change since 1.0.2.
One temporary folder was left by a run that a shutdown of Windows cut off.
Not repeated: Windows 10, the fresh-server VM of section 15, the policy test of section 16. No APK: 1.0.0 stays.

## Not verified

- A real network, a second machine, a real certificate: every run was on one PC over the loopback.
- An upgrade under people editing, other than two people in one docx (0.9.1 to 0.9.2, section 12; 0.9.2 to 1.0.0, section 15; 1.0.0 to 1.0.1, section 17; 1.0.1 to 1.0.2, section 18; 1.0.2 to 1.0.3, section 19).
- `install.sh` against a real ONLYOFFICE container and backend (stand-ins only).
- `docker stop` with a busy room (the restart leg stops it with two people and a few words).
- Audit log archiving (the move-aside-and-restart advice in `monitoring.md` is reasoned, not run).
- The MSI on a domain PC; the ten hostile-folder cases of the machine folder (section 13).
- Linux enforcement of `DOCSERVER_ENGINE_MAX_MEM_MB` against real hostile files (the security review says the same).
