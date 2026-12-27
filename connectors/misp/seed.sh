#!/usr/bin/env bash
# Creates what the checks read; prints the API key of the administrator on its last line.
set -euo pipefail
base=http://127.0.0.1:18118
key=pnexcheckpnexcheckpnexcheckpnexcheck0001
h=(-H "Authorization: $key" -H 'Accept: application/json' -H 'Content-Type: application/json')
# The first start creates the database and takes minutes.
for _ in $(seq 1 120); do curl -fs -o /dev/null "${h[@]}" "$base/users/view/me" && break; sleep 5; done
curl -fs -o /dev/null "${h[@]}" "$base/users/view/me" || { echo "not ready: $base" >&2; exit 1; }
for i in $(seq 1 12); do
  curl -fsS "${h[@]}" -X POST -d "{\"info\": \"pnex check $i\", \"distribution\": 0}" "$base/events/add" >/dev/null
done
echo "$key"
