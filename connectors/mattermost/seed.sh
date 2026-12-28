#!/usr/bin/env bash
# Creates what the checks read; prints the access token of an administrator on its last line.
set -euo pipefail
cd "$(dirname "$0")"
mm() { docker compose exec -T server mmctl --local "$@"; }
for _ in $(seq 1 60); do
  curl -fsS http://127.0.0.1:18121/api/v4/system/ping >/dev/null 2>&1 && break
  sleep 5
done
mm user create --email admin@example.com --username pnexadmin --password 'pnex-Check-2026!' \
  --system-admin >/dev/null
for i in $(seq 1 12); do
  mm user create --email "pnex$i@example.com" --username "pnex$i" --password "pnex-Check-2026-$i!" >/dev/null
done
mm team create --name pnex --display-name PNeX >/dev/null
mm team users add pnex pnexadmin >/dev/null
mm token generate pnexadmin pnex --json | sed -n 's/.*"token": *"\([^"]*\)".*/\1/p'
