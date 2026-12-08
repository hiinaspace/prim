#!/usr/bin/env python3
"""The glibc floor, checked on the files of the finished portable package (what ships, after assembly).

  tools/check-portable-package.py PACKAGE --floor 2.34 --host-libs LIST --engine-libs LIST

Runs tools/check-glibc-floor.py on exactly three files of the assembled tree, each of which must be there:
  prim, engine/libprim_native.so   may depend on the glibc family and what --host-libs adds (ALSA)
  engine/prim-engine               may depend on what --engine-libs names (the glibc family)
The rest of the tree (the video runtime and its libraries) is held to its own floor in a later round and is
out of scope here. A file the checker cannot read, or that is missing, fails. Exit status 0 only if both runs pass.
"""
import argparse
import importlib.util
import sys
from pathlib import Path


def load_checker():
    spec = importlib.util.spec_from_file_location("check_glibc_floor", Path(__file__).with_name("check-glibc-floor.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("package")
    ap.add_argument("--floor", required=True)
    ap.add_argument("--host-libs", required=True)
    ap.add_argument("--engine-libs", required=True)
    a = ap.parse_args(argv)
    check = load_checker().main
    common = [a.package, "--floor", a.floor, "--glibcxx-floor", "0", "--cxxabi-floor", "0", "--only-expected"]
    rc = check(common + ["--allow-needed", a.host_libs, "--expect", "prim", "--expect", "engine/libprim_native.so"])
    rc2 = check(common + ["--allow-needed", a.engine_libs, "--expect", "engine/prim-engine"])
    return 0 if rc == 0 and rc2 == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
