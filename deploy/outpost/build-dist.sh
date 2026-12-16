#!/usr/bin/env bash
# Builds the outpost as one static binary per architecture, for any Linux, plus SHA256SUMS.
# The image holds the same binary. Usage: deploy/outpost/build-dist.sh [OUT_DIR] [x86_64|aarch64]...
#
# The PNeX server never hands these out: a broken-in server could give a false binary with a
# matching sum (it-operations.md D1030).
set -euo pipefail

cd "$(dirname "$0")/../.."
out="${1:-target/outpost-dist}"
shift || true
[ $# -gt 0 ] || set -- x86_64 aarch64
. deploy/agent/zig.sh

mkdir -p "$out"
for arch in "$@"; do
  triple="$arch-unknown-linux-musl"
  if command -v rustup >/dev/null 2>&1; then rustup target add "$triple" >/dev/null; fi
  cargo zigbuild --release --locked -p pnex-outpost --target "$triple"
  install -m 0755 "target/$triple/release/pnex-outpost" "$out/pnex-outpost-$arch-linux"
done
(cd "$out" && sha256sum pnex-outpost-*-linux > SHA256SUMS && cat SHA256SUMS)
