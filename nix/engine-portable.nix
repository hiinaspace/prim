# The patched Godot engine built the way Godot's official Linux builds are: with Godot's own build SDK
# (nix/sdk.nix: GCC 15.2, glibc 2.34 sysroot), `use_sowrap=yes` (every host library, X11, Wayland,
# xkbcommon, ALSA, PulseAudio, dbus, fontconfig, speechd, udev, libdecor, is opened with dlopen at run
# time, so nothing of them is linked in or needed to start) and `use_static_cpp=yes` (libstdc++ and
# libgcc inside the binary). All other libraries are the copies Godot vendors (builtin_*). The result
# needs only the glibc family of the host, at 2.34 or newer, and carries no store path.
#
# Same ten patches as default.nix, same Godot source as nixpkgs' godot_4 (4.7.2-stable), same
# options otherwise (production, single precision, no debug symbols). `target` is the scons target:
# `template_release` is the runtime the package ships (no editor, no debug-only code, OS.is_debug_build()
# is false); `editor` is the same engine with the editor, kept for tests that want one (the pack export
# of the `content` layer uses the normal-toolchain `godot-prim` instead, see nix/dist.nix).
{ pkgs, sdk, target ? "template_release", extraFlags ? [ ] }:
let
  base = pkgs.godot_4;
  triple = sdk.triple;
  arch = "x86_64";
  binary = "godot.linuxbsd.${target}.${arch}";
  flags = [
    "precision=single" "production=yes" "platform=linuxbsd" "target=${target}" "debug_symbols=no"
    "alsa=yes" "dbus=yes" "fontconfig=yes" "pulseaudio=yes" "speechd=yes" "touch=yes" "udev=yes" "wayland=yes" "x11=yes"
    "module_mono_enabled=no"
    "ccflags=-fno-strict-aliasing" "linkflags=-Wl,--build-id"
    "use_sowrap=yes" "use_static_cpp=yes"
    # export templates refuse --main-pack, --path, --scene and -s by default (disable_path_overrides=yes); `prim play`
    # starts the engine with --main-pack, and the package tests with --path, so the shipped runtime keeps them as the
    # editor build always had (a template built this way still has no editor and OS.is_debug_build() false)
    "disable_path_overrides=no"
    "redirect_build_objects=no"
    "CC=${sdk}/bin/${triple}-gcc" "CXX=${sdk}/bin/${triple}-g++"
  ];
in pkgs.stdenvNoCC.mkDerivation {
  pname = "godot-prim-portable-${target}";
  inherit (base) version src;
  patches = [
    ../dependencies/godot-libmpv-zero/patches/godot/0001-enable-libplacebo-device-features.patch
    ../dependencies/godot-libmpv-zero/patches/godot/0002-retire-audio-before-extension-unload.patch
    ../dependencies/godot-libmpv-zero/patches/godot/0003-track-external-texture-writes.patch
    ../build-support/godot/0004-restartable-openxr.patch
    ../build-support/godot/0005-restore-stereo-on-xr-reentry.patch
    ../build-support/godot/0006-companion-overlay.patch
    ../build-support/godot/0007-steamvr-vulkan-interop.patch
    ../build-support/godot/0008-camera-override-projection.patch
    ../build-support/godot/0009-frame-views-located.patch
    ../build-support/godot/0010-wayland-wake-events-thread-on-exit.patch
  ];
  nativeBuildInputs = with pkgs; [ scons python3 pkg-config perl wayland-scanner ];
  sconsFlags = flags ++ extraFlags;
  enableParallelBuilding = true;
  strictDeps = true;
  dontStrip = true;
  dontPatchELF = true;
  requiredSystemFeatures = [ "big-parallel" ];
  postPatch = ''
    # let scons see PATH and friends (the nixpkgs recipe does the same)
    perl -pi -e '{ $r += s:(env = Environment\(.*):\1\nenv["ENV"] = os.environ: } END { exit ($r != 1) }' SConstruct
  '';
  preBuild = ''
    # scons looks `ar`/`ranlib` (no LTO) and `gcc-ar`/`gcc-ranlib` (LTO) up by name: give them the SDK's
    mkdir -p $TMPDIR/tc
    for t in ar ranlib gcc-ar gcc-ranlib; do
      printf '#!/bin/sh\nexec ${sdk}/bin/${triple}-%s "$@"\n' $t > $TMPDIR/tc/$t
      chmod +x $TMPDIR/tc/$t
    done
    export PATH=$TMPDIR/tc:$PATH
  '';
  installPhase = ''
    runHook preInstall
    mkdir -p $out/bin $out/libexec
    cp bin/${binary} $out/libexec/
    ln -s ../libexec/${binary} $out/bin/godot
    runHook postInstall
  '';
  passthru = { inherit binary; };
}
