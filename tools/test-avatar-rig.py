#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
"""AV2 rig-mapping oracle: does a user-supplied avatar map onto the body solver? No headset, no window, no daemon.

  tools/test-avatar-rig.py [--avatar PATH|alicia] [--scramble SEED] [--fault no-normalize|bad-eye]
                           [--godot BIN] [--bundle DIR] [--out DIR]

Runs client/avatar/rig_probe.gd under `godot --headless` (see its header for the checks). With no --avatar it runs
the in-tree test matrix on the sample avatar (Alicia, DWANGO sample, in the tree) and on a scrambled copy of her
(every humanoid bone given a foreign rest orientation, as an exporter's own bone axes do):

  control            Alicia                        must pass
  scrambled          scrambled, normalised         must pass
  scrambled+fault    scrambled, no normalise       must FAIL (red before green)
  bad-eye            Alicia, eye point 12 cm off   must FAIL

Exit 0 only when the must-pass cases pass and the must-fail cases fail. With --avatar PATH (a local avatar, never
committed) it runs that one avatar, and the faults on request, and exits with the probe's status.
"""
import argparse, ctypes, json, os, shutil, signal, subprocess, sys, tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ap = argparse.ArgumentParser()
ap.add_argument("--avatar")
ap.add_argument("--scramble")
ap.add_argument("--fault")
ap.add_argument("--godot")
ap.add_argument("--bundle", default=str(ROOT))
ap.add_argument("--out", default=None)
a = ap.parse_args()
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

MARK = "CACHEDIR.TAG"
if a.out:
    OUT = Path(a.out).absolute()
    _mine = OUT.is_dir() and not OUT.is_symlink() and (OUT / MARK).is_file() and not (OUT / MARK).is_symlink() and "prim-avatar-rig" in (OUT / MARK).read_text()
    check_out_dir(OUT, own_tag=_mine)
    OUT = OUT.resolve()
else:
    OUT = Path(tempfile.mkdtemp(prefix="prim-avatar-rig-"))  # fresh, private (0700): never a predictable shared path
    print(f"output in {OUT}")
TAG = "Signature: 8a477f597d28d172789f06886806bc55\n# prim-avatar-rig: owned by tools/test-avatar-rig.py\n"
if OUT.exists():
    # Only a directory this tool made (its own tag file) or an empty one is reused; anything else is somebody's files.
    mine = (OUT / MARK).is_file() and not (OUT / MARK).is_symlink() and "prim-avatar-rig" in (OUT / MARK).read_text()
    if any(OUT.iterdir()) and not mine:
        sys.exit(f"refusing --out: {OUT} exists, is not empty and was not created by this tool")
    if mine:
        for child in OUT.iterdir():
            shutil.rmtree(child, ignore_errors=True) if child.is_dir() and not child.is_symlink() else child.unlink()
OUT.mkdir(parents=True, exist_ok=True)


def write_text(path, text):
    """Write a file under OUT without following a symbolic link at the final component."""
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "w") as f:
        f.write(text)


write_text(OUT / MARK, TAG)
HOME = OUT / "home"  # the engine writes its user data and caches here, not into the real profile
for d in ("data", "config", "cache"):
    (HOME / d).mkdir(parents=True, exist_ok=True)
CHILD_ENV = child_env(HOME, OUT / "run")
_TEST_PID = os.getpid()


def die_with_parent():
    """In the child, before exec: the kernel kills it when this script dies."""
    ctypes.CDLL(None, use_errno=True).prctl(1, signal.SIGKILL)  # PR_SET_PDEATHSIG
    if os.getppid() != _TEST_PID:  # the parent died between fork and the prctl: its signal will never come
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


def run(label, avatar=None, scramble=None, fault=""):
    out = OUT / f"{label}.json"
    cmd = [godot_bin(), "--headless", "--xr-mode", "off", "--fixed-fps", "60", "--audio-driver", "Dummy", "--path", str(Path(a.bundle) / "client"),
           "-s", "res://avatar/rig_probe.gd", "--", "--out", str(out)]
    if avatar:
        cmd += ["--avatar", avatar]
    if scramble:
        cmd += ["--scramble", str(scramble)]
    env = dict(CHILD_ENV, PRIM_FAULT=fault)
    p = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=600, stdin=subprocess.DEVNULL, preexec_fn=die_with_parent)
    write_text(OUT / f"{label}.log", p.stdout + p.stderr)
    if not out.exists():
        print(f"[{label}] FAIL no report (rc={p.returncode}); see {OUT}/{label}.log")
        return None
    r = json.loads(out.read_text())
    bad = [c for c in r["checks"] if not c["pass"]]
    print(f"[{label}] {len(r['checks'])} checks, {len(bad)} failed (fault={fault or 'none'}, scramble={scramble or '-'})")
    for c in bad[:8]:
        print("   FAIL " + c["name"] + "  " + json.dumps(c["detail"]))
    if len(bad) > 8:
        print(f"   ... and {len(bad) - 8} more")
    return r


rc = 0
if a.avatar:
    r = run("avatar", a.avatar, a.scramble, a.fault or "")
    sys.exit(2 if r is None else (1 if r["failures"] else 0))
cases = [("control", None, None, "", True), ("scrambled", None, 7, "", True),
         ("scrambled+fault", None, 7, "no-normalize", False), ("bad-eye", None, None, "bad-eye", False)]
for label, av, sc, fault, want_pass in cases:
    r = run(label.replace("+", "-"), av, sc, fault)
    ok = r is not None and ((r["failures"] == 0) == want_pass)
    print(("OK   " if ok else "WRONG ") + f"{label}: expected {'pass' if want_pass else 'fail'}")
    rc |= 0 if ok else 1
sys.exit(rc)
