#!/usr/bin/env bash
# Creates what the checks read; prints `user:password` of the administrator on its last line.
set -euo pipefail
base=http://127.0.0.1:18116
auth='admin:pnex-Check-2026!'
for _ in $(seq 1 180); do curl -fs -o /dev/null -u "$auth" "$base/" && break; sleep 1; done
curl -fs -o /dev/null -u "$auth" "$base/" || { echo "not ready: $base" >&2; exit 1; }
for i in $(seq 1 12); do
  curl -fsS -u "$auth" -H 'Content-Type: application/json' -X POST -d "{\"n\": $i}" "$base/items/_doc" >/dev/null
done
curl -fsS -u "$auth" -X POST "$base/items/_refresh" >/dev/null
echo "$auth"
