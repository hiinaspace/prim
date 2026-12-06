#!/usr/bin/env bash
# Build the exact engine patch set used by Prim; Nix reuses unchanged outputs.
set -euo pipefail
prim_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cd "$prim_root"
mkdir -p .local
nix build --impure --expr '
  let
    # The engine uses the root flake'"'"'s nixpkgs, not the media dependency'"'"'s: the engine'"'"'s glibc must be at
    # least as new as the host'"'"'s OpenXR runtimes (docs/XR_LIFECYCLE.md, "Engine glibc").
    root = builtins.getFlake (toString ./.);
    pkgs = import root.inputs.nixpkgs { system = "x86_64-linux"; };
  in import ./build-support/godot { inherit pkgs; }
' --cores "${JOBS:-4}" -o .local/godot "$@"
