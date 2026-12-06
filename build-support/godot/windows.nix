# The same patched engine as ./default.nix, cross-built for Windows x86-64 with nixpkgs'
# mingw-w64 toolchain. Output: bin/prim-client.exe (and prim-client.console.exe), a
# `template_debug` runtime: it runs an exported PCK or a project (`--path`) but has no editor;
# export the PCK with the Linux engine from ./default.nix. ./media holds copies of the three
# godot-libmpv-zero engine patches (a flake does not see submodules); keep them identical to
# dependencies/godot-libmpv-zero/patches/godot.
{ pkgs, patchDir ? ./media }:
let
  mingw = pkgs.pkgsCross.mingwW64;
  cc = mingw.stdenv.cc;
  # Godot looks for <MINGW_PREFIX>/bin/x86_64-w64-mingw32-{gcc,g++,ar,ranlib,...}.
  toolchain = pkgs.symlinkJoin {
    name = "prim-mingw-prefix";
    paths = [ cc cc.bintools.bintools cc.cc ];
  };
  # ANGLE (OpenGL ES over Direct3D 11) for `--rendering-driver opengl3_angle`: the static libraries
  # Godot's own builds link (godotengine/godot-angle-static, the tag install_angle.py of 4.7.2 names).
  # Vulkan stays the default; this is the opt-in software-capable path (D3D11 WARP) for machines
  # without a GPU, e.g. the Windows smoke.
  angle = pkgs.fetchzip {
    url = "https://github.com/godotengine/godot-angle-static/releases/download/chromium/7219/godot-angle-static-x86_64-gcc-release.zip";
    hash = "sha256-WT0UEKgWCVm8NyRbT528pz4ejkgLvT5MFwib6NcnIus=";
    stripRoot = false;
  };
in pkgs.stdenv.mkDerivation {
  pname = "prim-godot-windows";
  inherit (pkgs.godot_4) version src;
  patches = [
    (patchDir + "/0001-enable-libplacebo-device-features.patch")
    (patchDir + "/0002-retire-audio-before-extension-unload.patch")
    (patchDir + "/0003-track-external-texture-writes.patch")
    ./0004-restartable-openxr.patch
    ./0005-restore-stereo-on-xr-reentry.patch
    ./0006-companion-overlay.patch
    ./0007-steamvr-vulkan-interop.patch
  ];
  # The ANGLE archives were built against winpthreads; this toolchain's runtime is mcfgthread, so
  # link winpthreads for the pthread_mutex_* symbols (line 980 is the mingw branch's ANGLE block).
  postPatch = ''
    sed -i '985s|$|\n                        "winpthread",|' platform/windows/detect.py
    sed -i '980s|$|\n                env.Append(LIBPATH=["${mingw.windows.pthreads}/lib"])|' platform/windows/detect.py
    sed -n 978,992p platform/windows/detect.py
  '';
  nativeBuildInputs = [ pkgs.scons pkgs.pkg-config pkgs.python3 cc ];
  strictDeps = true;
  dontConfigure = true;
  enableParallelBuilding = true;
  # Flags follow docs/BUILDING.md (opengl3 stays on: it shapes the generated class API).
  buildPhase = ''
    runHook preBuild
    export MINGW_PREFIX=${toolchain}
    # gcc 15's mingw runtime uses mcfgthread: its headers and import library are passed explicitly
    # (scons drops the environment the Nix compiler wrapper reads).
    scons -j$NIX_BUILD_CORES platform=windows arch=x86_64 target=template_debug \
      use_mingw=yes use_static_cpp=yes d3d12=no opengl3=yes debug_symbols=no lto=none \
      production=no module_mono_enabled=false precision=single \
      ccflags="-I${mingw.windows.mcfgthreads.dev}/include" angle=yes angle_libs=${angle} linkflags="-L${mingw.windows.mcfgthreads}/lib"
    runHook postBuild
  '';
  installPhase = ''
    runHook preInstall
    mkdir -p $out/bin
    for f in bin/godot.windows.template_debug.x86_64*.exe; do
      case "$f" in
        *console*) cp "$f" $out/bin/prim-client.console.exe ;;
        *) cp "$f" $out/bin/prim-client.exe ;;
      esac
    done
    ${cc.targetPrefix}strip --strip-all $out/bin/*.exe || true
    runHook postInstall
  '';
  dontFixup = true;
}
