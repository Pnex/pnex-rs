#!/usr/bin/env bash
# Creates what the checks read; prints the API key of an administrator on its last line.
set -euo pipefail
base=http://127.0.0.1:18111
for _ in $(seq 1 240); do curl -fs -o /dev/null "$base/api/health" && break; sleep 1; done
curl -fs -o /dev/null "$base/api/health" || { echo "not ready: $base" >&2; exit 1; }
field() { python3 -c "import json, sys; print(json.load(sys.stdin)[\"$1\"])"; }
token=$(curl -fsS "$base/api/session/properties" | field setup-token)
session=$(curl -fsS -H 'Content-Type: application/json' -X POST "$base/api/setup" -d "{\"token\": \"$token\",
  \"user\": {\"email\": \"admin@example.org\", \"password\": \"pnex-Check-2026\", \"first_name\": \"Admin\", \"last_name\": \"Pnex\"},
  \"prefs\": {\"site_name\": \"pnex\"}}" | field id)
send() { curl -fsS -H "X-Metabase-Session: $session" -H 'Content-Type: application/json' -X POST -d "$2" "$base/api$1"; }
for i in $(seq 1 7); do
  send /user "{\"email\": \"user$i@example.org\", \"first_name\": \"User\", \"last_name\": \"$i\"}" >/dev/null
done
admins=$(curl -fsS -H "X-Metabase-Session: $session" "$base/api/permissions/group" | python3 -c 'import json, sys; print(next(g["id"] for g in json.load(sys.stdin) if g["name"] == "Administrators"))')
send /api-key "{\"name\": \"pnex\", \"group_id\": $admins}" | field unmasked_key
