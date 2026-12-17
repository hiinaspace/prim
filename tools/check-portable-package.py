#!/usr/bin/env python3
"""The glibc floor, checked on the files of the finished portable package (what ships, after assembly).

  tools/check-portable-package.py PACKAGE --floor 2.34 --host-libs LIST --engine-libs LIST
        [--video-floor 2.39 --video-host-libs LIST --glibc-symbols FILE]

  tools/check-portable-package.py --export-check ENGINE_FILE

Runs tools/check-glibc-floor.py on exactly three files of the assembled tree, each of which must be there:
  prim, engine/libprim_native.so   may depend on the glibc family and what --host-libs adds (ALSA)
  engine/prim-engine               may depend on what --engine-libs names (the glibc family)
With --video-floor, the video runtime is held to its own floor: every ELF file under engine/bin/linux, engine/lib and
the GDExtension engine/libmpv_zero.linux.*.so, resolved against the whole engine directory (tools/check-glibc-floor.py
--scope): glibc version needs at most the video floor (weak-tagged version markers nothing is bound to are allowed, the
packer's doing), dependencies only on the bundled libraries, the glibc family and --video-host-libs, and every
unversioned undefined symbol (what a "lowered" newer-glibc symbol turns into) either defined in the tree, exported by
glibc at the floor (--glibc-symbols), or provided by a host library. Then every ELF file of the package must have been
in one of these runs: an ELF file nothing looked at is a failure, so a new file cannot ship unchecked.
A file the checker cannot read, or that is missing, fails. Exit status 0 only if every run passes.

The engine's other property is checked from the same fail-closed reader (not nm): it must export no
libstdc++/cxxabi symbol (they would interpose on the host libstdc++), and a file that yields no readable
defined dynamic symbols at all fails, so an empty inspection cannot pass. --export-check runs only that.
"""
import argparse
import importlib.util
import re
import sys
from pathlib import Path


def load_checker():
    spec = importlib.util.spec_from_file_location("check_glibc_floor", Path(__file__).with_name("check-glibc-floor.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


FORBIDDEN = re.compile(r"^(_Z(St|NSt|NKSt|N9__gnu_cxx|Sd|Ss|SaIc|Sa|So|Si)|__cxa_|_ZTVN10__cxxabiv|_ZTISt|_ZTSSt)")


def export_check(path: Path, mod) -> int:
    info = mod.analyze(path)
    if info is None or info.error or not info.dynamic:
        print(f"FAIL {path}: exports not readable ({getattr(info, 'error', '') or 'not a dynamic ELF file'})")
        return 1
    if not info.defined:
        print(f"FAIL {path}: no defined dynamic symbols could be read (an empty inspection proves nothing)")
        return 1
    bad = [n for n in info.defined if FORBIDDEN.match(n)]
    if bad:
        print(f"FAIL {path}: exported libstdc++ symbols (they would interpose on the host libstdc++):")
        for n in bad[:20]:
            print("  " + n)
        return 1
    print(f"{path}: {len(info.defined)} exported dynamic symbols, no exported libstdc++/cxxabi symbols")
    return 0


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("package", nargs="?")
    ap.add_argument("--floor")
    ap.add_argument("--host-libs")
    ap.add_argument("--engine-libs")
    ap.add_argument("--video-floor", help="glibc floor for the video runtime (engine/bin/linux, engine/lib, the GDExtension)")
    ap.add_argument("--video-host-libs", help="comma-separated host libraries the video runtime may depend on besides the glibc family and what is bundled")
    ap.add_argument("--glibc-symbols", help="names glibc at the video floor exports (tools/data/glibc-2.39-symbols.txt)")
    ap.add_argument("--host-symbols", help="names the video runtime's host libraries export on the oldest host (tools/data/ubuntu-24.04-host-symbols.txt)")
    ap.add_argument("--export-check", metavar="FILE", help="only check that FILE exports no libstdc++/cxxabi symbols")
    a = ap.parse_args(argv)
    mod = load_checker()
    if a.export_check:
        return export_check(Path(a.export_check), mod)
    if not (a.package and a.floor and a.host_libs and a.engine_libs):
        ap.error("package, --floor, --host-libs and --engine-libs are required")
    check = mod.main
    common = [a.package, "--floor", a.floor, "--glibcxx-floor", "0", "--cxxabi-floor", "0", "--only-expected"]
    rc = check(common + ["--allow-needed", a.host_libs, "--expect", "prim", "--expect", "engine/libprim_native.so"])
    rc2 = check(common + ["--allow-needed", a.engine_libs, "--expect", "engine/prim-engine"])
    rc3 = export_check(Path(a.package) / "engine/prim-engine", mod)
    rc4 = 0
    if a.video_floor:
        if not (a.video_host_libs is not None and a.glibc_symbols):
            ap.error("--video-floor needs --video-host-libs and --glibc-symbols")
        rc4 = video_check(Path(a.package), a, mod)
    return 0 if rc == 0 and rc2 == 0 and rc3 == 0 and rc4 == 0 else 1


def video_check(pkg: Path, a, mod) -> int:
    engine = pkg / "engine"
    ext = sorted(p.name for p in engine.glob("libmpv_zero.linux.*.so"))
    if not ext:
        print("FAIL engine/libmpv_zero.linux.*.so: the video extension is missing")
        return 1
    glibc_family = "libc.so.6,libm.so.6,libdl.so.2,libpthread.so.0,librt.so.1,ld-linux-x86-64.so.2"
    scopes = ["bin/linux", "lib"] + ext
    args = [str(engine), "--floor", a.video_floor,  # GLIBCXX/CXXABI are met by the bundled libstdc++: reported, not enforced
            "--allow-needed", glibc_family + ("," + a.video_host_libs if a.video_host_libs else ""), "--tree-needed-ok",
            "--weak-markers-ok", "--glibc-symbols", a.glibc_symbols, "--quiet"]
    if a.host_symbols:
        args += ["--host-symbols", a.host_symbols]
    for sc in scopes:
        args += ["--scope", sc]
    rc = mod.main(args)
    # Every ELF file of the package is covered by one of the runs, or the package fails.
    covered = ["prim", "engine/libprim_native.so", "engine/prim-engine", "engine/bin/linux", "engine/lib"] + [f"engine/{e}" for e in ext]
    files, _outside = mod.find_files(pkg)
    loose = []
    for f in files:
        rel = str(f.relative_to(pkg))
        if any(rel == c or rel.startswith(c + "/") for c in covered):
            continue
        info = mod.analyze(f)
        if info is not None:
            loose.append(rel)
    for rel in loose:
        print(f"FAIL {rel}: an ELF file no floor check covers (add it to a gate or leave it out of the package)")
    return 0 if rc == 0 and not loose else 1


if __name__ == "__main__":
    sys.exit(main())
