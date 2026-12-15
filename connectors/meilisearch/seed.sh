#!/usr/bin/env bash
# Creates what the checks read; prints the secret of the connector on its last line.
set -euo pipefail
api=http://127.0.0.1:18106
ready() { for _ in $(seq 1 60); do curl -fs -o /dev/null "$1" && return; sleep 1; done; echo "not ready: $1" >&2; exit 1; }
ready "$api/health"
curl -fsS -H 'Authorization: Bearer pnex-pnex-pnex-pnex' -H 'Content-Type: application/json' \
  -d "$(python3 -c 'import json; print(json.dumps([{"id": i, "title": f"Film {i}"} for i in range(1, 8)]))')" \
  "$api/indexes/films/documents" >/dev/null
# The write is a task: the rows are there once it is done.
for _ in $(seq 1 60); do
  n=$(curl -fsS -H 'Authorization: Bearer pnex-pnex-pnex-pnex' "$api/indexes/films/documents?limit=1" 2>/dev/null |
    python3 -c 'import json, sys; print(json.load(sys.stdin)["total"])' 2>/dev/null || echo 0)
  [ "$n" = 7 ] && break
  sleep 0.5
done
echo pnex-pnex-pnex-pnex
