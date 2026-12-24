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


    # ---- running the engine under the runtime's own glibc ----

    def newer_glibc(self, defines):
        """A fake runtime-side glibc: loader, libc, plus a libstdc++ dir, and the ldd text naming them."""
        g = self.tmp / "newglibc/lib"
        g.mkdir(parents=True, exist_ok=True)
        (g / "libc.so.6").write_bytes(b"\0".join(f"GLIBC_{v}".encode() for v in defines) + b"\0")
        (g / "ld-linux-x86-64.so.2").write_text("")
        c = self.tmp / "gcclib/lib"
        c.mkdir(parents=True, exist_ok=True)
        return (f"\tlinux-vdso.so.1 (0x1)\n"
                f"\tlibstdc++.so.6 => {c}/libstdc++.so.6 (0x2)\n"
                f"\tlibc.so.6 => {g}/libc.so.6 (0x3)\n"
                f"\tlibgcc_s.so.1 => {c}/libgcc_s.so.1 (0x4)\n"
                f"\t{g}/ld-linux-x86-64.so.2 (0x5)\n"), g, c

    def test_parse_ldd_finds_loader_and_the_libc_and_gcc_dirs(self):
        text, g, c = self.newer_glibc(["2.43"])
        ld, dirs = self.pt.parse_ldd(text)
        self.assertEqual(ld, g / "ld-linux-x86-64.so.2")
        self.assertEqual(dirs, [g, c])

    def test_parse_ldd_without_an_interp_line_uses_the_libc_dir(self):
        text, g, _ = self.newer_glibc(["2.43"])
        text = "\n".join(l for l in text.splitlines() if "ld-linux" not in l)
        self.assertEqual(self.pt.parse_ldd(text)[0], g / "ld-linux-x86-64.so.2")

    def test_older_engine_runs_under_the_runtimes_glibc(self):
        exe = self.engine(["2.42"])
        self.runtime(["2.43"])
        text, g, c = self.newer_glibc(["2.43", "2.44"])
        self.pt.ldd_output = lambda lib: text
        self.assertIsNone(self.pt.xr_runtime_problem(exe))
        plan = self.pt.xr_loader_plan(exe)
        self.assertEqual(plan["ld"], g / "ld-linux-x86-64.so.2")
        self.assertEqual(plan["glibc"], (2, 44))
        self.assertIn("2.44", self.pt.xr_loader_note(exe))

    def test_no_plan_when_the_engine_is_already_new_enough(self):
        exe = self.engine(["2.43"])
        self.runtime(["2.43"])
        self.pt.ldd_output = lambda lib: self.fail("ldd must not be needed")
        self.assertIsNone(self.pt.xr_loader_plan(exe))
        self.assertIsNone(self.pt.xr_runtime_problem(exe))

    def test_runtime_glibc_too_old_for_the_runtime_keeps_the_failure(self):
        exe = self.engine(["2.42"])
        self.runtime(["2.43"])
        text, _, _ = self.newer_glibc(["2.42"])
        self.pt.ldd_output = lambda lib: text
        self.assertIsNotNone(self.pt.xr_runtime_problem(exe))

    def test_no_usable_loader_keeps_the_failure(self):
        exe = self.engine(["2.42"])
        self.runtime(["2.43"])
        self.pt.ldd_output = lambda lib: "\tnot a dynamic executable\n"
        self.assertIsNotNone(self.pt.xr_runtime_problem(exe))

    def test_wrapper_script_execs_the_real_engine_under_the_loader(self):
        exe = self.engine(["2.42"])
        self.runtime(["2.43"])
        text, g, c = self.newer_glibc(["2.43"])
        self.pt.ldd_output = lambda lib: text
        (self.tmp / "build").mkdir()
        w = self.pt.write_engine_wrapper(self.tmp / "build", exe, self.pt.xr_loader_plan(exe))
        body = w.read_text()
        self.assertTrue(os.access(w, os.X_OK))
        self.assertIn(f"exec {g}/ld-linux-x86-64.so.2 --library-path {g}:{c} --argv0 {exe} {exe}", body)
        self.assertIn('"$@"', body)
        self.assertNotIn("--preload", body)

    def test_engines_own_vulkan_loader_is_preloaded_so_only_one_loader_runs(self):
        exe = self.engine(["2.42"])
        vk = self.tmp / "store/vulkan-loader-1.4.357.0/lib"
        vk.mkdir(parents=True)
        (vk / "libvulkan.so").write_text("")
        # nix store paths have a 32 character hash; the fake keeps the shape the scan looks for
        fake = f"/nix/store/{'a' * 32}-vulkan-loader-1.4.357.0/lib/libvulkan.so".encode()
        exe.write_bytes(exe.read_bytes() + b"\0" + fake + b"\0")
        self.assertIsNone(self.pt.engine_vulkan_loader(exe))  # not on this machine: nothing to preload
        self.pt.VULKAN_LOADER_RE = __import__("re").compile(
            __import__("re").escape(str(self.tmp / "store").encode()) + rb"/vulkan-loader-[^/\x00]+/lib/libvulkan\.so(?=\x00)")
        exe.write_bytes(exe.read_bytes() + b"\0" + str(vk / "libvulkan.so").encode() + b"\0")
        self.assertEqual(self.pt.engine_vulkan_loader(exe), vk / "libvulkan.so")
        self.runtime(["2.43"])
        text, g, c = self.newer_glibc(["2.43"])
        self.pt.ldd_output = lambda lib: text
        (self.tmp / "build").mkdir()
        w = self.pt.write_engine_wrapper(self.tmp / "build", exe, self.pt.xr_loader_plan(exe))
        self.assertIn(f"--preload {vk}/libvulkan.so --library-path", w.read_text())
        self.assertIn("own Vulkan loader", self.pt.xr_loader_note(exe))


    # ---- the engine's own Vulkan loader, whatever the glibc versions (GPU desktop, 2026-12-23) ----

    def engine_with_vulkan(self, glibc_defines):
        """An engine that opens its own Vulkan loader by absolute path, with an existing PT_INTERP."""
        exe = self.engine(glibc_defines)
        (self.tmp / "glibc/lib/ld-linux-x86-64.so.2").write_text("")
        vk = self.tmp / "store/vulkan-loader-1.4.363.0/lib"
        vk.mkdir(parents=True, exist_ok=True)
        (vk / "libvulkan.so").write_text("")
        self.pt.VULKAN_LOADER_RE = __import__("re").compile(
            __import__("re").escape(str(self.tmp / "store").encode()) + rb"/vulkan-loader-[^/\x00]+/lib/libvulkan\.so(?=\x00)")
        exe.write_bytes(exe.read_bytes() + b"\0" + str(vk / "libvulkan.so").encode() + b"\0")
        return exe, vk / "libvulkan.so"

    def test_same_glibc_still_preloads_the_engines_vulkan_loader(self):
        # WiVRn and the engine both on glibc 2.44: no glibc plan, but the runtime's libvulkan.so.1
        # is a different loader, and libplacebo crashed on it (signal 11 in vk_cmdpool_create).
        exe, vk = self.engine_with_vulkan(["2.44"])
        self.runtime(["2.44"])
        self.pt.ldd_output = lambda lib: self.fail("ldd is only for a glibc plan")
        self.assertIsNone(self.pt.xr_runtime_problem(exe))
        plan = self.pt.xr_loader_plan(exe)
        self.assertIsNotNone(plan, "no plan: the engine would start without its Vulkan loader preloaded")
        self.assertEqual(plan["vulkan"], vk)
        self.assertEqual(plan["ld"], self.tmp / "glibc/lib/ld-linux-x86-64.so.2")  # the engine's own glibc
        (self.tmp / "build").mkdir()
        body = self.pt.write_engine_wrapper(self.tmp / "build", exe, plan).read_text()
        self.assertIn(f"exec {self.tmp}/glibc/lib/ld-linux-x86-64.so.2 --preload {vk} --argv0 {exe} {exe}", body)
        self.assertNotIn("--library-path", body)
        self.assertIn("Vulkan loader preloaded", self.pt.xr_loader_note(exe))

    def test_vulkan_preload_also_without_a_runtime_manifest(self):
        exe, vk = self.engine_with_vulkan(["2.44"])
        self.assertEqual(self.pt.xr_loader_plan(exe)["vulkan"], vk)

    def test_a_vulkan_only_plan_does_not_hide_a_glibc_problem(self):
        exe, _ = self.engine_with_vulkan(["2.42"])
        self.runtime(["2.43"])
        self.pt.ldd_output = lambda lib: "\tnot a dynamic executable\n"
        self.assertIsNotNone(self.pt.xr_runtime_problem(exe))

    def test_preload_can_be_turned_off(self):
        exe, _ = self.engine_with_vulkan(["2.44"])
        os.environ["PRIM_TRY_NO_VULKAN_PRELOAD"] = "1"
        self.addCleanup(os.environ.pop, "PRIM_TRY_NO_VULKAN_PRELOAD", None)
        self.assertIsNone(self.pt.xr_loader_plan(exe))


