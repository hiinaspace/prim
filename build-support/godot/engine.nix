# The patched engine, built from the root flake's nixpkgs (flake.lock). `tools/build-godot.sh` builds
# it; the try-bundle workflow evaluates its store path. Keep those two on this one file so the path a
# bundle names is the path the build makes.
#
# The engine's glibc must be at least as new as the glibc the host's OpenXR runtimes (WiVRn, Monado)
# were built against, or the OpenXR loader refuses them. See docs/XR_LIFECYCLE.md, "Engine glibc".
{ }:
let
  lock = builtins.fromJSON (builtins.readFile ../../flake.lock);
  source = builtins.fetchTree {
    type = "github";
    owner = "NixOS";
    repo = "nixpkgs";
    inherit (lock.nodes.nixpkgs.locked) rev narHash;
  };
  pkgs = import source { system = "x86_64-linux"; };
in import ./. { inherit pkgs; }
