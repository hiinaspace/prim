#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = []
# ///
"""Fit tools oracle (the menu's Fit page): no headset, no window, no daemon, no audio, no session bus.

  tools/test-fit.py [--fault control|ik-off|fit-source-noop|fit-source-on-hands|fit-no-flip|fit-roll-snap|fit-offset-noop|fit-no-mirror|fit-no-table|fit-default-axes|fit-idle-recompute|fit-unbound-save|fit-save-always|fit-save-follow|fit-load-whole|fit-source-unsaved|fit-no-commit-save|fit-fixed-tmp|fit-roll-moves-wrist|fit-unbound-mirror|wire-changed|gate-off-faults|gate-off-entry|mirror-no-offset|mirror-no-eye-gating|mirror-ignore-visibility|mirror-scale-3d|mirror-ui-visible|mirror-swap-eyes|mirror-stale-eye|mirror-thread-signal] [--godot BIN] [--bundle DIR] [--out DIR]

Runs client/avatar/fit_test.gd under `godot --headless` with `--fit-report FILE`: scripted controller poses
(XRControllerTrackers in the XRServer, no XR runtime), the real LocalBody on the bundled avatar, FitDebug on top.
It checks the mirror, the triads, the wrist-source switch and the hand-data probe (see that file's header). This
script then reads the report FILE and checks the numbers again from outside, with the scripted poses restated
here in plain Python. The scripted hand is one ideal hand: its palm pose is the grip turned -90 degrees about X and its
aim pose the palm pose with the origin a profile's tip distance ahead along the fingers (OpenXR 1.1 pose definitions;
Index 5 cm, Touch 7 cm, generic 6 cm), and the default pose is the aim pose. Expected: grip, aim and palm all put the wrist at the
grip pose plus 6 cm along its Y (within 2 mm, whatever the profile; the bone within 4 cm), Today's puts it at the aim pose plus 6 cm
along the aim Y (5 cm or more away; bone within 15). The offsets (round 2): geometry per profile and source (palm and finger direction
of the drawn hand), the 90 degree roll sweeps by controller and by slider with no jump, the settings round trip, and the 248-byte
wire on 0xA701; and the wire code file itself must hash to the pinned value (wire-changed shows that check can fail).

With no --fault it runs the control (must pass), the three faults (each must fail) and the two gate runs (gate-off-faults:
a fault set while the native library says 'not a debug build' must be ignored, so it passes; gate-off-entry: the entry
refuses with exit 2 and writes nothing): red before green.
Without --out the work goes in a fresh mkdtemp; --out must be absent or an empty directory of yours. Nothing is deleted.
Every helper process dies with this script (PDEATHSIG plus a parent re-check), and nothing here touches the
real profile: HOME, XDG_* and the runtime directory are scratch, PRIM_AVATAR is removed.
"""
import argparse, ctypes, hashlib, json, math, os, shutil, signal, subprocess, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ap = argparse.ArgumentParser()
ap.add_argument("--fault", choices=["control", "ik-off", "fit-source-noop", "fit-source-on-hands", "fit-no-flip", "fit-roll-snap", "fit-offset-noop", "fit-no-mirror", "fit-no-table", "fit-default-axes", "fit-idle-recompute", "fit-unbound-save", "fit-save-always", "fit-save-follow", "fit-load-whole", "fit-source-unsaved", "fit-no-commit-save", "fit-fixed-tmp", "fit-roll-moves-wrist", "fit-unbound-mirror", "fit-unbound-edit", "wire-changed", "gate-off-faults", "gate-off-entry"] + ["mirror-no-offset", "mirror-no-eye-gating", "mirror-ignore-visibility", "mirror-scale-3d", "mirror-ui-visible", "mirror-swap-eyes", "mirror-stale-eye", "mirror-thread-signal"])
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
AHEAD = {"left": 0.05, "right": 0.07}  # the aim pose's distance ahead of the palm: the table's Index (left) and Touch (right) values
GRIP = {"left": (rot_x(-20.0), [-0.30, 1.15, -0.35]), "right": (rot_x(-20.0), [0.30, 1.15, -0.35])}
WIRE_SHA256 = "d2f21eb66113f1de51ea3615060b2c5250f1f54b75fc84cbbdf5486e4eed4702"  # client/avatar/body_wire.gd, as of round 1


def src_pose(side, src):
    """The pose the runtime delivers for `src`, in the origin's frame."""
    palm = compose(GRIP[side], (rot_x(-90.0), [0, 0, 0]))
    aim = compose(palm, (rot_x(0.0), [0, 0, -AHEAD[side]]))
    return {"grip": GRIP[side], "palm": palm, "aim": aim, "default": aim}[src]


