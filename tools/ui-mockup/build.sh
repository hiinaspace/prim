#!/usr/bin/env bash
# One command: compile prim-view to wasm and inline everything into dist/prim-menu-mockup.html
set -euo pipefail
cd "$(dirname "$0")/../.."
T="${CARGO_TARGET_DIR:-target}"
nix develop .#wasm -c cargo build -p prim-view --release --target wasm32-wasip1
python3 tools/ui-mockup/build.py --wasm "$T/wasm32-wasip1/release/prim_view.wasm" "$@"
