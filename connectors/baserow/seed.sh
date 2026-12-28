#!/usr/bin/env bash
# Creates what the checks read; prints `table:key` on its last line, the table the checks
# read and a database token.
set -euo pipefail
base=http://127.0.0.1:18112/api
for _ in $(seq 1 300); do curl -fs -o /dev/null "$base/_health/" && break; sleep 1; done
curl -fs -o /dev/null "$base/_health/" || { echo "not ready: $base" >&2; exit 1; }
field() { python3 -c "import json, sys; print(json.load(sys.stdin)[\"$1\"])"; }
jwt=$(curl -fsS -H 'Content-Type: application/json' -X POST "$base/user/" \
  -d '{"name": "Admin", "email": "admin@example.org", "password": "pnex-Check-2026", "authenticate": true}' | field access_token)
send() { curl -fsS -H "Authorization: JWT $jwt" -H 'Content-Type: application/json' -X POST -d "$2" "$base$1"; }
ws=$(send /workspaces/ '{"name": "Demo"}' | field id)
db=$(send "/applications/workspace/$ws/" '{"type": "database", "name": "Demo"}' | field id)
rows=$(python3 -c 'import json; print(json.dumps({"name": "Items", "first_row_header": True, "data": [["Name"]] + [[f"Item {i}"] for i in range(1, 8)]}))')
table=$(send "/database/tables/database/$db/" "$rows" | field id)
key=$(send /database/tokens/ "{\"name\": \"pnex\", \"workspace\": $ws}" | field key)
# The health check answers before the rows do on a loaded runner: wait for the first read.
for _ in $(seq 1 60); do
  curl -fs -o /dev/null -H "Authorization: Token $key" "$base/database/rows/table/$table/?user_field_names=true" && break
  sleep 2
done
echo "$table:$key"
