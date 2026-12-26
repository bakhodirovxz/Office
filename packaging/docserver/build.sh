#!/usr/bin/env bash
# Builds the two rehearsal images (hoshiya-docserver, hoshiya-fakehrm) with nothing fetched inside a container: the crates are vendored
# on the host (cargo vendor --locked), the Linux binaries are compiled in an offline rust container, the dists come from the host builds.
# Usage: [TAG=<image tag, default rehearsal>] [SKIP_FAKEHRM=1] packaging/docserver/build.sh        Env: OFFICE_TARGET (default E:/office-target/p5), DIST_ROOT (default $OFFICE_TARGET/dist),
# DOCS_DIST, SHELL_DIST; sheets-web, slides-web and pdf-web are taken from DIST_ROOT when present (they edit since R6, docs/phase5/r6.md).
set -euo pipefail
export PATH="$HOME/.cargo/bin:$PATH" CARGO_NET_GIT_FETCH_WITH_CLI=true CARGO_HTTP_CHECK_REVOKE=false MSYS_NO_PATHCONV=1
HERE=$(cd "$(dirname "$0")" && pwd -W); REPO=$(cd "$HERE/../.." && pwd -W)
T=${OFFICE_TARGET:-E:/office-target/p5}
DIST_ROOT=${DIST_ROOT:-$T/dist}
DOCS_DIST=${DOCS_DIST:-$DIST_ROOT/docs-web}   # patch 0127 (the bridge) is in this one
SHELL_DIST=${SHELL_DIST:-$DIST_ROOT/shell}    # needs history-ui.js (web History panel)
RUST_IMAGE=${RUST_IMAGE:-rust:1-slim-bookworm}
CTX=$T/image-ctx
mkdir -p "$T/linux" "$CTX/dist"

# a changed Cargo.lock vendors again (cargo vendor syncs the folder)
cmp -s "$REPO/services/Cargo.lock" "$T/svc-vendor.lock" || { (cd "$REPO/services" && cargo vendor --locked "$T/svc-vendor" >/dev/null); cp "$REPO/services/Cargo.lock" "$T/svc-vendor.lock"; }
printf '[source.crates-io]\nreplace-with = "vendored"\n[source.vendored]\ndirectory = "/vendor"\n[net]\noffline = true\n' > "$T/svc-vendor.toml"

docker run --rm -v "$REPO:/repo:ro" -v "$T/svc-vendor:/vendor:ro" -v "$T/svc-vendor.toml:/usr/local/cargo/config.toml:ro" \
  -v "$T/linux:/target" -e CARGO_TARGET_DIR=/target -w /repo/services "$RUST_IMAGE" \
  cargo build --release --locked --offline -p suite-serve -p fake-hrm

# WP12 compare tools: docs-diff and sheets-diff live in the docs and sheets domain workspaces (own Cargo.lock each), vendored apart
for d in docs sheets; do
  pk="-p $d-diff"; [ "$d" = docs ] && pk="$pk -p docs-cli"   # docs-cli: the co-edit engine tool, entrypoint turns co-editing on when it is there
  cmp -s "$REPO/domains/$d/Cargo.lock" "$T/$d-vendor.lock" || { (cd "$REPO/domains/$d" && cargo vendor --locked "$T/$d-vendor" > "$T/$d-vendor.toml"); cp "$REPO/domains/$d/Cargo.lock" "$T/$d-vendor.lock"; }
  sed "s|^directory = .*|directory = \"/vendor\"|" "$T/$d-vendor.toml" > "$T/$d-vendor-ctr.toml"; printf '[net]
offline = true
' >> "$T/$d-vendor-ctr.toml"
  mkdir -p "$T/linux-$d"
  docker run --rm -v "$REPO:/repo:ro" -v "$T/$d-vendor:/vendor:ro" -v "$T/$d-vendor-ctr.toml:/usr/local/cargo/config.toml:ro"     -v "$T/linux-$d:/target" -e CARGO_TARGET_DIR=/target -w "/repo/domains/$d" "$RUST_IMAGE"     cargo build --release --locked --offline $pk
done
mkdir -p "$CTX/diff"; cp "$T/linux-docs/release/docs-diff" "$T/linux-docs/release/docs-cli" "$T/linux-sheets/release/sheets-diff" "$CTX/diff/"

cp "$T/linux/release/hoshiya-serve" "$T/linux/release/fake-hrm" "$CTX/"
rm -rf "$CTX/dist" && mkdir -p "$CTX/dist" && cp -r "$DOCS_DIST" "$CTX/dist/docs-web" && cp -r "$SHELL_DIST" "$CTX/dist/shell"
# docs-web-coedit: the co-edit build of Docs (PLAN phase 9, P9-O13), loaded by the wrapper only for a co-editing room
for x in docs-web-coedit sheets-web slides-web pdf-web; do [ -f "$DIST_ROOT/$x/index.html" ] && cp -r "$DIST_ROOT/$x" "$CTX/dist/$x" || echo "build.sh: no $x in $DIST_ROOT (not in the image)"; done
# a .gz beside every .br for clients that send no `br` (browsers offer br only on secure origins: a plain-http page gets the raw
# 46 MB wasm otherwise, PLAN phase 10 F4); suite-serve picks by Accept-Encoding. Written here, not in the dist: the MSI serves loopback only.
command -v brotli >/dev/null || { echo "build.sh: brotli CLI not found" >&2; exit 2; }
while IFS= read -r f; do
  [ -e "$f.br" ] || brotli -q 11 --lgwin=24 -f -c "$f" > "$f.br"   # a dist that missed scripts/shell-dist.sh
  gzip -9 -n -c "$f" > "$f.gz"
done < <(find "$CTX/dist" -type f \( -name '*.js' -o -name '*.wasm' -o -name '*.html' -o -name '*.css' -o -name '*.json' -o -name '*.ttf' \))
cp "$HERE/entrypoint.sh" "$CTX/entrypoint.sh"
cp "$REPO/brand/brand.toml" "$CTX/brand.toml"
. "$HERE/../images/stage-legal.sh"; stage_legal "$REPO" "$CTX/licenses"
cp "$REPO/domains/docs/crates/docs-translit/tests/fixtures/word/01-split-runs.docx" "$CTX/sample.docx"
cp "$REPO/domains/sheets/tests/translit-fixtures/xlsx/01-styles.xlsx" "$CTX/sample.xlsx"
cp "$REPO/domains/slides/tests/translit-fixtures/pptx/01-shapes-notes.pptx" "$CTX/sample.pptx"
docker build --build-arg VERSION="$(brand_version "$REPO")" --build-arg REVISION="$(git -C "$REPO" rev-parse HEAD)" -t hoshiya-docserver:${TAG:-rehearsal} -f "$HERE/Dockerfile" "$CTX"
# SKIP_FAKEHRM=1: the docserver image only (the fake-HRM tag is shared by the HRM-profile rehearsals)
[ "${SKIP_FAKEHRM:-0}" = 1 ] || docker build -t hoshiya-fakehrm:rehearsal -f "$HERE/Dockerfile.fake-hrm" "$CTX"
docker images --format '{{.Repository}}:{{.Tag}} {{.Size}}' | grep -E '^hoshiya-(docserver|fakehrm)'
