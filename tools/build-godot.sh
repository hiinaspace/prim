#!/usr/bin/env bash
# Build the exact engine patch set used by Prim; Nix reuses unchanged outputs.
set -euo pipefail
prim_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$prim_root"
mkdir -p .local
nix build --impure --expr 'import ./build-support/godot/engine.nix { }' --cores "${JOBS:-4}" -o .local/godot "$@"
