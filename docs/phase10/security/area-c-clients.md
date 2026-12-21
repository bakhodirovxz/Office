# Phase 10 WP9, area C: clients, plugins and installers

Date 2026-12-21, branch `phase-10` at `27cef5b5`. Read-only review by the agent (opus); no repo file changed except this one. Severity scale
as in `docs/phase7/gate-review.md` §2 and `docs/phase9/wp12-security.md` §2. Attacker models: a hostile plugin; a hostile document opened
locally; a malicious web page embedding or messaging the editor; a local unprivileged user on a shared PC.

**Result: 1 High, 1 Medium, 1 Low new; 2 Info.** All Phase 7 Lows L1-L16 are still open on this head (L4 narrowed); L17 is done.

## 1. Scope

**Read (on this head):**
- Web clients: `services/docserver/static/{api.js,editor.js,coedit.js}`, `web/plugins/{host.js,worker.js,page.js}`, `web/shell/{shell.js,history-ui.js}`
  (sinks and message listeners), the co-edit editor's message gate `domains/docs/crates/docs-coedit-web/src/web.rs:219-240`, the plugin web bridge
  `domains/docs/crates/docs-plugins/src/bridge.rs` (lock, total cap), the editor CSP `services/suite-serve/src/lib.rs:123-150`.
- Desktop: `services/suite-desktop/src/{lib.rs,host.rs,guard.rs}` (IPC schema, path rules, spawn, downloads, pipe, browser fallback, local key gate
  `services/suite-serve/src/lib.rs:265-305`), `services/suite-winsec/src/{lib.rs,sys.rs}` (pipe DACL, server identity, folder check).
- Plugin store and trust: `crates/suite-core/src/{plugins.rs (policy, machine folder, scan, install),winsec.rs}`.
- MSI: `packaging/windows/suite.wxs`, its generator `scripts/build-msi.ps1:100-130`.
- Android: `packaging/android/AndroidManifest.xml`, `MainActivity.java` (whole), `Plugins.java` (install, ids, uninstall), `build.sh` flags.
- Hyperlink handling of a hostile document in the four editors (`wordcraft ui-egui canvas.rs:3453`, `deckcraft anim show.rs:360` `safe_url`,
  `pdfcraft ui-egui lib.rs:1980` `document_url`): web and mail only; on the web the editor CSP (no `'unsafe-inline'`) also stops `javascript:`.

**Not read / not covered:** `plugin-host` wasmtime internals and `plugin-api` parsers beyond the carried-finding sites (deep-reviewed at the
Phase 7 gate, no commit since except the wasmtime bump `d84dac78`); `Signatures.java`/`Toml.java` (unchanged since the gate); the native editors'
`--control` channels (off by default, a flag only the user can pass; not driven); the egui UI painting a hostile co-edit model (as Phase 9);
the convert API and `suite-serve` local mode (area A/B); the Office add-in (not in this repo). Nothing was run on a VM: the MSI findings are
from the WiX source plus a local `icacls` experiment as a standard user on folders I own (below). No Android device or emulator run.

## 2. Findings

