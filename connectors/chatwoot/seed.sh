#!/usr/bin/env bash
# Creates what the checks read; prints `account:token` on its last line, the account and
# the API token of its administrator. Contacts come 15 a page: 20 give two pages.
set -euo pipefail
base=http://127.0.0.1:18115/api
for _ in $(seq 1 400); do curl -fs -o /dev/null "$base" && break; sleep 1; done
curl -fs -o /dev/null "$base" || { echo "not ready: $base" >&2; exit 1; }
# Signup is off: the console of the server makes the account and its first person.
secret=$(docker compose -f "$(dirname "$0")/compose.yaml" exec -T server bundle exec rails runner '
a = Account.create!(name: "Demo")
u = User.new(name: "Admin", email: "admin@example.org", password: "pnex-Check-2026!", password_confirmation: "pnex-Check-2026!")
u.skip_confirmation!
u.save!
AccountUser.create!(account: a, user: u, role: :administrator)
puts "#{a.id}:#{u.access_token.token}"' 2>/dev/null | tail -1)
account=${secret%%:*}
for i in $(seq 1 20); do
  curl -fsS -H "Authorization: Bearer ${secret#*:}" -H 'Content-Type: application/json' -X POST \
    -d "{\"name\": \"Contact $i\", \"email\": \"contact$i@example.org\"}" "$base/v1/accounts/$account/contacts" >/dev/null
done
echo "$secret"
