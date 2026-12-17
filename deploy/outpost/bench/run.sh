#!/usr/bin/env bash
# run.sh [up|image|test|cnpg|stores|cluster|docker|vm|down] — the two real programs together, on this machine only: pnex-server
# behind the real edge template, and an outpost in a kind cluster of its own next to a
# PostgreSQL replica. Made-up data. Without an argument: up, test, down.
#
# Build first: scripts/guarded.sh cargo build -p pnex-backend --bin pnex-server -p pnex-outpost --bin pnex-outpost
# Needs docker, kind, helm, kubectl, jq, openssl, and the compose PostgreSQL and Valkey.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$here/../../.." && pwd)"
work="${XDG_RUNTIME_DIR:-/tmp}/pnex-outpost-bench"
cluster=pnex-outpost-bench
edge=outpost-bench-edge
db=pnex_outpost_bench
port=5170
secret=bench-edge-secret-0123456789
node="kindest/node:v1.33.1@sha256:050072256b9a903bd914c0b2866828150cb229cea0efe5892e2b644d5dd3b34f"
cnpg=1.31.0
mc_image="cgr.dev/chainguard/minio-client@sha256:22eb4134f7aeea47620be87eb369e39734a19aa4bd7914d58391e70c7b483dd0"
pg_container="${PNEX_BENCH_PG:-pnex-postgres}"
# A kubeconfig of its own: the one of the user may point at a real cluster.
export KUBECONFIG="$work/kubeconfig"

pg() { docker exec -i "$pg_container" psql -qAtX -v ON_ERROR_STOP=1 -U pnex -d "$@"; }
host_ip() { docker network inspect kind -f '{{range .IPAM.Config}}{{.Gateway}}{{"\n"}}{{end}}' | grep -F . | grep -v : | head -1; }
b64() { openssl base64 -A | tr '+/' '-_' | tr -d '='; }

# cert <file> <names>: a key and its certificate, signed by the bench authority.
cert() {
  openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -subj "/CN=$1" \
    -keyout "$work/$1.key" -out "$work/$1.csr" 2>/dev/null
  openssl x509 -req -in "$work/$1.csr" -CA "$work/ca.pem" -CAkey "$work/ca.key" -days 2 \
    -extfile <(printf 'subjectAltName=%s\nbasicConstraints=CA:FALSE\n' "$2") \
    -out "$work/$1.crt" 2>/dev/null
}

down() {
  [ -f "$work/server.pid" ] && kill "$(cat "$work/server.pid")" 2>/dev/null || true
  docker rm -f "$edge" pnex-outpost-bench-outpost-1 >/dev/null 2>&1 || true
  docker volume rm pnex-outpost-bench_identity >/dev/null 2>&1 || true
  kind delete cluster --name "$cluster" 2>/dev/null || true
  sleep 1
  pg postgres -c "DROP DATABASE IF EXISTS $db WITH (FORCE)" || true
  rm -rf "$work"
}

