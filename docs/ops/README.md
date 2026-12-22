# Operator guide

For a server administrator who has never seen this repository. It covers the **document server** (`hoshiya-docserver`, an
ONLYOFFICE-API compatible server for your own application) and the **converter** (`hoshiya-converter`), as container images on
a Linux host with Docker. The application that embeds the editor is yours; this guide is about running the servers.

| Page | What is in it |
|---|---|
| this page | requirements, sizing, what to trust, files that are not for production |
| [install.md](install.md) | quick start on plain http, production on https, the drop-in installer, the converter, the pdf2docx helper, the Windows MSI |
| [configuration.md](configuration.md) | where every setting is, and the settings that matter for safety |
| [upgrade-backup.md](upgrade-backup.md) | upgrade, rollback, what happens to open documents, backup and restore |
| [monitoring.md](monitoring.md) | health checks, the log and audit lines worth an alert, troubleshooting |

The entry page for the document server is [packaging/docserver/README.md](../../packaging/docserver/README.md) (settings table,
co-editing, connecting your application, mobile apps). The images are built and released as in
[packaging/images/README.md](../../packaging/images/README.md).

## Requirements

- A 64-bit Linux host with Docker (tested with Docker 29; no registry is needed, an image can be loaded from a tarball with
  `docker load`). The images are Linux only. A Windows or macOS Docker Desktop is fine for a trial.
- A network your application shares with the document server. The server must be able to reach your application (to download a
  document and to post save callbacks), and your application must be able to reach the server's **internal** port (to download the
  saved file). Browsers reach the server's **public** port.
- **An SSD** for the data volume if you use co-editing. The edit log is flushed to disk every 10 ms by default; a hard disk is not
  supported ([sizing](../../packaging/docserver/README.md#sizing-co-editing-measured-docsphase9wp11md)).
- A shared secret (16 bytes or more, 32 recommended) that your application signs the editor configuration with.
- https for production: a certificate and key for the server, or a TLS proxy in front. Plain http works as it does for ONLYOFFICE
  Document Server and is for a trusted network or a trial: tokens and documents cross the network in cleartext.
- Time that is in step between your application and the server (see [monitoring.md](monitoring.md#clock-skew-and-exp)).

## Sizing

Measured numbers are in the co-editing sizing table of the entry page; they were taken on one node (4 threads, release build, SSD).
What to plan:

| Resource | Plan |
|---|---|
| Disk, image | the document server image is about 740 MB on disk (the 0.7.0 image measured here), the converter about 350 MB. Loading a tarball needs free space for the tarball too (the installer checks four times the tar plus 2048 MB) |
| Disk, data volume | working copies of the sessions of the last 7 days (closed: 7 days after the close your application acknowledged, `DOCSERVER_KEEP_CLOSED_HOURS`; any other: 7 days after the last activity, `DOCSERVER_KEEP_ABANDONED_DAYS`), the version history, the edit logs of open documents and the audit log. Saves are refused (507) when the volume would keep less than 1024 MB free. Size it for your document size times the saves of a week, and watch it ([monitoring.md](monitoring.md)) |
| Memory | about 9 MB + 0.2 MB per connected editor + 0.04 MB per open document, plus the documents. On top of that the server starts engine tools (they build the final file of a co-edited document and the history comparison); each is capped at `DOCSERVER_ENGINE_MAX_MEM_MB` (default 6144). Up to two final-file builds and up to two comparisons run at the same time, so budget twice the cap in the worst case (four times with both busy), or lower the cap to fit the container's memory limit |
| CPU | not the limit in the measurements (20-30 % of one core at the knee) |
| Co-editing | plan for 60 % of the measured knee: about 200 open documents (400 editors) on one node at the default `DOCSERVER_COEDIT_FSYNC_MS=10`, 20 people typing in one document |

**Fair share between rooms is partial** (security review A1). One co-edited document can run at most one engine tool at a time, so a
single flooding document cannot hold both engine slots. Two documents that both receive a real stream of new edits can still hold
both slots, and the final files of other documents then wait their turn (each up to 2 minutes). If many documents close at the same
time the effect is a delay, not a loss. Plan sizing for the number of *busy* documents, not the number of open ones, and keep
people you do not trust at comment or review level (below).

The converter reserves memory before each conversion (`mem_budget_mb`, default 12288): lower it to fit the container's limit.

## What to trust

- **Co-editing is Docs only** (docx). Sheets, Slides and PDF open one private copy per user.
- **Imported attribution is not checked** (security review S8). When a document is imported into a room, its existing comment and
  revision records keep the author and date they arrived with, as the first editor's file sent them. The server has no model of the
  document to check them against. Everyone who may **edit** in a room can therefore make edits that carry another person's name
  on records of the imported file. Give people you do not trust comment or review level (`permissions.comment` / `review`, not
  `edit`): they cannot change the text.
- **A live session cannot be revoked** (S12). A session ends at the `exp` of the editor configuration your application signed, and at
  most 12 hours after it started; there is no command to drop a session earlier. If you must be able to cut someone off quickly, sign
  configurations with a short `exp` (for example 15 minutes). The editor renews its session token by itself while the configuration
  is still valid, so a short `exp` ends the session at that time.
- **Editors see each other** (S13): the list of connected people and their names is sent to every member of the room, as in ONLYOFFICE.
- **Plain http** exposes the config token, the session token and the documents to anyone on the path, and the `ws://` hello message
  carries a session token. This is accepted for a trusted network; use https where that is not true.

## Files that are not for production

`packaging/docserver/compose.yml`, `rehearse.sh`, `rehearse-generic.sh`, `rehearse-dropin.sh`, `Dockerfile.fake-hrm` and
`traefik/` are the **test harness** the developers used to prove the server (a throwaway CA, a fake backend, secrets made world
readable so that uid 10002 in the container can read what the host user made, a Traefik tag that is not pinned, a Docker socket
mount in one script). They are not deployment recipes and are not part of the images. Use the commands in [install.md](install.md),
or the example [packaging/images/compose.yml](../../packaging/images/compose.yml) (document server and converter on one host).