def wrist_target(side, src):
    """Today's mapping on `default`; on the others the wrist of the ideal hand (the grip pose plus 6 cm along its Y)."""
    w = compose(ORIGIN, GRIP[side] if src != "default" else src_pose(side, "default"))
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
    for s_ in ("default", "grip", "aim", "palm"):
        if s_ not in src:
            bad.append(f"report lacks source {s_}")
            continue
        for side in ("left", "right"):
            h = src[s_]["hands"][side]
            want = wrist_target(side, s_)
            if not h.get("tracked"):
                bad.append(f"{s_}/{side}: not tracked")
                continue
            if dist(h["target"], want) > 0.002:
                bad.append(f"{s_}/{side}: wrist target {h['target']} is not the scripted pose's {want}")
            if not (0.0 <= h["pos_cm"] <= (15.0 if s_ == "default" else 4.0)) or not math.isfinite(h["rot_deg"]):
                bad.append(f"{s_}/{side}: error {h['pos_cm']} cm {h['rot_deg']} deg")
            if abs(dist(h["bone"], h["target"]) * 100 - h["pos_cm"]) > 0.01:
                bad.append(f"{s_}/{side}: pos_cm is not the distance between bone and target")
    for side in ("left", "right"):
        if all(s_ in src for s_ in ("default", "grip", "aim", "palm")):
            g = src["grip"]["hands"][side]["target"]
            if dist(src["default"]["hands"][side]["target"], g) < 0.05:
                bad.append(f"{side}: Today's wrist should be 5 cm or more from the ideal one, it is {dist(src['default']['hands'][side]['target'], g) * 100:.1f}")
            for s_ in ("aim", "palm"):
                if dist(src[s_]["hands"][side]["target"], g) > 0.002:
                    bad.append(f"{side}: {s_} and grip disagree on the wrist")
    geo = r.get("geometry", {})
    if len(geo) != 24:
        bad.append(f"geometry: {len(geo)} of 24 profile/source/hand cases in the report")
    for tag, g in geo.items():
        if g["target_cm"] >= 0.2 or g["bone_cm"] >= 4.0 or g["palm_deg"] > 20.0 or g["finger_deg"] > 20.0:
            bad.append(f"geometry {tag}: {g}")
    # the axes, from the scripted grip alone: for every source, +Forward is along the fingers (grip -Y), +Thumb side toward the thumb
    # (-Z), +Palm side out of the palm (+X for the left hand, -X for the right); a roll turns about the forearm (grip Y) by 30 degrees
    ax = r.get("axes", {})
    for s_ in ("default", "grip", "aim", "palm"):
        for side in ("left", "right"):
            gm = mm(ORIGIN[0], GRIP[side][0])
            sx = 1.0 if side == "left" else -1.0
            want = {"along": [-c for c in (gm[0][1], gm[1][1], gm[2][1])], "across": [-c for c in (gm[0][2], gm[1][2], gm[2][2])],
                    "out": [sx * c for c in (gm[0][0], gm[1][0], gm[2][0])]}
            for axis, v in want.items():
                got = ax.get(s_, {}).get(f"{side}.{axis}")
                if not got or dist(got["delta_cm"], [3.0 * c for c in v]) > 0.2:
                    bad.append(f"axes {s_}/{side}/{axis}: the wrist moved {got and got['delta_cm']}, not 3 cm along {[round(c, 3) for c in v]}")
            rr = ax.get(s_, {}).get(f"{side}.roll")
            if not rr or abs(rr["deg"] - 30.0) > 0.5 or abs(rr["axis_dot"]) < 0.999:
                bad.append(f"axes {s_}/{side}/roll: {rr}")
    for k in ("roll_controller", "roll_slider"):
        rr = r.get(k)
        if not rr:
            bad.append(f"report lacks {k}")
            continue
        if max(rr["worst_step_deg"].values()) > 9.0 or rr["wrist_target_drift_mm"] > 2.0:
            bad.append(f"{k}: a step or the wrist moved too much: {rr}")
        for side in ("left", "right"):
            if abs(rr[side + "_total_deg"] - 90.0) > 20.0:
                bad.append(f"{k}: {side} turned {rr[side + '_total_deg']:.0f} degrees, not about 90")
    # the wire is the same file as round 1's: nothing about offsets may change it
    wire = (Path(a.bundle) / "client/avatar/body_wire.gd").read_bytes()
    if fault == "wire-changed":
        wire += b"\n"
    if hashlib.sha256(wire).hexdigest() != WIRE_SHA256:
        bad.append("client/avatar/body_wire.gd is not the pinned wire codec (channel 0xA701, 248 bytes): offsets must not change what peers are sent")
    for needle in (b"const CHANNEL := 0xA701", b"const SIZE := 28 + 4 * N # 248"):
        if needle not in wire:
            bad.append(f"body_wire.gd lacks `{needle.decode()}`")
    print(f"[{label}] {len(r['checks'])} godot checks, {len(bad)} failed")
    for b in bad[:10]:
        print("   FAIL " + b)
    return r, bad


rc = 0
if a.fault:
    r, bad = run("" if a.fault == "control" else a.fault)
    sys.exit(2 if r is None else (1 if bad else 0))
for label, want_pass in (("", True), ("ik-off", False), ("fit-source-noop", False), ("fit-source-on-hands", False), ("fit-no-flip", False), ("fit-roll-snap", False), ("fit-offset-noop", False), ("fit-no-mirror", False), ("fit-no-table", False), ("fit-default-axes", False), ("fit-idle-recompute", False), ("fit-unbound-save", False), ("fit-save-always", False), ("fit-save-follow", False), ("fit-load-whole", False), ("fit-source-unsaved", False), ("fit-no-commit-save", False), ("fit-fixed-tmp", False), ("fit-roll-moves-wrist", False), ("fit-unbound-mirror", False), ("fit-unbound-edit", False), ("wire-changed", False), ("gate-off-faults", True), ("gate-off-entry", True), ("mirror-no-offset", False), ("mirror-no-eye-gating", False), ("mirror-ignore-visibility", False), ("mirror-scale-3d", False), ("mirror-ui-visible", False), ("mirror-swap-eyes", False), ("mirror-stale-eye", False), ("mirror-thread-signal", False)):
    r, bad = run(label)
    ok = r is not None and ((not bad) == want_pass)
    print(("OK   " if ok else "WRONG ") + f"{label or 'control'}: expected {'pass' if want_pass else 'fail'}")
    rc |= 0 if ok else 1
sys.exit(rc)
