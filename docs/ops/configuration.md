# Configuration

## Where the settings are

- **Document server, environment names** (what you pass to `docker run -e`): the table in
  [packaging/docserver/README.md](../../packaging/docserver/README.md#settings). It is the reference; this guide does not copy it.
  The container builds its config file from them at every start.
- **Document server, config file only.** A few settings have no environment name: the disk floor `min_free_mb` (default 1024), the
  version cap `max_versions_per_session` (500), the rate limits `rate_create_per_min` (30) and `rate_auth_fail_per_min` (20), history
  and plugin options per provider, several providers at once, encryption at rest, the internal-listener layout. To use them, mount
  your own config file and start the container **without** `JWT_SECRET` / `JWT_SECRET_FILE` and with `--config <file>`; the shape of the
  file is the "Example operator config" in [docs/phase5/deploy.md](../phase5/deploy.md#example-operator-config). The environment
  mode and a config file are alternatives: the environment mode ignores a mounted file.
- **Converter:** the config file of [packaging/converter/README.md](../../packaging/converter/README.md); every key and its default
  in the table of [docs/phase3/api.md](../phase3/api.md) (`mem_budget_mb`, `queue_max`, `store_max_mb`, `retention_s`, ...).
- **Secrets** are files, not environment values: `JWT_SECRET_FILE` (the shared secret with your application), `server-secret` and
  `audit-key` in `DOCSERVER_SECRETS_DIR` (default `/run/secrets`). `-e JWT_SECRET=...` works but shows in `docker inspect`; use it for
  tests only.

The server refuses to start on a bad value and prints a one-line message that names it (`docker logs docserver`).

## Settings that matter for safety

| Setting | Default | What to know |
|---|---|---|
| `DOCSERVER_ENGINE_MAX_MEM_MB` (`engine_max_mem_mb`) | 6144 (256 to 65536) | The operating system limits every engine or compare tool process the server starts to this much memory. A hostile document that makes a tool ask for more fails like any engine failure: the saved copy is kept, a compare answers 422, and the server stays up. The log says `docserver: the engine tool used more than N MB of memory and was stopped`. Lower it if the container has less memory than twice this; raise it only for very large documents. It is enforced with an OS limit (a Windows job object, `RLIMIT_DATA` on Linux); the Linux path was tested with a fake tool that asks for 2 GB, not with hostile real files |
| the request body rate floor | fixed, not a setting | An upload (a saved document, an import) may take 60 seconds to start plus one second per 8 KiB received so far; a slower body is cut and the connection ends. That is a minimum rate of about 8 KiB/s (64 kbit/s) after a 60 s start. A client on a slower link cannot upload a large document and sees a failed save. A trickle of one byte every 20 seconds is cut at 60 s. The connection as a whole is bounded at 70 minutes. A proxy in front must not buffer slower than this either |
| `max_output_mb` (converter; `--max-output-mb` on the `convert` tool) | 2048 | The most one conversion step may write. The job directory is checked every 500 ms; past the limit the step is stopped (exit 9 in the job's report). Lower it with `mem_budget_mb` on a small host |
| `min_free_mb` (file only) | 1024 | A save, restore, autosave or fetch is refused with 507 `disk_low` while the data volume would keep less than this free after it. `0` turns the floor off: do not |
| `max_versions_per_session` (file only) | 500 | A save past it is refused with 507; the close still stores the last edits |
| `rate_create_per_min`, `rate_auth_fail_per_min` (file only) | 30, 20 | Counted per client address (an IPv4 address, or an IPv6 /64). They only mean something when the server sees the real client: [install.md](install.md#production-https) (trusted proxies) |
| `DOCSERVER_FETCH_ALLOW`, `DOCSERVER_CALLBACK_ALLOW` | required, = fetch | The only origins the server downloads from and posts callbacks to. Private addresses are allowed for these entries and nowhere else. A callback target that is no longer on the list after a restart with another config is refused and audited (`ssrf.block`, phase `callback`) |
| `DOCSERVER_INTERNAL_ALLOW` | required | Who may call the internal port. Use container names or single addresses, never a whole /16 that includes the gateway |
| `DOCSERVER_ALLOW_OPAQUE_ORIGIN` | 0 | Turns the frame check off for every page. Only for a mobile WebView with a `null` origin |

## Plugins

Plugins are optional. On the document server the administrator puts packages in a folder and lists them per provider; nothing a
config token says can add one ([docs/phase5/deploy.md](../phase5/deploy.md#example-operator-config), [docs/plugins.md](../plugins.md) 9b).

- **Every listed plugin needs its `sha256`** (the digest of its `plugin.wasm`): an entry without it, or whose package is missing or
  differs, or is not signed by a trusted key, is left out and audited as `plugin.refused`. On the document server only signed packages
  are accepted.
- **The local web host (`<product>-serve`, local mode)** takes `[plugins] enabled = [ids]` and `[plugins.sha256] <id> = "<digest>"`.
  Since the Phase 10 fixes **an enabled plugin with no pin is left out** and the host says so on stderr (it used to run). Add a pin for
  every enabled id when you upgrade.
- **The editor page lists every provider's grants in its `connect-src`** (security review L14). The page is served to a viewer
  before any session exists, so the origins granted to the plugins of every provider are visible to an unauthenticated viewer, and a
  plugin can still only reach the origins granted to it. Do not grant sensitive internal origins to a plugin, or run one document
  server per organisation.
- **Uninstall:** remove the entry from every provider, restart, then delete the folder.
- **Windows desktop policy:** a `policy.toml` with a typo closes the policy ([install.md](install.md#windows-desktop-msi)).

## Retention in one place

A sweep deletes a session's folder `DOCSERVER_KEEP_CLOSED_HOURS` (168) after a close your application acknowledged and
`DOCSERVER_KEEP_ABANDONED_DAYS` (7) after the last activity of any other session, never while a status 2 callback waits for retry.
The history goes with it unless the provider has `history = "keep"`. It runs at start and then hourly, and writes one
`retention.sweep` audit line when it deleted something. See [upgrade-backup.md](upgrade-backup.md#backup) for
why a backup of the data volume works against this.
