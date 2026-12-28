#!/usr/bin/env bash
# Creates what the checks read; prints a personal access token on its last line.
set -euo pipefail
cd "$(dirname "$0")"
site=http://127.0.0.1:18126
for _ in $(seq 1 120); do curl -fs -o /dev/null "$site/health" && break; sleep 5; done
# The first user signs up through the form: that also gives the user its group.
jar=$(mktemp)
csrf=$(curl -fsS -c "$jar" -b "$jar" "$site/register" | grep -o 'name="_token" value="[^"]*"' \
  | head -1 | sed 's/.*value="//; s/"$//')
curl -fsS -o /dev/null -c "$jar" -b "$jar" -X POST "$site/register" --data-urlencode "_token=$csrf" \
  --data-urlencode email=admin@example.com --data-urlencode 'password=pnex-Check-2026!pnex' \
  --data-urlencode 'password_confirmation=pnex-Check-2026!pnex'
rm -f "$jar"
# No command gives a token: the application makes one for the user.
docker compose exec -T server php artisan passport:client --personal --name=pnex --no-interaction >/dev/null
token=$(docker compose exec -T server sh -c 'cd /var/www/html && php -r '\''require "vendor/autoload.php";
  $app = require "bootstrap/app.php"; $app->make(Illuminate\Contracts\Console\Kernel::class)->bootstrap();
  echo "\n", FireflyIII\User::where("email", "admin@example.com")->firstOrFail()->createToken("pnex")->accessToken;'\''' \
  | tail -1)
for i in $(seq 1 12); do
  curl -fsS -o /dev/null -H "Authorization: Bearer $token" -H 'Content-Type: application/json' \
    -H 'Accept: application/json' -X POST "$site/api/v1/accounts" \
    -d "{\"name\": \"PNeX check $i\", \"type\": \"asset\", \"account_role\": \"defaultAsset\"}"
done
echo "$token"
