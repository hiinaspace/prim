#!/usr/bin/env python3
"""package-prim.py's compat() rewrites a staged library in place. The libraries are copied out of the
nix store (mode 0444/0555), so it must make the copy writable first. Red before that change: the
rewrite fails with a permission error on a read-only file.

    uv run tools/test-package-prim-compat.py
"""
import importlib.util
import os
import stat
import sys
import tempfile
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location("package_prim", Path(__file__).with_name("package-prim.py"))
pp = importlib.util.module_from_spec(spec)
spec.loader.exec_module(pp)


class CompatWritable(unittest.TestCase):
    def test_readonly_copy_is_rewritten(self):
        if os.geteuid() == 0:
            self.skipTest("root ignores file modes")
        with tempfile.TemporaryDirectory() as d:
            lib = Path(d) / "libx.so.0"
            lib.write_bytes(b"\x7fELF")
            lib.chmod(0o444)
            wrote = []

            def fake_run(*a, **k):  # what patchelf does first: open the file for writing
                with open(a[-1], "r+b"):
                    wrote.append(a[1])

            pp.too_new = lambda p: ["asinf"]
            pp.run = fake_run
            self.assertEqual(pp.compat(lib, "libprim-compat.so"), ["libx.so.0:asinf"])
            self.assertEqual(wrote, ["--clear-symbol-version"])
            self.assertTrue(stat.S_IMODE(lib.stat().st_mode) & 0o200)


if __name__ == "__main__":
    unittest.main()
