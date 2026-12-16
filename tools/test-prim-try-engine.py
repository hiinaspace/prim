#!/usr/bin/env python3
"""Tests for prim-try getting the engine by itself (tools/prim-try: engine(), build_engine()).

The property: `prim-try REF` works even when the bundle needs an engine this machine lacks: it says
it is building it, how long that takes, builds it politely, and then starts. No real engine is
built: a fake `nix`, `nix-store` and `local-job` sit first on PATH, the bundle's real
tools/build-godot.sh runs against them, and the "store" is a temp directory.

    python3 tools/test-prim-try-engine.py
"""
import fcntl
import json
import os
import pty
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
LAUNCHER = Path(os.environ.get("PRIM_TRY_TEST_LAUNCHER") or HERE / "prim-try")
BUILD_SCRIPT = HERE / "build-godot.sh"

FAKE_NIX = r'''#!/bin/sh
# fake nix: `eval` prints $FAKE_EVAL (or fails); `build` logs, sleeps, makes the -o link.
echo "nix $*" >> "$FAKE_DIR/nix.log"
case "$1" in
eval) [ -n "$FAKE_EVAL" ] && { printf %s "$FAKE_EVAL"; exit 0; }; echo "eval failed" >&2; exit 1;;
build)
  echo build >> "$FAKE_DIR/builds.log"
  echo "$$" > "$FAKE_DIR/build.pid"
  echo "fake nix building: line 1"; echo "fake nix building: error-ish tail" >&2
  [ -n "$FAKE_SLEEP" ] && sleep "$FAKE_SLEEP"
  [ -n "$FAKE_BUILD_FAIL" ] && { echo "builder for godot failed with exit code 2" >&2; exit 1; }
  out="$FAKE_BUILT"; mkdir -p "$out/bin"; : > "$out/bin/godot"; chmod +x "$out/bin/godot"
  while [ $# -gt 0 ]; do [ "$1" = -o ] && link="$2"; shift; done
  ln -sfn "$out" "$link";;
esac
'''
FAKE_NIX_STORE = r'''#!/bin/sh
echo "nix-store $*" >> "$FAKE_DIR/nix.log"
case "$*" in
*--add-root*) ln -sfn "$4" "$2"; exit 0;;
*--realise*) [ -n "$FAKE_REALISE" ] && { mkdir -p "$2/bin"; : > "$2/bin/godot"; chmod +x "$2/bin/godot"; exit 0; }
             echo "don't know how to build" >&2; exit 1;;
esac
'''
FAKE_LOCAL_JOB = r'''#!/bin/sh
echo "local-job $*" >> "$FAKE_DIR/localjob.log"
[ -n "$FAKE_LJ_REFUSE" ] && { echo "local-job: this host will not take it: battery at 12%" >&2; exit 75; }
while [ "$1" != -- ]; do shift; done; shift
exec "$@"
'''
DRIVER = r'''
import importlib.machinery, importlib.util, sys
from pathlib import Path
loader = importlib.machinery.SourceFileLoader("prim_try", sys.argv[1])
pt = importlib.util.module_from_spec(importlib.util.spec_from_loader("prim_try", loader))
loader.exec_module(pt)
build = Path(sys.argv[2])
mode = sys.argv[3]
if mode == "engine":
    pt.ENGINE_POLICY["mode"] = sys.argv[4]
    pt.ENGINE_POLICY["check"] = sys.argv[5] == "check"
    print("ENGINE", pt.engine(build))
else:  # whole main(), with only the network and the bundle's own checks stubbed
    pt.resolve = lambda ref, mirror: ("a" * 40, "hiinaspace/prim", ref)
    pt.fetch = lambda sha, repo, ref: build
    pt.prune = lambda *a: None
    pt.settle_xr_runtime = lambda: None
    pt.stub_too_old = lambda: None
    pt.bundle_problem = lambda b: None
    pt.check = lambda b: (print("LAUNCHED", pt.env_for(b)["PRIM_GODOT"]), 0)[1]
    sys.argv = ["prim-try"] + sys.argv[4:]
    sys.exit(pt.main())
'''


def write_exe(path, text):
    path.write_text(text)
    path.chmod(path.stat().st_mode | stat.S_IXUSR)


