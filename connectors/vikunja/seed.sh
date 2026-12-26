#!/usr/bin/env bash
# Creates what the checks read; prints the secret of the connector on its last line.
set -euo pipefail
api=http://127.0.0.1:18103/api/v1
ready() { for _ in $(seq 1 60); do curl -fs -o /dev/null "$1" && return; sleep 1; done; echo "not ready: $1" >&2; exit 1; }
ready "$api/info"
json() { python3 -c "import json, sys; print(json.load(sys.stdin)['$1'])"; }
send() { curl -fsS ${jwt:+-H "Authorization: Bearer $jwt"} -H 'Content-Type: application/json' -X "$1" -d "$3" "$api$2"; }
send POST /register '{"username": "pnex", "password": "pnex-pnex", "email": "pnex@example.org"}' >/dev/null
jwt=$(send POST /login '{"username": "pnex", "password": "pnex-pnex"}' | json token)
project=$(send PUT /projects '{"title": "Demo"}' | json id)
for i in $(seq 1 7); do send PUT "/projects/$project/tasks" "{\"title\": \"Task $i\"}" >/dev/null; done
send PUT /tokens '{"title": "pnex", "expires_at": "2099-01-01T00:00:00Z", "permissions": {"projects": ["read_all", "read_one"], "tasks": ["read_all", "read_one", "create", "update"]}}' | json token
