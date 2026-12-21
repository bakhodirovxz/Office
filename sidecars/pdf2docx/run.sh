#!/usr/bin/env bash
# DEV ONLY. For production use compose.yaml (no relay, no egress path). This script runs the sidecar with hard limits: no egress (internal network), read-only root, capped tmpfs, non-root.
# Usage: run.sh [image] ; env PORT (default 18080) is published on 127.0.0.1 only.
set -euo pipefail
IMAGE=${1:-office/pdf2docx:dev}
NAME=${NAME:-pdf2docx-sidecar}
PORT=${PORT:-18080}
NET=${NET:-pdf2docx-internal}
# An internal network has no route out but cannot publish ports. So the sidecar sits on it alone, and a relay
# container (same image, dev only) is on the default bridge (published to 127.0.0.1 only) and on the internal net.
docker network inspect "$NET" >/dev/null 2>&1 || docker network create --internal "$NET" >/dev/null
docker rm -f "$NAME" "$NAME-relay" >/dev/null 2>&1 || true
docker run -d --name "$NAME" --network "$NET"   --memory 2g --memory-swap 2g --cpus 2 --pids-limit 128   --read-only --tmpfs /tmp:rw,noexec,nosuid,size=512m   --cap-drop ALL --security-opt no-new-privileges   "$IMAGE" >/dev/null
docker run -d --name "$NAME-relay" -p "127.0.0.1:$PORT:8080" -e "TARGET=$NAME:8080"   --memory 64m --pids-limit 64 --read-only --cap-drop ALL --security-opt no-new-privileges   "$IMAGE" python -I /app/relay.py >/dev/null
docker network connect "$NET" "$NAME-relay"
echo "sidecar $NAME on internal net $NET (no egress); http://127.0.0.1:$PORT -> $NAME:8080"
