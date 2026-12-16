# Sourced from the root of the repository: zig and cargo-zigbuild, which link static binaries
# for every architecture. zig is fetched (pinned sha256) when it is not on PATH.
ZIG_VERSION=0.14.1
ZIG_SHA256=24aeeec8af16c381934a6cd7d95c807a8cb2cf7df9fa40d359aa884195c4716c

if ! command -v zig >/dev/null 2>&1; then
  ZIG_HOME="$PWD/target/tools/zig-x86_64-linux-$ZIG_VERSION"
  if [ ! -x "$ZIG_HOME/zig" ]; then
    [ "$(uname -m)" = "x86_64" ] || { echo "zig not found: install zig $ZIG_VERSION" >&2; exit 1; }
    mkdir -p "$PWD/target/tools"
    TARBALL="$PWD/target/tools/zig-$ZIG_VERSION.tar.xz"
    curl -fsSL "https://ziglang.org/download/$ZIG_VERSION/zig-x86_64-linux-$ZIG_VERSION.tar.xz" -o "$TARBALL"
    echo "$ZIG_SHA256  $TARBALL" | sha256sum -c -
    tar -xJf "$TARBALL" -C "$PWD/target/tools"
    rm -f "$TARBALL"
  fi
  export PATH="$ZIG_HOME:$PATH"
fi
command -v cargo-zigbuild >/dev/null 2>&1 || { echo "cargo-zigbuild missing: cargo install --locked cargo-zigbuild" >&2; exit 1; }
