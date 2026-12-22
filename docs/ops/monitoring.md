# Monitoring and troubleshooting

There is **no metrics endpoint** in v1 (decision P10-O11): monitoring is the health check, the container log and the audit log.
There is also no update check; the server makes no network request that your application did not cause.

## Health

| What | How | Healthy |
|---|---|---|
| Public health | `curl -s http://docs.example.lan/healthz` | `{"ok":true}` (a stranger is told only this; it is not on the internal listener, which answers 404) |
| Image `HEALTHCHECK` | `docker inspect --format '{{.State.Health.Status}}' docserver` | `healthy`. Every 10 s, 3 s timeout, 10 s start period, 3 retries, over the container's own loopback on `DOCSERVER_PUBLIC_PORT`. With the server's own TLS (`DOCSERVER_TLS_CERT`) the probe cannot speak TLS: an accepted connection on the port counts |
| Restarts | `docker inspect --format '{{.RestartCount}} {{.State.Status}}' docserver` | `0 running`; a rising count means a crash loop |
| Converter | `curl -s http://converter.example.lan:8787/healthz`; with a token it also shows the tools, the queue and the helper | `{"ok":true}`; with a token `"ok":true` and every tool `true`, `"pdf2docx":true` if you run the helper |
| Disk | `docker exec docserver df -h /data`; `docker system df` | the volume keeps more than `min_free_mb` free (1024 MB by default) |
| Memory | `docker stats --no-stream docserver` | below the container's limit with room for the engine tools (README: sizing) |

Alert on: `unhealthy`, a rising `RestartCount`, free space on the data volume under about twice `min_free_mb`, and memory near the
container limit.

## What to alert on in the logs

Two sources, both with no tokens, no URLs with tokens and no document content:

