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


SYMBOLS = HERE / "data" / "glibc-2.39-symbols.txt"
VIDEO_HOST = "libvulkan.so.1,libdrm.so.2,libfontconfig.so.1"
V_OK = [("libc.so.6", [("GLIBC_2.34", False), ("GLIBC_2.44", True)])]  # a weak marker nothing is bound to: what the packer leaves


class VideoRuntime(Package):
    """The video runtime sits in the same tree and is held to its own floor, on the assembled package."""

    def setUp(self):
        super().setUp()
        self.put("engine/bin/linux/libmpv.so.2", V_OK, ["libc.so.6", "libvulkan.so.1", "libglib-2.0.so.0"])
        self.put("engine/bin/linux/libglib-2.0.so.0", V_OK, ["libc.so.6", "libprim-compat.so"])
        self.put("engine/lib/libprim-compat.so", OK, ["libc.so.6"], defined=("free_aligned_sized", "free_sized"))
        self.put("engine/libmpv_zero.linux.template_debug.x86_64.so", OK, ["libc.so.6"])

    def vrun(self, *extra):
        return run(self.dir, "--video-floor", "2.39", "--video-host-libs", VIDEO_HOST, "--glibc-symbols", str(SYMBOLS), *extra)

    def put_plain(self, name, plain, dt):
        p = self.dir / name
        p.write_bytes(build_elf(V_OK, undefined=[(n, None) for n in plain], dt_needed=dt, defined=("g_free",)))

    def test_a_good_video_runtime_passes(self):
        r = self.vrun()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_the_ubuntu_24_04_failure_is_caught(self):
        """libglib asks for free_aligned_sized with no version tag and nothing in the package provides it."""
        self.put_plain("engine/bin/linux/libglib-2.0.so.0", ["free_aligned_sized", "free_sized"], ["libc.so.6"])
        r = self.vrun()
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertIn("libglib-2.0.so.0", r.stdout)
        self.assertIn("free_aligned_sized", r.stdout)

    def test_the_same_file_passes_when_the_shim_is_in_the_package(self):
        self.put_plain("engine/bin/linux/libglib-2.0.so.0", ["free_aligned_sized", "free_sized"], ["libc.so.6", "libprim-compat.so"])
        self.assertEqual(self.vrun().returncode, 0)

    def test_a_video_library_over_the_video_floor_fails(self):
        self.put("engine/bin/linux/libmpv.so.2", [("libc.so.6", [("GLIBC_2.43", False)])], ["libc.so.6"])
        r = self.vrun()
        self.assertEqual(r.returncode, 1)
        self.assertIn("libmpv.so.2", r.stdout)

    def test_a_weak_requirement_with_a_symbol_bound_to_it_fails(self):
        p = self.dir / "engine/bin/linux/libmpv.so.2"
        p.write_bytes(build_elf([("libc.so.6", [("GLIBC_2.34", False), ("GLIBC_2.43", True)])], undefined=[("free_sized", "GLIBC_2.43")], dt_needed=["libc.so.6"]))
        self.assertEqual(self.vrun().returncode, 1)

    def test_a_library_outside_the_host_list_fails(self):
        self.put("engine/bin/linux/libmpv.so.2", V_OK, ["libc.so.6", "libpulse.so.0"])
        r = self.vrun()
        self.assertEqual(r.returncode, 1)
        self.assertIn("libpulse.so.0", r.stdout)

    def test_an_elf_file_nothing_checks_fails(self):
        self.put("client/stray.so", OK, ["libc.so.6"])
        r = self.vrun()
        self.assertEqual(r.returncode, 1)
        self.assertIn("client/stray.so: an ELF file no floor check covers", r.stdout)

    def test_a_missing_extension_fails(self):
        (self.dir / "engine/libmpv_zero.linux.template_debug.x86_64.so").unlink()
        r = self.vrun()
        self.assertEqual(r.returncode, 1)
        self.assertIn("extension is missing", r.stdout)

    def test_an_empty_video_directory_fails(self):
        for f in (self.dir / "engine/bin/linux").iterdir():
            f.unlink()
        r = self.vrun()
        self.assertEqual(r.returncode, 1)
        self.assertIn("holds no ELF file", r.stdout)


if __name__ == "__main__":
    unittest.main()
