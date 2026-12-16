#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
"""Lip sync oracle: recorded speech in, the in-tree Alicia's mouth blend shape weights must move.

  tools/test-lipsync.py [--godot BIN] [--bundle DIR] [--out DIR] [--speech FILE] [--fault mouth-unbound|level-gate]

Runs client/avatar/mouth_test.gd under `godot --headless` (needs a debug-assertions libprim_native: the evaluator hook is
debug-only). The speech is 16 kHz mono f32le: .local/viseme/speech-16000.f32 after tools/fetch-viseme-fixture.py (an attributed
LibriSpeech clip kept out of the tree). `--fault mouth-unbound` sets PRIM_FAULT so the mouth is bound to nothing (or, `level-gate`, quiet speech is hidden from the evaluator): the run must
exit non-zero. Everything is scratch (HOME, XDG, runtime dir); the Godot child dies with this runner.
"""
import argparse, ctypes, json, os, shutil, signal, subprocess, sys, tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ap = argparse.ArgumentParser()
ap.add_argument("--godot")
ap.add_argument("--bundle", default=str(ROOT))
ap.add_argument("--out", default=None)
ap.add_argument("--speech", default=str(ROOT / ".local/viseme/speech-16000.f32"))
ap.add_argument("--fault", choices=["mouth-unbound", "level-gate"])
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


scratch = Path(tempfile.mkdtemp(prefix="prim-lipsync-"))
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
    if a.fault:
        env["PRIM_FAULT"] = a.fault
    cmd = [godot_bin(), "--headless", "--xr-mode", "off", "--audio-driver", "Dummy", "--path", str(Path(a.bundle) / "client"),
           "-s", "res://avatar/mouth_test.gd", "--", "--speech", a.speech, "--out", str(out)]
    p = subprocess.run(cmd, capture_output=True, text=True, timeout=300, stdin=subprocess.DEVNULL, preexec_fn=die_with_parent, env=env)
    if not out.exists():
        print(p.stdout[-3000:], p.stderr[-3000:])
        sys.exit("no report (rc=%d)" % p.returncode)
    r = json.loads(out.read_text())
    for c in r["checks"]:
        print(("PASS " if c["pass"] else "FAIL ") + c["name"] + ("" if not c["detail"] else "  " + json.dumps(c["detail"])))
    fails = r["failures"]
    print(f"{len(r['checks'])} checks, {fails} failed")
    sys.exit(1 if fails else 0)
finally:
    shutil.rmtree(scratch, ignore_errors=True)
