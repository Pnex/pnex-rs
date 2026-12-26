#!/usr/bin/env bash
# Creates what the checks read; prints the secret of the connector on its last line,
# as `user:token`.
set -euo pipefail
base=http://127.0.0.1:18109
ready() { for _ in $(seq 1 60); do curl -fs -o /dev/null "$1" && return; sleep 1; done; echo "not ready: $1" >&2; exit 1; }
ready "$base/admin/login"
jar=$(mktemp)
trap 'rm -f "$jar"' EXIT
# The admin signs in like a person: an API user is made through a session.
nonce=$(curl -fsS -c "$jar" "$base/admin/login" | grep -o 'name="nonce" value="[^"]*"' | cut -d'"' -f4)
curl -fsS -b "$jar" -c "$jar" -o /dev/null --data-urlencode username=pnex \
  --data-urlencode password=pnex-pnex --data-urlencode "nonce=$nonce" "$base/admin/login"
send() { curl -fsS -b "$jar" -H 'Content-Type: application/json' -X POST -d "$2" "$base/api$1"; }
json() { python3 -c "import json, sys; print(json.load(sys.stdin)['data']['$1'])"; }
list=$(send /lists '{"name": "Demo", "type": "private", "optin": "single"}' | json id)
for i in $(seq 1 7); do
  send /subscribers "{\"email\": \"person$i@example.org\", \"name\": \"Person $i\", \"lists\": [$list]}" >/dev/null
done
token=$(send /users '{"username": "pnex-api", "name": "pnex-api", "type": "api", "status": "enabled", "user_role_id": 1}' | json password)
echo "pnex-api:$token"
