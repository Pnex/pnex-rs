#!/usr/bin/env bash
# Creates what the checks read; prints an API key of the administrator on its last line.
set -euo pipefail
cd "$(dirname "$0")"
base=http://127.0.0.1:18123
# The first start installs the modules and takes minutes.
for _ in $(seq 1 90); do
  [ "$(curl -s -o /dev/null -w '%{http_code}' "$base/web/login")" = 200 ] && break
  sleep 10
done
key=$(docker compose exec -T server sh -c 'odoo shell -d pnex --db_host database --db_user odoo \
  --db_password odoo --no-http 2>/dev/null' <<'PY' | sed -n 's/^KEY=//p'
import datetime
users = env["res.users.apikeys"].with_user(env.ref("base.user_admin"))
key = users._generate(None, "pnex", datetime.datetime.now() + datetime.timedelta(days=30))
env.cr.commit()
print("KEY=" + key)
PY
)
[ -n "$key" ] || { echo "no API key from the Odoo shell" >&2; exit 1; }
names=$(for i in $(seq 1 12); do printf '{"name": "PNeX check %s"},' "$i"; done)
curl -fsS -H "Authorization: bearer $key" -H 'Content-Type: application/json' \
  -d "{\"vals_list\": [${names%,}]}" "$base/json/2/res.partner/create" >/dev/null
echo "$key"
