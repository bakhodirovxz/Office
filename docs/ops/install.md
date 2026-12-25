# Install

Every command below was run once against local Docker; what was run, with which images and what came out is in
[docs/phase10/wp7-evidence.md](../phase10/wp7-evidence.md). The names (`docserver`, `docserver-data`, `appnet`, `app`) are examples:
use your own, and your own image reference in place of `<image>` (`hoshiya-docserver:<version>`, no `latest` tag is published).

## Load the image

Check the download, then load it. The installer and `docker load` do not check a digest themselves, so this step is yours (security
review SC1):

```sh
sha256sum -c SHA256SUMS                      # the file published beside the image tarballs
docker load < hoshiya-docserver-<version>.tar.gz
```

or pull by digest, never by tag alone: `docker pull <registry>/hoshiya-docserver@sha256:<digest>` (the digest is in the release notes).
Check what is inside: `docker run --rm --entrypoint ls <image> /app/licenses`.

## Quick start: plain http (as ONLYOFFICE)

The server runs on plain http when its public URL is `http://` and no certificate is given. Make three secrets once and keep them
(they are what [backup](upgrade-backup.md) saves). Run the commands of this page as root (`sudo -i`): `chown` needs it, and so does
`docker` unless your user is in the `docker` group.

The commands:

```sh
mkdir -p secrets && openssl rand -hex 32 > secrets/server-secret && openssl rand -hex 32 > secrets/audit-key
openssl rand -hex 24 > secrets/ds_jwt        # the shared secret; give the same value to your application
chown -R 10002 secrets && chmod 0400 secrets/*   # the container runs as uid 10002 and must read them
docker network create appnet                 # the network your application is on (or join the one it has)
```

```sh
docker run -d --name docserver --restart unless-stopped --network appnet -p 80:8787 \
  --read-only --cap-drop ALL --security-opt no-new-privileges:true --tmpfs /tmp:size=256m,uid=10002,noexec,nosuid \
  -v docserver-data:/data -v ./secrets:/run/secrets:ro \
  -e JWT_ENABLED=true -e JWT_SECRET_FILE=/run/secrets/ds_jwt \
  -e DOCSERVER_PUBLIC_URL=http://docs.example.lan \
  -e DOCSERVER_FETCH_ALLOW=http://app:3000 \
  -e DOCSERVER_FRAME_ORIGINS=http://app.example.lan \
  -e DOCSERVER_INTERNAL_PORT=8780 -e DOCSERVER_INTERNAL_URL=http://docserver:8780 -e DOCSERVER_INTERNAL_ALLOW=app \
  <image>
```

