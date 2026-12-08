#!/usr/bin/env python3
"""prim-try's launch decisions (no network, no GPU, nothing started):

- a bundle that has `prim open` (its run-client says so) whose `prim open --help` fails or prints
  nothing is an error, never a fall back to a bare engine;
- a bundle from before `prim open` gets the dev fallback (None) and nothing else does;
- --pair keeps its windows alive on close with `--keep-session` on their command line, never in an
  environment a later `--profile` relaunch could inherit.
Run: python3 tools/test-prim-try-launch.py
"""
import importlib.machinery, importlib.util, os, stat, sys, tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
loader = importlib.machinery.SourceFileLoader("prim_try", str(ROOT / "tools/prim-try"))
pt = importlib.util.module_from_spec(importlib.util.spec_from_loader("prim_try", loader))
loader.exec_module(pt)

fails = []


def check(name, ok, detail=""):
    print(("  PASS " if ok else "  FAIL ") + name + (f"  {detail}" if not ok and detail else ""))
    if not ok:
        fails.append(name)


def script(path, body):
    path.write_text("#!/bin/sh\n" + body)
    path.chmod(path.stat().st_mode | stat.S_IXUSR)


with tempfile.TemporaryDirectory() as d:
    d = Path(d)
    new, old = d / "new", d / "old"
    for b, text in ((new, 'exec prim open --wait --client "$godot"\n'), (old, 'exec "$godot" --path client\n')):
        (b / "tools").mkdir(parents=True)
        (b / "tools/run-client").write_text(text)
    silent, good = d / "silent", d / "good"
    script(silent, "exit 1\n")
    script(good, 'echo "prim open [--socket PATH]" >&2; exit 2\n')

    def cmd(build, prim):
        return pt.session_open_cmd(build, {"PRIM_BIN": str(prim), "PRIM_GODOT": "godot"}, [])

    try:
        cmd(new, silent)
        check("a new bundle whose `prim open --help` fails is an error, not the dev fallback", False, "returned")
    except SystemExit:
        check("a new bundle whose `prim open --help` fails is an error, not the dev fallback", True)
    r = cmd(new, good)
    check("a new bundle with a working `prim open` launches through it", bool(r) and r[1] == "open", r)
    check("a bundle from before `prim open` gets the fallback (None)", cmd(old, silent) is None)

# A bundle whose run-client is missing or unreadable says nothing: fail closed, never a bare engine.
with tempfile.TemporaryDirectory() as d:
    d = Path(d)
    (d / "none").mkdir()
    (d / "unreadable/tools/run-client").mkdir(parents=True)  # a directory: read_text fails
    for name in ("none", "unreadable"):
        try:
            r = pt.session_open_cmd(d / name, {"PRIM_BIN": "/bin/true", "PRIM_GODOT": "godot"}, [])
            check(f"a bundle with a {name} run-client is an error, not the dev fallback", False, f"returned {r}")
        except SystemExit:
            check(f"a bundle with a {name} run-client is an error, not the dev fallback", True)

# The test launchers' parent-death hooks re-check the parent after arming (the fork-to-prctl race).
import re, subprocess
for f in ("test-window-hide.py", "test-session-survive.py"):
    m = re.search(r"def die_with_parent\(\):.*?\n\n\n", (ROOT / "tools" / f).read_text(), re.S)
    code = "import os, signal\n_TEST_PID = 1  # not our parent: as if the real parent died before the prctl\n" + m.group(0) + "die_with_parent()\nprint('survived')\n"
    r = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True)
    check(f"{f}: the tie hook exits when its parent already changed", r.returncode == 1 and "survived" not in r.stdout, (r.returncode, r.stdout))

src = (ROOT / "tools/prim-try").read_text()
check("--pair puts --keep-session on the window's command line", '[*a.rest, "--keep-session"]' in src)
check("--pair puts no keep-session variable in the sessions' environment", 'e["PRIM_CLOSE_KEEPS_SESSION"]' not in src)
print("PRIM_TRY_LAUNCH_PASSED" if not fails else f"PRIM_TRY_LAUNCH_FAILED ({len(fails)})")
sys.exit(1 if fails else 0)
