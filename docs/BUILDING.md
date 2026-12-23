# Building prim

The supported helper targets Linux x86-64. Install Git and Nix with the `nix-command`
and `flakes` experimental features enabled (for example, `experimental-features =
nix-command flakes` in your Nix configuration). Use a native Linux filesystem for
build outputs and a Vulkan-capable driver for the rendered application. A headset
is optional for desktop development; audio tests also need a PulseAudio-compatible
server. The build downloads pinned sources and runtimes from the network.

Once repository access is available:

```sh
git clone --recurse-submodules https://github.com/hiinaspace/prim.git
cd prim
./build.sh
./run.sh --desktop
```

For an existing clone, use `git submodule update --init --recursive` to initialize
missing dependencies. Source builds require no production signing key, maintainer
notes or prebuilt friends package. The [publication check](PUBLICATION_PLAN.md) built an isolated checkout with four
jobs and existing Nix/download caches. Source, native outputs and imported assets
used roughly 4.5 GiB before extra test/package artifacts; the Nix store and download
caches require additional space. A cold patched-engine build will take longer.

The prototype expects the paired Godot build with the three interop/lifetime
patches in `dependencies/godot-libmpv-zero/patches/godot` plus
`build-support/godot/0004-restartable-openxr.patch`,
`build-support/godot/0005-restore-stereo-on-xr-reentry.patch`,
`build-support/godot/0006-companion-overlay.patch`,
`build-support/godot/0007-steamvr-vulkan-interop.patch`, and
`build-support/godot/0008-camera-override-projection.patch` (the Fit mirror's
`Camera3D.override_projection`; dropped when Prim moves to Godot 4.8), and
`build-support/godot/0009-frame-views-located.patch` (`RenderingServer.frame_views_located`, the point
after the XR views are located; the Fit mirror builds its cameras there), and
`build-support/godot/0010-wayland-wake-events-thread-on-exit.patch` (upstream pull request #123946, the
Wayland events thread hanging on exit; dropped when Prim moves to an engine that has it); stock Godot is not a
supported runtime for this build.

## Local build and launch helper

On Linux x86-64 with Nix, run `./build.sh` from this checkout (or invoke it by
absolute path). It enters the project's development shell, initializes missing
submodules, resolves the patched Godot and Steam Audio builds, builds missing mpv dependencies, builds
and stages the C++ and Rust extensions, fetches verified media and viseme
runtimes, then imports the Godot project. `JOBS=8 ./build.sh` changes C++ build
parallelism. Existing dependency working trees and lobby secrets are preserved.
Godot and Steam Audio derivations are always resolved so new local patches cannot
be skipped; unchanged Nix outputs are reused. Other staged dependencies are reused; use
`./build.sh --refresh-deps` to rebuild them from the pinned flake after dependency
changes. A first build or dependency refresh can take substantially longer.

