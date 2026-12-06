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

  # ---- engine
  godot-prim = import "${engineSrc}/build-support/godot" { inherit pkgs; };

  # ---- video runtime: the extension (cmake, godot-cpp in the submodule) and the mpv it loads
  video = pkgs.stdenv.mkDerivation {
    pname = "prim-video";
    version = "0";
    src = videoSrc;
    nativeBuildInputs = with pkgs; [ cmake ninja python3 git pkg-config ];
    buildInputs = [ pkgs.vulkan-headers ];
    cmakeFlags = [
      "-DMPV_DIR=${mpvPkgs.mpv.dev}"
      "-DCMAKE_BUILD_TYPE=Release"
      "-DGODOTCPP_BUILD_PROFILE=${videoSrc}/build_profile.json"
      "-DGODOTCPP_TARGET=template_debug"
    ];
    installPhase = ''
      runHook preInstall
      mkdir -p $out/bin
      cp bin/libmpv_zero.linux.*.so $out/bin/
      ln -s ${mpvPkgs.mpv} $out/mpv
      runHook postInstall
    '';
  };

  # ---- Rust: one dependency build shared by `prim` and `prim_native`
  craneLib = crane.mkLib pkgs;
  rustCommon = {
    src = rustSrc;
    strictDeps = true;
    doCheck = false;
    nativeBuildInputs = with pkgs; [ pkg-config cmake clang ];
    buildInputs = with pkgs; [ opus openssl alsa-lib ];
    LIBCLANG_PATH = "${pkgs.libclang.lib}/lib";
    cargoExtraArgs = "--locked";
  };
  cargoArtifacts = craneLib.buildDepsOnly (rustCommon // {
    pname = "prim-deps";
    version = "0";
    cargoExtraArgs = "--locked -p prim -p prim_native";
  });

  release = { version ? "0.4.0-dev", sourceRev ? (self.rev or self.dirtyRev or "dirty") }: rec {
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

    content = pkgs.runCommand "prim-content" {
      nativeBuildInputs = with pkgs; [ python3 patchelf glibc.bin ];
    } ''
      mkdir -p $out
      python3 -I ${clientSrc}/tools/client_pack.py --client ${clientSrc}/client --godot ${godot-prim}/bin/godot \
        --mpv ${video}/mpv --video-ext ${video}/bin --native-so ${prim-native}/lib/libprim_native.so --out $out/prim.pck
    '';

    binaries = pkgs.runCommand "prim-binaries-${version}" {
      nativeBuildInputs = with pkgs; [ python3 patchelf binutils glibc.bin stdenv.cc ];
    } ''
      mkdir rel
      ln -s ${prim}/bin/prim rel/prim
      ln -s ${prim-native}/lib/libprim_native.so rel/libprim_native.so
      python3 -I ${toolsSrc}/tools/package-prim.py --layer binaries --release rel --engine ${godot-prim} \
        --mpv ${video}/mpv --video-ext ${video}/bin --version ${version} --out "$TMPDIR/tree"
      cp -r "$TMPDIR/tree" $out
    '';

    package = pkgs.runCommand "prim-linux-${version}" {
      nativeBuildInputs = [ pkgs.python3 ];
    } ''
      python3 -I ${finishSrc}/tools/package-finish.py ${binaries} $out --pck ${content}/prim.pck --source-sha ${sourceRev}
    '';
  };
  default = release { };
in {
  packages.${system} = {
    inherit godot-prim video;
    inherit (default) prim prim-native content binaries package;
  };
  lib.${system}.release = release;
}
