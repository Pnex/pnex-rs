#!/usr/bin/env bash
# Creates what the checks read; prints the API token of the company on its last line.
set -euo pipefail
cd "$(dirname "$0")"
base=http://127.0.0.1:18124/api/v1
ajax=(-H 'X-Requested-With: XMLHttpRequest' -H 'Content-Type: application/json')
# The first start migrates the database and makes the account.
for _ in $(seq 1 120); do
  docker compose logs app 2>/dev/null | grep -q "Starting supervisord" && break
  sleep 10
done
# The web server answers 502 until PHP serves.
token=
for _ in $(seq 1 30); do
  token=$(curl -fsS "${ajax[@]}" -d '{"email": "admin@example.com", "password": "pnex-Check-2026!"}' \
    "$base/login" 2>/dev/null | jq -r '.data[0].token.token // empty') && [ -n "$token" ] && break
  sleep 10
done
[ -n "$token" ] || { echo "no API token from $base" >&2; exit 1; }
for i in $(seq 1 12); do
  curl -fsS "${ajax[@]}" -H "X-API-TOKEN: $token" -d "{\"name\": \"PNeX check $i\"}" \
    "$base/clients" >/dev/null
done
echo "$token"
