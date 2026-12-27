#!/usr/bin/env bash
# Creates what the checks read; prints the token of akadmin on its last line. The server
# makes that token at its first start (AUTHENTIK_BOOTSTRAP_TOKEN of compose.yaml).
set -euo pipefail
base=http://127.0.0.1:18114/api/v3
key=pnex-check-token
up() { [ "$(curl -s -o /dev/null -w '%{http_code}' -H "Authorization: Bearer $key" "$base/core/groups/")" = 200 ]; }
for _ in $(seq 1 300); do up && break; sleep 1; done
up || { echo "not ready: $base" >&2; exit 1; }
for i in $(seq 1 7); do
  curl -fsS -H "Authorization: Bearer $key" -H 'Content-Type: application/json' -X POST \
    -d "{\"name\": \"pnex-group-$i\"}" "$base/core/groups/" >/dev/null
done
echo "$key"
