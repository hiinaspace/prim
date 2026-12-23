# Distribution outputs of the flake: the pieces of an installable Linux package as separate
# derivations, so that a change touches only the pieces whose inputs it touches.
#
#   godot-prim   the patched Godot editor engine (build-support/godot)    inputs: patches only
#                (dev build: exports the pack in `content`, runs the tests; not shipped)
#   godot-prim-runtime  the shipped engine: the same patches, built as    inputs: patches, sdk, nothing else
#                template_release with Godot's SDK (nix/engine-portable.nix); no editor, no debug hooks
#   video        libmpv-zero extension + mpv                              inputs: dependencies/godot-libmpv-zero
#   prim-native  libprim_native.so (the GDExtension)                      inputs: Rust sources
#   prim         the `prim` multi-call binary                             inputs: Rust sources
#   content      client/prim.pck, exported by the patched engine          inputs: client/, godot-prim, video, prim-native
#   binaries     the package tree without client/prim.pck and revision    inputs: prim, prim-native, godot-prim, video, packaging tools
#   package      binaries + content, checked by check-no-nix --strict-home  the tree tools/test-package.py runs
#   package-stamped  package + the source revision (package-info.json)     for publishing; the only output a
#                                                                          docs-only commit rebuilds
#
# Every derivation reads its sources through a lib.fileset filter, never the whole flake source,
# so editing a GDScript changes `content` and `package` and nothing else.
{ self, pkgs, crane, libmpv-zero }:
let
  system = "x86_64-linux";
  lib = pkgs.lib;
  fs = lib.fileset;
  noGit = dir: fs.fileFilter (f: f.name != ".git") dir;
  mpvPkgs = libmpv-zero.packages.${system};

  # ---- the portable baseline: the glibc every shipped ELF file may ask of the host, and the
  # libraries a shipped file may expect the host to supply (the glibc family, ALSA, libstdc++/libgcc for
  # prebuilt Steam Audio). Everything else is bundled or linked statically.
  glibcFloor = "2.34";
  # One list, two uses: the glibc family is what both gates allow. The Rust binaries also link libasound
  # (voice capture and playback through cpal); the engine does not link it (it dlopens what it needs), so a
  # libasound dependency appearing on the engine is a finding. The table is in docs/PACKAGING.md.
  glibcLibs = "libc.so.6,libm.so.6,libdl.so.2,libpthread.so.0,librt.so.1,ld-linux-x86-64.so.2";
  engineLibs = glibcLibs;
  hostLibs = "${glibcLibs},libasound.so.2";
  # The video runtime's own floor: Ubuntu 24.04, glibc 2.39 (tools/package-prim.py FLOOR; the oldest host it is
  # tested on). It is built with the shipping nixpkgs' newer glibc, so what is held to the floor is the finished
  # tree: version needs, and the names of the symbols the packer lowered (tools/data/glibc-2.39-symbols.txt).
  # Host libraries it expects besides the glibc family: the Vulkan loader (libmpv, libplacebo, libavcodec), libdrm
  # (libavutil, libva-drm) and fontconfig (libass).
  videoFloor = "2.39";
  videoHostLibs = "libvulkan.so.1,libdrm.so.2,libfontconfig.so.1";
  # The engine's other shipped property, used by the standalone gate and by package-portable on the packaged
  # binary: no exported libstdc++/cxxabi symbol (they would interpose on the host libstdc++).
  # The check reads the dynamic symbols with the same fail-closed reader as the floor gate (not nm: an empty nm
  # listing passed); an engine that yields no defined symbols fails.
  engineExportCheck = bin: report: ''
    python3 -I ${portableFloorSrc}/tools/check-portable-package.py --export-check ${bin} | tee -a ${report}
  '';

  # ---- Godot's build SDK (nix/sdk.nix) and its gate: a C and a C++ program built inside the sandbox
  # with it ask for glibc 2.34 at most, have no libstdc++ dependency (it is static), and the checker
  # accepts them at the floor. The same check run on a nixpkgs-built hello fails, so it does discriminate.
  godot-sdk = import ./sdk.nix { inherit pkgs; };
  sdk-hello-check = pkgs.runCommand "godot-sdk-hello-check" { nativeBuildInputs = [ pkgs.python3 ]; } ''
    mkdir -p tree $out
    cat > hello.c <<'EOT'
    #define _GNU_SOURCE
    #include <stdio.h>
    #include <math.h>
    #include <pthread.h>
    #include <dlfcn.h>
    int main(int argc, char **argv) { printf("hello %f %p\n", sqrt((double)argc), dlsym(RTLD_DEFAULT, "puts")); return 0; }
    EOT
    cat > hello.cc <<'EOT'
    #include <iostream>
    #include <string>
    #include <vector>
    #include <thread>
    #include <map>
    #include <memory>
    int main() { std::map<std::string, std::vector<int>> m; m["a"].push_back(1); auto p = std::make_unique<int>(3);
      std::thread t([&]{ std::cout << "hello " << m.size() << *p << "\n"; }); t.join(); try { throw std::runtime_error("x"); } catch (const std::exception &e) { std::cout << e.what(); } return 0; }
    EOT
    ${godot-sdk}/bin/${godot-sdk.triple}-gcc -O2 -o tree/hello-c hello.c -ldl -lm
    ${godot-sdk}/bin/${godot-sdk.triple}-g++ -O2 -static-libgcc -static-libstdc++ -o tree/hello-cxx hello.cc -pthread
    python3 -I ${floorSrc}/tools/check-glibc-floor.py tree --floor ${glibcFloor} --glibcxx-floor 0 --cxxabi-floor 0 --allow-needed ${hostLibs} \
      --expect hello-c --expect hello-cxx | tee $out/report.txt
  '';

  # ---- the portable engine (nix/engine-portable.nix) and its gate: the runtime binary asks the
  # host for glibc 2.34 at most, depends on the glibc family only (every other library is dlopen'd),
  # carries no libstdc++ version tags and exports no libstdc++ symbol (the prebuilt Steam Audio library
  # loads the host's libstdc++.so.6, and a static copy exporting the same names would interpose on it).
  # The shipped engine is the template_release build: package-prim.py copies it as engine/prim-engine. The
  # editor is not in the package; the pack export (`content`) and the tests use `godot-prim` below.
  godot-prim-runtime = import ./engine-portable.nix { inherit pkgs; sdk = godot-sdk; target = "template_release"; };
  # The same SDK build as an editor: not shipped, for checking the editor against the same toolchain.
  godot-prim-portable = import ./engine-portable.nix { inherit pkgs; sdk = godot-sdk; target = "editor"; };
  # Same engines without link-time optimisation: a quick way (minutes, little memory) to see that the
  # SDK toolchain and the flags work, for iterating on a build host. Not shipped.
  godot-prim-runtime-nolto = import ./engine-portable.nix { inherit pkgs; sdk = godot-sdk; target = "template_release"; extraFlags = [ "lto=none" ]; };
  godot-prim-portable-nolto = import ./engine-portable.nix { inherit pkgs; sdk = godot-sdk; target = "editor"; extraFlags = [ "lto=none" ]; };
  # A smaller runtime (SZ1's build profile and module list): the classes the client never mentions and the modules
  # it does not use are left out. Built in round G1: 61.5 MB against 72.9 MB, but it does NOT boot: libprim_native
  # (godot-rust) binds methods of classes the profile removed ("Failed to load class method AnimatableBody2D::
  # set_sync_to_physics"), the GDExtension does not load and main.gd fails to parse. Kept as a separate, unshipped
  # output for the day the Rust bindings are pruned to the same class list.
  trimProfile = pkgs.writeText "godot-trim-build-profile.json" (builtins.toJSON {
    type = "feature_profile";
    disabled_classes = builtins.fromJSON (builtins.readFile ./godot-trim-classes.json);
  });
  trimModules = map (m: "module_${m}_enabled=no") [ "csg" "enet" "gridmap" "interactive_music" "jsonrpc" "mobile_vr" "multiplayer"
    "navigation_2d" "navigation_3d" "upnp" "visual_shader" "webrtc" "websocket" "webxr" "theora" "camera" "godot_physics_2d"
    "ogg" "vorbis" "mp3" ];
  godot-prim-runtime-trim = (import ./engine-portable.nix { inherit pkgs; sdk = godot-sdk; target = "template_release";
    extraFlags = [ "build_profile=${trimProfile}" ] ++ trimModules; }).overrideAttrs (old: { pname = "godot-prim-runtime-trim"; });
  engine-floor-check = pkgs.runCommand "godot-prim-runtime-floor-check" { nativeBuildInputs = [ pkgs.python3 ]; } ''
    mkdir -p tree $out
    cp ${godot-prim-runtime}/libexec/${godot-prim-runtime.binary} tree/
    python3 -I ${floorSrc}/tools/check-glibc-floor.py tree --floor ${glibcFloor} --glibcxx-floor 0 --cxxabi-floor 0 \
      --allow-needed ${engineLibs} --expect ${godot-prim-runtime.binary} | tee $out/report.txt
    ${engineExportCheck "tree/${godot-prim-runtime.binary}" "$out/report.txt"}
  '';

  # ---- sources
  engineSrc = fs.toSource {
    root = ./..;
    fileset = fs.unions [ ../build-support/godot ../dependencies/godot-libmpv-zero/patches/godot ];
  };
  videoSrc = fs.toSource { root = ../dependencies/godot-libmpv-zero; fileset = noGit ../dependencies/godot-libmpv-zero; };
  # Prose, scripts and model documents are not cargo inputs: editing them rebuilds nothing.
  notCargo = f: f.hasExt "md" || f.hasExt "py" || f.hasExt "qnt";
  rustSrc = fs.toSource {
    root = ./..;
    fileset = fs.difference
      (fs.unions [
        ../Cargo.toml ../Cargo.lock ../.cargo
        ../crates ../native ../tools/iroh-hello ../tools/plc-spike
        (noGit ../dependencies/godot-network-audio)
      ])
      (fs.unions [
        (fs.fileFilter notCargo ../crates) (fs.fileFilter notCargo ../native)
        (fs.fileFilter notCargo ../tools/iroh-hello) (fs.fileFilter notCargo ../tools/plc-spike)
        (fs.fileFilter notCargo ../dependencies/godot-network-audio)
        ../crates/room-core/model ../crates/room-core/proptest-regressions
      ]);
  };
  # The one subtree the dependency-only build needs as real code (see dummySrc).
  opusSysSrc = fs.toSource { root = ../dependencies/godot-network-audio/opus-sys; fileset = fs.difference (noGit ../dependencies/godot-network-audio/opus-sys) (fs.fileFilter notCargo ../dependencies/godot-network-audio/opus-sys); };
  compatSrc = fs.toSource { root = ./..; fileset = ../tools/compat/prim-compat.c; };
  clientSrc = fs.toSource {
    root = ./..;
    fileset = fs.unions [ (noGit ../client) ../tools/client_pack.py ../tools/stage-video.py ];
  };
  # What package-prim.py reads from the tree: the tools and the licence texts. No client/ scripts and
  # nothing of the Rust sources.
  toolsSrc = fs.toSource {
    root = ./..;
    fileset = fs.unions [
      ../tools/package-prim.py ../tools/client_pack.py ../tools/stage-video.py ../tools/data/glibc-2.39-symbols.txt
      ../tools/version_marker.py ../tools/check-no-nix.py ../tools/compat/prim-compat.c
      ../UNLICENSE ../LICENSES.md ../docs/LICENSING_PLAN.md
      ../native/viseme-model/LICENSE ../native/viseme-model/NOTICE.md ../native/viseme-model/THIRD_PARTY_NOTICES.md
      ../crates/prim-voice/NOTICE-nnnoiseless.md
      ../client/addons/vrm/LICENSE ../client/addons/Godot-MToon-Shader/LICENSE ../client/addons/renik/LICENSE.txt
      ../dependencies/godot-libmpv-zero/LICENSE.md ../dependencies/godot-network-audio/LICENSE
    ];
  };
  # The last step (pack, revision, check-no-nix) has its own tools: editing them leaves `binaries` alone.
  floorSrc = fs.toSource { root = ./..; fileset = ../tools/check-glibc-floor.py; };
  portableFloorSrc = fs.toSource { root = ./..; fileset = fs.unions [ ../tools/check-glibc-floor.py ../tools/check-portable-package.py ../tools/data/glibc-2.39-symbols.txt ../tools/data/ubuntu-24.04-host-symbols.txt ]; };
  stampSrc = fs.toSource { root = ./..; fileset = ../tools/package-stamp.py; };
  finishSrc = fs.toSource { root = ./..; fileset = fs.unions [ ../tools/package-finish.py ../tools/check-no-nix.py ]; };

  # ---- the compiled pieces, parameterised by the package set they are built with.
  # `pkgs` (the normal nixpkgs toolchain) builds the dev outputs and everything `content` reads.
  # The shipped binaries come from `release { shipPkgs = ...; shipMpvPkgs = ...; }`: that argument
  # is the one swap point for building prim, prim-native, godot-prim and video with another
  # toolchain/stdenv (an old-glibc baseline) without touching `content`, whose export only needs a
  # loadable engine and extensions and so always uses the normal-toolchain pieces.
  # `shipMpvPkgs` is the libmpv-zero flake's `packages.<system>` evaluated against the same package
  # set (call (import ../dependencies/godot-libmpv-zero/flake.nix).outputs with that nixpkgs).
  pieces = { p, mpv, version }: rec {
    godot-prim = import "${engineSrc}/build-support/godot" { pkgs = p; };

    # video runtime: the extension (cmake, godot-cpp in the submodule) and the mpv it loads
    video = p.stdenv.mkDerivation {
      pname = "prim-video";
      version = "0";
      src = videoSrc;
      nativeBuildInputs = with p; [ cmake ninja python3 git pkg-config ];
      buildInputs = [ p.vulkan-headers ];
      # The build directory differs per builder (/build, /nix/var/nix/builds/...): keep it out of the binary.
      preConfigure = ''
        export NIX_CFLAGS_COMPILE="$NIX_CFLAGS_COMPILE -ffile-prefix-map=$NIX_BUILD_TOP=/build"
      '';
      cmakeFlags = [
        "-DMPV_DIR=${mpv.mpv.dev}"
        "-DCMAKE_BUILD_TYPE=Release"
        "-DGODOTCPP_BUILD_PROFILE=${videoSrc}/build_profile.json"
        "-DGODOTCPP_TARGET=template_debug"
      ];
      installPhase = ''
        runHook preInstall
        mkdir -p $out/bin
        cp bin/libmpv_zero.linux.*.so $out/bin/
        ln -s ${mpv.mpv} $out/mpv
        runHook postInstall
      '';
    };

    # libprim-compat.so (tools/compat/prim-compat.c): compiled with the package set the pieces use, so
    # the shipping toolchain swap reaches it too.
    compat = p.runCommandCC "prim-compat" { } ''
      mkdir -p $out/lib
      cc -shared -fPIC -O2 -o $out/lib/libprim-compat.so ${compatSrc}/tools/compat/prim-compat.c
    '';

    # Rust: one dependency build shared by `prim` and `prim_native`
    craneLib = crane.mkLib p;
    rustCommon = {
      src = rustSrc;
      strictDeps = true;
      doCheck = false;
      nativeBuildInputs = with p; [ pkg-config cmake clang ];
      buildInputs = with p; [ opus openssl alsa-lib ];
      LIBCLANG_PATH = "${p.libclang.lib}/lib";
      cargoExtraArgs = "--locked";
      # opus-sys links this static libopus instead of running CMake on the vendored copy (zigCommon inherits it).
      OPUS_PREBUILT_DIR = "${p.opus}/lib";
      # (postUnpack: the one hook every phase sequence runs, the dependency-only build included)
      postUnpack = ''
        export RUSTFLAGS="$RUSTFLAGS --remap-path-prefix=$NIX_BUILD_TOP=/build"
        # the bundled opus is C (built by the cc crate): its __FILE__ strings need the C-side remap
        export NIX_CFLAGS_COMPILE="$NIX_CFLAGS_COMPILE -ffile-prefix-map=$NIX_BUILD_TOP=/build"
      '';
    };
    # audiopus (a registry crate) compiles against the patched-in opus-sys: it must be real, not a
    # dummy, in the dependency-only build.
    dummySrc = craneLib.mkDummySrc {
      src = rustSrc;
      extraDummyScript = ''
        rm -rf $out/dependencies/godot-network-audio/opus-sys
        cp -r ${opusSysSrc} $out/dependencies/godot-network-audio/opus-sys
        chmod -R u+w $out/dependencies/godot-network-audio/opus-sys
      '';
    };
    cargoArtifacts = craneLib.buildDepsOnly (rustCommon // {
      inherit dummySrc;
      pname = "prim-deps";
      version = "0";
      cargoExtraArgs = "--locked -p prim -p prim_native";
    });
    prim-native = craneLib.buildPackage (rustCommon // {
      inherit cargoArtifacts;
      pname = "prim-native";
      version = "0";
      cargoExtraArgs = "--locked -p prim_native";
      installPhaseCommand = ''
        mkdir -p $out/lib
        cp target/release/libprim_native.so $out/lib/
      '';
    });
    # The version is part of the binary (build.rs writes the marker the packers check).
    prim = craneLib.buildPackage (rustCommon // {
      inherit cargoArtifacts;
      pname = "prim";
      version = "0";
      cargoExtraArgs = "--locked -p prim";
      PRIM_PACKAGE_VERSION = version;
    });

    # ---- the same Rust, linked for an old glibc (portable baseline R1).
    # cargo-zigbuild links with zig against the glibc named by the target suffix, so the binaries ask
    # the host for symbol versions up to `glibcFloor` only and use the host's glibc at run time.
    # tools/check-glibc-floor.py proves it (portable-floor-check below). libasound comes from the nix
    # store at link time only (it is a host library at run time, see hostLibs); the store copy was
    # built against a newer glibc, so the linker's shared-library undefined check is off.
    zigTarget = "x86_64-unknown-linux-gnu.${glibcFloor}";
    zigCommon = rustCommon // {
      nativeBuildInputs = rustCommon.nativeBuildInputs ++ [ p.zig p.cargo-zigbuild ];
      LIBOPUS_STATIC = "1";
      CMAKE_POLICY_VERSION_MINIMUM = "3.5";
      postUnpack = rustCommon.postUnpack + ''
        export RUSTFLAGS="$RUSTFLAGS -C link-arg=-Wl,--allow-shlib-undefined"
        export ZIG_GLOBAL_CACHE_DIR="$TMPDIR/zig-global" ZIG_LOCAL_CACHE_DIR="$TMPDIR/zig-local" HOME="$TMPDIR"
        # The bundled opus is C, compiled by `zig cc` through the cc/cmake crates: zig does not read the nix
        # wrapper's NIX_CFLAGS_COMPILE, so its __FILE__ strings need the remap in CFLAGS (the builder directory,
        # and its resolved name, would otherwise be compiled into prim and libprim_native.so; check-no-nix fails on it).
        export CFLAGS="''${CFLAGS:-} -ffile-prefix-map=$NIX_BUILD_TOP=/build -ffile-prefix-map=$(realpath "$NIX_BUILD_TOP")=/build"
      '';
    };
    zigBuild = pkgsArg: "cargo zigbuild --release --locked --target ${zigTarget} ${pkgsArg}";
    zigDeps = craneLib.buildDepsOnly (zigCommon // {
      inherit dummySrc;
      pname = "prim-deps-portable";
      version = "0";
      buildPhaseCargoCommand = zigBuild "-p prim -p prim_native";
      cargoCheckCommand = "true";
    });
    portable-prim-native = craneLib.buildPackage (zigCommon // {
      cargoArtifacts = zigDeps;
      pname = "prim-native-portable";
      version = "0";
      buildPhaseCargoCommand = zigBuild "-p prim_native";
      doInstallCargoArtifacts = false;
      doNotPostBuildInstallCargoBinaries = true;
      installPhaseCommand = ''
        mkdir -p $out/lib
        cp target/x86_64-unknown-linux-gnu/release/libprim_native.so $out/lib/
      '';
    });
    portable-prim = craneLib.buildPackage (zigCommon // {
      cargoArtifacts = zigDeps;
      pname = "prim-portable";
      version = "0";
      buildPhaseCargoCommand = zigBuild "-p prim";
      doInstallCargoArtifacts = false;
      doNotPostBuildInstallCargoBinaries = true;
      PRIM_PACKAGE_VERSION = version;
      installPhaseCommand = ''
        mkdir -p $out/bin
        cp target/x86_64-unknown-linux-gnu/release/prim $out/bin/
      '';
    });
    # The gate: every ELF file of the portable Rust outputs needs at most glibc `glibcFloor` and depends
    # only on the host libraries listed. (A copy, not a link: the checker does not follow symlinks.)
    portable-floor-check = p.runCommand "prim-portable-floor-check" { nativeBuildInputs = [ p.python3 ]; } ''
      mkdir -p tree $out
      cp ${portable-prim}/bin/prim tree/prim
      cp ${portable-prim-native}/lib/libprim_native.so tree/libprim_native.so
      python3 -I ${floorSrc}/tools/check-glibc-floor.py tree --floor ${glibcFloor} --allow-needed ${hostLibs} \
        --expect prim --expect libprim_native.so | tee $out/report.txt
    '';
  };

  release = { version ? "0.4.0-dev", sourceRev ? (self.rev or self.dirtyRev or "dirty"), shipPkgs ? pkgs, shipMpvPkgs ? mpvPkgs, portableEngine ? godot-prim-runtime }: rec {
    dev = pieces { p = pkgs; mpv = mpvPkgs; inherit version; };
    ship = pieces { p = shipPkgs; mpv = shipMpvPkgs; inherit version; };
    inherit (dev) godot-prim video prim-native prim;
    inherit (ship) portable-prim portable-prim-native portable-floor-check;

    content = pkgs.runCommand "prim-content" {
      nativeBuildInputs = with pkgs; [ python3 patchelf binutils glibc.bin ];
    } ''
      mkdir -p $out
      python3 -I ${clientSrc}/tools/client_pack.py --client ${clientSrc}/client --godot ${dev.godot-prim}/bin/godot \
        --mpv ${dev.video}/mpv --video-ext ${dev.video}/bin --native-so ${dev.prim-native}/lib/libprim_native.so --out $out/prim.pck
    '';

    binaries = pkgs.runCommand "prim-binaries-${version}" {
      nativeBuildInputs = with pkgs; [ python3 patchelf binutils glibc.bin ];
    } ''
      mkdir rel
      ln -s ${ship.prim}/bin/prim rel/prim
      ln -s ${ship.prim-native}/lib/libprim_native.so rel/libprim_native.so
      python3 -I ${toolsSrc}/tools/package-prim.py --layer binaries --release rel --engine ${ship.godot-prim} --compat-lib ${ship.compat}/lib/libprim-compat.so \
        --mpv ${ship.video}/mpv --video-ext ${ship.video}/bin --version ${version} --out "$TMPDIR/tree"
      cp -r "$TMPDIR/tree" $out
    '';

    # The package with the portable pieces (R3 of the baseline plan): Rust linked at glibc 2.34 (zig), the
    # SDK-built engine; the video runtime is still the nixpkgs one until the video round. Same assembly
    # tool and the same finish step as `package`. Not yet the shipped output.
    binaries-portable = pkgs.runCommand "prim-binaries-portable-${version}" {
      nativeBuildInputs = with pkgs; [ python3 patchelf binutils glibc.bin ];
    } ''
      mkdir rel
      ln -s ${ship.portable-prim}/bin/prim rel/prim
      ln -s ${ship.portable-prim-native}/lib/libprim_native.so rel/libprim_native.so
      python3 -I ${toolsSrc}/tools/package-prim.py --layer binaries --release rel --engine ${portableEngine} --engine-binary ${portableEngine.binary} --portable-engine \
        --compat-lib ${ship.compat}/lib/libprim-compat.so \
        --mpv ${ship.video}/mpv --video-ext ${ship.video}/bin --version ${version} --out "$TMPDIR/tree"
      cp -r "$TMPDIR/tree" $out
    '';
    # The floor is checked on what ships: the Rust binaries and the engine as they sit in the finished package
    # (after the interpreter and RUNPATH were rewritten), so a package cannot exist without having passed, and
    # a `portableEngine` override is checked in place of the default. The video runtime in the same tree is held
    # to its own floor (videoFloor), and every ELF file in the package must be covered by one of the runs.
    package-portable = pkgs.runCommand "prim-linux-portable-${version}" {
      nativeBuildInputs = with pkgs; [ python3 binutils patchelf glibc.bin ];
    } ''
      python3 -I -c 'from compression import zstd'
      python3 -I ${finishSrc}/tools/package-finish.py ${binaries-portable} $out --pck ${content}/prim.pck
      python3 -I ${portableFloorSrc}/tools/check-portable-package.py $out --floor ${glibcFloor} --host-libs ${hostLibs} --engine-libs ${engineLibs} \
        --video-floor ${videoFloor} --video-host-libs ${videoHostLibs} --glibc-symbols ${portableFloorSrc}/tools/data/glibc-2.39-symbols.txt \
        --host-symbols ${portableFloorSrc}/tools/data/ubuntu-24.04-host-symbols.txt  # floor, host libraries and engine exports, on the finished tree; the video runtime to its own floor
    '';

    # check-no-nix must be able to decode every packed member: this python has compression.zstd.
    package = pkgs.runCommand "prim-linux-${version}" {
      nativeBuildInputs = with pkgs; [ python3 binutils patchelf glibc.bin ];
    } ''
      python3 -I -c 'from compression import zstd'
      python3 -I ${finishSrc}/tools/package-finish.py ${binaries} $out --pck ${content}/prim.pck
    '';

    # The revision is the only thing that changes with every commit, so it lives outside `package`.
    package-stamped = pkgs.runCommand "prim-linux-${version}-stamped" { nativeBuildInputs = [ pkgs.python3 ]; } ''
      python3 -I ${stampSrc}/tools/package-stamp.py ${package} $out --source-sha ${sourceRev}
    '';
  };
  default = release { };
in {
  packages.${system} = {
    inherit godot-sdk sdk-hello-check godot-prim-runtime godot-prim-runtime-trim godot-prim-runtime-nolto godot-prim-portable godot-prim-portable-nolto engine-floor-check;
    inherit (default) binaries-portable package-portable;
    inherit (default) godot-prim video prim prim-native content binaries package package-stamped portable-prim portable-prim-native portable-floor-check;
  };
  lib.${system}.release = release;
}
