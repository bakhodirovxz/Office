# Upgrade, rollback, backup and restore

Run once against local Docker for this guide, with the document server images `hoshiya-docserver:p9cli` (built 2026-12-19) as the
old one and `hoshiya-docserver:0.7.0` (2026-12-21) as the new one; see [docs/phase10/wp7-evidence.md](../phase10/wp7-evidence.md).
No image had been published, so there was no earlier release to start from.

## Upgrade

The data lives in the `/data` volume and the keys in `./secrets`; the container is disposable. An upgrade is: stop and remove the
container, start the new image with **the same command, the same volume and the same secrets**.

```sh
sha256sum -c SHA256SUMS && docker load < hoshiya-docserver-<new-version>.tar.gz     # as in install.md
# take the backup first (below), at least ./secrets and the run command
docker stop docserver && docker rm docserver
docker run -d --name docserver ...the same options as before...  hoshiya-docserver:<new-version>
docker inspect --format '{{.Config.Image}} {{.State.Health.Status}}' docserver      # <new image> healthy
curl -s http://docs.example.lan/healthz                                              # {"ok":true}
docker logs docserver                                                                # the usual warnings, no refusal
```

With the drop-in installer: run it again with the same flags and the new `--image`; it recreates only our container and keeps the
volume (`install.sh`'s rerun, [deploy.md](../phase5/deploy.md#install-in-place-of-an-existing-onlyoffice-container-the-drop-in-dropinmd)).
The rerun was rehearsed on 0.9.2 (`rehearse-dropin.sh`), with the same image; a rerun with a newer image was **not run**.

Keep the same `DOCSERVER_SECRETS_DIR` (the same `./secrets`): the history chain and every open session token are keyed with
`server-secret`, the audit chain with `audit-key`.

### What happens to open documents

- **A plain editing session** (one person, or a co-edited document) is stored on the volume. After the restart the same session token
  still works: in the run, a session opened before the upgrade read its document and saved a new version (version 3) on the new
  container. The editor in a browser loses its connection while the container is down and reconnects by itself: with 0.9.2, two
  people in one docx went through `docker stop` and `docker start`, kept typing, and the saved file held every word once (https, http and
  behind nginx). The same held when 0.9.1 was stopped and removed and 0.9.2 took over the volume under the two open editors, and when 1.0.0 took over from 0.9.2, 1.0.1 from 1.0.0, 1.0.2 from 1.0.1 and 1.0.3 from 1.0.2. Plan the restart for a quiet time and expect a few seconds to a minute of "reconnecting".
- **A session that was already closed** cannot be used again, by design (the document read answers 404 `no such session`); that is not
  an upgrade effect.
- **Open co-edit rooms** keep their edit log on disk (`/data/docserver/rooms/`). A restart or crash lost no edit in the Phase 9
  measurement (the server was killed 4 times in a 2-hour run at 100 edits a second: every editor reconnected by itself, its confirmed
  edits matched the server's log, the wait for an edit during the 40 s after a restart peaked at about 4 s). **That run was not repeated
  for this guide.** A member that was disconnected for longer than `DOCSERVER_CLOSE_IDLE_MINUTES` (15 with co-editing) comes back to a
  closed session; its unsent edits are shown to it, not merged.
- A status 2 callback that your application could not take is retried from a queue on disk (up to 24 hours), so it survives a restart.
- If you want no one connected: stop sending people to the editor (your application decides), wait for the callbacks of closed
  documents to arrive, then upgrade.

### Rollback

Run the old image on the same volume. In the run: after the upgrade to 0.7.0 the container was removed and `hoshiya-docserver:p9cli`
started on the same volume; it became healthy and the session read and saved normally (version 4).

```sh
docker stop docserver && docker rm docserver
docker run -d --name docserver ...the same options...  hoshiya-docserver:<old-version>
```

If the new version changed the on-disk format of `/data`, an older server must not read it. Every server from the release that
introduced the format marker writes `/data/docserver/format` (one number; this build reads and writes `1`):

- a server that finds a **newer** number than it knows **refuses to start** with
  `docserver: data_dir is format N, written by a newer server (this one reads format 1): upgrade the server, or restore a backup made with this version`;
- a data folder with **no marker** (written by an earlier release) is taken as format 1 and gets the marker on first start;
- an unreadable marker stops the start (`docserver: .../format: not a format number`).

So when a release note says the data format changed, take a copy of `/data` before upgrading (below) and, to go back, restore that
copy as well as the old image. Releases that do not change the format leave the number alone and roll back with the image only. A
server older than the marker ignores the file. Run with images: 0.7.0 (no marker), then 0.9.1 on the same volume (writes `1`), back to
0.7.0 (healthy), 0.9.1 again (healthy); with `2` in the file 0.9.1 refused to start with the message above.

The installer's rollback is `packaging/docserver/install.sh rollback` (the old container returns with its name, aliases and
restart policy; the data volume is kept). Rehearsed on 0.9.2 with a stand-in container (`rehearse-dropin.sh`).

## Backup

The document server is **not the system of record**: your application stores the documents, and the server keeps working copies for
7 days and the version history for the session (decision P10-O8, which keeps the Phase 5 rule: no backups of the data folder).
So back up what you cannot recreate:

| What | Why | How |
|---|---|---|
| `./secrets`: `ds_jwt` (the shared secret), `server-secret`, `audit-key`; and the converter's secret and `convert.toml` | Without `ds_jwt` both sides must be re-keyed. Without `server-secret` open sessions and the version history chain cannot be read. Without `audit-key` **the server refuses to start while the audit log exists** (`the log is keyed (HMAC-SHA256); give the key file`) | copy them off the host |
| the command or compose file that starts the container | the settings are in it | keep it in version control; or read it from the running container (below) |
| `/opt/docserver` (the installer's `--etc`: `secrets/`, `state.env`) and the `docker-compose.override.yml` you made | the rollback needs `state.env` | copy the folder |
| Optional: the data volume | only if a provider uses `history = "keep"`, whose history then lives only in `/data`, or you want to resume open sessions after a disk loss | below; it is your choice, and it works against the 7-day retention |

```sh
mkdir -p backup
docker inspect --format '{{range .Config.Env}}{{println .}}{{end}}' docserver | grep -E '^(JWT_|DOCSERVER_)' > backup/docserver.env
tar czf backup/config.tgz secrets backup/docserver.env      # keep this file off the host; it holds the secrets
```

`docserver.env` holds the shared secret too if you passed it with `-e JWT_SECRET=...`; treat it as a secret.

Data volume, optional, **with the container stopped** (the edit logs and the audit chain must not change while they are copied):

```sh
docker stop docserver
docker run --rm -v docserver-data:/data:ro -v "$PWD/backup:/b" alpine tar czf /b/data.tgz -C /data .
docker start docserver
```

## Restore

Config only (the normal case; the host was lost or rebuilt):

```sh
docker rm -f docserver; docker volume rm docserver-data          # only in a real recovery
tar xzf backup/config.tgz                                        # secrets/ and backup/docserver.env come back
docker run -d --name docserver ...the options from backup/docserver.env...  <image>
```

The server starts, answers `/healthz`, and accepts new sessions with the same shared secret, so your application needs no change. In
the run, a session opened before the loss answered 404 (its working copy is gone, as the decision says) and a new session worked.
Your application still holds the documents; people reopen them.

With the data volume:

```sh
docker volume create docserver-data
docker run --rm -v docserver-data:/data -v "$PWD/backup:/b:ro" alpine tar xzf /b/data.tgz -C /data
docker run -d --name docserver ...the same options...  <image>
```

In the run, the session that was open at the time of the copy read its document again after this restore. Restore the volume
together with the `server-secret` and `audit-key` that belong to it.

**Check the audit log** after any restore, from a copy of it, with the converter image's tool (exit 0 and `the chain is intact` when it
verifies; with a wrong key it says where it breaks):

```sh
docker cp docserver:/data/docserver/audit.jsonl ./audit-copy.jsonl
docker run --rm -v "$PWD:/w:ro" --entrypoint /app/convert <converter-image> xdfu-verify /w/audit-copy.jsonl --key /w/secrets/audit-key
```
