#!/usr/bin/env python3
"""Tests for tools/check-portable-package.py: the glibc floor on the files of the finished portable package.

  python3 tools/test-check-portable-package.py
"""
import importlib.util
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
TOOL = Path(os.environ.get("CHECK_PORTABLE_PACKAGE_TOOL") or HERE / "check-portable-package.py")
spec = importlib.util.spec_from_file_location("test_check_glibc_floor", HERE / "test-check-glibc-floor.py")
fixtures = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixtures)
build_elf = fixtures.build_elf

HOST = "libc.so.6,libm.so.6,libdl.so.2,libpthread.so.0,librt.so.1,ld-linux-x86-64.so.2,libasound.so.2"
ENGINE = "libc.so.6,libm.so.6,libdl.so.2,libpthread.so.0,librt.so.1,ld-linux-x86-64.so.2"
OK = [("libc.so.6", [("GLIBC_2.34", False)])]
BAD = [("libc.so.6", [("GLIBC_2.38", False)])]


def run(tree, *args):
    return subprocess.run([sys.executable, "-I", str(TOOL), str(tree), "--floor", "2.34", "--host-libs", HOST, "--engine-libs", ENGINE, *args], text=True, capture_output=True)


class Package(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)
        self.put("prim", OK, ["libasound.so.2", "libc.so.6"])
        self.put("engine/libprim_native.so", OK, ["libasound.so.2", "libc.so.6"])
        self.put("engine/prim-engine", OK, ["libc.so.6", "libm.so.6"])
        # the video runtime is held to its own floor later: it is in the tree and must not be judged here
        self.put("engine/bin/linux/libmpv.so", [("libc.so.6", [("GLIBC_2.44", True)])], ["libc.so.6"])

    def tearDown(self):
        self.tmp.cleanup()

    def put(self, name, needs, dt, defined=("godot_main",)):
        p = self.dir / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(build_elf(needs, dt_needed=dt, defined=defined))

    def test_a_good_package_passes_and_ignores_the_video_runtime(self):
        r = run(self.dir)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_an_engine_with_no_readable_exports_fails(self):
        self.put("engine/prim-engine", OK, ["libc.so.6"], defined=())
        r = run(self.dir)
        self.assertEqual(r.returncode, 1)
        self.assertIn("no defined dynamic symbols", r.stdout)

    def test_an_engine_exporting_libstdcxx_symbols_fails(self):
        for sym in ("__cxa_throw", "_ZNSt6vectorIiSaIiEE9push_backEOi", "_ZTVN10__cxxabiv117__class_type_infoE"):
            with self.subTest(sym=sym):
                self.put("engine/prim-engine", OK, ["libc.so.6"], defined=("godot_main", sym))
                r = run(self.dir)
                self.assertEqual(r.returncode, 1)
                self.assertIn(sym, r.stdout)

    def test_export_check_alone(self):
        self.put("e", OK, ["libc.so.6"], defined=())
        r = subprocess.run([sys.executable, "-I", str(TOOL), "--export-check", str(self.dir / "e")], text=True, capture_output=True)
        self.assertEqual(r.returncode, 1)
        self.put("e", OK, ["libc.so.6"], defined=("a",))
        r = subprocess.run([sys.executable, "-I", str(TOOL), "--export-check", str(self.dir / "e")], text=True, capture_output=True)
        self.assertEqual(r.returncode, 0, r.stdout)

    def test_an_engine_over_the_floor_fails(self):
        self.put("engine/prim-engine", BAD, ["libc.so.6"])
        r = run(self.dir)
        self.assertEqual(r.returncode, 1)
        self.assertIn("engine/prim-engine", r.stdout)

    def test_the_rust_binary_over_the_floor_fails(self):
        self.put("prim", BAD, ["libc.so.6"])
        self.assertEqual(run(self.dir).returncode, 1)

    def test_the_engine_may_not_depend_on_alsa_but_the_rust_files_may(self):
        self.put("engine/prim-engine", OK, ["libc.so.6", "libasound.so.2"])
        r = run(self.dir)
        self.assertEqual(r.returncode, 1)
        self.assertIn("libasound.so.2", r.stdout)

    def test_a_missing_file_fails(self):
        (self.dir / "engine/prim-engine").unlink()
        r = run(self.dir)
        self.assertEqual(r.returncode, 1)
        self.assertIn("engine/prim-engine: expected file is missing", r.stdout)

    def test_a_symlink_out_of_the_package_fails(self):
        out = tempfile.TemporaryDirectory()
        try:
            real = Path(out.name) / "prim-engine"
            real.write_bytes(build_elf(BAD, dt_needed=["libc.so.6"]))
            (self.dir / "engine/prim-engine").unlink()
            (self.dir / "engine/prim-engine").symlink_to(real)
            self.assertEqual(run(self.dir).returncode, 1)
        finally:
            out.cleanup()


if __name__ == "__main__":
    unittest.main()