1. **The container log** (`docker logs docserver`), lines starting `docserver:`.
2. **The audit log**, `/data/docserver/audit.jsonl`: one JSON object per line with `ts`, `event`, `seq`, `prev`, `hash` and the event's
   fields. It is a keyed hash chain (see the check at the end of [upgrade-backup.md](upgrade-backup.md#restore)). Ids appear as a short
   hash (`session`: 16 hex characters), never as the session id itself. Read it from the volume
   (`docker exec docserver tail -n 50 /data/docserver/audit.jsonl`) or ship it to your log system.

The strings below are taken from the code.

| Level | Container log line | Audit `event` | Meaning and action |
|---|---|---|---|
| page | `docserver: disk.low: a write was refused, the data volume is under min_free_mb` | - (clients get 507 `disk_low`: "the server is low on disk space; nothing was saved, try again later") | Saves are being refused. Free disk or enlarge the volume now. The floor is `min_free_mb` |
| page | `docserver: coedit: the final copy could not be made after N tries; status 3 sent, the log and the copies are kept` | `coedit.final_failed` | A co-edited document's final file could not be built after 12 tries. Your application got status 3 with no `url` and keeps its stored file. The edit log and the editors' copies stay in `/data/docserver/` until `DOCSERVER_KEEP_CLOSED_HOURS` (168): recover them before then |
| warn | `docserver: coedit: the final copy could not be made at the head (try N of 12); tried again at the idle close` | `coedit.final_deferred` | The engine tool was busy or failing. A burst after many documents close together is normal; repeats for one document are not. No older copy replaces the file |
| warn | - | `coedit.final_stale`, `coedit.final_unsaved`, `coedit.close_copy` | A final file was built from a copy behind the head, or with no engine tool, or a closing copy was kept or refused: some edits may be missing. Look at the `room` |
| page | `docserver: status 2 callback given up after 24 h; the saved version stays on disk` | `callback` with `"result":"failed"` | Your application never accepted the save. The version is on disk until retention deletes it |
| warn | `docserver: callback status N to <host/path>: <reason>` | `callback`, `result` is `ok`, `failed` or `unknown` (no answer in time) | One line per callback. Alert on a run of `failed` or `unknown`: your callback endpoint is down or slow. Status 2 is retried from a queue on disk |
| page | `docserver: cannot write the retry queue: ...`, `docserver: audit log: ...`, `docserver: coedit: the step log could not be written: ...`, `docserver: coedit: room.json could not be written: ...` | - | The data volume refuses writes (full, read-only, wrong owner). The audit write failing does not fail the request, so this line is the only sign |
| warn | `docserver: the engine tool used more than N MB of memory and was stopped` | - | A document made the engine tool exceed `DOCSERVER_ENGINE_MAX_MEM_MB`. The saved copy is kept. If it happens on ordinary documents raise the cap |
| warn | `docserver: coedit: headless apply failed: ...`, `docserver: coedit: the headless result is not a sound document`, `docserver: compare tool failed: ...` | - | The engine tool could not build a file or a comparison |
| warn | `docserver: fetch from <host> failed: <why>`, `docserver: the document from <host> was refused` | `document.fetch` (`result` `failed` or `refused`), `ssrf.block` (phase `fetch`) | Your application's `document.url` is unreachable, answers an error, is too large, or is not a sound document of its type. `ssrf.block` means the name resolved to an address the server will not use |
| warn | `docserver: callback to <host> refused: no longer on the list` | `ssrf.block` (phase `callback`) | The callback list changed after the session was opened (a restart with another config) |
| warn | `docserver: auth.fail <route>: <why> (client <ip>)` | `auth.fail` | A refused token. A few are normal (an expired page). A burst from one client is a probe, or a wrong shared secret, a clock problem, or a proxy that hides the real client (every user then has one key) |
| warn | - | `limit.hit` (`kind` `create` or `auth`) | A client is over its limit (30 session opens, 20 failed tokens a minute) and gets 429. Only the first hit of a minute is written, so a flood cannot fill the log |
| warn | - | `plugin.refused` | A plugin was left out: missing, differs from its `sha256`, or not signed by a trusted key |
| info | `docserver: retention: N session(s) and M history document(s) deleted` | `retention.sweep` | The hourly sweep did something. Not seeing it for days while the volume grows means retention is not working (a status 2 callback stuck in retry keeps its session) |
| info | start-up lines | `session.create`, `save`, `close`, `callback`, `document.fetch`, `perm.refused` | The normal traffic (`perm.refused`: an editor tried something its permissions do not allow) |

### The audit log can grow from a flood of co-edit events (S6, L6)

A client that sends `hello` again writes one `coedit.join` line and a `joined` message to the room each time; a refused edit on the
live socket writes a `coedit.refused` line and ends the socket. Both are bounded only by the request and connection rate, not by one
line a minute (the `limit.hit` throttle does not apply to them). A reconnecting client on a flaky network is the normal cause (a
re-join is how a client reconnects); a flood from one client shows as many lines with the same `session` or `client` in a short time.
Watch the size of `audit.jsonl`, include it in your free-space alert, and block the offending address at your proxy. The audit log has no
built-in rotation; it is one hash chain. Archiving it means stopping the container, moving the file away together with the
`audit-key`, and starting again so that a new chain begins (**not run for this guide**).

## Troubleshooting

### The container does not start

`docker logs docserver` has one line that names the problem. Seen when run:

| Line | Cause |
|---|---|
| `entrypoint: JWT_SECRET_FILE: cannot read /run/secrets/ds_jwt` | the secrets folder is not mounted, or uid 10002 cannot read the file |
| `entrypoint: DOCSERVER_FETCH_ALLOW is required (...)` (and the same for `DOCSERVER_PUBLIC_URL`, `DOCSERVER_INTERNAL_URL`, `DOCSERVER_INTERNAL_ALLOW`) | a required setting is missing |
| `docserver: the audit log /data/docserver/audit.jsonl is damaged: line 1: the log is keyed (HMAC-SHA256); give the key file` | `audit-key` is missing or wrong while an audit log exists. Restore the key, never delete the log to get past it |
| `docserver: data_dir is format N, written by a newer server ...` | the volume was written by a newer release: run the newer image, or restore a copy made with this one ([upgrade-backup.md](upgrade-backup.md#rollback)) |
| `JWT_ENABLED=...: this server never runs without a token` | `JWT_ENABLED=false` is refused |
| `DOCSERVER_PUBLIC_URL is not http://, so TLS is required: ...` | an `https://` public URL needs a certificate or `DOCSERVER_TRUSTED_PROXIES` |

### "The session was refused" in the editor

In order: the page's origin is not in `DOCSERVER_FRAME_ORIGINS` (this is the usual one; the origin includes scheme and port); the config
token is not signed with the shared secret (look for `auth.fail ... config token refused`); the token has expired (below); the client is
over its rate limit (`limit.hit`).

### A proxy that does not pass Upgrade

Co-editing uses a WebSocket at `/ds/session/{sid}/live` and falls back to a long-poll on `/ds/session/{sid}/steps` for proxies that
do not pass `Upgrade`. If your proxy log shows many requests to `/steps` and none to `/live`, it works but slower and with more
requests: the proxy is not forwarding `Upgrade` and `Connection`. Add the lines of the nginx example in the
[entry page](../../packaging/docserver/README.md#co-editing) (HTTP/1.1, `Upgrade`, `Connection`, and a long `proxy_read_timeout`; Traefik
needs nothing). Pass `Host` and `X-Forwarded-Proto` as well, or the server sees the proxy rather than the public host and scheme and
answers 421 `bad_host` ("this host name is not served here"; seen when a request addressed the server by another name). Plain `ws://`
is used when the public URL is `http://`. **Not run** against a real proxy for this guide.

### Clock skew and exp

Token times are compared with the server's clock with **no leeway**. If your application's clock is behind the server's, a config token
with a short `exp` is already expired when it arrives (`auth.fail ... config token refused`, "the session was refused"). A config
token whose `exp` is more than 12 hours ahead of the server's clock is refused too (so a clock that is far ahead is refused, even with
a sensible lifetime). A token without `exp` is accepted (a warning at start says so; ONLYOFFICE does the same) and the session lasts at
most 12 hours. The session token the editor uses is valid for 15 minutes and renewed while the config's `exp` allows it. Keep both
hosts on NTP; when you sign with a short `exp` to be able to cut people off (README: S12), allow a minute or two beyond the shortest
time you need.

### The fetch allow list

`DOCSERVER_FETCH_ALLOW` is a list of origins (`scheme://host[:port]`); the config's `document.url` must be on one of them
(`document.url: this address is not on the provider's list`), reachable from the container, answer the bytes with no redirect, and not
be larger than `DOCSERVER_MAX_DOCUMENT_MB`. `callbackUrl` is checked against `DOCSERVER_CALLBACK_ALLOW` (the fetch list when not set).
A host name that resolves to a private address is refused unless that entry is listed (`ssrf.block`). If the editor opens but your
application never gets the saved file, the cause is on the other side: `DOCSERVER_INTERNAL_URL` must be reachable by your application
and your application must be in `DOCSERVER_INTERNAL_ALLOW` (names are re-resolved every 15 seconds; anyone else, including a proxy,
gets 403).

### Saves are refused, or large uploads fail

- 507 `disk_low`: the volume is under `min_free_mb` free (above).
- 507 on a long session: `max_versions_per_session` (500).
- A save or import that fails on a slow mobile link: the request body rate floor (about 8 KiB/s, [configuration.md](configuration.md)).
- A "too large" refusal: `DOCSERVER_MAX_DOCUMENT_MB`, and your proxy's own body limit.

### Over plain http

Copying to the system clipboard does not work and the first open of the Docs editor downloads about 17 MB instead of 10 MB (README:
quick start). That is the browser, not a fault.