up() {
  [ -d "$work" ] && { echo "already up: run.sh down first" >&2; exit 1; }
  # A server left by an earlier run would answer in place of the one just built.
  ss -ltnH "sport = :$port" | grep -q . && { echo "port $port is taken: stop what listens on it" >&2; exit 1; }
  (umask 077 && mkdir -p "$work")
  kind create cluster --name "$cluster" --image "$node" --wait 120s --config /dev/stdin <<'K'
kind: Cluster
apiVersion: kind.x-k8s.io/v1alpha4
featureGates: { ImageVolume: true }
K
  local host; host="$(host_ip)"

  openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 2 \
    -subj "/CN=outpost bench" -keyout "$work/ca.key" -out "$work/ca.pem" 2>/dev/null
  cert edge "DNS:$edge"
  cert db "DNS:db-ro"

  # The edge: the template of the repository, and the keys of a made-up identity provider.
  mkdir -p "$work/pki/current" "$work/idp/auth/v1/oidc"
  cp "$work/edge.crt" "$work/pki/current/fullchain.pem"
  cp "$work/edge.key" "$work/pki/current/privkey.pem"
  local pem="$repo/crates/pnex-backend/tests/fixtures/jwks_test_key.pem" n
  n="$(openssl rsa -in "$pem" -noout -modulus 2>/dev/null | cut -d= -f2 | xxd -r -p | b64)"
  jq -n --arg n "$n" '{keys: [{kty: "RSA", kid: "test-key-1", alg: "RS256", n: $n, e: "AQAB"}]}' \
    > "$work/idp/auth/v1/oidc/certs"
  echo 'server { listen 8081; root /idp; default_type application/json; }' > "$work/idp.conf"
  chmod -R a+rX "$work/pki" "$work/idp" "$work/idp.conf"
  # Private as a whole, but the container reads these as another user.
  docker create --name "$edge" --network kind \
    -e PNEX_DOMAIN=localhost -e PNEX_DOMAIN_ALIAS=none.invalid -e PNEX_DEVICE_PORT=4443 \
    -e PNEX_EDGE_SECRET="$secret" -e PNEX_BACKEND_UPSTREAM="$host:$port" \
    nginx:1.29-alpine >/dev/null
  docker cp -q "$work/pki" "$edge:/pki"
  docker cp -q "$work/idp" "$edge:/idp"
  docker cp -q "$work/idp.conf" "$edge:/etc/nginx/conf.d/idp.conf"
  docker cp -q "$repo/deploy/edge/nginx/templates" "$edge:/etc/nginx/templates"
  docker start "$edge" >/dev/null
  local idp; idp="http://$(docker inspect "$edge" -f '{{.NetworkSettings.Networks.kind.IPAddress}}'):8081"
  echo "$idp" > "$work/idp.url"

  # The server, on a database of its own. `exec`: the pid kept is its own, so `down` stops it.
  pg postgres -c "CREATE DATABASE $db"
  (cd "$repo/crates/pnex-backend" && LOCO_ENV=test PNEX_TEST_LOG=true PNEX_TEST_PORT=$port \
    TEST_DATABASE_URL="postgres://pnex:pnex@localhost:5432/$db" RAUTHY_URL="$idp" \
    PNEX_FLOW_ENABLED=false PNEX_EDGE_SECRET="$secret" \
    exec nohup "$repo/target/debug/pnex-server" start --binding "$host" > "$work/server.log" 2>&1 &
    echo $! > "$work/server.pid")
  for _ in $(seq 60); do curl -sf -o /dev/null "http://$host:$port/api/v1/meta" && break; sleep 1; done
  curl -s -o /dev/null "http://$host:$port/" || { tail -20 "$work/server.log" >&2; exit 1; }

  # The client's side: database, then the image of the outpost.
  kubectl create secret generic db-admin --from-literal=password="$(openssl rand -hex 16)"
  kubectl create secret tls db-tls --cert="$work/db.crt" --key="$work/db.key"
  local reader; reader="$(openssl rand -hex 16)"
  kubectl create secret generic db-reader --from-literal=password="$reader" --from-file=ca.pem="$work/ca.pem"
  kubectl apply -f "$here/database.yaml"
  kubectl wait --for=condition=Ready pod/db-primary pod/db-replica --timeout=180s
  { cat "$here/../postgres-reader.sql"; echo "ALTER ROLE pnex_reader PASSWORD '$reader';"; } |
    kubectl exec -i db-primary -- psql -q -v ON_ERROR_STOP=1 -U postgres
  image
}

# The outpost as built now, in the cluster.
image() {
  mkdir -p "$work/image" && cp "$repo/target/debug/pnex-outpost" "$work/image/"
  docker build -q -t pnex-outpost:bench -f - "$work/image" >/dev/null <<'D'
FROM cgr.dev/chainguard/glibc-dynamic:latest
COPY pnex-outpost /usr/local/bin/
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/pnex-outpost"]
D
  kind load docker-image pnex-outpost:bench --name "$cluster"
}

# api <method> <path> [json]: a call of the person, straight to the server.
api() {
  curl -s -X "$1" "http://$(host_ip):$port/api/v1$2" -H "Authorization: Bearer $token" \
    -H "X-Org-Id: ${org:-0}" -H 'Content-Type: application/json' ${3:+-d "$3"}
}

# read_it <name> <params>: asks, waits for the end, prints the action.
read_it() {
  local id out
  id="$(api POST "/outposts/$outpost/actions" \
    "{\"name\":\"$1\",\"version\":1,\"params\":$2,\"case_id\":\"$case\"}" | jq -re .id)"
  for _ in $(seq 30); do
    out="$(api GET "/outpost-actions/$id")"
    case "$(jq -r .state <<<"$out")" in queued | claimed) sleep 1 ;; *) break ;; esac
  done
  echo "$out"
}

# is <what> <got> <expected>
is() {
  if [ "$2" = "$3" ]; then echo "ok    $1"; else echo "FAIL  $1: got '$2', expected '$3'"; failed=1; fi
}

# token_of <a|b> <name>: the token of a person of the made-up identity provider.
token_of() {
  local pem="$repo/crates/pnex-backend/tests/fixtures/jwks_test_key.pem" idp unsigned
  idp="$(cat "$work/idp.url")"
  unsigned="$(printf '{"alg":"RS256","typ":"JWT","kid":"test-key-1"}' | b64).$(jq -cn --arg iss "$idp/auth/v1/" --arg id "$1" --arg name "$2" \
    '{sub: "00000000-0000-0000-0000-00000000000\($id)", preferred_username: $name, email: "\($name)@example.com",
      email_verified: true, given_name: $name, family_name: "Martin", iss: $iss,
      aud: ["account", "pnex"], exp: (now + 7200 | floor)}' | b64)"
  echo "$unsigned.$(printf %s "$unsigned" | openssl dgst -sha256 -sign "$pem" | b64)"
}

