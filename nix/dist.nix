# Distribution outputs of the flake: the pieces of an installable Linux package as separate
# derivations, so that a change touches only the pieces whose inputs it touches.
#
#   godot-prim   the patched Godot engine (build-support/godot)           inputs: patches only
#   video        libmpv-zero extension + mpv                              inputs: dependencies/godot-libmpv-zero
#   prim-native  libprim_native.so (the GDExtension)                      inputs: Rust sources
#   prim         the `prim` multi-call binary                             inputs: Rust sources
#   content      client/prim.pck, exported by the patched engine          inputs: client/, godot-prim, video, prim-native
#   binaries     the package tree without client/prim.pck and revision    inputs: prim, prim-native, godot-prim, video, packaging tools
#   package      binaries + content + revision, checked by check-no-nix    the tree tools/test-package.py runs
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

  # ---- sources
  engineSrc = fs.toSource {
    root = ./..;
    fileset = fs.unions [ ../build-support/godot ../dependencies/godot-libmpv-zero/patches/godot ];
  };
  videoSrc = fs.toSource { root = ../dependencies/godot-libmpv-zero; fileset = noGit ../dependencies/godot-libmpv-zero; };
  rustSrc = fs.toSource {
    root = ./..;
    fileset = fs.unions [
      ../Cargo.toml ../Cargo.lock ../.cargo
      ../crates ../native ../tools/iroh-hello ../tools/plc-spike
      (noGit ../dependencies/godot-network-audio)
    ];
  };
  clientSrc = fs.toSource {
    root = ./..;
    fileset = fs.unions [ (noGit ../client) ../tools/client_pack.py ../tools/stage-video.py ];
  };
  # What package-prim.py reads from the tree: the tools and the licence texts. No client/ scripts and
  # nothing of the Rust sources.
  toolsSrc = fs.toSource {
    root = ./..;
    fileset = fs.unions [
      ../tools/package-prim.py ../tools/client_pack.py ../tools/stage-video.py
      ../tools/version_marker.py ../tools/check-no-nix.py ../tools/compat/prim-compat.c
      ../UNLICENSE ../LICENSES.md ../docs/LICENSING_PLAN.md
      ../native/viseme-model/LICENSE ../native/viseme-model/NOTICE.md ../native/viseme-model/THIRD_PARTY_NOTICES.md
      ../client/addons/vrm/LICENSE ../client/addons/Godot-MToon-Shader/LICENSE ../client/addons/renik/LICENSE.txt
      ../dependencies/godot-libmpv-zero/LICENSE.md ../dependencies/godot-network-audio/LICENSE
    ];
  };
  # The last step (pack, revision, check-no-nix) has its own tools: editing them leaves `binaries` alone.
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
    };
    # audiopus (a registry crate) compiles against the patched-in opus-sys: it must be real, not a
    # dummy, in the dependency-only build.
    dummySrc = craneLib.mkDummySrc {
      src = rustSrc;
      extraDummyScript = ''
        rm -rf $out/dependencies/godot-network-audio/opus-sys
        cp -r ${rustSrc}/dependencies/godot-network-audio/opus-sys $out/dependencies/godot-network-audio/opus-sys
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
  };

  release = { version ? "0.4.0-dev", sourceRev ? (self.rev or self.dirtyRev or "dirty"), shipPkgs ? pkgs, shipMpvPkgs ? mpvPkgs }: rec {
    dev = pieces { p = pkgs; mpv = mpvPkgs; inherit version; };
    ship = pieces { p = shipPkgs; mpv = shipMpvPkgs; inherit version; };
    inherit (dev) godot-prim video prim-native prim;

    content = pkgs.runCommand "prim-content" {
      nativeBuildInputs = with pkgs; [ python3 patchelf binutils glibc.bin ];
    } ''
      mkdir -p $out
      python3 -I ${clientSrc}/tools/client_pack.py --client ${clientSrc}/client --godot ${dev.godot-prim}/bin/godot \
        --mpv ${dev.video}/mpv --video-ext ${dev.video}/bin --native-so ${dev.prim-native}/lib/libprim_native.so --out $out/prim.pck
    '';

    binaries = pkgs.runCommand "prim-binaries-${version}" {
      nativeBuildInputs = with pkgs; [ python3 patchelf binutils glibc.bin stdenv.cc ];
    } ''
      mkdir rel
      ln -s ${ship.prim}/bin/prim rel/prim
      ln -s ${ship.prim-native}/lib/libprim_native.so rel/libprim_native.so
      python3 -I ${toolsSrc}/tools/package-prim.py --layer binaries --release rel --engine ${ship.godot-prim} \
        --mpv ${ship.video}/mpv --video-ext ${ship.video}/bin --version ${version} --out "$TMPDIR/tree"
      cp -r "$TMPDIR/tree" $out
    '';

    package = pkgs.runCommand "prim-linux-${version}" {
      nativeBuildInputs = with pkgs; [ python3 binutils patchelf glibc.bin ];
    } ''
      python3 -I ${finishSrc}/tools/package-finish.py ${binaries} $out --pck ${content}/prim.pck --source-sha ${sourceRev}
    '';
  };
  default = release { };
in {
  packages.${system} = {
    inherit (default) godot-prim video prim prim-native content binaries package;
  };
  lib.${system}.release = release;
}
