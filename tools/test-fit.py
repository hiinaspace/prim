#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
"""Fit tools oracle (the menu's Fit page): no headset, no window, no daemon, no audio, no session bus.

  tools/test-fit.py [--fault ik-off|fit-source-noop|fit-no-flip] [--godot BIN] [--bundle DIR] [--out DIR]

Runs client/avatar/fit_test.gd under `godot --headless` with `--fit-report FILE`: scripted controller poses
(XRControllerTrackers in the XRServer, no XR runtime), the real LocalBody on the bundled avatar, FitDebug on top.
It checks the mirror, the triads, the wrist-source switch and the hand-data probe (see that file's header). This
script then reads the report FILE and checks the numbers again from outside, with the scripted poses restated
here in plain Python: the wrist target for each source is the pose plus 6 cm along its own Y, the hand bone
is within 5 cm of it for grip and palm (15 for aim, which falls short of the wrist), and switching the source moves the target by the difference of the poses.

With no --fault it runs the control (must pass), the three faults (each must fail) and the two gate runs (gate-off-faults:
a fault set while the native library says 'not a debug build' must be ignored, so it passes; gate-off-entry: the entry
refuses with exit 2 and writes nothing): red before green.
Without --out the work goes in a fresh mkdtemp; --out must be absent or an empty directory of yours. Nothing is deleted.
Every helper process dies with this script (PDEATHSIG plus a parent re-check), and nothing here touches the
real profile: HOME, XDG_* and the runtime directory are scratch, PRIM_AVATAR is removed.
"""
import argparse, ctypes, json, math, os, shutil, signal, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ap = argparse.ArgumentParser()
ap.add_argument("--fault", choices=["ik-off", "fit-source-noop", "fit-no-flip", "gate-off-faults", "gate-off-entry"])
ap.add_argument("--godot")
ap.add_argument("--bundle", default=str(ROOT))
ap.add_argument("--out", default=None)
a = ap.parse_args()
sys.path.insert(0, str(Path(__file__).resolve().parent))
from fit_runner import fresh_out, die_with, scratch_env  # noqa: E402

OUT = fresh_out(a.out, "prim-fit-")  # a fresh private directory (or an empty one you named); never removed by this script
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


# ---- the scripted poses, restated (independent of the Godot side) ----

def rot_x(d):
    r = math.radians(d)
    return [[1, 0, 0], [0, math.cos(r), -math.sin(r)], [0, math.sin(r), math.cos(r)]]


def rot_y(d):
    r = math.radians(d)
    return [[math.cos(r), 0, math.sin(r)], [0, 1, 0], [-math.sin(r), 0, math.cos(r)]]


def mm(a_, b_):
    return [[sum(a_[i][k] * b_[k][j] for k in range(3)) for j in range(3)] for i in range(3)]


def mv(m, v):
    return [sum(m[i][k] * v[k] for k in range(3)) for i in range(3)]


def add(a_, b_):
    return [x + y for x, y in zip(a_, b_)]


def compose(t1, t2):
    return (mm(t1[0], t2[0]), add(mv(t1[0], t2[1]), t1[1]))


ORIGIN = (rot_y(30.0), [0.5, 0.0, -1.0])
D = {"aim": (rot_x(-40.0), [0.0, 0.01, -0.05]), "palm": (rot_x(10.0), [0.0, 0.02, 0.03]), "grip": (rot_x(0.0), [0, 0, 0])}
D["default"] = D["aim"]  # the action map binds the default pose to aim
GRIP = {"left": (rot_x(-20.0), [-0.30, 1.15, -0.35]), "right": (rot_x(-20.0), [0.30, 1.15, -0.35])}


def wrist_target(side, src):
    w = compose(ORIGIN, compose(GRIP[side], D[src]))
    y = [w[0][0][1], w[0][1][1], w[0][2][1]]
    return [w[1][i] + 0.06 * y[i] for i in range(3)]


def dist(a_, b_):
    return math.dist(a_, b_)