# Alice, her org, and a case.
login() {
  token="$(token_of a alice)"
  org="$(api GET /user-info | jq -re '.orgs[0].id')"
  case="$(api POST /ontology/objects '{"type_key":"case","title":"Bench","properties":{"status":"open"}}' | jq -re .id)"
}

# install <release> <environment> <policy> <secrets> <labels of the sources> [their ports] [files] [tools]
install() {
  local made net
  made="$(api POST /outposts "{\"environment\":\"$2\"}")"
  outpost="$(jq -re .outpost_id <<<"$made")"
  kubectl create secret generic "$1-code" --from-literal=code="$(jq -re .code <<<"$made")"
  net="$(docker network inspect kind -f '{{range .IPAM.Config}}{{.Subnet}}{{"\n"}}{{end}}' | grep -v : | grep -F . | head -1)"
  helm upgrade --install "$1" "$here/../chart" --set image.repository=pnex-outpost --set image.tag=bench \
    --set image.pullPolicy=Never --set enrolmentSecret="$1-code" --set-json "secrets=$4" --set-json "files=${7:-[]}" \
    --set-json "tools=${8:-[]}" --set resources.limits.memory=384Mi \
    --set-file policy="$here/$3" --set-file serverCa="$work/ca.pem" \
    --set-json "egress=[{\"to\":[{\"ipBlock\":{\"cidr\":\"$net\"}}],\"ports\":[{\"port\":4443},{\"port\":6443}]},{\"to\":[{\"podSelector\":{\"matchLabels\":$5}}],\"ports\":${6:-[{\"port\":5432\}]}}]" >/dev/null
  kubectl rollout status "deploy/$1" --timeout=90s
  kubectl delete secret "$1-code"
}

