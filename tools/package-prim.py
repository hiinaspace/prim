#!/usr/bin/env python3
"""Assemble the installable Linux x86_64 tree of the new stack (no Nix needed to run it).

  nix develop -c tools/package-prim.py --release target/release --engine /nix/store/...-godot-4.7.2-stable \
      --mpv MPV_OUT --video-ext BUILD_DIR/bin --out dist/prim-linux --version 0.4.0-beta.1

Layout of OUT (this is what Velopack packs; `prim` is the main exe):
  prim                          release build, multi-call (`prim play` starts the client)
  engine/prim-engine            the patched Godot binary (it runs a .pck with --main-pack): the template_release
                                runtime in a portable package, the editor build only for the unflagged dev packages
  engine/lib/                   the shared libraries the engine brings (flat; RUNPATH $ORIGIN)
  engine/libprim_native.so      the GDExtension (found beside the engine; its res:// path is a fallback)
  engine/libmpv_zero.*.so       the video extension; engine/bin/linux/ holds libmpv and what only it needs
  client/prim.pck               the room client (pack-only export of client/)
  licenses/, package-info.json

Dynamic linking: nothing is linked to the builder's glibc. The interpreter is the host's
(/lib64/ld-linux-x86-64.so.2), so the host glibc must be at least package-info.json's
`min_host_glibc`; every other library is either bundled (RUNPATH, no store paths) or one of
HOST_LIBS, which are left to the system on purpose (they read system config, talk to system
daemons or load GPU drivers). Needs patchelf, strip, ldd, readelf from the builder's shell.
"""
import argparse, hashlib, json, os, re, shutil, subprocess, sys, tempfile
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parent))  # python -I drops the script dir; version_marker and client_pack live beside this file

ROOT = Path(__file__).resolve().parents[1]

# Left to the host (names without the version suffix). glibc family: the host's own.
GLIBC = re.compile(r"^(ld-linux.*|libc\.so.*|libm\.so.*|libdl\.so.*|libpthread\.so.*|librt\.so.*|libresolv\.so.*|"
                   r"libutil\.so.*|libnsl\.so.*|libanl\.so.*|libmvec\.so.*|libnss_.*|libcrypt\.so.*|linux-vdso.*)$")
HOST = re.compile(r"^(libasound|libpulse|libpulse-simple|libpulsecommon-[0-9.]+|libfontconfig|libX11|libX11-xcb|libXext|libXcursor|libXinerama|libXi|libXrandr|"
                  r"libXrender|libXfixes|libXau|libXdmcp|libXss|libXtst|libXxf86vm|libxcb[a-z0-9-]*|libudev|libdbus-1|"
                  r"libsystemd|libEGL|libGL|libGLX|libGLdispatch|libgbm|libdrm|libpipewire-[0-9.]+|libvulkan)\.so")
RAW_FILES = ["room/greybox.glb"]
PRIVATE_SONAMES = ["libmpg123.so.0"]
INTERP = "/lib64/ld-linux-x86-64.so.2"


# Known nix-only paths compiled into libraries we ship, besides the store prefix. Each entry: the file name it comes from,
# the literal, and what replaces it (same length). The literal must start at a byte that cannot continue a path
# (NUL or the start of the file), so a URL or a longer path that merely contains it is not touched. Anything else that
# names /nix stays in the file on purpose: tools/check-no-nix.py fails on it and a person decides.
#   libcrypto.so.*   openssl's fallback certificate directory, the nix profile (a profile that does not exist on a host)
KNOWN_NIX_LITERALS = [
    (re.compile(r"^libcrypto\.so(\..*)?$"), b"/nix/var/nix/profiles/default/", b"/var/empty///profiles/default/"),
]


def scrub_nix_paths(name: str, data: bytes) -> tuple[bytes, int]:
    """The store prefix everywhere (as the package always did), plus the known literals above. Returns (data, count)."""
    n = data.count(b"/nix/store/")
    data = data.replace(b"/nix/store/", b"/var/empty/")
    for fname, lit, repl in KNOWN_NIX_LITERALS:
        assert len(lit) == len(repl)
        if fname.match(name):
            pat = re.compile(rb"(?:^|(?<=\x00))" + re.escape(lit))
            data, k = pat.subn(lambda m: repl, data)
            n += k
    return data, n


def run(*a, **k):
    return subprocess.run([str(x) for x in a], check=True, text=True, **k)


def out(*a):
    return subprocess.check_output([str(x) for x in a], text=True).strip()


