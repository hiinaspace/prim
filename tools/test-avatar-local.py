#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
"""AV2 hardening oracle: bounds, containment, fallback, privacy, and what peers receive for a local avatar.

  tools/test-avatar-local.py [--godot BIN] [--bundle DIR] [--out DIR]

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


def child_env(home, runtime):
    """Env for the Godot child: scratch HOME/XDG, scratch runtime dir, and no route to the session's bus or sound server."""
    env = {k: v for k, v in os.environ.items()
           if k != "DBUS_SESSION_BUS_ADDRESS" and not k.startswith(("PULSE_", "PIPEWIRE_", "ALSA_", "XDG_RUNTIME_DIR", "SDL_AUDIODRIVER"))}
    runtime.mkdir(mode=0o700, parents=True, exist_ok=True)
    env.update(HOME=str(home), XDG_DATA_HOME=str(home / "data"), XDG_CONFIG_HOME=str(home / "config"),
               XDG_CACHE_HOME=str(home / "cache"), XDG_RUNTIME_DIR=str(runtime))
    return env


def check_out_dir(p, own_tag=None):
    """--out: a directory this run creates, or an existing one that is empty (or tagged as ours), owned by the user,
    with no symbolic link in the final component. A regular file or anything else is refused."""
    if p.is_symlink():
        sys.exit(f"refusing --out: {p} is a symbolic link")
    if p.exists():
        if not p.is_dir():
            sys.exit(f"refusing --out: {p} exists and is not a directory")
        if p.stat().st_uid != os.getuid():
            sys.exit(f"refusing --out: {p} is not owned by you")
        if any(p.iterdir()) and not own_tag:
            sys.exit(f"refusing --out: {p} is not empty")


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
    outdir = Path(a.out).absolute() if a.out else scratch / "out"
    check_out_dir(outdir)
    outdir.mkdir(mode=0o700, exist_ok=True)
    out = outdir / "report.json"
    if out.is_symlink():
        sys.exit("refusing --out: report.json is a symbolic link")
    fx = scratch / "fx"
    fx.mkdir()
    home = scratch / "home"
    for d in ("data", "config", "cache"):
        (home / d).mkdir(parents=True)
    env = child_env(home, scratch / "run")
    cmd = [godot_bin(), "--headless", "--xr-mode", "off", "--audio-driver", "Dummy", "--path", str(Path(a.bundle) / "client"),
           "-s", "res://avatar/local_avatar_test.gd", "--", "--dir", str(fx), "--out", str(out)]
    p = subprocess.run(cmd, capture_output=True, text=True, timeout=300, stdin=subprocess.DEVNULL, preexec_fn=die_with_parent, env=env)
    if not out.exists():
        print(p.stdout[-3000:], p.stderr[-3000:])
        sys.exit("no report (rc=%d)" % p.returncode)
    r = json.loads(out.read_text())
    for c in r["checks"]:
        print(("PASS " if c["pass"] else "FAIL ") + c["name"] + ("" if c["pass"] else "  " + json.dumps(c["detail"])))
    # a plain start with the sample avatar must not make the loader log an engine ERROR (e.g. a missing-meta lookup)
    noisy = [l for l in (p.stdout + p.stderr).splitlines() if "ERROR" in l and "meta" in l]
    print(("PASS " if not noisy else "FAIL ") + "the loader logs no ERROR line about a missing meta key with the sample avatar" + ("" if not noisy else "  " + json.dumps(noisy[:3])))
    fails = r["failures"] + (1 if noisy else 0)
    print(f"{len(r['checks']) + 1} checks, {fails} failed")
    sys.exit(1 if fails else 0)
finally:
    shutil.rmtree(scratch, ignore_errors=True)
