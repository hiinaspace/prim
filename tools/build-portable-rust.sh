#!/usr/bin/env bash
# Build `prim` and `libprim_native.so` against an old glibc and check the result.
#
#   tools/build-portable-rust.sh [GLIBC_FLOOR] [OUT_DIR]      (default 2.31, ./.local/portable)
#
# Needs the portable dev shell (zig + cargo-zigbuild from the pinned nixpkgs):
#   nix develop .#portable -c tools/build-portable-rust.sh 2.34
# A cold build is heavy (about 30 CPU-minutes): run it on the CI mirror or a batch job, not a laptop.
set -euo pipefail
floor="${1:-2.31}"
out="${2:-.local/portable}"
target=x86_64-unknown-linux-gnu
cargo zigbuild --release --locked -p prim -p prim_native --target "$target.$floor"
mkdir -p "$out"
dir="${CARGO_TARGET_DIR:-target}/$target/release"
cp "$dir/prim" "$dir/libprim_native.so" "$out/"
for f in "$out"/prim "$out"/libprim_native.so; do
  echo "== $f"; readelf -d "$f" | grep -E "NEEDED|RPATH|RUNPATH" || true
done
python3 -I "$(dirname "$0")/check-glibc-floor.py" "$out" --floor "$floor"
