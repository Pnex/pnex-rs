#!/usr/bin/env bash
# Tags the multi-arch images pushed by digest, signs them and checks the signature.
# Called by .github/workflows/images.yml: digests/<image>-<arch> hold the digests.
# With COSIGN_PRIVATE_KEY the key signs, else GitHub vouches for the workflow.
#
# Usage: publish-images.sh TAG [TAG]...
set -euo pipefail

: "${REGISTRY:?}"
if [ -n "${COSIGN_PRIVATE_KEY:-}" ]; then
  sign=(--key env://COSIGN_PRIVATE_KEY)
  verify=(--key deploy/outpost/cosign.pub)
else
  sign=()
  verify=(--certificate-identity "https://github.com/$GITHUB_WORKFLOW_REF"
    --certificate-oidc-issuer https://token.actions.githubusercontent.com)
fi

echo "### Published and signed (linux/amd64 + linux/arm64)" >> "$GITHUB_STEP_SUMMARY"
for image in pnex-server-rs pnex-builder-rs pnex-pipeline-worker-rs pnex-runner-rs pnex-outpost-rs pnex-station-relay-rs pnex-sandbox-init pnex-image-builder; do
  args=() names=()
  for tag in "$@"; do
    # The sandbox images never get `latest`: the server pins them.
    case "$image:$tag" in pnex-sandbox-init:latest | pnex-image-builder:latest) continue ;; esac
    args+=(-t "$REGISTRY/$image:$tag")
    names+=("$tag")
  done
  docker buildx imagetools create "${args[@]}" \
    "$REGISTRY/$image@$(cat "digests/$image-amd64")" \
    "$REGISTRY/$image@$(cat "digests/$image-arm64")"
  digest=$(docker buildx imagetools inspect "$REGISTRY/$image:${names[0]}" --format '{{.Manifest.Digest}}')
  cosign sign --yes --recursive "${sign[@]}" "$REGISTRY/$image@$digest"
  cosign verify "${verify[@]}" "$REGISTRY/$image@$digest" > /dev/null
  echo "- \`$REGISTRY/$image@$digest\`: ${names[*]}" >> "$GITHUB_STEP_SUMMARY"
done
