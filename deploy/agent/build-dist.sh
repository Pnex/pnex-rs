#!/usr/bin/env bash
# Builds the pnex-agent distribution served by pnex-server at
# /api/v1/agent/download/{target} (D95):
#   Linux x86_64 / aarch64 — static musl (any distro)
#   Windows x86_64                 — mingw
# plus SHA256SUMS. Usage: deploy/agent/build-dist.sh [OUT_DIR]
#
# Linux targets link through zig (cargo-zigbuild): no per-target C cross
# toolchain for ring and aws-lc.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT="${1:-$ROOT/target/agent-dist}"

cd "$ROOT"
. deploy/agent/zig.sh

LINUX_TARGETS=(
  "x86_64-unknown-linux-musl:x86_64-linux"
  "aarch64-unknown-linux-musl:aarch64-linux"
)
if command -v rustup >/dev/null 2>&1; then
  rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl \
    x86_64-pc-windows-gnu >/dev/null
fi

mkdir -p "$OUT"
for entry in "${LINUX_TARGETS[@]}"; do
  triple="${entry%%:*}"; id="${entry##*:}"
  cargo zigbuild --release --locked -p pnex-edge-agent --bin pnex-agent --target "$triple"
  install -m 0755 "target/$triple/release/pnex-agent" "$OUT/pnex-agent-$id"
done

CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc \
CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-gcc \
  cargo build --release --locked -p pnex-edge-agent --bin pnex-agent --target x86_64-pc-windows-gnu
install -m 0644 "target/x86_64-pc-windows-gnu/release/pnex-agent.exe" "$OUT/pnex-agent-x86_64-windows.exe"

(cd "$OUT" && sha256sum pnex-agent-* > SHA256SUMS)
echo "pnex-agent distribution in $OUT:"
cat "$OUT/SHA256SUMS"
