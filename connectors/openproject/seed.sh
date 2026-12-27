#!/usr/bin/env bash
# Creates what the checks read; prints `project:token` on its last line, the project the
# checks write in and an API token of the administrator (basic, user `apikey`).
set -euo pipefail
base=http://127.0.0.1:18113/api/v3
up() { case $(curl -s -o /dev/null -w '%{http_code}' "$base") in 200|401) return 0;; esac; return 1; }
for _ in $(seq 1 600); do up && break; sleep 1; done
up || { echo "not ready: $base" >&2; exit 1; }
# The API gives no way to make the first token: the console of the server does.
key=$(docker compose -f "$(dirname "$0")/compose.yaml" exec -T server bash -lc \
  'cd /app && bundle exec rails runner "puts Token::API.create!(user: User.admin.first).plain_value" 2>/dev/null' | tail -1)
send() { curl -fsS -u "apikey:$key" -H 'Content-Type: application/json' -X POST -d "$2" "$base$1"; }
project=$(send /projects '{"name": "Demo", "identifier": "demo"}' | python3 -c 'import json, sys; print(json.load(sys.stdin)["id"])')
for i in $(seq 1 7); do send "/projects/$project/work_packages" "{\"subject\": \"Item $i\"}" >/dev/null; done
echo "$project:$key"
