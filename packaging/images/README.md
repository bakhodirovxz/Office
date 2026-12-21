# Container images: build, refresh, release

Two images ship (owner decision P10-O7): `hoshiya-docserver` ([docserver README](../docserver/README.md)) and `hoshiya-converter`
([converter README](../converter/README.md)). Tags are the version from `brand/brand.toml [product].version` (no `latest`);
release by digest. [compose.yml](compose.yml) runs both, and the optional pdf2docx helper, on one host.

## Build and check (offline on the build PC)

```sh
OFFICE_TARGET=E:/office-target/<job> TAG=<version> SKIP_FAKEHRM=1 packaging/docserver/build.sh
OFFICE_TARGET=E:/office-target/<job> packaging/converter/build.sh          # tag = the brand.toml version
packaging/converter/test.sh hoshiya-converter:<version> <fixture-dir>
OUT=<dir outside the repo> packaging/images/save.sh <version>              # tarballs + SHA256SUMS
```

Nothing is fetched inside a container (the crates are vendored on the host, the dists are built on the host). Every image carries
`/app/licenses`: `NOTICE`, `LICENSE-MIT`, `LICENSE-APACHE`, `THIRD-PARTY-NOTICES.txt` (from `scripts/gen-notices.sh`, the file the MSI
carries; CI checks it is current) and the upstream licence files, and the OCI labels `version`, `revision`, `licenses`, `source`.
Check: `docker run --rm --entrypoint ls hoshiya-docserver:<version> /app/licenses`.

## Base image: digest pin and refresh rule

Both images start `FROM debian:bookworm-slim@sha256:...` (the digest is in each Dockerfile; the same in both). Rule:

1. Refresh the digest **before every release candidate and every release**, and out of turn when Debian publishes a security update
   that touches a package in the image (`docker run --rm --entrypoint dpkg <image> -l` lists the packages).
2. Where: pull the tag on a machine with registry access (`docker pull debian:bookworm-slim`, `docker inspect --format
   '{{index .RepoDigests 0}}'`), put the new digest in **both** Dockerfiles and in `sidecars/pdf2docx/Dockerfile`'s own pin
   (that is `python:3.12-slim-bookworm`, refreshed the same way), rebuild, run the checks above, commit
   "images: base image digest <date>".
3. The Rust build image (`rust:1-slim-bookworm`) is a build tool only and is not in the final image; it must have the same Debian
   release (bookworm) as the base, so the binaries link against the same libc.
4. A digest pin is never moved by a rebuild: only by this rule.

## pdf2docx (recipe, not shipped)

The PDF-to-DOCX helper contains PyMuPDF and MuPDF (AGPL-3.0). We do not distribute its image. An operator who wants it builds it
from the source tree, which carries the sources and licence texts beside it
([SOURCES.md](../../sidecars/pdf2docx/SOURCES.md), [LICENSES.md](../../sidecars/pdf2docx/LICENSES.md)):

```sh
sidecars/pdf2docx/fetch-wheels.sh              # downloads the pinned wheels, every sha256 checked (needs index access)
docker build -t pdf2docx:local sidecars/pdf2docx
```

Run it on an internal network with no route out (the compose example does), and point the converter at it
(`CONVERT_PDF2DOCX_URL=http://pdf2docx:8080`, `CONVERT_PDF_FALLBACK=1`). It is off unless you do. If you give the built image to
anyone else, you must also give them the corresponding source (AGPL): `scripts/sidecar-sources.sh` fetches it.
