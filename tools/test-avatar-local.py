#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
"""AV2 hardening oracle: bounds, containment, fallback, privacy, and what peers receive for a local avatar.

  tools/test-avatar-local.py [--godot BIN] [--bundle DIR] [--out REPORT.json]

Runs client/avatar/local_avatar_test.gd under `godot --headless`. All fixtures are generated in a scratch directory
(the in-tree sample avatar copied, sidecars and images written byte by byte); no real avatar is read.
The Godot child dies with this runner. Exit 0 only when every check passes.
"""
import argparse, ctypes, json, os, shutil, signal, subprocess, sys, tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ap = argparse.ArgumentParser()
ap.add_argument("--godot")
ap.add_argument("--bundle", default=str(ROOT))
ap.add_argument("--out", default=None)
a = ap.parse_args()
_TEST_PID = os.getpid()


def die_with_parent():
    ctypes.CDLL(None, use_errno=True).prctl(1, signal.SIGKILL)  # PR_SET_PDEATHSIG
    if os.getppid() != _TEST_PID:
        os._exit(1)


def godot_bin():
    c = a.godot or os.environ.get("PRIM_GODOT")
    if c and Path(c).exists():
        return c
    m = Path(a.bundle) / "prim-try.json"
    if m.exists():
        c = Path(json.loads(m.read_text())["engine"]) / "bin/godot"
        if c.exists():
            return str(c)
    c = shutil.which("godot")
    if c:
        return c
    sys.exit("no Godot engine: pass --godot or set PRIM_GODOT")


scratch = Path(tempfile.mkdtemp(prefix="prim-avatar-local-"))
try:
    out = Path(a.out) if a.out else scratch / "report.json"
    if out.is_symlink():
        sys.exit("refusing --out: it is a symbolic link")
    fx = scratch / "fx"
    fx.mkdir()
    home = scratch / "home"
    for d in ("data", "config", "cache"):
        (home / d).mkdir(parents=True)
    env = dict(os.environ, HOME=str(home), XDG_DATA_HOME=str(home / "data"), XDG_CONFIG_HOME=str(home / "config"), XDG_CACHE_HOME=str(home / "cache"))
    cmd = [godot_bin(), "--headless", "--audio-driver", "Dummy", "--path", str(Path(a.bundle) / "client"),
           "-s", "res://avatar/local_avatar_test.gd", "--", "--dir", str(fx), "--out", str(out)]
    p = subprocess.run(cmd, capture_output=True, text=True, timeout=300, stdin=subprocess.DEVNULL, preexec_fn=die_with_parent, env=env)
    if not out.exists():
        print(p.stdout[-3000:], p.stderr[-3000:])
        sys.exit("no report (rc=%d)" % p.returncode)
    r = json.loads(out.read_text())
    for c in r["checks"]:
        print(("PASS " if c["pass"] else "FAIL ") + c["name"] + ("" if c["pass"] else "  " + json.dumps(c["detail"])))
    print(f"{len(r['checks'])} checks, {r['failures']} failed")
    sys.exit(1 if r["failures"] else 0)
finally:
    shutil.rmtree(scratch, ignore_errors=True)
