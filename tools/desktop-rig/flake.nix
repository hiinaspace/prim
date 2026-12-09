{
  description = "Prim desktop rig: a headless Wayland desktop with a real tray host (tools/desktop-rig)";
  # The same nixpkgs as the main flake, so the software Mesa matches the engine's package set.
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/e713fda5ec9fad59317d86214b1ee646a11896ea";
  outputs = { self, nixpkgs }: let
    pkgs = import nixpkgs { system = "x86_64-linux"; };
    py = pkgs.python3.withPackages (ps: [ ps.dbus-python ]);
  in {
    # `nix develop tools/desktop-rig`, and `cc-job run --flake tools/desktop-rig` builds its pod image from this.
    devShells.x86_64-linux.default = pkgs.mkShell {
      packages = with pkgs; [ py labwc sway waybar wlrctl lswt wtype grim dbus procps coreutils mesa vulkan-loader ];
      # Software rendering only: the rig never uses a GPU. The ICD path is read by tools/desktop-rig/rig.py.
      PRIM_RIG_MESA = "${pkgs.mesa}";
      # The pod image links only some outputs into its PATH (no dbus-daemon): rig.py prepends this.
      PRIM_RIG_PATH = pkgs.lib.makeBinPath (with pkgs; [ dbus labwc sway waybar wlrctl lswt wtype grim py ]);
      passthru.ccJobEnv = { PRIM_RIG_MESA = "${pkgs.mesa}"; PRIM_RIG_PATH = pkgs.lib.makeBinPath (with pkgs; [ dbus labwc sway waybar wlrctl lswt wtype grim py ]); };
    };
  };
}
