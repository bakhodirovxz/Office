#!/usr/bin/env bash
# Image entrypoint (docs/phase5/dropin.md D6). With JWT_SECRET or JWT_SECRET_FILE set, the server config is built from the environment:
# the ONLYOFFICE Docker names (JWT_ENABLED, JWT_SECRET, JWT_HEADER, JWT_IN_BODY) plus DOCSERVER_* extras, so a plain `docker run` or
# compose swap needs no hand-written TOML. Without them the server runs with the given arguments (the image CMD: --config ...).
# Secrets are never printed. The config goes to /tmp (the tmpfs of a read-only container).
set -euo pipefail
BIN=(/app/hoshiya-serve --dist /app/dist --brand /app/brand/brand.toml)
die() { echo "entrypoint: $*" >&2; exit 64; }
if [ -z "${JWT_SECRET:-}${JWT_SECRET_FILE:-}" ]; then
  # fail closed: no secret in the environment and no operator config file mounted means there is nothing safe to run
  cfg=""; prev=""
  for a in "$@"; do [ "$prev" = --config ] && cfg=$a; prev=$a; done
  [ -r "$cfg" ] || die "JWT_SECRET or JWT_SECRET_FILE is required (the secret the host application signs its editor config with), or mount a config file and pass --config; see packaging/docserver/README.md"
  exec "${BIN[@]}" "$@"
fi
warn() { echo "entrypoint: warning: $*" >&2; }
case "${JWT_ENABLED:-true}" in true | 1 | yes) ;; *) die "JWT_ENABLED=$JWT_ENABLED: this server never runs without a token" ;; esac
[ "${JWT_HEADER:-Authorization}" = Authorization ] ||
  warn "JWT_HEADER=$JWT_HEADER is ignored: callbacks carry the token in the body (which the backend reads) and in Authorization"
case "${JWT_IN_BODY:-true}" in true | 1 | yes) ;; *) warn "JWT_IN_BODY is ignored: the callback token is always in the body" ;; esac

umask 077
R=/tmp/docserver
mkdir -p "$R" /tmp/work
if [ -n "${JWT_SECRET_FILE:-}" ]; then
  [ -s "$JWT_SECRET_FILE" ] || die "JWT_SECRET_FILE: cannot read $JWT_SECRET_FILE"
  PS=$JWT_SECRET_FILE
else
  printf %s "$JWT_SECRET" > "$R/provider-secret"
  PS=$R/provider-secret
fi
unset JWT_SECRET