CRASH_LOG = """prim-loop: socket=/run/user/1000/prim/room.sock xr=true verify=false
prim: xr session_begun at 4.9 s
prim: window phase pending (member )

================================================================
handle_crash: Program crashed with signal 11
Engine version: Godot Engine v4.7.2.stable.nixpkgs (ed1daf0bf001b61586d9930840f2f1394092c079)
[1] 70f30e6429f0 (main+429f0) - libc.so.6(+0x429f0) [0x70f30e6429f0]
-- END OF C++ BACKTRACE --
"""

REFUSED_LOG = ("OpenXR: Failed to create instance [XR_ERROR_RUNTIME_UNAVAILABLE]\n"
               "prim: VR was requested but the OpenXR runtime failed to start. Check the engine log above "
               "(a runtime that cannot load, e.g. 'GLIBC_x.y not found', or no active runtime). Not falling back "
               "to the desktop; run with --desktop for that.\n")


class XrFailureReport(unittest.TestCase):
    """A VR window that dies must not just close: prim-try says why, where the log is, and how to retry."""

    def setUp(self):
        self.pt = load()
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(lambda: __import__("shutil").rmtree(self.tmp, ignore_errors=True))
        self.notes = []
        self.pt.notify_desktop = lambda summary, body: self.notes.append((summary, body))

    def test_reads_a_crash_and_a_refusal(self):
        self.assertEqual(self.pt.xr_failure_in(CRASH_LOG), "the VR window crashed (signal 11, SIGSEGV)")
        why = self.pt.xr_failure_in(REFUSED_LOG)
        self.assertTrue(why.startswith("the VR window could not start OpenXR: the OpenXR runtime failed to start"), why)
        self.assertIsNone(self.pt.xr_failure_in("prim: xr session_begun at 2.0 s\nprim: window phase in_room (member a)\n"))

    def test_watch_reports_only_what_this_run_wrote(self):
        import io
        env = {"XDG_STATE_HOME": str(self.tmp / "state")}
        log = self.pt.session_client_log(env)
        self.assertEqual(log, self.tmp / "state/prim/session/client.log")
        log.parent.mkdir(parents=True)
        log.write_text(CRASH_LOG)  # an earlier run's crash: not this run's
        sink = io.BytesIO()
        w = self.pt.XrWatch(env, sink, "prim-try 41764c017a69")
        time = __import__("time")
        time.sleep(1.2)
        self.assertIsNone(w.reported)
        with open(log, "a") as f:
            f.write("--- SystemTime { tv_sec: 1 } ---\n" + CRASH_LOG)
        for _ in range(40):
            if w.reported:
                break
            time.sleep(0.1)
        w.close()
        self.assertEqual(w.reported, "the VR window crashed (signal 11, SIGSEGV)")
        written = sink.getvalue().decode()
        self.assertIn("# PRIM VR DID NOT START: the VR window crashed (signal 11, SIGSEGV).", written)
        self.assertIn(str(log), written)
        self.assertIn("prim-try 41764c017a69", written)
        self.assertEqual(len(self.notes), 1)
        self.assertIn("signal 11", self.notes[0][1])

    def test_watch_survives_a_rotated_log(self):
        import io
        env = {"XDG_STATE_HOME": str(self.tmp / "state")}
        log = self.pt.session_client_log(env)
        log.parent.mkdir(parents=True)
        log.write_text("x" * 5000)
        w = self.pt.XrWatch(env, io.BytesIO(), "prim-try abc")
        log.write_text(REFUSED_LOG)  # the session moved the big log aside and started a new one
        time = __import__("time")
        for _ in range(40):
            if w.reported:
                break
            time.sleep(0.1)
        w.close()
        self.assertIsNotNone(w.reported)


class SessionRuntime(unittest.TestCase):
    """A shell that inherited XR_RUNTIME_JSON from before a runtime switch must not send the client
    to the old runtime (GPU desktop, 2026-12-07: Monado named, WiVRn running, the client quit at once)."""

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
