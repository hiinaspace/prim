#!/usr/bin/env python3
"""The glibc floor, checked on the files of the finished portable package (what ships, after assembly).

  tools/check-portable-package.py PACKAGE --floor 2.34 --host-libs LIST --engine-libs LIST

  tools/check-portable-package.py --export-check ENGINE_FILE

Runs tools/check-glibc-floor.py on exactly three files of the assembled tree, each of which must be there:
  prim, engine/libprim_native.so   may depend on the glibc family and what --host-libs adds (ALSA)
  engine/prim-engine               may depend on what --engine-libs names (the glibc family)
The rest of the tree (the video runtime and its libraries) is held to its own floor in a later round and is
out of scope here. A file the checker cannot read, or that is missing, fails. Exit status 0 only if both runs pass.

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
    return 0 if rc == 0 and rc2 == 0 and rc3 == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
