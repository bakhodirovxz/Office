# Converter image

`hoshiya-converter:<version>`: the converter HTTP API (`convert-api`, [docs/phase3/api.md](../../docs/phase3/api.md)), the `convert`
command-line tool, the four Linux document tools (`docs-cli`, `sheets-cli`, `slides-cli`, `pdf-cli`) and the fallback fonts.
It converts docx, xlsx, pptx and pdf to and from the formats listed by `GET /api/v1/formats`. It runs as user 10003, with a
read-only root, and writes only under `/tmp`. Licences and notices are in `/app/licenses`.

Build (offline, on the host): `packaging/converter/build.sh`. Check: `packaging/converter/test.sh <image> <fixture-dir>`.

## Run

The image needs a config file (server mode) and a secret of at least 32 bytes for the tokens your application signs
(HS256, claims `sub`, `exp`, `scope = "convert"`):

```toml
# convert.toml
listen = "0.0.0.0:8787"
auth = "jwt"
secret_file = "/run/secrets/jwt"
tls = "none"                       # plain http: trusted network or trial only. Production: tls = "upstream" behind your TLS proxy
public_url = "http://converter.example.lan:8787"
work_dir = "/tmp/work"             # scratch and results live under /tmp; give it a tmpfs
store_dir = "/tmp/store"
```

```sh
docker run -d --name converter --restart unless-stopped --read-only --cap-drop ALL --security-opt no-new-privileges \
  --tmpfs /tmp:size=2g,uid=10003 -v ./convert.toml:/etc/hoshiya/convert.toml:ro -v ./secrets:/run/secrets:ro \
  -p 8787:8787 hoshiya-converter:<version>
```

With `tls = "builtin"` (certificate and key files) set `-e CONVERT_HEALTH_TLS=1`, because the health probe cannot speak TLS; with a
different port set `CONVERT_HEALTH_PORT`. Without a config file the server starts in local mode on `127.0.0.1` only, which a
published port cannot reach: always give the container a config.

`/tmp` is plain text on disk in the container's tmpfs while a job runs (the store is encrypted in server mode), and is gone when the
container stops. Memory: each conversion reserves its estimate first (`mem_budget_mb`, default 12288); lower it to fit the
container's memory limit.

## Fonts

Documents are laid out with the fonts the document names, or the closest installed one. The image carries only Noto Sans, Noto Sans
Mono and Tinos (the Times New Roman metric twin), all SIL OFL. A document set in Calibri, Arial or another Microsoft font is laid
out with a substitute, so a PDF made here can break lines or pages differently from one made on Windows with the real fonts: a known
limit. To get the same pages, mount your own licensed fonts into `/usr/share/fonts/truetype/custom` (read-only).

## PDF to DOCX with the pdf2docx helper (optional)

The helper is AGPL-3.0 and not part of this image or distributed by us. Build it from `sidecars/pdf2docx` and set
`CONVERT_PDF2DOCX_URL` and `CONVERT_PDF_FALLBACK=1` on the converter: [../images/README.md](../images/README.md).