| Id | Sev. | Title | Where | Attack | Impact | Proposed fix | Test idea |
|---|---|---|---|---|---|---|---|
| **C1** | **High** | **The MSI's SYSTEM `icacls /T` follows junctions a standard user planted under `ProgramData\Hoshiya`** | `scripts/build-msi.ps1:123-125` -> `packaging/windows/suite.wxs:26-30` (`LockMachineOwner`, `LockMachineDacl`: deferred, `Impersonate="no"`, `/T /C`, run on every install, upgrade and repair: `NOT REMOVE~="ALL"`) | `ProgramData` lets any user create a folder. Before IT installs (or upgrades) the MSI, a standard user on the shared PC makes `C:\ProgramData\Hoshiya\plugins\x` a junction (`mklink /J`, no admin needed) to any folder, e.g. another user's profile or a system folder. The installer's `icacls ... /setowner Administrators /T` and `/inheritance:r /grant:r SYSTEM:F Administrators:F Users:RX /T` run as SYSTEM and walk through the junction. A junction on `ProgramData\Hoshiya` itself works the same way (its children are rewritten). | Every file and folder under the chosen target gets owner Administrators and a DACL of SYSTEM F, Administrators F, **Users RX**, inheritance removed: the attacker reads another user's documents or system data, and the victim's own write access (and TrustedInstaller's ownership of system files) is gone. With C2's retained write the junction can be planted after install and fires at the next admin upgrade or repair. | Do not walk an untrusted tree as SYSTEM. Before the lock, a deferred CA (or a launch condition) refuses the install when `[CommonAppDataFolder]Hoshiya` exists and is a reparse point, is not owned by Administrators/SYSTEM, or holds anything the MSI did not put there (or moves such a folder aside to a quarantine name, deleting reparse points without following them); then lock only the two folders the MSI created, **without `/T`** (or with WiX `PermissionEx` on the `CreateFolder` components). | `msi-test.ps1` on the VM: as a standard user, junction `ProgramData\Hoshiya\plugins\x` -> a canary folder with a child of known ACL; install as admin; expect the install refused (or the folder quarantined) and the canary's ACL unchanged. Same with the junction on `ProgramData\Hoshiya` itself. |
| **C2** | **Medium** | **A user-made machine folder is adopted by the installer: planted packages and `policy.toml` become IT's, and a planted subfolder keeps its writer** | `scripts/build-msi.ps1:123-125`; runtime check `crates/suite-core/src/plugins.rs:511-532` (`trust`: only `Hoshiya` and `Hoshiya\plugins` are checked), `:197-222` (`scan` follows junctions: `e.path().is_dir()`), `:264-268` (`verify`: a machine package needs no record), `:471-479` (`admit`: unsigned allowed in the machine folder) | Before install a standard user creates `C:\ProgramData\Hoshiya\plugins\<id>\` with a package (or a junction to a folder they own), and/or `policy.toml` with `trusted_keys = [their key]`. `/grant:r` and `/inheritance:r` keep explicit ACEs of other SIDs (verified below), so an explicit `Everyone:(OI)(CI)M` on `plugins\<id>` survives the install; a junction target's own ACL is not touched at all. After install the top two folders pass the M8 check, so everything below is trusted. | An unsigned, attacker-controlled "installed by your organisation" plugin for every user of the PC, replaceable at will (machine packages have no record); with the same id as a package a user enabled it wins and inherits that user's `enabled` entry and network grants (Phase 7 M8 text). A planted `policy.toml` makes the attacker's signature "verified". Within the plugin sandbox (documents the victim opens, the victim's grants), hence Medium. | (1) The C1 install-time refusal/quarantine of a pre-existing folder. (2) Runtime: `trust`/`scan` check every package folder and file of the machine root with `folder_is_admin_only` (owner admin, no other writer, no reparse point) and skip `symlink_metadata` reparse points in `scan`; also check `policy.toml` itself. | suite-core unit test: a machine root whose `plugins\x` is a junction, or carries a foreign writer ACE, is not listed and closes the policy; VM: planted package before install is not served after it. |
| C3 | Low | Co-edit notices and drops are kept without bound in every member's page | `services/docserver/static/coedit.js:77-108` (`told`: one DOM item per notice, `area.value += text` within 2 s); `domains/docs/crates/docs-coedit/src/client.rs:358` (`notices` Vec) | An edit-level member sends `notice` steps at the room's rate limit (50/s x 256 KiB by default, `services/docserver/src/config.rs:204-205`); every member's tab stores and draws each one. | Other members' tabs grow by MBs per second until the renderer dies; their unsent edits are lost (the recovery copy limits it). Needs edit rights (S13 accepted the channel, not the volume). | Cap the panel (e.g. the last 20 items, each text cut at 4 KiB, a "more were dropped" line) and the client's `notices`/`dropped` lists. | coedit spec: 500 large notices from a second session; the panel holds at most N items and the page's heap stays bounded. |
| C4 | Info | Every same-origin editor frame is inside the host's trust boundary | desktop IPC `services/suite-desktop/src/lib.rs:312-316` (checks the top document's origin; editor iframes are same-origin, `parent.ipc` works); Android `MainActivity.java:128` (`SuiteHost` in every frame of the origin); docserver wrapper `editor.js:30` (bearer token in the parent of a same-origin editor) | Only script injection into an editor would reach these. | None found: no HTML sinks for document or plugin text in the clients (all `textContent`/text nodes), editor CSP without `'unsafe-inline'` (`suite-serve/src/lib.rs:129-150`, `MainActivity.java:518-531`), links filtered to web and mail in all four editors, plugins only in Workers. | Keep the editor CSP free of `'unsafe-inline'`/`'unsafe-eval'` (a `ci` check of the served header would lock it). | header check in WP3's script: editor `script-src` has no `'unsafe-*'` except `'wasm-unsafe-eval'`. |
| C5 | Info | With `allow_opaque_origin` the wrapper posts to `'*'` and has no `frame-ancestors` | `services/docserver/static/editor.js:28`, `:457`; `services/docserver/src/routes.rs:54-55` | A sandboxed (`null`-origin) frame on any site can be the wrapper's parent and receive its events and export links. | Needs a provider config signed for the opaque origin (a bearer capability anyway); documented as D3b (`docs/phase5/dropin.md`). | none (owner decision); the operator doc should say that the switch also opens framing to every site. | n/a |

