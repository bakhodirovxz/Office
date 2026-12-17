#!/usr/bin/env bash
# PLAN phase 9 WP10 (docs/phase9/wp10.md): the gate series, three consecutive 10-minute runs (seeds 1, 2, 3) of ci/coedit/run.mjs.
# The emulator (AVD_SERIAL, default emulator-5554) must be up; nothing else heavy may run meanwhile (wp10.md F6).
# Env: OFFICE_TARGET (default E:/office-target/p9-gate), DS_BIN, DIST, DOCS_CLI (defaults under OFFICE_TARGET), DATA_ROOT (the server's data
# directories: an SSD, default $LOCALAPPDATA/Temp), SEEDS (default "1 2 3"), MINUTES (default 10).
set -u
cd "$(dirname "$0")/../.."
T=${OFFICE_TARGET:-E:/office-target/p9-gate}
export DS_BIN=${DS_BIN:-$T/services/debug/hoshiya-serve.exe} DIST=${DIST:-$T/dist} DOCS_CLI=${DOCS_CLI:-$T/docs/release/docs-cli.exe}
export PATH="${LOCALAPPDATA:-}/Android/Sdk/platform-tools:$PATH"
rc=0
for s in ${SEEDS:-1 2 3}; do
  df -h "$T" | tail -1
  node ci/coedit/run.mjs --seed "$s" --minutes "${MINUTES:-10}" --out "$T/wp10/gate-s$s" --data "${DATA_ROOT:-${LOCALAPPDATA:-/tmp}/Temp}/wp10-gate-s$s" \
    --evidence docs/phase9/evidence/wp10 > "$T/wp10/gate-s$s.out" 2>&1 || rc=1
  grep RESULT "$T/wp10/gate-s$s/run.log" | cut -c1-300
done
exit $rc