What each setting means: [packaging/docserver/README.md](../../packaging/docserver/README.md#settings). The settings that stop the
container when missing are the secret, `DOCSERVER_PUBLIC_URL`, `DOCSERVER_FETCH_ALLOW`, `DOCSERVER_INTERNAL_URL` and
`DOCSERVER_INTERNAL_ALLOW` (it prints a one-line message naming the missing one). `--restart unless-stopped` starts the server
again after a reboot of the host; without it the container stays down. Do not publish the internal port (8780) with `-p`.

Check it:

```sh
docker inspect --format '{{.State.Health.Status}}' docserver     # healthy after a few seconds
curl -s http://docs.example.lan/healthz                          # {"ok":true}
docker logs docserver                                            # the start-up warnings, see below
```

Expected start-up lines (warnings, not errors): `internal_listen 0.0.0.0:8780 listens on every interface` (the port is private to the
Docker network: never publish it), `require_exp = false accepts config tokens that never expire` (your application may sign with no
`exp`, as ONLYOFFICE allows; see [configuration.md](configuration.md)), and `tls = "none": plain http`.

## Production: https

Either the server's own certificate (`DOCSERVER_TLS_CERT`, `DOCSERVER_TLS_KEY`, PEM files readable by uid 10002) or a TLS proxy in
front (`DOCSERVER_TRUSTED_PROXIES`). The public URL is then `https://`. The full `docker run` and a compose file are in the
[entry page](../../packaging/docserver/README.md#production-https). With a proxy:

- It must pass the WebSocket upgrade (nginx snippet in the entry page, [co-editing](../../packaging/docserver/README.md#co-editing));
  without it co-editing falls back to long polling ([monitoring.md](monitoring.md#a-proxy-that-does-not-pass-upgrade)).
- It must send `X-Forwarded-For`, and the server must list the proxy in `DOCSERVER_TRUSTED_PROXIES`, or every user shares one rate
  limit key (30 session opens a minute for the whole organisation). If another proxy sits in front of a Traefik, both lists must
  describe the same chain: [docs/phase5/deploy.md](../phase5/deploy.md#client-addresses-behind-proxies-security-rehearsal-f4).
- A proxy that buffers or cuts request bodies must allow a document upload of up to `DOCSERVER_MAX_DOCUMENT_MB` (100 by default).

Both proxies were run in front of 0.9.2 on one machine: nginx with exactly the snippet of the entry page (`SCHEME=nginx
rehearse-generic.sh`) and Traefik v3.6 (`rehearse-dropin.sh`), co-editing over `wss://` through each. **Servers before 0.9.1 behind Traefik
co-edit over long polling only** (they redirect Traefik's `X-Forwarded-Proto: wss`).

## Replacing a running ONLYOFFICE container: the drop-in installer

For a host that already runs an ONLYOFFICE-style container which your backend talks to, `packaging/docserver/install.sh` replaces
it without changing the backend: ours takes the old name, aliases, labels, restart policy and ports, and the old container is kept,
stopped, for a rollback. Details and refusals: [docs/phase5/deploy.md](../phase5/deploy.md#install-in-place-of-an-existing-onlyoffice-container-the-drop-in-dropinmd),
[docs/phase5/dropin.md](../phase5/dropin.md).

```sh
packaging/docserver/install.sh --dry-run --profile packaging/docserver/profiles/<profile>.env --image docserver.tar.gz   # read the plan
packaging/docserver/install.sh --profile packaging/docserver/profiles/<profile>.env --image docserver.tar.gz             # the same flags
packaging/docserver/install.sh rollback                                                                                    # the old container again
```

It writes `/opt/docserver/secrets/` (the secrets, mode 0600) and `/opt/docserver/state.env`; **back that folder up**
([upgrade-backup.md](upgrade-backup.md#backup)). It needs root (a `--dry-run` only the docker group), `docker`, and free space on Docker's disk. Run
`--dry-run` first: secrets show only as `<redacted, N bytes>`. The installer downloads nothing and checks no digest of the tarball you give it
(see "Load the image").

The installer was rehearsed by the developers with a stand-in for the ONLYOFFICE container (`rehearse-dropin.sh`, image 0.9.2: 67 of 67
checks: dry run, install, rerun, editing in a browser, rollback). It was **not run** against a real ONLYOFFICE container for this guide.

## The converter

`hoshiya-converter` converts docx, xlsx, pptx and pdf to and from the formats listed at `GET /api/v1/formats`
([API](../phase3/api.md), [image README](../../packaging/converter/README.md)). It needs a config file and a secret of 32 bytes or more
for the tokens your application signs (HS256, claims `sub`, `exp`, `scope = "convert"`):

```sh
mkdir -p conv && head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n' > conv/jwt
cat > conv/convert.toml <<'TOML'
listen = "0.0.0.0:8787"
auth = "jwt"
secret_file = "/run/secrets/jwt"
tls = "none"                       # plain http: trusted network or trial. Production: tls = "upstream" behind your TLS proxy
public_url = "http://converter.example.lan:8787"
work_dir = "/tmp/work"
store_dir = "/tmp/store"
TOML
docker run -d --name converter --restart unless-stopped --read-only --cap-drop ALL --security-opt no-new-privileges \
  --tmpfs /tmp:size=2g,uid=10003 -v ./conv/convert.toml:/etc/hoshiya/convert.toml:ro -v ./conv:/run/secrets:ro \
  -p 8787:8787 <converter-image>
curl -s http://converter.example.lan:8787/healthz   # {"ok":true}: a stranger sees only this
```

Ask by the name in `public_url`: a request through the published port under another name (`localhost`, an IP address) is answered
421. Before the name is in DNS: `curl --resolve converter.example.lan:8787:127.0.0.1 -s http://converter.example.lan:8787/healthz`.

(In this example the secret and the config share one folder; in production keep the secret in its own folder.) Without a config file
the converter starts in local mode on `127.0.0.1` only, which a published port cannot reach: always give the container a config. Memory,
fonts and `store_dir` sizing: the [converter README](../../packaging/converter/README.md).

With a valid token `/healthz` answers more: `{"ok":true,"queue":{"active":0,"max":100},"sidecars":{"pdf2docx":true},"tools":{"docs-cli":true,...}}`.
`ok` is false when a tool cannot be found.

## The pdf2docx helper (optional, not shipped)

PDF to DOCX uses the pdf2docx helper, which contains AGPL-3.0 code (PyMuPDF, MuPDF). **We do not distribute its image**: you build it
from the source tree, which carries the sources and licence texts beside it, and if you give the image to anyone you must give them the
source too (`scripts/sidecar-sources.sh`). Steps: [packaging/images/README.md](../../packaging/images/README.md#pdf2docx-recipe-not-shipped).

```sh
docker network create --internal tools                        # the helper has no route out
docker run -d --name pdf2docx --restart unless-stopped --network tools --read-only --cap-drop ALL --security-opt no-new-privileges \
  --tmpfs /tmp:size=512m --memory 2g --pids-limit 128 pdf2docx:local
docker network connect tools converter                        # and give the converter -e CONVERT_PDF2DOCX_URL=http://pdf2docx:8080 -e CONVERT_PDF_FALLBACK=1
```

The converter's authenticated `/healthz` then shows `"sidecars":{"pdf2docx":true}` (probed at most every 10 s). The helper is off unless
both variables are set. A ready example of all three containers is [packaging/images/compose.yml](../../packaging/images/compose.yml).

## Windows desktop (MSI)

The MSI installs the desktop editor, not a server. For the plugin machine folder, `%PROGRAMDATA%\<product>` is locked (SYSTEM and
Administrators full, Users read and execute); when IT does not deploy with the MSI it must create and lock that folder itself:
[docs/phase5/deploy.md](../phase5/deploy.md) (the paragraph on the Windows desktop) and [docs/phase7/c1-c2-fix.md](../phase7/c1-c2-fix.md).

**A user can make the install stop** (security review R4, accepted). A user who can hold a handle open on the folder without
share-delete, plant a `policy.toml`, or re-create the folder in a loop makes the MSI stop. This fails closed, with a stated reason in
the MSI log and the install error, and nothing is escalated. Remove the entry the message names (the planted file, or the
process holding the folder) and run the install again.

A `policy.toml` that cannot be understood (a typo in a flag, a `trusted_keys` that is not a list of strings, an unknown key) **closes the
policy**: no user install of plugins, no user grants, no unsigned packages (the closed policy of `docs/plugins.md`). It no longer reads as "allowed". Fix the file and restart
the application.
