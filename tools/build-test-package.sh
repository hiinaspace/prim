#!/bin/bash
# Build and assemble one test package version on a machine with the nix toolchain.
#   tools/build-test-package.sh VERSION OUT_DIR [KEYS_FILE]
# Heavy: run it on a build machine with spare cores, under whatever job limiter that machine uses.
# The test build pins the throwaway public keys in KEYS_FILE (one OpenSSH ed25519 public key per line) and the loopback feed http://127.0.0.1:$PRIM_TEST_FEED_PORT
# (default 18741) at compile time (crates/prim/build.rs); the binary reads neither at run time.
set -euo pipefail
cd "$(dirname "$0")/.."
VERSION=$1 OUT=$2 KEYS_FILE=${3:-}
ENGINE=${PRIM_ENGINE:-/nix/store/4p758fbwqkv4k3akwj8p26jsdwnm2i2l-godot-4.7.2-stable}
# Friends release identities are not for test builds (crates/prim/build.rs refuses them too).
if [[ ${PRIM_UPDATE_PACK_ID:-PrimBeta} == Prim || ${PRIM_UPDATE_CHANNEL:-beta-linux} == friends-* ]]; then
    echo "refusing: pack id Prim and friends-* channels belong to the friends release" >&2; exit 2
fi
export PRIM_PACKAGE_VERSION=$VERSION
if [[ -n $KEYS_FILE ]]; then
    export PRIM_UPDATE_KEYS_FILE=$(readlink -f "$KEYS_FILE")
    export PRIM_UPDATE_FEED_URL=http://127.0.0.1:${PRIM_TEST_FEED_PORT:-18741}/
fi
nix develop path:. -c cargo build --release -p prim -p prim_native 2>&1 | grep -v "evaluation warning" | tail -2
nix develop path:. -c python3 tools/package-prim.py --release target/release --engine "$ENGINE" \
    --mpv .local/mpv --video-ext .local/video-build/bin --out "$OUT" --version "$VERSION" \
    --source-sha "$(git rev-parse --short HEAD 2>/dev/null || echo ${PRIM_SOURCE_SHA:-unknown})" \
    ${SRC_CLIENT_OUT:+--source-client-out "$SRC_CLIENT_OUT"} 2>&1 | grep -v "evaluation warning" | tail -6