S=${DOCSERVER_SECRETS_DIR:-/run/secrets}
V=/data/secrets
# secret <name> [dir]: the file in $S, else one an earlier start generated in $V, else a new one in dir (none without dir). Run it
# as `X=$(secret ...)` in this shell: its die then stops the script (gate review L5: a failed write said "generated" and went on).
secret() {
  local f
  for f in "$S/$1" "$V/$1"; do
    if [ -s "$f" ]; then
      [ "$f" = "$S/$1" ] || warn "$1 is on the data volume ($V); mount $S with it instead (a copy of the volume holds it)"
      printf %s "$f"; return
    fi
  done
  [ -n "${2:-}" ] || return 0
  mkdir -p "$2" || die "cannot store a generated $1 in $2; mount $S/$1 (DOCSERVER_SECRETS_DIR) or a volume writable by uid 10002 on /data"
  head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n' > "$2/$1" || die "cannot write $2/$1"
  [ "$2" != "$V" ] || warn "generated $1 in $V on the data volume; mount $S with it instead (a copy of the volume holds it)"
  printf %s "$2/$1"
}
# TOML string and list of strings from a value / a comma list; a quote, backslash or control character is refused, not escaped
q() {
  case "$1" in *[\"\\]* | *[[:cntrl:]]*) die "a DOCSERVER_* value holds a quote, backslash or control character" ;; esac
  printf '"%s"' "$1"
}
list() { # <comma list> [table]: ["a", "b"], or [{ url = "a", internal = true }, ...] with table
  local out="" x
  IFS=',' read -ra xs <<< "$1"
  for x in "${xs[@]}"; do
    x=${x// /}
    [ -n "$x" ] || continue
    if [ "${2:-}" = table ]; then x="{ url = $(q "$x"), internal = true }"; else x=$(q "$x"); fi
    out="${out:+$out, }$x"
  done
  printf '[%s]' "$out"
}
need() { [ -n "${!1:-}" ] || die "$1 is required (packaging/docserver/README.md, docs/phase5/dropin.md D6)"; }
# checked here, in this shell: a die inside the $(...) of the heredoc below would only end that subshell
for v in "${!DOCSERVER_@}"; do q "${!v}" > /dev/null; done
for v in DOCSERVER_PUBLIC_PORT DOCSERVER_INTERNAL_PORT DOCSERVER_MAX_DOCUMENT_MB DOCSERVER_ENGINE_MAX_MEM_MB DOCSERVER_KEEP_CLOSED_HOURS DOCSERVER_KEEP_ABANDONED_DAYS DOCSERVER_CLOSE_IDLE_MINUTES DOCSERVER_COEDIT_MAX_USERS DOCSERVER_COEDIT_MAX_STEP_KB DOCSERVER_COEDIT_MAX_MSGS_PER_S DOCSERVER_COEDIT_MAX_LOG_MB DOCSERVER_COEDIT_GRACE_S DOCSERVER_COEDIT_FSYNC_MS; do
  case "${!v:-1}" in *[!0-9]*) die "$v must be a number" ;; esac
done
for v in DOCSERVER_PUBLIC_URL DOCSERVER_FETCH_ALLOW DOCSERVER_INTERNAL_URL DOCSERVER_INTERNAL_ALLOW; do need "$v"; done
# Plain http, as ONLYOFFICE Document Server by default (owner decision 2026-11-27): an http:// public URL and no certificate. The server
# prints the cleartext warning. DOCSERVER_TRUSTED_PROXIES is optional here: only a listed (plain-http) proxy may set X-Forwarded-For.
# With an https:// public URL, TLS is the server's own (a certificate and key given as files) or a trusted proxy's (the drop-in).
if [ "${DOCSERVER_PUBLIC_URL#http://}" != "$DOCSERVER_PUBLIC_URL" ]; then
  [ -z "${DOCSERVER_TLS_CERT:-}${DOCSERVER_TLS_KEY:-}" ] || die "DOCSERVER_PUBLIC_URL is http:// but DOCSERVER_TLS_CERT/DOCSERVER_TLS_KEY are set: use an https:// public URL with the certificate, or leave the certificate out for plain http"
  TLS="tls = \"none\"${DOCSERVER_TRUSTED_PROXIES:+
trusted_proxies = $(list "$DOCSERVER_TRUSTED_PROXIES")}"
elif [ -n "${DOCSERVER_TLS_CERT:-}" ]; then
  need DOCSERVER_TLS_KEY
  [ -r "$DOCSERVER_TLS_CERT" ] && [ -r "$DOCSERVER_TLS_KEY" ] || die "DOCSERVER_TLS_CERT / DOCSERVER_TLS_KEY: cannot read the files (they must be readable by uid 10002)"
  TLS="tls = \"builtin\"
tls_cert = $(q "$DOCSERVER_TLS_CERT")
tls_key = $(q "$DOCSERVER_TLS_KEY")"
else
  [ -n "${DOCSERVER_TRUSTED_PROXIES:-}" ] || die "DOCSERVER_PUBLIC_URL is not http://, so TLS is required: set DOCSERVER_TLS_CERT and DOCSERVER_TLS_KEY (the server's own), or DOCSERVER_TRUSTED_PROXIES (TLS ends at a proxy); for plain http use an http:// DOCSERVER_PUBLIC_URL"
  # without a certificate of its own, TLS must end at a proxy that is listed here
  TLS="tls = \"upstream\"
trusted_proxies = $(list "$DOCSERVER_TRUSTED_PROXIES")"
fi
[ -n "${DOCSERVER_FRAME_ORIGINS:-}" ] || warn "DOCSERVER_FRAME_ORIGINS is empty: only $DOCSERVER_PUBLIC_URL may embed the editor; list the origin of the host application's pages"
case "${DOCSERVER_ALLOW_OPAQUE_ORIGIN:-0}" in   # dropin.md D3b: off unless the installer's --allow-opaque-origin set it
  1 | true | yes) OPAQUE=true ;;
  0 | false | no | "") OPAQUE=false ;;
  *) die "DOCSERVER_ALLOW_OPAQUE_ORIGIN must be 1 or 0" ;;
esac
# the engine tool that applies the step log when the last editor leaves without a whole copy (used only when it is there)
CLI=${DOCSERVER_COEDIT_CLI:-}
[ -n "$CLI" ] || ! [ -x /app/diff/docs-cli ] || CLI=/app/diff/docs-cli
# Phase 9: editors of one document.key edit it together. Without the engine tool a crashed last editor's steps could not be turned into a
# file, so co-editing is on by default only when the tool is there; DOCSERVER_COEDIT=on forces it (with a warning), off = one private copy
# per open, as before
case "${DOCSERVER_COEDIT:-auto}" in
  auto | "") if [ -n "$CLI" ]; then COEDIT=true; else COEDIT=false; fi ;;
  on | 1 | true | yes) COEDIT=true; [ -n "$CLI" ] || warn "DOCSERVER_COEDIT=on without the engine tool (DOCSERVER_COEDIT_CLI): if the last editor's browser dies, the newest saved copy is kept and the edits since are lost" ;;
  off | 0 | false | no) COEDIT=false ;;
  *) die "DOCSERVER_COEDIT must be on, off or auto" ;;
