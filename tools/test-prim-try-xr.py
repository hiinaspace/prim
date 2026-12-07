#!/usr/bin/env python3
"""Tests for prim-try's engine-versus-OpenXR-runtime glibc check. No nix, GPU or headset needed:

    python3 tools/test-prim-try-xr.py
"""
import importlib.machinery
import importlib.util
import json
import os
import struct
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent


def load():
    loader = importlib.machinery.SourceFileLoader("prim_try", str(HERE / "prim-try"))
    spec = importlib.util.spec_from_loader("prim_try", loader)
    mod = importlib.util.module_from_spec(spec)
    loader.exec_module(mod)
    return mod


def fake_elf(interp: str) -> bytes:
    """Smallest ELF64 header with one PT_INTERP program header: all the check reads."""
    path = interp.encode() + b"\0"
    phoff, ehsize, phentsize = 64, 64, 56
    off = ehsize + phentsize
    ident = b"\x7fELF" + bytes([2, 1, 1, 0]) + bytes(8)
    eh = ident + struct.pack("<HHIQQQIHHHHHH", 3, 62, 1, 0, phoff, 0, 0, ehsize, phentsize, 1, 0, 0, 0)
    ph = struct.pack("<IIQQQQQQ", 3, 4, off, 0, 0, len(path), len(path), 1)
    return eh + ph + path


class GlibcCheck(unittest.TestCase):
    def setUp(self):
        self.pt = load()
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(lambda: __import__("shutil").rmtree(self.tmp, ignore_errors=True))
        for var in ("XR_RUNTIME_JSON", "XDG_CONFIG_HOME", "XDG_CONFIG_DIRS", "PRIM_TRY_IGNORE_XR_GLIBC"):
            os.environ.pop(var, None)
        os.environ["XDG_CONFIG_HOME"] = str(self.tmp / "none")
        os.environ["XDG_CONFIG_DIRS"] = str(self.tmp / "none2")
        self.pt.SYSTEM_RUNTIME_MANIFEST = self.tmp / "no-system-manifest.json"

    def tearDown(self):
        for var in ("XR_RUNTIME_JSON", "XDG_CONFIG_HOME", "XDG_CONFIG_DIRS", "PRIM_TRY_IGNORE_XR_GLIBC"):
            os.environ.pop(var, None)

    def engine(self, glibc_defines):
        """An 'engine' whose interpreter sits next to a fake libc defining these versions."""
        lib = self.tmp / "glibc/lib"
        lib.mkdir(parents=True, exist_ok=True)
        (lib / "libc.so.6").write_bytes(b"\0".join(f"GLIBC_{v}".encode() for v in glibc_defines) + b"\0GLIBC_PRIVATE\0")
        exe = self.tmp / "engine/bin/godot"
        exe.parent.mkdir(parents=True, exist_ok=True)
        exe.write_bytes(fake_elf(str(lib / "ld-linux-x86-64.so.2")))
        return exe

    def runtime(self, needs, relative=True):
        d = self.tmp / "rt"
        d.mkdir(exist_ok=True)
        so = d / "libopenxr_fake.so"
        so.write_bytes(b"\0".join(f"GLIBC_{v}".encode() for v in needs) + b"\0")
        m = d / "active_runtime.json"
        m.write_text(json.dumps({"file_format_version": "1.0.0",
                                 "runtime": {"library_path": so.name if relative else str(so)}}))
        os.environ["XR_RUNTIME_JSON"] = str(m)
        return m

    def test_engine_glibc_older_than_the_runtime_is_refused_with_both_versions(self):
        exe = self.engine(["2.2.5", "2.42"])
        self.runtime(["2.2.5", "2.43"])
        msg = self.pt.xr_runtime_problem(exe)
        self.assertIsNotNone(msg)
        self.assertIn("2.42", msg)
        self.assertIn("2.43", msg)
        self.assertIn("libopenxr_fake.so", msg)

    def test_engine_glibc_at_least_the_runtimes_is_fine(self):
        self.runtime(["2.2.5", "2.43"])
        self.assertIsNone(self.pt.xr_runtime_problem(self.engine(["2.2.5", "2.43", "2.44"])))

    def test_versions_compare_numerically_not_as_text(self):
        self.runtime(["2.9"])
        self.assertIsNone(self.pt.xr_runtime_problem(self.engine(["2.10"])))
        self.runtime(["2.10"])
        self.assertIsNotNone(self.pt.xr_runtime_problem(self.engine(["2.9"])))

    def test_absolute_library_path_works(self):
        self.runtime(["2.43"], relative=False)
        self.assertIsNotNone(self.pt.xr_runtime_problem(self.engine(["2.42"])))

    def test_no_runtime_manifest_means_nothing_to_check(self):
        self.assertIsNone(self.pt.xr_runtime_problem(self.engine(["2.42"])))
        self.assertFalse(self.pt.find_runtime_manifest())

    def test_unreadable_runtime_is_reported_not_crashed_on(self):
        m = self.runtime(["2.43"])
        m.write_text(json.dumps({"runtime": {"library_path": "missing.so"}}))
        msg = self.pt.xr_runtime_problem(self.engine(["2.42"]))
        self.assertIsNotNone(msg)
        self.assertIn("missing.so", msg)

    def test_override_env_skips_the_check(self):
        self.runtime(["2.43"])
        os.environ["PRIM_TRY_IGNORE_XR_GLIBC"] = "1"
        self.assertIsNone(self.pt.xr_runtime_problem(self.engine(["2.42"])))