def needed(p: Path) -> list[str]:
    return [n for n in out("patchelf", "--print-needed", p).splitlines() if n]


def ldd_map(p: Path) -> dict[str, Path]:
    m = {}
    for line in subprocess.run(["ldd", str(p)], text=True, capture_output=True).stdout.splitlines():
        g = re.match(r"\s*(\S+) => (/\S+)", line)
        if g:
            m[g.group(1)] = Path(g.group(2))
    return m


def closure(seeds: list[Path]) -> tuple[dict[str, Path], set[str]]:
    """name -> real file of every bundled library reachable from seeds, plus the host-left names."""
    found: dict[str, Path] = {}
    host: set[str] = set()
    paths: dict[str, Path] = {}
    queue = list(seeds)
    seen = set()
    while queue:
        f = queue.pop()
        if f in seen:
            continue
        seen.add(f)
        paths.update(ldd_map(f))
        for n in needed(f):
            if GLIBC.match(n):
                continue
            if HOST.match(n):
                host.add(n)
                continue
            if n.startswith("/"):
                p = Path(n)
                n = p.name
                paths.setdefault(n, p)
            if n in found:
                continue
            src = paths.get(n)
            if src is None:
                sys.exit(f"{f.name}: cannot resolve {n}")
            found[n] = src.resolve()
            queue.append(found[n])
    return found, host


WEAKENED: dict[str, list[str]] = {}


def fix(p: Path, rpath: str | None, interp: bool = False, strip: bool = True) -> None:
    p.chmod(0o755)
    weakened = weaken_new_versions(p, FLOOR)
    if weakened:
        WEAKENED[p.name] = sorted(set(weakened))
    if strip:
        subprocess.run(["strip", "--strip-unneeded", str(p)], capture_output=True)
    for n in needed(p):
        if n.startswith("/"):
            run("patchelf", "--replace-needed", n, Path(n).name, p)
    if rpath is None:
        run("patchelf", "--remove-rpath", p)
    else:
        run("patchelf", "--set-rpath", rpath, p)
    if interp:
        run("patchelf", "--set-interpreter", INTERP, p)


def weaken_new_versions(p: Path, floor: tuple[int, int]) -> list[str]:
    """Mark every glibc version requirement above `floor` (and the GLIBC_ABI_* tags) as weak in the
    file's .gnu.version_r, so an older glibc loads it instead of refusing at start-up. Symbols that
    really need such a version are dealt with beforehand (compat()); the rest were only markers."""
    import struct
    b = bytearray(p.read_bytes())
    if b[:4] != b"\x7fELF" or b[4] != 2:
        return []
    shoff, = struct.unpack_from("<Q", b, 0x28)
    shentsize, shnum = struct.unpack_from("<HH", b, 0x3A)
    secs = [struct.unpack_from("<IIQQQQIIQQ", b, shoff + i * shentsize) for i in range(shnum)]
    changed = []
    for (_n, typ, _f, _a, off, _sz, link, info, _al, _es) in secs:
        if typ != 0x6ffffffe:  # SHT_GNU_verneed
            continue
        stroff = secs[link][4]
        pos = off
        for _ in range(info):
            _ver, cnt, _file, aux, nxt = struct.unpack_from("<HHIII", b, pos)
            ap = pos + aux
            for _ in range(cnt):
                _hash, flags, _other, name, anext = struct.unpack_from("<IHHII", b, ap)
                nm = bytes(b[stroff + name:b.index(0, stroff + name)]).decode()
                m = re.fullmatch(r"GLIBC_(\d+)\.(\d+)(\.\d+)?", nm)
                if (m and (int(m.group(1)), int(m.group(2))) > floor) or nm.startswith("GLIBC_ABI_"):
                    if not flags & 2:
                        struct.pack_into("<H", b, ap + 4, flags | 2)
                        changed.append(nm)
                ap += anext
                if not anext:
                    break
            pos += nxt
            if not nxt:
                break
    if changed:
        p.write_bytes(bytes(b))
    return changed


FLOOR = (2, 39)  # what we promise hosts; ubuntu 24.04
# Not in glibc 2.39 at all (added by 2.42/2.43): tools/compat/prim-compat.c provides each, and a library that
# needs one gets the shim as a dependency. Every other symbol compat() lowers must exist in glibc 2.39.
SHIMMED = {"__inet_pton_chk", "free_sized", "free_aligned_sized", "memset_explicit", "__memset_explicit_chk"}
GLIBC_FLOOR_SYMBOLS = ROOT / "tools/data/glibc-2.39-symbols.txt"  # names glibc 2.39 (FLOOR) exports


