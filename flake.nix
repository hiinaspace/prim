{
  description = "Native development tools for the prim theater prototype";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/e713fda5ec9fad59317d86214b1ee646a11896ea";
  # The patched engine's patches and the video runtime's sources live in git submodules: take them with the flake source.
  inputs.self.submodules = true;
  inputs.crane.url = "github:ipetkov/crane";
  # The video runtime's own flake (mpv and libplacebo recipes): the submodule checkout is the one source of its pins.
  inputs.libmpv-zero = {
    url = "path:./dependencies/godot-libmpv-zero";
    inputs.nixpkgs.follows = "nixpkgs";
  };
  outputs = { self, nixpkgs, crane, libmpv-zero }: let
    pkgs = import nixpkgs { system = "x86_64-linux"; };
    rustWithTools = pkgs.runCommand "prim-rustc-with-llvm-tools" { nativeBuildInputs = [ pkgs.makeWrapper ]; } ''
      mkdir -p "$out"
      cp -rs ${pkgs.rustc.unwrapped}/. "$out/"
      chmod u+w "$out/bin" "$out/lib/rustlib/x86_64-unknown-linux-gnu/bin"
      rm "$out/bin/rustc"
      makeWrapper ${pkgs.rustc}/bin/rustc "$out/bin/rustc" --add-flags "--sysroot $out"
      ln -s ${pkgs.llvmPackages.llvm}/bin/llvm-nm "$out/lib/rustlib/x86_64-unknown-linux-gnu/bin/llvm-nm"
      ln -s ${pkgs.llvmPackages.llvm}/bin/llvm-objcopy "$out/lib/rustlib/x86_64-unknown-linux-gnu/bin/llvm-objcopy"
    '';
    # Windows cross shell: nixpkgs' rustc built with the windows-gnu std (std must match the compiler build exactly)
    # and the pinned mingw-w64 gcc as linker.
    mingw = pkgs.pkgsCross.mingwW64;
    # aarch64 cross shell (Steam Frame, SteamOS glibc 2.39): nixpkgs' rustc built with the aarch64 std,
    # the pinned aarch64 gcc as linker. Binaries get the system loader and no Nix rpath so they run on the Frame.
    arm = pkgs.pkgsCross.aarch64-multiplatform;
    dist = import ./nix/dist.nix { inherit self pkgs crane libmpv-zero; };
  in {
    # One package set: the distribution outputs (nix/dist.nix) plus the patched Windows engine
    # (`nix build .#godot-windows`).
    packages.x86_64-linux = dist.packages.x86_64-linux // {
      godot-windows = import ./build-support/godot/windows.nix { inherit pkgs; };
    };
    inherit (dist) lib;
    devShells.x86_64-linux.windows = pkgs.mkShell {
      packages = with pkgs; [ cargo mingw.buildPackages.rustc pkg-config cmake ninja zstd
        (python3.withPackages (ps: [ ps.jinja2 ps.mako ])) mingw.stdenv.cc binutils ];
      WINPTHREADS_LIB = "${mingw.windows.pthreads}/lib";
      # Static libopus 1.5.2 from nixpkgs for audiopus_sys (opus-sys' build.rs): no CMake build of the vendored copy.
      OPUS_PREBUILT_DIR = "${mingw.opus}/lib";
    };
    devShells.x86_64-linux.aarch64 = pkgs.mkShell {
      packages = with pkgs; [ cargo arm.buildPackages.rustc arm.stdenv.cc pkg-config cmake ninja patchelf binutils arm.alsa-lib ];
      # cpal (prim-voice's `device` feature) links libasound: let pkg-config find the aarch64 one.
      PKG_CONFIG_ALLOW_CROSS = "1";
      PKG_CONFIG_PATH_aarch64_unknown_linux_gnu = "${arm.alsa-lib.dev}/lib/pkgconfig";
      CARGO_BUILD_TARGET = "aarch64-unknown-linux-gnu";
      CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER = "aarch64-unknown-linux-gnu-cc";
      CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS = "-C link-arg=-Wl,--dynamic-linker=/lib/ld-linux-aarch64.so.1";
      CC_aarch64_unknown_linux_gnu = "aarch64-unknown-linux-gnu-cc";
      CXX_aarch64_unknown_linux_gnu = "aarch64-unknown-linux-gnu-c++";
      AR_aarch64_unknown_linux_gnu = "aarch64-unknown-linux-gnu-ar";
      # audiopus_sys builds its bundled opus with CMake 4, which needs the old-policy floor; link it static
      # so Frame binaries need no libopus. No Nix store rpath in target binaries.
      CMAKE_POLICY_VERSION_MINIMUM = "3.5";
      LIBOPUS_STATIC = "1";
      NIX_DONT_SET_RPATH_aarch64_unknown_linux_gnu = "1";
      NIX_NO_SELF_RPATH = "1";
    };
    # Portable Linux shell (spike): cargo-zigbuild links against a pinned old glibc, so the binary runs on
    # hosts back to that glibc. Build with
    #   nix develop .#portable -c cargo zigbuild --release --locked -p prim --target x86_64-unknown-linux-gnu.2.31
    # and check the result with tools/check-glibc-floor.py. Host GPU/audio/display libraries stay the host's:
    # only link-time stubs come from here.
    devShells.x86_64-linux.portable = pkgs.mkShell {
      packages = with pkgs; [ cargo rustc zig cargo-zigbuild cmake ninja pkg-config python3 alsa-lib alsa-lib.dev binutils ];
      CMAKE_POLICY_VERSION_MINIMUM = "3.5";
      LIBOPUS_STATIC = "1";
      # Static libopus 1.5.2 from nixpkgs for audiopus_sys (opus-sys' build.rs): no CMake build of the vendored copy.
      OPUS_PREBUILT_DIR = "${pkgs.opus}/lib";
      # libasound is linked at build time only to be loaded from the host at run time; the store copy was
      # built against a newer glibc than the target, so the linker's shared-library undefined check must be off.
      RUSTFLAGS = "-C link-arg=-Wl,--allow-shlib-undefined";
    };
    # WebAssembly shell for tools/ui-mockup: nixpkgs' rustc whose sysroot holds the wasm32-wasip1
    # std, run by the host cargo (RUSTC below), plus lld to link it. Build with
    # `nix develop .#wasm -c cargo build --release --target wasm32-wasip1 -p prim-view`.
    devShells.x86_64-linux.wasm = pkgs.mkShell {
      packages = with pkgs; [ cargo lld gcc nodejs python3 ];
      RUSTC = "${pkgs.pkgsCross.wasi32.buildPackages.rustc}/bin/rustc";
    };
    devShells.x86_64-linux.default = pkgs.mkShell {
      packages = with pkgs; [ cargo rustWithTools rustfmt clippy pkg-config cmake ninja
        (python3.withPackages (ps: [ ps.jinja2 ps.mako ])) scons clang lld patchelf binutils ffmpeg mpv yt-dlp libpulseaudio pulseaudio meson zstd nasm vulkan-headers
        # Test runner for CI: one process per test, binaries in parallel (.config/nextest.toml).
        cargo-nextest
        # The tray tests (crates/prim/tests/tray.rs) run a private D-Bus session bus of their own.
        dbus.out nss_wrapper
        # The picture runs (tools/test-fit-shots.py, a windowed client in a private headless sway with
        # lavapipe, no GPU) and the libraries a portable engine dlopens; also in the cc-job pod image.
        sway mesa fontconfig dejavu_fonts vulkan-loader wayland libxkbcommon alsa-lib udev
        # The scanner Godot's Wayland support is generated with: without it scons builds an engine with no Wayland, silently
        # (a pod build for tools/test-quit-hang.py).
        wayland-scanner ];
      buildInputs = with pkgs; [ opus openssl alsa-lib ];
      # Read by `cc-job run --flake` (the pod image carries no shellHook or env of the shell).
      passthru.ccJobEnv = {
        OPUS_PREBUILT_DIR = "${pkgs.opus}/lib";
        PRIM_MESA = "${pkgs.mesa}";
        FONTCONFIG_FILE = "${pkgs.makeFontsConf { fontDirectories = [ pkgs.dejavu_fonts ]; }}";
        LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath (with pkgs; [ stdenv.cc.cc.lib opus alsa-lib udev vulkan-loader
          wayland libxkbcommon fontconfig libGL ]);
      };
      LIBCLANG_PATH = "${pkgs.libclang.lib}/lib";
      # Static libopus 1.5.2 from nixpkgs for audiopus_sys (opus-sys' build.rs): no CMake build of the vendored copy.
      OPUS_PREBUILT_DIR = "${pkgs.opus}/lib";
      # winit and glow dlopen these at run time (`prim ui`); NixOS has no global
      # library path, so the shell provides them. /run/opengl-driver/lib is the
      # host GPU driver.
      LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath (with pkgs; [ stdenv.cc.cc.lib opus
        wayland libxkbcommon libGL fontconfig vulkan-loader alsa-lib udev xorg.libX11 xorg.libXcursor xorg.libXi xorg.libXrandr xorg.libxcb ])
        + ":/run/opengl-driver/lib";
    };
  };
}