class SessionRuntime(unittest.TestCase):
    """A shell that inherited XR_RUNTIME_JSON from before a runtime switch must not send the client
    to the old runtime (sayu, 2026-12-07: Monado named, WiVRn running, the client quit at once)."""

    def setUp(self):
        self.pt = load()
        self.pt.say = lambda msg: self.said.append(msg)
        self.said = []
        for var in ("XR_RUNTIME_JSON", "PRIM_TRY_XR_RUNTIME_JSON"):
            os.environ.pop(var, None)

    tearDown = setUp

    def settle(self, inherited, session, explicit=None):
        if inherited:
            os.environ["XR_RUNTIME_JSON"] = inherited
        if explicit:
            os.environ["PRIM_TRY_XR_RUNTIME_JSON"] = explicit
        self.pt.session_xr_runtime = lambda: session
        self.pt.settle_xr_runtime()
        return os.environ.get("XR_RUNTIME_JSON")

    def test_session_runtime_wins_over_a_stale_shell(self):
        self.assertEqual(self.settle("/r/openxr_monado.json", "/r/openxr_wivrn.json"), "/r/openxr_wivrn.json")
        self.assertTrue(any("openxr_monado.json" in m for m in self.said))

    def test_matching_runtime_is_quiet(self):
        self.assertEqual(self.settle("/r/openxr_wivrn.json", "/r/openxr_wivrn.json"), "/r/openxr_wivrn.json")
        self.assertEqual(self.said, [])

    def test_explicit_choice_wins(self):
        self.assertEqual(self.settle("/r/a.json", "/r/openxr_wivrn.json", explicit="/r/openxr_monado.json"),
                         "/r/openxr_monado.json")

    def test_no_session_value_keeps_the_shell(self):
        self.assertEqual(self.settle("/r/openxr_monado.json", None), "/r/openxr_monado.json")

    def test_desktop_clients_keep_openxr_off(self):
        build = Path(tempfile.mkdtemp())
        (build / "tools").mkdir()
        (build / "tools/run-client").write_text("#!/bin/sh\n")
        desk = self.pt.client_cmd(build, {"PRIM_GODOT": "godot"}, False, [])
        self.assertEqual(desk[:3], ["godot", "--xr-mode", "off"])
        self.assertIn("--desktop", desk)
        self.assertEqual(self.pt.client_cmd(build, {"PRIM_GODOT": "godot"}, True, [])[1:2], ["--xr"])

if __name__ == "__main__":
    unittest.main()