def run(fault):
    label = fault or "control"
    d = OUT / label
    d.mkdir()
    rpt = d / "fit.report.json"
    cmd = [godot_bin(), "--headless", "--xr-mode", "off", "--fixed-fps", "60", "--audio-driver", "Dummy", "--path", str(Path(a.bundle) / "client"),
           "-s", "res://avatar/fit_test.gd", "--", "--fit-report", str(rpt)]
    # gate-off-faults: a shipped build (the test says the native library is not a debug build) must ignore PRIM_FAULT, so a
    # fault that would fail the control leaves it green. gate-off-entry: the same build refuses to run the entry at all.
    env_fault = {"gate-off-faults": "fit-source-noop"}.get(fault, fault or "")
    if fault == "gate-off-faults":
        cmd.append("--gate-off-faults")
    if fault == "gate-off-entry":
        cmd.append("--gate-off-entry")
    env = scratch_env(os.environ, d)
    env["PRIM_FAULT"] = env_fault
    p = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=600, stdin=subprocess.DEVNULL, preexec_fn=die_with_parent)
    (d / "godot.log").write_text(p.stdout + p.stderr)
    if fault == "gate-off-entry":
        bad = [] if (p.returncode == 2 and not rpt.exists()) else [f"the entry ran or wrote a report (rc={p.returncode})"]
        print(f"[{label}] refusal rc={p.returncode}, report written: {rpt.exists()}")
        return {}, bad
    if not rpt.exists():
        print(f"[{label}] FAIL no report (rc={p.returncode}); see {d}/godot.log")
        return None, ["no report"]
    r = json.loads(rpt.read_text())
    bad = [f"godot: {c['name']}  {json.dumps(c['detail'])[:160]}" for c in r["checks"] if not c["pass"]]
    # the same numbers, checked from outside
    src = r["sources"]
    for s in ("default", "grip", "aim", "palm"):
        if s not in src:
            bad.append(f"report lacks source {s}")
            continue
        for side in ("left", "right"):
            h = src[s]["hands"][side]
            want = wrist_target(side, s)
            if not h.get("tracked"):
                bad.append(f"{s}/{side}: not tracked")
                continue
            if dist(h["target"], want) > 0.002:
                bad.append(f"{s}/{side}: wrist target {h['target']} is not the scripted pose's {want}")
            if not (0.0 <= h["pos_cm"] <= (5.0 if s in ("grip", "palm") else 15.0)) or not math.isfinite(h["rot_deg"]):
                bad.append(f"{s}/{side}: error {h['pos_cm']} cm {h['rot_deg']} deg")
            if abs(dist(h["bone"], h["target"]) * 100 - h["pos_cm"]) > 0.01:
                bad.append(f"{s}/{side}: pos_cm is not the distance between bone and target")
    for s, t in (("grip", "aim"), ("aim", "palm"), ("palm", "grip")):
        if s in src and t in src:
            got = dist(src[s]["hands"]["left"]["target"], src[t]["hands"]["left"]["target"])
            want = dist(wrist_target("left", s), wrist_target("left", t))
            if abs(got - want) > 0.002 or got < 0.005:
                bad.append(f"switching {s} to {t} moved the left wrist by {got:.4f} m, expected {want:.4f}")
    print(f"[{label}] {len(r['checks'])} godot checks, {len(bad)} failed")
    for b in bad[:10]:
        print("   FAIL " + b)
    return r, bad


rc = 0
if a.fault:
    r, bad = run(a.fault)
    sys.exit(2 if r is None else (1 if bad else 0))
for label, want_pass in (("", True), ("ik-off", False), ("fit-source-noop", False), ("fit-no-flip", False), ("gate-off-faults", True), ("gate-off-entry", True)):
    r, bad = run(label)
    ok = r is not None and ((not bad) == want_pass)
    print(("OK   " if ok else "WRONG ") + f"{label or 'control'}: expected {'pass' if want_pass else 'fail'}")
    rc |= 0 if ok else 1
sys.exit(rc)