def floor_symbols() -> set[str]:
    return {l for l in GLIBC_FLOOR_SYMBOLS.read_text().split("\n") if l and not l.startswith("#")}


def too_new(p: Path) -> list[str]:
    txt = subprocess.run(["objdump", "-T", str(p)], text=True, capture_output=True).stdout
    names = []
    for line in txt.splitlines():
        m = re.search(r"\*UND\*.*\(GLIBC_(\d+)\.(\d+)\)\s+(\S+)", line)
        if m and (int(m.group(1)), int(m.group(2))) > FLOOR:
            names.append(m.group(3))
    return names


def check_shim(shim: Path) -> None:
    """The shim must define every name in SHIMMED (or lowering would bind the symbol to nothing)."""
    txt = subprocess.run(["objdump", "-T", str(shim)], text=True, capture_output=True).stdout
    defined = {l.split()[-1] for l in txt.splitlines() if l[:1].isdigit() and "*UND*" not in l}
    missing = sorted(SHIMMED - defined)
    if missing:
        sys.exit(f"{shim} does not define {', '.join(missing)}: tools/compat/prim-compat.c and SHIMMED disagree")


def compat(p: Path, shim: str) -> list[str]:
    """Lower a library's glibc floor: bind the too-new symbol versions to whatever the host has.
    Dropping the version only works if a glibc at FLOOR has the symbol: otherwise the library loads on
    the build host and fails on Ubuntu 24.04 with `undefined symbol`. So a symbol is lowered only when it
    is shimmed or exists in glibc FLOOR; any other is a build error (add it to tools/compat/prim-compat.c)."""
    done = []
    known = floor_symbols()
    for name in too_new(p):
        if name not in SHIMMED and name not in known:
            sys.exit(f"{p.name}: needs {name} from a glibc newer than {FLOOR[0]}.{FLOOR[1]}, which the oldest host does not have: "
                     f"provide it in tools/compat/prim-compat.c and add it to SHIMMED in tools/package-prim.py")
        p.chmod(p.stat().st_mode | 0o200)  # copied out of the nix store: read-only
        run("patchelf", "--clear-symbol-version", name, p)
        if name in SHIMMED:
            run("patchelf", "--add-needed", shim, p)
        done.append(f"{p.name}:{name}")
    return done


def glibc_floor(files: list[Path]) -> str:
    """Highest GLIBC_x.y the files ask of the host (undefined symbols only)."""
    best = (0, 0)
    for f in files:
        txt = subprocess.run(["objdump", "-T", str(f)], text=True, capture_output=True).stdout
        for line in txt.splitlines():
            if "*UND*" in line:
                for m in re.finditer(r"GLIBC_(\d+)\.(\d+)", line):
                    best = max(best, (int(m.group(1)), int(m.group(2))))
    return f"{best[0]}.{best[1]}"


MARKER_SUFFIX = ".package-prim-out"  # a sibling file, so the marker is not part of the package
# Where the friends launcher packer writes (tools/pack-launcher.py): never ours to clear.
FRIENDS_DIRS = (".local/launcher-releases", ".local/launcher-tools", "launcher/releases")


def marker_of(dest: Path) -> Path:
    return dest.parent / (dest.name + MARKER_SUFFIX)


