#!/usr/bin/env bash
# Creates what the checks read; prints the secret of the connector on its last line.
set -euo pipefail
api=http://127.0.0.1:18102/api
send() { curl -fsS -u admin:pnex-pnex -H 'Content-Type: application/json' -d "$2" "$api$1"; }
for i in $(seq 1 7); do send /teams "{\"name\": \"Team $i\"}" >/dev/null; done
# The pack sends its secret as the whole Authorization header.
echo "Basic $(printf admin:pnex-pnex | base64)"
