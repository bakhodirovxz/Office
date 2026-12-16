#!/usr/bin/env bash
# Phase 9 WP11 (docs/phase9/wp11.md): capacity runs and the soak of the co-editing channel, with the dev-only load generator
# (services/docserver/examples/coedit_load.rs). One JSON summary per run is appended to $OUT/results.jsonl.
#   scripts/coedit/capacity.sh build                  release build of the generator (the server child is the same binary)
#   scripts/coedit/capacity.sh run  ROOMS USERS RATE SECS [extra args]   one run (rate: groups per second per user; 0 = idle)
#   scripts/coedit/capacity.sh soak ROOMS USERS RATE SECS RESTART_EVERY_S
# Env: OUT (default E:/office-target/p9-soak), DATA (data dir of the server; default $OUT/run: put it on the volume you want to measure),
#      CLI (docs-cli, release build with coedit-apply; default $OUT/docs-cli), SERVER_THREADS (default 4).
set -euo pipefail
case "$(uname -s)" in MINGW*|MSYS*) EXE=.exe ;; *) EXE= ;; esac
OUT=${OUT:-E:/office-target/p9-soak}; DATA=${DATA:-$OUT/run}; mkdir -p "$OUT"
BIN=${BIN:-$OUT/coedit_load$EXE}; CLI=${CLI:-$OUT/docs-cli$EXE}
case "${1:-}" in
  build) CARGO_TARGET_DIR=$OUT/svc cargo build --release -p docserver --example coedit_load --manifest-path services/Cargo.toml
         cp "$OUT/svc/release/examples/coedit_load$EXE" "$BIN" ;;
  run)   shift; r=$1; u=$2; rate=$3; s=$4; shift 4
         "$BIN" run --dir "$DATA" --cli "$CLI" --rooms "$r" --users "$u" --rate "$rate" --secs "$s" --server-threads "${SERVER_THREADS:-4}" \
           --out "$OUT/last-series.jsonl" "$@" 2> "$OUT/last.err" | tee -a "$OUT/results.jsonl" ;;
  soak)  shift; "$0" run "$1" "$2" "$3" "$4" --restart-every "$5" --warm 30 --report 60 ;;
  *) sed -n 2,9p "$0"; exit 2 ;;
esac