def safe_out(out: Path) -> Path:
    """The output directory is cleared only when it is empty or a previous run of this tool made it."""
    dest = out.resolve()
    for bad in FRIENDS_DIRS:
        b = (ROOT / bad).resolve()
        if dest == b or b in dest.parents or dest in b.parents:
            sys.exit(f"refusing --out {dest}: it is, or holds, the friends packer's directory {b}")
    if dest == Path(dest.anchor) or dest == Path.home().resolve() or dest == ROOT or dest in ROOT.parents or (dest / ".git").exists():
        sys.exit(f"refusing --out {dest}: not a package output directory")
    if dest.exists():
        if not dest.is_dir():
            sys.exit(f"--out {dest} is a file")
        if any(dest.iterdir()) and not marker_of(dest).is_file():
            sys.exit(f"refusing to clear {dest}: it is not empty and was not made by this tool (no {marker_of(dest).name} beside it); use a new or empty directory")
        shutil.rmtree(dest)
    dest.mkdir(parents=True)
    marker_of(dest).write_text("made by tools/package-prim.py; the directory beside it may be cleared by it\n")
    return dest


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--release", required=True, help="cargo target/release")
    ap.add_argument("--engine", required=True, help="store path of the patched Godot (has libexec/ and bin/)")
    ap.add_argument("--mpv", required=True, help="#mpv output (lib/libmpv.so.2)")
    ap.add_argument("--video-ext", required=True, help="cmake build bin/ with libmpv_zero.linux.*.so")
    ap.add_argument("--out", required=True)
    ap.add_argument("--version", required=True)
    ap.add_argument("--sample-avatar", action="store_true", help="keep client/avatar/models in the pack (off by default)")
    ap.add_argument("--source-sha", default=os.environ.get("PRIM_SOURCE_SHA"), help="commit the tree was built from (default: git HEAD; not recorded with --layer binaries)")
    ap.add_argument("--keep-scratch", action="store_true")
    ap.add_argument("--compat-lib", help="a prebuilt libprim-compat.so (tools/compat/prim-compat.c); default: compile it with the host cc")
    ap.add_argument("--pck", help="use this prebuilt client pack (the flake's `content` output) instead of exporting one")
    ap.add_argument("--engine-binary", default="godot.linuxbsd.editor.x86_64",
                    help="file name under ENGINE/libexec to ship as engine/prim-engine (the flake passes the runtime build's passthru.binary)")
    ap.add_argument("--portable-engine", action="store_true",
                    help="the engine is the SDK build (nix/engine-portable.nix): it dlopens libvulkan.so.1 by name, so it must hold no vulkan-loader store path to rewrite")
    ap.add_argument("--layer", choices=["all", "binaries"], default="all",
                    help="binaries: everything but client/prim.pck and the source revision (the layer that does not change when only client/ does; tools/package-finish.py completes it)")
    ap.add_argument("--source-client-out", help="also leave the imported client source tree (extensions staged, sample avatar out) here, for tools/test-package.py --src-client; not part of the package")
    a = ap.parse_args()
    if not a.pck and a.layer != "binaries" and "editor" not in a.engine_binary:
        sys.exit(f"--engine-binary {a.engine_binary} cannot export the client pack (--export-pack needs the editor build): "
                 "pass --pck (the flake's `content` output) or an engine with the editor binary")
    dest = safe_out(Path(a.out))
    for d in ("engine/lib", "engine/bin/linux", "client", "licenses"):
        (dest / d).mkdir(parents=True)
    rel = Path(a.release)
    scratch = Path(tempfile.mkdtemp(prefix="package-prim-"))

    # --- prim: the host's loader, host libasound and libgcc_s; nothing of ours to find at run time
    shutil.copy2(rel / "prim", dest / "prim")
    fix(dest / "prim", None, interp=True)

    # --- engine and its libraries
    eng_real = Path(a.engine) / "libexec" / a.engine_binary
    eng_real.is_file() or sys.exit(f"no engine binary {a.engine_binary} under {a.engine}/libexec")
    native_real = rel / "libprim_native.so"
    shutil.copy2(eng_real, dest / "engine/prim-engine")
    shutil.copy2(native_real, dest / "engine/libprim_native.so")
    libs, host = closure([eng_real, native_real])

    # --- video runtime: stage-video resolves libmpv's closure (the same walk, kept as the one source)
    vid = scratch / "video/bin/linux"
    run(sys.executable, ROOT / "tools/stage-video.py", "--mpv", a.mpv, "--ext", a.video_ext, "--dest", vid)
    exts = sorted(vid.glob("libmpv_zero.linux.*.so"))
    for e in exts:  # the extension itself sits beside the engine (a GDExtension's exe-dir fallback)
        shutil.move(e, dest / "engine" / e.name)
    (scratch / "video/bin/libmpv_zero.gdextension").exists() or sys.exit("stage-video wrote no .gdextension")
    for name, src_ in libs.items():
        shutil.copy2(src_, dest / "engine/lib" / name)
    clashes = []
    for f in sorted(vid.iterdir()):
        if f.name == "stage-video.json":
            continue
        if HOST.match(f.name) or GLIBC.match(f.name):
            host.add(f.name)
            continue
        twin = dest / "engine/lib" / f.name
        if twin.exists():
            clashes.append(f.name)  # both closures need it: one copy in lib/ serves both (same pinned nixpkgs)
            continue
        shutil.copy2(f, dest / "engine/bin/linux" / f.name)
    if a.compat_lib:  # the flake builds the shim with the shipping toolchain (release { shipPkgs })
        shim = Path(a.compat_lib)
    else:
        shim = scratch / "libprim-compat.so"
        run("cc", "-shared", "-fPIC", "-O2", "-o", shim, ROOT / "tools/compat/prim-compat.c")
    check_shim(shim)
    shutil.copy2(shim, dest / "engine/lib/libprim-compat.so")
    for f in dest.rglob("*"):  # everything staged was copied out of the nix store (read-only); the rewrites below need to write
        if f.is_file() and not f.is_symlink():
            f.chmod(f.stat().st_mode | 0o200)
    lowered = []
    top = [dest / "prim", dest / "engine/prim-engine", dest / "engine/libprim_native.so"] + sorted(dest.glob("engine/libmpv_zero.*.so"))
    for f in sorted((dest / "engine/lib").iterdir()) + sorted((dest / "engine/bin/linux").iterdir()) + top:
        if f.name != "libprim-compat.so":
            lowered += compat(f, "libprim-compat.so")
    # Host libraries (libpulse -> libsndfile) load the host's own copy of these first, and a loaded
    # SONAME wins over our RUNPATH; the bundled consumer then hits an older ABI. Give ours a private name.
    for old in PRIVATE_SONAMES:
        for d in ("engine/lib", "engine/bin/linux"):
            f = dest / d / old
            if f.exists():
                new = old.replace("lib", "libprim-", 1)
                f.rename(f.with_name(new))
                run("patchelf", "--set-soname", new, f.with_name(new))
                for g in sorted((dest / "engine/lib").iterdir()) + sorted((dest / "engine/bin/linux").iterdir()):
                    if g.is_file() and not g.is_symlink() and g.read_bytes()[:4] == b"\x7fELF" and old in needed(g):
                        run("patchelf", "--replace-needed", old, new, g)
    for f in sorted((dest / "engine/lib").iterdir()):
        fix(f, "$ORIGIN")
    for f in sorted((dest / "engine/bin/linux").iterdir()):
        fix(f, "$ORIGIN:$ORIGIN/../../lib")
    for e in sorted(dest.glob("engine/libmpv_zero.*.so")):
        fix(e, "$ORIGIN/lib:$ORIGIN/bin/linux")
    fix(dest / "engine/prim-engine", "$ORIGIN/lib", interp=True)
    fix(dest / "engine/libprim_native.so", "$ORIGIN/lib")

    # --- compiled-in directories of the Nix builds (config, plugin and data dirs) name store paths that
    # do not exist off Nix. Point them at /var/empty, same length, so nothing refers to /nix and a
    # lookup there simply finds nothing (the hosts' own search paths apply instead).
    scrubbed = {}
    # The engine's Vulkan loader lookup is the loader's store path, then the dev name "libvulkan.so"
    # (only present where the -dev package is installed). Make the first try the runtime name every
    # distribution ships; same length, NUL padded.
    eng = dest / "engine/prim-engine"
    blob = eng.read_bytes()
    pat = re.compile(rb"/nix/store/[a-z0-9]{32}-vulkan-loader-[^\0]*/lib/libvulkan\.so\0")
    hits = pat.findall(blob)
    if a.portable_engine:
        if hits:
            sys.exit(f"the portable engine must not name a store vulkan loader, found {len(hits)} such paths")
    elif len(hits) != 1:
        sys.exit(f"expected one vulkan-loader path in the engine, found {len(hits)}")
    else:
        eng.write_bytes(pat.sub(lambda m: b"libvulkan.so.1".ljust(len(m.group(0)), b"\0"), blob))
    for f in sorted(dest.rglob("*")):
        if f.is_file() and not f.is_symlink() and f.stat().st_size > 4:
            with f.open("rb") as fh:
                if fh.read(4) != b"\x7fELF":
                    continue
            data = f.read_bytes()
            new, n = scrub_nix_paths(f.name, data)
            if n:
                f.write_bytes(new)
                scrubbed[str(f.relative_to(dest))] = n
    # --- the client pack (tools/client_pack.py); a binaries-layer build leaves it to the content layer
    if a.pck:
        shutil.copy2(a.pck, dest / "client/prim.pck")
    elif a.layer != "binaries":
        import client_pack
        client_pack.export_pack(client=ROOT / "client", godot=Path(a.engine) / "bin/godot", mpv=Path(a.mpv), video_ext=Path(a.video_ext),
                                native_so=native_real, out_pck=dest / "client/prim.pck", sample_avatar=a.sample_avatar, scratch=scratch / "pack",
                                source_client_out=safe_out(Path(a.source_client_out)) if a.source_client_out else None)
    # --- licences and notices that exist in the tree
    for rel_, to in [("UNLICENSE", "UNLICENSE"), ("LICENSES.md", "LICENSES.md"), ("docs/LICENSING_PLAN.md", "LICENSING_PLAN.md"),
                     ("native/viseme-model/LICENSE", "viseme-model-LICENSE-Apache-2.0"),
                     ("native/viseme-model/NOTICE.md", "viseme-model-NOTICE.md"),
                     ("native/viseme-model/THIRD_PARTY_NOTICES.md", "viseme-model-THIRD_PARTY_NOTICES.md"),
                     ("crates/prim-voice/NOTICE-nnnoiseless.md", "nnnoiseless-NOTICE.md"),
                     ("client/addons/vrm/LICENSE", "vrm-addon-LICENSE"),
                     ("client/addons/Godot-MToon-Shader/LICENSE", "MToon-LICENSE"),
                     ("client/addons/renik/LICENSE.txt", "renik-LICENSE.txt"),
                     ("dependencies/godot-libmpv-zero/LICENSE.md", "godot-libmpv-zero-LICENSE.md"),
                     ("dependencies/godot-network-audio/LICENSE", "godot-network-audio-LICENSE")]:
        s = ROOT / rel_
        if s.exists():
            shutil.copy2(s, dest / "licenses" / to)
    if a.sample_avatar and a.layer != "binaries":
        shutil.copy2(ROOT / "client/avatar/models/ATTRIBUTION.md", dest / "licenses/avatar-ATTRIBUTION.md")
    sha = None if a.layer == "binaries" else (a.source_sha or out("git", "-C", ROOT, "rev-parse", "HEAD"))
    store_names = sorted({p.parts[3] for p in list(libs.values()) + [eng_real, Path(a.mpv).resolve()] if p.parts[:3] == ("/", "nix", "store")} if False else
                         {Path(*p.parts[:4]).name for p in list(libs.values()) + [eng_real] if p.parts[:3] == ("/", "nix", "store")})
    (dest / "licenses/BUNDLED_COMPONENTS.txt").write_text(
        "Components bundled in engine/lib and engine/bin/linux, by the name of the build they were copied from.\n"
        "The mpv/ffmpeg/libplacebo build is GPL (docs/LICENSING_PLAN.md); recipes and patches are in the Prim source\n"
        f"at the revision recorded in package-info.json (dependencies/godot-libmpv-zero, build-support/godot).\n\n" + "\n".join(store_names) + "\n")
    # --- facts
    elfs = [f for f in sorted(dest.rglob("*")) if f.is_file() and f.read_bytes()[:4] == b"\x7fELF"]
    info = {"version": a.version, "source_sha": sha, "min_host_glibc": glibc_floor(elfs),
            "host_libraries": sorted(h for h in host if not h.startswith("libpulsecommon")),  # libpulse finds its own private library "interpreter": INTERP,
            "glibc_symbol_versions_lowered": sorted(lowered), "glibc_version_tags_made_weak": WEAKENED, "store_paths_scrubbed_in": scrubbed, "sample_avatar_in_pack": bool(a.sample_avatar), "libs_shared_by_engine_and_video": sorted(clashes),
            "bytes": sum(f.stat().st_size for f in dest.rglob("*") if f.is_file())}
    (dest / "package-info.json").write_text(json.dumps(info, indent=1, sort_keys=True) + "\n")
    if not a.keep_scratch:
        shutil.rmtree(scratch, ignore_errors=True)
    # The version is part of the binary (PRIM_PACKAGE_VERSION at cargo build time); a package labelled
    # one version around a binary built as another would defeat every update check.
    import version_marker
    bad = version_marker.check(dest / "prim", a.version)
    if bad:
        sys.exit(bad)
    chk = subprocess.run([sys.executable, str(ROOT / "tools/check-no-nix.py"), "--strict-home", str(dest)], text=True, capture_output=True)
    sys.stdout.write("\n".join(l for l in chk.stdout.splitlines() if not l.startswith("warn ")) + "\n")
    if chk.returncode != 0:
        sys.exit("check-no-nix failed: the package is not self-contained (left in place for inspection, not to be packed)")
    print(f"packaged {dest}: {info['bytes'] / 1e6:.0f} MB, min host glibc {info['min_host_glibc']}, "
          f"{len(info['host_libraries'])} host libraries")


if __name__ == "__main__":
    main()
# layer-check
