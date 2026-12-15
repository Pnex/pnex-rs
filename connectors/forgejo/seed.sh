#!/usr/bin/env bash
# Creates what the checks read; prints the secret of the connector on its last line.
set -euo pipefail
cd "$(dirname "$0")"
api=http://127.0.0.1:18101/api/v1
docker compose exec -T -u git server forgejo admin user create --admin \
  --username pnex --password pnex-pnex --email pnex@example.org --must-change-password=false >&2
send() { curl -fsS -u pnex:pnex-pnex -H 'Content-Type: application/json' -d "$2" "$api$1"; }
send /user/repos '{"name": "demo", "auto_init": true}' >/dev/null
for i in $(seq 1 7); do
  send /repos/pnex/demo/issues "{\"title\": \"Issue $i\"}" >/dev/null
done
# Forgejo wants the word `token` before the key in its header.
printf 'token %s\n' "$(send /users/pnex/tokens '{"name": "pnex", "scopes": ["write:issue", "write:repository", "read:user"]}' |
  python3 -c 'import json, sys; print(json.load(sys.stdin)["sha1"])')"