run_test() {
  failed=0
  local made got
  login
  install outpost bench policy.yaml '[{"name":"db-reader"}]' '{"app":"db","role":"replica"}'

  got="$(read_it licence-by-site '{"site_id":14}')"
  is "an allowed read gives its rows, capped" "$(jq -c '[.state, .row_count, .truncated, (.rows[0] | keys | length)]' <<<"$got")" '["succeeded",3,true,4]'
  is "a number typed in a form is read as one" "$(read_it licence-by-site '{"site_id":"14"}' | jq -r .state)" succeeded
  got="$(api GET "/outposts/$outpost" | jq -c .reads)"
  is "it announces the reads of its policy" "$(jq -r '.[].name' <<<"$got" | sort | xargs)" \
    "$(sed -n 's/^ *name: \([a-z0-9-]*\)$/\1/p' "$here/policy.yaml" | sort | xargs)"
  is "and neither text nor source" "$(grep -cE 'SELECT|db-ro|pnex_reader|site_id = ' <<<"$got" || true)" 0
  got="$(read_it licence-by-site '{"site_id":"14 OR 1=1"}')"
  is "a value never becomes SQL" "$(jq -r .code <<<"$got")" param_invalid
  is "a request out of the policy" "$(read_it drop-everything '{}' | jq -r .code)" not_in_policy
  is "a closed column" "$(read_it hidden-column '{}' | jq -r .code)" denied_by_source
  is "a hidden DELETE" "$(read_it hidden-delete '{}' | jq -r .code)" query_invalid
  is "no row was lost" "$(kubectl exec db-primary -- psql -qAtU postgres -c 'SELECT count(*) FROM licenses')" 50

  # A guarded read: nothing without the approval of someone else (D1336).
  is "a guarded read without its approval" "$(read_it guarded '{}' | jq -r .code)" approval_required
  local alice="$token" asked
  asked="$(api POST "/outposts/$outpost/proposals" \
    "{\"read\":{\"name\":\"guarded\",\"version\":1,\"params\":{},\"case_id\":\"$case\"},\"reason\":\"bench\"}" | jq -re .id)"
  token="$(token_of b bob)"
  org=0 api GET /user-info >/dev/null
  pg "$db" -c "INSERT INTO organization_members (org_id, user_id, role, created_at, updated_at) \
    SELECT $org, id, 'admin', now(), now() FROM users WHERE email = 'bob@example.com'"
  api POST "/proposals/$asked/decision" '{"decision":"accept"}' >/dev/null
  token="$alice"
  for _ in $(seq 15); do
    got="$(api GET "/outpost-actions?case_id=$case" | jq -c "[.results[] | select(.proposal_id == \"$asked\") | .state]")"
    [ "$got" = '["succeeded"]' ] && break || sleep 1
  done
  is "and with it, played once" "$got" '["succeeded"]'

  # Both journals hold the same actions, in the logs of the cluster and in PNeX.
  kubectl logs deploy/outpost | jq -c "select(.hash)" > "$work/journal.jsonl"
  is "the two journals agree" \
    "$(jq -r 'select(.record.event == "action_requested") | .record.action' "$work/journal.jsonl" | sort | md5sum)" \
    "$(pg "$db" -c "SELECT e.id FROM external_calls e JOIN outpost_actions a ON a.id = e.id WHERE a.outpost_id = '$outpost'" | sort | md5sum)"
  is "no row read is in the journal" "$(grep -c '2026-12-31' "$work/journal.jsonl" || true)" 0
  is "the chain of the journal holds" "$(jq -s '[.[:-1], .[1:]] | transpose | all(.[0].hash == .[1].record.prev)' "$work/journal.jsonl")" true

  # What its pod can reach: a pod with its label takes its place.
  # The rules of kind reach a new pod after a few seconds.
  local probe='sleep 8; nc -z -w 3 db-ro 5432 && echo -n "replica "; nc -z -w 3 db-rw 5432 && echo -n "primary "; nc -z -w 3 kube-dns.kube-system 9153 && echo -n other; true'
  is "it reaches the replica only" "$(kubectl run probe --image=postgres:18-alpine --labels=app=outpost --restart=Never --rm -i -q --command -- sh -c "$probe" 2>/dev/null | xargs)" replica

  # A restart needs no code; a cut by PNeX and a cut by the client both hold.
  kubectl rollout restart deploy/outpost >/dev/null && kubectl rollout status deploy/outpost --timeout=120s
  is "it comes back without a code" "$(read_it licence-by-site '{"site_id":11}' | jq -r .state)" succeeded
  kubectl scale deploy/outpost --replicas=0 >/dev/null
  kubectl wait --for=delete pod -l app=outpost --timeout=100s >/dev/null
  got="$(api POST "/outposts/$outpost/actions" "{\"name\":\"licence-by-site\",\"version\":1,\"params\":{\"site_id\":11},\"case_id\":\"$case\"}" | jq -r .id)"
  sleep 6
  is "cut by the client, nothing is taken" "$(api GET "/outpost-actions/$got" | jq -r .state)" queued
  api DELETE "/outposts/$outpost" >/dev/null
  kubectl scale deploy/outpost --replicas=1 >/dev/null && kubectl rollout status deploy/outpost --timeout=90s
  sleep 8
  is "revoked, it is refused" "$(kubectl logs deploy/outpost | jq -r 'select(.record.event == "server_lost") | .record.reason' | head -1)" "actions/claim: 401 Unauthorized"
  # A new declaration and its code: the old identity on the volume gives way.
  made="$(api POST /outposts '{"environment":"bench"}')"
  outpost="$(jq -re .outpost_id <<<"$made")"
  kubectl create secret generic outpost-code --from-literal=code="$(jq -re .code <<<"$made")" >/dev/null
  kubectl rollout restart deploy/outpost >/dev/null && kubectl rollout status deploy/outpost --timeout=120s
  is "a new code replaces a refused identity" "$(read_it licence-by-site '{"site_id":12}' | jq -r .state)" succeeded
  is "and the read stays untaken" "$(api GET "/outpost-actions/$got" | jq -r .state)" queued
  return "$failed"
}

# The account and the replicas an operator already made (D1328). Installs CloudNativePG.
run_cnpg() {
  failed=0
  login
  kubectl apply --server-side -f "https://github.com/cloudnative-pg/cloudnative-pg/releases/download/v$cnpg/cnpg-$cnpg.yaml" >/dev/null
  kubectl -n cnpg-system rollout status deploy/cnpg-controller-manager --timeout=180s
  kubectl apply -f "$here/cnpg-cluster.yaml"
  kubectl wait --for=condition=Ready cluster/demo --timeout=400s
  # `demo-ca` also holds the private key of the authority: only its certificate is mounted.
  # The primary is open here on purpose: the outpost itself must refuse it.
  install cnpg bench-cnpg cnpg-policy.yaml \
    '[{"name":"demo-app","keys":["username","password"]},{"name":"demo-superuser","keys":["username","password"]},{"name":"demo-ca","keys":["ca.crt"]}]' \
    '{"cnpg.io/cluster":"demo"}'
  is "the account of the operator reads a replica" "$(read_it parts '{}' | jq -c '[.state, .row_count]')" '["succeeded",5]'
  is "a superuser is refused" "$(read_it parts-superuser '{}' | jq -r .code)" role_is_superuser
  is "a primary is refused" "$(read_it parts-primary '{}' | jq -r .code)" target_is_primary
  api DELETE "/outposts/$outpost" >/dev/null
  return "$failed"
}

# seed <store> <port>: three backups and a key that may only list and read them.
seed() {
  local forward root url
  root="$(kubectl get secret store-root -o jsonpath='{.data.password}' | base64 -d)"
  url="https://benchroot:$root@localhost:$2"
  kubectl port-forward "svc/$1" "$2:9000" >/dev/null & forward=$!
  trap "kill $forward" EXIT
  sleep 3
  mc() { docker run --rm ${stdin:-} --network host -e MC_HOST_s="$url" "$mc_image" --insecure "$@"; }
  mc mb s/backups >/dev/null
  for day in 2026-12-14 2026-12-15 2026-12-16; do
    head -c 2048 /dev/zero | stdin=-i mc pipe "s/backups/main-db/$day/base.tar" >/dev/null
    sleep 1
  done
  echo private | stdin=-i mc pipe s/backups/other/notes.txt >/dev/null
  mc mb s/closed >/dev/null
  stdin=-i mc admin policy create s list-backups /dev/stdin >/dev/null <<'J'
{"Version":"2012-10-17","Statement":[
 {"Effect":"Allow","Action":["s3:ListBucket"],"Resource":["arn:aws:s3:::backups"]},
 {"Effect":"Allow","Action":["s3:GetObject"],"Resource":["arn:aws:s3:::backups/*"]}]}
J
  mc admin user add s pnexreader "$reader" >/dev/null
  mc admin policy attach s list-backups --user pnexreader >/dev/null
  # What `rclone crypt` writes: names and contents that only the password opens.
  [ "$1" != minio ] || echo "a made-up dump" | docker run --rm -i --network host $(printf -- '-e %s ' \
    RCLONE_CONFIG_STORE_TYPE=s3 RCLONE_CONFIG_STORE_PROVIDER=Minio "RCLONE_CONFIG_STORE_ENDPOINT=https://localhost:$2" \
    RCLONE_CONFIG_STORE_ACCESS_KEY_ID=benchroot "RCLONE_CONFIG_STORE_SECRET_ACCESS_KEY=$root" RCLONE_S3_NO_CHECK_BUCKET=true \
    RCLONE_CONFIG_BACKUP_TYPE=crypt RCLONE_CONFIG_BACKUP_REMOTE=store:backups/encrypted "RCLONE_CONFIG_BACKUP_PASSWORD=$crypt") \
    pnex-images/rclone:dev --no-check-certificate rcat backup:2026-12-16/dump.sql
  unset -f mc
  kill "$forward"; trap - EXIT
}

# Object stores and a cache: MinIO, RustFS, Valkey with its replica, all with TLS.
run_stores() {
  failed=0
  local reader store got crypt name; reader="$(openssl rand -hex 16)"
  # The images of tools (D1344), from the repository next to this one.
  for name in rclone jq; do
    docker build -q -t "pnex-images/$name:dev" "${PNEX_IMAGES:-$repo/../pnex-images}/tools/$name" >/dev/null
    kind load docker-image "pnex-images/$name:dev" --name "$cluster"
  done
  crypt="$(docker run --rm pnex-images/rclone:dev obscure "$(openssl rand -hex 16)" 2>/dev/null)"
  login
  cert stores "DNS:minio,DNS:rustfs,DNS:valkey-rw,DNS:valkey-ro"
  kubectl create secret generic store-tls --from-file=public.crt="$work/stores.crt" \
    --from-file=private.key="$work/stores.key" --from-file=ca.pem="$work/ca.pem"
  kubectl create secret generic store-root --from-literal=password="$(openssl rand -hex 16)"
  kubectl create secret generic store-reader --from-literal=access_key=pnexreader \
    --from-literal=secret_key="$reader" --from-literal=crypt="$crypt" --from-file=ca.pem="$work/ca.pem"
  kubectl create configmap settings --from-literal=app.json='{"mode":"demo","port":8080}'
  kubectl apply -f "$here/stores.yaml"
  kubectl wait --for=condition=Ready pod -l app=store --timeout=240s
  kubectl exec valkey-rw -- sh -c 'REDISCLI_AUTH=$ROOT valkey-cli --tls --cacert /tls/ca.pem --sni valkey-rw -h valkey-rw rpush jobs a b c' >/dev/null
  seed minio 19001
  seed rustfs 19002
  install stores bench-stores stores-policy.yaml '[{"name":"store-reader"}]' '{"app":"store"}' '[{"port":9000},{"port":6379}]' \
    '[{"name":"settings","configMap":"settings"}]' \
    '[{"name":"rclone","image":"docker.io/pnex-images/rclone:dev"},{"name":"jq","image":"docker.io/pnex-images/jq:dev"}]'

  for store in minio rustfs; do
    got="$(read_it "$store-backups" '{"folder":"main-db"}')"
    is "$store: the newest backup first" "$(jq -c '[.state, .row_count, .rows[0].key, .rows[0].size]' <<<"$got")" '["succeeded",3,"main-db/2026-12-16/base.tar",2048]'
    is "$store: one object" "$(read_it "$store-backup" '{"day":"2026-12-15"}' | jq -c '[.state, .rows[0].size]')" '["succeeded",2048]'
    is "$store: an absent object is an answer" "$(read_it "$store-backup" '{"day":"2026-12-01"}' | jq -c '[.state, .row_count]')" '["succeeded",0]'
    is "$store: no way out of the folder" "$(read_it "$store-backups" '{"folder":"../closed"}' | jq -r .code)" param_invalid
    is "$store: a closed bucket" "$(read_it "$store-closed" '{}' | jq -r .code)" denied_by_source
  done
  # Two programs, with nothing about either in the outpost.
  is "rclone: what an encrypted backup holds" "$(read_it encrypted-backups '{"day":"2026-12-16"}' | jq -c '[.state, .rows[0].Path, .rows[0].Size]')" '["succeeded","dump.sql",15]'
  is "rclone: a value never becomes an option" "$(read_it encrypted-backups '{"day":"--config=x"}' | jq -r .code)" param_invalid
  is "rclone: a port that is not its own" "$(read_it other-port '{}' | jq -r .code)" tool_failed
  got="$(read_it own-secret '{}' | jq -r '.rows[0].output')"
  is "jq: a secret it prints is masked, and nothing else is given" "$(jq -c '[.GIVEN, length]' <<<"$got")" '["***",1]'
  is "rclone: it writes nothing" "$(read_it writes '{}' | jq -r '.rows[0].errors' | grep -oiE 'permission denied|read-only file system' | sort -u)" "read-only file system"
  is "jq: one field of a file" "$(read_it settings-mode '{}' | jq -c '[.state, .rows[0].output]')" '["succeeded","\"demo\"\n"]'
  is "jq: the identity of the outpost" "$(read_it identity '{}' | jq -c '[.state, .rows[0].exit_code, .rows[0].output]')" '["succeeded",2,""]'
  is "jq: another program than the declared one" "$(read_it changed '{}' | jq -r .code)" tool_changed
  is "valkey: its memory" "$(read_it cache-memory '{}' | jq -c '[.state, (.rows[0] | has("used_memory"))]')" '["succeeded",true]'
  is "valkey: the length of a queue" "$(read_it cache-queue '{"name":"jobs"}' | jq -c '[.state, .rows[0].value]')" '["succeeded",3]'
  is "valkey: a value stays one word" "$(read_it cache-queue '{"name":"jobs FLUSHALL"}' | jq -c '[.state, .rows[0].value]')" '["succeeded",0]'
  got="$(read_it cache-slow '{}')"
  is "valkey: slow commands without their arguments" "$(jq -c '[.state, (.row_count > 0), ([.rows[] | keys] | flatten | unique)]' <<<"$got")" '["succeeded",true,["at","command","id","micros"]]'
  is "valkey: closed by its account" "$(read_it cache-size '{}' | jq -r .code)" denied_by_source
  is "valkey: a primary is refused" "$(read_it cache-primary '{}' | jq -r .code)" target_is_primary
  api DELETE "/outposts/$outpost" >/dev/null
  return "$failed"
}

# The cluster the outpost runs in: what crashed, why, and probes in a pod (D1330).
run_cluster() {
  failed=0
  local got rule=pnex-outpost.default.cluster as=--as=system:serviceaccount:default:cluster
  login
  kubectl apply -f "$here/cluster.yaml"
  kubectl -n shop wait --for=condition=Ready pod/api --timeout=120s
  kubectl -n pay wait --for=condition=Ready pod/pay --timeout=120s
  kubectl wait --for=condition=Ready pod/web --timeout=120s
  # Each has to die and come back once.
  kubectl -n shop wait --for=jsonpath='{.status.containerStatuses[0].lastState.terminated.exitCode}' pod/worker pod/hungry --timeout=120s
  install cluster bench-cluster cluster-policy.yaml '[]' '{"app":"web"}' '[{"port":80}]' '[{"name":"web-config","configMap":"web"}]'
  sleep 10 # the admission rule reaches the API server after a few seconds

  got="$(read_it pods '{}')"
  is "a program out of memory" "$(jq -c '.rows[] | select(.name == "hungry") | .containers[0] | [.last_reason, .resources.limits.memory]' <<<"$got")" '["OOMKilled","24Mi"]'
  is "a program that stopped with an error" "$(jq -c '.rows[] | select(.name == "worker") | .containers[0].last_exit_code' <<<"$got")" 3
  is "no environment variable leaves" "$(grep -c made-up-private <<<"$got" || true)" 0
  # Between two restarts the node can already have dropped the dead container.
  for _ in 1 2 3; do
    got="$(read_it last-words '{"app":"worker"}' | jq -r '.rows[0].line')"
    [ "$got" = null ] || break
    sleep 10
  done
  is "what it said before it died" "$got" "cannot reach the queue"
  is "a value names one label only" "$(read_it last-words '{"app":"worker,app!=x"}' | jq -r .code)" param_invalid
  is "the events of the namespace" "$(read_it events '{}' | jq -c '[.rows[].reason] | index("BackOff") != null')" true
  is "a job on a schedule" "$(read_it schedules '{}' | jq -c '.rows[0] | [.name, .schedule, .last_succeeded_at]')" '["nightly","0 2 * * *",null]'

  got="$(read_it config-hash '{}')"
  is "a probe and its dated result" "$(jq -r '.rows[0] | [.exit_code, (.at | length > 20), (.output | split(" ")[0])] | @csv' <<<"$got")" "0,true,\"$(printf 'mode: demo\n' | sha256sum | cut -d' ' -f1)\""
  is "a probe that fails gives its exit code" "$(read_it missing-file '{}' | jq -c '[.state, .rows[0].exit_code]')" '["succeeded",1]'
  is "a missing program" "$(read_it missing-program '{}' | jq -r .code)" command_not_started

  # From the outside, with no tool in the image of the service.
  got="$(read_it health '{}')"
  is "a service answers, with its declared fields" "$(jq -c '.rows[0] | [.status, .fields]' <<<"$got")" '[200,{"status":"degraded","version":"1.2"}]'
  is "a broken page" "$(read_it broken-page '{}' | jq -c '.rows[0].status')" 503
  is "a certificate and its last days" "$(read_it certificate '{}' | jq -c '.rows[0] | [.failed_at, .certificate.days_left, .certificate.names[0]]')" '[null,1,"outpost-bench-edge"]'
  is "a certificate of an unknown authority" "$(read_it certificate-public '{}' | jq -c '.rows[0] | [.failed_at, .error]')" '["tls","unknown_authority"]'
  is "a name that does not exist" "$(read_it absent-name '{}' | jq -r '.rows[0].failed_at')" name
  is "the fingerprint of a file" "$(read_it web-config '{}' | jq -r '.rows[0].sha256')" "$(kubectl get configmap web -o json | jq -j '.data["default.conf"]' | sha256sum | cut -d' ' -f1)"
  is "an absent file is an answer" "$(read_it web-absent '{}' | jq -c '[.state, .row_count]')" '["succeeded",0]'

  # exec <namespace/pod> <query>: straight to the API with the rights of the outpost. A command
  # the rule accepts stops one step later, as this call is no WebSocket.
  exec_as() {
    kubectl create "$as" --raw "/api/v1/namespaces/${1%/*}/pods/${1#*/}/exec?stdout=true&$2" -f /dev/null 2>&1 |
      grep -oE 'not a command this outpost declares|Upgrade request required' | tail -1
  }
  local no="not a command this outpost declares" hash="command=/usr/bin/sha256sum&command=/etc/app/config.yaml"
  is "the cluster accepts a declared command" "$(exec_as shop/api "$hash")" "Upgrade request required"
  is "the cluster refuses another command" "$(exec_as shop/api 'command=cat&command=/etc/passwd')" "$no"
  is "the cluster refuses it with an input" "$(exec_as shop/api "$hash&stdin=true")" "$no"
  is "the cluster refuses it in another namespace" "$(exec_as pay/pay "$hash&container=pay")" "$no"
  is "the cluster refuses it in another container" "$(exec_as pay/pay 'command=/bin/df&command=/&container=proxy')" "$no"
  is "a probe in a named container" "$(read_it pay-disk '{}' | jq -c '.rows[0].exit_code')" 0
  is "no Secret, no writing" "$(for what in "get secrets" "list secrets" "list configmaps" "delete pods" "create pods"; do kubectl -n shop auth can-i $what "$as" 2>/dev/null; done | sort -u)" no
  is "nothing in another namespace" "$(kubectl auth can-i list pods "$as" 2>/dev/null)" no
  kubectl delete validatingadmissionpolicybinding "$rule" >/dev/null; sleep 10
  is "without the rule, no command" "$(read_it config-hash '{}' | jq -r .code)" exec_not_locked
  api DELETE "/outposts/$outpost" >/dev/null
  return "$failed"
}

# declare_one <environment>: sets `outpost` and `code`.
declare_one() {
  local made; made="$(api POST /outposts "{\"environment\":\"$1\"}")"
  outpost="$(jq -re .outpost_id <<<"$made")"
  code="$(jq -re .code <<<"$made")"
}

# host_policy <environment> <folder>: the policy of an outpost outside Kubernetes.
host_policy() { sed -e "s|@environment@|$1|" -e "s|@folder@|$2|" "$here/host-policy.yaml"; }

# The same reads, outside Kubernetes.
host_reads() {
  is "$1: the fingerprint of a file" "$(read_it app-config '{}' | jq -r '.rows[0].sha256')" "$(printf 'mode: demo\n' | sha256sum | cut -d' ' -f1)"
  is "$1: a link out of the folder" "$(read_it app-link '{}' | jq -r .code)" denied_by_source
  is "$1: a certificate" "$(read_it certificate '{}' | jq -c '.rows[0] | [.failed_at, .certificate.days_left]')" '[null,1]'
}

# The image as it ships and compose.yaml. Build it first:
#   docker build -f deploy/docker/Dockerfile --target outpost -t pnex-outpost:ship .
run_docker() {
  failed=0
  local dir="$work/compose" outpost code
  login
  declare_one bench-docker
  mkdir -p "$dir/secrets" "$dir/app"
  printf 'mode: demo\n' > "$dir/app/config.yaml"
  ln -s /etc/pnex-outpost/policy.yaml "$dir/app/link"
  host_policy bench-docker /mnt/app > "$dir/policy.yaml"
  cp "$work/ca.pem" "$dir/server-ca.pem"
  cp "$here/../compose.yaml" "$dir/compose.yaml"
  chmod -R a+rX "$dir"
  cat > "$dir/compose.override.yaml" <<'Y'
services:
  outpost:
    volumes: ["./app:/mnt/app:ro"]
networks:
  default: { name: kind, external: true }
Y
  # The private folder of the bench is closed to the user of the container, not to Docker.
  compose() { PNEX_OUTPOST_IMAGE=pnex-outpost:ship docker compose -p pnex-outpost-bench --project-directory "$dir" "$@"; }
  PNEX_OUTPOST_CODE="$code" compose up -d --quiet-pull
  host_reads docker
  compose up -d # without the code
  is "docker: it comes back without the code" "$(read_it app-config '{}' | jq -r .state)" succeeded
  is "docker: the code is gone" "$(compose exec -T outpost /usr/local/bin/pnex-outpost check /etc/pnex-outpost/policy.yaml 2>&1 | grep -c valid; docker inspect "$(compose ps -q outpost)" -f '{{json .Config.Env}}' | grep -c "$code" || true)" $'1\n0'
  compose down -v
  api DELETE "/outposts/$outpost" >/dev/null
  return "$failed"
}

# The static binary and the systemd unit, on a Debian: the node of kind is one. Build first:
#   scripts/guarded.sh deploy/outpost/build-dist.sh target/outpost-dist x86_64
run_vm() {
  failed=0
  local outpost code vm="$cluster-control-plane" dir="$work/vm"
  login
  declare_one bench-vm
  mkdir -p "$dir"
  host_policy bench-vm /srv/app > "$dir/policy.yaml"
  cp "$work/ca.pem" "$dir/server-ca.pem"
  echo "PNEX_OUTPOST_CODE=$code" > "$dir/code.env"
  cp "$repo/target/outpost-dist/pnex-outpost-x86_64-linux" "$dir/pnex-outpost"
  cp "$here/../pnex-outpost.service" "$dir/"
  docker cp -q "$dir" "$vm:/root/outpost"
  docker exec -i "$vm" sh -eu <<'S'
cd /root/outpost
useradd --system --no-create-home --shell /usr/sbin/nologin pnex-outpost
install -m 755 pnex-outpost /usr/local/bin/pnex-outpost
install -d -m 755 /etc/pnex-outpost /srv/app && install -d -m 700 /etc/pnex-outpost/secrets
install -m 644 policy.yaml server-ca.pem /etc/pnex-outpost/
install -m 600 code.env /etc/pnex-outpost/code.env
echo made-up-private > /etc/pnex-outpost/secrets/reader
printf 'mode: demo\n' > /srv/app/config.yaml
ln -s /etc/shadow /srv/app/link
install -m 644 pnex-outpost.service /etc/systemd/system/
systemctl daemon-reload && systemctl enable --now pnex-outpost 2>/dev/null
S
  host_reads vm
  on() { docker exec "$vm" "$@"; }
  on rm /etc/pnex-outpost/code.env
  on systemctl restart pnex-outpost
  is "vm: it comes back without the code" "$(read_it app-config '{}' | jq -r .state)" succeeded
  is "vm: not root" "$(on sh -c 'ps -o user= -p $(systemctl show -p MainPID --value pnex-outpost)' | grep -c root || true)" 0
  is "vm: its secrets are its own" "$(on sh -c 'cat /proc/$(systemctl show -p MainPID --value pnex-outpost)/root/run/credentials/pnex-outpost.service/secrets_reader')" made-up-private
  is "vm: its journal" "$(on journalctl -u pnex-outpost -o cat | jq -rR 'fromjson? | select(.record.event == "enrolled") | .record.event')" enrolled
  is "vm: the exposure systemd sees" "$(on systemd-analyze security --no-pager pnex-outpost | grep -oE 'OK|MEDIUM|EXPOSED|UNSAFE' | tail -1)" OK
  on systemctl disable --now pnex-outpost 2>/dev/null
  api DELETE "/outposts/$outpost" >/dev/null
  return "$failed"
}

case "${1:-all}" in
  up) up ;;
  image) image ;;
  test) run_test ;;
  cnpg) run_cnpg ;;
  stores) run_stores ;;
  cluster) run_cluster ;;
  docker) run_docker ;;
  vm) run_vm ;;
  down) down ;;
  all) trap down EXIT; up; run_test ;;
  *) echo "usage: run.sh [up|image|test|cnpg|stores|cluster|docker|vm|down]" >&2; exit 64 ;;
esac