Run `./run.sh` to try VR with a desktop fallback, `./run.sh --desktop`
to start in desktop mode (Enter VR remains available), or `./run.sh --editor` for the patched editor. The launcher sets
libmpv and media-helper paths and enters the same Nix shell. It does not rebuild;
repeat `./build.sh` after native changes. GDScript changes need only a restart.
Use `./run.sh --desktop --test-vrm /path/model.vrm` for an isolated offline
private-avatar comparison; see [avatars](AVATARS.md#private-vrm-comparison-local-development-only).
For the runtime-import proof (original bytes, no editor import), use
`./run.sh --desktop --runtime-vrm /path/model.vrm`. This previews the file offline;
choose a bundled avatar to connect again. See [avatars](AVATARS.md#runtime-vrm-import-proof).
Additional arguments go to Godot, for example:

```sh
./run.sh --desktop --quit-after 90
```

This smoke needs a display and a Vulkan rendering device. The full application
is not a headless media runtime: `--headless` disables the rendering device and
the video probe reports an error, even if Godot exits with status zero. Headless
editor import and selected script fixtures are separate checks.

A new checkout gets a random private lobby secret if none exists. Peers must
share that same private file to discover each other. These helpers build a local
Linux development tree; distribution packaging and Windows builds remain the
separate workflows below.

## Linux

The video dependency's flake exports `godot-interop`, `mpv`, and `steam-audio`.
Build these once and retain their output paths; the prim development shell supplies
Cargo, CMake, Ninja, media fixture tools, bindgen, and Rust LLVM utilities.

```sh
./tools/build-godot.sh
nix build ./dependencies/godot-libmpv-zero#mpv -o .local/mpv
nix build ./dependencies/godot-libmpv-zero#mpv.dev -o .local/mpv
./tools/build-steam-audio.sh
nix develop
cargo build
cmake -S dependencies/godot-libmpv-zero -B .local/video-build -G Ninja \
  -DMPV_DIR="$PWD/.local/mpv-dev" -DCMAKE_BUILD_TYPE=Release
cmake --build .local/video-build -j4
```

Stage the video GDExtension descriptor and compiled library into `project/bin`
and `project/bin/linux`, respectively. Put the Steam Audio output (its `bin` and
`icons` directories) under `project/addons/godot-steam-audio`. The native prim
library is `target/debug/libprim_native.so`; `tools/stage-linux.sh` can also copy
these from an already-staged video demo using `PRIM_VIDEO_PROJECT`.

For an isolated development room, generate the lobby input once; distribute the
same value privately to the builds participating in that test:

```sh
python3 - <<'PY'
import json, os, secrets
path = 'project/private_lobby.json'
fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
with os.fdopen(fd, 'w') as f:
    json.dump({'secret': secrets.token_hex(32)}, f)
PY
```

Do not commit that local file. Export presets include it in PCKs, so anyone with
such a package can obtain its room configuration; this is not a private-membership
guarantee for the official shared lobby. See [lobby policy](../CONTRIBUTING.md#releases-compatibility-and-the-shared-lobby).
The initial
native descriptor is created by `tools/stage-linux.sh`; compatibility is Godot 4.7.

```sh
python3 tools/fetch-media-tools.py
python3 tools/package-linux.py --godot "$GODOT" --mpv "$LIBMPV_ZERO_MPV_LIBRARY"
```

Set `GODOT` to the patched editor executable and `LIBMPV_ZERO_MPV_LIBRARY` to the
patched shared library. These are local environment settings, not project data.
The Linux bundler copies ELF dependencies and launches through its included glibc
loader; graphics drivers and the OpenXR runtime still come from the host. It has
been tested locally, not across every Linux distribution.

## Windows cross-build

The initial cross-build uses MinGW-w64 GCC 15.3 with mcfgthread 2.4.2, Rust 1.96.0
with `x86_64-pc-windows-gnu`, and the pinned MSYS2 package set in
`build-support/windows-packages.json`. `tools/fetch-windows-packages.py` verifies
and extracts that sysroot under `.local/windows/msys`. Run it **before** installing
the patched libplacebo/mpv into the same sysroot. Retain the package cache.

These are the tested recipe stages; compiler paths are supplied locally:

1. Use the pinned nixpkgs `pkgsCross.mingwW64.stdenv.cc` and
   `pkgsCross.mingwW64.windows.mcfgthreads`. Provide the latter's include/lib
   directories to the cross compiler. The compiler prefix must include `gcc-ar`
   and `gcc-ranlib` from the underlying GCC package as well as the normal tools.
   Cross compiler wrappers must clear the host `NIX_CFLAGS_COMPILE` and
   `NIX_LDFLAGS`; add the Windows sysroot's include/lib directories instead.
2. Copy the pinned Godot 4.7.2 source from nixpkgs; apply the three media Godot patches,
   then `build-support/godot/0004-restartable-openxr.patch`,
   `build-support/godot/0005-restore-stereo-on-xr-reentry.patch`,
   `build-support/godot/0006-companion-overlay.patch`,
   `build-support/godot/0007-steamvr-vulkan-interop.patch`, and
   `build-support/godot/0008-camera-override-projection.patch`, and
   `build-support/godot/0009-frame-views-located.patch`, and
   `build-support/godot/0010-wayland-wake-events-thread-on-exit.patch`. The overlay hook is optional
   at runtime; SteamVR continues to use an ordinary scene session.
   Build with `scons platform=windows arch=x86_64 target=template_debug
   use_mingw=yes use_static_cpp=yes d3d12=no opengl3=yes debug_symbols=no
   lto=none -j4`, with `MINGW_PREFIX` pointing to the cross toolchain.
   **Keep OpenGL enabled** even though prim uses Vulkan: removing it changes the
   generated class API (notably WebXR) expected by the Rust bindings.
3. Build libplacebo v7.387.0 with the dependency's libplacebo patch, recursively
   initialized source submodules, shared libraries, Vulkan/shaderc enabled,
   OpenGL/D3D11 disabled, and xxhash disabled. The latter avoids an unsysrooted
   pkg-config include path in this cross setup. Install under `/mingw64` using
   the MSYS staging directory as `DESTDIR`.
4. Build the mpv fork at `5f4d6211187375568c273262eacb44304ea618b1` (0.42.0 base; branch
   `claude/m0-mpv-042`) plus all four patches in `patches/mpv`. The Windows recipe has not been
   re-run on 0.42 (see the M0 round report). Meson options: `--prefix /mingw64 --libdir lib
   -Ddefault_library=shared -Dbuildtype=release -Dauto_features=disabled
   -Dlibmpv=true -Dcplayer=false -Dlua=luajit -Dgl=disabled -Dvulkan=enabled
   -Dshaderc=enabled -Dwin32-threads=enabled -Diconv=enabled -Dzlib=enabled`.
   Use a Meson Windows cross file with the cross compilers, pkg-config sysroot,
   and explicit Windows include/library directories. Install into the same sysroot.
5. Build godot-steam-audio `8f65c29b21c1d8cdbf2d6dbfc53c92ef95dd2a93`, SDK 4.8.1,
   and godot-cpp `4862a9dcf1471c9ea19680b9faadb5b6a9432092` using the sources,
   hashes, class profile and five patches recorded in the video dependency's
   `nix/steam-audio.nix`. Its `steam-audio-CMakeLists.txt` now supports Windows.
   Set `GODOT_CPP_SOURCE`, `STEAM_AUDIO_SDK`, `GODOTCPP_BUILD_PROFILE`, and a
   Windows CMake toolchain; link the GCC C++ runtime statically.
6. Build libmpv-zero with that CMake toolchain, the fork's development headers and
   the Windows Vulkan headers. Build prim with `cargo build --target
   x86_64-pc-windows-gnu`, setting the target linker, `CC_x86_64_pc_windows_gnu`
   and `AR_x86_64_pc_windows_gnu`. `.cargo/config.toml` disables MinGW's implicit
   auto-export: otherwise an intermediate Iroh DLL exceeds the PE export limit.
   Put Cargo output under `.local/windows/rust-build`.
7. `tools/package-windows.py` collects the engine, three extensions, mpv, Steam
   Audio SDK and transitive DLL imports from those build directories. Supply
   `--godot` (the Linux editor for export), `--objdump`, and any additional
   `--runtime-directory` containing compiler runtime DLLs. Pinned yt-dlp, Deno
   and the Microsoft runtime installer come from `tools/fetch-media-tools.py`.

The layout expected by the packaging tool is explicit in its seed map. This is a
working prototype recipe, not yet a single clean-room Windows CI derivation.
The Windows launchers set the working directory and helper-tool PATH explicitly.

### Windows engine as a flake output (W3)

`nix build .#godot-windows` cross-builds the patched engine (the same ten patches) with
nixpkgs' mingw-w64: `bin/prim-client.exe` (`template_debug`, about 82 MB) and
`prim-client.console.exe` (a wrapper that waits for the real exe; use the plain exe for
scripted runs). Cold build: about 16 minutes on the CI mirror (7 CPUs), 5.5 minutes with 12
cores. It has no libmpv-zero or Steam Audio, so the client reports "no libmpv-zero video
runtime" and has no video. Export the client PCK with any 4.7.2 editor and a Linux
`libprim_native.so` present (`--export-pack Windows prim-client.pck` from `client/`), put
`prim.exe`, `prim-client.exe`, `prim-client.pck` and `prim_native.dll` in one folder, and run
`scripts/windows-play.ps1`. `scripts/windows-smoke.ps1 -Engine ... -Bot ...` is the check.

### Quick Windows test zip (reuse a built engine)

`scripts/build-windows.sh --base DIR` produces an unpublished test zip when a full
Windows bundle already exists (`DIR` holds the patched `prim.exe`, mpv, Steam Audio
and the other DLLs). It rebuilds only the Rust extension (`nix develop .#windows`:
nixpkgs' mingw-w64 gcc and its matching windows-gnu Rust std, plus the pinned MSYS2
opus) and the PCK, adds `scripts/windows-readme.txt`, and writes
`.local/dist/prim-windows-test.zip`. Confirm `git diff <base-commit> HEAD --
build-support dependencies` is empty first, since engine and extension sources
come from the base. Under Wine, `PRIM_TEST_WINDOWS_EXE=<exported test package>
tools/test-friend-join.py` runs the `guest` (or `PRIM_TEST_WINDOWS_ROLE=host`)
as the Windows build.

## Portable Linux package: the glibc floor and the host libraries

The portable package (`nix build .#package-portable`, not yet the shipped one) uses the host's glibc. Its
Rust binaries (`prim`, `engine/libprim_native.so`) are linked with zig against glibc 2.34, and the engine is
built with Godot's glibc 2.34 SDK (`nix/sdk.nix`, `nix/engine-portable.nix`). `tools/check-glibc-floor.py` reads
each file the way the loader does and fails on a glibc version above 2.34, a library outside the lists below, or
a file it cannot read; the package derivation runs it on the finished tree
(`tools/check-portable-package.py`), so a package cannot exist without having passed.

The video runtime in the same tree (every ELF file under `engine/bin/linux`, `engine/lib` and the GDExtension
`engine/libmpv_zero.linux.*.so`) is built with the shipping nixpkgs' much newer glibc and is held to its own floor,
2.39 (Ubuntu 24.04): `tools/package-prim.py` removes the version tag of each symbol newer than that
(`compat()`), which lets the file load only if the host has the symbol. Three glibc 2.43 symbols (`free_sized`,
`free_aligned_sized`, `__memset_explicit_chk`, and `memset_explicit` beside it) are not on glibc 2.39, so
`tools/compat/prim-compat.c` provides them and the library that needs one depends on `libprim-compat.so`; any other
symbol the floor glibc lacks stops the build (`tools/data/glibc-2.39-symbols.txt` lists what 2.39 exports). The gate on
the finished tree (`check-portable-package.py --video-floor`) fails on a glibc version need above the floor (a weak-tagged
marker nothing is bound to is the packer's doing and passes), on a dependency that is neither bundled, glibc nor one of
`videoHostLibs` in `nix/dist.nix` (libvulkan, libdrm, libfontconfig), on a symbol left to those that Ubuntu 24.04 does not export (`tools/data/ubuntu-24.04-host-symbols.txt`; libass once asked for a fontconfig 2.17 function), on any unversioned undefined symbol that no bundled
library the file depends on defines, glibc 2.39 does not export and no host library could supply, and on any ELF file of the
package that no run covered. `tools/test-video-load.py`, run inside an Ubuntu 24.04 userland, loads `libmpv.so.2` and plays a short
file with `vo=null`: a pass on the build host proves nothing, it must be the old glibc. Before this the floor
gate never looked at the video files, and libglib's unresolved `free_aligned_sized` shipped. x86-64-v2 (every CPU of the last fifteen years), which the checker does not test.

What the package assumes the host supplies, and what happens when it does not. The lists live in
`nix/dist.nix` (`glibcLibs`, `hostLibs`, `engineLibs`); the Rust files and the engine differ only in ALSA.

| library | needed by | checked at build | when it is missing |
|---|---|---|---|
| glibc family (`libc.so.6`, `libm`, `libdl`, `libpthread`, `librt`, `ld-linux-x86-64.so.2`) | everything | linked (DT_NEEDED) and version-checked | not a case: the host has glibc 2.34 or newer or the loader refuses the file |
| `libasound.so.2` | `prim`, `libprim_native.so` (voice) | linked (DT_NEEDED); allowed for the Rust files only | the loader fails before `main` with "cannot open shared object file"; the engine does not link it, so a link to it on the engine is a finding |
| libstdc++, libgcc | none of the files above (the SDK links them statically); the prebuilt Steam Audio library loads the host's `libstdc++.so.6` | not allowed as a dependency; the engine must export no libstdc++ symbol | spatial audio would fail to load; prim itself starts |
| GL and Vulkan loaders (`libGL`, `libEGL`, `libvulkan.so.1`), X11 client libraries, `libudev`, `libdbus-1`, `libpulse`, `libpipewire` | the engine, at run time (`dlopen`; the file does not name them) | not covered by the checker (it cannot see `dlopen`) | the feature behind the library does not start (no window, no audio device, no input hotplug); the loader does not refuse the engine |

The Rust files may link ALSA and the engine may not, because ALSA is a link-time dependency of the voice crate
only; one list per file class keeps a new link on either side a finding.

## Which engine is which (shipped runtime, editor, debug)

The package ships a `template_release` engine, not the editor (round G1). Three engines exist in the flake and each
has one job:

| engine | flake output | what it is | used for |
|---|---|---|---|
| shipped runtime | `godot-prim-runtime` | the ten patches, Godot's glibc 2.34 SDK, `template_release`, `production=yes`; no editor, `OS.is_debug_build()` is false | `engine/prim-engine` in `package-portable` (and any later shipped package); `engine-floor-check` |
| dev editor | `godot-prim` | the same patches built with nixpkgs' toolchain as the editor | the pack export in `content` (`--import`, `--export-pack` need an editor), every test and probe (prim-try bundles, Godot press tests, `tools/test-*.py`, XR probes), `./run.sh` |
| SDK editor | `godot-prim-portable` | the runtime's SDK build with `target=editor` | not shipped, kept to compare the editor against the same toolchain |

`tools/package-prim.py --engine STORE --engine-binary NAME` ships `STORE/libexec/NAME` as `engine/prim-engine`
(the flake passes the runtime's `passthru.binary`); without `--pck` it still needs an editor binary to export the
pack and refuses a runtime. The tests and probes keep the dev editor and the debug native library on purpose: the
test and fault switches (`PRIM_FAULT`, `PRIM_MOVIE_FAULT`, `PRIM_AVATAR_LOSS`, `PRIM_AVATAR_REMOTE`; all read through
`client/avatar/test_hook.gd`) are live only when both `OS.is_debug_build()` and the native library's
`PrimRt.is_debug_build()` are true, so they are off in the shipped package for two independent reasons.
The runtime keeps the command-line path overrides (`--main-pack`, `--path`, `--scene`, `-s`) that export templates drop by
default, with `disable_path_overrides=no` in `nix/engine-portable.nix`: `prim play` starts the engine with `--main-pack`
and the package tests use `--path`. Dropping that option (ship the pack as `prim-engine.pck` beside the binary instead)
is a possible later hardening; it needs `prim play` and the tests changed together.
The video extension is built `template_debug` only (godot-cpp); `stage-video.py`'s `.gdextension` lists that one file
for the release feature as well, as the OpenVR overlay extension does.

## aarch64 cross-build (Steam Frame)

`nix develop .#aarch64` targets `aarch64-unknown-linux-gnu` by default
(`CARGO_BUILD_TARGET`). Its rustc carries the aarch64 std; the first entry
builds that compiler from source, which takes a while. Binaries use the system
loader `/lib/ld-linux-aarch64.so.1` and no Nix rpath, and the Rust code needs
glibc 2.34 at most (SteamOS on the Frame ships 2.39), so they run there as built.
The bundled Opus is built and linked statically.

```sh
nix develop .#aarch64 --command cargo build -p iroh-hello
scp target/aarch64-unknown-linux-gnu/debug/iroh-hello steamos@<frame>:/tmp/
target/debug/iroh-hello listen                       # on the PC, prints its id
ssh steamos@<frame> /tmp/iroh-hello connect <id>     # replies with arch and path
```

This shell covers plain Rust crates (voice-core, iroh-hello, future daemon
crates). The Godot extension and engine are not built for aarch64 yet.

## Checks

```sh
cargo test
cargo clippy --all-targets -- -D warnings
GODOT="$GODOT" python3 tools/test-integration.py
PRIM_TEST_PEERS=5 GODOT="$GODOT" python3 tools/test-integration.py
cargo test public_dht_discovers_host_without_address_exchange -- --ignored
```

The process integration test creates its own PulseAudio sinks and synthetic input;
it does not switch the desktop's audio defaults. It covers six peers, real video,
voice, pose, pause/seek/resume, mute/unmute and a 700 ms Godot main-thread stall.
The public DHT test contacts the public network with a fresh ephemeral test room.

Export templates disable external `--script` overrides. For packaged tests use
`tools/export-test-pack.py --platform Windows --script tests/package_smoke.gd
--output <test-package>/prim.pck --godot "$GODOT"`, keeping the regular PCK intact.
For a mixed integration test, export `tests/integration.gd` instead and set
`PRIM_TEST_WINDOWS_EXE` to that package's executable, plus an isolated
`WINEPREFIX`, when running `tools/test-integration.py`. Wine must use its builtin
Vulkan loader (`WINEDLLOVERRIDES=vulkan-1=b`); the runner sets this for its client.
Native Windows uses the normal Windows loader.

## Voice viseme runtime and checks

Lip sync runs in the `prim-viseme` crate (plain Rust, no ML crate, no ONNX Runtime).
The model file `native/viseme-model/model.onnx` is embedded in the native extension and
its float32 initializers are read at start-up; nothing else is staged or packaged for it.

```sh
cargo build
cp target/debug/libprim_native.so project/bin/linux/
```

Keep `native/viseme-model` notices with distributions; packaging copies them automatically.

```sh
python3 tools/fetch-viseme-fixture.py # requires ffmpeg; media stays in .local
PRIM_TEST_SPEECH_PCM="$PWD/.local/viseme/speech.f32" "$GODOT" --headless --path project --xr-mode off --script res://tests/visemes.gd
PRIM_VISEME_PREVIEW="$PWD/.local/viseme-preview.png" "$GODOT" --path project --xr-mode off --script res://tests/viseme_preview.gd
cargo build --example viseme_probe
python3 tools/test-viseme-reference.py .local/viseme/speech.f32 --rate 48000 --out .local/viseme/parity-48000
```

The reference check requires NumPy and Python ONNX Runtime (a dev-only oracle, never
packaged). Repeat with the fixture's 16000 and 44100 Hz files.
The evaluator itself is checked against ONNX Runtime with `tools/test-viseme-rust.py`. The regular process integration test also checks live visemes.
For packaged tests export `tests/visemes.gd` with `export-test-pack.py`, replace
`prim.pck` in a disposable test bundle, and pass the PCM fixture environment
variable (a Windows path under Wine). Templates may reject `--main-pack`.

### SteamVR background helper

`./build.sh` stages the Linux helper through `tools/build-openvr-helper.sh linux`.
For Windows, run `tools/build-openvr-helper.sh windows`; it stages the helper EXE,
OpenVR DLL and SDK license under `project/bin/windows`. Both targets use the
pinned nixpkgs OpenVR source. Windows links its C++/thread support statically.
The packagers require the helper, copy its license and include its runtime
libraries. Linux's helper uses the same private glibc loader as the main app.

The Windows Godot build needs `MINGW_PREFIX` to name a toolchain **directory**
containing `bin/x86_64-w64-mingw32-*`, not an executable prefix. Put that bin
folder on PATH as well, since windres and gcc-ar invoke companion tools. Ensure
its gcc/g++ entries use the wrappers from step 1 above; SCons selects them from
the prefix and can override command-line CC/CXX assignments.

### Experimental OpenVR peek extension

`build.sh` now includes `tools/build-openvr-overlay.sh linux`. The helper pins
upstream plus Prim's lifecycle patch and stages the extension next to the native
libraries. Windows: run `tools/build-openvr-overlay.sh windows` after preparing
the existing engine cross toolchain, then the normal Windows packager. Override
`MINGW_PREFIX` for another toolchain location. Action/binding JSON is explicitly
included in both export presets and extracted to a writable per-user directory
when SteamVR starts; do not rely on source-checkout paths in a packaged build.
See [the patch/build notes](../build-support/openvr-overlay/README.md).
