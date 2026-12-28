#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
"""Hand oracle: the thumb on a button, a forearm roll sweep, and the hand-data view. No headset, no window, no daemon.

  tools/test-hand.py [--fault control|thumb-twist|handview-stale|arm-renik-defaults] [--godot BIN] [--bundle DIR] [--out DIR]

Runs client/avatar/hand_test.gd under `godot --headless` with `--hand-report FILE` (see that file's header for what it
checks). With no --fault it runs the control (must pass) and each fault (each must fail, on the checks named below):
  thumb-twist     the old thumb (a bend about its own length): the thumb twist and thumbnail checks must fail
  handview-stale  the view places the runtime joints once and never again: "the joints follow the tracker" must fail
  arm-renik-defaults  RenIK's own elbow pole and twist split: the arm sweep's wrist bend and twist checks must fail
The arm sweep's numbers are printed (and are in the report's "arm").
Every helper process dies with this script; HOME, XDG_* and the runtime directory are scratch, PRIM_AVATAR is removed.
"""
import argparse, json, os, shutil, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FAULTS = {"thumb-twist": "thumb: ", "handview-stale": "view: the joints follow the tracker every frame", "arm-renik-defaults": "arm: "}
ap = argparse.ArgumentParser()
ap.add_argument("--fault", choices=["control", *FAULTS])
ap.add_argument("--godot")
ap.add_argument("--bundle", default=str(ROOT))
ap.add_argument("--out", default=None)
a = ap.parse_args()
sys.path.insert(0, str(Path(__file__).resolve().parent))
from fit_runner import fresh_out, die_with, scratch_env  # noqa: E402

OUT = fresh_out(a.out, "prim-hand-")
die_with_parent = die_with(os.getpid())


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


def run(fault):
    label = fault or "control"
    d = OUT / label
    d.mkdir()
    rpt = d / "hand.report.json"
    cmd = [godot_bin(), "--headless", "--xr-mode", "off", "--fixed-fps", "60", "--audio-driver", "Dummy", "--path", str(Path(a.bundle) / "client"),
           "-s", "res://avatar/hand_test.gd", "--", "--hand-report", str(rpt)]
    env = scratch_env(os.environ, d)
    env["PRIM_FAULT"] = fault or ""
    p = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=600, stdin=subprocess.DEVNULL, preexec_fn=die_with_parent)
    (d / "godot.log").write_text(p.stdout + p.stderr)
    for ln in p.stdout.splitlines():
        if ln.startswith("hand-test: arm roll"):
            print(f"[{label}] {ln[len('hand-test: '):]}")
    if not rpt.exists():
        print(f"[{label}] FAIL no report (rc={p.returncode}); see {d}/godot.log")
        return None, ["no report"]
    r = json.loads(rpt.read_text())
    bad = [c for c in r["checks"] if not c["pass"]]
    print(f"[{label}] {len(r['checks'])} checks, {len(bad)} failed")
    for c in bad:
        print(f"[{label}]   FAIL {c['name']}  {json.dumps(c['detail'])[:220]}")
    return r, bad


ok = True
for fault in ([a.fault] if a.fault else ["control", *FAULTS]):
    r, bad = run(None if fault == "control" else fault)
    if fault == "control":
        if r is None or bad:
            ok = False
            print("[control] must pass: FAILED")
    else:
        want = FAULTS[fault]
        hit = r is not None and any(c["name"].startswith(want) for c in bad)
        print(f"[{fault}] must fail on '{want}': {'yes' if hit else 'NO (the oracle missed the fault)'}")
        ok = ok and hit
print(f"test-hand: {'PASS' if ok else 'FAIL'} (out {OUT})")
sys.exit(0 if ok else 1)
