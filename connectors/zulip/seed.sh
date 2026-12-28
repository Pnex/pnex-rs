#!/usr/bin/env bash
# Creates what the checks read; prints `email:api_key` of the owner on its last line.
set -euo pipefail
cd "$(dirname "$0")"
base=http://127.0.0.1:18119
email=admin@example.com
password='pnex-Check-2026!'
# The first start migrates the database and takes minutes.
for _ in $(seq 1 90); do
  docker compose logs server 2>/dev/null | grep -q "zulip_events_user_activity_interval entered RUNNING" && break
  sleep 10
done
# The organization at the root of the host, with its owner.
docker compose exec -T -u zulip server /home/zulip/deployments/current/manage.py create_realm \
  --string-id "" --password "$password" "PNeX check" "$email" "Admin" >/dev/null
# The server answers 500 for a while after the organization is made.
key=
for _ in $(seq 1 60); do
  key=$(curl -fsS -X POST --data-urlencode "username=$email" --data-urlencode "password=$password" \
    "$base/api/v1/fetch_api_key" 2>/dev/null | sed -n 's/.*"api_key":"\([^"]*\)".*/\1/p') || true
  [ -n "$key" ] && break
  sleep 5
done
if [ -z "$key" ]; then
  echo "no API key from $base" >&2
  docker compose exec -T server tail -40 /var/log/zulip/errors.log >&2 || true
  exit 1
fi
for i in $(seq 1 12); do
  curl -fsS -u "$email:$key" --data-urlencode type=stream --data-urlencode 'to="general"' \
    --data-urlencode topic=pnex --data-urlencode "content=pnex check $i" "$base/api/v1/messages" >/dev/null
done
echo "$email:$key"
