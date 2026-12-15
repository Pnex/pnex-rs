#!/usr/bin/env bash
# Creates what the checks read; prints the secret of the connector on its last line.
set -euo pipefail
api=http://127.0.0.1:18104
ready() { for _ in $(seq 1 60); do curl -fs -o /dev/null "$1" && return; sleep 1; done; echo "not ready: $1" >&2; exit 1; }
ready "$api/health"
send() { curl -fsS -u admin:pnex-pnex -H 'Content-Type: application/json' -d "$2" "$api$1"; }
token() { python3 -c 'import json, sys; print(json.load(sys.stdin)["token"])'; }
app=$(send /application '{"name": "demo"}' | token)
for i in $(seq 1 7); do
  curl -fsS -H "X-Gotify-Key: $app" -H 'Content-Type: application/json' -d "{\"message\": \"Message $i\"}" "$api/message" >/dev/null
done
send /client '{"name": "pnex"}' | token
