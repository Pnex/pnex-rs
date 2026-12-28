#!/usr/bin/env bash
# Creates what the checks read; prints the API key of the administrator on its last line.
set -euo pipefail
cd "$(dirname "$0")"
base=http://127.0.0.1:18122/api/index.php
key=pnexcheckpnexcheck0001
# The first start installs the database: the user table comes last.
for _ in $(seq 1 90); do
  docker compose exec -T database mariadb -udolibarr -pdolibarr dolibarr \
    -e "UPDATE llx_user SET api_key='$key' WHERE login='admin'" >/dev/null 2>&1 \
    && curl -fsS -H "DOLAPIKEY: $key" "$base/status" >/dev/null 2>&1 && break
  sleep 5
done
for i in $(seq 1 12); do
  curl -fsS -H "DOLAPIKEY: $key" -H 'Content-Type: application/json' \
    -d "{\"name\": \"PNeX check $i\", \"client\": 1}" "$base/thirdparties" >/dev/null
done
echo "$key"
