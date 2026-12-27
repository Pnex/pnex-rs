#!/usr/bin/env bash
# Creates what the checks read; prints `document:key` on its last line, the document id
# the checks read and the secret of the connector.
set -euo pipefail
base=http://127.0.0.1:18110
ready() { for _ in $(seq 1 90); do curl -fs -o /dev/null "$1" && return; sleep 1; done; echo "not ready: $1" >&2; exit 1; }
ready "$base/status"
jar=$(mktemp)
trap 'rm -f "$jar"' EXIT
# Without a login system, the default user signs in by opening /login.
curl -fsS -c "$jar" -b "$jar" -L -o /dev/null "$base/login"
key=$(curl -fsS -b "$jar" -X POST -H 'X-Requested-With: XMLHttpRequest' "$base/api/profile/apiKey")
send() { curl -fsS -H "Authorization: Bearer $key" -H 'Content-Type: application/json' -X POST -d "$2" "$base/api$1"; }
ws=$(curl -fsS -H "Authorization: Bearer $key" "$base/api/orgs/current/workspaces" | python3 -c 'import json, sys; print(json.load(sys.stdin)[0]["id"])')
doc=$(send "/workspaces/$ws/docs" '{"name": "Demo"}' | tr -d '"')
send "/docs/$doc/tables" '{"tables": [{"id": "Items", "columns": [{"id": "Name"}]}]}' >/dev/null
send "/docs/$doc/tables/Items/records" "$(python3 -c 'import json; print(json.dumps({"records": [{"fields": {"Name": f"Item {i}"}} for i in range(1, 8)]}))')" >/dev/null
echo "$doc:$key"