esac
PUB=${DOCSERVER_PUBLIC_URL%/}
# the public origin frames itself: a mobile WebView with baseUrl = this server has it as its page origin
FRAMES="${DOCSERVER_FRAME_ORIGINS:+$DOCSERVER_FRAME_ORIGINS,}$PUB"
P=${DOCSERVER_PROVIDER:-docsapi}
# PUBLIC_PORT = INTERNAL_PORT is the shared layout (dropin.md D2b): one listener, its saved-file route for INTERNAL_ALLOW only
[ "${DOCSERVER_PUBLIC_PORT:-8787}" != "${DOCSERVER_INTERNAL_PORT:-80}" ] || echo "entrypoint: shared layout: port ${DOCSERVER_PUBLIC_PORT:-8787} serves both sides" >&2

# Gate review L3: only the server secret is generated on the data volume (the history chain and open sessions need it across
# restarts). The converter's secret is used by nobody outside and is made anew in the tmpfs each start. The audit key is never
# generated: next to the log it would protect nothing; without a mounted one the chain is unkeyed and the server says so.
SS=$(secret server-secret "$V")
CS=$(secret converter-secret "$R")
AK=$(secret audit-key)
[ -n "$AK" ] || warn "no $S/audit-key: the audit log's chain is not keyed; mount one (outside the data volume) to key it"

cat > "$R/api.toml" <<EOF
listen = "0.0.0.0:${DOCSERVER_PUBLIC_PORT:-8787}"
auth = "jwt"
secret_file = $(q "$CS")
$TLS
public_url = $(q "$PUB")
work_dir = "/tmp/work"
store_dir = "/data/store"

[docserver]
server_secret_file = $(q "$SS")
$([ -z "$AK" ] || echo "audit_key_file = $(q "$AK")")
data_dir = "/data/docserver"
diff_bin_dir = "/app/diff"
internal_listen = $(q "0.0.0.0:${DOCSERVER_INTERNAL_PORT:-80}")
internal_allow = $(list "$DOCSERVER_INTERNAL_ALLOW")
internal_url = $(q "$DOCSERVER_INTERNAL_URL")
max_document_mb = ${DOCSERVER_MAX_DOCUMENT_MB:-100}
engine_max_mem_mb = ${DOCSERVER_ENGINE_MAX_MEM_MB:-6144}
keep_closed_hours = ${DOCSERVER_KEEP_CLOSED_HOURS:-168}
keep_abandoned_days = ${DOCSERVER_KEEP_ABANDONED_DAYS:-7}
close_idle_minutes = ${DOCSERVER_CLOSE_IDLE_MINUTES:-$([ "$COEDIT" = true ] && echo 15 || echo 5)}
allow_opaque_origin = $OPAQUE
coedit = $COEDIT
coedit_max_users = ${DOCSERVER_COEDIT_MAX_USERS:-20}
coedit_max_step_kb = ${DOCSERVER_COEDIT_MAX_STEP_KB:-256}
coedit_max_msgs_per_s = ${DOCSERVER_COEDIT_MAX_MSGS_PER_S:-50}
coedit_max_log_mb = ${DOCSERVER_COEDIT_MAX_LOG_MB:-64}
coedit_grace_s = ${DOCSERVER_COEDIT_GRACE_S:-10}
coedit_fsync_ms = ${DOCSERVER_COEDIT_FSYNC_MS:-10}
$([ -z "$CLI" ] || echo "coedit_cli = $(q "$CLI")")

[[docserver.providers]]
name = $(q "$P")
issuer = $(q "$P")
compat = "docsapi"
secret_file = $(q "$PS")
fetch_allow = $(list "$DOCSERVER_FETCH_ALLOW" table)
callback_allow = $(list "${DOCSERVER_CALLBACK_ALLOW:-$DOCSERVER_FETCH_ALLOW}" table)
frame_origins = $(list "$FRAMES")
edit_types = $(list "${DOCSERVER_EDIT_TYPES:-docx,xlsx,pptx,pdf}")
$([ -z "${DOCSERVER_UI_LANG:-}" ] || echo "ui_lang = $(q "$DOCSERVER_UI_LANG")")
history = "session"
EOF
exec "${BIN[@]}" --config "$R/api.toml"
