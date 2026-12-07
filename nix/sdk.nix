# Godot's own build toolchain (the "buildroot SDK": GCC 15.2, binutils 2.46, glibc 2.34 sysroot, static
# libstdc++), fetched as one pinned file and made to run on any machine, nix store included.
# It is what Godot's official Linux builds are compiled with, so engine and C/C++ pieces linked with it
# ask the host for glibc 2.34 at most. Only the host-side tools (bin/, lib/, libexec/) are patched to run
# here; the target sysroot (x86_64-godot-linux-gnu/sysroot) is left byte for byte as shipped, because it
# is what the shipped binaries link against.
#
# Source: https://github.com/godotengine/buildroot release godot-2026.05.x-1 (config-godot-x86_64,
# glibc 2.34, kernel headers 5.15, x86-64-v2). Needed at build time only; nothing of it is shipped.
{ pkgs }:
let
  lib = pkgs.lib;
  src = pkgs.fetchurl {
    url = "https://github.com/godotengine/buildroot/releases/download/godot-2026.05.x-1/x86_64-godot-linux-gnu_sdk-buildroot.tar.bz2";
    hash = "sha256-ns3mH31QD/vYz/3e8xSaAZhIAsAzyhmTXSXigpPzS7g="; # sha256 9ecde61f7d500ffbd8cffddef3149a01984802c033ca19935d25e28293f34bb8
  };
  triple = "x86_64-godot-linux-gnu";
  sdk = pkgs.stdenv.mkDerivation {
    pname = "godot-sdk-glibc234";
    version = "2026.05.x-1";
    inherit src;
    nativeBuildInputs = [ pkgs.autoPatchelfHook pkgs.bzip2 ];
    buildInputs = [ pkgs.stdenv.cc.cc.lib pkgs.zlib pkgs.expat pkgs.libffi pkgs.libyaml pkgs.zstd pkgs.libxml2 ];
    # the SDK's python and a few tools name libraries we do not provide (wayland, blkid): never used by the compilers
    autoPatchelfIgnoreMissingDeps = true;
    dontAutoPatchelf = true; # done below, on the host side only
    dontStrip = true;
    dontPatchShebangs = true; # the sysroot's scripts are target files, not ours to rewrite
    dontPatchELF = true;
    dontCheckForBrokenSymlinks = true; # sysroot links such as dev/fd point at /proc, which is not in the store
    sourceRoot = "${triple}_sdk-buildroot";
    installPhase = ''
      runHook preInstall
      mkdir -p $out
      cp -a . $out
      chmod -R u+w $out
      # the SDK records where it was built; point every text file at $out
      (cd $out && sh ./relocate-sdk.sh $out >/dev/null)
      runHook postInstall
    '';
    postFixup = ''
      autoPatchelf $out/bin $out/lib $out/libexec $out/${triple}/bin
    '';
    passthru = { inherit triple; cc = "${sdk}/bin/${triple}-gcc"; cxx = "${sdk}/bin/${triple}-g++"; };
  };
in sdk