class Env:
    def __init__(self, tc, local_job=True):
        self.tmp = tempfile.TemporaryDirectory()
        tc.addCleanup(self.tmp.cleanup)
        t = Path(self.tmp.name)
        self.t = t
        self.bin, self.dir, self.cache = t / "bin", t / "fake", t / "cache"
        for d in (self.bin, self.dir, self.cache, t / "store"):
            d.mkdir()
        for tool in ("sh", "bash", "env", "nice", "sleep", "ln", "mkdir", "chmod", "cat", "dirname", "printf"):
            real = shutil.which(tool)
            if real:
                (self.bin / tool).symlink_to(real)
        write_exe(self.bin / "nix", FAKE_NIX)
        write_exe(self.bin / "nix-store", FAKE_NIX_STORE)
        write_exe(self.bin / "gh", "#!/bin/sh\nexit 1\n")
        if local_job:
            write_exe(self.bin / "local-job", FAKE_LOCAL_JOB)
        self.store = str(t / "store/aaaa-godot-4.7.2-stable")
        self.build = t / "bundle"
        (self.build / "tools").mkdir(parents=True)
        (self.build / "build-support/godot").mkdir(parents=True)
        (self.build / "build-support/godot/engine.nix").write_text("{ }: null\n")
        (self.build / "tools/build-godot.sh").write_text(BUILD_SCRIPT.read_text())
        (self.build / "tools/build-godot.sh").chmod(0o755)
        (self.build / "prim-try.json").write_text(json.dumps({"sha": "a" * 40, "engine": self.store}))
        (t / "driver.py").write_text(DRIVER)
        self.env = {
            "PATH": str(self.bin),
            "HOME": str(t / "home"), "XDG_CACHE_HOME": str(self.cache),
            "FAKE_DIR": str(self.dir), "FAKE_BUILT": self.store, "FAKE_EVAL": self.store,
            "PRIM_TRY_HEARTBEAT": "0.3", "PRIM_TRY_ENGINE_CPUS": "3",
        }

    def popen(self, *args, tty=False, **kw):
        cmd = [sys.executable, str(self.t / "driver.py"), str(LAUNCHER), str(self.build), *args]
        if tty:
            master, slave = pty.openpty()
            kw["stdin"] = slave
        else:
            kw.setdefault("stdin", subprocess.DEVNULL)
        p = subprocess.Popen(cmd, env={**self.env, **kw.pop("extra", {})}, text=True,
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE, **kw)
        if tty:
            os.close(slave)
            self._master = master
        return p

    def run(self, *args, tty=False, extra=None, timeout=60):
        p = self.popen(*args, tty=tty, extra=extra or {})
        try:
            out, err = p.communicate(timeout=timeout)
        finally:
            if p.poll() is None:
                p.kill()
            if tty:
                os.close(self._master)
        return p.returncode, out, err

    def log(self, name):
        f = self.dir / name
        return f.read_text() if f.exists() else ""

    def lock_free(self):
        locks = list((self.cache / "prim-try/locks").glob("*.lock"))
        for f in locks:
            with open(f) as fh:
                try:
                    fcntl.flock(fh, fcntl.LOCK_EX | fcntl.LOCK_NB)
                except BlockingIOError:
                    return False
        return True


