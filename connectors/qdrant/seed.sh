#!/usr/bin/env bash
# Creates what the checks read; prints the secret of the connector on its last line.
set -euo pipefail
api=http://127.0.0.1:18105
ready() { for _ in $(seq 1 60); do curl -fs -o /dev/null "$1" && return; sleep 1; done; echo "not ready: $1" >&2; exit 1; }
ready "$api/healthz"
put() { curl -fsS -X PUT -H 'api-key: pnex-pnex' -H 'Content-Type: application/json' -d "$2" "$api$1" >/dev/null; }
put /collections/demo '{"vectors": {"size": 2, "distance": "Dot"}}'
put '/collections/demo/points?wait=true' "$(python3 -c 'import json; print(json.dumps({"points": [{"id": i, "vector": [i, 1], "payload": {"n": i}} for i in range(1, 8)]}))')"
echo pnex-pnex
