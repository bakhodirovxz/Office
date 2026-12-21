#!/usr/bin/env bash
# Starts hoshiya-converter:<tag> the way the README says (plain http, jwt, read-only root, /tmp only) and converts the synthetic fixtures
# through the HTTP API: docx -> pdf, xlsx -> csv, pptx -> pdf, pdf -> txt. Prints the page count of each pdf; compare with the
# Windows converter (hoshiya-convert.exe, same fixtures). Removes its container.
# Usage: packaging/converter/test.sh <image> <fixture-dir>   (fixture-dir holds 01-split-runs.docx 01-styles.xlsx 01-shapes-notes.pptx namuna-hisobot.pdf)
set -euo pipefail  # needs Git bash on Windows (cygpath)
export MSYS_NO_PATHCONV=1
IMG=${1:?image}; FIX=${2:?fixture dir}; PORT=${PORT:-18787}; NAME=converter-test-$$
W=$(cygpath -m "$(mktemp -d)"); trap 'docker rm -f "$NAME" >/dev/null 2>&1 || true; rm -rf "$W"' EXIT
openssl rand -hex 32 > "$W/jwt"; chmod 644 "$W/jwt"
cat > "$W/convert.toml" <<TOML
listen = "0.0.0.0:8787"
auth = "jwt"
secret_file = "/run/secrets/jwt"
tls = "none"
public_url = "http://127.0.0.1:$PORT"
work_dir = "/tmp/work"
store_dir = "/tmp/store"
TOML
docker run -d --name "$NAME" --read-only --cap-drop ALL --security-opt no-new-privileges --tmpfs /tmp:size=1g,uid=10003 \
  -v "$W/convert.toml:/etc/hoshiya/convert.toml:ro" -v "$W/jwt:/run/secrets/jwt:ro" -p "127.0.0.1:$PORT:8787" "$IMG" >/dev/null
b64() { openssl base64 -A | tr '+/' '-_' | tr -d '='; }
H=$(printf '{"alg":"HS256","typ":"JWT"}' | b64); P=$(printf '{"sub":"test","scope":"convert","exp":%s}' "$(( $(date +%s) + 3600 ))" | b64)
TOK="$H.$P.$(printf '%s.%s' "$H" "$P" | openssl dgst -sha256 -hmac "$(cat "$W/jwt")" -binary | b64)"
A=(-sS -H "Authorization: Bearer $TOK"); U=http://127.0.0.1:$PORT
for _ in $(seq 30); do [ "$(docker inspect -f '{{.State.Health.Status}}' "$NAME")" = healthy ] && break; sleep 2; done
echo "health: $(docker inspect -f '{{.State.Health.Status}}' "$NAME")"; curl "${A[@]}" $U/healthz; echo
fail=0
conv() { # <file> <to>
  local id st n=0
  id=$(curl "${A[@]}" -F "files=@$FIX/$1" -F "options={\"to\":\"$2\"}" $U/api/v1/jobs | sed -n 's/.*"job":"\([^"]*\)".*/\1/p')
  [ -n "$id" ] || { echo "FAIL $1 -> $2: no job"; fail=1; return; }
  while [ $n -lt 120 ]; do st=$(curl "${A[@]}" $U/api/v1/jobs/$id); case $st in *'"state":"done"'*) break;; esac; sleep 1; n=$((n+1)); done
  local oid; oid=$(echo "$st" | sed -n 's/.*"outputs":\[{"id":\([0-9]*\).*/\1/p')
  case $st in *'"state":"failed"'*) echo "FAIL $1 -> $2: $st"; fail=1; return;; esac
  curl "${A[@]}" -o "$W/out.$2" $U/api/v1/jobs/$id/files/0/${oid:-0}
  if [ "$2" = pdf ]; then echo "OK   $1 -> pdf  $(python -I "$(dirname "$0")/pages.py" "$W/out.pdf")"; else echo "OK   $1 -> $2  $(wc -c < "$W/out.$2") bytes"; fi
}
conv 01-split-runs.docx pdf; conv 01-styles.xlsx csv; conv 01-shapes-notes.pptx pdf; conv namuna-hisobot.pdf txt
docker exec "$NAME" id -u; docker exec "$NAME" sh -c 'touch /app/x 2>&1 | head -1' || true
exit $fail
