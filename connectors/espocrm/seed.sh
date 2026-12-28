#!/usr/bin/env bash
# Creates what the checks read; prints the key of an API user on its last line.
set -euo pipefail
base=http://127.0.0.1:18125/api/v1
admin=(-fsS -u admin:pnex-Check-2026 -H 'Content-Type: application/json')
# The first start installs the database before it signs anyone in.
for _ in $(seq 1 120); do curl "${admin[@]}" -o /dev/null "$base/App/user" 2>/dev/null && break; sleep 5; done
# A machine signs in as an API user, whose role says what it may touch.
role=$(curl "${admin[@]}" -X POST "$base/Role" -d '{"name": "PNeX check", "data": {"Account":
  {"create": "yes", "read": "all", "edit": "all", "delete": "all"}}, "fieldData": {}}' | jq -r .id)
key=$(curl "${admin[@]}" -X POST "$base/User" -d "{\"userName\": \"pnex-check\", \"type\": \"api\",
  \"authMethod\": \"ApiKey\", \"rolesIds\": [\"$role\"]}" | jq -r .apiKey)
for i in $(seq 1 12); do
  curl -fsS -o /dev/null -H "X-Api-Key: $key" -H 'Content-Type: application/json' \
    -X POST "$base/Account" -d "{\"name\": \"PNeX check $i\"}"
done
echo "$key"
