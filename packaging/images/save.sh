#!/usr/bin/env bash
# docker save of the release images and SHA256SUMS, into $OUT (never into the repo). Nothing is pushed anywhere.
# Usage: OUT=E:/office-target/p10-images/release packaging/images/save.sh <version>     images: hoshiya-docserver:<v> hoshiya-converter:<v>
set -euo pipefail
v=${1:?version}; OUT=${OUT:?OUT dir}; mkdir -p "$OUT"; cd "$OUT"
for i in docserver converter; do
  docker image inspect "hoshiya-$i:$v" >/dev/null
  docker save "hoshiya-$i:$v" | gzip -9 -n > "hoshiya-$i-$v.tar.gz"
  docker image inspect --format '{{.Id}}' "hoshiya-$i:$v" > "hoshiya-$i-$v.image-id.txt"
done
sha256sum hoshiya-*-"$v".tar.gz > SHA256SUMS
cat SHA256SUMS; ls -l