Not findings (checked and sound on this head, one line each):
- `api.js:55`, `editor.js:452-464`, `shell.js:173-177`, `docs-coedit-web/src/web.rs:235`: every listener checks origin and window; `docs:download` only for `dsOrigin + '/ds/exports/'`.
- `coedit.js`: peer names, reasons and notices reach the DOM as text only; the token goes in the first socket message, never the URL; server JSON is forwarded unparsed.
- `host.js`: wire decode bounds, strict answer keys, fetch origin is exact string equality with a validated manifest origin (`@`, `\`, spaces, spoof characters refused), `credentials: 'omit'`, manual redirects; the Worker screen refuses own memories, GC types and big tables.
- Desktop: IPC `deny_unknown_fields`; `open`/`open_in_excel` only for paths in the host's own log; path rules (drive or user UNC, no `..`, ADS, DOS devices); editors spawned from the install folder with the path as one argument; downloads only our types, never over a file; pipe DACL `D:P(A;;GA;;;<user>)`, remote clients rejected, server identity checked; loopback server gated by a per-launch key cookie; `WEBVIEW2_*` overrides refused in release; no updater.
- Android: no INTERNET permission, `content:` only, own host only and GET only in `shouldInterceptRequest`, save bound to the `/__open` token and extension, recovery files keyed by a fixed app list, plugin ids `[a-z0-9][a-z0-9.-]{1,62}[a-z0-9]`, release build not debuggable (`build.sh:47`).
- MSI: per-machine, Program Files, no other custom action; the editors' `"%1"` cannot start with `--`.

### Evidence for C1 and C2 (this PC, standard user, folders under `E:\office-target\tmp`, removed afterwards)
The MSI's DACL command (`/setowner` left out: it needs SeRestore) was run on folders I own, with my own SID added so I kept access:
- A child `root\plugins\evil` with an explicit `Everyone:(OI)(CI)(M)`: after `icacls root /inheritance:r /grant:r SYSTEM Admins Users(RX) /T /C`
  the child still lists `Everyone:(OI)(CI)(M)` (C2).
- A junction `root2\plugins\link` -> `target2`: icacls printed `processed file: ...\root2\plugins\link\deep` and `target2\deep` now carries the
  reset DACL (`Users:(OI)(CI)(RX)`, no inherited entries): `/T` walks through a nested junction (C1). A junction as the top path: the junction
  object and the target's children are rewritten, the target folder itself is not.
Not run: the MSI itself as SYSTEM (no VM run in this review). Whether a standard user can still start a repair without UAC depends on the
Windows Installer update level (newer builds prompt for elevated custom actions on repair); upgrades and repairs run by IT always run the CA.

## 3. Carried findings re-verified

Phase 7 (`docs/phase7/gate-review.md:77-92`). `git log 134ac312..HEAD` on the cited files shows only `d84dac78` (wasmtime), `b6130dfe` (G1),
`aa314708` and `0caf3b00` (docs-plugins `bridge.rs`: lock kept out of co-edit steps, `TOTAL_MAX_MS`).

| # | Status on `27cef5b5` | Where now |
|---|---|---|
| L1 | Open | `domains/docs/crates/docs-plugins/src/exec.rs:247` (`join_next_undo`) |
| L2 | Open | `domains/docs/crates/docs-plugins/src/lib.rs:128` (slots refilled in order) |
| L3 | Open | `domains/docs/crates/docs-plugins/src/bridge.rs:111-135` (lock = `protection = readOnly`) |
| L4 | Open, narrowed | `bridge.rs:34`, `:394-395`: an invocation now ends after 60 s in all (`TOTAL_MAX_MS`); still no round count, no switch-off count, no `enabled` re-check in `answer` |
| L5 | Open | `crates/plugin-api/src/textmap.rs:184` (`Apply::decode` allocates before validating) |
| L6 | Open | `crates/plugin-host/src/net.rs:86` (DNS without timeout), `:162-167` (read timeout set once) |
| L7 | Open | `crates/plugin-host/src/lib.rs:179` (`Module::new` unbounded) |
| L8 | Open | `crates/plugin-host/src/net.rs:44-73` (no 198.18/15, 192.0.0/24, TEST-NETs, 64:ff9b:1::/48, Teredo) |
| L9 | Open | `web/plugins/host.js:219-220` (whole body read, then cut) |
| L10 | Open | `crates/suite-core/src/plugins.rs:836-868` (no old copy: not "changed"); Android `Plugins.java:162` (`setEnabled` for any id) |
| L11 | Open | `plugins.rs:836-838`, `Plugins.java:208-212`: "changed" compares the manifest hash only |
| L12 | Open | `plugins.rs:453-458` (`as_bool().unwrap_or(true)`: `user_install = "false"` allows) |
| L13 | Open | `crates/suite-core/src/settings.rs:9` ("No locking"), `:521` |
| L14 | Open | `services/docserver/src/routes.rs:57-60` |
| L15 | Open | `services/suite-serve/src/main.rs:181-183` (`is_none_or`: the pin is optional) |
| L16 | Open | `crates/plugin-api/src/allow.rs:93` (`lockEdit` not in `DENIED_KEYS`) |
| L17 | Done | `packaging/android/build.sh:32` (as PLAN §3 says) |

Phase 9 (`docs/phase9/wp8.md:161-163`); server-side items, re-checked only for a change in code (`git log 0caf3b00..HEAD` on `coedit/` and
`docs-coedit/src`: S2-S11 fixes, none touching these):

| # | Status | Note |
|---|---|---|
| p9-sec L5 | Open (as documented) | the resend ack after compaction carries no steps (that client keeps its unstamped copy); `dateUtc` of an edited imported comment is not restored (`docs-coedit/src/policy.rs:248`). Not re-tested here. |
| p9-sec L6 | Documented | audit flood bounded by the connection rate (`coedit/live.rs:66-78`: every refusal ends the socket) |
| p9-sec L7 | Documented | protection read from the seed only; S9 (`e7ea5a15`) made that read follow the rels, the mid-session case stays |

## 4. Counts

High 1 (C1), Medium 1 (C2), Low 1 (C3), Info 2 (C4, C5). Gate rule (PLAN §3): C1 and C2 must be fixed before the gate; both are one fix in
`scripts/build-msi.ps1` plus the runtime check in `suite-core`, and need the VM run of `msi-test.ps1` (WP4/WP12) to prove.
