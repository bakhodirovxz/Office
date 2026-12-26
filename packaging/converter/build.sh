#!/usr/bin/env bash
# Builds hoshiya-converter:<TAG> (default: the brand.toml version) with nothing fetched inside a container: crates are vendored on the
# host (cargo vendor --locked), the Linux binaries are compiled in an offline rust container. Same layout as packaging/docserver/build.sh,
# and the same OFFICE_TARGET caches (vendor dirs and linux-<domain> targets are shared).
# Usage: [TAG=<tag>] [RUST_IMAGE=...] packaging/converter/build.sh        Env: OFFICE_TARGET (default E:/office-target/p5)
set -euo pipefail
export PATH="$HOME/.cargo/bin:$PATH" CARGO_NET_GIT_FETCH_WITH_CLI=true CARGO_HTTP_CHECK_REVOKE=false MSYS_NO_PATHCONV=1
HERE=$(cd "$(dirname "$0")" && pwd -W); REPO=$(cd "$HERE/../.." && pwd -W)
. "$HERE/../images/stage-legal.sh"
T=${OFFICE_TARGET:-E:/office-target/p5}
RUST_IMAGE=${RUST_IMAGE:-rust:1-slim-bookworm}
CTX=$T/converter-ctx
VERSION=$(brand_version "$REPO")
rm -rf "$CTX"; mkdir -p "$T/linux" "$CTX/tools"

# a changed Cargo.lock vendors again (cargo vendor syncs the folder)
cmp -s "$REPO/services/Cargo.lock" "$T/svc-vendor.lock" || { (cd "$REPO/services" && cargo vendor --locked "$T/svc-vendor" >/dev/null); cp "$REPO/services/Cargo.lock" "$T/svc-vendor.lock"; }
printf '[source.crates-io]\nreplace-with = "vendored"\n[source.vendored]\ndirectory = "/vendor"\n[net]\noffline = true\n' > "$T/svc-vendor.toml"
docker run --rm -v "$REPO:/repo:ro" -v "$T/svc-vendor:/vendor:ro" -v "$T/svc-vendor.toml:/usr/local/cargo/config.toml:ro" \
  -v "$T/linux:/target" -e CARGO_TARGET_DIR=/target -w /repo/services "$RUST_IMAGE" \
  cargo build --release --locked --offline -p convert-api -p convert
cp "$T/linux/release/convert-api" "$T/linux/release/convert" "$CTX/"

# the four domain workspaces (own Cargo.lock each), vendored apart
for d in docs sheets slides pdf; do
  cmp -s "$REPO/domains/$d/Cargo.lock" "$T/$d-vendor.lock" || { (cd "$REPO/domains/$d" && cargo vendor --locked "$T/$d-vendor" > "$T/$d-vendor.toml"); cp "$REPO/domains/$d/Cargo.lock" "$T/$d-vendor.lock"; }
  sed "s|^directory = .*|directory = \"/vendor\"|" "$T/$d-vendor.toml" > "$T/$d-vendor-ctr.toml"; printf '[net]\noffline = true\n' >> "$T/$d-vendor-ctr.toml"
  mkdir -p "$T/linux-$d"
  docker run --rm -v "$REPO:/repo:ro" -v "$T/$d-vendor:/vendor:ro" -v "$T/$d-vendor-ctr.toml:/usr/local/cargo/config.toml:ro" \
    -v "$T/linux-$d:/target" -e CARGO_TARGET_DIR=/target -w "/repo/domains/$d" "$RUST_IMAGE" \
    cargo build --release --locked --offline -p "$d-cli"
  cp "$T/linux-$d/release/$d-cli" "$CTX/tools/"
done
mkdir -p "$CTX/fonts"; cp "$REPO"/assets/fonts/fallback/*.ttf "$REPO"/assets/fonts/fallback/OFL*.txt "$CTX/fonts/"
stage_legal "$REPO" "$CTX/licenses"
docker build --build-arg VERSION="$VERSION" --build-arg REVISION="$(git -C "$REPO" rev-parse HEAD)" -t "hoshiya-converter:${TAG:-$VERSION}" -f "$HERE/Dockerfile" "$CTX"
docker images --format '{{.Repository}}:{{.Tag}} {{.Size}}' | grep -E "^hoshiya-converter:${TAG:-$VERSION}"
