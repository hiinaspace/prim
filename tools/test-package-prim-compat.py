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


class CompatRefusesSymbolsTheFloorLacks(unittest.TestCase):
    """The bug this guards: libglib asked for free_aligned_sized (glibc 2.43). compat() dropped its version tag
    ("lowered" it) and the package built, then failed to load on Ubuntu 24.04 (glibc 2.39) with
    `undefined symbol: free_aligned_sized`. A symbol glibc 2.39 lacks must be shimmed or stop the build."""

    def setUp(self):
        self.ran = []
        self._saved = (pp.too_new, pp.run)
        pp.run = lambda *a, **k: self.ran.append([str(x) for x in a])
        self.d = tempfile.TemporaryDirectory()
        self.lib = Path(self.d.name) / "libx.so.0"
        self.lib.write_bytes(b"\x7fELF")

    def tearDown(self):
        pp.too_new, pp.run = self._saved
        self.d.cleanup()

    def test_floor_manifest_is_the_real_list(self):
        known = pp.floor_symbols()
        self.assertGreater(len(known), 3000)
        self.assertIn("memcpy", known)
        for name in ("free_sized", "free_aligned_sized", "memset_explicit", "__memset_explicit_chk", "__inet_pton_chk"):
            self.assertNotIn(name, known, name)  # glibc 2.39 does not have them

    def test_an_unknown_new_symbol_stops_the_build(self):
        pp.too_new = lambda p: ["some_glibc_2_44_function"]
        with self.assertRaises(SystemExit) as e:
            pp.compat(self.lib, "libprim-compat.so")
        self.assertIn("some_glibc_2_44_function", str(e.exception))
        self.assertEqual(self.ran, [], "nothing may be rewritten when the build is refused")

    def test_the_symbols_that_broke_ubuntu_24_04_are_shimmed(self):
        for name in ("free_aligned_sized", "free_sized", "__memset_explicit_chk"):
            with self.subTest(name=name):
                self.ran.clear()
                pp.too_new = lambda p, n=name: [n]
                self.assertEqual(pp.compat(self.lib, "libprim-compat.so"), [f"libx.so.0:{name}"])
                self.assertIn(["patchelf", "--add-needed", "libprim-compat.so", str(self.lib)], self.ran)

    def test_a_symbol_the_floor_has_is_lowered_without_the_shim(self):
        pp.too_new = lambda p: ["asinf"]
        pp.compat(self.lib, "libprim-compat.so")
        self.assertFalse(any("--add-needed" in r for r in self.ran))

    def test_the_shim_source_defines_every_shimmed_name(self):
        import re
        src = (Path(__file__).with_name("compat") / "prim-compat.c").read_text()
        for name in pp.SHIMMED:
            self.assertRegex(src, r"\b" + re.escape(name) + r"\s*\(", name)


if __name__ == "__main__":
    unittest.main()
