# Pod image for Prim's headless Godot oracles (K1 spike): headless sway, Mesa software GL/Vulkan
# (llvmpipe/lavapipe), the bundle's Godot engine, python with numpy and pillow. No GPU, no PulseAudio
# (the V1 harness uses Godot's Dummy audio driver and a WAV sink; the P2/M1 harnesses add null sinks).
#
#   nix build --impure --no-link --print-out-paths --expr 'import ./tools/oracle-image/image.nix { engine = "/nix/store/...-godot-4.7.2-stable"; }'
#
# `engine` is the store path in the bundle's prim-try.json ("engine"). It must exist in the local store
# (the laptop has it; the CI bundle lane builds it). The image holds the engine's closure, so the pod needs
# nothing from the network. The bundle itself (binaries, client/, the oracle script) is the job input.
{ engine, system ? "x86_64-linux" }:
let
  nixpkgs = builtins.getFlake "github:NixOS/nixpkgs/e713fda5ec9fad59317d86214b1ee646a11896ea";
  pkgs = import nixpkgs { inherit system; };
  py = pkgs.python3.withPackages (ps: [ ps.numpy ps.pillow ]);
  godot = builtins.storePath engine;
  mesa = pkgs.mesa;
  passwd = pkgs.dockerTools.fakeNss.override { extraPasswdLines = [ "agent:x:1000:1000:agent:/tmp:/bin/sh" ]; extraGroupLines = [ "agent:x:1000:" ]; };
in pkgs.dockerTools.streamLayeredImage {
  name = "prim-oracle";
  tag = "latest";
  contents = [ pkgs.bashInteractive pkgs.coreutils pkgs.findutils pkgs.gnugrep pkgs.gnused pkgs.gawk pkgs.procps pkgs.util-linux
    pkgs.gnutar pkgs.gzip pkgs.cacert pkgs.dockerTools.binSh passwd py pkgs.sway-unwrapped pkgs.swaybg godot mesa pkgs.vulkan-loader
    pkgs.libglvnd pkgs.xkeyboard_config pkgs.pulseaudio pkgs.git ];
  extraCommands = "mkdir -m 1777 tmp";
  config = {
    User = "1000:1000";
    WorkingDir = "/w";
    Env = [
      "PATH=/bin:/usr/bin"
      "HOME=/tmp"
      "PRIM_GODOT=${godot}/bin/godot"
      "PRIM_LOCAL_DEV_SHELL=1"
      "LIBGL_ALWAYS_SOFTWARE=1"
      "LIBGL_DRIVERS_PATH=${mesa}/lib/dri"
      "__EGL_VENDOR_LIBRARY_DIRS=${mesa}/share/glvnd/egl_vendor.d"
      "VK_DRIVER_FILES=${mesa}/share/vulkan/icd.d/lvp_icd.x86_64.json"
      "XKB_CONFIG_ROOT=${pkgs.xkeyboard_config}/share/X11/xkb"
      "LD_LIBRARY_PATH=${mesa}/lib:${pkgs.vulkan-loader}/lib:${pkgs.libglvnd}/lib"
    ];
  };
}