class EngineTests(unittest.TestCase):
    def test_engine_present_does_nothing(self):
        e = Env(self)
        Path(e.store, "bin").mkdir(parents=True)
        Path(e.store, "bin/godot").touch()
        rc, out, err = e.run("engine", "auto", "run", tty=True)
        self.assertEqual(rc, 0, err)
        self.assertEqual(e.log("builds.log"), "")
        self.assertNotIn("--realise " + e.store, e.log("nix.log").replace("--add-root", "").split("--realise")[0])

    def test_tty_missing_engine_announces_builds_then_launches(self):
        e = Env(self)
        rc, out, err = e.run("engine", "auto", "run", tty=True, extra={"FAKE_SLEEP": "0.3"})
        self.assertEqual(rc, 0, err)
        self.assertIn(f"ENGINE {e.store}/bin/godot", out)
        self.assertEqual(e.log("builds.log").count("build"), 1)
        for word in ("not on this machine", "Building it now", "expected about", "Log:", "Ctrl-C stops it safely"):
            self.assertIn(word, err)
        self.assertIn("--cores 3", e.log("nix.log"))            # JOBS reaches nix --cores
        self.assertIn("local-job --cpus 3 --wait 20m --", e.log("localjob.log"))
        self.assertTrue((e.cache / "prim-try/roots").exists() and any((e.cache / "prim-try/roots").iterdir()))
        rec = json.loads((e.cache / "prim-try/engine-builds.json").read_text())
        self.assertGreater(rec["last"]["seconds"], 0)
        self.assertEqual(rec["last"]["cpus"], 3)
        self.assertTrue(e.lock_free())

    def test_main_check_flow_launches_after_build(self):
        e = Env(self)
        rc, out, err = e.run("main", "REF", "--build-engine", "--check")
        self.assertEqual(rc, 0, err)
        self.assertIn(f"LAUNCHED {e.store}/bin/godot", out)

    def test_expected_time_comes_from_the_recorded_build(self):
        e = Env(self)
        (e.cache / "prim-try").mkdir()
        (e.cache / "prim-try/engine-builds.json").write_text(
            json.dumps({"last": {"seconds": 1200, "cpus": 3, "finished": "x"}}))
        rc, out, err = e.run("engine", "auto", "run", tty=True)
        self.assertIn("expected about 20m00s (the last build here)", err)

    def test_non_tty_refuses_with_the_command_and_builds_nothing(self):
        e = Env(self)
        rc, out, err = e.run("engine", "auto", "run")
        self.assertEqual(rc, 1)
        self.assertIn("prim-try " + "a" * 40 + " --build-engine", err)
        self.assertIn("nix copy --from", err)
        self.assertEqual(e.log("builds.log"), "")

    def test_non_tty_opt_in_builds(self):
        e = Env(self)
        rc, out, err = e.run("engine", "yes", "run")
        self.assertEqual(rc, 0, err)
        self.assertEqual(e.log("builds.log").count("build"), 1)

    def test_no_build_engine_refuses_even_on_a_tty(self):
        e = Env(self)
        rc, out, err = e.run("engine", "no", "run", tty=True)
        self.assertEqual(rc, 1)
        self.assertEqual(e.log("builds.log"), "")
        rc, out, err = e.run("main", "REF", "--no-build-engine", tty=True)
        self.assertEqual(rc, 1)
        rc, out, err = e.run("main", "REF", "--check", tty=True, extra={"PRIM_TRY_BUILD_ENGINE": "0"})
        self.assertEqual(rc, 1)
        self.assertEqual(e.log("builds.log"), "")

    def test_env_zero_blocks_the_tty_default_through_main(self):
        e = Env(self)
        rc, out, err = e.run("main", "REF", "--check", tty=True, extra={"PRIM_TRY_BUILD_ENGINE": "0"})
        self.assertEqual(rc, 1)
        self.assertEqual(e.log("builds.log"), "")

    def test_check_does_not_build_on_a_tty_without_the_flag(self):
        e = Env(self)
        rc, out, err = e.run("engine", "auto", "check", tty=True)
        self.assertEqual(rc, 1)
        self.assertEqual(e.log("builds.log"), "")
        rc, out, err = e.run("main", "REF", "--check", tty=True)
        self.assertEqual(rc, 1)
        self.assertEqual(e.log("builds.log"), "")

    def test_realise_success_means_no_build(self):
        e = Env(self)
        rc, out, err = e.run("engine", "auto", "run", extra={"FAKE_REALISE": "1"})
        self.assertEqual(rc, 0, err)
        self.assertEqual(e.log("builds.log"), "")
        self.assertIn("no build needed", err)
        self.assertNotIn("no-check-sigs", e.log("nix.log"))

    def test_build_failure_shows_log_tail_and_does_not_launch(self):
        e = Env(self)
        rc, out, err = e.run("main", "REF", "--build-engine", "--check", extra={"FAKE_BUILD_FAIL": "1"})
        self.assertNotEqual(rc, 0)
        self.assertNotIn("LAUNCHED", out)
        self.assertIn("the engine build failed", err)
        self.assertIn("builder for godot failed with exit code 2", err)
        self.assertTrue(e.lock_free())

    def test_built_path_differs_from_manifest_is_refused(self):
        e = Env(self)
        other = str(e.t / "store/bbbb-godot-4.7.2-stable")
        rc, out, err = e.run("main", "REF", "--build-engine", "--check", extra={"FAKE_BUILT": other})
        self.assertNotEqual(rc, 0)
        self.assertNotIn("LAUNCHED", out)
        self.assertIn(f"made {other}", err)
        self.assertIn("Not starting it with a different engine", err)
        self.assertFalse((e.cache / "prim-try/engine-builds.json").exists())

    def test_recipe_mismatch_is_caught_before_building(self):
        e = Env(self)
        rc, out, err = e.run("engine", "yes", "run", extra={"FAKE_EVAL": str(e.t / "store/cccc-godot")})
        self.assertNotEqual(rc, 0)
        self.assertEqual(e.log("builds.log"), "")
        self.assertIn("Not building", err)

    def test_two_concurrent_runs_build_once(self):
        e = Env(self)
        extra = {"FAKE_SLEEP": "2"}
        p1 = e.popen("engine", "yes", "run", extra=extra)
        time.sleep(0.8)
        p2 = e.popen("engine", "yes", "run", extra=extra)
        o1, e1 = p1.communicate(timeout=60)
        o2, e2 = p2.communicate(timeout=60)
        self.assertEqual((p1.returncode, p2.returncode), (0, 0), e1 + e2)
        self.assertEqual(e.log("builds.log").count("build"), 1)
        self.assertIn("already building this engine", e2)
        self.assertIn(f"ENGINE {e.store}/bin/godot", o2)

    def test_heartbeat_while_building(self):
        e = Env(self)
        rc, out, err = e.run("engine", "yes", "run", extra={"FAKE_SLEEP": "1.5"})
        self.assertIn("elapsed", err)

    def test_ctrl_c_stops_the_build_and_leaves_nothing(self):
        e = Env(self)
        p = e.popen("engine", "yes", "run", extra={"FAKE_SLEEP": "60"})
        for _ in range(100):
            if (e.dir / "build.pid").exists():
                break
            time.sleep(0.1)
        pid = int((e.dir / "build.pid").read_text())
        p.send_signal(signal.SIGINT)
        out, err = p.communicate(timeout=40)
        self.assertEqual(p.returncode, 130, err)
        self.assertIn("nothing was kept", err)
        self.assertNotIn("Traceback", err)
        time.sleep(0.3)
        with self.assertRaises(ProcessLookupError):
            os.kill(pid, 0)
        self.assertTrue(e.lock_free())
        self.assertFalse((e.build / ".local/godot").exists())
        self.assertFalse((e.cache / "prim-try/engine-builds.json").exists())
        # and a fresh run starts over cleanly
        rc, out, err = e.run("engine", "yes", "run")
        self.assertEqual(rc, 0, err)

    def test_local_job_refusal_is_passed_through(self):
        e = Env(self)
        rc, out, err = e.run("main", "REF", "--build-engine", "--check", extra={"FAKE_LJ_REFUSE": "1"})
        self.assertEqual(rc, 75)
        self.assertIn("battery at 12%", err)
        self.assertNotIn("LAUNCHED", out)
        self.assertEqual(e.log("builds.log"), "")

    def test_without_local_job_nice_and_cores(self):
        e = Env(self, local_job=False)
        rc, out, err = e.run("engine", "yes", "run")
        self.assertEqual(rc, 0, err)
        self.assertIn("--cores 3", e.log("nix.log"))
        self.assertIn("at low priority", err)
        self.assertNotIn("local-job", e.log("localjob.log"))

    def test_engine_status(self):
        e = Env(self)
        rc, out, err = e.run("main", "REF", "--engine-status")
        self.assertEqual(rc, 1)
        self.assertIn(e.store, out)
        self.assertIn("does not have it", out)
        self.assertEqual(e.log("builds.log"), "")
        Path(e.store, "bin").mkdir(parents=True)
        Path(e.store, "bin/godot").touch()
        rc, out, err = e.run("main", "REF", "--engine-status")
        self.assertEqual(rc, 0)
        self.assertIn("has it", out)


if __name__ == "__main__":
    unittest.main()
