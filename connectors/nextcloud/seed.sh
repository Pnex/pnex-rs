#!/usr/bin/env bash
# Creates what the checks read; prints `admin:app_password` on its last line.
set -euo pipefail
cd "$(dirname "$0")"
base=http://127.0.0.1:18120
auth='admin:pnex-Check-2026!'
ocs=(-H 'OCS-APIRequest: true' -H 'Accept: application/json')
# The first start installs the server; it answers before it is installed.
for _ in $(seq 1 90); do
  curl -fsS "$base/status.php" 2>/dev/null | grep -q '"installed":true' && break
  sleep 5
done
for i in $(seq 1 12); do
  curl -fsS -u "$auth" "${ocs[@]}" -d "userid=pnex$i" -d "password=pnex-Check-2026-$i!" \
    "$base/ocs/v2.php/cloud/users" >/dev/null
done
# The file the write check shares.
echo pnex | curl -fsS -u "$auth" -T - "$base/remote.php/dav/files/admin/check.txt" >/dev/null
# A machine signs in with an app password, never the password of the account.
app=$(curl -fsS -u "$auth" "${ocs[@]}" "$base/ocs/v2.php/core/getapppassword" \
  | sed -n 's/.*"apppassword":"\([^"]*\)".*/\1/p')
[ -n "$app" ] || { echo "no app password from $base" >&2; exit 1; }
echo "admin:$app"
